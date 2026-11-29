//! Reading and changing an existing exFAT volume's top folder.
//!
//! Adding a file is split in two so the caller can stream the data with its
//! own progress reporting and retries:
//!
//! 1. [`Volume::allocate`] picks free clusters and a place in the folder.
//!    Nothing on the drive changes.
//! 2. The caller writes the data to [`Volume::extents`].
//! 3. [`Volume::commit`] records the file: allocation bitmap first, the
//!    folder entry last.
//!
//! Until the last step the volume is exactly as it was, so an interrupted
//! copy leaves no half-written file behind.

use bootpilot_usbio::BlockDevice;

use super::{
    boot_checksum, entry_set_checksum, read_sectors, table_checksum, timestamp, upcase,
    write_sectors, ExfatError, Region, BOOT_REGION_SECTORS, ENTRY_BITMAP, ENTRY_FILE, ENTRY_IN_USE,
    ENTRY_LABEL, ENTRY_LEN, ENTRY_NAME, ENTRY_STREAM, ENTRY_UPCASE, FAT_END_OF_CHAIN,
    FIRST_CLUSTER, SIGNATURE,
};
use crate::SECTOR;

const MAX_NAME_UNITS: usize = 255;
const NAME_UNITS_PER_ENTRY: usize = 15;
const ATTRIBUTE_DIRECTORY: u16 = 0x0010;
const ATTRIBUTE_ARCHIVE: u16 = 0x0020;
const FLAG_ALLOCATION_POSSIBLE: u8 = 0x01;
const FLAG_NO_FAT_CHAIN: u8 = 0x02;
/// Bit of the boot sector's volume flags that marks a change in progress.
const VOLUME_DIRTY: u16 = 0x0002;
const VOLUME_FLAGS_OFFSET: usize = 106;
/// Upper bound on the size of the top folder that is read into memory:
/// room for some 80,000 files. A folder of one cluster is always read,
/// whatever the cluster size.
const MAX_FOLDER_BYTES: u64 = 8 << 20;

/// A file or folder in the volume's top folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileInfo {
    pub name: String,
    pub size: u64,
    pub is_directory: bool,
}

/// A run of consecutive clusters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Run {
    first: u32,
    clusters: u32,
}

/// A contiguous stretch of the device that belongs to a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Extent {
    pub lba: u64,
    pub sectors: u64,
}

/// Space reserved for a file that has not been recorded yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Allocation {
    name: Vec<u16>,
    size: u64,
    runs: Vec<Run>,
    /// Byte offset of the file's entries in the folder.
    folder_offset: usize,
}

struct Found {
    info: FileInfo,
    folder_offset: usize,
    entries: usize,
    first_cluster: u32,
    contiguous: bool,
}

pub struct Volume {
    region: Region,
    fat_offset: u64,
    heap_offset: u64,
    cluster_sectors: u64,
    cluster_count: u32,
    /// Clusters of the top folder, in order.
    root_clusters: Vec<u32>,
    bitmap_clusters: Vec<u32>,
    /// One bit per cluster, set when the cluster is in use.
    bitmap: Vec<u8>,
    upcase: Vec<u16>,
    /// The clusters of the top folder, the allocation bitmap and the
    /// up-case table, sorted. No file may claim them.
    system_clusters: Vec<u32>,
}

impl Volume {
    /// Opens the volume in `region`, checking its boot region and loading
    /// its allocation bitmap and up-case table.
    pub fn open(device: &mut dyn BlockDevice, region: Region) -> Result<Self, ExfatError> {
        if device.facts().block_size as usize != SECTOR {
            return Err(ExfatError::NotExfat(format!(
                "the device has {}-byte sectors",
                device.facts().block_size
            )));
        }
        if region.sectors < 2 * BOOT_REGION_SECTORS {
            return Err(ExfatError::NotExfat("the partition is too small".into()));
        }
        let boot = read_sectors(device, region.start_lba, BOOT_REGION_SECTORS)?;
        if &boot[3..11] != SIGNATURE || boot[510..512] != [0x55, 0xAA] {
            return Err(ExfatError::NotExfat("no exFAT signature".into()));
        }
        let stored = u32::from_le_bytes([
            boot[11 * SECTOR],
            boot[11 * SECTOR + 1],
            boot[11 * SECTOR + 2],
            boot[11 * SECTOR + 3],
        ]);
        if stored != boot_checksum(&boot) {
            return Err(ExfatError::Corrupt(
                "the boot region's checksum is wrong".into(),
            ));
        }
        let field = |offset: usize| {
            u32::from_le_bytes([
                boot[offset],
                boot[offset + 1],
                boot[offset + 2],
                boot[offset + 3],
            ])
        };
        if boot[108] != 9 {
            return Err(ExfatError::NotExfat(format!(
                "the volume uses {}-byte sectors",
                1u64 << boot[108].min(31)
            )));
        }
        if boot[109] > 16 {
            return Err(ExfatError::Corrupt("impossible cluster size".into()));
        }

        let mut volume = Volume {
            region,
            fat_offset: u64::from(field(80)),
            heap_offset: u64::from(field(88)),
            cluster_sectors: 1 << boot[109],
            cluster_count: field(92),
            root_clusters: Vec::new(),
            bitmap_clusters: Vec::new(),
            bitmap: Vec::new(),
            upcase: Vec::new(),
            system_clusters: Vec::new(),
        };
        let heap_end =
            volume.heap_offset + u64::from(volume.cluster_count) * volume.cluster_sectors;
        // The FAT has an entry for every cluster and must end before the
        // clusters start, or following a chain would read file data as
        // FAT entries, and recording one would write over file data.
        let fat_sectors = ((u64::from(volume.cluster_count) + u64::from(FIRST_CLUSTER)) * 4)
            .div_ceil(SECTOR as u64);
        if volume.fat_offset < 2 * BOOT_REGION_SECTORS
            || volume.heap_offset <= volume.fat_offset
            || volume.fat_offset + fat_sectors > volume.heap_offset
            || volume.cluster_count == 0
            || heap_end > region.sectors
        {
            return Err(ExfatError::Corrupt(
                "the boot sector describes an impossible layout".into(),
            ));
        }

        let folder_limit = (MAX_FOLDER_BYTES / volume.cluster_bytes()).max(1) as usize;
        volume.root_clusters = volume.chain(device, field(96), folder_limit)?;
        let root = volume.read_clusters(device, &volume.root_clusters.clone())?;

        let mut bitmap_entry = None;
        let mut upcase_entry = None;
        for entry in root.as_chunks::<ENTRY_LEN>().0 {
            match entry[0] {
                0 => break,
                ENTRY_BITMAP if entry[1] & 1 == 0 => bitmap_entry = Some(entry),
                ENTRY_UPCASE => upcase_entry = Some(entry),
                _ => {}
            }
        }
        let location = |entry: &[u8]| {
            (
                u32::from_le_bytes([entry[20], entry[21], entry[22], entry[23]]),
                u64::from_le_bytes([
                    entry[24], entry[25], entry[26], entry[27], entry[28], entry[29], entry[30],
                    entry[31],
                ]),
            )
        };

        let (bitmap_first, bitmap_len) = location(
            bitmap_entry.ok_or_else(|| ExfatError::Corrupt("no allocation bitmap".into()))?,
        );
        // One bit per cluster. Only that much is read, however long the
        // entry claims the bitmap to be.
        let bitmap_needed = u64::from(volume.cluster_count).div_ceil(8);
        if bitmap_len < bitmap_needed {
            return Err(ExfatError::Corrupt(
                "the allocation bitmap is too short".into(),
            ));
        }
        let bitmap_cluster_count = bitmap_needed.div_ceil(volume.cluster_bytes()) as usize;
        volume.bitmap_clusters = volume.chain(device, bitmap_first, bitmap_cluster_count)?;
        if volume.bitmap_clusters.len() < bitmap_cluster_count {
            return Err(ExfatError::Corrupt(
                "the allocation bitmap's cluster chain is too short".into(),
            ));
        }
        volume.bitmap = volume.read_clusters(device, &volume.bitmap_clusters.clone())?;
        volume.bitmap.truncate(bitmap_needed as usize);

        let upcase_entry =
            upcase_entry.ok_or_else(|| ExfatError::Corrupt("no up-case table".into()))?;
        let (upcase_first, upcase_len) = location(upcase_entry);
        if upcase_len == 0 || upcase_len > 0x2_0000 {
            return Err(ExfatError::Corrupt(
                "the up-case table has an impossible size".into(),
            ));
        }
        let upcase_cluster_count = upcase_len.div_ceil(volume.cluster_bytes()) as usize;
        let upcase_clusters = volume.chain(device, upcase_first, upcase_cluster_count)?;
        let mut stored = volume.read_clusters(device, &upcase_clusters)?;
        stored.truncate(upcase_len as usize);
        let expected = u32::from_le_bytes([
            upcase_entry[4],
            upcase_entry[5],
            upcase_entry[6],
            upcase_entry[7],
        ]);
        if table_checksum(&stored) != expected {
            return Err(ExfatError::Corrupt(
                "the up-case table's checksum is wrong".into(),
            ));
        }
        if (stored.len() as u64) < upcase_len {
            return Err(ExfatError::Corrupt(
                "the up-case table's cluster chain is too short".into(),
            ));
        }
        volume.upcase = upcase::expand(&stored);

        // The volume's own clusters must be marked as in use. If they were
        // not, the next file added would be written over them.
        volume.system_clusters = [
            volume.root_clusters.as_slice(),
            volume.bitmap_clusters.as_slice(),
            upcase_clusters.as_slice(),
        ]
        .concat();
        volume.system_clusters.sort_unstable();
        if volume
            .system_clusters
            .iter()
            .any(|&cluster| !volume.is_used(cluster - FIRST_CLUSTER))
        {
            return Err(ExfatError::Corrupt(
                "the allocation bitmap marks the volume's own clusters as free".into(),
            ));
        }
        Ok(volume)
    }

    pub fn cluster_bytes(&self) -> u64 {
        self.cluster_sectors * SECTOR as u64
    }

    pub fn total_bytes(&self) -> u64 {
        u64::from(self.cluster_count) * self.cluster_bytes()
    }

    pub fn free_bytes(&self) -> u64 {
        let used: u64 = (0..self.cluster_count)
            .filter(|&index| self.is_used(index))
            .count() as u64;
        (u64::from(self.cluster_count) - used) * self.cluster_bytes()
    }

    /// The volume's name, if it has one.
    pub fn label(&self, device: &mut dyn BlockDevice) -> Result<Option<String>, ExfatError> {
        let root = self.read_clusters(device, &self.root_clusters)?;
        for entry in root.as_chunks::<ENTRY_LEN>().0 {
            match entry[0] {
                0 => break,
                ENTRY_LABEL => {
                    let units: Vec<u16> = entry[2..2 + 2 * usize::from(entry[1]).min(11)]
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                        .collect();
                    return Ok(Some(String::from_utf16_lossy(&units)));
                }
                _ => {}
            }
        }
        Ok(None)
    }

    /// Lists the top folder.
    pub fn list(&self, device: &mut dyn BlockDevice) -> Result<Vec<FileInfo>, ExfatError> {
        let root = self.read_clusters(device, &self.root_clusters)?;
        Ok(self
            .scan(&root)?
            .into_iter()
            .map(|found| found.info)
            .collect())
    }

    /// Reserves space for a new file of `size` bytes called `name`. Nothing
    /// is written; the reservation exists only in the returned value.
    pub fn allocate(
        &self,
        device: &mut dyn BlockDevice,
        name: &str,
        size: u64,
    ) -> Result<Allocation, ExfatError> {
        let units = validate_name(name)?;
        if size == 0 {
            return Err(ExfatError::EmptyFile);
        }
        let root = self.read_clusters(device, &self.root_clusters)?;
        let wanted = self.fold_case(&units);
        if self.scan(&root)?.iter().any(|found| {
            self.fold_case(&found.info.name.encode_utf16().collect::<Vec<_>>()) == wanted
        }) {
            return Err(ExfatError::NameExists(name.to_string()));
        }

        // Compared in clusters: a size near the top of the range would
        // overflow if it were rounded up in bytes.
        let needed = size.div_ceil(self.cluster_bytes());
        let free = self.free_bytes();
        if needed > free / self.cluster_bytes() {
            return Err(ExfatError::NoSpace { needed: size, free });
        }
        let runs = self.find_runs(needed as u32);

        let entries = 2 + units.len().div_ceil(NAME_UNITS_PER_ENTRY);
        let folder_offset = free_folder_slot(&root, entries).ok_or(ExfatError::DirectoryFull)?;
        Ok(Allocation {
            name: units,
            size,
            runs,
            folder_offset,
        })
    }

    /// Where on the device the file's data goes, in file order.
    pub fn extents(&self, allocation: &Allocation) -> Vec<Extent> {
        allocation
            .runs
            .iter()
            .map(|run| Extent {
                lba: self.cluster_lba(run.first),
                sectors: u64::from(run.clusters) * self.cluster_sectors,
            })
            .collect()
    }

    /// Records a file whose data has been written to its extents.
    /// `modified_unix_seconds` becomes all three of its timestamps.
    pub fn commit(
        &mut self,
        device: &mut dyn BlockDevice,
        allocation: &Allocation,
        modified_unix_seconds: u64,
    ) -> Result<(), ExfatError> {
        let contiguous = allocation.runs.len() == 1;
        self.set_dirty(device, true)?;

        if !contiguous {
            // A file in several pieces is held together by the FAT.
            let clusters: Vec<u32> = allocation
                .runs
                .iter()
                .flat_map(|run| run.first..run.first + run.clusters)
                .collect();
            let links: Vec<(u32, u32)> = clusters
                .iter()
                .zip(clusters.iter().skip(1).chain([&FAT_END_OF_CHAIN]))
                .map(|(&cluster, &next)| (cluster, next))
                .collect();
            self.write_fat(device, &links)?;
        }
        for run in &allocation.runs {
            self.mark(device, *run, true)?;
        }

        let set = self.build_entry_set(allocation, contiguous, modified_unix_seconds);
        self.write_folder(device, allocation.folder_offset, &set)?;

        self.set_dirty(device, false)?;
        device.flush()?;
        Ok(())
    }

    /// Removes the file called `name` and frees its clusters.
    pub fn delete(&mut self, device: &mut dyn BlockDevice, name: &str) -> Result<(), ExfatError> {
        let root = self.read_clusters(device, &self.root_clusters)?;
        let wanted = self.fold_case(&name.encode_utf16().collect::<Vec<_>>());
        let found = self
            .scan(&root)?
            .into_iter()
            .find(|found| {
                self.fold_case(&found.info.name.encode_utf16().collect::<Vec<_>>()) == wanted
            })
            .ok_or_else(|| ExfatError::NotFound(name.to_string()))?;
        if found.info.is_directory {
            return Err(ExfatError::NameInvalid(format!("{name} is a folder")));
        }

        // What the entry says about the file's clusters comes from the
        // drive and is checked before anything is freed.
        let cluster_total = found.info.size.div_ceil(self.cluster_bytes());
        if cluster_total > u64::from(self.cluster_count) {
            return Err(ExfatError::Corrupt(format!(
                "{name} is recorded as larger than the volume"
            )));
        }
        let runs = if found.first_cluster == 0 || cluster_total == 0 {
            Vec::new()
        } else if found.contiguous {
            vec![Run {
                first: found.first_cluster,
                clusters: cluster_total as u32,
            }]
        } else {
            let clusters = self.chain(device, found.first_cluster, cluster_total as usize)?;
            to_runs(&clusters)
        };
        for run in &runs {
            self.check_file_run(*run, name)?;
        }

        self.set_dirty(device, true)?;
        // The entry goes first: a file that is still listed must never
        // point at clusters that have been handed back.
        let mut entries = root[found.folder_offset..][..found.entries * ENTRY_LEN].to_vec();
        for entry in entries.as_chunks_mut::<ENTRY_LEN>().0 {
            entry[0] &= !ENTRY_IN_USE;
        }
        self.write_folder(device, found.folder_offset, &entries)?;

        if !found.contiguous {
            let links: Vec<(u32, u32)> = runs
                .iter()
                .flat_map(|run| run.first..run.first + run.clusters)
                .map(|cluster| (cluster, 0))
                .collect();
            self.write_fat(device, &links)?;
        }
        for run in runs {
            self.mark(device, run, false)?;
        }
        self.set_dirty(device, false)?;
        device.flush()?;
        Ok(())
    }

    // --- Folder entries ------------------------------------------------

    /// Finds the files and folders among raw folder entries.
    fn scan(&self, root: &[u8]) -> Result<Vec<Found>, ExfatError> {
        let mut found = Vec::new();
        let mut offset = 0;
        while offset + ENTRY_LEN <= root.len() {
            let entry = &root[offset..offset + ENTRY_LEN];
            if entry[0] == 0 {
                break;
            }
            if entry[0] != ENTRY_FILE {
                offset += ENTRY_LEN;
                continue;
            }
            let entries = 1 + usize::from(entry[1]);
            let set = root
                .get(offset..offset + entries * ENTRY_LEN)
                .ok_or_else(|| ExfatError::Corrupt("a file's entries run off the folder".into()))?;
            if entries < 3 || set[ENTRY_LEN] != ENTRY_STREAM {
                return Err(ExfatError::Corrupt(
                    "a file entry has no stream entry".into(),
                ));
            }
            let stream = &set[ENTRY_LEN..2 * ENTRY_LEN];
            if u16::from_le_bytes([entry[2], entry[3]]) != entry_set_checksum(set) {
                return Err(ExfatError::Corrupt(
                    "a file entry's checksum is wrong".into(),
                ));
            }

            let name_length = usize::from(stream[3]);
            let mut units = Vec::with_capacity(name_length);
            for name_entry in set[2 * ENTRY_LEN..].as_chunks::<ENTRY_LEN>().0 {
                if name_entry[0] != ENTRY_NAME {
                    continue;
                }
                units.extend(
                    name_entry[2..]
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|pair| u16::from_le_bytes([pair[0], pair[1]])),
                );
            }
            units.truncate(name_length);

            found.push(Found {
                info: FileInfo {
                    name: String::from_utf16_lossy(&units),
                    size: u64::from_le_bytes([
                        stream[24], stream[25], stream[26], stream[27], stream[28], stream[29],
                        stream[30], stream[31],
                    ]),
                    is_directory: u16::from_le_bytes([entry[4], entry[5]]) & ATTRIBUTE_DIRECTORY
                        != 0,
                },
                folder_offset: offset,
                entries,
                first_cluster: u32::from_le_bytes([stream[20], stream[21], stream[22], stream[23]]),
                contiguous: stream[1] & FLAG_NO_FAT_CHAIN != 0,
            });
            offset += entries * ENTRY_LEN;
        }
        Ok(found)
    }

    fn build_entry_set(
        &self,
        allocation: &Allocation,
        contiguous: bool,
        modified_unix_seconds: u64,
    ) -> Vec<u8> {
        let name = &allocation.name;
        let name_entries = name.len().div_ceil(NAME_UNITS_PER_ENTRY);
        let mut set = vec![0u8; (2 + name_entries) * ENTRY_LEN];
        let (stamp, centiseconds) = timestamp(modified_unix_seconds);

        set[0] = ENTRY_FILE;
        set[1] = (1 + name_entries) as u8;
        set[4..6].copy_from_slice(&ATTRIBUTE_ARCHIVE.to_le_bytes());
        for field in [8, 12, 16] {
            set[field..field + 4].copy_from_slice(&stamp.to_le_bytes());
        }
        set[20] = centiseconds;
        set[21] = centiseconds;
        // Bit 7 says the offset is valid; an offset of zero is UTC.
        set[22..25].fill(0x80);

        let stream = &mut set[ENTRY_LEN..2 * ENTRY_LEN];
        stream[0] = ENTRY_STREAM;
        stream[1] = FLAG_ALLOCATION_POSSIBLE | if contiguous { FLAG_NO_FAT_CHAIN } else { 0 };
        stream[3] = name.len() as u8;
        stream[4..6].copy_from_slice(&self.name_hash(name).to_le_bytes());
        stream[8..16].copy_from_slice(&allocation.size.to_le_bytes());
        stream[20..24].copy_from_slice(&allocation.runs[0].first.to_le_bytes());
        stream[24..32].copy_from_slice(&allocation.size.to_le_bytes());

        for (index, units) in name.chunks(NAME_UNITS_PER_ENTRY).enumerate() {
            let entry = &mut set[(2 + index) * ENTRY_LEN..][..ENTRY_LEN];
            entry[0] = ENTRY_NAME;
            for (position, unit) in units.iter().enumerate() {
                entry[2 + position * 2..][..2].copy_from_slice(&unit.to_le_bytes());
            }
        }
        let checksum = entry_set_checksum(&set);
        set[2..4].copy_from_slice(&checksum.to_le_bytes());
        set
    }

    fn fold_case(&self, units: &[u16]) -> Vec<u16> {
        units
            .iter()
            .map(|&unit| self.upcase[usize::from(unit)])
            .collect()
    }

    fn name_hash(&self, units: &[u16]) -> u16 {
        self.fold_case(units)
            .iter()
            .flat_map(|unit| unit.to_le_bytes())
            .fold(0u16, |hash, byte| {
                hash.rotate_right(1).wrapping_add(u16::from(byte))
            })
    }

    /// Writes `data` into the top folder at a byte offset.
    fn write_folder(
        &self,
        device: &mut dyn BlockDevice,
        offset: usize,
        data: &[u8],
    ) -> Result<(), ExfatError> {
        let cluster_bytes = self.cluster_bytes() as usize;
        let mut written = 0;
        while written < data.len() {
            let position = offset + written;
            let cluster = self.root_clusters[position / cluster_bytes];
            let sector = (position % cluster_bytes) / SECTOR;
            let within = position % SECTOR;
            let len = (SECTOR - within).min(data.len() - written);

            let lba = self.cluster_lba(cluster) + sector as u64;
            let mut block = read_sectors(device, lba, 1)?;
            block[within..within + len].copy_from_slice(&data[written..written + len]);
            self.write(device, lba, &block)?;
            written += len;
        }
        Ok(())
    }

    // --- Clusters, bitmap and FAT --------------------------------------

    /// Checks that a run a file claims lies inside the cluster heap and
    /// holds none of the volume's own clusters.
    fn check_file_run(&self, run: Run, name: &str) -> Result<(), ExfatError> {
        let inside = self.is_valid_cluster(run.first)
            && u64::from(run.first - FIRST_CLUSTER) + u64::from(run.clusters)
                <= u64::from(self.cluster_count);
        if !inside {
            return Err(ExfatError::Corrupt(format!(
                "{name} is recorded with clusters outside the volume"
            )));
        }
        let next_system = self
            .system_clusters
            .partition_point(|&cluster| cluster < run.first);
        if self
            .system_clusters
            .get(next_system)
            .is_some_and(|&cluster| cluster - run.first < run.clusters)
        {
            return Err(ExfatError::Corrupt(format!(
                "{name} is recorded with clusters that belong to the volume itself"
            )));
        }
        Ok(())
    }

    /// Writes sectors of the volume. Every write of the volume's own data
    /// goes through here and is refused if it would land outside the
    /// volume's region, whatever led to it.
    fn write(&self, device: &mut dyn BlockDevice, lba: u64, data: &[u8]) -> Result<(), ExfatError> {
        let sectors = (data.len() / SECTOR) as u64;
        let end = self.region.start_lba + self.region.sectors;
        if lba < self.region.start_lba || lba.checked_add(sectors).is_none_or(|last| last > end) {
            return Err(ExfatError::Corrupt(format!(
                "a write to sector {lba} would land outside the volume"
            )));
        }
        write_sectors(device, lba, data)
    }

    fn cluster_lba(&self, cluster: u32) -> u64 {
        self.region.start_lba
            + self.heap_offset
            + u64::from(cluster - FIRST_CLUSTER) * self.cluster_sectors
    }

    fn is_valid_cluster(&self, cluster: u32) -> bool {
        cluster >= FIRST_CLUSTER && cluster - FIRST_CLUSTER < self.cluster_count
    }

    /// Whether the cluster with this zero-based index is in use.
    fn is_used(&self, index: u32) -> bool {
        self.bitmap[index as usize / 8] & (1 << (index % 8)) != 0
    }

    fn read_clusters(
        &self,
        device: &mut dyn BlockDevice,
        clusters: &[u32],
    ) -> Result<Vec<u8>, ExfatError> {
        let mut data = Vec::with_capacity(clusters.len() * self.cluster_bytes() as usize);
        for run in to_runs(clusters) {
            data.extend(read_sectors(
                device,
                self.cluster_lba(run.first),
                u64::from(run.clusters) * self.cluster_sectors,
            )?);
        }
        Ok(data)
    }

    /// Follows a cluster chain through the FAT. `limit` bounds its length.
    fn chain(
        &self,
        device: &mut dyn BlockDevice,
        first: u32,
        limit: usize,
    ) -> Result<Vec<u32>, ExfatError> {
        let mut clusters = Vec::new();
        let mut cached: Option<(u64, Vec<u8>)> = None;
        let mut cluster = first;
        loop {
            if !self.is_valid_cluster(cluster) {
                return Err(ExfatError::Corrupt(format!(
                    "cluster chain leads to {cluster:#x}"
                )));
            }
            // No chain is longer than the volume has clusters, so a chain
            // that loops is noticed however long its file claims to be.
            if clusters.len() >= limit.clamp(1, self.cluster_count as usize) {
                return Err(ExfatError::Corrupt(
                    "a cluster chain is longer than its file".into(),
                ));
            }
            clusters.push(cluster);

            let sector = self.fat_offset + u64::from(cluster) * 4 / SECTOR as u64;
            if cached.as_ref().map(|(at, _)| *at) != Some(sector) {
                cached = Some((
                    sector,
                    read_sectors(device, self.region.start_lba + sector, 1)?,
                ));
            }
            let data = &cached.as_ref().expect("just filled").1;
            let offset = cluster as usize * 4 % SECTOR;
            let next = u32::from_le_bytes([
                data[offset],
                data[offset + 1],
                data[offset + 2],
                data[offset + 3],
            ]);
            if next == FAT_END_OF_CHAIN {
                return Ok(clusters);
            }
            cluster = next;
        }
    }

    /// Sets FAT entries. `links` pairs a cluster with the value to store
    /// for it; neighbours that share a FAT sector are written together.
    fn write_fat(
        &self,
        device: &mut dyn BlockDevice,
        links: &[(u32, u32)],
    ) -> Result<(), ExfatError> {
        let mut index = 0;
        while index < links.len() {
            let sector = self.fat_offset + u64::from(links[index].0) * 4 / SECTOR as u64;
            let lba = self.region.start_lba + sector;
            let mut data = read_sectors(device, lba, 1)?;
            while index < links.len()
                && self.fat_offset + u64::from(links[index].0) * 4 / SECTOR as u64 == sector
            {
                let (cluster, value) = links[index];
                data[cluster as usize * 4 % SECTOR..][..4].copy_from_slice(&value.to_le_bytes());
                index += 1;
            }
            self.write(device, lba, &data)?;
        }
        Ok(())
    }

    /// Marks a run used or free, in memory and on the device.
    fn mark(
        &mut self,
        device: &mut dyn BlockDevice,
        run: Run,
        used: bool,
    ) -> Result<(), ExfatError> {
        let first = run.first - FIRST_CLUSTER;
        for index in first..first + run.clusters {
            let bit = 1 << (index % 8);
            if used {
                self.bitmap[index as usize / 8] |= bit;
            } else {
                self.bitmap[index as usize / 8] &= !bit;
            }
        }

        // Rewrite the bitmap sectors the run touches.
        let cluster_bytes = self.cluster_bytes() as usize;
        let first_sector = first as usize / 8 / SECTOR;
        let last_sector = (first + run.clusters - 1) as usize / 8 / SECTOR;
        for sector in first_sector..=last_sector {
            let start = sector * SECTOR;
            let mut data = vec![0u8; SECTOR];
            let end = (start + SECTOR).min(self.bitmap.len());
            data[..end - start].copy_from_slice(&self.bitmap[start..end]);
            let cluster = self.bitmap_clusters[start / cluster_bytes];
            let lba = self.cluster_lba(cluster) + (start % cluster_bytes / SECTOR) as u64;
            self.write(device, lba, &data)?;
        }
        Ok(())
    }

    /// Chooses free clusters for a file: one run if any is long enough,
    /// otherwise the first free pieces that add up. The caller has checked
    /// that enough clusters are free.
    fn find_runs(&self, needed: u32) -> Vec<Run> {
        let mut free_runs = Vec::new();
        let mut index = 0;
        while index < self.cluster_count {
            if self.is_used(index) {
                index += 1;
                continue;
            }
            let start = index;
            while index < self.cluster_count && !self.is_used(index) {
                index += 1;
            }
            let run = Run {
                first: start + FIRST_CLUSTER,
                clusters: index - start,
            };
            if run.clusters >= needed {
                return vec![Run {
                    first: run.first,
                    clusters: needed,
                }];
            }
            free_runs.push(run);
        }

        let mut remaining = needed;
        let mut runs = Vec::new();
        for run in free_runs {
            let take = run.clusters.min(remaining);
            runs.push(Run {
                first: run.first,
                clusters: take,
            });
            remaining -= take;
            if remaining == 0 {
                break;
            }
        }
        runs
    }

    fn set_dirty(&self, device: &mut dyn BlockDevice, dirty: bool) -> Result<(), ExfatError> {
        let mut boot = read_sectors(device, self.region.start_lba, 1)?;
        let mut flags =
            u16::from_le_bytes([boot[VOLUME_FLAGS_OFFSET], boot[VOLUME_FLAGS_OFFSET + 1]]);
        if dirty {
            flags |= VOLUME_DIRTY;
        } else {
            flags &= !VOLUME_DIRTY;
        }
        boot[VOLUME_FLAGS_OFFSET..VOLUME_FLAGS_OFFSET + 2].copy_from_slice(&flags.to_le_bytes());
        self.write(device, self.region.start_lba, &boot)?;
        if dirty {
            device.flush()?;
        }
        Ok(())
    }
}

/// Checks a file name against exFAT's rules and returns it as UTF-16.
fn validate_name(name: &str) -> Result<Vec<u16>, ExfatError> {
    let units: Vec<u16> = name.encode_utf16().collect();
    let forbidden = |unit: &u16| {
        *unit < 0x20
            || matches!(
                char::from_u32(u32::from(*unit)),
                Some('"' | '*' | '/' | ':' | '<' | '>' | '?' | '\\' | '|')
            )
    };
    if units.is_empty()
        || units.len() > MAX_NAME_UNITS
        || units.iter().any(forbidden)
        || name.ends_with([' ', '.'])
    {
        return Err(ExfatError::NameInvalid(name.to_string()));
    }
    Ok(units)
}

/// Checks that `name` can be used as a file name on an exFAT volume.
pub fn check_name(name: &str) -> Result<(), ExfatError> {
    validate_name(name).map(drop)
}

/// Groups clusters into runs of consecutive numbers.
fn to_runs(clusters: &[u32]) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    for &cluster in clusters {
        match runs.last_mut() {
            Some(run) if run.first + run.clusters == cluster => run.clusters += 1,
            _ => runs.push(Run {
                first: cluster,
                clusters: 1,
            }),
        }
    }
    runs
}

/// Finds room for `entries` consecutive entries in a folder: a stretch of
/// deleted entries, or the unused space after the last entry.
fn free_folder_slot(root: &[u8], entries: usize) -> Option<usize> {
    let mut run_start = 0;
    let mut run_len = 0;
    for (index, entry) in root.as_chunks::<ENTRY_LEN>().0.iter().enumerate() {
        if entry[0] == 0 {
            // Everything from here to the end of the folder is unused.
            let start = if run_len > 0 { run_start } else { index };
            let available = root.len() / ENTRY_LEN - start;
            return (available >= entries).then_some(start * ENTRY_LEN);
        }
        if entry[0] & ENTRY_IN_USE == 0 {
            if run_len == 0 {
                run_start = index;
            }
            run_len += 1;
            if run_len == entries {
                return Some(run_start * ENTRY_LEN);
            }
        } else {
            run_len = 0;
        }
    }
    None
}

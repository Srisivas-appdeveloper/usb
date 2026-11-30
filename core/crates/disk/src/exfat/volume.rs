//! Reading and changing an existing exFAT volume: its top folder and the
//! folders directly inside it. Which of them a call works in is given by
//! name; `None` is the top folder. Nothing deeper is ever opened.
//!
//! Adding a large file is split in two so the caller can stream the data
//! with its own progress reporting and retries:
//!
//! 1. [`Volume::allocate`] picks free clusters and checks that the folder
//!    can take the file. Nothing on the drive changes.
//! 2. The caller writes the data to [`Volume::extents`].
//! 3. [`Volume::commit`] records the file: allocation bitmap first, the
//!    folder entry last.
//!
//! Until the last step the volume is exactly as it was, so an interrupted
//! copy leaves no half-written file behind.

use std::cell::Cell;

use bootpilot_usbio::BlockDevice;

use super::check::{Checked, Progress};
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
/// Set, together with the in-use bit, in the type of every entry that
/// continues a file's first entry.
const ENTRY_SECONDARY: u8 = 0xC0;
const FLAG_ALLOCATION_POSSIBLE: u8 = 0x01;
const FLAG_NO_FAT_CHAIN: u8 = 0x02;
/// Bit of the boot sector's volume flags that marks a change in progress.
const VOLUME_DIRTY: u16 = 0x0002;
const VOLUME_FLAGS_OFFSET: usize = 106;
/// Upper bound on the size of a folder that is read into memory, and that
/// a folder is grown to: room for some 80,000 files. A folder of one
/// cluster is always read, whatever the cluster size.
pub const MAX_FOLDER_BYTES: u64 = 8 << 20;

/// A file or folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileInfo {
    pub name: String,
    /// The length of a file; the space a folder's own entries take.
    pub size: u64,
    pub is_directory: bool,
}

/// A run of consecutive clusters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Run {
    pub(super) first: u32,
    pub(super) clusters: u32,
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
    folder: Option<String>,
    name: Vec<u16>,
    size: u64,
    runs: Vec<Run>,
}

#[derive(Debug, Clone)]
pub(super) struct Found {
    pub(super) info: FileInfo,
    /// The name as it is stored.
    pub(super) units: Vec<u16>,
    /// The hash of the name that is stored with it.
    pub(super) name_hash: u16,
    /// The flags of the stream entry.
    pub(super) flags: u8,
    /// How much of the file has been written; the rest reads as zeros.
    pub(super) valid_size: u64,
    folder_offset: usize,
    pub(super) entries: usize,
    pub(super) first_cluster: u32,
    pub(super) contiguous: bool,
}

/// A folder as read from the drive.
struct Dir {
    clusters: Vec<u32>,
    data: Vec<u8>,
    /// The folder's own entry in the top folder; `None` for the top
    /// folder itself.
    link: Option<Found>,
}

pub struct Volume {
    pub(super) region: Region,
    pub(super) fat_offset: u64,
    pub(super) heap_offset: u64,
    pub(super) cluster_sectors: u64,
    pub(super) cluster_count: u32,
    /// Clusters of the top folder, in order.
    pub(super) root_clusters: Vec<u32>,
    pub(super) bitmap_clusters: Vec<u32>,
    pub(super) upcase_clusters: Vec<u32>,
    /// Whether the whole volume has been examined and found consistent
    /// since it was opened or last changed. Nothing is written before.
    sound: Cell<Option<Checked>>,
    /// What the volume's boot region and its own files say that the
    /// specification does not allow, if anything. The volume can be read
    /// all the same, and is not written to.
    pub(super) fault: Option<String>,
    /// Set while a change is under way. A change that did not reach its
    /// end leaves the volume to be examined again.
    changing: Cell<bool>,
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
            upcase_clusters: Vec::new(),
            sound: Cell::new(None),
            changing: Cell::new(false),
            fault: None,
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

        // The rest of what the boot sector must say. None of it keeps the
        // volume from being read.
        let volume_length = u64::from_le_bytes([
            boot[72], boot[73], boot[74], boot[75], boot[76], boot[77], boot[78], boot[79],
        ]);
        let fat_length = u64::from(field(84));
        volume.fault = [
            (
                boot[0..3] != [0xEB, 0x76, 0x90],
                "its first bytes are not those of exFAT",
            ),
            (
                boot[11..64].iter().any(|&byte| byte != 0),
                "bytes that must be zero are not",
            ),
            (
                volume_length > region.sectors,
                "it says the volume is longer than its partition",
            ),
            (
                volume_length < heap_end,
                "it says the volume ends before its clusters do",
            ),
            (boot[110] != 1, "it does not have exactly one FAT"),
            (
                fat_length < fat_sectors || volume.fat_offset + fat_length > volume.heap_offset,
                "the length it gives for the FAT is impossible",
            ),
            (boot[104..106] != [0, 1], "it is not of exFAT version 1.0"),
            (boot[106] & 1 != 0, "it says a second FAT is in use"),
            (
                boot[112] > 100 && boot[112] != 0xFF,
                "it says more than all of the volume is in use",
            ),
            (
                volume.cluster_count > 0xFFFF_FFF5,
                "it has more clusters than exFAT allows",
            ),
        ]
        .into_iter()
        .find(|(wrong, _)| *wrong)
        .map(|(_, what)| format!("the boot sector is not as exFAT requires: {what}"));
        // The sector after the boot sectors repeats their checksum from
        // end to end; its first copy was compared above.
        volume.note_fault(
            boot[11 * SECTOR..12 * SECTOR]
                .as_chunks::<4>()
                .0
                .iter()
                .any(|copy| u32::from_le_bytes(*copy) != stored),
            "the copies of the boot region's checksum differ",
        );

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
        volume.note_fault(
            bitmap_len != bitmap_needed,
            "the allocation bitmap is longer than the volume has clusters for",
        );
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
        volume.note_fault(
            !upcase_len.is_multiple_of(2),
            "the up-case table has half a character at its end",
        );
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
        volume.upcase_clusters = upcase_clusters;
        volume.system_clusters = [
            volume.root_clusters.as_slice(),
            volume.bitmap_clusters.as_slice(),
            volume.upcase_clusters.as_slice(),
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

    /// Remembers the first thing found wrong that does not keep the
    /// volume from being read.
    fn note_fault(&mut self, wrong: bool, what: &str) {
        if wrong && self.fault.is_none() {
            self.fault = Some(what.to_string());
        }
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

    /// How much of the volume its own structures take: the top folder, the
    /// allocation bitmap and the up-case table.
    pub fn system_bytes(&self) -> u64 {
        self.system_clusters.len() as u64 * self.cluster_bytes()
    }

    /// The space a file of `size` bytes takes on this volume.
    pub fn allocated_bytes(&self, size: u64) -> u64 {
        size.div_ceil(self.cluster_bytes())
            .saturating_mul(self.cluster_bytes())
    }

    /// Lists a folder.
    pub fn list(
        &self,
        device: &mut dyn BlockDevice,
        folder: Option<&str>,
    ) -> Result<Vec<FileInfo>, ExfatError> {
        let dir = self.dir(device, folder)?;
        Ok(self
            .scan(&dir.data)?
            .into_iter()
            .map(|found| found.info)
            .collect())
    }

    /// Looks one name up in a folder.
    pub fn find(
        &self,
        device: &mut dyn BlockDevice,
        folder: Option<&str>,
        name: &str,
    ) -> Result<Option<FileInfo>, ExfatError> {
        let dir = self.dir(device, folder)?;
        Ok(self.lookup(&dir, name)?.map(|found| found.info))
    }

    /// Reserves space for a new file of `size` bytes called `name` in a
    /// folder. Nothing is written; the reservation exists only in the
    /// returned value.
    pub fn allocate(
        &self,
        device: &mut dyn BlockDevice,
        folder: Option<&str>,
        name: &str,
        size: u64,
    ) -> Result<Allocation, ExfatError> {
        self.require_sound(device)?;
        let units = validate_name(name)?;
        if size == 0 {
            return Err(ExfatError::EmptyFile);
        }
        let dir = self.dir_to_change(device, folder)?;
        if self.lookup(&dir, name)?.is_some() {
            return Err(ExfatError::NameExists(name.to_string()));
        }
        // A folder with no room for the entries is grown by one cluster
        // when the file is recorded.
        let growth = self.growth_needed(&dir, entry_count(&units))?;
        let runs = self.reserve(size, growth)?;
        Ok(Allocation {
            folder: folder.map(str::to_string),
            name: units,
            size,
            runs,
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
        self.require_sound(device)?;
        let mut dir = self.dir_to_change(device, allocation.folder.as_deref())?;
        self.set_dirty(device, true)?;
        self.record_runs(device, &allocation.runs)?;
        let set = self.build_entry_set(
            &allocation.name,
            ATTRIBUTE_ARCHIVE,
            &allocation.runs,
            allocation.size,
            modified_unix_seconds,
        );
        let offset = self.slot(device, &mut dir, set.len() / ENTRY_LEN)?;
        self.write_folder(device, &dir.clusters, offset, &set)?;
        self.set_dirty(device, false)?;
        device.flush()?;
        Ok(())
    }

    /// Removes the file called `name` from a folder and frees its
    /// clusters.
    pub fn delete(
        &mut self,
        device: &mut dyn BlockDevice,
        folder: Option<&str>,
        name: &str,
    ) -> Result<(), ExfatError> {
        self.require_sound(device)?;
        let dir = self.dir_to_change(device, folder)?;
        let found = self
            .lookup(&dir, name)?
            .ok_or_else(|| ExfatError::NotFound(name.to_string()))?;
        if found.info.is_directory {
            return Err(ExfatError::NotAFile(name.to_string()));
        }
        let runs = self.file_runs(device, &found)?;
        self.check_apart(&runs, &dir, name)?;

        self.set_dirty(device, true)?;
        // The entry goes first: a file that is still listed must never
        // point at clusters that have been handed back.
        self.clear_entries(device, &dir, &found)?;
        self.release_runs(device, &runs, found.contiguous)?;
        self.set_dirty(device, false)?;
        device.flush()?;
        Ok(())
    }

    /// Creates an empty folder called `name` in the top folder.
    pub fn create_folder(
        &mut self,
        device: &mut dyn BlockDevice,
        name: &str,
        modified_unix_seconds: u64,
    ) -> Result<(), ExfatError> {
        self.require_sound(device)?;
        let units = validate_name(name)?;
        let mut top = self.dir_to_change(device, None)?;
        if self.lookup(&top, name)?.is_some() {
            return Err(ExfatError::NameExists(name.to_string()));
        }
        let growth = self.growth_needed(&top, entry_count(&units))?;
        let runs = self.reserve(self.cluster_bytes(), growth)?;

        self.set_dirty(device, true)?;
        // A folder's unused entries are zeros, which also end its listing.
        self.mark(device, runs[0], true)?;
        self.write(
            device,
            self.cluster_lba(runs[0].first),
            &vec![0u8; self.cluster_bytes() as usize],
        )?;
        let set = self.build_entry_set(
            &units,
            ATTRIBUTE_DIRECTORY,
            &runs,
            self.cluster_bytes(),
            modified_unix_seconds,
        );
        let offset = self.slot(device, &mut top, set.len() / ENTRY_LEN)?;
        self.write_folder(device, &top.clusters, offset, &set)?;
        self.set_dirty(device, false)?;
        device.flush()?;
        Ok(())
    }

    /// Reads a whole file of at most `limit` bytes.
    pub fn read_file(
        &self,
        device: &mut dyn BlockDevice,
        folder: Option<&str>,
        name: &str,
        limit: u64,
    ) -> Result<Vec<u8>, ExfatError> {
        let dir = self.dir(device, folder)?;
        let found = self
            .lookup(&dir, name)?
            .ok_or_else(|| ExfatError::NotFound(name.to_string()))?;
        if found.info.is_directory {
            return Err(ExfatError::NotAFile(name.to_string()));
        }
        if found.info.size > limit {
            return Err(ExfatError::TooLarge {
                name: name.to_string(),
                size: found.info.size,
                limit,
            });
        }
        let mut data = Vec::new();
        for run in self.file_runs(device, &found)? {
            data.extend(read_sectors(
                device,
                self.cluster_lba(run.first),
                u64::from(run.clusters) * self.cluster_sectors,
            )?);
        }
        if (data.len() as u64) < found.info.size {
            return Err(ExfatError::Corrupt(format!(
                "{name} has fewer clusters than its size needs"
            )));
        }
        data.truncate(found.info.size as usize);
        // What lies past the valid length was never written.
        let valid = found.valid_size.min(found.info.size) as usize;
        data[valid..].fill(0);
        Ok(data)
    }

    /// Writes a small file in one go, replacing a file of that name if
    /// there is one. The new contents are complete on the drive before
    /// the folder points at them; the old ones are freed after that.
    pub fn write_file(
        &mut self,
        device: &mut dyn BlockDevice,
        folder: Option<&str>,
        name: &str,
        data: &[u8],
        modified_unix_seconds: u64,
    ) -> Result<(), ExfatError> {
        self.require_sound(device)?;
        let units = validate_name(name)?;
        if data.is_empty() {
            return Err(ExfatError::EmptyFile);
        }
        let mut dir = self.dir_to_change(device, folder)?;
        let existing = self.lookup(&dir, name)?;
        if existing.as_ref().is_some_and(|old| old.info.is_directory) {
            return Err(ExfatError::NotAFile(name.to_string()));
        }
        let old_runs = match &existing {
            Some(old) => self.file_runs(device, old)?,
            None => Vec::new(),
        };
        self.check_apart(&old_runs, &dir, name)?;
        // The new entries take the place of the old, which a name that
        // differs only in case allows: it needs as many. A file recorded
        // with more or fewer than its name needs is not written over.
        if existing
            .as_ref()
            .is_some_and(|old| old.entries != entry_count(&units))
        {
            return Err(ExfatError::Corrupt(format!(
                "{name} is recorded with entries its name does not account for"
            )));
        }
        let growth = existing.is_none() && self.growth_needed(&dir, entry_count(&units))?;
        let runs = self.reserve(data.len() as u64, growth)?;

        let mut written = 0;
        for run in &runs {
            let room = run.clusters as usize * self.cluster_bytes() as usize;
            let mut chunk = vec![0u8; room];
            let len = room.min(data.len() - written);
            chunk[..len].copy_from_slice(&data[written..written + len]);
            self.write(device, self.cluster_lba(run.first), &chunk)?;
            written += len;
        }

        self.set_dirty(device, true)?;
        self.record_runs(device, &runs)?;
        let set = self.build_entry_set(
            &units,
            ATTRIBUTE_ARCHIVE,
            &runs,
            data.len() as u64,
            modified_unix_seconds,
        );
        let offset = match &existing {
            Some(old) => old.folder_offset,
            None => self.slot(device, &mut dir, set.len() / ENTRY_LEN)?,
        };
        self.write_folder(device, &dir.clusters, offset, &set)?;
        if let Some(old) = &existing {
            self.release_runs(device, &old_runs, old.contiguous)?;
        }
        self.set_dirty(device, false)?;
        device.flush()?;
        Ok(())
    }

    /// Moves the file called `name` from the top folder into `folder`.
    /// Only its entries move; its data stays where it is.
    pub fn move_into(
        &mut self,
        device: &mut dyn BlockDevice,
        name: &str,
        folder: &str,
    ) -> Result<(), ExfatError> {
        self.require_sound(device)?;
        let top = self.dir_to_change(device, None)?;
        let found = self
            .lookup(&top, name)?
            .ok_or_else(|| ExfatError::NotFound(name.to_string()))?;
        if found.info.is_directory {
            return Err(ExfatError::NotAFile(name.to_string()));
        }
        let mut target = self.dir_to_change(device, Some(folder))?;
        if self.lookup(&target, name)?.is_some() {
            return Err(ExfatError::NameExists(name.to_string()));
        }
        if self.growth_needed(&target, found.entries)? {
            self.reserve(0, true)?;
        }
        let set = top.data[found.folder_offset..][..found.entries * ENTRY_LEN].to_vec();

        self.set_dirty(device, true)?;
        // The new entries go first: for a moment the file is listed
        // twice, never not at all.
        let offset = self.slot(device, &mut target, found.entries)?;
        self.write_folder(device, &target.clusters, offset, &set)?;
        self.clear_entries(device, &top, &found)?;
        self.set_dirty(device, false)?;
        device.flush()?;
        Ok(())
    }

    // --- Folders -------------------------------------------------------

    /// Reads the top folder, or the folder called `name` inside it.
    fn dir(&self, device: &mut dyn BlockDevice, folder: Option<&str>) -> Result<Dir, ExfatError> {
        let top = Dir {
            data: self.read_clusters(device, &self.root_clusters)?,
            clusters: self.root_clusters.clone(),
            link: None,
        };
        let Some(name) = folder else {
            return Ok(top);
        };
        let found = self
            .lookup(&top, name)?
            .ok_or_else(|| ExfatError::NotFound(name.to_string()))?;
        if !found.info.is_directory {
            return Err(ExfatError::NotAFolder(name.to_string()));
        }
        // What the entry says about the folder comes from the drive.
        let size = found.info.size;
        if size == 0 || !size.is_multiple_of(self.cluster_bytes()) {
            return Err(ExfatError::Corrupt(format!(
                "the folder {name} has an impossible size"
            )));
        }
        if size > MAX_FOLDER_BYTES.max(self.cluster_bytes()) {
            return Err(ExfatError::TooLarge {
                name: name.to_string(),
                size,
                limit: MAX_FOLDER_BYTES,
            });
        }
        let runs = self.file_runs(device, &found)?;
        let clusters: Vec<u32> = runs
            .iter()
            .flat_map(|run| run.first..run.first + run.clusters)
            .collect();
        if (clusters.len() as u64) < size / self.cluster_bytes() {
            return Err(ExfatError::Corrupt(format!(
                "the folder {name} has fewer clusters than its size needs"
            )));
        }
        // Entries are written into these clusters, so they must be the
        // folder's own and not space that a later file would be given.
        if clusters
            .iter()
            .any(|&cluster| !self.is_used(cluster - FIRST_CLUSTER))
        {
            return Err(ExfatError::Corrupt(format!(
                "the folder {name} lies in clusters that are marked as free"
            )));
        }
        Ok(Dir {
            data: self.read_clusters(device, &clusters)?,
            clusters,
            link: Some(found),
        })
    }

    /// Checks, without writing, that the volume is consistent and that
    /// the top folder (`None`) or a folder in it is fit to be changed. An
    /// operation on a folder that passes is not refused for the state of
    /// the volume later.
    pub fn check_changeable(
        &self,
        device: &mut dyn BlockDevice,
        folder: Option<&str>,
    ) -> Result<(), ExfatError> {
        self.require_sound(device)?;
        self.dir_to_change(device, folder).map(drop)
    }

    /// Reads a folder that is about to be changed, and makes sure that
    /// nothing follows the entry that ends it. New entries are written
    /// where a folder ends; what lay beyond would become part of the
    /// folder again, whatever it is.
    fn dir_to_change(
        &self,
        device: &mut dyn BlockDevice,
        folder: Option<&str>,
    ) -> Result<Dir, ExfatError> {
        let dir = self.dir(device, folder)?;
        let entries = dir.data.as_chunks::<ENTRY_LEN>().0;
        if let Some(end) = entries.iter().position(|entry| entry[0] == 0) {
            if entries[end..].iter().any(|entry| entry[0] != 0) {
                return Err(ExfatError::Damaged(format!(
                    "{} has entries after the one that ends it",
                    folder.map_or("the top folder".to_string(), |name| format!(
                        "the folder {name}"
                    ))
                )));
            }
        }
        Ok(dir)
    }

    /// Finds `name` in a folder, the way exFAT compares names.
    fn lookup(&self, dir: &Dir, name: &str) -> Result<Option<Found>, ExfatError> {
        let wanted = self.fold_case(&name.encode_utf16().collect::<Vec<_>>());
        Ok(self.scan(&dir.data)?.into_iter().find(|found| {
            self.fold_case(&found.info.name.encode_utf16().collect::<Vec<_>>()) == wanted
        }))
    }

    /// Whether a folder has to grow by a cluster to take `entries` more
    /// entries. Fails if it has to and may not.
    fn growth_needed(&self, dir: &Dir, entries: usize) -> Result<bool, ExfatError> {
        if free_folder_slot(&dir.data, entries).is_some() {
            return Ok(false);
        }
        if dir.data.len() as u64 + self.cluster_bytes() > MAX_FOLDER_BYTES {
            return Err(ExfatError::DirectoryFull);
        }
        Ok(true)
    }

    /// Picks free clusters for `size` bytes, after checking that they and
    /// one more, if `spare` is set, are free.
    fn reserve(&self, size: u64, spare: bool) -> Result<Vec<Run>, ExfatError> {
        // Compared in clusters: a size near the top of the range would
        // overflow if it were rounded up in bytes.
        let needed = size.div_ceil(self.cluster_bytes());
        let free = self.free_bytes();
        if needed.saturating_add(u64::from(spare)) > free / self.cluster_bytes() {
            return Err(ExfatError::NoSpace {
                needed: size.saturating_add(u64::from(spare) * self.cluster_bytes()),
                free,
            });
        }
        Ok(self.find_runs(needed as u32))
    }

    /// Where `entries` new entries go in a folder, growing it by a cluster
    /// if it has no room.
    fn slot(
        &mut self,
        device: &mut dyn BlockDevice,
        dir: &mut Dir,
        entries: usize,
    ) -> Result<usize, ExfatError> {
        if let Some(offset) = free_folder_slot(&dir.data, entries) {
            return Ok(offset);
        }
        self.grow(device, dir)?;
        free_folder_slot(&dir.data, entries).ok_or(ExfatError::DirectoryFull)
    }

    /// Adds one empty cluster to the end of a folder.
    fn grow(&mut self, device: &mut dyn BlockDevice, dir: &mut Dir) -> Result<(), ExfatError> {
        let cluster_bytes = self.cluster_bytes();
        if dir.data.len() as u64 + cluster_bytes > MAX_FOLDER_BYTES {
            return Err(ExfatError::DirectoryFull);
        }
        let new = self.reserve(cluster_bytes, false)?[0];
        let last = *dir.clusters.last().expect("a folder has a cluster");
        self.mark(device, new, true)?;
        self.write(
            device,
            self.cluster_lba(new.first),
            &vec![0u8; cluster_bytes as usize],
        )?;

        let append = [(last, new.first), (new.first, FAT_END_OF_CHAIN)];
        match dir.link.as_mut() {
            None => {
                self.write_fat(device, &append)?;
                self.root_clusters.push(new.first);
                let at = self
                    .system_clusters
                    .partition_point(|&cluster| cluster < new.first);
                self.system_clusters.insert(at, new.first);
            }
            Some(link) => {
                let adjacent = link.contiguous && last + 1 == new.first;
                if !adjacent {
                    // From here on the FAT holds the folder together. Its
                    // clusters so far may never have been entered there.
                    let mut links: Vec<(u32, u32)> = if link.contiguous {
                        dir.clusters
                            .windows(2)
                            .map(|pair| (pair[0], pair[1]))
                            .collect()
                    } else {
                        Vec::new()
                    };
                    links.extend(append);
                    self.write_fat(device, &links)?;
                    link.contiguous = false;
                }
                link.info.size += cluster_bytes;

                // The folder's entry says how large it is.
                let top = self.read_clusters(device, &self.root_clusters)?;
                let mut set = top[link.folder_offset..][..link.entries * ENTRY_LEN].to_vec();
                let stream = &mut set[ENTRY_LEN..2 * ENTRY_LEN];
                if !link.contiguous {
                    stream[1] &= !FLAG_NO_FAT_CHAIN;
                }
                stream[8..16].copy_from_slice(&link.info.size.to_le_bytes());
                stream[24..32].copy_from_slice(&link.info.size.to_le_bytes());
                let checksum = entry_set_checksum(&set);
                set[2..4].copy_from_slice(&checksum.to_le_bytes());
                self.write_folder(device, &self.root_clusters, link.folder_offset, &set)?;
            }
        }
        dir.clusters.push(new.first);
        dir.data.resize(dir.data.len() + cluster_bytes as usize, 0);
        Ok(())
    }

    /// The clusters an entry says its file or folder has, after checking
    /// them: what the entry says comes from the drive.
    fn file_runs(
        &self,
        device: &mut dyn BlockDevice,
        found: &Found,
    ) -> Result<Vec<Run>, ExfatError> {
        let name = &found.info.name;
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
        Ok(runs)
    }

    /// Checks that a file about to be freed claims none of the clusters of
    /// the folder it is in, and only clusters that are marked as in use.
    /// Freeing the folder's would hand its entries to the next file
    /// written; clusters marked as free may be the very ones the file's
    /// new contents were just given.
    fn check_apart(&self, runs: &[Run], dir: &Dir, name: &str) -> Result<(), ExfatError> {
        let free = runs
            .iter()
            .flat_map(|run| run.first..run.first + run.clusters)
            .any(|cluster| !self.is_used(cluster - FIRST_CLUSTER));
        if free {
            return Err(ExfatError::Corrupt(format!(
                "{name} is recorded with clusters that are marked as free"
            )));
        }
        let shared = dir.clusters.iter().any(|&cluster| {
            runs.iter()
                .any(|run| cluster >= run.first && cluster - run.first < run.clusters)
        });
        if shared {
            return Err(ExfatError::Corrupt(format!(
                "{name} is recorded with clusters that belong to its folder"
            )));
        }
        Ok(())
    }

    /// Marks a file's entries as deleted.
    fn clear_entries(
        &self,
        device: &mut dyn BlockDevice,
        dir: &Dir,
        found: &Found,
    ) -> Result<(), ExfatError> {
        let mut entries = dir.data[found.folder_offset..][..found.entries * ENTRY_LEN].to_vec();
        for entry in entries.as_chunks_mut::<ENTRY_LEN>().0 {
            entry[0] &= !ENTRY_IN_USE;
        }
        self.write_folder(device, &dir.clusters, found.folder_offset, &entries)
    }

    /// Records runs as in use: in the FAT if they are several pieces, and
    /// in the allocation bitmap.
    fn record_runs(
        &mut self,
        device: &mut dyn BlockDevice,
        runs: &[Run],
    ) -> Result<(), ExfatError> {
        if runs.len() > 1 {
            // A file in several pieces is held together by the FAT.
            let clusters: Vec<u32> = runs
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
        for run in runs {
            self.mark(device, *run, true)?;
        }
        Ok(())
    }

    /// Hands runs back: clears their FAT entries if they had any, and
    /// their bits in the allocation bitmap.
    fn release_runs(
        &mut self,
        device: &mut dyn BlockDevice,
        runs: &[Run],
        contiguous: bool,
    ) -> Result<(), ExfatError> {
        if !contiguous {
            let links: Vec<(u32, u32)> = runs
                .iter()
                .flat_map(|run| run.first..run.first + run.clusters)
                .map(|cluster| (cluster, 0))
                .collect();
            self.write_fat(device, &links)?;
        }
        for run in runs {
            self.mark(device, *run, false)?;
        }
        Ok(())
    }

    // --- Folder entries ------------------------------------------------

    /// Finds the files and folders among raw folder entries.
    pub(super) fn scan(&self, root: &[u8]) -> Result<Vec<Found>, ExfatError> {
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
            // Everything after the first entry belongs to it. A count that
            // reaches into the next file's entries would have that file
            // deleted or overwritten along with this one.
            if set[ENTRY_LEN..]
                .as_chunks::<ENTRY_LEN>()
                .0
                .iter()
                .any(|entry| entry[0] & ENTRY_SECONDARY != ENTRY_SECONDARY)
            {
                return Err(ExfatError::Corrupt(
                    "a file's entries include one that is not part of a file".into(),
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
            // The name fills its entries from the front; what is left of
            // the last one is zeros, and the name itself has none.
            if name_length == 0
                || units.len() < name_length
                || units[name_length..].iter().any(|&unit| unit != 0)
                || units[..name_length].contains(&0)
            {
                return Err(ExfatError::Corrupt(
                    "a file's name is not as long as its entry says".into(),
                ));
            }
            units.truncate(name_length);

            found.push(Found {
                name_hash: u16::from_le_bytes([stream[4], stream[5]]),
                flags: stream[1],
                info: FileInfo {
                    name: String::from_utf16_lossy(&units),
                    size: u64::from_le_bytes([
                        stream[24], stream[25], stream[26], stream[27], stream[28], stream[29],
                        stream[30], stream[31],
                    ]),
                    is_directory: u16::from_le_bytes([entry[4], entry[5]]) & ATTRIBUTE_DIRECTORY
                        != 0,
                },
                valid_size: u64::from_le_bytes([
                    stream[8], stream[9], stream[10], stream[11], stream[12], stream[13],
                    stream[14], stream[15],
                ]),
                folder_offset: offset,
                entries,
                first_cluster: u32::from_le_bytes([stream[20], stream[21], stream[22], stream[23]]),
                contiguous: stream[1] & FLAG_NO_FAT_CHAIN != 0,
                units,
            });
            offset += entries * ENTRY_LEN;
        }
        Ok(found)
    }

    /// The entries of a file or folder of `size` bytes in `runs`.
    fn build_entry_set(
        &self,
        name: &[u16],
        attributes: u16,
        runs: &[Run],
        size: u64,
        modified_unix_seconds: u64,
    ) -> Vec<u8> {
        let contiguous = runs.len() == 1;
        let name_entries = name.len().div_ceil(NAME_UNITS_PER_ENTRY);
        let mut set = vec![0u8; (2 + name_entries) * ENTRY_LEN];
        let (stamp, centiseconds) = timestamp(modified_unix_seconds);

        set[0] = ENTRY_FILE;
        set[1] = (1 + name_entries) as u8;
        set[4..6].copy_from_slice(&attributes.to_le_bytes());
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
        stream[8..16].copy_from_slice(&size.to_le_bytes());
        stream[20..24].copy_from_slice(&runs[0].first.to_le_bytes());
        stream[24..32].copy_from_slice(&size.to_le_bytes());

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

    pub(super) fn name_hash(&self, units: &[u16]) -> u16 {
        self.fold_case(units)
            .iter()
            .flat_map(|unit| unit.to_le_bytes())
            .fold(0u16, |hash, byte| {
                hash.rotate_right(1).wrapping_add(u16::from(byte))
            })
    }

    /// Writes `data` into the folder in `clusters` at a byte offset.
    fn write_folder(
        &self,
        device: &mut dyn BlockDevice,
        clusters: &[u32],
        offset: usize,
        data: &[u8],
    ) -> Result<(), ExfatError> {
        let cluster_bytes = self.cluster_bytes() as usize;
        let mut written = 0;
        while written < data.len() {
            let position = offset + written;
            let cluster = clusters[position / cluster_bytes];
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
        // No path leads here without the examination; this makes sure
        // that none ever does.
        if self.sound.get().is_none() {
            return Err(ExfatError::Unchecked(
                "a write was attempted before the volume was examined".into(),
            ));
        }
        let sectors = (data.len() / SECTOR) as u64;
        let end = self.region.start_lba + self.region.sectors;
        if lba < self.region.start_lba || lba.checked_add(sectors).is_none_or(|last| last > end) {
            return Err(ExfatError::Corrupt(format!(
                "a write to sector {lba} would land outside the volume"
            )));
        }
        write_sectors(device, lba, data)
    }

    pub(super) fn cluster_lba(&self, cluster: u32) -> u64 {
        self.region.start_lba
            + self.heap_offset
            + u64::from(cluster - FIRST_CLUSTER) * self.cluster_sectors
    }

    pub(super) fn is_valid_cluster(&self, cluster: u32) -> bool {
        cluster >= FIRST_CLUSTER && cluster - FIRST_CLUSTER < self.cluster_count
    }

    /// Whether the cluster with this zero-based index is in use.
    pub(super) fn is_used(&self, index: u32) -> bool {
        self.bitmap[index as usize / 8] & (1 << (index % 8)) != 0
    }

    pub(super) fn read_clusters(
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
            let end = (start + SECTOR).min(self.bitmap.len());
            let cluster = self.bitmap_clusters[start / cluster_bytes];
            let lba = self.cluster_lba(cluster) + (start % cluster_bytes / SECTOR) as u64;
            // What follows the last cluster's bit in the sector is not
            // the bitmap's and stays as it is.
            let mut data = read_sectors(device, lba, 1)?;
            data[..end - start].copy_from_slice(&self.bitmap[start..end]);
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

    /// Examines the whole volume unless that has been done since it was
    /// opened or last changed. Every operation that leads to a write
    /// starts here; an inconsistent volume stops it before anything is
    /// written.
    fn require_sound(&self, device: &mut dyn BlockDevice) -> Result<(), ExfatError> {
        self.check(device, &mut |_| {}).map(drop)
    }

    /// Examines the whole volume like [`Volume::verify`], unless that has
    /// been done since it was opened or a change to it was left
    /// unfinished; then it answers with what was found that time. Passing
    /// is what allows the volume to be written to.
    pub fn check(
        &self,
        device: &mut dyn BlockDevice,
        watch: &mut dyn FnMut(Progress),
    ) -> Result<Checked, ExfatError> {
        if self.changing.get() {
            self.sound.set(None);
        }
        if let Some(checked) = self.sound.get() {
            return Ok(checked);
        }
        let checked = self.verify(device, watch)?;
        self.sound.set(Some(checked));
        self.changing.set(false);
        Ok(checked)
    }

    fn set_dirty(&self, device: &mut dyn BlockDevice, dirty: bool) -> Result<(), ExfatError> {
        if dirty {
            self.changing.set(true);
        }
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
        } else {
            self.changing.set(false);
        }
        Ok(())
    }
}

/// Whether exFAT forbids this character in a name.
pub(super) fn forbidden_in_names(unit: &u16) -> bool {
    *unit < 0x20
        || matches!(
            char::from_u32(u32::from(*unit)),
            Some('"' | '*' | '/' | ':' | '<' | '>' | '?' | '\\' | '|')
        )
}

/// Checks a file name against exFAT's rules and returns it as UTF-16.
fn validate_name(name: &str) -> Result<Vec<u16>, ExfatError> {
    let units: Vec<u16> = name.encode_utf16().collect();
    if units.is_empty()
        || units.len() > MAX_NAME_UNITS
        || units.iter().any(forbidden_in_names)
        || name.ends_with([' ', '.'])
    {
        return Err(ExfatError::NameInvalid(name.to_string()));
    }
    Ok(units)
}

/// How many folder entries a file with this name takes.
fn entry_count(name: &[u16]) -> usize {
    2 + name.len().div_ceil(NAME_UNITS_PER_ENTRY)
}

/// Checks that `name` can be used as a file name on an exFAT volume.
pub fn check_name(name: &str) -> Result<(), ExfatError> {
    validate_name(name).map(drop)
}

/// Groups clusters into runs of consecutive numbers.
pub(super) fn to_runs(clusters: &[u32]) -> Vec<Run> {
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

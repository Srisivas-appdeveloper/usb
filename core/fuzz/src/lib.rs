//! What the fuzz targets share: a drive that lives in memory and objects to
//! being written where it should not be, a valid drive to damage, and a
//! reader that turns the fuzzer's bytes into damage and into operations.
//!
//! A drive is untrusted input. Whatever is on it, the code that reads it
//! must answer with a typed error or a result: it must not panic, must not
//! run without end, must not ask for absurd amounts of memory, and must not
//! write outside the partition it was given. The first three are caught by
//! the fuzzer itself (with `-timeout` and `-malloc_limit_mb`); the last by
//! [`Drive`], which panics on such a write.
//!
//! For operations that change a volume there is a stronger promise, kept
//! watch over by [`Watch`]: an operation is either refused, and then not
//! one sector was written, or it succeeds, and then
//!
//! * the volume was consistent before and is consistent after;
//! * every file and folder is where and what it was, except in the
//!   folders the operation is about;
//! * every sector that changed belongs to the allocation bitmap, the FAT,
//!   the top folder, one of those folders, or space that was free, and in
//!   the bitmap and the FAT only the entries of such clusters changed;
//! * with `BOOTPILOT_FUZZ_FSCK` set to the path of `fsck.exfat`, that
//!   program finds nothing wrong with the result.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use bootpilot_disk::exfat::{self, FormatOptions, Item, Kind, Region, Volume};
use bootpilot_disk::mbr;
use bootpilot_usbio::block::check_range;
use bootpilot_usbio::{BlockDevice, DeviceError, DeviceFacts};

pub const SECTOR: usize = 512;
/// Where the fuzzed volume starts: sector 2048, as on a Ventoy drive.
pub const DATA_START: u64 = 2048;
/// The fuzzed volume is 8 MiB with 4 KiB clusters.
pub const DATA_SECTORS: u64 = 16_384;
const CLUSTER_SECTORS: u32 = 8;
/// A Ventoy drive's EFI partition is always this long.
pub const EFI_SECTORS: u64 = 65_536;

/// Sector numbers are hashed by one multiplication: the drives are looked
/// into millions of times a minute and nobody chooses the keys.
#[derive(Default, Clone, Copy)]
pub struct SectorHasher(u64);

impl std::hash::Hasher for SectorHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = (self.0 << 8 | u64::from(byte)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        }
    }

    fn write_u64(&mut self, value: u64) {
        self.0 = value.wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(29);
    }
}

pub type Sectors = HashMap<u64, [u8; SECTOR], std::hash::BuildHasherDefault<SectorHasher>>;

/// A drive held in memory. Only sectors that differ from an immutable
/// base are stored, so a fresh drive per fuzz input costs nothing.
pub struct Drive {
    facts: DeviceFacts,
    base: Arc<Sectors>,
    changed: Sectors,
    /// The sectors that may be written. A write anywhere else is the bug
    /// this whole exercise looks for, and panics.
    writable: Option<Range<u64>>,
    /// How many times the code under test has written.
    writes: u64,
    /// Whether an operation has changed the volume since `fsck.exfat`
    /// last looked at it.
    unexamined: bool,
}

impl Drive {
    pub fn new(block_count: u64, base: Arc<Sectors>) -> Self {
        Drive {
            facts: DeviceFacts {
                vendor: "Fuzz".into(),
                product: "Drive".into(),
                block_size: SECTOR as u32,
                block_count,
                removable: true,
            },
            base,
            changed: Sectors::default(),
            writable: None,
            writes: 0,
            unexamined: false,
        }
    }

    /// From now on only `sectors` may be written.
    pub fn allow_writes(&mut self, sectors: Range<u64>) {
        self.writable = Some(sectors);
    }

    pub fn sector(&self, lba: u64) -> [u8; SECTOR] {
        self.changed
            .get(&lba)
            .or_else(|| self.base.get(&lba))
            .copied()
            .unwrap_or([0; SECTOR])
    }

    /// Changes a sector behind the back of the code under test.
    pub fn poke(&mut self, lba: u64, sector: [u8; SECTOR]) {
        if lba < self.facts.block_count {
            self.changed.insert(lba, sector);
        }
    }

    /// Writes a file's data, as the caller of the code under test does,
    /// without it counting as a write of that code.
    pub fn place(&mut self, lba: u64, data: &[u8]) {
        let writes = self.writes;
        self.write_blocks(lba, data).expect("in range");
        self.writes = writes;
    }

    /// The drive's contents as the base of later drives.
    fn freeze(self) -> Arc<Sectors> {
        let mut sectors = (*self.base).clone();
        sectors.extend(self.changed);
        Arc::new(sectors)
    }
}

impl BlockDevice for Drive {
    fn facts(&self) -> &DeviceFacts {
        &self.facts
    }

    fn read_blocks(&mut self, lba: u64, buf: &mut [u8]) -> Result<(), DeviceError> {
        check_range(&self.facts, lba, buf.len())?;
        for (index, chunk) in buf.chunks_mut(SECTOR).enumerate() {
            chunk.copy_from_slice(&self.sector(lba + index as u64));
        }
        Ok(())
    }

    fn write_blocks(&mut self, lba: u64, data: &[u8]) -> Result<(), DeviceError> {
        let blocks = check_range(&self.facts, lba, data.len())?;
        self.writes += 1;
        if let Some(writable) = &self.writable {
            assert!(
                lba >= writable.start && lba + blocks <= writable.end,
                "write to sectors {lba}..{} outside the partition {writable:?}",
                lba + blocks
            );
        }
        for (index, chunk) in data.chunks(SECTOR).enumerate() {
            let mut sector = [0u8; SECTOR];
            sector.copy_from_slice(chunk);
            self.changed.insert(lba + index as u64, sector);
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<(), DeviceError> {
        Ok(())
    }
}

/// Reads the fuzzer's bytes as numbers. When they run out, zeros follow.
pub struct Input<'a> {
    data: &'a [u8],
}

impl<'a> Input<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Input { data }
    }

    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    pub fn byte(&mut self) -> u8 {
        match self.data.split_first() {
            Some((&first, rest)) => {
                self.data = rest;
                first
            }
            None => 0,
        }
    }

    pub fn bytes(&mut self, len: usize) -> &'a [u8] {
        let (taken, rest) = self.data.split_at(len.min(self.data.len()));
        self.data = rest;
        taken
    }

    pub fn u32(&mut self) -> u32 {
        u32::from_le_bytes([self.byte(), self.byte(), self.byte(), self.byte()])
    }

    pub fn u64(&mut self) -> u64 {
        u64::from(self.u32()) | u64::from(self.u32()) << 32
    }

    pub fn rest(self) -> &'a [u8] {
        self.data
    }
}

/// The region of the fuzzed exFAT volume on every drive made here.
pub const DATA: Region = Region {
    start_lba: DATA_START,
    sectors: DATA_SECTORS,
};

/// The names of the files on the undamaged volume.
pub const FILES: [&str; 3] = ["a.iso", "c.iso", "d.iso"];

/// The folders on the undamaged volume: the images folder with one image
/// in it, and Ventoy's settings folder with a settings file.
pub const FOLDERS: [&str; 2] = ["BootPilot", "ventoy"];
pub const FILE_IN_FOLDER: &str = "f.iso";
pub const SETTINGS_FILE: &str = "ventoy.json";

fn fill(drive: &mut Drive, volume: &mut Volume, folder: Option<&str>, name: &str, bytes: u64) {
    let allocation = volume
        .allocate(drive, folder, name, bytes)
        .expect("room for the file");
    for extent in volume.extents(&allocation) {
        let data = vec![name.as_bytes()[0]; extent.sectors as usize * SECTOR];
        drive.write_blocks(extent.lba, &data).expect("in range");
    }
    volume
        .commit(drive, &allocation, 1_795_861_231)
        .expect("commit");
}

/// Formats the volume and puts three files on it, the last in two pieces,
/// with some 300 kB left free.
fn make_volume(drive: &mut Drive) {
    exfat::format(
        drive,
        DATA,
        &FormatOptions {
            label: "Ventoy".into(),
            cluster_sectors: CLUSTER_SECTORS,
            serial: 0x1234_5678,
        },
    )
    .expect("format");
    let mut volume = Volume::open(drive, DATA).expect("open");
    fill(drive, &mut volume, None, "a.iso", 40_000);
    fill(drive, &mut volume, None, "b.iso", 20_000);
    fill(drive, &mut volume, None, "e.iso", 300_000);
    let free = volume.free_bytes();
    fill(drive, &mut volume, None, "c.iso", free - 16_384);
    volume.delete(drive, None, "b.iso").expect("delete");
    // Fits neither in the gap b.iso left nor after c.iso: two pieces.
    fill(drive, &mut volume, None, "d.iso", 30_000);
    // Room for the files the targets add.
    volume.delete(drive, None, "e.iso").expect("delete");

    // The folders come last, so that the entries of the files above stay
    // where the seed inputs expect them.
    for folder in FOLDERS {
        volume
            .create_folder(drive, folder, 1_795_861_231)
            .expect("folder");
    }
    fill(drive, &mut volume, Some(FOLDERS[0]), FILE_IN_FOLDER, 10_000);
    volume
        .write_file(
            drive,
            Some(FOLDERS[1]),
            SETTINGS_FILE,
            br#"{ "control": [ { "VTOY_MENU_TIMEOUT": "5" } ] }"#,
            1_795_861_231,
        )
        .expect("settings");
}

/// A drive holding just the exFAT volume, with unused sectors around it.
pub fn plain_base() -> (u64, Arc<Sectors>) {
    let block_count = DATA_START + DATA_SECTORS + 2048;
    let mut drive = Drive::new(block_count, Arc::default());
    make_volume(&mut drive);
    (block_count, drive.freeze())
}

/// A drive laid out as Ventoy lays one out: the exFAT volume, then the
/// EFI partition with its label.
pub fn ventoy_base() -> (u64, Arc<Sectors>) {
    let efi_start = DATA_START + DATA_SECTORS;
    let block_count = efi_start + EFI_SECTORS;
    let mut drive = Drive::new(block_count, Arc::default());
    make_volume(&mut drive);

    let mut sector0 = [0u8; SECTOR];
    mbr::write_table(
        &mut sector0,
        &[
            mbr::Partition {
                bootable: true,
                kind: mbr::TYPE_NTFS_EXFAT,
                start_lba: DATA_START as u32,
                sectors: DATA_SECTORS as u32,
            },
            mbr::Partition {
                bootable: false,
                kind: mbr::TYPE_EFI_SYSTEM,
                start_lba: efi_start as u32,
                sectors: EFI_SECTORS as u32,
            },
        ],
    );
    drive.poke(0, sector0);
    let mut efi = [0u8; SECTOR];
    efi[43..50].copy_from_slice(b"VTOYEFI");
    efi[510..].copy_from_slice(&[0x55, 0xAA]);
    drive.poke(efi_start, efi);
    (block_count, drive.freeze())
}

fn u32_at(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}

/// Where the interesting parts of the undamaged volume are, in sectors
/// from its start.
pub struct Map {
    pub fat: u64,
    pub heap: u64,
    /// The top folder's only cluster, as a sector.
    pub root: u64,
}

impl Map {
    pub fn of(drive: &Drive) -> Self {
        let boot = drive.sector(DATA_START);
        let heap = u64::from(u32_at(&boot, 88));
        Map {
            fat: u64::from(u32_at(&boot, 80)),
            heap,
            root: heap + u64::from(u32_at(&boot, 96) - 2) * u64::from(CLUSTER_SECTORS),
        }
    }
}

/// Damages the volume as the input says, a few changes at a time. Half
/// of them are short runs of bytes anywhere in the boot region, the FAT,
/// or the start of the cluster heap (allocation bitmap, up-case table, top
/// folder). The other half aim at the numbers the driver acts on: the
/// layout in the boot sector, where a folder entry says its clusters are
/// and how many, the links of the FAT, the bits of the allocation bitmap.
pub fn damage(drive: &mut Drive, map: &Map, input: &mut Input) {
    /// Offsets in the boot sector: volume length, FAT offset and length,
    /// heap offset, cluster count, top folder, flags, sector and cluster
    /// size, number of FATs.
    const BOOT_FIELDS: [usize; 11] = [72, 80, 84, 88, 92, 96, 104, 106, 108, 109, 110];
    /// Offsets in a folder entry and how many bytes to change there: its
    /// type, the count or flags after it, a name length, a first cluster,
    /// the two lengths.
    const ENTRY_FIELDS: [(usize, usize); 7] =
        [(0, 1), (1, 1), (3, 1), (4, 2), (20, 4), (8, 8), (24, 8)];

    for _ in 0..input.byte() % 9 {
        // Where the change goes, in bytes from the start of the volume,
        // and the bytes to put there.
        let kind = input.byte() % 8;
        let (position, bytes) = match kind {
            0..=3 => {
                let (start, sectors) = match kind {
                    0 => (0, 24),
                    1 => (map.fat, 8),
                    2 => (map.heap, 16),
                    _ => (map.root, u64::from(CLUSTER_SECTORS)),
                };
                let within = input.u32() as usize % (sectors as usize * SECTOR);
                let len = 1 + usize::from(input.byte() % 8);
                (start as usize * SECTOR + within, input.bytes(len).to_vec())
            }
            4 => {
                let field = BOOT_FIELDS[usize::from(input.byte()) % BOOT_FIELDS.len()];
                let len = if field >= 108 { 1 } else { 4 };
                (field, input.u64().to_le_bytes()[..len].to_vec())
            }
            5 => {
                let entry = usize::from(input.byte() % 24);
                let (field, len) = ENTRY_FIELDS[usize::from(input.byte()) % ENTRY_FIELDS.len()];
                (
                    map.root as usize * SECTOR + entry * 32 + field,
                    input.u64().to_le_bytes()[..len].to_vec(),
                )
            }
            6 => {
                // A link of the FAT: to anywhere, or to a cluster nearby,
                // which is how chains come to loop and to cross.
                let cluster = usize::from(input.byte() % 64);
                let next = if input.byte() & 1 != 0 {
                    input.u32()
                } else {
                    u32::from(input.byte() % 64)
                };
                (
                    map.fat as usize * SECTOR + cluster * 4,
                    next.to_le_bytes().to_vec(),
                )
            }
            _ => {
                let byte = usize::from(input.byte() % 16);
                (map.heap as usize * SECTOR + byte, vec![input.byte()])
            }
        };
        let lba = DATA_START + (position / SECTOR) as u64;
        let within = position % SECTOR;
        let mut sector = drive.sector(lba);
        let len = bytes.len().min(SECTOR - within);
        sector[within..within + len].copy_from_slice(&bytes[..len]);
        drive.poke(lba, sector);
    }
}

/// Makes the checksums right again after [`damage`], so that the damage
/// gets past the first check and reaches the code behind it. Which of the
/// three kinds are repaired is up to the input.
pub fn repair_checksums(drive: &mut Drive, map: &Map, which: u8) {
    if which & 1 != 0 {
        // The boot region: sector 11 repeats the checksum of sectors 0-10.
        let mut sum = 0u32;
        for index in 0..11 * SECTOR {
            if index == 106 || index == 107 || index == 112 {
                continue;
            }
            let byte = drive.sector(DATA_START + (index / SECTOR) as u64)[index % SECTOR];
            sum = sum.rotate_right(1).wrapping_add(u32::from(byte));
        }
        let mut sector = [0u8; SECTOR];
        for chunk in sector.chunks_mut(4) {
            chunk.copy_from_slice(&sum.to_le_bytes());
        }
        drive.poke(DATA_START + 11, sector);
    }

    let root_lba = DATA_START + map.root;
    let mut root: Vec<u8> = (0..u64::from(CLUSTER_SECTORS))
        .flat_map(|index| drive.sector(root_lba + index))
        .collect();
    if which & 2 != 0 {
        // Each file's entries carry a checksum of the whole set.
        let mut offset = 0;
        while offset + 32 <= root.len() {
            let entries = 1 + usize::from(root[offset + 1]);
            if root[offset] != 0x85 || offset + entries * 32 > root.len() {
                offset += 32;
                continue;
            }
            let mut sum = 0u16;
            for (index, &byte) in root[offset..offset + entries * 32].iter().enumerate() {
                if index != 2 && index != 3 {
                    sum = sum.rotate_right(1).wrapping_add(u16::from(byte));
                }
            }
            root[offset + 2..offset + 4].copy_from_slice(&sum.to_le_bytes());
            offset += entries * 32;
        }
    }
    if which & 4 != 0 {
        // The up-case table's entry carries the table's checksum.
        if let Some(entry) = root.chunks_mut(32).find(|entry| entry[0] == 0x82) {
            let first = u64::from(u32_at(entry, 20));
            let len = u64::from(u32_at(entry, 24)).min(0x2_0000);
            let lba = DATA_START + map.heap + first.saturating_sub(2) * u64::from(CLUSTER_SECTORS);
            let mut sum = 0u32;
            for index in 0..len {
                let byte = drive.sector(lba + index / SECTOR as u64)[index as usize % SECTOR];
                sum = sum.rotate_right(1).wrapping_add(u32::from(byte));
            }
            entry[4..8].copy_from_slice(&sum.to_le_bytes());
        }
    }
    for (index, chunk) in root.chunks(SECTOR).enumerate() {
        let mut sector = [0u8; SECTOR];
        sector.copy_from_slice(chunk);
        drive.poke(root_lba + index as u64, sector);
    }
}

/// A file name for an operation: one that is on the volume, a new one, or
/// whatever the input holds.
pub fn name(input: &mut Input) -> String {
    match input.byte() % 10 {
        0 => FILES[0].to_string(),
        1 => FILES[1].to_string(),
        2 => FILES[2].to_string(),
        3 => "new.iso".to_string(),
        4 => "A.ISO".to_string(),
        5 => {
            let len = usize::from(input.byte() % 40);
            String::from_utf8_lossy(input.bytes(len)).into_owned()
        }
        6 => FILE_IN_FOLDER.to_string(),
        7 => FOLDERS[0].to_string(),
        8 => FOLDERS[1].to_string(),
        _ => SETTINGS_FILE.to_string(),
    }
}

/// The folder an operation works in: one of the two on the volume, the
/// top folder, or anything a name can be.
pub fn folder(input: &mut Input) -> Option<String> {
    match input.byte() % 4 {
        0 => Some(FOLDERS[0].to_string()),
        1 => Some(FOLDERS[1].to_string()),
        2 => None,
        _ => Some(name(input)),
    }
}

/// A file size: usually small enough to fit, sometimes anything at all.
pub fn size(input: &mut Input) -> u64 {
    if input.byte() & 0x80 != 0 {
        input.u64()
    } else {
        1 + u64::from(input.u32() % (128 << 10))
    }
}

/// Adds a file the way the multiboot job does, and checks the promises
/// the volume makes: where the file's data goes, and that the volume is
/// changed as a whole or not at all.
pub fn add_file(
    drive: &mut Drive,
    volume: &mut Volume,
    partition: &Range<u64>,
    folder: Option<&str>,
    name: &str,
    size: u64,
) {
    let watch = Watch::begin(drive);
    let Ok(allocation) = volume.allocate(drive, folder, name, size) else {
        watch.end(drive, false, &[folder.unwrap_or("")], 0);
        return;
    };
    let extents = volume.extents(&allocation);
    let mut room = 0u64;
    for extent in &extents {
        assert!(
            extent.lba >= partition.start && extent.lba + extent.sectors <= partition.end,
            "a file was given sectors {}..{} outside the partition {partition:?}",
            extent.lba,
            extent.lba + extent.sectors
        );
        room += extent.sectors * SECTOR as u64;
    }
    assert!(
        room >= size,
        "a file of {size} bytes was given {room} bytes"
    );
    for extent in &extents {
        drive.place(extent.lba, &vec![0xD7u8; extent.sectors as usize * SECTOR]);
    }
    let recorded = volume.commit(drive, &allocation, 1_795_861_231).is_ok();
    watch.end(drive, recorded, &[folder.unwrap_or("")], 1);
}

/// The state of a volume before an operation that may change it.
pub struct Watch {
    /// Everything on the volume, if it was consistent.
    items: Option<Vec<Item>>,
    sectors: Sectors,
    writes: u64,
    /// The layout the volume's boot sector gave, in sectors from its
    /// start, and which clusters its allocation bitmap had as free.
    fat: u64,
    heap: u64,
    cluster_sectors: u64,
    free: Vec<bool>,
}

fn clusters(item: &Item) -> impl Iterator<Item = u32> + '_ {
    item.runs
        .iter()
        .flat_map(|&(first, count)| first..first + count)
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

impl Watch {
    /// Takes the volume in [`DATA`] down as it is now.
    pub fn begin(drive: &mut Drive) -> Self {
        let items = Volume::open(drive, DATA)
            .and_then(|volume| volume.census(drive))
            .ok();
        let boot = drive.sector(DATA_START);
        let (fat, heap) = (u64::from(u32_at(&boot, 80)), u64::from(u32_at(&boot, 88)));
        let cluster_sectors = 1u64 << boot[109].min(16);
        // Only a consistent volume's bitmap is looked at: it lies where
        // the census found it.
        let mut free = Vec::new();
        if let Some(items) = &items {
            let bitmap: Vec<u8> = items
                .iter()
                .filter(|item| item.kind == Kind::AllocationBitmap)
                .flat_map(clusters)
                .flat_map(|cluster| {
                    let lba = DATA_START + heap + u64::from(cluster - 2) * cluster_sectors;
                    (0..cluster_sectors).flat_map(move |index| [lba + index])
                })
                .flat_map(|lba| drive.sector(lba))
                .collect();
            let count = u32_at(&boot, 92) as usize;
            free = (0..count)
                .map(|index| bitmap[index / 8] & (1 << (index % 8)) == 0)
                .collect();
        }
        Watch {
            items,
            sectors: drive.changed.clone(),
            writes: drive.writes,
            fat,
            heap,
            cluster_sectors,
            free,
        }
    }

    /// Holds the operation that has run since to its promise. `folders`
    /// are the folders it may add entries to or take them from, as paths
    /// (the top folder is `""`), and `most` how many entries it may add,
    /// remove or replace in all.
    pub fn end(self, drive: &mut Drive, succeeded: bool, folders: &[&str], most: usize) {
        if !succeeded {
            assert_eq!(
                drive.writes, self.writes,
                "an operation was refused after it had written to the drive"
            );
            return;
        }
        let before = self
            .items
            .as_ref()
            .expect("an inconsistent volume was changed");
        let after = Volume::open(drive, DATA)
            .and_then(|volume| volume.census(drive))
            .expect("an operation left the volume inconsistent");

        // --- What is on the volume ---------------------------------
        let allowed = |folder: &str| {
            folders
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(folder))
        };
        let find = |items: &'_ [Item], wanted: &Item| -> Option<Item> {
            items
                .iter()
                .find(|item| item.kind == wanted.kind && item.path == wanted.path)
                .cloned()
        };
        let mut changes = 0;
        // Clusters whose entries in the FAT and bits in the bitmap may
        // change: free ones, and those of what was removed or replaced
        // or is a folder the operation works in.
        let mut released = vec![false; self.free.len()];
        let mut folder_clusters = vec![false; self.free.len()];
        for item in before {
            let is_folder = item.kind == Kind::Folder;
            let works_in = is_folder && (item.path.is_empty() || allowed(&item.path));
            if works_in {
                for cluster in clusters(item) {
                    folder_clusters[cluster as usize - 2] = true;
                }
            }
            match find(&after, item) {
                Some(now) if now == *item => {}
                Some(now) if works_in => {
                    // A folder the operation works in may have grown.
                    let (old, new): (Vec<u32>, Vec<u32>) =
                        (clusters(item).collect(), clusters(&now).collect());
                    assert!(
                        now.size >= item.size && new.starts_with(&old),
                        "the folder {:?} changed other than by growing",
                        item.path
                    );
                }
                other => {
                    assert!(
                        matches!(item.kind, Kind::File | Kind::Folder)
                            && allowed(parent(&item.path)),
                        "{:?} was {item:?} and is {other:?}",
                        item.path
                    );
                    changes += 1;
                    for cluster in clusters(item) {
                        released[cluster as usize - 2] = true;
                    }
                }
            }
        }
        for item in &after {
            if find(before, item).is_none() {
                assert!(
                    allowed(parent(&item.path)),
                    "{:?} appeared outside the folders of the operation",
                    item.path
                );
                changes += 1;
            }
        }
        assert!(
            changes <= 2 * most,
            "one operation made {changes} changes to the volume's files"
        );

        // --- Which sectors changed ---------------------------------
        let cluster_of = |sector: u64| ((sector - self.heap) / self.cluster_sectors) as usize;
        let touchable = |cluster: usize| {
            self.free.get(cluster) == Some(&true)
                || released.get(cluster) == Some(&true)
                || folder_clusters.get(cluster) == Some(&true)
        };
        let bitmap_clusters: Vec<usize> = before
            .iter()
            .filter(|item| item.kind == Kind::AllocationBitmap)
            .flat_map(clusters)
            .map(|cluster| cluster as usize - 2)
            .collect();
        for (&lba, new) in &drive.changed {
            let old = self
                .sectors
                .get(&lba)
                .or_else(|| drive.base.get(&lba))
                .copied()
                .unwrap_or([0; SECTOR]);
            if old == *new {
                continue;
            }
            assert!(
                (DATA_START..DATA_START + DATA_SECTORS).contains(&lba),
                "sector {lba} outside the volume changed"
            );
            let sector = lba - DATA_START;
            if sector == 0 {
                // Only the flag that marks a change in progress.
                let same = |range: Range<usize>| old[range.clone()] == new[range];
                assert!(same(0..106) && same(108..SECTOR), "the boot sector changed");
            } else if (self.fat..self.heap).contains(&sector) {
                for (index, (was, is)) in old.chunks(4).zip(new.chunks(4)).enumerate() {
                    let cluster = (sector - self.fat) as usize * (SECTOR / 4) + index;
                    assert!(
                        was == is || (cluster >= 2 && touchable(cluster - 2)),
                        "the FAT's entry for cluster {cluster}, which the operation has no \
                         business with, changed"
                    );
                }
            } else if sector >= self.heap {
                let cluster = cluster_of(sector);
                if let Some(position) = bitmap_clusters.iter().position(|&own| own == cluster) {
                    let first_byte = position as u64 * self.cluster_sectors * SECTOR as u64
                        + (sector - self.heap) % self.cluster_sectors * SECTOR as u64;
                    for (index, (was, is)) in old.iter().zip(new).enumerate() {
                        for bit in 0..8 {
                            let cluster = (first_byte as usize + index) * 8 + bit;
                            assert!(
                                (was ^ is) & (1 << bit) == 0 || touchable(cluster),
                                "the allocation bitmap's bit for cluster {}, which the \
                                 operation has no business with, changed",
                                cluster + 2
                            );
                        }
                    }
                } else {
                    assert!(
                        self.free.get(cluster) == Some(&true)
                            || folder_clusters.get(cluster) == Some(&true),
                        "cluster {}, which was in use and is no folder of the operation, \
                         was written to",
                        cluster + 2
                    );
                }
            } else {
                panic!("sector {sector} of the volume, before its FAT, changed");
            }
        }

        drive.unexamined = true;
    }
}

/// Has `fsck.exfat` examine the volume, if `BOOTPILOT_FUZZ_FSCK` names it
/// and an operation has succeeded since it last did. A target calls this
/// when it is done with an input: the program takes as long as hundreds
/// of operations do.
pub fn fsck(drive: &mut Drive) {
    let Some(program) = std::env::var_os("BOOTPILOT_FUZZ_FSCK") else {
        return;
    };
    if !std::mem::take(&mut drive.unexamined) {
        return;
    }
    let path = std::env::temp_dir().join(format!("bootpilot-fuzz-{}.img", std::process::id()));
    let image: Vec<u8> = (DATA_START..DATA_START + DATA_SECTORS)
        .flat_map(|lba| drive.sector(lba))
        .collect();
    std::fs::write(&path, image).expect("writing the volume for fsck");
    let output = std::process::Command::new(program)
        .arg("-n")
        .arg(&path)
        .output()
        .expect("running fsck.exfat");
    assert!(
        output.status.success(),
        "fsck.exfat finds fault with a volume operations succeeded on:\n{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

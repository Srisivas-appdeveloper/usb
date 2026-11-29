//! Tests of the exFAT formatter and driver against a sparse file.
//!
//! Besides this crate's own reader, every volume is checked by the
//! operating system's exFAT checker (`fsck.exfat` from exfatprogs on Linux,
//! `fsck_exfat` on macOS), and on macOS it is also mounted so the system's
//! own driver reads the files back. Set `BOOTPILOT_REQUIRE_FSCK=1` to make
//! a missing checker a failure instead of a notice, as CI does.

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;

use bootpilot_usbio::{BlockDevice, DeviceFacts};

use super::*;
use crate::testing::{macos, system_fsck};
use crate::EmulatedBlockDevice;

const MIB: u64 = 1 << 20;
/// The volume does not start at the beginning of the device, as on a
/// partitioned drive.
const START_LBA: u64 = 2048;
const NOW: u64 = 1_795_861_231;

struct Stick {
    dir: tempfile::TempDir,
    device: EmulatedBlockDevice,
    region: Region,
}

impl Stick {
    fn formatted(megabytes: u64, cluster_sectors: u32) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let sectors = megabytes * MIB / SECTOR as u64;
        let facts = DeviceFacts {
            vendor: "Emulated".into(),
            product: "Stick".into(),
            block_size: SECTOR as u32,
            block_count: START_LBA + sectors,
            removable: true,
        };
        let mut device = EmulatedBlockDevice::create(&dir.path().join("stick.img"), facts).unwrap();
        let region = Region {
            start_lba: START_LBA,
            sectors,
        };
        format(
            &mut device,
            region,
            &FormatOptions {
                label: "Ventoy".into(),
                cluster_sectors,
                serial: 0x1234_ABCD,
            },
        )
        .unwrap();
        Stick {
            dir,
            device,
            region,
        }
    }

    fn open(&mut self) -> Volume {
        Volume::open(&mut self.device, self.region).unwrap()
    }

    fn add(&mut self, name: &str, data: &[u8]) -> Result<(), ExfatError> {
        let mut volume = self.open();
        let allocation = volume.allocate(&mut self.device, name, data.len() as u64)?;
        self.write_data(&volume, &allocation, data);
        volume.commit(&mut self.device, &allocation, NOW)
    }

    fn write_data(&mut self, volume: &Volume, allocation: &Allocation, data: &[u8]) {
        let mut remaining = data;
        for extent in volume.extents(allocation) {
            let take = remaining.len().min(extent.sectors as usize * SECTOR);
            let mut chunk = remaining[..take].to_vec();
            chunk.resize(take.next_multiple_of(SECTOR), 0);
            self.device.write_blocks(extent.lba, &chunk).unwrap();
            remaining = &remaining[take..];
        }
        assert!(remaining.is_empty(), "the allocation holds the whole file");
    }

    fn names(&mut self) -> Vec<String> {
        let volume = self.open();
        volume
            .list(&mut self.device)
            .unwrap()
            .into_iter()
            .map(|file| file.name)
            .collect()
    }

    /// Copies the volume out of the device image into a file of its own.
    fn export(&mut self) -> PathBuf {
        self.device.flush().unwrap();
        let path = self.dir.path().join("volume.img");
        let mut source = File::open(self.dir.path().join("stick.img")).unwrap();
        source
            .seek(SeekFrom::Start(self.region.start_lba * SECTOR as u64))
            .unwrap();
        let mut target = File::create(&path).unwrap();
        let mut buffer = vec![0u8; MIB as usize];
        let total = self.region.sectors * SECTOR as u64;
        let mut remaining = total;
        while remaining > 0 {
            let len = remaining.min(MIB) as usize;
            source.read_exact(&mut buffer[..len]).unwrap();
            // Empty stretches are skipped, so the copy of a large, mostly
            // empty volume stays a sparse file.
            if crate::emulated::is_zero(&buffer[..len]) {
                target.seek(SeekFrom::Current(len as i64)).unwrap();
            } else {
                target.write_all(&buffer[..len]).unwrap();
            }
            remaining -= len as u64;
        }
        target.set_len(total).unwrap();
        path
    }

    /// Has the operating system's checker examine the volume.
    fn assert_fsck_clean(&mut self) {
        let image = self.export();
        match system_fsck(&image) {
            Some(Ok(())) => {}
            Some(Err(report)) => panic!("the system's exFAT checker found problems:\n{report}"),
            None if std::env::var_os("BOOTPILOT_REQUIRE_FSCK").is_some() => {
                panic!("no exFAT checker is installed, and BOOTPILOT_REQUIRE_FSCK is set")
            }
            None => eprintln!("notice: no exFAT checker installed; volume not checked externally"),
        }
    }
}

/// On macOS, has the system's exFAT driver read every listed file and
/// compares it with what was written.
fn assert_system_reads(stick: &mut Stick, expected: &[(&str, &[u8])]) {
    if !cfg!(target_os = "macos") {
        return;
    }
    let image = stick.export();
    let Some(device) = macos::attach(&image, true) else {
        eprintln!("notice: could not attach the image; files not read by the system driver");
        return;
    };
    let Some(mount) = macos::mount_point(&device) else {
        macos::detach(&device);
        panic!("macOS attached the volume but did not mount it");
    };
    let seen = fs::read_dir(&mount)
        .unwrap()
        .filter(|entry| {
            !entry
                .as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with('.')
        })
        .count();
    let contents: Vec<Vec<u8>> = expected
        .iter()
        .map(|(name, _)| fs::read(mount.join(name)).unwrap_or_default())
        .collect();
    macos::detach(&device);

    // macOS reports names in decomposed Unicode form, so the listing is
    // compared by count and each file is opened by its own name.
    assert_eq!(
        seen,
        expected.len(),
        "the system lists the same number of files"
    );
    for ((name, data), read) in expected.iter().zip(contents) {
        assert!(read == *data, "the system reads {name} back unchanged");
    }
}

fn pattern(len: usize, seed: u32) -> Vec<u8> {
    let mut state = seed | 1;
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        })
        .collect()
}

#[test]
fn a_new_volume_is_empty_labelled_and_clean() {
    for cluster_sectors in [64, 256] {
        let mut stick = Stick::formatted(96, cluster_sectors);
        let volume = stick.open();
        assert_eq!(volume.cluster_bytes(), u64::from(cluster_sectors) * 512);
        assert_eq!(volume.list(&mut stick.device).unwrap(), vec![]);
        assert_eq!(
            volume.label(&mut stick.device).unwrap().as_deref(),
            Some("Ventoy")
        );
        // Only the bitmap, the up-case table and the top folder are used.
        assert!(volume.total_bytes() - volume.free_bytes() <= 3 * volume.cluster_bytes());
        stick.assert_fsck_clean();
    }
}

#[test]
fn an_added_file_is_listed_and_read_back_by_the_system() {
    let mut stick = Stick::formatted(96, 64);
    let data = pattern(3 * 32 * 1024 + 4321, 7);
    stick
        .add("ubuntu-24.04.3-desktop-amd64.iso", &data)
        .unwrap();

    let volume = stick.open();
    assert_eq!(
        volume.list(&mut stick.device).unwrap(),
        vec![FileInfo {
            name: "ubuntu-24.04.3-desktop-amd64.iso".into(),
            size: data.len() as u64,
            is_directory: false,
        }]
    );
    stick.assert_fsck_clean();
    assert_system_reads(&mut stick, &[("ubuntu-24.04.3-desktop-amd64.iso", &data)]);
}

#[test]
fn names_with_non_ascii_letters_and_many_characters_work() {
    let mut stick = Stick::formatted(64, 64);
    let long = format!("{}.iso", "a-long-name-".repeat(12));
    let data = pattern(70_000, 3);
    stick.add("Café Linux é.iso", &data).unwrap();
    stick.add(&long, &data).unwrap();

    assert_eq!(
        stick.names(),
        vec!["Café Linux é.iso".to_string(), long.clone()]
    );
    stick.assert_fsck_clean();
    assert_system_reads(&mut stick, &[("Café Linux é.iso", &data), (&long, &data)]);
}

#[test]
fn a_file_that_does_not_fit_in_one_piece_is_split_and_still_valid() {
    let mut stick = Stick::formatted(64, 64);
    let cluster = 32 * 1024;
    let a = pattern(100 * cluster, 1);
    let b = pattern(10 * cluster, 2);
    stick.add("a.iso", &a).unwrap();
    stick.add("b.iso", &b).unwrap();

    // Fill the rest, then free the first file: the only free space is now
    // the 100-cluster hole.
    let rest = stick.open().free_bytes() as usize;
    let filler = pattern(rest, 3);
    stick.add("filler.iso", &filler).unwrap();
    stick.open().delete(&mut stick.device, "a.iso").unwrap();
    stick.open().delete(&mut stick.device, "b.iso").unwrap();

    // 105 clusters cannot fit in either hole alone.
    let c = pattern(105 * cluster, 4);
    stick.add("c.iso", &c).unwrap();
    {
        let volume = stick.open();
        let allocation_free = volume.free_bytes();
        assert_eq!(allocation_free, 5 * cluster as u64);
    }
    assert_eq!(
        stick.names(),
        vec!["c.iso".to_string(), "filler.iso".to_string()]
    );
    stick.assert_fsck_clean();
    assert_system_reads(&mut stick, &[("c.iso", &c), ("filler.iso", &filler)]);

    // Deleting the split file gives every cluster back.
    stick.open().delete(&mut stick.device, "c.iso").unwrap();
    assert_eq!(stick.open().free_bytes(), 110 * cluster as u64);
    stick.assert_fsck_clean();
}

#[test]
fn deleting_frees_the_space_and_the_name() {
    let mut stick = Stick::formatted(64, 64);
    let empty = stick.open().free_bytes();
    let data = pattern(500_000, 5);
    stick.add("one.iso", &data).unwrap();
    stick.add("two.iso", &data).unwrap();

    stick.open().delete(&mut stick.device, "ONE.ISO").unwrap();
    assert_eq!(stick.names(), vec!["two.iso".to_string()]);
    stick.assert_fsck_clean();

    stick.open().delete(&mut stick.device, "two.iso").unwrap();
    assert_eq!(stick.open().free_bytes(), empty);
    assert_eq!(
        stick.open().delete(&mut stick.device, "two.iso"),
        Err(ExfatError::NotFound("two.iso".into()))
    );
    stick.add("one.iso", &data).unwrap();
    stick.assert_fsck_clean();
    assert_system_reads(&mut stick, &[("one.iso", &data)]);
}

#[test]
fn an_interrupted_copy_leaves_the_volume_as_it_was() {
    let mut stick = Stick::formatted(64, 64);
    let kept = pattern(200_000, 6);
    stick.add("kept.iso", &kept).unwrap();
    let free = stick.open().free_bytes();

    // Allocate and write the data, but never commit: the unplug case.
    let volume = stick.open();
    let data = pattern(1_000_000, 7);
    let allocation = volume
        .allocate(&mut stick.device, "lost.iso", data.len() as u64)
        .unwrap();
    stick.write_data(&volume, &allocation, &data);

    assert_eq!(stick.names(), vec!["kept.iso".to_string()]);
    assert_eq!(stick.open().free_bytes(), free);
    stick.assert_fsck_clean();
    assert_system_reads(&mut stick, &[("kept.iso", &kept)]);
}

#[test]
fn unusable_requests_are_refused_with_the_reason() {
    let mut stick = Stick::formatted(64, 64);
    stick.add("Linux.iso", &pattern(10_000, 8)).unwrap();

    assert_eq!(
        stick.add("LINUX.ISO", &[1]),
        Err(ExfatError::NameExists("LINUX.ISO".into()))
    );
    for name in ["", "a/b.iso", "what?.iso", "trailing.", "bad\u{7}.iso"] {
        assert_eq!(
            stick.add(name, &[1]),
            Err(ExfatError::NameInvalid(name.into()))
        );
    }
    assert_eq!(stick.add("empty.iso", &[]), Err(ExfatError::EmptyFile));

    let volume = stick.open();
    let free = volume.free_bytes();
    assert_eq!(
        volume.allocate(&mut stick.device, "huge.iso", free + 1),
        Err(ExfatError::NoSpace {
            needed: free + 1,
            free
        })
    );
    volume
        .allocate(&mut stick.device, "exact.iso", free)
        .unwrap();
}

#[test]
fn a_file_larger_than_four_gibibytes_keeps_its_size_and_contents() {
    // The size of a Windows 11 image, which does not fit in 32 bits. Only
    // three stretches of it hold data; the rest is never written and stays
    // empty in the sparse backing file.
    const GIB: u64 = 1 << 30;
    let size: u64 = 6_500_000_123;
    let mut stick = Stick::formatted(8 * 1024, 64);
    let volume = stick.open();
    let allocation = volume
        .allocate(&mut stick.device, "Win11_25H2_English_x64.iso", size)
        .unwrap();
    let extents = volume.extents(&allocation);
    assert_eq!(extents.len(), 1, "an empty volume holds it in one piece");

    // The start, either side of the 4 GiB line, and the very end.
    let last_sector = size / SECTOR as u64 * SECTOR as u64;
    let pieces = [
        (0, pattern(70_000, 11)),
        (4 * GIB - 4096, pattern(8192, 12)),
        (
            last_sector - 4096,
            pattern((size - last_sector) as usize + 4096, 13),
        ),
    ];
    for (offset, data) in &pieces {
        let mut padded = data.clone();
        padded.resize(data.len().next_multiple_of(SECTOR), 0);
        stick
            .device
            .write_blocks(extents[0].lba + offset / SECTOR as u64, &padded)
            .unwrap();
    }
    let mut volume = volume;
    volume.commit(&mut stick.device, &allocation, NOW).unwrap();

    let volume = stick.open();
    assert_eq!(
        volume.list(&mut stick.device).unwrap(),
        vec![FileInfo {
            name: "Win11_25H2_English_x64.iso".into(),
            size,
            is_directory: false,
        }]
    );
    assert_eq!(
        volume.total_bytes() - volume.free_bytes(),
        (size.div_ceil(32 * 1024) + 3) * 32 * 1024,
        "the file's clusters and the volume's own three are in use"
    );
    stick.assert_fsck_clean();

    if cfg!(target_os = "macos") {
        let image = stick.export();
        let Some(device) = macos::attach(&image, true) else {
            eprintln!("notice: could not attach the image; file not read by the system driver");
            return;
        };
        let Some(mount) = macos::mount_point(&device) else {
            macos::detach(&device);
            panic!("macOS attached the volume but did not mount it");
        };
        let read = (|| -> std::io::Result<(u64, Vec<Vec<u8>>)> {
            let mut file = File::open(mount.join("Win11_25H2_English_x64.iso"))?;
            let len = file.metadata()?.len();
            let mut found = Vec::new();
            for (offset, data) in &pieces {
                let mut buffer = vec![0u8; data.len()];
                file.seek(SeekFrom::Start(*offset))?;
                file.read_exact(&mut buffer)?;
                found.push(buffer);
            }
            Ok((len, found))
        })();
        macos::detach(&device);
        let (len, found) = read.expect("the system reads the file");
        assert_eq!(len, size, "the system sees the full size");
        for ((offset, data), read) in pieces.iter().zip(found) {
            assert!(read == *data, "the system reads the bytes at {offset} back");
        }
    }

    // Deleting it gives everything back.
    stick
        .open()
        .delete(&mut stick.device, "win11_25h2_english_x64.ISO")
        .unwrap();
    let volume = stick.open();
    assert_eq!(volume.total_bytes() - volume.free_bytes(), 3 * 32 * 1024);
    stick.assert_fsck_clean();
}

#[test]
fn a_file_that_fills_the_volume_exactly_fits_and_one_cluster_more_is_refused() {
    let mut stick = Stick::formatted(64, 64);
    let first = pattern(100_000, 21);
    stick.add("first.iso", &first).unwrap();
    let cluster = stick.open().cluster_bytes();
    let free = stick.open().free_bytes();
    stick.device.flush().unwrap();
    let before = fs::read(stick.dir.path().join("stick.img")).unwrap();

    // One cluster too big, and one byte too big: refused, nothing written.
    for extra in [cluster, 1] {
        let too_big = vec![0x5Au8; (free + extra) as usize];
        assert_eq!(
            stick.add("big.iso", &too_big),
            Err(ExfatError::NoSpace {
                needed: free + extra,
                free
            })
        );
    }
    stick.device.flush().unwrap();
    assert!(
        fs::read(stick.dir.path().join("stick.img")).unwrap() == before,
        "a refused file leaves every byte of the drive as it was"
    );

    let exact = pattern(free as usize, 22);
    stick.add("exact.iso", &exact).unwrap();
    assert_eq!(stick.open().free_bytes(), 0);
    assert_eq!(
        stick.add("more.iso", &[1]),
        Err(ExfatError::NoSpace { needed: 1, free: 0 })
    );
    stick.assert_fsck_clean();
    assert_system_reads(&mut stick, &[("first.iso", &first), ("exact.iso", &exact)]);
}

#[test]
fn a_full_top_folder_is_reported() {
    // One-sector clusters give a top folder of 16 entries: three for the
    // volume itself, then four files of three entries each.
    let mut stick = Stick::formatted(8, 1);
    for index in 0..4 {
        stick
            .add(&format!("{index}.iso"), &[index as u8; 700])
            .unwrap();
    }
    assert_eq!(
        stick.add("4.iso", &[4; 700]),
        Err(ExfatError::DirectoryFull)
    );

    // A deleted file's entries are reused.
    stick.open().delete(&mut stick.device, "1.iso").unwrap();
    stick.add("5.iso", &[5; 700]).unwrap();
    assert_eq!(stick.names(), ["0.iso", "5.iso", "2.iso", "3.iso"]);
    stick.assert_fsck_clean();
}

#[test]
fn something_that_is_not_exfat_is_not_opened() {
    let mut stick = Stick::formatted(64, 64);
    let region = stick.region;

    let mut boot = vec![0u8; SECTOR];
    stick
        .device
        .read_blocks(region.start_lba, &mut boot)
        .unwrap();
    boot[100] ^= 0xFF; // the serial number, covered by the checksum
    stick.device.write_blocks(region.start_lba, &boot).unwrap();
    assert!(matches!(
        Volume::open(&mut stick.device, region),
        Err(ExfatError::Corrupt(_))
    ));

    stick
        .device
        .write_blocks(region.start_lba, &vec![0u8; SECTOR])
        .unwrap();
    assert!(matches!(
        Volume::open(&mut stick.device, region),
        Err(ExfatError::NotExfat(_))
    ));
}

#[test]
fn volumes_too_small_to_hold_anything_are_not_formatted() {
    let dir = tempfile::tempdir().unwrap();
    let facts = DeviceFacts {
        vendor: "Emulated".into(),
        product: "Stick".into(),
        block_size: 512,
        block_count: 4096,
        removable: true,
    };
    let mut device = EmulatedBlockDevice::create(&dir.path().join("tiny.img"), facts).unwrap();
    let result = format(
        &mut device,
        Region {
            start_lba: 0,
            sectors: 2000,
        },
        &FormatOptions {
            label: "Ventoy".into(),
            cluster_sectors: 64,
            serial: 1,
        },
    );
    assert!(matches!(result, Err(ExfatError::BadGeometry(_))));
}

#[test]
fn the_capacity_promised_before_formatting_is_what_a_new_volume_has() {
    for (megabytes, cluster_sectors) in [(64, 64), (300, 256)] {
        let mut stick = Stick::formatted(megabytes, cluster_sectors);
        let promised =
            capacity_when_empty(megabytes * MIB / SECTOR as u64, cluster_sectors).unwrap();
        assert_eq!(stick.open().free_bytes(), promised);
    }
}

// --- Damaged and hostile volumes -----------------------------------------
//
// A drive is untrusted input. Each of these volumes is wrong in a way that
// once led to a panic, an endless loop, an absurd allocation or a write in
// the wrong place; all of them must now end in a typed error.

/// A small volume with one file, and the means to damage it.
struct Damaged {
    stick: Stick,
    heap: u64,
    cluster_sectors: u64,
    root_cluster: u32,
}

impl Damaged {
    fn new() -> Self {
        let mut stick = Stick::formatted(8, 8);
        stick.add("victim.iso", &[0x5A; 10_000]).unwrap();
        let boot = stick.sectors(0, 1);
        let field =
            |offset: usize| u32::from_le_bytes(boot[offset..offset + 4].try_into().unwrap());
        Damaged {
            heap: u64::from(field(88)),
            cluster_sectors: 1 << boot[109],
            root_cluster: field(96),
            stick,
        }
    }

    /// The sector, from the start of the volume, where a cluster starts.
    fn cluster(&self, cluster: u32) -> u64 {
        self.heap + u64::from(cluster - 2) * self.cluster_sectors
    }

    /// Changes the top folder and makes the checksums of its files right
    /// again, so that the change is believed.
    fn edit_root(&mut self, change: impl FnOnce(&mut [u8])) {
        let at = self.cluster(self.root_cluster);
        let mut root = self.stick.sectors(at, self.cluster_sectors);
        change(&mut root);
        let mut offset = 0;
        while offset + ENTRY_LEN <= root.len() && root[offset] != 0 {
            let entries = 1 + usize::from(root[offset + 1]);
            if root[offset] == ENTRY_FILE && offset + entries * ENTRY_LEN <= root.len() {
                let sum = entry_set_checksum(&root[offset..offset + entries * ENTRY_LEN]);
                root[offset + 2..offset + 4].copy_from_slice(&sum.to_le_bytes());
                offset += entries * ENTRY_LEN;
            } else {
                offset += ENTRY_LEN;
            }
        }
        self.stick.put(at, &root);
    }

    /// Changes the stream entry of the one file: where it says the file's
    /// clusters are.
    fn edit_file(&mut self, change: impl FnOnce(&mut [u8])) {
        self.edit_root(|root| {
            let file = root
                .chunks(ENTRY_LEN)
                .position(|entry| entry[0] == ENTRY_FILE)
                .unwrap();
            change(&mut root[(file + 1) * ENTRY_LEN..(file + 2) * ENTRY_LEN]);
        });
    }

    /// Changes the boot sector and makes the boot region's checksum right
    /// again.
    fn edit_boot(&mut self, change: impl FnOnce(&mut [u8])) {
        let mut boot = self.stick.sectors(0, 12);
        change(&mut boot);
        let sum = boot_checksum(&boot);
        for chunk in boot[11 * SECTOR..].chunks_mut(4) {
            chunk.copy_from_slice(&sum.to_le_bytes());
        }
        self.stick.put(0, &boot);
    }

    /// Deleting the file must fail with `Corrupt` and change nothing.
    fn assert_delete_refused(&mut self) {
        let before = self.stick.sectors(0, self.stick.region.sectors);
        let mut volume = self.stick.open();
        let result = volume.delete(&mut self.stick.device, "victim.iso");
        assert!(matches!(result, Err(ExfatError::Corrupt(_))), "{result:?}");
        assert!(
            before == self.stick.sectors(0, self.stick.region.sectors),
            "the refused delete changed the volume"
        );
    }
}

impl Stick {
    /// Sectors of the volume, counted from its start.
    fn sectors(&mut self, at: u64, count: u64) -> Vec<u8> {
        let mut data = vec![0u8; count as usize * SECTOR];
        self.device
            .read_blocks(self.region.start_lba + at, &mut data)
            .unwrap();
        data
    }

    fn put(&mut self, at: u64, data: &[u8]) {
        self.device
            .write_blocks(self.region.start_lba + at, data)
            .unwrap();
    }
}

#[test]
fn a_size_at_the_top_of_the_range_is_refused_for_lack_of_space() {
    let mut stick = Stick::formatted(8, 8);
    let volume = stick.open();
    for size in [u64::MAX, u64::MAX - 4095, 1 << 63] {
        assert!(matches!(
            volume.allocate(&mut stick.device, "huge.iso", size),
            Err(ExfatError::NoSpace { .. })
        ));
    }
}

#[test]
fn a_file_recorded_with_impossible_clusters_is_not_deleted() {
    // Starting before the first cluster, past the last one, and running
    // off the end of the volume.
    let cluster_count = {
        let mut damaged = Damaged::new();
        u32::from_le_bytes(damaged.stick.sectors(0, 1)[92..96].try_into().unwrap())
    };
    for first in [1, cluster_count + 2, cluster_count + 1, u32::MAX] {
        let mut damaged = Damaged::new();
        damaged.edit_file(|stream| stream[20..24].copy_from_slice(&first.to_le_bytes()));
        damaged.assert_delete_refused();
    }
    // Larger than the volume, by a little and by as much as the field
    // holds.
    for size in [9u64 << 20, u64::MAX] {
        let mut damaged = Damaged::new();
        damaged.edit_file(|stream| stream[24..32].copy_from_slice(&size.to_le_bytes()));
        damaged.assert_delete_refused();
    }
}

#[test]
fn a_file_that_claims_the_volumes_own_clusters_is_not_deleted() {
    // Deleting it would mark the top folder as free space, and the next
    // image added would be written over it.
    let mut damaged = Damaged::new();
    let root = damaged.root_cluster;
    damaged.edit_file(|stream| stream[20..24].copy_from_slice(&root.to_le_bytes()));
    damaged.assert_delete_refused();

    // The same through a file whose clusters merely run into it.
    let mut damaged = Damaged::new();
    damaged.edit_file(|stream| {
        stream[20..24].copy_from_slice(&(root - 1).to_le_bytes());
        stream[24..32].copy_from_slice(&(3u64 * 4096).to_le_bytes());
    });
    damaged.assert_delete_refused();
}

#[test]
fn a_cluster_chain_that_loops_ends_in_an_error_not_in_a_hang() {
    let mut damaged = Damaged::new();
    let first = damaged.root_cluster + 1;
    // The file says it is chained through the FAT and as large as the
    // field allows; its first cluster's FAT entry points at itself.
    damaged.edit_file(|stream| {
        stream[1] &= !FLAG_NO_FAT_CHAIN_FOR_TESTS;
        stream[20..24].copy_from_slice(&first.to_le_bytes());
        stream[24..32].copy_from_slice(&(7u64 << 20).to_le_bytes());
    });
    let fat = u64::from(u32::from_le_bytes(
        damaged.stick.sectors(0, 1)[80..84].try_into().unwrap(),
    ));
    let mut sector = damaged.stick.sectors(fat, 1);
    sector[first as usize * 4..first as usize * 4 + 4].copy_from_slice(&first.to_le_bytes());
    damaged.stick.put(fat, &sector);
    damaged.assert_delete_refused();

    // And the top folder itself, looping.
    let mut damaged = Damaged::new();
    let root = damaged.root_cluster as usize;
    let mut sector = damaged.stick.sectors(fat, 1);
    sector[root * 4..root * 4 + 4].copy_from_slice(&(root as u32).to_le_bytes());
    damaged.stick.put(fat, &sector);
    let opened = Volume::open(&mut damaged.stick.device, damaged.stick.region);
    assert!(matches!(opened, Err(ExfatError::Corrupt(_))));
}

/// The stream entry flag that says a file's clusters are consecutive.
const FLAG_NO_FAT_CHAIN_FOR_TESTS: u8 = 0x02;

#[test]
fn an_allocation_bitmap_that_frees_the_volumes_own_clusters_is_refused() {
    let mut damaged = Damaged::new();
    // Cluster 2 holds the bitmap itself; its first byte covers clusters
    // 2 to 9, the volume's own among them.
    let at = damaged.cluster(2);
    let mut sector = damaged.stick.sectors(at, 1);
    sector[0] = 0;
    damaged.stick.put(at, &sector);
    let opened = Volume::open(&mut damaged.stick.device, damaged.stick.region);
    assert!(
        matches!(&opened, Err(ExfatError::Corrupt(why)) if why.contains("own clusters")),
        "{:?}",
        opened.err()
    );
}

#[test]
fn an_allocation_bitmap_that_claims_to_be_enormous_is_read_only_as_far_as_needed() {
    let mut damaged = Damaged::new();
    damaged.edit_root(|root| {
        let bitmap = root
            .chunks(ENTRY_LEN)
            .position(|entry| entry[0] == ENTRY_BITMAP)
            .unwrap();
        root[bitmap * ENTRY_LEN + 24..bitmap * ENTRY_LEN + 32]
            .copy_from_slice(&u64::MAX.to_le_bytes());
    });
    // The volume is still usable: the bitmap that matters is all there.
    assert_eq!(damaged.stick.names(), ["victim.iso"]);
}

#[test]
fn an_enormous_allocation_bitmap_on_a_looping_chain_is_refused() {
    // Following such a chain for as long as the entry claims the bitmap
    // to be would never end, and would use up all memory on the way.
    let mut damaged = Damaged::new();
    damaged.edit_root(|root| {
        let bitmap = root
            .chunks(ENTRY_LEN)
            .position(|entry| entry[0] == ENTRY_BITMAP)
            .unwrap();
        root[bitmap * ENTRY_LEN + 24..bitmap * ENTRY_LEN + 32]
            .copy_from_slice(&u64::MAX.to_le_bytes());
    });
    let fat = u64::from(u32::from_le_bytes(
        damaged.stick.sectors(0, 1)[80..84].try_into().unwrap(),
    ));
    let mut sector = damaged.stick.sectors(fat, 1);
    sector[8..12].copy_from_slice(&2u32.to_le_bytes());
    damaged.stick.put(fat, &sector);
    let opened = Volume::open(&mut damaged.stick.device, damaged.stick.region);
    assert!(
        matches!(opened, Err(ExfatError::Corrupt(_))),
        "{:?}",
        opened.err()
    );
}

#[test]
fn a_boot_sector_with_an_impossible_layout_is_refused() {
    type Change = fn(&mut [u8]);
    let changes: [Change; 5] = [
        // More clusters than the partition has room for.
        |boot| boot[92..96].copy_from_slice(&u32::MAX.to_le_bytes()),
        // No clusters at all.
        |boot| boot[92..96].copy_from_slice(&0u32.to_le_bytes()),
        // The clusters start inside the FAT.
        |boot| {
            let fat = u32::from_le_bytes(boot[80..84].try_into().unwrap());
            boot[88..92].copy_from_slice(&(fat + 1).to_le_bytes());
        },
        // The FAT starts inside the boot region.
        |boot| boot[80..84].copy_from_slice(&3u32.to_le_bytes()),
        // The top folder is nowhere.
        |boot| boot[96..100].copy_from_slice(&u32::MAX.to_le_bytes()),
    ];
    for change in changes {
        let mut damaged = Damaged::new();
        damaged.edit_boot(change);
        let opened = Volume::open(&mut damaged.stick.device, damaged.stick.region);
        assert!(
            matches!(opened, Err(ExfatError::Corrupt(_))),
            "{:?}",
            opened.err()
        );
    }
}

#[test]
fn a_volume_never_writes_outside_its_partition() {
    // The boot sector is right for a partition of 8 MiB, but the partition
    // table (the caller) says it is only 6 MiB: a volume that believed its
    // own boot sector would write past the partition's end.
    let mut stick = Stick::formatted(8, 8);
    let smaller = Region {
        start_lba: stick.region.start_lba,
        sectors: 6 * MIB / SECTOR as u64,
    };
    let opened = Volume::open(&mut stick.device, smaller);
    assert!(
        matches!(opened, Err(ExfatError::Corrupt(_))),
        "{:?}",
        opened.err()
    );
}

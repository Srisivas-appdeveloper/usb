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
        self.add_in(None, name, data)
    }

    fn add_in(&mut self, folder: Option<&str>, name: &str, data: &[u8]) -> Result<(), ExfatError> {
        let mut volume = self.open();
        let allocation = volume.allocate(&mut self.device, folder, name, data.len() as u64)?;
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
        self.names_in(None)
    }

    fn names_in(&mut self, folder: Option<&str>) -> Vec<String> {
        let volume = self.open();
        volume
            .list(&mut self.device, folder)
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
    assert_system_reads_tree(stick, expected.len(), expected);
}

/// The same for files given by their path, on a volume whose top folder
/// holds `top_entries` files and folders.
fn assert_system_reads_tree(stick: &mut Stick, top_entries: usize, expected: &[(&str, &[u8])]) {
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
        seen, top_entries,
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
        assert_eq!(volume.list(&mut stick.device, None).unwrap(), vec![]);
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
        volume.list(&mut stick.device, None).unwrap(),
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
    stick
        .open()
        .delete(&mut stick.device, None, "a.iso")
        .unwrap();
    stick
        .open()
        .delete(&mut stick.device, None, "b.iso")
        .unwrap();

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
    stick
        .open()
        .delete(&mut stick.device, None, "c.iso")
        .unwrap();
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

    stick
        .open()
        .delete(&mut stick.device, None, "ONE.ISO")
        .unwrap();
    assert_eq!(stick.names(), vec!["two.iso".to_string()]);
    stick.assert_fsck_clean();

    stick
        .open()
        .delete(&mut stick.device, None, "two.iso")
        .unwrap();
    assert_eq!(stick.open().free_bytes(), empty);
    assert_eq!(
        stick.open().delete(&mut stick.device, None, "two.iso"),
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
        .allocate(&mut stick.device, None, "lost.iso", data.len() as u64)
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
        volume.allocate(&mut stick.device, None, "huge.iso", free + 1),
        Err(ExfatError::NoSpace {
            needed: free + 1,
            free
        })
    );
    volume
        .allocate(&mut stick.device, None, "exact.iso", free)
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
        .allocate(&mut stick.device, None, "Win11_25H2_English_x64.iso", size)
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
        volume.list(&mut stick.device, None).unwrap(),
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
        .delete(&mut stick.device, None, "win11_25h2_english_x64.ISO")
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
fn a_full_top_folder_grows_and_reuses_the_entries_of_deleted_files() {
    // One-sector clusters give a top folder of 16 entries: three for the
    // volume itself, then four files of three entries each.
    let mut stick = Stick::formatted(8, 1);
    let free = stick.open().free_bytes();
    let system = stick.open().system_bytes();
    for index in 0..4 {
        stick
            .add(&format!("{index}.iso"), &[index as u8; 700])
            .unwrap();
    }
    assert_eq!(stick.open().free_bytes(), free - 4 * 1024);

    // The fifth file needs a second cluster for the folder.
    stick.add("4.iso", &[4; 700]).unwrap();
    assert_eq!(stick.open().free_bytes(), free - 5 * 1024 - 512);
    assert_eq!(stick.open().system_bytes(), system + 512);

    // A deleted file's entries are reused.
    stick
        .open()
        .delete(&mut stick.device, None, "1.iso")
        .unwrap();
    stick.add("5.iso", &[5; 700]).unwrap();
    assert_eq!(stick.names(), ["0.iso", "5.iso", "2.iso", "3.iso", "4.iso"]);

    // And it keeps growing: 40 more files of three entries each.
    for index in 6..46 {
        stick
            .add(&format!("{index}.iso"), &[index as u8; 300])
            .unwrap();
    }
    assert_eq!(stick.names().len(), 45);
    stick.assert_fsck_clean();
    assert_system_reads_tree(
        &mut stick,
        45,
        &[("4.iso", &[4; 700]), ("45.iso", &[45; 300])],
    );
}

#[test]
fn files_are_added_listed_and_deleted_inside_a_folder() {
    let mut stick = Stick::formatted(64, 8);
    let outside = pattern(300_000, 1);
    stick.add("notes.pdf", &outside).unwrap();
    stick
        .open()
        .create_folder(&mut stick.device, "BootPilot", NOW)
        .unwrap();
    let image = pattern(2_000_000, 2);
    let other = pattern(70_000, 3);
    stick
        .add_in(Some("BootPilot"), "ubuntu.iso", &image)
        .unwrap();
    stick
        .add_in(Some("bootpilot"), "rescue.iso", &other)
        .unwrap();

    let volume = stick.open();
    assert_eq!(
        volume.list(&mut stick.device, None).unwrap(),
        vec![
            FileInfo {
                name: "notes.pdf".into(),
                size: 300_000,
                is_directory: false
            },
            FileInfo {
                name: "BootPilot".into(),
                size: 4096,
                is_directory: true
            }
        ]
    );
    assert_eq!(
        stick.names_in(Some("BootPilot")),
        ["ubuntu.iso", "rescue.iso"]
    );
    assert_eq!(
        volume
            .find(&mut stick.device, Some("BootPilot"), "RESCUE.ISO")
            .unwrap()
            .map(|file| file.size),
        Some(70_000)
    );
    assert_eq!(volume.find(&mut stick.device, None, "ubuntu.iso"), Ok(None));
    stick.assert_fsck_clean();
    assert_system_reads_tree(
        &mut stick,
        2,
        &[
            ("notes.pdf", &outside),
            ("BootPilot/ubuntu.iso", &image),
            ("BootPilot/rescue.iso", &other),
        ],
    );

    // The same name may exist in the top folder and in the folder, and
    // each call sees only the folder it names.
    assert_eq!(
        stick.add_in(Some("BootPilot"), "Ubuntu.ISO", &[1; 10]),
        Err(ExfatError::NameExists("Ubuntu.ISO".into()))
    );
    stick.add("ubuntu.iso", &[9; 5000]).unwrap();
    let mut volume = stick.open();
    assert_eq!(
        volume.delete(&mut stick.device, Some("BootPilot"), "notes.pdf"),
        Err(ExfatError::NotFound("notes.pdf".into()))
    );
    volume
        .delete(&mut stick.device, Some("BootPilot"), "ubuntu.iso")
        .unwrap();
    assert_eq!(stick.names(), ["notes.pdf", "BootPilot", "ubuntu.iso"]);
    assert_eq!(stick.names_in(Some("BootPilot")), ["rescue.iso"]);
    stick.assert_fsck_clean();
    assert_system_reads_tree(
        &mut stick,
        3,
        &[
            ("notes.pdf", &outside),
            ("ubuntu.iso", &[9; 5000]),
            ("BootPilot/rescue.iso", &other),
        ],
    );
}

#[test]
fn folders_and_files_are_not_taken_for_each_other() {
    let mut stick = Stick::formatted(8, 8);
    stick.add("plain.txt", &[1; 100]).unwrap();
    let mut volume = stick.open();
    volume
        .create_folder(&mut stick.device, "Folder", NOW)
        .unwrap();

    assert_eq!(
        volume.create_folder(&mut stick.device, "FOLDER", NOW),
        Err(ExfatError::NameExists("FOLDER".into()))
    );
    assert_eq!(
        volume.create_folder(&mut stick.device, "plain.txt", NOW),
        Err(ExfatError::NameExists("plain.txt".into()))
    );
    assert_eq!(
        volume.create_folder(&mut stick.device, "a/b", NOW),
        Err(ExfatError::NameInvalid("a/b".into()))
    );
    assert_eq!(
        volume.list(&mut stick.device, Some("plain.txt")),
        Err(ExfatError::NotAFolder("plain.txt".into()))
    );
    assert_eq!(
        volume.list(&mut stick.device, Some("Missing")),
        Err(ExfatError::NotFound("Missing".into()))
    );
    assert_eq!(
        volume.delete(&mut stick.device, None, "Folder"),
        Err(ExfatError::NotAFile("Folder".into()))
    );
    assert_eq!(
        volume.read_file(&mut stick.device, None, "Folder", 1000),
        Err(ExfatError::NotAFile("Folder".into()))
    );
    assert_eq!(
        volume.write_file(&mut stick.device, None, "Folder", b"x", NOW),
        Err(ExfatError::NotAFile("Folder".into()))
    );
    assert_eq!(
        volume.move_into(&mut stick.device, "Folder", "Folder"),
        Err(ExfatError::NotAFile("Folder".into()))
    );
    assert_eq!(
        volume.move_into(&mut stick.device, "plain.txt", "plain.txt"),
        Err(ExfatError::NotAFolder("plain.txt".into()))
    );
    assert_eq!(stick.names(), ["plain.txt", "Folder"]);
    stick.assert_fsck_clean();
}

#[test]
fn a_folder_grows_in_place_or_through_the_fat() {
    // One-sector clusters: a folder holds 16 entries, five files of three.
    let mut stick = Stick::formatted(8, 1);
    stick
        .open()
        .create_folder(&mut stick.device, "Images", NOW)
        .unwrap();
    // Each file's cluster follows the folder's, so the folder's second
    // cluster cannot: from then on the FAT holds the folder together.
    let files: Vec<(String, Vec<u8>)> = (0..17u8)
        .map(|index| (format!("Images/{index}.iso"), vec![index; 400]))
        .collect();
    for (path, data) in &files {
        stick
            .add_in(Some("Images"), path.trim_start_matches("Images/"), data)
            .unwrap();
    }
    assert_eq!(stick.names_in(Some("Images")).len(), 17);
    let volume = stick.open();
    assert_eq!(
        volume.find(&mut stick.device, None, "Images").unwrap(),
        Some(FileInfo {
            name: "Images".into(),
            size: 4 * 512,
            is_directory: true
        })
    );
    stick.assert_fsck_clean();
    let expected: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(path, data)| (path.as_str(), data.as_slice()))
        .collect();
    assert_system_reads_tree(&mut stick, 1, &expected);

    // A folder made after the files, filled by moving them into it, finds
    // the next cluster free and stays in one piece.
    let mut stick = Stick::formatted(8, 1);
    for index in 0..4u8 {
        stick.add(&format!("{index}.iso"), &[index; 400]).unwrap();
    }
    let mut volume = stick.open();
    volume
        .create_folder(&mut stick.device, "Images", NOW)
        .unwrap();
    for index in 0..4u8 {
        stick
            .add_in(Some("Images"), &format!("in{index}.iso"), &[index; 100])
            .unwrap();
    }
    stick
        .open()
        .delete(&mut stick.device, Some("Images"), "in0.iso")
        .unwrap();
    // The folder is full again after one move; its neighbour is the
    // cluster the deleted file gave back.
    for index in 0..4u8 {
        stick
            .open()
            .move_into(&mut stick.device, &format!("{index}.iso"), "Images")
            .unwrap();
    }
    assert_eq!(stick.names(), ["Images"]);
    assert_eq!(stick.names_in(Some("Images")).len(), 7);
    stick.assert_fsck_clean();
    assert_system_reads_tree(
        &mut stick,
        1,
        &[("Images/3.iso", &[3; 400]), ("Images/in3.iso", &[3; 100])],
    );
}

#[test]
fn a_small_file_is_written_read_and_replaced() {
    let mut stick = Stick::formatted(8, 8);
    let mut volume = stick.open();
    volume
        .create_folder(&mut stick.device, "ventoy", NOW)
        .unwrap();
    let free = volume.free_bytes();

    let first = br#"{ "control": [] }"#.to_vec();
    volume
        .write_file(
            &mut stick.device,
            Some("ventoy"),
            "ventoy.json",
            &first,
            NOW,
        )
        .unwrap();
    assert_eq!(
        volume.read_file(&mut stick.device, Some("ventoy"), "ventoy.json", 1 << 20),
        Ok(first.clone())
    );
    assert_eq!(volume.free_bytes(), free - 4096);
    stick.assert_fsck_clean();

    // Longer than a cluster, then short again: the space of the old
    // contents comes back each time.
    let long = pattern(9000, 5);
    let mut volume = stick.open();
    volume
        .write_file(&mut stick.device, Some("ventoy"), "VENTOY.JSON", &long, NOW)
        .unwrap();
    assert_eq!(volume.free_bytes(), free - 3 * 4096);
    assert_eq!(stick.names_in(Some("ventoy")), ["VENTOY.JSON"]);
    stick.assert_fsck_clean();
    assert_system_reads_tree(&mut stick, 1, &[("ventoy/ventoy.json", &long)]);

    let mut volume = stick.open();
    volume
        .write_file(
            &mut stick.device,
            Some("ventoy"),
            "ventoy.json",
            &first,
            NOW,
        )
        .unwrap();
    assert_eq!(volume.free_bytes(), free - 4096);
    assert_eq!(stick.open().free_bytes(), free - 4096);
    assert_eq!(
        volume.read_file(&mut stick.device, Some("ventoy"), "ventoy.json", 1 << 20),
        Ok(first.clone())
    );
    assert_eq!(
        volume.read_file(&mut stick.device, Some("ventoy"), "ventoy.json", 5),
        Err(ExfatError::TooLarge {
            name: "ventoy.json".into(),
            size: first.len() as u64,
            limit: 5
        })
    );
    assert_eq!(
        volume.write_file(&mut stick.device, Some("ventoy"), "ventoy.json", &[], NOW),
        Err(ExfatError::EmptyFile)
    );
    stick.assert_fsck_clean();
    assert_system_reads_tree(&mut stick, 1, &[("ventoy/ventoy.json", &first)]);
}

#[test]
fn a_file_in_pieces_is_read_and_replaced_through_the_fat() {
    // Free space in pieces of one cluster: a hole between files that stay.
    let mut stick = Stick::formatted(8, 8);
    for index in 0..6u8 {
        stick.add(&format!("{index}.bin"), &[index; 4096]).unwrap();
    }
    let mut volume = stick.open();
    for name in ["0.bin", "2.bin", "4.bin"] {
        volume.delete(&mut stick.device, None, name).unwrap();
    }
    let free = volume.free_bytes();
    // Fill everything after the files, so only the holes are left.
    let tail = free - 3 * 4096;
    let allocation = volume
        .allocate(&mut stick.device, None, "tail.bin", tail)
        .unwrap();
    volume.commit(&mut stick.device, &allocation, NOW).unwrap();

    let data = pattern(10_000, 9);
    volume
        .write_file(&mut stick.device, None, "pieces.json", &data, NOW)
        .unwrap();
    assert_eq!(volume.free_bytes(), 0);
    assert_eq!(
        volume.read_file(&mut stick.device, None, "pieces.json", 1 << 20),
        Ok(data.clone())
    );
    assert_eq!(
        volume.write_file(&mut stick.device, None, "pieces.json", &[1; 10], NOW),
        Err(ExfatError::NoSpace {
            needed: 10,
            free: 0
        })
    );
    stick.assert_fsck_clean();

    volume.delete(&mut stick.device, None, "tail.bin").unwrap();
    volume
        .write_file(&mut stick.device, None, "pieces.json", &[7; 5000], NOW)
        .unwrap();
    assert_eq!(volume.free_bytes(), free - 2 * 4096);
    stick.assert_fsck_clean();
    assert_system_reads_tree(
        &mut stick,
        4,
        &[("pieces.json", &[7; 5000]), ("1.bin", &[1; 4096])],
    );
}

#[test]
fn moving_a_file_into_a_folder_moves_only_its_entries() {
    let mut stick = Stick::formatted(64, 8);
    let whole = pattern(3_000_000, 4);
    stick.add("big.iso", &whole).unwrap();
    stick.add("stays.txt", &[2; 50]).unwrap();
    let mut volume = stick.open();
    volume
        .create_folder(&mut stick.device, "BootPilot", NOW)
        .unwrap();
    stick
        .add_in(Some("BootPilot"), "taken.iso", &[3; 50])
        .unwrap();
    stick.add("taken.iso", &[4; 50]).unwrap();

    let mut volume = stick.open();
    let free = volume.free_bytes();
    let heap = {
        let boot = stick.sectors(0, 1);
        u64::from(u32::from_le_bytes(boot[88..92].try_into().unwrap()))
    };
    let data_before = stick.sectors(heap, stick.region.sectors - heap);
    volume
        .move_into(&mut stick.device, "BIG.iso", "BootPilot")
        .unwrap();
    assert_eq!(
        volume.move_into(&mut stick.device, "taken.iso", "BootPilot"),
        Err(ExfatError::NameExists("taken.iso".into()))
    );
    assert_eq!(
        volume.move_into(&mut stick.device, "gone.iso", "BootPilot"),
        Err(ExfatError::NotFound("gone.iso".into()))
    );
    assert_eq!(
        volume.move_into(&mut stick.device, "stays.txt", "Nowhere"),
        Err(ExfatError::NotFound("Nowhere".into()))
    );

    assert_eq!(volume.free_bytes(), free);
    assert_eq!(stick.names(), ["stays.txt", "BootPilot", "taken.iso"]);
    assert_eq!(stick.names_in(Some("BootPilot")), ["taken.iso", "big.iso"]);
    // Nothing but folder entries changed: two sectors at most differ.
    let data_after = stick.sectors(heap, stick.region.sectors - heap);
    let changed = data_before
        .chunks(SECTOR)
        .zip(data_after.chunks(SECTOR))
        .filter(|(before, after)| before != after)
        .count();
    assert_eq!(changed, 2);
    stick.assert_fsck_clean();
    assert_system_reads_tree(
        &mut stick,
        3,
        &[
            ("BootPilot/big.iso", &whole),
            ("BootPilot/taken.iso", &[3; 50]),
            ("taken.iso", &[4; 50]),
            ("stays.txt", &[2; 50]),
        ],
    );
}

#[test]
fn work_in_one_folder_leaves_everything_else_on_the_volume_as_it_was() {
    let mut stick = Stick::formatted(64, 8);
    stick.add("holiday.jpg", &pattern(500_000, 11)).unwrap();
    stick
        .open()
        .create_folder(&mut stick.device, "Documents", NOW)
        .unwrap();
    stick
        .add_in(Some("Documents"), "thesis.odt", &pattern(900_000, 12))
        .unwrap();
    stick.add("old.iso", &pattern(1_000_000, 13)).unwrap();
    stick
        .open()
        .delete(&mut stick.device, None, "old.iso")
        .unwrap();
    stick.add("taxes.ods", &pattern(40_000, 14)).unwrap();
    let mut volume = stick.open();
    volume
        .create_folder(&mut stick.device, "BootPilot", NOW)
        .unwrap();

    // The clusters in use before, and those of the images folder.
    let boot = stick.sectors(0, 1);
    let field = |offset: usize| {
        u64::from(u32::from_le_bytes(
            boot[offset..offset + 4].try_into().unwrap(),
        ))
    };
    let (heap, clusters) = (field(88), field(92));
    let bitmap = stick.sectors(heap, 8);
    let used_before: Vec<bool> = (0..clusters as usize)
        .map(|index| bitmap[index / 8] & (1 << (index % 8)) != 0)
        .collect();
    let folder_cluster = {
        let root = stick.sectors(heap + field(96).saturating_sub(2) * 8, 8);
        let entry = root
            .chunks(ENTRY_LEN)
            .position(|entry| entry[0] == ENTRY_NAME && entry[2] == b'B' && entry[4] == b'o')
            .unwrap();
        let stream = &root[(entry - 1) * ENTRY_LEN..entry * ENTRY_LEN];
        u32::from_le_bytes(stream[20..24].try_into().unwrap()) as usize - 2
    };
    let before = stick.sectors(0, stick.region.sectors);

    // An image is added to the folder and deleted again.
    let image = pattern(3_000_000, 15);
    stick
        .add_in(Some("BootPilot"), "ubuntu.iso", &image)
        .unwrap();
    let with_image = stick.sectors(0, stick.region.sectors);
    stick
        .open()
        .delete(&mut stick.device, Some("BootPilot"), "ubuntu.iso")
        .unwrap();
    let after = stick.sectors(0, stick.region.sectors);

    let outside = |sector: usize| {
        let Some(in_heap) = sector.checked_sub(heap as usize) else {
            return true;
        };
        let cluster = in_heap / 8;
        cluster >= clusters as usize || (used_before[cluster] && cluster != folder_cluster)
    };
    // After the add, only the FAT and the allocation bitmap may differ
    // outside the folder and the space that was free.
    let fat = field(80) as usize..heap as usize;
    for (sector, (old, new)) in before
        .chunks(SECTOR)
        .zip(with_image.chunks(SECTOR))
        .enumerate()
    {
        let is_bitmap = (heap as usize..heap as usize + 8).contains(&sector);
        if outside(sector) && !fat.contains(&sector) && !is_bitmap {
            assert!(old == new, "adding changed sector {sector}");
        }
    }
    // After the delete nothing at all differs there.
    for (sector, (old, new)) in before.chunks(SECTOR).zip(after.chunks(SECTOR)).enumerate() {
        if outside(sector) {
            assert!(old == new, "adding and deleting changed sector {sector}");
        }
    }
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
        Err(ExfatError::Corrupt(_) | ExfatError::Damaged(_))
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
        Self::of(stick)
    }

    /// A volume whose first entry is a folder with one image in it.
    fn with_folder() -> Self {
        let mut stick = Stick::formatted(8, 8);
        stick
            .open()
            .create_folder(&mut stick.device, "BootPilot", NOW)
            .unwrap();
        stick
            .add_in(Some("BootPilot"), "victim.iso", &[0x5A; 10_000])
            .unwrap();
        Self::of(stick)
    }

    fn of(mut stick: Stick) -> Self {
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
        let result = volume.delete(&mut self.stick.device, None, "victim.iso");
        assert!(
            matches!(result, Err(ExfatError::Corrupt(_) | ExfatError::Damaged(_))),
            "{result:?}"
        );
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
            volume.allocate(&mut stick.device, None, "huge.iso", size),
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
    assert!(matches!(
        opened,
        Err(ExfatError::Corrupt(_) | ExfatError::Damaged(_))
    ));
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
        matches!(opened, Err(ExfatError::Corrupt(_) | ExfatError::Damaged(_))),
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
            matches!(opened, Err(ExfatError::Corrupt(_) | ExfatError::Damaged(_))),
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
        matches!(opened, Err(ExfatError::Corrupt(_) | ExfatError::Damaged(_))),
        "{:?}",
        opened.err()
    );
}

#[test]
fn a_folder_recorded_with_impossible_clusters_is_not_opened_or_written_to() {
    // Each change gets the top folder's cluster and the folder's stream entry.
    type Change = fn(u32, &mut [u8]);
    let changes: [(&str, Change); 6] = [
        ("no size", |_, stream| {
            stream[8..16].fill(0);
            stream[24..32].fill(0);
        }),
        ("a size that is no whole number of clusters", |_, stream| {
            stream[24..32].copy_from_slice(&5000u64.to_le_bytes());
        }),
        ("the top folder's cluster", |root_cluster, stream| {
            stream[20..24].copy_from_slice(&root_cluster.to_le_bytes());
        }),
        ("a cluster past the end", |_, stream| {
            stream[20..24].copy_from_slice(&0x00FF_FFFFu32.to_le_bytes());
        }),
        ("clusters that are free", |_, stream| {
            stream[20..24].copy_from_slice(&900u32.to_le_bytes());
        }),
        ("more than is ever read", |_, stream| {
            stream[24..32].copy_from_slice(&(64u64 << 20).to_le_bytes());
        }),
    ];
    for (what, change) in changes {
        let mut damaged = Damaged::with_folder();
        let root_cluster = damaged.root_cluster;
        damaged.edit_file(|stream| change(root_cluster, stream));
        let before = damaged.stick.sectors(0, damaged.stick.region.sectors);

        let mut volume = damaged.stick.open();
        let device = &mut damaged.stick.device;
        let folder = Some("BootPilot");
        let refused = |result: Result<(), ExfatError>| {
            assert!(
                matches!(
                    result,
                    Err(ExfatError::Corrupt(_)
                        | ExfatError::Damaged(_)
                        | ExfatError::TooLarge { .. })
                ),
                "a folder with {what}: {result:?}"
            );
        };
        refused(volume.list(device, folder).map(drop));
        refused(volume.allocate(device, folder, "new.iso", 100).map(drop));
        refused(volume.delete(device, folder, "victim.iso"));
        refused(volume.write_file(device, folder, "ventoy.json", b"{}", NOW));
        refused(
            volume
                .read_file(device, folder, "victim.iso", 1 << 20)
                .map(drop),
        );
        assert!(
            before == damaged.stick.sectors(0, damaged.stick.region.sectors),
            "a folder with {what} was written to"
        );
    }
}

#[test]
fn a_small_file_recorded_with_impossible_clusters_is_not_read_or_replaced() {
    let mut damaged = Damaged::new();
    let root_cluster = damaged.root_cluster;
    damaged.edit_file(|stream| stream[20..24].copy_from_slice(&root_cluster.to_le_bytes()));
    let before = damaged.stick.sectors(0, damaged.stick.region.sectors);
    let mut volume = damaged.stick.open();
    let device = &mut damaged.stick.device;
    assert!(matches!(
        volume.read_file(device, None, "victim.iso", 1 << 20),
        Err(ExfatError::Corrupt(_) | ExfatError::Damaged(_))
    ));
    assert!(matches!(
        volume.write_file(device, None, "victim.iso", b"new", NOW),
        Err(ExfatError::Corrupt(_) | ExfatError::Damaged(_))
    ));
    assert!(before == damaged.stick.sectors(0, damaged.stick.region.sectors));

    // A file that says less of it was written than it is long reads as
    // zeros from there on.
    let mut damaged = Damaged::new();
    damaged.edit_file(|stream| stream[8..16].copy_from_slice(&100u64.to_le_bytes()));
    let volume = damaged.stick.open();
    let data = volume
        .read_file(&mut damaged.stick.device, None, "victim.iso", 1 << 20)
        .unwrap();
    assert_eq!(data.len(), 10_000);
    assert!(data[..100].iter().all(|&byte| byte == 0x5A));
    assert!(data[100..].iter().all(|&byte| byte == 0));
}

#[test]
fn a_file_whose_entries_reach_into_the_next_file_is_refused() {
    // The first file's entry count is raised by three, so that its entries
    // seem to include the three of the file after it.
    let mut damaged = Damaged::new();
    damaged.stick.add("next.iso", &[7; 5000]).unwrap();
    damaged.edit_root(|root| {
        let file = root
            .chunks(ENTRY_LEN)
            .position(|entry| entry[0] == ENTRY_FILE)
            .unwrap();
        root[file * ENTRY_LEN + 1] += 3;
        // The checksum over all six entries, as someone building such a
        // volume on purpose would store it.
        let sum = entry_set_checksum(&root[file * ENTRY_LEN..(file + 6) * ENTRY_LEN]);
        root[file * ENTRY_LEN + 2..file * ENTRY_LEN + 4].copy_from_slice(&sum.to_le_bytes());
    });
    let before = damaged.stick.sectors(0, damaged.stick.region.sectors);
    let mut volume = damaged.stick.open();
    let device = &mut damaged.stick.device;
    assert!(matches!(
        volume.list(device, None),
        Err(ExfatError::Corrupt(_) | ExfatError::Damaged(_))
    ));
    assert!(matches!(
        volume.delete(device, None, "victim.iso"),
        Err(ExfatError::Corrupt(_) | ExfatError::Damaged(_))
    ));
    assert!(matches!(
        volume.write_file(device, None, "victim.iso", b"new", NOW),
        Err(ExfatError::Corrupt(_) | ExfatError::Damaged(_))
    ));
    assert!(before == damaged.stick.sectors(0, damaged.stick.region.sectors));
}

#[test]
fn a_file_that_claims_the_clusters_of_its_own_folder_is_not_freed() {
    let mut damaged = Damaged::with_folder();
    // The folder's first cluster, from its stream entry in the top folder.
    let at = damaged.cluster(damaged.root_cluster);
    let root = damaged.stick.sectors(at, damaged.cluster_sectors);
    let file = root
        .chunks(ENTRY_LEN)
        .position(|entry| entry[0] == ENTRY_FILE)
        .unwrap();
    let folder_cluster =
        u32::from_le_bytes(root[(file + 1) * ENTRY_LEN + 20..][..4].try_into().unwrap());
    // The image inside the folder is made to start there.
    let inside = damaged.cluster(folder_cluster);
    let mut entries = damaged.stick.sectors(inside, 1);
    entries[ENTRY_LEN + 20..ENTRY_LEN + 24].copy_from_slice(&folder_cluster.to_le_bytes());
    let sum = entry_set_checksum(&entries[..3 * ENTRY_LEN]);
    entries[2..4].copy_from_slice(&sum.to_le_bytes());
    damaged.stick.put(inside, &entries);

    let before = damaged.stick.sectors(0, damaged.stick.region.sectors);
    let mut volume = damaged.stick.open();
    let device = &mut damaged.stick.device;
    let folder = Some("BootPilot");
    assert!(matches!(
        volume.delete(device, folder, "victim.iso"),
        Err(ExfatError::Corrupt(_) | ExfatError::Damaged(_))
    ));
    assert!(matches!(
        volume.write_file(device, folder, "victim.iso", b"new", NOW),
        Err(ExfatError::Corrupt(_) | ExfatError::Damaged(_))
    ));
    assert!(before == damaged.stick.sectors(0, damaged.stick.region.sectors));
}

#[test]
fn a_file_that_claims_free_clusters_is_not_freed_or_replaced() {
    // The file is said to start where nothing has been allocated.
    let mut damaged = Damaged::new();
    damaged.edit_file(|stream| stream[20..24].copy_from_slice(&900u32.to_le_bytes()));
    let before = damaged.stick.sectors(0, damaged.stick.region.sectors);
    let mut volume = damaged.stick.open();
    let device = &mut damaged.stick.device;
    assert!(matches!(
        volume.delete(device, None, "victim.iso"),
        Err(ExfatError::Corrupt(_) | ExfatError::Damaged(_))
    ));
    assert!(matches!(
        volume.write_file(device, None, "victim.iso", b"new", NOW),
        Err(ExfatError::Corrupt(_) | ExfatError::Damaged(_))
    ));
    assert!(before == damaged.stick.sectors(0, damaged.stick.region.sectors));
}

// --- The examination made before a volume is changed --------------------

/// A device that counts what is read from it.
struct Counting<'a> {
    inner: &'a mut EmulatedBlockDevice,
    reads: u64,
    bytes: u64,
    writes: u64,
}

impl BlockDevice for Counting<'_> {
    fn facts(&self) -> &DeviceFacts {
        self.inner.facts()
    }
    fn read_blocks(
        &mut self,
        lba: u64,
        buf: &mut [u8],
    ) -> Result<(), bootpilot_usbio::DeviceError> {
        self.reads += 1;
        self.bytes += buf.len() as u64;
        self.inner.read_blocks(lba, buf)
    }
    fn write_blocks(&mut self, lba: u64, data: &[u8]) -> Result<(), bootpilot_usbio::DeviceError> {
        self.writes += 1;
        self.inner.write_blocks(lba, data)
    }
    fn flush(&mut self) -> Result<(), bootpilot_usbio::DeviceError> {
        self.inner.flush()
    }
}

#[test]
fn examining_a_volume_with_thousands_of_files_reads_its_folders_and_little_else() {
    // A 4 GiB volume with the 128 KiB clusters of a large drive: 100
    // folders of 30 files each, 100 more files in the top folder, and one
    // file of 1.5 GiB in two pieces, held together by 12,000 FAT entries.
    // File data is never written: the image file stays sparse.
    let mut stick = Stick::formatted(4096, 256);
    let mut volume = stick.open();
    let device = &mut stick.device;
    let mut add = |volume: &mut Volume, folder: Option<&str>, name: &str, size: u64| {
        let allocation = volume.allocate(device, folder, name, size).unwrap();
        volume.commit(device, &allocation, NOW).unwrap();
    };
    add(&mut volume, None, "first.bin", 500 << 20);
    add(&mut volume, None, "wall.bin", 1);
    volume.delete(&mut stick.device, None, "first.bin").unwrap();
    let device = &mut stick.device;
    let mut add = |volume: &mut Volume, folder: Option<&str>, name: &str, size: u64| {
        let allocation = volume.allocate(device, folder, name, size).unwrap();
        volume.commit(device, &allocation, NOW).unwrap();
    };
    for index in 0..100 {
        add(
            &mut volume,
            None,
            &format!("photo of the holidays {index:04}.jpg"),
            300_000,
        );
    }
    for folder in 0..100 {
        let name = format!("Folder number {folder:03}");
        volume.create_folder(&mut stick.device, &name, NOW).unwrap();
        let device = &mut stick.device;
        for index in 0..30 {
            let file = format!("a document with a usual name {index:02}.odt");
            let allocation = volume.allocate(device, Some(&name), &file, 70_000).unwrap();
            volume.commit(device, &allocation, NOW).unwrap();
        }
    }
    let free = volume.free_bytes();
    let device = &mut stick.device;
    let allocation = volume
        .allocate(device, None, "in two pieces.iso", free - (64 << 20))
        .unwrap();
    assert_eq!(volume.extents(&allocation).len(), 2);
    volume.commit(device, &allocation, NOW).unwrap();

    let volume = stick.open();
    let mut counting = Counting {
        inner: &mut stick.device,
        reads: 0,
        bytes: 0,
        writes: 0,
    };
    let started = std::time::Instant::now();
    let items = volume.census(&mut counting).unwrap();
    let took = started.elapsed();
    let files = items.iter().filter(|item| item.kind == Kind::File).count();
    let folders = items
        .iter()
        .filter(|item| item.kind == Kind::Folder)
        .count();
    eprintln!(
        "examined {files} files in {folders} folders: {} reads, {} bytes, {took:?}",
        counting.reads, counting.bytes
    );
    assert_eq!((files, folders), (3102, 101));
    assert_eq!(counting.writes, 0);
    // Every folder is read to the end of its clusters, used or not: 101
    // folders of one 128 KiB cluster each are 13 MB. The FAT of the file
    // in pieces is read 64 KiB at a time.
    assert!(counting.bytes < 14 << 20, "{} bytes read", counting.bytes);
    assert!(counting.reads < 300, "{} reads", counting.reads);

    // Whoever watches is told after every folder how far it has come.
    let mut seen = Vec::new();
    let checked = volume
        .verify(&mut stick.device, &mut |progress| seen.push(progress))
        .unwrap();
    assert_eq!((checked.folders, checked.lost_bytes), (101, 0));
    assert_eq!(seen.len(), 101);
    assert_eq!(seen[0].folders, 1);
    assert_eq!(
        seen[100],
        Progress {
            folders: 101,
            bytes: 101 * 128 * 1024
        }
    );
    stick.assert_fsck_clean();
}

#[test]
fn a_volume_that_contradicts_itself_is_not_written_to() {
    // Two files, the second in three clusters, and a folder with a file.
    let build = || {
        let mut damaged = Damaged::new();
        damaged.stick.add("second.iso", &[7; 9000]).unwrap();
        let mut volume = damaged.stick.open();
        volume
            .create_folder(&mut damaged.stick.device, "Photos", NOW)
            .unwrap();
        damaged
            .stick
            .add_in(Some("Photos"), "one.jpg", &[9; 100])
            .unwrap();
        damaged
    };
    // Entry 4 of the top folder is the stream entry of victim.iso, entry
    // 7 that of second.iso: three entries of the volume come first.
    type Change = fn(&mut [u8]);
    let changes: [(&str, Change, &str); 6] = [
        (
            "two files in the same clusters",
            |root| {
                let first: [u8; 4] = root[4 * ENTRY_LEN + 20..][..4].try_into().unwrap();
                root[7 * ENTRY_LEN + 20..][..4].copy_from_slice(&first);
            },
            "also belongs to something else",
        ),
        (
            "a file in clusters that are free",
            |root| root[7 * ENTRY_LEN + 20..][..4].copy_from_slice(&1000u32.to_le_bytes()),
            "marked as free",
        ),
        (
            "a file written further than it is long",
            |root| root[7 * ENTRY_LEN + 8..][..8].copy_from_slice(&9001u64.to_le_bytes()),
            "written further than it is long",
        ),
        (
            "a wrong name hash",
            |root| root[7 * ENTRY_LEN + 4] ^= 1,
            "wrong name hash",
        ),
        (
            "an empty file with clusters",
            |root| {
                root[7 * ENTRY_LEN + 8..][..8].fill(0);
                root[7 * ENTRY_LEN + 24..][..8].fill(0);
            },
            "empty and yet recorded with clusters",
        ),
        (
            "a file in one run that says the FAT holds it together",
            // The FAT was never written for it: its chain leads nowhere.
            |root| root[7 * ENTRY_LEN + 1] &= !2,
            "second.iso",
        ),
    ];
    for (what, change, why) in changes {
        let mut damaged = build();
        damaged.edit_root(change);
        let before = damaged.stick.sectors(0, damaged.stick.region.sectors);
        let mut volume = damaged.stick.open();
        let device = &mut damaged.stick.device;

        let found = volume.verify(device, &mut |_| {}).map(drop);
        match &found {
            Err(ExfatError::Damaged(problem)) => {
                assert!(problem.contains(why), "{what}: {problem}")
            }
            other => panic!("{what}: {other:?}"),
        }
        // Whatever is asked, and wherever on the volume: nothing is
        // written. Reading still works.
        let refused = |result: Result<(), ExfatError>| assert_eq!(result, found, "{what}");
        refused(volume.allocate(device, None, "new.iso", 10).map(drop));
        refused(
            volume
                .allocate(device, Some("Photos"), "new.jpg", 10)
                .map(drop),
        );
        refused(volume.delete(device, None, "victim.iso"));
        refused(volume.delete(device, Some("Photos"), "one.jpg"));
        refused(volume.create_folder(device, "New", NOW));
        refused(volume.write_file(device, Some("Photos"), "new.txt", b"x", NOW));
        refused(volume.move_into(device, "victim.iso", "Photos"));
        assert_eq!(
            volume.list(device, Some("Photos")).unwrap().len(),
            1,
            "{what}"
        );
        assert!(
            before == damaged.stick.sectors(0, damaged.stick.region.sectors),
            "{what}: the volume was written to"
        );
    }
}

#[test]
fn damage_deep_inside_a_folder_the_operation_never_opens_stops_it_too() {
    let mut damaged = Damaged::new();
    let mut volume = damaged.stick.open();
    volume
        .create_folder(&mut damaged.stick.device, "Photos", NOW)
        .unwrap();
    volume
        .create_folder(&mut damaged.stick.device, "BootPilot", NOW)
        .unwrap();
    damaged
        .stick
        .add_in(Some("Photos"), "one.jpg", &[9; 100])
        .unwrap();

    // one.jpg, inside Photos, is said to lie where victim.iso does.
    let root = damaged
        .stick
        .sectors(damaged.cluster(damaged.root_cluster), 8);
    let victim_first: [u8; 4] = root[4 * ENTRY_LEN + 20..][..4].try_into().unwrap();
    let photos_first = u32::from_le_bytes(root[7 * ENTRY_LEN + 20..][..4].try_into().unwrap());
    let at = damaged.cluster(photos_first);
    let mut entries = damaged.stick.sectors(at, 1);
    entries[ENTRY_LEN + 20..ENTRY_LEN + 24].copy_from_slice(&victim_first);
    let sum = entry_set_checksum(&entries[..3 * ENTRY_LEN]);
    entries[2..4].copy_from_slice(&sum.to_le_bytes());
    damaged.stick.put(at, &entries);

    let before = damaged.stick.sectors(0, damaged.stick.region.sectors);
    let mut volume = damaged.stick.open();
    let device = &mut damaged.stick.device;
    // Deleting victim.iso would free a cluster that one.jpg points at.
    assert!(matches!(
        volume.delete(device, None, "victim.iso"),
        Err(ExfatError::Damaged(_))
    ));
    assert!(matches!(
        volume.allocate(device, Some("BootPilot"), "new.iso", 10),
        Err(ExfatError::Damaged(_))
    ));
    assert!(before == damaged.stick.sectors(0, damaged.stick.region.sectors));
}

#[test]
fn clusters_in_use_that_belong_to_nothing_are_no_reason_to_refuse() {
    // What an interrupted copy leaves: space marked as taken, no file.
    let mut damaged = Damaged::new();
    let bitmap = damaged.heap;
    let mut sector = damaged.stick.sectors(bitmap, 1);
    sector[100] = 0xFF;
    damaged.stick.put(bitmap, &sector);

    let volume = damaged.stick.open();
    let free = volume.free_bytes();
    assert!(volume
        .verify(&mut damaged.stick.device, &mut |_| {})
        .is_ok());
    damaged.stick.add("more.iso", &[1; 5000]).unwrap();
    let mut volume = damaged.stick.open();
    volume
        .delete(&mut damaged.stick.device, None, "victim.iso")
        .unwrap();
    assert_eq!(volume.free_bytes(), free - 8192 + 12_288);
    assert_eq!(damaged.stick.names(), ["more.iso"]);
}

#[test]
fn a_folder_with_entries_after_its_end_is_read_but_not_written_to() {
    // The first file's entry is turned into the mark that ends a folder:
    // the files after it are still there, and no longer listed.
    let mut damaged = Damaged::new();
    damaged.stick.add("after.iso", &[3; 100]).unwrap();
    damaged.edit_root(|root| {
        let file = root
            .chunks(ENTRY_LEN)
            .position(|entry| entry[0] == ENTRY_FILE)
            .unwrap();
        root[file * ENTRY_LEN] = 0;
    });
    let before = damaged.stick.sectors(0, damaged.stick.region.sectors);
    let mut volume = damaged.stick.open();
    let device = &mut damaged.stick.device;
    assert_eq!(volume.list(device, None), Ok(vec![]));
    for result in [
        volume.allocate(device, None, "new.iso", 10).map(drop),
        volume.create_folder(device, "BootPilot", NOW),
        volume.write_file(device, None, "new.txt", b"x", NOW),
    ] {
        match result {
            Err(ExfatError::Damaged(why)) => assert!(why.contains("after the one that ends it")),
            other => panic!("{other:?}"),
        }
    }
    assert!(before == damaged.stick.sectors(0, damaged.stick.region.sectors));
}

#[test]
fn what_fsck_would_fault_is_read_and_not_written_to() {
    // Each of these is a volume that reads without trouble and that
    // fsck.exfat finds fault with. They were found by having that program
    // judge every volume the fuzz targets changed.
    type Change = fn(&mut Damaged);
    let changes: [(&str, Change); 9] = [
        ("longer than its partition", |damaged| {
            damaged.edit_boot(|boot| boot[72..80].copy_from_slice(&(1u64 << 30).to_le_bytes()))
        }),
        ("version 1.0", |damaged| {
            damaged.edit_boot(|boot| boot[104] = 5)
        }),
        ("exactly one FAT", |damaged| {
            damaged.edit_boot(|boot| boot[110] = 2)
        }),
        ("must be zero", |damaged| {
            damaged.edit_boot(|boot| boot[40] = 1)
        }),
        ("copies of the boot region's checksum", |damaged| {
            let mut sector = damaged.stick.sectors(11, 1);
            sector[300] ^= 1;
            damaged.stick.put(11, &sector);
        }),
        ("2 allocation bitmaps", |damaged| {
            damaged.edit_root(|root| {
                let end = root
                    .chunks(ENTRY_LEN)
                    .position(|entry| entry[0] == 0)
                    .unwrap();
                let bitmap: Vec<u8> = root[ENTRY_LEN..2 * ENTRY_LEN].to_vec();
                root[end * ENTRY_LEN..(end + 1) * ENTRY_LEN].copy_from_slice(&bitmap);
            })
        }),
        ("a kind (0xc1) that does not belong", |damaged| {
            damaged.edit_root(|root| {
                let end = root
                    .chunks(ENTRY_LEN)
                    .position(|entry| entry[0] == 0)
                    .unwrap();
                root[end * ENTRY_LEN] = ENTRY_NAME;
            })
        }),
        ("not as long as its entry says", |damaged| {
            // victim.iso is said to be called victim.is: a letter is left
            // over in its name's entry.
            damaged.edit_file(|stream| stream[3] -= 1)
        }),
        ("different number of entries", |damaged| {
            // The file is given a second, empty entry for its name.
            damaged.edit_root(|root| {
                let file = root
                    .chunks(ENTRY_LEN)
                    .position(|entry| entry[0] == ENTRY_FILE)
                    .unwrap();
                root[file * ENTRY_LEN + 1] += 1;
                let extra = (file + 3) * ENTRY_LEN;
                root[extra..extra + ENTRY_LEN].fill(0);
                root[extra] = ENTRY_NAME;
            })
        }),
    ];
    for (why, change) in changes {
        let mut damaged = Damaged::new();
        change(&mut damaged);
        let before = damaged.stick.sectors(0, damaged.stick.region.sectors);
        let mut volume = match Volume::open(&mut damaged.stick.device, damaged.stick.region) {
            Ok(volume) => volume,
            // The two about a file's name make its folder unreadable.
            Err(ExfatError::Corrupt(problem)) => {
                assert!(problem.contains(why), "{why}: {problem}");
                continue;
            }
            Err(other) => panic!("{why}: {other:?}"),
        };
        let device = &mut damaged.stick.device;
        let refused = |result: Result<(), ExfatError>| match result {
            Err(ExfatError::Damaged(problem) | ExfatError::Corrupt(problem)) => {
                assert!(problem.contains(why), "{why}: {problem}")
            }
            other => panic!("{why}: {other:?}"),
        };
        refused(volume.verify(device, &mut |_| {}).map(drop));
        refused(volume.allocate(device, None, "new.iso", 10).map(drop));
        refused(volume.delete(device, None, "victim.iso"));
        refused(volume.create_folder(device, "New", NOW));
        assert!(
            before == damaged.stick.sectors(0, damaged.stick.region.sectors),
            "{why}: the volume was written to"
        );
    }
}

impl Damaged {
    /// Marks clusters as in use in the allocation bitmap, by their index.
    fn mark_used(&mut self, indexes: std::ops::Range<u32>) {
        let root = self.stick.sectors(self.cluster(self.root_cluster), 1);
        let entry = root
            .chunks(ENTRY_LEN)
            .find(|entry| entry[0] == ENTRY_BITMAP)
            .unwrap();
        let at = self.cluster(u32::from_le_bytes(entry[20..24].try_into().unwrap()));
        let mut bitmap = self.stick.sectors(at, self.cluster_sectors);
        for index in indexes {
            bitmap[index as usize / 8] |= 1 << (index % 8);
        }
        self.stick.put(at, &bitmap);
    }
}

#[test]
fn space_that_belongs_to_no_file_is_counted_and_stops_nothing() {
    // What a copy leaves that was cut short between marking its clusters
    // and recording the file: three clusters in use, and nobody's.
    let mut damaged = Damaged::new();
    let boot = damaged.stick.sectors(0, 1);
    let clusters = u32::from_le_bytes(boot[92..96].try_into().unwrap());
    damaged.mark_used(clusters - 3..clusters);

    let mut volume = damaged.stick.open();
    let cluster = volume.cluster_bytes();
    let device = &mut damaged.stick.device;
    let checked = volume.verify(device, &mut |_| {}).unwrap();
    assert_eq!(checked.lost_bytes, 3 * cluster);

    // The volume is changed as any other, and the lost space is neither
    // handed out nor freed.
    volume.delete(device, None, "victim.iso").unwrap();
    let free = volume.free_bytes();
    assert!(matches!(
        volume.allocate(device, None, "all of it.iso", free + 1),
        Err(ExfatError::NoSpace { .. })
    ));
    let allocation = volume.allocate(device, None, "new.iso", free).unwrap();
    volume.commit(device, &allocation, NOW).unwrap();
    let checked = damaged
        .stick
        .open()
        .verify(&mut damaged.stick.device, &mut |_| {})
        .unwrap();
    assert_eq!(checked.lost_bytes, 3 * cluster);
}

#[test]
fn a_volume_with_more_folders_than_are_read_is_refused_and_says_so() {
    // One folder made to claim more than the gibibyte of folders that is
    // read before a change: 8,193 clusters of 128 KiB, all marked as in
    // use. That is refused before the folder is read.
    let mut stick = Stick::formatted(1200, 256);
    stick
        .open()
        .create_folder(&mut stick.device, "Huge", NOW)
        .unwrap();
    let mut damaged = Damaged::of(stick);
    let claimed = 8193u32;
    let mut first = 0;
    damaged.edit_file(|stream| {
        first = u32::from_le_bytes(stream[20..24].try_into().unwrap());
        let size = (u64::from(claimed) * 128 * 1024).to_le_bytes();
        stream[8..16].copy_from_slice(&size);
        stream[24..32].copy_from_slice(&size);
    });
    damaged.mark_used(first - 2..first - 2 + claimed);
    let before = damaged.stick.sectors(0, 4096);

    let mut volume = damaged.stick.open();
    let device = &mut damaged.stick.device;
    let too_many = ExfatError::TooManyFolders { limit: 1 << 30 };
    let refusal = Err(too_many.clone());
    assert_eq!(volume.verify(device, &mut |_| {}).map(drop), refusal);
    assert_eq!(
        volume.allocate(device, None, "new.iso", 10).map(drop),
        refusal
    );
    assert_eq!(volume.create_folder(device, "New", NOW), refusal);
    assert!(too_many
        .to_string()
        .starts_with("the drive has too many folders to check"));
    assert!(before == damaged.stick.sectors(0, 4096));
}

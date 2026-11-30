//! A Ventoy drive whose partition table, EFI label and exFAT volume are
//! damaged, used the way the app uses one: listed, added to, deleted from,
//! and its images moved into the images folder.
#![no_main]

use std::sync::{Arc, OnceLock};

use bootpilot_fuzz::{
    add_file, damage, fsck, name, repair_checksums, size, ventoy_base, Drive, Input, Map, Watch,
    DATA_SECTORS, DATA_START, SECTOR,
};
use bootpilot_jobs::multiboot::{delete_image, glance_library, move_images, read_library};
use bootpilot_ventoy::library;
use libfuzzer_sys::fuzz_target;

type Base = (u64, Arc<bootpilot_fuzz::Sectors>);
static BASE: OnceLock<Base> = OnceLock::new();

fuzz_target!(|data: &[u8]| {
    let (block_count, base) = BASE.get_or_init(ventoy_base);
    let mut drive = Drive::new(*block_count, Arc::clone(base));
    let map = Map::of(&drive);
    let mut input = Input::new(data);
    let repairs = input.byte();
    damage(&mut drive, &map, &mut input);
    repair_checksums(&mut drive, &map, repairs);
    // Damage outside the volume: the partition table, where a GUID
    // partition table would be, and the EFI partition's first sector.
    let efi_start = DATA_START + DATA_SECTORS;
    for _ in 0..input.byte() % 5 {
        let lba = match input.byte() % 5 {
            0 | 1 => 0,
            2 => 1,
            3 => 2,
            _ => efi_start,
        };
        let within = usize::from(input.byte()) | usize::from(input.byte() & 1) << 8;
        let len = 1 + usize::from(input.byte() % 16);
        let bytes = input.bytes(len);
        let mut sector = drive.sector(lba);
        let len = bytes.len().min(SECTOR - within);
        sector[within..within + len].copy_from_slice(&bytes[..len]);
        drive.poke(lba, sector);
    }

    // Whatever the tables now say, nothing may be written before the
    // data partition or from the EFI partition on. The EFI partition is
    // where the drive's own, damaged table puts it.
    let table_efi = u64::from(u32::from_le_bytes(
        drive.sector(0)[446 + 16 + 8..446 + 16 + 12]
            .try_into()
            .unwrap(),
    ));
    let partition = DATA_START..table_efi.max(DATA_START);
    drive.allow_writes(partition.clone());
    // The watch over what an operation changes knows the volume where it
    // was made. A damaged partition table may put it elsewhere; then only
    // the rule about writes outside the partition is checked.
    let table = drive.sector(0);
    let intact = table[446 + 8..446 + 16]
        == [
            (DATA_START as u32).to_le_bytes(),
            (DATA_SECTORS as u32).to_le_bytes(),
        ]
        .concat()[..];

    for _ in 0..8 {
        if input.is_empty() {
            break;
        }
        match input.byte() % 5 {
            0 => {
                let _ = read_library(&mut drive, &mut |_| {});
                let _ = glance_library(&mut drive);
            }
            1 => {
                // The steps of the job that adds an image. Once the image
                // has passed the check that reads only, every later step
                // must succeed: a refusal after the folders were made
                // would be a refusal that wrote.
                let (file, bytes) = (name(&mut input), size(&mut input));
                if !intact {
                    continue;
                }
                let Ok(mut volume) = library::open(&mut drive) else {
                    continue;
                };
                let watch = Watch::begin(&mut drive);
                let checked = library::check_add(&mut drive, &volume, &file, bytes, &mut |_| {});
                watch.end(&mut drive, false, &[], 0);
                if checked.is_err() {
                    continue;
                }
                let watch = Watch::begin(&mut drive);
                let pending = library::prepare(&mut drive, &mut volume, 1_795_861_231)
                    .expect("an image that passed the check is not refused later");
                watch.end(&mut drive, true, &[""], 2);
                library::check_room(&volume, &pending, bytes)
                    .expect("an image that passed the check has room");
                let before = library::list(&mut drive, &mut |_| {}).expect("listed").images.len();
                add_file(
                    &mut drive,
                    &mut volume,
                    &partition,
                    Some(library::IMAGES_FOLDER),
                    &file,
                    bytes,
                );
                let watch = Watch::begin(&mut drive);
                library::finish(&mut drive, &mut volume, &pending, 1_795_861_231)
                    .expect("the settings of an image that passed the check are written");
                watch.end(&mut drive, true, &[library::CONFIG_FOLDER], 1);
                let found = library::list(&mut drive, &mut |_| {}).expect("listed");
                assert!(found.menu_limited && found.images.len() >= before);
            }
            2 => {
                let file = name(&mut input);
                if !intact {
                    let _ = delete_image(&mut drive, &file, &mut |_| {});
                    continue;
                }
                let watch = Watch::begin(&mut drive);
                let deleted = delete_image(&mut drive, &file, &mut |_| {});
                watch.end(&mut drive, deleted.is_ok(), &[library::IMAGES_FOLDER], 1);
            }
            3 => {
                if let Ok(found) = library::list(&mut drive, &mut |_| {}) {
                    assert!(found.free_bytes <= found.total_bytes);
                    assert!(found.room_bytes <= found.free_bytes);
                    assert!(found.other_bytes <= found.total_bytes);
                    assert!(!(found.menu_limited && found.config_problem.is_some()));
                }
            }
            _ => {
                if !intact {
                    let _ = move_images(&mut drive, &mut |_| {});
                    continue;
                }
                let watch = Watch::begin(&mut drive);
                let moved = move_images(&mut drive, &mut |_| {});
                // The two folders, the settings, and every image moved.
                watch.end(
                    &mut drive,
                    moved.is_ok(),
                    &["", library::IMAGES_FOLDER, library::CONFIG_FOLDER],
                    64,
                );
            }
        }
    }
    if intact {
        fsck(&mut drive);
    }
});

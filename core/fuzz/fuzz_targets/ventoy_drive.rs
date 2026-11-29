//! A Ventoy drive whose partition table, EFI label and exFAT volume are
//! damaged, used the way the app uses one: listed, added to, deleted from,
//! and its images moved into the images folder.
#![no_main]

use std::sync::{Arc, OnceLock};

use bootpilot_fuzz::{
    add_file, damage, name, repair_checksums, size, ventoy_base, Drive, Input, Map, DATA_SECTORS,
    DATA_START, SECTOR,
};
use bootpilot_jobs::multiboot::{delete_image, move_images, read_library};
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

    for _ in 0..8 {
        if input.is_empty() {
            break;
        }
        match input.byte() % 5 {
            0 => {
                let _ = read_library(&mut drive);
            }
            1 => {
                // The steps of the job that adds an image.
                let (file, bytes) = (name(&mut input), size(&mut input));
                if let Ok(mut volume) = library::open(&mut drive) {
                    if let Ok(pending) = library::prepare(&mut drive, &mut volume, 1_795_861_231) {
                        if library::check_room(&volume, &pending, bytes).is_ok() {
                            add_file(
                                &mut drive,
                                &mut volume,
                                &partition,
                                Some(library::IMAGES_FOLDER),
                                &file,
                                bytes,
                            );
                            let _ =
                                library::finish(&mut drive, &mut volume, &pending, 1_795_861_231);
                        }
                    }
                }
            }
            2 => {
                let _ = delete_image(&mut drive, &name(&mut input));
            }
            3 => {
                if let Ok(found) = library::list(&mut drive) {
                    assert!(found.free_bytes <= found.total_bytes);
                    assert!(found.room_bytes <= found.free_bytes);
                    assert!(found.other_bytes <= found.total_bytes);
                    assert!(!(found.menu_limited && found.config_problem.is_some()));
                }
            }
            _ => {
                let _ = move_images(&mut drive);
            }
        }
    }
});

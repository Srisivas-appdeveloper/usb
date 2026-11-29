//! A damaged exFAT volume, opened, listed, added to and deleted from.
#![no_main]

use std::sync::{Arc, OnceLock};

use bootpilot_disk::exfat::Volume;
use bootpilot_fuzz::{
    add_file, damage, name, plain_base, repair_checksums, size, Drive, Input, Map, DATA,
};
use libfuzzer_sys::fuzz_target;

type Base = (u64, Arc<bootpilot_fuzz::Sectors>);
static BASE: OnceLock<Base> = OnceLock::new();

fuzz_target!(|data: &[u8]| {
    let (block_count, base) = BASE.get_or_init(plain_base);
    let mut drive = Drive::new(*block_count, Arc::clone(base));
    let map = Map::of(&drive);
    let mut input = Input::new(data);
    let repairs = input.byte();
    damage(&mut drive, &map, &mut input);
    repair_checksums(&mut drive, &map, repairs);

    let partition = DATA.start_lba..DATA.start_lba + DATA.sectors;
    drive.allow_writes(partition.clone());
    let Ok(mut volume) = Volume::open(&mut drive, DATA) else {
        return;
    };
    for _ in 0..8 {
        if input.is_empty() {
            break;
        }
        match input.byte() % 6 {
            0 => {
                if let Ok(files) = volume.list(&mut drive) {
                    for file in files {
                        assert!(file.name.encode_utf16().count() <= 255);
                    }
                }
            }
            1 => add_file(
                &mut drive,
                &mut volume,
                &partition,
                &name(&mut input),
                size(&mut input),
            ),
            2 => {
                let _ = volume.delete(&mut drive, &name(&mut input));
            }
            3 => {
                let _ = volume.label(&mut drive);
            }
            4 => {
                assert!(volume.free_bytes() <= volume.total_bytes());
                assert!(volume.total_bytes() <= DATA.sectors * 512);
            }
            _ => match Volume::open(&mut drive, DATA) {
                Ok(reopened) => volume = reopened,
                Err(_) => return,
            },
        }
    }
});

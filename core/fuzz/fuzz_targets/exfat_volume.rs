//! A damaged exFAT volume, opened, listed, added to and deleted from, in
//! its top folder and in the folders inside it.
#![no_main]

use std::sync::{Arc, OnceLock};

use bootpilot_disk::exfat::Volume;
use bootpilot_fuzz::{
    add_file, damage, folder, fsck, name, plain_base, repair_checksums, size, Drive, Input, Map,
    Watch, DATA,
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
        match input.byte() % 13 {
            0 => {
                if let Ok(files) = volume.list(&mut drive, None) {
                    for file in files {
                        assert!(file.name.encode_utf16().count() <= 255);
                    }
                }
            }
            1 => add_file(
                &mut drive,
                &mut volume,
                &partition,
                None,
                &name(&mut input),
                size(&mut input),
            ),
            2 => {
                let watch = Watch::begin(&mut drive);
                let deleted = volume.delete(&mut drive, None, &name(&mut input));
                watch.end(&mut drive, deleted.is_ok(), &[""], 1);
            }
            3 => {
                let _ = volume.label(&mut drive);
            }
            4 => {
                assert!(volume.free_bytes() <= volume.total_bytes());
                assert!(volume.total_bytes() <= DATA.sectors * 512);
            }
            5 => match Volume::open(&mut drive, DATA) {
                Ok(reopened) => volume = reopened,
                Err(_) => break,
            },
            // The same in a folder, and what only folders are used for.
            6 => {
                let within = folder(&mut input);
                if let Ok(files) = volume.list(&mut drive, within.as_deref()) {
                    for file in files {
                        assert!(file.name.encode_utf16().count() <= 255);
                    }
                }
            }
            7 => {
                let within = folder(&mut input);
                add_file(
                    &mut drive,
                    &mut volume,
                    &partition,
                    within.as_deref(),
                    &name(&mut input),
                    size(&mut input),
                );
            }
            8 => {
                let within = folder(&mut input);
                let watch = Watch::begin(&mut drive);
                let deleted = volume.delete(&mut drive, within.as_deref(), &name(&mut input));
                watch.end(
                    &mut drive,
                    deleted.is_ok(),
                    &[within.as_deref().unwrap_or("")],
                    1,
                );
            }
            9 => {
                let watch = Watch::begin(&mut drive);
                let made = volume.create_folder(&mut drive, &name(&mut input), 1_795_861_231);
                watch.end(&mut drive, made.is_ok(), &[""], 1);
            }
            10 => {
                let within = folder(&mut input);
                let limit = 1 << 16;
                if let Ok(data) =
                    volume.read_file(&mut drive, within.as_deref(), &name(&mut input), limit)
                {
                    assert!(data.len() as u64 <= limit);
                }
            }
            11 => {
                let within = folder(&mut input);
                let file = name(&mut input);
                let len = usize::from(input.byte()) * 64;
                let data = vec![0x6A; len];
                let watch = Watch::begin(&mut drive);
                let written =
                    volume.write_file(&mut drive, within.as_deref(), &file, &data, 1_795_861_231);
                watch.end(
                    &mut drive,
                    written.is_ok(),
                    &[within.as_deref().unwrap_or("")],
                    1,
                );
                if written.is_ok() {
                    // What was just written is what is read.
                    let read = volume.read_file(&mut drive, within.as_deref(), &file, 1 << 20);
                    assert_eq!(read, Ok(data), "{within:?} {file:?}");
                }
            }
            _ => {
                let file = name(&mut input);
                if let Some(target) = folder(&mut input) {
                    let watch = Watch::begin(&mut drive);
                    let moved = volume.move_into(&mut drive, &file, &target);
                    watch.end(&mut drive, moved.is_ok(), &["", &target], 1);
                }
            }
        }
    }
    fsck(&mut drive);
});

//! A drive whose first sectors are anything at all: the partition tables
//! and the test for a Ventoy drive.
#![no_main]

use std::sync::Arc;

use bootpilot_disk::{gpt, mbr};
use bootpilot_fuzz::{Drive, Input, EFI_SECTORS, SECTOR};
use bootpilot_jobs::multiboot::read_library;
use bootpilot_usbio::BlockDevice;
use bootpilot_ventoy::library;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let mut input = Input::new(data);
    // Drives from nothing at all to a little over 2 TiB.
    let block_count = match input.byte() % 4 {
        0 => u64::from(input.byte()),
        1 => 200_000,
        2 => u64::from(input.u32()),
        _ => input.u64() >> (input.byte() % 32),
    };
    let mut drive = Drive::new(block_count, Arc::default());
    // Sectors 0 to 5 hold the tables. One more sector goes wherever the
    // input says, which is how a label ends up where a partition starts.
    for lba in 0..6 {
        let mut sector = [0u8; SECTOR];
        let bytes = input.bytes(SECTOR);
        sector[..bytes.len()].copy_from_slice(bytes);
        drive.poke(lba, sector);
    }
    let elsewhere = input.u64();
    let mut sector = [0u8; SECTOR];
    let bytes = input.bytes(SECTOR);
    sector[..bytes.len()].copy_from_slice(bytes);
    drive.poke(elsewhere, sector);
    // Nothing here is asked to change the drive.
    drive.allow_writes(0..0);

    if let Some(table) = mbr::read_table(&drive.sector(0)) {
        for partition in table.into_iter().flatten() {
            assert!(partition.kind != 0 && partition.sectors != 0);
        }
    }
    if let Ok(Some(entries)) = gpt::read_first_entries(&mut drive) {
        for entry in entries.into_iter().flatten() {
            let _ = entry.sectors();
        }
    }
    if let Ok(region) = library::find_data_partition(&mut drive) {
        // What is taken for a Ventoy drive's data partition lies wholly
        // on the drive, after the first mebibyte and before the EFI
        // partition.
        let end = region.start_lba + region.sectors;
        assert!(region.start_lba == 2048 && region.sectors > 0);
        assert!(end + EFI_SECTORS <= drive.facts().block_count, "{region:?}");
    }
    let _ = library::list(&mut drive, &mut |_| {});
    let _ = read_library(&mut drive, &mut |_| {});
});

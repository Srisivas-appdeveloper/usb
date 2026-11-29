//! Just enough of the GUID partition table to tell where its partitions
//! are. Nothing here writes a GPT: drives are laid out in MBR style.

use bootpilot_usbio::{BlockDevice, DeviceError};

use crate::SECTOR;

const SIGNATURE: &[u8; 8] = b"EFI PART";
const MIN_ENTRY_LEN: usize = 128;
/// How many entries are looked at. A Ventoy drive uses the first two.
const ENTRIES_READ: usize = 4;

/// A used entry of a GUID partition table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GptPartition {
    pub first_lba: u64,
    pub last_lba: u64,
}

impl GptPartition {
    pub fn sectors(&self) -> u64 {
        self.last_lba
            .saturating_add(1)
            .saturating_sub(self.first_lba)
    }
}

/// Reads the first entries of the GUID partition table whose header is in
/// sector 1, or `None` if there is no such header. Unused entries are
/// `None`. The table's checksums are not verified: the result only decides
/// what the user is told about the drive, never where anything is written.
pub fn read_first_entries(
    device: &mut dyn BlockDevice,
) -> Result<Option<[Option<GptPartition>; ENTRIES_READ]>, DeviceError> {
    let block_count = device.facts().block_count;
    if block_count < 3 {
        return Ok(None);
    }
    let mut header = [0u8; SECTOR];
    device.read_blocks(1, &mut header)?;
    if &header[..8] != SIGNATURE {
        return Ok(None);
    }
    let entries_lba = u64_at(&header, 72);
    let entry_count = u32_at(&header, 80) as usize;
    let entry_len = u32_at(&header, 84) as usize;
    if !(MIN_ENTRY_LEN..=SECTOR).contains(&entry_len) || entries_lba < 2 {
        return Ok(None);
    }

    let wanted = ENTRIES_READ.min(entry_count);
    let sectors = (wanted * entry_len).div_ceil(SECTOR) as u64;
    if entries_lba.saturating_add(sectors) > block_count {
        return Ok(None);
    }
    let mut table = vec![0u8; sectors as usize * SECTOR];
    if !table.is_empty() {
        device.read_blocks(entries_lba, &mut table)?;
    }

    let mut partitions = [None; ENTRIES_READ];
    for (slot, entry) in partitions
        .iter_mut()
        .zip(table.chunks(entry_len))
        .take(wanted)
    {
        // An entry whose type GUID is all zeros is unused.
        if entry[..16].iter().any(|&byte| byte != 0) {
            *slot = Some(GptPartition {
                first_lba: u64_at(entry, 32),
                last_lba: u64_at(entry, 40),
            });
        }
    }
    Ok(Some(partitions))
}

fn u32_at(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}

fn u64_at(data: &[u8], offset: usize) -> u64 {
    u64::from(u32_at(data, offset)) | u64::from(u32_at(data, offset + 4)) << 32
}

/// Writes a GUID partition table the way partitioning tools lay it out,
/// without checksums. For tests of how such drives are recognised.
#[cfg(any(test, feature = "testing"))]
pub fn write_for_tests(
    device: &mut dyn BlockDevice,
    partitions: &[GptPartition],
) -> Result<(), DeviceError> {
    use crate::mbr;

    let mut sector0 = [0u8; SECTOR];
    mbr::write_table(
        &mut sector0,
        &[mbr::Partition {
            bootable: false,
            kind: mbr::TYPE_GPT_PROTECTIVE,
            start_lba: 1,
            sectors: u32::try_from(device.facts().block_count - 1).unwrap_or(u32::MAX),
        }],
    );
    device.write_blocks(0, &sector0)?;

    let mut header = [0u8; SECTOR];
    header[..8].copy_from_slice(SIGNATURE);
    header[72..80].copy_from_slice(&2u64.to_le_bytes());
    header[80..84].copy_from_slice(&128u32.to_le_bytes());
    header[84..88].copy_from_slice(&128u32.to_le_bytes());
    device.write_blocks(1, &header)?;

    let mut table = vec![0u8; 32 * SECTOR];
    for (entry, partition) in table.chunks_mut(128).zip(partitions) {
        // The type GUID of a "Microsoft basic data" partition.
        entry[..16].copy_from_slice(&[
            0xA2, 0xA0, 0xD0, 0xEB, 0xE5, 0xB9, 0x33, 0x44, 0x87, 0xC0, 0x68, 0xB6, 0xB7, 0x26,
            0x99, 0xC7,
        ]);
        entry[32..40].copy_from_slice(&partition.first_lba.to_le_bytes());
        entry[40..48].copy_from_slice(&partition.last_lba.to_le_bytes());
    }
    device.write_blocks(2, &table)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::EmulatedBlockDevice;
    use bootpilot_usbio::DeviceFacts;

    fn device(dir: &tempfile::TempDir) -> EmulatedBlockDevice {
        let facts = DeviceFacts {
            vendor: "Emulated".into(),
            product: "Stick".into(),
            block_size: 512,
            block_count: 8192,
            removable: true,
        };
        EmulatedBlockDevice::create(&dir.path().join("stick.img"), facts).unwrap()
    }

    #[test]
    fn the_entries_of_a_table_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let mut device = device(&dir);
        let partitions = [
            GptPartition {
                first_lba: 2048,
                last_lba: 4095,
            },
            GptPartition {
                first_lba: 4096,
                last_lba: 8000,
            },
        ];
        write_for_tests(&mut device, &partitions).unwrap();

        let read = read_first_entries(&mut device).unwrap().unwrap();
        assert_eq!(read, [Some(partitions[0]), Some(partitions[1]), None, None]);
        assert_eq!(partitions[0].sectors(), 2048);
    }

    #[test]
    fn an_entry_that_ends_at_the_top_of_the_range_has_a_length() {
        let whole = GptPartition {
            first_lba: 0,
            last_lba: u64::MAX,
        };
        assert_eq!(whole.sectors(), u64::MAX);
        let backwards = GptPartition {
            first_lba: 10,
            last_lba: 3,
        };
        assert_eq!(backwards.sectors(), 0);
    }

    #[test]
    fn a_drive_without_a_header_or_with_an_impossible_one_has_no_table() {
        let dir = tempfile::tempdir().unwrap();
        let mut device = device(&dir);
        assert_eq!(read_first_entries(&mut device).unwrap(), None);

        write_for_tests(&mut device, &[]).unwrap();
        let mut header = [0u8; SECTOR];
        device.read_blocks(1, &mut header).unwrap();
        // The entries are said to lie past the end of the drive.
        header[72..80].copy_from_slice(&9000u64.to_le_bytes());
        device.write_blocks(1, &header).unwrap();
        assert_eq!(read_first_entries(&mut device).unwrap(), None);
    }
}

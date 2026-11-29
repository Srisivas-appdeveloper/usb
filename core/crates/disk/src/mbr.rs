//! The classic MBR partition table: four 16-byte entries at offset 446 of
//! the first sector, closed by the 0x55AA signature.

use crate::SECTOR;

const TABLE_OFFSET: usize = 446;
const ENTRY_LEN: usize = 16;
const SIGNATURE_OFFSET: usize = 510;

pub const TYPE_NTFS_EXFAT: u8 = 0x07;
pub const TYPE_EFI_SYSTEM: u8 = 0xEF;
/// Marks a drive whose real partition table is a GUID partition table.
pub const TYPE_GPT_PROTECTIVE: u8 = 0xEE;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Partition {
    pub bootable: bool,
    pub kind: u8,
    pub start_lba: u32,
    pub sectors: u32,
}

/// Writes up to four partitions and the boot signature into `sector`,
/// leaving its first 446 bytes (the boot code) alone.
pub fn write_table(sector: &mut [u8; SECTOR], partitions: &[Partition]) {
    assert!(
        partitions.len() <= 4,
        "an MBR holds at most four partitions"
    );
    sector[TABLE_OFFSET..SIGNATURE_OFFSET].fill(0);
    for (index, partition) in partitions.iter().enumerate() {
        let entry = &mut sector[TABLE_OFFSET + index * ENTRY_LEN..][..ENTRY_LEN];
        let last_lba = partition.start_lba + partition.sectors - 1;
        entry[0] = if partition.bootable { 0x80 } else { 0x00 };
        entry[1..4].copy_from_slice(&chs(partition.start_lba));
        entry[4] = partition.kind;
        entry[5..8].copy_from_slice(&chs(last_lba));
        entry[8..12].copy_from_slice(&partition.start_lba.to_le_bytes());
        entry[12..16].copy_from_slice(&partition.sectors.to_le_bytes());
    }
    sector[SIGNATURE_OFFSET] = 0x55;
    sector[SIGNATURE_OFFSET + 1] = 0xAA;
}

/// Reads the partition table, or `None` if the sector has no boot
/// signature. Empty slots are `None`.
pub fn read_table(sector: &[u8]) -> Option<[Option<Partition>; 4]> {
    if sector.len() < SECTOR || sector[SIGNATURE_OFFSET..SIGNATURE_OFFSET + 2] != [0x55, 0xAA] {
        return None;
    }
    let mut partitions = [None; 4];
    for (index, slot) in partitions.iter_mut().enumerate() {
        let entry = &sector[TABLE_OFFSET + index * ENTRY_LEN..][..ENTRY_LEN];
        let sectors = u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]);
        if entry[4] != 0 && sectors != 0 {
            *slot = Some(Partition {
                bootable: entry[0] == 0x80,
                kind: entry[4],
                start_lba: u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]),
                sectors,
            });
        }
    }
    Some(partitions)
}

/// The cylinder/head/sector form of an address, for the conventional
/// 255-head, 63-sector geometry. Addresses beyond what CHS can express are
/// written as the maximum, which tells firmware to use the LBA fields.
fn chs(lba: u32) -> [u8; 3] {
    const HEADS: u32 = 255;
    const SECTORS: u32 = 63;
    let cylinder = lba / (HEADS * SECTORS);
    if cylinder > 1023 {
        return [0xFE, 0xFF, 0xFF];
    }
    let head = (lba / SECTORS) % HEADS;
    let sector = lba % SECTORS + 1;
    [
        head as u8,
        (sector as u8) | ((cylinder >> 2) as u8 & 0xC0),
        cylinder as u8,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_round_trips_and_keeps_the_boot_code() {
        let mut sector = [0xA5u8; SECTOR];
        let partitions = [
            Partition {
                bootable: true,
                kind: TYPE_NTFS_EXFAT,
                start_lba: 2048,
                sectors: 60_000_000,
            },
            Partition {
                bootable: false,
                kind: TYPE_EFI_SYSTEM,
                start_lba: 60_002_048,
                sectors: 65_536,
            },
        ];
        write_table(&mut sector, &partitions);

        assert!(sector[..TABLE_OFFSET].iter().all(|&b| b == 0xA5));
        assert_eq!(
            read_table(&sector).unwrap(),
            [Some(partitions[0]), Some(partitions[1]), None, None]
        );
    }

    #[test]
    fn first_partition_at_one_mebibyte_has_the_usual_chs_start() {
        let mut sector = [0u8; SECTOR];
        write_table(
            &mut sector,
            &[Partition {
                bootable: true,
                kind: TYPE_NTFS_EXFAT,
                start_lba: 2048,
                sectors: 4096,
            }],
        );
        // Head 32, sector 33, cylinder 0: what partitioning tools write
        // for a partition starting at sector 2048.
        assert_eq!(sector[447..450], [0x20, 0x21, 0x00]);
    }

    #[test]
    fn addresses_beyond_chs_range_are_saturated() {
        assert_eq!(chs(60_002_048), [0xFE, 0xFF, 0xFF]);
    }

    #[test]
    fn a_sector_without_signature_has_no_table() {
        assert_eq!(read_table(&[0u8; SECTOR]), None);
    }
}

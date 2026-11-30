//! The exFAT filesystem, as far as a multiboot drive needs it: create an
//! empty volume, and list, add, delete and move files in its top folder and
//! the folders directly inside it.
//!
//! Follows Microsoft's published exFAT file system specification. Sizes
//! and offsets inside a volume are in 512-byte sectors.

mod check;
mod format;
mod upcase;
mod volume;

pub use check::{Checked, Item, Kind, Progress};
pub use format::{capacity_when_empty, format, FormatOptions};
pub use volume::{check_name, Allocation, Extent, FileInfo, Volume, MAX_FOLDER_BYTES};

use bootpilot_usbio::{BlockDevice, DeviceError};
use thiserror::Error;

use crate::SECTOR;

/// Where a volume lives on its device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    pub start_lba: u64,
    pub sectors: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ExfatError {
    #[error(transparent)]
    Device(#[from] DeviceError),
    #[error("not an exFAT volume: {0}")]
    NotExfat(String),
    #[error("the exFAT volume is damaged: {0}")]
    Corrupt(String),
    #[error("the volume is too small or too large to format: {0}")]
    BadGeometry(String),
    #[error("not enough free space: {needed} bytes needed, {free} bytes free")]
    NoSpace { needed: u64, free: u64 },
    #[error("\"{0}\" is not a usable file name")]
    NameInvalid(String),
    #[error("a file named \"{0}\" already exists")]
    NameExists(String),
    #[error("there is no file named \"{0}\"")]
    NotFound(String),
    #[error("the folder has no room for another file")]
    DirectoryFull,
    #[error("\"{0}\" is a file, not a folder")]
    NotAFolder(String),
    #[error("\"{0}\" is a folder, not a file")]
    NotAFile(String),
    /// The volume contradicts itself somewhere. Nothing is written to it.
    #[error("the drive's file system is inconsistent: {0}")]
    Damaged(String),
    /// The volume could not be examined to the end.
    #[error("the drive's file system could not be checked: {0}")]
    Unchecked(String),
    /// The volume has more folders than are read before a change.
    #[error(
        "the drive has too many folders to check: reading them all, which comes before \
         every change, stops at {limit} bytes of folders"
    )]
    TooManyFolders { limit: u64 },
    #[error("\"{name}\" is {size} bytes, more than the {limit} bytes that can be handled")]
    TooLarge { name: String, size: u64, limit: u64 },
    #[error("an empty file cannot be added")]
    EmptyFile,
}

const SIGNATURE: &[u8; 8] = b"EXFAT   ";
/// Sectors in a boot region; the volume starts with a main and a backup one.
const BOOT_REGION_SECTORS: u64 = 12;
const ENTRY_LEN: usize = 32;

const ENTRY_BITMAP: u8 = 0x81;
const ENTRY_UPCASE: u8 = 0x82;
const ENTRY_LABEL: u8 = 0x83;
const ENTRY_FILE: u8 = 0x85;
const ENTRY_STREAM: u8 = 0xC0;
const ENTRY_NAME: u8 = 0xC1;
/// Set in the type byte of every entry that is in use.
const ENTRY_IN_USE: u8 = 0x80;

const FAT_END_OF_CHAIN: u32 = 0xFFFF_FFFF;
const FIRST_CLUSTER: u32 = 2;

fn read_sectors(
    device: &mut dyn BlockDevice,
    lba: u64,
    sectors: u64,
) -> Result<Vec<u8>, ExfatError> {
    let mut data = vec![0u8; sectors as usize * SECTOR];
    for (index, chunk) in data.chunks_mut(IO_SECTORS * SECTOR).enumerate() {
        device.read_blocks(lba + (index * IO_SECTORS) as u64, chunk)?;
    }
    Ok(data)
}

fn write_sectors(device: &mut dyn BlockDevice, lba: u64, data: &[u8]) -> Result<(), ExfatError> {
    debug_assert!(data.len().is_multiple_of(SECTOR));
    for (index, chunk) in data.chunks(IO_SECTORS * SECTOR).enumerate() {
        device.write_blocks(lba + (index * IO_SECTORS) as u64, chunk)?;
    }
    Ok(())
}

/// Sectors moved per device call for filesystem metadata: 1 MiB.
const IO_SECTORS: usize = 2048;

/// The checksum of a boot region: every byte of its first eleven sectors
/// except the two fields that change while the volume is in use.
fn boot_checksum(region: &[u8]) -> u32 {
    let mut sum = 0u32;
    for (index, &byte) in region[..11 * SECTOR].iter().enumerate() {
        if index == 106 || index == 107 || index == 112 {
            continue;
        }
        sum = sum.rotate_right(1).wrapping_add(u32::from(byte));
    }
    sum
}

/// The checksum that ties the entries of one file together. Skips the two
/// bytes where the checksum itself is stored.
fn entry_set_checksum(entries: &[u8]) -> u16 {
    let mut sum = 0u16;
    for (index, &byte) in entries.iter().enumerate() {
        if index == 2 || index == 3 {
            continue;
        }
        sum = sum.rotate_right(1).wrapping_add(u16::from(byte));
    }
    sum
}

/// The checksum stored with the up-case table.
fn table_checksum(data: &[u8]) -> u32 {
    data.iter().fold(0u32, |sum, &byte| {
        sum.rotate_right(1).wrapping_add(u32::from(byte))
    })
}

/// exFAT timestamp fields for a moment given in seconds since 1970, UTC:
/// the packed date and time, and the extra 10 ms count.
fn timestamp(unix_seconds: u64) -> (u32, u8) {
    let days = unix_seconds / 86_400;
    let seconds = unix_seconds % 86_400;

    // Civil date from a day count (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);

    // The format starts in 1980 and has seven bits for the year.
    let year_field = (year - 1980).clamp(0, 127) as u32;
    let (hour, minute, second) = (
        (seconds / 3600) as u32,
        (seconds % 3600 / 60) as u32,
        (seconds % 60) as u32,
    );
    let packed = year_field << 25
        | (month as u32) << 21
        | (day as u32) << 16
        | hour << 11
        | minute << 5
        | (second / 2);
    (packed, (seconds % 2 * 100) as u8)
}

#[cfg(test)]
mod volume_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_pack_date_and_time_the_dos_way() {
        // 2026-11-28 10:20:31 UTC
        let (packed, centiseconds) = timestamp(1_795_861_231);
        assert_eq!(packed >> 25, 46);
        assert_eq!(packed >> 21 & 0xF, 11);
        assert_eq!(packed >> 16 & 0x1F, 28);
        assert_eq!(packed >> 11 & 0x1F, 10);
        assert_eq!(packed >> 5 & 0x3F, 20);
        assert_eq!(packed & 0x1F, 15);
        assert_eq!(centiseconds, 100);
    }

    #[test]
    fn leap_day_is_a_real_date() {
        // 2024-02-29 00:00:00 UTC
        let (packed, _) = timestamp(1_709_164_800);
        assert_eq!(
            (packed >> 25, packed >> 21 & 0xF, packed >> 16 & 0x1F),
            (44, 2, 29)
        );
    }
}

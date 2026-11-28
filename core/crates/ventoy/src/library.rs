//! Finding a Ventoy drive's data partition and managing the images on it.

use bootpilot_disk::exfat::{ExfatError, FileInfo, Region, Volume};
use bootpilot_disk::{gpt, mbr};
use bootpilot_usbio::{BlockDevice, DeviceError};
use thiserror::Error;

use crate::install::{EFI_SECTORS, SECTOR};

const DATA_START: u32 = 2048;
/// Where a FAT16 boot sector keeps its volume label.
const FAT16_LABEL_OFFSET: usize = 43;
const EFI_LABEL: &[u8] = b"VTOYEFI";

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum LibraryError {
    #[error(transparent)]
    Device(#[from] DeviceError),
    #[error("this is not a Ventoy drive: {0}")]
    NotVentoy(String),
    /// A Ventoy drive made elsewhere with a GUID partition table.
    #[error("this Ventoy drive was made in GPT style, which is not supported yet")]
    GptVentoy,
    #[error(transparent)]
    Filesystem(#[from] ExfatError),
}

/// The image files on a Ventoy drive and the room left for more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Library {
    pub images: Vec<FileInfo>,
    pub free_bytes: u64,
    pub total_bytes: u64,
}

/// Finds the data partition of a Ventoy drive made in MBR style: the same
/// test Ventoy's installer applies (partition 1 at sector 2048, partition 2
/// of 65536 sectors), plus the EFI partition's `VTOYEFI` label.
///
/// A drive with the same two partitions in a GUID partition table is a
/// Ventoy drive too, but one this code cannot manage: it is reported as
/// [`LibraryError::GptVentoy`] so that it is never mistaken for a drive
/// with nothing of value on it.
pub fn find_data_partition(device: &mut dyn BlockDevice) -> Result<Region, LibraryError> {
    let not_ventoy = |why: &str| LibraryError::NotVentoy(why.to_string());
    if device.facts().block_size as usize != SECTOR {
        return Err(not_ventoy("the drive does not have 512-byte sectors"));
    }
    let mut sector = [0u8; SECTOR];
    device.read_blocks(0, &mut sector)?;
    let table = mbr::read_table(&sector).ok_or_else(|| not_ventoy("it has no partition table"))?;
    if table[0].is_some_and(|first| first.kind == mbr::TYPE_GPT_PROTECTIVE) {
        return Err(if is_gpt_ventoy(device)? {
            LibraryError::GptVentoy
        } else {
            not_ventoy("it has a GUID partition table that is not Ventoy's")
        });
    }
    let (Some(data), Some(efi)) = (table[0], table[1]) else {
        return Err(not_ventoy("it does not have Ventoy's two partitions"));
    };
    if data.start_lba != DATA_START || u64::from(efi.sectors) != EFI_SECTORS {
        return Err(not_ventoy("its partitions are not laid out like Ventoy's"));
    }
    let efi_end = u64::from(efi.start_lba) + EFI_SECTORS;
    if u64::from(data.start_lba) + u64::from(data.sectors) > u64::from(efi.start_lba)
        || efi_end > device.facts().block_count
    {
        return Err(not_ventoy(
            "its partitions overlap or run past the end of the drive",
        ));
    }
    if !has_efi_label(device, u64::from(efi.start_lba))? {
        return Err(not_ventoy(
            "its second partition is not Ventoy's EFI partition",
        ));
    }
    Ok(Region {
        start_lba: u64::from(data.start_lba),
        sectors: u64::from(data.sectors),
    })
}

/// Whether the sector at `lba` starts Ventoy's EFI partition.
fn has_efi_label(device: &mut dyn BlockDevice, lba: u64) -> Result<bool, DeviceError> {
    let mut sector = [0u8; SECTOR];
    device.read_blocks(lba, &mut sector)?;
    Ok(&sector[FAT16_LABEL_OFFSET..FAT16_LABEL_OFFSET + EFI_LABEL.len()] == EFI_LABEL)
}

/// Whether the drive's GUID partition table holds Ventoy's two partitions:
/// the same test as for the MBR style.
fn is_gpt_ventoy(device: &mut dyn BlockDevice) -> Result<bool, DeviceError> {
    let Some([Some(data), Some(efi), ..]) = gpt::read_first_entries(device)? else {
        return Ok(false);
    };
    if data.first_lba != u64::from(DATA_START)
        || efi.sectors() != EFI_SECTORS
        || efi.last_lba >= device.facts().block_count
    {
        return Ok(false);
    }
    has_efi_label(device, efi.first_lba)
}

/// Opens the exFAT volume of a Ventoy drive.
pub fn open(device: &mut dyn BlockDevice) -> Result<Volume, LibraryError> {
    let region = find_data_partition(device)?;
    Ok(Volume::open(device, region)?)
}

/// Lists the files in the top folder of a Ventoy drive. Folders are left
/// out: images inside them are not managed here.
pub fn list(device: &mut dyn BlockDevice) -> Result<Library, LibraryError> {
    let volume = open(device)?;
    let images = volume
        .list(device)?
        .into_iter()
        .filter(|file| !file.is_directory)
        .collect();
    Ok(Library {
        images,
        free_bytes: volume.free_bytes(),
        total_bytes: volume.total_bytes(),
    })
}

/// Deletes an image from a Ventoy drive.
pub fn delete(device: &mut dyn BlockDevice, name: &str) -> Result<(), LibraryError> {
    let mut volume = open(device)?;
    Ok(volume.delete(device, name)?)
}

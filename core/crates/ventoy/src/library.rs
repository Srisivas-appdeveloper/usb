//! Finding a Ventoy drive's data partition and managing the images on it.

use bootpilot_disk::exfat::{ExfatError, FileInfo, Region, Volume};
use bootpilot_disk::mbr;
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
pub fn find_data_partition(device: &mut dyn BlockDevice) -> Result<Region, LibraryError> {
    let not_ventoy = |why: &str| LibraryError::NotVentoy(why.to_string());
    if device.facts().block_size as usize != SECTOR {
        return Err(not_ventoy("the drive does not have 512-byte sectors"));
    }
    let mut sector = [0u8; SECTOR];
    device.read_blocks(0, &mut sector)?;
    let table = mbr::read_table(&sector).ok_or_else(|| not_ventoy("it has no partition table"))?;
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
    device.read_blocks(u64::from(efi.start_lba), &mut sector)?;
    if &sector[FAT16_LABEL_OFFSET..FAT16_LABEL_OFFSET + EFI_LABEL.len()] != EFI_LABEL {
        return Err(not_ventoy(
            "its second partition is not Ventoy's EFI partition",
        ));
    }
    Ok(Region {
        start_lba: u64::from(data.start_lba),
        sectors: u64::from(data.sectors),
    })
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

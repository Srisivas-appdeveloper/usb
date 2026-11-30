//! Finding a Ventoy drive's data partition and managing the images on it.
//!
//! The images live in one folder, [`IMAGES_FOLDER`], and Ventoy's settings
//! tell its boot menu to look nowhere else. The rest of the partition is
//! the user's: nothing here lists, changes or deletes a file outside that
//! folder, except for the one setting in `ventoy/ventoy.json` and, when
//! the user asks for it, moving images from the top folder into the
//! images folder.

use bootpilot_disk::exfat::{Checked, ExfatError, Region, Volume, MAX_FOLDER_BYTES};
pub use bootpilot_disk::exfat::{FileInfo, Progress};
use bootpilot_disk::{gpt, mbr};
use bootpilot_usbio::{BlockDevice, DeviceError};
use thiserror::Error;

use crate::config::{self, ConfigError};
use crate::install::{EFI_SECTORS, SECTOR};

/// The folder on the data partition that holds the images.
pub const IMAGES_FOLDER: &str = "BootPilot";
/// Where Ventoy looks for its settings.
pub const CONFIG_FOLDER: &str = "ventoy";
pub const CONFIG_FILE: &str = "ventoy.json";
/// A settings file larger than this is not read.
const MAX_CONFIG_BYTES: u64 = 1 << 20;
/// The kinds of file Ventoy's boot menu lists, as its home page names
/// them: "ISO/WIM/IMG/VHD(x)/EFI files".
const IMAGE_EXTENSIONS: [&str; 6] = ["iso", "wim", "img", "vhd", "vhdx", "efi"];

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
    /// Ventoy's settings file on the drive cannot be changed safely.
    #[error("{0}")]
    Config(String),
}

/// The images on a Ventoy drive and how its space is used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Library {
    /// The files in the images folder.
    pub images: Vec<FileInfo>,
    /// Image files in the top folder, where drives made before the images
    /// folder existed, or by Ventoy's own installer, keep them.
    pub loose: Vec<FileInfo>,
    /// Whether Ventoy's settings limit the boot menu to the images folder.
    pub menu_limited: bool,
    /// Why Ventoy's settings file cannot be changed, if it cannot.
    pub config_problem: Option<String>,
    /// Why nothing is written to the drive, if its file system stands in
    /// the way: it is inconsistent, or could not be examined to the end.
    pub damage: Option<ExfatError>,
    /// Space that is marked as in use and belongs to no file, as a copy
    /// leaves it that was cut short. A repair on a computer frees it.
    pub lost_bytes: u64,
    /// Space taken by the images in the folder.
    pub images_bytes: u64,
    /// Space taken by everything else that is not the drive's own
    /// bookkeeping or lost: the user's files, and images outside the
    /// folder.
    pub other_bytes: u64,
    pub free_bytes: u64,
    /// The largest image that can be added: the free space less what the
    /// images folder and the settings still need.
    pub room_bytes: u64,
    pub total_bytes: u64,
}

/// What an image about to be added still needs done besides its copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    /// The settings file to write once the image is in place; `None` if
    /// the settings already limit the boot menu to the images folder.
    config: Option<Vec<u8>>,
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

/// Lists the images of a Ventoy drive. Reads only, and reads all of the
/// drive's folders: `watch` is told how far that has come.
pub fn list(
    device: &mut dyn BlockDevice,
    watch: &mut dyn FnMut(Progress),
) -> Result<Library, LibraryError> {
    let volume = open(device)?;
    describe(device, &volume, Some(watch))
}

/// Lists the images of a Ventoy drive like [`list`], without reading all
/// of its folders: damage and lost space are not looked for, and both are
/// reported as absent. For deciding what to do with a drive, where what
/// is then done examines the drive itself before it writes.
pub fn glance(device: &mut dyn BlockDevice) -> Result<Library, LibraryError> {
    let volume = open(device)?;
    describe(device, &volume, None)
}

/// Checks that an image of `image_bytes` called `name` can be added to an
/// opened Ventoy drive, and reads only: the file system is consistent,
/// Ventoy's settings can be changed, there is room, and the images folder
/// can take a file of that name. An image that passes is not refused
/// later, when folders have been made for it; one that fails leaves the
/// drive exactly as it was.
pub fn check_add(
    device: &mut dyn BlockDevice,
    volume: &Volume,
    name: &str,
    image_bytes: u64,
    watch: &mut dyn FnMut(Progress),
) -> Result<(), LibraryError> {
    examine(device, volume, watch)?;
    let found = describe(device, volume, Some(watch))?;
    if let Some(problem) = found.config_problem {
        return Err(LibraryError::Config(problem));
    }
    if image_bytes > found.room_bytes {
        return Err(ExfatError::NoSpace {
            needed: image_bytes,
            free: found.room_bytes,
        }
        .into());
    }
    bootpilot_disk::exfat::check_name(name)?;
    if volume.find(device, None, IMAGES_FOLDER)?.is_some() {
        // Reserving the space changes nothing and finds what would stop
        // the image: its name taken, or a folder that cannot grow.
        volume.allocate(device, Some(IMAGES_FOLDER), name, image_bytes)?;
    }
    Ok(())
}

/// Deletes an image from the images folder of a Ventoy drive and returns
/// what the drive holds then.
pub fn delete(
    device: &mut dyn BlockDevice,
    name: &str,
    watch: &mut dyn FnMut(Progress),
) -> Result<Library, LibraryError> {
    let mut volume = open(device)?;
    volume.check(device, watch)?;
    if volume.find(device, None, IMAGES_FOLDER)?.is_none() {
        return Err(ExfatError::NotFound(name.to_string()).into());
    }
    volume.delete(device, Some(IMAGES_FOLDER), name)?;
    describe(device, &volume, Some(watch))
}

/// Moves every image in the top folder into the images folder and limits
/// the boot menu to it. The images are renamed, not copied. Nothing is
/// moved if one of them has the name of an image already in the folder.
/// Returns what the drive holds then.
pub fn move_loose(
    device: &mut dyn BlockDevice,
    now: u64,
    watch: &mut dyn FnMut(Progress),
) -> Result<Library, LibraryError> {
    let mut volume = open(device)?;
    // Everything that could stop the move is found out before the first
    // write: the move is made as a whole or not begun.
    examine(device, &volume, watch)?;
    let found = describe(device, &volume, Some(watch))?;
    if let Some(problem) = found.config_problem {
        return Err(LibraryError::Config(problem));
    }
    let loose = found.loose;
    let folder = volume.find(device, None, IMAGES_FOLDER)?;
    if folder.is_some() {
        for image in &loose {
            if volume
                .find(device, Some(IMAGES_FOLDER), &image.name)?
                .is_some()
            {
                return Err(ExfatError::NameExists(image.name.clone()).into());
            }
        }
    }
    // The entries that move, each file's two and those of its name, may
    // need the folder to grow. Room for that is counted in full, as if
    // the folder had none left.
    let entry_bytes: u64 = loose
        .iter()
        .map(|image| 32 * (2 + image.name.encode_utf16().count().div_ceil(15)) as u64)
        .sum();
    let growth = volume.allocated_bytes(entry_bytes);
    let setup = found.free_bytes - found.room_bytes;
    if setup.saturating_add(growth) > found.free_bytes {
        return Err(ExfatError::NoSpace {
            needed: setup.saturating_add(growth),
            free: found.free_bytes,
        }
        .into());
    }
    if folder
        .map_or(0, |folder| folder.size)
        .saturating_add(growth)
        > MAX_FOLDER_BYTES
    {
        return Err(ExfatError::DirectoryFull.into());
    }

    let pending = prepare(device, &mut volume, now)?;
    for image in &loose {
        volume.move_into(device, &image.name, IMAGES_FOLDER)?;
    }
    finish(device, &mut volume, &pending, now)?;
    describe(device, &volume, Some(watch))
}

/// Makes a drive ready to take an image: checks that Ventoy's settings
/// can be changed, then creates the images folder and Ventoy's settings
/// folder if they are missing. Empty folders change nothing about how the
/// drive starts; the settings themselves are written by [`finish`].
pub fn prepare(
    device: &mut dyn BlockDevice,
    volume: &mut Volume,
    now: u64,
) -> Result<Pending, LibraryError> {
    let config = planned_config(device, volume)?;
    for folder in [IMAGES_FOLDER, CONFIG_FOLDER] {
        if volume.find(device, None, folder)?.is_none() {
            volume.create_folder(device, folder, now)?;
        }
    }
    // Opened once here, so that a file where a folder should be is found
    // before the copy and not after it.
    volume.list(device, Some(IMAGES_FOLDER))?;
    volume.list(device, Some(CONFIG_FOLDER))?;
    Ok(Pending { config })
}

/// Checks that the settings still to be written fit beside an image of
/// `image_bytes` that is about to be copied.
pub fn check_room(volume: &Volume, pending: &Pending, image_bytes: u64) -> Result<(), ExfatError> {
    let reserve = config_reserve(volume, pending.config.as_deref());
    let free = volume.free_bytes();
    if volume.allocated_bytes(image_bytes).saturating_add(reserve) > free {
        return Err(ExfatError::NoSpace {
            needed: image_bytes.saturating_add(reserve),
            free,
        });
    }
    Ok(())
}

/// Limits the boot menu to the images folder, if it is not already.
pub fn finish(
    device: &mut dyn BlockDevice,
    volume: &mut Volume,
    pending: &Pending,
    now: u64,
) -> Result<(), LibraryError> {
    if let Some(config) = &pending.config {
        volume.write_file(device, Some(CONFIG_FOLDER), CONFIG_FILE, config, now)?;
    }
    Ok(())
}

/// The settings file the drive needs, or `None` if the one it has already
/// limits the boot menu to the images folder.
fn planned_config(
    device: &mut dyn BlockDevice,
    volume: &Volume,
) -> Result<Option<Vec<u8>>, LibraryError> {
    let existing = match volume.find(device, None, CONFIG_FOLDER)? {
        None => None,
        Some(_) => match volume.find(device, Some(CONFIG_FOLDER), CONFIG_FILE) {
            Ok(None) => None,
            Ok(Some(_)) => Some(
                volume
                    .read_file(device, Some(CONFIG_FOLDER), CONFIG_FILE, MAX_CONFIG_BYTES)
                    .map_err(config_unusable)?,
            ),
            Err(error) => return Err(config_unusable(error)),
        },
    };
    config::with_search_root(existing.as_deref(), &format!("/{IMAGES_FOLDER}"))
        .map_err(|error: ConfigError| LibraryError::Config(error.to_string()))
}

/// A settings file or folder that is not what it should be is a problem
/// with the settings; anything else is a problem with the drive.
fn config_unusable(error: ExfatError) -> LibraryError {
    match error {
        ExfatError::NotAFolder(_) | ExfatError::NotAFile(_) | ExfatError::TooLarge { .. } => {
            LibraryError::Config(format!(
                "{CONFIG_FOLDER}/{CONFIG_FILE} cannot be used: {error}"
            ))
        }
        other => LibraryError::Filesystem(other),
    }
}

/// The space writing `config` needs while the old file still exists, with
/// a cluster to spare should its folder have to grow.
fn config_reserve(volume: &Volume, config: Option<&[u8]>) -> u64 {
    config.map_or(0, |config| {
        volume.allocated_bytes(config.len() as u64) + volume.cluster_bytes()
    })
}

fn describe(
    device: &mut dyn BlockDevice,
    volume: &Volume,
    watch: Option<&mut dyn FnMut(Progress)>,
) -> Result<Library, LibraryError> {
    let hidden = |file: &FileInfo| file.name.starts_with('.');
    let top = volume.list(device, None)?;
    let folder = |name: &str| {
        top.iter()
            .find(|file| file.is_directory && file.name.eq_ignore_ascii_case(name))
    };
    let images: Vec<FileInfo> = match folder(IMAGES_FOLDER) {
        Some(_) => volume
            .list(device, Some(IMAGES_FOLDER))?
            .into_iter()
            .filter(|file| !file.is_directory && !hidden(file))
            .collect(),
        None => Vec::new(),
    };
    let loose: Vec<FileInfo> = top
        .iter()
        .filter(|file| !file.is_directory && !hidden(file) && is_image(&file.name))
        .cloned()
        .collect();

    let (config, config_problem) = match planned_config(device, volume) {
        Ok(config) => (config, None),
        Err(LibraryError::Config(problem)) => (None, Some(problem)),
        Err(other) => return Err(other),
    };
    let menu_limited = config.is_none() && config_problem.is_none();
    // The examination every change starts with, made here so that the
    // user hears of damage when the drive is looked at, not when a copy
    // is refused.
    let (damage, lost_bytes) = match watch.map(|watch| examine(device, volume, watch)) {
        None => (None, 0),
        Some(Ok(checked)) => (None, checked.lost_bytes),
        Some(Err(ExfatError::Device(error))) => return Err(error.into()),
        Some(Err(problem)) => (Some(problem), 0),
    };

    let cluster = volume.cluster_bytes();
    let free_bytes = volume.free_bytes();
    let total_bytes = volume.total_bytes();
    // The sizes come from the drive: files that claim more than exists
    // must not add up past what a number holds.
    let images_bytes = images
        .iter()
        .fold(0u64, |sum, file| {
            sum.saturating_add(volume.allocated_bytes(file.size))
        })
        .min(total_bytes);
    // The drive's own bookkeeping, the two folders and the settings file
    // are neither images nor the user's files.
    let config_file_bytes = match folder(CONFIG_FOLDER) {
        Some(_) => volume
            .find(device, Some(CONFIG_FOLDER), CONFIG_FILE)
            .ok()
            .flatten()
            .map_or(0, |file| volume.allocated_bytes(file.size)),
        None => 0,
    };
    let own_bytes = [
        volume.system_bytes(),
        folder(IMAGES_FOLDER).map_or(0, |file| file.size),
        folder(CONFIG_FOLDER).map_or(0, |file| file.size),
        config_file_bytes,
    ]
    .into_iter()
    .fold(0u64, u64::saturating_add);
    // A folder still to be made takes a cluster, and making it may take
    // one more, for the top folder to grow.
    let missing_folders = match [IMAGES_FOLDER, CONFIG_FOLDER]
        .into_iter()
        .filter(|name| folder(name).is_none())
        .count() as u64
    {
        0 => 0,
        missing => missing + 1,
    };
    Ok(Library {
        images,
        loose,
        menu_limited,
        config_problem,
        damage,
        lost_bytes,
        images_bytes,
        other_bytes: total_bytes
            .saturating_sub(free_bytes)
            .saturating_sub(images_bytes)
            .saturating_sub(own_bytes)
            .saturating_sub(lost_bytes),
        free_bytes,
        room_bytes: free_bytes
            .saturating_sub(missing_folders * cluster)
            .saturating_sub(config_reserve(volume, config.as_deref())),
        total_bytes,
    })
}

/// Checks, reading only, that nothing about the file system stands in the
/// way of changing the drive: the whole volume is consistent, and the
/// folders that are written to, the top folder, the images folder and
/// Ventoy's settings folder, are fit for it.
fn examine(
    device: &mut dyn BlockDevice,
    volume: &Volume,
    watch: &mut dyn FnMut(Progress),
) -> Result<Checked, ExfatError> {
    let checked = volume.check(device, watch)?;
    volume.check_changeable(device, None)?;
    for folder in [IMAGES_FOLDER, CONFIG_FOLDER] {
        if volume
            .find(device, None, folder)?
            .is_some_and(|found| found.is_directory)
        {
            volume.check_changeable(device, Some(folder))?;
        }
    }
    Ok(checked)
}

/// Whether Ventoy's boot menu would list a file of this name.
fn is_image(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, extension)| {
        IMAGE_EXTENSIONS
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    })
}

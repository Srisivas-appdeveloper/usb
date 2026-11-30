//! Works on an exFAT volume kept in a disk image, with the driver the app
//! uses on a USB drive. CI runs it on Windows and macOS against volumes
//! those systems formatted and filled themselves, to find out whether the
//! examination that precedes every change accepts what they write, and
//! whether they accept what the driver writes.
//!
//!     exfat_image check  IMAGE
//!     exfat_image list   IMAGE [FOLDER]
//!     exfat_image add    IMAGE FOLDER NAME FILE
//!     exfat_image put    IMAGE FOLDER NAME FILE
//!     exfat_image delete IMAGE FOLDER NAME
//!
//! IMAGE is a raw disk image, or a fixed-size VHD, which is one with a
//! sector of description after it. The volume is the image itself or the
//! first exFAT partition of its MBR or GUID partition table. FOLDER is a
//! folder in the volume's top folder, made if it is missing.
//!
//! `check` examines the volume as before a change and prints what that
//! cost. `add` copies FILE the way an image is copied: space reserved,
//! data written, then recorded. `put` writes FILE the way the settings
//! file is written, replacing one of that name. A refused or failed
//! command prints `refused: why` and exits with status 1.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::process::ExitCode;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use bootpilot_disk::exfat::{Region, Volume};
use bootpilot_disk::{gpt, mbr, SECTOR};
use bootpilot_usbio::{BlockDevice, DeviceError, DeviceFacts};

const USAGE: &str = "usage:
  exfat_image check  IMAGE
  exfat_image list   IMAGE [FOLDER]
  exfat_image add    IMAGE FOLDER NAME FILE
  exfat_image put    IMAGE FOLDER NAME FILE
  exfat_image delete IMAGE FOLDER NAME";

/// Data is copied this much at a time.
const CHUNK: usize = 1 << 20;
/// The largest file `put` takes, as it is held in memory.
const PUT_LIMIT: u64 = 16 << 20;

/// A disk image as a block device that counts what is read from it.
struct Image {
    file: File,
    facts: DeviceFacts,
    reads: u64,
    bytes_read: u64,
}

impl Image {
    fn open(path: &str) -> Result<Self, String> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .map_err(|error| format!("cannot open {path}: {error}"))?;
        let len = file
            .metadata()
            .map_err(|error| format!("cannot read {path}: {error}"))?
            .len();
        Ok(Image {
            file,
            facts: DeviceFacts {
                vendor: "Image".into(),
                product: "File".into(),
                block_size: SECTOR as u32,
                block_count: len / SECTOR as u64,
                removable: true,
            },
            reads: 0,
            bytes_read: 0,
        })
    }

    fn seek(&mut self, lba: u64, len: usize) -> Result<(), DeviceError> {
        let sectors = (len / SECTOR) as u64;
        if !len.is_multiple_of(SECTOR)
            || lba
                .checked_add(sectors)
                .is_none_or(|end| end > self.facts.block_count)
        {
            return Err(DeviceError::Io(format!(
                "{len} bytes at sector {lba} are not inside the image"
            )));
        }
        self.file
            .seek(SeekFrom::Start(lba * SECTOR as u64))
            .map(drop)
            .map_err(io_error)
    }
}

fn io_error(error: std::io::Error) -> DeviceError {
    DeviceError::Io(error.to_string())
}

impl BlockDevice for Image {
    fn facts(&self) -> &DeviceFacts {
        &self.facts
    }

    fn read_blocks(&mut self, lba: u64, buf: &mut [u8]) -> Result<(), DeviceError> {
        self.seek(lba, buf.len())?;
        self.reads += 1;
        self.bytes_read += buf.len() as u64;
        self.file.read_exact(buf).map_err(io_error)
    }

    fn write_blocks(&mut self, lba: u64, data: &[u8]) -> Result<(), DeviceError> {
        self.seek(lba, data.len())?;
        self.file.write_all(data).map_err(io_error)
    }

    fn flush(&mut self) -> Result<(), DeviceError> {
        self.file.sync_data().map_err(io_error)
    }
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let result = match arguments.as_slice() {
        ["check", image] => check(image),
        ["list", image, folder @ ..] if folder.len() <= 1 => list(image, folder.first().copied()),
        ["add", image, folder, name, file] => add(image, folder, name, file),
        ["put", image, folder, name, file] => put(image, folder, name, file),
        ["delete", image, folder, name] => delete(image, folder, name),
        _ => Err(USAGE.to_string()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            println!("{why}");
            ExitCode::FAILURE
        }
    }
}

fn refused(error: impl std::fmt::Display) -> String {
    format!("refused: {error}")
}

/// Whether the sector at `lba` starts an exFAT volume.
fn starts_exfat(image: &mut Image, lba: u64) -> Result<bool, String> {
    let mut sector = [0u8; SECTOR];
    image.read_blocks(lba, &mut sector).map_err(refused)?;
    Ok(&sector[3..11] == b"EXFAT   ")
}

/// Finds the volume: the whole image, or the first partition of its
/// table that starts like one.
fn find_volume(image: &mut Image) -> Result<Region, String> {
    let block_count = image.facts.block_count;
    if starts_exfat(image, 0)? {
        return Ok(Region {
            start_lba: 0,
            sectors: block_count,
        });
    }
    let mut candidates: Vec<Region> = Vec::new();
    if let Some(entries) = gpt::read_first_entries(image).map_err(refused)? {
        candidates.extend(entries.iter().flatten().map(|entry| Region {
            start_lba: entry.first_lba,
            sectors: entry.sectors(),
        }));
    }
    let mut first = [0u8; SECTOR];
    image.read_blocks(0, &mut first).map_err(refused)?;
    if let Some(table) = mbr::read_table(&first) {
        candidates.extend(table.iter().flatten().map(|entry| Region {
            start_lba: u64::from(entry.start_lba),
            sectors: u64::from(entry.sectors),
        }));
    }
    for region in candidates {
        let inside = region
            .start_lba
            .checked_add(region.sectors)
            .is_some_and(|end| end <= block_count);
        if inside && region.sectors > 0 && starts_exfat(image, region.start_lba)? {
            return Ok(region);
        }
    }
    Err("refused: no exFAT volume found in the image".to_string())
}

fn open(path: &str) -> Result<(Image, Volume), String> {
    let mut image = Image::open(path)?;
    let region = find_volume(&mut image)?;
    let volume = Volume::open(&mut image, region).map_err(refused)?;
    Ok((image, volume))
}

fn check(path: &str) -> Result<(), String> {
    let mut image = Image::open(path)?;
    let region = find_volume(&mut image)?;
    let volume = Volume::open(&mut image, region).map_err(refused)?;
    println!(
        "volume at sector {}, {} sectors, clusters of {} bytes, {} bytes free of {}",
        region.start_lba,
        region.sectors,
        volume.cluster_bytes(),
        volume.free_bytes(),
        volume.total_bytes()
    );
    let (reads, bytes) = (image.reads, image.bytes_read);
    let started = Instant::now();
    let checked = volume.verify(&mut image, &mut |_| {}).map_err(refused)?;
    let took = started.elapsed();
    let files = volume
        .census(&mut image)
        .map_err(refused)?
        .iter()
        .filter(|item| !item.path.is_empty())
        .count();
    println!(
        "sound: {files} files and folders, {} folders read, {} bytes lost",
        checked.folders, checked.lost_bytes
    );
    println!(
        "cost: {} reads, {} bytes, {} ms",
        image.reads - reads,
        image.bytes_read - bytes,
        took.as_millis()
    );
    Ok(())
}

fn list(path: &str, folder: Option<&str>) -> Result<(), String> {
    let (mut image, volume) = open(path)?;
    for file in volume.list(&mut image, folder).map_err(refused)? {
        let kind = if file.is_directory { "folder" } else { "file" };
        println!("{kind} {} {}", file.size, file.name);
    }
    Ok(())
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// Makes `folder` in the top folder unless it is there.
fn ensure_folder(image: &mut Image, volume: &mut Volume, folder: &str) -> Result<(), String> {
    if volume.find(image, None, folder).map_err(refused)?.is_none() {
        volume
            .create_folder(image, folder, now())
            .map_err(refused)?;
    }
    Ok(())
}

fn add(path: &str, folder: &str, name: &str, file: &str) -> Result<(), String> {
    let (mut image, mut volume) = open(path)?;
    let mut source = File::open(file).map_err(|error| format!("cannot open {file}: {error}"))?;
    let size = source
        .metadata()
        .map_err(|error| format!("cannot read {file}: {error}"))?
        .len();
    ensure_folder(&mut image, &mut volume, folder)?;
    let allocation = volume
        .allocate(&mut image, Some(folder), name, size)
        .map_err(refused)?;
    let mut left = size;
    for extent in volume.extents(&allocation) {
        let mut lba = extent.lba;
        let mut room = extent.sectors * SECTOR as u64;
        while room > 0 && left > 0 {
            let wanted = left.min(room).min(CHUNK as u64) as usize;
            let mut chunk = vec![0u8; wanted.div_ceil(SECTOR) * SECTOR];
            source
                .read_exact(&mut chunk[..wanted])
                .map_err(|error| format!("cannot read {file}: {error}"))?;
            image.write_blocks(lba, &chunk).map_err(refused)?;
            lba += (chunk.len() / SECTOR) as u64;
            room -= chunk.len() as u64;
            left -= wanted as u64;
        }
    }
    volume
        .commit(&mut image, &allocation, now())
        .map_err(refused)?;
    println!("added {folder}/{name}, {size} bytes");
    Ok(())
}

fn put(path: &str, folder: &str, name: &str, file: &str) -> Result<(), String> {
    let (mut image, mut volume) = open(path)?;
    let mut data = Vec::new();
    File::open(file)
        .and_then(|source| source.take(PUT_LIMIT + 1).read_to_end(&mut data))
        .map_err(|error| format!("cannot read {file}: {error}"))?;
    if data.len() as u64 > PUT_LIMIT {
        return Err(format!("{file} is larger than {PUT_LIMIT} bytes"));
    }
    ensure_folder(&mut image, &mut volume, folder)?;
    volume
        .write_file(&mut image, Some(folder), name, &data, now())
        .map_err(refused)?;
    println!("put {folder}/{name}, {} bytes", data.len());
    Ok(())
}

fn delete(path: &str, folder: &str, name: &str) -> Result<(), String> {
    let (mut image, mut volume) = open(path)?;
    volume
        .delete(&mut image, Some(folder), name)
        .map_err(refused)?;
    println!("deleted {folder}/{name}");
    Ok(())
}

//! A block device backed by a sparse file, so writers can be exercised on a
//! desktop without USB hardware.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

use bootpilot_usbio::block::check_range;
use bootpilot_usbio::{BlockDevice, DeviceError, DeviceFacts};

pub struct EmulatedBlockDevice {
    file: File,
    facts: DeviceFacts,
}

impl EmulatedBlockDevice {
    /// Creates a zero-filled device of the size described by `facts`.
    pub fn create(path: &Path, facts: DeviceFacts) -> Result<Self, DeviceError> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(path)
            .map_err(io_error)?;
        file.set_len(facts.capacity_bytes()).map_err(io_error)?;
        Ok(EmulatedBlockDevice { file, facts })
    }

    /// Reopens a device created earlier, keeping its contents — the
    /// equivalent of unplugging a drive and plugging it back in.
    pub fn open(path: &Path, facts: DeviceFacts) -> Result<Self, DeviceError> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .map_err(io_error)?;
        let len = file.metadata().map_err(io_error)?.len();
        if len != facts.capacity_bytes() {
            return Err(DeviceError::Io(format!(
                "backing file is {len} bytes, expected {}",
                facts.capacity_bytes()
            )));
        }
        Ok(EmulatedBlockDevice { file, facts })
    }

    fn seek_to(&mut self, lba: u64) -> Result<(), DeviceError> {
        let offset = lba * u64::from(self.facts.block_size);
        self.file
            .seek(SeekFrom::Start(offset))
            .map(drop)
            .map_err(io_error)
    }
}

/// Whether every byte is zero, compared a block at a time.
pub fn is_zero(data: &[u8]) -> bool {
    const ZEROS: [u8; 4096] = [0; 4096];
    data.chunks(ZEROS.len())
        .all(|chunk| chunk == &ZEROS[..chunk.len()])
}

fn io_error(error: std::io::Error) -> DeviceError {
    DeviceError::Io(error.to_string())
}

impl BlockDevice for EmulatedBlockDevice {
    fn facts(&self) -> &DeviceFacts {
        &self.facts
    }

    fn read_blocks(&mut self, lba: u64, buf: &mut [u8]) -> Result<(), DeviceError> {
        check_range(&self.facts, lba, buf.len())?;
        self.seek_to(lba)?;
        self.file.read_exact(buf).map_err(io_error)
    }

    fn write_blocks(&mut self, lba: u64, data: &[u8]) -> Result<(), DeviceError> {
        check_range(&self.facts, lba, data.len())?;
        // Zeros written over zeros change nothing, and leaving them out
        // keeps the backing file sparse: a test can then copy a mostly
        // empty image of many gigabytes without filling the disk.
        if is_zero(data) {
            let mut present = vec![0u8; data.len()];
            self.seek_to(lba)?;
            self.file.read_exact(&mut present).map_err(io_error)?;
            if is_zero(&present) {
                return Ok(());
            }
        }
        self.seek_to(lba)?;
        self.file.write_all(data).map_err(io_error)
    }

    fn flush(&mut self) -> Result<(), DeviceError> {
        self.file.sync_data().map_err(io_error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(block_count: u64) -> DeviceFacts {
        DeviceFacts {
            vendor: "Emulated".into(),
            product: "Stick".into(),
            block_size: 512,
            block_count,
            removable: true,
        }
    }

    #[test]
    fn new_device_reads_as_zeros_and_keeps_what_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("stick.img");
        let mut device = EmulatedBlockDevice::create(&path, facts(2048)).unwrap();

        let mut buf = vec![0xFFu8; 1024];
        device.read_blocks(2046, &mut buf).unwrap();
        assert!(buf.iter().all(|&b| b == 0));

        let data: Vec<u8> = (0..1024).map(|i| (i % 253) as u8).collect();
        device.write_blocks(10, &data).unwrap();
        device.flush().unwrap();
        drop(device);

        let mut reopened = EmulatedBlockDevice::open(&path, facts(2048)).unwrap();
        reopened.read_blocks(10, &mut buf).unwrap();
        assert_eq!(buf, data);
    }

    #[test]
    fn zeros_replace_what_was_there_before() {
        let dir = tempfile::tempdir().unwrap();
        let mut device =
            EmulatedBlockDevice::create(&dir.path().join("stick.img"), facts(8)).unwrap();
        device.write_blocks(2, &[0xEEu8; 1024]).unwrap();
        device.write_blocks(0, &[0u8; 4096]).unwrap();

        let mut buf = vec![0xFFu8; 4096];
        device.read_blocks(0, &mut buf).unwrap();
        assert!(buf.iter().all(|&b| b == 0));
    }

    #[test]
    fn transfers_past_the_end_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let mut device =
            EmulatedBlockDevice::create(&dir.path().join("stick.img"), facts(8)).unwrap();
        assert!(matches!(
            device.write_blocks(8, &[0u8; 512]),
            Err(DeviceError::OutOfRange { .. })
        ));
        assert!(matches!(
            device.read_blocks(0, &mut [0u8; 511]),
            Err(DeviceError::Misaligned { .. })
        ));
    }

    #[test]
    fn reopening_with_the_wrong_geometry_fails() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("stick.img");
        EmulatedBlockDevice::create(&path, facts(8)).unwrap();
        assert!(EmulatedBlockDevice::open(&path, facts(16)).is_err());
    }
}

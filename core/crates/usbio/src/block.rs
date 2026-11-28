//! The block-device abstraction shared by real USB drives and emulated ones.

use thiserror::Error;

/// What a device reports about itself. Every field comes from the device
/// (SCSI INQUIRY and READ CAPACITY), never from the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceFacts {
    pub vendor: String,
    pub product: String,
    /// Logical block size in bytes.
    pub block_size: u32,
    pub block_count: u64,
    /// The removable-medium bit from SCSI INQUIRY.
    pub removable: bool,
}

impl DeviceFacts {
    pub fn capacity_bytes(&self) -> u64 {
        self.block_count.saturating_mul(u64::from(self.block_size))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DeviceError {
    #[error("the USB device was disconnected")]
    Detached,
    #[error("the device did not answer in time ({0})")]
    Timeout(&'static str),
    #[error("no medium is present in the device")]
    NoMedium,
    #[error("the device is not ready")]
    NotReady,
    #[error("the device is write-protected")]
    WriteProtected,
    #[error(
        "the device rejected the command (sense key {key:#04x}, ASC {asc:#04x}, ASCQ {ascq:#04x})"
    )]
    Scsi { key: u8, asc: u8, ascq: u8 },
    #[error("USB mass-storage protocol error: {0}")]
    Protocol(String),
    #[error("unsupported device: {0}")]
    Unsupported(String),
    #[error("blocks {lba}..{end} are outside the device ({block_count} blocks)")]
    OutOfRange {
        lba: u64,
        end: u64,
        block_count: u64,
    },
    #[error("buffer of {len} bytes is not a whole number of {block_size}-byte blocks")]
    Misaligned { len: usize, block_size: u32 },
    #[error("I/O error: {0}")]
    Io(String),
}

/// A device addressed in fixed-size logical blocks.
pub trait BlockDevice: Send {
    fn facts(&self) -> &DeviceFacts;

    /// Reads `buf.len() / block_size` blocks starting at `lba`.
    fn read_blocks(&mut self, lba: u64, buf: &mut [u8]) -> Result<(), DeviceError>;

    /// Writes `data.len() / block_size` blocks starting at `lba`.
    fn write_blocks(&mut self, lba: u64, data: &[u8]) -> Result<(), DeviceError>;

    /// Asks the device to commit its write cache to the medium.
    fn flush(&mut self) -> Result<(), DeviceError>;
}

/// Validates a transfer against the device geometry and returns the number
/// of blocks it covers.
pub fn check_range(facts: &DeviceFacts, lba: u64, len: usize) -> Result<u64, DeviceError> {
    let block_size = facts.block_size as usize;
    if block_size == 0 || !len.is_multiple_of(block_size) {
        return Err(DeviceError::Misaligned {
            len,
            block_size: facts.block_size,
        });
    }
    let blocks = (len / block_size) as u64;
    let end = lba.saturating_add(blocks);
    if end > facts.block_count {
        return Err(DeviceError::OutOfRange {
            lba,
            end,
            block_count: facts.block_count,
        });
    }
    Ok(blocks)
}

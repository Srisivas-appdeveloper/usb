//! Disk-level building blocks: partition tables, the exFAT filesystem, and
//! the emulated block device used by tests.

pub mod emulated;
pub mod exfat;
pub mod gpt;
pub mod mbr;
#[cfg(any(test, feature = "testing"))]
pub mod testing;

pub use emulated::EmulatedBlockDevice;

/// The only sector size this crate works with. Devices with another size
/// are refused before any of this code runs.
pub const SECTOR: usize = 512;

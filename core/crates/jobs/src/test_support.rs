//! Helpers shared by this crate's tests: emulated drives that misbehave on
//! request, and deterministic test images.

use std::sync::{Arc, Mutex};

use bootpilot_disk::EmulatedBlockDevice;
use bootpilot_usbio::{BlockDevice, DeviceError, DeviceFacts};

pub(crate) const MIB: usize = 1 << 20;

pub(crate) fn facts(capacity_bytes: u64) -> DeviceFacts {
    DeviceFacts {
        vendor: "Emulated".into(),
        product: "Stick".into(),
        block_size: 512,
        block_count: capacity_bytes / 512,
        removable: true,
    }
}

/// A deterministic image with a boot signature and non-repeating body.
pub(crate) fn image(len: usize) -> Vec<u8> {
    let mut state = 0x2545_F491u32;
    let mut data: Vec<u8> = (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        })
        .collect();
    data[510] = 0x55;
    data[511] = 0xAA;
    data
}

/// What a test wants the device to do wrong.
#[derive(Default)]
pub(crate) struct Faults {
    /// Fail this write call (1-based) once with a transient error.
    pub(crate) transient_write: Option<u32>,
    /// Report a disconnect from this write call (1-based) onwards.
    pub(crate) detach_at_write: Option<u32>,
    /// Silently store a wrong byte in this write call (1-based).
    pub(crate) corrupt_write: Option<u32>,
    /// Fail every read with a transient error.
    pub(crate) failing_reads: bool,
}

pub(crate) struct FaultyDevice {
    pub(crate) inner: EmulatedBlockDevice,
    pub(crate) faults: Faults,
    pub(crate) writes: u32,
    pub(crate) written_lbas: Arc<Mutex<Vec<u64>>>,
}

impl BlockDevice for FaultyDevice {
    fn facts(&self) -> &DeviceFacts {
        self.inner.facts()
    }

    fn read_blocks(&mut self, lba: u64, buf: &mut [u8]) -> Result<(), DeviceError> {
        if self.faults.failing_reads {
            return Err(DeviceError::Timeout("READ(10)"));
        }
        self.inner.read_blocks(lba, buf)
    }

    fn write_blocks(&mut self, lba: u64, data: &[u8]) -> Result<(), DeviceError> {
        self.writes += 1;
        if self
            .faults
            .detach_at_write
            .is_some_and(|at| self.writes >= at)
        {
            return Err(DeviceError::Detached);
        }
        if self.faults.transient_write == Some(self.writes) {
            return Err(DeviceError::Timeout("WRITE(10)"));
        }
        self.written_lbas.lock().unwrap().push(lba);
        if self.faults.corrupt_write == Some(self.writes) {
            let mut corrupted = data.to_vec();
            corrupted[100] ^= 0x01;
            return self.inner.write_blocks(lba, &corrupted);
        }
        self.inner.write_blocks(lba, data)
    }

    fn flush(&mut self) -> Result<(), DeviceError> {
        self.inner.flush()
    }
}

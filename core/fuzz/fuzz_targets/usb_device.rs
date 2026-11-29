//! A USB device that answers the mass-storage protocol with anything at
//! all: wrong lengths, wrong tags, stalls, silence, nonsense geometry.
#![no_main]

use std::time::Duration;

use bootpilot_fuzz::Input;
use bootpilot_usbio::bot::{BulkTransport, TransportError};
use bootpilot_usbio::guard;
use bootpilot_usbio::{BlockDevice, ScsiBotDevice};
use libfuzzer_sys::fuzz_target;

struct Hostile<'a> {
    input: Input<'a>,
    /// The tag of the last command, which an honest status repeats.
    tag: [u8; 4],
    /// How many more answers the device gives before it is unplugged, so
    /// that a driver which retries for ever is seen to hang.
    patience: u32,
}

impl Hostile<'_> {
    fn failure(&mut self, choice: u8) -> Option<TransportError> {
        if self.patience == 0 || self.input.is_empty() {
            return Some(TransportError::Disconnected);
        }
        self.patience -= 1;
        match choice % 16 {
            0 => Some(TransportError::Stall),
            1 => Some(TransportError::Timeout),
            2 => Some(TransportError::Disconnected),
            3 => Some(TransportError::Other("made up".into())),
            _ => None,
        }
    }
}

impl BulkTransport for Hostile<'_> {
    fn bulk_out(&mut self, data: &[u8], _timeout: Duration) -> Result<(), TransportError> {
        // A command block starts with "USBC" and its tag.
        if data.len() == 31 && data.starts_with(b"USBC") {
            self.tag.copy_from_slice(&data[4..8]);
        }
        let choice = self.input.byte();
        match self.failure(choice | 0x10) {
            // Sending fails far less often than receiving.
            Some(error) if choice == 0xFF => Err(error),
            Some(TransportError::Disconnected) if self.patience == 0 => {
                Err(TransportError::Disconnected)
            }
            _ => Ok(()),
        }
    }

    fn bulk_in(&mut self, buf: &mut [u8], _timeout: Duration) -> Result<usize, TransportError> {
        let choice = self.input.byte();
        if let Some(error) = self.failure(choice) {
            return Err(error);
        }
        let len = match choice % 16 {
            // A status block that is right in form: signature, the
            // command's tag, then whatever residue and result.
            4..=9 => {
                let mut status = [0u8; 13];
                status[..4].copy_from_slice(b"USBS");
                status[4..8].copy_from_slice(&self.tag);
                status[8..12].copy_from_slice(&self.input.u32().to_le_bytes());
                status[12] = self.input.byte() % 4;
                let len = status.len().min(buf.len());
                buf[..len].copy_from_slice(&status[..len]);
                len
            }
            // As much data as was asked for.
            10..=12 => {
                let bytes = self.input.bytes(buf.len());
                buf[..bytes.len()].copy_from_slice(bytes);
                buf.len()
            }
            // Some other amount of data.
            _ => {
                let wanted = usize::from(self.input.byte()).min(buf.len());
                let bytes = self.input.bytes(wanted);
                buf[..bytes.len()].copy_from_slice(bytes);
                bytes.len()
            }
        };
        Ok(len)
    }

    fn clear_halt_in(&mut self) -> Result<(), TransportError> {
        let choice = self.input.byte();
        self.failure(choice | 0x10).map_or(
            Ok(()),
            |error| {
                if choice == 0xFF {
                    Err(error)
                } else {
                    Ok(())
                }
            },
        )
    }

    fn clear_halt_out(&mut self) -> Result<(), TransportError> {
        self.clear_halt_in()
    }

    fn mass_storage_reset(&mut self) -> Result<(), TransportError> {
        self.clear_halt_in()
    }
}

fuzz_target!(|data: &[u8]| {
    let transport = Hostile {
        input: Input::new(data),
        tag: [0; 4],
        patience: 400,
    };
    let Ok(mut device) = ScsiBotDevice::open(transport) else {
        return;
    };
    let facts = device.facts().clone();
    // Whatever geometry the device claims, the safety rules have an
    // answer for it, and only 512-byte removable drives pass.
    if let guard::Eligibility::Allowed { .. } = guard::evaluate(&facts) {
        assert!(facts.block_size == 512 && facts.removable);
        assert!(facts.capacity_bytes() <= guard::HARD_LIMIT_BYTES);
    }
    let _ = guard::format_capacity(facts.capacity_bytes());

    let block = (facts.block_size as usize).clamp(1, 4096);
    let mut buffer = vec![0u8; block * 3];
    let _ = device.read_blocks(0, &mut buffer[..block]);
    let _ = device.read_blocks(facts.block_count.saturating_sub(2), &mut buffer);
    let _ = device.read_blocks(u64::MAX, &mut buffer);
    let _ = device.write_blocks(1, &buffer[..block]);
    let _ = device.flush();
});

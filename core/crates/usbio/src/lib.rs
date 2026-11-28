//! Block-level access to USB mass-storage devices.
//!
//! The crate is layered so that everything except the `nusb` glue runs on a
//! desktop:
//!
//! * [`block`] — the [`BlockDevice`] trait every writer talks to.
//! * [`guard`] — the safety rules deciding whether a device may be written.
//! * [`scsi`] — command and response encoding.
//! * [`bot`] — SCSI over USB Bulk-Only Transport, generic over a
//!   [`bot::BulkTransport`].
//! * `nusb_transport` — the real transport, wrapping a usbfs file descriptor
//!   (Linux and Android only).

pub mod block;
pub mod bot;
pub mod guard;
pub mod scsi;

#[cfg(any(target_os = "linux", target_os = "android"))]
pub mod nusb_transport;

pub use block::{BlockDevice, DeviceError, DeviceFacts};
pub use bot::ScsiBotDevice;

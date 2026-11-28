//! Flash jobs: the state machine that takes an image and a block device
//! through confirmation, writing and read-back verification.
//!
//! Nothing here depends on Android or on the UI bridge. Events leave through
//! plain callbacks, and devices arrive as [`bootpilot_usbio::BlockDevice`]
//! trait objects, so the whole flow runs against a sparse file in tests.

pub mod control;
pub mod flash;
pub mod manager;
pub mod multiboot;
pub mod state;
mod support;
#[cfg(test)]
mod test_support;
pub mod types;

pub use control::JobControl;
pub use manager::JobManager;
pub use state::{DeviceIdentity, PersistedJob};
pub use types::{ConfirmPrompt, ErrorCode, JobError, JobEvent, JobState};

//! Ventoy multiboot drives.
//!
//! * [`archive`] reads the boot images out of an official Ventoy release
//!   archive after checking its SHA-256 against the pinned value. Ventoy's
//!   binaries are never part of this repository or the app.
//! * [`install`] lays a drive out the way Ventoy's own installer does.
//! * [`library`] finds a Ventoy drive's data partition and manages the
//!   image files on it.

pub mod archive;
pub mod install;
pub mod library;

pub use archive::{BootImages, Release, PINNED_RELEASE};

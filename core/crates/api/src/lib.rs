//! The surface the Android app calls into.
//!
//! This is the only crate that knows about flutter_rust_bridge and JNI. It
//! translates between bridge-friendly value types and the core crates, and
//! holds no logic of its own beyond opening file descriptors handed over by
//! the platform.

pub mod api;
mod frb_generated;

#[cfg(target_os = "android")]
mod android;

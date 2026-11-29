//! Resumable HTTP downloads, verified by SHA-256.
//!
//! A download goes to `NAME.part` next to its destination, in up to four
//! ranges fetched in parallel, with its progress recorded in `NAME.meta`.
//! If it stops because the network dropped or the app was shut down, the
//! next run for the same destination continues where each range left off.
//! When every byte is there the file is hashed; only a file whose SHA-256
//! is one of the accepted values is renamed to its destination. A file
//! that fails the check is deleted.
//!
//! Nothing here knows about Flutter or Android: progress goes to a plain
//! callback, so the crate is tested on a desktop against a local server.

mod engine;
mod error;
mod manager;
mod meta;
mod store;
#[cfg(test)]
mod test_server;
#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;
use std::time::Duration;

pub use engine::run;
pub use error::{DownloadError, ErrorCode};
pub use manager::Manager;
pub use store::{Partial, Store, Stored};

/// What to fetch and how to recognise it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// Where the file can be fetched from, tried in order. A later address
    /// is used only if an earlier one cannot serve the file at all.
    pub urls: Vec<String>,
    /// Where the verified file ends up.
    pub dest: PathBuf,
    /// SHA-256 values, in lowercase hex, any one of which the file may
    /// have. Must not be empty: nothing is kept without a check.
    pub accepted_sha256: Vec<String>,
    /// The file's exact size, when it is known beforehand.
    pub size: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Asking the server about the file.
    Starting,
    Downloading,
    /// Hashing the downloaded file.
    Verifying,
    Done,
    Failed,
    Cancelled,
}

impl State {
    pub fn is_terminal(self) -> bool {
        matches!(self, State::Done | State::Failed | State::Cancelled)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub state: State,
    pub bytes_done: u64,
    /// Zero while the size is not known.
    pub bytes_total: u64,
    pub speed_bps: u64,
    pub eta_s: Option<u64>,
    pub message: Option<String>,
    pub error: Option<DownloadError>,
}

pub type EventSink = Arc<dyn Fn(Event) + Send + Sync>;

const RUNNING: u8 = 0;
const CANCELLED: u8 = 1;
const PAUSED: u8 = 2;

/// Lets another thread stop a running download.
#[derive(Debug, Default)]
pub struct Control {
    stop: AtomicU8,
}

impl Control {
    /// Stops the download and deletes what was fetched so far.
    pub fn cancel(&self) {
        self.stop.store(CANCELLED, Ordering::SeqCst);
    }

    /// Stops the download but keeps what was fetched, so that it can be
    /// continued later. Has no effect once the download was cancelled.
    pub fn pause(&self) {
        let _ = self
            .stop
            .compare_exchange(RUNNING, PAUSED, Ordering::SeqCst, Ordering::SeqCst);
    }

    pub(crate) fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst) != RUNNING
    }

    pub(crate) fn cancelled(&self) -> bool {
        self.stop.load(Ordering::SeqCst) == CANCELLED
    }
}

/// How a download behaves. The defaults are what the app uses; tests
/// shorten the waits and talk to a local server.
#[derive(Debug, Clone)]
pub struct Options {
    /// Ranges fetched at the same time.
    pub streams: u32,
    /// How often a range is asked for again after a network failure
    /// without any progress in between.
    pub attempts: u32,
    pub retry_delay: Duration,
    /// How long a connection may stay silent before it counts as failed.
    pub read_timeout: Duration,
    /// Whether plain `http://` addresses are allowed. Off outside tests.
    pub allow_http: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            streams: 4,
            attempts: 5,
            retry_delay: Duration::from_secs(2),
            read_timeout: Duration::from_secs(60),
            allow_http: false,
        }
    }
}

/// The partial file and the progress record that belong to `dest`.
pub fn partial_paths(dest: &std::path::Path) -> (PathBuf, PathBuf) {
    let with = |suffix: &str| {
        let mut name = dest.as_os_str().to_os_string();
        name.push(suffix);
        PathBuf::from(name)
    };
    (with(".part"), with(".meta"))
}

/// Deletes what an unfinished download of `dest` left behind.
pub fn discard_partial(dest: &std::path::Path) {
    let (part, meta) = partial_paths(dest);
    let _ = std::fs::remove_file(part);
    let _ = std::fs::remove_file(meta);
}

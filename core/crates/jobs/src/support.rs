//! Pieces shared by every kind of job: chunked transfers with retries,
//! progress metering, and error classification.

use std::collections::VecDeque;
use std::io::{Read, Seek};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use bootpilot_usbio::DeviceError;

use crate::types::{ErrorCode, JobError, JobEvent, JobState};

/// Bytes moved per write or read-back step, and the unit of retry.
pub const CHUNK_BYTES: usize = 1 << 20;

pub(crate) const SECTOR: usize = 512;
pub(crate) const IO_ATTEMPTS: u32 = 3;
pub(crate) const DEFAULT_RETRY_DELAY: Duration = Duration::from_millis(500);
const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);
const SPEED_WINDOW: Duration = Duration::from_secs(5);

/// A seekable image, typically a file.
pub trait ImageSource: Read + Seek + Send {}
impl<T: Read + Seek + Send> ImageSource for T {}

pub type EventSink = Arc<dyn Fn(JobEvent) + Send + Sync>;

/// An event with only its state and byte counts filled in.
pub(crate) fn new_event(
    job_id: &str,
    state: JobState,
    bytes_done: u64,
    bytes_total: u64,
) -> JobEvent {
    JobEvent {
        job_id: job_id.to_string(),
        state,
        progress: if bytes_total == 0 {
            0.0
        } else {
            bytes_done as f64 / bytes_total as f64
        },
        bytes_done,
        bytes_total,
        speed_bps: 0,
        eta_s: None,
        message: None,
        confirm: None,
        error: None,
    }
}

/// Runs one chunk transfer, retrying transient failures. A detached or
/// write-protected device is reported at once: retrying cannot help.
pub(crate) fn with_retries(
    retry_delay: Duration,
    code: ErrorCode,
    lba: u64,
    mut transfer: impl FnMut() -> Result<(), DeviceError>,
) -> Result<(), JobError> {
    let mut attempt = 1;
    loop {
        match transfer() {
            Ok(()) => return Ok(()),
            Err(error @ (DeviceError::Detached | DeviceError::WriteProtected)) => {
                return Err(device_failure(code, &format!("block {lba}"), &error));
            }
            Err(error) if attempt == IO_ATTEMPTS => {
                return Err(device_failure(
                    code,
                    &format!("block {lba}, attempt {attempt}"),
                    &error,
                ));
            }
            Err(_) => {
                attempt += 1;
                thread::sleep(retry_delay);
            }
        }
    }
}

pub(crate) fn image_error(error: std::io::Error) -> JobError {
    JobError::new(ErrorCode::ImageReadFailed, error.to_string())
}

/// Classifies a device failure. `fallback` is the code for errors that are
/// neither a disconnect nor write protection.
pub(crate) fn device_failure(fallback: ErrorCode, context: &str, error: &DeviceError) -> JobError {
    let code = match error {
        DeviceError::Detached => ErrorCode::UsbDetached,
        DeviceError::WriteProtected => ErrorCode::UsbWriteProtected,
        _ => fallback,
    };
    JobError::new(code, format!("{context}: {error}"))
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Rate-limits progress events and derives speed and time remaining from a
/// sliding window of recent samples.
pub(crate) struct Meter {
    total: u64,
    samples: VecDeque<(Instant, u64)>,
    last_report: Option<Instant>,
}

impl Meter {
    pub(crate) fn new(total: u64) -> Self {
        Meter {
            total,
            samples: VecDeque::new(),
            last_report: None,
        }
    }

    /// Records progress and returns `(bytes per second, seconds remaining)`
    /// when an event is due.
    pub(crate) fn sample(&mut self, done: u64) -> Option<(u64, Option<u64>)> {
        let now = Instant::now();
        self.samples.push_back((now, done));
        while self
            .samples
            .front()
            .is_some_and(|(time, _)| now.duration_since(*time) > SPEED_WINDOW)
        {
            self.samples.pop_front();
        }

        let due = self
            .last_report
            .is_none_or(|last| now.duration_since(last) >= PROGRESS_INTERVAL);
        if !due && done != self.total {
            return None;
        }
        self.last_report = Some(now);

        let (oldest_time, oldest_done) = *self.samples.front()?;
        let elapsed = now.duration_since(oldest_time).as_secs_f64();
        let speed_bps = if elapsed > 0.0 {
            ((done - oldest_done) as f64 / elapsed) as u64
        } else {
            0
        };
        let eta_s = (speed_bps > 0).then(|| (self.total - done).div_ceil(speed_bps));
        Some((speed_bps, eta_s))
    }
}

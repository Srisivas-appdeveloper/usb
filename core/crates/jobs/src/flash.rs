//! Raw image flashing: check, confirm, write, read back, compare.
//!
//! The order of operations is the safety argument:
//!
//! 1. The device is checked against [`bootpilot_usbio::guard`].
//! 2. The image is checked for size and a boot signature.
//! 3. The job stops in `awaiting_confirm` until [`JobControl::confirm`]
//!    accepts the digits typed by the user.
//! 4. Only then is the first block written.
//! 5. Every byte written is read back and compared by SHA-256.

use std::collections::VecDeque;
use std::io::{Read, Seek, SeekFrom};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use bootpilot_usbio::guard::{self, Eligibility};
use bootpilot_usbio::{BlockDevice, DeviceError};
use sha2::{Digest, Sha256};

use crate::control::{confirmation_code, JobControl};
use crate::state::{DeviceIdentity, PersistedJob, StateStore};
use crate::types::{ConfirmPrompt, ErrorCode, JobError, JobEvent, JobState};

/// Bytes moved per write or read-back step, and the unit of retry.
pub const CHUNK_BYTES: usize = 1 << 20;

const SECTOR: usize = 512;
const IMAGE_HEAD_BYTES: u64 = 1 << 20;
const DEFAULT_CHECKPOINT_BYTES: u64 = 64 << 20;
const IO_ATTEMPTS: u32 = 3;
const DEFAULT_RETRY_DELAY: Duration = Duration::from_millis(500);
const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);
const SPEED_WINDOW: Duration = Duration::from_secs(5);

/// A seekable image, typically a file.
pub trait ImageSource: Read + Seek + Send {}
impl<T: Read + Seek + Send> ImageSource for T {}

pub type EventSink = Arc<dyn Fn(JobEvent) + Send + Sync>;

pub struct FlashJob {
    pub job_id: String,
    pub image_name: String,
    /// The record of an interrupted job to continue, if any.
    pub resume_from: Option<PersistedJob>,
    pub store: StateStore,
    pub control: Arc<JobControl>,
    pub emit: EventSink,
    /// Distance between flushed, persisted resume points.
    pub checkpoint_bytes: u64,
    pub retry_delay: Duration,
}

impl FlashJob {
    pub fn new(
        job_id: String,
        image_name: String,
        resume_from: Option<PersistedJob>,
        store: StateStore,
        control: Arc<JobControl>,
        emit: EventSink,
    ) -> Self {
        FlashJob {
            job_id,
            image_name,
            resume_from,
            store,
            control,
            emit,
            checkpoint_bytes: DEFAULT_CHECKPOINT_BYTES,
            retry_delay: DEFAULT_RETRY_DELAY,
        }
    }
}

enum Outcome {
    Done { sha256: String },
    Cancelled(CancelPoint),
}

enum CancelPoint {
    BeforeWrite,
    DuringWrite,
    DuringVerify,
}

/// Runs the job to a terminal state and returns it. The device and image
/// are closed before the terminal event is emitted, so the platform may
/// release the USB connection as soon as it sees that event.
pub fn run(job: FlashJob, device: Box<dyn BlockDevice>, image: Box<dyn ImageSource>) -> JobState {
    let mut run = Run {
        record: job.resume_from.clone(),
        job,
    };
    run.emit(JobState::Queued, 0, 0, None);
    let outcome = run.execute(device, image);
    run.finish(outcome)
}

struct Run {
    job: FlashJob,
    /// The persisted record, once this run has adopted or created one.
    record: Option<PersistedJob>,
}

impl Run {
    fn execute(
        &mut self,
        mut device: Box<dyn BlockDevice>,
        mut image: Box<dyn ImageSource>,
    ) -> Result<Outcome, JobError> {
        let facts = device.facts().clone();
        let warnings = match guard::evaluate(&facts) {
            Eligibility::Allowed { warnings } => warnings,
            Eligibility::Blocked(reason) => {
                return Err(JobError::new(
                    ErrorCode::UnsupportedDevice,
                    reason.message(),
                ))
            }
        };
        let identity = DeviceIdentity::of(&facts);

        let image_len = image.seek(SeekFrom::End(0)).map_err(image_error)?;
        let head = read_image_head(image.as_mut(), image_len)?;
        if head.len() < SECTOR || head[SECTOR - 2..SECTOR] != [0x55, 0xAA] {
            return Err(JobError::new(
                ErrorCode::ImageInvalid,
                format!(
                    "{} has no boot signature in its first sector, so a drive written from it would not boot",
                    self.job.image_name
                ),
            ));
        }
        if image_len > identity.capacity_bytes {
            return Err(JobError::new(
                ErrorCode::ImageTooLarge,
                format!(
                    "the image is {} but the drive holds only {}",
                    guard::format_capacity(image_len),
                    guard::format_capacity(identity.capacity_bytes)
                ),
            ));
        }
        let head_sha256 = hex(&Sha256::digest(&head));

        let resume_from = match &self.record {
            Some(previous) => {
                if previous.device != identity {
                    return Err(JobError::new(
                        ErrorCode::DeviceChanged,
                        format!(
                            "this job belongs to {} {} ({} bytes), but the connected drive is {} {} ({} bytes)",
                            previous.device.vendor,
                            previous.device.product,
                            previous.device.capacity_bytes,
                            identity.vendor,
                            identity.product,
                            identity.capacity_bytes
                        ),
                    ));
                }
                if previous.image_len != image_len || previous.image_head_sha256 != head_sha256 {
                    return Err(JobError::new(
                        ErrorCode::ImageChanged,
                        format!(
                            "the selected file is not the {} this job started with",
                            previous.image_name
                        ),
                    ));
                }
                previous.durable_bytes
            }
            None => 0,
        };

        let mut record = PersistedJob::new(
            self.job.job_id.clone(),
            self.job.image_name.clone(),
            image_len,
            head_sha256,
            identity.clone(),
        );
        record.durable_bytes = resume_from;
        self.save(record)?;

        self.job
            .control
            .open_gate(confirmation_code(identity.capacity_bytes));
        let mut event = self.event(JobState::AwaitingConfirm, 0, image_len);
        event.confirm = Some(ConfirmPrompt {
            vendor: identity.vendor,
            product: identity.product,
            capacity_bytes: identity.capacity_bytes,
            capacity_exact: guard::format_exact_bytes(identity.capacity_bytes),
            capacity_rounded: guard::format_capacity(identity.capacity_bytes),
            image_name: self.job.image_name.clone(),
            image_bytes: image_len,
            warnings: warnings.iter().map(|warning| warning.message()).collect(),
            resume_from_bytes: resume_from,
        });
        (self.job.emit)(event);
        if !self.job.control.wait_for_confirmation() {
            return Ok(Outcome::Cancelled(CancelPoint::BeforeWrite));
        }

        self.update_record(|record| record.state = JobState::Writing)?;
        let Some(expected) = self.write(device.as_mut(), image.as_mut(), image_len, resume_from)?
        else {
            return Ok(Outcome::Cancelled(CancelPoint::DuringWrite));
        };

        self.update_record(|record| record.state = JobState::VerifyingWrite)?;
        let Some(actual) = self.read_back(device.as_mut(), image_len)? else {
            return Ok(Outcome::Cancelled(CancelPoint::DuringVerify));
        };
        if actual != expected {
            return Err(JobError::new(
                ErrorCode::VerifyFailed,
                format!("image SHA-256 is {expected} but the drive reads back as {actual}"),
            ));
        }
        Ok(Outcome::Done { sha256: actual })
    }

    /// Streams the image to the device and returns its SHA-256, or `None`
    /// if the job was cancelled.
    fn write(
        &mut self,
        device: &mut dyn BlockDevice,
        image: &mut dyn ImageSource,
        image_len: u64,
        resume_from: u64,
    ) -> Result<Option<String>, JobError> {
        image.seek(SeekFrom::Start(0)).map_err(image_error)?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; CHUNK_BYTES];
        let mut meter = Meter::new(image_len);
        let mut offset = 0u64;
        let mut last_checkpoint = resume_from;

        while offset < image_len {
            if self.job.control.is_cancelled() {
                return Ok(None);
            }
            let already_written = offset < resume_from;
            let limit = if already_written {
                resume_from
            } else {
                image_len
            };
            let len = (limit - offset).min(CHUNK_BYTES as u64) as usize;
            image.read_exact(&mut buf[..len]).map_err(image_error)?;
            hasher.update(&buf[..len]);

            if !already_written {
                let padded = len.next_multiple_of(SECTOR);
                buf[len..padded].fill(0);
                let lba = offset / SECTOR as u64;
                self.with_retries(ErrorCode::UsbWriteFailed, lba, || {
                    device.write_blocks(lba, &buf[..padded])
                })?;
            }
            offset += len as u64;

            if !already_written
                && (offset - last_checkpoint >= self.job.checkpoint_bytes || offset == image_len)
            {
                device
                    .flush()
                    .map_err(|error| device_failure(ErrorCode::UsbWriteFailed, "flush", &error))?;
                self.update_record(|record| record.durable_bytes = offset)?;
                last_checkpoint = offset;
            }
            if let Some((speed_bps, eta_s)) = meter.sample(offset) {
                let mut event = self.event(JobState::Writing, offset, image_len);
                event.speed_bps = speed_bps;
                event.eta_s = eta_s;
                if already_written {
                    event.message = Some("Skipping the part that is already on the drive".into());
                }
                (self.job.emit)(event);
            }
        }
        Ok(Some(hex(&hasher.finalize())))
    }

    /// Reads the written range back and returns its SHA-256, or `None` if
    /// the job was cancelled.
    fn read_back(
        &mut self,
        device: &mut dyn BlockDevice,
        image_len: u64,
    ) -> Result<Option<String>, JobError> {
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; CHUNK_BYTES];
        let mut meter = Meter::new(image_len);
        let mut offset = 0u64;

        self.emit(JobState::VerifyingWrite, 0, image_len, None);
        while offset < image_len {
            if self.job.control.is_cancelled() {
                return Ok(None);
            }
            let len = (image_len - offset).min(CHUNK_BYTES as u64) as usize;
            let padded = len.next_multiple_of(SECTOR);
            let lba = offset / SECTOR as u64;
            self.with_retries(ErrorCode::UsbReadFailed, lba, || {
                device.read_blocks(lba, &mut buf[..padded])
            })?;
            hasher.update(&buf[..len]);
            offset += len as u64;

            if let Some((speed_bps, eta_s)) = meter.sample(offset) {
                let mut event = self.event(JobState::VerifyingWrite, offset, image_len);
                event.speed_bps = speed_bps;
                event.eta_s = eta_s;
                (self.job.emit)(event);
            }
        }
        Ok(Some(hex(&hasher.finalize())))
    }

    /// Runs one chunk transfer, retrying transient failures. A detached or
    /// write-protected device is reported at once: retrying cannot help.
    fn with_retries(
        &self,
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
                    thread::sleep(self.job.retry_delay);
                }
            }
        }
    }

    fn finish(mut self, outcome: Result<Outcome, JobError>) -> JobState {
        let (state, message, error) = match outcome {
            Ok(Outcome::Done { sha256 }) => (
                JobState::Done,
                format!("Written and verified. SHA-256: {sha256}"),
                None,
            ),
            Ok(Outcome::Cancelled(point)) => {
                let message = match point {
                    CancelPoint::BeforeWrite => "Cancelled. Nothing was written to the drive.",
                    CancelPoint::DuringWrite => {
                        "Cancelled. The drive is partly written and will not boot until it is flashed again."
                    }
                    CancelPoint::DuringVerify => {
                        "Cancelled before verification finished. The drive was written but not checked."
                    }
                };
                (JobState::Cancelled, message.to_string(), None)
            }
            Err(error) => (JobState::Failed, error.detail.clone(), Some(error)),
        };

        // A recoverable failure keeps its record so the job can be resumed;
        // every other ending removes it.
        let stored = match (&error, self.record.take()) {
            (Some(error), Some(mut record)) if error.recoverable => {
                record.state = JobState::Failed;
                record.error = Some(error.clone());
                self.job.store.save(&record)
            }
            _ => self.job.store.clear(),
        };

        let mut event = self.event(state, 0, 0);
        event.progress = if state == JobState::Done { 1.0 } else { 0.0 };
        event.message = Some(match stored {
            Ok(()) => message,
            Err(store_error) => format!(
                "{message} (The job record could not be updated: {})",
                store_error.detail
            ),
        });
        event.error = error;
        (self.job.emit)(event);
        state
    }

    fn save(&mut self, record: PersistedJob) -> Result<(), JobError> {
        self.job.store.save(&record)?;
        self.record = Some(record);
        Ok(())
    }

    fn update_record(&mut self, change: impl FnOnce(&mut PersistedJob)) -> Result<(), JobError> {
        if let Some(record) = self.record.as_mut() {
            change(record);
            self.job.store.save(record)?;
        }
        Ok(())
    }

    fn event(&self, state: JobState, bytes_done: u64, bytes_total: u64) -> JobEvent {
        JobEvent {
            job_id: self.job.job_id.clone(),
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

    fn emit(&self, state: JobState, bytes_done: u64, bytes_total: u64, message: Option<String>) {
        let mut event = self.event(state, bytes_done, bytes_total);
        event.message = message;
        (self.job.emit)(event);
    }
}

fn read_image_head(image: &mut dyn ImageSource, image_len: u64) -> Result<Vec<u8>, JobError> {
    let mut head = vec![0u8; image_len.min(IMAGE_HEAD_BYTES) as usize];
    image.seek(SeekFrom::Start(0)).map_err(image_error)?;
    image.read_exact(&mut head).map_err(image_error)?;
    Ok(head)
}

fn image_error(error: std::io::Error) -> JobError {
    JobError::new(ErrorCode::ImageReadFailed, error.to_string())
}

/// Classifies a device failure. `fallback` is the code for errors that are
/// neither a disconnect nor write protection.
fn device_failure(fallback: ErrorCode, context: &str, error: &DeviceError) -> JobError {
    let code = match error {
        DeviceError::Detached => ErrorCode::UsbDetached,
        DeviceError::WriteProtected => ErrorCode::UsbWriteProtected,
        _ => fallback,
    };
    JobError::new(code, format!("{context}: {error}"))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Rate-limits progress events and derives speed and time remaining from a
/// sliding window of recent samples.
struct Meter {
    total: u64,
    samples: VecDeque<(Instant, u64)>,
    last_report: Option<Instant>,
}

impl Meter {
    fn new(total: u64) -> Self {
        Meter {
            total,
            samples: VecDeque::new(),
            last_report: None,
        }
    }

    /// Records progress and returns `(bytes per second, seconds remaining)`
    /// when an event is due.
    fn sample(&mut self, done: u64) -> Option<(u64, Option<u64>)> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Cursor;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    use bootpilot_disk::EmulatedBlockDevice;
    use bootpilot_usbio::DeviceFacts;

    const MIB: usize = 1 << 20;

    fn facts(capacity_bytes: u64) -> DeviceFacts {
        DeviceFacts {
            vendor: "Emulated".into(),
            product: "Stick".into(),
            block_size: 512,
            block_count: capacity_bytes / 512,
            removable: true,
        }
    }

    /// A deterministic image with a boot signature and non-repeating body.
    fn image(len: usize) -> Vec<u8> {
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
    struct Faults {
        /// Fail this write call (1-based) once with a transient error.
        transient_write: Option<u32>,
        /// Report a disconnect from this write call (1-based) onwards.
        detach_at_write: Option<u32>,
        /// Silently store a wrong byte in this write call (1-based).
        corrupt_write: Option<u32>,
        /// Fail every read with a transient error.
        failing_reads: bool,
    }

    struct FaultyDevice {
        inner: EmulatedBlockDevice,
        faults: Faults,
        writes: u32,
        written_lbas: Arc<Mutex<Vec<u64>>>,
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

    /// One emulated drive plus the phone-side state directory.
    struct Bench {
        dir: tempfile::TempDir,
        facts: DeviceFacts,
        events: Arc<Mutex<Vec<JobEvent>>>,
        written_lbas: Arc<Mutex<Vec<u64>>>,
    }

    /// How the simulated user answers the confirm-wipe screen.
    #[derive(Clone, Copy)]
    enum Answer {
        Correct,
        WrongThenCancel,
        CancelAtWriteProgress(u64),
    }

    impl Bench {
        fn new(capacity_bytes: u64) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let facts = facts(capacity_bytes);
            EmulatedBlockDevice::create(&dir.path().join("stick.img"), facts.clone()).unwrap();
            Bench {
                dir,
                facts,
                events: Arc::default(),
                written_lbas: Arc::default(),
            }
        }

        fn stick_path(&self) -> PathBuf {
            self.dir.path().join("stick.img")
        }

        fn store(&self) -> StateStore {
            StateStore::new(self.dir.path())
        }

        fn device(&self, faults: Faults) -> Box<dyn BlockDevice> {
            Box::new(FaultyDevice {
                inner: EmulatedBlockDevice::open(&self.stick_path(), self.facts.clone()).unwrap(),
                faults,
                writes: 0,
                written_lbas: Arc::clone(&self.written_lbas),
            })
        }

        fn flash(
            &self,
            device: Box<dyn BlockDevice>,
            image: &[u8],
            resume_from: Option<PersistedJob>,
            answer: Answer,
        ) -> JobState {
            let control = Arc::new(JobControl::default());
            let emit: EventSink = {
                let control = Arc::clone(&control);
                let events = Arc::clone(&self.events);
                Arc::new(move |event: JobEvent| {
                    if let Some(prompt) = &event.confirm {
                        let code = confirmation_code(prompt.capacity_bytes);
                        match answer {
                            Answer::Correct | Answer::CancelAtWriteProgress(_) => {
                                control.confirm(&code).unwrap();
                            }
                            Answer::WrongThenCancel => {
                                let wrong = format!("{:04}", (prompt.capacity_bytes + 1) % 10_000);
                                assert_eq!(
                                    control.confirm(&wrong).unwrap_err().code,
                                    ErrorCode::ConfirmMismatch
                                );
                                control.cancel();
                            }
                        }
                    }
                    if let Answer::CancelAtWriteProgress(bytes) = answer {
                        if event.state == JobState::Writing && event.bytes_done >= bytes {
                            control.cancel();
                        }
                    }
                    events.lock().unwrap().push(event);
                })
            };
            let mut job = FlashJob::new(
                "j_test".into(),
                "test.iso".into(),
                resume_from,
                self.store(),
                control,
                emit,
            );
            job.checkpoint_bytes = 2 * MIB as u64;
            job.retry_delay = Duration::ZERO;
            run(job, device, Box::new(Cursor::new(image.to_vec())))
        }

        fn last_event(&self) -> JobEvent {
            self.events.lock().unwrap().last().unwrap().clone()
        }

        fn states(&self) -> Vec<JobState> {
            let mut states: Vec<JobState> = self
                .events
                .lock()
                .unwrap()
                .iter()
                .map(|e| e.state)
                .collect();
            states.dedup();
            states
        }

        fn stick_contents(&self) -> Vec<u8> {
            fs::read(self.stick_path()).unwrap()
        }
    }

    fn assert_stick_holds(path: &Path, image: &[u8]) {
        let stick = fs::read(path).unwrap();
        assert_eq!(&stick[..image.len()], image, "image bytes are on the drive");
        assert!(
            stick[image.len()..].iter().all(|&b| b == 0),
            "nothing beyond the image was touched"
        );
    }

    #[test]
    fn flashes_verifies_and_reports_every_state_in_order() {
        let bench = Bench::new(16 * MIB as u64);
        let image = image(5 * MIB + 123);
        let state = bench.flash(
            bench.device(Faults::default()),
            &image,
            None,
            Answer::Correct,
        );

        assert_eq!(state, JobState::Done);
        assert_eq!(
            bench.states(),
            [
                JobState::Queued,
                JobState::AwaitingConfirm,
                JobState::Writing,
                JobState::VerifyingWrite,
                JobState::Done
            ]
        );
        assert_stick_holds(&bench.stick_path(), &image);

        let done = bench.last_event();
        assert_eq!(done.progress, 1.0);
        assert_eq!(
            done.message.unwrap(),
            format!(
                "Written and verified. SHA-256: {}",
                hex(&Sha256::digest(&image))
            )
        );
        assert_eq!(bench.store().load().unwrap(), None);
    }

    #[test]
    fn confirm_prompt_describes_the_drive_from_device_facts() {
        let bench = Bench::new(16 * MIB as u64);
        bench.flash(
            bench.device(Faults::default()),
            &image(MIB),
            None,
            Answer::Correct,
        );
        let events = bench.events.lock().unwrap();
        let prompt = events.iter().find_map(|e| e.confirm.clone()).unwrap();
        assert_eq!(
            prompt,
            ConfirmPrompt {
                vendor: "Emulated".into(),
                product: "Stick".into(),
                capacity_bytes: 16_777_216,
                capacity_exact: "16,777,216".into(),
                capacity_rounded: "16.8 MB".into(),
                image_name: "test.iso".into(),
                image_bytes: MIB as u64,
                warnings: vec![],
                resume_from_bytes: 0,
            }
        );
    }

    #[test]
    fn nothing_is_written_without_the_right_confirmation() {
        let bench = Bench::new(16 * MIB as u64);
        let state = bench.flash(
            bench.device(Faults::default()),
            &image(3 * MIB),
            None,
            Answer::WrongThenCancel,
        );

        assert_eq!(state, JobState::Cancelled);
        assert!(bench.written_lbas.lock().unwrap().is_empty());
        assert!(bench.stick_contents().iter().all(|&b| b == 0));
        assert_eq!(
            bench.last_event().message.unwrap(),
            "Cancelled. Nothing was written to the drive."
        );
        assert_eq!(bench.store().load().unwrap(), None);
    }

    #[test]
    fn blocked_devices_fail_before_any_confirmation_is_requested() {
        let bench = Bench::new(16 * MIB as u64);
        let mut fixed_disk = bench.facts.clone();
        fixed_disk.removable = false;
        let device = EmulatedBlockDevice::open(&bench.stick_path(), fixed_disk).unwrap();
        let state = bench.flash(Box::new(device), &image(MIB), None, Answer::Correct);

        assert_eq!(state, JobState::Failed);
        assert_eq!(bench.states(), [JobState::Queued, JobState::Failed]);
        let error = bench.last_event().error.unwrap();
        assert_eq!(error.code, ErrorCode::UnsupportedDevice);
        assert!(!error.recoverable);
        assert!(bench.stick_contents().iter().all(|&b| b == 0));
    }

    #[test]
    fn images_that_cannot_boot_or_do_not_fit_are_rejected() {
        let bench = Bench::new(4 * MIB as u64);

        let mut not_bootable = image(MIB);
        not_bootable[510] = 0;
        bench.flash(
            bench.device(Faults::default()),
            &not_bootable,
            None,
            Answer::Correct,
        );
        assert_eq!(
            bench.last_event().error.unwrap().code,
            ErrorCode::ImageInvalid
        );

        bench.flash(
            bench.device(Faults::default()),
            &[0u8; 100],
            None,
            Answer::Correct,
        );
        assert_eq!(
            bench.last_event().error.unwrap().code,
            ErrorCode::ImageInvalid
        );

        bench.flash(
            bench.device(Faults::default()),
            &image(5 * MIB),
            None,
            Answer::Correct,
        );
        assert_eq!(
            bench.last_event().error.unwrap().code,
            ErrorCode::ImageTooLarge
        );

        assert!(bench.written_lbas.lock().unwrap().is_empty());
    }

    #[test]
    fn image_exactly_filling_the_drive_is_accepted() {
        let bench = Bench::new(4 * MIB as u64);
        let image = image(4 * MIB);
        let state = bench.flash(
            bench.device(Faults::default()),
            &image,
            None,
            Answer::Correct,
        );
        assert_eq!(state, JobState::Done);
        assert_eq!(bench.stick_contents(), image);
    }

    #[test]
    fn transient_write_errors_are_retried() {
        let bench = Bench::new(16 * MIB as u64);
        let image = image(4 * MIB);
        let faults = Faults {
            transient_write: Some(2),
            ..Faults::default()
        };
        let state = bench.flash(bench.device(faults), &image, None, Answer::Correct);
        assert_eq!(state, JobState::Done);
        assert_stick_holds(&bench.stick_path(), &image);
    }

    #[test]
    fn silent_corruption_is_caught_by_read_back() {
        let bench = Bench::new(16 * MIB as u64);
        let faults = Faults {
            corrupt_write: Some(3),
            ..Faults::default()
        };
        let state = bench.flash(bench.device(faults), &image(4 * MIB), None, Answer::Correct);

        assert_eq!(state, JobState::Failed);
        let error = bench.last_event().error.unwrap();
        assert_eq!(error.code, ErrorCode::VerifyFailed);
        assert!(!error.recoverable);
        assert_eq!(bench.store().load().unwrap(), None);
    }

    #[test]
    fn replug_resumes_from_the_last_flushed_checkpoint() {
        let bench = Bench::new(16 * MIB as u64);
        let image = image(5 * MIB + 700);

        // The fourth 1 MiB write fails: 3 MiB were sent, 2 MiB are flushed.
        let faults = Faults {
            detach_at_write: Some(4),
            ..Faults::default()
        };
        let state = bench.flash(bench.device(faults), &image, None, Answer::Correct);
        assert_eq!(state, JobState::Failed);
        let error = bench.last_event().error.unwrap();
        assert_eq!(error.code, ErrorCode::UsbDetached);
        assert!(error.recoverable);

        let record = bench.store().load().unwrap().unwrap();
        assert_eq!(record.durable_bytes, 2 * MIB as u64);
        assert_eq!(record.state, JobState::Failed);
        assert_eq!(record.error, Some(error));

        bench.written_lbas.lock().unwrap().clear();
        bench.events.lock().unwrap().clear();
        let state = bench.flash(
            bench.device(Faults::default()),
            &image,
            Some(record),
            Answer::Correct,
        );
        assert_eq!(state, JobState::Done);
        assert_stick_holds(&bench.stick_path(), &image);

        let first_lba_rewritten = *bench.written_lbas.lock().unwrap().iter().min().unwrap();
        assert_eq!(first_lba_rewritten, 2 * MIB as u64 / 512);
        let events = bench.events.lock().unwrap();
        let prompt = events.iter().find_map(|e| e.confirm.clone()).unwrap();
        assert_eq!(prompt.resume_from_bytes, 2 * MIB as u64);
        assert_eq!(bench.store().load().unwrap(), None);
    }

    #[test]
    fn resume_refuses_a_different_drive_or_image_and_keeps_the_record() {
        let bench = Bench::new(16 * MIB as u64);
        let image_a = image(5 * MIB);
        let faults = Faults {
            detach_at_write: Some(4),
            ..Faults::default()
        };
        bench.flash(bench.device(faults), &image_a, None, Answer::Correct);
        let record = bench.store().load().unwrap().unwrap();

        let other = Bench::new(32 * MIB as u64);
        let other_device = EmulatedBlockDevice::open(&other.stick_path(), other.facts.clone());
        let state = bench.flash(
            Box::new(other_device.unwrap()),
            &image_a,
            Some(record.clone()),
            Answer::Correct,
        );
        assert_eq!(state, JobState::Failed);
        assert_eq!(
            bench.last_event().error.unwrap().code,
            ErrorCode::DeviceChanged
        );
        assert!(other.stick_contents().iter().all(|&b| b == 0));

        let mut image_b = image_a.clone();
        image_b[4096] ^= 0xFF;
        let state = bench.flash(
            bench.device(Faults::default()),
            &image_b,
            Some(record.clone()),
            Answer::Correct,
        );
        assert_eq!(state, JobState::Failed);
        assert_eq!(
            bench.last_event().error.unwrap().code,
            ErrorCode::ImageChanged
        );

        let kept = bench.store().load().unwrap().unwrap();
        assert_eq!(kept.durable_bytes, record.durable_bytes);
        assert_eq!(kept.device, record.device);
    }

    #[test]
    fn read_failures_during_verify_can_be_resumed_without_rewriting() {
        let bench = Bench::new(16 * MIB as u64);
        let image = image(3 * MIB);
        let faults = Faults {
            failing_reads: true,
            ..Faults::default()
        };
        let state = bench.flash(bench.device(faults), &image, None, Answer::Correct);
        assert_eq!(state, JobState::Failed);
        assert_eq!(
            bench.last_event().error.unwrap().code,
            ErrorCode::UsbReadFailed
        );

        let record = bench.store().load().unwrap().unwrap();
        assert_eq!(record.durable_bytes, image.len() as u64);

        bench.written_lbas.lock().unwrap().clear();
        let state = bench.flash(
            bench.device(Faults::default()),
            &image,
            Some(record),
            Answer::Correct,
        );
        assert_eq!(state, JobState::Done);
        assert!(bench.written_lbas.lock().unwrap().is_empty());
    }

    #[test]
    fn cancelling_mid_write_stops_and_says_the_drive_is_incomplete() {
        let bench = Bench::new(16 * MIB as u64);
        let state = bench.flash(
            bench.device(Faults::default()),
            &image(8 * MIB),
            None,
            Answer::CancelAtWriteProgress(MIB as u64),
        );
        assert_eq!(state, JobState::Cancelled);
        assert!(bench.written_lbas.lock().unwrap().len() < 8);
        assert!(bench
            .last_event()
            .message
            .unwrap()
            .contains("partly written"));
        assert_eq!(bench.store().load().unwrap(), None);
    }
}

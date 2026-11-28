//! Jobs for multiboot (Ventoy) drives.
//!
//! Two jobs live here:
//!
//! * **Set up and copy** erases a drive, lays it out as a Ventoy drive and
//!   copies one image onto it. It passes through the same confirm-wipe gate
//!   as raw flashing before the first write.
//! * **Add** copies one more image onto a drive that already is a Ventoy
//!   drive. It erases nothing, so it has no wipe confirmation; instead the
//!   core must recognise the drive as a Ventoy drive, and the image only
//!   becomes visible once it has been written and read back.
//!
//! Neither job can be resumed. Both are safe to start again: setting up
//! starts from scratch, and an interrupted copy leaves the drive's file
//! table as it was.

use std::io::SeekFrom;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bootpilot_disk::exfat::{self, Allocation, ExfatError, Volume};
use bootpilot_usbio::guard::{self, Eligibility};
use bootpilot_usbio::{BlockDevice, DeviceError};
use bootpilot_ventoy::archive::{self, BootImages, Release};
use bootpilot_ventoy::install::{Identity, LayoutError, Plan};
use bootpilot_ventoy::library::{self, LibraryError};
use sha2::{Digest, Sha256};

use crate::control::{confirmation_code, JobControl};
use crate::support::{
    device_failure, hex, image_error, new_event, with_retries, EventSink, ImageSource, Meter,
    CHUNK_BYTES, DEFAULT_RETRY_DELAY, SECTOR,
};
use crate::types::{ConfirmPrompt, ErrorCode, JobError, JobEvent, JobState};

const SETUP_RESTART_HINT: &str =
    "Reconnect the drive and start again. Setting up starts from the beginning.";
const ADD_RESTART_HINT: &str =
    "Reconnect the drive and start again. The images already on the drive are untouched.";

/// What the user is told about a Ventoy drive with a GUID partition table.
const GPT_UNSUPPORTED: &str = "This drive was set up by Ventoy elsewhere in GPT style. That is \
     not supported yet: its images cannot be listed, added to or deleted here.";
const ERASES_VENTOY_GPT: &str = "This is a Ventoy drive made elsewhere in GPT style. Setting it \
     up again erases every image on it.";
const ERASES_VENTOY: &str =
    "This is already a multiboot drive. Setting it up again erases every image on it.";

/// What a setup job installs: a Ventoy release archive and how to check it.
pub struct VentoySource {
    pub archive: Box<dyn ImageSource>,
    pub release: Release,
}

pub struct MultibootJob {
    pub job_id: String,
    pub image_name: String,
    /// `Some` to erase the drive and set it up first; `None` to add the
    /// image to a drive that already is a Ventoy drive.
    pub setup: Option<VentoySource>,
    pub control: Arc<JobControl>,
    pub emit: EventSink,
    pub retry_delay: Duration,
    /// The random values of a newly set up drive. `None` draws them from
    /// the operating system.
    pub identity: Option<Identity>,
}

impl MultibootJob {
    pub fn new(
        job_id: String,
        image_name: String,
        setup: Option<VentoySource>,
        control: Arc<JobControl>,
        emit: EventSink,
    ) -> Self {
        MultibootJob {
            job_id,
            image_name,
            setup,
            control,
            emit,
            retry_delay: DEFAULT_RETRY_DELAY,
            identity: None,
        }
    }
}

enum Outcome {
    Done {
        sha256: String,
        installed: Option<&'static str>,
    },
    Cancelled(CancelPoint),
}

enum CancelPoint {
    BeforeWrite,
    DuringSetup,
    DuringCopy,
}

/// Runs the job to a terminal state and returns it. The device is closed
/// before the terminal event is emitted.
pub fn run(
    mut job: MultibootJob,
    device: Box<dyn BlockDevice>,
    image: Box<dyn ImageSource>,
) -> JobState {
    (job.emit)(new_event(&job.job_id, JobState::Queued, 0, 0));
    let setting_up = job.setup.is_some();
    let outcome = execute(&mut job, device, image);

    let (state, message, error) = match outcome {
        Ok(Outcome::Done { sha256, installed }) => {
            let what = match installed {
                Some(version) => format!("Ventoy {version} installed, {} copied", job.image_name),
                None => format!("{} copied", job.image_name),
            };
            (
                JobState::Done,
                format!("{what} and verified. SHA-256: {sha256}"),
                None,
            )
        }
        Ok(Outcome::Cancelled(point)) => {
            let message = match point {
                CancelPoint::BeforeWrite => "Cancelled. Nothing was written to the drive.",
                CancelPoint::DuringSetup => {
                    "Cancelled. The drive is partly set up and must be set up again before use."
                }
                CancelPoint::DuringCopy => {
                    "Cancelled. The image was not added; everything else on the drive is as it was."
                }
            };
            (JobState::Cancelled, message.to_string(), None)
        }
        Err(error) => {
            let hint = if setting_up {
                SETUP_RESTART_HINT
            } else {
                ADD_RESTART_HINT
            };
            let error = error.for_restart(hint);
            (JobState::Failed, error.detail.clone(), Some(error))
        }
    };
    let mut event = new_event(&job.job_id, state, 0, 0);
    event.progress = if state == JobState::Done { 1.0 } else { 0.0 };
    event.message = Some(message);
    event.error = error;
    (job.emit)(event);
    state
}

fn execute(
    job: &mut MultibootJob,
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
    let image_len = image.seek(SeekFrom::End(0)).map_err(image_error)?;
    exfat::check_name(&job.image_name).map_err(filesystem_error)?;
    if image_len == 0 {
        return Err(filesystem_error(ExfatError::EmptyFile));
    }

    let Some(mut source) = job.setup.take() else {
        // Adding to an existing Ventoy drive.
        let mut volume = library::open(device.as_mut()).map_err(library_error)?;
        let allocation = volume
            .allocate(device.as_mut(), &job.image_name, image_len)
            .map_err(filesystem_error)?;
        let mut copy = Copy::new(job, 0, image_len);
        let Some(sha256) = copy.run(device.as_mut(), image.as_mut(), &mut volume, &allocation)?
        else {
            return Ok(Outcome::Cancelled(CancelPoint::DuringCopy));
        };
        return Ok(Outcome::Done {
            sha256,
            installed: None,
        });
    };

    // --- Setting a drive up ---------------------------------------------
    let mut checking = new_event(&job.job_id, JobState::VerifyingDownload, 0, 0);
    checking.message = Some(format!("Checking {}", source.release.file_name));
    (job.emit)(checking);
    let images = archive::load(&mut source.archive, &source.release)
        .map_err(|error| JobError::new(ErrorCode::VentoyArchiveInvalid, error.to_string()))?;
    drop(source.archive);

    let identity = match job.identity {
        Some(identity) => identity,
        None => random_identity()?,
    };
    let plan = Plan::new(facts.block_count, identity).map_err(|error| match error {
        LayoutError::TooSmall { .. } | LayoutError::TooLarge => {
            JobError::new(ErrorCode::UnsupportedDevice, error.to_string())
        }
    })?;
    let room = exfat::capacity_when_empty(plan.data.sectors, plan.cluster_sectors)
        .map_err(filesystem_error)?;
    if image_len > room {
        return Err(JobError::new(
            ErrorCode::ImageTooLarge,
            format!(
                "the image is {} but a multiboot drive made from this drive holds {}",
                guard::format_capacity(image_len),
                guard::format_capacity(room)
            ),
        ));
    }

    // A drive that already is a Ventoy drive holds images, in whatever
    // style it was made: the confirm screen says they will be lost.
    let mut warnings: Vec<String> = warnings.iter().map(|warning| warning.message()).collect();
    match library::find_data_partition(device.as_mut()) {
        Ok(_) => warnings.insert(0, ERASES_VENTOY.to_string()),
        Err(LibraryError::GptVentoy) => warnings.insert(0, ERASES_VENTOY_GPT.to_string()),
        Err(LibraryError::NotVentoy(_)) => {}
        Err(other) => return Err(library_error(other)),
    }

    let capacity = facts.capacity_bytes();
    job.control.open_gate(confirmation_code(capacity));
    let mut event = new_event(&job.job_id, JobState::AwaitingConfirm, 0, image_len);
    event.confirm = Some(ConfirmPrompt {
        vendor: facts.vendor.clone(),
        product: facts.product.clone(),
        capacity_bytes: capacity,
        capacity_exact: guard::format_exact_bytes(capacity),
        capacity_rounded: guard::format_capacity(capacity),
        image_name: format!("Ventoy {} and {}", source.release.version, job.image_name),
        image_bytes: image_len,
        warnings,
        resume_from_bytes: 0,
    });
    (job.emit)(event);
    if !job.control.wait_for_confirmation() {
        return Ok(Outcome::Cancelled(CancelPoint::BeforeWrite));
    }

    (job.emit)(new_event(&job.job_id, JobState::Partitioning, 0, 0));
    plan.clear_old_layout(device.as_mut()).map_err(|error| {
        device_failure(ErrorCode::UsbWriteFailed, "clearing the old layout", &error)
    })?;
    if job.control.is_cancelled() {
        return Ok(Outcome::Cancelled(CancelPoint::DuringSetup));
    }

    (job.emit)(new_event(&job.job_id, JobState::Formatting, 0, 0));
    plan.format_data(device.as_mut())
        .map_err(|error| match error {
            ExfatError::Device(error) => {
                device_failure(ErrorCode::UsbWriteFailed, "formatting", &error)
            }
            other => JobError::new(ErrorCode::FormatFailed, other.to_string()),
        })?;

    // The boot images and the image file share one progress display.
    let boot_bytes: u64 = plan
        .boot_areas(&images)
        .iter()
        .map(|(_, data)| data.len() as u64)
        .sum();
    let total = boot_bytes + image_len;
    if !write_boot(job, device.as_mut(), &plan, &images, total)? {
        return Ok(Outcome::Cancelled(CancelPoint::DuringSetup));
    }

    let mut volume = Volume::open(device.as_mut(), plan.data).map_err(filesystem_error)?;
    let allocation = volume
        .allocate(device.as_mut(), &job.image_name, image_len)
        .map_err(filesystem_error)?;
    let mut copy = Copy::new(job, boot_bytes, total);
    let Some(sha256) = copy.run(device.as_mut(), image.as_mut(), &mut volume, &allocation)? else {
        // The drive itself is complete; only the image is missing.
        return Ok(Outcome::Cancelled(CancelPoint::DuringCopy));
    };
    Ok(Outcome::Done {
        sha256,
        installed: Some(source.release.version),
    })
}

/// Writes Ventoy's boot images, reads them back, and only then writes the
/// first sector, which is what makes the drive a Ventoy drive. Returns
/// `false` if the job was cancelled.
fn write_boot(
    job: &MultibootJob,
    device: &mut dyn BlockDevice,
    plan: &Plan,
    images: &BootImages,
    total: u64,
) -> Result<bool, JobError> {
    let mut meter = Meter::new(total);
    let mut done = 0u64;
    for (start, data) in plan.boot_areas(images) {
        for (index, chunk) in data.chunks(CHUNK_BYTES).enumerate() {
            if job.control.is_cancelled() {
                return Ok(false);
            }
            let lba = start + (index * CHUNK_BYTES / SECTOR) as u64;
            with_retries(job.retry_delay, ErrorCode::UsbWriteFailed, lba, || {
                device.write_blocks(lba, chunk)
            })?;
            done += chunk.len() as u64;
            report(job, &mut meter, JobState::Writing, done, total);
        }
    }
    device
        .flush()
        .map_err(|error| device_failure(ErrorCode::UsbWriteFailed, "flush", &error))?;

    let mut buf = vec![0u8; CHUNK_BYTES];
    for (start, data) in plan.boot_areas(images) {
        for (index, chunk) in data.chunks(CHUNK_BYTES).enumerate() {
            let lba = start + (index * CHUNK_BYTES / SECTOR) as u64;
            let read = &mut buf[..chunk.len()];
            with_retries(job.retry_delay, ErrorCode::UsbReadFailed, lba, || {
                device.read_blocks(lba, read)
            })?;
            if read != chunk {
                return Err(JobError::new(
                    ErrorCode::VerifyFailed,
                    format!("Ventoy's boot data at block {lba} does not read back as written"),
                ));
            }
        }
    }

    let sector0 = plan.sector0(images);
    with_retries(job.retry_delay, ErrorCode::UsbWriteFailed, 0, || {
        device.write_blocks(0, &sector0)
    })?;
    device
        .flush()
        .map_err(|error| device_failure(ErrorCode::UsbWriteFailed, "flush", &error))?;
    let mut read = [0u8; SECTOR];
    with_retries(job.retry_delay, ErrorCode::UsbReadFailed, 0, || {
        device.read_blocks(0, &mut read)
    })?;
    if read != sector0 {
        return Err(JobError::new(
            ErrorCode::VerifyFailed,
            "the drive's first sector does not read back as written",
        ));
    }
    Ok(true)
}

/// Copies one image into an exFAT volume: write, read back, then record.
struct Copy<'a> {
    job: &'a MultibootJob,
    /// Bytes of the job done before this copy, and the job's total, so the
    /// progress display continues from the setup that came before.
    done_before: u64,
    total: u64,
}

impl<'a> Copy<'a> {
    fn new(job: &'a MultibootJob, done_before: u64, total: u64) -> Self {
        Copy {
            job,
            done_before,
            total,
        }
    }

    /// Returns the image's SHA-256, or `None` if the job was cancelled
    /// before the image was recorded.
    fn run(
        &mut self,
        device: &mut dyn BlockDevice,
        image: &mut dyn ImageSource,
        volume: &mut Volume,
        allocation: &Allocation,
    ) -> Result<Option<String>, JobError> {
        let image_len = self.total - self.done_before;
        let extents = volume.extents(allocation);

        image.seek(SeekFrom::Start(0)).map_err(image_error)?;
        let mut buf = vec![0u8; CHUNK_BYTES];
        let mut hasher = Sha256::new();
        let mut meter = Meter::new(self.total);
        let mut copied = 0u64;
        for extent in &extents {
            let mut lba = extent.lba;
            let extent_end = extent.lba + extent.sectors;
            while lba < extent_end && copied < image_len {
                if self.job.control.is_cancelled() {
                    return Ok(None);
                }
                let room = (extent_end - lba) as usize * SECTOR;
                let len = (image_len - copied).min(CHUNK_BYTES.min(room) as u64) as usize;
                image.read_exact(&mut buf[..len]).map_err(image_error)?;
                hasher.update(&buf[..len]);
                let padded = len.next_multiple_of(SECTOR);
                buf[len..padded].fill(0);
                with_retries(self.job.retry_delay, ErrorCode::UsbWriteFailed, lba, || {
                    device.write_blocks(lba, &buf[..padded])
                })?;
                lba += (padded / SECTOR) as u64;
                copied += len as u64;
                report(
                    self.job,
                    &mut meter,
                    JobState::Writing,
                    self.done_before + copied,
                    self.total,
                );
            }
        }
        device
            .flush()
            .map_err(|error| device_failure(ErrorCode::UsbWriteFailed, "flush", &error))?;
        let expected = hex(&hasher.finalize());

        (self.job.emit)(new_event(
            &self.job.job_id,
            JobState::VerifyingWrite,
            0,
            image_len,
        ));
        let mut hasher = Sha256::new();
        let mut meter = Meter::new(image_len);
        let mut verified = 0u64;
        for extent in &extents {
            let mut lba = extent.lba;
            let extent_end = extent.lba + extent.sectors;
            while lba < extent_end && verified < image_len {
                if self.job.control.is_cancelled() {
                    return Ok(None);
                }
                let room = (extent_end - lba) as usize * SECTOR;
                let len = (image_len - verified).min(CHUNK_BYTES.min(room) as u64) as usize;
                let padded = len.next_multiple_of(SECTOR);
                with_retries(self.job.retry_delay, ErrorCode::UsbReadFailed, lba, || {
                    device.read_blocks(lba, &mut buf[..padded])
                })?;
                hasher.update(&buf[..len]);
                lba += (padded / SECTOR) as u64;
                verified += len as u64;
                report(
                    self.job,
                    &mut meter,
                    JobState::VerifyingWrite,
                    verified,
                    image_len,
                );
            }
        }
        let actual = hex(&hasher.finalize());
        if actual != expected {
            return Err(JobError::new(
                ErrorCode::VerifyFailed,
                format!("image SHA-256 is {expected} but the drive reads back as {actual}"),
            ));
        }

        // Only a verified image is made visible.
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs());
        volume
            .commit(device, allocation, now)
            .map_err(filesystem_error)?;
        Ok(Some(actual))
    }
}

/// What is known about the images on a drive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LibraryState {
    /// The drive is not a Ventoy drive.
    NotVentoy,
    /// A Ventoy drive made elsewhere in GPT style. Its images cannot be
    /// listed, added to or deleted; the text says so.
    Unsupported(String),
    /// A Ventoy drive whose images could be listed.
    Ready(library::Library),
    /// A Ventoy drive whose data partition cannot be read; the text says
    /// why.
    Unreadable(String),
}

/// Looks for a Ventoy library on a drive. Reads only.
pub fn read_library(device: &mut dyn BlockDevice) -> Result<LibraryState, JobError> {
    match library::list(device) {
        Ok(found) => Ok(LibraryState::Ready(found)),
        Err(LibraryError::NotVentoy(_)) => Ok(LibraryState::NotVentoy),
        Err(LibraryError::GptVentoy) => Ok(LibraryState::Unsupported(GPT_UNSUPPORTED.to_string())),
        Err(LibraryError::Filesystem(ExfatError::Device(error)))
        | Err(LibraryError::Device(error)) => Err(device_error(&error)),
        Err(LibraryError::Filesystem(error)) => Ok(LibraryState::Unreadable(error.to_string())),
    }
}

/// Deletes one image from a Ventoy drive and returns what is left.
pub fn delete_image(
    device: &mut dyn BlockDevice,
    name: &str,
) -> Result<library::Library, JobError> {
    if let Eligibility::Blocked(reason) = guard::evaluate(device.facts()) {
        return Err(JobError::new(
            ErrorCode::UnsupportedDevice,
            reason.message(),
        ));
    }
    library::delete(device, name).map_err(library_error)?;
    library::list(device).map_err(library_error)
}

fn report(job: &MultibootJob, meter: &mut Meter, state: JobState, done: u64, total: u64) {
    if let Some((speed_bps, eta_s)) = meter.sample(done) {
        let mut event: JobEvent = new_event(&job.job_id, state, done, total);
        event.speed_bps = speed_bps;
        event.eta_s = eta_s;
        (job.emit)(event);
    }
}

fn random_identity() -> Result<Identity, JobError> {
    let mut bytes = [0u8; 24];
    getrandom::fill(&mut bytes).map_err(|error| {
        JobError::new(
            ErrorCode::FormatFailed,
            format!("no random numbers available: {error}"),
        )
    })?;
    let mut identity = Identity {
        disk_id: [0; 16],
        signature: [0; 4],
        volume_serial: u32::from_le_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]),
    };
    identity.disk_id.copy_from_slice(&bytes[..16]);
    identity.signature.copy_from_slice(&bytes[16..20]);
    Ok(identity)
}

fn device_error(error: &DeviceError) -> JobError {
    device_failure(ErrorCode::UsbReadFailed, "reading the drive", error)
}

fn filesystem_error(error: ExfatError) -> JobError {
    let code = match &error {
        ExfatError::Device(device) => return device_error(device),
        ExfatError::NoSpace { .. } => ErrorCode::NoSpace,
        ExfatError::NameInvalid(_) => ErrorCode::ImageNameInvalid,
        ExfatError::EmptyFile => ErrorCode::ImageInvalid,
        ExfatError::NameExists(_) => ErrorCode::ImageExists,
        ExfatError::BadGeometry(_) => ErrorCode::UnsupportedDevice,
        ExfatError::NotExfat(_) | ExfatError::Corrupt(_) | ExfatError::DirectoryFull => {
            ErrorCode::FilesystemError
        }
        ExfatError::NotFound(_) => ErrorCode::ImageNotFound,
    };
    JobError::new(code, error.to_string())
}

fn library_error(error: LibraryError) -> JobError {
    match error {
        LibraryError::Device(device) => device_error(&device),
        LibraryError::NotVentoy(_) => JobError::new(ErrorCode::NotVentoy, error.to_string()),
        LibraryError::GptVentoy => JobError::new(ErrorCode::VentoyGptUnsupported, GPT_UNSUPPORTED),
        LibraryError::Filesystem(filesystem) => filesystem_error(filesystem),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Cursor;
    use std::path::PathBuf;
    use std::sync::Mutex;

    use bootpilot_disk::gpt::{self, GptPartition};
    use bootpilot_disk::testing::system_fsck;
    use bootpilot_disk::{mbr, EmulatedBlockDevice};
    use bootpilot_usbio::DeviceFacts;
    use bootpilot_ventoy::archive::testing as ventoy_testing;

    use crate::test_support::{facts, image, Faults, FaultyDevice, MIB};

    const IDENTITY: Identity = Identity {
        disk_id: [0x5A; 16],
        signature: [9, 8, 7, 6],
        volume_serial: 0x0BAD_CAFE,
    };

    #[derive(Clone, Copy)]
    enum Answer {
        Correct,
        Cancel,
        CancelAtWriteProgress(u64),
    }

    /// One emulated drive and everything a multiboot job needs around it.
    struct Bench {
        dir: tempfile::TempDir,
        facts: DeviceFacts,
        events: Arc<Mutex<Vec<JobEvent>>>,
        images: BootImages,
        archive: Vec<u8>,
        release: Release,
    }

    impl Bench {
        fn new(megabytes: u64) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let facts = facts(megabytes * MIB as u64);
            EmulatedBlockDevice::create(&dir.path().join("stick.img"), facts.clone()).unwrap();
            let images = ventoy_testing::images();
            let (archive, sha256) = ventoy_testing::archive(&images);
            Bench {
                dir,
                facts,
                events: Arc::default(),
                images,
                archive,
                release: ventoy_testing::release(&sha256),
            }
        }

        fn stick_path(&self) -> PathBuf {
            self.dir.path().join("stick.img")
        }

        fn device(&self, faults: Faults) -> Box<dyn BlockDevice> {
            Box::new(FaultyDevice {
                inner: EmulatedBlockDevice::open(&self.stick_path(), self.facts.clone()).unwrap(),
                faults,
                writes: 0,
                written_lbas: Arc::default(),
            })
        }

        fn setup_source(&self) -> Option<VentoySource> {
            Some(VentoySource {
                archive: Box::new(Cursor::new(self.archive.clone())),
                release: self.release,
            })
        }

        fn run(
            &self,
            device: Box<dyn BlockDevice>,
            name: &str,
            data: &[u8],
            setup: Option<VentoySource>,
            answer: Answer,
        ) -> JobState {
            self.events.lock().unwrap().clear();
            let control = Arc::new(JobControl::default());
            let emit: EventSink = {
                let control = Arc::clone(&control);
                let events = Arc::clone(&self.events);
                Arc::new(move |event: JobEvent| {
                    if let Some(prompt) = &event.confirm {
                        match answer {
                            Answer::Cancel => control.cancel(),
                            _ => control
                                .confirm(&confirmation_code(prompt.capacity_bytes))
                                .unwrap(),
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
            let mut job = MultibootJob::new("j_test".into(), name.into(), setup, control, emit);
            job.retry_delay = Duration::ZERO;
            job.identity = Some(IDENTITY);
            run(job, device, Box::new(Cursor::new(data.to_vec())))
        }

        fn set_up_with(&self, name: &str, data: &[u8]) {
            let state = self.run(
                self.device(Faults::default()),
                name,
                data,
                self.setup_source(),
                Answer::Correct,
            );
            assert_eq!(state, JobState::Done, "{:?}", self.last_event());
        }

        fn add(&self, name: &str, data: &[u8], faults: Faults, answer: Answer) -> JobState {
            self.run(self.device(faults), name, data, None, answer)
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

        fn library(&self) -> Vec<(String, u64)> {
            let mut device = self.device(Faults::default());
            library::list(device.as_mut())
                .unwrap()
                .images
                .into_iter()
                .map(|file| (file.name, file.size))
                .collect()
        }

        fn stick(&self) -> Vec<u8> {
            fs::read(self.stick_path()).unwrap()
        }

        /// Has the system's exFAT checker examine the data partition.
        fn assert_data_partition_clean(&self) {
            let stick = self.stick();
            let table = mbr::read_table(&stick[..SECTOR]).unwrap();
            let data = table[0].unwrap();
            let start = data.start_lba as usize * SECTOR;
            let path = self.dir.path().join("data.img");
            fs::write(&path, &stick[start..start + data.sectors as usize * SECTOR]).unwrap();
            match system_fsck(&path) {
                Some(Ok(())) => {}
                Some(Err(report)) => panic!("the system's exFAT checker found problems:\n{report}"),
                None if std::env::var_os("BOOTPILOT_REQUIRE_FSCK").is_some() => {
                    panic!("no exFAT checker is installed, and BOOTPILOT_REQUIRE_FSCK is set")
                }
                None => eprintln!("notice: no exFAT checker installed"),
            }
        }
    }

    #[test]
    fn setting_up_lays_the_drive_out_like_ventoy_and_copies_the_image() {
        let bench = Bench::new(300);
        let iso = image(5 * MIB + 321);
        bench.set_up_with("ubuntu.iso", &iso);

        assert_eq!(
            bench.states(),
            [
                JobState::Queued,
                JobState::VerifyingDownload,
                JobState::AwaitingConfirm,
                JobState::Partitioning,
                JobState::Formatting,
                JobState::Writing,
                JobState::VerifyingWrite,
                JobState::Done
            ]
        );
        let sha256 = hex(&Sha256::digest(&iso));
        assert_eq!(
            bench.last_event().message.unwrap(),
            format!("Ventoy 9.9.9 installed, ubuntu.iso copied and verified. SHA-256: {sha256}")
        );

        let stick = bench.stick();
        let plan = Plan::new(bench.facts.block_count, IDENTITY).unwrap();
        assert_eq!(stick[..SECTOR], plan.sector0(&bench.images));
        assert_eq!(
            stick[SECTOR..][..bench.images.core.len()],
            bench.images.core[..]
        );
        let efi = plan.efi_start as usize * SECTOR;
        assert!(stick[efi..efi + bench.images.efi.len()] == bench.images.efi[..]);

        assert_eq!(
            bench.library(),
            [("ubuntu.iso".to_string(), iso.len() as u64)]
        );
        bench.assert_data_partition_clean();
    }

    #[test]
    fn the_confirm_prompt_says_what_will_replace_the_drives_contents() {
        let bench = Bench::new(300);
        bench.set_up_with("ubuntu.iso", &image(MIB));
        let events = bench.events.lock().unwrap();
        let prompt = events.iter().find_map(|e| e.confirm.clone()).unwrap();
        assert_eq!(prompt.image_name, "Ventoy 9.9.9 and ubuntu.iso");
        assert_eq!(prompt.capacity_exact, "314,572,800");
        assert_eq!(prompt.image_bytes, MIB as u64);
    }

    #[test]
    fn nothing_is_written_until_the_wipe_is_confirmed() {
        let bench = Bench::new(300);
        let state = bench.run(
            bench.device(Faults::default()),
            "ubuntu.iso",
            &image(MIB),
            bench.setup_source(),
            Answer::Cancel,
        );
        assert_eq!(state, JobState::Cancelled);
        assert_eq!(
            bench.last_event().message.unwrap(),
            "Cancelled. Nothing was written to the drive."
        );
        assert!(bench.stick().iter().all(|&byte| byte == 0));
    }

    #[test]
    fn a_wrong_archive_or_an_image_that_cannot_fit_stops_before_the_wipe() {
        let bench = Bench::new(300);

        let mut tampered = bench.archive.clone();
        tampered[100] ^= 1;
        let source = Some(VentoySource {
            archive: Box::new(Cursor::new(tampered)),
            release: bench.release,
        });
        let state = bench.run(
            bench.device(Faults::default()),
            "ubuntu.iso",
            &image(MIB),
            source,
            Answer::Correct,
        );
        assert_eq!(state, JobState::Failed);
        assert_eq!(
            bench.last_event().error.unwrap().code,
            ErrorCode::VentoyArchiveInvalid
        );

        // 300 MiB minus the 32 MiB EFI partition cannot hold 290 MiB.
        let state = bench.run(
            bench.device(Faults::default()),
            "huge.iso",
            &vec![7u8; 290 * MIB],
            bench.setup_source(),
            Answer::Correct,
        );
        assert_eq!(state, JobState::Failed);
        assert_eq!(
            bench.last_event().error.unwrap().code,
            ErrorCode::ImageTooLarge
        );

        let state = bench.run(
            bench.device(Faults::default()),
            "what?.iso",
            &image(MIB),
            bench.setup_source(),
            Answer::Correct,
        );
        assert_eq!(state, JobState::Failed);
        assert_eq!(
            bench.last_event().error.unwrap().code,
            ErrorCode::ImageNameInvalid
        );

        assert!(!bench.states().contains(&JobState::AwaitingConfirm));
        assert!(bench.stick().iter().all(|&byte| byte == 0));
    }

    #[test]
    fn an_image_is_added_to_a_ventoy_drive_without_a_wipe() {
        let bench = Bench::new(300);
        let first = image(3 * MIB);
        bench.set_up_with("first.iso", &first);

        let second = image(7 * MIB + 99);
        let state = bench.add("second.iso", &second, Faults::default(), Answer::Correct);
        assert_eq!(state, JobState::Done, "{:?}", bench.last_event());
        assert_eq!(
            bench.states(),
            [
                JobState::Queued,
                JobState::Writing,
                JobState::VerifyingWrite,
                JobState::Done
            ]
        );
        assert_eq!(
            bench.last_event().message.unwrap(),
            format!(
                "second.iso copied and verified. SHA-256: {}",
                hex(&Sha256::digest(&second))
            )
        );
        assert_eq!(
            bench.library(),
            [
                ("first.iso".to_string(), first.len() as u64),
                ("second.iso".to_string(), second.len() as u64)
            ]
        );
        bench.assert_data_partition_clean();
    }

    #[test]
    fn adding_is_refused_on_a_drive_that_is_not_ventoy_or_already_has_the_name() {
        let bench = Bench::new(300);
        let state = bench.add("first.iso", &image(MIB), Faults::default(), Answer::Correct);
        assert_eq!(state, JobState::Failed);
        assert_eq!(bench.last_event().error.unwrap().code, ErrorCode::NotVentoy);
        assert!(bench.stick().iter().all(|&byte| byte == 0));

        bench.set_up_with("first.iso", &image(MIB));
        bench.add("FIRST.ISO", &image(MIB), Faults::default(), Answer::Correct);
        assert_eq!(
            bench.last_event().error.unwrap().code,
            ErrorCode::ImageExists
        );

        bench.add(
            "big.iso",
            &vec![1u8; 280 * MIB],
            Faults::default(),
            Answer::Correct,
        );
        assert_eq!(bench.last_event().error.unwrap().code, ErrorCode::NoSpace);
    }

    #[test]
    fn an_unplug_during_a_copy_leaves_the_other_images_intact() {
        let bench = Bench::new(300);
        let kept = image(3 * MIB);
        bench.set_up_with("kept.iso", &kept);

        let faults = Faults {
            detach_at_write: Some(3),
            ..Faults::default()
        };
        let state = bench.add("lost.iso", &image(8 * MIB), faults, Answer::Correct);
        assert_eq!(state, JobState::Failed);
        let error = bench.last_event().error.unwrap();
        assert_eq!(error.code, ErrorCode::UsbDetached);
        assert!(!error.recoverable, "a copy is started again, not resumed");
        assert_eq!(error.hint, ADD_RESTART_HINT);

        assert_eq!(
            bench.library(),
            [("kept.iso".to_string(), kept.len() as u64)]
        );
        bench.assert_data_partition_clean();

        // Starting again works.
        let again = bench.add(
            "lost.iso",
            &image(8 * MIB),
            Faults::default(),
            Answer::Correct,
        );
        assert_eq!(again, JobState::Done);
        assert_eq!(bench.library().len(), 2);
        bench.assert_data_partition_clean();
    }

    #[test]
    fn a_copy_that_reads_back_wrong_is_not_added() {
        let bench = Bench::new(300);
        bench.set_up_with("kept.iso", &image(MIB));

        let faults = Faults {
            corrupt_write: Some(2),
            ..Faults::default()
        };
        let state = bench.add("bad.iso", &image(4 * MIB), faults, Answer::Correct);
        assert_eq!(state, JobState::Failed);
        assert_eq!(
            bench.last_event().error.unwrap().code,
            ErrorCode::VerifyFailed
        );
        assert_eq!(bench.library().len(), 1);
        bench.assert_data_partition_clean();
    }

    #[test]
    fn cancelling_a_copy_adds_nothing() {
        let bench = Bench::new(300);
        bench.set_up_with("kept.iso", &image(MIB));

        let state = bench.add(
            "half.iso",
            &image(8 * MIB),
            Faults::default(),
            Answer::CancelAtWriteProgress(MIB as u64),
        );
        assert_eq!(state, JobState::Cancelled);
        assert!(bench
            .last_event()
            .message
            .unwrap()
            .contains("was not added"));
        assert_eq!(bench.library().len(), 1);
        bench.assert_data_partition_clean();
    }

    #[test]
    fn the_library_of_a_drive_can_be_read_and_images_deleted() {
        let bench = Bench::new(300);
        let mut device = bench.device(Faults::default());
        assert_eq!(
            read_library(device.as_mut()).unwrap(),
            LibraryState::NotVentoy
        );

        bench.set_up_with("one.iso", &image(2 * MIB));
        bench.add("two.iso", &image(MIB), Faults::default(), Answer::Correct);
        let LibraryState::Ready(found) = read_library(device.as_mut()).unwrap() else {
            panic!("a Ventoy drive has a readable library");
        };
        assert_eq!(found.images.len(), 2);

        let left = delete_image(device.as_mut(), "one.iso").unwrap();
        assert_eq!(left.images.len(), 1);
        assert_eq!(left.images[0].name, "two.iso");
        assert_eq!(left.free_bytes, found.free_bytes + 2 * MIB as u64);
        assert_eq!(
            delete_image(device.as_mut(), "one.iso").unwrap_err().code,
            ErrorCode::ImageNotFound
        );
        bench.assert_data_partition_clean();
    }

    #[test]
    fn a_ventoy_drive_with_a_damaged_filesystem_is_reported_as_unreadable() {
        let bench = Bench::new(300);
        bench.set_up_with("one.iso", &image(MIB));
        let mut device = bench.device(Faults::default());
        // Wipe the exFAT boot sector: the partitions still say Ventoy.
        device.write_blocks(2048, &[0u8; SECTOR]).unwrap();
        assert!(matches!(
            read_library(device.as_mut()).unwrap(),
            LibraryState::Unreadable(_)
        ));
    }

    /// Lays the drive out the way Ventoy does in GPT style: the same two
    /// partitions, recorded in a GUID partition table.
    fn make_gpt_ventoy(bench: &Bench) {
        let plan = Plan::new(bench.facts.block_count, IDENTITY).unwrap();
        let mut device = bench.device(Faults::default());
        gpt::write_for_tests(
            device.as_mut(),
            &[
                GptPartition {
                    first_lba: plan.data.start_lba,
                    last_lba: plan.efi_start - 1,
                },
                GptPartition {
                    first_lba: plan.efi_start,
                    last_lba: plan.efi_start + 65_535,
                },
            ],
        )
        .unwrap();
        let mut efi = [0u8; SECTOR];
        efi[43..50].copy_from_slice(b"VTOYEFI");
        device.write_blocks(plan.efi_start, &efi).unwrap();
    }

    #[test]
    fn a_ventoy_drive_in_gpt_style_is_named_as_unsupported_and_left_alone() {
        let bench = Bench::new(300);
        make_gpt_ventoy(&bench);
        let before = bench.stick();

        let mut device = bench.device(Faults::default());
        assert_eq!(
            read_library(device.as_mut()).unwrap(),
            LibraryState::Unsupported(GPT_UNSUPPORTED.to_string())
        );
        assert_eq!(
            delete_image(device.as_mut(), "one.iso").unwrap_err().code,
            ErrorCode::VentoyGptUnsupported
        );

        // Adding has no wipe confirmation, so it must not touch the drive.
        let state = bench.add("one.iso", &image(MIB), Faults::default(), Answer::Correct);
        assert_eq!(state, JobState::Failed);
        let error = bench.last_event().error.unwrap();
        assert_eq!(error.code, ErrorCode::VentoyGptUnsupported);
        assert!(error.detail.contains("not supported yet"));
        assert!(error.hint.contains("erases every image"));
        assert!(!bench.states().contains(&JobState::AwaitingConfirm));
        assert_eq!(bench.stick(), before);
    }

    #[test]
    fn setting_up_over_a_ventoy_drive_warns_that_its_images_are_lost() {
        // GPT style: the warning is on the confirm screen, and declining
        // leaves the drive exactly as it was.
        let bench = Bench::new(300);
        make_gpt_ventoy(&bench);
        let before = bench.stick();
        let state = bench.run(
            bench.device(Faults::default()),
            "ubuntu.iso",
            &image(MIB),
            bench.setup_source(),
            Answer::Cancel,
        );
        assert_eq!(state, JobState::Cancelled);
        let prompt = |bench: &Bench| {
            let events = bench.events.lock().unwrap();
            events.iter().find_map(|e| e.confirm.clone()).unwrap()
        };
        assert_eq!(prompt(&bench).warnings, [ERASES_VENTOY_GPT]);
        assert_eq!(bench.stick(), before);

        // Confirmed, it becomes a drive this code manages.
        bench.set_up_with("ubuntu.iso", &image(MIB));
        assert_eq!(bench.library(), [("ubuntu.iso".to_string(), MIB as u64)]);

        // MBR style, as made here: the same warning in its own words.
        bench.set_up_with("fedora.iso", &image(MIB));
        assert_eq!(prompt(&bench).warnings, [ERASES_VENTOY]);
        assert_eq!(bench.library(), [("fedora.iso".to_string(), MIB as u64)]);
    }

    #[test]
    fn a_gpt_drive_that_is_not_ventoy_is_an_ordinary_drive() {
        let bench = Bench::new(300);
        let mut device = bench.device(Faults::default());
        gpt::write_for_tests(
            device.as_mut(),
            &[GptPartition {
                first_lba: 2048,
                last_lba: 600_000,
            }],
        )
        .unwrap();
        assert_eq!(
            read_library(device.as_mut()).unwrap(),
            LibraryState::NotVentoy
        );
    }

    #[test]
    fn drives_the_safety_rules_refuse_are_refused_here_too() {
        let bench = Bench::new(300);
        let mut fixed = bench.facts.clone();
        fixed.removable = false;
        let device = EmulatedBlockDevice::open(&bench.stick_path(), fixed).unwrap();
        let state = bench.run(
            Box::new(device),
            "ubuntu.iso",
            &image(MIB),
            bench.setup_source(),
            Answer::Correct,
        );
        assert_eq!(state, JobState::Failed);
        assert_eq!(
            bench.last_event().error.unwrap().code,
            ErrorCode::UnsupportedDevice
        );
        assert!(bench.stick().iter().all(|&byte| byte == 0));
    }
}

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
//! Images go into the drive's images folder and nowhere else; Ventoy's
//! settings on the drive limit its boot menu to that folder. Everything
//! outside it and outside Ventoy's settings folder is the user's and is
//! not touched.
//!
//! Neither job can be resumed. Both are safe to start again: setting up
//! starts from scratch, and an interrupted copy leaves every file on the
//! drive as it was.

use std::io::SeekFrom;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bootpilot_disk::exfat::{self, Allocation, ExfatError, Volume};
use bootpilot_usbio::guard::{self, Eligibility};
use bootpilot_usbio::{BlockDevice, DeviceError};
use bootpilot_ventoy::archive::{self, BootImages, Release};
use bootpilot_ventoy::install::{Identity, LayoutError, Plan};
use bootpilot_ventoy::library::{self, LibraryError, Progress};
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
    "Reconnect the drive and start again. The files already on the drive are untouched.";

/// What the user is told about a Ventoy drive with a GUID partition table.
const GPT_UNSUPPORTED: &str = "This drive was set up by Ventoy elsewhere in GPT style. That is \
     not supported yet: its images cannot be listed, added to or deleted here.";
const ERASES_VENTOY_GPT: &str = "This is a Ventoy drive made elsewhere in GPT style. Setting it \
     up again erases every image on it.";
const ERASES_VENTOY: &str = "This is already a multiboot drive. Setting it up again erases \
     every image and every other file on it.";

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
                    "Cancelled. The image was not added; every file on the drive is as it was."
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
        // Adding to an existing Ventoy drive. Whether its settings can be
        // changed is found out before the copy, the change itself is made
        // after it: until the image is there, the boot menu stays as it is.
        let mut volume = library::open(device.as_mut()).map_err(library_error)?;
        // An image that cannot be added is refused before the folders it
        // would go into are made: a refusal leaves the drive exactly as
        // it was.
        (job.emit)(new_event(&job.job_id, JobState::CheckingDrive, 0, 0));
        let mut pace = Pace::new();
        library::check_add(
            device.as_mut(),
            &volume,
            &job.image_name,
            image_len,
            &mut |progress| {
                if pace.due() {
                    let mut event = new_event(&job.job_id, JobState::CheckingDrive, 0, 0);
                    event.message = Some(checking_message(progress));
                    (job.emit)(event);
                }
            },
        )
        .map_err(library_error)?;
        let pending =
            library::prepare(device.as_mut(), &mut volume, unix_now()).map_err(library_error)?;
        let allocation = volume
            .allocate(
                device.as_mut(),
                Some(library::IMAGES_FOLDER),
                &job.image_name,
                image_len,
            )
            .map_err(filesystem_error)?;
        library::check_room(&volume, &pending, image_len).map_err(filesystem_error)?;
        let mut copy = Copy::new(job, 0, image_len);
        let Some(sha256) = copy.run(device.as_mut(), image.as_mut(), &mut volume, &allocation)?
        else {
            return Ok(Outcome::Cancelled(CancelPoint::DuringCopy));
        };
        library::finish(device.as_mut(), &mut volume, &pending, unix_now())
            .map_err(library_error)?;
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
    let room = plan.image_room().map_err(filesystem_error)?;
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

    // The images folder, and the setting that limits the boot menu to it.
    let mut volume = Volume::open(device.as_mut(), plan.data).map_err(filesystem_error)?;
    let pending =
        library::prepare(device.as_mut(), &mut volume, unix_now()).map_err(library_error)?;
    library::finish(device.as_mut(), &mut volume, &pending, unix_now()).map_err(library_error)?;
    let allocation = volume
        .allocate(
            device.as_mut(),
            Some(library::IMAGES_FOLDER),
            &job.image_name,
            image_len,
        )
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
        volume
            .commit(device, allocation, unix_now())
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

/// Lets something through a few times a second: progress that arrives
/// thousands of times a second is shown no more often than can be read.
pub struct Pace {
    last: Option<Instant>,
}

impl Pace {
    const INTERVAL: Duration = Duration::from_millis(200);

    pub fn new() -> Self {
        Pace { last: None }
    }

    /// Whether enough time has passed since the last time this said yes.
    pub fn due(&mut self) -> bool {
        let now = Instant::now();
        if self
            .last
            .is_some_and(|last| now.duration_since(last) < Self::INTERVAL)
        {
            return false;
        }
        self.last = Some(now);
        true
    }
}

impl Default for Pace {
    fn default() -> Self {
        Self::new()
    }
}

/// What the user is told while a drive's folders are read.
pub fn checking_message(progress: Progress) -> String {
    let folders = guard::format_exact_bytes(progress.folders);
    if progress.folders == 1 {
        "1 folder read".to_string()
    } else {
        format!("{folders} folders read")
    }
}

/// Looks for a Ventoy library on a drive. Reads only; `watch` is told how
/// far the reading of its folders has come.
pub fn read_library(
    device: &mut dyn BlockDevice,
    watch: &mut dyn FnMut(Progress),
) -> Result<LibraryState, JobError> {
    library_state(library::list(device, watch))
}

/// Looks for a Ventoy library on a drive without reading all of its
/// folders, for deciding what a plan would do to the drive. Damage and
/// lost space are not looked for: the job that carries the plan out
/// examines the drive before it writes.
pub fn glance_library(device: &mut dyn BlockDevice) -> Result<LibraryState, JobError> {
    library_state(library::glance(device))
}

fn library_state(found: Result<library::Library, LibraryError>) -> Result<LibraryState, JobError> {
    match found {
        Ok(found) => Ok(LibraryState::Ready(found)),
        Err(LibraryError::NotVentoy(_)) => Ok(LibraryState::NotVentoy),
        Err(LibraryError::GptVentoy) => Ok(LibraryState::Unsupported(GPT_UNSUPPORTED.to_string())),
        Err(LibraryError::Filesystem(ExfatError::Device(error)))
        | Err(LibraryError::Device(error)) => Err(device_error(&error)),
        Err(LibraryError::Filesystem(error)) => Ok(LibraryState::Unreadable(error.to_string())),
        Err(LibraryError::Config(problem)) => Ok(LibraryState::Unreadable(problem)),
    }
}

/// Deletes one image from the images folder of a Ventoy drive and
/// returns what is left.
pub fn delete_image(
    device: &mut dyn BlockDevice,
    name: &str,
    watch: &mut dyn FnMut(Progress),
) -> Result<library::Library, JobError> {
    refuse_blocked(device)?;
    library::delete(device, name, watch).map_err(library_error)
}

/// Moves the images in the top folder of a Ventoy drive into its images
/// folder, limits the boot menu to that folder, and returns the result.
/// The images are renamed, not copied.
pub fn move_images(
    device: &mut dyn BlockDevice,
    watch: &mut dyn FnMut(Progress),
) -> Result<library::Library, JobError> {
    refuse_blocked(device)?;
    library::move_loose(device, unix_now(), watch).map_err(library_error)
}

/// What the user is told about a drive whose file system keeps it from
/// being written to, and what to do about it.
pub fn damage_notice(found: &library::Library) -> Option<String> {
    let error = filesystem_error(found.damage.clone()?);
    Some(format!("{}. {}", sentence(&error.detail), error.hint))
}

/// What the user is told about space on the drive that belongs to no
/// file, if there is any.
pub fn lost_notice(found: &library::Library) -> Option<String> {
    if found.lost_bytes == 0 {
        return None;
    }
    Some(format!(
        "{} of this drive is marked as used but belongs to no file, as happens when a copy \
         is cut short. The files on the drive are not affected. Repairing the drive on a \
         computer (Windows: chkdsk /f, macOS: First Aid in Disk Utility, Linux: fsck.exfat) \
         gives the space back.",
        guard::format_capacity(found.lost_bytes)
    ))
}

/// The text with its first letter in upper case.
fn sentence(text: &str) -> String {
    let mut letters = text.chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => String::new(),
    }
}

/// What the user is told about images outside the images folder, if
/// there are any.
pub fn loose_notice(found: &library::Library) -> Option<String> {
    let count = found.loose.len();
    if count == 0 {
        return None;
    }
    let (images, are, them) = if count == 1 {
        ("image", "is", "it")
    } else {
        ("images", "are", "them")
    };
    let folder = library::IMAGES_FOLDER;
    Some(if found.menu_limited {
        format!(
            "{count} {images} {are} outside the {folder} folder and {are} not listed in the \
             boot menu, which shows only that folder. Moving {them} into the folder renames \
             {them}; nothing is copied or deleted."
        )
    } else {
        format!(
            "{count} {images} {are} outside the {folder} folder. The boot menu lists {them} \
             for now; once the folder is in use it shows only the folder. Moving {them} into \
             the folder renames {them}; nothing is copied or deleted."
        )
    })
}

fn refuse_blocked(device: &mut dyn BlockDevice) -> Result<(), JobError> {
    match guard::evaluate(device.facts()) {
        Eligibility::Blocked(reason) => Err(JobError::new(
            ErrorCode::UnsupportedDevice,
            reason.message(),
        )),
        Eligibility::Allowed { .. } => Ok(()),
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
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
        ExfatError::Damaged(_) => ErrorCode::VolumeDamaged,
        ExfatError::TooManyFolders { .. } => ErrorCode::TooManyFolders,
        ExfatError::NotExfat(_)
        | ExfatError::Unchecked(_)
        | ExfatError::Corrupt(_)
        | ExfatError::DirectoryFull
        | ExfatError::NotAFolder(_)
        | ExfatError::NotAFile(_)
        | ExfatError::TooLarge { .. } => ErrorCode::FilesystemError,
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
        LibraryError::Config(problem) => JobError::new(ErrorCode::VentoyConfigInvalid, problem),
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
            self.found()
                .images
                .into_iter()
                .map(|file| (file.name, file.size))
                .collect()
        }

        fn stick(&self) -> Vec<u8> {
            fs::read(self.stick_path()).unwrap()
        }

        fn found(&self) -> library::Library {
            library::list(self.device(Faults::default()).as_mut(), &mut |_| {}).unwrap()
        }

        /// Runs `work` on the drive's exFAT volume.
        fn with_volume<T>(&self, work: impl FnOnce(&mut Volume, &mut dyn BlockDevice) -> T) -> T {
            let mut device = self.device(Faults::default());
            let mut volume = library::open(device.as_mut()).unwrap();
            work(&mut volume, device.as_mut())
        }

        /// Puts a file into the top folder (`None`) or a folder in it.
        fn put(&self, folder: Option<&str>, name: &str, data: &[u8]) {
            self.with_volume(|volume, device| {
                volume.write_file(device, folder, name, data, 0).unwrap()
            });
        }

        fn read(&self, folder: Option<&str>, name: &str) -> Vec<u8> {
            self.with_volume(|volume, device| {
                volume.read_file(device, folder, name, 64 << 20).unwrap()
            })
        }

        /// Lays the drive out as Ventoy's own installer, or BootPilot
        /// before it had an images folder, left it: an empty volume with
        /// no folders and no settings.
        fn make_plain_ventoy(&self) {
            let plan = Plan::new(self.facts.block_count, IDENTITY).unwrap();
            let mut device = self.device(Faults::default());
            plan.format_data(device.as_mut()).unwrap();
            for (start, data) in plan.boot_areas(&self.images) {
                device.write_blocks(start, data).unwrap();
            }
            device.write_blocks(0, &plan.sector0(&self.images)).unwrap();
        }

        /// Every file and folder outside the images folder, with the
        /// contents of the files: what belongs to the user.
        fn users_files(&self) -> Vec<(String, Vec<u8>)> {
            self.with_volume(|volume, device| {
                let mut seen = Vec::new();
                for entry in volume.list(device, None).unwrap() {
                    if entry.name == library::IMAGES_FOLDER {
                        continue;
                    }
                    if !entry.is_directory {
                        let data = volume.read_file(device, None, &entry.name, 64 << 20);
                        seen.push((entry.name, data.unwrap()));
                        continue;
                    }
                    seen.push((format!("{}/", entry.name), Vec::new()));
                    for inner in volume.list(device, Some(&entry.name)).unwrap() {
                        let data =
                            volume.read_file(device, Some(&entry.name), &inner.name, 64 << 20);
                        seen.push((format!("{}/{}", entry.name, inner.name), data.unwrap()));
                    }
                }
                seen
            })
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
                JobState::CheckingDrive,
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
            read_library(device.as_mut(), &mut |_| {}).unwrap(),
            LibraryState::NotVentoy
        );

        bench.set_up_with("one.iso", &image(2 * MIB));
        bench.add("two.iso", &image(MIB), Faults::default(), Answer::Correct);
        let LibraryState::Ready(found) = read_library(device.as_mut(), &mut |_| {}).unwrap() else {
            panic!("a Ventoy drive has a readable library");
        };
        assert_eq!(found.images.len(), 2);

        let left = delete_image(device.as_mut(), "one.iso", &mut |_| {}).unwrap();
        assert_eq!(left.images.len(), 1);
        assert_eq!(left.images[0].name, "two.iso");
        assert_eq!(left.free_bytes, found.free_bytes + 2 * MIB as u64);
        assert_eq!(
            delete_image(device.as_mut(), "one.iso", &mut |_| {})
                .unwrap_err()
                .code,
            ErrorCode::ImageNotFound
        );
        bench.assert_data_partition_clean();
    }

    #[test]
    fn images_recorded_with_absurd_sizes_do_not_break_the_space_figures() {
        let bench = Bench::new(300);
        bench.set_up_with("one.iso", &image(MIB));
        bench.add("two.iso", &image(MIB), Faults::default(), Answer::Correct);

        // Each image's entries say it is nearly as long as a number can
        // say, with the checksum of its entries made right again.
        let mut stick = bench.stick();
        for name in ["one.iso", "two.iso"] {
            let units: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
            let name_entry = stick
                .windows(units.len())
                .position(|window| window == units)
                .unwrap()
                - 2;
            let set = name_entry - 64;
            stick[set + 32 + 24..set + 32 + 32].copy_from_slice(&(u64::MAX - 5).to_le_bytes());
            let mut sum = 0u16;
            for (index, &byte) in stick[set..set + 96].iter().enumerate() {
                if index != 2 && index != 3 {
                    sum = sum.rotate_right(1).wrapping_add(u16::from(byte));
                }
            }
            stick[set + 2..set + 4].copy_from_slice(&sum.to_le_bytes());
        }
        fs::write(bench.stick_path(), &stick).unwrap();

        let found = bench.found();
        assert_eq!(found.images.len(), 2);
        assert_eq!(found.images_bytes, found.total_bytes);
        assert_eq!(found.other_bytes, 0);
        let mut device = bench.device(Faults::default());
        assert_eq!(
            delete_image(device.as_mut(), "one.iso", &mut |_| {})
                .unwrap_err()
                .code,
            ErrorCode::VolumeDamaged
        );
    }

    #[test]
    fn reading_the_folders_of_a_drive_is_reported_while_it_goes_on() {
        let bench = Bench::new(300);
        bench.set_up_with("first.iso", &image(MIB));
        bench.with_volume(|volume, device| volume.create_folder(device, "Mine", 0).unwrap());

        // When the drive is looked at: the top folder, the images folder,
        // Ventoy's and the user's.
        let mut seen = Vec::new();
        read_library(bench.device(Faults::default()).as_mut(), &mut |progress| {
            seen.push(progress.folders)
        })
        .unwrap();
        assert_eq!(seen, [1, 2, 3, 4]);
        assert_eq!(
            checking_message(Progress {
                folders: 1,
                bytes: 0
            }),
            "1 folder read"
        );
        assert_eq!(
            checking_message(Progress {
                folders: 12_345,
                bytes: 0
            }),
            "12,345 folders read"
        );

        // And when an image is added, as a state of the job.
        let state = bench.add(
            "second.iso",
            &image(MIB),
            Faults::default(),
            Answer::Correct,
        );
        assert_eq!(state, JobState::Done);
        let events = bench.events.lock().unwrap();
        let checking: Vec<&JobEvent> = events
            .iter()
            .filter(|event| event.state == JobState::CheckingDrive)
            .collect();
        assert!(checking.len() >= 2, "{checking:?}");
        assert_eq!(checking[1].message.as_deref(), Some("1 folder read"));
    }

    #[test]
    fn lost_space_is_shown_apart_from_the_users_files_and_stops_nothing() {
        let bench = Bench::new(300);
        bench.set_up_with("one.iso", &image(MIB));
        bench.put(None, "mine.txt", b"a file of the user's");
        let before = bench.found();
        assert_eq!(before.lost_bytes, 0);
        assert_eq!(lost_notice(&before), None);

        // Two of the volume's last clusters are marked as in use, as a
        // copy leaves them that was cut short at the wrong moment.
        let mut stick = bench.stick();
        let volume = 2048 * 512;
        let field = |stick: &[u8], offset: usize| {
            u32::from_le_bytes(stick[volume + offset..][..4].try_into().unwrap()) as usize
        };
        let cluster_bytes = 512usize << stick[volume + 109];
        let cluster = |stick: &[u8], cluster: usize| {
            volume + field(stick, 88) * 512 + (cluster - 2) * cluster_bytes
        };
        let root = cluster(&stick, field(&stick, 96));
        let entry = (root..)
            .step_by(32)
            .find(|&entry| stick[entry] == 0x81)
            .unwrap();
        let bitmap = cluster(&stick, field(&stick, entry - volume + 20));
        for index in field(&stick, 92) - 2..field(&stick, 92) {
            stick[bitmap + index / 8] |= 1 << (index % 8);
        }
        fs::write(bench.stick_path(), &stick).unwrap();

        let found = bench.found();
        assert_eq!(found.damage, None);
        assert_eq!(found.lost_bytes, 2 * cluster_bytes as u64);
        assert_eq!(found.other_bytes, before.other_bytes);
        assert_eq!(found.free_bytes, before.free_bytes - found.lost_bytes);
        let notice = lost_notice(&found).unwrap();
        assert!(notice.contains("belongs to no file"), "{notice}");
        assert!(notice.contains("chkdsk /f"), "{notice}");

        let state = bench.add("two.iso", &image(MIB), Faults::default(), Answer::Correct);
        assert_eq!(state, JobState::Done, "{:?}", bench.last_event());
        let mut device = bench.device(Faults::default());
        let left = delete_image(device.as_mut(), "one.iso", &mut |_| {}).unwrap();
        assert_eq!(left.lost_bytes, found.lost_bytes);
    }

    #[test]
    fn a_drive_with_too_many_folders_to_check_is_refused_in_plain_words() {
        let bench = Bench::new(300);
        bench.set_up_with("one.iso", &image(MIB));
        let found = library::Library {
            damage: Some(ExfatError::TooManyFolders { limit: 1 << 30 }),
            ..bench.found()
        };
        let notice = damage_notice(&found).unwrap();
        assert!(
            notice.starts_with("The drive has too many folders to check"),
            "{notice}"
        );
        assert!(notice.contains("Nothing was written"), "{notice}");
        let error = filesystem_error(ExfatError::TooManyFolders { limit: 1 << 30 });
        assert_eq!(error.code, ErrorCode::TooManyFolders);
        assert_eq!(error.code.as_str(), "TOO_MANY_FOLDERS");
        assert_eq!(damage_notice(&bench.found()), None);
    }

    #[test]
    fn a_drive_whose_file_system_contradicts_itself_is_shown_and_never_written_to() {
        let bench = Bench::new(300);
        bench.set_up_with("one.iso", &image(MIB));
        bench.put(None, "mine.txt", b"a file of the user's");
        bench.put(None, "old.iso", &image(MIB));

        // The user's file is made to point at the clusters of the image:
        // two files in the same place. Its entry is found by its name,
        // and the checksum of its entries made right again.
        let mut stick = bench.stick();
        let find = |stick: &[u8], name: &str| {
            let units: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
            stick
                .windows(units.len())
                .position(|window| window == units)
                .unwrap()
                - 2
                - 64
        };
        let (mine, image_set) = (find(&stick, "mine.txt"), find(&stick, "one.iso"));
        let first: [u8; 4] = stick[image_set + 32 + 20..][..4].try_into().unwrap();
        stick[mine + 32 + 20..mine + 32 + 24].copy_from_slice(&first);
        let mut sum = 0u16;
        for (index, &byte) in stick[mine..mine + 96].iter().enumerate() {
            if index != 2 && index != 3 {
                sum = sum.rotate_right(1).wrapping_add(u16::from(byte));
            }
        }
        stick[mine + 2..mine + 4].copy_from_slice(&sum.to_le_bytes());
        fs::write(bench.stick_path(), &stick).unwrap();

        // The drive can be looked at, and says what is wrong with it.
        let found = bench.found();
        assert_eq!(found.images.len(), 1);
        assert!(found
            .damage
            .as_ref()
            .unwrap()
            .to_string()
            .contains("also belongs to something else"));
        // A glance, which decides what a plan would do, does not look
        // for damage. The job that follows does, as seen below.
        let LibraryState::Ready(glanced) =
            glance_library(bench.device(Faults::default()).as_mut()).unwrap()
        else {
            panic!("the drive was not recognised")
        };
        assert_eq!(glanced.damage, None);
        assert_eq!(glanced.images, found.images);

        // Nothing that writes is carried out, whichever part of the drive
        // it concerns.
        let state = bench.add("new.iso", &image(MIB), Faults::default(), Answer::Correct);
        assert_eq!(state, JobState::Failed);
        let error = bench.last_event().error.unwrap();
        assert_eq!(error.code, ErrorCode::VolumeDamaged);
        assert!(error.hint.contains("Repair the drive on a computer"));
        let mut device = bench.device(Faults::default());
        assert_eq!(
            delete_image(device.as_mut(), "one.iso", &mut |_| {})
                .unwrap_err()
                .code,
            ErrorCode::VolumeDamaged
        );
        assert_eq!(
            move_images(device.as_mut(), &mut |_| {}).unwrap_err().code,
            ErrorCode::VolumeDamaged
        );
        assert!(bench.stick() == stick, "the damaged drive was written to");

        // Setting it up again is still possible: that erases it.
        bench.set_up_with("fresh.iso", &image(MIB));
        assert_eq!(bench.found().damage, None);
    }

    #[test]
    fn a_ventoy_drive_with_a_damaged_filesystem_is_reported_as_unreadable() {
        let bench = Bench::new(300);
        bench.set_up_with("one.iso", &image(MIB));
        let mut device = bench.device(Faults::default());
        // Wipe the exFAT boot sector: the partitions still say Ventoy.
        device.write_blocks(2048, &[0u8; SECTOR]).unwrap();
        assert!(matches!(
            read_library(device.as_mut(), &mut |_| {}).unwrap(),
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
            read_library(device.as_mut(), &mut |_| {}).unwrap(),
            LibraryState::Unsupported(GPT_UNSUPPORTED.to_string())
        );
        assert_eq!(
            delete_image(device.as_mut(), "one.iso", &mut |_| {})
                .unwrap_err()
                .code,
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
            read_library(device.as_mut(), &mut |_| {}).unwrap(),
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

    const SEARCH_ONLY_THE_FOLDER: &str = "{\n  \"control\": [\n    {\n      \
         \"VTOY_DEFAULT_SEARCH_ROOT\": \"/BootPilot\"\n    }\n  ]\n}\n";

    #[test]
    fn a_new_drive_keeps_its_images_in_a_folder_and_shows_only_that_in_the_menu() {
        let bench = Bench::new(300);
        let iso = image(5 * MIB + 321);
        bench.set_up_with("ubuntu.iso", &iso);

        let top = bench.with_volume(|volume, device| volume.list(device, None).unwrap());
        assert_eq!(
            top.iter()
                .map(|entry| (entry.name.as_str(), entry.is_directory))
                .collect::<Vec<_>>(),
            [("BootPilot", true), ("ventoy", true)]
        );
        assert_eq!(bench.read(Some("BootPilot"), "ubuntu.iso"), iso);
        assert_eq!(
            bench.read(Some("ventoy"), "ventoy.json"),
            SEARCH_ONLY_THE_FOLDER.as_bytes()
        );

        let found = bench.found();
        assert!(found.menu_limited);
        assert_eq!(found.loose, []);
        assert_eq!(found.config_problem, None);
        assert_eq!(found.images_bytes, (5 * MIB + 32 * 1024) as u64);
        assert_eq!(found.other_bytes, 0);
        assert_eq!(found.room_bytes, found.free_bytes);
    }

    #[test]
    fn a_new_drive_takes_an_image_of_exactly_the_promised_size_and_not_a_byte_more() {
        let bench = Bench::new(300);
        let room = Plan::new(bench.facts.block_count, IDENTITY)
            .unwrap()
            .image_room()
            .unwrap() as usize;

        let state = bench.run(
            bench.device(Faults::default()),
            "over.iso",
            &vec![3u8; room + 1],
            bench.setup_source(),
            Answer::Correct,
        );
        assert_eq!(state, JobState::Failed);
        assert_eq!(
            bench.last_event().error.unwrap().code,
            ErrorCode::ImageTooLarge
        );
        assert!(bench.stick().iter().all(|&byte| byte == 0));

        bench.set_up_with("exact.iso", &vec![3u8; room]);
        let found = bench.found();
        assert_eq!(found.free_bytes, 0);
        assert_eq!(found.images_bytes, room as u64);
        bench.assert_data_partition_clean();
    }

    #[test]
    fn a_drive_from_before_the_folder_shows_its_images_and_moves_them_only_when_asked() {
        let bench = Bench::new(300);
        bench.make_plain_ventoy();
        let (old, older) = (image(2 * MIB + 5), image(MIB));
        bench.put(None, "old.iso", &old);
        bench.put(None, "Older.IMG", &older);
        bench.put(None, "letter.txt", b"dear reader");
        bench.put(None, ".hidden.iso", b"not an image anyone sees");

        // Looking at the drive changes nothing and reports what is where.
        let before = bench.stick();
        let found = bench.found();
        assert_eq!(found.images, []);
        assert_eq!(
            found
                .loose
                .iter()
                .map(|file| &file.name)
                .collect::<Vec<_>>(),
            ["old.iso", "Older.IMG"]
        );
        assert!(!found.menu_limited);
        // Room for the two folders, the settings and a spare cluster.
        assert_eq!(found.room_bytes, found.free_bytes - 5 * 32 * 1024);
        assert_eq!(bench.stick(), before);

        // Adding an image makes the folder and the settings, and leaves
        // the old images where they are.
        let new = image(3 * MIB);
        let state = bench.add("new.iso", &new, Faults::default(), Answer::Correct);
        assert_eq!(state, JobState::Done, "{:?}", bench.last_event());
        let found = bench.found();
        assert_eq!(bench.library(), [("new.iso".to_string(), new.len() as u64)]);
        assert_eq!(found.loose.len(), 2);
        assert!(found.menu_limited);
        assert_eq!(bench.read(None, "old.iso"), old);
        bench.assert_data_partition_clean();

        // Moving is a rename: no space is used or freed, the contents
        // are the same.
        let mut device = bench.device(Faults::default());
        let moved = move_images(device.as_mut(), &mut |_| {}).unwrap();
        assert_eq!(moved.loose, []);
        assert_eq!(
            moved
                .images
                .iter()
                .map(|file| &file.name)
                .collect::<Vec<_>>(),
            ["new.iso", "old.iso", "Older.IMG"]
        );
        assert_eq!(moved.free_bytes, found.free_bytes);
        assert_eq!(bench.read(Some("BootPilot"), "old.iso"), old);
        assert_eq!(bench.read(Some("BootPilot"), "Older.IMG"), older);
        assert_eq!(bench.read(None, "letter.txt"), b"dear reader");
        assert_eq!(bench.read(None, ".hidden.iso"), b"not an image anyone sees");
        bench.assert_data_partition_clean();
    }

    #[test]
    fn moving_images_alone_sets_the_drive_up_for_the_folder() {
        let bench = Bench::new(300);
        bench.make_plain_ventoy();
        bench.put(None, "old.iso", &image(MIB));
        let mut device = bench.device(Faults::default());
        let moved = move_images(device.as_mut(), &mut |_| {}).unwrap();
        assert_eq!(moved.loose, []);
        assert_eq!(moved.images.len(), 1);
        assert!(moved.menu_limited);
        assert_eq!(
            bench.read(Some("ventoy"), "ventoy.json"),
            SEARCH_ONLY_THE_FOLDER.as_bytes()
        );
        bench.assert_data_partition_clean();
    }

    #[test]
    fn nothing_is_moved_when_a_name_is_taken_in_the_folder() {
        let bench = Bench::new(300);
        bench.set_up_with("same.iso", &image(MIB));
        bench.put(None, "free.iso", &[1; 3000]);
        bench.put(None, "SAME.iso", &[2; 3000]);
        let before = bench.stick();

        let mut device = bench.device(Faults::default());
        let error = move_images(device.as_mut(), &mut |_| {}).unwrap_err();
        assert_eq!(error.code, ErrorCode::ImageExists);
        assert!(error.detail.contains("SAME.iso"));
        assert_eq!(bench.stick(), before);
    }

    #[test]
    fn the_users_files_are_the_same_after_every_kind_of_job() {
        let bench = Bench::new(300);
        bench.set_up_with("first.iso", &image(2 * MIB));
        bench.put(None, "holiday.jpg", &image(700_000));
        bench.put(None, "backup.iso", &image(900_000));
        bench.with_volume(|volume, device| {
            volume.create_folder(device, "Documents", 0).unwrap();
            volume.create_folder(device, "Empty", 0).unwrap();
        });
        bench.put(Some("Documents"), "thesis.odt", &image(1_200_000));
        bench.put(Some("Documents"), "first.iso", &image(40_000));
        bench.put(Some("ventoy"), "theme.txt", b"title-text: \"mine\"");
        let mine = bench.users_files();
        assert_eq!(mine.len(), 9);

        let added = bench.add(
            "second.iso",
            &image(6 * MIB),
            Faults::default(),
            Answer::Correct,
        );
        assert_eq!(added, JobState::Done);
        assert_eq!(bench.users_files(), mine);
        bench.assert_data_partition_clean();

        let mut device = bench.device(Faults::default());
        delete_image(device.as_mut(), "first.iso", &mut |_| {}).unwrap();
        assert_eq!(bench.users_files(), mine);

        // What lies outside the folder cannot be deleted through it,
        // whatever it is called.
        for name in [
            "backup.iso",
            "holiday.jpg",
            "Documents",
            "../backup.iso",
            "ventoy",
        ] {
            let error = delete_image(device.as_mut(), name, &mut |_| {}).unwrap_err();
            assert_eq!(error.code, ErrorCode::ImageNotFound, "{name}");
        }
        assert_eq!(bench.users_files(), mine);

        let cancelled = bench.add(
            "half.iso",
            &image(8 * MIB),
            Faults::default(),
            Answer::CancelAtWriteProgress(MIB as u64),
        );
        assert_eq!(cancelled, JobState::Cancelled);
        let faults = Faults {
            detach_at_write: Some(3),
            ..Faults::default()
        };
        let failed = bench.add("lost.iso", &image(8 * MIB), faults, Answer::Correct);
        assert_eq!(failed, JobState::Failed);
        assert_eq!(bench.users_files(), mine);
        assert_eq!(
            bench.library(),
            [("second.iso".to_string(), 6 * MIB as u64)]
        );

        let found = bench.found();
        assert_eq!(found.images_bytes, 6 * MIB as u64);
        // Seven files of the user's in whole clusters, and two folders.
        let clusters = |bytes: u64| bytes.div_ceil(32 * 1024);
        assert_eq!(
            found.other_bytes,
            32 * 1024
                * ([700_000, 900_000, 1_200_000, 40_000, 18]
                    .into_iter()
                    .map(clusters)
                    .sum::<u64>()
                    + 2)
        );
        assert_eq!(
            found
                .loose
                .iter()
                .map(|file| &file.name)
                .collect::<Vec<_>>(),
            ["backup.iso"]
        );
        bench.assert_data_partition_clean();
    }

    #[test]
    fn settings_already_on_the_drive_keep_everything_but_the_search_folder() {
        let bench = Bench::new(300);
        bench.make_plain_ventoy();
        bench.with_volume(|volume, device| volume.create_folder(device, "ventoy", 0).unwrap());
        let theirs = r#"{
  "control": [ { "VTOY_MENU_TIMEOUT": "10" }, { "VTOY_DEFAULT_SEARCH_ROOT": "/ISO" } ],
  "theme": { "file": "/ventoy/theme/theme.txt" }
}"#;
        bench.put(Some("ventoy"), "ventoy.json", theirs.as_bytes());
        assert!(!bench.found().menu_limited);

        let state = bench.add("new.iso", &image(MIB), Faults::default(), Answer::Correct);
        assert_eq!(state, JobState::Done, "{:?}", bench.last_event());
        let written = String::from_utf8(bench.read(Some("ventoy"), "ventoy.json")).unwrap();
        assert_eq!(
            written,
            "{\n  \"control\": [\n    {\n      \"VTOY_MENU_TIMEOUT\": \"10\"\n    },\n    {\n      \
             \"VTOY_DEFAULT_SEARCH_ROOT\": \"/BootPilot\"\n    }\n  ],\n  \"theme\": {\n    \
             \"file\": \"/ventoy/theme/theme.txt\"\n  }\n}\n"
        );
        assert!(bench.found().menu_limited);
        bench.assert_data_partition_clean();

        // The next image finds the setting in place and leaves the file
        // alone, byte for byte.
        bench.add("next.iso", &image(MIB), Faults::default(), Answer::Correct);
        assert_eq!(
            bench.read(Some("ventoy"), "ventoy.json"),
            written.as_bytes()
        );
    }

    #[test]
    fn settings_that_cannot_be_read_stop_the_job_before_it_writes_anything() {
        for (theirs, why) in [
            (
                "{ \"control\": [ { \"VTOY_MENU_TIMEOUT\": \"10\" }",
                "not valid JSON",
            ),
            (
                "{ \"control\": \"/ISO\" }",
                "not laid out as Ventoy describes",
            ),
            ("{ \"theme\": 1, \"theme\": 2 }", "cannot be kept exactly"),
        ] {
            let bench = Bench::new(300);
            bench.make_plain_ventoy();
            bench.with_volume(|volume, device| volume.create_folder(device, "ventoy", 0).unwrap());
            bench.put(Some("ventoy"), "ventoy.json", theirs.as_bytes());
            bench.put(None, "old.iso", &image(MIB));
            let before = bench.stick();

            // The drive can still be looked at, and says what is wrong.
            let found = bench.found();
            assert!(found.config_problem.as_ref().unwrap().contains(why));
            assert!(!found.menu_limited);
            assert_eq!(found.loose.len(), 1);

            let state = bench.add("new.iso", &image(MIB), Faults::default(), Answer::Correct);
            assert_eq!(state, JobState::Failed);
            let error = bench.last_event().error.unwrap();
            assert_eq!(error.code, ErrorCode::VentoyConfigInvalid);
            assert!(error.detail.contains(why), "{}", error.detail);
            assert!(error.hint.contains("does not overwrite"));

            let mut device = bench.device(Faults::default());
            let error = move_images(device.as_mut(), &mut |_| {}).unwrap_err();
            assert_eq!(error.code, ErrorCode::VentoyConfigInvalid);
            assert_eq!(bench.stick(), before, "{why}");
        }
    }

    #[test]
    fn a_file_where_a_folder_belongs_stops_the_job_and_is_left_alone() {
        for name in ["BootPilot", "ventoy"] {
            let bench = Bench::new(300);
            bench.make_plain_ventoy();
            bench.put(None, name, b"a file of the user's with an unlucky name");
            let state = bench.add("new.iso", &image(MIB), Faults::default(), Answer::Correct);
            assert_eq!(state, JobState::Failed, "{name}");
            let error = bench.last_event().error.unwrap();
            assert!(
                matches!(
                    error.code,
                    ErrorCode::FilesystemError | ErrorCode::VentoyConfigInvalid
                ),
                "{error:?}"
            );
            assert!(
                error.detail.contains("is a file, not a folder"),
                "{}",
                error.detail
            );
            assert_eq!(
                bench.read(None, name),
                b"a file of the user's with an unlucky name"
            );
            assert_eq!(bench.library(), []);
            bench.assert_data_partition_clean();
        }
    }

    #[test]
    fn a_cancelled_copy_onto_an_older_drive_leaves_its_boot_menu_as_it_was() {
        let bench = Bench::new(300);
        bench.make_plain_ventoy();
        bench.put(None, "old.iso", &image(MIB));
        let state = bench.add(
            "half.iso",
            &image(8 * MIB),
            Faults::default(),
            Answer::CancelAtWriteProgress(MIB as u64),
        );
        assert_eq!(state, JobState::Cancelled);
        let found = bench.found();
        assert!(
            !found.menu_limited,
            "the menu still searches the whole drive"
        );
        assert_eq!(found.images, []);
        assert_eq!(found.loose.len(), 1);
        assert!(bench
            .with_volume(|volume, device| volume.find(device, Some("ventoy"), "ventoy.json"))
            .unwrap()
            .is_none());
        bench.assert_data_partition_clean();
    }

    #[test]
    fn an_older_drive_takes_exactly_the_room_it_reports() {
        let bench = Bench::new(300);
        bench.make_plain_ventoy();
        bench.put(None, "mine.bin", &image(3 * MIB + 17));
        let room = bench.found().room_bytes as usize;
        let before = bench.stick();

        let state = bench.add(
            "over.iso",
            &vec![1u8; room + 1],
            Faults::default(),
            Answer::Correct,
        );
        assert_eq!(state, JobState::Failed);
        assert_eq!(bench.last_event().error.unwrap().code, ErrorCode::NoSpace);
        assert!(
            bench.stick() == before,
            "the refused image changed the drive"
        );

        let state = bench.add(
            "fits.iso",
            &vec![1u8; room],
            Faults::default(),
            Answer::Correct,
        );
        assert_eq!(state, JobState::Done, "{:?}", bench.last_event());
        let found = bench.found();
        assert!(found.menu_limited);
        // The clusters kept spare, should the top folder or the settings
        // folder have to grow, were not needed.
        assert_eq!(found.free_bytes, 2 * 32 * 1024);
        assert_eq!(found.room_bytes, found.free_bytes);
        bench.assert_data_partition_clean();
    }
}

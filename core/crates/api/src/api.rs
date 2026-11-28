use std::fs::File;
use std::os::fd::FromRawFd;
use std::path::Path;
use std::sync::OnceLock;

use bootpilot_jobs as jobs;
use bootpilot_jobs::flash::ImageSource;
use bootpilot_jobs::multiboot::{self, LibraryState, VentoySource};
use bootpilot_usbio::guard::{self, Eligibility};
use bootpilot_usbio::{BlockDevice, DeviceError};
use bootpilot_ventoy::PINNED_RELEASE;
use flutter_rust_bridge::frb;

use crate::frb_generated::StreamSink;

static MANAGER: OnceLock<jobs::JobManager> = OnceLock::new();

/// A typed failure with a hint the UI shows as-is.
#[derive(Debug, Clone)]
pub struct ApiError {
    pub code: String,
    pub detail: String,
    /// Whether the same job can continue once the hint has been followed.
    pub recoverable: bool,
    pub hint: String,
}

impl From<jobs::JobError> for ApiError {
    fn from(error: jobs::JobError) -> Self {
        ApiError {
            code: error.code.as_str().to_string(),
            detail: error.detail,
            recoverable: error.recoverable,
            hint: error.hint,
        }
    }
}

impl ApiError {
    fn new(code: &str, detail: impl Into<String>, recoverable: bool, hint: &str) -> Self {
        ApiError {
            code: code.to_string(),
            detail: detail.into(),
            recoverable,
            hint: hint.to_string(),
        }
    }

    fn from_device(error: DeviceError) -> Self {
        match error {
            DeviceError::Detached => ApiError::new(
                "USB_DETACHED",
                error.to_string(),
                true,
                "Reconnect the USB drive and try again.",
            ),
            DeviceError::Unsupported(_) => ApiError::new(
                "UNSUPPORTED_DEVICE",
                error.to_string(),
                false,
                "Connect a USB flash drive. Phones, cameras and other USB devices cannot be written.",
            ),
            other => ApiError::new(
                "USB_OPEN_FAILED",
                other.to_string(),
                true,
                "Unplug the drive, plug it back in and try again. If it keeps failing, try \
                 another cable, adapter or drive.",
            ),
        }
    }
}

/// What a connected drive reports about itself, and whether it may be
/// written. Every field is read from the device by the core.
#[derive(Debug, Clone)]
pub struct DeviceReport {
    pub vendor: String,
    pub product: String,
    pub capacity_bytes: i64,
    pub capacity_exact: String,
    pub capacity_rounded: String,
    pub block_size: u32,
    pub removable: bool,
    /// `None` when the drive may be written; otherwise the reason it is
    /// refused.
    pub blocked_reason: Option<String>,
    pub warnings: Vec<String>,
    /// The images on the drive, when it is a multiboot (Ventoy) drive.
    pub multiboot: Option<Library>,
    /// Set when the drive is laid out as a multiboot drive but its images
    /// cannot be read; says why.
    pub library_problem: Option<String>,
    /// Set when the drive is a multiboot drive of a kind that is not
    /// supported yet (made by Ventoy elsewhere in GPT style); says so.
    pub multiboot_unsupported: Option<String>,
}

/// One image file on a multiboot drive.
#[derive(Debug, Clone)]
pub struct LibraryItem {
    pub name: String,
    pub bytes: i64,
}

/// The images on a multiboot drive and the room left for more.
#[derive(Debug, Clone)]
pub struct Library {
    pub images: Vec<LibraryItem>,
    pub free_bytes: i64,
    pub total_bytes: i64,
}

impl From<bootpilot_ventoy::library::Library> for Library {
    fn from(library: bootpilot_ventoy::library::Library) -> Self {
        Library {
            images: library
                .images
                .into_iter()
                .map(|file| LibraryItem {
                    name: file.name,
                    bytes: signed(file.size),
                })
                .collect(),
            free_bytes: signed(library.free_bytes),
            total_bytes: signed(library.total_bytes),
        }
    }
}

/// The Ventoy release a multiboot drive is set up with. The app does not
/// contain it: the user supplies the archive and the core checks its hash.
#[derive(Debug, Clone)]
pub struct VentoyRelease {
    pub version: String,
    pub file_name: String,
    pub url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlashState {
    Queued,
    VerifyingDownload,
    AwaitingConfirm,
    Partitioning,
    Formatting,
    Writing,
    VerifyingWrite,
    Done,
    Failed,
    Cancelled,
}

impl From<jobs::JobState> for FlashState {
    fn from(state: jobs::JobState) -> Self {
        match state {
            jobs::JobState::Queued => FlashState::Queued,
            jobs::JobState::VerifyingDownload => FlashState::VerifyingDownload,
            jobs::JobState::AwaitingConfirm => FlashState::AwaitingConfirm,
            jobs::JobState::Partitioning => FlashState::Partitioning,
            jobs::JobState::Formatting => FlashState::Formatting,
            jobs::JobState::Writing => FlashState::Writing,
            jobs::JobState::VerifyingWrite => FlashState::VerifyingWrite,
            jobs::JobState::Done => FlashState::Done,
            jobs::JobState::Failed => FlashState::Failed,
            jobs::JobState::Cancelled => FlashState::Cancelled,
        }
    }
}

/// The contents of the confirm-wipe screen.
#[derive(Debug, Clone)]
pub struct ConfirmPrompt {
    pub vendor: String,
    pub product: String,
    pub capacity_exact: String,
    pub capacity_rounded: String,
    pub image_name: String,
    pub image_bytes: i64,
    pub warnings: Vec<String>,
    pub resume_from_bytes: i64,
}

#[derive(Debug, Clone)]
pub struct JobEvent {
    pub job_id: String,
    pub state: FlashState,
    pub progress: f64,
    pub bytes_done: i64,
    pub bytes_total: i64,
    pub speed_bps: i64,
    pub eta_s: Option<i64>,
    pub message: Option<String>,
    pub confirm: Option<ConfirmPrompt>,
    pub error: Option<ApiError>,
}

impl From<&jobs::JobEvent> for JobEvent {
    fn from(event: &jobs::JobEvent) -> Self {
        JobEvent {
            job_id: event.job_id.clone(),
            state: event.state.into(),
            progress: event.progress,
            bytes_done: signed(event.bytes_done),
            bytes_total: signed(event.bytes_total),
            speed_bps: signed(event.speed_bps),
            eta_s: event.eta_s.map(signed),
            message: event.message.clone(),
            confirm: event.confirm.as_ref().map(|prompt| ConfirmPrompt {
                vendor: prompt.vendor.clone(),
                product: prompt.product.clone(),
                capacity_exact: prompt.capacity_exact.clone(),
                capacity_rounded: prompt.capacity_rounded.clone(),
                image_name: prompt.image_name.clone(),
                image_bytes: signed(prompt.image_bytes),
                warnings: prompt.warnings.clone(),
                resume_from_bytes: signed(prompt.resume_from_bytes),
            }),
            error: event.error.clone().map(ApiError::from),
        }
    }
}

/// A flash that was interrupted and can be resumed.
#[derive(Debug, Clone)]
pub struct InterruptedJob {
    pub job_id: String,
    pub image_name: String,
    pub image_bytes: i64,
    pub vendor: String,
    pub product: String,
    pub capacity_rounded: String,
    pub written_bytes: i64,
    pub error: Option<ApiError>,
}

/// Byte counts cross the bridge as `i64` so Dart sees plain integers.
fn signed(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

/// The latest job event for callers inside this crate that do not go
/// through the bridge, such as the Android service.
#[cfg(target_os = "android")]
pub(crate) fn latest_core_event() -> Option<jobs::JobEvent> {
    MANAGER.get()?.latest()
}

fn manager() -> Result<&'static jobs::JobManager, ApiError> {
    MANAGER.get().ok_or_else(|| {
        ApiError::new(
            "NOT_INITIALISED",
            "init_core has not been called",
            false,
            "Restart the app.",
        )
    })
}

/// Opens the mass-storage device behind a usbfs descriptor owned by the
/// platform. The descriptor is duplicated, never closed.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn open_usb(fd: i32) -> Result<Box<dyn BlockDevice>, ApiError> {
    use bootpilot_usbio::nusb_transport::NusbTransport;
    use bootpilot_usbio::ScsiBotDevice;
    use std::os::fd::BorrowedFd;

    if fd < 0 {
        return Err(ApiError::from_device(DeviceError::Io(format!(
            "invalid USB descriptor {fd}"
        ))));
    }
    // SAFETY: the platform layer keeps this descriptor open until the core
    // has dropped the device, and `fd` was checked to be non-negative.
    let borrowed = unsafe { BorrowedFd::borrow_raw(fd) };
    let transport = NusbTransport::open(borrowed).map_err(ApiError::from_device)?;
    let device = ScsiBotDevice::open(transport).map_err(ApiError::from_device)?;
    Ok(Box::new(device))
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn open_usb(_fd: i32) -> Result<Box<dyn BlockDevice>, ApiError> {
    Err(ApiError::from_device(DeviceError::Unsupported(
        "USB access is only available on Android and Linux".to_string(),
    )))
}

/// Takes ownership of an image descriptor detached by the platform.
fn open_image(fd: i32) -> Result<Box<dyn ImageSource>, ApiError> {
    if fd < 0 {
        return Err(jobs::JobError::new(
            jobs::ErrorCode::ImageReadFailed,
            format!("invalid image descriptor {fd}"),
        )
        .into());
    }
    // SAFETY: the platform detached this descriptor and handed it over; from
    // here on this `File` is its only owner.
    Ok(Box::new(unsafe { File::from_raw_fd(fd) }))
}

/// Sets the directory holding the resumable job record. Call once at start.
pub fn init_core(state_dir: String) -> Result<(), ApiError> {
    MANAGER.get_or_init(|| jobs::JobManager::new(Path::new(&state_dir)));
    Ok(())
}

/// Identifies the drive behind `usb_fd` and checks it against the safety
/// rules. Does not write to the drive.
pub fn probe_usb(usb_fd: i32) -> Result<DeviceReport, ApiError> {
    let mut device = open_usb(usb_fd)?;
    let facts = device.facts().clone();
    let capacity_bytes = facts.capacity_bytes();
    let (blocked_reason, warnings) = match guard::evaluate(&facts) {
        Eligibility::Allowed { warnings } => (
            None,
            warnings.iter().map(|warning| warning.message()).collect(),
        ),
        Eligibility::Blocked(reason) => (Some(reason.message()), Vec::new()),
    };
    // Only a drive that may be used at all is looked into further.
    let (library, library_problem, multiboot_unsupported) = if blocked_reason.is_none() {
        match multiboot::read_library(device.as_mut())? {
            LibraryState::NotVentoy => (None, None, None),
            LibraryState::Ready(library) => (Some(library.into()), None, None),
            LibraryState::Unreadable(problem) => (None, Some(problem), None),
            LibraryState::Unsupported(why) => (None, None, Some(why)),
        }
    } else {
        (None, None, None)
    };
    Ok(DeviceReport {
        vendor: facts.vendor,
        product: facts.product,
        capacity_bytes: signed(capacity_bytes),
        capacity_exact: guard::format_exact_bytes(capacity_bytes),
        capacity_rounded: guard::format_capacity(capacity_bytes),
        block_size: facts.block_size,
        removable: facts.removable,
        blocked_reason,
        warnings,
        multiboot: library,
        library_problem,
        multiboot_unsupported,
    })
}

/// Starts a raw flash and returns its job id. The job stops in
/// `AwaitingConfirm` until `confirm_wipe` succeeds; nothing is written
/// before that. `image_fd` is consumed, `usb_fd` stays with the platform.
pub fn start_raw_flash(usb_fd: i32, image_fd: i32, image_name: String) -> Result<String, ApiError> {
    let image = open_image(image_fd)?;
    let device = open_usb(usb_fd)?;
    Ok(manager()?.start(device, image, image_name)?)
}

/// Starts a multiboot job and returns its job id.
///
/// With `ventoy_archive_fd`, the drive is erased, set up as a Ventoy drive
/// from that archive and the image copied onto it; the job stops in
/// `AwaitingConfirm` first, exactly like a raw flash. Without it, the image
/// is added to a drive that already is a Ventoy drive, which erases
/// nothing. `image_fd` and `ventoy_archive_fd` are consumed.
pub fn start_multiboot(
    usb_fd: i32,
    image_fd: i32,
    image_name: String,
    ventoy_archive_fd: Option<i32>,
) -> Result<String, ApiError> {
    let image = open_image(image_fd)?;
    let setup = match ventoy_archive_fd {
        Some(fd) => Some(VentoySource {
            archive: open_image(fd)?,
            release: PINNED_RELEASE,
        }),
        None => None,
    };
    let device = open_usb(usb_fd)?;
    Ok(manager()?.start_multiboot(device, image, image_name, setup)?)
}

/// Deletes an image from the multiboot drive behind `usb_fd` and returns
/// what is left on it.
pub fn delete_library_image(usb_fd: i32, name: String) -> Result<Library, ApiError> {
    let mut device = open_usb(usb_fd)?;
    Ok(multiboot::delete_image(device.as_mut(), &name)?.into())
}

/// The Ventoy release multiboot drives are set up with.
#[frb(sync)]
pub fn ventoy_release() -> VentoyRelease {
    VentoyRelease {
        version: PINNED_RELEASE.version.to_string(),
        file_name: PINNED_RELEASE.file_name.to_string(),
        url: PINNED_RELEASE.url.to_string(),
    }
}

/// Continues the interrupted job with a reconnected drive and the same
/// image. Confirmation is required again.
pub fn resume_flash(usb_fd: i32, image_fd: i32) -> Result<String, ApiError> {
    let image = open_image(image_fd)?;
    let device = open_usb(usb_fd)?;
    Ok(manager()?.resume(device, image)?)
}

/// Streams the job's events, starting with its latest one.
pub fn job_events(job_id: String, sink: StreamSink<JobEvent>) -> Result<(), ApiError> {
    manager()?.subscribe(
        &job_id,
        Box::new(move |event| {
            // A send only fails once the Dart side has stopped listening.
            let _ = sink.add(JobEvent::from(event));
        }),
    )?;
    Ok(())
}

/// Submits the digits typed on the confirm-wipe screen.
pub fn confirm_wipe(job_id: String, typed_digits: String) -> Result<(), ApiError> {
    Ok(manager()?.confirm(&job_id, &typed_digits)?)
}

pub fn cancel_job(job_id: String) -> Result<(), ApiError> {
    Ok(manager()?.cancel(&job_id)?)
}

/// The latest event of the most recent job, running or ended, for a UI that
/// was restarted while the core kept working.
pub fn latest_job() -> Result<Option<JobEvent>, ApiError> {
    Ok(manager()?.latest().as_ref().map(JobEvent::from))
}

pub fn interrupted_job() -> Result<Option<InterruptedJob>, ApiError> {
    let record = manager()?.interrupted()?;
    Ok(record.map(|record| InterruptedJob {
        job_id: record.job_id,
        image_name: record.image_name,
        image_bytes: signed(record.image_len),
        vendor: record.device.vendor,
        product: record.device.product,
        capacity_rounded: guard::format_capacity(record.device.capacity_bytes),
        written_bytes: signed(record.durable_bytes),
        error: record.error.map(ApiError::from),
    }))
}

pub fn discard_interrupted_job() -> Result<(), ApiError> {
    Ok(manager()?.discard_interrupted()?)
}

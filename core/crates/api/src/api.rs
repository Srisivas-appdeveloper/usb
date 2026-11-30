use std::fs::File;
use std::os::fd::FromRawFd;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use bootpilot_catalog::{self as catalog, Catalog};
use bootpilot_download as download;
use bootpilot_jobs as jobs;
use bootpilot_jobs::flash::ImageSource;
use bootpilot_jobs::multiboot::{self, LibraryState, VentoySource};
use bootpilot_plan::advisor::Advisor;
use bootpilot_plan::{self as plan, wizard};
use bootpilot_usbio::guard::{self, Eligibility};
use bootpilot_usbio::{BlockDevice, DeviceError};
use bootpilot_ventoy::library::{Progress, IMAGES_FOLDER};
use bootpilot_ventoy::PINNED_RELEASE;
use flutter_rust_bridge::frb;

use crate::frb_generated::StreamSink;

static MANAGER: OnceLock<jobs::JobManager> = OnceLock::new();
static DOWNLOADS: OnceLock<Downloads> = OnceLock::new();
static ADVISOR: OnceLock<Advisor> = OnceLock::new();
/// Where the progress of reading a drive's folders is sent, once the UI
/// has asked for it.
static DRIVE_CHECKS: Mutex<Option<StreamSink<DriveCheck>>> = Mutex::new(None);

/// What the Ventoy archive is recorded as in the downloads folder.
const VENTOY_ORIGIN: &str = "ventoy";

struct Downloads {
    manager: download::Manager,
    store: download::Store,
    catalog: Catalog,
}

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

impl From<download::DownloadError> for ApiError {
    fn from(error: download::DownloadError) -> Self {
        ApiError {
            code: error.code.as_str().to_string(),
            detail: error.detail,
            recoverable: error.recoverable,
            hint: error.hint,
        }
    }
}

impl From<catalog::CatalogError> for ApiError {
    fn from(error: catalog::CatalogError) -> Self {
        let (code, hint) = match &error {
            catalog::CatalogError::LinkRefused(_) => (
                "LINK_REFUSED",
                "Choose the image on Microsoft's page again. Only its own download link is \
                 accepted.",
            ),
            _ => ("CATALOG_INVALID", "Update or reinstall BootPilot."),
        };
        ApiError::new(code, error.to_string(), false, hint)
    }
}

impl From<plan::PlanError> for ApiError {
    fn from(error: plan::PlanError) -> Self {
        ApiError::new(error.code.as_str(), error.detail, false, &error.hint)
    }
}

impl ApiError {
    fn storage(doing: &str, error: &std::io::Error) -> Self {
        ApiError::new(
            "PHONE_STORAGE_IO",
            format!("{doing}: {error}"),
            false,
            "Check that the phone has free storage and try again.",
        )
    }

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

/// The images on a multiboot drive and how its space is used.
#[derive(Debug, Clone)]
pub struct Library {
    /// The name of the folder that holds the images.
    pub folder: String,
    /// The images in that folder: the ones the app adds to and deletes.
    pub images: Vec<LibraryItem>,
    /// Images outside the folder, in the drive's top folder. They are
    /// never changed except by `move_library_images`.
    pub loose: Vec<LibraryItem>,
    /// What to tell the user about the images outside the folder; `None`
    /// when there are none.
    pub loose_notice: Option<String>,
    /// Why Ventoy's settings file on the drive cannot be changed, if it
    /// cannot; no image can be added until that is put right.
    pub settings_problem: Option<String>,
    /// Why the core refuses to write to the drive and what to do about
    /// it, if it does: the file system is inconsistent, or has too many
    /// folders to check. Nothing can be added, deleted or moved then.
    pub damage: Option<String>,
    /// Set when space on the drive is marked as used and belongs to no
    /// file; says how much and how to get it back. Nothing is refused
    /// because of it.
    pub lost_notice: Option<String>,
    /// How much space that is. It is part of neither the images nor the
    /// other files nor the free space.
    pub lost_bytes: i64,
    /// Space taken by the images in the folder.
    pub images_bytes: i64,
    /// Space taken by other files: the user's own, and images outside
    /// the folder.
    pub other_bytes: i64,
    pub free_bytes: i64,
    /// The largest image that can still be added.
    pub room_bytes: i64,
    pub total_bytes: i64,
}

impl From<bootpilot_ventoy::library::Library> for Library {
    fn from(library: bootpilot_ventoy::library::Library) -> Self {
        let items = |files: Vec<bootpilot_ventoy::library::FileInfo>| {
            files
                .into_iter()
                .map(|file| LibraryItem {
                    name: file.name,
                    bytes: signed(file.size),
                })
                .collect::<Vec<_>>()
        };
        let damage = multiboot::damage_notice(&library);
        let lost_notice = multiboot::lost_notice(&library);
        Library {
            folder: IMAGES_FOLDER.to_string(),
            loose_notice: multiboot::loose_notice(&library),
            images: items(library.images),
            loose: items(library.loose),
            // The problem and what to do about it, in one text.
            settings_problem: library.config_problem.map(|problem| {
                format!("{problem}. {}", jobs::ErrorCode::VentoyConfigInvalid.hint())
            }),
            damage,
            lost_notice,
            lost_bytes: signed(library.lost_bytes),
            images_bytes: signed(library.images_bytes),
            other_bytes: signed(library.other_bytes),
            free_bytes: signed(library.free_bytes),
            room_bytes: signed(library.room_bytes),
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
    /// Reading every folder of the drive before anything on it changes.
    CheckingDrive,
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
            jobs::JobState::CheckingDrive => FlashState::CheckingDrive,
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

/// Takes ownership of a file descriptor detached by the platform.
fn take_file(fd: i32) -> Result<File, ApiError> {
    if fd < 0 {
        return Err(jobs::JobError::new(
            jobs::ErrorCode::ImageReadFailed,
            format!("invalid file descriptor {fd}"),
        )
        .into());
    }
    // SAFETY: the platform detached this descriptor and handed it over; from
    // here on this `File` is its only owner.
    Ok(unsafe { File::from_raw_fd(fd) })
}

/// Sets the directory holding the resumable job record. Call once at start.
pub fn init_core(state_dir: String, downloads_dir: String) -> Result<(), ApiError> {
    MANAGER.get_or_init(|| jobs::JobManager::new(Path::new(&state_dir)));
    if DOWNLOADS.get().is_none() {
        let store = download::Store::new(Path::new(&downloads_dir));
        store
            .prepare()
            .map_err(|error| ApiError::storage("creating the downloads folder", &error))?;
        let catalog = Catalog::bundled()?;
        if ADVISOR.get().is_none() {
            let advisor = Advisor::bundled().map_err(|problem| {
                ApiError::new(
                    "ADVISOR_INVALID",
                    format!("the laptop list cannot be read: {problem}"),
                    false,
                    "Update or reinstall BootPilot.",
                )
            })?;
            ADVISOR.get_or_init(|| advisor);
        }
        DOWNLOADS.get_or_init(|| Downloads {
            manager: download::Manager::new(download::Options::default()),
            store,
            catalog,
        });
    }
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
        match multiboot::read_library(device.as_mut(), &mut drive_check_watcher())? {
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

/// Carries out a plan on the drive behind `usb_fd` and returns the job's
/// id.
///
/// The plan is checked here again, against the catalog and against what
/// the core itself reads from the drive and the image file; nothing the UI
/// believes about either is taken on trust. A catalog image is opened from
/// the downloads folder by the core. A plan for a file of the user's own
/// needs `own_file_fd` and `own_file_name`.
///
/// A single bootable drive, and a multiboot drive that has to be set up
/// first, stop in `AwaitingConfirm` until `confirm_wipe` succeeds; nothing
/// is written before that. Setting up uses `ventoy_archive_fd` if given,
/// otherwise the downloaded Ventoy release. An image added to a drive that
/// already is a multiboot drive erases nothing.
///
/// `own_file_fd` and `ventoy_archive_fd` are consumed; `usb_fd` stays with
/// the platform.
pub fn start_plan(
    plan_json: String,
    usb_fd: i32,
    own_file_fd: Option<i32>,
    own_file_name: Option<String>,
    ventoy_archive_fd: Option<i32>,
) -> Result<String, ApiError> {
    // Taken first, so that they are closed whatever happens next.
    let own_file = own_file_fd.map(take_file).transpose()?;
    let ventoy_archive = ventoy_archive_fd.map(take_file).transpose()?;
    let downloads = downloads()?;
    let parsed = plan::plan::parse(&plan_json, &downloads.catalog)?;

    let (image, image_name) = match (&parsed.image, own_file, own_file_name) {
        (plan::Image::OwnFile, Some(file), Some(name)) => (file, name),
        (plan::Image::OwnFile, _, _) => {
            return Err(ApiError::new(
                "IMAGE_MISSING",
                "the plan is for a file of your own, but none was chosen",
                false,
                "Choose the image file again.",
            ))
        }
        (plan::Image::Catalog(id), _, _) => {
            let stored = downloads
                .store
                .list()
                .into_iter()
                .find(|stored| &stored.origin == id)
                .ok_or_else(|| {
                    ApiError::new(
                        "IMAGE_NOT_DOWNLOADED",
                        format!("{id} is not on this phone"),
                        false,
                        "Download the image first.",
                    )
                })?;
            let file = File::open(&stored.path)
                .map_err(|error| ApiError::storage("opening the downloaded image", &error))?;
            (file, stored.file_name)
        }
    };
    let image_bytes = image
        .metadata()
        .map_err(|error| ApiError::storage("reading the size of the image", &error))?
        .len();

    let mut device = open_usb(usb_fd)?;
    let facts = device.facts().clone();
    if let Eligibility::Blocked(reason) = guard::evaluate(&facts) {
        return Err(
            jobs::JobError::new(jobs::ErrorCode::UnsupportedDevice, reason.message()).into(),
        );
    }
    // What the plan would do is decided at a glance. The job reads all of
    // the drive's folders before it writes, and shows that it does.
    let library = multiboot::glance_library(device.as_mut())?;
    let context = plan::Context {
        image: Some(plan::ImageFacts {
            name: image_name.clone(),
            bytes: Some(image_bytes),
        }),
        drive: Some(plan::DriveFacts {
            name: format!(
                "{} {} {}",
                facts.vendor,
                facts.product,
                guard::format_capacity(facts.capacity_bytes())
            ),
            capacity_bytes: facts.capacity_bytes(),
            layout: match &library {
                LibraryState::NotVentoy => plan::DriveLayout::Plain,
                LibraryState::Ready(library) => plan::DriveLayout::Multiboot {
                    images: library.images.len(),
                    loose: library.loose.len(),
                    room_bytes: library.room_bytes,
                },
                LibraryState::Unsupported(_) | LibraryState::Unreadable(_) => {
                    plan::DriveLayout::MultibootUnmanaged
                }
            },
        }),
    };
    plan::validate(&plan_json, &downloads.catalog, &context)?;

    let image: Box<dyn ImageSource> = Box::new(image);
    let manager = manager()?;
    Ok(match (parsed.mode, library) {
        (plan::Mode::Raw, _) => manager.start(device, image, image_name)?,
        (plan::Mode::Multiboot, LibraryState::Ready(_)) => {
            manager.start_multiboot(device, image, image_name, None)?
        }
        (plan::Mode::Multiboot, _) => {
            let archive = match ventoy_archive {
                Some(file) => file,
                None => {
                    let stored =
                        downloads
                            .stored_path(PINNED_RELEASE.file_name)
                            .ok_or_else(|| {
                                ApiError::new(
                                    "VENTOY_NEEDED",
                                    format!(
                                        "setting the drive up needs {}, which is not on this phone",
                                        PINNED_RELEASE.file_name
                                    ),
                                    false,
                                    "Download Ventoy, or choose the file if you have it.",
                                )
                            })?;
                    File::open(stored).map_err(|error| {
                        ApiError::storage("opening the downloaded Ventoy release", &error)
                    })?
                }
            };
            let setup = VentoySource {
                archive: Box::new(archive),
                release: PINNED_RELEASE,
            };
            manager.start_multiboot(device, image, image_name, Some(setup))?
        }
    })
}

/// Deletes an image from the images folder of the multiboot drive behind
/// `usb_fd` and returns what is left on it. Nothing outside that folder
/// can be deleted this way.
pub fn delete_library_image(usb_fd: i32, name: String) -> Result<Library, ApiError> {
    let mut device = open_usb(usb_fd)?;
    Ok(multiboot::delete_image(device.as_mut(), &name, &mut drive_check_watcher())?.into())
}

/// Moves the images in the top folder of the multiboot drive behind
/// `usb_fd` into its images folder, and limits the boot menu to that
/// folder. The files are renamed, not copied, and nothing else on the
/// drive changes. Only ever called because the user asked for it.
pub fn move_library_images(usb_fd: i32) -> Result<Library, ApiError> {
    let mut device = open_usb(usb_fd)?;
    Ok(multiboot::move_images(device.as_mut(), &mut drive_check_watcher())?.into())
}

/// How far the reading of a drive's folders has come. Every folder is
/// read before anything on a multiboot drive is changed, and when a drive
/// is checked.
#[derive(Debug, Clone)]
pub struct DriveCheck {
    pub folders: u32,
    /// The same, as a text to show.
    pub message: String,
}

/// Streams the progress of reading a drive's folders, for every drive
/// that is checked, deleted from or moved on from now on. A later call
/// takes the stream over from an earlier one.
pub fn drive_check_events(sink: StreamSink<DriveCheck>) -> Result<(), ApiError> {
    *DRIVE_CHECKS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(sink);
    Ok(())
}

/// What is told of the progress of reading a drive's folders: a few
/// times a second, to whoever listens.
fn drive_check_watcher() -> impl FnMut(Progress) {
    let mut pace = multiboot::Pace::new();
    move |progress| {
        if !pace.due() {
            return;
        }
        let sink = DRIVE_CHECKS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(sink) = sink.as_ref() {
            // A send only fails once the Dart side has stopped listening.
            let _ = sink.add(DriveCheck {
                folders: u32::try_from(progress.folders).unwrap_or(u32::MAX),
                message: multiboot::checking_message(progress),
            });
        }
    }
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
    let image: Box<dyn ImageSource> = Box::new(take_file(image_fd)?);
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

// --- Catalog and downloads ---------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogKind {
    Linux,
    Rescue,
    Windows,
}

/// A verified file in the phone's downloads folder.
#[derive(Debug, Clone)]
pub struct DownloadedFile {
    pub name: String,
    /// Where the file is, as a `file://` address the platform can open.
    pub uri: String,
    pub bytes: i64,
}

/// One image the app can download.
#[derive(Debug, Clone)]
pub struct CatalogItem {
    pub id: String,
    pub name: String,
    pub version: String,
    pub kind: CatalogKind,
    pub summary: String,
    /// The name the download is kept under. `None` when it is only known
    /// from the captured link.
    pub file_name: Option<String>,
    /// `None` when the size depends on the language chosen at the source.
    pub size_bytes: Option<i64>,
    /// Set when the download link has to be captured on this page first.
    pub capture_page: Option<String>,
    pub allows_raw: bool,
    pub allows_multiboot: bool,
    pub license: String,
    pub homepage: String,
    /// The file, if it has been downloaded already.
    pub downloaded: Option<DownloadedFile>,
    /// How much of an unfinished download is on the phone.
    pub partial_bytes: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadState {
    Starting,
    Downloading,
    Verifying,
    Done,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct DownloadEvent {
    pub download_id: String,
    pub state: DownloadState,
    /// Progress of the current state, from 0.0 to 1.0.
    pub progress: f64,
    pub bytes_done: i64,
    /// Zero while the size is not known.
    pub bytes_total: i64,
    pub speed_bps: i64,
    pub eta_s: Option<i64>,
    pub message: Option<String>,
    pub error: Option<ApiError>,
    /// The verified file, once the download is done.
    pub file: Option<DownloadedFile>,
}

fn downloads() -> Result<&'static Downloads, ApiError> {
    DOWNLOADS.get().ok_or_else(|| {
        ApiError::new(
            "NOT_INITIALISED",
            "init_core has not been called",
            false,
            "Restart the app.",
        )
    })
}

impl From<download::Stored> for DownloadedFile {
    fn from(stored: download::Stored) -> Self {
        DownloadedFile {
            name: stored.file_name,
            uri: format!("file://{}", stored.path.display()),
            bytes: signed(stored.bytes),
        }
    }
}

impl Downloads {
    fn stored(&self, file_name: &str) -> Option<DownloadedFile> {
        self.store
            .list()
            .into_iter()
            .find(|stored| stored.file_name == file_name)
            .map(DownloadedFile::from)
    }

    fn stored_path(&self, file_name: &str) -> Option<std::path::PathBuf> {
        self.store
            .list()
            .into_iter()
            .find(|stored| stored.file_name == file_name)
            .map(|stored| stored.path)
    }

    /// A catalog entry with what is on the phone of it.
    fn item(&self, entry: &catalog::Entry, stored: &[download::Stored]) -> CatalogItem {
        CatalogItem {
            id: entry.id.clone(),
            name: entry.name.clone(),
            version: entry.version.clone(),
            kind: match entry.kind {
                catalog::Kind::Linux => CatalogKind::Linux,
                catalog::Kind::Rescue => CatalogKind::Rescue,
                catalog::Kind::Windows => CatalogKind::Windows,
            },
            summary: entry.summary.clone(),
            file_name: entry.file_name.clone(),
            size_bytes: entry.size_bytes.map(signed),
            capture_page: match &entry.source {
                catalog::Source::MicrosoftPage { page, .. } => Some(page.clone()),
                catalog::Source::Direct { .. } => None,
            },
            allows_raw: entry.allows(catalog::Mode::Raw),
            allows_multiboot: entry.allows(catalog::Mode::Multiboot),
            license: entry.license.clone(),
            homepage: entry.homepage.clone(),
            downloaded: stored
                .iter()
                .find(|stored| stored.origin == entry.id)
                .cloned()
                .map(DownloadedFile::from),
            partial_bytes: entry
                .file_name
                .as_deref()
                .and_then(|name| self.store.partial(name))
                .map(|partial| signed(partial.bytes_done)),
        }
    }

    fn event(&self, download_id: &str, event: &download::Event) -> DownloadEvent {
        let state = match event.state {
            download::State::Starting => DownloadState::Starting,
            download::State::Downloading => DownloadState::Downloading,
            download::State::Verifying => DownloadState::Verifying,
            download::State::Done => DownloadState::Done,
            download::State::Failed => DownloadState::Failed,
            download::State::Cancelled => DownloadState::Cancelled,
        };
        DownloadEvent {
            download_id: download_id.to_string(),
            state,
            progress: match (state, event.bytes_total) {
                (DownloadState::Done, _) => 1.0,
                (_, 0) => 0.0,
                (_, total) => event.bytes_done as f64 / total as f64,
            },
            bytes_done: signed(event.bytes_done),
            bytes_total: signed(event.bytes_total),
            speed_bps: signed(event.speed_bps),
            eta_s: event.eta_s.map(signed),
            message: event.message.clone(),
            error: event.error.clone().map(ApiError::from),
            // The id of a download is the name of its file.
            file: (state == DownloadState::Done)
                .then(|| self.stored(download_id))
                .flatten(),
        }
    }

    /// Starts fetching `fetch` into the downloads folder and returns the
    /// download's id.
    fn start(&'static self, fetch: catalog::Fetch, origin: &str) -> Result<String, ApiError> {
        let id = fetch.file_name.clone();
        let request = download::Request {
            urls: fetch.urls,
            dest: self.store.path(&fetch.file_name),
            accepted_sha256: fetch.sha256,
            size: fetch.size_bytes,
        };
        let origin = origin.to_string();
        let file_name = fetch.file_name;
        self.manager.start(&id, request, move || {
            // Without the record the file is not offered, and the next
            // download of it replaces it: nothing unverified is used.
            let _ = self.store.record(&file_name, &origin);
        })?;
        Ok(id)
    }
}

/// The catalog of downloadable images, with what is on the phone already.
pub fn catalog() -> Result<Vec<CatalogItem>, ApiError> {
    let downloads = downloads()?;
    let stored = downloads.store.list();
    Ok(downloads
        .catalog
        .entries
        .iter()
        .map(|entry| downloads.item(entry, &stored))
        .collect())
}

/// Starts downloading a catalog entry and returns the download's id. An
/// entry with a capture page needs the link captured there; the core
/// checks that it points to the publisher's own download server.
pub fn start_catalog_download(
    entry_id: String,
    captured_link: Option<String>,
) -> Result<String, ApiError> {
    let downloads = downloads()?;
    let entry = downloads.catalog.entry(&entry_id)?;
    let fetch = match (entry.direct_fetch(), captured_link) {
        (Some(fetch), None) => fetch,
        (None, Some(link)) => entry.captured_fetch(&link)?,
        (Some(_), Some(_)) => {
            return Err(catalog::CatalogError::LinkRefused(
                "this entry does not take a captured link".to_string(),
            )
            .into())
        }
        (None, None) => {
            return Err(catalog::CatalogError::LinkRefused(
                "this entry needs a link from its download page".to_string(),
            )
            .into())
        }
    };
    downloads.start(fetch, &entry_id)
}

/// Starts downloading the pinned Ventoy release and returns the
/// download's id.
pub fn start_ventoy_download() -> Result<String, ApiError> {
    downloads()?.start(
        catalog::Fetch {
            urls: vec![PINNED_RELEASE.url.to_string()],
            file_name: PINNED_RELEASE.file_name.to_string(),
            size_bytes: None,
            sha256: vec![PINNED_RELEASE.sha256.to_string()],
        },
        VENTOY_ORIGIN,
    )
}

/// The pinned Ventoy release, if it has been downloaded.
pub fn downloaded_ventoy() -> Result<Option<DownloadedFile>, ApiError> {
    Ok(downloads()?.stored(PINNED_RELEASE.file_name))
}

/// Streams the download's events, starting with its latest one.
pub fn download_events(
    download_id: String,
    sink: StreamSink<DownloadEvent>,
) -> Result<(), ApiError> {
    let downloads = downloads()?;
    let id = download_id.clone();
    downloads.manager.subscribe(
        &download_id,
        Box::new(move |event| {
            // A send only fails once the Dart side has stopped listening.
            let _ = sink.add(downloads.event(&id, event));
        }),
    );
    Ok(())
}

/// Stops a download and deletes what it fetched.
pub fn cancel_download(download_id: String) -> Result<(), ApiError> {
    downloads()?.manager.cancel(&download_id);
    Ok(())
}

/// The latest event of the most recent download, for a UI that was
/// restarted while the core kept downloading.
pub fn latest_download() -> Result<Option<DownloadEvent>, ApiError> {
    let downloads = downloads()?;
    Ok(downloads
        .manager
        .latest()
        .map(|(id, event)| downloads.event(&id, &event)))
}

/// Deletes a downloaded file, or the unfinished download of that name.
pub fn delete_download(file_name: String) -> Result<(), ApiError> {
    downloads()?
        .store
        .delete(&file_name)
        .map_err(|error| ApiError::storage("deleting the download", &error))
}

/// The state of the most recent download for callers inside this crate
/// that do not go through the bridge, such as the Android service.
#[cfg(target_os = "android")]
pub(crate) fn latest_download_event() -> Option<download::Event> {
    Some(DOWNLOADS.get()?.manager.latest()?.1)
}

/// Stops the running download but keeps what it fetched.
#[cfg(target_os = "android")]
pub(crate) fn pause_downloads() {
    if let Some(downloads) = DOWNLOADS.get() {
        downloads.manager.pause();
    }
}

// --- Plans, the wizard and the laptop advisor ----------------------------

/// How an image ends up on a drive: the `mode` of a plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanMode {
    /// Written over the whole drive.
    Raw,
    /// Copied as a file onto a multiboot (Ventoy) drive.
    Multiboot,
}

impl From<plan::Mode> for PlanMode {
    fn from(mode: plan::Mode) -> Self {
        match mode {
            plan::Mode::Raw => PlanMode::Raw,
            plan::Mode::Multiboot => PlanMode::Multiboot,
        }
    }
}

impl From<PlanMode> for plan::Mode {
    fn from(mode: PlanMode) -> Self {
        match mode {
            PlanMode::Raw => plan::Mode::Raw,
            PlanMode::Multiboot => plan::Mode::Multiboot,
        }
    }
}

/// The drive a plan is checked against, as the core reported it.
#[derive(Debug, Clone)]
pub struct PlanDrive {
    pub name: String,
    pub capacity_bytes: i64,
    /// Set when the drive is a multiboot drive whose images can be
    /// managed: how many its images folder holds, how many lie outside
    /// it, and the largest image that can still be added.
    pub multiboot_images: Option<u32>,
    pub multiboot_loose_images: u32,
    pub multiboot_room_bytes: Option<i64>,
    /// Whether it is a multiboot drive whose images cannot be managed.
    pub multiboot_unmanaged: bool,
}

/// What is known around a plan when it is checked for display.
#[derive(Debug, Clone)]
pub struct PlanContext {
    /// The file of the user's own that the plan would write, if chosen.
    pub own_file_name: Option<String>,
    pub own_file_bytes: Option<i64>,
    pub drive: Option<PlanDrive>,
}

/// A plan that passed the validator, with everything said about it. All
/// of the text is written by the core.
#[derive(Debug, Clone)]
pub struct PlanPreview {
    /// The catalog entry the plan is for; `None` for a file of the
    /// user's own.
    pub catalog_id: Option<String>,
    pub mode: PlanMode,
    pub summary: String,
    /// Whether carrying the plan out erases the drive; `None` while that
    /// depends on the drive.
    pub erases_drive: Option<bool>,
    pub warnings: Vec<String>,
    /// What to do with the finished drive, in order.
    pub next_steps: Vec<String>,
}

/// Checks a plan and says what carrying it out would do. Changes nothing.
pub fn validate_plan(plan_json: String, context: PlanContext) -> Result<PlanPreview, ApiError> {
    let downloads = downloads()?;
    let parsed = plan::plan::parse(&plan_json, &downloads.catalog)?;
    let image = match &parsed.image {
        plan::Image::OwnFile => context.own_file_name.map(|name| plan::ImageFacts {
            name,
            bytes: context
                .own_file_bytes
                .and_then(|bytes| u64::try_from(bytes).ok()),
        }),
        plan::Image::Catalog(id) => downloads
            .store
            .list()
            .into_iter()
            .find(|stored| &stored.origin == id)
            .map(|stored| plan::ImageFacts {
                name: stored.file_name,
                bytes: Some(stored.bytes),
            }),
    };
    let drive = context.drive.map(|drive| plan::DriveFacts {
        name: drive.name,
        capacity_bytes: u64::try_from(drive.capacity_bytes).unwrap_or(0),
        layout: match (drive.multiboot_images, drive.multiboot_room_bytes) {
            (Some(images), Some(room)) => plan::DriveLayout::Multiboot {
                images: images as usize,
                loose: drive.multiboot_loose_images as usize,
                room_bytes: u64::try_from(room).unwrap_or(0),
            },
            _ if drive.multiboot_unmanaged => plan::DriveLayout::MultibootUnmanaged,
            _ => plan::DriveLayout::Plain,
        },
    });
    let validated = plan::validate(
        &plan_json,
        &downloads.catalog,
        &plan::Context { image, drive },
    )?;
    Ok(PlanPreview {
        catalog_id: match validated.plan.image {
            plan::Image::OwnFile => None,
            plan::Image::Catalog(id) => Some(id),
        },
        mode: validated.plan.mode.into(),
        summary: validated.summary,
        erases_drive: validated.erases_drive,
        warnings: validated.warnings,
        next_steps: validated.next_steps,
    })
}

/// The first question of the wizard: what the drive is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WizardGoal {
    Linux,
    Windows,
    Repair,
    OwnFile,
}

/// The catalog images that answer the wizard's second question for
/// `goal`. Empty for a file of the user's own.
pub fn wizard_images(goal: WizardGoal) -> Result<Vec<CatalogItem>, ApiError> {
    let downloads = downloads()?;
    let stored = downloads.store.list();
    let goal = match goal {
        WizardGoal::Linux => wizard::Goal::Linux,
        WizardGoal::Windows => wizard::Goal::Windows,
        WizardGoal::Repair => wizard::Goal::Repair,
        WizardGoal::OwnFile => wizard::Goal::OwnFile,
    };
    Ok(wizard::images(&downloads.catalog, goal)
        .into_iter()
        .map(|entry| downloads.item(entry, &stored))
        .collect())
}

/// One answer to the wizard's third question.
#[derive(Debug, Clone)]
pub struct WizardLayout {
    pub mode: PlanMode,
    /// Whether the image may be written this way.
    pub allowed: bool,
    pub title: String,
    /// What the answer means, or why it is not open for this image.
    pub detail: String,
}

/// The answers to the wizard's third question for a catalog entry, or for
/// a file of the user's own when `catalog_id` is `None`.
pub fn wizard_layouts(catalog_id: Option<String>) -> Result<Vec<WizardLayout>, ApiError> {
    let image = catalog_id.as_deref().unwrap_or(plan::OWN_FILE);
    Ok(wizard::layouts(&downloads()?.catalog, image)?
        .into_iter()
        .map(|layout| WizardLayout {
            mode: layout.mode.into(),
            allowed: layout.allowed,
            title: layout.title,
            detail: layout.detail,
        })
        .collect())
}

/// The plan for an image and a kind of drive, as `plan.json`. This is how
/// the wizard and the sentence on the home screen write their plans.
pub fn make_plan(catalog_id: Option<String>, mode: PlanMode) -> Result<String, ApiError> {
    let image = catalog_id.as_deref().unwrap_or(plan::OWN_FILE);
    Ok(wizard::plan_json(
        &downloads()?.catalog,
        image,
        mode.into(),
    )?)
}

/// What the laptop advisor knows about one maker's laptops. A field is
/// `None` when the maker's pages do not say.
#[derive(Debug, Clone)]
pub struct LaptopHit {
    pub maker: String,
    pub lines: Vec<String>,
    pub boot_menu: Option<String>,
    pub setup: Option<String>,
    pub secure_boot: Option<String>,
    pub tpm: Option<String>,
    pub notes: Vec<String>,
    /// The maker's pages this was taken from.
    pub sources: Vec<String>,
}

/// Searches the bundled laptop list, best match first. An empty query
/// lists everything.
pub fn advisor_search(query: String) -> Result<Vec<LaptopHit>, ApiError> {
    let advisor = ADVISOR.get().ok_or_else(|| {
        ApiError::new(
            "NOT_INITIALISED",
            "init_core has not been called",
            false,
            "Restart the app.",
        )
    })?;
    Ok(advisor
        .search(&query)
        .into_iter()
        .map(|laptop| LaptopHit {
            maker: laptop.maker.clone(),
            lines: laptop.lines.clone(),
            boot_menu: laptop.boot_menu.clone(),
            setup: laptop.setup.clone(),
            secure_boot: laptop.secure_boot.clone(),
            tpm: laptop.tpm.clone(),
            notes: laptop.notes.clone(),
            sources: laptop.sources.clone(),
        })
        .collect())
}

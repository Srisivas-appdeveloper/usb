//! Job states, events and typed errors.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Queued,
    /// Checking a downloaded file before it is used.
    VerifyingDownload,
    AwaitingConfirm,
    /// Reading every folder of a drive before anything on it is changed.
    CheckingDrive,
    Partitioning,
    Formatting,
    Writing,
    VerifyingWrite,
    Done,
    Failed,
    Cancelled,
}

impl JobState {
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            JobState::Done | JobState::Failed | JobState::Cancelled
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode {
    UnsupportedDevice,
    ImageInvalid,
    ImageTooLarge,
    ImageReadFailed,
    ImageChanged,
    DeviceChanged,
    ConfirmMismatch,
    NotAwaitingConfirm,
    UsbDetached,
    UsbWriteFailed,
    UsbWriteProtected,
    UsbReadFailed,
    VerifyFailed,
    VentoyArchiveInvalid,
    NotVentoy,
    VentoyGptUnsupported,
    VentoyConfigInvalid,
    FormatFailed,
    FilesystemError,
    VolumeDamaged,
    TooManyFolders,
    NoSpace,
    ImageNameInvalid,
    ImageExists,
    ImageNotFound,
    StateIo,
    Busy,
    JobNotFound,
}

impl ErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorCode::UnsupportedDevice => "UNSUPPORTED_DEVICE",
            ErrorCode::ImageInvalid => "IMAGE_INVALID",
            ErrorCode::ImageTooLarge => "IMAGE_TOO_LARGE",
            ErrorCode::ImageReadFailed => "IMAGE_READ_FAILED",
            ErrorCode::ImageChanged => "IMAGE_CHANGED",
            ErrorCode::DeviceChanged => "DEVICE_CHANGED",
            ErrorCode::ConfirmMismatch => "CONFIRM_MISMATCH",
            ErrorCode::NotAwaitingConfirm => "NOT_AWAITING_CONFIRM",
            ErrorCode::UsbDetached => "USB_DETACHED",
            ErrorCode::UsbWriteFailed => "USB_WRITE_FAILED",
            ErrorCode::UsbWriteProtected => "USB_WRITE_PROTECTED",
            ErrorCode::UsbReadFailed => "USB_READ_FAILED",
            ErrorCode::VerifyFailed => "VERIFY_FAILED",
            ErrorCode::VentoyArchiveInvalid => "VENTOY_ARCHIVE_INVALID",
            ErrorCode::NotVentoy => "NOT_VENTOY",
            ErrorCode::VentoyGptUnsupported => "VENTOY_GPT_UNSUPPORTED",
            ErrorCode::VentoyConfigInvalid => "VENTOY_CONFIG_INVALID",
            ErrorCode::FormatFailed => "FORMAT_FAILED",
            ErrorCode::FilesystemError => "FILESYSTEM_ERROR",
            ErrorCode::VolumeDamaged => "VOLUME_DAMAGED",
            ErrorCode::TooManyFolders => "TOO_MANY_FOLDERS",
            ErrorCode::NoSpace => "NO_SPACE",
            ErrorCode::ImageNameInvalid => "IMAGE_NAME_INVALID",
            ErrorCode::ImageExists => "IMAGE_EXISTS",
            ErrorCode::ImageNotFound => "IMAGE_NOT_FOUND",
            ErrorCode::StateIo => "STATE_IO",
            ErrorCode::Busy => "BUSY",
            ErrorCode::JobNotFound => "JOB_NOT_FOUND",
        }
    }

    /// Whether the same job can continue once the user has followed the
    /// hint, as opposed to having to start over.
    pub fn recoverable(self) -> bool {
        matches!(
            self,
            ErrorCode::UsbDetached
                | ErrorCode::UsbWriteFailed
                | ErrorCode::UsbReadFailed
                | ErrorCode::DeviceChanged
                | ErrorCode::ImageChanged
                | ErrorCode::ConfirmMismatch
        )
    }

    pub fn hint(self) -> &'static str {
        match self {
            ErrorCode::UnsupportedDevice => {
                "Use a removable USB flash drive of at most 512 GB with 512-byte sectors."
            }
            ErrorCode::ImageInvalid => {
                "Raw flashing needs a hybrid ISO or disk image, as published by Linux \
                 distributions. Windows ISOs cannot be written this way."
            }
            ErrorCode::ImageTooLarge => "Use a larger USB drive or a smaller image.",
            ErrorCode::ImageReadFailed => {
                "Make sure the image file is stored on this phone and still exists, then start again."
            }
            ErrorCode::ImageChanged => {
                "Select the same image file this job started with, or discard the job and start again."
            }
            ErrorCode::DeviceChanged => {
                "Connect the same USB drive this job started on, or discard the job and start again."
            }
            ErrorCode::ConfirmMismatch => {
                "Type the last 4 digits of the drive's capacity in bytes exactly as shown."
            }
            ErrorCode::NotAwaitingConfirm => "Wait until the job asks for confirmation.",
            ErrorCode::UsbDetached => "Reconnect the USB drive, then resume.",
            ErrorCode::UsbWriteFailed | ErrorCode::UsbReadFailed => {
                "Unplug the drive, plug it back in, then resume. If it keeps failing, try \
                 another cable, adapter or drive."
            }
            ErrorCode::UsbWriteProtected => {
                "Turn off the drive's write-protect switch, or use another drive."
            }
            ErrorCode::VerifyFailed => {
                "The drive did not store the data correctly. Flash it again; if verification \
                 fails again the drive is faulty or reports a false capacity."
            }
            ErrorCode::VentoyArchiveInvalid => {
                "Download the Ventoy archive again from ventoy.net or its GitHub releases page, \
                 and choose the file exactly as downloaded."
            }
            ErrorCode::NotVentoy => "Set this drive up as a multiboot drive first. That erases it.",
            ErrorCode::VentoyGptUnsupported => {
                "Manage this drive's images on a computer for now. To use it here it has to \
                 be set up again, which erases every image on it."
            }
            ErrorCode::VentoyConfigInvalid => {
                "BootPilot does not overwrite a settings file it cannot keep. Correct or \
                 remove ventoy/ventoy.json on the drive with a computer, then try again."
            }
            ErrorCode::FormatFailed => {
                "Unplug the drive, plug it back in and start again. If it keeps failing, the \
                 drive may be faulty."
            }
            ErrorCode::FilesystemError => {
                "Check the drive on a computer, or set it up again as a multiboot drive. \
                 Setting it up again erases it."
            }
            ErrorCode::VolumeDamaged => {
                "BootPilot writes nothing to a drive whose file system contradicts itself, \
                 because that could destroy files on it. Repair the drive on a computer \
                 (Windows: chkdsk /f, macOS: First Aid in Disk Utility, Linux: fsck.exfat), \
                 then try again."
            }
            ErrorCode::TooManyFolders => {
                "Before BootPilot changes anything on a drive it reads every folder on it, \
                 and this drive has more folders than it reads. Nothing was written. Add and \
                 delete this drive's images with a computer, or move folders off the drive \
                 and try again."
            }
            ErrorCode::NoSpace => "Delete an image from the drive, or use a larger drive.",
            ErrorCode::ImageNameInvalid => {
                "Rename the file so it has none of the characters \" * / : < > ? \\ | and does \
                 not end in a dot or a space."
            }
            ErrorCode::ImageExists => {
                "Delete the image of that name from the drive's BootPilot folder first, or rename \
                 the file."
            }
            ErrorCode::ImageNotFound => "Check the drive again to see what is on it now.",
            ErrorCode::StateIo => "Free up some storage on the phone and try again.",
            ErrorCode::Busy => "Wait for the current job to finish, or cancel it first.",
            ErrorCode::JobNotFound => "Start a new flash job.",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobError {
    pub code: ErrorCode,
    pub detail: String,
    pub recoverable: bool,
    pub hint: String,
}

impl JobError {
    pub fn new(code: ErrorCode, detail: impl Into<String>) -> Self {
        JobError {
            code,
            detail: detail.into(),
            recoverable: code.recoverable(),
            hint: code.hint().to_string(),
        }
    }

    /// The same error for a job that cannot be resumed: it is not
    /// recoverable, and `hint` says what starting again involves.
    pub fn for_restart(mut self, hint: &str) -> Self {
        if self.recoverable {
            self.recoverable = false;
            self.hint = hint.to_string();
        }
        self
    }
}

/// What the confirm-wipe screen must show. Every string is produced here in
/// Rust from facts read off the device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfirmPrompt {
    pub vendor: String,
    pub product: String,
    pub capacity_bytes: u64,
    /// Exact capacity with thousands separators, e.g. `30,752,636,928`.
    pub capacity_exact: String,
    /// Rounded capacity, e.g. `30.8 GB`.
    pub capacity_rounded: String,
    pub image_name: String,
    pub image_bytes: u64,
    pub warnings: Vec<String>,
    /// Non-zero when resuming: the bytes already known to be on the drive.
    pub resume_from_bytes: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct JobEvent {
    pub job_id: String,
    pub state: JobState,
    /// Progress of the current state, from 0.0 to 1.0.
    pub progress: f64,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub speed_bps: u64,
    pub eta_s: Option<u64>,
    pub message: Option<String>,
    pub confirm: Option<ConfirmPrompt>,
    pub error: Option<JobError>,
}

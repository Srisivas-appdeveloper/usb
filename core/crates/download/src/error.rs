//! Typed download failures, each with a hint the UI shows as-is.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCode {
    /// The request itself cannot be carried out.
    BadRequest,
    /// The server could not be reached, or the connection kept dropping.
    Network,
    /// No address serves the file.
    NotFound,
    /// The server refused; for a captured link this means it has expired.
    Refused,
    /// The server answered in a way that cannot be used.
    BadResponse,
    /// The file on the server is not the size the catalog says.
    SizeMismatch,
    /// The file on the server changed while it was being downloaded.
    FileChanged,
    /// The downloaded file does not have an accepted SHA-256.
    HashMismatch,
    /// Not enough free storage on the phone.
    StorageFull,
    /// Reading or writing the phone's storage failed.
    StorageIo,
    /// Stopped on request, with the partial file kept.
    Paused,
    /// Another download is running.
    Busy,
}

impl ErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorCode::BadRequest => "DOWNLOAD_BAD_REQUEST",
            ErrorCode::Network => "DOWNLOAD_NETWORK",
            ErrorCode::NotFound => "DOWNLOAD_NOT_FOUND",
            ErrorCode::Refused => "DOWNLOAD_REFUSED",
            ErrorCode::BadResponse => "DOWNLOAD_BAD_RESPONSE",
            ErrorCode::SizeMismatch => "DOWNLOAD_SIZE_MISMATCH",
            ErrorCode::FileChanged => "DOWNLOAD_FILE_CHANGED",
            ErrorCode::HashMismatch => "DOWNLOAD_HASH_MISMATCH",
            ErrorCode::StorageFull => "PHONE_STORAGE_FULL",
            ErrorCode::StorageIo => "PHONE_STORAGE_IO",
            ErrorCode::Paused => "DOWNLOAD_PAUSED",
            ErrorCode::Busy => "DOWNLOAD_BUSY",
        }
    }

    /// Whether starting the same download again continues it.
    pub fn recoverable(self) -> bool {
        matches!(self, ErrorCode::Network | ErrorCode::Paused)
    }

    pub fn hint(self) -> &'static str {
        match self {
            ErrorCode::BadRequest => "Update BootPilot; this entry cannot be downloaded as it is.",
            ErrorCode::Network => {
                "Check the internet connection, then start the download again. It continues \
                 where it stopped."
            }
            ErrorCode::NotFound => {
                "The file has moved or been replaced by a newer release. Update BootPilot, or \
                 download the image yourself and choose it as a file."
            }
            ErrorCode::Refused => {
                "The server refused the download. If this is a link from Microsoft's page, it \
                 has expired: get a new link there."
            }
            ErrorCode::BadResponse | ErrorCode::SizeMismatch => {
                "The server offers something other than the expected file. Try again later, \
                 or download the image yourself and choose it as a file."
            }
            ErrorCode::FileChanged => {
                "The file changed on the server while it was downloading. Start the download \
                 again from the beginning."
            }
            ErrorCode::HashMismatch => {
                "The downloaded file is not the expected one and has been deleted. Download it \
                 again; if it fails again, do not use this source."
            }
            ErrorCode::StorageFull => "Free up storage on the phone, then start again.",
            ErrorCode::StorageIo => {
                "Check that the phone has free storage and start again. If it keeps failing, \
                 restart the phone."
            }
            ErrorCode::Paused => "Start the download again to continue where it stopped.",
            ErrorCode::Busy => "Wait for the current download to finish, or cancel it first.",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadError {
    pub code: ErrorCode,
    pub detail: String,
    pub recoverable: bool,
    pub hint: String,
}

impl DownloadError {
    pub fn new(code: ErrorCode, detail: impl Into<String>) -> Self {
        DownloadError {
            code,
            detail: detail.into(),
            recoverable: code.recoverable(),
            hint: code.hint().to_string(),
        }
    }

    pub(crate) fn storage(doing: &str, error: &std::io::Error) -> Self {
        // ENOSPC: the phone ran out of room while writing.
        let code = if error.raw_os_error() == Some(28) {
            ErrorCode::StorageFull
        } else {
            ErrorCode::StorageIo
        };
        DownloadError::new(code, format!("{doing}: {error}"))
    }
}

impl std::fmt::Display for DownloadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code.as_str(), self.detail)
    }
}

impl std::error::Error for DownloadError {}

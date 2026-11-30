//! The functions the Kotlin services call directly, so they can keep their
//! notifications current and stop themselves even when no Flutter UI is
//! attached.

use std::ffi::c_void;

use bootpilot_jobs::JobState;

use bootpilot_download::State;

use crate::api::{latest_core_event, latest_download_event, pause_downloads};

/// `FlashService.nativeJobStatus()`.
///
/// Returns `-1` when no job has been started in this process. Otherwise the
/// value is `phase * 10_000 + permille`, where `permille` is the progress of
/// the phase from 0 to 1000 and `phase` is:
/// 0 queued, 1 awaiting confirmation, 2 writing, 3 verifying, 4 done,
/// 5 failed, 6 cancelled.
#[no_mangle]
pub extern "system" fn Java_org_bootpilot_app_FlashService_nativeJobStatus(
    _env: *mut c_void,
    _this: *mut c_void,
) -> i64 {
    let Some(event) = latest_core_event() else {
        return -1;
    };
    let phase = match event.state {
        // The service shows two kinds of screen before the result: waiting
        // (nothing written yet) and working. The steps that prepare a drive
        // count as working.
        JobState::Queued | JobState::VerifyingDownload | JobState::CheckingDrive => 0,
        JobState::AwaitingConfirm => 1,
        JobState::Partitioning | JobState::Formatting | JobState::Writing => 2,
        JobState::VerifyingWrite => 3,
        JobState::Done => 4,
        JobState::Failed => 5,
        JobState::Cancelled => 6,
    };
    let permille = (event.progress.clamp(0.0, 1.0) * 1000.0).round() as i64;
    phase * 10_000 + permille
}

/// `DownloadKeeper.nativeDownloadStatus()`.
///
/// Returns `-1` when no download has been started in this process.
/// Otherwise the value is `phase * 10_000 + permille`, where `permille` is
/// the progress of the phase from 0 to 1000 and `phase` is:
/// 0 starting, 1 downloading, 2 verifying, 3 done, 4 failed, 5 cancelled.
#[no_mangle]
pub extern "system" fn Java_org_bootpilot_app_DownloadKeeper_nativeDownloadStatus(
    _env: *mut c_void,
    _this: *mut c_void,
) -> i64 {
    let Some(event) = latest_download_event() else {
        return -1;
    };
    let phase = match event.state {
        State::Starting => 0,
        State::Downloading => 1,
        State::Verifying => 2,
        State::Done => 3,
        State::Failed => 4,
        State::Cancelled => 5,
    };
    let permille = if event.bytes_total == 0 {
        0
    } else {
        (event.bytes_done.min(event.bytes_total) * 1000 / event.bytes_total) as i64
    };
    phase * 10_000 + permille
}

/// `DownloadKeeper.nativePauseDownloads()`: the system is taking the
/// network or the running time away. What was fetched is kept.
#[no_mangle]
pub extern "system" fn Java_org_bootpilot_app_DownloadKeeper_nativePauseDownloads(
    _env: *mut c_void,
    _this: *mut c_void,
) {
    pause_downloads();
}

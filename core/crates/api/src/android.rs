//! The one function the Kotlin foreground service calls directly, so it can
//! keep its notification current and stop itself even when no Flutter UI is
//! attached.

use std::ffi::c_void;

use bootpilot_jobs::JobState;

use crate::api::latest_core_event;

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
        JobState::Queued | JobState::VerifyingDownload => 0,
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

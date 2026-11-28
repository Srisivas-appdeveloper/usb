//! Cancellation and the confirm-wipe gate.
//!
//! A job cannot start writing until [`JobControl::confirm`] has accepted the
//! digits typed by the user. The comparison happens here, not in the UI.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};

use crate::types::{ErrorCode, JobError};

/// The digits the user must type: the last four of the drive's exact
/// capacity in bytes.
pub fn confirmation_code(capacity_bytes: u64) -> String {
    format!("{:04}", capacity_bytes % 10_000)
}

enum Gate {
    Closed,
    Awaiting { expected: String },
    Confirmed,
}

pub struct JobControl {
    cancelled: AtomicBool,
    gate: Mutex<Gate>,
    changed: Condvar,
}

impl Default for JobControl {
    fn default() -> Self {
        JobControl {
            cancelled: AtomicBool::new(false),
            gate: Mutex::new(Gate::Closed),
            changed: Condvar::new(),
        }
    }
}

impl JobControl {
    pub fn cancel(&self) {
        // Taking the lock orders this against a waiter that has checked the
        // flag but not yet started waiting.
        let _gate = self.gate.lock().unwrap();
        self.cancelled.store(true, Ordering::SeqCst);
        self.changed.notify_all();
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// Checks the digits typed on the confirm-wipe screen and, if they
    /// match, lets the waiting job proceed.
    pub fn confirm(&self, typed: &str) -> Result<(), JobError> {
        let mut gate = self.gate.lock().unwrap();
        match &*gate {
            Gate::Awaiting { expected } if typed.trim() == expected => {
                *gate = Gate::Confirmed;
                self.changed.notify_all();
                Ok(())
            }
            Gate::Awaiting { .. } => Err(JobError::new(
                ErrorCode::ConfirmMismatch,
                "the digits typed do not match the drive's capacity",
            )),
            Gate::Closed | Gate::Confirmed => Err(JobError::new(
                ErrorCode::NotAwaitingConfirm,
                "the job is not waiting for confirmation",
            )),
        }
    }

    /// Starts accepting confirmations for `expected`. Called before the
    /// awaiting-confirm event is emitted so a fast reply is never lost.
    pub(crate) fn open_gate(&self, expected: String) {
        *self.gate.lock().unwrap() = Gate::Awaiting { expected };
    }

    /// Blocks until the user confirms (`true`) or cancels (`false`).
    pub(crate) fn wait_for_confirmation(&self) -> bool {
        let mut gate = self.gate.lock().unwrap();
        loop {
            if self.is_cancelled() {
                *gate = Gate::Closed;
                return false;
            }
            if matches!(*gate, Gate::Confirmed) {
                *gate = Gate::Closed;
                return true;
            }
            gate = self.changed.wait(gate).unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::thread;

    #[test]
    fn code_is_the_last_four_digits_zero_padded() {
        assert_eq!(confirmation_code(30_752_636_928), "6928");
        assert_eq!(confirmation_code(8_000_000_512), "0512");
        assert_eq!(confirmation_code(4_000_000_000), "0000");
    }

    #[test]
    fn confirmation_is_rejected_unless_the_gate_is_open_and_digits_match() {
        let control = JobControl::default();
        assert_eq!(
            control.confirm("6928").unwrap_err().code,
            ErrorCode::NotAwaitingConfirm
        );
        control.open_gate("6928".into());
        assert_eq!(
            control.confirm("6929").unwrap_err().code,
            ErrorCode::ConfirmMismatch
        );
        assert_eq!(
            control.confirm("").unwrap_err().code,
            ErrorCode::ConfirmMismatch
        );
        control.confirm(" 6928 ").unwrap();
        assert!(control.wait_for_confirmation());
        assert_eq!(
            control.confirm("6928").unwrap_err().code,
            ErrorCode::NotAwaitingConfirm
        );
    }

    #[test]
    fn cancel_releases_a_waiting_job() {
        let control = Arc::new(JobControl::default());
        control.open_gate("1234".into());
        let waiter = {
            let control = Arc::clone(&control);
            thread::spawn(move || control.wait_for_confirmation())
        };
        control.cancel();
        assert!(!waiter.join().unwrap());
    }
}

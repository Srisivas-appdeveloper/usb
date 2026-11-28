//! The on-disk record of the current job, so an interrupted flash can be
//! resumed after a replug or after the app was killed.

use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use bootpilot_usbio::DeviceFacts;
use serde::{Deserialize, Serialize};

use crate::types::{ErrorCode, JobError, JobState};

const SCHEMA_VERSION: u32 = 1;
const FILE_NAME: &str = "flash-job.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceIdentity {
    pub vendor: String,
    pub product: String,
    pub capacity_bytes: u64,
}

impl DeviceIdentity {
    pub fn of(facts: &DeviceFacts) -> Self {
        DeviceIdentity {
            vendor: facts.vendor.clone(),
            product: facts.product.clone(),
            capacity_bytes: facts.capacity_bytes(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PersistedJob {
    pub schema_version: u32,
    pub job_id: String,
    pub image_name: String,
    pub image_len: u64,
    /// SHA-256 of the first mebibyte of the image, to recognise the same
    /// file on resume.
    pub image_head_sha256: String,
    pub device: DeviceIdentity,
    /// Bytes from the start of the image that were written and flushed.
    pub durable_bytes: u64,
    pub state: JobState,
    pub error: Option<JobError>,
}

impl PersistedJob {
    pub fn new(
        job_id: String,
        image_name: String,
        image_len: u64,
        image_head_sha256: String,
        device: DeviceIdentity,
    ) -> Self {
        PersistedJob {
            schema_version: SCHEMA_VERSION,
            job_id,
            image_name,
            image_len,
            image_head_sha256,
            device,
            durable_bytes: 0,
            state: JobState::AwaitingConfirm,
            error: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct StateStore {
    path: PathBuf,
}

impl StateStore {
    pub fn new(dir: &Path) -> Self {
        StateStore {
            path: dir.join(FILE_NAME),
        }
    }

    pub fn load(&self) -> Result<Option<PersistedJob>, JobError> {
        let text = match fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(self.error("read", error)),
        };
        let job: PersistedJob =
            serde_json::from_str(&text).map_err(|error| self.error("parse", error))?;
        if job.schema_version != SCHEMA_VERSION {
            return Err(JobError::new(
                ErrorCode::StateIo,
                format!(
                    "{} has unsupported schema version {}",
                    self.path.display(),
                    job.schema_version
                ),
            ));
        }
        Ok(Some(job))
    }

    /// Replaces the record atomically: a crash leaves either the old or the
    /// new version, never a torn file.
    pub fn save(&self, job: &PersistedJob) -> Result<(), JobError> {
        let text =
            serde_json::to_string_pretty(job).map_err(|error| self.error("encode", error))?;
        let temporary = self.path.with_extension("json.tmp");
        let write = || -> std::io::Result<()> {
            if let Some(parent) = self.path.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut file = File::create(&temporary)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            fs::rename(&temporary, &self.path)
        };
        write().map_err(|error| self.error("write", error))
    }

    pub fn clear(&self) -> Result<(), JobError> {
        match fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(error) => Err(self.error("remove", error)),
        }
    }

    fn error(&self, action: &str, error: impl std::fmt::Display) -> JobError {
        JobError::new(
            ErrorCode::StateIo,
            format!("cannot {action} {}: {error}", self.path.display()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> PersistedJob {
        PersistedJob::new(
            "j_1".into(),
            "ubuntu.iso".into(),
            6_200_000_000,
            "ab".repeat(32),
            DeviceIdentity {
                vendor: "SanDisk".into(),
                product: "Ultra".into(),
                capacity_bytes: 30_752_636_928,
            },
        )
    }

    #[test]
    fn record_round_trips_and_clears() {
        let dir = tempfile::tempdir().unwrap();
        let store = StateStore::new(&dir.path().join("nested"));
        assert_eq!(store.load().unwrap(), None);

        let mut job = sample();
        job.durable_bytes = 64 << 20;
        job.state = JobState::Failed;
        job.error = Some(JobError::new(ErrorCode::UsbDetached, "gone"));
        store.save(&job).unwrap();
        assert_eq!(store.load().unwrap(), Some(job));

        store.clear().unwrap();
        store.clear().unwrap();
        assert_eq!(store.load().unwrap(), None);
    }

    #[test]
    fn corrupt_or_foreign_records_are_reported_not_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let store = StateStore::new(dir.path());
        fs::write(dir.path().join(FILE_NAME), "{ not json").unwrap();
        assert_eq!(store.load().unwrap_err().code, ErrorCode::StateIo);

        let mut job = sample();
        job.schema_version = 99;
        fs::write(
            dir.path().join(FILE_NAME),
            serde_json::to_string(&job).unwrap(),
        )
        .unwrap();
        assert_eq!(store.load().unwrap_err().code, ErrorCode::StateIo);
    }

    #[test]
    fn states_and_codes_serialise_in_their_documented_spelling() {
        let mut job = sample();
        job.state = JobState::VerifyingWrite;
        job.error = Some(JobError::new(ErrorCode::UsbWriteFailed, "chunk 812"));
        let text = serde_json::to_string(&job).unwrap();
        assert!(text.contains("\"verifying_write\""));
        assert!(text.contains("\"USB_WRITE_FAILED\""));
        assert_eq!(ErrorCode::UsbWriteFailed.as_str(), "USB_WRITE_FAILED");
    }
}

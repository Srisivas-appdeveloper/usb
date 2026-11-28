//! Owns the single flash job that may run at a time and fans its events out
//! to listeners.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use bootpilot_usbio::BlockDevice;

use crate::control::JobControl;
use crate::flash::{self, EventSink, FlashJob, ImageSource};
use crate::multiboot::{self, MultibootJob, VentoySource};
use crate::state::{PersistedJob, StateStore};
use crate::types::{ErrorCode, JobError, JobEvent};

pub type Listener = Box<dyn Fn(&JobEvent) + Send>;

fn new_job_id() -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis());
    format!("j_{millis:x}")
}

#[derive(Default)]
struct Hub {
    last: Option<JobEvent>,
    listeners: Vec<Listener>,
}

struct Active {
    job_id: String,
    control: Arc<JobControl>,
    hub: Arc<Mutex<Hub>>,
}

impl Active {
    fn is_running(&self) -> bool {
        self.hub
            .lock()
            .unwrap()
            .last
            .as_ref()
            .is_none_or(|event| !event.state.is_terminal())
    }
}

pub struct JobManager {
    store: StateStore,
    active: Mutex<Option<Active>>,
}

impl JobManager {
    /// `state_dir` is where the resumable job record lives.
    pub fn new(state_dir: &Path) -> Self {
        JobManager {
            store: StateStore::new(state_dir),
            active: Mutex::new(None),
        }
    }

    /// Starts flashing `image` to `device`. Any interrupted job on record is
    /// discarded. Returns the new job's id.
    pub fn start(
        &self,
        device: Box<dyn BlockDevice>,
        image: Box<dyn ImageSource>,
        image_name: String,
    ) -> Result<String, JobError> {
        let job_id = new_job_id();
        let store = self.store.clone();
        self.launch(job_id.clone(), move |control, emit| {
            let job = FlashJob::new(job_id, image_name, None, store, control, emit);
            flash::run(job, device, image);
        })
    }

    /// Continues the interrupted job on record with a freshly opened device
    /// and image. The job asks for confirmation again before writing.
    pub fn resume(
        &self,
        device: Box<dyn BlockDevice>,
        image: Box<dyn ImageSource>,
    ) -> Result<String, JobError> {
        let record = self.store.load()?.ok_or_else(|| {
            JobError::new(
                ErrorCode::JobNotFound,
                "there is no interrupted job to resume",
            )
        })?;
        let job_id = record.job_id.clone();
        let store = self.store.clone();
        self.launch(job_id.clone(), move |control, emit| {
            let image_name = record.image_name.clone();
            let job = FlashJob::new(job_id, image_name, Some(record), store, control, emit);
            flash::run(job, device, image);
        })
    }

    /// Starts a multiboot job: with `setup`, erase the drive, make it a
    /// Ventoy drive and copy `image` onto it; without, add `image` to a
    /// drive that already is one.
    pub fn start_multiboot(
        &self,
        device: Box<dyn BlockDevice>,
        image: Box<dyn ImageSource>,
        image_name: String,
        setup: Option<VentoySource>,
    ) -> Result<String, JobError> {
        let job_id = new_job_id();
        self.launch(job_id.clone(), move |control, emit| {
            let job = MultibootJob::new(job_id, image_name, setup, control, emit);
            multiboot::run(job, device, image);
        })
    }

    /// Runs `job` on its own thread as the one active job.
    fn launch(
        &self,
        job_id: String,
        job: impl FnOnce(Arc<JobControl>, EventSink) + Send + 'static,
    ) -> Result<String, JobError> {
        let mut active = self.active.lock().unwrap();
        if let Some(current) = active.as_ref().filter(|current| current.is_running()) {
            return Err(JobError::new(
                ErrorCode::Busy,
                format!("job {} is still running", current.job_id),
            ));
        }

        let control = Arc::new(JobControl::default());
        let hub = Arc::new(Mutex::new(Hub::default()));
        let emit: EventSink = {
            let hub = Arc::clone(&hub);
            Arc::new(move |event: JobEvent| {
                let mut hub = hub.lock().unwrap();
                for listener in &hub.listeners {
                    listener(&event);
                }
                hub.last = Some(event);
            })
        };
        let job_control = Arc::clone(&control);
        thread::spawn(move || job(job_control, emit));

        *active = Some(Active {
            job_id: job_id.clone(),
            control,
            hub,
        });
        Ok(job_id)
    }

    /// Delivers the job's latest event to `listener` at once, then every
    /// later event. Used both for the first subscription and for a UI that
    /// reattaches to a job already in flight.
    pub fn subscribe(&self, job_id: &str, listener: Listener) -> Result<(), JobError> {
        self.with_job(job_id, |job| {
            let mut hub = job.hub.lock().unwrap();
            if let Some(last) = &hub.last {
                listener(last);
            }
            hub.listeners.push(listener);
            Ok(())
        })
    }

    pub fn confirm(&self, job_id: &str, typed: &str) -> Result<(), JobError> {
        self.with_job(job_id, |job| job.control.confirm(typed))
    }

    pub fn cancel(&self, job_id: &str) -> Result<(), JobError> {
        self.with_job(job_id, |job| {
            job.control.cancel();
            Ok(())
        })
    }

    /// The latest event of the most recent job started in this process,
    /// whether it is still running or has ended.
    pub fn latest(&self) -> Option<JobEvent> {
        let active = self.active.lock().unwrap();
        let last = active.as_ref()?.hub.lock().unwrap().last.clone();
        last
    }

    /// The interrupted job waiting to be resumed, if any. A job that is
    /// currently running is not reported here.
    pub fn interrupted(&self) -> Result<Option<PersistedJob>, JobError> {
        let active = self.active.lock().unwrap();
        if active.as_ref().is_some_and(|current| current.is_running()) {
            return Ok(None);
        }
        self.store.load()
    }

    /// Forgets the interrupted job on record.
    pub fn discard_interrupted(&self) -> Result<(), JobError> {
        let active = self.active.lock().unwrap();
        if let Some(current) = active.as_ref().filter(|current| current.is_running()) {
            return Err(JobError::new(
                ErrorCode::Busy,
                format!("job {} is still running", current.job_id),
            ));
        }
        self.store.clear()
    }

    fn with_job<T>(
        &self,
        job_id: &str,
        action: impl FnOnce(&Active) -> Result<T, JobError>,
    ) -> Result<T, JobError> {
        let active = self.active.lock().unwrap();
        match active.as_ref().filter(|current| current.job_id == job_id) {
            Some(job) => action(job),
            None => Err(JobError::new(
                ErrorCode::JobNotFound,
                format!("no job with id {job_id}"),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::sync::mpsc;
    use std::time::Duration;

    use bootpilot_disk::EmulatedBlockDevice;
    use bootpilot_usbio::DeviceFacts;

    use crate::control::confirmation_code;
    use crate::types::JobState;

    const TIMEOUT: Duration = Duration::from_secs(30);

    fn facts() -> DeviceFacts {
        DeviceFacts {
            vendor: "Emulated".into(),
            product: "Stick".into(),
            block_size: 512,
            block_count: 16 * 2048,
            removable: true,
        }
    }

    fn image() -> Vec<u8> {
        let mut data = vec![0x5Au8; 3 << 20];
        data[510] = 0x55;
        data[511] = 0xAA;
        data
    }

    struct Fixture {
        dir: tempfile::TempDir,
        manager: JobManager,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let manager = JobManager::new(dir.path());
            Fixture { dir, manager }
        }

        fn device(&self) -> Box<dyn BlockDevice> {
            let path = self.dir.path().join("stick.img");
            let device = if path.exists() {
                EmulatedBlockDevice::open(&path, facts())
            } else {
                EmulatedBlockDevice::create(&path, facts())
            };
            Box::new(device.unwrap())
        }

        fn start(&self) -> (String, mpsc::Receiver<JobEvent>) {
            let job_id = self
                .manager
                .start(
                    self.device(),
                    Box::new(Cursor::new(image())),
                    "test.iso".into(),
                )
                .unwrap();
            (job_id.clone(), self.listen(&job_id))
        }

        fn listen(&self, job_id: &str) -> mpsc::Receiver<JobEvent> {
            let (sender, receiver) = mpsc::channel();
            self.manager
                .subscribe(
                    job_id,
                    Box::new(move |event| {
                        let _ = sender.send(event.clone());
                    }),
                )
                .unwrap();
            receiver
        }
    }

    fn wait_for(events: &mpsc::Receiver<JobEvent>, state: JobState) -> JobEvent {
        loop {
            let event = events.recv_timeout(TIMEOUT).expect("job reaches the state");
            if event.state == state {
                return event;
            }
            assert!(!event.state.is_terminal(), "job ended early: {event:?}");
        }
    }

    #[test]
    fn job_waits_for_confirmation_then_runs_to_done() {
        let fixture = Fixture::new();
        let (job_id, events) = fixture.start();

        let prompt = wait_for(&events, JobState::AwaitingConfirm)
            .confirm
            .unwrap();
        assert_eq!(
            fixture.manager.latest().unwrap().state,
            JobState::AwaitingConfirm
        );
        assert_eq!(fixture.manager.interrupted().unwrap(), None);
        assert_eq!(
            fixture.manager.confirm(&job_id, "nope").unwrap_err().code,
            ErrorCode::ConfirmMismatch
        );

        fixture
            .manager
            .confirm(&job_id, &confirmation_code(prompt.capacity_bytes))
            .unwrap();
        wait_for(&events, JobState::Done);
        assert_eq!(fixture.manager.latest().unwrap().state, JobState::Done);
        assert_eq!(fixture.manager.interrupted().unwrap(), None);
    }

    #[test]
    fn only_one_job_runs_at_a_time() {
        let fixture = Fixture::new();
        let (job_id, events) = fixture.start();
        wait_for(&events, JobState::AwaitingConfirm);

        let second = fixture.manager.start(
            fixture.device(),
            Box::new(Cursor::new(image())),
            "other.iso".into(),
        );
        assert_eq!(second.unwrap_err().code, ErrorCode::Busy);
        assert_eq!(
            fixture.manager.discard_interrupted().unwrap_err().code,
            ErrorCode::Busy
        );

        fixture.manager.cancel(&job_id).unwrap();
        wait_for(&events, JobState::Cancelled);
        fixture.start();
    }

    #[test]
    fn late_subscribers_receive_the_latest_event() {
        let fixture = Fixture::new();
        let (job_id, events) = fixture.start();
        wait_for(&events, JobState::AwaitingConfirm);

        let late = fixture.listen(&job_id);
        let first = late.recv_timeout(TIMEOUT).unwrap();
        assert_eq!(first.state, JobState::AwaitingConfirm);
        assert!(first.confirm.is_some());

        fixture.manager.cancel(&job_id).unwrap();
        wait_for(&late, JobState::Cancelled);
    }

    #[test]
    fn unknown_job_ids_are_rejected() {
        let fixture = Fixture::new();
        assert_eq!(fixture.manager.latest(), None);
        for result in [
            fixture.manager.confirm("j_missing", "0000"),
            fixture.manager.cancel("j_missing"),
            fixture.manager.subscribe("j_missing", Box::new(|_| {})),
        ] {
            assert_eq!(result.unwrap_err().code, ErrorCode::JobNotFound);
        }
        let resumed = fixture
            .manager
            .resume(fixture.device(), Box::new(Cursor::new(image())));
        assert_eq!(resumed.unwrap_err().code, ErrorCode::JobNotFound);
    }

    #[test]
    fn interrupted_job_survives_a_restart_and_resumes_under_its_id() {
        let fixture = Fixture::new();
        let (job_id, events) = fixture.start();
        let prompt = wait_for(&events, JobState::AwaitingConfirm)
            .confirm
            .unwrap();
        fixture.manager.cancel(&job_id).unwrap();
        wait_for(&events, JobState::Cancelled);

        // Stand in for a job the app was killed during: its record is still
        // on disk when a new process starts.
        let mut record = PersistedJob::new(
            "j_killed".into(),
            "test.iso".into(),
            image().len() as u64,
            {
                use sha2::{Digest, Sha256};
                Sha256::digest(&image()[..1 << 20])
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect()
            },
            crate::state::DeviceIdentity::of(&facts()),
        );
        record.state = JobState::Writing;
        StateStore::new(fixture.dir.path()).save(&record).unwrap();

        let restarted = JobManager::new(fixture.dir.path());
        assert_eq!(restarted.interrupted().unwrap(), Some(record));

        let resumed_id = restarted
            .resume(fixture.device(), Box::new(Cursor::new(image())))
            .unwrap();
        assert_eq!(resumed_id, "j_killed");
        let (sender, resumed_events) = mpsc::channel();
        restarted
            .subscribe(&resumed_id, Box::new(move |e| drop(sender.send(e.clone()))))
            .unwrap();
        wait_for(&resumed_events, JobState::AwaitingConfirm);
        restarted
            .confirm(&resumed_id, &confirmation_code(prompt.capacity_bytes))
            .unwrap();
        wait_for(&resumed_events, JobState::Done);
        assert_eq!(restarted.interrupted().unwrap(), None);

        restarted.discard_interrupted().unwrap();
    }
}

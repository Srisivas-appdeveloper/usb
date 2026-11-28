//! Runs downloads in the background, one at a time, and lets any number of
//! listeners follow the one in progress.

use std::sync::{Arc, Mutex};
use std::thread;

use crate::error::{DownloadError, ErrorCode};
use crate::{run, Control, Event, EventSink, Options, Request, State};

type Listener = Box<dyn Fn(&Event) + Send>;

#[derive(Default)]
struct Inner {
    /// The id and control of the download that is running.
    running: Option<(String, Arc<Control>)>,
    /// The id and latest event of the most recent download.
    latest: Option<(String, Event)>,
    listeners: Vec<(String, Listener)>,
}

pub struct Manager {
    options: Options,
    inner: Arc<Mutex<Inner>>,
}

impl Manager {
    pub fn new(options: Options) -> Self {
        Manager {
            options,
            inner: Arc::default(),
        }
    }

    /// Starts a download in a thread of its own. `on_done` runs when the
    /// file has been verified and is in place, before listeners hear of it.
    pub fn start(
        &self,
        id: &str,
        request: Request,
        on_done: impl FnOnce() + Send + 'static,
    ) -> Result<(), DownloadError> {
        let control = Arc::new(Control::default());
        {
            let mut inner = self.inner.lock().unwrap();
            if inner.running.is_some() {
                return Err(DownloadError::new(
                    ErrorCode::Busy,
                    "another download is still running",
                ));
            }
            inner.running = Some((id.to_string(), Arc::clone(&control)));
            inner.latest = None;
        }

        let on_done = Mutex::new(Some(on_done));
        let emit: EventSink = {
            let inner = Arc::clone(&self.inner);
            let id = id.to_string();
            Arc::new(move |event: Event| {
                if event.state == State::Done {
                    if let Some(on_done) = on_done.lock().unwrap().take() {
                        on_done();
                    }
                }
                let mut inner = inner.lock().unwrap();
                if event.state.is_terminal() {
                    inner.running = None;
                }
                for (listening_to, listener) in &inner.listeners {
                    if *listening_to == id {
                        listener(&event);
                    }
                }
                if event.state.is_terminal() {
                    inner
                        .listeners
                        .retain(|(listening_to, _)| *listening_to != id);
                }
                inner.latest = Some((id.clone(), event));
            })
        };
        let options = self.options.clone();
        thread::spawn(move || run(&request, &control, &emit, &options));
        Ok(())
    }

    /// Sends the events of download `id` to `listener`, starting with its
    /// latest one. A download that has ended sends only that last event.
    pub fn subscribe(&self, id: &str, listener: Listener) {
        let mut inner = self.inner.lock().unwrap();
        let latest = inner
            .latest
            .as_ref()
            .filter(|(latest_id, _)| latest_id == id);
        if let Some((_, event)) = latest {
            listener(event);
            if event.state.is_terminal() {
                return;
            }
        }
        if inner
            .running
            .as_ref()
            .is_some_and(|(running, _)| running == id)
        {
            inner.listeners.push((id.to_string(), listener));
        }
    }

    /// The id and latest event of the most recent download.
    pub fn latest(&self) -> Option<(String, Event)> {
        self.inner.lock().unwrap().latest.clone()
    }

    /// Stops download `id` and deletes what it fetched.
    pub fn cancel(&self, id: &str) {
        let inner = self.inner.lock().unwrap();
        if let Some((_, control)) = inner.running.as_ref().filter(|(running, _)| running == id) {
            control.cancel();
        }
    }

    /// Stops whatever is running but keeps what was fetched, for when the
    /// system takes the network or the running time away.
    pub fn pause(&self) {
        if let Some((_, control)) = &self.inner.lock().unwrap().running {
            control.pause();
        }
    }
}

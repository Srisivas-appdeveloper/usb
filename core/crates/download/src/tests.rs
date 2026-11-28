//! Downloads against a local server that can be made to misbehave.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::engine::ensure_room;
use crate::meta::Meta;
use crate::test_server::Server;
use crate::{partial_paths, run, Control, ErrorCode, Event, EventSink, Options, Request, State};

const MIB: usize = 1 << 20;

fn pattern(len: usize, seed: u32) -> Vec<u8> {
    let mut state = seed | 1;
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        })
        .collect()
}

fn sha256(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn options() -> Options {
    Options {
        attempts: 3,
        retry_delay: Duration::from_millis(10),
        read_timeout: Duration::from_secs(5),
        allow_http: true,
        ..Options::default()
    }
}

/// One file on a test server and a folder to download it into.
struct Bench {
    dir: tempfile::TempDir,
    data: Vec<u8>,
    server: Server,
    events: Arc<Mutex<Vec<Event>>>,
}

impl Bench {
    fn new(len: usize) -> Self {
        let data = pattern(len, 0x1234_5678);
        Bench {
            dir: tempfile::tempdir().unwrap(),
            server: Server::start(data.clone()),
            data,
            events: Arc::default(),
        }
    }

    fn dest(&self) -> PathBuf {
        self.dir.path().join("image.iso")
    }

    fn request(&self) -> Request {
        Request {
            urls: vec![self.server.url("image.iso")],
            dest: self.dest(),
            accepted_sha256: vec![sha256(&self.data)],
            size: Some(self.data.len() as u64),
        }
    }

    fn sink(&self) -> EventSink {
        let events = Arc::clone(&self.events);
        Arc::new(move |event| events.lock().unwrap().push(event))
    }

    fn run(&self, request: &Request) -> State {
        self.events.lock().unwrap().clear();
        run(request, &Control::default(), &self.sink(), &options())
    }

    fn last(&self) -> Event {
        self.events.lock().unwrap().last().unwrap().clone()
    }

    fn error_code(&self) -> ErrorCode {
        self.last().error.expect("the download failed").code
    }

    fn messages(&self) -> Vec<String> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|event| event.message.clone())
            .collect()
    }

    fn leftovers(&self) -> (bool, bool) {
        let (part, meta) = partial_paths(&self.dest());
        (part.exists(), meta.exists())
    }
}

#[test]
fn a_file_is_fetched_in_four_ranges_and_verified() {
    let bench = Bench::new(9 * MIB + 321);
    assert_eq!(bench.run(&bench.request()), State::Done);

    assert!(fs::read(bench.dest()).unwrap() == bench.data);
    assert_eq!(bench.leftovers(), (false, false));
    assert_eq!(
        bench.last().message.unwrap(),
        format!("Downloaded and verified. SHA-256: {}", sha256(&bench.data))
    );
    // One request to ask about the file, then one per range.
    let requests = bench.server.behaviour.requests.lock().unwrap().clone();
    assert_eq!(requests[0].as_deref(), Some("bytes=0-0"));
    assert_eq!(requests.len(), 5);
    let states: Vec<State> = {
        let mut states: Vec<State> = bench
            .events
            .lock()
            .unwrap()
            .iter()
            .map(|e| e.state)
            .collect();
        states.dedup();
        states
    };
    assert_eq!(
        states,
        [
            State::Starting,
            State::Downloading,
            State::Verifying,
            State::Done
        ]
    );
}

#[test]
fn connections_that_drop_now_and_then_are_picked_up_where_they_broke() {
    let bench = Bench::new(6 * MIB);
    // The next six connections each break after 300 KiB.
    bench.server.drop_connections(300 * 1024, 6);
    assert_eq!(bench.run(&bench.request()), State::Done);
    assert!(fs::read(bench.dest()).unwrap() == bench.data);
    assert!(bench.server.request_count() > 5);
}

#[test]
fn a_network_that_stays_down_fails_and_the_next_run_continues() {
    let bench = Bench::new(8 * MIB);
    // The network goes down after two mebibytes and stays down.
    bench.server.go_down_after(2 * MIB as u64);
    assert_eq!(bench.run(&bench.request()), State::Failed);
    let error = bench.last().error.unwrap();
    assert_eq!(error.code, ErrorCode::Network);
    assert!(error.recoverable);
    assert_eq!(bench.leftovers(), (true, true));
    assert!(!bench.dest().exists());

    let (_, meta_path) = partial_paths(&bench.dest());
    let kept = Meta::load(&meta_path).unwrap().bytes_done();
    assert!(
        (MIB as u64..=2 * MIB as u64).contains(&kept),
        "what was received is kept: {kept}"
    );

    // The network is back: only the missing bytes are asked for.
    bench.server.come_back();
    bench.server.behaviour.requests.lock().unwrap().clear();
    assert_eq!(bench.run(&bench.request()), State::Done);
    assert!(fs::read(bench.dest()).unwrap() == bench.data);
    assert!(bench
        .messages()
        .contains(&"Continuing the earlier download.".to_string()));
    let asked: u64 = bench.server.behaviour.requests.lock().unwrap()[1..]
        .iter()
        .map(|range| {
            let (first, last) = range
                .as_deref()
                .and_then(|range| range.strip_prefix("bytes="))
                .and_then(|range| range.split_once('-'))
                .unwrap();
            last.parse::<u64>().unwrap() - first.parse::<u64>().unwrap() + 1
        })
        .sum();
    assert_eq!(asked, 8 * MIB as u64 - kept, "only the missing bytes");
}

#[test]
fn pausing_keeps_the_partial_file_and_cancelling_deletes_it() {
    for cancel in [false, true] {
        let bench = Bench::new(8 * MIB);
        bench.server.behaviour.delay_ms.store(5, Ordering::SeqCst);
        let control = Arc::new(Control::default());
        let sink: EventSink = {
            let control = Arc::clone(&control);
            let events = Arc::clone(&bench.events);
            Arc::new(move |event: Event| {
                if event.state == State::Downloading && event.bytes_done > MIB as u64 {
                    if cancel {
                        control.cancel();
                    } else {
                        control.pause();
                    }
                }
                events.lock().unwrap().push(event);
            })
        };
        let state = run(&bench.request(), &control, &sink, &options());

        if cancel {
            assert_eq!(state, State::Cancelled);
            assert_eq!(bench.leftovers(), (false, false));
        } else {
            assert_eq!(state, State::Failed);
            let error = bench.last().error.unwrap();
            assert_eq!(error.code, ErrorCode::Paused);
            assert!(error.recoverable);
            assert_eq!(bench.leftovers(), (true, true));

            bench.server.behaviour.delay_ms.store(0, Ordering::SeqCst);
            assert_eq!(bench.run(&bench.request()), State::Done);
            assert!(fs::read(bench.dest()).unwrap() == bench.data);
        }
        assert!(!cancel || !bench.dest().exists());
    }
}

#[test]
fn a_file_with_the_wrong_hash_is_deleted() {
    let bench = Bench::new(3 * MIB);
    let mut request = bench.request();
    request.accepted_sha256 = vec![sha256(b"something else")];
    assert_eq!(bench.run(&request), State::Failed);
    let error = bench.last().error.unwrap();
    assert_eq!(error.code, ErrorCode::HashMismatch);
    assert!(!error.recoverable);
    assert!(error.detail.contains(&sha256(&bench.data)));
    assert_eq!(bench.leftovers(), (false, false));
    assert!(!bench.dest().exists());

    // Any one of several accepted values will do.
    request.accepted_sha256.push(sha256(&bench.data));
    assert_eq!(bench.run(&request), State::Done);
}

#[test]
fn a_file_of_another_size_is_refused_before_anything_is_fetched() {
    let bench = Bench::new(2 * MIB);
    let mut request = bench.request();
    request.size = Some(2 * MIB as u64 + 1);
    assert_eq!(bench.run(&request), State::Failed);
    assert_eq!(bench.error_code(), ErrorCode::SizeMismatch);
    assert_eq!(bench.server.request_count(), 1);
    assert_eq!(bench.leftovers(), (false, false));
}

#[test]
fn a_file_that_changed_on_the_server_is_not_stitched_together() {
    let bench = Bench::new(8 * MIB);
    bench.server.go_down_after(2 * MIB as u64);
    assert_eq!(bench.run(&bench.request()), State::Failed);
    assert_eq!(bench.leftovers(), (true, true));

    // A new version appears under the same address and size.
    bench.server.come_back();
    let newer = pattern(8 * MIB, 99);
    *bench.server.behaviour.data.lock().unwrap() = newer.clone();
    *bench.server.behaviour.etag.lock().unwrap() = Some("\"v2\"".to_string());

    // The old partial file is not continued; with the old hash the new
    // file is then rejected, with the new hash it is accepted.
    assert_eq!(bench.run(&bench.request()), State::Failed);
    assert_eq!(bench.error_code(), ErrorCode::HashMismatch);
    assert!(bench.messages().contains(
        &"The earlier partial download cannot be continued; starting again.".to_string()
    ));
    let mut request = bench.request();
    request.accepted_sha256 = vec![sha256(&newer)];
    assert_eq!(bench.run(&request), State::Done);
    assert!(fs::read(bench.dest()).unwrap() == newer);
}

#[test]
fn a_new_link_to_the_same_file_continues_the_download() {
    let bench = Bench::new(8 * MIB);
    let mut request = bench.request();
    request.urls = vec![bench.server.url("Win11.iso?t=first-token")];
    bench.server.go_down_after(2 * MIB as u64);
    assert_eq!(bench.run(&request), State::Failed);

    bench.server.come_back();
    request.urls = vec![bench.server.url("Win11.iso?t=second-token")];
    assert_eq!(bench.run(&request), State::Done);
    assert!(bench
        .messages()
        .contains(&"Continuing the earlier download.".to_string()));
    assert!(fs::read(bench.dest()).unwrap() == bench.data);
}

#[test]
fn the_next_address_is_used_when_the_first_cannot_serve_the_file() {
    let bench = Bench::new(2 * MIB);
    let gone = Server::start(Vec::new());
    *gone.behaviour.status.lock().unwrap() = Some(404);
    let mut request = bench.request();
    request.urls.insert(0, gone.url("old/image.iso"));
    assert_eq!(bench.run(&request), State::Done);
    assert_eq!(gone.request_count(), 1);

    // With no address left the reason is reported.
    request.urls.truncate(1);
    assert_eq!(bench.run(&request), State::Failed);
    assert_eq!(bench.error_code(), ErrorCode::NotFound);

    *gone.behaviour.status.lock().unwrap() = Some(403);
    assert_eq!(bench.run(&request), State::Failed);
    let error = bench.last().error.unwrap();
    assert_eq!(error.code, ErrorCode::Refused);
    assert!(error.hint.contains("expired"));
    // The address itself, which may carry a token, is not in the message.
    assert!(!error.detail.contains("old/image.iso"));
}

#[test]
fn a_server_without_ranges_is_read_in_one_stream_and_says_so() {
    let bench = Bench::new(3 * MIB + 17);
    bench.server.behaviour.ranges.store(false, Ordering::SeqCst);
    assert_eq!(bench.run(&bench.request()), State::Done);
    assert!(fs::read(bench.dest()).unwrap() == bench.data);
    assert_eq!(bench.server.request_count(), 1);
    assert!(bench
        .messages()
        .iter()
        .any(|message| message.contains("cannot continue")));

    // Without a stated length it still works; the hash decides.
    fs::remove_file(bench.dest()).unwrap();
    bench
        .server
        .behaviour
        .hide_length
        .store(true, Ordering::SeqCst);
    let mut request = bench.request();
    request.size = None;
    assert_eq!(bench.run(&request), State::Done);

    // A connection that breaks cannot be continued: nothing is kept.
    fs::remove_file(bench.dest()).unwrap();
    bench
        .server
        .behaviour
        .hide_length
        .store(false, Ordering::SeqCst);
    bench.server.drop_connections(MIB as u64, 1);
    assert_eq!(bench.run(&bench.request()), State::Failed);
    let error = bench.last().error.unwrap();
    assert_eq!(error.code, ErrorCode::Network);
    assert!(error.hint.contains("starts again from the beginning"));
    assert_eq!(bench.leftovers(), (false, false));
}

#[test]
fn plain_http_and_requests_without_a_hash_are_refused() {
    let bench = Bench::new(MIB);
    let strict = Options {
        allow_http: false,
        ..options()
    };
    let state = run(
        &bench.request(),
        &Control::default(),
        &bench.sink(),
        &strict,
    );
    assert_eq!(state, State::Failed);
    assert_eq!(bench.error_code(), ErrorCode::BadRequest);
    assert_eq!(bench.server.request_count(), 0);

    let mut request = bench.request();
    request.accepted_sha256.clear();
    assert_eq!(bench.run(&request), State::Failed);
    assert_eq!(bench.error_code(), ErrorCode::BadRequest);
    request.accepted_sha256 = vec!["ABCDEF".into()];
    assert_eq!(bench.run(&request), State::Failed);
    assert_eq!(bench.error_code(), ErrorCode::BadRequest);
    assert_eq!(bench.server.request_count(), 0);
}

#[test]
fn a_server_that_cannot_be_reached_is_a_network_failure() {
    let bench = Bench::new(MIB);
    let mut request = bench.request();
    // A port nothing listens on.
    request.urls = vec!["http://127.0.0.1:9/image.iso".to_string()];
    assert_eq!(bench.run(&request), State::Failed);
    let error = bench.last().error.unwrap();
    assert_eq!(error.code, ErrorCode::Network);
    assert!(error.recoverable);
}

#[test]
fn room_is_needed_for_the_rest_of_the_file_and_a_tenth_more() {
    assert!(ensure_room(1000, 0, 1100).is_ok());
    let error = ensure_room(1000, 0, 1099).unwrap_err();
    assert_eq!(error.code, ErrorCode::StorageFull);
    assert_eq!(error.detail, "1100 bytes are needed, 1099 bytes are free");
    // What is already there does not need room again.
    assert!(ensure_room(1000, 900, 200).is_ok());
}

#[test]
fn the_manager_runs_one_download_at_a_time_and_reports_to_listeners() {
    use crate::Manager;
    use std::sync::mpsc;

    let bench = Bench::new(4 * MIB);
    bench.server.behaviour.delay_ms.store(2, Ordering::SeqCst);
    let manager = Manager::new(options());
    let (done_tx, done_rx) = mpsc::channel();
    manager
        .start("d1", bench.request(), move || done_tx.send(()).unwrap())
        .unwrap();
    let busy = manager.start("d2", bench.request(), || {}).unwrap_err();
    assert_eq!(busy.code, ErrorCode::Busy);

    let (events_tx, events_rx) = mpsc::channel();
    manager.subscribe(
        "d1",
        Box::new(move |event| {
            let _ = events_tx.send(event.clone());
        }),
    );
    let last = events_rx
        .iter()
        .find(|event| event.state.is_terminal())
        .unwrap();
    assert_eq!(last.state, State::Done);
    done_rx
        .try_recv()
        .expect("on_done ran before the last event");
    assert!(fs::read(bench.dest()).unwrap() == bench.data);

    // A late listener still hears how it ended; another may now start.
    let (late_tx, late_rx) = mpsc::channel();
    manager.subscribe(
        "d1",
        Box::new(move |event| late_tx.send(event.state).unwrap()),
    );
    assert_eq!(late_rx.try_recv(), Ok(State::Done));
    assert_eq!(manager.latest().unwrap().0, "d1");

    fs::remove_file(bench.dest()).unwrap();
    manager.start("d3", bench.request(), || {}).unwrap();
    manager.cancel("d3");
    let (tx, rx) = mpsc::channel();
    manager.subscribe(
        "d3",
        Box::new(move |event| {
            let _ = tx.send(event.state);
        }),
    );
    let end = rx.iter().find(|state| state.is_terminal());
    // Cancelled, unless it had already ended when the listener arrived.
    assert!(matches!(end, Some(State::Cancelled) | None));
    while manager
        .latest()
        .is_none_or(|(_, event)| !event.state.is_terminal())
    {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(manager.latest().unwrap().1.state, State::Cancelled);
    assert_eq!(bench.leftovers(), (false, false));
}

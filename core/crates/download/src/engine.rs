//! Running one download from the first request to the verified file.

use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use ureq::http::Response;
use ureq::{Agent, Body};

use crate::error::{DownloadError, ErrorCode};
use crate::meta::{Meta, Segment};
use crate::{partial_paths, Control, Event, EventSink, Options, Request, State};

const READ_BYTES: usize = 128 * 1024;
const HASH_BYTES: usize = 1 << 20;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);
const CHECKPOINT_INTERVAL: Duration = Duration::from_secs(2);
const SPEED_WINDOW: Duration = Duration::from_secs(5);
const NO_RESUME: &str =
    "This server cannot continue a download, so it starts again from the beginning.";

enum Outcome {
    Done { sha256: String },
    Cancelled,
}

/// Runs the download to a terminal state, reporting through `emit`, and
/// returns that state.
pub fn run(request: &Request, control: &Control, emit: &EventSink, options: &Options) -> State {
    emit(event(State::Starting, 0, request.size.unwrap_or(0)));
    let (state, message, error) = match execute(request, control, emit, options) {
        Ok(Outcome::Done { sha256 }) => (
            State::Done,
            format!("Downloaded and verified. SHA-256: {sha256}"),
            None,
        ),
        Ok(Outcome::Cancelled) => (
            State::Cancelled,
            "Cancelled. The partial download was deleted.".to_string(),
            None,
        ),
        Err(error) => (State::Failed, error.detail.clone(), Some(error)),
    };
    let mut last = event(state, 0, 0);
    last.message = Some(message);
    last.error = error;
    emit(last);
    state
}

fn event(state: State, bytes_done: u64, bytes_total: u64) -> Event {
    Event {
        state,
        bytes_done,
        bytes_total,
        speed_bps: 0,
        eta_s: None,
        message: None,
        error: None,
    }
}

/// What a server said about the file when first asked.
struct Remote {
    url: String,
    /// `None` only for a server that neither supports ranges nor states a
    /// length.
    size: Option<u64>,
    validator: Option<String>,
    /// The response to read the whole file from, for a server without
    /// range support. `None` when ranges are supported.
    whole: Option<Response<Body>>,
}

fn execute(
    request: &Request,
    control: &Control,
    emit: &EventSink,
    options: &Options,
) -> Result<Outcome, DownloadError> {
    check_request(request)?;
    let (part_path, meta_path) = partial_paths(&request.dest);
    let agent = agent(options);

    let mut remote = probe(&agent, request)?;
    if control.cancelled() {
        crate::discard_partial(&request.dest);
        return Ok(Outcome::Cancelled);
    }

    let streamed = match remote.whole.take() {
        None => {
            let size = remote.size.expect("a server with ranges states the size");
            fetch_in_ranges(
                &agent, &remote, size, request, control, emit, options, &part_path, &meta_path,
            )
        }
        Some(response) => {
            // Without ranges nothing of an earlier attempt can be reused.
            crate::discard_partial(&request.dest);
            let result = fetch_whole(response, &remote, control, emit, &part_path);
            if result.is_err() || control.stopped() {
                crate::discard_partial(&request.dest);
            }
            result.map_err(|mut error| {
                if error.recoverable {
                    error.hint = format!("Check the internet connection. {NO_RESUME}");
                }
                error
            })
        }
    };
    if control.cancelled() {
        crate::discard_partial(&request.dest);
        return Ok(Outcome::Cancelled);
    }
    streamed?;
    if control.stopped() {
        let mut paused = DownloadError::new(ErrorCode::Paused, "The download was paused.");
        if remote.size.is_none() || !part_path.exists() {
            paused.hint = NO_RESUME.to_string();
        }
        return Err(paused);
    }

    verify(request, control, emit, &part_path, &meta_path)
}

fn check_request(request: &Request) -> Result<(), DownloadError> {
    let bad = |why: &str| Err(DownloadError::new(ErrorCode::BadRequest, why));
    if request.urls.is_empty() {
        return bad("no address to download from");
    }
    let is_sha256 = |value: &String| {
        value.len() == 64
            && value
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    };
    if request.accepted_sha256.is_empty() || !request.accepted_sha256.iter().all(is_sha256) {
        return bad("no SHA-256 to check the file against");
    }
    if request.dest.file_name().is_none() || request.dest.parent().is_none() {
        return bad("the destination does not name a file");
    }
    Ok(())
}

fn agent(options: &Options) -> Agent {
    Agent::config_builder()
        .https_only(!options.allow_http)
        .http_status_as_error(false)
        .user_agent("BootPilot")
        .timeout_resolve(Some(options.read_timeout))
        .timeout_connect(Some(options.read_timeout))
        .timeout_recv_response(Some(options.read_timeout))
        .timeout_per_read(Some(options.read_timeout))
        .build()
        .into()
}

/// A GET for the bytes from `start` to the end of the file or, with `end`,
/// up to but not including `end`.
fn get(
    agent: &Agent,
    url: &str,
    start: u64,
    end: Option<u64>,
) -> Result<Response<Body>, ureq::Error> {
    let range = match end {
        Some(end) => format!("bytes={start}-{}", end - 1),
        None => format!("bytes={start}-"),
    };
    agent
        .get(url)
        .header("Range", range)
        // The bytes must arrive as they are stored, or ranges mean nothing.
        .header("Accept-Encoding", "identity")
        .call()
}

fn header<'a>(response: &'a Response<Body>, name: &str) -> Option<&'a str> {
    response.headers().get(name)?.to_str().ok()
}

fn validator(response: &Response<Body>) -> Option<String> {
    header(response, "etag")
        .or_else(|| header(response, "last-modified"))
        .map(str::to_string)
}

/// The total size from a `Content-Range: bytes A-B/TOTAL` header, if the
/// range starts at `start`.
fn content_range_total(response: &Response<Body>, start: u64) -> Option<u64> {
    let value = header(response, "content-range")?
        .trim()
        .strip_prefix("bytes ")?;
    let (range, total) = value.split_once('/')?;
    let (first, _) = range.split_once('-')?;
    (first.trim().parse::<u64>().ok()? == start)
        .then(|| total.trim().parse().ok())
        .flatten()
}

fn network(url: &str, error: &ureq::Error) -> DownloadError {
    let code = match error {
        ureq::Error::RequireHttpsOnly(_) | ureq::Error::BadUri(_) => ErrorCode::BadRequest,
        _ => ErrorCode::Network,
    };
    DownloadError::new(code, format!("{}: {error}", host_of(url)))
}

/// The server's name, for messages: an address can carry a secret token.
fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.split(['/', '?', '#']).next().unwrap_or(rest)
}

fn status_error(url: &str, status: u16) -> DownloadError {
    let code = match status {
        401 | 403 | 410 => ErrorCode::Refused,
        404 => ErrorCode::NotFound,
        408 | 425 | 429 | 500..=599 => ErrorCode::Network,
        _ => ErrorCode::BadResponse,
    };
    DownloadError::new(
        code,
        format!("{} answered with status {status}", host_of(url)),
    )
}

/// Asks each address in turn for the first byte of the file, to learn the
/// file's size and whether the server can serve ranges. Returns the first
/// address that can serve the file.
fn probe(agent: &Agent, request: &Request) -> Result<Remote, DownloadError> {
    let mut first_error = None;
    for url in &request.urls {
        match probe_one(agent, url, request.size) {
            Ok(remote) => return Ok(remote),
            Err(error) => {
                // A network failure is the one to report: it can be retried.
                if first_error
                    .as_ref()
                    .is_none_or(|kept: &DownloadError| !kept.recoverable && error.recoverable)
                {
                    first_error = Some(error);
                }
            }
        }
    }
    Err(first_error.expect("there is at least one address"))
}

fn probe_one(agent: &Agent, url: &str, expected: Option<u64>) -> Result<Remote, DownloadError> {
    let response = get(agent, url, 0, Some(1)).map_err(|error| network(url, &error))?;
    let status = response.status().as_u16();
    let validator = validator(&response);
    let (size, whole) = match status {
        206 => {
            let total = content_range_total(&response, 0).ok_or_else(|| {
                DownloadError::new(
                    ErrorCode::BadResponse,
                    format!("{} sent a range without the file's size", host_of(url)),
                )
            })?;
            (Some(total), None)
        }
        200 => (response.body().content_length(), Some(response)),
        other => return Err(status_error(url, other)),
    };
    if size == Some(0) {
        return Err(DownloadError::new(
            ErrorCode::BadResponse,
            format!("{} offers an empty file", host_of(url)),
        ));
    }
    if let (Some(size), Some(expected)) = (size, expected) {
        if size != expected {
            return Err(DownloadError::new(
                ErrorCode::SizeMismatch,
                format!(
                    "the file at {} is {size} bytes, expected {expected}",
                    host_of(url)
                ),
            ));
        }
    }
    Ok(Remote {
        url: url.to_string(),
        size,
        validator,
        whole,
    })
}

/// Whether two addresses name the same file. An address captured from a
/// download page differs from an earlier one only in its expiring token.
fn same_file(a: &str, b: &str) -> bool {
    let path = |url: &'_ str| url.split(['?', '#']).next().map(str::to_string);
    path(a) == path(b)
}

/// The progress record of an earlier run, if it is for this very file.
fn resumable(meta_path: &Path, part_path: &Path, remote: &Remote, size: u64) -> Option<Meta> {
    let meta = Meta::load(meta_path)?;
    let same_version = if meta.url == remote.url {
        // Only contradicting validators speak against it.
        meta.validator.is_none() || remote.validator.is_none() || meta.validator == remote.validator
    } else {
        same_file(&meta.url, &remote.url)
            && meta.validator.is_some()
            && meta.validator == remote.validator
    };
    let part_len = fs::metadata(part_path).ok()?.len();
    (same_version && meta.size == size && part_len == size).then_some(meta)
}

/// Fails unless the phone has room for the rest of the download plus a
/// tenth of the file's size.
pub(crate) fn ensure_room(size: u64, already: u64, available: u64) -> Result<(), DownloadError> {
    let needed = (size - already).saturating_add(size / 10);
    if needed > available {
        return Err(DownloadError::new(
            ErrorCode::StorageFull,
            format!("{needed} bytes are needed, {available} bytes are free"),
        ));
    }
    Ok(())
}

/// Free bytes on the filesystem that holds `dir`, where that can be asked.
fn available_bytes(dir: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
        let mut stats = std::mem::MaybeUninit::<libc::statvfs>::zeroed();
        // SAFETY: `path` is a valid C string and `stats` is writable memory
        // of the right size; statvfs fills it in when it returns 0.
        let stats = unsafe {
            if libc::statvfs(path.as_ptr(), stats.as_mut_ptr()) != 0 {
                return None;
            }
            stats.assume_init()
        };
        // The fields' types differ between platforms.
        #[allow(clippy::unnecessary_cast)]
        Some((stats.f_bavail as u64).saturating_mul(stats.f_frsize as u64))
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        None
    }
}

/// Tracks speed over the last few seconds.
struct Meter {
    total: u64,
    samples: VecDeque<(Instant, u64)>,
    last_report: Option<Instant>,
}

impl Meter {
    fn new(total: u64) -> Self {
        Meter {
            total,
            samples: VecDeque::new(),
            last_report: None,
        }
    }

    /// A progress event, at most once per interval.
    fn sample(&mut self, state: State, done: u64) -> Option<Event> {
        let now = Instant::now();
        if self
            .last_report
            .is_some_and(|last| now.duration_since(last) < PROGRESS_INTERVAL)
        {
            return None;
        }
        self.last_report = Some(now);
        self.samples.push_back((now, done));
        while self
            .samples
            .front()
            .is_some_and(|(at, _)| now.duration_since(*at) > SPEED_WINDOW)
        {
            self.samples.pop_front();
        }
        let (oldest_at, oldest_done) = *self.samples.front().expect("just pushed");
        let elapsed = now.duration_since(oldest_at).as_secs_f64();
        let speed = if elapsed > 0.0 {
            (done.saturating_sub(oldest_done) as f64 / elapsed) as u64
        } else {
            0
        };
        let mut event = event(state, done, self.total);
        event.speed_bps = speed;
        event.eta_s = (speed > 0 && self.total > done).then(|| (self.total - done) / speed);
        Some(event)
    }
}

#[allow(clippy::too_many_arguments)]
fn fetch_in_ranges(
    agent: &Agent,
    remote: &Remote,
    size: u64,
    request: &Request,
    control: &Control,
    emit: &EventSink,
    options: &Options,
    part_path: &Path,
    meta_path: &Path,
) -> Result<(), DownloadError> {
    let earlier = resumable(meta_path, part_path, remote, size);
    let mut started = event(State::Downloading, 0, size);
    let mut meta = match earlier {
        Some(mut meta) => {
            // A captured address carries a fresh token; use it from now on.
            meta.url = remote.url.clone();
            started.message = Some("Continuing the earlier download.".to_string());
            meta
        }
        None => {
            if meta_path.exists() {
                started.message = Some(
                    "The earlier partial download cannot be continued; starting again.".to_string(),
                );
            }
            crate::discard_partial(&request.dest);
            Meta::fresh(&remote.url, size, remote.validator.clone(), options.streams)
        }
    };
    let already = meta.bytes_done();
    let folder = request
        .dest
        .parent()
        .expect("checked: the destination has a folder");
    if let Some(available) = available_bytes(folder) {
        ensure_room(size, already, available)?;
    }
    if already == 0 {
        let part = File::create(part_path)
            .map_err(|error| DownloadError::storage("creating the partial file", &error))?;
        part.set_len(size)
            .map_err(|error| DownloadError::storage("reserving space", &error))?;
    }
    meta.save(meta_path)
        .map_err(|error| DownloadError::storage("saving progress", &error))?;
    started.bytes_done = already;
    emit(started);

    let done: Vec<AtomicU64> = meta
        .segments
        .iter()
        .map(|segment| AtomicU64::new(segment.done))
        .collect();
    let abort = AtomicBool::new(false);
    let segments = meta.segments.clone();
    let expected_validator = meta.validator.clone();
    let running = AtomicU32::new(meta.segments.len() as u32);
    let failure: Mutex<Option<DownloadError>> = Mutex::new(None);
    let snapshot = |meta: &mut Meta| {
        for (segment, done) in meta.segments.iter_mut().zip(&done) {
            segment.done = done.load(Ordering::SeqCst);
        }
    };

    thread::scope(|scope| {
        for (segment, done) in segments.iter().zip(&done) {
            let worker = Worker {
                agent,
                url: &remote.url,
                validator: expected_validator.as_deref(),
                part_path,
                segment: *segment,
                done,
                control,
                abort: &abort,
                options,
            };
            let (running, failure, abort) = (&running, &failure, &abort);
            scope.spawn(move || {
                if let Err(error) = worker.run() {
                    abort.store(true, Ordering::SeqCst);
                    failure.lock().unwrap().get_or_insert(error);
                }
                running.fetch_sub(1, Ordering::SeqCst);
            });
        }

        let mut meter = Meter::new(size);
        let mut last_checkpoint = Instant::now();
        while running.load(Ordering::SeqCst) > 0 {
            thread::sleep(Duration::from_millis(50));
            let total: u64 = done.iter().map(|done| done.load(Ordering::SeqCst)).sum();
            if let Some(progress) = meter.sample(State::Downloading, total) {
                emit(progress);
            }
            if last_checkpoint.elapsed() >= CHECKPOINT_INTERVAL {
                last_checkpoint = Instant::now();
                snapshot(&mut meta);
                // A failed checkpoint only costs progress after a restart.
                let _ = meta.save(meta_path);
            }
        }
    });

    snapshot(&mut meta);
    let saved = meta.save(meta_path);
    if let Some(error) = failure.into_inner().unwrap() {
        if matches!(error.code, ErrorCode::FileChanged | ErrorCode::BadResponse) {
            crate::discard_partial(&request.dest);
        }
        return Err(error);
    }
    saved.map_err(|error| DownloadError::storage("saving progress", &error))
}

/// Fetches one range into the partial file.
struct Worker<'a> {
    agent: &'a Agent,
    url: &'a str,
    validator: Option<&'a str>,
    part_path: &'a Path,
    segment: Segment,
    done: &'a AtomicU64,
    control: &'a Control,
    abort: &'a AtomicBool,
    options: &'a Options,
}

/// Why one request for a range ended early.
enum Attempt {
    /// Worth asking again.
    Retry(DownloadError),
    Fatal(DownloadError),
}

impl Worker<'_> {
    fn stopped(&self) -> bool {
        self.control.stopped() || self.abort.load(Ordering::SeqCst)
    }

    fn run(&self) -> Result<(), DownloadError> {
        let mut part = OpenOptions::new()
            .write(true)
            .open(self.part_path)
            .map_err(|error| DownloadError::storage("opening the partial file", &error))?;
        let length = self.segment.end - self.segment.start;
        let mut failures = 0;
        while self.done.load(Ordering::SeqCst) < length && !self.stopped() {
            let before = self.done.load(Ordering::SeqCst);
            let error = match self.attempt(&mut part) {
                Ok(()) => continue,
                Err(Attempt::Fatal(error)) => return Err(error),
                Err(Attempt::Retry(error)) => error,
            };
            // Only failures in a row count: a connection that drops now and
            // then still gets the file there.
            if self.done.load(Ordering::SeqCst) > before {
                failures = 0;
            }
            failures += 1;
            if failures >= self.options.attempts {
                return Err(error);
            }
            let wait_until = Instant::now() + self.options.retry_delay;
            while Instant::now() < wait_until && !self.stopped() {
                thread::sleep(Duration::from_millis(20));
            }
        }
        Ok(())
    }

    /// One request for the rest of the range. Returns `Ok` when the range
    /// is complete or the download was stopped.
    fn attempt(&self, part: &mut File) -> Result<(), Attempt> {
        let offset = self.segment.start + self.done.load(Ordering::SeqCst);
        let response = get(self.agent, self.url, offset, Some(self.segment.end))
            .map_err(|error| Attempt::Retry(network(self.url, &error)))?;
        let status = response.status().as_u16();
        if status != 206 {
            let error = if status == 200 {
                DownloadError::new(
                    ErrorCode::BadResponse,
                    format!("{} stopped serving ranges", host_of(self.url)),
                )
            } else {
                status_error(self.url, status)
            };
            return Err(if error.code == ErrorCode::Network {
                Attempt::Retry(error)
            } else {
                Attempt::Fatal(error)
            });
        }
        if content_range_total(&response, offset).is_none() {
            return Err(Attempt::Fatal(DownloadError::new(
                ErrorCode::BadResponse,
                format!(
                    "{} sent a different range than asked for",
                    host_of(self.url)
                ),
            )));
        }
        if let (Some(expected), Some(found)) = (self.validator, validator(&response)) {
            if expected != found {
                return Err(Attempt::Fatal(DownloadError::new(
                    ErrorCode::FileChanged,
                    format!("the file at {} changed", host_of(self.url)),
                )));
            }
        }

        part.seek(SeekFrom::Start(offset))
            .map_err(|error| Attempt::Fatal(DownloadError::storage("writing", &error)))?;
        let mut reader = response.into_body().into_reader();
        let mut buffer = vec![0u8; READ_BYTES];
        let mut remaining = self.segment.end - offset;
        while remaining > 0 && !self.stopped() {
            let wanted = remaining.min(READ_BYTES as u64) as usize;
            let read = reader.read(&mut buffer[..wanted]).map_err(|error| {
                Attempt::Retry(DownloadError::new(
                    ErrorCode::Network,
                    format!("{}: {error}", host_of(self.url)),
                ))
            })?;
            if read == 0 {
                return Err(Attempt::Retry(DownloadError::new(
                    ErrorCode::Network,
                    format!("{} closed the connection early", host_of(self.url)),
                )));
            }
            part.write_all(&buffer[..read])
                .map_err(|error| Attempt::Fatal(DownloadError::storage("writing", &error)))?;
            self.done.fetch_add(read as u64, Ordering::SeqCst);
            remaining -= read as u64;
        }
        Ok(())
    }
}

/// Reads the whole file from one response, for a server without ranges.
fn fetch_whole(
    response: Response<Body>,
    remote: &Remote,
    control: &Control,
    emit: &EventSink,
    part_path: &Path,
) -> Result<(), DownloadError> {
    let folder = part_path
        .parent()
        .expect("checked: the destination has a folder");
    if let (Some(size), Some(available)) = (remote.size, available_bytes(folder)) {
        ensure_room(size, 0, available)?;
    }
    let mut part = File::create(part_path)
        .map_err(|error| DownloadError::storage("creating the partial file", &error))?;
    let mut started = event(State::Downloading, 0, remote.size.unwrap_or(0));
    started.message = Some(NO_RESUME.to_string());
    emit(started);

    let mut reader = response.into_body().into_reader();
    let mut buffer = vec![0u8; READ_BYTES];
    let mut meter = Meter::new(remote.size.unwrap_or(0));
    let mut done = 0u64;
    while !control.stopped() {
        let read = reader.read(&mut buffer).map_err(|error| {
            DownloadError::new(
                ErrorCode::Network,
                format!("{}: {error}", host_of(&remote.url)),
            )
        })?;
        if read == 0 {
            break;
        }
        part.write_all(&buffer[..read])
            .map_err(|error| DownloadError::storage("writing", &error))?;
        done += read as u64;
        if let Some(progress) = meter.sample(State::Downloading, done) {
            emit(progress);
        }
    }
    if !control.stopped() && remote.size.is_some_and(|size| size != done) {
        return Err(DownloadError::new(
            ErrorCode::Network,
            format!("{} closed the connection early", host_of(&remote.url)),
        ));
    }
    Ok(())
}

/// Hashes the complete partial file and, if its SHA-256 is accepted, makes
/// it the destination file. Anything else is deleted.
fn verify(
    request: &Request,
    control: &Control,
    emit: &EventSink,
    part_path: &Path,
    meta_path: &Path,
) -> Result<Outcome, DownloadError> {
    let storage =
        |doing: &'static str| move |error: std::io::Error| DownloadError::storage(doing, &error);
    let mut part = File::open(part_path).map_err(storage("opening the download"))?;
    let size = part
        .metadata()
        .map_err(storage("opening the download"))?
        .len();
    emit(event(State::Verifying, 0, size));

    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; HASH_BYTES];
    let mut meter = Meter::new(size);
    let mut hashed = 0u64;
    loop {
        if control.cancelled() {
            crate::discard_partial(&request.dest);
            return Ok(Outcome::Cancelled);
        }
        let read = part
            .read(&mut buffer)
            .map_err(storage("reading the download"))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        hashed += read as u64;
        if let Some(progress) = meter.sample(State::Verifying, hashed) {
            emit(progress);
        }
    }
    let sha256: String = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();

    if !request.accepted_sha256.contains(&sha256) {
        crate::discard_partial(&request.dest);
        let expected = match request.accepted_sha256.as_slice() {
            [only] => only.clone(),
            many => format!("one of {} known values", many.len()),
        };
        return Err(DownloadError::new(
            ErrorCode::HashMismatch,
            format!("the file's SHA-256 is {sha256}, expected {expected}"),
        ));
    }
    part.sync_all().map_err(storage("saving the download"))?;
    drop(part);
    fs::rename(part_path, &request.dest).map_err(storage("saving the download"))?;
    let _ = fs::remove_file(meta_path);
    Ok(Outcome::Done { sha256 })
}

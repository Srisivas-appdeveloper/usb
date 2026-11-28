//! A small HTTP server for the tests: it serves one file from memory, with
//! or without range support, and misbehaves on request.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

/// How the server answers. Shared with the test, which may change it while
/// a download runs.
pub(crate) struct Behaviour {
    pub data: Mutex<Vec<u8>>,
    pub etag: Mutex<Option<String>>,
    pub ranges: AtomicBool,
    /// Answer every request with this status instead of the file.
    pub status: Mutex<Option<u16>>,
    /// Close each connection after this many bytes of the file, for as long
    /// as `drops_left` is above zero.
    pub drop_after: AtomicU64,
    pub drops_left: AtomicU64,
    /// Bytes of the file the server still sends, over all connections.
    /// Once used up, every connection closes without sending any.
    pub budget: AtomicU64,
    /// Leave out `Content-Length` when sending the whole file.
    pub hide_length: AtomicBool,
    /// Wait this long before every block of the file.
    pub delay_ms: AtomicU64,
    /// The `Range` header of every request, in order of arrival.
    pub requests: Mutex<Vec<Option<String>>>,
}

pub(crate) struct Server {
    pub behaviour: Arc<Behaviour>,
    port: u16,
}

impl Server {
    pub fn start(data: Vec<u8>) -> Self {
        let behaviour = Arc::new(Behaviour {
            data: Mutex::new(data),
            etag: Mutex::new(Some("\"v1\"".to_string())),
            ranges: AtomicBool::new(true),
            status: Mutex::new(None),
            drop_after: AtomicU64::new(u64::MAX),
            drops_left: AtomicU64::new(0),
            budget: AtomicU64::new(u64::MAX),
            hide_length: AtomicBool::new(false),
            delay_ms: AtomicU64::new(0),
            requests: Mutex::default(),
        });
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let shared = Arc::clone(&behaviour);
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let behaviour = Arc::clone(&shared);
                thread::spawn(move || {
                    let _ = serve(stream, &behaviour);
                });
            }
        });
        Server { behaviour, port }
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}/{path}", self.port)
    }

    /// Makes the next `times` connections break after `bytes` of the file.
    pub fn drop_connections(&self, bytes: u64, times: u64) {
        self.behaviour.drop_after.store(bytes, Ordering::SeqCst);
        self.behaviour.drops_left.store(times, Ordering::SeqCst);
    }

    /// Lets the server send `bytes` more of the file and then nothing: a
    /// network that goes down and stays down.
    pub fn go_down_after(&self, bytes: u64) {
        self.behaviour.budget.store(bytes, Ordering::SeqCst);
    }

    pub fn come_back(&self) {
        self.behaviour.budget.store(u64::MAX, Ordering::SeqCst);
    }

    pub fn request_count(&self) -> usize {
        self.behaviour.requests.lock().unwrap().len()
    }
}

fn serve(stream: TcpStream, behaviour: &Behaviour) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut stream = stream;
    let mut range = None;
    let mut line = String::new();
    reader.read_line(&mut line)?;
    loop {
        line.clear();
        reader.read_line(&mut line)?;
        let header = line.trim();
        if header.is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            if name.eq_ignore_ascii_case("range") {
                range = Some(value.trim().to_string());
            }
        }
    }
    behaviour.requests.lock().unwrap().push(range.clone());

    if let Some(status) = *behaviour.status.lock().unwrap() {
        return write!(
            stream,
            "HTTP/1.1 {status} Test\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
    }

    let data = behaviour.data.lock().unwrap().clone();
    let etag = behaviour
        .etag
        .lock()
        .unwrap()
        .as_ref()
        .map(|etag| format!("ETag: {etag}\r\n"))
        .unwrap_or_default();
    let parsed = range
        .as_deref()
        .filter(|_| behaviour.ranges.load(Ordering::SeqCst))
        .and_then(|range| range.strip_prefix("bytes="))
        .and_then(|range| range.split_once('-'))
        .and_then(|(first, last)| {
            let first: usize = first.parse().ok()?;
            let last: usize = if last.is_empty() {
                data.len().checked_sub(1)?
            } else {
                last.parse().ok()?
            };
            (first <= last && last < data.len()).then_some((first, last))
        });

    let body = match parsed {
        Some((first, last)) => {
            write!(
                stream,
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {first}-{last}/{}\r\n\
                 Content-Length: {}\r\n{etag}Connection: close\r\n\r\n",
                data.len(),
                last - first + 1
            )?;
            &data[first..=last]
        }
        None => {
            let length = if behaviour.hide_length.load(Ordering::SeqCst) {
                String::new()
            } else {
                format!("Content-Length: {}\r\n", data.len())
            };
            write!(
                stream,
                "HTTP/1.1 200 OK\r\n{length}{etag}Connection: close\r\n\r\n"
            )?;
            &data[..]
        }
    };

    let limit = if behaviour.drops_left.load(Ordering::SeqCst) > 0 {
        behaviour.drops_left.fetch_sub(1, Ordering::SeqCst);
        behaviour.drop_after.load(Ordering::SeqCst)
    } else {
        u64::MAX
    };
    let delay = behaviour.delay_ms.load(Ordering::SeqCst);
    let mut sent = 0u64;
    for block in body.chunks(16 * 1024) {
        if sent >= limit {
            // Closing here leaves the client with less than it was promised.
            return Ok(());
        }
        if delay > 0 {
            thread::sleep(Duration::from_millis(delay));
        }
        let mut take = block.len().min((limit - sent) as usize);
        // Take from the budget in one step: several connections spend it
        // at the same time.
        let mut budget = behaviour.budget.load(Ordering::SeqCst);
        while budget != u64::MAX {
            let granted = take.min(budget as usize);
            match behaviour.budget.compare_exchange(
                budget,
                budget - granted as u64,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) if granted == 0 => return Ok(()),
                Ok(_) => {
                    take = granted;
                    break;
                }
                Err(current) => budget = current,
            }
        }
        stream.write_all(&block[..take])?;
        sent += take as u64;
    }
    stream.flush()
}

//! Downloads one file with the same code the app uses, to try it against a
//! real server from a desktop.
//!
//!     cargo run -p bootpilot_download --example fetch -- URL SHA256 DEST
//!
//! Interrupt it and run it again to see the download continue.

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use bootpilot_download::{run, Control, Event, EventSink, Options, Request, State};

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [url, sha256, dest] = arguments.as_slice() else {
        eprintln!("usage: fetch URL SHA256 DEST");
        return ExitCode::FAILURE;
    };
    let request = Request {
        urls: vec![url.clone()],
        dest: PathBuf::from(dest),
        accepted_sha256: vec![sha256.to_lowercase()],
        size: None,
    };
    let emit: EventSink = Arc::new(|event: Event| {
        if let Some(message) = &event.message {
            println!("{message}");
        }
        match event.state {
            State::Downloading | State::Verifying if event.bytes_total > 0 => println!(
                "{:?}: {} of {} bytes, {} bytes/s",
                event.state, event.bytes_done, event.bytes_total, event.speed_bps
            ),
            State::Failed => {
                let error = event.error.expect("a failed download says why");
                println!("{} ({})", error.code.as_str(), error.hint);
            }
            _ => {}
        }
    });
    match run(&request, &Control::default(), &emit, &Options::default()) {
        State::Done => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    }
}

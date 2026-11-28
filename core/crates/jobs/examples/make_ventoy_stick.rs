//! Makes a Ventoy multiboot drive in an image file, with the same code the
//! app runs against a USB drive. Used by CI to produce a stick that is then
//! booted in a virtual machine.
//!
//!     cargo run --release --example make_ventoy_stick -- \
//!         STICK.img SIZE_MIB ventoy-1.1.18-linux.tar.gz IMAGE.iso [MORE.iso ...]
//!
//! The first image is copied as part of setting the drive up; the others
//! are added afterwards, the way further images are added in the app.

use std::fs::File;
use std::path::Path;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};

use bootpilot_disk::EmulatedBlockDevice;
use bootpilot_jobs::control::confirmation_code;
use bootpilot_jobs::flash::EventSink;
use bootpilot_jobs::multiboot::{self, MultibootJob, VentoySource};
use bootpilot_jobs::{JobControl, JobEvent, JobState};
use bootpilot_usbio::DeviceFacts;
use bootpilot_ventoy::PINNED_RELEASE;

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [stick, size_mib, archive, images @ ..] = arguments.as_slice() else {
        eprintln!(
            "usage: make_ventoy_stick STICK.img SIZE_MIB VENTOY.tar.gz IMAGE.iso [MORE.iso ...]"
        );
        return ExitCode::FAILURE;
    };
    let (Ok(size_mib), false) = (size_mib.parse::<u64>(), images.is_empty()) else {
        eprintln!("SIZE_MIB must be a number and at least one image is needed");
        return ExitCode::FAILURE;
    };
    let facts = DeviceFacts {
        vendor: "BootPilot".into(),
        product: "Image file".into(),
        block_size: 512,
        block_count: size_mib * 2048,
        removable: true,
    };
    if let Err(error) = EmulatedBlockDevice::create(Path::new(stick), facts.clone()) {
        eprintln!("cannot create {stick}: {error}");
        return ExitCode::FAILURE;
    }

    for (index, image) in images.iter().enumerate() {
        let setup = (index == 0).then(|| VentoySource {
            archive: Box::new(File::open(archive).expect("the Ventoy archive opens")),
            release: PINNED_RELEASE,
        });
        let name = Path::new(image)
            .file_name()
            .expect("the image path names a file")
            .to_string_lossy()
            .into_owned();
        let last = run(stick, &facts, image, name, setup);
        println!("{}", last.message.clone().unwrap_or_default());
        if last.state != JobState::Done {
            eprintln!("failed: {:?}", last.error);
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}

/// Runs one job to its end and returns its last event. The wipe is
/// confirmed at once: the target is an image file made for this purpose.
fn run(
    stick: &str,
    facts: &DeviceFacts,
    image: &str,
    name: String,
    setup: Option<VentoySource>,
) -> JobEvent {
    let control = Arc::new(JobControl::default());
    let last = Arc::new(Mutex::new(None));
    let emit: EventSink = {
        let control = Arc::clone(&control);
        let last = Arc::clone(&last);
        Arc::new(move |event: JobEvent| {
            if let Some(prompt) = &event.confirm {
                control
                    .confirm(&confirmation_code(prompt.capacity_bytes))
                    .expect("the confirmation is accepted");
            }
            *last.lock().unwrap() = Some(event);
        })
    };
    let device =
        EmulatedBlockDevice::open(Path::new(stick), facts.clone()).expect("the stick opens");
    let image = File::open(image).expect("the image opens");
    let job = MultibootJob::new("make-stick".into(), name, setup, control, emit);
    multiboot::run(job, Box::new(device), Box::new(image));
    let event = last
        .lock()
        .unwrap()
        .take()
        .expect("the job reported its end");
    event
}

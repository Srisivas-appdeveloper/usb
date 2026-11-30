//! Works on a Ventoy multiboot drive kept in an image file, with the same
//! code the app runs against a USB drive. CI uses it to produce sticks that
//! are then checked by Linux's own exFAT tools and booted in a virtual
//! machine.
//!
//!     ventoy_stick make   STICK.img SIZE_MIB VENTOY.tar.gz IMAGE.iso [NAME]
//!     ventoy_stick add    STICK.img IMAGE.iso [NAME]
//!     ventoy_stick delete STICK.img NAME
//!     ventoy_stick move   STICK.img
//!     ventoy_stick list   STICK.img
//!
//! `make` creates the image file, sets it up as a multiboot drive and
//! copies the first image; `add` copies one more, the way further images
//! are added in the app; `delete` removes one from the images folder;
//! `move` moves the images in the top folder into the images folder, as
//! the app does when the user agrees to it. NAME is the file name on the
//! stick and defaults to the image's own. A refused or failed command
//! prints `error CODE: why` and exits with status 1.

use std::fs::File;
use std::path::Path;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};

use bootpilot_disk::EmulatedBlockDevice;
use bootpilot_jobs::control::confirmation_code;
use bootpilot_jobs::flash::EventSink;
use bootpilot_jobs::multiboot::{self, LibraryState, MultibootJob, VentoySource};
use bootpilot_jobs::{JobControl, JobError, JobEvent, JobState};
use bootpilot_usbio::DeviceFacts;
use bootpilot_ventoy::PINNED_RELEASE;

const USAGE: &str = "usage:
  ventoy_stick make   STICK.img SIZE_MIB VENTOY.tar.gz IMAGE.iso [NAME]
  ventoy_stick add    STICK.img IMAGE.iso [NAME]
  ventoy_stick delete STICK.img NAME
  ventoy_stick move   STICK.img
  ventoy_stick list   STICK.img";

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let result = match arguments.as_slice() {
        ["make", stick, size_mib, archive, image, name @ ..] if name.len() <= 1 => {
            make(stick, size_mib, archive, image, name.first().copied())
        }
        ["add", stick, image, name @ ..] if name.len() <= 1 => {
            copy(stick, image, name.first().copied(), None)
        }
        ["delete", stick, name] => delete(stick, name),
        ["move", stick] => move_images(stick),
        ["list", stick] => list(stick),
        _ => Err(USAGE.to_string()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            println!("{why}");
            ExitCode::FAILURE
        }
    }
}

fn make(
    stick: &str,
    size_mib: &str,
    archive: &str,
    image: &str,
    name: Option<&str>,
) -> Result<(), String> {
    let size_mib: u64 = size_mib
        .parse()
        .map_err(|_| "SIZE_MIB must be a number".to_string())?;
    EmulatedBlockDevice::create(Path::new(stick), facts(size_mib * 2048))
        .map_err(|error| format!("cannot create {stick}: {error}"))?;
    let setup = VentoySource {
        archive: Box::new(open_file(archive)?),
        release: PINNED_RELEASE,
    };
    copy(stick, image, name, Some(setup))
}

/// Runs one multiboot job to its end. With `setup` the wipe is confirmed at
/// once: the target is an image file made for this purpose.
fn copy(
    stick: &str,
    image: &str,
    name: Option<&str>,
    setup: Option<VentoySource>,
) -> Result<(), String> {
    let name = match name {
        Some(name) => name.to_string(),
        None => Path::new(image)
            .file_name()
            .ok_or_else(|| format!("{image} does not name a file"))?
            .to_string_lossy()
            .into_owned(),
    };
    let device = open_stick(stick)?;
    let image = open_file(image)?;

    let control = Arc::new(JobControl::default());
    let last = Arc::new(Mutex::new(None));
    let emit: EventSink = {
        let control = Arc::clone(&control);
        let last = Arc::clone(&last);
        Arc::new(move |event: JobEvent| {
            if let Some(prompt) = &event.confirm {
                for warning in &prompt.warnings {
                    println!("warning: {warning}");
                }
                control
                    .confirm(&confirmation_code(prompt.capacity_bytes))
                    .expect("the confirmation is accepted");
            }
            *last.lock().unwrap() = Some(event);
        })
    };
    let job = MultibootJob::new("stick".into(), name, setup, control, emit);
    multiboot::run(job, Box::new(device), Box::new(image));

    let event: JobEvent = last
        .lock()
        .unwrap()
        .take()
        .expect("the job reported its end");
    match (event.state, event.error) {
        (JobState::Done, _) => {
            println!("{}", event.message.unwrap_or_default());
            Ok(())
        }
        (_, Some(error)) => Err(describe(&error)),
        (state, None) => Err(format!("the job ended as {state:?}")),
    }
}

fn delete(stick: &str, name: &str) -> Result<(), String> {
    let mut device = open_stick(stick)?;
    let left = multiboot::delete_image(&mut device, name, &mut |_| {})
        .map_err(|error| describe(&error))?;
    println!("deleted {name}; {} bytes free", left.free_bytes);
    Ok(())
}

fn move_images(stick: &str) -> Result<(), String> {
    let mut device = open_stick(stick)?;
    let now = multiboot::move_images(&mut device, &mut |_| {}).map_err(|error| describe(&error))?;
    println!("moved; {} images in the folder", now.images.len());
    Ok(())
}

/// Prints what the app would know about the drive: `state` and, for a
/// drive it can manage, how its space is used (`free`, `room` for one more
/// image, `images`, `other`, `lost`, `total`, all in bytes), whether the boot
/// `menu` is `limited` to the images folder or shows the `whole-drive`,
/// one `image SIZE NAME` line per image in the folder and one
/// `loose SIZE NAME` line per image outside it. A `damage` line says what
/// is inconsistent about the file system, if anything is.
fn list(stick: &str) -> Result<(), String> {
    let mut device = open_stick(stick)?;
    match multiboot::read_library(&mut device, &mut |_| {}).map_err(|error| describe(&error))? {
        LibraryState::NotVentoy => println!("state not-ventoy"),
        LibraryState::Unsupported(why) => println!("state unsupported\nwhy {why}"),
        LibraryState::Unreadable(why) => println!("state unreadable\nwhy {why}"),
        LibraryState::Ready(library) => {
            println!("state ready");
            println!("free {}", library.free_bytes);
            println!("room {}", library.room_bytes);
            println!("images {}", library.images_bytes);
            println!("other {}", library.other_bytes);
            println!("lost {}", library.lost_bytes);
            println!("total {}", library.total_bytes);
            println!(
                "menu {}",
                if library.menu_limited {
                    "limited"
                } else {
                    "whole-drive"
                }
            );
            if let Some(problem) = library.config_problem {
                println!("settings-problem {problem}");
            }
            if let Some(problem) = library.damage {
                println!("damage {problem}");
            }
            for image in library.images {
                println!("image {} {}", image.size, image.name);
            }
            for image in library.loose {
                println!("loose {} {}", image.size, image.name);
            }
        }
    }
    Ok(())
}

fn describe(error: &JobError) -> String {
    format!("error {}: {}", error.code.as_str(), error.detail)
}

fn open_file(path: &str) -> Result<File, String> {
    File::open(path).map_err(|error| format!("cannot open {path}: {error}"))
}

/// Opens an existing stick image as a removable drive of the file's size.
fn open_stick(stick: &str) -> Result<EmulatedBlockDevice, String> {
    let len = std::fs::metadata(stick)
        .map_err(|error| format!("cannot open {stick}: {error}"))?
        .len();
    EmulatedBlockDevice::open(Path::new(stick), facts(len / 512))
        .map_err(|error| format!("cannot open {stick}: {error}"))
}

fn facts(block_count: u64) -> DeviceFacts {
    DeviceFacts {
        vendor: "BootPilot".into(),
        product: "Image file".into(),
        block_size: 512,
        block_count,
        removable: true,
    }
}

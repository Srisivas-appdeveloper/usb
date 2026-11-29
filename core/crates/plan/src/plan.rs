//! The `plan.json` contract and its validator.

use bootpilot_catalog::{Catalog, Entry, Kind, Mode};
use bootpilot_usbio::guard::format_capacity;
use bootpilot_ventoy::install::{self, Identity, SECTOR};
use bootpilot_ventoy::library::IMAGES_FOLDER;
use bootpilot_ventoy::PINNED_RELEASE;
use serde::Deserialize;
use serde_json::{json, Value};

/// The value of `image` that stands for a file the user chooses on the
/// phone, as opposed to a catalog entry.
pub const OWN_FILE: &str = "own_file";

/// A plan is two short fields; anything longer is not one.
const MAX_PLAN_BYTES: usize = 1024;

/// Words in a field name that mean the plan tries to say which drive to
/// write.
const DEVICE_WORDS: [&str; 6] = ["device", "drive", "usb", "disk", "target", "volume"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Image {
    /// A file the user chooses on the phone.
    OwnFile,
    /// The catalog entry with this id.
    Catalog(String),
}

/// A plan that has passed the contract and the catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub image: Image,
    pub mode: Mode,
}

impl Plan {
    /// The plan as `plan.json`.
    pub fn to_json(&self) -> String {
        let image = match &self.image {
            Image::OwnFile => OWN_FILE,
            Image::Catalog(id) => id,
        };
        let mode = match self.mode {
            Mode::Raw => "raw",
            Mode::Multiboot => "multiboot",
        };
        json!({ "image": image, "mode": mode }).to_string()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fields {
    image: String,
    mode: Mode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCode {
    /// Not a plan: not JSON, a field missing, unknown or of the wrong kind.
    Invalid,
    /// The plan tries to say which drive to write.
    NamesDevice,
    /// The image is not in the catalog.
    UnknownImage,
    /// The catalog does not allow the image to be written this way.
    ModeNotAllowed,
    /// The image is larger than the drive can hold.
    ImageTooLarge,
    /// The multiboot drive has too little free space left.
    NoSpace,
}

impl ErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorCode::Invalid => "PLAN_INVALID",
            ErrorCode::NamesDevice => "PLAN_NAMES_DEVICE",
            ErrorCode::UnknownImage => "PLAN_UNKNOWN_IMAGE",
            ErrorCode::ModeNotAllowed => "PLAN_MODE_NOT_ALLOWED",
            ErrorCode::ImageTooLarge => "IMAGE_TOO_LARGE",
            ErrorCode::NoSpace => "NO_SPACE",
        }
    }

    fn hint(self, mode: Option<Mode>) -> &'static str {
        match (self, mode) {
            (ErrorCode::Invalid | ErrorCode::NamesDevice, _) => {
                "Build the plan again with the three questions, or by tapping the parts of \
                 the sentence."
            }
            (ErrorCode::UnknownImage, _) => {
                "Choose an image from the catalog, or a file of your own."
            }
            (ErrorCode::ModeNotAllowed, Some(Mode::Raw)) => {
                "Change the kind of drive to a multiboot drive."
            }
            (ErrorCode::ModeNotAllowed, _) => {
                "Change the kind of drive to a single bootable drive."
            }
            (ErrorCode::ImageTooLarge, _) => "Use a larger USB drive or a smaller image.",
            (ErrorCode::NoSpace, _) => "Delete an image from the drive, or use a larger drive.",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanError {
    pub code: ErrorCode,
    pub detail: String,
    pub hint: String,
}

impl PlanError {
    fn new(code: ErrorCode, mode: Option<Mode>, detail: impl Into<String>) -> Self {
        PlanError {
            code,
            detail: detail.into(),
            hint: code.hint(mode).to_string(),
        }
    }
}

impl std::fmt::Display for PlanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code.as_str(), self.detail)
    }
}

impl std::error::Error for PlanError {}

/// Reads a plan and checks it against the contract and the catalog.
pub fn parse(plan_json: &str, catalog: &Catalog) -> Result<Plan, PlanError> {
    let invalid = |detail: String| PlanError::new(ErrorCode::Invalid, None, detail);
    if plan_json.len() > MAX_PLAN_BYTES {
        return Err(invalid(format!(
            "the plan is {} bytes long; a plan is two short fields",
            plan_json.len()
        )));
    }
    // A field that names a drive is refused by name before anything else,
    // so that the refusal says what was attempted.
    let value: Value = serde_json::from_str(plan_json)
        .map_err(|error| invalid(format!("the plan is not valid JSON: {error}")))?;
    let Value::Object(object) = &value else {
        return Err(invalid("the plan is not a JSON object".to_string()));
    };
    if let Some(key) = object.keys().find(|key| {
        let key = key.to_ascii_lowercase();
        DEVICE_WORDS.iter().any(|word| key.contains(word))
    }) {
        return Err(PlanError::new(
            ErrorCode::NamesDevice,
            None,
            format!(
                "the plan has a field \"{key}\"; a plan cannot say which drive to write, \
                 that is only ever chosen on this phone"
            ),
        ));
    }
    // Parsed from the text again, because that also refuses a field given
    // twice.
    let fields: Fields = serde_json::from_str(plan_json)
        .map_err(|error| invalid(format!("the plan does not fit the contract: {error}")))?;

    if fields.image == OWN_FILE {
        return Ok(Plan {
            image: Image::OwnFile,
            mode: fields.mode,
        });
    }
    let entry = catalog.entry(&fields.image).map_err(|_| {
        PlanError::new(
            ErrorCode::UnknownImage,
            None,
            format!(
                "there is no image called \"{}\" in the catalog",
                fields.image
            ),
        )
    })?;
    if !entry.allows(fields.mode) {
        return Err(PlanError::new(
            ErrorCode::ModeNotAllowed,
            Some(fields.mode),
            match fields.mode {
                Mode::Raw => format!(
                    "{} cannot be written as a single bootable drive",
                    title(entry)
                ),
                Mode::Multiboot => {
                    format!("{} cannot be copied onto a multiboot drive", title(entry))
                }
            },
        ));
    }
    Ok(Plan {
        image: Image::Catalog(entry.id.clone()),
        mode: fields.mode,
    })
}

/// A catalog entry as it is named to the user.
pub fn title(entry: &Entry) -> String {
    format!("{} {}", entry.name, entry.version)
}

/// The image file a plan would write, as far as it is known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageFacts {
    pub name: String,
    pub bytes: Option<u64>,
}

/// What a drive holds now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DriveLayout {
    /// Not a multiboot drive.
    Plain,
    /// A multiboot drive whose images can be managed.
    Multiboot {
        /// Images in the drive's images folder.
        images: usize,
        /// Images outside it, in the top folder.
        loose: usize,
        /// The largest image that can still be added.
        room_bytes: u64,
    },
    /// A multiboot drive whose images cannot be listed or added to.
    MultibootUnmanaged,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriveFacts {
    /// The drive as it names itself, with its capacity.
    pub name: String,
    pub capacity_bytes: u64,
    pub layout: DriveLayout,
}

/// What is known around a plan when it is checked. Both parts may be
/// missing: a plan can be checked before a file or a drive is chosen.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Context {
    /// The file on the phone that would be written: the user's own, or
    /// the downloaded one of a catalog entry.
    pub image: Option<ImageFacts>,
    pub drive: Option<DriveFacts>,
}

/// A plan that may be carried out, with everything said about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Validated {
    pub plan: Plan,
    /// The image as it is named to the user.
    pub image_title: String,
    /// What carrying the plan out does, in one or two sentences.
    pub summary: String,
    /// Whether carrying it out erases the drive. `None` while that
    /// depends on a drive that has not been chosen.
    pub erases_drive: Option<bool>,
    pub warnings: Vec<String>,
    /// What to do with the finished drive, in order.
    pub next_steps: Vec<String>,
}

/// How large an image a drive of `capacity_bytes` holds once it has been
/// set up as a multiboot drive, or `None` if it is too small or too large
/// to be one.
fn room_as_multiboot(capacity_bytes: u64) -> Option<u64> {
    let identity = Identity {
        disk_id: [0; 16],
        signature: [0; 4],
        volume_serial: 0,
    };
    let layout = install::Plan::new(capacity_bytes / SECTOR as u64, identity).ok()?;
    layout.image_room().ok()
}

fn capitalised(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// Checks a plan against the contract, the catalog and what is known of
/// the image file and the drive. Everything the user is told about the
/// plan is written here.
pub fn validate(
    plan_json: &str,
    catalog: &Catalog,
    context: &Context,
) -> Result<Validated, PlanError> {
    let plan = parse(plan_json, catalog)?;
    let entry = match &plan.image {
        Image::OwnFile => None,
        // `parse` found the entry, so it is there.
        Image::Catalog(id) => catalog.entry(id).ok(),
    };
    let image_title = match (entry, &context.image) {
        (Some(entry), _) => title(entry),
        (None, Some(file)) => file.name.clone(),
        (None, None) => "the image you choose".to_string(),
    };
    let image_bytes = context
        .image
        .as_ref()
        .and_then(|file| file.bytes)
        .or_else(|| entry.and_then(|entry| entry.size_bytes));
    let drive = context.drive.as_ref();
    let adding = matches!(
        (plan.mode, drive.map(|drive| &drive.layout)),
        (Mode::Multiboot, Some(DriveLayout::Multiboot { .. }))
    );

    if let (Some(bytes), Some(drive)) = (image_bytes, drive) {
        let too_large = |holds: String| {
            PlanError::new(
                ErrorCode::ImageTooLarge,
                Some(plan.mode),
                format!("{image_title} is {} but {holds}", format_capacity(bytes)),
            )
        };
        match (plan.mode, &drive.layout) {
            (Mode::Raw, _) => {
                if bytes > drive.capacity_bytes {
                    return Err(too_large(format!(
                        "the drive holds only {}",
                        format_capacity(drive.capacity_bytes)
                    )));
                }
            }
            (Mode::Multiboot, DriveLayout::Multiboot { room_bytes, .. }) => {
                if bytes > *room_bytes {
                    return Err(PlanError::new(
                        ErrorCode::NoSpace,
                        Some(plan.mode),
                        format!(
                            "{image_title} is {} but the multiboot drive has room for only {}",
                            format_capacity(bytes),
                            format_capacity(*room_bytes)
                        ),
                    ));
                }
            }
            (Mode::Multiboot, _) => match room_as_multiboot(drive.capacity_bytes) {
                Some(room) if bytes <= room => {}
                Some(room) => {
                    return Err(too_large(format!(
                        "a multiboot drive made from this drive holds {}",
                        format_capacity(room)
                    )))
                }
                None => {
                    return Err(too_large(
                        "this drive cannot be made a multiboot drive at its size".to_string(),
                    ))
                }
            },
        }
    }

    let drive_name = drive.map_or("the drive you choose", |drive| drive.name.as_str());
    let ventoy = PINNED_RELEASE.version;
    let (summary, erases_drive) = match (plan.mode, drive) {
        (Mode::Raw, _) => (
            format!(
                "{} will be erased and {image_title} written over all of it. It then starts \
                 that one system.",
                capitalised(drive_name)
            ),
            Some(true),
        ),
        (Mode::Multiboot, Some(_)) if adding => (
            format!(
                "{image_title} will be copied into the {IMAGES_FOLDER} folder of {drive_name} \
                 as one more image. Nothing on the drive is erased, and no file outside that \
                 folder is touched."
            ),
            Some(false),
        ),
        (Mode::Multiboot, Some(_)) => (
            format!(
                "{} will be erased, everything on it included, and set up as a multiboot drive \
                 with Ventoy {ventoy}. {image_title} is then copied into its {IMAGES_FOLDER} \
                 folder. Afterwards more images can be added without erasing, and your own \
                 files can be copied onto the drive beside that folder.",
                capitalised(drive_name)
            ),
            Some(true),
        ),
        (Mode::Multiboot, None) => (
            format!(
                "{image_title} will be copied into the {IMAGES_FOLDER} folder of a multiboot \
                 drive. A drive that is not one yet is erased first, everything on it included, \
                 and set up with Ventoy {ventoy}; your own files can be copied onto it \
                 afterwards."
            ),
            None,
        ),
    };

    let mut warnings = Vec::new();
    if let Some(DriveLayout::Multiboot { images, loose, .. }) = drive.map(|drive| &drive.layout) {
        let all = images + loose;
        match plan.mode {
            Mode::Raw if all == 0 => warnings.push(
                "This is a multiboot drive. Writing a single bootable drive over it removes \
                 Ventoy and every other file from it."
                    .to_string(),
            ),
            Mode::Raw => warnings.push(format!(
                "This is a multiboot drive holding {all} {}. Writing a single bootable drive \
                 over it erases {} and every other file on it.",
                if all == 1 { "image" } else { "images" },
                if all == 1 { "it" } else { "all of them" },
            )),
            Mode::Multiboot if *loose > 0 => warnings.push(format!(
                "{loose} {} on this drive {} outside the {IMAGES_FOLDER} folder. Once that \
                 folder is in use, the boot menu lists only what is in it. Nothing is moved \
                 or deleted by adding an image; the drive's sheet offers to move {} into the \
                 folder.",
                if *loose == 1 { "image" } else { "images" },
                if *loose == 1 { "is" } else { "are" },
                if *loose == 1 { "it" } else { "them" },
            )),
            Mode::Multiboot => {}
        }
    }

    let mut next_steps = vec![
        "Unplug the drive from the phone once BootPilot says it is done.".to_string(),
        "Plug it into the computer while that is switched off. Switch it on and press its \
         boot-menu key straight away; the laptop advisor lists the key for common makes."
            .to_string(),
        match plan.mode {
            Mode::Raw => "Choose the USB drive in the boot menu.".to_string(),
            Mode::Multiboot => {
                "Choose the USB drive in the boot menu, then the image in Ventoy's list."
                    .to_string()
            }
        },
    ];
    if entry.is_some_and(|entry| entry.kind == Kind::Windows) {
        next_steps.push(WINDOWS_11_NOTE.to_string());
    }

    Ok(Validated {
        plan,
        image_title,
        summary,
        erases_drive,
        warnings,
        next_steps,
    })
}

/// Microsoft's minimum requirements, as quoted in
/// `data/laptops.sources.md`.
pub const WINDOWS_11_NOTE: &str =
    "Windows 11 Setup asks for UEFI firmware that is Secure Boot capable and for a TPM of \
     version 2.0. If it says the computer does not meet the requirements, the TPM may be \
     switched off in the firmware settings; the laptop advisor says where some makers put it.";

/// The contract as a JSON Schema for `catalog`: a flat object of enums,
/// using only `type`, `enum`, `required` and `additionalProperties`.
pub fn schema_json(catalog: &Catalog) -> String {
    let mut images = vec![OWN_FILE.to_string()];
    images.extend(catalog.entries.iter().map(|entry| entry.id.clone()));
    let schema = json!({
        "type": "object",
        "properties": {
            "image": { "type": "string", "enum": images },
            "mode": { "type": "string", "enum": ["raw", "multiboot"] },
        },
        "required": ["image", "mode"],
        "additionalProperties": false,
    });
    let mut text = serde_json::to_string_pretty(&schema).expect("a JSON value serialises");
    text.push('\n');
    text
}

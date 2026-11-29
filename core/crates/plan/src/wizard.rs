//! The rules of the three-question wizard.
//!
//! 1. What is the drive for? ([`Goal`])
//! 2. Which image? ([`images`])
//! 3. Only this, or several on one drive? ([`layouts`])
//!
//! The answers make a plan ([`plan_json`]), which goes through the same
//! validator as any other plan. The wizard never asks about the drive.

use bootpilot_catalog::{Catalog, Entry, Kind, Mode};

use crate::plan::{parse, title, ErrorCode, Image, Plan, PlanError, OWN_FILE};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Goal {
    /// Try or install Linux.
    Linux,
    /// Install Windows.
    Windows,
    /// Repair a computer or rescue files.
    Repair,
    /// Write an image file that is on the phone already.
    OwnFile,
}

/// The catalog entries that answer the second question for `goal`, in
/// catalog order. Empty for [`Goal::OwnFile`], where the answer is a file.
pub fn images(catalog: &Catalog, goal: Goal) -> Vec<&Entry> {
    let kind = match goal {
        Goal::Linux => Kind::Linux,
        Goal::Windows => Kind::Windows,
        Goal::Repair => Kind::Rescue,
        Goal::OwnFile => return Vec::new(),
    };
    catalog
        .entries
        .iter()
        .filter(|entry| entry.kind == kind)
        .collect()
}

/// One answer to the third question.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub mode: Mode,
    /// Whether the image may be written this way.
    pub allowed: bool,
    pub title: String,
    /// What the answer means, or why it is not open for this image.
    pub detail: String,
}

/// The answers to the third question for `image`, a catalog id or
/// [`OWN_FILE`]. Both are always listed; one that the catalog does not
/// allow for the image says so.
pub fn layouts(catalog: &Catalog, image: &str) -> Result<Vec<Layout>, PlanError> {
    let name = match catalog.entry(image) {
        Ok(entry) => title(entry),
        Err(_) => "This image".to_string(),
    };
    let mut layouts = Vec::new();
    for mode in [Mode::Raw, Mode::Multiboot] {
        let allowed = match parse(&plan_for(image, mode).to_json(), catalog) {
            Ok(_) => true,
            Err(error) if error.code == ErrorCode::ModeNotAllowed => false,
            Err(error) => return Err(error),
        };
        let (title, detail) = match (mode, allowed) {
            (Mode::Raw, true) => (
                "Only this",
                "The image is written over the whole drive, which then starts that one \
                 system. The drive is erased."
                    .to_string(),
            ),
            (Mode::Raw, false) => (
                "Only this",
                format!("Not possible: {name} only starts from a multiboot drive."),
            ),
            (Mode::Multiboot, true) => (
                "Several, to choose from",
                "The drive is set up once with Ventoy and the image copied onto it as a \
                 file. More images can be added later, and you pick one when the computer \
                 starts."
                    .to_string(),
            ),
            (Mode::Multiboot, false) => (
                "Several, to choose from",
                format!("Not possible: {name} is only offered as a single bootable drive."),
            ),
        };
        layouts.push(Layout {
            mode,
            allowed,
            title: title.to_string(),
            detail,
        });
    }
    Ok(layouts)
}

/// The plan the answers make, as `plan.json`. Refused like any other plan
/// if the catalog does not allow it.
pub fn plan_json(catalog: &Catalog, image: &str, mode: Mode) -> Result<String, PlanError> {
    Ok(parse(&plan_for(image, mode).to_json(), catalog)?.to_json())
}

fn plan_for(image: &str, mode: Mode) -> Plan {
    Plan {
        image: if image == OWN_FILE {
            Image::OwnFile
        } else {
            Image::Catalog(image.to_string())
        },
        mode,
    }
}

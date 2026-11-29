//! What BootPilot is asked to do, and the rules it is held to.
//!
//! * [`plan`] is the `plan.json` contract: two enum fields, an image and a
//!   kind of drive. Whatever writes a plan (the wizard here, the sentence
//!   on the home screen, later a language model) can say nothing else. A
//!   plan never names a drive: the drive is chosen by the user on the
//!   phone and nowhere else. The validator checks a plan against the
//!   catalog and the drive, and writes every summary and warning shown
//!   about it.
//! * [`wizard`] holds the rules of the three-question wizard, which ends
//!   in such a plan.
//! * [`advisor`] searches the bundled list of laptop boot keys.

pub mod advisor;
pub mod plan;
pub mod wizard;

pub use bootpilot_catalog::Mode;
pub use plan::{
    schema_json, validate, Context, DriveFacts, DriveLayout, ErrorCode, Image, ImageFacts, Plan,
    PlanError, Validated, OWN_FILE,
};

#[cfg(test)]
mod tests;

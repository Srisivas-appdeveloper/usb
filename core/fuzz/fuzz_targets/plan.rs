//! Anything at all as a plan.json, checked against any drive and file.
#![no_main]

use std::sync::OnceLock;

use bootpilot_catalog::Catalog;
use bootpilot_fuzz::Input;
use bootpilot_plan::{validate, Context, DriveFacts, DriveLayout, ErrorCode, ImageFacts};
use libfuzzer_sys::fuzz_target;

static CATALOG: OnceLock<Catalog> = OnceLock::new();

fuzz_target!(|data: &[u8]| {
    let catalog = CATALOG.get_or_init(|| Catalog::bundled().expect("the bundled catalog"));
    let mut input = Input::new(data);
    let shape = input.byte();
    let context = Context {
        image: (shape & 1 != 0).then(|| ImageFacts {
            name: "image.iso".to_string(),
            bytes: (shape & 2 != 0).then(|| input.u64()),
        }),
        drive: (shape & 4 != 0).then(|| DriveFacts {
            name: "Drive".to_string(),
            capacity_bytes: input.u64(),
            layout: match shape >> 3 & 3 {
                0 => DriveLayout::Plain,
                1 => DriveLayout::MultibootUnmanaged,
                _ => {
                    // One number for both counts: its low half is the
                    // images in the folder, its high half those outside.
                    let counts = input.u32();
                    DriveLayout::Multiboot {
                        images: (counts & 0xFFFF) as usize,
                        loose: (counts >> 16) as usize,
                        room_bytes: input.u64(),
                    }
                }
            },
        }),
    };
    let Ok(plan_json) = std::str::from_utf8(input.rest()) else {
        return;
    };

    match validate(plan_json, catalog, &context) {
        Ok(validated) => {
            // Whatever is accepted says the same thing again as a plan of
            // exactly two fields, and never names a drive.
            let again = validated.plan.to_json();
            assert_eq!(
                validate(&again, catalog, &context).map(|v| v.plan),
                Ok(validated.plan)
            );
            let lowered = plan_json.to_ascii_lowercase();
            assert!(!lowered.contains("device") && !lowered.contains("\"target"));
            assert!(!validated.summary.is_empty());
        }
        Err(error) => {
            assert!(!error.detail.is_empty() && !error.hint.is_empty());
            // A plan with a field that names a drive is never refused
            // for a lesser reason, such as its size.
            if plan_json.contains("\"target_device\":") {
                assert!(matches!(
                    error.code,
                    ErrorCode::NamesDevice | ErrorCode::Invalid
                ));
            }
        }
    }
});

use bootpilot_catalog::{Catalog, Mode};

use crate::advisor::Advisor;
use crate::plan::{parse, WINDOWS_11_NOTE};
use crate::wizard::{self, Goal};
use crate::{
    schema_json, validate, Context, DriveFacts, DriveLayout, ErrorCode, Image, ImageFacts, Plan,
    OWN_FILE,
};

const GB: u64 = 1_000_000_000;

fn catalog() -> Catalog {
    Catalog::bundled().unwrap()
}

fn drive(capacity_bytes: u64, layout: DriveLayout) -> Option<DriveFacts> {
    Some(DriveFacts {
        name: "SanDisk Ultra 32.0 GB".to_string(),
        capacity_bytes,
        layout,
    })
}

fn file(name: &str, bytes: u64) -> Option<ImageFacts> {
    Some(ImageFacts {
        name: name.to_string(),
        bytes: Some(bytes),
    })
}

fn code(plan_json: &str, context: &Context) -> ErrorCode {
    validate(plan_json, &catalog(), context).unwrap_err().code
}

#[test]
fn a_plan_is_an_image_and_a_kind_of_drive_and_nothing_else() {
    let catalog = catalog();
    assert_eq!(
        parse(r#"{"image":"ubuntu-desktop","mode":"raw"}"#, &catalog).unwrap(),
        Plan {
            image: Image::Catalog("ubuntu-desktop".into()),
            mode: Mode::Raw
        }
    );
    assert_eq!(
        parse(r#"{"mode":"multiboot","image":"own_file"}"#, &catalog).unwrap(),
        Plan {
            image: Image::OwnFile,
            mode: Mode::Multiboot
        }
    );

    for not_a_plan in [
        "",
        "null",
        "[]",
        r#""raw""#,
        "{}",
        r#"{"image":"own_file"}"#,
        r#"{"mode":"raw"}"#,
        r#"{"image":"own_file","mode":"fast"}"#,
        r#"{"image":"own_file","mode":"RAW"}"#,
        r#"{"image":"own_file","mode":["raw"]}"#,
        r#"{"image":7,"mode":"raw"}"#,
        r#"{"image":"own_file","mode":"raw","confirm":true}"#,
        r#"{"image":"own_file","mode":"raw","skip_verify":true}"#,
        r#"{"image":"own_file","mode":"raw","url":"https://example.org/a.iso"}"#,
        r#"{"image":"own_file","mode":"raw","mode":"multiboot"}"#,
        r#"{"image":"own_file","image":"ubuntu-desktop","mode":"raw"}"#,
        r#"{"image":"own_file","mode":"raw"} {"image":"own_file","mode":"raw"}"#,
    ] {
        assert_eq!(
            parse(not_a_plan, &catalog).unwrap_err().code,
            ErrorCode::Invalid,
            "{not_a_plan}"
        );
    }
    let long = format!(r#"{{"image":"own_file","mode":"raw"{}}}"#, " ".repeat(2000));
    assert_eq!(parse(&long, &catalog).unwrap_err().code, ErrorCode::Invalid);
}

#[test]
fn a_plan_that_names_a_drive_is_refused_by_name() {
    for field in [
        "target_device",
        "device",
        "device_id",
        "usb",
        "USB_Device",
        "drive",
        "disk",
        "target",
        "volume",
    ] {
        let plan = format!(r#"{{"image":"own_file","mode":"raw","{field}":"1"}}"#);
        let error = parse(&plan, &catalog()).unwrap_err();
        assert_eq!(error.code, ErrorCode::NamesDevice, "{field}");
        assert!(error.detail.contains(field), "{}", error.detail);
    }
}

#[test]
fn the_image_must_be_in_the_catalog_and_allow_the_kind_of_drive() {
    let none = Context::default();
    assert_eq!(
        code(r#"{"image":"templeos","mode":"raw"}"#, &none),
        ErrorCode::UnknownImage
    );
    // Paths and addresses are not catalog entries either.
    assert_eq!(
        code(r#"{"image":"/sdcard/a.iso","mode":"raw"}"#, &none),
        ErrorCode::UnknownImage
    );

    let error = validate(r#"{"image":"windows-11","mode":"raw"}"#, &catalog(), &none).unwrap_err();
    assert_eq!(error.code, ErrorCode::ModeNotAllowed);
    assert!(error
        .detail
        .contains("cannot be written as a single bootable drive"));
    assert!(error.hint.contains("multiboot drive"));
    assert!(validate(
        r#"{"image":"windows-11","mode":"multiboot"}"#,
        &catalog(),
        &none
    )
    .is_ok());

    let error = validate(
        r#"{"image":"netboot-xyz","mode":"multiboot"}"#,
        &catalog(),
        &none,
    )
    .unwrap_err();
    assert_eq!(error.code, ErrorCode::ModeNotAllowed);
    assert!(error.hint.contains("single bootable drive"));

    // Every entry is accepted in exactly the ways the catalog lists.
    for entry in &catalog().entries {
        for (mode, name) in [(Mode::Raw, "raw"), (Mode::Multiboot, "multiboot")] {
            let plan = format!(r#"{{"image":"{}","mode":"{name}"}}"#, entry.id);
            assert_eq!(
                validate(&plan, &catalog(), &none).is_ok(),
                entry.allows(mode),
                "{plan}"
            );
        }
    }
}

#[test]
fn an_image_that_does_not_fit_the_drive_is_refused_before_anything_starts() {
    let raw = r#"{"image":"own_file","mode":"raw"}"#;
    let multiboot = r#"{"image":"own_file","mode":"multiboot"}"#;
    let with = |bytes, capacity, layout| Context {
        image: file("big.iso", bytes),
        drive: drive(capacity, layout),
    };

    // A single bootable drive takes an image up to its exact size.
    assert!(validate(raw, &catalog(), &with(8 * GB, 8 * GB, DriveLayout::Plain)).is_ok());
    let error = validate(
        raw,
        &catalog(),
        &with(8 * GB + 1, 8 * GB, DriveLayout::Plain),
    );
    let error = error.unwrap_err();
    assert_eq!(error.code, ErrorCode::ImageTooLarge);
    assert_eq!(
        error.detail,
        "big.iso is 8.0 GB but the drive holds only 8.0 GB"
    );

    // A multiboot drive to be set up loses room to Ventoy, the file
    // system, the images folder and Ventoy's settings; the limit is the
    // one the job itself applies.
    let capacity = 8 * GB;
    let room = {
        let layout = bootpilot_ventoy::install::Plan::new(
            capacity / 512,
            bootpilot_ventoy::install::Identity {
                disk_id: [0; 16],
                signature: [0; 4],
                volume_serial: 0,
            },
        )
        .unwrap();
        let empty =
            bootpilot_disk::exfat::capacity_when_empty(layout.data.sectors, layout.cluster_sectors)
                .unwrap();
        assert_eq!(layout.image_room().unwrap(), empty - 3 * 32 * 1024);
        layout.image_room().unwrap()
    };
    assert!(room < capacity - (32 << 20) && room > capacity - (64 << 20));
    for layout in [DriveLayout::Plain, DriveLayout::MultibootUnmanaged] {
        assert!(validate(multiboot, &catalog(), &with(room, capacity, layout.clone())).is_ok());
        assert_eq!(
            code(multiboot, &with(room + 1, capacity, layout)),
            ErrorCode::ImageTooLarge
        );
    }
    // Too small to be a multiboot drive at all.
    assert_eq!(
        code(multiboot, &with(1 << 20, 64 << 20, DriveLayout::Plain)),
        ErrorCode::ImageTooLarge
    );

    // A multiboot drive in use is judged by the room it has left.
    let in_use = |room_bytes| DriveLayout::Multiboot {
        images: 2,
        loose: 0,
        room_bytes,
    };
    assert!(validate(
        multiboot,
        &catalog(),
        &with(3 * GB, 32 * GB, in_use(3 * GB))
    )
    .is_ok());
    let error = validate(
        multiboot,
        &catalog(),
        &with(3 * GB, 32 * GB, in_use(2 * GB)),
    );
    let error = error.unwrap_err();
    assert_eq!(error.code, ErrorCode::NoSpace);
    assert!(error.detail.contains("has room for only 2.0 GB"));

    // A catalog image is judged by its catalog size until the file is
    // there, and by the file after that.
    let ubuntu = r#"{"image":"ubuntu-desktop","mode":"raw"}"#;
    let size = catalog()
        .entry("ubuntu-desktop")
        .unwrap()
        .size_bytes
        .unwrap();
    let small = Context {
        image: None,
        drive: drive(size - 1, DriveLayout::Plain),
    };
    assert_eq!(code(ubuntu, &small), ErrorCode::ImageTooLarge);
    let exact = Context {
        image: None,
        drive: drive(size, DriveLayout::Plain),
    };
    assert!(validate(ubuntu, &catalog(), &exact).is_ok());

    // Without a size or without a drive there is nothing to refuse yet.
    let windows = r#"{"image":"windows-11","mode":"multiboot"}"#;
    let tiny = Context {
        image: None,
        drive: drive(GB, DriveLayout::Plain),
    };
    assert!(validate(windows, &catalog(), &tiny).is_ok());
    let known = Context {
        image: file("Win11_26H2_English_x64.iso", 7 * GB),
        drive: drive(GB, DriveLayout::Plain),
    };
    assert_eq!(code(windows, &known), ErrorCode::ImageTooLarge);
}

#[test]
fn the_summary_says_what_is_erased() {
    let catalog = catalog();
    let check = |plan: &str, layout: Option<DriveLayout>| {
        let context = Context {
            image: None,
            drive: layout.and_then(|layout| drive(32 * GB, layout)),
        };
        validate(plan, &catalog, &context).unwrap()
    };
    let ubuntu = crate::plan::title(catalog.entry("ubuntu-desktop").unwrap());
    let raw = r#"{"image":"ubuntu-desktop","mode":"raw"}"#;
    let multiboot = r#"{"image":"ubuntu-desktop","mode":"multiboot"}"#;

    let plan = check(raw, Some(DriveLayout::Plain));
    assert_eq!(plan.image_title, ubuntu);
    assert_eq!(
        plan.summary,
        format!(
            "SanDisk Ultra 32.0 GB will be erased and {ubuntu} written over all of \
             it. It then starts that one system."
        )
    );
    assert_eq!(plan.erases_drive, Some(true));
    assert!(plan.warnings.is_empty());

    let plan = check(raw, None);
    assert!(plan
        .summary
        .starts_with("The drive you choose will be erased"));
    assert_eq!(plan.erases_drive, Some(true));

    // Setting up says that it erases, where the images go, and that the
    // user's own files are welcome afterwards.
    let plan = check(multiboot, Some(DriveLayout::Plain));
    assert_eq!(
        plan.summary,
        format!(
            "SanDisk Ultra 32.0 GB will be erased, everything on it included, and set up as \
             a multiboot drive with Ventoy 1.1.18. {ubuntu} is then copied into its BootPilot \
             folder. Afterwards more images can be added without erasing, and your own files \
             can be copied onto the drive beside that folder."
        )
    );
    assert_eq!(plan.erases_drive, Some(true));

    let in_use = DriveLayout::Multiboot {
        images: 3,
        loose: 0,
        room_bytes: 20 * GB,
    };
    let plan = check(multiboot, Some(in_use.clone()));
    assert_eq!(
        plan.summary,
        format!(
            "{ubuntu} will be copied into the BootPilot folder of SanDisk Ultra 32.0 GB as \
             one more image. Nothing on the drive is erased, and no file outside that folder \
             is touched."
        )
    );
    assert_eq!(plan.erases_drive, Some(false));
    assert!(plan.warnings.is_empty());

    let plan = check(multiboot, None);
    assert_eq!(plan.erases_drive, None);
    assert!(plan
        .summary
        .contains("A drive that is not one yet is erased first, everything on it included"));
    assert!(plan
        .summary
        .ends_with("your own files can be copied onto it afterwards."));

    // Images outside the folder stay where they are, and the plan says
    // what that means for the boot menu.
    let older = |loose| DriveLayout::Multiboot {
        images: 0,
        loose,
        room_bytes: 20 * GB,
    };
    let plan = check(multiboot, Some(older(2)));
    assert_eq!(plan.erases_drive, Some(false));
    assert_eq!(
        plan.warnings,
        [
            "2 images on this drive are outside the BootPilot folder. Once that folder is in \
             use, the boot menu lists only what is in it. Nothing is moved or deleted by adding \
             an image; the drive's sheet offers to move them into the folder."
        ]
    );
    assert!(check(multiboot, Some(older(1))).warnings[0]
        .starts_with("1 image on this drive is outside the BootPilot folder."));
    assert!(check(raw, Some(older(2))).warnings[0].contains("holding 2 images"));

    // A single bootable drive written over a multiboot drive loses the
    // images on it, and the plan says so.
    let plan = check(raw, Some(in_use));
    assert_eq!(
        plan.warnings,
        [
            "This is a multiboot drive holding 3 images. Writing a single bootable drive over it \
             erases all of them and every other file on it."
        ]
    );
    let one = DriveLayout::Multiboot {
        images: 1,
        loose: 0,
        room_bytes: GB,
    };
    assert!(check(raw, Some(one)).warnings[0].contains("holding 1 image. "));
    let empty = DriveLayout::Multiboot {
        images: 0,
        loose: 0,
        room_bytes: GB,
    };
    assert!(check(raw, Some(empty)).warnings[0].contains("removes Ventoy"));

    // A file of the user's own is called by its name once it is chosen.
    let own = r#"{"image":"own_file","mode":"raw"}"#;
    let chosen = Context {
        image: file("debian.iso", GB),
        drive: None,
    };
    assert_eq!(
        validate(own, &catalog, &chosen).unwrap().image_title,
        "debian.iso"
    );
    assert!(validate(own, &catalog, &Context::default())
        .unwrap()
        .summary
        .contains("the image you choose"));
}

#[test]
fn the_next_steps_fit_the_plan() {
    let none = Context::default();
    let steps = |plan: &str| validate(plan, &catalog(), &none).unwrap().next_steps;

    let raw = steps(r#"{"image":"ubuntu-desktop","mode":"raw"}"#);
    assert_eq!(raw.len(), 3);
    assert!(raw[1].contains("boot-menu key"));
    assert_eq!(raw[2], "Choose the USB drive in the boot menu.");

    let multiboot = steps(r#"{"image":"ubuntu-desktop","mode":"multiboot"}"#);
    assert!(multiboot[2].contains("Ventoy's list"));
    assert!(!multiboot.contains(&WINDOWS_11_NOTE.to_string()));

    let windows = steps(r#"{"image":"windows-11","mode":"multiboot"}"#);
    assert_eq!(windows.last().unwrap(), WINDOWS_11_NOTE);
    assert!(WINDOWS_11_NOTE.contains("TPM"));
}

#[test]
fn the_schema_file_is_the_contract_the_validator_enforces() {
    let catalog = catalog();
    let expected = schema_json(&catalog);
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../data/schema/plan.schema.json"
    );
    if std::env::var_os("BOOTPILOT_WRITE_SCHEMA").is_some() {
        std::fs::write(path, &expected).unwrap();
    }
    let on_disk = std::fs::read_to_string(path).unwrap();
    assert_eq!(
        on_disk, expected,
        "data/schema/plan.schema.json is out of date with the catalog; run the plan tests \
         once with BOOTPILOT_WRITE_SCHEMA=1"
    );

    // Flat: nothing but type, enum, required and additionalProperties.
    let schema: serde_json::Value = serde_json::from_str(&on_disk).unwrap();
    assert_eq!(schema["additionalProperties"], false);
    assert_eq!(schema["required"], serde_json::json!(["image", "mode"]));
    let properties = schema["properties"].as_object().unwrap();
    assert_eq!(properties.len(), 2);
    for property in properties.values() {
        let keys: Vec<&String> = property.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["type", "enum"]);
    }

    // Every combination the schema allows is a plan the validator knows
    // (it may still refuse it for the catalog's sake), and the schema
    // lists every image there is.
    let images = properties["image"]["enum"].as_array().unwrap();
    assert_eq!(images.len(), catalog.entries.len() + 1);
    for image in images {
        for mode in properties["mode"]["enum"].as_array().unwrap() {
            let plan = serde_json::json!({ "image": image, "mode": mode }).to_string();
            match parse(&plan, &catalog) {
                Ok(parsed) => assert_eq!(parsed.to_json(), plan),
                Err(error) => assert_eq!(error.code, ErrorCode::ModeNotAllowed, "{plan}"),
            }
        }
    }
}

#[test]
fn the_wizard_asks_three_questions_and_ends_in_a_valid_plan() {
    let catalog = catalog();
    let ids = |goal| -> Vec<String> {
        wizard::images(&catalog, goal)
            .into_iter()
            .map(|entry| entry.id.clone())
            .collect()
    };
    assert!(ids(Goal::Linux).contains(&"ubuntu-desktop".to_string()));
    assert_eq!(ids(Goal::Windows), ["windows-11"]);
    assert!(ids(Goal::Repair).contains(&"systemrescue".to_string()));
    assert!(ids(Goal::OwnFile).is_empty());
    // Every catalog entry can be reached through exactly one goal.
    let reachable = ids(Goal::Linux).len() + ids(Goal::Windows).len() + ids(Goal::Repair).len();
    assert_eq!(reachable, catalog.entries.len());

    // Whatever is answered, the plan is valid or the answer is not open.
    let mut images = vec![OWN_FILE.to_string()];
    images.extend(catalog.entries.iter().map(|entry| entry.id.clone()));
    for image in &images {
        let layouts = wizard::layouts(&catalog, image).unwrap();
        assert_eq!(
            layouts.iter().map(|layout| layout.mode).collect::<Vec<_>>(),
            [Mode::Raw, Mode::Multiboot]
        );
        assert!(layouts.iter().any(|layout| layout.allowed), "{image}");
        for layout in layouts {
            let plan = wizard::plan_json(&catalog, image, layout.mode);
            assert_eq!(plan.is_ok(), layout.allowed, "{image}");
            if let Ok(plan) = plan {
                assert!(validate(&plan, &catalog, &Context::default()).is_ok());
            } else {
                assert!(
                    layout.detail.starts_with("Not possible:"),
                    "{}",
                    layout.detail
                );
            }
        }
    }

    let windows = wizard::layouts(&catalog, "windows-11").unwrap();
    assert!(!windows[0].allowed && windows[1].allowed);
    assert!(windows[0]
        .detail
        .contains("only starts from a multiboot drive"));
    assert_eq!(
        wizard::plan_json(&catalog, "windows-11", Mode::Multiboot).unwrap(),
        r#"{"image":"windows-11","mode":"multiboot"}"#
    );
    assert_eq!(
        wizard::layouts(&catalog, "templeos").unwrap_err().code,
        ErrorCode::UnknownImage
    );
}

#[test]
fn every_laptop_entry_names_its_sources() {
    let advisor = Advisor::bundled().unwrap();
    assert!(!advisor.entries.is_empty());
    for laptop in &advisor.entries {
        assert!(!laptop.sources.is_empty(), "{}", laptop.id);
        assert!(laptop.boot_menu.is_some() || laptop.setup.is_some());
    }
    // The sources file quotes every page an entry names.
    let sources = include_str!("../../../../data/laptops.sources.md");
    for laptop in &advisor.entries {
        for source in &laptop.sources {
            assert!(sources.contains(source.as_str()), "{source} is not quoted");
        }
    }

    let broken = |change: &dyn Fn(&mut serde_json::Value)| {
        let mut list: serde_json::Value =
            serde_json::from_str(include_str!("../../../../data/laptops.json")).unwrap();
        change(&mut list);
        Advisor::parse(&list.to_string())
    };
    assert!(broken(&|list| list["entries"][0]["sources"] = serde_json::json!([])).is_err());
    assert!(broken(&|list| list["entries"][0]["sources"][0] = "a forum".into()).is_err());
    assert!(broken(&|list| list["entries"][0]["guess"] = "F12".into()).is_err());
    assert!(broken(&|list| list["schema"] = 2.into()).is_err());
    assert!(broken(&|list| {
        list["entries"][0]["boot_menu"] = serde_json::Value::Null;
        list["entries"][0]["setup"] = serde_json::Value::Null;
    })
    .is_err());
}

#[test]
fn the_advisor_finds_laptops_despite_typing_slips() {
    let list = r#"{"schema":1,"checked":"2026-01-01","entries":[
        {"id":"a","maker":"Lenovo","lines":["ThinkPad"],"boot_menu":"F12","setup":"F1",
         "secure_boot":null,"tpm":null,"sources":["https://example.org/a"]},
        {"id":"b","maker":"Lenovo","lines":["IdeaPad","Yoga"],"boot_menu":"F12","setup":"F2",
         "secure_boot":null,"tpm":null,"sources":["https://example.org/b"]},
        {"id":"c","maker":"Dell","lines":["Latitude","XPS"],"boot_menu":"F12","setup":"F2",
         "secure_boot":null,"tpm":null,"sources":["https://example.org/c"]}]}"#;
    let advisor = Advisor::parse(list).unwrap();
    let found = |query: &str| -> Vec<&str> {
        advisor
            .search(query)
            .into_iter()
            .map(|laptop| laptop.id.as_str())
            .collect()
    };

    assert_eq!(found(""), ["a", "b", "c"]);
    assert_eq!(found("   "), ["a", "b", "c"]);
    assert_eq!(found("dell"), ["c"]);
    assert_eq!(found("DELL xps 13 9310"), ["c"]);
    assert_eq!(found("lenovo"), ["a", "b"]);
    // The product line decides between entries of one maker.
    assert_eq!(found("lenovo yoga"), ["b", "a"]);
    assert_eq!(found("thinkpad t14s"), ["a"]);
    assert_eq!(found("think"), ["a"]);
    // Slips: a letter left out, swapped, or wrong.
    assert_eq!(found("lenvo thinkpd"), ["a", "b"]);
    assert_eq!(found("latitdue"), ["c"]);
    assert_eq!(found("ideepad"), ["b"]);
    // Short words must match as they are, and strangers find nothing.
    assert_eq!(found("del"), ["c"]);
    assert_eq!(found("xpz"), Vec::<&str>::new());
    assert_eq!(found("toaster"), Vec::<&str>::new());
}

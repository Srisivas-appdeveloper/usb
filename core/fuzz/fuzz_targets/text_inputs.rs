//! Text that reaches the core from outside: a link captured on a web page,
//! a search typed into the laptop advisor, the name of a file, and the
//! settings file found on a Ventoy drive.
#![no_main]

use std::sync::OnceLock;

use bootpilot_catalog::Catalog;
use bootpilot_disk::exfat;
use bootpilot_plan::advisor::Advisor;
use bootpilot_ventoy::config;
use libfuzzer_sys::fuzz_target;

static DATA: OnceLock<(Catalog, Advisor)> = OnceLock::new();

fuzz_target!(|data: &[u8]| {
    let (catalog, advisor) = DATA.get_or_init(|| {
        (
            Catalog::bundled().expect("the bundled catalog"),
            Advisor::bundled().expect("the bundled laptop list"),
        )
    });
    // A settings file is changed or refused. One that was changed says
    // what it should and is left alone the next time.
    if let Ok(Some(changed)) = config::with_search_root(Some(data), "/BootPilot") {
        assert_eq!(
            config::with_search_root(Some(&changed), "/BootPilot"),
            Ok(None)
        );
    }

    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };

    for entry in &catalog.entries {
        if let Ok(fetch) = entry.captured_fetch(text) {
            // An accepted link is an https address on one of Microsoft's
            // download servers, and names a plain .iso file.
            assert!(text.starts_with("https://"));
            let host = text["https://".len()..]
                .split(['/', '?', '#'])
                .next()
                .unwrap();
            assert!(host.ends_with(".microsoft.com"), "{host}");
            assert!(fetch.file_name.to_ascii_lowercase().ends_with(".iso"));
            assert!(!fetch.file_name.contains(['/', '\\']) && !fetch.file_name.starts_with('.'));
            assert_eq!(fetch.urls, [text]);
        }
    }

    for laptop in advisor.search(text) {
        assert!(!laptop.sources.is_empty());
    }
    let _ = exfat::check_name(text);
    let _ = Catalog::parse(text);
    let _ = Advisor::parse(text);
});

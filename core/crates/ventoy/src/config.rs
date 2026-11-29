//! Ventoy's settings file, `ventoy/ventoy.json`, as far as BootPilot
//! touches it: the one setting that limits the boot menu to one folder.
//!
//! Ventoy's documentation of the "control" plugin
//! (<https://www.ventoy.net/en/plugin_control.html>) describes the file as
//! an object whose `control` member is an array of objects with one
//! string setting each, for example
//! `{ "control": [ { "VTOY_DEFAULT_SEARCH_ROOT": "/ISO" } ] }`, and says of
//! this setting that Ventoy "will only search this directory and its
//! subdirectories". A file may also carry `control_legacy`, `control_uefi`,
//! `control_ia32`, `control_aa64` and `control_mips` for one way of
//! starting only (<https://www.ventoy.net/en/plugin_dual_option.html>).
//!
//! The file belongs to the user. Everything else in it is kept, and a file
//! that cannot be kept exactly is refused, never replaced.

use serde_json::{Map, Value};
use thiserror::Error;

const SEARCH_ROOT: &str = "VTOY_DEFAULT_SEARCH_ROOT";
const CONTROL: &str = "control";
/// The variants of `control` that apply to one way of starting only.
const CONTROL_VARIANTS: [&str; 5] = [
    "control_legacy",
    "control_uefi",
    "control_ia32",
    "control_aa64",
    "control_mips",
];
const BYTE_ORDER_MARK: &[u8] = b"\xEF\xBB\xBF";

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ConfigError {
    #[error("ventoy.json is not UTF-8 text")]
    NotText,
    #[error("ventoy.json is not valid JSON: {0}")]
    Syntax(String),
    #[error("ventoy.json is not laid out as Ventoy describes: {0}")]
    Shape(String),
    /// Reading the file and writing it again would lose something:
    /// a setting given twice, or text written in an unusual way.
    #[error("ventoy.json is written in a way that cannot be kept exactly when it is changed")]
    NotKept,
}

/// Returns the contents `ventoy.json` must have so that Ventoy searches
/// only `folder` (a path like `/BootPilot`) for images, given what the
/// file holds now. `None` means it already says so and stays as it is.
pub fn with_search_root(
    existing: Option<&[u8]>,
    folder: &str,
) -> Result<Option<Vec<u8>>, ConfigError> {
    let (mark, text) = match existing {
        Some(bytes) => {
            let (mark, rest) = match bytes.strip_prefix(BYTE_ORDER_MARK) {
                Some(rest) => (BYTE_ORDER_MARK, rest),
                None => (&[][..], bytes),
            };
            (
                mark,
                std::str::from_utf8(rest).map_err(|_| ConfigError::NotText)?,
            )
        }
        None => (&[][..], "{}"),
    };
    let mut document: Value =
        serde_json::from_str(text).map_err(|error| ConfigError::Syntax(error.to_string()))?;
    // Whatever would not come out as it went in is not touched.
    if serde_json::to_string(&document).ok() != Some(without_whitespace(text)) {
        return Err(ConfigError::NotKept);
    }
    let Value::Object(members) = &mut document else {
        return Err(ConfigError::Shape(
            "its outermost layer is not an object".into(),
        ));
    };

    let mut changed = false;
    if !members.contains_key(CONTROL) {
        members.insert(CONTROL.to_string(), Value::Array(Vec::new()));
    }
    for key in [CONTROL].into_iter().chain(CONTROL_VARIANTS) {
        if let Some(control) = members.get_mut(key) {
            changed |= set_in(key, control, folder)?;
        }
    }
    if !changed {
        return Ok(None);
    }
    let mut text = serde_json::to_string_pretty(&document)
        .map_err(|error| ConfigError::Syntax(error.to_string()))?;
    text.push('\n');
    Ok(Some([mark, text.as_bytes()].concat()))
}

/// Sets the search root in one `control` array. Returns whether anything
/// changed.
fn set_in(key: &str, control: &mut Value, folder: &str) -> Result<bool, ConfigError> {
    let Value::Array(items) = control else {
        return Err(ConfigError::Shape(format!("\"{key}\" is not an array")));
    };
    let wanted = Value::String(folder.to_string());
    let mut found = false;
    let mut changed = false;
    for item in items.iter_mut() {
        let Value::Object(settings) = item else {
            return Err(ConfigError::Shape(format!(
                "\"{key}\" holds something that is not an object"
            )));
        };
        if let Some(value) = settings.get_mut(SEARCH_ROOT) {
            found = true;
            if *value != wanted {
                *value = wanted.clone();
                changed = true;
            }
        }
    }
    if !found {
        let mut setting = Map::new();
        setting.insert(SEARCH_ROOT.to_string(), wanted);
        items.push(Value::Object(setting));
        changed = true;
    }
    Ok(changed)
}

/// JSON text with the whitespace between its tokens removed.
fn without_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_string = false;
    let mut escaped = false;
    for character in text.chars() {
        if in_string {
            out.push(character);
            match character {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => in_string = false,
                _ => {}
            }
        } else if !matches!(character, ' ' | '\t' | '\n' | '\r') {
            in_string = character == '"';
            out.push(character);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(existing: &str) -> Result<Option<String>, ConfigError> {
        with_search_root(Some(existing.as_bytes()), "/BootPilot")
            .map(|new| new.map(|bytes| String::from_utf8(bytes).unwrap()))
    }

    #[test]
    fn a_drive_without_settings_gets_exactly_the_one_setting() {
        let new = with_search_root(None, "/BootPilot").unwrap().unwrap();
        assert_eq!(
            String::from_utf8(new).unwrap(),
            "{\n  \"control\": [\n    {\n      \"VTOY_DEFAULT_SEARCH_ROOT\": \"/BootPilot\"\n    }\n  ]\n}\n"
        );
    }

    #[test]
    fn settings_that_already_say_so_are_left_alone() {
        let text =
            r#"{"control":[{"VTOY_MENU_TIMEOUT":"10"},{"VTOY_DEFAULT_SEARCH_ROOT":"/BootPilot"}]}"#;
        assert_eq!(change(text), Ok(None));
        let written = with_search_root(None, "/BootPilot").unwrap().unwrap();
        assert_eq!(with_search_root(Some(&written), "/BootPilot"), Ok(None));
    }

    #[test]
    fn only_the_one_setting_changes_and_everything_else_keeps_its_place() {
        let text = r##"{
    "theme": { "file": "/ventoy/theme/blur/theme.txt", "gfxmode": "1920x1080" },
    "control": [
        { "VTOY_DEFAULT_MENU_MODE": "0" },
        { "VTOY_DEFAULT_SEARCH_ROOT": "/ISO" },
        { "VTOY_MENU_TIMEOUT": "10" }
    ],
    "menu_alias": [ { "image": "/ISO/a.iso", "alias": "Mon système €" } ],
    "persistence": [ { "image": "/ISO/b.iso", "backend": [ "/p1.dat", "/p2.dat" ], "autosel": 1, "timeout": 2.5, "on": true, "none": null } ]
}"##;
        let new = change(text).unwrap().unwrap();
        let before: Value = serde_json::from_str(text).unwrap();
        let mut after: Value = serde_json::from_str(&new).unwrap();
        assert_eq!(
            after["control"][1]["VTOY_DEFAULT_SEARCH_ROOT"],
            Value::String("/BootPilot".into())
        );
        // With that one value put back, nothing differs, order included.
        after["control"][1]["VTOY_DEFAULT_SEARCH_ROOT"] = Value::String("/ISO".into());
        assert_eq!(
            serde_json::to_string(&after).unwrap(),
            serde_json::to_string(&before).unwrap()
        );
        assert_eq!(
            after.as_object().unwrap().keys().collect::<Vec<_>>(),
            ["theme", "control", "menu_alias", "persistence"]
        );
    }

    #[test]
    fn a_missing_control_array_is_added_and_a_missing_setting_appended() {
        let new = change(r#"{ "theme": { "file": "/t.txt" } }"#)
            .unwrap()
            .unwrap();
        let after: Value = serde_json::from_str(&new).unwrap();
        assert_eq!(after["theme"]["file"], "/t.txt");
        assert_eq!(after["control"][0][SEARCH_ROOT], "/BootPilot");

        let new = change(r#"{ "control": [ { "VTOY_MENU_TIMEOUT": "5" } ] }"#)
            .unwrap()
            .unwrap();
        let after: Value = serde_json::from_str(&new).unwrap();
        assert_eq!(after["control"][0]["VTOY_MENU_TIMEOUT"], "5");
        assert_eq!(after["control"][1][SEARCH_ROOT], "/BootPilot");
    }

    #[test]
    fn the_variants_for_one_way_of_starting_are_set_too() {
        let new = change(
            r#"{ "control_uefi": [ { "VTOY_DEFAULT_SEARCH_ROOT": "/EFI-ISO" } ],
                 "control_legacy": [ { "VTOY_MENU_TIMEOUT": "3" } ] }"#,
        )
        .unwrap()
        .unwrap();
        let after: Value = serde_json::from_str(&new).unwrap();
        assert_eq!(after["control_uefi"][0][SEARCH_ROOT], "/BootPilot");
        assert_eq!(after["control_legacy"][1][SEARCH_ROOT], "/BootPilot");
        assert_eq!(after["control"][0][SEARCH_ROOT], "/BootPilot");
        assert!(after.get("control_mips").is_none());
        assert_eq!(change(&new), Ok(None));
    }

    #[test]
    fn a_byte_order_mark_is_kept() {
        let mut existing = BYTE_ORDER_MARK.to_vec();
        existing.extend(b"{}");
        let new = with_search_root(Some(&existing), "/BootPilot")
            .unwrap()
            .unwrap();
        assert!(new.starts_with(BYTE_ORDER_MARK));
        assert_eq!(with_search_root(Some(&new), "/BootPilot"), Ok(None));
    }

    #[test]
    fn a_file_that_cannot_be_read_or_kept_is_refused() {
        assert!(matches!(
            change("{ \"control\": [ "),
            Err(ConfigError::Syntax(_))
        ));
        assert!(matches!(change(""), Err(ConfigError::Syntax(_))));
        assert!(matches!(
            change("{ /* my settings */ \"control\": [] }"),
            Err(ConfigError::Syntax(_))
        ));
        assert_eq!(
            with_search_root(Some(&[0xFF, 0xFE, b'{', 0]), "/BootPilot"),
            Err(ConfigError::NotText)
        );
        for (text, part) in [
            ("[]", "outermost"),
            ("\"control\"", "outermost"),
            (
                r#"{ "control": { "VTOY_DEFAULT_SEARCH_ROOT": "/ISO" } }"#,
                "\"control\" is not an array",
            ),
            (
                r#"{ "control": [ "VTOY_DEFAULT_SEARCH_ROOT" ] }"#,
                "not an object",
            ),
            (
                r#"{ "control": [], "control_uefi": 1 }"#,
                "\"control_uefi\" is not an array",
            ),
        ] {
            match change(text) {
                Err(ConfigError::Shape(why)) => assert!(why.contains(part), "{why}"),
                other => panic!("{text}: {other:?}"),
            }
        }
        // A setting given twice, a number that would be written
        // differently, an escape that would be: all would be lost.
        for text in [
            r#"{ "control": [], "control": [ { "VTOY_MENU_TIMEOUT": "5" } ] }"#,
            r#"{ "control": [ { "A": "1", "A": "2" } ] }"#,
            r#"{ "theme": { "timeout": 1.50 } }"#,
            r#"{ "theme": { "file": "\/ventoy\/theme.txt" } }"#,
        ] {
            assert_eq!(change(text), Err(ConfigError::NotKept), "{text}");
        }
    }

    #[test]
    fn whitespace_inside_strings_is_text_not_layout() {
        let text =
            "{ \"menu_alias\": [ { \"alias\": \"a  \\\" b\\\\\", \"image\": \"/x y.iso\" } ] }";
        let new = change(text).unwrap().unwrap();
        let after: Value = serde_json::from_str(&new).unwrap();
        assert_eq!(after["menu_alias"][0]["alias"], "a  \" b\\");
        assert_eq!(after["menu_alias"][0]["image"], "/x y.iso");
    }
}

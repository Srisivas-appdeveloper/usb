//! The catalog of images BootPilot can download.
//!
//! The catalog is a JSON file bundled with the app (`data/catalog.json`).
//! Every entry pins the SHA-256 of the file it stands for, so a download is
//! only ever accepted if it is the file the catalog was written for.
//!
//! Most entries name the addresses of their file directly. Windows 11 is
//! different: Microsoft hands out a link that expires, on its own download
//! page, so the entry names that page and the servers such a link may
//! point to. The link is captured in the app and checked here.

use serde::Deserialize;
use thiserror::Error;

const BUNDLED: &str = include_str!("../../../../data/catalog.json");
const SCHEMA: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Linux,
    Rescue,
    Windows,
}

/// How an image may be put on a drive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Written over the whole drive.
    Raw,
    /// Copied as a file onto a multiboot drive.
    Multiboot,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Source {
    /// The file is at these addresses, tried in order.
    Direct { urls: Vec<String> },
    /// The file's address is handed out by Microsoft's download page and
    /// must be on one of `hosts`.
    MicrosoftPage { page: String, hosts: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub version: String,
    pub kind: Kind,
    pub summary: String,
    /// The file's name. `None` when it is only known from a captured link.
    pub file_name: Option<String>,
    /// The file's exact size. `None` when one entry covers several files.
    pub size_bytes: Option<u64>,
    /// The SHA-256 values the file may have, in lowercase hex. More than
    /// one when the entry covers several files, such as one per language.
    pub sha256: Vec<String>,
    pub source: Source,
    pub modes: Vec<Mode>,
    pub license: String,
    pub homepage: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    pub schema: u32,
    /// The day the entries were last checked against their publishers.
    pub updated: String,
    pub entries: Vec<Entry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CatalogError {
    #[error("the catalog cannot be read: {0}")]
    Malformed(String),
    #[error("catalog entry {id}: {problem}")]
    BadEntry { id: String, problem: String },
    #[error("there is no catalog entry called {0}")]
    UnknownEntry(String),
    #[error("the link is not an image download from Microsoft: {0}")]
    LinkRefused(String),
}

/// An image file to fetch, as worked out from a catalog entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fetch {
    pub urls: Vec<String>,
    pub file_name: String,
    pub size_bytes: Option<u64>,
    pub sha256: Vec<String>,
}

impl Catalog {
    /// The catalog that ships with the app.
    pub fn bundled() -> Result<Self, CatalogError> {
        Self::parse(BUNDLED)
    }

    pub fn parse(json: &str) -> Result<Self, CatalogError> {
        let catalog: Catalog = serde_json::from_str(json)
            .map_err(|error| CatalogError::Malformed(error.to_string()))?;
        if catalog.schema != SCHEMA {
            return Err(CatalogError::Malformed(format!(
                "schema {} is not supported",
                catalog.schema
            )));
        }
        for (index, entry) in catalog.entries.iter().enumerate() {
            entry.check()?;
            if catalog.entries[..index]
                .iter()
                .any(|earlier| earlier.id == entry.id)
            {
                return Err(entry.bad("its id is used twice"));
            }
        }
        Ok(catalog)
    }

    pub fn entry(&self, id: &str) -> Result<&Entry, CatalogError> {
        self.entries
            .iter()
            .find(|entry| entry.id == id)
            .ok_or_else(|| CatalogError::UnknownEntry(id.to_string()))
    }
}

impl Entry {
    fn bad(&self, problem: &str) -> CatalogError {
        CatalogError::BadEntry {
            id: self.id.clone(),
            problem: problem.to_string(),
        }
    }

    fn check(&self) -> Result<(), CatalogError> {
        let is_id = !self.id.is_empty()
            && self
                .id
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
        if !is_id {
            return Err(self.bad("its id must be lowercase letters, digits and dashes"));
        }
        if self.name.trim().is_empty() || self.version.trim().is_empty() {
            return Err(self.bad("it needs a name and a version"));
        }
        let is_sha256 = |value: &String| {
            value.len() == 64
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        };
        if self.sha256.is_empty() || !self.sha256.iter().all(is_sha256) {
            return Err(self.bad("it needs SHA-256 values in lowercase hex"));
        }
        if self.modes.is_empty() {
            return Err(self.bad("it allows no way of writing it"));
        }
        if let Some(name) = &self.file_name {
            if !is_file_name(name) {
                return Err(self.bad("its file name is not usable"));
            }
        }
        match &self.source {
            Source::Direct { urls } => {
                if urls.is_empty() || !urls.iter().all(|url| https_host(url).is_some()) {
                    return Err(self.bad("it needs https addresses"));
                }
                if self.file_name.is_none() || self.size_bytes.is_none() || self.sha256.len() != 1 {
                    return Err(
                        self.bad("a directly downloaded file needs a name, a size and one SHA-256")
                    );
                }
            }
            Source::MicrosoftPage { page, hosts } => {
                let on_microsoft =
                    |host: &str| host == "microsoft.com" || host.ends_with(".microsoft.com");
                if !https_host(page).is_some_and(on_microsoft) {
                    return Err(self.bad("its page must be an https page on microsoft.com"));
                }
                if hosts.is_empty() || !hosts.iter().all(|host| on_microsoft(host)) {
                    return Err(self.bad("its download servers must be on microsoft.com"));
                }
            }
        }
        Ok(())
    }

    pub fn allows(&self, mode: Mode) -> bool {
        self.modes.contains(&mode)
    }

    /// What to download for an entry whose addresses are in the catalog.
    /// `None` for an entry that needs a captured link.
    pub fn direct_fetch(&self) -> Option<Fetch> {
        let Source::Direct { urls } = &self.source else {
            return None;
        };
        Some(Fetch {
            urls: urls.clone(),
            file_name: self.file_name.clone()?,
            size_bytes: self.size_bytes,
            sha256: self.sha256.clone(),
        })
    }

    /// What to download for a link captured on the entry's page. The link
    /// is refused unless it is an https address of an `.iso` file on one of
    /// the entry's servers.
    pub fn captured_fetch(&self, link: &str) -> Result<Fetch, CatalogError> {
        let refused = |why: &str| CatalogError::LinkRefused(why.to_string());
        let Source::MicrosoftPage { hosts, .. } = &self.source else {
            return Err(refused("this entry does not take a captured link"));
        };
        let host = https_host(link).ok_or_else(|| refused("it is not an https address"))?;
        if !hosts.iter().any(|allowed| allowed == host) {
            return Err(refused(
                "it points to a server that is not Microsoft's download server",
            ));
        }
        let path = link.split(['?', '#']).next().unwrap_or(link);
        let file_name = path.rsplit('/').next().unwrap_or_default();
        if !file_name.to_ascii_lowercase().ends_with(".iso") || !is_file_name(file_name) {
            return Err(refused("it does not name an .iso file"));
        }
        Ok(Fetch {
            urls: vec![link.to_string()],
            file_name: file_name.to_string(),
            size_bytes: self.size_bytes,
            sha256: self.sha256.clone(),
        })
    }
}

/// The host of an `https://` address without user, password or port, or
/// `None` for anything else.
fn https_host(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let plain = !authority.is_empty()
        && authority
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'.' || byte == b'-');
    plain.then_some(authority)
}

/// Whether `name` is a plain file name that is safe to create on the phone
/// and on an exFAT drive.
fn is_file_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 120
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn windows() -> Entry {
        Catalog::bundled()
            .unwrap()
            .entry("windows-11")
            .unwrap()
            .clone()
    }

    #[test]
    fn the_bundled_catalog_is_valid_and_complete() {
        let catalog = Catalog::bundled().unwrap();
        assert!(catalog.entries.len() >= 8);
        for entry in &catalog.entries {
            match &entry.source {
                Source::Direct { .. } => {
                    let fetch = entry.direct_fetch().unwrap();
                    assert_eq!(fetch.sha256.len(), 1, "{}", entry.id);
                    assert!(fetch.size_bytes.unwrap() > 1 << 20, "{}", entry.id);
                }
                Source::MicrosoftPage { .. } => assert!(entry.direct_fetch().is_none()),
            }
        }
        let ubuntu = catalog.entry("ubuntu-desktop").unwrap();
        assert!(ubuntu.allows(Mode::Raw) && ubuntu.allows(Mode::Multiboot));
        assert_eq!(
            catalog.entry("nope"),
            Err(CatalogError::UnknownEntry("nope".into()))
        );
    }

    #[test]
    fn windows_is_one_entry_for_every_language_and_only_for_multiboot() {
        let windows = windows();
        assert_eq!(windows.sha256.len(), 38);
        assert_eq!(windows.modes, [Mode::Multiboot]);
        assert!(!windows.allows(Mode::Raw));
    }

    #[test]
    fn a_captured_link_must_be_an_iso_on_microsofts_download_servers() {
        let windows = windows();
        let link = "https://software.download.prss.microsoft.com/dbazure/Win11_26H2_English_x64.iso?t=abc&P1=1&P2=2";
        let fetch = windows.captured_fetch(link).unwrap();
        assert_eq!(fetch.file_name, "Win11_26H2_English_x64.iso");
        assert_eq!(fetch.urls, [link]);
        assert_eq!(fetch.sha256.len(), 38);

        for refused in [
            "http://software.download.prss.microsoft.com/dbazure/Win11.iso",
            "https://software.download.prss.microsoft.com.evil.example/Win11.iso",
            "https://evil.example/software.download.prss.microsoft.com/Win11.iso",
            "https://user@software.download.prss.microsoft.com/Win11.iso",
            "https://software.download.prss.microsoft.com:8443/Win11.iso",
            "https://www.microsoft.com/Win11.iso",
            "https://software.download.prss.microsoft.com/dbazure/setup.exe?x=.iso",
            "https://software.download.prss.microsoft.com/dbazure/",
            "https://software.download.prss.microsoft.com/a/..%2f.iso",
            "file:///sdcard/Win11.iso",
        ] {
            assert!(
                matches!(
                    windows.captured_fetch(refused),
                    Err(CatalogError::LinkRefused(_))
                ),
                "{refused}"
            );
        }

        let ubuntu = Catalog::bundled()
            .unwrap()
            .entry("ubuntu-desktop")
            .unwrap()
            .clone();
        assert!(ubuntu.captured_fetch(link).is_err());
    }

    #[test]
    fn catalogs_that_break_the_rules_are_not_loaded() {
        let bundled: serde_json::Value = serde_json::from_str(BUNDLED).unwrap();
        let broken = |change: &dyn Fn(&mut serde_json::Value)| {
            let mut catalog = bundled.clone();
            change(&mut catalog);
            Catalog::parse(&catalog.to_string())
        };

        assert!(matches!(
            broken(&|c| c["schema"] = 2.into()),
            Err(CatalogError::Malformed(_))
        ));
        assert!(matches!(
            broken(&|c| c["entries"][0]["surprise"] = true.into()),
            Err(CatalogError::Malformed(_))
        ));
        for change in [
            (&|c: &mut serde_json::Value| c["entries"][0]["sha256"] = serde_json::json!([]))
                as &dyn Fn(&mut serde_json::Value),
            &|c| c["entries"][0]["sha256"][0] = "ABC".into(),
            &|c| c["entries"][0]["source"]["urls"][0] = "http://example.org/a.iso".into(),
            &|c| c["entries"][0]["file_name"] = "../a.iso".into(),
            &|c| c["entries"][0]["size_bytes"] = serde_json::Value::Null,
            &|c| c["entries"][0]["modes"] = serde_json::json!([]),
            &|c| c["entries"][1]["id"] = c["entries"][0]["id"].clone(),
            &|c| c["entries"][7]["source"]["hosts"][0] = "download.example.org".into(),
            &|c| c["entries"][7]["source"]["page"] = "https://microsoft.com.example.org/".into(),
        ] {
            assert!(matches!(broken(change), Err(CatalogError::BadEntry { .. })));
        }
    }
}

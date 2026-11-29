//! The folder downloads are kept in, and what is known about its files.
//!
//! A finished download is recorded in `index.json` together with the
//! catalog entry it came from, so the app can show it as available and the
//! user can delete it again. Files that are not in the index are leftovers
//! and can be swept away.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::meta::Meta;
use crate::partial_paths;

const INDEX: &str = "index.json";

/// A verified file in the store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stored {
    pub file_name: String,
    /// What the file was downloaded as: a catalog entry's id, for example.
    pub origin: String,
    pub bytes: u64,
    pub path: PathBuf,
}

/// An unfinished download that can be continued.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Partial {
    pub file_name: String,
    pub bytes_done: u64,
    pub bytes_total: u64,
}

#[derive(Debug, Clone)]
pub struct Store {
    dir: PathBuf,
}

impl Store {
    pub fn new(dir: &Path) -> Self {
        Store {
            dir: dir.to_path_buf(),
        }
    }

    /// Creates the folder if it is not there yet.
    pub fn prepare(&self) -> std::io::Result<()> {
        fs::create_dir_all(&self.dir)
    }

    pub fn path(&self, file_name: &str) -> PathBuf {
        self.dir.join(file_name)
    }

    fn index(&self) -> BTreeMap<String, String> {
        fs::read(self.dir.join(INDEX))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn save_index(&self, index: &BTreeMap<String, String>) -> std::io::Result<()> {
        let temporary = self.dir.join(format!("{INDEX}.tmp"));
        fs::write(
            &temporary,
            serde_json::to_vec(index).map_err(std::io::Error::other)?,
        )?;
        fs::rename(temporary, self.dir.join(INDEX))
    }

    /// Notes that `file_name` is a verified download of `origin`.
    pub fn record(&self, file_name: &str, origin: &str) -> std::io::Result<()> {
        let mut index = self.index();
        index.insert(file_name.to_string(), origin.to_string());
        self.save_index(&index)
    }

    /// The verified files that are present.
    pub fn list(&self) -> Vec<Stored> {
        self.index()
            .into_iter()
            .filter_map(|(file_name, origin)| {
                let path = self.path(&file_name);
                let bytes = fs::metadata(&path).ok()?.len();
                Some(Stored {
                    file_name,
                    origin,
                    bytes,
                    path,
                })
            })
            .collect()
    }

    /// Deletes a verified file, and any partial download of that name.
    pub fn delete(&self, file_name: &str) -> std::io::Result<()> {
        let mut index = self.index();
        if index.remove(file_name).is_some() {
            self.save_index(&index)?;
        }
        crate::discard_partial(&self.path(file_name));
        match fs::remove_file(self.path(file_name)) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    /// The unfinished download of `file_name`, if one can be continued.
    pub fn partial(&self, file_name: &str) -> Option<Partial> {
        let (part, meta) = partial_paths(&self.path(file_name));
        let meta = Meta::load(&meta)?;
        (fs::metadata(part).ok()?.len() == meta.size).then(|| Partial {
            file_name: file_name.to_string(),
            bytes_done: meta.bytes_done(),
            bytes_total: meta.size,
        })
    }

    /// The unfinished downloads that can be continued.
    pub fn partials(&self) -> Vec<Partial> {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut partials: Vec<Partial> = entries
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                self.partial(name.strip_suffix(".meta")?)
            })
            .collect();
        partials.sort_by(|a, b| a.file_name.cmp(&b.file_name));
        partials
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recorded_files_are_listed_until_they_are_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(&dir.path().join("downloads"));
        store.prepare().unwrap();
        assert_eq!(store.list(), []);

        fs::write(store.path("a.iso"), b"12345").unwrap();
        store.record("a.iso", "alpine-standard").unwrap();
        store.record("gone.iso", "ubuntu-desktop").unwrap();
        // A file that is recorded but missing is not offered.
        assert_eq!(
            store.list(),
            [Stored {
                file_name: "a.iso".into(),
                origin: "alpine-standard".into(),
                bytes: 5,
                path: store.path("a.iso"),
            }]
        );

        store.delete("a.iso").unwrap();
        assert_eq!(store.list(), []);
        assert!(!store.path("a.iso").exists());
        store.delete("a.iso").unwrap();
    }

    #[test]
    fn an_unfinished_download_is_found_and_deleted_with_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let (part, meta_path) = partial_paths(&store.path("big.iso"));
        let mut meta = Meta::fresh("https://example.org/big.iso", 4 << 20, None, 4);
        meta.segments[0].done = 1000;
        meta.segments[3].done = 24;
        meta.save(&meta_path).unwrap();
        assert_eq!(store.partial("big.iso"), None, "no partial file yet");

        fs::File::create(&part).unwrap().set_len(4 << 20).unwrap();
        let partial = Partial {
            file_name: "big.iso".into(),
            bytes_done: 1024,
            bytes_total: 4 << 20,
        };
        assert_eq!(store.partial("big.iso"), Some(partial.clone()));
        assert_eq!(store.partials(), [partial]);

        store.delete("big.iso").unwrap();
        assert_eq!(store.partials(), []);
        assert!(!part.exists() && !meta_path.exists());
    }
}

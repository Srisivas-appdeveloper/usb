//! The progress record kept beside a partial download.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// One contiguous range of the file, fetched by one stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Segment {
    /// First byte of the range.
    pub start: u64,
    /// One past its last byte.
    pub end: u64,
    /// Bytes of the range that are in the partial file, counted from
    /// `start`.
    pub done: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Meta {
    /// The address the partial file came from.
    pub url: String,
    pub size: u64,
    /// The server's `ETag` or `Last-Modified` for the file, to notice a
    /// file that changed between two runs.
    pub validator: Option<String>,
    pub segments: Vec<Segment>,
}

impl Meta {
    /// Splits a file of `size` bytes into at most `streams` ranges, none
    /// smaller than 1 MiB unless the file itself is.
    pub fn fresh(url: &str, size: u64, validator: Option<String>, streams: u32) -> Self {
        const MIN_SEGMENT: u64 = 1 << 20;
        let count = u64::from(streams.max(1)).min(size.div_ceil(MIN_SEGMENT).max(1));
        let each = size.div_ceil(count);
        let segments = (0..count)
            .map(|index| Segment {
                start: (index * each).min(size),
                end: ((index + 1) * each).min(size),
                done: 0,
            })
            .collect();
        Meta {
            url: url.to_string(),
            size,
            validator,
            segments,
        }
    }

    pub fn bytes_done(&self) -> u64 {
        self.segments.iter().map(|segment| segment.done).sum()
    }

    /// Whether the ranges cover the file exactly once and no range claims
    /// more than it holds.
    fn is_consistent(&self) -> bool {
        let mut next = 0;
        for segment in &self.segments {
            if segment.start != next
                || segment.end < segment.start
                || segment.done > segment.end - segment.start
            {
                return false;
            }
            next = segment.end;
        }
        next == self.size
    }

    /// Reads a record, or `None` if there is none or it cannot be trusted.
    pub fn load(path: &Path) -> Option<Self> {
        let meta: Meta = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
        meta.is_consistent().then_some(meta)
    }

    /// Replaces the record on disk in one step.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let mut temporary = path.as_os_str().to_os_string();
        temporary.push(".tmp");
        fs::write(
            &temporary,
            serde_json::to_vec(self).map_err(std::io::Error::other)?,
        )?;
        fs::rename(&temporary, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_split_into_ranges_that_cover_it_exactly() {
        let meta = Meta::fresh("u", 10 * (1 << 20) + 3, None, 4);
        assert_eq!(meta.segments.len(), 4);
        assert!(meta.is_consistent());
        assert_eq!(meta.segments[3].end, meta.size);

        // A small file is not cut into slivers.
        let small = Meta::fresh("u", 1500, None, 4);
        assert_eq!(
            small.segments,
            [Segment {
                start: 0,
                end: 1500,
                done: 0
            }]
        );
        let empty = Meta::fresh("u", 0, None, 4);
        assert!(empty.is_consistent());
    }

    #[test]
    fn a_record_that_does_not_add_up_is_not_loaded() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.meta");
        let mut meta = Meta::fresh("u", 8 << 20, Some("v".into()), 4);
        meta.segments[1].done = 77;
        meta.save(&path).unwrap();
        assert_eq!(Meta::load(&path), Some(meta.clone()));

        meta.segments[2].done = u64::MAX;
        meta.save(&path).unwrap();
        assert_eq!(Meta::load(&path), None);

        fs::write(&path, b"{ not json").unwrap();
        assert_eq!(Meta::load(&path), None);
        assert_eq!(Meta::load(&dir.path().join("missing")), None);
    }
}

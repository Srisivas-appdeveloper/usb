//! Reading an official Ventoy release archive (`ventoy-x.y.z-linux.tar.gz`).

use std::io::{BufReader, Read, Seek, SeekFrom};

use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::install::{CORE_SECTORS, EFI_SECTORS, SECTOR};

/// A Ventoy release this code knows how to install.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Release {
    pub version: &'static str,
    pub file_name: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
}

/// The release BootPilot installs. The hash is the one GitHub publishes
/// for the release asset.
pub const PINNED_RELEASE: Release = Release {
    version: "1.1.18",
    file_name: "ventoy-1.1.18-linux.tar.gz",
    url: "https://github.com/ventoy/Ventoy/releases/download/v1.1.18/ventoy-1.1.18-linux.tar.gz",
    sha256: "d86ff9de63d94c8b8f1f6b14d23c55af4b88e8207bf2893890892a6a97b1ad54",
};

#[derive(Debug, Error)]
pub enum ArchiveError {
    #[error("the file could not be read: {0}")]
    Io(#[from] std::io::Error),
    #[error("this is not {expected_name}: its SHA-256 is {actual}, expected {expected}")]
    WrongHash {
        expected_name: &'static str,
        expected: &'static str,
        actual: String,
    },
    #[error("the archive is not laid out like a Ventoy release: {0}")]
    Unexpected(String),
}

/// The three pieces of a Ventoy release that go onto a drive.
#[derive(Clone, PartialEq, Eq)]
pub struct BootImages {
    /// The first-stage boot code: one sector.
    pub boot: Vec<u8>,
    /// GRUB's core image, written after the first sector.
    pub core: Vec<u8>,
    /// The contents of the 32 MiB EFI partition.
    pub efi: Vec<u8>,
}

/// Checks the archive's SHA-256 against `release` and extracts the boot
/// images from it.
pub fn load(
    archive: &mut (impl Read + Seek),
    release: &Release,
) -> Result<BootImages, ArchiveError> {
    archive.seek(SeekFrom::Start(0))?;
    let mut hasher = Sha256::new();
    std::io::copy(archive, &mut hasher)?;
    let actual: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if actual != release.sha256 {
        return Err(ArchiveError::WrongHash {
            expected_name: release.file_name,
            expected: release.sha256,
            actual,
        });
    }

    archive.seek(SeekFrom::Start(0))?;
    let mut boot = None;
    let mut core = None;
    let mut efi = None;
    let mut tar = tar::Archive::new(GzDecoder::new(archive));
    for entry in tar.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.to_string_lossy().into_owned();
        let slot = if path.ends_with("/boot/boot.img") {
            &mut boot
        } else if path.ends_with("/boot/core.img.xz") {
            &mut core
        } else if path.ends_with("/ventoy/ventoy.disk.img.xz") {
            &mut efi
        } else {
            continue;
        };
        let mut data = Vec::new();
        entry.read_to_end(&mut data)?;
        *slot = Some(data);
    }
    let missing = |name: &str| ArchiveError::Unexpected(format!("{name} is missing"));
    let boot = boot.ok_or_else(|| missing("boot/boot.img"))?;
    let mut core = unxz(
        &core.ok_or_else(|| missing("boot/core.img.xz"))?,
        "core.img.xz",
    )?;
    let efi = unxz(
        &efi.ok_or_else(|| missing("ventoy/ventoy.disk.img.xz"))?,
        "ventoy.disk.img.xz",
    )?;

    if boot.len() != SECTOR {
        return Err(ArchiveError::Unexpected(format!(
            "boot.img is {} bytes",
            boot.len()
        )));
    }
    if core.is_empty() || core.len() > CORE_SECTORS as usize * SECTOR {
        return Err(ArchiveError::Unexpected(format!(
            "core.img is {} bytes",
            core.len()
        )));
    }
    core.resize(core.len().next_multiple_of(SECTOR), 0);
    if efi.len() != EFI_SECTORS as usize * SECTOR {
        return Err(ArchiveError::Unexpected(format!(
            "ventoy.disk.img is {} bytes",
            efi.len()
        )));
    }
    Ok(BootImages { boot, core, efi })
}

fn unxz(compressed: &[u8], name: &str) -> Result<Vec<u8>, ArchiveError> {
    let mut output = Vec::new();
    lzma_rs::xz_decompress(&mut BufReader::new(compressed), &mut output).map_err(|error| {
        ArchiveError::Unexpected(format!("{name} cannot be unpacked: {error:?}"))
    })?;
    Ok(output)
}

/// Test support: builds archives shaped like a Ventoy release. Built only
/// for tests and with the `testing` feature.
#[cfg(any(test, feature = "testing"))]
pub mod testing {
    use super::*;
    use flate2::write::GzEncoder;
    use flate2::Compression;

    pub fn images() -> BootImages {
        let fill = |len: usize, seed: u8| -> Vec<u8> {
            (0..len)
                .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
                .collect()
        };
        let mut efi = vec![0u8; EFI_SECTORS as usize * SECTOR];
        // A FAT16 boot sector start with the label Ventoy's partition has.
        efi[..3].copy_from_slice(&[0xEB, 0x3C, 0x90]);
        efi[43..54].copy_from_slice(b"VTOYEFI    ");
        efi[54..62].copy_from_slice(b"FAT16   ");
        efi[4096..4096 + 5000].copy_from_slice(&fill(5000, 9));
        BootImages {
            boot: fill(SECTOR, 1),
            core: fill(CORE_SECTORS as usize * SECTOR, 2),
            efi,
        }
    }

    fn xz(data: &[u8]) -> Vec<u8> {
        let mut output = Vec::new();
        lzma_rs::xz_compress(&mut BufReader::new(data), &mut output).unwrap();
        output
    }

    /// A release archive holding `images`, and its SHA-256.
    pub fn archive(images: &BootImages) -> (Vec<u8>, String) {
        let mut builder = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        for (path, data) in [
            ("./ventoy-9.9.9/boot/boot.img", images.boot.clone()),
            ("./ventoy-9.9.9/boot/core.img.xz", xz(&images.core)),
            ("./ventoy-9.9.9/ventoy/version", b"9.9.9\n".to_vec()),
            ("./ventoy-9.9.9/ventoy/ventoy.disk.img.xz", xz(&images.efi)),
            ("./ventoy-9.9.9/tool/x86_64/vtoycli.xz", vec![1, 2, 3]),
        ] {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder
                .append_data(&mut header, path, data.as_slice())
                .unwrap();
        }
        let bytes = builder.into_inner().unwrap().finish().unwrap();
        let sha256 = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        (bytes, sha256)
    }

    /// A release description matching an archive built by [`archive`].
    pub fn release(sha256: &str) -> Release {
        Release {
            version: "9.9.9",
            file_name: "ventoy-9.9.9-linux.tar.gz",
            url: "https://example.invalid/ventoy-9.9.9-linux.tar.gz",
            sha256: Box::leak(sha256.to_string().into_boxed_str()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;
    use std::io::Cursor;

    #[test]
    fn boot_images_come_out_of_a_release_archive_unchanged() {
        let images = images();
        let (bytes, sha256) = archive(&images);
        let loaded = load(&mut Cursor::new(bytes), &release(&sha256)).unwrap();
        assert!(loaded == images);
    }

    #[test]
    fn an_archive_with_another_hash_is_refused_before_it_is_unpacked() {
        let (mut bytes, sha256) = archive(&images());
        let last = bytes.len() - 1;
        bytes[last] ^= 1;
        let error = load(&mut Cursor::new(bytes), &release(&sha256))
            .err()
            .unwrap();
        assert!(matches!(error, ArchiveError::WrongHash { .. }), "{error}");
    }

    #[test]
    fn an_archive_missing_a_boot_image_is_refused() {
        let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            flate2::Compression::fast(),
        ));
        let mut header = tar::Header::new_gnu();
        header.set_size(3);
        header.set_cksum();
        builder
            .append_data(&mut header, "./ventoy-9.9.9/readme", &b"abc"[..])
            .unwrap();
        let bytes = builder.into_inner().unwrap().finish().unwrap();
        let sha256: String = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let error = load(&mut Cursor::new(bytes), &release(&sha256))
            .err()
            .unwrap();
        assert!(matches!(error, ArchiveError::Unexpected(_)), "{error}");
    }

    /// Runs against the real release when its path is given, as CI does:
    /// `BOOTPILOT_VENTOY_ARCHIVE=/path/to/ventoy-1.1.18-linux.tar.gz`.
    #[test]
    fn the_pinned_release_archive_is_accepted() {
        let Some(path) = std::env::var_os("BOOTPILOT_VENTOY_ARCHIVE") else {
            eprintln!("notice: BOOTPILOT_VENTOY_ARCHIVE not set; real archive not tested");
            return;
        };
        let mut file = std::fs::File::open(path).unwrap();
        let images = load(&mut file, &PINNED_RELEASE).unwrap();
        assert_eq!(images.core.len(), CORE_SECTORS as usize * SECTOR);
        assert_eq!(&images.efi[43..50], b"VTOYEFI");
    }
}

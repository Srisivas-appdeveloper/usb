//! Test support: having the operating system's own exFAT tools examine a
//! volume image. Built only for tests and with the `testing` feature.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Runs the platform's exFAT checker on a volume image. `None` if the
/// platform has none installed.
pub fn system_fsck(image: &Path) -> Option<Result<(), String>> {
    let report = |output: std::process::Output| {
        if output.status.success() {
            Ok(())
        } else {
            Err(format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            ))
        }
    };
    if cfg!(target_os = "macos") {
        let device = macos::attach(image, false)?;
        let output = Command::new("/sbin/fsck_exfat")
            .arg("-n")
            .arg(&device)
            .output();
        macos::detach(&device);
        Some(report(output.ok()?))
    } else {
        let output = Command::new("fsck.exfat")
            .arg("-n")
            .arg(image)
            .output()
            .ok()?;
        Some(report(output))
    }
}

/// Attaching disk images on macOS, to use its exFAT checker and driver.
pub mod macos {
    use super::*;

    /// Attaches a raw image and returns its device node.
    pub fn attach(image: &Path, mount_at: bool) -> Option<String> {
        let mut command = Command::new("/usr/bin/hdiutil");
        command.args([
            "attach",
            "-readonly",
            "-imagekey",
            "diskimage-class=CRawDiskImage",
        ]);
        if !mount_at {
            command.arg("-nomount");
        }
        let output = command.arg(image).output().ok()?;
        if !output.status.success() {
            return None;
        }
        String::from_utf8_lossy(&output.stdout)
            .split_whitespace()
            .next()
            .map(str::to_string)
    }

    pub fn detach(device: &str) {
        let _ = Command::new("/usr/bin/hdiutil")
            .args(["detach", device, "-force"])
            .output();
    }

    /// Where an attached image is mounted. The system mounts a volume a
    /// moment after attaching it, so this waits up to five seconds.
    pub fn mount_point(device: &str) -> Option<PathBuf> {
        (0..50).find_map(|attempt| {
            if attempt > 0 {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            let output = Command::new("/usr/bin/hdiutil")
                .args(["info"])
                .output()
                .ok()?;
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .find(|line| line.starts_with(device))
                .and_then(|line| line.split('\t').nth(2))
                .filter(|path| !path.trim().is_empty())
                .map(|path| PathBuf::from(path.trim()))
        })
    }
}

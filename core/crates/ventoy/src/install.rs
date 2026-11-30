//! Laying a drive out as a Ventoy drive, MBR style.
//!
//! The steps and numbers follow Ventoy's own installer
//! (`tool/VentoyWorker.sh` and `tool/ventoy_lib.sh` in the release):
//!
//! * partition 1 (exFAT, bootable, type 0x07) starts at sector 2048;
//! * partition 2 (the EFI partition, type 0xEF) is the last 65536 sectors,
//!   moved down so it starts on a 4 KiB boundary;
//! * `boot.img` supplies the first 446 bytes of sector 0, `core.img` goes
//!   into the sectors after it, `ventoy.disk.img` fills partition 2;
//! * 16 random bytes at offset 384 identify the drive to Ventoy, and four
//!   more at offset 440 are the disk signature.
//!
//! This module computes; the caller writes. Sector 0 is meant to be
//! written last, so a drive is never left with a partition table that
//! points at half-written contents.

use bootpilot_disk::exfat::{self, FormatOptions, Region};
use bootpilot_disk::mbr::{self, Partition};
use bootpilot_usbio::BlockDevice;
use thiserror::Error;

use crate::archive::BootImages;

pub const SECTOR: usize = 512;
/// Size of the EFI partition: 32 MiB.
pub const EFI_SECTORS: u64 = 65_536;
/// Sectors available to `core.img` between sector 0 and partition 1.
pub const CORE_SECTORS: u64 = 2047;
const DATA_START: u64 = 2048;
/// Ventoy's installer zeroes this much of the start of the drive first.
const WIPE_SECTORS: u64 = 64;
const VOLUME_LABEL: &str = "Ventoy";
const DISK_ID_OFFSET: usize = 384;
const SIGNATURE_OFFSET: usize = 440;
const BOOT_CODE_LEN: usize = 446;
/// Below this the data partition would hold no useful image.
const MIN_DISK_SECTORS: u64 = 256 * 2048;
const GIB_SECTORS: u64 = 2 * 1024 * 1024;
/// Clusters a newly set up drive uses before the first image: the images
/// folder, Ventoy's settings folder and the settings file in it.
const SETUP_CLUSTERS: u64 = 3;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum LayoutError {
    #[error("the drive is too small for Ventoy: it has {sectors} sectors, at least {MIN_DISK_SECTORS} are needed")]
    TooSmall { sectors: u64 },
    #[error("the drive is too large for an MBR partition table")]
    TooLarge,
}

/// The random values that make one Ventoy drive distinct from another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Identity {
    pub disk_id: [u8; 16],
    pub signature: [u8; 4],
    pub volume_serial: u32,
}

/// Where everything goes on a particular drive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub disk_sectors: u64,
    /// The exFAT partition that holds the images.
    pub data: Region,
    pub efi_start: u64,
    /// exFAT sectors per cluster.
    pub cluster_sectors: u32,
    pub identity: Identity,
}

impl Plan {
    pub fn new(disk_sectors: u64, identity: Identity) -> Result<Self, LayoutError> {
        if disk_sectors < MIN_DISK_SECTORS {
            return Err(LayoutError::TooSmall {
                sectors: disk_sectors,
            });
        }
        if disk_sectors > u64::from(u32::MAX) {
            return Err(LayoutError::TooLarge);
        }
        // The EFI partition takes the end of the drive, moved down to a
        // 4 KiB boundary.
        let efi_start = (disk_sectors - EFI_SECTORS) / 8 * 8;
        Ok(Plan {
            disk_sectors,
            data: Region {
                start_lba: DATA_START,
                sectors: efi_start - DATA_START,
            },
            efi_start,
            // Ventoy uses 128 KiB clusters on drives over 32 GiB, 32 KiB
            // otherwise.
            cluster_sectors: if disk_sectors / GIB_SECTORS > 32 {
                256
            } else {
                64
            },
            identity,
        })
    }

    /// How large an image the drive holds once it has been set up.
    pub fn image_room(&self) -> Result<u64, exfat::ExfatError> {
        let empty = exfat::capacity_when_empty(self.data.sectors, self.cluster_sectors)?;
        Ok(empty.saturating_sub(SETUP_CLUSTERS * u64::from(self.cluster_sectors) * SECTOR as u64))
    }

    /// The first sector: boot code, drive identity and partition table.
    pub fn sector0(&self, images: &BootImages) -> [u8; SECTOR] {
        let mut sector = [0u8; SECTOR];
        sector[..BOOT_CODE_LEN].copy_from_slice(&images.boot[..BOOT_CODE_LEN]);
        sector[DISK_ID_OFFSET..DISK_ID_OFFSET + 16].copy_from_slice(&self.identity.disk_id);
        sector[SIGNATURE_OFFSET..SIGNATURE_OFFSET + 4].copy_from_slice(&self.identity.signature);
        mbr::write_table(
            &mut sector,
            &[
                Partition {
                    bootable: true,
                    kind: mbr::TYPE_NTFS_EXFAT,
                    start_lba: self.data.start_lba as u32,
                    sectors: self.data.sectors as u32,
                },
                Partition {
                    bootable: false,
                    kind: mbr::TYPE_EFI_SYSTEM,
                    start_lba: self.efi_start as u32,
                    sectors: EFI_SECTORS as u32,
                },
            ],
        );
        sector
    }

    /// Removes the old partition table and anything that could be taken
    /// for one: the start of the drive, the start of the EFI partition,
    /// and the sectors after it, where a backup GPT would sit.
    pub fn clear_old_layout(
        &self,
        device: &mut dyn BlockDevice,
    ) -> Result<(), bootpilot_usbio::DeviceError> {
        let zeros = |sectors: u64| vec![0u8; sectors as usize * SECTOR];
        device.write_blocks(0, &zeros(WIPE_SECTORS))?;
        device.write_blocks(self.efi_start, &zeros(32))?;
        let tail_start = self.efi_start + EFI_SECTORS;
        if tail_start < self.disk_sectors {
            device.write_blocks(tail_start, &zeros(self.disk_sectors - tail_start))?;
        }
        device.flush()
    }

    /// Creates the empty exFAT volume that will hold the images.
    pub fn format_data(&self, device: &mut dyn BlockDevice) -> Result<(), exfat::ExfatError> {
        exfat::format(
            device,
            self.data,
            &FormatOptions {
                label: VOLUME_LABEL.to_string(),
                cluster_sectors: self.cluster_sectors,
                serial: self.identity.volume_serial,
            },
        )
    }

    /// The boot images and where each starts, in the order to write them.
    /// Sector 0 is not among them: write [`Plan::sector0`] after these.
    pub fn boot_areas<'a>(&self, images: &'a BootImages) -> [(u64, &'a [u8]); 2] {
        [(1, &images.core), (self.efi_start, &images.efi)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::testing::images;

    const IDENTITY: Identity = Identity {
        disk_id: [0xAB; 16],
        signature: [1, 2, 3, 4],
        volume_serial: 0xCAFE_F00D,
    };

    #[test]
    fn layout_matches_ventoys_installer_for_a_32_gb_drive() {
        // 30,752,636,928 bytes.
        let plan = Plan::new(60_063_744, IDENTITY).unwrap();
        // ventoy_lib.sh: part1_end = 60063744 - 65536 - 1 = 59998207, so
        // part2 starts at 59998208, which is already a multiple of 8.
        assert_eq!(plan.efi_start, 59_998_208);
        assert_eq!(
            plan.data,
            Region {
                start_lba: 2048,
                sectors: 59_996_160
            }
        );
        assert_eq!(plan.cluster_sectors, 64);
    }

    #[test]
    fn efi_partition_is_moved_down_to_a_4k_boundary() {
        let plan = Plan::new(60_063_749, IDENTITY).unwrap();
        // 60063749 - 65536 = 59998213; minus 5 to reach a multiple of 8.
        assert_eq!(plan.efi_start, 59_998_208);
        assert_eq!(plan.efi_start % 8, 0);
        assert!(plan.efi_start + EFI_SECTORS <= plan.disk_sectors);
    }

    #[test]
    fn drives_over_32_gib_get_128k_clusters() {
        assert_eq!(
            Plan::new(32 * GIB_SECTORS + 2047, IDENTITY)
                .unwrap()
                .cluster_sectors,
            64
        );
        assert_eq!(
            Plan::new(33 * GIB_SECTORS, IDENTITY)
                .unwrap()
                .cluster_sectors,
            256
        );
    }

    #[test]
    fn impossible_drive_sizes_are_refused() {
        assert_eq!(
            Plan::new(100_000, IDENTITY),
            Err(LayoutError::TooSmall { sectors: 100_000 })
        );
        assert_eq!(Plan::new(1 << 33, IDENTITY), Err(LayoutError::TooLarge));
    }

    #[test]
    fn sector_zero_carries_boot_code_identity_and_both_partitions() {
        let images = images();
        let plan = Plan::new(60_063_744, IDENTITY).unwrap();
        let sector = plan.sector0(&images);

        assert_eq!(sector[..384], images.boot[..384]);
        assert_eq!(sector[384..400], [0xAB; 16]);
        assert_eq!(sector[400..440], images.boot[400..440]);
        assert_eq!(sector[440..444], [1, 2, 3, 4]);
        let table = mbr::read_table(&sector).unwrap();
        assert_eq!(
            table[0],
            Some(Partition {
                bootable: true,
                kind: 0x07,
                start_lba: 2048,
                sectors: 59_996_160
            })
        );
        assert_eq!(
            table[1],
            Some(Partition {
                bootable: false,
                kind: 0xEF,
                start_lba: 59_998_208,
                sectors: 65_536
            })
        );
        assert_eq!(table[2..], [None, None]);
    }
}

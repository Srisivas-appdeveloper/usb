//! Creating an empty exFAT volume.

use bootpilot_usbio::BlockDevice;

use super::{
    boot_checksum, table_checksum, upcase, write_sectors, ExfatError, Region, BOOT_REGION_SECTORS,
    ENTRY_BITMAP, ENTRY_LABEL, ENTRY_LEN, ENTRY_UPCASE, FAT_END_OF_CHAIN, FIRST_CLUSTER, SIGNATURE,
};
use crate::SECTOR;

/// Sector, relative to the volume, where the FAT starts, and the alignment
/// of the cluster heap: 1 MiB, so clusters line up with flash erase blocks.
const ALIGNMENT_SECTORS: u64 = 2048;
const MAX_LABEL_UNITS: usize = 11;
/// The largest cluster count the format allows.
const MAX_CLUSTERS: u64 = 0xFFFF_FFF5;

pub struct FormatOptions {
    pub label: String,
    /// Sectors per cluster; a power of two.
    pub cluster_sectors: u32,
    pub serial: u32,
}

/// Where everything goes in a new volume.
pub(super) struct Layout {
    pub fat_offset: u64,
    pub fat_sectors: u64,
    pub heap_offset: u64,
    pub cluster_count: u64,
    pub bitmap_clusters: u64,
    pub upcase_clusters: u64,
}

impl Layout {
    fn plan(sectors: u64, cluster_sectors: u64, upcase_bytes: u64) -> Result<Self, ExfatError> {
        let cluster_bytes = cluster_sectors * SECTOR as u64;
        let fat_offset = ALIGNMENT_SECTORS;
        let too_small = || ExfatError::BadGeometry(format!("{sectors} sectors is too small"));

        // The FAT is sized for a slightly generous cluster count, taken
        // before the space for the FAT itself is known.
        let estimate = sectors.checked_sub(fat_offset).ok_or_else(too_small)? / cluster_sectors;
        let fat_sectors = ((estimate + u64::from(FIRST_CLUSTER)) * 4).div_ceil(SECTOR as u64);
        let heap_offset =
            (fat_offset + fat_sectors).next_multiple_of(ALIGNMENT_SECTORS.max(cluster_sectors));
        let cluster_count =
            sectors.checked_sub(heap_offset).ok_or_else(too_small)? / cluster_sectors;

        let bitmap_clusters = cluster_count.div_ceil(8).div_ceil(cluster_bytes);
        let upcase_clusters = upcase_bytes.div_ceil(cluster_bytes);
        // Bitmap, up-case table, the root folder, and room for at least
        // one file.
        if cluster_count < bitmap_clusters + upcase_clusters + 2 {
            return Err(too_small());
        }
        if cluster_count > MAX_CLUSTERS {
            return Err(ExfatError::BadGeometry(format!(
                "{cluster_count} clusters is more than exFAT allows; use larger clusters"
            )));
        }
        Ok(Layout {
            fat_offset,
            fat_sectors,
            heap_offset,
            cluster_count,
            bitmap_clusters,
            upcase_clusters,
        })
    }
}

/// How many bytes of files a freshly formatted volume of `sectors` sectors
/// can hold, so a caller can refuse an image that will not fit before it
/// erases anything.
pub fn capacity_when_empty(sectors: u64, cluster_sectors: u32) -> Result<u64, ExfatError> {
    let cluster_sectors = u64::from(cluster_sectors);
    let table = upcase::build_compressed();
    let layout = Layout::plan(sectors, cluster_sectors, table.len() as u64)?;
    let used = layout.bitmap_clusters + layout.upcase_clusters + 1;
    Ok((layout.cluster_count - used) * cluster_sectors * SECTOR as u64)
}

/// Writes an empty exFAT volume into `region`, replacing whatever was
/// there.
pub fn format(
    device: &mut dyn BlockDevice,
    region: Region,
    options: &FormatOptions,
) -> Result<(), ExfatError> {
    let cluster_sectors = u64::from(options.cluster_sectors);
    if !options.cluster_sectors.is_power_of_two() {
        return Err(ExfatError::BadGeometry(format!(
            "{cluster_sectors} sectors per cluster is not a power of two"
        )));
    }
    let label: Vec<u16> = options.label.encode_utf16().collect();
    if label.len() > MAX_LABEL_UNITS {
        return Err(ExfatError::NameInvalid(options.label.clone()));
    }

    let upcase_table = upcase::build_compressed();
    let layout = Layout::plan(region.sectors, cluster_sectors, upcase_table.len() as u64)?;
    let cluster_bytes = (cluster_sectors as usize) * SECTOR;
    let bitmap_first = u64::from(FIRST_CLUSTER);
    let upcase_first = bitmap_first + layout.bitmap_clusters;
    let root_cluster = upcase_first + layout.upcase_clusters;
    let used_clusters = layout.bitmap_clusters + layout.upcase_clusters + 1;

    // --- Boot regions: the main one and its backup --------------------
    let mut boot = vec![0u8; BOOT_REGION_SECTORS as usize * SECTOR];
    boot[0..3].copy_from_slice(&[0xEB, 0x76, 0x90]);
    boot[3..11].copy_from_slice(SIGNATURE);
    boot[64..72].copy_from_slice(&region.start_lba.to_le_bytes());
    boot[72..80].copy_from_slice(&region.sectors.to_le_bytes());
    boot[80..84].copy_from_slice(&(layout.fat_offset as u32).to_le_bytes());
    boot[84..88].copy_from_slice(&(layout.fat_sectors as u32).to_le_bytes());
    boot[88..92].copy_from_slice(&(layout.heap_offset as u32).to_le_bytes());
    boot[92..96].copy_from_slice(&(layout.cluster_count as u32).to_le_bytes());
    boot[96..100].copy_from_slice(&(root_cluster as u32).to_le_bytes());
    boot[100..104].copy_from_slice(&options.serial.to_le_bytes());
    boot[104..106].copy_from_slice(&0x0100u16.to_le_bytes());
    boot[108] = 9; // 512-byte sectors
    boot[109] = options.cluster_sectors.trailing_zeros() as u8;
    boot[110] = 1; // one FAT
    boot[111] = 0x80; // BIOS drive number of a hard disk
    boot[112] = 0xFF; // percent in use: not tracked
    boot[510..512].copy_from_slice(&[0x55, 0xAA]);
    // The eight extended boot sectors carry only their signature.
    for sector in 1..=8 {
        boot[sector * SECTOR + 510..(sector + 1) * SECTOR].copy_from_slice(&[0x55, 0xAA]);
    }
    let checksum = boot_checksum(&boot).to_le_bytes();
    for word in boot[11 * SECTOR..].as_chunks_mut::<4>().0 {
        word.copy_from_slice(&checksum);
    }

    // Everything before the cluster heap is written in full, so nothing
    // of an older filesystem survives there.
    let mut head = vec![0u8; layout.fat_offset as usize * SECTOR];
    head[..boot.len()].copy_from_slice(&boot);
    head[boot.len()..2 * boot.len()].copy_from_slice(&boot);
    write_sectors(device, region.start_lba, &head)?;

    // --- FAT ----------------------------------------------------------
    let fat_region_sectors = layout.heap_offset - layout.fat_offset;
    let mut fat = vec![0u8; fat_region_sectors as usize * SECTOR];
    let mut set_fat = |cluster: u64, value: u32| {
        fat[cluster as usize * 4..][..4].copy_from_slice(&value.to_le_bytes());
    };
    set_fat(0, 0xFFFF_FFF8);
    set_fat(1, 0xFFFF_FFFF);
    for (first, count) in [
        (bitmap_first, layout.bitmap_clusters),
        (upcase_first, layout.upcase_clusters),
        (root_cluster, 1),
    ] {
        for cluster in first..first + count {
            let next = if cluster + 1 < first + count {
                (cluster + 1) as u32
            } else {
                FAT_END_OF_CHAIN
            };
            set_fat(cluster, next);
        }
    }
    write_sectors(device, region.start_lba + layout.fat_offset, &fat)?;
    drop(fat);

    // --- Cluster heap: bitmap, up-case table, root folder --------------
    let mut heap = vec![0u8; used_clusters as usize * cluster_bytes];
    for cluster in 0..used_clusters as usize {
        heap[cluster / 8] |= 1 << (cluster % 8);
    }
    let upcase_start = layout.bitmap_clusters as usize * cluster_bytes;
    heap[upcase_start..upcase_start + upcase_table.len()].copy_from_slice(&upcase_table);

    let root_start = upcase_start + layout.upcase_clusters as usize * cluster_bytes;
    let root = &mut heap[root_start..];
    let mut entry = 0;
    if !label.is_empty() {
        root[0] = ENTRY_LABEL;
        root[1] = label.len() as u8;
        for (index, unit) in label.iter().enumerate() {
            root[2 + index * 2..][..2].copy_from_slice(&unit.to_le_bytes());
        }
        entry += ENTRY_LEN;
    }
    root[entry] = ENTRY_BITMAP;
    root[entry + 20..entry + 24].copy_from_slice(&(bitmap_first as u32).to_le_bytes());
    root[entry + 24..entry + 32].copy_from_slice(&layout.cluster_count.div_ceil(8).to_le_bytes());
    entry += ENTRY_LEN;
    root[entry] = ENTRY_UPCASE;
    root[entry + 4..entry + 8].copy_from_slice(&table_checksum(&upcase_table).to_le_bytes());
    root[entry + 20..entry + 24].copy_from_slice(&(upcase_first as u32).to_le_bytes());
    root[entry + 24..entry + 32].copy_from_slice(&(upcase_table.len() as u64).to_le_bytes());

    write_sectors(device, region.start_lba + layout.heap_offset, &heap)?;
    device.flush()?;
    Ok(())
}

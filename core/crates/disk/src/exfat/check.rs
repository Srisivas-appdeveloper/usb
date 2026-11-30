//! A read-only examination of a whole volume, made before anything on it
//! is changed.
//!
//! The driver acts on what a volume says about itself: where a file's
//! clusters are, which clusters are free, how the entries of a folder
//! belong together. On a volume where those statements contradict each
//! other, an operation that is correct in itself destroys something: a
//! file freed takes the clusters of another with it, a new file is given
//! space that is in use. So nothing is written to a volume until all of it
//! has been read and found to agree with itself:
//!
//! * every folder, however deep, parses from its first entry to the end
//!   of its last cluster: entry sets complete, their checksums and name
//!   hashes right, sizes possible, nothing after the entry that ends it;
//! * every file and folder has exactly the clusters its size needs, in one
//!   run or as a chain in the FAT that ends where it should;
//! * every one of those clusters lies inside the volume, is marked as in
//!   use in the allocation bitmap, and belongs to nothing else, the
//!   volume's own structures included.
//!
//! The boot region's checksum, the allocation bitmap and the up-case table
//! are checked when the volume is opened. What else the boot sector must
//! say is looked at then too, and held against the volume here: it can be
//! read with a boot sector that breaks the rules, and is not written to.
//!
//! Clusters that are marked as in use and belong to nothing are let pass.
//! They are what a copy leaves behind when the drive is pulled out at the
//! wrong moment, they waste space, and no operation here can be led by
//! them to touch a file: space for new data is only ever taken from
//! clusters marked as free. The examination counts them, so that the user
//! can be told that space is lost and how to get it back.

use bootpilot_usbio::BlockDevice;

use super::volume::{forbidden_in_names, to_runs, Found, Run, Volume};
use super::{
    read_sectors, ExfatError, ENTRY_BITMAP, ENTRY_FILE, ENTRY_IN_USE, ENTRY_LABEL, ENTRY_LEN,
    ENTRY_UPCASE, FAT_END_OF_CHAIN, FIRST_CLUSTER,
};
use crate::SECTOR;

/// How much folder data is read before the examination gives up. Every
/// folder takes at least a cluster, used or not: this is 8,000 folders on
/// a drive with 128 KiB clusters, 32,000 on one with 32 KiB clusters.
const MAX_FOLDER_DATA: u64 = 1 << 30;
/// How deep folders may be nested. A path of 32,760 characters, the most
/// exFAT allows, cannot be deeper than this by much.
const MAX_DEPTH: usize = 256;
/// The FAT is read this many sectors at a time.
const FAT_WINDOW_SECTORS: u64 = 128;
const FLAG_ALLOCATION_POSSIBLE: u8 = 0x01;

/// How far an examination has come.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Progress {
    /// Folders read so far.
    pub folders: u64,
    /// Bytes of folders read so far.
    pub bytes: u64,
}

/// What an examination found out about a volume that is consistent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Checked {
    pub folders: u64,
    /// Space that is marked as in use and belongs to no file or folder.
    pub lost_bytes: u64,
}

/// What a run of clusters on a volume is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    AllocationBitmap,
    UpcaseTable,
    Folder,
    File,
}

/// One thing on a volume and the clusters it has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub kind: Kind,
    /// Folder names and the item's own, joined by `/`. Empty for the top
    /// folder and the volume's own structures.
    pub path: String,
    /// The length of a file; the space a folder's entries take.
    pub size: u64,
    /// Runs of clusters, as first cluster and count, in order.
    pub runs: Vec<(u32, u32)>,
}

/// Which clusters have been found to belong to something.
struct Claims {
    bits: Vec<u8>,
}

/// A stretch of the FAT held in memory.
struct FatWindow {
    first_sector: u64,
    data: Vec<u8>,
}

/// A folder waiting to be read.
struct Pending {
    path: String,
    depth: usize,
    clusters: Vec<u32>,
}

impl Volume {
    /// Examines the whole volume. `Ok` means its folders, its FAT and its
    /// allocation bitmap agree with each other; nothing is written either
    /// way. `watch` is told after every folder how far it has come.
    pub fn verify(
        &self,
        device: &mut dyn BlockDevice,
        watch: &mut dyn FnMut(Progress),
    ) -> Result<Checked, ExfatError> {
        self.examine(device, None, watch)
    }

    /// Examines the whole volume like [`Volume::verify`] and lists
    /// everything on it with its clusters.
    pub fn census(&self, device: &mut dyn BlockDevice) -> Result<Vec<Item>, ExfatError> {
        let mut items = Vec::new();
        self.examine(device, Some(&mut items), &mut |_| {})?;
        Ok(items)
    }

    fn examine(
        &self,
        device: &mut dyn BlockDevice,
        items: Option<&mut Vec<Item>>,
        watch: &mut dyn FnMut(Progress),
    ) -> Result<Checked, ExfatError> {
        self.walk(device, items, watch)
            .map_err(|error| match error {
                ExfatError::Corrupt(why) => ExfatError::Damaged(why),
                other => other,
            })
    }

    fn walk(
        &self,
        device: &mut dyn BlockDevice,
        mut items: Option<&mut Vec<Item>>,
        watch: &mut dyn FnMut(Progress),
    ) -> Result<Checked, ExfatError> {
        if let Some(fault) = &self.fault {
            return Err(ExfatError::Corrupt(fault.clone()));
        }
        let mut claims = Claims {
            bits: vec![0; (self.cluster_count as usize).div_ceil(8)],
        };
        let mut fat = FatWindow {
            first_sector: 0,
            data: Vec::new(),
        };

        // The volume's own structures come first: nothing may share a
        // cluster with them, and they not with each other.
        let own = [
            (Kind::Folder, &self.root_clusters, "the top folder"),
            (
                Kind::AllocationBitmap,
                &self.bitmap_clusters,
                "the allocation bitmap",
            ),
            (
                Kind::UpcaseTable,
                &self.upcase_clusters,
                "the up-case table",
            ),
        ];
        for (kind, clusters, what) in own {
            for &cluster in clusters {
                claims.take(self, cluster, what)?;
            }
            if let Some(items) = items.as_deref_mut() {
                items.push(Item {
                    kind,
                    path: String::new(),
                    size: clusters.len() as u64 * self.cluster_bytes(),
                    runs: pairs(&to_runs(clusters)),
                });
            }
        }

        let mut budget = MAX_FOLDER_DATA;
        let mut progress = Progress::default();
        let mut waiting = vec![Pending {
            path: String::new(),
            depth: 0,
            clusters: self.root_clusters.clone(),
        }];
        while let Some(folder) = waiting.pop() {
            let data = self.read_entries(device, &folder.clusters, &mut budget)?;
            progress.folders += 1;
            progress.bytes += data.len() as u64;
            watch(progress);
            check_kinds(&data, folder.depth == 0, &folder.path)?;
            for found in self.scan(&data)? {
                let path = if folder.path.is_empty() {
                    found.info.name.clone()
                } else {
                    format!("{}/{}", folder.path, found.info.name)
                };
                let clusters = self.claim_clusters(device, &found, &path, &mut claims, &mut fat)?;
                if let Some(items) = items.as_deref_mut() {
                    items.push(Item {
                        kind: if found.info.is_directory {
                            Kind::Folder
                        } else {
                            Kind::File
                        },
                        path: path.clone(),
                        size: found.info.size,
                        runs: pairs(&clusters),
                    });
                }
                if found.info.is_directory {
                    if folder.depth == MAX_DEPTH {
                        return Err(ExfatError::Unchecked(format!(
                            "its folders are nested more than {MAX_DEPTH} deep"
                        )));
                    }
                    waiting.push(Pending {
                        path,
                        depth: folder.depth + 1,
                        clusters: clusters
                            .iter()
                            .flat_map(|run| run.first..run.first + run.clusters)
                            .collect(),
                    });
                }
            }
        }
        let lost = (0..self.cluster_count)
            .filter(|&index| self.is_used(index) && !claims.has(index))
            .count() as u64;
        Ok(Checked {
            folders: progress.folders,
            lost_bytes: lost * self.cluster_bytes(),
        })
    }

    /// Checks what one entry says about its file or folder and claims the
    /// clusters it names. Returns them as runs.
    fn claim_clusters(
        &self,
        device: &mut dyn BlockDevice,
        found: &Found,
        path: &str,
        claims: &mut Claims,
        fat: &mut FatWindow,
    ) -> Result<Vec<Run>, ExfatError> {
        let bad = |why: &str| ExfatError::Corrupt(format!("{path} {why}"));
        let size = found.info.size;
        // Two entries and those of the name, fifteen characters each: no
        // more, or what follows the name would be taken for part of it.
        if found.entries != 2 + found.units.len().div_ceil(15) {
            return Err(bad("has a different number of entries than its name needs"));
        }
        if found.units.iter().any(forbidden_in_names) {
            return Err(bad("has a character in its name that exFAT does not allow"));
        }
        if self.name_hash(&found.units) != found.name_hash {
            return Err(bad("is recorded with the wrong name hash"));
        }
        if found.valid_size > size {
            return Err(bad("is recorded as written further than it is long"));
        }
        if found.info.is_directory
            && (size == 0 || !size.is_multiple_of(self.cluster_bytes()) || found.valid_size != size)
        {
            return Err(bad("is a folder of an impossible size"));
        }
        let needed = size.div_ceil(self.cluster_bytes());
        if needed > u64::from(self.cluster_count) {
            return Err(bad("is recorded as larger than the volume"));
        }
        if needed == 0 {
            return if found.first_cluster == 0 {
                Ok(Vec::new())
            } else {
                Err(bad("is empty and yet recorded with clusters"))
            };
        }
        if found.flags & FLAG_ALLOCATION_POSSIBLE == 0 {
            return Err(bad("has a size and is recorded as having no clusters"));
        }

        if found.contiguous {
            let run = Run {
                first: found.first_cluster,
                clusters: needed as u32,
            };
            let inside = self.is_valid_cluster(run.first)
                && u64::from(run.first - FIRST_CLUSTER) + needed <= u64::from(self.cluster_count);
            if !inside {
                return Err(bad("is recorded with clusters outside the volume"));
            }
            for cluster in run.first..run.first + run.clusters {
                claims.take(self, cluster, path)?;
            }
            return Ok(vec![run]);
        }

        // A chain in the FAT: exactly as many clusters as the size needs,
        // then the end mark.
        let mut runs: Vec<Run> = Vec::new();
        let mut cluster = found.first_cluster;
        for index in 0..needed {
            claims.take(self, cluster, path)?;
            match runs.last_mut() {
                Some(run) if run.first + run.clusters == cluster => run.clusters += 1,
                _ => runs.push(Run {
                    first: cluster,
                    clusters: 1,
                }),
            }
            let next = fat.next(self, device, cluster)?;
            if index + 1 == needed {
                if next != FAT_END_OF_CHAIN {
                    return Err(bad("has a cluster chain longer than its size"));
                }
            } else if next == FAT_END_OF_CHAIN {
                return Err(bad("has a cluster chain shorter than its size"));
            }
            cluster = next;
        }
        Ok(runs)
    }

    /// Reads all of a folder: what follows the entry that ends it has to
    /// be looked at too.
    fn read_entries(
        &self,
        device: &mut dyn BlockDevice,
        clusters: &[u32],
        budget: &mut u64,
    ) -> Result<Vec<u8>, ExfatError> {
        let bytes = clusters.len() as u64 * self.cluster_bytes();
        if bytes > *budget {
            return Err(ExfatError::TooManyFolders {
                limit: MAX_FOLDER_DATA,
            });
        }
        *budget -= bytes;
        self.read_clusters(device, clusters)
    }
}

impl Claims {
    /// Whether the cluster with this index has been found to belong to
    /// something.
    fn has(&self, index: u32) -> bool {
        self.bits[index as usize / 8] & (1 << (index % 8)) != 0
    }

    /// Records that `cluster` belongs to `what`, unless it cannot.
    fn take(&mut self, volume: &Volume, cluster: u32, what: &str) -> Result<(), ExfatError> {
        if !volume.is_valid_cluster(cluster) {
            return Err(ExfatError::Corrupt(format!(
                "{what} is recorded with cluster {cluster:#x}, which the volume does not have"
            )));
        }
        let index = cluster - FIRST_CLUSTER;
        if !volume.is_used(index) {
            return Err(ExfatError::Corrupt(format!(
                "{what} has cluster {cluster}, which is marked as free"
            )));
        }
        let (byte, bit) = (index as usize / 8, 1u8 << (index % 8));
        if self.bits[byte] & bit != 0 {
            return Err(ExfatError::Corrupt(format!(
                "{what} has cluster {cluster}, which also belongs to something else"
            )));
        }
        self.bits[byte] |= bit;
        Ok(())
    }
}

impl FatWindow {
    /// The FAT's entry for `cluster`, which the caller has checked to be
    /// one the volume has.
    fn next(
        &mut self,
        volume: &Volume,
        device: &mut dyn BlockDevice,
        cluster: u32,
    ) -> Result<u32, ExfatError> {
        let sector = u64::from(cluster) * 4 / SECTOR as u64;
        let held = (self.data.len() / SECTOR) as u64;
        if sector < self.first_sector || sector >= self.first_sector + held {
            // The FAT ends where the clusters start; `open` checked that
            // it has an entry for every cluster before that.
            let fat_sectors = volume.heap_offset - volume.fat_offset;
            let count = FAT_WINDOW_SECTORS.min(fat_sectors - sector);
            self.data = read_sectors(
                device,
                volume.region.start_lba + volume.fat_offset + sector,
                count,
            )?;
            self.first_sector = sector;
        }
        let at = (sector - self.first_sector) as usize * SECTOR + cluster as usize * 4 % SECTOR;
        Ok(u32::from_le_bytes([
            self.data[at],
            self.data[at + 1],
            self.data[at + 2],
            self.data[at + 3],
        ]))
    }
}

/// Checks that a folder holds only entries of kinds that belong in it:
/// files and folders anywhere; in the top folder also one allocation
/// bitmap, one up-case table, at most one volume label and a volume GUID.
/// An entry of another kind, or a piece of a file's entries with no file
/// before it, is something no program agrees on what to do with.
fn check_kinds(data: &[u8], top: bool, path: &str) -> Result<(), ExfatError> {
    const VOLUME_GUID: u8 = 0xA0;
    let place = if top { "the top folder" } else { path };
    let (mut bitmaps, mut tables, mut labels) = (0, 0, 0);
    let entries = data.as_chunks::<ENTRY_LEN>().0;
    let mut index = 0;
    while index < entries.len() {
        let entry = &entries[index];
        index += 1;
        match entry[0] {
            // The entry that ends the folder. Nothing may follow it:
            // whoever writes the next entry there would bring what
            // follows back as part of the folder.
            0 => {
                if entries[index..].iter().any(|entry| entry[0] != 0) {
                    return Err(ExfatError::Corrupt(format!(
                        "{place} has entries after the one that ends it"
                    )));
                }
                break;
            }
            kind if kind & ENTRY_IN_USE == 0 => {}
            // A file's further entries were checked with it.
            ENTRY_FILE => index += usize::from(entry[1]),
            ENTRY_BITMAP if top => bitmaps += 1,
            ENTRY_UPCASE if top => tables += 1,
            ENTRY_LABEL if top => labels += 1,
            VOLUME_GUID if top => {}
            kind => {
                return Err(ExfatError::Corrupt(format!(
                    "{place} holds an entry of a kind ({kind:#04x}) that does not belong there"
                )))
            }
        }
    }
    if top && (bitmaps != 1 || tables != 1 || labels > 1) {
        return Err(ExfatError::Corrupt(format!(
            "the top folder holds {bitmaps} allocation bitmaps, {tables} up-case tables and \
             {labels} volume labels"
        )));
    }
    Ok(())
}

fn pairs(runs: &[Run]) -> Vec<(u32, u32)> {
    runs.iter().map(|run| (run.first, run.clusters)).collect()
}

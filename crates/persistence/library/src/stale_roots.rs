// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Overlap checks of a candidate location root against the registered roots on
//! its volume, including the search of the candidate's folders for registered
//! roots whose stored path no longer resolves.

use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::Arc;
use std::time::Duration;

use platevault_model::{FileIdentity, Location, NativePath, Revision, VolumeIdentity};
use sqlx::SqliteConnection;
use uuid::Uuid;

use super::{
    blocking, conflict, location_from_row, real_directory, root_proven, roots_overlap, scoped,
    Catalog, LibraryError, Result,
};
#[cfg(unix)]
use super::{device_of, lstat, stamp_of};

/// How a registered root that no longer resolves is treated by an overlap check.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum StaleRoots {
    /// Reselecting a location: `same_root` already proved the candidate is that
    /// location's recorded folder, so a stale sibling is compared on what the
    /// catalog recorded instead of blocking the recovery.
    Compare,
    /// Registration and remap: a stale root may sit at a new path below the
    /// candidate, so beyond that comparison it is collected for a search of the
    /// candidate's folders for its recorded folder identity. Without a stable folder
    /// identity the change is refused, naming the root and the way out.
    Search,
}

/// Limits of one search of a candidate's folders for stale registered roots. A
/// search that reaches either is incomplete, and the change is refused.
#[derive(Clone, Copy)]
#[cfg_attr(not(unix), allow(dead_code))]
pub struct SearchBounds {
    pub folders: usize,
    pub time: Duration,
}

pub const STALE_ROOT_SEARCH: SearchBounds =
    SearchBounds { folders: 100_000, time: Duration::from_secs(10) };

/// Searches made for one change before stale roots that keep changing under it are
/// refused with a `Conflict`, to be retried.
pub const STALE_ROOT_SEARCH_ATTEMPTS: usize = 3;

/// A registered root on the candidate's volume whose stored path no longer
/// resolves, with the `(device, inode)` its recorded folder would have there.
pub struct StaleRoot {
    location: Location,
    folder: (u64, u64),
    error: LibraryError,
}

/// The overlap of a candidate with the registered roots on its volume, short of
/// searching the candidate for the stale ones.
pub struct OverlapPlan {
    candidate: CanonicalRoot,
    stale: Vec<StaleRoot>,
}

/// A candidate folder as it was searched, with the recorded folders of the stale
/// roots the search proved absent from it.
pub struct Searched {
    candidate: CanonicalRoot,
    absent: Vec<(u64, u64)>,
}

/// A stale root the writer transaction found that the search did not cover.
pub struct Unsearched {
    id: Uuid,
    revision: Revision,
}

/// Refuse a root that is, contains or lies inside another registered root on the
/// same volume. Overlap is decided on canonical ancestry and folder identity, never
/// on the path text the user chose: links anywhere above either root (macOS
/// `/var` → `/private/var`, a linked home folder) resolve first. The candidate must
/// resolve. A registered root that no longer resolves (a renamed, moved or deleted
/// folder, a volume remounted under another name) is handled by `mode`; in `Search`
/// mode the ones the candidate must still be searched for are returned.
pub async fn plan_overlap(
    conn: &mut SqliteConnection,
    exclude: Option<Uuid>,
    path: &NativePath,
    identity: &FileIdentity,
    mode: StaleRoots,
) -> Result<OverlapPlan> {
    let rows = sqlx::query(
        "SELECT * FROM locations WHERE volume_filesystem = ?1 AND volume_stable_id = ?2 \
         AND lifecycle = 'active'",
    )
    .bind(identity.volume.filesystem.as_str())
    .bind(identity.volume.stable_id.as_deref())
    .fetch_all(&mut *conn)
    .await?;
    let candidate =
        CanonicalRoot::resolve(path).map_err(|error| scoped(error, path.clone(), None))?;
    let volume = &identity.volume;
    let mut stale = Vec::new();
    for row in &rows {
        let other = location_from_row(row)?;
        if Some(other.id) == exclude {
            continue;
        }
        // Only a remount-stable id proves the same folder; an unstable id (FAT entry
        // positions, SMB) can be reused by an unrelated folder.
        let overlaps = root_proven(&other.identity, identity)
            || match CanonicalRoot::resolve(&other.path) {
                Ok(resolved) => resolved.overlaps(&candidate, volume),
                Err(error) => {
                    let recorded = candidate.descends_from(&other.identity)
                        || roots_overlap(&other.path, path, volume)
                        || roots_overlap(&other.path, &candidate.path, volume);
                    if !recorded && mode == StaleRoots::Search {
                        let Some(folder) = candidate.recorded_folder(&other.identity) else {
                            return Err(unprovable_stale_root(&other, &error, path));
                        };
                        stale.push(StaleRoot { location: other, folder, error });
                        continue;
                    }
                    recorded
                }
            };
        if overlaps {
            return Err(scoped(
                LibraryError::IdentityConflict(format!(
                    "folder overlaps registered location {:?}",
                    other.name
                )),
                path.clone(),
                Some(other.id),
            ));
        }
    }
    Ok(OverlapPlan { candidate, stale })
}

/// Inside the writer transaction: repeat the overlap checks on the current catalog
/// and filesystem. Every stale root must be one `searched` proved absent from this
/// same candidate folder; the first that is not is returned, so the candidate is
/// searched again.
pub async fn recheck_overlap(
    conn: &mut SqliteConnection,
    exclude: Option<Uuid>,
    path: &NativePath,
    identity: &FileIdentity,
    searched: &Searched,
) -> Result<Option<Unsearched>> {
    let plan = plan_overlap(conn, exclude, path, identity, StaleRoots::Search).await?;
    let same_folder = plan.candidate == searched.candidate;
    Ok(plan
        .stale
        .iter()
        .find(|stale| !same_folder || !searched.absent.contains(&stale.folder))
        .map(|stale| Unsearched {
            id: stale.location.id,
            revision: stale.location.decision_revision,
        }))
}

impl Catalog {
    /// Plan a candidate's overlap on a reader snapshot, then search its folders for
    /// every stale root on the blocking pool without the writer lock, so a long walk
    /// delays no catalog write.
    pub(super) async fn search_stale_roots(
        &self,
        exclude: Option<Uuid>,
        path: &NativePath,
        identity: &FileIdentity,
    ) -> Result<Searched> {
        let plan = {
            let mut conn = self.reader().await?;
            plan_overlap(&mut conn, exclude, path, identity, StaleRoots::Search).await?
        };
        let absent: Vec<(u64, u64)> = plan.stale.iter().map(|stale| stale.folder).collect();
        if !absent.is_empty() {
            let root = plan.candidate.path.to_path_buf()?;
            let wanted = absent.clone();
            #[cfg(test)]
            let hook = Arc::clone(&self.stale_search_hook);
            let search = blocking(move || {
                #[cfg(test)]
                if let Some(hook) = hook.blocking_lock().as_mut() {
                    hook();
                }
                Ok(search_folders(&root, &wanted, STALE_ROOT_SEARCH))
            })
            .await?;
            refuse_held_stale_roots(&search, &plan.stale, path)?;
        }
        Ok(Searched { candidate: plan.candidate, absent })
    }

    /// Run `hook` on the search thread before each stale-root search. Its
    /// callers are Unix-only tests.
    #[cfg(all(test, unix))]
    pub(super) async fn set_stale_search_hook(&self, hook: impl FnMut() + Send + 'static) {
        *self.stale_search_hook.lock().await = Some(Box::new(hook));
    }
}

/// After a writer transaction found a stale root the last search did not cover,
/// count another search, or refuse with a `Conflict` on that root, to be retried,
/// once `STALE_ROOT_SEARCH_ATTEMPTS` searches were made.
pub fn search_again(attempt: &mut usize, stale: &Unsearched) -> Result<()> {
    if *attempt >= STALE_ROOT_SEARCH_ATTEMPTS {
        return Err(conflict(stale.id, stale.revision));
    }
    *attempt += 1;
    Ok(())
}

/// A root resolved through every link to its canonical folder. On Unix it also
/// carries the `(device, inode)` of that folder and of each folder above it; other
/// hosts have no stable folder identity here, so they compare canonical paths only.
#[derive(PartialEq, Eq)]
pub struct CanonicalRoot {
    pub path: NativePath,
    pub ancestry: Option<Vec<(u64, u64)>>,
}

impl CanonicalRoot {
    pub fn resolve(root: &NativePath) -> Result<Self> {
        let given = root.to_path_buf()?;
        let canonical =
            std::fs::canonicalize(&given).map_err(|error| LibraryError::from_io(&given, &error))?;
        let ancestry = folder_ancestry(&canonical)?;
        Ok(Self { path: NativePath::from_path(&canonical), ancestry })
    }

    /// Same folder, ancestor or descendant, by folder identity or canonical path.
    pub fn overlaps(&self, other: &Self, volume: &VolumeIdentity) -> bool {
        let by_identity = match (&self.ancestry, &other.ancestry) {
            (Some(own), Some(theirs)) => match (own.first(), theirs.first()) {
                (Some(root), Some(their_root)) => theirs.contains(root) || own.contains(their_root),
                _ => true,
            },
            _ => false,
        };
        by_identity || roots_overlap(&self.path, &other.path, volume)
    }

    /// The recorded root folder is this root or one of its ancestors on its volume.
    pub fn descends_from(&self, recorded: &FileIdentity) -> bool {
        match (&self.ancestry, self.recorded_folder(recorded)) {
            (Some(ancestry), Some(folder)) => ancestry.contains(&folder),
            _ => false,
        }
    }

    /// The `(device, inode)` the recorded root folder has on this root's device, when
    /// this host carries folder identity and the recorded id is remount-stable.
    pub fn recorded_folder(&self, recorded: &FileIdentity) -> Option<(u64, u64)> {
        let &(device, _) = self.ancestry.as_ref()?.first()?;
        if !recorded.volume.file_ids_stable {
            return None;
        }
        Some((device, FileIdentity::unix_inode(recorded.file_id.as_deref()?)?))
    }
}

#[cfg(unix)]
fn folder_ancestry(canonical: &Path) -> Result<Option<Vec<(u64, u64)>>> {
    let mut ancestry = Vec::new();
    for folder in canonical.ancestors() {
        ancestry.push(stamp_of(&real_directory(folder)?));
    }
    Ok(Some(ancestry))
}

// Creation times are not identity: copies and extraction preserve them, FAT/exFAT
// round them and some filesystems report none. Canonicalization already resolved
// junctions and links, so the canonical path is the comparison.
#[cfg(not(unix))]
fn folder_ancestry(canonical: &Path) -> Result<Option<Vec<(u64, u64)>>> {
    real_directory(canonical)?;
    Ok(None)
}

/// A stale root on a volume or host without stable folder identity: nothing proves
/// the candidate does not hold it at a new path. The ways out are reselecting it
/// where it now is, or a reviewed Retire location when it was deleted or cannot be
/// verified again; a folder made at its stored path would let a renamed or moved
/// root be registered a second time where it now is.
fn unprovable_stale_root(
    stale: &Location,
    error: &LibraryError,
    path: &NativePath,
) -> LibraryError {
    scoped(
        LibraryError::IdentityConflict(format!(
            "registered location {name:?} at {stored} no longer resolves ({error}), and without \
             a stable folder identity this folder cannot be proven not to hold it; reselect \
             {name:?} at its current folder (where it was renamed or moved to, or where its \
             volume is now mounted), or, if it was deleted or will not be verified again, \
             review and confirm Retire location for {name:?}, then try again",
            name = stale.name,
            stored = stale.path.display(),
        )),
        path.clone(),
        Some(stale.id),
    )
}

/// Refuse a candidate whose folders hold a stale root's recorded folder, naming
/// both, or whose folders could not all be searched for it.
fn refuse_held_stale_roots(
    search: &FolderSearch,
    stale: &[StaleRoot],
    path: &NativePath,
) -> Result<()> {
    let (held, message) = match search {
        FolderSearch::Absent => return Ok(()),
        FolderSearch::Found { index, path: found } => {
            let held = &stale[*index];
            let message = format!(
                "registered location {name:?} at {stored} no longer resolves ({error}); its \
                 folder is now {found}, inside this folder, so reselect it there first",
                name = held.location.name,
                stored = held.location.path.display(),
                error = held.error,
                found = NativePath::from_path(found).display(),
            );
            (held, message)
        }
        FolderSearch::Incomplete(reason) => {
            let held = &stale[0];
            let message = format!(
                "registered location {name:?} at {stored} no longer resolves ({error}), and this \
                 folder cannot be searched for it: {reason}; reselect {name:?} at its current \
                 folder first, review and confirm Retire location for {name:?} if it was \
                 deleted, or choose a folder that can be searched completely",
                name = held.location.name,
                stored = held.location.path.display(),
                error = held.error,
            );
            (held, message)
        }
    };
    Err(scoped(LibraryError::IdentityConflict(message), path.clone(), Some(held.location.id)))
}

/// Outcome of searching a root's folders for recorded folder identities.
#[cfg_attr(not(unix), allow(dead_code))]
pub enum FolderSearch {
    Absent,
    /// `index` is the position of the matched identity in the search.
    Found {
        index: usize,
        path: PathBuf,
    },
    Incomplete(String),
}

/// Search `root` and the real folders below it on its own device for any `wanted`
/// `(device, inode)`, reading at most `bounds.folders` folders within `bounds.time`.
/// Links are never followed, folders on another device are not entered, and a
/// folder that cannot be read leaves the search incomplete rather than skipped.
#[cfg(unix)]
pub fn search_folders(root: &Path, wanted: &[(u64, u64)], bounds: SearchBounds) -> FolderSearch {
    let deadline = std::time::Instant::now() + bounds.time;
    let too_slow = || {
        (std::time::Instant::now() >= deadline).then(|| {
            FolderSearch::Incomplete(format!(
                "it took longer than {} s to search, and the search can be retried",
                bounds.time.as_secs()
            ))
        })
    };
    let unreadable = |folder: &Path, error: &dyn std::fmt::Display| {
        FolderSearch::Incomplete(format!("{} cannot be read ({error})", folder.display()))
    };
    let metadata = match real_directory(root) {
        Ok(metadata) => metadata,
        Err(error) => return unreadable(root, &error),
    };
    let device = device_of(&metadata);
    if let Some(index) = wanted.iter().position(|folder| *folder == stamp_of(&metadata)) {
        return FolderSearch::Found { index, path: root.to_path_buf() };
    }
    let mut pending = vec![root.to_path_buf()];
    let mut read = 0_usize;
    while let Some(folder) = pending.pop() {
        read += 1;
        if read > bounds.folders {
            return FolderSearch::Incomplete(format!(
                "it holds more than {} folders",
                bounds.folders
            ));
        }
        if let Some(incomplete) = too_slow() {
            return incomplete;
        }
        let entries = match std::fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(error) => return unreadable(&folder, &error),
        };
        for entry in entries {
            if let Some(incomplete) = too_slow() {
                return incomplete;
            }
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => return unreadable(&folder, &error),
            };
            // The entry's own type: a link to a folder is a link, never followed.
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => {}
                Ok(_) => continue,
                Err(error) => return unreadable(&entry.path(), &error),
            }
            let path = entry.path();
            let metadata = match lstat(&path) {
                Ok(metadata) => metadata,
                Err(error) => return unreadable(&path, &error),
            };
            if fs_pathsafe::is_link_or_junction_metadata(&metadata) || !metadata.is_dir() {
                continue;
            }
            if let Some(index) = wanted.iter().position(|folder| *folder == stamp_of(&metadata)) {
                return FolderSearch::Found { index, path };
            }
            if device_of(&metadata) == device {
                pending.push(path);
            }
        }
    }
    FolderSearch::Absent
}

// Only reached through a recorded folder identity, which this host never carries.
#[cfg(not(unix))]
pub fn search_folders(_root: &Path, _wanted: &[(u64, u64)], _bounds: SearchBounds) -> FolderSearch {
    FolderSearch::Incomplete("this host has no folder identity".into())
}

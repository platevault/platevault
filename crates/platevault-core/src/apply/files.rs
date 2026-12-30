// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Apply's file work (spec 069 PREP-FR-03/04/09/15/18, 071 STO-FR-10; D19,
//! D-W81, D-W98, D-W100, D-W110, D-W122): blocking, no catalog access.
//!
//! Every entry is made from an original whose bytes were just snapshotted,
//! never from an entry of the current or previous View: a symlink to the
//! original, or a clone or verified copy of it. A copy of a frame with a
//! recorded correction is an isolated patched copy, in a Copies or a
//! Symlinks View (PREP-FR-04): it takes the header change planned from its
//! original, and its entry records the digest it was proven to hold.
//! Nothing is ever hard-linked, so each Copies entry is its own file (D-W81,
//! 063 FR-005). Nothing here replaces an existing entry or follows a link.
//! Old entries leave `View (previous)/` only once proven: a link that is
//! still the one `PlateVault` placed and points at its original, a copy
//! that still holds the bytes `PlateVault` placed while its original still
//! holds them too. Everything else stays, named, for the user's review, and
//! what the user kept moves on to `View (kept)/` at the next Apply.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use uuid::Uuid;

mod folders;
pub use folders::*;

use super::plan::PlanEntry;
use super::ApplyControl;
use crate::custody::{
    link_reads, observe_entry, observe_source, observe_source_in, open_source, same_identity,
    transfer, verify_source,
};
use crate::layout::{self, VIEW_FOLDER, VIEW_KEPT_FOLDER, VIEW_PREVIOUS_FOLDER};
use crate::patched_copy::{self, HeaderPatch, PatchTarget};
use crate::{
    EntryEvidence, EntryKind, EntryPlacement, FileIdentity, ForeignItem, ForeignItemFailure,
    ForeignItemState, ItemReason, ManifestEntry, NativePath, ObservationFingerprint, PreviousItem,
    PreviousItemReason, PreviousItemReview, ReasonCode, SymlinkCapability, TransferDestination,
};

fn reason(code: ReasonCode, detail: impl Into<String>) -> ItemReason {
    ItemReason::new(code, detail)
}

fn failed(path: &Path, error: &io::Error) -> ItemReason {
    if error.kind() == io::ErrorKind::AlreadyExists {
        reason(
            ReasonCode::DestinationOccupied,
            format!("{} already holds an entry; nothing is replaced", path.display()),
        )
    } else {
        tracing::warn!(path = %path.display(), %error, "an entry couldn't be written");
        reason(ReasonCode::WriteFailed, format!("{} couldn't be written", path.display()))
    }
}

/// `reason` as an Apply response carries it (CT3): its code with a fixed
/// diagnostic. What its producer wrote, which may hold an OS error's text
/// or a path the response doesn't name, goes to the log only, as a
/// `LibraryError`'s `Display` never crosses IPC either.
pub fn reported(path: &NativePath, reason: &ItemReason) -> ItemReason {
    tracing::warn!(
        path = %path.display(),
        code = ?reason.code,
        detail = %reason.detail,
        "Apply couldn't place an input"
    );
    ItemReason::new(reason.code, diagnostic(reason.code))
}

/// The English diagnostic Apply reports for `code`.
const fn diagnostic(code: ReasonCode) -> &'static str {
    match code {
        ReasonCode::TrashUnsupported => "the volume has no Trash",
        ReasonCode::TrashFailed => "the Trash refused it",
        ReasonCode::SourceDrift => "it changed since it was chosen",
        ReasonCode::SourceUnavailable => "it is missing or can't be read",
        ReasonCode::KeptCopyUnproven => "it no longer holds the bytes that were kept",
        ReasonCode::DestinationOccupied => "its place already holds an entry; nothing is replaced",
        ReasonCode::DestinationMismatch => "the entry written differs from its original",
        ReasonCode::DestinationChanged => "the entry changed while it was written",
        ReasonCode::WriteFailed => "its entry couldn't be written",
        ReasonCode::Interrupted => "an interruption left a state the record can't prove",
        ReasonCode::Protected => "it is protected",
        ReasonCode::PinnedByCalibration => "a session's calibration pins it",
        ReasonCode::InProjectView => "an open Project's View holds it",
        ReasonCode::PutBackFailed => "another entry took its path and couldn't be put back",
        ReasonCode::Stopped => "an earlier item stopped the operation",
        ReasonCode::CameraMismatch => "its calibration set is held for another camera",
    }
}

// ── Symlink and clone capability ─────────────────────────────────────────────

/// Whether `folder` can hold a symlink (PREP-FR-15, PREP-FR-23 c): in a
/// temporary probe folder inside it, create a file and a symlink to it, read
/// the symlink back, then remove the probe folder with everything in it. No
/// other file of `folder` is touched.
///
/// # Errors
/// The OS error when `folder` can't hold even a plain file.
pub fn probe_symlinks(folder: &Path) -> io::Result<SymlinkCapability> {
    const CONTENT: &[u8] = b"platevault";
    let probe = tempfile::Builder::new().prefix(crate::LINK_PROBE_PREFIX).tempdir_in(folder)?;
    let target = probe.path().join("target");
    fs::write(&target, CONTENT)?;
    let link = probe.path().join("link");
    Ok(match fs_pathsafe::create_symlink(&target, &link) {
        Ok(()) if fs::read(&link).is_ok_and(|read| read == CONTENT) => SymlinkCapability::Available,
        Ok(()) => SymlinkCapability::Unsupported,
        Err(error) => {
            tracing::info!(folder = %folder.display(), %error, "symlinks can't be made here");
            link_refusal(&error, cfg!(windows))
        }
    })
}

/// What a refused symlink says about its folder: on Windows,
/// `ERROR_PRIVILEGE_NOT_HELD` is the unprivileged symlink right Developer
/// Mode grants (PREP-AC-08); any other refusal, on Windows or elsewhere, is
/// a filesystem that holds no links (PREP-AC-03).
fn link_refusal(error: &io::Error, windows: bool) -> SymlinkCapability {
    const ERROR_PRIVILEGE_NOT_HELD: i32 = 1314;
    if windows && error.raw_os_error() == Some(ERROR_PRIVILEGE_NOT_HELD) {
        SymlinkCapability::DeveloperModeOff
    } else {
        SymlinkCapability::Unsupported
    }
}

/// Whether a copy of `source` made in `folder` becomes a copy-on-write
/// clone (PREP-FR-04): the two are on one volume whose filesystem clones
/// (APFS, Btrfs, XFS). A clone of `source` is made in `folder` under a fresh
/// hidden name and removed; it shares the original's blocks, so nothing is
/// read or copied.
pub fn probe_clone(source: &Path, folder: &Path) -> bool {
    let Ok(original) = fs::File::open(source) else { return false };
    let probe = folder.join(format!(".platevault-clone-probe-{}", Uuid::new_v4().simple()));
    let cloned = transfer::clone_file(&original, &probe).is_ok();
    if cloned {
        let _ = fs::remove_file(&probe);
    }
    cloned
}

/// The volume `path` is on, where the platform can clone; `None` elsewhere.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub fn clone_volume(path: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    fs::symlink_metadata(path).ok().map(|metadata| metadata.dev())
}

/// The volume `path` is on, where the platform can clone; `None` elsewhere.
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub const fn clone_volume(_path: &Path) -> Option<u64> {
    None
}

// ── Sources ──────────────────────────────────────────────────────────────────

/// Same file, size and modification time as the recorded basis; the file ID
/// counts where the volume keeps it stable. The digest isn't read here.
pub fn same_file(observed: &ObservationFingerprint, recorded: &ObservationFingerprint) -> bool {
    same_identity(&observed.identity, &recorded.identity)
        && observed.size_bytes == recorded.size_bytes
        && observed.modified_ns == recorded.modified_ns
}

/// The original's snapshot (D19): its no-follow identity and SHA-256, which
/// must still be the file, size, time and digest its basis recorded. A
/// calibration `pin` with a recorded digest is held by its size and bytes
/// instead (LIB-AC-33), so recorded bytes that returned as a new file are the
/// pinned original; a light keeps the identity check. It is reached from its
/// location's `root` without following a link.
pub fn snapshot(
    root: &Path,
    path: &Path,
    basis: &ObservationFingerprint,
    sha256: Option<&str>,
    pin: bool,
    volumes: &dyn crate::inventory::VolumeProbe,
) -> Result<EntryEvidence, ItemReason> {
    let evidence = observe_source_in(root, path, volumes)
        .map_err(|error| reason(ReasonCode::SourceUnavailable, error.to_string()))?;
    if evidence.kind != EntryKind::File {
        return Err(reason(
            ReasonCode::SourceDrift,
            format!("{} is a link, not the original", path.display()),
        ));
    }
    let digest = sha256.or(basis.content_sha256.as_deref());
    let held = if pin {
        let recorded = crate::PinnedFile {
            asset_id: None,
            sha256: digest.unwrap_or_default().to_owned(),
            fingerprint: basis.clone(),
        };
        let live = ObservationFingerprint {
            content_sha256: evidence.sha256.clone(),
            ..evidence.fingerprint.clone()
        };
        crate::pin_matches(&recorded, &live, || None)
    } else {
        same_file(&evidence.fingerprint, basis)
            && digest.is_none_or(|digest| evidence.sha256.as_deref() == Some(digest))
    };
    if !held {
        return Err(reason(
            ReasonCode::SourceDrift,
            format!("{} changed since it was chosen", path.display()),
        ));
    }
    Ok(evidence)
}

// ── Patched copies ───────────────────────────────────────────────────────────

/// One isolated patched copy a build plans (PREP-FR-03): its snapshotted
/// original, that original's digest and the reviewed change.
#[derive(Clone, Debug)]
pub struct PlannedPatch {
    pub original: PathBuf,
    pub source_sha256: String,
    pub patch: HeaderPatch,
}

// ── Build ────────────────────────────────────────────────────────────────────

/// How one entry was written.
#[derive(Clone, Debug)]
pub struct Written {
    pub placement: EntryPlacement,
    pub identity: FileIdentity,
    /// The digest a patched copy was proven to hold.
    pub patched_sha256: Option<String>,
}

/// What placing one entry needs, owned so it runs off the async runtime.
pub struct Placing {
    pub entry: PlanEntry,
    pub snapshot: EntryEvidence,
    pub building: PathBuf,
    pub operation: Uuid,
}

/// Write one entry below `View (building)/` and prove it against the
/// snapshot: a symlink must point at the original, a clone or copy must hold
/// the snapshot's bytes.
pub fn place(placing: &Placing) -> Result<Written, ItemReason> {
    let entry = &placing.entry;
    let path = placing.building.join(&entry.path);
    let folder = entry.path.parent().unwrap_or_else(|| Path::new(""));
    transfer::ensure_folder(&placing.building, folder)?;
    let original = placing
        .snapshot
        .path
        .to_path_buf()
        .map_err(|error| reason(ReasonCode::SourceUnavailable, error.to_string()))?;
    match entry.placement {
        EntryPlacement::Symlink => {
            fs_pathsafe::create_symlink(&original, &path).map_err(|error| failed(&path, &error))?;
            let link = observe_entry(&path)
                .map_err(|error| reason(ReasonCode::DestinationChanged, error.to_string()))?;
            if !link_reads(&link, &original) {
                return Err(reason(
                    ReasonCode::DestinationChanged,
                    format!("{} does not point at {}", path.display(), original.display()),
                ));
            }
            Ok(Written {
                placement: EntryPlacement::Symlink,
                identity: link.fingerprint.identity,
                patched_sha256: None,
            })
        }
        EntryPlacement::Copy | EntryPlacement::Clone => copy(placing, &path),
    }
}

/// A copy of the original; for a frame with a recorded correction, the
/// isolated patched copy the patched-copy seam writes and proves
/// (PREP-FR-03, PREP-FR-09), which removes one that fails so Retry makes
/// it again.
fn copy(placing: &Placing, path: &Path) -> Result<Written, ItemReason> {
    let Some(header) = &placing.entry.patch else { return plain_copy(placing, path) };
    let patched = patched_copy::patch_copy(&PatchTarget {
        snapshot: &placing.snapshot,
        destination: destination(placing),
        operation: placing.operation,
        seq: placing.entry.seq,
        patch: header,
    })?;
    Ok(Written {
        placement: EntryPlacement::Copy,
        identity: patched.identity,
        patched_sha256: Some(patched.sha256),
    })
}

fn destination(placing: &Placing) -> TransferDestination {
    TransferDestination {
        root: NativePath::from_path(&placing.building),
        relative: NativePath::from_path(&placing.entry.path),
    }
}

/// A clone where the volume makes one, else a verified copy (PREP-FR-04).
/// Both read the original after its path is checked from its root, without
/// following a link, against the snapshot (astro-plan-nlewt): an original
/// that changed or was replaced since the snapshot refuses the entry before
/// any byte is cloned or copied.
fn plain_copy(placing: &Placing, path: &Path) -> Result<Written, ItemReason> {
    let snapshot = &placing.snapshot;
    let original = open_source(snapshot)?;
    if transfer::clone_file(&original, path).is_ok() {
        let clone = observe_entry(path)
            .map_err(|error| reason(ReasonCode::DestinationChanged, error.to_string()))?;
        if clone.sha256 == snapshot.sha256 && clone.kind == EntryKind::File {
            return Ok(Written {
                placement: EntryPlacement::Clone,
                identity: clone.fingerprint.identity,
                patched_sha256: None,
            });
        }
        transfer::discard(path, &clone.fingerprint.identity);
        return Err(reason(
            ReasonCode::DestinationMismatch,
            format!("the clone {} differs from its original", path.display()),
        ));
    }
    drop(original);
    let destination = destination(placing);
    let written = transfer::begin(placing.operation, placing.entry.seq, &destination)?;
    let installed = transfer::write(snapshot, &destination, &written)?;
    transfer::verify(snapshot, &destination, &installed)?;
    Ok(Written {
        placement: EntryPlacement::Copy,
        identity: installed.identity,
        patched_sha256: None,
    })
}

/// Immediately before the swap (PREP-FR-09): each original still holds its
/// snapshot, each link is still the one written, and each copy or clone is
/// still the file written, re-read to its snapshot's digest or, for a
/// patched copy, to the digest its reviewed patch was proven to give.
pub fn verify_built(
    building: &Path,
    entries: &[ManifestEntry],
    snapshots: &BTreeMap<Uuid, EntryEvidence>,
) -> Vec<(NativePath, ItemReason)> {
    let mut failures = Vec::new();
    for snapshot in snapshots.values() {
        if let Err(drift) = verify_source(snapshot) {
            failures.push((snapshot.path.clone(), drift));
        }
    }
    for entry in entries {
        let Ok(relative) = entry.path.relative_path() else { continue };
        let path = building.join(&relative);
        let failure = match entry.placement {
            EntryPlacement::Symlink => (!entry
                .written
                .as_ref()
                .is_some_and(|written| holds_link(&path, written)))
            .then(|| reason(ReasonCode::DestinationChanged, format!("{} changed", path.display()))),
            EntryPlacement::Copy | EntryPlacement::Clone => (!holds_placed_copy(&path, entry))
                .then(|| {
                    reason(
                        ReasonCode::DestinationMismatch,
                        format!("{} no longer holds the bytes written", path.display()),
                    )
                }),
        };
        if let Some(failure) = failure {
            failures.push((entry.path.clone(), failure));
        }
    }
    failures
}

/// Whether `path` is still the link written as `identity`, never following
/// it. A link's target can't change in place, so its identity proves it.
pub fn holds_link(path: &Path, identity: &FileIdentity) -> bool {
    observe_entry(path).is_ok_and(|link| {
        matches!(link.kind, EntryKind::Link { .. })
            && same_identity(&link.fingerprint.identity, identity)
    })
}

/// Whether `path` still holds the copy `entry` placed: the same file, by its
/// own identity, re-read to the digest it was proven to hold, its
/// original's or a patched copy's. Size and time prove nothing (VSEL-FR-14).
pub fn holds_placed_copy(path: &Path, entry: &ManifestEntry) -> bool {
    observe_entry(path).is_ok_and(|copy| {
        copy.kind == EntryKind::File
            && entry
                .written
                .as_ref()
                .is_some_and(|written| same_identity(&copy.fingerprint.identity, written))
            && copy.sha256.as_deref() == Some(entry.copy_sha256())
    })
}

/// What of a `View (building)/` is this Project's own: a copy holding the
/// bytes of an original just snapshotted, by its digest, or a patched copy
/// at the path the build plans one, holding its original's bytes with the
/// planned change.
pub struct Ours {
    pub digests: BTreeSet<String>,
    /// By path relative to `View (building)/`.
    pub patches: Arc<BTreeMap<PathBuf, PlannedPatch>>,
}

impl Ours {
    fn holds(&self, relative: &Path, file: &EntryEvidence) -> bool {
        file.sha256.as_ref().is_some_and(|sha| self.digests.contains(sha))
            || self.patches.get(relative).is_some_and(|planned| {
                patched_copy::is_planned_patch(
                    file,
                    &planned.original,
                    &planned.source_sha256,
                    &planned.patch,
                )
            })
    }
}

/// Empty the `View (building)/` an earlier Apply of this Project left, then
/// remove it: a symlink holds no data, a partial copy an interrupted write
/// left is this module's own by its name, and so is every file of `ours`.
/// So is an unfinished copy of a partial beside it: where the volume has no
/// no-replace rename (macOS exFAT) the partial is installed as a verified
/// copy under the entry's name, and an interruption leaves at most the
/// partial's first bytes there ([`transfer::remove_unfinished_copy`]). An
/// interruption after that copy is verified may leave the partial itself
/// moved aside under a hidden name; it goes, before anything else, once the
/// copy beside it is proven to hold its bytes and time
/// ([`transfer::remove_aside_of_copy`]). Anything else stays and is
/// returned; the folder then stays too.
pub fn clear_building(building: &Path, ours: &Ours) -> Vec<PathBuf> {
    let walked = walk(building);
    let mut kept: Vec<PathBuf> = walked.unreadable.into_iter().map(|(path, _)| path).collect();
    let is_partial = |path: &Path| {
        path.file_name().and_then(|name| name.to_str()).is_some_and(transfer::is_partial_name)
    };
    let (partials, others): (Vec<PathBuf>, Vec<PathBuf>) =
        walked.files.into_iter().partition(|path| is_partial(path));
    let (asides, mut others): (Vec<PathBuf>, Vec<PathBuf>) =
        others.into_iter().partition(|path| path.file_name().is_some_and(transfer::is_aside_name));
    let unproven: Vec<PathBuf> = asides
        .into_iter()
        .filter(|aside| {
            !others.iter().any(|copy| {
                copy.parent() == aside.parent() && transfer::remove_aside_of_copy(aside, copy)
            })
        })
        .collect();
    others.extend(unproven);
    for path in others {
        let removed = match fs::symlink_metadata(&path) {
            Ok(metadata) if fs_pathsafe::is_link_or_junction_metadata(&metadata) => {
                fs::remove_file(&path).is_ok()
            }
            Ok(metadata) if metadata.is_file() => {
                let relative = path.strip_prefix(building).unwrap_or(&path);
                if observe_entry(&path).is_ok_and(|file| ours.holds(relative, &file)) {
                    fs::remove_file(&path).is_ok()
                } else {
                    partials.iter().any(|partial| {
                        partial.parent() == path.parent()
                            && transfer::remove_unfinished_copy(&path, partial)
                    })
                }
            }
            _ => false,
        };
        if !removed {
            kept.push(path);
        }
    }
    for path in partials {
        let regular = fs::symlink_metadata(&path).is_ok_and(|metadata| {
            metadata.is_file() || fs_pathsafe::is_link_or_junction_metadata(&metadata)
        });
        if !(regular && fs::remove_file(&path).is_ok()) {
            kept.push(path);
        }
    }
    remove_empty_folders(building);
    kept
}

// ── The swap ─────────────────────────────────────────────────────────────────

/// A rename that never replaces; tests stand in a tool holding a file.
pub type Rename = fn(&Path, &Path) -> io::Result<()>;

/// Whether a rename failed only because a tool holds a file open in the
/// folder: on Windows a sharing, lock or access violation; elsewhere a busy
/// resource.
pub fn held_by_a_tool(error: &io::Error) -> bool {
    let windows = cfg!(windows) && matches!(error.raw_os_error(), Some(5 | 32 | 33));
    windows || error.kind() == io::ErrorKind::ResourceBusy
}

/// The application holding a file open in the folder `held` (PREP-FR-18,
/// provisional), as Windows Restart Manager names it: the first named
/// holder of a file below `held`. Restart Manager takes files only (a
/// directory fails `RmGetList` with error 5), so the files are asked about
/// in batches of [`HOLDER_BATCH`] until one names a holder. `None` when
/// none does, when asking fails, and on every other target.
#[cfg(windows)]
pub fn holder_of(held: &Path) -> Option<String> {
    let files = files_below_for_holders(held);
    files.chunks(HOLDER_BATCH).find_map(|batch| match fs_holders_windows::holders(batch) {
        Ok(holders) => holders.into_iter().map(|holder| holder.name).find(|name| !name.is_empty()),
        Err(error) => {
            tracing::debug!(held = %held.display(), %error, "Restart Manager named no holder");
            None
        }
    })
}

/// See the Windows [`holder_of`]: only Windows names a holder.
#[cfg(not(windows))]
pub fn holder_of(_held: &Path) -> Option<String> {
    None
}

/// How many files [`holder_of`] registers in one Restart Manager session.
#[cfg(windows)]
const HOLDER_BATCH: usize = 1024;

/// The files below `root`, not following links: no directories, which
/// Restart Manager refuses.
#[cfg(windows)]
fn files_below_for_holders(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let Ok(entries) = fs::read_dir(&folder) else { continue };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_dir() {
                folders.push(entry.path());
            } else if kind.is_file() {
                found.push(entry.path());
            }
        }
    }
    found
}

/// How moving the old View aside ended.
#[derive(Debug)]
pub enum Aside {
    Moved,
    /// Cancel while waiting: nothing moved.
    Canceled,
    /// The OS refused the move; the log has its error.
    Failed,
}

/// One attempt to move the old View aside.
#[derive(Debug)]
pub enum Attempt {
    Ended(Aside),
    /// A tool holds a file in it: [`wait_aside`] retries.
    Held,
}

/// Move `from` to `to` once.
pub async fn move_aside(rename: Rename, from: &Path, to: &Path) -> Attempt {
    let (source, target) = (from.to_path_buf(), to.to_path_buf());
    match tokio::task::spawn_blocking(move || rename(&source, &target)).await {
        Ok(Ok(())) => Attempt::Ended(Aside::Moved),
        Ok(Err(error)) if held_by_a_tool(&error) => Attempt::Held,
        Ok(Err(error)) => Attempt::Ended(aside_failed(from, &error)),
        Err(error) => Attempt::Ended(aside_failed(from, &error)),
    }
}

/// Retry moving `from` to `to` every `poll` while a tool holds a file in
/// `from` (PREP-FR-18): it continues by itself once the file is released,
/// and Cancel keeps the old View.
pub async fn wait_aside(
    rename: Rename,
    poll: Duration,
    from: &Path,
    to: &Path,
    control: &dyn ApplyControl,
) -> Aside {
    loop {
        if control.canceled() {
            return Aside::Canceled;
        }
        tokio::time::sleep(poll).await;
        if control.canceled() {
            return Aside::Canceled;
        }
        if let Attempt::Ended(aside) = move_aside(rename, from, to).await {
            return aside;
        }
    }
}

/// The OS refused to move the old View aside: its error goes to the log.
fn aside_failed(from: &Path, error: &dyn std::fmt::Display) -> Aside {
    tracing::warn!(from = %from.display(), %error, "the old View couldn't be moved aside");
    Aside::Failed
}

// ── Retiring the previous View ───────────────────────────────────────────────

/// What retiring `View (previous)/` left for review, and whether the folder
/// is gone.
#[derive(Clone, Debug, Default)]
pub struct Retired {
    pub leftovers: Vec<PreviousItem>,
    pub gone: bool,
}

/// Retire the replaced View in `<Project>/View (previous)/` (STO-FR-10):
/// delete each old copy outright once it still holds the bytes `PlateVault`
/// placed and its original, at `sources`, still holds them too; unlink each
/// old link that is still the recorded one pointing at its original. A copy
/// that changed, one whose original can't be verified, a link that fails
/// the check and every file `PlateVault` didn't place stay, named.
/// Emptied folders are removed, never anything recursively.
pub fn retire(
    project: &Path,
    entries: &[ManifestEntry],
    sources: &BTreeMap<Uuid, Original>,
) -> Retired {
    let previous = project.join(VIEW_PREVIOUS_FOLDER);
    let mut reasons: BTreeMap<PathBuf, PreviousItemReason> = BTreeMap::new();
    for entry in entries {
        let Ok(relative) = entry.path.relative_path() else { continue };
        let path = previous.join(&relative);
        if fs::symlink_metadata(&path).is_err() {
            continue;
        }
        let original = sources.get(&source_id(entry));
        let verdict = match entry.placement {
            EntryPlacement::Symlink => old_link(&path, entry, original),
            EntryPlacement::Copy | EntryPlacement::Clone => old_copy(&path, entry, original),
        };
        match verdict {
            Ok(()) => {
                if fs::remove_file(&path).is_err() {
                    reasons.insert(relative, unverified(entry));
                }
            }
            Err(why) => {
                reasons.insert(relative, why);
            }
        }
    }
    let mut leftovers = Vec::new();
    // An entry that can't be read stays, and so does the folder: the next
    // sheet names it as unreadable before any Apply.
    for path in walk(&previous).files {
        let Ok(relative) = path.strip_prefix(&previous).map(Path::to_path_buf) else { continue };
        let reason = reasons.remove(&relative).unwrap_or(PreviousItemReason::UntickedFile);
        let Ok(evidence) = observe_source(&previous, &path) else { continue };
        leftovers.push(PreviousItem {
            path: NativePath::from_path(&Path::new(VIEW_PREVIOUS_FOLDER).join(&relative)),
            reason,
            evidence,
            review: PreviousItemReview::Pending,
        });
    }
    remove_empty_folders(&previous);
    Retired { leftovers, gone: fs::symlink_metadata(&previous).is_err() }
}

/// Where a placed entry's original is now: its path below its location's
/// registered root, from which every check reaches it without following a
/// link (STO-FR-07).
#[derive(Clone, Debug)]
pub struct Original {
    pub root: NativePath,
    pub path: NativePath,
}

impl Original {
    /// Every original `inputs` names, by asset or master id.
    pub fn all(inputs: &persistence_library::ApplyInputs) -> BTreeMap<Uuid, Self> {
        inputs
            .sources
            .iter()
            .filter_map(|(id, source)| {
                let location = inputs.locations.get(&source.location_id)?;
                Some((*id, Self { root: location.path.clone(), path: source.path.clone() }))
            })
            .collect()
    }

    /// What this original must still be for a copy `entry` placed to go:
    /// the file, size, modification time and SHA-256 its snapshot recorded
    /// when the copy was written, at its current path below its root.
    pub fn as_placed_by(&self, entry: &ManifestEntry) -> EntryEvidence {
        EntryEvidence {
            path: self.path.clone(),
            root: Some(self.root.clone()),
            kind: EntryKind::File,
            fingerprint: ObservationFingerprint {
                content_sha256: None,
                ..entry.source_fingerprint.clone()
            },
            sha256: Some(entry.source_sha256.clone()),
        }
    }
}

/// The asset or master id an entry's original is recorded under.
pub const fn source_id(entry: &ManifestEntry) -> Uuid {
    match entry.source {
        crate::EntrySource::Light { asset_id, .. }
        | crate::EntrySource::CalibrationFrame { asset_id, .. } => asset_id,
        crate::EntrySource::Master { master_id, .. } => master_id,
    }
}

const fn unverified(entry: &ManifestEntry) -> PreviousItemReason {
    match entry.placement {
        EntryPlacement::Symlink => PreviousItemReason::UnverifiedLink,
        _ => PreviousItemReason::UnverifiedCopy,
    }
}

/// An old link goes once it is still the link `PlateVault` placed, by its
/// own identity, and points at its original's current path.
pub fn old_link(
    path: &Path,
    entry: &ManifestEntry,
    original: Option<&Original>,
) -> Result<(), PreviousItemReason> {
    let link = observe_entry(path).map_err(|_| PreviousItemReason::UnverifiedLink)?;
    let ours = entry
        .written
        .as_ref()
        .is_some_and(|written| same_identity(&link.fingerprint.identity, written));
    let points = original
        .and_then(|original| original.path.to_path_buf().ok())
        .is_some_and(|original| link_reads(&link, &original));
    if ours && points {
        Ok(())
    } else {
        Err(PreviousItemReason::UnverifiedLink)
    }
}

/// An old copy goes once it still holds the bytes `PlateVault` placed, its
/// original's or, for a patched copy, the digest it was proven to hold when
/// written, and its original, reached from its root without following a
/// link, is still the file its snapshot recorded with those bytes
/// (astro-plan-9w4qm): the copy is deleted outright, so its original must
/// be proven where the catalog keeps it.
fn old_copy(
    path: &Path,
    entry: &ManifestEntry,
    original: Option<&Original>,
) -> Result<(), PreviousItemReason> {
    if !holds_placed_copy(path, entry) {
        return Err(PreviousItemReason::ChangedCopy);
    }
    if original.is_some_and(|original| verify_source(&original.as_placed_by(entry)).is_ok()) {
        Ok(())
    } else {
        Err(PreviousItemReason::UnverifiedCopy)
    }
}

/// `path` relative to the Project folder's `View (previous)/`, refusing
/// anything else.
pub fn in_previous(path: &NativePath) -> Option<PathBuf> {
    in_folder(path, VIEW_PREVIOUS_FOLDER)
}

/// `path` relative to the Project folder's `folder`, refusing anything else.
fn in_folder(path: &NativePath, folder: &str) -> Option<PathBuf> {
    let relative = path.relative_path().ok()?;
    let mut parts = relative.components();
    match parts.next() {
        Some(Component::Normal(first)) if first == folder => {
            let rest: PathBuf = parts.collect();
            (!rest.as_os_str().is_empty()).then_some(rest)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests;

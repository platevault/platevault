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

use super::plan::PlanEntry;
use super::ApplyControl;
use crate::custody::rooted::{Folder, Unentered};
use crate::custody::{
    link_reads, observe_entry, observe_source, open_source, same_identity, transfer, verify_source,
};
use crate::layout::{
    self, VIEW_BUILDING_FOLDER, VIEW_FOLDER, VIEW_KEPT_FOLDER, VIEW_PREVIOUS_FOLDER,
};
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
pub fn reported(path: &Path, reason: &ItemReason) -> ItemReason {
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
        ReasonCode::CameraMismatch => "its calibration set is held for another camera",
    }
}

// ── Symlink and clone capability ─────────────────────────────────────────────

/// Whether `folder` can hold a symlink (PREP-FR-15): create a probe file and
/// a symlink to it under fresh hidden names, then remove exactly those.
///
/// # Errors
/// The OS error when `folder` can't hold even a plain file.
pub fn probe_symlinks(folder: &Path) -> io::Result<SymlinkCapability> {
    let name = format!(".platevault-symlink-probe-{}", Uuid::new_v4().simple());
    let target = folder.join(format!("{name}.file"));
    fs::OpenOptions::new().write(true).create_new(true).open(&target)?;
    let link = folder.join(format!("{name}.link"));
    let made = fs_pathsafe::create_symlink(&target, &link);
    if made.is_ok() {
        let _ = fs::remove_file(&link);
    }
    let _ = fs::remove_file(&target);
    Ok(match made {
        Ok(()) => SymlinkCapability::Available,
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
) -> Result<EntryEvidence, ItemReason> {
    let evidence = observe_source(root, path)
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
/// Both read the original through a handle reached from its root without
/// following a link (astro-plan-nlewt): a folder swapped for a link after
/// the snapshot refuses the entry before any byte is cloned or copied.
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
) -> Vec<(PathBuf, ItemReason)> {
    let mut failures = Vec::new();
    for snapshot in snapshots.values() {
        if let Err(drift) = verify_source(snapshot) {
            failures.push((PathBuf::from(snapshot.path.display()), drift));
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
            failures.push((relative, failure));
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
    /// Whether the file at `path` (`relative` below `View (building)/`),
    /// read with the SHA-256 `digest`, is this Project's own.
    fn holds_digest(&self, relative: &Path, path: &Path, digest: &str) -> bool {
        self.digests.contains(digest)
            || (self.patches.contains_key(relative)
                && observe_entry(path).is_ok_and(|mut file| {
                    file.sha256 = Some(digest.to_owned());
                    self.holds(relative, &file)
                }))
    }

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

/// What Apply records for a file a cleanup kept: it isn't one `PlateVault`
/// placed, or couldn't be proven one.
pub fn not_placed(path: PathBuf) -> (PathBuf, ItemReason) {
    let detail = format!("{} is not a file PlateVault placed", path.display());
    (path, reason(ReasonCode::DestinationOccupied, detail))
}

/// What clearing a leftover `View (building)/` left ([`clear_building`]).
#[derive(Debug, Default)]
#[must_use = "what a cleanup kept must be reported"]
pub struct ClearedBuilding {
    /// Entries that stay: not proven this Project's own, unreadable, or
    /// changed while they were removed; each through the pin.
    pub kept: Vec<PathBuf>,
    /// Entries found in place of ones removed that couldn't go back.
    pub obstructed: Vec<Obstruction>,
}

/// Empty the `View (building)/` an earlier Apply of this Project left, in
/// the pinned Project folder; the caller then removes its emptied folders.
/// A symlink holds no data, a partial copy an interrupted write left is
/// this module's own by its name, and so is every file of `ours`; each goes
/// only through the handle it was proven by ([`held::remove_entry`], review
/// r4 finding 1). So is an unfinished copy of a partial beside it: where the
/// volume has no no-replace rename (macOS exFAT) the partial is installed
/// as a verified copy under the entry's name, and an interruption leaves at
/// most the partial's first bytes there ([`transfer::remove_unfinished_copy`]).
/// An interruption after that copy is verified may leave the partial itself
/// moved aside under a hidden name; it goes, before anything else, once the
/// copy beside it is proven to hold its bytes and time
/// ([`transfer::remove_aside_of_copy`]). Anything else stays and is
/// returned; the folder then stays too.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn clear_building(
    pin: &Pin,
    ours: &Ours,
    mut hook: impl FnMut(Removal, &Path),
) -> ClearedBuilding {
    let building = pin.path().join(VIEW_BUILDING_FOLDER);
    let walked = walk(&building);
    let mut cleared = ClearedBuilding {
        kept: walked.unreadable.into_iter().map(|(path, _)| path).collect(),
        obstructed: Vec::new(),
    };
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
    let handle = pin.folder.handle();
    let below = |path: &Path| path.strip_prefix(&building).map(Path::to_path_buf);
    for path in others {
        let Ok(relative) = below(&path) else { continue };
        let at = Path::new(VIEW_BUILDING_FOLDER).join(&relative);
        let accept = |digest: Option<&str>| {
            digest.is_none_or(|digest| ours.holds_digest(&relative, &path, digest))
        };
        let removed = held::remove_entry(handle, &at, accept, &mut hook, &mut cleared.obstructed)
            || partials.iter().any(|partial| {
                partial.parent() == path.parent()
                    && transfer::remove_unfinished_copy(&path, partial)
            });
        if !removed {
            cleared.kept.push(path);
        }
    }
    for path in partials {
        let Ok(relative) = below(&path) else { continue };
        let at = Path::new(VIEW_BUILDING_FOLDER).join(relative);
        if !held::remove_entry(handle, &at, |_| true, &mut hook, &mut cleared.obstructed) {
            cleared.kept.push(path);
        }
    }
    cleared
}

/// [`clear_building`] where no handle binds a file's removal to the file
/// proven (review r4 finding 1): nothing is removed; every file stays and
/// is returned.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn clear_building(
    pin: &Pin,
    _ours: &Ours,
    _hook: impl FnMut(Removal, &Path),
) -> ClearedBuilding {
    let walked = walk(&pin.path().join(VIEW_BUILDING_FOLDER));
    let mut kept: Vec<PathBuf> = walked.unreadable.into_iter().map(|(path, _)| path).collect();
    kept.extend(walked.files);
    ClearedBuilding { kept, obstructed: Vec::new() }
}

/// Entries the walkers couldn't account for, each with why: the walk's
/// root itself when it is a link, a junction or no folder, and every
/// folder or entry below it that couldn't be read.
pub type Unreadable = Vec<(PathBuf, ItemReason)>;

/// What one no-follow walk below a root found.
#[derive(Default)]
struct Walked {
    /// Every file and link, sorted.
    files: Vec<PathBuf>,
    unreadable: Unreadable,
}

/// An entry a walk couldn't read. The OS error goes to the log only.
fn unreadable(path: &Path, error: &dyn std::fmt::Display) -> (PathBuf, ItemReason) {
    tracing::warn!(path = %path.display(), %error, "an entry can't be read; it is refused");
    (
        path.to_path_buf(),
        reason(ReasonCode::SourceUnavailable, format!("{} can't be read", path.display())),
    )
}

/// Every file and link below `root`, never following a link (STO-FR-04/05/16).
/// A root that is a link, a junction or no folder is refused and nothing
/// below it is read; an absent root holds nothing. Every folder or entry
/// that can't be read is named, never left out.
fn walk(root: &Path) -> Walked {
    walk_from(root, Path::new(""))
}

/// [`walk`] of `base/relative`, entering `base` and every folder of
/// `relative` as itself: a link anywhere from `base` down is refused, never
/// followed. Each folder is listed through its own handle and its
/// subfolders entered through it, so a folder swapped for a link while the
/// walk runs is never followed out of `base` (astro-plan-yb133).
fn walk_from(base: &Path, relative: &Path) -> Walked {
    let mut walked = Walked::default();
    match enter(base, relative) {
        Ok(Some(folder)) => walk_below(&folder, &mut walked),
        Ok(None) => {}
        Err(refusal) => walked.unreadable.push(refusal),
    }
    walked.files.sort();
    walked.unreadable.sort_by(|left, right| left.0.cmp(&right.0));
    walked.unreadable.dedup_by(|left, right| left.0 == right.0);
    walked
}

/// `base/relative` entered as itself from `base`; `None` when it is absent.
///
/// # Errors
/// The first folder on the way that is a link, a junction or no folder, or
/// can't be opened.
fn enter(base: &Path, relative: &Path) -> Result<Option<Folder>, (PathBuf, ItemReason)> {
    let opened = |result: Result<Folder, Unentered>, at: &Path| match result {
        Ok(folder) => Ok(Some(folder)),
        Err(Unentered::Io(error)) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(Unentered::Io(error)) => Err(unreadable(at, &error)),
        Err(Unentered::NotAFolder) => Err(not_a_folder(at)),
    };
    let Some(mut folder) = opened(Folder::open(base), base)? else { return Ok(None) };
    for part in relative.components() {
        let Component::Normal(name) = part else { return Err(not_a_folder(&base.join(relative))) };
        let at = folder.path().join(name);
        let Some(child) = opened(folder.child(name), &at)? else { return Ok(None) };
        folder = child;
    }
    Ok(Some(folder))
}

fn not_a_folder(path: &Path) -> (PathBuf, ItemReason) {
    (
        path.to_path_buf(),
        reason(
            ReasonCode::SourceUnavailable,
            format!("{} is a link or not a folder; nothing below it is read", path.display()),
        ),
    )
}

/// The `AppleDouble` header's magic number (RFC 1740), big-endian.
const APPLE_DOUBLE: [u8; 4] = [0x00, 0x05, 0x16, 0x07];

/// Every file and link below `folder`, through its handle. An `AppleDouble`
/// companion `._<name>` beside an entry `<name>` is part of that entry and
/// is left out (astro-plan-cyqdo): macOS keeps one beside each file it
/// writes on exFAT and other volumes without extended attributes, and
/// removes or renames it with its entry. `PlateVault` never unlinks one
/// itself; a `._` file with no entry beside it is listed like any file.
fn walk_below(folder: &Folder, walked: &mut Walked) {
    let listed = match folder.list() {
        Ok(listed) => listed,
        Err(error) => {
            walked.unreadable.push(unreadable(folder.path(), &error));
            return;
        }
    };
    let names: BTreeSet<&std::ffi::OsStr> =
        listed.iter().map(|entry| entry.name.as_os_str()).collect();
    for entry in &listed {
        let path = folder.path().join(&entry.name);
        if entry.folder {
            match folder.child(&entry.name) {
                Ok(child) => walk_below(&child, walked),
                // Gone since the folder was listed: nothing to account for.
                Err(Unentered::Io(error)) if error.kind() == io::ErrorKind::NotFound => {}
                // A link or a file now: an entry of its own, never followed.
                Err(Unentered::NotAFolder) => walked.files.push(path),
                Err(Unentered::Io(error)) => walked.unreadable.push(unreadable(&path, &error)),
            }
            continue;
        }
        let companion = entry
            .name
            .to_str()
            .and_then(|name| name.strip_prefix("._"))
            .is_some_and(|base| !base.is_empty() && names.contains(std::ffi::OsStr::new(base)))
            && folder.file_starts_with(&entry.name, &APPLE_DOUBLE);
        if !companion {
            walked.files.push(path);
        }
    }
}

/// Remove `root` and every folder below it that holds nothing, deepest
/// first. A folder that holds anything stays; nothing is removed
/// recursively, and a root that is a link or no folder is left alone.
pub fn remove_empty_folders(root: &Path) {
    let real_folder = fs::symlink_metadata(root).is_ok_and(|metadata| {
        metadata.is_dir() && !fs_pathsafe::is_link_or_junction_metadata(&metadata)
    });
    if !real_folder {
        return;
    }
    let mut folders = vec![root.to_path_buf()];
    let mut index = 0;
    while index < folders.len() {
        if let Ok(entries) = fs::read_dir(&folders[index]) {
            for entry in entries.flatten() {
                let path = entry.path();
                if fs::symlink_metadata(&path).is_ok_and(|metadata| {
                    metadata.is_dir() && !fs_pathsafe::is_link_or_junction_metadata(&metadata)
                }) {
                    folders.push(path);
                }
            }
        }
        index += 1;
    }
    // macOS removes a folder whose only entries are `._` AppleDouble files,
    // and those files with it; one with no entry beside it is the user's
    // (astro-plan-cyqdo), so a folder is removed only once it lists nothing.
    for folder in folders.iter().rev() {
        if fs::read_dir(folder).is_ok_and(|mut entries| entries.next().is_none()) {
            let _ = fs::remove_dir(folder);
        }
    }
}

// ── The pinned Project folder ────────────────────────────────────────────────

/// The Project folder an Apply proved, held open as itself until the Apply
/// returns (PREP-FR-06, PREP-AC-02; review r2, `3zacf-write-states.md`).
/// Every write and removal of the Apply resolves through [`Pin::path`],
/// never through the Project's path, so a folder put at that path after the
/// check is never written in:
///
/// - Linux: `/proc/self/fd/<handle>`; the kernel resolves each name below
///   it from the held folder, whatever the Project path names now.
/// - macOS: `/.vol/<device>/<inode>`, the folder resolved by its ID.
/// - Windows: the Project path, while the handle is held without
///   `FILE_SHARE_DELETE`, so the folder can't be renamed or replaced
///   ([`Folder`]).
///
/// On Linux and macOS the anchor is proven to resolve to the held folder
/// before a pin is given out; where it doesn't (no `/proc`, or a volume
/// without `/.vol` such as FAT or exFAT) there is no pin and Apply writes
/// nothing.
pub struct Pin {
    folder: Folder,
    anchor: PathBuf,
}

impl std::fmt::Debug for Pin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pin").field("anchor", &self.anchor).finish_non_exhaustive()
    }
}

impl Pin {
    /// Pin the folder at `root` once it is proven the folder `proven` names:
    /// opened as itself, its handle the folder of that ID, which `root`
    /// still names.
    #[must_use]
    pub fn prove(root: &Path, proven: &FileIdentity) -> Option<Self> {
        let folder = Folder::open(root).ok()?;
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            let held = rustix::fs::fstat(folder.handle()).ok()?;
            if !held::proves(root, &held, proven) {
                return None;
            }
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        if !crate::inventory::observe_folder_identity(root).is_ok_and(|now| now.is_recorded(proven))
        {
            return None;
        }
        Self::anchored(folder, root)
    }

    /// Pin the folder this Apply just made at `root`: only while `root`
    /// names the folder opened and it holds nothing, so a folder put there
    /// between the two is never taken for it unless it is empty too.
    #[must_use]
    pub fn made(root: &Path) -> Option<Self> {
        let folder = Folder::open(root).ok()?;
        if !folder.list().is_ok_and(|listed| listed.is_empty()) {
            return None;
        }
        let pin = Self::anchored(folder, root)?;
        pin.named(root).then_some(pin)
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn anchored(folder: Folder, _root: &Path) -> Option<Self> {
        let held = rustix::fs::fstat(folder.handle()).ok()?;
        #[cfg(target_os = "linux")]
        let anchor = {
            use std::os::fd::AsRawFd as _;
            PathBuf::from(format!("/proc/self/fd/{}", folder.handle().as_raw_fd()))
        };
        #[cfg(target_os = "macos")]
        let anchor = PathBuf::from(format!("/.vol/{}/{}", held.st_dev, held.st_ino));
        // The anchor is used only once it resolves to the held folder.
        let resolved = rustix::fs::stat(&anchor).ok()?;
        let same = held.st_dev == resolved.st_dev && held.st_ino == resolved.st_ino;
        same.then_some(Self { folder, anchor })
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    fn anchored(folder: Folder, root: &Path) -> Option<Self> {
        if cfg!(windows) {
            Some(Self { folder, anchor: root.to_path_buf() })
        } else {
            None
        }
    }

    /// Where every write of the Apply goes: the held folder.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.anchor
    }

    /// The identity of the held folder, read from its handle, never by a
    /// lookup of `named`, the path the Project's records name it by: so the
    /// identity a journal records is the folder pinned (review r3
    /// finding 1).
    ///
    /// # Errors
    /// As [`crate::inventory::observe_folder_identity`].
    pub fn identity(&self, named: &Path) -> Result<FileIdentity, crate::LibraryError> {
        #[cfg(unix)]
        {
            crate::inventory::observe_held_folder_identity(named, self.folder.handle())
        }
        #[cfg(not(unix))]
        {
            // Held without `FILE_SHARE_DELETE`: `named` can't be renamed or
            // replaced while the pin holds it.
            crate::inventory::observe_folder_identity(named)
        }
    }

    /// Whether the Project path `root` still names the held folder. Only
    /// tells Apply whether to go on; no write depends on it.
    #[must_use]
    pub fn named(&self, root: &Path) -> bool {
        #[cfg(unix)]
        {
            let (Ok(held), Ok(now)) =
                (rustix::fs::fstat(self.folder.handle()), rustix::fs::lstat(root))
            else {
                return false;
            };
            held.st_dev == now.st_dev && held.st_ino == now.st_ino
        }
        #[cfg(not(unix))]
        {
            // Held without `FILE_SHARE_DELETE`: the path can't be moved.
            let _ = root;
            true
        }
    }
}

/// What clearing an empty folder through the pin left.
#[derive(Debug, Default)]
#[must_use = "an entry kept under a hidden name must be reported"]
pub struct Cleared {
    /// The folder is gone from its name.
    pub gone: bool,
    /// Entries found in place of one emptied, which couldn't go back under
    /// their name; nothing of them was removed.
    pub obstructed: Vec<Obstruction>,
}

/// The hidden name a removal through the pin moves an entry to before it
/// removes it ([`held`]), followed by the process ID and a number.
pub const ASIDE_PREFIX: &str = ".pv-clearing-";

/// An entry found in place of one Apply was removing, kept: a folder found
/// holding something at its name, or a file or link that couldn't go back
/// under its name because another entry took it meanwhile, kept under a
/// hidden name beside it. Apply reports it and stops reusing the folder
/// (review r3 finding 4).
#[derive(Clone, Debug, PartialEq, Eq)]
#[must_use = "an entry kept must be reported"]
pub struct Obstruction {
    /// Where it was, relative to the Project folder.
    pub original: PathBuf,
    /// The hidden name it is kept under, relative to the Project folder,
    /// when it isn't at `original`.
    pub kept_as: Option<PathBuf>,
}

impl Obstruction {
    /// The failures Apply records for it, at its paths in `project`: the
    /// name, and the hidden name it is kept under when it isn't there. A
    /// report carries only each failure's code and path (CT3); the full
    /// account goes to the log ([`reported`]).
    pub fn failures(&self, project: &Path) -> Vec<(PathBuf, ItemReason)> {
        let Some(kept_as) = &self.kept_as else {
            let detail = format!(
                "{} holds something PlateVault didn't place; it is kept",
                self.original.display()
            );
            return vec![(
                project.join(&self.original),
                reason(ReasonCode::DestinationOccupied, detail),
            )];
        };
        let detail = format!(
            "{} was found in place of an entry PlateVault removed and couldn't go back under \
             its name, which another entry took; it is kept as {}",
            self.original.display(),
            kept_as.display()
        );
        vec![
            (project.join(&self.original), reason(ReasonCode::DestinationOccupied, &detail)),
            (project.join(kept_as), reason(ReasonCode::DestinationChanged, detail)),
        ]
    }

    /// Both names, below `project`, for a refusal.
    pub fn describe(&self, project: &Path) -> String {
        match &self.kept_as {
            None => {
                format!("{} is kept, holding something", project.join(&self.original).display())
            }
            Some(kept_as) => format!(
                "{} couldn't go back under its name and is kept as {}",
                project.join(&self.original).display(),
                project.join(kept_as).display()
            ),
        }
    }
}

/// Where [`remove_empty_folders_in_with`] calls its hook, so a test can
/// change the tree at each step of one removal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Removal {
    /// The name was checked to be the entry to remove.
    Checked,
    /// The entry at the name was moved to this cleanup's own name.
    Moved,
}

/// Remove the folder `name` in the pinned Project folder, and every folder
/// below it that holds nothing, deepest first (PREP-FR-06, PREP-AC-02).
/// Each removal goes through an open handle of its parent and removes only
/// a folder that handle listed empty, by `rmdir` of its name, which the
/// kernel refuses for a folder holding anything now ([`held`]): a folder put
/// in place of one, at any depth, keeps whatever it holds and is returned.
/// No folder is ever moved to a hidden name. `hook` is called at each step
/// of each removal with the entry's path relative to the Project folder,
/// where a test changes the tree. Where no handle binds the removals
/// (Windows, review r1 finding 3), nothing is removed: an empty folder left
/// in place is safe, and a swap that then finds `View (previous)/` there
/// stops with `ApplyStop::PreviousAppeared` rather than clear a folder it
/// can't tell apart.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn remove_empty_folders_in_with(
    pin: &Pin,
    name: &str,
    mut hook: impl FnMut(Removal, &Path),
) -> Cleared {
    let handle = pin.folder.handle();
    let Ok(held) = rustix::fs::fstat(handle) else { return Cleared::default() };
    let mut obstructed = Vec::new();
    let name = std::ffi::OsStr::new(name);
    held::clear(handle, &held, Path::new(""), name, &mut hook, &mut obstructed);
    let gone = rustix::fs::statat(handle, name, rustix::fs::AtFlags::SYMLINK_NOFOLLOW).is_err();
    Cleared { gone, obstructed }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn remove_empty_folders_in_with(
    pin: &Pin,
    name: &str,
    _hook: impl FnMut(Removal, &Path),
) -> Cleared {
    Cleared { gone: fs::symlink_metadata(pin.path().join(name)).is_err(), obstructed: Vec::new() }
}

/// Entries removed through open folder handles, each only while its name
/// still holds the entry that was checked.
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod held {
    use std::ffi::{OsStr, OsString};
    use std::io::Read as _;
    use std::os::unix::ffi::OsStrExt as _;
    use std::path::{Component, Path};

    use rustix::fd::{AsFd, OwnedFd};
    use rustix::fs::{
        fstat, lstat, readlinkat, renameat_with, statat, unlinkat, AtFlags, Dir, FileType, Mode,
        OFlags, RenameFlags, Stat,
    };
    use rustix::io::Errno;

    use super::{Obstruction, Removal, ASIDE_PREFIX};
    use crate::inventory::observe_folder_identity;
    use crate::{file_ids_match, FileIdentity, ManifestEntry};

    /// Open the folder `path` in `at`, never following a link.
    pub(super) fn open<Fd: AsFd, P: rustix::path::Arg>(
        at: Fd,
        path: P,
    ) -> rustix::io::Result<OwnedFd> {
        let flags = OFlags::RDONLY
            | OFlags::DIRECTORY
            | OFlags::NOFOLLOW
            | OFlags::NONBLOCK
            | OFlags::CLOEXEC;
        rustix::fs::openat(at, path, flags, Mode::empty())
    }

    fn same(left: &Stat, right: &Stat) -> bool {
        left.st_dev == right.st_dev && left.st_ino == right.st_ino
    }

    /// Whether the folder `held` describes, opened at `root`, is the folder
    /// `proven` names, and `root` still names it.
    pub(super) fn proves(root: &Path, held: &Stat, proven: &FileIdentity) -> bool {
        let inode = proven.file_id.as_deref().and_then(FileIdentity::unix_inode);
        proven.volume.file_ids_stable
            && inode == Some(held.st_ino)
            && observe_folder_identity(root).is_ok_and(|now| now.is_recorded(proven))
            && lstat(root).is_ok_and(|now| same(&now, held))
    }

    /// The entries of the folder `folder`; `None` when it can't be read.
    fn entries(folder: &OwnedFd) -> Option<Vec<OsString>> {
        let mut names = Vec::new();
        for entry in Dir::read_from(folder).ok()? {
            let name = entry.ok()?.file_name().to_bytes().to_vec();
            if name != b"." && name != b".." {
                names.push(OsStr::from_bytes(&name).to_owned());
            }
        }
        Some(names)
    }

    /// Remove `name` in the folder `parent` (described by `outer`, at
    /// `at` from the Project folder) once the folders below it that hold
    /// nothing are gone and it lists nothing: only a folder on `parent`'s
    /// drive. Whether it was removed.
    pub(super) fn clear<P: AsFd>(
        parent: P,
        outer: &Stat,
        at: &Path,
        name: &OsStr,
        hook: &mut impl FnMut(Removal, &Path),
        obstructed: &mut Vec<Obstruction>,
    ) -> bool {
        let Ok(folder) = open(&parent, name) else { return false };
        let Ok(held) = fstat(&folder) else { return false };
        if held.st_dev != outer.st_dev {
            return false;
        }
        let Some(names) = entries(&folder) else { return false };
        let below = at.join(name);
        let mut emptied = true;
        for inner in names {
            emptied &= clear(&folder, &held, &below, &inner, hook, obstructed);
        }
        drop(folder);
        if !emptied {
            return false;
        }
        // A folder is never moved aside (review r4 finding 5): an empty
        // folder holds no file, so `rmdir` of the name, which the kernel
        // refuses for a folder holding anything now, removes nothing of
        // anyone's. One found holding something is kept at its name and
        // returned.
        hook(Removal::Checked, &at.join(name));
        match unlinkat(&parent, name, AtFlags::REMOVEDIR) {
            Ok(()) => true,
            Err(error) if error == Errno::NOTEMPTY || error == Errno::EXIST => {
                obstructed.push(Obstruction { original: at.join(name), kept_as: None });
                false
            }
            Err(_) => false,
        }
    }

    /// This cleanup's own names, so no two removals share one.
    static ASIDE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    /// How [`dispose`] ended.
    #[must_use = "an entry kept under a hidden name must be reported"]
    pub(super) enum Outcome {
        /// The held entry is gone.
        Removed,
        /// Nothing was removed, and whatever is at the name is there still.
        Kept,
        /// An entry found in place of the held one couldn't go back under
        /// its name; it is kept under a hidden name beside it.
        Obstructed(Obstruction),
    }

    /// Remove the file or link `name` of `parent` (at `at` from the Project
    /// folder) only while it is the entry `held` describes, unchanged
    /// (STO-FR-10, review r3 and r4). POSIX has no removal on condition of
    /// an entry's identity, so:
    ///
    /// 1. the name must hold the held entry now (`statat`); else it is kept;
    /// 2. it is renamed, replacing nothing, to a hidden name only this
    ///    cleanup makes ([`ASIDE_PREFIX`]), beside it in the same folder;
    /// 3. the entry under that name must be the held one, and `unchanged`
    ///    must hold of it (a file's handle, still open: the same entry, with
    ///    the size and time it was read with); only then is it unlinked;
    /// 4. anything else goes back under `name`, replacing nothing; when
    ///    `name` was taken meanwhile it stays under the hidden name, in the
    ///    folder the listing reports, and is returned with both names.
    ///
    /// A volume with no no-replace rename (macOS exFAT) renames nothing, and
    /// the entry stays. Residual (`design-g881x-3zacf.md` Z2): a write
    /// through an open handle after 3's check, or a process renaming an
    /// entry onto this cleanup's own hidden name.
    pub(super) fn dispose<P: AsFd>(
        parent: P,
        at: &Path,
        name: &OsStr,
        held: &Stat,
        unchanged: impl FnOnce(&Stat) -> bool,
        hook: &mut impl FnMut(Removal, &Path),
    ) -> Outcome {
        if !statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW).is_ok_and(|now| same(&now, held)) {
            return Outcome::Kept;
        }
        hook(Removal::Checked, &at.join(name));
        let number = ASIDE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let aside = format!("{ASIDE_PREFIX}{}-{number}", std::process::id());
        if renameat_with(&parent, name, &parent, aside.as_str(), RenameFlags::NOREPLACE).is_err() {
            return Outcome::Kept;
        }
        hook(Removal::Moved, &at.join(name));
        let ours = statat(&parent, aside.as_str(), AtFlags::SYMLINK_NOFOLLOW)
            .is_ok_and(|now| same(&now, held) && unchanged(&now));
        if ours && unlinkat(&parent, aside.as_str(), AtFlags::empty()).is_ok() {
            return Outcome::Removed;
        }
        match renameat_with(&parent, aside.as_str(), &parent, name, RenameFlags::NOREPLACE) {
            Ok(()) => Outcome::Kept,
            Err(error) => {
                tracing::warn!(
                    name = %Path::new(name).display(),
                    kept_as = aside,
                    %error,
                    "an entry found in place of one removed couldn't go back under its name"
                );
                Outcome::Obstructed(Obstruction {
                    original: at.join(name),
                    kept_as: Some(at.join(aside)),
                })
            }
        }
    }

    /// The folder holding `relative` below the folder `root` holds open,
    /// each folder on the way entered as itself, never through a link; and
    /// the entry's name.
    pub(super) fn parent_of(root: impl AsFd, relative: &Path) -> Option<(OwnedFd, &OsStr)> {
        let name = relative.file_name()?;
        let mut folder = open(&root, ".").ok()?;
        for part in relative.parent()?.components() {
            let Component::Normal(part) = part else { return None };
            folder = open(&folder, part).ok()?;
        }
        Some((folder, name))
    }

    /// A regular file held open for its removal, read through that handle
    /// (review r4 finding 2): the handle stays open until the file is gone or
    /// kept, so its inode can't be freed and reused meanwhile.
    pub(super) struct HeldFile {
        file: std::fs::File,
        /// Its `fstat` when it was read, unchanged across the read.
        pub(super) read: Stat,
    }

    impl HeldFile {
        /// Open the regular file `name` in `parent` without following a link
        /// and hash it through that handle: the held file and its SHA-256,
        /// only when its size, modification and change times stayed the same
        /// across the read.
        pub(super) fn open(parent: &OwnedFd, name: &OsStr) -> Option<(Self, String)> {
            use sha2::{Digest as _, Sha256};
            let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
            let opened = rustix::fs::openat(parent, name, flags, Mode::empty()).ok()?;
            let before = fstat(&opened).ok()?;
            if FileType::from_raw_mode(before.st_mode) != FileType::RegularFile {
                return None;
            }
            let mut file = std::fs::File::from(opened);
            let mut hasher = Sha256::new();
            let mut buffer = vec![0_u8; 1 << 20];
            loop {
                let read = file.read(&mut buffer).ok()?;
                if read == 0 {
                    break;
                }
                hasher.update(&buffer[..read]);
            }
            let after = fstat(&file).ok()?;
            let stable = same_version(&before, &after)
                && before.st_ctime == after.st_ctime
                && before.st_ctime_nsec == after.st_ctime_nsec;
            stable.then(|| (Self { file, read: before }, hex::encode(hasher.finalize())))
        }

        /// Whether it is the file recorded as `written`, on the drive of
        /// `parent`: by its inode and, on Linux, the kernel file handle read
        /// through it, where the drive's IDs are stable.
        pub(super) fn is_written(&self, parent: &OwnedFd, written: &FileIdentity) -> bool {
            fstat(parent).is_ok_and(|outer| outer.st_dev == self.read.st_dev)
                && (!written.volume.file_ids_stable
                    || fs_file_handle_linux::of_file(&self.file).is_ok_and(|kernel| {
                        let opened =
                            FileIdentity::unix_file_id(self.read.st_ino, kernel.as_deref());
                        file_ids_match(written.file_id.as_deref(), Some(&opened))
                    }))
        }

        /// Whether the entry under the hidden name, `aside`, is still this
        /// file, with the size and modification time it was read with.
        pub(super) fn unchanged(&self, aside: &Stat) -> bool {
            fstat(&self.file).is_ok_and(|now| same(&now, aside) && same_version(&now, &self.read))
        }
    }

    fn same_version(left: &Stat, right: &Stat) -> bool {
        left.st_size == right.st_size
            && left.st_mtime == right.st_mtime
            && left.st_mtime_nsec == right.st_mtime_nsec
    }

    /// Remove the file or link at `at` below the folder `root` holds open,
    /// once `accept` takes it: a link with `None`, since it holds no data; a
    /// regular file with the SHA-256 read through its held handle. Through
    /// [`dispose`] (review r4 finding 1). Whether it is gone; what was found
    /// in its place that couldn't go back goes to `obstructed`.
    pub(super) fn remove_entry(
        root: impl AsFd,
        at: &Path,
        accept: impl FnOnce(Option<&str>) -> bool,
        hook: &mut impl FnMut(Removal, &Path),
        obstructed: &mut Vec<Obstruction>,
    ) -> bool {
        let Some((parent, name)) = parent_of(root, at) else { return false };
        let folder = at.parent().unwrap_or_else(|| Path::new(""));
        let Ok(found) = statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW) else { return false };
        let outcome = match FileType::from_raw_mode(found.st_mode) {
            FileType::Symlink => {
                if !accept(None) {
                    return false;
                }
                dispose(&parent, folder, name, &found, |_| true, hook)
            }
            FileType::RegularFile => {
                let Some((file, digest)) = HeldFile::open(&parent, name) else { return false };
                if !accept(Some(&digest)) {
                    return false;
                }
                dispose(&parent, folder, name, &file.read, |aside| file.unchanged(aside), hook)
            }
            _ => return false,
        };
        match outcome {
            Outcome::Removed => true,
            Outcome::Kept => false,
            Outcome::Obstructed(obstruction) => {
                obstructed.push(obstruction);
                false
            }
        }
    }

    /// The old link `name` in `parent`, once it is still the link `entry`
    /// placed, by its inode, and reads `original` (`readlinkat`): its
    /// `lstat`, what its removal holds it to. A link holds no data, so a
    /// link at that inode reading the same original is the same to remove.
    pub(super) fn placed_link(
        parent: &OwnedFd,
        name: &OsStr,
        entry: &ManifestEntry,
        original: &Path,
    ) -> Option<Stat> {
        let link = statat(parent, name, AtFlags::SYMLINK_NOFOLLOW).ok()?;
        if FileType::from_raw_mode(link.st_mode) != FileType::Symlink {
            return None;
        }
        let written = entry.written.as_ref()?;
        let inode = written.file_id.as_deref().and_then(FileIdentity::unix_inode);
        let ours = link.st_dev == fstat(parent).ok()?.st_dev
            && (!written.volume.file_ids_stable || inode == Some(link.st_ino));
        let target = readlinkat(parent, name, Vec::new()).ok()?;
        let target = Path::new(OsStr::from_bytes(target.as_bytes()));
        (ours && fs_pathsafe::link_reads(target, original)).then_some(link)
    }
}

/// Whether `folder` is absent or a real folder holding no file or link at
/// any depth, with nothing below it unreadable.
pub fn holds_nothing(folder: &Path) -> bool {
    let walked = walk(folder);
    walked.files.is_empty() && walked.unreadable.is_empty()
}

/// Every file `folder` holds, relative to it, never following a link; or,
/// when `folder` is a link or anything below it can't be read, what
/// couldn't be read, never a partial list.
///
/// # Errors
/// The entries that couldn't be read, each with why.
pub fn files_below(folder: &Path) -> Result<Vec<PathBuf>, Unreadable> {
    files_below_from(folder, Path::new(""))
}

/// [`files_below`] of `base/relative`, entering `base` and every folder of
/// `relative` as itself, so a link anywhere from `base` down refuses the
/// list rather than being followed.
///
/// # Errors
/// The entries that couldn't be read, each with why.
pub fn files_below_from(base: &Path, relative: &Path) -> Result<Vec<PathBuf>, Unreadable> {
    let walked = walk_from(base, relative);
    if !walked.unreadable.is_empty() {
        return Err(walked.unreadable);
    }
    let folder = base.join(relative);
    Ok(walked
        .files
        .into_iter()
        .filter_map(|path| path.strip_prefix(&folder).ok().map(Path::to_path_buf))
        .collect())
}

// ── Foreign files ────────────────────────────────────────────────────────────

/// The files in `view` that `PlateVault` didn't place (VSEL-FR-20): every
/// file or link not at a path of `placed`, with folders expanded to their
/// files, with its no-follow evidence.
///
/// # Errors
/// When `view` is a link or anything in it can't be read or observed, what
/// couldn't be, never a partial inventory.
pub fn foreign_files(
    view: &Path,
    placed: &BTreeSet<PathBuf>,
) -> Result<Vec<(PathBuf, EntryEvidence)>, Unreadable> {
    let walked = walk(view);
    let mut missed = walked.unreadable;
    let mut found = Vec::new();
    for path in walked.files {
        let Ok(relative) = path.strip_prefix(view).map(Path::to_path_buf) else { continue };
        if placed.contains(&relative) {
            continue;
        }
        match observe_source(view, &path) {
            Ok(evidence) => found.push((relative, evidence)),
            Err(error) => missed.push(unreadable(&path, &error)),
        }
    }
    if missed.is_empty() {
        Ok(found)
    } else {
        Err(missed)
    }
}

/// Move one ticked foreign file from `View (previous)/` into the new
/// `View/` at the same place, once it is still the reviewed entry; never
/// over an entry the new View placed (`placed`, relative to `View/`), nor
/// over anything else already there.
///
/// Where the volume has no no-replace rename (macOS exFAT) a file moves as a
/// verified copy, with an identity of its own, made under its destination
/// name. `journaled` says this Apply's journal claimed the destination
/// before an earlier attempt at this move, which an interruption ended
/// unrecorded (e6tgr). Only then is the source an interruption left moved
/// aside beside its old name looked for, once proven to be it: with the
/// reviewed kind and bytes at the destination it is removed when they are
/// all its own (vmv9s, [`transfer::remove_left_aside`]), and a move whose
/// source is gone accepts them. Otherwise the destination no longer holds
/// it: it goes back to its name and stays there, reported Stayed, or, that
/// name being taken, to a visible one beside it, reported Changed, never
/// hidden ([`transfer::restore_left_aside`]); either is then left for
/// review like any file of `View (previous)/`. Only then, too, is a
/// destination holding an unfinished copy of the source, which holds
/// nothing the source doesn't, removed before the move runs again.
/// Without the claim whatever is there stays, and the name is taken.
pub fn move_foreign(
    previous: &Path,
    view: &Path,
    placed: &BTreeSet<PathBuf>,
    item: &ForeignItem,
    journaled: bool,
) -> ForeignItem {
    let mut item = item.clone();
    if !item.ticked {
        item.state = ForeignItemState::Stayed;
        return item;
    }
    let outcome = (|| {
        let relative = item.path.relative_path().map_err(|error| {
            tracing::warn!(path = %item.path.display(), %error, "a foreign file's path is unusable");
            ForeignItemFailure::NotMoved
        })?;
        if placed.contains(&relative) {
            return Err(ForeignItemFailure::NameTaken);
        }
        let from = previous.join(&relative);
        let to = view.join(&relative);
        let gone =
            fs::symlink_metadata(&from).is_err_and(|error| error.kind() == io::ErrorKind::NotFound);
        if journaled && holds_reviewed_bytes(&to, &item.evidence) {
            let removed = transfer::remove_left_aside(previous, &from, &item.evidence, &to);
            if removed || gone {
                return Ok(ForeignItemState::Moved);
            }
        }
        if journaled && !is_reviewed(&from, &item.evidence) {
            match transfer::restore_left_aside(previous, &from, &item.evidence) {
                Ok(Some(at)) if at == from => return Ok(ForeignItemState::Stayed),
                Ok(Some(at)) => {
                    tracing::warn!(path = %from.display(), kept = %at.display(), "a foreign file moved aside went back under another name");
                    return Err(ForeignItemFailure::Changed);
                }
                Ok(None) => {}
                Err(error) => {
                    tracing::warn!(path = %from.display(), %error, "a foreign file moved aside couldn't be put back");
                    return Err(ForeignItemFailure::NotMoved);
                }
            }
        }
        if !is_reviewed(&from, &item.evidence) {
            return Err(ForeignItemFailure::Changed);
        }
        let folder = relative.parent().unwrap_or_else(|| Path::new(""));
        transfer::ensure_folder(view, folder).map_err(|failure| {
            tracing::warn!(path = %to.display(), detail = %failure.detail, "a foreign file's folder couldn't be made");
            ForeignItemFailure::FolderNotMade
        })?;
        let mut moved = transfer::rename_noreplace(&from, &to);
        if moved.as_ref().is_err_and(|error| error.kind() == io::ErrorKind::AlreadyExists)
            && journaled
            && transfer::remove_unfinished_copy(&to, &from)
        {
            moved = transfer::rename_noreplace(&from, &to);
        }
        moved.map(|()| ForeignItemState::Moved).map_err(|error| {
            if error.kind() == io::ErrorKind::AlreadyExists {
                ForeignItemFailure::NameTaken
            } else {
                tracing::warn!(path = %from.display(), %error, "a foreign file couldn't be moved");
                ForeignItemFailure::NotMoved
            }
        })
    })();
    match outcome {
        Ok(state) => item.state = state,
        Err(failure) => {
            item.state = ForeignItemState::Failed;
            item.reason = Some(failure);
        }
    }
    item
}

/// Whether the new `View/` already holds an entry at the ticked foreign
/// file `item`'s path, before its move is claimed; a path that isn't a
/// plain relative one is left to [`move_foreign`] to refuse.
pub fn foreign_destination_taken(view: &Path, item: &ForeignItem) -> bool {
    item.path
        .relative_path()
        .is_ok_and(|relative| fs::symlink_metadata(view.join(relative)).is_ok())
}

/// Whether `path` holds the reviewed entry: the same file and bytes, or the
/// same link with the same target, by identity rather than by name.
fn is_reviewed(path: &Path, reviewed: &EntryEvidence) -> bool {
    observe_entry(path).is_ok_and(|now| {
        same_identity(&now.fingerprint.identity, &reviewed.fingerprint.identity)
            && now.kind == reviewed.kind
            && now.sha256 == reviewed.sha256
    })
}

/// Whether `path` holds the reviewed kind and bytes, whatever its identity:
/// the verified copy a move made where the volume has no no-replace rename.
fn holds_reviewed_bytes(path: &Path, reviewed: &EntryEvidence) -> bool {
    observe_entry(path).is_ok_and(|now| now.kind == reviewed.kind && now.sha256 == reviewed.sha256)
}

// ── Kept files ───────────────────────────────────────────────────────────────

/// The files `<project>/View (previous)/` holds, which by now the user has
/// kept, relative to it: none when it is absent or holds nothing. Each then
/// moves to `<project>/View (kept)/` at the same path from inside the View
/// (D-W110), one at a time: [`prepare_kept`], the journal's claim, then
/// [`move_one_kept`].
///
/// # Errors
/// When `View (previous)/` is a link or anything in it can't be read, what
/// couldn't be, and nothing moves.
pub fn kept_files(project: &Path) -> Result<Vec<PathBuf>, Unreadable> {
    let previous = project.join(VIEW_PREVIOUS_FOLDER);
    if holds_nothing(&previous) {
        return Ok(Vec::new());
    }
    files_below(&previous)
}

/// Remove an emptied `<project>/View (previous)/` through the pinned
/// Project folder ([`remove_empty_folders_in`]), never by its path (review
/// r1 finding 1); what that left. `hook` is [`remove_empty_folders_in_with`]'s.
pub fn clear_previous(pin: &Pin, hook: impl FnMut(Removal, &Path)) -> Cleared {
    let previous = pin.path().join(VIEW_PREVIOUS_FOLDER);
    if holds_nothing(&previous) {
        return remove_empty_folders_in_with(pin, VIEW_PREVIOUS_FOLDER, hook);
    }
    Cleared { gone: fs::symlink_metadata(&previous).is_err(), obstructed: Vec::new() }
}

/// One kept file ready to move, which the journal claims first.
#[derive(Clone, Debug)]
pub struct KeptFile {
    /// Where it is, relative to `View (previous)/`.
    pub relative: PathBuf,
    /// What leaves: its no-follow evidence, read below `View (previous)/`.
    pub evidence: EntryEvidence,
    /// The free name it takes, relative to `View (kept)/`.
    pub kept: PathBuf,
    /// That name's number ([`layout::kept_name`]).
    pub number: u32,
}

/// How one kept file's move ended.
#[derive(Debug)]
pub enum Kept {
    /// It is at its kept name, proven to be what left.
    Moved,
    /// It left for its kept name, at this path, which doesn't hold it.
    Unproven(PathBuf, ItemReason),
    /// Gone from `View (previous)/` before it could move (D-W137).
    Missing,
    /// Still in `View (previous)/`.
    Failed(ItemReason),
}

/// A kept name taken after [`prepare_kept`] found it free; nothing moved.
#[derive(Debug)]
pub struct KeptNameTaken;

fn gone(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
}

/// Ready the kept file at `relative` in `View (previous)/` to move: read
/// what leaves below `View (previous)/`, never following a link, and find
/// the first name numbered `number` or later that `View (kept)/` doesn't
/// hold, making its folders (D-W110).
///
/// # Errors
/// [`Kept::Missing`] for a file gone from disk; [`Kept::Failed`] for one
/// that can't be read or a kept name that can't be made.
pub fn prepare_kept(project: &Path, relative: &Path, number: u32) -> Result<KeptFile, Kept> {
    let previous = project.join(VIEW_PREVIOUS_FOLDER);
    let from = previous.join(relative);
    let evidence = match observe_source(&previous, &from) {
        Ok(evidence) => evidence,
        Err(_) if gone(&from) => return Err(Kept::Missing),
        Err(error) => {
            tracing::warn!(path = %from.display(), %error, "a kept file couldn't be read");
            return Err(Kept::Failed(reason(
                ReasonCode::SourceUnavailable,
                format!("{} couldn't be read below View (previous)/", from.display()),
            )));
        }
    };
    let Some(name) = relative.file_name() else {
        return Err(Kept::Failed(reason(
            ReasonCode::SourceUnavailable,
            "a kept entry has no name",
        )));
    };
    let kept = project.join(VIEW_KEPT_FOLDER);
    match fs::create_dir(&kept) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(Kept::Failed(failed(&kept, &error))),
    }
    let folder = relative.parent().unwrap_or_else(|| Path::new(""));
    let into = transfer::ensure_folder(&kept, folder).map_err(Kept::Failed)?;
    // An earlier kept file, or anything else there, keeps its name.
    let mut number = number;
    loop {
        let candidate = layout::kept_name(name, number);
        match fs::symlink_metadata(into.join(&candidate)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let kept = folder.join(candidate);
                return Ok(KeptFile { relative: relative.to_path_buf(), evidence, kept, number });
            }
            Err(error) => return Err(Kept::Failed(failed(&into.join(&candidate), &error))),
            Ok(_) => {}
        }
        number = number.checked_add(1).ok_or_else(|| {
            Kept::Failed(reason(ReasonCode::DestinationOccupied, "no free kept name is left"))
        })?;
    }
}

/// Every folder from `root` down to the one holding `relative`, each
/// entered through the one above it ([`Folder::child`]) and held, the
/// entry's own folder last.
fn enter_below(root: &Path, relative: &Path) -> Result<Vec<Folder>, Unentered> {
    let mut held = vec![Folder::open(root)?];
    for part in relative.parent().into_iter().flat_map(Path::components) {
        let Component::Normal(name) = part else { return Err(Unentered::NotAFolder) };
        let below = held.last().map(|folder| folder.child(name));
        held.push(below.unwrap_or(Err(Unentered::NotAFolder))?);
    }
    Ok(held)
}

/// Move the kept file `file` names to its kept name in `View (kept)/`,
/// never replacing anything there. The file is named through the folders
/// entered from `View (previous)/` ([`Folder::move_entry`]): one swapped
/// for a link since `file` was read is refused, and nothing outside the
/// Project moves. The move is proven: the entry at its new name is the one
/// that left, with its kind and bytes.
///
/// # Errors
/// [`KeptNameTaken`] when the kept name was taken meanwhile.
pub fn move_one_kept(project: &Path, file: &KeptFile) -> Result<Kept, KeptNameTaken> {
    let previous = project.join(VIEW_PREVIOUS_FOLDER);
    let from = previous.join(&file.relative);
    let to = project.join(VIEW_KEPT_FOLDER).join(&file.kept);
    let Some(name) = file.relative.file_name() else {
        return Ok(Kept::Failed(reason(ReasonCode::SourceUnavailable, "a kept entry has no name")));
    };
    let folders = match enter_below(&previous, &file.relative) {
        Ok(folders) => folders,
        Err(Unentered::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(Kept::Missing);
        }
        Err(Unentered::Io(error)) => return Ok(Kept::Failed(failed(&from, &error))),
        Err(Unentered::NotAFolder) => {
            let detail = format!(
                "a folder above {} is no longer a folder below View (previous)/; links are not \
                 followed",
                from.display()
            );
            return Ok(Kept::Failed(reason(ReasonCode::SourceDrift, detail)));
        }
    };
    let Some(folder) = folders.last() else {
        let detail = "View (previous)/ wasn't entered";
        return Ok(Kept::Failed(reason(ReasonCode::SourceUnavailable, detail)));
    };
    let moved = match folder.move_entry(name, &to) {
        Ok(moved) => moved,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return Err(KeptNameTaken),
        Err(_) if gone(&from) => return Ok(Kept::Missing),
        Err(error) => return Ok(Kept::Failed(failed(&to, &error))),
    };
    drop(folders);
    let identity = match &moved {
        transfer::Moved::Renamed => &file.evidence.fingerprint.identity,
        #[cfg(unix)]
        transfer::Moved::Copied(identity) => identity,
    };
    let proven = observe_entry(&to).is_ok_and(|now| {
        same_identity(&now.fingerprint.identity, identity)
            && now.kind == file.evidence.kind
            && now.sha256 == file.evidence.sha256
    });
    if proven {
        return Ok(Kept::Moved);
    }
    let detail = format!("{} isn't the kept file that moved there", to.display());
    Ok(Kept::Unproven(to, reason(ReasonCode::DestinationMismatch, detail)))
}

/// What an interruption left of one kept move its Apply claimed and never
/// recorded.
#[derive(Debug, Eq, PartialEq)]
pub enum ClaimedKept {
    /// The file left `View (previous)/` and its kept name holds what left.
    Moved,
    /// The file left `View (previous)/`, and its kept name doesn't hold it:
    /// it is gone from disk (D-W137).
    Gone,
    /// The file is still in `View (previous)/`, and its kept name holds no
    /// unfinished copy of it any more.
    Stayed,
    /// The file is still in `View (previous)/`, under this visible name
    /// beside its own, which another entry took while it was moved aside.
    Renamed(PathBuf),
}

/// Settle a kept move `claim` names that an interruption left unrecorded.
/// A file still in `View (previous)/`, read below it without following a
/// link, stays there for the next Apply; a copy a volume without a
/// no-replace rename was making under the claimed kept name, which holds
/// nothing the file doesn't, is removed (e6tgr), and anything else there
/// stays. On such a volume a file that left may still be beside its old
/// name, moved aside and never unlinked: once proven to be the file it is
/// removed when its bytes are all under the kept name (vmv9s,
/// [`transfer::remove_left_aside`]), and otherwise put back, under its own
/// name or, that being taken, a visible one beside it
/// ([`transfer::restore_left_aside`]), so no later Apply keeps it hidden.
/// Nothing else is ever touched.
///
/// # Errors
/// The diagnostic when the claim names no file of `View (previous)/` or no
/// kept name, the file is no longer read below `View (previous)/`, or a
/// file moved aside couldn't be put back.
pub fn settle_kept_claim(
    project: &Path,
    claim: &persistence_library::KeptMove,
) -> Result<ClaimedKept, String> {
    let (Some(relative), Some(kept)) =
        (in_previous(&claim.path), in_folder(&claim.kept, VIEW_KEPT_FOLDER))
    else {
        return Err(format!(
            "a kept move claims {} as {}",
            claim.path.display(),
            claim.kept.display()
        ));
    };
    let previous = project.join(VIEW_PREVIOUS_FOLDER);
    let (from, to) = (previous.join(relative), project.join(VIEW_KEPT_FOLDER).join(kept));
    let holds = observe_entry(&to)
        .is_ok_and(|now| now.kind == claim.evidence.kind && now.sha256 == claim.evidence.sha256);
    if holds {
        let removed = transfer::remove_left_aside(&previous, &from, &claim.evidence, &to);
        if removed || gone(&from) {
            return Ok(ClaimedKept::Moved);
        }
    }
    match transfer::restore_left_aside(&previous, &from, &claim.evidence) {
        Ok(Some(at)) if at != from => return Ok(ClaimedKept::Renamed(at)),
        Ok(_) => {}
        Err(error) => return Err(format!("{} stays moved aside: {error}", from.display())),
    }
    if gone(&from) {
        return Ok(ClaimedKept::Gone);
    }
    if let Err(error) = observe_source(&previous, &from) {
        return Err(format!("{} isn't read below View (previous)/: {error}", from.display()));
    }
    if fs::symlink_metadata(&to).is_ok() {
        transfer::remove_unfinished_copy(&to, &from);
    }
    Ok(ClaimedKept::Stayed)
}

// ── Reviewed leftovers ───────────────────────────────────────────────────────

/// Whether a move of the leftover at `relative` in `View (previous)/`,
/// recorded as `evidence`, into `View/` at the same place already ended,
/// though an interruption kept its review from being recorded: `View/`
/// holds its reviewed kind and bytes there and nothing of it stays in
/// `View (previous)/`. Where the volume has no no-replace rename the move
/// is a verified copy, and an interruption may leave the file moved aside
/// beside its old name; it is removed once proven to be the file with its
/// bytes all in `View/` ([`transfer::remove_left_aside`]).
pub fn leftover_moved(project: &Path, relative: &Path, evidence: &EntryEvidence) -> bool {
    let previous = project.join(VIEW_PREVIOUS_FOLDER);
    let (from, to) = (previous.join(relative), project.join(VIEW_FOLDER).join(relative));
    if !holds_reviewed_bytes(&to, evidence) {
        return false;
    }
    let removed = transfer::remove_left_aside(&previous, &from, evidence, &to);
    removed || gone(&from)
}

/// What [`restore_leftover`] found of a leftover.
#[derive(Debug)]
pub enum Restored {
    /// Nothing of it was moved aside.
    Untouched,
    /// It is back at its name, read afresh below `View (previous)/` with
    /// its recorded kind and bytes: a volume without a no-replace rename
    /// puts it back as a copy with an identity of its own.
    Back(Box<EntryEvidence>),
    /// It is under this visible name beside its own, which another entry
    /// took meanwhile; relative to the Project folder.
    Renamed(PathBuf),
}

/// Put the leftover at `relative` in `View (previous)/`, recorded as
/// `evidence`, back at its name where an interrupted move into `View/`
/// left it moved aside beside it, or, that name being taken, under a
/// visible one beside it ([`transfer::restore_left_aside`]): a review or a
/// later Apply then finds it, never a file hidden from the user.
///
/// # Errors
/// The rename's error, the file still moved aside; the file put back no
/// longer read below `View (previous)/` with its recorded kind and bytes.
pub fn restore_leftover(
    project: &Path,
    relative: &Path,
    evidence: &EntryEvidence,
) -> io::Result<Restored> {
    let previous = project.join(VIEW_PREVIOUS_FOLDER);
    let from = previous.join(relative);
    let Some(at) = transfer::restore_left_aside(&previous, &from, evidence)? else {
        return Ok(Restored::Untouched);
    };
    if at != from {
        let relative = at.strip_prefix(project).map_or_else(|_| at.clone(), Path::to_path_buf);
        return Ok(Restored::Renamed(relative));
    }
    let back =
        observe_source(&previous, &from).map_err(|error| io::Error::other(error.to_string()))?;
    if back.kind != evidence.kind || back.sha256 != evidence.sha256 {
        return Err(io::Error::other(format!(
            "{} doesn't hold the leftover's bytes once put back",
            from.display()
        )));
    }
    Ok(Restored::Back(Box::new(back)))
}

// ── The swap ─────────────────────────────────────────────────────────────────

/// A rename that never replaces; tests stand in a tool holding a file.
pub type Rename = fn(&Path, &Path) -> io::Result<()>;

/// Whether `path` is, read now without following a link, the folder
/// `identity` recorded.
pub fn is_folder(path: &Path, identity: &FileIdentity) -> bool {
    crate::inventory::observe_folder_identity(path)
        .is_ok_and(|observed| same_identity(&observed, identity))
}

/// The identity of the folder at `path`, read from the handle that opened
/// it as itself (review r3 finding 1; [`Pin::identity`]).
///
/// # Errors
/// As [`crate::inventory::observe_folder_identity`].
pub fn opened_folder_identity(path: &Path) -> Result<FileIdentity, crate::LibraryError> {
    #[cfg(unix)]
    {
        let folder = Folder::open(path).map_err(|_| {
            crate::LibraryError::InvalidInput(format!("{} is not a folder", path.display()))
        })?;
        crate::inventory::observe_held_folder_identity(path, folder.handle())
    }
    #[cfg(not(unix))]
    {
        crate::inventory::observe_folder_identity(path)
    }
}

/// How a View folder rename bound to the identity of what it moves ended
/// ([`rename_held`]).
#[derive(Debug)]
#[must_use = "a rename that moved the wrong folder must stop Apply"]
pub enum HeldRename {
    /// The folder expected is at its new name.
    Renamed,
    /// `from` is not the folder expected: nothing was renamed.
    NotHeld,
    /// The OS refused the rename: nothing was renamed.
    Refused(io::Error),
    /// After the rename, `to` is not the folder expected. What is there may
    /// be another tool's, so nothing is renamed back (review r4 finding 3):
    /// the account names both folders and where the expected one is, if
    /// it is at either.
    Unproven(String),
}

/// Rename the folder `from` to `to`, replacing nothing, only while it is
/// the folder `expected` (PREP-FR-06, review r3 finding 2): it must be
/// before the rename, and the folder at `to` must be it after; else Apply
/// stops, its journal unresolved ([`confirm_held`]). Every path is below
/// the pin.
pub fn rename_held(rename: Rename, from: &Path, to: &Path, expected: &FileIdentity) -> HeldRename {
    if !is_folder(from, expected) {
        return HeldRename::NotHeld;
    }
    if let Err(error) = rename(from, to) {
        return HeldRename::Refused(error);
    }
    confirm_held(from, to, expected)
}

/// After `from` was renamed to `to`: [`rename_held`]'s check that the
/// folder at `to` is `expected`. When it isn't, nothing moves; the account
/// says where the expected folder is now.
pub fn confirm_held(from: &Path, to: &Path, expected: &FileIdentity) -> HeldRename {
    if is_folder(to, expected) {
        return HeldRename::Renamed;
    }
    let found = if is_folder(from, expected) {
        format!("the folder recorded is at {}", from.display())
    } else {
        format!("the folder recorded is at neither {} nor {}", from.display(), to.display())
    };
    HeldRename::Unproven(format!(
        "{} was renamed to {}, but {} is not the folder this Apply recorded; {found}, and \
         nothing is moved back",
        from.display(),
        to.display(),
        to.display()
    ))
}

/// Whether a rename failed only because a tool holds a file open in the
/// folder: on Windows a sharing, lock or access violation; elsewhere a busy
/// resource.
pub fn held_by_a_tool(error: &io::Error) -> bool {
    let windows = cfg!(windows) && matches!(error.raw_os_error(), Some(5 | 32 | 33));
    windows || error.kind() == io::ErrorKind::ResourceBusy
}

/// How moving the old View aside ended.
#[derive(Debug)]
pub enum Aside {
    Moved,
    /// Cancel while waiting: nothing moved.
    Canceled,
    /// The OS refused the move; the log has its error.
    Failed,
    /// `View/` was not the old View Apply recorded before an attempt:
    /// nothing moved.
    Replaced,
    /// After the move, `View (previous)/` is not the old View: nothing is
    /// moved back ([`HeldRename::Unproven`]), and Apply stops unresolved.
    Unproven(String),
}

/// One attempt to move the old View aside.
#[derive(Debug)]
pub enum Attempt {
    Ended(Aside),
    /// A tool holds a file in it: [`wait_aside`] retries.
    Held,
}

/// Move `from` to `to` once, only while `from` is the folder `expected`
/// (review r4 finding 3): checked before every attempt.
pub async fn move_aside(
    rename: Rename,
    from: &Path,
    to: &Path,
    expected: &FileIdentity,
) -> Attempt {
    let (source, target, held) = (from.to_path_buf(), to.to_path_buf(), expected.clone());
    let moved = tokio::task::spawn_blocking(move || {
        if !is_folder(&source, &held) {
            return Ok(false);
        }
        rename(&source, &target).map(|()| true)
    });
    match moved.await {
        Ok(Ok(true)) => Attempt::Ended(Aside::Moved),
        Ok(Ok(false)) => Attempt::Ended(Aside::Replaced),
        Ok(Err(error)) if held_by_a_tool(&error) => Attempt::Held,
        Ok(Err(error)) => Attempt::Ended(aside_failed(from, &error)),
        Err(error) => Attempt::Ended(aside_failed(from, &error)),
    }
}

/// Retry moving `from` to `to` every `poll` while a tool holds a file in
/// `from` (PREP-FR-18): it continues by itself once the file is released,
/// and Cancel keeps the old View. Each retry checks `from` again.
pub async fn wait_aside(
    rename: Rename,
    poll: Duration,
    from: &Path,
    to: &Path,
    expected: &FileIdentity,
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
        if let Attempt::Ended(aside) = move_aside(rename, from, to, expected).await {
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
    /// Entries found in place of removed ones that couldn't go back under
    /// their name, kept under a hidden name, for the report.
    pub obstructed: Vec<Obstruction>,
}

/// Retire the replaced View in `<Project>/View (previous)/` (STO-FR-10):
/// delete each old copy outright once it still holds the bytes `PlateVault`
/// placed and its original, at `sources`, still holds them too; unlink each
/// old link that is still the recorded one pointing at its original. A copy
/// that changed, one whose original can't be verified, a link that fails
/// the check and every file `PlateVault` didn't place stay, named.
/// Emptied folders are removed, never anything recursively. Every removal
/// goes through the pinned Project folder and removes only the entry that
/// was proven, by the identity of the handle it was proven through (review
/// r3 finding 3); one found in its place that can't go back under its name
/// is returned, for Apply to report.
pub fn retire(
    pin: &Pin,
    entries: &[ManifestEntry],
    sources: &BTreeMap<Uuid, Original>,
    mut hook: impl FnMut(Removal, &Path),
) -> Retired {
    let previous = pin.path().join(VIEW_PREVIOUS_FOLDER);
    let mut reasons: BTreeMap<PathBuf, PreviousItemReason> = BTreeMap::new();
    let mut obstructed = Vec::new();
    for entry in entries {
        let Ok(relative) = entry.path.relative_path() else { continue };
        if fs::symlink_metadata(previous.join(&relative)).is_err() {
            continue;
        }
        let original = sources.get(&source_id(entry));
        match retire_one(pin, &relative, entry, original, &mut hook) {
            Ok(None) => {}
            Ok(Some(obstruction)) => obstructed.push(obstruction),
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
    let cleared = clear_retired(pin, hook);
    obstructed.extend(cleared.obstructed);
    Retired { leftovers, gone: cleared.gone, obstructed }
}

/// Remove the old entry at `relative` in `View (previous)/` once it is
/// proven still the one `entry` placed, through the handle it is removed by
/// ([`held::HeldFile`], [`held::placed_link`], [`held::dispose`]): for a
/// copy, its original verified first, then the copy opened without
/// following a link, held open, re-read to its digest unchanged, and found
/// unchanged again after it is moved aside (review r4 finding 2); a link by
/// its inode and target. Why it stays when it does; what was found in its
/// place when that couldn't go back.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn retire_one(
    pin: &Pin,
    relative: &Path,
    entry: &ManifestEntry,
    original: Option<&Original>,
    hook: &mut impl FnMut(Removal, &Path),
) -> Result<Option<Obstruction>, PreviousItemReason> {
    let at = Path::new(VIEW_PREVIOUS_FOLDER).join(relative);
    let folder = at.parent().unwrap_or_else(|| Path::new(""));
    let (parent, name) =
        held::parent_of(pin.folder.handle(), &at).ok_or_else(|| unverified(entry))?;
    let outcome = match entry.placement {
        EntryPlacement::Symlink => {
            let link = original
                .and_then(|original| original.path.to_path_buf().ok())
                .and_then(|target| held::placed_link(&parent, name, entry, &target))
                .ok_or(PreviousItemReason::UnverifiedLink)?;
            held::dispose(&parent, folder, name, &link, |_| true, hook)
        }
        EntryPlacement::Copy | EntryPlacement::Clone => {
            if original.is_none_or(|original| verify_source(&original.as_placed_by(entry)).is_err())
            {
                return Err(PreviousItemReason::UnverifiedCopy);
            }
            let (copy, digest) =
                held::HeldFile::open(&parent, name).ok_or(PreviousItemReason::ChangedCopy)?;
            let written = entry.written.as_ref().ok_or(PreviousItemReason::ChangedCopy)?;
            if digest != entry.copy_sha256() || !copy.is_written(&parent, written) {
                return Err(PreviousItemReason::ChangedCopy);
            }
            held::dispose(&parent, folder, name, &copy.read, |aside| copy.unchanged(aside), hook)
        }
    };
    match outcome {
        held::Outcome::Removed => Ok(None),
        held::Outcome::Kept => Err(match entry.placement {
            EntryPlacement::Symlink => PreviousItemReason::UnverifiedLink,
            _ => PreviousItemReason::ChangedCopy,
        }),
        held::Outcome::Obstructed(obstruction) => Ok(Some(obstruction)),
    }
}

/// [`retire_one`] where no handle binds a file's removal to the file
/// proven (review r4 finding 1): nothing is removed; the old entry stays,
/// named as a leftover for the user's review.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn retire_one(
    _pin: &Pin,
    _relative: &Path,
    entry: &ManifestEntry,
    _original: Option<&Original>,
    _hook: &mut impl FnMut(Removal, &Path),
) -> Result<Option<Obstruction>, PreviousItemReason> {
    Err(unverified(entry))
}

/// Remove the emptied folders of `View (previous)/` through the pin
/// ([`remove_empty_folders_in_with`]).
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn clear_retired(pin: &Pin, hook: impl FnMut(Removal, &Path)) -> Cleared {
    remove_empty_folders_in_with(pin, VIEW_PREVIOUS_FOLDER, hook)
}

/// [`clear_retired`] where no folder handle binds a removal: by path, as
/// [`retire_one`] there.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn clear_retired(pin: &Pin, _hook: impl FnMut(Removal, &Path)) -> Cleared {
    let previous = pin.path().join(VIEW_PREVIOUS_FOLDER);
    remove_empty_folders(&previous);
    Cleared { gone: fs::symlink_metadata(&previous).is_err(), obstructed: Vec::new() }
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
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use super::*;

    static BUSY: AtomicUsize = AtomicUsize::new(0);

    /// A tool holds a file in the View for the first two attempts.
    fn busy_twice(from: &Path, to: &Path) -> io::Result<()> {
        if BUSY.fetch_add(1, Ordering::SeqCst) < 2 {
            return Err(io::ErrorKind::ResourceBusy.into());
        }
        transfer::rename_noreplace(from, to)
    }

    fn always_busy(_from: &Path, _to: &Path) -> io::Result<()> {
        Err(io::ErrorKind::ResourceBusy.into())
    }

    /// Cancel, as the user asks it.
    #[derive(Default)]
    struct Control {
        cancel: AtomicBool,
    }

    impl ApplyControl for Control {
        fn canceled(&self) -> bool {
            self.cancel.load(Ordering::SeqCst)
        }
    }

    fn view_in(temp: &tempfile::TempDir) -> (PathBuf, PathBuf) {
        let view = temp.path().join("View");
        fs::create_dir(&view).unwrap();
        fs::write(view.join("Light_001.fits"), b"held by a tool").unwrap();
        (view, temp.path().join(VIEW_PREVIOUS_FOLDER))
    }

    #[tokio::test]
    async fn apply_waits_for_a_tool_to_release_a_file_and_continues_by_itself() {
        let temp = tempfile::tempdir().unwrap();
        let (view, previous) = view_in(&temp);
        let old = crate::inventory::observe_folder_identity(&view).unwrap();
        let first = move_aside(busy_twice, &view, &previous, &old).await;
        assert!(matches!(first, Attempt::Held), "{first:?}");
        let control = Control::default();
        let moved =
            wait_aside(busy_twice, Duration::from_millis(1), &view, &previous, &old, &control)
                .await;
        assert!(matches!(moved, Aside::Moved), "{moved:?}");
        assert!(!view.exists());
        assert_eq!(fs::read(previous.join("Light_001.fits")).unwrap(), b"held by a tool");
    }

    #[tokio::test]
    async fn cancel_while_waiting_keeps_the_old_view() {
        let temp = tempfile::tempdir().unwrap();
        let (view, previous) = view_in(&temp);
        let control = Control::default();
        control.cancel.store(true, Ordering::SeqCst);
        let old = crate::inventory::observe_folder_identity(&view).unwrap();
        let moved =
            wait_aside(always_busy, Duration::from_millis(1), &view, &previous, &old, &control)
                .await;
        assert!(matches!(moved, Aside::Canceled), "{moved:?}");
        assert!(view.join("Light_001.fits").exists());
        assert!(!previous.exists());
    }

    #[test]
    fn only_a_held_file_waits() {
        assert!(held_by_a_tool(&io::ErrorKind::ResourceBusy.into()));
        assert!(!held_by_a_tool(&io::ErrorKind::NotFound.into()));
        assert_eq!(held_by_a_tool(&io::Error::from_raw_os_error(32)), cfg!(windows));
    }

    /// PREP-AC-08 against PREP-AC-03: only Windows' missing symlink right is
    /// Developer Mode; every other refusal is a filesystem without links.
    #[test]
    fn a_refused_symlink_names_its_real_cause() {
        let privilege = io::Error::from_raw_os_error(1314);
        assert_eq!(link_refusal(&privilege, true), SymlinkCapability::DeveloperModeOff);
        assert_eq!(link_refusal(&privilege, false), SymlinkCapability::Unsupported);
        let unsupported = io::Error::from_raw_os_error(50);
        assert_eq!(link_refusal(&unsupported, true), SymlinkCapability::Unsupported);
        let eperm = io::Error::from(io::ErrorKind::PermissionDenied);
        assert_eq!(link_refusal(&eperm, false), SymlinkCapability::Unsupported);
    }

    #[test]
    fn the_symlink_and_clone_probes_leave_nothing_behind() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("Processing");
        fs::create_dir(&folder).unwrap();
        assert_eq!(probe_symlinks(&folder).unwrap(), SymlinkCapability::Available);
        let original = temp.path().join("Light_001.fits");
        fs::write(&original, b"light").unwrap();
        let cloned = probe_clone(&original, &folder);
        assert!(cloned || !cfg!(target_os = "macos"), "a macOS temp folder is on APFS");
        assert!(fs::read_dir(&folder).unwrap().next().is_none());
        assert!(probe_symlinks(&folder.join("missing")).is_err());
        assert!(!probe_clone(&temp.path().join("missing"), &folder));
    }

    /// CT3: a reported reason keeps its code and drops its producer's text.
    #[test]
    fn a_reported_reason_carries_no_os_text() {
        let error = io::Error::from_raw_os_error(13);
        let produced = failed(Path::new("/SENTINEL/View (building)/Light_001.fits"), &error);
        assert!(!produced.detail.contains("os error"), "{produced:?}");
        let raw = reason(ReasonCode::SourceUnavailable, format!("/SENTINEL: {error}"));
        let reported = reported(Path::new("Light_001.fits"), &raw);
        assert_eq!(reported.code, ReasonCode::SourceUnavailable);
        assert!(!reported.detail.contains("SENTINEL") && !reported.detail.contains("os error"));
    }

    #[test]
    fn a_rename_never_replaces_what_is_there() {
        let temp = tempfile::tempdir().unwrap();
        let (from, to) = (temp.path().join("View (building)"), temp.path().join("View"));
        fs::create_dir(&from).unwrap();
        fs::create_dir(&to).unwrap();
        let error = transfer::rename_noreplace(&from, &to).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert!(from.exists() && to.exists());
    }

    /// C3: a root that is a link is refused unread; nothing below it is
    /// listed, cleared or removed.
    #[cfg(unix)]
    #[test]
    fn a_linked_root_is_refused_and_never_walked() {
        let temp = tempfile::tempdir().unwrap();
        let elsewhere = temp.path().join("elsewhere");
        fs::create_dir_all(elsewhere.join("empty")).unwrap();
        fs::write(elsewhere.join("notes.txt"), b"not ours").unwrap();
        let root = temp.path().join("View (previous)");
        std::os::unix::fs::symlink(&elsewhere, &root).unwrap();

        let refused = files_below(&root).unwrap_err();
        assert_eq!(refused.len(), 1, "{refused:?}");
        assert_eq!(refused[0].0, root);
        assert_eq!(refused[0].1.code, ReasonCode::SourceUnavailable);
        assert!(!holds_nothing(&root));
        assert!(foreign_files(&root, &BTreeSet::new()).is_err());
        let ours = Ours { digests: BTreeSet::new(), patches: Arc::default() };
        let project = temp.path().join("Project");
        fs::create_dir(&project).unwrap();
        let building = project.join(VIEW_BUILDING_FOLDER);
        std::os::unix::fs::symlink(&elsewhere, &building).unwrap();
        let proven = crate::inventory::observe_folder_identity(&project).unwrap();
        if let Some(pin) = Pin::prove(&project, &proven) {
            let cleared = clear_building(&pin, &ours, |_, _| {});
            assert_eq!(cleared.kept, [pin.path().join(VIEW_BUILDING_FOLDER)]);
            assert_eq!(cleared.obstructed, []);
        }
        remove_empty_folders(&root);
        assert!(elsewhere.join("empty").is_dir(), "nothing below the link is removed");
        assert!(elsewhere.join("notes.txt").exists());
    }

    /// C10: a folder that can't be read is named, and `files_below` gives
    /// no partial list; an absent root holds nothing.
    #[cfg(unix)]
    #[test]
    fn an_unreadable_entry_is_named_never_omitted() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Processing");
        fs::create_dir_all(root.join("WBPP")).unwrap();
        fs::write(root.join("WBPP/registered.xisf"), b"registered").unwrap();
        let hidden = root.join("Siril");
        fs::create_dir(&hidden).unwrap();
        fs::set_permissions(&hidden, fs::Permissions::from_mode(0o000)).unwrap();

        let refused = files_below(&root);
        let held = holds_nothing(&root);
        fs::set_permissions(&hidden, fs::Permissions::from_mode(0o755)).unwrap();
        let refused = refused.unwrap_err();
        assert_eq!(refused.iter().map(|(path, _)| path).collect::<Vec<_>>(), [&hidden]);
        assert!(!held);
        assert_eq!(files_below(&root).unwrap(), [PathBuf::from("WBPP/registered.xisf")]);
        assert_eq!(files_below(&temp.path().join("absent")).unwrap(), [] as [PathBuf; 0]);
    }

    /// cyqdo: an `AppleDouble` companion `._X` beside an entry `X` is part of
    /// it and never listed; a `._` file with no entry beside it, or without
    /// the `AppleDouble` header, is listed like any file.
    #[test]
    fn an_apple_double_companion_is_part_of_its_entry() {
        let temp = tempfile::tempdir().unwrap();
        let view = temp.path().join("View");
        fs::create_dir_all(view.join("Darks")).unwrap();
        let mut companion = vec![0x00_u8, 0x05, 0x16, 0x07];
        companion.resize(4096, 0);
        fs::write(view.join("Darks/Dark_001.fits"), b"placed").unwrap();
        fs::write(view.join("Darks/._Dark_001.fits"), &companion).unwrap();
        fs::write(view.join("._Darks"), &companion).unwrap();
        fs::write(view.join("._Orphan.fits"), &companion).unwrap();
        fs::write(view.join("notes.txt"), b"the user's").unwrap();
        fs::write(view.join("._notes.txt"), b"not AppleDouble").unwrap();
        let placed = BTreeSet::from([PathBuf::from("Darks/Dark_001.fits")]);
        let foreign: Vec<PathBuf> =
            foreign_files(&view, &placed).unwrap().into_iter().map(|(path, _)| path).collect();
        assert_eq!(
            foreign,
            [
                PathBuf::from("._Orphan.fits"),
                PathBuf::from("._notes.txt"),
                PathBuf::from("notes.txt")
            ]
        );
    }

    /// yb133: a walk lists each folder through its handle and enters a
    /// subfolder through it, so a folder swapped for a link meanwhile is
    /// never followed.
    #[cfg(unix)]
    #[test]
    fn a_walk_never_follows_a_folder_swapped_while_it_runs() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("View (previous)");
        fs::create_dir_all(root.join("night")).unwrap();
        fs::write(root.join("night/Light_001.fits"), b"inside").unwrap();
        let outside = temp.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("theirs.fits"), b"outside").unwrap();

        let folder = Folder::open(&root).unwrap();
        let listed = folder.list().unwrap();
        assert!(listed.iter().any(|entry| entry.name == "night" && entry.folder));
        fs::rename(root.join("night"), temp.path().join("away")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("night")).unwrap();
        assert!(matches!(folder.child(std::ffi::OsStr::new("night")), Err(Unentered::NotAFolder)));

        let walked = walk(&root);
        assert_eq!(walked.files, [root.join("night")], "the link is an entry, not followed");
        assert_eq!(walked.unreadable.len(), 0, "nothing is unreadable");
    }

    /// 5u6x7 (3): a kept file's folder swapped for a link after the file
    /// was read is refused when it moves, and nothing outside
    /// `View (previous)/` moves; read after the swap, it is refused too.
    #[cfg(unix)]
    #[test]
    fn a_kept_move_never_follows_a_folder_swapped_for_a_link() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("NGC 7000");
        let previous = project.join(VIEW_PREVIOUS_FOLDER);
        fs::create_dir_all(previous.join("night")).unwrap();
        fs::write(previous.join("night/notes.txt"), b"the user's notes").unwrap();
        let outside = temp.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("notes.txt"), b"not the Project's").unwrap();
        let relative = Path::new("night/notes.txt");
        let ready = prepare_kept(&project, relative, 1).unwrap();

        fs::rename(previous.join("night"), temp.path().join("away")).unwrap();
        std::os::unix::fs::symlink(&outside, previous.join("night")).unwrap();
        let moved = move_one_kept(&project, &ready).unwrap();
        assert!(matches!(moved, Kept::Failed(ref why) if why.code == ReasonCode::SourceDrift));
        assert!(matches!(prepare_kept(&project, relative, 1), Err(Kept::Failed(_))));
        assert_eq!(fs::read(outside.join("notes.txt")).unwrap(), b"not the Project's");
        assert_eq!(fs::read(temp.path().join("away/notes.txt")).unwrap(), b"the user's notes");
        let kept = project.join(VIEW_KEPT_FOLDER);
        assert!(walk(&kept).files.is_empty(), "nothing moved into View (kept)/");
    }

    /// LIB-AC-33 and D19: an original replaced by an identical copy (new
    /// file id and mtime, same bytes) after it was chosen still holds a
    /// calibration pin, whose bytes decide, but not a light, which must
    /// still be the very file it was chosen as.
    #[test]
    fn only_a_calibration_pin_accepts_its_bytes_in_a_new_file() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Lights");
        fs::create_dir(&root).unwrap();
        let path = root.join("Light_001.fits");
        fs::write(&path, b"the chosen bytes").unwrap();
        let chosen = observe_source(&root, &path).unwrap();
        let basis = chosen.fingerprint;
        let sha256 = chosen.sha256;
        assert!(sha256.is_some(), "the chosen file is hashed");

        let copy = root.join("copy.tmp");
        fs::write(&copy, b"the chosen bytes").unwrap();
        let later =
            fs::metadata(&path).unwrap().modified().unwrap() + std::time::Duration::from_secs(60);
        fs::File::options().write(true).open(&copy).unwrap().set_modified(later).unwrap();
        fs::rename(&copy, &path).unwrap();

        let light = snapshot(&root, &path, &basis, sha256.as_deref(), false);
        assert!(
            matches!(light, Err(ref why) if why.code == ReasonCode::SourceDrift),
            "a light must stay the file it was chosen as: {light:?}"
        );
        let pin = snapshot(&root, &path, &basis, sha256.as_deref(), true);
        assert!(pin.is_ok(), "a pin's recorded bytes hold it: {pin:?}");
    }
}

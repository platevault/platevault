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
use crate::custody::{
    link_reads, observe_entry, observe_source, open_source, same_identity, transfer, verify_source,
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
/// followed.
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

/// The path of `base/relative`, once `base` and every folder of `relative`
/// is a real folder; `None` when one is absent.
///
/// # Errors
/// The first folder on the way that is a link, a junction or no folder, or
/// can't be read.
fn enter(base: &Path, relative: &Path) -> Result<Option<PathBuf>, (PathBuf, ItemReason)> {
    let mut at = base.to_path_buf();
    let mut parts = relative.components();
    loop {
        match fs::symlink_metadata(&at) {
            Ok(metadata)
                if metadata.is_dir() && !fs_pathsafe::is_link_or_junction_metadata(&metadata) => {}
            Ok(_) => return Err(not_a_folder(&at)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(unreadable(&at, &error)),
        }
        match parts.next() {
            None => return Ok(Some(at)),
            Some(Component::Normal(name)) => at.push(name),
            Some(_) => return Err(not_a_folder(&base.join(relative))),
        }
    }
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

/// Every file and link below `folder`. A link or junction is an entry of
/// its own, never followed. An `AppleDouble` companion `._<name>` beside an
/// entry `<name>` is part of that entry and is left out (astro-plan-cyqdo):
/// macOS keeps one beside each file it writes on exFAT and other volumes
/// without extended attributes, and removes or renames it with its entry.
/// `PlateVault` never unlinks one itself; a `._` file with no entry beside
/// it is listed like any file.
fn walk_below(folder: &Path, walked: &mut Walked) {
    let listed = match list(folder, fs_pathsafe::is_link_or_junction_metadata) {
        Ok(listed) => listed,
        // Gone since its parent was listed: nothing to account for.
        Err(error) if error.kind() == io::ErrorKind::NotFound => return,
        Err(error) => {
            walked.unreadable.push(unreadable(folder, &error));
            return;
        }
    };
    let names: BTreeSet<&std::ffi::OsStr> =
        listed.iter().map(|(name, _)| name.as_os_str()).collect();
    for (name, is_folder) in &listed {
        let path = folder.join(name);
        if *is_folder {
            walk_below(&path, walked);
            continue;
        }
        let companion = name
            .to_str()
            .and_then(|name| name.strip_prefix("._"))
            .is_some_and(|base| !base.is_empty() && names.contains(std::ffi::OsStr::new(base)))
            && starts_with(&path, &APPLE_DOUBLE, fs_pathsafe::is_link_or_junction_metadata);
        if !companion {
            walked.files.push(path);
        }
    }
}

/// Whether an entry's metadata is a link, a junction or another reparse
/// point. Production passes [`fs_pathsafe::is_link_or_junction_metadata`];
/// a test passes its own to reach the decision a Windows cloud placeholder
/// triggers, which cannot be built without unsafe code.
type IsLink = fn(&fs::Metadata) -> bool;

/// Every entry of `folder`, with whether it is a real folder: `is_link`
/// entries (a link, a junction or another reparse point such as a cloud
/// placeholder) are never folders.
fn list(folder: &Path, is_link: IsLink) -> io::Result<Vec<(std::ffi::OsString, bool)>> {
    let mut listed = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        match entry.metadata() {
            Ok(metadata) => {
                listed.push((entry.file_name(), metadata.is_dir() && !is_link(&metadata)));
            }
            // Gone since it was listed: nothing to account for.
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(listed)
}

/// Whether the regular file at `path` begins with `magic`; an `is_link`
/// entry (a link, a junction or another reparse point) is never opened.
fn starts_with(path: &Path, magic: &[u8], is_link: IsLink) -> bool {
    use std::io::Read as _;
    if !fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file() && !is_link(&metadata)) {
        return false;
    }
    let Ok(mut file) = fs::File::open(path) else { return false };
    let mut head = vec![0_u8; magic.len()];
    file.read_exact(&mut head).is_ok() && head == magic
}

/// Remove `root` and every folder below it that holds nothing, deepest
/// first. A folder that holds anything stays; nothing is removed
/// recursively, and a root that is a link or no folder is left alone.
pub fn remove_empty_folders(root: &Path) {
    remove_empty_folders_while(root, || true);
}

/// [`remove_empty_folders`], asking `keep_going` before each removal and
/// removing nothing more once it answers false.
pub fn remove_empty_folders_while(root: &Path, keep_going: impl Fn() -> bool) {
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
        if !keep_going() {
            return;
        }
        if fs::read_dir(folder).is_ok_and(|mut entries| entries.next().is_none()) {
            let _ = fs::remove_dir(folder);
        }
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
    let (files, unreadable) = files_below_from_partial(base, relative);
    if unreadable.is_empty() {
        Ok(files)
    } else {
        Err(unreadable)
    }
}

/// [`files_below_from`] that keeps what it could read beside what it
/// couldn't: the files of every readable folder, and the unreadable entries.
/// For a caller that checks named paths itself and must not fail on a folder
/// it never asked about.
#[must_use]
pub fn files_below_from_partial(base: &Path, relative: &Path) -> (Vec<PathBuf>, Unreadable) {
    let walked = walk_from(base, relative);
    let folder = base.join(relative);
    let files = walked
        .files
        .into_iter()
        .filter_map(|path| path.strip_prefix(&folder).ok().map(Path::to_path_buf))
        .collect();
    (files, walked.unreadable)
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

/// Remove an emptied `<project>/View (previous)/`; whether it is gone now.
pub fn clear_previous(project: &Path) -> bool {
    let previous = project.join(VIEW_PREVIOUS_FOLDER);
    if holds_nothing(&previous) {
        remove_empty_folders(&previous);
    }
    fs::symlink_metadata(&previous).is_err()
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

/// Move the kept file `file` names to its kept name in `View (kept)/`,
/// never replacing anything there. The move is proven: the entry at its new
/// name is the one that left, with its kind and bytes.
///
/// # Errors
/// [`KeptNameTaken`] when the kept name was taken meanwhile.
pub fn move_one_kept(project: &Path, file: &KeptFile) -> Result<Kept, KeptNameTaken> {
    let previous = project.join(VIEW_PREVIOUS_FOLDER);
    let from = previous.join(&file.relative);
    let to = project.join(VIEW_KEPT_FOLDER).join(&file.kept);
    let moved = match transfer::move_noreplace(&from, &to) {
        Ok(moved) => moved,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return Err(KeptNameTaken),
        Err(_) if gone(&from) => return Ok(Kept::Missing),
        Err(error) => return Ok(Kept::Failed(failed(&to, &error))),
    };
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
        let first = move_aside(busy_twice, &view, &previous).await;
        assert!(matches!(first, Attempt::Held), "{first:?}");
        let moved =
            wait_aside(busy_twice, Duration::from_millis(1), &view, &previous, &Control::default())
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
        let moved =
            wait_aside(always_busy, Duration::from_millis(1), &view, &previous, &control).await;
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
        let reported = reported(&NativePath::from_path(Path::new("Light_001.fits")), &raw);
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
        assert_eq!(clear_building(&root, &ours), std::slice::from_ref(&root));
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

    /// The walk asks the classifier before it descends: an entry it calls a
    /// link is not a folder even though the filesystem says it is one. This is
    /// the guard for a Windows reparse point that Rust does not classify as a
    /// symlink (a cloud placeholder).
    #[test]
    fn list_never_reports_a_classified_link_as_a_folder() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir(temp.path().join("placeholder")).unwrap();

        let real = list(temp.path(), |_| false).unwrap();
        assert_eq!(real, [(std::ffi::OsString::from("placeholder"), true)]);
        let classified = list(temp.path(), |_| true).unwrap();
        assert_eq!(classified, [(std::ffi::OsString::from("placeholder"), false)]);
    }

    /// The companion probe never opens an entry the classifier calls a link,
    /// so a classified `._x` with the `AppleDouble` magic stays a file to keep.
    #[test]
    fn starts_with_never_opens_a_classified_link() {
        let temp = tempfile::tempdir().unwrap();
        let probe = temp.path().join("._x");
        fs::write(&probe, APPLE_DOUBLE).unwrap();

        assert!(starts_with(&probe, &APPLE_DOUBLE, |_| false));
        assert!(!starts_with(&probe, &APPLE_DOUBLE, |_| true));
    }

    /// STO-FR-04/05: a link the user made inside the folder is an entry of its
    /// own; a walk never lists what it points at.
    #[cfg(unix)]
    #[test]
    fn a_walk_lists_a_linked_folder_as_an_entry_and_never_follows_it() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("View (previous)");
        fs::create_dir_all(root.join("night")).unwrap();
        fs::write(root.join("night/Light_001.fits"), b"inside").unwrap();
        let outside = temp.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("theirs.fits"), b"outside").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("linked")).unwrap();

        let walked = walk(&root);
        assert_eq!(walked.files, [root.join("linked"), root.join("night/Light_001.fits")]);
        assert!(walked.unreadable.is_empty(), "nothing is unreadable");
    }

    /// STO-FR-04/05 on Windows: a junction the user made inside the folder
    /// is an entry of its own, like a symlink; a walk never lists what it
    /// points at. Rust already classifies a junction as no folder, so this
    /// holds without the reparse-point guards; the non-name-surrogate case
    /// they exist for (a cloud placeholder) cannot be built without unsafe
    /// code, so the guards are tested with a classifier instead
    /// (`list_never_reports_a_classified_link_as_a_folder`) and the attribute
    /// mask in `fs_pathsafe`.
    #[cfg(windows)]
    #[test]
    fn a_walk_lists_a_junction_as_an_entry_and_never_follows_it() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("View (previous)");
        fs::create_dir_all(root.join("night")).unwrap();
        fs::write(root.join("night/Light_001.fits"), b"inside").unwrap();
        let outside = temp.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("theirs.fits"), b"outside").unwrap();
        let junction = root.join("linked");
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J", junction.to_str().unwrap(), outside.to_str().unwrap()])
            .status()
            .expect("mklink invocation failed");
        assert!(status.success(), "mklink /J failed to create the test junction");

        let walked = walk(&root);
        assert_eq!(walked.files, [root.join("linked"), root.join("night/Light_001.fits")]);
        assert!(walked.unreadable.is_empty(), "nothing is unreadable");
    }

    /// 5u6x7 (3): a kept file below a folder that is a link is refused unread,
    /// and nothing outside `View (previous)/` moves.
    #[cfg(unix)]
    #[test]
    fn a_kept_file_below_a_linked_folder_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("NGC 7000");
        let previous = project.join(VIEW_PREVIOUS_FOLDER);
        fs::create_dir_all(&previous).unwrap();
        let outside = temp.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("notes.txt"), b"not the Project's").unwrap();
        std::os::unix::fs::symlink(&outside, previous.join("night")).unwrap();

        let refused = prepare_kept(&project, Path::new("night/notes.txt"), 1);
        assert!(matches!(refused, Err(Kept::Failed(_))), "{refused:?}");
        assert_eq!(fs::read(outside.join("notes.txt")).unwrap(), b"not the Project's");
        assert!(walk(&project.join(VIEW_KEPT_FOLDER)).files.is_empty(), "nothing moved");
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

    /// Review of PR 2396 round 9: an original that changed before the swap
    /// is reported by its exact native path, never its display text, so a
    /// name holding byte `FE` is not read as one holding U+FFFD.
    #[cfg(unix)]
    #[test]
    fn a_changed_original_is_reported_by_its_native_path() {
        use std::os::unix::ffi::OsStrExt;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Lights");
        fs::create_dir(&root).unwrap();
        let mut name = b"Light_".to_vec();
        name.push(0xfe);
        name.extend_from_slice(b".fits");
        let path = root.join(std::ffi::OsStr::from_bytes(&name));
        fs::write(&path, b"the chosen bytes").unwrap();
        let evidence = observe_source(&root, &path).unwrap();
        fs::write(&path, b"other bytes, a longer file").unwrap();

        let snapshots = BTreeMap::from([(Uuid::nil(), evidence)]);
        let failures = verify_built(&temp.path().join("View (building)"), &[], &snapshots);

        assert_eq!(failures.len(), 1, "{failures:?}");
        assert_eq!(failures[0].0, NativePath::from_path(&path));
    }

    /// Windows twin of the test above (astro_plan-0l2j1): a name holding an
    /// unpaired surrogate is reported by its wide units, never as the text
    /// with U+FFFD in its place.
    #[cfg(windows)]
    #[test]
    fn a_changed_original_with_a_lone_surrogate_is_reported_by_its_native_path() {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Lights");
        fs::create_dir(&root).unwrap();
        let mut name: Vec<u16> = "Light_".encode_utf16().collect();
        name.push(0xD800);
        name.extend(".fits".encode_utf16());
        let path = root.join(std::ffi::OsString::from_wide(&name));
        fs::write(&path, b"the chosen bytes").unwrap();
        let evidence = observe_source(&root, &path).unwrap();
        fs::write(&path, b"other bytes, a longer file").unwrap();

        let snapshots = BTreeMap::from([(Uuid::nil(), evidence)]);
        let failures = verify_built(&temp.path().join("View (building)"), &[], &snapshots);

        assert_eq!(failures.len(), 1, "{failures:?}");
        assert_eq!(failures[0].0, NativePath::from_path(&path));
        let units: Vec<u16> = path.as_os_str().encode_wide().collect();
        assert_eq!(failures[0].0, NativePath::WindowsUtf16(units));
    }

    /// Paths as the sheet sends the ticked ones back: the wire's `display` is
    /// replaced by one string, so only the native payload tells them apart.
    fn through_the_wire(paths: &[NativePath]) -> Vec<NativePath> {
        let mut wire = serde_json::to_value(paths).unwrap();
        for path in wire.as_array_mut().unwrap() {
            path["display"] = "same".into();
        }
        serde_json::from_value(wire).unwrap()
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(256))]

        /// Review of PR 2396 round 8: any two native paths, Unix bytes or
        /// Windows units, stay two through the IPC wire and back, whatever
        /// their display text.
        #[test]
        fn distinct_native_paths_stay_distinct_on_the_wire(
            unix in proptest::collection::btree_set(proptest::collection::vec(proptest::prelude::any::<u8>(), 0..6), 1..6),
            windows in proptest::collection::btree_set(proptest::collection::vec(proptest::prelude::any::<u16>(), 0..6), 1..6),
        ) {
            let found: Vec<NativePath> = unix
                .iter()
                .map(|bytes| NativePath::UnixBytes(bytes.clone()))
                .chain(windows.iter().map(|units| NativePath::WindowsUtf16(units.clone())))
                .collect();
            let back = through_the_wire(&found);
            proptest::prop_assert_eq!(&back, &found);
            let distinct: BTreeSet<_> = back.into_iter().collect();
            proptest::prop_assert_eq!(distinct.len(), unix.len() + windows.len());
        }
    }

    #[cfg(target_os = "linux")]
    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(128))]

        /// Review of PR 2396 round 8: folders whose names differ in any byte
        /// (`FE` against the literal `\xFE` among them) are each read as
        /// their own foreign file and stay so through the wire and back.
        #[test]
        fn distinct_unix_folders_stay_distinct_through_apply(
            names in proptest::collection::btree_set(
                proptest::collection::vec(
                    proptest::sample::select(vec![b'\\', b'x', b'F', b'E', b'a', b'.', 0xfe, 0xff, 0xef, 0xbb, 0xbf]),
                    1..5,
                ),
                1..5,
            ),
        ) {
            use std::os::unix::ffi::OsStrExt;
            let names: Vec<Vec<u8>> = names.into_iter().filter(|name| name != b"." && name != b"..").collect();
            let temp = tempfile::tempdir().unwrap();
            let view = temp.path().join("View");
            fs::create_dir(&view).unwrap();
            for name in &names {
                let folder = view.join(std::ffi::OsStr::from_bytes(name));
                fs::create_dir(&folder).unwrap();
                fs::write(folder.join("light.fits"), name).unwrap();
            }
            let found: Vec<crate::ForeignFile> = foreign_files(&view, &BTreeSet::new())
                .unwrap()
                .into_iter()
                .map(|(path, evidence)| crate::ForeignFile { path: NativePath::from_path(&path), evidence })
                .collect();
            let sheet: Vec<crate::ForeignFile> =
                serde_json::from_value(serde_json::to_value(&found).unwrap()).unwrap();
            proptest::prop_assert_eq!(&sheet, &found);
            let ticked: Vec<NativePath> = sheet.into_iter().map(|file| file.path).collect();
            let back: BTreeSet<NativePath> = through_the_wire(&ticked).into_iter().collect();
            let expected: BTreeSet<NativePath> = names
                .iter()
                .map(|name| NativePath::UnixBytes([name.as_slice(), b"/light.fits"].concat()))
                .collect();
            proptest::prop_assert_eq!(back, expected);
        }
    }
}

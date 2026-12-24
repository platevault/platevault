// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

/// Entries the walkers couldn't account for, each with why: the walk's
/// root itself when it is a link, a junction or no folder, and every
/// folder or entry below it that couldn't be read.
pub type Unreadable = Vec<(PathBuf, ItemReason)>;

/// What one no-follow walk below a root found.
#[derive(Default)]
pub(super) struct Walked {
    /// Every file and link, sorted.
    pub(super) files: Vec<PathBuf>,
    pub(super) unreadable: Unreadable,
}

/// An entry a walk couldn't read. The OS error goes to the log only.
pub(super) fn unreadable(path: &Path, error: &dyn std::fmt::Display) -> (PathBuf, ItemReason) {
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
pub(super) fn walk(root: &Path) -> Walked {
    walk_from(root, Path::new(""))
}

/// [`walk`] of `base/relative`, entering `base` and every folder of
/// `relative` as itself: a link anywhere from `base` down is refused, never
/// followed.
pub(super) fn walk_from(base: &Path, relative: &Path) -> Walked {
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
pub(super) fn enter(
    base: &Path,
    relative: &Path,
) -> Result<Option<PathBuf>, (PathBuf, ItemReason)> {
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

pub(super) fn not_a_folder(path: &Path) -> (PathBuf, ItemReason) {
    (
        path.to_path_buf(),
        reason(
            ReasonCode::SourceUnavailable,
            format!("{} is a link or not a folder; nothing below it is read", path.display()),
        ),
    )
}

/// The `AppleDouble` header's magic number (RFC 1740), big-endian.
pub(super) const APPLE_DOUBLE: [u8; 4] = [0x00, 0x05, 0x16, 0x07];

/// Every file and link below `folder`. A link or junction is an entry of
/// its own, never followed. An `AppleDouble` companion `._<name>` beside an
/// entry `<name>` is part of that entry and is left out (astro-plan-cyqdo):
/// macOS keeps one beside each file it writes on exFAT and other volumes
/// without extended attributes, and removes or renames it with its entry.
/// `PlateVault` never unlinks one itself; a `._` file with no entry beside
/// it is listed like any file.
pub(super) fn walk_below(folder: &Path, walked: &mut Walked) {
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
pub(super) type IsLink = fn(&fs::Metadata) -> bool;

/// Every entry of `folder`, with whether it is a real folder: `is_link`
/// entries (a link, a junction or another reparse point such as a cloud
/// placeholder) are never folders.
pub(super) fn list(folder: &Path, is_link: IsLink) -> io::Result<Vec<(std::ffi::OsString, bool)>> {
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
pub(super) fn starts_with(path: &Path, magic: &[u8], is_link: IsLink) -> bool {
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
pub(super) fn is_reviewed(path: &Path, reviewed: &EntryEvidence) -> bool {
    observe_entry(path).is_ok_and(|now| {
        same_identity(&now.fingerprint.identity, &reviewed.fingerprint.identity)
            && now.kind == reviewed.kind
            && now.sha256 == reviewed.sha256
    })
}

/// Whether `path` holds the reviewed kind and bytes, whatever its identity:
/// the verified copy a move made where the volume has no no-replace rename.
pub(super) fn holds_reviewed_bytes(path: &Path, reviewed: &EntryEvidence) -> bool {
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

pub(super) fn gone(path: &Path) -> bool {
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

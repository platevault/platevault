// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Verified transfer (STO-FR-07, STO-FR-12, STO-IMP-FR-04).
//!
//! A transfer copies the reviewed source snapshot into a partial file created
//! with create-new semantics beside its destination and recorded by identity
//! before any byte is written. The copy is hashed as it is written and must
//! match the reviewed SHA-256; it is synced, installed at the destination with
//! a no-replace rename or link, or, where the volume has neither (macOS exFAT),
//! as a verified copy onto a file it creates there, and the folder is synced.
//! Verification re-reads the installed copy once it is proven to be the
//! recorded file. An existing entry at the destination is never replaced; the
//! only files this module ever removes are a partial copy it wrote itself,
//! while that name still holds the recorded identity, an unfinished copy of
//! such a partial that an interrupted install left at its destination,
//! which holds nothing the partial doesn't, and the source of a move made
//! by copy that an interruption left moved aside, once proven to be that
//! source, or found beside the copy holding its bytes and time, and to hold
//! nothing its copy doesn't. Such a source that its copy no longer holds
//! goes back to its name, or to a visible one beside it, never staying
//! hidden.

use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Component, Path, PathBuf};

use fs_pathsafe::sync;
use uuid::Uuid;

mod aside;
pub(crate) use aside::*;

#[cfg(unix)]
use super::{open_unchanged, Opened};
use super::{read_unchanged, same_identity, Check, Expect, OS};
#[cfg(unix)]
use crate::layout;
use crate::{
    inventory, EntryEvidence, FileIdentity, ItemReason, LibraryErrorCode, NativePath, ReasonCode,
    TransferDestination, WrittenCopy,
};

fn reason(code: ReasonCode, detail: impl Into<String>) -> ItemReason {
    ItemReason::new(code, detail)
}

fn occupied(path: &Path) -> ItemReason {
    reason(
        ReasonCode::DestinationOccupied,
        format!("{} already holds an entry; nothing is replaced", path.display()),
    )
}

fn changed(detail: impl Into<String>) -> ItemReason {
    reason(ReasonCode::DestinationChanged, detail)
}

fn write_failed(path: &Path, error: &impl std::fmt::Display) -> ItemReason {
    reason(ReasonCode::WriteFailed, format!("{}: {error}", path.display()))
}

/// The destination folder below its root and the destination file path.
fn layout(destination: &TransferDestination) -> Result<(PathBuf, PathBuf, PathBuf), ItemReason> {
    let invalid = |error: crate::LibraryError| changed(error.to_string());
    let root = destination.root.to_path_buf().map_err(invalid)?;
    let relative = destination.relative.relative_path().map_err(invalid)?;
    let folder = relative.parent().unwrap_or_else(|| Path::new("")).to_path_buf();
    let file = root.join(&relative);
    Ok((root, folder, file))
}

/// Prove `root` is a real folder and create the missing folders of `relative`
/// below it, one level at a time, never following a link.
pub(crate) fn ensure_folder(root: &Path, relative: &Path) -> Result<PathBuf, ItemReason> {
    let root_metadata = real_folder(root)?;
    let mut current = root.to_path_buf();
    for part in relative.components() {
        let Component::Normal(name) = part else {
            return Err(changed("a destination is a plain relative path"));
        };
        let parent = current.clone();
        current.push(name);
        match fs::symlink_metadata(&current) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                match fs::create_dir(&current) {
                    Ok(()) => {
                        sync_folder(&parent).map_err(|error| write_failed(&parent, &error))?;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(write_failed(&current, &error)),
                }
            }
            Err(error) => return Err(write_failed(&current, &error)),
        }
        let metadata = real_folder(&current)?;
        if !same_device(&root_metadata, &metadata) {
            return Err(changed(format!(
                "{} lies on another volume than the destination root",
                current.display()
            )));
        }
    }
    Ok(current)
}

fn real_folder(path: &Path) -> Result<fs::Metadata, ItemReason> {
    let metadata = fs::symlink_metadata(path).map_err(|error| write_failed(path, &error))?;
    if super::is_link(&metadata) || !metadata.is_dir() {
        return Err(changed(format!(
            "{} is not a real folder; links are not followed",
            path.display()
        )));
    }
    Ok(metadata)
}

#[cfg(unix)]
fn same_device(left: &fs::Metadata, right: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    left.dev() == right.dev()
}

#[cfg(not(unix))]
const fn same_device(_left: &fs::Metadata, _right: &fs::Metadata) -> bool {
    true
}

fn vacant(path: &Path) -> Result<(), ItemReason> {
    match fs::symlink_metadata(path) {
        Ok(_) => Err(occupied(path)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(write_failed(path, &error)),
    }
}

/// Whether `path` holds the regular file recorded as `identity`.
pub(crate) fn holds(path: &Path, identity: &FileIdentity) -> bool {
    inventory::probe_fingerprint(path)
        .is_ok_and(|observed| same_identity(&observed.identity, identity))
}

/// [`holds`], keeping what a probe that could not observe the path answered:
/// a path that is absent, or holds something else, is `Ok(false)` (drift);
/// a probe that failed for another reason, such as a folder that became
/// unreadable, is the OS error as a write failure, never drift.
fn observed_holds(path: &Path, identity: &FileIdentity) -> Result<bool, ItemReason> {
    match inventory::probe_fingerprint(path) {
        Ok(observed) => Ok(same_identity(&observed.identity, identity)),
        Err(error)
            if matches!(
                error.code(),
                LibraryErrorCode::NotFound | LibraryErrorCode::InvalidInput
            ) =>
        {
            Ok(false)
        }
        Err(error) => Err(write_failed(path, &error)),
    }
}

/// Remove a file this operation wrote (a partial copy, a clone), only while
/// its name still holds it.
pub(crate) fn discard(partial: &Path, identity: &FileIdentity) {
    if holds(partial, identity) {
        let _ = fs::remove_file(partial);
    }
}

/// Pending → Writing: create the destination's missing folders, refuse an
/// occupied destination, and create the partial copy whose identity the item
/// records before any byte is written.
pub(crate) fn begin(
    operation: Uuid,
    seq: u32,
    destination: &TransferDestination,
) -> Result<WrittenCopy, ItemReason> {
    let (root, relative_folder, file) = layout(destination)?;
    let folder = ensure_folder(&root, &relative_folder)?;
    vacant(&file)?;
    let mut builder = tempfile::Builder::new();
    let prefix = format!(".pv-{}-{seq}-", operation.simple());
    builder.prefix(&prefix).suffix(".partial").rand_bytes(6).disable_cleanup(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o666));
    }
    let partial = builder.tempfile_in(&folder).map_err(|error| write_failed(&folder, &error))?;
    let path = partial.path().to_path_buf();
    drop(partial);
    let identity =
        inventory::probe_fingerprint(&path).map_err(|error| write_failed(&path, &error))?.identity;
    Ok(WrittenCopy { partial: NativePath::from_path(&path), identity })
}

/// Writing → Installed: stream the reviewed source into the recorded partial
/// copy, prove the bytes are the snapshot, sync, and install without replacing
/// anything ([`install`]); returns the copy now at the destination. A resumed
/// item whose copy was already installed is recognized by its recorded
/// identity once the partial name is gone, or as the partial's second link.
/// While the partial is still a file of its own the install runs again: an
/// unfinished copy an interrupted install left at the destination is never
/// taken for the entry, since on a volume without stable file IDs any file
/// there carries the recorded identity.
pub(crate) fn write(
    source: &EntryEvidence,
    destination: &TransferDestination,
    written: &WrittenCopy,
) -> Result<WrittenCopy, ItemReason> {
    let partial = written.partial.to_path_buf().map_err(|error| changed(error.to_string()))?;
    let (_, _, file) = layout(destination)?;
    if !observed_holds(&partial, &written.identity)? {
        if observed_holds(&file, &written.identity)? {
            return Ok(written.clone());
        }
        return Err(changed(format!(
            "the partial copy {} this item recorded is gone and no copy of it is installed",
            partial.display()
        )));
    }
    if second_link(&partial, &file) {
        // A link-and-unlink install stopped before it removed the partial name.
        discard(&partial, &written.identity);
        return Ok(written.clone());
    }
    fill_from_source(source, written)?;
    install(destination, written)
}

/// Whether `partial` and `file` are two names of one regular file.
#[cfg(unix)]
fn second_link(partial: &Path, file: &Path) -> bool {
    match (fs::symlink_metadata(partial), fs::symlink_metadata(file)) {
        (Ok(partial), Ok(file)) => partial.is_file() && super::same_entry(&partial, &file),
        _ => false,
    }
}

/// Windows installs by rename only, so a partial never has a second name.
#[cfg(not(unix))]
const fn second_link(_partial: &Path, _file: &Path) -> bool {
    false
}

/// Whether `name` is a partial copy this module writes (`.pv-…partial`), or
/// the temporary file `xisf-header` writes beside one while it edits it in
/// place (`.` + the partial's name + `.tmp-<pid>`). Either is only ever an
/// unfinished copy `PlateVault` wrote, left by an interruption.
pub(crate) fn is_partial_name(name: &str) -> bool {
    let partial = |name: &str| name.starts_with(".pv-") && name.ends_with(".partial");
    partial(name)
        || name.strip_prefix('.').and_then(|rest| rest.rsplit_once(".tmp-")).is_some_and(
            |(edited, pid)| {
                partial(edited) && !pid.is_empty() && pid.bytes().all(|byte| byte.is_ascii_digit())
            },
        )
}

/// Copy the reviewed source into the recorded partial copy once the source and
/// the partial are proven to be the recorded entries, prove the bytes are the snapshot, give the copy the
/// source's modification time and sync it. A partial that fails is removed.
pub(crate) fn fill_from_source(
    source: &EntryEvidence,
    written: &WrittenCopy,
) -> Result<(), ItemReason> {
    let source_path = super::path_of(&source.path)?;
    fill_partial(written, source.fingerprint.modified_ns, |out| {
        let digest =
            read_unchanged(&source_path, &Expect::source(source), |bytes| out.write_all(bytes))
                .map_err(|check| match check {
                    Check::Unavailable(detail) => reason(ReasonCode::SourceUnavailable, detail),
                    Check::Changed(detail) => reason(ReasonCode::SourceDrift, detail),
                })?;
        if Some(digest.as_str()) == source.sha256.as_deref() {
            return Ok(());
        }
        Err(reason(
            ReasonCode::SourceDrift,
            format!(
                "{} no longer holds its reviewed bytes (SHA-256 differs)",
                source_path.display()
            ),
        ))
    })
}

/// Write the recorded partial copy afresh with `fill`, once it is proven
/// to be the recorded copy, then give it the modification time `modified_ns` and
/// sync it. A partial that fails is removed.
pub(crate) fn fill_partial<T>(
    written: &WrittenCopy,
    modified_ns: i128,
    fill: impl FnOnce(&mut fs::File) -> Result<T, ItemReason>,
) -> Result<T, ItemReason> {
    let partial = written.partial.to_path_buf().map_err(|error| changed(error.to_string()))?;
    let filled = open_partial(&partial, &written.identity).and_then(|mut out| {
        out.set_len(0).map_err(|error| write_failed(&partial, &error))?;
        let value = fill(&mut out)?;
        settle(&out, &partial, modified_ns)?;
        Ok(value)
    });
    if filled.is_err() {
        discard(&partial, &written.identity);
    }
    filled
}

/// Give the recorded partial copy the modification time `modified_ns` and
/// sync it, once the file at its path is proven to be it.
pub(crate) fn settle_partial(written: &WrittenCopy, modified_ns: i128) -> Result<(), ItemReason> {
    let partial = written.partial.to_path_buf().map_err(|error| changed(error.to_string()))?;
    let out = open_partial(&partial, &written.identity)?;
    settle(&out, &partial, modified_ns)
}

/// The recorded partial copy, opened for writing once the file at its path is
/// proven to be it.
fn open_partial(partial: &Path, identity: &FileIdentity) -> Result<fs::File, ItemReason> {
    if !observed_holds(partial, identity)? {
        return Err(changed(format!("{} is not the partial copy it recorded", partial.display())));
    }
    OpenOptions::new().write(true).open(partial).map_err(|error| write_failed(partial, &error))
}

fn settle(out: &fs::File, partial: &Path, modified_ns: i128) -> Result<(), ItemReason> {
    if let Some(modified) = modified_time(modified_ns) {
        out.set_modified(modified).map_err(|error| write_failed(partial, &error))?;
    }
    sync::sync(out).map_err(|error| write_failed(partial, &error))
}

/// Install the recorded partial copy at the destination without replacing
/// anything ([`move_noreplace`]) and sync its folder; returns the copy now
/// there. Where the volume has neither a no-replace rename nor hard links
/// (macOS exFAT), that is a verified copy of the partial onto a file created
/// at the destination, with an identity of its own, and the partial goes once
/// the copy is verified. The transfer journal names the partial and the
/// destination before the first byte, so an interruption of that copy leaves
/// at the destination at most an unfinished copy of the partial, which the
/// next install removes before it copies again ([`remove_unfinished_copy`]).
/// Anything else there is never replaced. A partial that can't be installed
/// is removed.
pub(crate) fn install(
    destination: &TransferDestination,
    written: &WrittenCopy,
) -> Result<WrittenCopy, ItemReason> {
    let partial = written.partial.to_path_buf().map_err(|error| changed(error.to_string()))?;
    let (_, _, file) = layout(destination)?;
    let mut moved = move_noreplace(&partial, &file);
    if moved.as_ref().is_err_and(|error| error.kind() == std::io::ErrorKind::AlreadyExists)
        && remove_unfinished_copy(&file, &partial)
    {
        moved = move_noreplace(&partial, &file);
    }
    let installed = match moved {
        Ok(Moved::Renamed) => written.clone(),
        #[cfg(unix)]
        Ok(Moved::Copied(identity)) => WrittenCopy { identity, ..written.clone() },
        Err(error) => {
            discard(&partial, &written.identity);
            return Err(if error.kind() == std::io::ErrorKind::AlreadyExists {
                occupied(&file)
            } else {
                write_failed(&file, &error)
            });
        }
    };
    // A link-and-unlink install may leave the partial name as a second link.
    discard(&partial, &written.identity);
    let folder = file.parent().unwrap_or_else(|| Path::new(""));
    sync_folder(folder).map_err(|error| write_failed(folder, &error))?;
    Ok(installed)
}

fn modified_time(nanos: i128) -> Option<std::time::SystemTime> {
    let magnitude = std::time::Duration::from_nanos(u64::try_from(nanos.unsigned_abs()).ok()?);
    if nanos >= 0 {
        std::time::UNIX_EPOCH.checked_add(magnitude)
    } else {
        std::time::UNIX_EPOCH.checked_sub(magnitude)
    }
}

/// `Installed` → `DestinationVerified`: re-read the destination once it is
/// proven to be the recorded copy and compare its SHA-256 with the snapshot.
/// Its modification time is not compared: a volume may not keep it exactly.
pub(crate) fn verify(
    source: &EntryEvidence,
    destination: &TransferDestination,
    written: &WrittenCopy,
) -> Result<(), ItemReason> {
    let expected = source.sha256.as_deref();
    verify_bytes(destination, written, source.fingerprint.size_bytes, expected)
}

/// Re-read the destination once it is proven to be the recorded copy:
/// it must hold `size_bytes` bytes whose SHA-256 is `sha256`.
pub(crate) fn verify_bytes(
    destination: &TransferDestination,
    written: &WrittenCopy,
    size_bytes: u64,
    sha256: Option<&str>,
) -> Result<(), ItemReason> {
    let (_, _, file) = layout(destination)?;
    if !observed_holds(&file, &written.identity)? {
        return Err(changed(format!(
            "{} no longer holds the copy this operation wrote",
            file.display()
        )));
    }
    let expect = Expect {
        identity: &written.identity,
        size_bytes,
        modified_ns: None,
        root: None,
        volumes: OS,
    };
    match read_unchanged(&file, &expect, |_| Ok(())) {
        Ok(digest) if Some(digest.as_str()) == sha256 => Ok(()),
        Ok(_) => Err(reason(
            ReasonCode::DestinationMismatch,
            format!("the re-read of {} differs from the bytes written", file.display()),
        )),
        Err(Check::Changed(detail)) => Err(changed(detail)),
        Err(Check::Unavailable(detail)) => Err(reason(ReasonCode::DestinationMismatch, detail)),
    }
}

#[cfg(unix)]
pub(crate) fn sync_folder(folder: &Path) -> std::io::Result<()> {
    sync::sync(&fs::File::open(folder)?)
}

/// Windows offers no folder sync through a safe handle; NTFS journals the
/// install's directory entry, and the re-read proves the installed bytes.
#[cfg(not(unix))]
#[allow(clippy::unnecessary_wraps)]
pub(crate) const fn sync_folder(_folder: &Path) -> std::io::Result<()> {
    Ok(())
}

/// Make `path` a copy-on-write clone of the file `source` holds open: APFS
/// `clonefile` on macOS, the `FICLONE` reflink on Linux. The source is the
/// handle, never a path, so what is cloned is the entry it was opened as.
/// Nothing is copied when the volume or the platform can't clone; the error
/// says so and `path` stays free.
#[cfg(target_os = "macos")]
pub(crate) fn clone_file(source: &fs::File, path: &Path) -> std::io::Result<()> {
    let folder = path.parent().unwrap_or(path);
    let name = path.file_name().ok_or_else(|| std::io::Error::other("no file name"))?;
    let folder = fs::File::open(folder)?;
    rustix::fs::fclonefileat(source, &folder, name, rustix::fs::CloneFlags::NOFOLLOW)?;
    sync::sync(&fs::File::open(path)?)
}

#[cfg(target_os = "linux")]
pub(crate) fn clone_file(source: &fs::File, path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let out = fs::OpenOptions::new().write(true).create_new(true).open(path)?;
    if let Err(error) = rustix::fs::ioctl_ficlone(&out, source) {
        // Remove only the empty file this clone created, while it is ours.
        let ours = out.metadata()?;
        if fs::symlink_metadata(path)
            .is_ok_and(|now| now.dev() == ours.dev() && now.ino() == ours.ino())
        {
            let _ = fs::remove_file(path);
        }
        return Err(error.into());
    }
    sync::sync(&out)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) fn clone_file(_source: &fs::File, _path: &Path) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "this platform makes no verified clone",
    ))
}

/// Rename `from` to `to` on one volume without replacing what is at `to`
/// (STO-FR-12, PREP-FR-06). No path checks `to` and then renames: a plain
/// rename replaces an empty folder on Unix, and on Windows 10 1607 and later
/// where the volume supports `FileRenameInfoEx` (the platform notes of
/// `std::fs::rename`), so a folder that appears between the check and the
/// rename would be replaced.
///
/// - macOS and Linux: `renamex_np(RENAME_EXCL)` and
///   `renameat2(RENAME_NOREPLACE)` (rustix `RenameFlags::NOREPLACE`), which
///   refuse an existing `to` with `EEXIST`.
/// - Windows: `MoveFileExW(from, to, 0)`, without `MOVEFILE_REPLACE_EXISTING`
///   (`fs_noreplace_windows`, which holds the one `unsafe` call so this crate
///   keeps `forbid`). The filesystem fails it with `ERROR_ALREADY_EXISTS`
///   when anything is at `to`; it moves a folder with its children on one
///   volume, and a link as the link itself. tempfile's `persist_noclobber`
///   isn't used: it first sets the source's attributes through its path,
///   which follows a link to an original.
/// - A Unix volume that answers the no-replace rename as unsupported
///   (`EINVAL`, `ENOTSUP`, `EOPNOTSUPP`, `ENOSYS`: macOS exFAT, some network
///   and FUSE mounts), and other Unix platforms: [`without_noreplace`]. A folder moves
///   over an empty placeholder it claimed itself; the one exception to
///   "never replaces" is an empty folder another process swaps in for that
///   placeholder before the rename (owner decision of 2026-10-20, so Apply
///   keeps working on such volumes). A file moves with a no-replace hard
///   link, or where the volume has none, as a verified copy onto a file it
///   created with `create_new` ([`copy_onto_new`]), which replaces nothing.
///
/// Evidence (astro-plan-nfsgg, a 64 MB exFAT image from `hdiutil create -fs
/// ExFAT` on macOS 26): `renamex_np(RENAME_EXCL)` answers `ENOTSUP` onto a
/// free name and `EEXIST` onto an existing entry; `mkdir` and
/// `open(O_CREAT | O_EXCL)` onto an existing name answer `EEXIST`; `rename`
/// over an empty folder moves the folder with its files; over a folder
/// holding a file it answers `ENOTEMPTY` and over a file `ENOTDIR`, both
/// leaving either side unchanged; `link`, `renamex_np(RENAME_SWAP)`,
/// `exchangedata` and `clonefile` answer `ENOTSUP`, so no file can be
/// published under a new name there without replacing what may hold it.
///
/// # Errors
/// `AlreadyExists` when `to` is taken; the platform's rename error.
pub(crate) fn rename_noreplace(from: &Path, to: &Path) -> std::io::Result<()> {
    move_noreplace(from, to).map(drop)
}

/// How [`move_noreplace`] put an entry at its new name.
#[derive(Debug)]
pub(crate) enum Moved {
    /// `to` is `from` under its new name, with its identity.
    Renamed,
    /// `to` is a verified copy of the regular file `from`, with this
    /// identity of its own, and `from` is gone ([`copy_onto_new`]).
    /// Unix only: Windows always has the no-replace `MoveFileExW`.
    #[cfg(unix)]
    Copied(FileIdentity),
}

/// [`rename_noreplace`], telling whether the entry was renamed or, on a
/// volume without a no-replace rename or hard links, copied.
pub(crate) fn move_noreplace(from: &Path, to: &Path) -> std::io::Result<Moved> {
    move_noreplace_with(from, to, true)
}

/// [`move_noreplace`] without its copy fallback: `to` is `from` under its new
/// name, with its identity, or nothing moves. A volume with neither a
/// no-replace rename nor hard links answers `Unsupported`. A caller that
/// journals the identity before the move uses it, so the object published at
/// `to` is always the journaled one (review 7, blocker 2).
#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
pub(crate) fn rename_keeping_identity(from: &Path, to: &Path) -> std::io::Result<()> {
    move_noreplace_with(from, to, false).map(drop)
}

#[cfg_attr(windows, allow(unused_variables))]
fn move_noreplace_with(from: &Path, to: &Path, copy: bool) -> std::io::Result<Moved> {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use rustix::fs::{renameat_with, RenameFlags, CWD};
        use rustix::io::Errno;
        match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
            Ok(()) => Ok(Moved::Renamed),
            // macOS has both ENOTSUP and EOPNOTSUPP; Linux one value for both.
            Err(errno)
                if [Errno::INVAL, Errno::NOTSUP, Errno::OPNOTSUPP, Errno::NOSYS]
                    .contains(&errno) =>
            {
                without_noreplace(from, to, copy)
            }
            Err(error) => Err(error.into()),
        }
    }
    #[cfg(windows)]
    {
        fs_noreplace_windows::move_noreplace(from, to).map(|()| Moved::Renamed)
    }
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
    {
        without_noreplace(from, to, copy)
    }
}

/// [`move_noreplace`] where the volume has no no-replace rename. A file
/// goes through tempfile's no-clobber persist, whose hard link refuses an
/// existing name atomically, and where the volume has no hard links either
/// is copied by [`copy_onto_new`] and then removed. A folder goes
/// [`over_placeholder`] once `mkdir` claimed `to`, which fails when anything
/// is there. Without `copy`, a file on a volume without hard links is not
/// moved: `Unsupported`.
#[cfg(unix)]
fn without_noreplace(from: &Path, to: &Path, copy: bool) -> std::io::Result<Moved> {
    let metadata = fs::symlink_metadata(from)?;
    if metadata.is_dir() {
        fs::create_dir(to)?;
        let placeholder = open_no_follow(to)?;
        return over_placeholder(from, to, placeholder).map(|()| Moved::Renamed);
    }
    let mut moving = tempfile::TempPath::try_from_path(from)?;
    moving.disable_cleanup(true);
    match moving.persist_noclobber(to) {
        Ok(()) => Ok(Moved::Renamed),
        Err(failure) if metadata.is_file() && lacks_links(&failure.error) => {
            if !copy {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Unsupported,
                    "this volume has neither a no-replace rename nor hard links",
                ));
            }
            let copied = copy_onto_new(from, to)?;
            remove_source(from, to, copied).map(Moved::Copied)
        }
        Err(failure) => Err(failure.error),
    }
}

/// Whether a no-clobber persist failed because the volume has neither a
/// no-replace rename nor hard links: tempfile reports the rename's error,
/// or the link's after a rename the volume rejects as `EINVAL` or `ENOSYS`.
/// macOS exFAT answers both with `ENOTSUP`, Linux reports a volume without
/// hard links as `EPERM`, and a FUSE server lacking an operation answers
/// `ENOSYS` (as `fs_pathsafe::export_dest` classifies them).
#[cfg(unix)]
fn lacks_links(error: &std::io::Error) -> bool {
    use rustix::io::Errno;

    Errno::from_io_error(error).is_some_and(|errno| {
        [Errno::NOTSUP, Errno::OPNOTSUPP, Errno::NOSYS, Errno::PERM].contains(&errno)
    })
}

/// What [`copy_onto_new`] proved: a no-follow handle on the source entry it
/// read, the handle of the file it created and that file's identity. Both
/// stay open until their entry is compared for the last time, so neither
/// inode can be handed to another entry while the move runs: ext4 gives a
/// just-freed inode number to the next file created, and macOS exFAT numbers
/// an entry by its first cluster.
#[cfg(unix)]
struct Copied {
    source: fs::File,
    created: fs::File,
    identity: FileIdentity,
}

/// Copy the regular file `from` onto a file created at `to` with
/// `create_new`, which fails when anything is there, the way a verified
/// transfer fills its partial copy: the source is streamed, proven to be the
/// expected entry, and hashed as it is written ([`read_unchanged`]), the copy
/// takes the source's own extended attributes ([`carry_xattrs`]) and
/// modification time and is synced with its folder, and the copy is re-read
/// once proven to be the created file and must have the source's SHA-256.
///
/// `from` is read by its path: every caller moves an entry of a folder
/// `PlateVault` keeps itself (a partial copy, a file of `View (previous)/`),
/// never a catalog source below a registered root, whose reads check the
/// folders below the root ([`super::rooted::check_below`]).
///
/// Until the copy is verified, `to` holds an unfinished copy under its final
/// name, since no other name can be published there without replacing. A
/// copy that fails is removed while `to` still names the created file. An
/// interruption leaves it with the source intact: `to` reads as taken, and a
/// caller whose journal names the move removes it with
/// [`remove_unfinished_copy`] before it moves again.
///
/// The created file is recognised through its open handle, compared each
/// time: macOS exFAT reports a placeholder inode for an empty file and the
/// first cluster once data is written, so an inode noted at creation no
/// longer matches.
#[cfg(unix)]
fn copy_onto_new(from: &Path, to: &Path) -> std::io::Result<Copied> {
    copy_onto_new_with(from, to, set_xattr)
}

/// [`copy_onto_new`], setting each carried xattr with `set`; tests stand in
/// a copy that can't take one.
#[cfg(unix)]
fn copy_onto_new_with(from: &Path, to: &Path, set: SetXattr) -> std::io::Result<Copied> {
    let fingerprint = inventory::probe_fingerprint(from).map_err(std::io::Error::other)?;
    let source = open_no_follow(from)?;
    let mut out = OpenOptions::new().read(true).write(true).create_new(true).open(to)?;
    let filled = (|| {
        let digest =
            read_unchanged(from, &Expect::recorded(&fingerprint), |bytes| out.write_all(bytes))
                .map_err(|check| std::io::Error::other(check.detail().to_owned()))?;
        carry_xattrs(&source, &out, set)?;
        settle(&out, to, fingerprint.modified_ns)
            .map_err(|failed| std::io::Error::other(failed.detail))?;
        sync_folder(to.parent().unwrap_or_else(|| Path::new("")))?;
        let identity = inventory::probe_fingerprint(to).map_err(std::io::Error::other)?.identity;
        let expect = Expect {
            identity: &identity,
            size_bytes: fingerprint.size_bytes,
            modified_ns: None,
            root: None,
            volumes: OS,
        };
        let reread = read_unchanged(to, &expect, |_| Ok(()))
            .map_err(|check| std::io::Error::other(check.detail().to_owned()))?;
        if reread != digest || !names(to, &out) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("the re-read of {} differs from the bytes written", to.display()),
            ));
        }
        Ok(identity)
    })();
    match filled {
        Ok(identity) => Ok(Copied { source, created: out, identity }),
        Err(error) => {
            if names_and_close(to, out) {
                let _ = fs::remove_file(to);
            }
            Err(error)
        }
    }
}

/// Set the xattr `name` to `value` on the file a handle holds.
#[cfg(unix)]
type SetXattr = fn(&fs::File, &[u8], &[u8]) -> std::io::Result<()>;

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn set_xattr(file: &fs::File, name: &[u8], value: &[u8]) -> std::io::Result<()> {
    Ok(rustix::fs::fsetxattr(file, name, value, rustix::fs::XattrFlags::empty())?)
}

/// Give the file `copy` holds every extended attribute of the file `source`
/// holds that [`carries`] names the user's, each set with `set`. A volume
/// without native xattrs keeps them in the file's `._` `AppleDouble`
/// companion, which macOS removes with the file, so a copy without them
/// would lose them once its source is removed. A volume that keeps no
/// xattrs has none to carry. A carried one the copy can't take fails the
/// copy, which keeps its source.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn carry_xattrs(source: &fs::File, copy: &fs::File, set: SetXattr) -> std::io::Result<()> {
    use rustix::fs::{fgetxattr, fgetxattr_query, flistxattr, flistxattr_query};
    use rustix::io::Errno;

    // rustix 1.1.6 no longer reads an empty buffer as a size query: it returns
    // 0 without asking the kernel, so the size comes from the `_query` calls.
    let names = match sized(|buffer| {
        if buffer.is_empty() {
            flistxattr_query(source)
        } else {
            flistxattr(source, buffer)
        }
    }) {
        Ok(names) => names,
        Err(errno) if [Errno::NOTSUP, Errno::OPNOTSUPP].contains(&errno) => return Ok(()),
        Err(errno) => return Err(errno.into()),
    };
    for name in names.split(|&byte| byte == 0).filter(|name| !name.is_empty() && carries(name)) {
        let value = sized(|buffer| {
            if buffer.is_empty() {
                fgetxattr_query(source, name)
            } else {
                fgetxattr(source, name, buffer)
            }
        })?;
        set(copy, name, &value)?;
    }
    Ok(())
}

/// Whether the xattr `name` is the user's, so a move carries it. Linux:
/// only the `user.*` namespace. `security.*`, `trusted.*` and `system.*`
/// (security-module labels, file capabilities, POSIX ACLs) belong to the
/// kernel and its security modules, so the copy takes its destination's, as
/// a plain `cp` leaves them.
#[cfg(target_os = "linux")]
fn carries(name: &[u8]) -> bool {
    name.starts_with(b"user.")
}

/// Whether the xattr `name` is the user's, so a move carries it. macOS:
/// every name but those the system owns, which the copy gets from the
/// system or not at all:
/// - `com.apple.system.*`, which the kernel keeps private (xnu
///   `xattr_protected`, `bsd/vfs/vfs_xattr.c`), the ACL among them;
/// - `com.apple.rootless` (System Integrity Protection) and
///   `com.apple.macl` (TCC), which only the system may set;
/// - `com.apple.root.installed`, whose `EPERM` copyfile(3) ignores
///   (copyfile.c, `XATTR_ROOT_INSTALLED_NAME`);
/// - `com.apple.provenance`, which the kernel writes on every file a process
///   creates, the copy included, and a user's write leaves unchanged.
///
/// copyfile(3) documents no protected list of its own; it skips
/// `com.apple.quarantine` only to reapply it through the quarantine API, so
/// here it is carried, and the copy stays quarantined.
#[cfg(target_os = "macos")]
fn carries(name: &[u8]) -> bool {
    const SYSTEM: [&[u8]; 4] = [
        b"com.apple.rootless",
        b"com.apple.macl",
        b"com.apple.root.installed",
        b"com.apple.provenance",
    ];
    !name.starts_with(b"com.apple.system.") && !SYSTEM.contains(&name)
}

/// Where the platform has no xattr calls nothing proves a copy carries them,
/// so the copy fails and its source stays.
#[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
fn carry_xattrs(_source: &fs::File, _copy: &fs::File, _set: SetXattr) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "a copy can't carry extended attributes on this platform",
    ))
}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
fn set_xattr(_file: &fs::File, _name: &[u8], _value: &[u8]) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// What a sized xattr call fills: asked for the size first, then filled,
/// and asked again whenever the value grew in between: the fill answers
/// `ERANGE`, or, from a size-0 query on macOS, which passes no buffer, the
/// new size, longer than the buffer.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn sized(
    mut call: impl FnMut(&mut [u8]) -> rustix::io::Result<usize>,
) -> rustix::io::Result<Vec<u8>> {
    loop {
        let mut buffer = vec![0; call(&mut [])?];
        match call(&mut buffer) {
            Ok(len) if len <= buffer.len() => {
                buffer.truncate(len);
                return Ok(buffer);
            }
            Ok(_) => {}
            Err(errno) if errno == rustix::io::Errno::RANGE => {}
            Err(errno) => return Err(errno),
        }
    }
}

/// Remove the source of a verified [`copy_onto_new`], returning the copy's
/// identity. `from` first moves to an unguessable name beside it, so the
/// entry unlinked is the one found there, which must be the entry that was
/// read: an entry swapped in at `from` after the copy is never lost, but goes
/// back to `from` and stays, and the copy holds the bytes read. A source that
/// can't be removed goes back and keeps its bytes, and the copy is removed
/// while `to` still names the created file.
#[cfg(unix)]
fn remove_source(from: &Path, to: &Path, copied: Copied) -> std::io::Result<FileIdentity> {
    let Copied { source, created, identity } = copied;
    let drop_copy = |created| {
        if names_and_close(to, created) {
            let _ = fs::remove_file(to);
        }
    };
    // A plain rename: the name is unguessable, and this volume has no other.
    let aside = aside_of(from);
    match fs::rename(from, &aside) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(identity),
        Err(error) => {
            drop_copy(created);
            return Err(error);
        }
    }
    let put_back = || {
        rename_noreplace(&aside, from).map_err(|error| {
            std::io::Error::other(format!(
                "{} stays at {}: {error}",
                from.display(),
                aside.display()
            ))
        })
    };
    if !names_and_close(&aside, source) {
        return put_back().map(|()| identity);
    }
    if let Err(error) = fs::remove_file(&aside) {
        put_back()?;
        drop_copy(created);
        return Err(error);
    }
    let _ = sync_folder(from.parent().unwrap_or_else(|| Path::new("")));
    Ok(identity)
}

/// The hidden name [`remove_source`] moves the source at `from` to, beside
/// it, before unlinking it: `.pv-<uuid>.removing`, unguessable.
#[cfg(unix)]
fn aside_of(from: &Path) -> PathBuf {
    from.with_file_name(format!("{ASIDE_PREFIX}{}{ASIDE_SUFFIX}", Uuid::new_v4().simple()))
}

/// The hidden name [`restore_left_aside`] moves a source left aside to
/// before it puts it back at the `number`-th name [`put_back_name`] gives:
/// `.pv-<uuid>.restoring-<number>`, unguessable. It records that name
/// before a volume without a no-replace rename starts the copy there, as
/// a journal claims a destination, so the unfinished copy an interruption
/// leaves there is known for its own.
#[cfg(unix)]
fn restoring_of(from: &Path, number: u32) -> PathBuf {
    let id = Uuid::new_v4().simple();
    from.with_file_name(format!("{ASIDE_PREFIX}{id}{RESTORING_SUFFIX}{number}"))
}

#[cfg(test)]
mod tests;

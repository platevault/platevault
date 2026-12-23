// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use std::ffi::OsString;
use std::fs;
use std::io::Write as _;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use super::{trashinfo_path, unsupported, SystemTrash};
use crate::{TrashSupport, TrashUnsupported};

/// A Trash folder on the entry's own device.
struct TrashDir {
    path: PathBuf,
    device: u64,
    /// The home Trash, whose missing data home may be created with it.
    home: bool,
}

pub(super) fn support(trash: &SystemTrash, entry: &Path, _size_bytes: u64) -> TrashSupport {
    match locate(trash, entry) {
        Ok(_) => TrashSupport::Supported,
        Err(refusal) => refusal,
    }
}

pub(super) fn move_entry(
    system: &SystemTrash,
    entry: &Path,
    reviewed: &dyn Fn(&Path) -> bool,
) -> Result<(), super::MoveRefused> {
    let (source, trash) = locate(system, entry).map_err(|refusal| match refusal {
        TrashSupport::Unsupported { detail, .. } => detail,
        TrashSupport::Supported => "no Trash folder".into(),
    })?;
    if trash.home {
        // The Trash specification creates a missing home Trash; the base
        // directory specification creates a missing data home owner-only.
        if let Some(data_home) = trash.path.parent() {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(data_home)
                .map_err(|error| format!("{}: {error}", data_home.display()))?;
        }
    }
    let files = trash.path.join("files");
    let info = trash.path.join("info");
    for folder in [&trash.path, &files, &info] {
        ensure_folder(folder, trash.device)?;
    }
    let name = source.file_name().ok_or("the entry has no name")?.to_owned();
    let encoded = trashinfo_path(source.as_os_str().as_bytes());
    // Local time needs a time zone database read this process does not
    // make; the deletion date is recorded in UTC instead.
    let date = time::OffsetDateTime::now_utc()
        .format(time::macros::format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]"))
        .map_err(|error| error.to_string())?;
    // The entry is renamed into a fresh owner-only folder beside it and
    // checked there, then renamed into the Trash; nothing is ever moved
    // out of the Trash. An entry that fails the check, or whose check
    // cannot run, is not renamed into the Trash: it is renamed back to
    // its path or, when that rename fails, the last rename that succeeded
    // put it in the staging folder.
    #[cfg(test)]
    let rename = |from: &Path, to: &Path| system.rename(from, to);
    #[cfg(not(test))]
    let rename = super::rename_noreplace;
    #[cfg(test)]
    let make_dir = |folder: &Path| system.make_dir(folder);
    #[cfg(not(test))]
    let make_dir = make_stage_dir;
    let staged = stage(&rename, &make_dir, &source)?;
    let put_back = |why: &str| {
        let back = unstage(&rename, &staged, &source, why, format!("{why}; it was put back"));
        let _ = sync_folder(folder_of(&source));
        back
    };
    if !reviewed(&staged) {
        return Err(put_back(&format!("the entry at {} did not pass the check", source.display())));
    }
    let outcome = match into_trash(&rename, &staged, &files, &info, &name, &encoded, &date) {
        Ok((destination, record)) => {
            let _ = fs::remove_dir(folder_of(&staged));
            #[cfg(test)]
            if let Some(after) = &system.after_trash {
                after(&destination);
            }
            // The rename succeeded, but only what is found in the Trash
            // now is a move: the entry and its restore record, at the
            // paths they were written to. A lookup that fails proves
            // nothing either way.
            trashed_where_recorded(&staged, &destination, &record)
        }
        Err(refusal) => Err(unstage(&rename, &staged, &source, &refusal, refusal.clone())),
    };
    let _ = sync_folder(&files);
    let _ = sync_folder(folder_of(&source));
    outcome
}

fn folder_of(path: &Path) -> &Path {
    path.parent().unwrap_or_else(|| Path::new("/"))
}

/// Create `folder` owner-only; never an existing one.
pub(super) fn make_stage_dir(folder: &Path) -> std::io::Result<()> {
    fs::DirBuilder::new().mode(0o700).create(folder)
}

/// Rename `source` into a fresh owner-only folder beside it, under its
/// own name, never over another entry, and return its staged path. The
/// folder's name is visible and names the entry, so a notice that names
/// the staged path points at a file the user can find.
fn stage(
    rename: &Rename<'_>,
    make_dir: &dyn Fn(&Path) -> std::io::Result<()>,
    source: &Path,
) -> Result<PathBuf, super::MoveRefused> {
    let name = source.file_name().ok_or("the entry has no name")?;
    let mut folder = None;
    for attempt in 0_u32..1_000 {
        let mut candidate = name.to_owned();
        candidate.push(format!(".platevault-trash-{}-{attempt}", std::process::id()));
        let candidate = folder_of(source).join(candidate);
        match make_dir(&candidate) {
            Ok(()) => {
                folder = Some(candidate);
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => {
                return Err(format!(
                    "{} could not be moved to the Trash: {}: {error}",
                    source.display(),
                    candidate.display()
                )
                .into());
            }
        }
    }
    let folder = folder.ok_or_else(|| format!("no free name beside {}", source.display()))?;
    let staged = folder.join(name);
    let refusal = match rename(source, &staged) {
        Ok(()) => return Ok(staged),
        // Never link, copy or delete instead: a volume without a
        // no-replace rename refuses the move.
        Err(error) if super::noreplace_unsupported(error) => {
            super::MoveRefused::Unsupported(format!(
                "the volume of {} has no rename that never replaces an entry ({error})",
                source.display()
            ))
        }
        Err(error) => {
            format!("{} could not be moved to the Trash: {error}", source.display()).into()
        }
    };
    // The folder is empty: the rename did not happen.
    let _ = fs::remove_dir(&folder);
    Err(refusal)
}

/// A rename that never replaces an entry.
type Rename<'a> = dyn Fn(&Path, &Path) -> rustix::io::Result<()> + 'a;

/// Return the staged entry to `source`, never over another entry, and
/// refuse the move: `returned` when it is back (its empty staging folder
/// is removed); otherwise the last rename that succeeded put it in its
/// staging folder beside `source`, never in the Trash, and the refusal
/// names that path as last known: where it is now was not observed.
fn unstage(
    rename: &Rename<'_>,
    staged: &Path,
    source: &Path,
    why: &str,
    returned: String,
) -> super::MoveRefused {
    match rename(staged, source) {
        Ok(()) => {
            let _ = fs::remove_dir(folder_of(staged));
            super::MoveRefused::Refused(returned)
        }
        Err(error) => super::MoveRefused::NotPutBack {
            detail: format!(
                "{why}; it could not be returned to {} ({error}); last known at {}",
                source.display(),
                staged.display()
            ),
            at: staged.to_path_buf(),
        },
    }
}

/// The entry at `destination` and its record at `record` are both found
/// in the Trash; otherwise the move is unverified, with what was looked up.
fn trashed_where_recorded(
    staged: &Path,
    destination: &Path,
    record: &Path,
) -> Result<(), super::MoveRefused> {
    for path in [destination, record] {
        if let Err(error) = fs::symlink_metadata(path) {
            return Err(super::MoveRefused::TrashedUnverified(format!(
                "{} was renamed to {} in the Trash, but {} cannot be found there \
                 afterwards ({error}); what is in the Trash is not known",
                staged.display(),
                destination.display(),
                path.display()
            )));
        }
    }
    Ok(())
}

/// Move the staged entry into `files` under a free name with its
/// `.trashinfo` record for `encoded`, the original path; returns where
/// the entry and the record now are.
fn into_trash(
    rename: &Rename<'_>,
    staged: &Path,
    files: &Path,
    info: &Path,
    name: &std::ffi::OsStr,
    encoded: &str,
    date: &str,
) -> Result<(PathBuf, PathBuf), String> {
    for attempt in 1_u32..=10_000 {
        let mut stem: OsString = name.to_owned();
        if attempt > 1 {
            stem.push(format!(".{attempt}"));
        }
        let mut info_name = stem.clone().into_vec();
        info_name.extend_from_slice(b".trashinfo");
        let info_path = info.join(OsString::from_vec(info_name));
        let mut record = match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&info_path)
        {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(format!("{}: {error}", info_path.display())),
        };
        // Linux only: sync_all is a plain fsync here, which every file system the
        // freedesktop Trash lives on supports; only macOS F_FULLFSYNC needs
        // fs_pathsafe::sync's fallback.
        let written = write!(record, "[Trash Info]\nPath={encoded}\nDeletionDate={date}\n")
            .and_then(|()| record.sync_all());
        if let Err(error) = written {
            let _ = fs::remove_file(&info_path);
            return Err(format!("{}: {error}", info_path.display()));
        }
        let destination = files.join(&stem);
        match rename(staged, &destination) {
            Ok(()) => return Ok((destination, info_path)),
            Err(rustix::io::Errno::EXIST) => {
                let _ = fs::remove_file(&info_path);
            }
            Err(error) => {
                let _ = fs::remove_file(&info_path);
                return Err(format!("the entry could not be moved to the Trash: {error}"));
            }
        }
    }
    Err("no free name in the Trash".into())
}

/// The entry with its folder resolved, and the Trash folder on its device.
fn locate(system: &SystemTrash, entry: &Path) -> Result<(PathBuf, TrashDir), TrashSupport> {
    let unqualified = |detail: String| unsupported(TrashUnsupported::Unqualified, detail);
    let (Some(folder), Some(name)) = (entry.parent(), entry.file_name()) else {
        return Err(unqualified("the entry has no folder".into()));
    };
    let folder = fs::canonicalize(folder)
        .map_err(|error| unqualified(format!("{}: {error}", folder.display())))?;
    let device = fs::metadata(&folder)
        .map_err(|error| unqualified(format!("{}: {error}", folder.display())))?
        .dev();
    let flags = rustix::fs::statvfs(&folder)
        .map_err(|error| unqualified(format!("{}: {error}", folder.display())))?
        .f_flag;
    if flags.contains(rustix::fs::StatVfsMountFlags::RDONLY) {
        return Err(unsupported(TrashUnsupported::ReadOnly, "the volume is read-only"));
    }
    let source = folder.join(name);
    if let Some(home) = home_trash(system) {
        if device_of_nearest(&home) == Some(device) {
            return Ok((source, TrashDir { path: home, device, home: true }));
        }
    }
    let top = top_folder(&folder, device);
    let uid = rustix::process::getuid().as_raw();
    let shared = top.join(".Trash");
    if let Ok(metadata) = fs::symlink_metadata(&shared) {
        let sticky = metadata.mode() & 0o1000 != 0;
        if metadata.is_dir()
            && !metadata.file_type().is_symlink()
            && sticky
            && metadata.dev() == device
        {
            return Ok((
                source,
                TrashDir { path: shared.join(uid.to_string()), device, home: false },
            ));
        }
    }
    let own = top.join(format!(".Trash-{uid}"));
    match fs::symlink_metadata(&own) {
        Ok(metadata)
            if metadata.is_dir()
                && !metadata.file_type().is_symlink()
                && metadata.uid() == uid
                && metadata.dev() == device =>
        {
            Ok((source, TrashDir { path: own, device, home: false }))
        }
        Ok(_) => Err(unsupported(
            TrashUnsupported::NoTrash,
            format!("{} is not this user's Trash folder", own.display()),
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if rustix::fs::access(&top, rustix::fs::Access::WRITE_OK).is_ok() {
                Ok((source, TrashDir { path: own, device, home: false }))
            } else {
                Err(unsupported(
                    TrashUnsupported::NoTrash,
                    format!("the volume at {} has no Trash this user can create", top.display()),
                ))
            }
        }
        Err(error) => Err(unqualified(format!("{}: {error}", own.display()))),
    }
}

fn home_trash(system: &SystemTrash) -> Option<PathBuf> {
    if let Some(data_home) = &system.data_home {
        return Some(data_home.join("Trash"));
    }
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .map(|home| home.join(".local/share"))
        })?;
    Some(data.join("Trash"))
}

/// Device of the nearest existing ancestor of `path`.
fn device_of_nearest(path: &Path) -> Option<u64> {
    path.ancestors().find_map(|ancestor| fs::metadata(ancestor).ok()).map(|meta| meta.dev())
}

/// The highest folder above `folder` that is still on `device`.
fn top_folder(folder: &Path, device: u64) -> PathBuf {
    let mut top = folder;
    while let Some(parent) = top.parent() {
        if fs::metadata(parent).is_ok_and(|meta| meta.dev() == device) {
            top = parent;
        } else {
            break;
        }
    }
    top.to_path_buf()
}

/// A real folder (not a link) on `device`, created owner-only when missing.
fn ensure_folder(folder: &Path, device: u64) -> Result<(), String> {
    match fs::DirBuilder::new().mode(0o700).create(folder) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(format!("{}: {error}", folder.display())),
    }
    let metadata =
        fs::symlink_metadata(folder).map_err(|error| format!("{}: {error}", folder.display()))?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() || metadata.dev() != device {
        return Err(format!("{} is not a Trash folder on the entry's volume", folder.display()));
    }
    Ok(())
}

// Linux only: sync_all is a plain fsync here, which every file system the
// freedesktop Trash lives on supports; only macOS F_FULLFSYNC needs
// fs_pathsafe::sync's fallback.
fn sync_folder(folder: &Path) -> std::io::Result<()> {
    fs::File::open(folder)?.sync_all()
}

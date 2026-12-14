// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The set-aside slot of a Move to Trash of an adoption leftover (STO-FR-12),
//! and its startup recovery. Linux only.
//!
//! Design (crash states, `g881x-crash-states.md`): an entry is set aside, by
//! a no-replace rename, into `<location root>/.platevault-staging/<adoption
//! operation id>`. The slot folder is opened through the registered root's
//! handle, so renaming the entry's folder never moves or orphans it, and its
//! name is the operation the catalog already records, with that operation's
//! destination. Every way out of a slot that is not a proven Trash move is one
//! rule, [`put_back`]: a no-replace rename to the destination name, which must
//! then hold the very entry that left the slot. An entry that cannot go back
//! stays in the slot and is reported at its verified path. Nothing here
//! deletes or overwrites an entry.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::os::fd::AsRawFd as _;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use rustix::fs::{mkdirat, openat, renameat_with, statat, AtFlags, Dir, Mode, OFlags, RenameFlags};
use rustix::io::Errno;

use super::rooted::Below;
use crate::FileIdentity;

/// The slot folder below a Calibration location root.
pub const FOLDER: &str = ".platevault-staging";

/// Device and inode.
pub type Id = (u64, u64);

#[allow(clippy::useless_conversion)]
fn id(stat: &rustix::fs::Stat) -> Id {
    (u64::from(stat.st_dev), u64::from(stat.st_ino))
}

/// Device and inode of `name` in `folder`, not following a link.
pub fn id_at(folder: &File, name: &OsStr) -> Option<Id> {
    statat(folder, name, AtFlags::SYMLINK_NOFOLLOW).ok().map(|stat| id(&stat))
}

/// Device and inode of an open entry.
pub fn id_of(file: &File) -> Option<Id> {
    rustix::fs::fstat(file).ok().map(|stat| id(&stat))
}

/// The current path of `name` in the open `folder`: the folder's path as the
/// kernel names it now, never a path remembered from before a rename. When
/// that path no longer reaches the entry, the detail says so.
pub fn located(folder: &File, name: &OsStr) -> (PathBuf, Option<&'static str>) {
    let Ok(path) = std::fs::read_link(format!("/proc/self/fd/{}", folder.as_raw_fd())) else {
        return (PathBuf::from(name), Some("its folder's path cannot be read"));
    };
    let at = path.join(name);
    let reached = std::fs::symlink_metadata(&at).ok().map(|meta| {
        use std::os::unix::fs::MetadataExt;
        (meta.dev(), meta.ino())
    });
    let confirmed = reached.is_some() && reached == id_at(folder, name);
    (at, (!confirmed).then_some("that path was not confirmed"))
}

fn sync(folder: &File) {
    // Linux only: a plain fsync of a folder, which every local file system
    // the Trash lives on supports.
    let _ = folder.sync_all();
}

/// The slot folder below the open `root`, created owner-only with `create`.
/// `None` when it is absent and not created.
///
/// # Errors
/// It is a link or not a folder, or cannot be opened or made.
pub fn open(root: &File, create: bool) -> Result<Option<File>, String> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let opened = match openat(root, FOLDER, flags, Mode::empty()) {
        Err(Errno::NOENT) if create => {
            match mkdirat(root, FOLDER, Mode::RWXU) {
                Ok(()) => sync(root),
                Err(Errno::EXIST) => {}
                Err(errno) => return Err(format!("{FOLDER} cannot be made: {errno}")),
            }
            openat(root, FOLDER, flags, Mode::empty())
        }
        Err(Errno::NOENT) => return Ok(None),
        opened => opened,
    };
    match opened {
        Ok(folder) => Ok(Some(File::from(folder))),
        Err(Errno::LOOP | Errno::NOTDIR) => Err(format!("{FOLDER} is not a real folder")),
        Err(errno) => Err(format!("{FOLDER} cannot be opened: {errno}")),
    }
}

/// Rename `name` in `folder` into the empty `slot`, with no-replace: whatever
/// is at `name` moves. Both folders are synced.
///
/// # Errors
/// Nothing moved: the slot is taken, the folders are on different volumes,
/// or the OS refused.
pub fn set_aside(folder: &File, name: &OsStr, staging: &File, slot: &OsStr) -> Result<(), String> {
    #[cfg(test)]
    hooks::before_set_aside();
    renameat_with(folder, name, staging, slot, RenameFlags::NOREPLACE)
        .map_err(|errno| format!("the entry could not be set aside: {errno}"))?;
    sync(staging);
    sync(folder);
    Ok(())
}

/// How [`put_back`] ended.
#[derive(Debug, Eq, PartialEq)]
pub enum Back {
    /// The entry that was in the slot is at its name again.
    Back,
    /// The entry is at `at`, reported and logged.
    Stays { at: PathBuf, detail: String },
}

/// Rule R: rename the entry in `slot` to `name` in `target`, with no-replace,
/// and prove `name` now holds that very entry (device and inode).
pub fn put_back(staging: &File, slot: &OsStr, target: &File, name: &OsStr, why: &str) -> Back {
    let staged = id_at(staging, slot);
    let returned = renameat_with(staging, slot, target, name, RenameFlags::NOREPLACE);
    if returned.is_ok() && staged.is_some() && id_at(target, name) == staged {
        sync(target);
        sync(staging);
        return Back::Back;
    }
    let ((at, unconfirmed), detail) = match returned {
        Err(errno) => {
            (located(staging, slot), format!("{why}; it could not go back to its name ({errno})"))
        }
        Ok(()) => (located(target, name), format!("{why}; its name now holds another entry")),
    };
    let detail = match unconfirmed {
        Some(note) => format!("{detail}; it is at {} ({note})", at.display()),
        None => format!("{detail}; it is at {}", at.display()),
    };
    tracing::error!(path = %at.display(), %detail, "an entry set aside for the Trash stays away from its name");
    Back::Stays { at, detail }
}

/// An entry startup recovery left where it is.
#[derive(Debug, Eq, PartialEq)]
pub struct Unsettled {
    pub at: PathBuf,
    pub detail: String,
}

/// Startup recovery for one location root (design note, "Startup recovery"):
/// rule R for every entry of its slot folder. `slots` maps a slot name, an
/// adoption operation id, to that operation's destination below the root.
/// Entries it cannot put back stay and are returned.
pub fn settle(
    root: &Path,
    root_identity: &FileIdentity,
    slots: &[(String, PathBuf)],
) -> Vec<Unsettled> {
    let mut unsettled = Vec::new();
    let mut leave = |at: PathBuf, detail: String| unsettled.push(Unsettled { at, detail });
    if std::fs::symlink_metadata(root.join(FOLDER)).is_err() {
        return unsettled;
    }
    let below = match Below::enter(root, &root.join(FOLDER).join("slot")) {
        Ok(below) if below.root_is(root_identity) => below,
        Ok(_) => {
            leave(root.join(FOLDER), "the location root is not the registered folder".into());
            return unsettled;
        }
        Err(check) => {
            leave(root.join(FOLDER), check.detail().to_owned());
            return unsettled;
        }
    };
    let staging = below.folder();
    let names: Vec<OsString> = match Dir::read_from(staging) {
        Ok(dir) => dir
            .filter_map(Result::ok)
            .map(|entry| OsStr::from_bytes(entry.file_name().to_bytes()).to_os_string())
            .filter(|name| name != "." && name != "..")
            .collect(),
        Err(errno) => {
            leave(root.join(FOLDER), format!("it cannot be listed: {errno}"));
            return unsettled;
        }
    };
    for slot in names {
        let destination =
            slots.iter().find(|(name, _)| OsStr::new(name) == slot).map(|(_, path)| path);
        let Some(destination) = destination else {
            leave(located(staging, &slot).0, "no recorded adoption names this slot".into());
            continue;
        };
        let path = root.join(destination);
        let (Some(name), Ok(target)) = (path.file_name(), Below::enter(root, &path)) else {
            let detail = format!("the folder of {} cannot be entered", path.display());
            leave(located(staging, &slot).0, detail);
            continue;
        };
        if !target.root_is(root_identity) {
            leave(located(staging, &slot).0, "the location root changed".into());
            continue;
        }
        match put_back(staging, &slot, target.folder(), name, "recovered after a stop") {
            Back::Back => {}
            Back::Stays { at, detail } => leave(at, detail),
        }
    }
    unsettled
}

/// Test seams for the steps between which a stop or another program acts.
#[cfg(test)]
pub mod hooks {
    use std::cell::RefCell;

    type Hook = RefCell<Option<Box<dyn FnOnce()>>>;

    thread_local! {
        static BEFORE_SET_ASIDE: Hook = RefCell::new(None);
        static AFTER_RECORD: Hook = RefCell::new(None);
    }

    pub fn on_before_set_aside(hook: impl FnOnce() + 'static) {
        BEFORE_SET_ASIDE.with(|slot| *slot.borrow_mut() = Some(Box::new(hook)));
    }

    pub fn on_after_record(hook: impl FnOnce() + 'static) {
        AFTER_RECORD.with(|slot| *slot.borrow_mut() = Some(Box::new(hook)));
    }

    pub fn before_set_aside() {
        if let Some(hook) = BEFORE_SET_ASIDE.with(|slot| slot.borrow_mut().take()) {
            hook();
        }
    }

    pub fn after_record() {
        if let Some(hook) = AFTER_RECORD.with(|slot| slot.borrow_mut().take()) {
            hook();
        }
    }
}

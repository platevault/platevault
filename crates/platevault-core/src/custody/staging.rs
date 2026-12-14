// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The set-aside slot of a Move to Trash of an adoption leftover (STO-FR-12),
//! and its startup recovery. Linux only.
//!
//! Design (crash states, `design-g881x-3zacf.md` section 1): an entry is set aside, by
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

/// The current path of `name` in the open `folder` when that name holds the
/// entry `want` now: the folder's path as the kernel names it now, never a
/// path remembered from before a rename, confirmed to reach that very entry.
/// `None` when the name holds something else, nothing, or the path cannot be
/// confirmed.
pub fn locate(folder: &File, name: &OsStr, want: Id) -> Option<PathBuf> {
    if id_at(folder, name) != Some(want) {
        return None;
    }
    let path = std::fs::read_link(format!("/proc/self/fd/{}", folder.as_raw_fd())).ok()?;
    let at = path.join(name);
    let reached = std::fs::symlink_metadata(&at).ok().map(|meta| {
        use std::os::unix::fs::MetadataExt;
        (meta.dev(), meta.ino())
    });
    (reached == Some(want)).then_some(at)
}

/// The first of `names` that holds the entry `want` now ([`locate`]).
pub fn find(names: &[(&File, &OsStr)], want: Option<Id>) -> Option<PathBuf> {
    let want = want?;
    names.iter().find_map(|(folder, name)| locate(folder, name, want))
}

/// Where an entry that may have left `name` in `folder` is, for a report:
/// the verified path, or the last place it was seen when no name holds it.
pub fn whereabouts(at: Option<&Path>, last: &(PathBuf, Option<&'static str>)) -> String {
    match at {
        Some(at) => format!("it is at {}", at.display()),
        None => format!("where it is now is not known; it was last seen at {}", last.0.display()),
    }
}

/// Make `folder`'s entries durable (Linux: a plain fsync of a folder, which
/// every local file system the Trash lives on supports). `what` names it in
/// the error and for the test seam.
///
/// # Errors
/// The sync failed: a rename into or out of `folder` may not survive a power
/// loss.
pub fn sync(folder: &File, what: &str) -> Result<(), String> {
    #[cfg(test)]
    if hooks::sync_fails(what) {
        return Err(format!("the {what} folder could not be synced: injected"));
    }
    folder.sync_all().map_err(|error| format!("the {what} folder could not be synced: {error}"))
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
                Ok(()) | Err(Errno::EXIST) => {}
                Err(errno) => return Err(format!("{FOLDER} cannot be made: {errno}")),
            }
            openat(root, FOLDER, flags, Mode::empty())
        }
        Err(Errno::NOENT) => return Ok(None),
        opened => opened,
    };
    match opened {
        Ok(folder) => {
            // Synced on every use that may move an entry in, so a folder made
            // by an earlier attempt whose sync failed is durable now.
            if create {
                sync(root, "location root")?;
            }
            Ok(Some(File::from(folder)))
        }
        Err(Errno::LOOP | Errno::NOTDIR) => Err(format!("{FOLDER} is not a real folder")),
        Err(errno) => Err(format!("{FOLDER} cannot be opened: {errno}")),
    }
}

/// Rename `name` in `folder` into the empty `slot`, with no-replace: whatever
/// is at `name` moves. The caller makes it durable ([`sync`]) and puts it back
/// when that fails.
///
/// # Errors
/// Nothing moved: the slot is taken, the folders are on different volumes,
/// or the OS refused.
pub fn set_aside(folder: &File, name: &OsStr, staging: &File, slot: &OsStr) -> Result<(), String> {
    #[cfg(test)]
    hooks::before_set_aside();
    renameat_with(folder, name, staging, slot, RenameFlags::NOREPLACE)
        .map_err(|errno| format!("the entry could not be set aside: {errno}"))
}

/// How [`put_back`] ended.
#[derive(Debug, Eq, PartialEq)]
pub enum Back {
    /// The entry that was in the slot is at its name again.
    Back,
    /// The entry is at `at`, verified to hold it, or where it is is not
    /// known (`None`); reported and logged.
    Stays { at: Option<PathBuf>, detail: String },
}

/// Rule R: rename the entry in `slot` to `name` in `target`, with no-replace,
/// and prove `name` now holds that very entry (device and inode). Otherwise
/// the entry is reported where its identity is found now: the slot, the name,
/// or not known; never at a name that holds another entry.
pub fn put_back(staging: &File, slot: &OsStr, target: &File, name: &OsStr, why: &str) -> Back {
    let staged = id_at(staging, slot);
    let last = located(staging, slot);
    let returned = renameat_with(staging, slot, target, name, RenameFlags::NOREPLACE);
    #[cfg(test)]
    hooks::after_put_back();
    if returned.is_ok() && staged.is_some() && id_at(target, name) == staged {
        // A power loss before these land leaves the entry in its slot, where
        // startup recovery applies this rule again: a failure is logged only.
        for (folder, what) in [(target, "destination"), (staging, "staging")] {
            if let Err(detail) = sync(folder, what) {
                tracing::warn!(%detail, "a put-back may not be durable; startup recovery repeats it");
            }
        }
        return Back::Back;
    }
    let detail = match returned {
        Err(errno) => format!("{why}; it could not go back to its name ({errno})"),
        Ok(()) => format!("{why}; its name now holds another entry"),
    };
    let at = find(&[(target, name), (staging, slot)], staged);
    let detail = format!("{detail}; {}", whereabouts(at.as_deref(), &last));
    tracing::error!(path = ?at, %detail, "an entry set aside for the Trash stays away from its name");
    Back::Stays { at, detail }
}

/// An entry startup recovery left where it is: `at` when verified.
#[derive(Debug, Eq, PartialEq)]
pub struct Unsettled {
    pub at: Option<PathBuf>,
    pub detail: String,
}

/// Startup recovery for one location root (design note, "Startup recovery"):
/// rule R for every entry of its slot folder. `slots` maps a slot name, an
/// adoption operation id, to that operation's destination below the root.
/// Entries it cannot put back stay and are returned. The root is verified
/// before anything else: only "no slot folder below the registered root" is
/// a clean absence; a root that is missing, another folder or unreadable, and
/// a listing that fails, are returned as not inspected, for the next start.
pub fn settle(
    root: &Path,
    root_identity: &FileIdentity,
    slots: &[(String, PathBuf)],
) -> Vec<Unsettled> {
    let mut unsettled = Vec::new();
    let mut leave = |at: Option<PathBuf>, detail: String| unsettled.push(Unsettled { at, detail });
    let uninspected = |why: &str| {
        format!(
            "{}: {why}; its set-aside entries were not inspected, retried at the next start",
            root.display()
        )
    };
    let below = match Below::enter(root, &root.join(FOLDER)) {
        Ok(below) if below.root_is(root_identity) => below,
        Ok(_) => {
            leave(None, uninspected("the folder there is not the registered location root"));
            return unsettled;
        }
        Err(check) => {
            leave(None, uninspected(check.detail()));
            return unsettled;
        }
    };
    let staging = match open(below.folder(), false) {
        Ok(Some(staging)) => staging,
        Ok(None) => return unsettled,
        Err(detail) => {
            leave(None, uninspected(&detail));
            return unsettled;
        }
    };
    let staging = &staging;
    let mut names: Vec<OsString> = Vec::new();
    match Dir::read_from(staging) {
        Ok(dir) => {
            for entry in dir {
                match entry {
                    Ok(entry) => {
                        names.push(OsStr::from_bytes(entry.file_name().to_bytes()).to_os_string());
                    }
                    Err(errno) => {
                        leave(None, uninspected(&format!("an entry cannot be read: {errno}")));
                    }
                }
            }
        }
        Err(errno) => {
            leave(None, uninspected(&format!("{FOLDER} cannot be listed: {errno}")));
            return unsettled;
        }
    }
    names.retain(|name| name != "." && name != "..");
    for slot in names {
        let here = || locate(staging, &slot, id_at(staging, &slot)?);
        let destination =
            slots.iter().find(|(name, _)| OsStr::new(name) == slot).map(|(_, path)| path);
        let Some(destination) = destination else {
            leave(here(), "no recorded adoption names this slot".into());
            continue;
        };
        let path = root.join(destination);
        let (Some(name), Ok(target)) = (path.file_name(), Below::enter(root, &path)) else {
            let detail = format!("the folder of {} cannot be entered", path.display());
            leave(here(), detail);
            continue;
        };
        if !target.root_is(root_identity) {
            leave(here(), "the location root changed".into());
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
        static AFTER_DISPOSE: Hook = RefCell::new(None);
        static AFTER_PUT_BACK: Hook = RefCell::new(None);
        static SYNC_FAILS: RefCell<Option<&'static str>> = const { RefCell::new(None) };
    }

    fn run(hook: &'static std::thread::LocalKey<Hook>) {
        if let Some(hook) = hook.with(|slot| slot.borrow_mut().take()) {
            hook();
        }
    }

    fn set(hook: &'static std::thread::LocalKey<Hook>, run: impl FnOnce() + 'static) {
        hook.with(|slot| *slot.borrow_mut() = Some(Box::new(run)));
    }

    pub fn on_before_set_aside(hook: impl FnOnce() + 'static) {
        set(&BEFORE_SET_ASIDE, hook);
    }

    pub fn on_after_record(hook: impl FnOnce() + 'static) {
        set(&AFTER_RECORD, hook);
    }

    /// Right after the link into the Trash, before anything checks it.
    pub fn on_after_dispose(hook: impl FnOnce() + 'static) {
        set(&AFTER_DISPOSE, hook);
    }

    /// Right after a put-back's rename, before its identity check.
    pub fn on_after_put_back(hook: impl FnOnce() + 'static) {
        set(&AFTER_PUT_BACK, hook);
    }

    /// The next sync of the folder named `what` fails.
    pub fn fail_sync(what: &'static str) {
        SYNC_FAILS.with(|slot| *slot.borrow_mut() = Some(what));
    }

    pub fn sync_fails(what: &str) -> bool {
        SYNC_FAILS.with(|slot| {
            let fails = *slot.borrow() == Some(what);
            if fails {
                *slot.borrow_mut() = None;
            }
            fails
        })
    }

    pub fn before_set_aside() {
        run(&BEFORE_SET_ASIDE);
    }

    pub fn after_record() {
        run(&AFTER_RECORD);
    }

    pub fn after_dispose() {
        run(&AFTER_DISPOSE);
    }

    pub fn after_put_back() {
        run(&AFTER_PUT_BACK);
    }
}

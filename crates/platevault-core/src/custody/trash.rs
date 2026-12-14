// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! OS Trash adapter (STO-FR-04, STO-FR-05).
//!
//! Support is decided per location before anything moves, and an OS removal
//! that would delete immediately counts as unsupported: a network volume on
//! macOS, a removable, network or nuke-on-delete drive on Windows, or an entry
//! larger than the Recycle Bin holds. A link is moved itself, never its target.
//! There is no fallback of any kind: when the OS Trash cannot take an entry,
//! the entry stays where it is and the item reports why.
//!
//! - macOS: `NSFileManager trashItemAtURL`, which moves the entry itself and
//!   refuses instead of deleting where a volume has no Trash; support comes
//!   from the volume's `statfs` flags.
//! - Linux: the freedesktop.org Trash, by a no-replace rename on the entry's
//!   own device only. A cross-device or unsupported rename is refused; nothing
//!   is copied and deleted. A missing home Trash is created owner-only, with
//!   its data home, as the Trash and base directory specifications ask.
//! - Windows: the Shell Recycle Bin is unqualified. Native volume and policy
//!   queries still name drives that would delete immediately, but every other
//!   drive refuses too until an implementation proves each item was recycled.

use std::path::Path;

use crate::{EntryEvidence, ItemReason, KeptCopy, ReasonCode, TrashSupport, TrashUnsupported};

/// The OS Trash of the host, or a stand-in with the same contract.
pub trait OsTrash: Send + Sync {
    /// Whether moving the entry at `entry` (of `size_bytes`) to the OS Trash
    /// keeps it restorable. An OS action that deletes immediately is unsupported.
    fn support(&self, entry: &Path, size_bytes: u64) -> TrashSupport;
    /// Move the entry itself, never a link's target, to the OS Trash.
    ///
    /// # Errors
    /// The OS refusal; the entry must then still be in place.
    fn move_to_trash(&self, entry: &Path) -> Result<(), String>;

    /// Move the entry `held` holds open, named by `name` in the folder it
    /// holds, to the OS Trash, and prove that the entry that left the folder
    /// is that very file. An adapter that cannot act on the held folder and
    /// prove what moved refuses (the default), so nothing is moved there.
    fn move_held(&self, held: &HeldEntry<'_>) -> HeldMove {
        let _ = held;
        HeldMove::Unsupported("this Trash cannot prove which entry it moves".into())
    }
}

/// A reviewed file held open for its move ([`OsTrash::move_held`]).
pub struct HeldEntry<'a> {
    /// The entry's folder, entered from the registered location root.
    pub folder: &'a std::fs::File,
    /// The entry's name in `folder`.
    pub name: &'a std::ffi::OsStr,
    /// The entry itself, open; its inode cannot be reused while open.
    pub entry: &'a std::fs::File,
    /// The entry's full path, to find the Trash on its volume.
    pub path: &'a Path,
    /// Whether the held entry still holds the reviewed bytes, re-read through
    /// its handle; the adapter calls it once the entry can no longer be
    /// opened by its name, right before the entry enters the Trash.
    pub unchanged: &'a dyn Fn() -> Result<(), String>,
}

/// How [`OsTrash::move_held`] ended.
#[derive(Debug, Eq, PartialEq)]
pub enum HeldMove {
    /// The held file is in the OS Trash.
    Moved,
    /// Nothing moved.
    Refused(String),
    /// Nothing moved: the entry was set aside, failed its proof and is back
    /// at its name.
    PutBack(String),
    /// An entry could not be returned to its name and is at `at`.
    Stranded { at: std::path::PathBuf, detail: String },
    /// This Trash cannot prove which entry it moves; nothing moved.
    Unsupported(String),
}

/// The host operating system's Trash.
#[derive(Default)]
pub struct SystemTrash {
    /// Recycle Bin facts per folder, queried once per adapter.
    #[cfg(windows)]
    bins:
        std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, Result<RecycleBin, String>>>,
    /// The data home whose `Trash` is the home Trash; `None` reads
    /// `$XDG_DATA_HOME`, then `$HOME/.local/share`.
    #[cfg(target_os = "linux")]
    data_home: Option<std::path::PathBuf>,
}

impl SystemTrash {
    /// The host Trash with its freedesktop home Trash under `data_home`
    /// instead of the user's, which a test or sandbox must leave untouched.
    #[cfg(target_os = "linux")]
    #[must_use]
    pub fn with_data_home(data_home: std::path::PathBuf) -> Self {
        Self { data_home: Some(data_home) }
    }
}

impl OsTrash for SystemTrash {
    fn support(&self, entry: &Path, size_bytes: u64) -> TrashSupport {
        platform::support(self, entry, size_bytes)
    }

    fn move_to_trash(&self, entry: &Path) -> Result<(), String> {
        platform::move_entry(self, entry)
    }

    #[cfg(target_os = "linux")]
    fn move_held(&self, held: &HeldEntry<'_>) -> HeldMove {
        platform::move_held(self, held)
    }
}

/// How retiring one entry to the OS Trash ended.
pub(crate) enum Retirement {
    /// The entry left its path through the OS Trash.
    Moved,
    /// The volume cannot take it to the OS Trash; nothing was attempted.
    Unsupported(ItemReason),
    /// A check failed or the OS refused; the entry is in place.
    Blocked(ItemReason),
    /// The outcome cannot be proven from the entry's path.
    Uncertain(ItemReason),
}

/// Retire one reviewed entry: decide support for its location, run
/// `before_move`, re-verify every kept copy and then the entry itself (D19),
/// and only then ask the OS Trash to move the entry. Links are re-verified
/// and moved without following them.
pub(crate) fn retire(
    trash: &dyn OsTrash,
    source: &EntryEvidence,
    relied_on: &[KeptCopy],
    before_move: impl FnOnce() -> Result<(), ItemReason>,
) -> Retirement {
    let path = match super::path_of(&source.path) {
        Ok(path) => path,
        Err(reason) => return Retirement::Blocked(reason),
    };
    if let TrashSupport::Unsupported { reason, detail } =
        trash.support(&path, source.fingerprint.size_bytes)
    {
        return Retirement::Unsupported(ItemReason::new(
            ReasonCode::TrashUnsupported,
            format!("{detail} ({reason:?}); {} stays in place", path.display()),
        ));
    }
    if let Err(reason) = before_move() {
        return Retirement::Blocked(reason);
    }
    for kept in relied_on {
        if let Err(reason) = super::verify_kept(kept) {
            return Retirement::Blocked(reason);
        }
    }
    if let Err(reason) = super::verify_source(source) {
        return Retirement::Blocked(reason);
    }
    let refused = trash.move_to_trash(&path).err();
    let gone = matches!(
        std::fs::symlink_metadata(&path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound
    );
    match (refused, gone) {
        (None, true) => Retirement::Moved,
        (Some(refusal), false) if super::in_place(source) => Retirement::Blocked(ItemReason::new(
            ReasonCode::TrashFailed,
            format!("the OS Trash refused: {refusal}"),
        )),
        (None, false) if super::in_place(source) => Retirement::Blocked(ItemReason::new(
            ReasonCode::TrashFailed,
            "the OS Trash reported the move but the entry is still in place",
        )),
        (Some(refusal), _) => Retirement::Uncertain(ItemReason::new(
            ReasonCode::TrashFailed,
            format!("the OS Trash refused ({refusal}) but the entry is no longer in place"),
        )),
        (None, false) => Retirement::Uncertain(ItemReason::new(
            ReasonCode::TrashFailed,
            "another entry appeared at the path after the move",
        )),
    }
}

/// How retiring one held file ended ([`retire_held`]).
#[derive(Debug)]
pub(crate) enum HeldRetirement {
    /// The reviewed file is in the OS Trash.
    Moved,
    /// Nothing moved; the reason says why.
    Kept(ItemReason),
    /// An entry is away from its name, at `at`.
    Stranded { at: std::path::PathBuf, reason: ItemReason },
}

/// Retire one reviewed file bound to its registered root (STO-FR-12): every
/// kept copy is re-verified, then the file is held open below the folder
/// whose open handle is the registered root ([`super::hold`]) and moved
/// through [`OsTrash::move_held`], which acts on the held folder and proves
/// the entry it moves is the held file with the reviewed bytes before it
/// enters the Trash (see the Linux adapter). An adapter without that proof
/// refuses and nothing moves.
pub(crate) fn retire_held(
    trash: &dyn OsTrash,
    source: &EntryEvidence,
    registered_root: &crate::FileIdentity,
    relied_on: &[KeptCopy],
) -> HeldRetirement {
    let path = match super::path_of(&source.path) {
        Ok(path) => path,
        Err(reason) => return HeldRetirement::Kept(reason),
    };
    if let TrashSupport::Unsupported { reason, detail } =
        trash.support(&path, source.fingerprint.size_bytes)
    {
        return HeldRetirement::Kept(ItemReason::new(
            ReasonCode::TrashUnsupported,
            format!("{detail} ({reason:?}); {} stays in place", path.display()),
        ));
    }
    for kept in relied_on {
        if let Err(reason) = super::verify_kept(kept) {
            return HeldRetirement::Kept(reason);
        }
    }
    let held = match super::hold(source, registered_root) {
        Ok(held) => held,
        Err(reason) => return HeldRetirement::Kept(reason),
    };
    let Some(name) = held.path.file_name() else {
        return HeldRetirement::Kept(ItemReason::new(ReasonCode::SourceDrift, "no entry name"));
    };
    let unchanged = || held.unchanged();
    let entry = HeldEntry {
        folder: held.folder(),
        name,
        entry: &held.entry,
        path: &held.path,
        unchanged: &unchanged,
    };
    let failed = |detail: String| ItemReason::new(ReasonCode::TrashFailed, detail);
    match trash.move_held(&entry) {
        HeldMove::Moved => HeldRetirement::Moved,
        HeldMove::Unsupported(detail) => HeldRetirement::Kept(ItemReason::new(
            ReasonCode::TrashUnsupported,
            format!("{detail}; {} stays in place", path.display()),
        )),
        HeldMove::Refused(detail) | HeldMove::PutBack(detail) => {
            HeldRetirement::Kept(failed(detail))
        }
        HeldMove::Stranded { at, detail } => {
            HeldRetirement::Stranded { at, reason: failed(detail) }
        }
    }
}

fn unsupported(reason: TrashUnsupported, detail: impl Into<String>) -> TrashSupport {
    TrashSupport::Unsupported { reason, detail: detail.into() }
}

// ── macOS ─────────────────────────────────────────────────────────────────────

#[cfg(any(target_os = "macos", test))]
const MNT_RDONLY: u32 = 0x0000_0001;
#[cfg(any(target_os = "macos", test))]
const MNT_LOCAL: u32 = 0x0000_1000;

/// Classify a macOS volume from its `statfs` flags and file system type.
#[cfg(any(target_os = "macos", test))]
fn mac_volume(flags: u32, filesystem: &str) -> TrashSupport {
    if flags & MNT_LOCAL == 0 {
        return unsupported(
            TrashUnsupported::DeletesImmediately,
            format!(
                "the {filesystem} network volume has no Trash: macOS deletes items there \
                 immediately"
            ),
        );
    }
    if flags & MNT_RDONLY != 0 {
        return unsupported(TrashUnsupported::ReadOnly, "the volume is read-only");
    }
    match filesystem {
        "apfs" | "hfs" | "msdos" | "exfat" => TrashSupport::Supported,
        other => unsupported(
            TrashUnsupported::Unqualified,
            format!("the Trash of {other} volumes is not established on macOS"),
        ),
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::path::Path;

    use super::{mac_volume, unsupported, SystemTrash};
    use crate::{TrashSupport, TrashUnsupported};

    pub(super) fn support(_trash: &SystemTrash, entry: &Path, _size_bytes: u64) -> TrashSupport {
        let Some(folder) = entry.parent() else {
            return unsupported(TrashUnsupported::Unqualified, "the entry has no folder");
        };
        match rustix::fs::statfs(folder) {
            Ok(stat) => {
                let filesystem: Vec<u8> = stat
                    .f_fstypename
                    .iter()
                    .map(|byte| byte.to_ne_bytes()[0])
                    .take_while(|byte| *byte != 0)
                    .collect();
                mac_volume(stat.f_flags, &String::from_utf8_lossy(&filesystem))
            }
            Err(error) => unsupported(
                TrashUnsupported::Unqualified,
                format!("the volume of {} cannot be inspected: {error}", folder.display()),
            ),
        }
    }

    pub(super) fn move_entry(_trash: &SystemTrash, entry: &Path) -> Result<(), String> {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        // NSFileManager moves the entry itself and fails where a volume has no
        // Trash; the Finder method could prompt or delete immediately instead.
        let mut context = trash::TrashContext::new();
        context.set_delete_method(DeleteMethod::NsFileManager);
        context.delete(entry).map_err(|error| error.to_string())
    }
}

// ── Linux: freedesktop.org Trash ──────────────────────────────────────────────

/// RFC 2396 escaping of an absolute path for a `.trashinfo` `Path=` key.
#[cfg(any(target_os = "linux", test))]
fn trashinfo_path(path: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut encoded = String::with_capacity(path.len());
    for byte in path {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'_' | b'.' | b'~') {
            encoded.push(char::from(*byte));
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

#[cfg(target_os = "linux")]
mod platform {
    use std::ffi::{OsStr, OsString};
    use std::fs;
    use std::io::Write as _;
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
    use std::path::{Path, PathBuf};

    use super::{trashinfo_path, unsupported, HeldEntry, HeldMove, SystemTrash};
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

    pub(super) fn move_entry(system: &SystemTrash, entry: &Path) -> Result<(), String> {
        place(system, entry, |source, files, stem, _info| {
            rustix::fs::renameat_with(
                rustix::fs::CWD,
                source,
                rustix::fs::CWD,
                files.join(stem),
                rustix::fs::RenameFlags::NOREPLACE,
            )
        })
    }

    /// [`OsTrash::move_held`](super::OsTrash::move_held).
    ///
    /// Design (put-back, content): no entry reaches the OS Trash before it is
    /// proven. The name is first renamed, relative to the held folder and
    /// with no-replace, to a hidden staging name in that same folder, so no
    /// one can open or save it by its name. The staged entry must then be the
    /// held file (same device and inode; the open handle keeps that inode from
    /// being reused) and hold the reviewed bytes ([`HeldEntry::unchanged`]:
    /// size, modification time and SHA-256 re-read through the handle). Only
    /// then is the Trash record written and the staged entry renamed into the
    /// Trash, where it must arrive as the held file with the bytes just
    /// proven. Anything else is renamed back to its original name, and that
    /// name must then hold the very entry that was moved aside. An entry that
    /// cannot be put back is `Stranded` at its exact path, logged, never
    /// reported as moved or kept.
    /// shortcut: a writer that already had the file open can still change it
    /// after the last check; a lease would close that, at the cost of a
    /// signal handler.
    pub(super) fn move_held(system: &SystemTrash, held: &HeldEntry<'_>) -> HeldMove {
        use rustix::fs::{fstat, openat, renameat_with, Mode, OFlags, RenameFlags};
        let Ok(own) = fstat(held.entry) else {
            return HeldMove::Refused("the held entry cannot be read".into());
        };
        let Some(staging) = stage(held) else {
            return HeldMove::Refused(format!("{} could not be set aside", held.path.display()));
        };
        let staged_at = held.path.with_file_name(&staging);
        let staged = id_at(held.folder, &staging);
        let proof = if staged == Some(id(&own)) {
            (held.unchanged)()
        } else {
            Err(format!("another entry had taken the place of {}", held.path.display()))
        };
        if let Err(detail) = proof {
            return put_back(held, held.folder, &staging, &staged_at, staged, &detail);
        }
        let Ok(proven) = fstat(held.entry) else {
            let detail = "the held entry cannot be read";
            return put_back(held, held.folder, &staging, &staged_at, staged, detail);
        };
        let mut outcome = None;
        let placed = place(system, held.path, |_, files, stem, info| {
            let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            let folder = openat(rustix::fs::CWD, files, flags, Mode::empty())?;
            let folder = fs::File::from(folder);
            renameat_with(held.folder, &staging, &folder, stem, RenameFlags::NOREPLACE)?;
            let now = fstat(held.entry).ok();
            let same_bytes = now.is_some_and(|now| {
                now.st_size == proven.st_size
                    && (now.st_mtime, now.st_mtime_nsec) == (proven.st_mtime, proven.st_mtime_nsec)
            });
            let trashed_at = files.join(stem);
            let arrived = id_at(&folder, stem);
            outcome = Some(if arrived == Some(id(&own)) && same_bytes {
                HeldMove::Moved
            } else {
                let detail = format!("{} changed as it was moved", held.path.display());
                let back = put_back(held, &folder, stem, &trashed_at, arrived, &detail);
                if matches!(back, HeldMove::PutBack(_)) {
                    let _ = fs::remove_file(info);
                }
                back
            });
            Ok(())
        });
        match (placed, outcome) {
            (Ok(()), Some(outcome)) => outcome,
            (Ok(()), None) => {
                put_back(held, held.folder, &staging, &staged_at, staged, "no Trash folder")
            }
            (Err(detail), _) => put_back(held, held.folder, &staging, &staged_at, staged, &detail),
        }
    }

    /// Device and inode of an open entry.
    #[allow(clippy::useless_conversion)]
    fn id(stat: &rustix::fs::Stat) -> (u64, u64) {
        (u64::from(stat.st_dev), u64::from(stat.st_ino))
    }

    /// Device and inode of `name` in `folder`, not following a link.
    fn id_at(folder: &fs::File, name: &OsStr) -> Option<(u64, u64)> {
        rustix::fs::statat(folder, name, rustix::fs::AtFlags::SYMLINK_NOFOLLOW)
            .ok()
            .map(|stat| id(&stat))
    }

    /// Rename the held name, with no-replace, to a fresh hidden name in the
    /// same folder.
    fn stage(held: &HeldEntry<'_>) -> Option<OsString> {
        use rustix::fs::{renameat_with, RenameFlags};
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        for attempt in 0_u32..16 {
            let mut name = OsString::from(".");
            name.push(held.name);
            name.push(format!(".platevault-{}-{nanos}-{attempt}", std::process::id()));
            match renameat_with(held.folder, held.name, held.folder, &name, RenameFlags::NOREPLACE)
            {
                Ok(()) => return Some(name),
                Err(rustix::io::Errno::EXIST) => {}
                Err(_) => return None,
            }
        }
        None
    }

    /// Rename `name` in `from` back to the held name, with no-replace, and
    /// prove that name now holds the entry `moved` that was set aside. An
    /// entry that cannot be put back stays at `at`, which is reported and
    /// logged.
    fn put_back(
        held: &HeldEntry<'_>,
        from: &fs::File,
        name: &OsStr,
        at: &Path,
        moved: Option<(u64, u64)>,
        why: &str,
    ) -> HeldMove {
        use rustix::fs::{renameat_with, RenameFlags};
        let returned = renameat_with(from, name, held.folder, held.name, RenameFlags::NOREPLACE);
        let proven = returned.is_ok() && moved.is_some() && id_at(held.folder, held.name) == moved;
        if proven {
            return HeldMove::PutBack(format!("{why}; it was put back"));
        }
        let (at, detail) = match returned {
            Err(error) => (
                at.to_path_buf(),
                format!("{why}; it could not be put back ({error}) and is at {}", at.display()),
            ),
            Ok(()) => (
                held.path.to_path_buf(),
                format!(
                    "{why}; the entry put back at {} is not the one set aside",
                    held.path.display()
                ),
            ),
        };
        tracing::error!(path = %at.display(), %detail, "leftover Trash left an entry away from its place");
        HeldMove::Stranded { at, detail }
    }

    /// Find the Trash on the entry's volume, write a fresh `.trashinfo`
    /// record, and `rename` the entry under a free name; the record is removed
    /// when the rename fails. `rename` gets the resolved source, the Trash's
    /// `files` folder, the free name and the record's path.
    fn place(
        system: &SystemTrash,
        entry: &Path,
        mut rename: impl FnMut(&Path, &Path, &OsStr, &Path) -> rustix::io::Result<()>,
    ) -> Result<(), String> {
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
            .format(time::macros::format_description!(
                "[year]-[month]-[day]T[hour]:[minute]:[second]"
            ))
            .map_err(|error| error.to_string())?;
        for attempt in 1_u32..=10_000 {
            let mut stem: OsString = name.clone();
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
            match rename(&source, &files, &stem, &info_path) {
                Ok(()) => {
                    let _ = sync_folder(&files);
                    let _ = sync_folder(source.parent().unwrap_or_else(|| Path::new("/")));
                    return Ok(());
                }
                Err(rustix::io::Errno::EXIST) => {
                    let _ = fs::remove_file(&info_path);
                }
                Err(error) => {
                    // Never copy and delete: a rename the volume refuses
                    // leaves the entry where it is.
                    let _ = fs::remove_file(&info_path);
                    return Err(format!(
                        "{} could not be moved to the Trash: {error}",
                        source.display()
                    ));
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
                        format!(
                            "the volume at {} has no Trash this user can create",
                            top.display()
                        ),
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
        let metadata = fs::symlink_metadata(folder)
            .map_err(|error| format!("{}: {error}", folder.display()))?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() || metadata.dev() != device {
            return Err(format!(
                "{} is not a Trash folder on the entry's volume",
                folder.display()
            ));
        }
        Ok(())
    }

    // Linux only: sync_all is a plain fsync here, which every file system the
    // freedesktop Trash lives on supports; only macOS F_FULLFSYNC needs
    // fs_pathsafe::sync's fallback.
    fn sync_folder(folder: &Path) -> std::io::Result<()> {
        fs::File::open(folder)?.sync_all()
    }
}

// ── Windows: Shell Recycle Bin ────────────────────────────────────────────────

/// What the native volume and registry queries report about a folder's Recycle Bin.
#[cfg(any(windows, test))]
#[derive(Clone, Debug, Default)]
struct RecycleBin {
    /// `GetDriveTypeW`: 2 removable, 3 fixed, 4 remote, 5 optical.
    drive_type: Option<u32>,
    /// Volume size in bytes.
    capacity: Option<u64>,
    /// Per-volume "remove files immediately when deleted".
    nuke_on_delete: Option<u32>,
    /// Per-volume Recycle Bin limit in MiB.
    max_capacity_mb: Option<u64>,
    /// `NoRecycleFiles` policy.
    no_recycle_files: Option<u32>,
}

/// Classify a Windows drive's Recycle Bin for an entry of `size_bytes`.
#[cfg(any(windows, test))]
fn windows_volume(bin: &RecycleBin, size_bytes: u64) -> TrashSupport {
    match bin.drive_type {
        Some(3) => {}
        Some(2) => {
            return unsupported(
                TrashUnsupported::DeletesImmediately,
                "removable drives have no Recycle Bin: Windows deletes items there immediately",
            );
        }
        Some(4) => {
            return unsupported(
                TrashUnsupported::DeletesImmediately,
                "network drives have no Recycle Bin: Windows deletes items there immediately",
            );
        }
        Some(5) => return unsupported(TrashUnsupported::ReadOnly, "the drive is read-only"),
        other => {
            return unsupported(
                TrashUnsupported::Unqualified,
                format!("the Recycle Bin of drive type {other:?} is not established"),
            );
        }
    }
    if bin.no_recycle_files == Some(1) {
        return unsupported(
            TrashUnsupported::DeletesImmediately,
            "a policy makes Windows delete files immediately instead of recycling them",
        );
    }
    if bin.nuke_on_delete == Some(1) {
        return unsupported(
            TrashUnsupported::DeletesImmediately,
            "this drive's Recycle Bin removes files immediately when deleted",
        );
    }
    // Without a configured limit the Recycle Bin holds at least 5% of the volume.
    let limit = bin
        .max_capacity_mb
        .map(|mib| mib.saturating_mul(1 << 20))
        .or_else(|| bin.capacity.map(|bytes| bytes / 20));
    match limit {
        Some(limit) if size_bytes <= limit => TrashSupport::Supported,
        Some(_) => unsupported(
            TrashUnsupported::DeletesImmediately,
            "the entry is larger than this drive's Recycle Bin holds: Windows would delete it \
             immediately",
        ),
        None => unsupported(TrashUnsupported::Unqualified, "the Recycle Bin size is unknown"),
    }
}

#[cfg(windows)]
mod platform {
    use std::io;
    use std::path::{Component, Path, PathBuf, Prefix};

    use super::{unsupported, windows_volume, RecycleBin, SystemTrash};
    use crate::{TrashSupport, TrashUnsupported};
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, REG_DWORD, REG_QWORD};
    use winreg::types::FromRegValue;
    use winreg::RegKey;

    const DRIVE_FIXED: u32 = 3;
    const RECYCLE_BIN_POLICY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\Explorer";
    const RECYCLE_BIN_VOLUME: &str =
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\BitBucket\Volume";

    pub(super) fn support(trash: &SystemTrash, entry: &Path, size_bytes: u64) -> TrashSupport {
        let Some(folder) = entry.parent() else {
            return unsupported(TrashUnsupported::Unqualified, "the entry has no folder");
        };
        let answer = {
            let mut bins = match trash.bins.lock() {
                Ok(bins) => bins,
                Err(poisoned) => poisoned.into_inner(),
            };
            bins.entry(folder.to_path_buf()).or_insert_with(|| query(folder)).clone()
        };
        match answer {
            // The volume checks rule out drives that delete immediately, but
            // nothing yet proves the Shell recycled an item rather than deleted
            // it (astro-plan-g33dq), so even a qualifying drive stays unqualified.
            Ok(bin) => match windows_volume(&bin, size_bytes) {
                TrashSupport::Supported => unsupported(
                    TrashUnsupported::Unqualified,
                    "the Recycle Bin is not qualified yet: PlateVault cannot prove an item \
                     was recycled rather than deleted",
                ),
                refusal => refusal,
            },
            Err(why) => unsupported(TrashUnsupported::Unqualified, why),
        }
    }

    pub(super) fn move_entry(_trash: &SystemTrash, entry: &Path) -> Result<(), String> {
        // No fallback: an unqualified Recycle Bin is never asked to move anything.
        Err(format!("{} stays in place: the Recycle Bin is not qualified yet", entry.display()))
    }

    pub(super) fn query(folder: &Path) -> Result<RecycleBin, String> {
        let path = std::path::absolute(folder)
            .map_err(|error| format!("could not resolve Recycle Bin path: {error}"))?;
        // The old query treated non-drive, non-UNC paths as remote.
        let Some(Component::Prefix(prefix)) = path.components().next() else {
            return Ok(RecycleBin { drive_type: Some(4), ..RecycleBin::default() });
        };
        match prefix.kind() {
            Prefix::UNC(..) | Prefix::VerbatimUNC(..) => {
                let root = unc_root(&path).expect("UNC prefix has a share root");
                let drive_type = fs_volume_windows::drive_type(&root)
                    .map_err(|error| format!("Recycle Bin drive type query {error}"))?;
                return Ok(RecycleBin { drive_type: Some(drive_type), ..RecycleBin::default() });
            }
            Prefix::Disk(_) | Prefix::VerbatimDisk(_) => {}
            _ => return Ok(RecycleBin { drive_type: Some(4), ..RecycleBin::default() }),
        }

        let volume = fs_volume_windows::volume(&path)
            .map_err(|error| format!("Recycle Bin volume query {error}"))?;
        let mut bin = RecycleBin { drive_type: Some(volume.drive_type), ..RecycleBin::default() };

        // Only a fixed drive can be supported. A drive without a local volume
        // name follows the old Win32_LogicalDisk fallback: it supplied a drive
        // type, but no capacity or per-volume Recycle Bin settings.
        if volume.drive_type != DRIVE_FIXED || volume.name.is_none() {
            return Ok(bin);
        }

        bin.capacity = Some(
            fs_volume_windows::capacity(&volume.root)
                .map_err(|error| format!("Recycle Bin capacity query {error}"))?,
        );

        let current_user = RegKey::predef(HKEY_CURRENT_USER);
        if let Some(guid) = volume.name.as_deref().and_then(volume_guid) {
            let key_path = format!(r"{RECYCLE_BIN_VOLUME}\{guid}");
            if let Some(key) = optional_subkey(&current_user, &key_path)
                .map_err(|error| format!("Recycle Bin volume policy query {error}"))?
            {
                bin.nuke_on_delete = optional_dword(&key, "NukeOnDelete")
                    .map_err(|error| format!("Recycle Bin NukeOnDelete query {error}"))?;
                bin.max_capacity_mb = optional_integer(&key, "MaxCapacity")
                    .map_err(|error| format!("Recycle Bin MaxCapacity query {error}"))?;
            }
        }

        for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
            let root = RegKey::predef(hive);
            let Some(key) = optional_subkey(&root, RECYCLE_BIN_POLICY)
                .map_err(|error| format!("Recycle Bin policy query {error}"))?
            else {
                continue;
            };
            if optional_dword(&key, "NoRecycleFiles")
                .map_err(|error| format!("Recycle Bin NoRecycleFiles query {error}"))?
                == Some(1)
            {
                bin.no_recycle_files = Some(1);
                break;
            }
        }

        Ok(bin)
    }

    pub(super) fn unc_root(path: &Path) -> Option<PathBuf> {
        let Some(Component::Prefix(prefix)) = path.components().next() else {
            return None;
        };
        let (server, share) = match prefix.kind() {
            Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => (server, share),
            _ => return None,
        };
        let mut root = std::ffi::OsString::from(r"\\");
        root.push(server);
        root.push("\\");
        root.push(share);
        root.push("\\");
        Some(PathBuf::from(root))
    }

    pub(super) fn volume_guid(name: &std::ffi::OsStr) -> Option<String> {
        let name = name.to_string_lossy();
        let guid = name.strip_prefix(r"\\?\Volume")?.strip_suffix('\\')?;
        (guid.starts_with('{') && guid.ends_with('}')).then(|| guid.to_owned())
    }

    fn optional_subkey(root: &RegKey, path: &str) -> io::Result<Option<RegKey>> {
        match root.open_subkey(path) {
            Ok(key) => Ok(Some(key)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn optional_dword(key: &RegKey, name: &str) -> io::Result<Option<u32>> {
        match key.get_value(name) {
            Ok(value) => Ok(Some(value)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn optional_integer(key: &RegKey, name: &str) -> io::Result<Option<u64>> {
        let value = match key.get_raw_value(name) {
            Ok(value) => value,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        match value.vtype {
            REG_DWORD => u32::from_reg_value(&value).map(u64::from).map(Some),
            REG_QWORD => u64::from_reg_value(&value).map(Some),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unsupported registry value type {:?}", value.vtype),
            )),
        }
    }
}

// ── Other platforms ───────────────────────────────────────────────────────────
#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
mod platform {
    use std::path::Path;

    use super::{unsupported, SystemTrash};
    use crate::{TrashSupport, TrashUnsupported};

    pub(super) fn support(_trash: &SystemTrash, _entry: &Path, _size_bytes: u64) -> TrashSupport {
        unsupported(TrashUnsupported::NoTrash, "no OS Trash adapter exists for this platform")
    }

    pub(super) fn move_entry(_trash: &SystemTrash, _entry: &Path) -> Result<(), String> {
        Err("no OS Trash adapter exists for this platform".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn windows_recycle_bin_query_refuses_non_drive_device_paths() {
        for path in [
            Path::new(r"\\.\C:\x"),
            Path::new(r"\\?\Volume{00000000-0000-0000-0000-000000000000}\x"),
        ] {
            let bin = super::platform::query(path).unwrap();
            assert_eq!(bin.drive_type, Some(4), "{path:?}");
            assert_eq!(
                reason(&windows_volume(&bin, 1)),
                Some(TrashUnsupported::DeletesImmediately),
                "{path:?}"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_unc_root_extracts_plain_and_verbatim_shares_only() {
        assert_eq!(
            super::platform::unc_root(Path::new(r"\\s\sh\x")),
            Some(std::path::PathBuf::from(r"\\s\sh\")),
        );
        assert_eq!(
            super::platform::unc_root(Path::new(r"\\?\UNC\s\sh\x")),
            Some(std::path::PathBuf::from(r"\\s\sh\")),
        );
        assert_eq!(super::platform::unc_root(Path::new(r"C:\x")), None);
        assert_eq!(super::platform::unc_root(Path::new(r"\\.\C:\x")), None);
    }

    #[cfg(windows)]
    #[test]
    fn windows_volume_guid_extracts_registry_subkey() {
        use std::ffi::OsStr;

        assert_eq!(
            super::platform::volume_guid(OsStr::new(
                r"\\?\Volume{12345678-1234-1234-1234-123456789abc}\",
            )),
            Some("{12345678-1234-1234-1234-123456789abc}".into()),
        );
        assert_eq!(super::platform::volume_guid(OsStr::new(r"C:\")), None);
    }

    #[cfg(windows)]
    #[test]
    fn windows_recycle_bin_query_reads_fixed_drive_capacity() {
        let temp = tempfile::tempdir().unwrap();
        let volume = fs_volume_windows::volume(temp.path()).unwrap();
        let bin = super::platform::query(temp.path()).unwrap();
        assert_eq!(volume.drive_type, 3, "{volume:?}");
        assert!(volume.name.is_some(), "{volume:?}");
        assert_eq!(bin.drive_type, Some(3));
        assert!(bin.capacity.is_some_and(|capacity| capacity > 0));
    }

    fn reason(support: &TrashSupport) -> Option<TrashUnsupported> {
        match support {
            TrashSupport::Supported => None,
            TrashSupport::Unsupported { reason, .. } => Some(*reason),
        }
    }

    #[test]
    fn macos_network_volumes_delete_immediately_so_they_are_unsupported() {
        for filesystem in ["smbfs", "afpfs", "nfs", "webdav"] {
            assert_eq!(
                reason(&mac_volume(0, filesystem)),
                Some(TrashUnsupported::DeletesImmediately),
                "{filesystem}"
            );
        }
        assert_eq!(reason(&mac_volume(MNT_LOCAL, "apfs")), None);
        assert_eq!(reason(&mac_volume(MNT_LOCAL, "exfat")), None);
        assert_eq!(
            reason(&mac_volume(MNT_LOCAL | MNT_RDONLY, "apfs")),
            Some(TrashUnsupported::ReadOnly)
        );
        assert_eq!(reason(&mac_volume(MNT_LOCAL, "ntfs")), Some(TrashUnsupported::Unqualified));
    }

    #[test]
    fn windows_drives_that_delete_immediately_are_unsupported() {
        let fixed =
            RecycleBin { drive_type: Some(3), capacity: Some(100 << 30), ..RecycleBin::default() };
        assert_eq!(reason(&windows_volume(&fixed, 60 << 20)), None);
        for drive_type in [2, 4] {
            let bin = RecycleBin { drive_type: Some(drive_type), ..fixed.clone() };
            assert_eq!(
                reason(&windows_volume(&bin, 1)),
                Some(TrashUnsupported::DeletesImmediately),
                "drive type {drive_type}"
            );
        }
        let nuke = RecycleBin { nuke_on_delete: Some(1), ..fixed };
        assert_eq!(reason(&windows_volume(&nuke, 1)), Some(TrashUnsupported::DeletesImmediately));
        let policy = RecycleBin { no_recycle_files: Some(1), ..fixed };
        assert_eq!(reason(&windows_volume(&policy, 1)), Some(TrashUnsupported::DeletesImmediately));
        let small = RecycleBin { max_capacity_mb: Some(10), ..fixed };
        assert_eq!(
            reason(&windows_volume(&small, 11 << 20)),
            Some(TrashUnsupported::DeletesImmediately)
        );
        assert_eq!(reason(&windows_volume(&small, 10 << 20)), None);
        let unknown = RecycleBin { drive_type: None, ..fixed };
        assert_eq!(reason(&windows_volume(&unknown, 1)), Some(TrashUnsupported::Unqualified));
    }

    #[test]
    fn trashinfo_paths_escape_reserved_bytes() {
        assert_eq!(trashinfo_path(b"/data/M 31/a%b.fits"), "/data/M%2031/a%25b.fits");
        assert_eq!(trashinfo_path(&[b'/', 0xff]), "/%FF");
    }

    /// A missing home Trash, with the data home above it, is created
    /// owner-only on the first move instead of refusing the move.
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_missing_home_trash_is_created_owner_only() {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let data_home = root.join("home/.local/share");
        let entry = root.join("light_001.fits");
        std::fs::write(&entry, b"frame").unwrap();
        let trash = SystemTrash::with_data_home(data_home.clone());

        assert_eq!(reason(&trash.support(&entry, 5)), None);
        trash.move_to_trash(&entry).unwrap();

        let home = data_home.join("Trash");
        for folder in [data_home, home.clone(), home.join("files"), home.join("info")] {
            let mode = std::fs::metadata(&folder).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "{}", folder.display());
        }
        assert!(std::fs::symlink_metadata(&entry).is_err(), "the entry left its folder");
        assert_eq!(std::fs::read(home.join("files/light_001.fits")).unwrap(), b"frame");
        let record = std::fs::read_to_string(home.join("info/light_001.fits.trashinfo")).unwrap();
        let path = trashinfo_path(entry.as_os_str().as_bytes());
        assert!(record.starts_with(&format!("[Trash Info]\nPath={path}\n")), "{record}");
    }

    /// Entries in `folder`, or none when it does not exist.
    #[cfg(target_os = "linux")]
    fn listed(folder: &std::path::Path) -> Vec<std::ffi::OsString> {
        std::fs::read_dir(folder)
            .map(|entries| entries.map(|entry| entry.unwrap().file_name()).collect())
            .unwrap_or_default()
    }

    /// STO-FR-12: another entry that takes the held file's name is set aside
    /// in its own folder, never moved into the Trash, and put back.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_held_move_puts_back_an_entry_that_took_the_files_place() {
        let temp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let folder = root.join("masters");
        std::fs::create_dir(&folder).unwrap();
        let entry = folder.join("MasterFlat.fits");
        std::fs::write(&entry, b"master").unwrap();
        let held_folder = std::fs::File::open(&folder).unwrap();
        let held_entry = std::fs::File::open(&entry).unwrap();
        // The user's own file now has the name, with the same bytes.
        std::fs::rename(&entry, folder.join("moved-away.fits")).unwrap();
        std::fs::write(&entry, b"master").unwrap();
        let trash = SystemTrash::with_data_home(root.join("data"));
        let unchanged = || Ok(());
        let held = HeldEntry {
            folder: &held_folder,
            name: entry.file_name().unwrap(),
            entry: &held_entry,
            path: &entry,
            unchanged: &unchanged,
        };
        let outcome = trash.move_held(&held);
        assert!(matches!(outcome, HeldMove::PutBack(_)), "{outcome:?}");
        assert_eq!(std::fs::read(&entry).unwrap(), b"master", "the user's file is back");
        let files = root.join("data/Trash/files");
        assert!(listed(&files).is_empty(), "nothing entered the Trash");
        assert!(listed(&root.join("data/Trash/info")).is_empty(), "no record");
        assert_eq!(listed(&folder).len(), 2, "no staging name is left");

        // Unswapped, the held file itself moves.
        std::fs::remove_file(&entry).unwrap();
        std::fs::rename(folder.join("moved-away.fits"), &entry).unwrap();
        assert_eq!(trash.move_held(&held), HeldMove::Moved);
        assert!(std::fs::symlink_metadata(&entry).is_err());
        assert_eq!(std::fs::read(files.join("MasterFlat.fits")).unwrap(), b"master");
    }

    /// STO-FR-12: an entry whose proof fails and whose name is taken by then
    /// is never left in the Trash: it stays set aside in its own folder and
    /// the outcome names that exact place.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_held_move_that_cannot_put_back_names_where_the_file_is() {
        let temp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let folder = root.join("masters");
        std::fs::create_dir(&folder).unwrap();
        let entry = folder.join("MasterFlat.fits");
        std::fs::write(&entry, b"master").unwrap();
        let held_folder = std::fs::File::open(&folder).unwrap();
        let held_entry = std::fs::File::open(&entry).unwrap();
        let trash = SystemTrash::with_data_home(root.join("data"));
        // While the file is set aside, its bytes fail their proof and a new
        // file is saved under its name.
        let unchanged = || {
            std::fs::write(&entry, b"new file").unwrap();
            Err("changed since its review".to_owned())
        };
        let held = HeldEntry {
            folder: &held_folder,
            name: entry.file_name().unwrap(),
            entry: &held_entry,
            path: &entry,
            unchanged: &unchanged,
        };
        let HeldMove::Stranded { at, .. } = trash.move_held(&held) else {
            panic!("the file cannot go back to a taken name");
        };
        assert_eq!(at.parent(), Some(folder.as_path()), "set aside in its own folder");
        assert_eq!(std::fs::read(&at).unwrap(), b"master", "the file is at the named place");
        assert_eq!(std::fs::read(&entry).unwrap(), b"new file");
        assert!(listed(&root.join("data/Trash/files")).is_empty(), "nothing entered the Trash");
    }

    /// STO-FR-04/12: a file saved in place after its review keeps its device
    /// and inode but not its bytes; it is not moved and stays at its name.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_file_changed_in_place_after_review_is_not_trashed() {
        use std::io::Write as _;
        use std::os::unix::fs::MetadataExt as _;
        struct SavesFirst(SystemTrash, std::path::PathBuf);
        impl OsTrash for SavesFirst {
            fn support(&self, entry: &Path, size_bytes: u64) -> TrashSupport {
                self.0.support(entry, size_bytes)
            }
            fn move_to_trash(&self, entry: &Path) -> Result<(), String> {
                self.0.move_to_trash(entry)
            }
            fn move_held(&self, held: &HeldEntry<'_>) -> HeldMove {
                let mut file = std::fs::OpenOptions::new().write(true).open(&self.1).unwrap();
                file.write_all(b"MASTER").unwrap();
                file.sync_all().unwrap();
                self.0.move_held(held)
            }
        }
        let temp = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(temp.path()).unwrap();
        let root = base.join("Calibration");
        std::fs::create_dir_all(root.join("masters")).unwrap();
        let entry = root.join("masters/MasterFlat.fits");
        std::fs::write(&entry, b"master").unwrap();
        let registered = crate::inventory::observe_root_identity(&root).unwrap();
        if !registered.volume.file_ids_stable {
            eprintln!("skipped: {} keeps no stable file IDs", registered.volume.filesystem);
            return;
        }
        let evidence = super::super::observe_source(&root, &entry).unwrap();
        let inode = std::fs::metadata(&entry).unwrap().ino();
        let trash = SavesFirst(SystemTrash::with_data_home(base.join("data")), entry.clone());

        let retired = retire_held(&trash, &evidence, &registered, &[]);
        assert!(matches!(retired, HeldRetirement::Kept(_)), "{retired:?}");
        assert_eq!(std::fs::read(&entry).unwrap(), b"MASTER", "the saved file stays");
        assert_eq!(std::fs::metadata(&entry).unwrap().ino(), inode, "at its own name");
        assert!(listed(&base.join("data/Trash/files")).is_empty(), "nothing entered the Trash");
        assert_eq!(listed(&root.join("masters")).len(), 1, "no staging name is left");
    }

    /// STO-FR-12: a different real folder put at the registered root's path,
    /// holding the very same file, is not the registered root: nothing moves.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_held_move_refuses_another_folder_at_the_roots_path() {
        let temp = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(temp.path()).unwrap();
        let root = base.join("Calibration");
        std::fs::create_dir_all(root.join("masters")).unwrap();
        let entry = root.join("masters/MasterFlat.fits");
        std::fs::write(&entry, b"master").unwrap();
        let registered = crate::inventory::observe_root_identity(&root).unwrap();
        if !registered.volume.file_ids_stable {
            eprintln!("skipped: {} keeps no stable file IDs", registered.volume.filesystem);
            return;
        }
        let evidence = super::super::observe_source(&root, &entry).unwrap();
        std::fs::rename(&root, base.join("Calibration.old")).unwrap();
        std::fs::create_dir_all(root.join("masters")).unwrap();
        std::fs::hard_link(base.join("Calibration.old/masters/MasterFlat.fits"), &entry).unwrap();
        let trash = SystemTrash::with_data_home(base.join("data"));

        let retired = retire_held(&trash, &evidence, &registered, &[]);
        assert!(matches!(retired, HeldRetirement::Kept(_)), "refused");
        assert!(entry.exists() && base.join("Calibration.old/masters/MasterFlat.fits").exists());
        let files = base.join("data/Trash/files");
        assert!(std::fs::read_dir(&files).map_or(true, |mut listed| listed.next().is_none()));
    }
}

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
    /// Move the entry itself, never a link's target, to the OS Trash, and
    /// only while it is the reviewed entry: `reviewed` says whether the entry
    /// at a path is. The adapter checks the entry it actually moved, at its
    /// place in the Trash, and when that is not the reviewed entry (another
    /// entry took the path after the last check) it puts it back and refuses.
    ///
    /// # Errors
    /// The OS refusal or an entry that is not the reviewed one, with the
    /// entry then in place; or [`MoveRefused::NotPutBack`] when an entry that
    /// was not the reviewed one left the path and could not be returned.
    fn move_to_trash(
        &self,
        entry: &Path,
        reviewed: &dyn Fn(&Path) -> bool,
    ) -> Result<(), MoveRefused>;
}

/// Why the OS Trash did not take the reviewed entry.
#[derive(Debug)]
pub enum MoveRefused {
    /// Nothing is out of place: the entry, or an entry that took its path
    /// and was put back, is at the path.
    Refused(String),
    /// The volume has no rename that never replaces an entry, so nothing
    /// was moved: the entry is at the path.
    Unsupported(String),
    /// An entry that was not the reviewed one left the path and could not
    /// be put back; it is at `at`.
    NotPutBack { at: std::path::PathBuf, detail: String },
}

impl From<String> for MoveRefused {
    fn from(detail: String) -> Self {
        Self::Refused(detail)
    }
}

impl From<&str> for MoveRefused {
    fn from(detail: &str) -> Self {
        Self::Refused(detail.to_owned())
    }
}

impl std::fmt::Display for MoveRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(detail) | Self::Unsupported(detail) | Self::NotPutBack { detail, .. } => {
                f.write_str(detail)
            }
        }
    }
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
    /// Test-only: before each rename the adapter makes, may act on the
    /// files or answer an error instead of renaming.
    #[cfg(all(test, target_os = "linux"))]
    fault: Option<RenameFault>,
}

#[cfg(all(test, target_os = "linux"))]
type RenameFault = Box<dyn Fn(&Path, &Path) -> Option<rustix::io::Errno> + Send + Sync>;

impl SystemTrash {
    /// The host Trash with its freedesktop home Trash under `data_home`
    /// instead of the user's, which a test or sandbox must leave untouched.
    #[cfg(target_os = "linux")]
    #[must_use]
    pub fn with_data_home(data_home: std::path::PathBuf) -> Self {
        Self {
            data_home: Some(data_home),
            #[cfg(test)]
            fault: None,
        }
    }

    /// Rename `from` to `to`, never over another entry, after the fault.
    #[cfg(all(test, target_os = "linux"))]
    fn rename(&self, from: &Path, to: &Path) -> rustix::io::Result<()> {
        if let Some(errno) = self.fault.as_ref().and_then(|fault| fault(from, to)) {
            return Err(errno);
        }
        rename_noreplace(from, to)
    }
}

impl OsTrash for SystemTrash {
    fn support(&self, entry: &Path, size_bytes: u64) -> TrashSupport {
        platform::support(self, entry, size_bytes)
    }

    fn move_to_trash(
        &self,
        entry: &Path,
        reviewed: &dyn Fn(&Path) -> bool,
    ) -> Result<(), MoveRefused> {
        platform::move_entry(self, entry, reviewed)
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
    /// An entry that was not the reviewed one could not be put back; the
    /// reason's detail names where it is. Its operation stops here.
    NotPutBack(ItemReason),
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
    // The adapter re-checks identity on the entry it moves, so an entry that
    // took the path after the check above is put back, never trashed.
    let swapped = std::cell::Cell::new(false);
    let reviewed = |at: &Path| {
        let holds = super::reviewed_at(source, at);
        swapped.set(swapped.get() || !holds);
        holds
    };
    let refused = match trash.move_to_trash(&path, &reviewed) {
        Ok(()) => None,
        Err(MoveRefused::NotPutBack { at, .. }) => {
            return Retirement::NotPutBack(
                ItemReason::new(ReasonCode::PutBackFailed, at.display().to_string())
                    .now_at(crate::NativePath::from_path(&at)),
            );
        }
        Err(MoveRefused::Unsupported(detail)) => {
            return Retirement::Unsupported(ItemReason::new(
                ReasonCode::TrashUnsupported,
                format!("{detail}; {} stays in place", path.display()),
            ));
        }
        Err(MoveRefused::Refused(refusal)) => Some(refusal),
    };
    let gone = matches!(
        std::fs::symlink_metadata(&path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound
    );
    match (refused, gone) {
        (None, true) => Retirement::Moved,
        (Some(refusal), false) if swapped.get() => {
            Retirement::Blocked(ItemReason::new(ReasonCode::SourceDrift, refusal))
        }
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

fn unsupported(reason: TrashUnsupported, detail: impl Into<String>) -> TrashSupport {
    TrashSupport::Unsupported { reason, detail: detail.into() }
}

/// Rename `from` to `to` without ever replacing an entry at `to`, by a
/// no-replace rename only. A volume without one answers an error that
/// `noreplace_unsupported` names; nothing is linked, copied or unlinked.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn rename_noreplace(from: &Path, to: &Path) -> rustix::io::Result<()> {
    use rustix::fs::CWD;
    rustix::fs::renameat_with(CWD, from, CWD, to, rustix::fs::RenameFlags::NOREPLACE)
}

/// Whether a no-replace rename failed because the volume or kernel has none.
#[cfg(target_os = "linux")]
fn noreplace_unsupported(error: rustix::io::Errno) -> bool {
    use rustix::io::Errno;
    matches!(error, Errno::INVAL | Errno::NOSYS | Errno::NOTSUP)
}

/// Return an entry that left `entry` from `moved`, never over another
/// entry: to `entry`, else to a free name beside it. `Err` names where the
/// entry is (that free name, or still `moved`) and why it is not at `entry`.
#[cfg(target_os = "macos")]
fn return_entry(
    rename: &dyn Fn(&Path, &Path) -> rustix::io::Result<()>,
    moved: &Path,
    entry: &Path,
) -> Result<(), (std::path::PathBuf, String)> {
    let first = match rename(moved, entry) {
        Ok(()) => return Ok(()),
        Err(error) => error,
    };
    let (Some(folder), Some(name)) = (entry.parent(), entry.file_name()) else {
        return Err((moved.to_path_buf(), first.to_string()));
    };
    for attempt in 1_u32..=1_000 {
        let mut free = name.to_owned();
        free.push(format!(".platevault-returned-{attempt}"));
        let free = folder.join(free);
        match rename(moved, &free) {
            Ok(()) => return Err((free, first.to_string())),
            Err(rustix::io::Errno::EXIST) => {}
            Err(error) => return Err((moved.to_path_buf(), format!("{first}; {error}"))),
        }
    }
    Err((moved.to_path_buf(), format!("{first}; no free name beside it")))
}

/// Return an entry that was not the reviewed one from `moved` to `entry`,
/// or beside it, never over another entry, and refuse the move: as put
/// back, or as not put back and where it now is.
#[cfg(target_os = "macos")]
fn put_back(
    rename: &dyn Fn(&Path, &Path) -> rustix::io::Result<()>,
    moved: &Path,
    entry: &Path,
) -> MoveRefused {
    match return_entry(rename, moved, entry) {
        Ok(()) => MoveRefused::Refused(format!(
            "another entry took {} before it moved; it was put back",
            entry.display()
        )),
        Err((at, error)) => MoveRefused::NotPutBack {
            detail: format!(
                "another entry took {} before it moved; it could not be put back ({error}) and \
                 is at {}",
                entry.display(),
                at.display()
            ),
            at,
        },
    }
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

    pub(super) fn move_entry(
        _trash: &SystemTrash,
        entry: &Path,
        reviewed: &dyn Fn(&Path) -> bool,
    ) -> Result<(), super::MoveRefused> {
        use objc2_foundation::{NSFileManager, NSString, NSURL};
        // APFS and HFS+ names are UTF-8; any other name is refused, not guessed.
        let text =
            entry.to_str().ok_or_else(|| format!("{} is not a UTF-8 path", entry.display()))?;
        if !reviewed(entry) {
            return Err(format!("{} is not the reviewed entry", entry.display()).into());
        }
        // NSFileManager moves the entry itself and fails where a volume has no
        // Trash; the Finder method could prompt or delete immediately instead.
        let url = NSURL::fileURLWithPath(&NSString::from_str(text));
        let mut resulting = None;
        NSFileManager::defaultManager()
            .trashItemAtURL_resultingItemURL_error(&url, Some(&mut resulting))
            .map_err(|error| error.to_string())?;
        let moved = resulting
            .and_then(|url| url.path())
            .map(|path| std::path::PathBuf::from(path.to_string()))
            .ok_or_else(|| format!("the OS Trash did not say where {} went", entry.display()))?;
        // The move is by path: check the entry it took, and put back one that
        // took the path after the check above. NSFileManager can only trash
        // a path, and a staged name would be the one Finder's Put Back
        // restores, so here the check before the move cannot cover the move
        // itself.
        if reviewed(&moved) {
            return Ok(());
        }
        Err(super::put_back(&super::rename_noreplace, &moved, entry))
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
            .format(time::macros::format_description!(
                "[year]-[month]-[day]T[hour]:[minute]:[second]"
            ))
            .map_err(|error| error.to_string())?;
        // Identity is proven outside the Trash: the entry is renamed to a
        // private name in its own folder and the entry staged there is
        // checked, so only the reviewed entry enters the Trash. An entry that
        // fails the check never enters it: it goes back to its path, or stays
        // under the staged name in its own folder.
        #[cfg(test)]
        let rename = |from: &Path, to: &Path| system.rename(from, to);
        #[cfg(not(test))]
        let rename = super::rename_noreplace;
        let staged = stage(&rename, &source)?;
        if !reviewed(&staged) {
            let why = format!("another entry took {} before it moved", source.display());
            let back = unstage(&rename, &staged, &source, &why, format!("{why}; it was put back"));
            let _ = sync_folder(folder_of(&source));
            return Err(back);
        }
        let outcome = match into_trash(&rename, &staged, &files, &info, &name, &encoded, &date) {
            Ok((destination, info_path)) => {
                // The rename out of the stage is by path too: an entry that
                // took the staged name after its check goes straight back to
                // the staged name, which this move has just left, never to a
                // name the move did not hold.
                if reviewed(&destination) {
                    Ok(())
                } else {
                    let why = format!(
                        "another entry took the staged name of {} before it entered the Trash",
                        source.display()
                    );
                    match rename(&destination, &staged) {
                        Ok(()) => {
                            let _ = fs::remove_file(&info_path);
                            Err(unstage(
                                &rename,
                                &staged,
                                &source,
                                &why,
                                format!("{why}; it was put back"),
                            ))
                        }
                        // shortcut: only a second program racing the same
                        // private, just-vacated name reaches this; its record
                        // stays so the Trash can restore it.
                        Err(error) => Err(super::MoveRefused::NotPutBack {
                            detail: format!(
                                "{why}; it could not leave the Trash ({error}) and is at {}",
                                destination.display()
                            ),
                            at: destination,
                        }),
                    }
                }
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

    /// Rename `source` to a free private name in its own folder, never over
    /// another entry, and return that name. The name is visible, so a
    /// notice that names it points at a file the user can find.
    fn stage(rename: &Rename<'_>, source: &Path) -> Result<PathBuf, super::MoveRefused> {
        let name = source.file_name().ok_or("the entry has no name")?;
        for attempt in 0_u32..1_000 {
            let mut staged = name.to_owned();
            staged.push(format!(".platevault-trash-{}-{attempt}", std::process::id()));
            let staged = folder_of(source).join(staged);
            match rename(source, &staged) {
                Ok(()) => return Ok(staged),
                Err(rustix::io::Errno::EXIST) => {}
                // Never link, copy or delete instead: a volume without a
                // no-replace rename refuses the move.
                Err(error) if super::noreplace_unsupported(error) => {
                    return Err(super::MoveRefused::Unsupported(format!(
                        "the volume of {} has no rename that never replaces an entry ({error})",
                        source.display()
                    )));
                }
                Err(error) => {
                    return Err(format!(
                        "{} could not be moved to the Trash: {error}",
                        source.display()
                    )
                    .into());
                }
            }
        }
        Err(format!("no free name beside {}", source.display()).into())
    }

    /// A rename that never replaces an entry.
    type Rename<'a> = dyn Fn(&Path, &Path) -> rustix::io::Result<()> + 'a;

    /// Return the staged entry to `source`, never over another entry, and
    /// refuse the move: `returned` when it is back; otherwise it stays
    /// under the staged name in its own folder, never in the Trash, and the
    /// refusal names that name.
    fn unstage(
        rename: &Rename<'_>,
        staged: &Path,
        source: &Path,
        why: &str,
        returned: String,
    ) -> super::MoveRefused {
        match rename(staged, source) {
            Ok(()) => super::MoveRefused::Refused(returned),
            Err(error) => super::MoveRefused::NotPutBack {
                detail: format!(
                    "{why}; it could not be returned to {} ({error}) and is at {}",
                    source.display(),
                    staged.display()
                ),
                at: staged.to_path_buf(),
            },
        }
    }

    /// Move the staged entry into `files` under a free name with its
    /// `.trashinfo` record for `encoded`, the original path; return both.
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

    pub(super) fn move_entry(
        _trash: &SystemTrash,
        entry: &Path,
        _reviewed: &dyn Fn(&Path) -> bool,
    ) -> Result<(), super::MoveRefused> {
        // No fallback: an unqualified Recycle Bin is never asked to move anything.
        Err(format!("{} stays in place: the Recycle Bin is not qualified yet", entry.display())
            .into())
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

    pub(super) fn move_entry(
        _trash: &SystemTrash,
        _entry: &Path,
        _reviewed: &dyn Fn(&Path) -> bool,
    ) -> Result<(), super::MoveRefused> {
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
        trash.move_to_trash(&entry, &|_| true).unwrap();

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

    /// A reviewed frame and a same-sized stranger that can take its path.
    #[cfg(target_os = "linux")]
    fn swap_fixture() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf, EntryEvidence)
    {
        let temp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let entry = root.join("light_001.fits");
        std::fs::write(&entry, b"frame").unwrap();
        let reviewed = super::super::observe(&entry, None).unwrap();
        let stranger = root.join("stranger.fits");
        std::fs::write(&stranger, b"other").unwrap();
        (temp, entry, stranger, reviewed)
    }

    #[cfg(target_os = "linux")]
    fn trashed(root: &Path) -> Vec<std::ffi::OsString> {
        std::fs::read_dir(root.join("share/Trash/files"))
            .map(|dir| dir.map(|item| item.unwrap().file_name()).collect())
            .unwrap_or_default()
    }

    /// The Trash folder's entries, and every entry beside `entry`.
    #[cfg(target_os = "linux")]
    fn beside(entry: &Path) -> Vec<std::ffi::OsString> {
        let mut names: Vec<_> = std::fs::read_dir(entry.parent().unwrap())
            .unwrap()
            .map(|item| item.unwrap().file_name())
            .filter(|name| name != "share")
            .collect();
        names.sort();
        names
    }

    /// An entry that took the path before the move is staged beside it,
    /// found not to be the reviewed one there and put back: it never enters
    /// the Trash, and nothing is left under the staged name.
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_move_checks_the_entry_before_it_enters_the_trash() {
        let (temp, entry, stranger, source) = swap_fixture();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let trash = SystemTrash::with_data_home(root.join("share"));
        std::fs::rename(&stranger, &entry).unwrap();
        let reviewed = |at: &Path| super::super::reviewed_at(&source, at);

        let refusal = trash.move_to_trash(&entry, &reviewed).unwrap_err();

        assert!(matches!(refusal, MoveRefused::Refused(_)), "{refusal}");
        assert!(refusal.to_string().contains("put back"), "{refusal}");
        assert_eq!(std::fs::read(&entry).unwrap(), b"other", "the stranger is back at its path");
        assert_eq!(beside(&entry), ["light_001.fits"]);
        assert!(trashed(&root).is_empty(), "{:?}", trashed(&root));
        assert_eq!(std::fs::read_dir(root.join("share/Trash/info")).unwrap().count(), 0);
    }

    /// An entry that takes the staged name after its check still is checked
    /// in the Trash, put back and the move refused, with no Trash record left.
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_move_puts_back_an_entry_that_took_the_staged_name() {
        let (temp, entry, stranger, source) = swap_fixture();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let trash = SystemTrash::with_data_home(root.join("share"));
        let aside = root.join("aside.fits");
        let checks = std::cell::Cell::new(0);
        let reviewed = |at: &Path| {
            let holds = super::super::reviewed_at(&source, at);
            if checks.replace(checks.get() + 1) == 0 {
                // The staged check passes; another program then swaps it.
                std::fs::rename(at, &aside).unwrap();
                std::fs::rename(&stranger, at).unwrap();
            }
            holds
        };

        let refusal = trash.move_to_trash(&entry, &reviewed).unwrap_err();

        assert!(matches!(refusal, MoveRefused::Refused(_)), "{refusal}");
        assert_eq!(std::fs::read(&entry).unwrap(), b"other", "the stranger is back at the path");
        assert_eq!(std::fs::read(&aside).unwrap(), b"frame");
        assert!(trashed(&root).is_empty(), "{:?}", trashed(&root));
        assert_eq!(std::fs::read_dir(root.join("share/Trash/info")).unwrap().count(), 0);
    }

    /// An entry that took the path and cannot be put back, because yet
    /// another entry took the path meanwhile, is named where it is: beside
    /// the path, never in the Trash, and never reported as put back.
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_move_names_an_entry_it_could_not_put_back() {
        let (temp, entry, stranger, source) = swap_fixture();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let trash = SystemTrash::with_data_home(root.join("share"));
        std::fs::rename(&stranger, &entry).unwrap();
        let reviewed = |at: &Path| {
            let holds = super::super::reviewed_at(&source, at);
            if !holds {
                std::fs::write(&entry, b"third").unwrap();
            }
            holds
        };

        let refusal = trash.move_to_trash(&entry, &reviewed).unwrap_err();

        let MoveRefused::NotPutBack { at, .. } = refusal else {
            panic!("the entry was not put back: {refusal}");
        };
        assert_eq!(at.parent(), Some(root.as_path()), "{}", at.display());
        assert_eq!(std::fs::read(&at).unwrap(), b"other");
        assert_eq!(std::fs::read(&entry).unwrap(), b"third");
        assert!(trashed(&root).is_empty(), "{:?}", trashed(&root));
    }

    /// An entry that takes the path after the check moves nothing of its
    /// own into the Trash: the check holds the reviewed entry aside, so the
    /// reviewed one is trashed and the newcomer stays at the path, never
    /// left in the Trash for an empty to delete.
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_move_never_leaves_an_unchosen_entry_in_the_trash() {
        let (temp, entry, stranger, source) = swap_fixture();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let trash = SystemTrash::with_data_home(root.join("share"));
        let in_trash = std::cell::Cell::new(false);
        let checks = std::cell::Cell::new(0);
        let reviewed = |at: &Path| {
            in_trash.set(in_trash.get() || at.starts_with(root.join("share")) && checks.get() == 0);
            let holds = super::super::reviewed_at(&source, at);
            if checks.replace(checks.get() + 1) == 0 {
                // Another program takes the path right after the check.
                std::fs::rename(&stranger, &entry).unwrap();
            }
            holds
        };

        trash.move_to_trash(&entry, &reviewed).unwrap();

        assert!(!in_trash.get(), "the first check ran inside the Trash");
        assert_eq!(std::fs::read(&entry).unwrap(), b"other", "the newcomer stays at the path");
        let [name] = trashed(&root).try_into().unwrap();
        assert_eq!(std::fs::read(root.join("share/Trash/files").join(name)).unwrap(), b"frame");
    }

    /// A trash that lets another entry take the path between retire's
    /// checks and its own move, and with `occupy` a third entry take the
    /// path once the adapter finds the stranger, so it cannot go back.
    #[cfg(target_os = "linux")]
    struct SwappedFirst {
        inner: SystemTrash,
        stranger: std::path::PathBuf,
        occupy: bool,
    }

    #[cfg(target_os = "linux")]
    impl OsTrash for SwappedFirst {
        fn support(&self, entry: &Path, size_bytes: u64) -> TrashSupport {
            self.inner.support(entry, size_bytes)
        }

        fn move_to_trash(
            &self,
            entry: &Path,
            reviewed: &dyn Fn(&Path) -> bool,
        ) -> Result<(), MoveRefused> {
            std::fs::rename(&self.stranger, entry).unwrap();
            let occupying = |at: &Path| {
                let holds = reviewed(at);
                if !holds && self.occupy {
                    std::fs::write(entry, b"third").unwrap();
                }
                holds
            };
            self.inner.move_to_trash(entry, &occupying)
        }
    }

    /// A stranger that cannot be put back is a failed item naming where it
    /// is, never one that stayed in place.
    #[cfg(target_os = "linux")]
    #[test]
    fn retire_reports_a_failed_put_back_with_where_the_entry_is() {
        let (temp, entry, stranger, source) = swap_fixture();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let trash = SwappedFirst {
            inner: SystemTrash::with_data_home(root.join("share")),
            stranger,
            occupy: true,
        };

        let outcome = retire(&trash, &source, &[], || Ok(()));

        let Retirement::NotPutBack(reason) = outcome else {
            panic!("a failed put-back must not read as stayed");
        };
        assert_eq!(reason.code, ReasonCode::PutBackFailed, "{}", reason.detail);
        assert_eq!(std::fs::read(&reason.detail).unwrap(), b"other", "{}", reason.detail);
        let at = reason.now_at.as_ref().expect("the reason names where the entry is");
        assert_eq!(std::fs::read(at.to_path_buf().unwrap()).unwrap(), b"other");
        assert_eq!(std::fs::read(&entry).unwrap(), b"third");
        assert!(trashed(&root).is_empty(), "{:?}", trashed(&root));
    }

    /// Retire acts on the checked identity, not on whatever the path holds
    /// when the move runs: a swapped-in entry stays and the item reports drift.
    #[cfg(target_os = "linux")]
    #[test]
    fn retire_never_trashes_an_entry_swapped_in_after_the_checks() {
        let (temp, entry, stranger, source) = swap_fixture();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let trash = SwappedFirst {
            inner: SystemTrash::with_data_home(root.join("share")),
            stranger,
            occupy: false,
        };

        let outcome = retire(&trash, &source, &[], || Ok(()));

        let Retirement::Blocked(reason) = outcome else {
            panic!("the swapped-in entry must block the item");
        };
        assert_eq!(reason.code, ReasonCode::SourceDrift, "{}", reason.detail);
        assert_eq!(std::fs::read(&entry).unwrap(), b"other");
        assert!(trashed(&root).is_empty(), "{:?}", trashed(&root));
    }

    /// Every regular file under `root` (the Trash included, its records
    /// not): its path and contents.
    #[cfg(target_os = "linux")]
    fn files_under(root: &Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
        let mut found = Vec::new();
        for item in std::fs::read_dir(root).unwrap() {
            let path = item.unwrap().path();
            let meta = std::fs::symlink_metadata(&path).unwrap();
            if meta.is_dir() {
                found.extend(files_under(&path));
            } else if path.extension().is_none_or(|ext| ext != "trashinfo") {
                found.push((path.clone(), std::fs::read(&path).unwrap()));
            }
        }
        found
    }

    /// Where a rename in a failure case runs, from the paths it names.
    #[cfg(target_os = "linux")]
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    enum Step {
        Stage,
        IntoTrash,
        OutOfTrash,
        OutOfStage,
    }

    #[cfg(target_os = "linux")]
    fn step_of(from: &Path, to: &Path) -> Step {
        let staged = |path: &Path| path.to_string_lossy().contains(".platevault-trash-");
        if to.components().any(|part| part.as_os_str() == "Trash") {
            Step::IntoTrash
        } else if from.components().any(|part| part.as_os_str() == "Trash") {
            Step::OutOfTrash
        } else if staged(to) {
            Step::Stage
        } else {
            Step::OutOfStage
        }
    }

    /// One failure point of a Trash move: what another program does, or
    /// which error a rename answers, at each step.
    #[cfg(target_os = "linux")]
    struct FailureCase {
        name: &'static str,
        /// Swap the stranger in at the path before the move starts.
        swapped: bool,
        /// At this step, swap the stranger in for the staged reviewed entry.
        swap_staged_at: Option<Step>,
        /// At this step, a third entry takes the original path first.
        occupy_at: Option<Step>,
        /// At this step, the first rename to the original path fails.
        fail_at: Option<(Step, rustix::io::Errno)>,
        /// Whether the reviewed entry is in the Trash afterwards.
        reviewed_trashed: bool,
    }

    /// Each failure point leaves every user file somewhere, nothing nobody
    /// chose in the Trash, a Trash record for each trashed entry only, and
    /// any entry not put back at the very path the refusal names.
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_move_failure_points_lose_nothing_and_name_the_real_path() {
        let problems: Vec<String> = failure_cases().iter().flat_map(run_failure_case).collect();
        assert!(problems.is_empty(), "{problems:#?}");
    }

    #[cfg(target_os = "linux")]
    fn failure_cases() -> [FailureCase; 7] {
        use rustix::io::Errno;
        [
            FailureCase {
                name: "fails before staging",
                swapped: false,
                swap_staged_at: None,
                occupy_at: None,
                fail_at: Some((Step::Stage, Errno::IO)),
                reviewed_trashed: false,
            },
            FailureCase {
                name: "stranger found after staging, path taken again",
                swapped: true,
                swap_staged_at: None,
                occupy_at: Some(Step::OutOfStage),
                fail_at: None,
                reviewed_trashed: false,
            },
            FailureCase {
                name: "Trash refuses the reviewed entry, path taken again",
                swapped: false,
                swap_staged_at: None,
                occupy_at: Some(Step::OutOfStage),
                fail_at: Some((Step::IntoTrash, Errno::IO)),
                reviewed_trashed: false,
            },
            FailureCase {
                name: "stranger found after the Trash, path taken again",
                swapped: false,
                swap_staged_at: Some(Step::IntoTrash),
                occupy_at: Some(Step::OutOfTrash),
                fail_at: None,
                reviewed_trashed: false,
            },
            FailureCase {
                name: "stranger found after the Trash, put-back fails",
                swapped: false,
                swap_staged_at: Some(Step::IntoTrash),
                occupy_at: None,
                fail_at: Some((Step::OutOfTrash, Errno::IO)),
                reviewed_trashed: false,
            },
            FailureCase {
                name: "stranger found after staging, put-back fails",
                swapped: true,
                swap_staged_at: None,
                occupy_at: None,
                fail_at: Some((Step::OutOfStage, Errno::IO)),
                reviewed_trashed: false,
            },
            FailureCase {
                name: "no failure",
                swapped: false,
                swap_staged_at: None,
                occupy_at: None,
                fail_at: None,
                reviewed_trashed: true,
            },
        ]
    }

    /// Run one failure case; return what it got wrong.
    #[cfg(target_os = "linux")]
    fn run_failure_case(case: &FailureCase) -> Vec<String> {
        let mut problems: Vec<String> = Vec::new();
        macro_rules! check {
            ($holds:expr, $($why:tt)+) => {
                if !$holds {
                    problems.push(format!($($why)+));
                }
            };
        }
        let (temp, entry, stranger, source) = swap_fixture();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let aside = root.join("aside.fits");
        if case.swapped {
            std::fs::rename(&entry, &aside).unwrap();
            std::fs::rename(&stranger, &entry).unwrap();
        }
        let failed = std::sync::atomic::AtomicBool::new(false);
        let (entry_at, stranger_at, aside_at) = (entry.clone(), stranger, aside);
        let swap_staged_at = case.swap_staged_at;
        let occupy_at = case.occupy_at;
        let fail_at = case.fail_at;
        let fault = move |from: &Path, to: &Path| {
            let step = step_of(from, to);
            if swap_staged_at == Some(step) {
                // The staged check passed; another program swaps it.
                std::fs::rename(from, &aside_at).unwrap();
                std::fs::rename(&stranger_at, from).unwrap();
            }
            if occupy_at == Some(step) && to == entry_at {
                std::fs::write(&entry_at, b"third").unwrap();
            }
            match fail_at {
                Some((at, errno))
                    if at == step
                        && (to == entry_at || step != Step::OutOfTrash)
                        && !failed.swap(true, std::sync::atomic::Ordering::SeqCst) =>
                {
                    Some(errno)
                }
                _ => None,
            }
        };
        let trash =
            SystemTrash { data_home: Some(root.join("share")), fault: Some(Box::new(fault)) };
        let reviewed = |at: &Path| super::super::reviewed_at(&source, at);

        let outcome = trash.move_to_trash(&entry, &reviewed);

        let files = files_under(&root);
        let contents: Vec<&[u8]> = files.iter().map(|(_, bytes)| bytes.as_slice()).collect();
        for expected in [&b"frame"[..], b"other"] {
            check!(contents.contains(&expected), "{}: {expected:?} lost: {files:?}", case.name);
        }
        let in_trash: Vec<_> =
            files.iter().filter(|(path, _)| path.starts_with(root.join("share"))).collect();
        for (path, bytes) in &in_trash {
            check!(bytes == b"frame", "{}: unchosen {} in the Trash", case.name, path.display());
        }
        check!(
            in_trash.len() == usize::from(case.reviewed_trashed),
            "{}: {} in the Trash",
            case.name,
            in_trash.len()
        );
        let records = std::fs::read_dir(root.join("share/Trash/info"))
            .map(Iterator::count)
            .unwrap_or_default();
        check!(records == in_trash.len(), "{}: {records} Trash records", case.name);
        match outcome {
            Ok(()) => check!(case.reviewed_trashed, "{}: moved", case.name),
            Err(MoveRefused::NotPutBack { at, .. }) => {
                check!(
                    !at.starts_with(root.join("share")),
                    "{}: named {}",
                    case.name,
                    at.display()
                );
                let named = at.file_name().unwrap().to_string_lossy().into_owned();
                check!(!named.starts_with('.'), "{}: hidden {named}", case.name);
                check!(
                    files.iter().any(|(path, _)| *path == at),
                    "{}: nothing at {}",
                    case.name,
                    at.display()
                );
            }
            Err(MoveRefused::Unsupported(detail)) => {
                check!(false, "{}: unsupported: {detail}", case.name);
            }
            Err(MoveRefused::Refused(detail)) => {
                check!(!case.reviewed_trashed, "{}: {detail}", case.name);
                check!(std::fs::symlink_metadata(&entry).is_ok(), "{}: {detail}", case.name);
            }
        }
        problems
    }

    /// A Trash whose renames first pass through `fault`.
    #[cfg(target_os = "linux")]
    fn faulty(
        root: &Path,
        fault: impl Fn(&Path, &Path) -> Option<rustix::io::Errno> + Send + Sync + 'static,
    ) -> SystemTrash {
        SystemTrash { data_home: Some(root.join("share")), fault: Some(Box::new(fault)) }
    }

    /// Nothing is in the Trash, no Trash record is left, and every one of
    /// `kept` is still somewhere under `root`: no file was deleted.
    #[cfg(target_os = "linux")]
    fn assert_nothing_trashed_nothing_lost(root: &Path, kept: &[&[u8]]) {
        let files = files_under(root);
        let in_trash: Vec<_> =
            files.iter().filter(|(path, _)| path.starts_with(root.join("share"))).collect();
        assert!(in_trash.is_empty(), "unchosen bytes in the Trash: {in_trash:?}");
        let records = std::fs::read_dir(root.join("share/Trash/info"))
            .map(Iterator::count)
            .unwrap_or_default();
        assert_eq!(records, 0, "a Trash record for an entry that is not in the Trash");
        for bytes in kept {
            assert!(files.iter().any(|(_, found)| found == bytes), "{bytes:?} lost: {files:?}");
        }
    }

    /// The fault for a stranger that takes the staged name after its check
    /// and before the rename into the Trash, with a third entry then taking
    /// the original path, and `fail` answering the renames out of the Trash.
    #[cfg(target_os = "linux")]
    fn swapped_before_the_trash(
        root: &Path,
        entry: &Path,
        stranger: &Path,
        fail: impl Fn(&Path) -> Option<rustix::io::Errno> + Send + Sync + 'static,
    ) -> impl Fn(&Path, &Path) -> Option<rustix::io::Errno> + Send + Sync + 'static {
        let swapped = std::sync::atomic::AtomicBool::new(false);
        let (entry, stranger, aside) =
            (entry.to_path_buf(), stranger.to_path_buf(), root.join("aside.fits"));
        move |from: &Path, to: &Path| match step_of(from, to) {
            Step::IntoTrash if !swapped.swap(true, std::sync::atomic::Ordering::SeqCst) => {
                std::fs::rename(from, &aside).unwrap();
                std::fs::rename(&stranger, from).unwrap();
                std::fs::write(&entry, b"third").unwrap();
                None
            }
            Step::OutOfTrash => fail(to),
            _ => None,
        }
    }

    /// The stranger the move refused: not put back, and at `at` in the
    /// entry's own folder with the stranger's bytes.
    #[cfg(target_os = "linux")]
    fn assert_kept_beside(outcome: Result<(), MoveRefused>, root: &Path) {
        let Err(MoveRefused::NotPutBack { at, detail }) = outcome else {
            panic!("the stranger is not at its path: {outcome:?}");
        };
        assert_eq!(at.parent(), Some(root), "{detail}");
        assert_eq!(std::fs::read(&at).unwrap(), b"other", "{detail}");
        assert!(detail.contains(&at.display().to_string()), "{detail}");
    }

    /// Both returns the move once tried, to the path and to the first name
    /// beside it, fail; the stranger still leaves the Trash.
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_move_leaves_no_stranger_in_the_trash_when_both_returns_fail() {
        let (temp, entry, stranger, source) = swap_fixture();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let fault = swapped_before_the_trash(&root, &entry, &stranger, |to: &Path| {
            to.to_string_lossy().contains(".platevault-returned-").then_some(rustix::io::Errno::IO)
        });
        let trash = faulty(&root, fault);
        let reviewed = |at: &Path| super::super::reviewed_at(&source, at);

        let outcome = trash.move_to_trash(&entry, &reviewed);

        assert_nothing_trashed_nothing_lost(&root, &[b"frame", b"other", b"third"]);
        assert_kept_beside(outcome, &root);
    }

    /// Every free name beside the path is taken; the stranger still leaves
    /// the Trash.
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_move_leaves_no_stranger_in_the_trash_when_every_name_is_taken() {
        let (temp, entry, stranger, source) = swap_fixture();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        for attempt in 1..=1_000 {
            std::fs::write(root.join(format!("light_001.fits.platevault-returned-{attempt}")), b"")
                .unwrap();
        }
        let trash = faulty(&root, swapped_before_the_trash(&root, &entry, &stranger, |_| None));
        let reviewed = |at: &Path| super::super::reviewed_at(&source, at);

        let outcome = trash.move_to_trash(&entry, &reviewed);

        assert_nothing_trashed_nothing_lost(&root, &[b"frame", b"other", b"third"]);
        assert_kept_beside(outcome, &root);
    }

    /// A persistent write error at the path and at every name beside it
    /// but the staged one: the stranger still leaves the Trash.
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_move_leaves_no_stranger_in_the_trash_on_a_persistent_write_error() {
        let (temp, entry, stranger, source) = swap_fixture();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let swap = swapped_before_the_trash(&root, &entry, &stranger, |to: &Path| {
            (!to.to_string_lossy().contains(".platevault-trash-")).then_some(rustix::io::Errno::IO)
        });
        let fault = move |from: &Path, to: &Path| {
            swap(from, to).or_else(|| {
                (step_of(from, to) == Step::OutOfStage).then_some(rustix::io::Errno::IO)
            })
        };
        let trash = faulty(&root, fault);
        let reviewed = |at: &Path| super::super::reviewed_at(&source, at);

        let outcome = trash.move_to_trash(&entry, &reviewed);

        assert_nothing_trashed_nothing_lost(&root, &[b"frame", b"other", b"third"]);
        assert_kept_beside(outcome, &root);
    }

    /// A stranger swapped in for the staged entry before its check fails
    /// the check there; with the path taken again it stays under the very
    /// staged name that was checked, never anywhere else.
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_move_keeps_an_entry_swapped_before_its_check_under_the_staged_name() {
        let (temp, entry, stranger, source) = swap_fixture();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let trash = SystemTrash::with_data_home(root.join("share"));
        let aside = root.join("aside.fits");
        let checked = std::cell::RefCell::new(Vec::new());
        let reviewed = |at: &Path| {
            if checked.borrow().is_empty() {
                std::fs::rename(at, &aside).unwrap();
                std::fs::rename(&stranger, at).unwrap();
                std::fs::write(&entry, b"third").unwrap();
            }
            checked.borrow_mut().push(at.to_path_buf());
            super::super::reviewed_at(&source, at)
        };

        let outcome = trash.move_to_trash(&entry, &reviewed);

        assert_nothing_trashed_nothing_lost(&root, &[b"frame", b"other", b"third"]);
        let Err(MoveRefused::NotPutBack { at, .. }) = &outcome else {
            panic!("the stranger is not at its path: {outcome:?}");
        };
        assert_eq!(
            checked.borrow().as_slice(),
            std::slice::from_ref(at),
            "named where it was checked"
        );
        assert_kept_beside(outcome, &root);
    }

    /// A volume without a no-replace rename refuses the move as unsupported:
    /// nothing is linked, unlinked or trashed, and the entry stays.
    #[cfg(target_os = "linux")]
    #[test]
    fn retire_refuses_a_volume_without_a_no_replace_rename() {
        let (temp, entry, _stranger, source) = swap_fixture();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let trash = faulty(&root, |from: &Path, to: &Path| {
            (step_of(from, to) == Step::Stage).then_some(rustix::io::Errno::INVAL)
        });

        let outcome = retire(&trash, &source, &[], || Ok(()));

        let Retirement::Unsupported(reason) = outcome else {
            panic!("an unsupported volume must refuse the move as unsupported");
        };
        assert_eq!(reason.code, ReasonCode::TrashUnsupported, "{}", reason.detail);
        assert_eq!(std::fs::read(&entry).unwrap(), b"frame");
        assert_eq!(beside(&entry), ["light_001.fits", "stranger.fits"]);
        assert_nothing_trashed_nothing_lost(&root, &[b"frame", b"other"]);
    }
}

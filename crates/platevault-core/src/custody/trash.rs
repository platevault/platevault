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
//! - macOS: unqualified on every volume, at preflight and at the move itself.
//!   `NSFileManager trashItemAtURL` trashes by path only, so its last check
//!   would follow the move; until the entry can be checked before it enters
//!   the Trash, the move refuses without touching the entry. A read-only or
//!   network volume keeps its own refusal, from the volume's `statfs` flags.
//! - Linux: the freedesktop.org Trash, by a no-replace rename on the entry's
//!   own device only. The entry is renamed into a fresh owner-only folder
//!   beside it and opened there without following a link ([`HeldEntry`]).
//!   The check reads that open reference, never a path, so it judges the
//!   object the adapter holds; while the reference is open the object's inode
//!   stays allocated, so no other entry has its device and inode. Just before
//!   the rename into the Trash the staged path is compared with the held
//!   object once more, and after the rename the entry in the Trash is
//!   compared with it. No rename is bound to a file, so a program of the same
//!   user can swap the staged entry between that last comparison and the
//!   rename. That is not prevented: an entry in the Trash found to be another
//!   one is reported as such, and one that cannot be compared is reported as
//!   unverified; in either case the last rename that succeeded put the entry
//!   in the Trash with its record, and where it is now was not observed.
//!   Nothing ever leaves the Trash, and where the checked entry went is never
//!   claimed. A
//!   cross-device or unsupported rename is refused; nothing is copied and
//!   deleted. A missing home Trash is created owner-only, with its data home,
//!   as the Trash and base directory specifications ask.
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
    /// only while it is the reviewed entry: `reviewed` judges the entry the
    /// adapter holds, through the adapter's own reference to it
    /// ([`HeldEntry`]), never through a path. An entry that fails the check,
    /// or that is no longer at the path it is held under when that path is
    /// compared with it just before the move, is put back and the move
    /// refused. Where the platform has no rename bound to a file, an entry
    /// swapped in after that comparison is not prevented from entering the
    /// Trash; the move then reports what it found there afterwards.
    ///
    /// # Errors
    /// [`MoveRefused::Refused`] or [`MoveRefused::Unsupported`], with nothing
    /// in the Trash; [`MoveRefused::NotPutBack`] when an entry left the path
    /// and could not be returned, never into the Trash; after the rename into
    /// the Trash, [`MoveRefused::TrashedOther`] for an entry found there that
    /// is not the checked one, or [`MoveRefused::TrashedUnverified`] when the
    /// entry there could not be compared with it.
    fn move_to_trash(
        &self,
        entry: &Path,
        reviewed: &dyn Fn(&HeldEntry) -> bool,
    ) -> Result<(), MoveRefused>;
}

/// The entry an adapter has open while it moves it: what `reviewed` judges.
/// On Linux it is a no-follow `O_PATH` reference, and a check reads the
/// object through it, never through a path. While it is open the object's
/// inode stays allocated, so no other entry has its device and inode (on a
/// file system that keeps those distinct among live entries).
pub struct HeldEntry {
    path: std::path::PathBuf,
    #[cfg(target_os = "linux")]
    reference: std::fs::File,
}

impl HeldEntry {
    /// The path the adapter opened the entry at. It names the entry only:
    /// by now it may name another one.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// What a path held when it was compared with a [`HeldEntry`].
#[cfg(target_os = "linux")]
enum Found {
    /// The held object itself.
    Held,
    /// Another entry: device or inode differ.
    Other,
    /// Nothing could be compared: a read failed, the path named nothing, or
    /// the held object could not be read. The detail says which.
    Unknown(String),
}

#[cfg(target_os = "linux")]
impl HeldEntry {
    /// Open the entry itself at `path`, without following a link or reading
    /// it.
    pub(crate) fn open(path: &Path) -> std::io::Result<Self> {
        use rustix::fs::{Mode, OFlags};
        let flags = OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let reference = rustix::fs::open(path, flags, Mode::empty())?;
        Ok(Self { path: path.to_path_buf(), reference: std::fs::File::from(reference) })
    }

    /// The open reference, which a check reads the object through.
    pub(crate) const fn reference(&self) -> &std::fs::File {
        &self.reference
    }

    /// What the entry at `path`, never a link's target, is: the held object,
    /// by the device and inode of the reference itself, another entry, or
    /// unknown when either side cannot be read.
    fn compare(&self, path: &Path) -> Found {
        use std::os::unix::fs::MetadataExt;
        let held = match self.reference.metadata() {
            Ok(held) => held,
            Err(error) => return Found::Unknown(format!("the checked entry: {error}")),
        };
        match std::fs::symlink_metadata(path) {
            Ok(found) if (found.dev(), found.ino()) == (held.dev(), held.ino()) => Found::Held,
            Ok(_) => Found::Other,
            Err(error) => Found::Unknown(format!("{}: {error}", path.display())),
        }
    }
}

/// Why the OS Trash did not take the reviewed entry.
#[derive(Debug)]
pub enum MoveRefused {
    /// Nothing entered the Trash: the entry, or an entry that took its path,
    /// was returned to the path, or never left it.
    Refused(String),
    /// The volume has no rename that never replaces an entry, so nothing
    /// was moved: the entry is at the path.
    Unsupported(String),
    /// An entry left the path and could not be put back. `at` is where the
    /// adapter last put it, never in the Trash: last known, not verified.
    NotPutBack { at: std::path::PathBuf, detail: String },
    /// An entry was renamed into the Trash with its record, and the entry
    /// found there afterwards is not the one that was checked. Nothing moves
    /// it back out, and where the checked entry is was not observed.
    TrashedOther(String),
    /// An entry was renamed into the Trash with its record, and the entry
    /// there could not be compared with the checked one: what entered the
    /// Trash is not known.
    TrashedUnverified(String),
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
            Self::Refused(detail)
            | Self::Unsupported(detail)
            | Self::NotPutBack { detail, .. }
            | Self::TrashedOther(detail)
            | Self::TrashedUnverified(detail) => f.write_str(detail),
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
    /// Test-only: runs with the Trash entry's path right after the rename
    /// into the Trash, before it is compared with the checked entry.
    #[cfg(all(test, target_os = "linux"))]
    after_trash: Option<Box<dyn Fn(&Path) + Send + Sync>>,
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
            #[cfg(test)]
            after_trash: None,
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

    /// Create the staging folder `folder` after the fault, which sees it as
    /// a rename from `folder` to itself.
    #[cfg(all(test, target_os = "linux"))]
    fn make_dir(&self, folder: &Path) -> std::io::Result<()> {
        if let Some(errno) = self.fault.as_ref().and_then(|fault| fault(folder, folder)) {
            return Err(errno.into());
        }
        platform::make_stage_dir(folder)
    }
}

impl OsTrash for SystemTrash {
    fn support(&self, entry: &Path, size_bytes: u64) -> TrashSupport {
        platform::support(self, entry, size_bytes)
    }

    fn move_to_trash(
        &self,
        entry: &Path,
        reviewed: &dyn Fn(&HeldEntry) -> bool,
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
    /// The outcome cannot be proven from the entry's path: a move that left
    /// the entry out of place, or an entry that could not be put back, its
    /// reason naming where it was last known.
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
    if let Some(reason) = refusal(&trash.support(&path, source.fingerprint.size_bytes), &path) {
        return Retirement::Unsupported(reason);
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
    // The adapter checks the object it holds, not the path: an entry that
    // took the path after the checks above fails that check and is put back.
    // One swapped in after the adapter's last comparison is not prevented;
    // the adapter reports what it then found in the Trash. A check whose
    // read failed is kept apart from one that read another entry: only the
    // latter is drift.
    let rejected = std::cell::RefCell::new(None::<Rejected>);
    let reviewed = |held: &HeldEntry| {
        let rejection = match super::check_held(source, held) {
            super::HeldCheck::Reviewed => return true,
            super::HeldCheck::Different(detail) => Rejected::Different(detail),
            super::HeldCheck::Unread(detail) => Rejected::Unread(detail),
        };
        let mut first = rejected.borrow_mut();
        if !matches!(*first, Some(Rejected::Different(_))) {
            *first = Some(rejection);
        }
        false
    };
    let refused = match trash.move_to_trash(&path, &reviewed) {
        Ok(()) => None,
        Err(MoveRefused::NotPutBack { detail, .. }) => {
            // The stop code stays `PutBackFailed`; the check that answered
            // no, if any, keeps its detail.
            return not_put_back(match rejected.into_inner() {
                Some(Rejected::Different(check) | Rejected::Unread(check)) => {
                    format!("{check}; {detail}")
                }
                None => detail,
            });
        }
        Err(MoveRefused::Unsupported(detail)) => {
            return Retirement::Unsupported(ItemReason::new(
                ReasonCode::TrashUnsupported,
                format!("{detail}; {} stays in place", path.display()),
            ));
        }
        Err(MoveRefused::TrashedOther(detail) | MoveRefused::TrashedUnverified(detail)) => {
            return Retirement::Uncertain(ItemReason::new(ReasonCode::TrashFailed, detail));
        }
        Err(MoveRefused::Refused(refusal)) => Some(refusal),
    };
    let now = match std::fs::symlink_metadata(&path) {
        Ok(_) => Observed::Present,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Observed::Empty,
        Err(error) => Observed::Unknown(error.to_string()),
    };
    settle(&path, refused, now, rejected.into_inner(), || super::in_place(source))
}

/// Why the adapter's check of the held entry answered no.
enum Rejected {
    /// It read the held entry and found another one: drift.
    Different(String),
    /// A read it needed failed: the held entry's identity was not observed.
    Unread(String),
}

/// What the entry's path held when it was observed after the move.
enum Observed {
    /// Nothing: the observation found no entry.
    Empty,
    /// An entry, not yet compared with the reviewed one.
    Present,
    /// The observation failed, with its error.
    Unknown(String),
}

/// How a move the adapter reported as done or refused ended, from what the
/// path held afterwards. `rejected` is why the adapter's check answered no,
/// if it did: only a check that read another entry is drift, and one whose
/// read failed never reads as one. `in_place` is whether the reviewed entry
/// is at the path, observed at most once. Each reason states only what was observed.
fn settle(
    path: &Path,
    refused: Option<String>,
    now: Observed,
    rejected: Option<Rejected>,
    in_place: impl Fn() -> bool,
) -> Retirement {
    let shown = path.display();
    let uncertain =
        |detail: String| Retirement::Uncertain(ItemReason::new(ReasonCode::TrashFailed, detail));
    let asked = |refusal: &Option<String>| match refusal {
        Some(refusal) => format!("the OS Trash refused ({refusal})"),
        None => "the OS Trash reported the move".to_owned(),
    };
    // An unproven outcome after a failed held read keeps that read's cause
    // beside what the path showed afterwards.
    let unproven = |rejected: Option<Rejected>, observed: String| match rejected {
        Some(Rejected::Unread(check)) => Retirement::Uncertain(ItemReason::new(
            ReasonCode::SourceUnavailable,
            format!("{check}; {observed}"),
        )),
        _ => uncertain(observed),
    };
    match (refused, now, rejected) {
        (None, Observed::Empty, _) => Retirement::Moved,
        (Some(refusal), Observed::Present, Some(Rejected::Different(check))) => {
            Retirement::Blocked(ItemReason::new(
                ReasonCode::SourceDrift,
                format!("{check}; {refusal}"),
            ))
        }
        (refused, Observed::Present, rejected) => {
            // The one observation of the path this call makes: a second one
            // could answer differently and drop the cause of the first.
            let in_place = in_place();
            let unread = match rejected {
                Some(Rejected::Unread(check)) => Some(check),
                _ => None,
            };
            match (in_place, unread) {
                (true, Some(check)) => Retirement::Blocked(ItemReason::new(
                    ReasonCode::SourceUnavailable,
                    match refused {
                        Some(refusal) => format!("{check}; {refusal}"),
                        None => format!(
                            "{check}; the OS Trash reported the move but the entry is still in place"
                        ),
                    },
                )),
                (true, None) => Retirement::Blocked(ItemReason::new(
                    ReasonCode::TrashFailed,
                    match refused {
                        Some(refusal) => format!("the OS Trash refused: {refusal}"),
                        None => {
                            "the OS Trash reported the move but the entry is still in place".into()
                        }
                    },
                )),
                (false, Some(check)) => Retirement::Uncertain(ItemReason::new(
                    ReasonCode::SourceUnavailable,
                    format!(
                        "{check}; {}; the entry at {shown} is not proven to be the checked one",
                        asked(&refused)
                    ),
                )),
                (false, None) => uncertain(format!(
                    "{}; the entry at {shown} is not proven to be the checked one",
                    asked(&refused)
                )),
            }
        }
        (refused, Observed::Empty, rejected) => {
            unproven(rejected, format!("{}; nothing is at {shown}", asked(&refused)))
        }
        (refused, Observed::Unknown(error), rejected) => unproven(
            rejected,
            format!("{}; {shown} could not be observed afterwards ({error})", asked(&refused)),
        ),
    }
}

/// An entry that left its path and was not returned. Nothing proves where
/// it is: the adapter's `detail` names the path it last put it at, which is
/// last known only, so the item is uncertain and the reason claims no current
/// location. The operation stops at the first such item.
fn not_put_back(detail: String) -> Retirement {
    Retirement::Uncertain(ItemReason::new(ReasonCode::PutBackFailed, detail))
}

fn unsupported(reason: TrashUnsupported, detail: impl Into<String>) -> TrashSupport {
    TrashSupport::Unsupported { reason, detail: detail.into() }
}

/// Rename `from` to `to` without ever replacing an entry at `to`, by a
/// no-replace rename only. A volume without one answers an error that
/// `noreplace_unsupported` names; nothing is linked, copied or unlinked.
#[cfg(target_os = "linux")]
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

/// Why the entry at `path` stays when its location's Trash `support` can't
/// take it; `None` when it can.
pub(crate) fn refusal(support: &TrashSupport, path: &Path) -> Option<ItemReason> {
    match support {
        TrashSupport::Supported => None,
        TrashSupport::Unsupported { reason, detail } => Some(ItemReason::new(
            ReasonCode::TrashUnsupported,
            format!("{detail} ({reason:?}); {} stays in place", path.display()),
        )),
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

/// Whether reviewed clean-up may use the macOS Trash on a volume. macOS
/// trashes by path only, so the last identity check follows the move, and
/// a put-back that fails would leave an unchosen entry in the Trash: every
/// volume refuses until an entry is checked before it enters the Trash.
/// What the macOS Trash refuses with, on every volume and at the move
/// itself, so no caller has to run preflight first.
#[cfg(any(target_os = "macos", test))]
const MAC_MOVES_BEFORE_CHECK: &str = "the macOS Trash moves an entry before its last check";

#[cfg(any(target_os = "macos", test))]
fn mac_support(flags: u32, filesystem: &str) -> TrashSupport {
    match mac_volume(flags, filesystem) {
        TrashSupport::Supported => {
            unsupported(TrashUnsupported::Unqualified, MAC_MOVES_BEFORE_CHECK)
        }
        refusal @ TrashSupport::Unsupported { .. } => refusal,
    }
}

/// The refusal of the move itself: nothing is opened, checked or moved.
#[cfg(any(target_os = "macos", test))]
fn mac_move_refusal(entry: &Path) -> MoveRefused {
    MoveRefused::Unsupported(format!(
        "{MAC_MOVES_BEFORE_CHECK}; {} stays in place",
        entry.display()
    ))
}

#[cfg(target_os = "macos")]
mod platform {
    use std::path::Path;

    use super::{mac_support, unsupported, SystemTrash};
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
                mac_support(stat.f_flags, &String::from_utf8_lossy(&filesystem))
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
        _reviewed: &dyn Fn(&super::HeldEntry) -> bool,
    ) -> Result<(), super::MoveRefused> {
        Err(super::mac_move_refusal(entry))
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
        reviewed: &dyn Fn(&super::HeldEntry) -> bool,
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
        // The entry is renamed into a fresh owner-only folder beside it and
        // checked there, then renamed into the Trash; nothing is ever moved
        // out of the Trash. An entry that fails the check or the comparison
        // after it, or whose check cannot run, is not renamed into the Trash:
        // it is renamed back to its path or, when that rename fails, the last
        // rename that succeeded put it in the staging folder. One swapped in
        // after that comparison can still enter it (the shortcut below).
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
        // The check reads the object this reference holds, never a path, and
        // the reference keeps that object's inode allocated until the move
        // ends, so the comparisons below answer for this one object.
        let held = match super::HeldEntry::open(&staged) {
            Ok(held) => held,
            Err(error) => {
                return Err(put_back(&format!(
                    "{} could not be opened to be checked ({error})",
                    staged.display()
                )));
            }
        };
        if !reviewed(&held) {
            return Err(put_back(&format!(
                "the entry at {} did not pass the check",
                source.display()
            )));
        }
        // The last comparison: what the rename below moves is what the
        // staged path names, which must still be the object just checked.
        match held.compare(&staged) {
            super::Found::Held => {}
            super::Found::Other => {
                return Err(put_back(&format!(
                    "another entry took {} after it was checked",
                    staged.display()
                )));
            }
            super::Found::Unknown(error) => {
                return Err(put_back(&format!(
                    "{} could not be compared with the checked entry ({error})",
                    staged.display()
                )));
            }
        }
        // shortcut: no rename is bound to a file, so a program of this user
        // that swaps the private staging folder's entry between the comparison
        // above and this rename is not prevented. The entry in the Trash is
        // compared with the held object once, right after the rename: the
        // held object found there is a move of the checked entry; another
        // entry, or one that cannot be compared, is reported as such and the
        // adapter does not move it back. A program that moves entries inside
        // the Trash folder before that comparison can turn a real move into
        // either report; it cannot make another entry read as the checked one.
        let outcome = match into_trash(&rename, &staged, &files, &info, &name, &encoded, &date) {
            Ok((destination, _)) => {
                let _ = fs::remove_dir(folder_of(&staged));
                #[cfg(test)]
                if let Some(after) = &system.after_trash {
                    after(&destination);
                }
                match held.compare(&destination) {
                    super::Found::Held => Ok(()),
                    super::Found::Other => Err(super::MoveRefused::TrashedOther(format!(
                        "{} in the Trash, with its record, is not the entry that was checked; \
                         where the checked entry is now was not observed",
                        destination.display()
                    ))),
                    super::Found::Unknown(error) => {
                        Err(super::MoveRefused::TrashedUnverified(format!(
                            "{} was renamed to {} in the Trash, with its record, but could not \
                             be compared with the checked entry ({error}); what entered the \
                             Trash is not known",
                            staged.display(),
                            destination.display()
                        )))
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
        _reviewed: &dyn Fn(&super::HeldEntry) -> bool,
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
        _reviewed: &dyn Fn(&super::HeldEntry) -> bool,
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

    /// Reviewed clean-up refuses the macOS Trash on every volume, with the
    /// volume's own refusal first where it has one: a put-back from the
    /// macOS Trash can fail, so no supported volume is offered.
    #[test]
    fn macos_reviewed_cleanup_refuses_every_volume() {
        for filesystem in ["apfs", "hfs", "msdos", "exfat", "ntfs"] {
            assert_eq!(
                reason(&mac_support(MNT_LOCAL, filesystem)),
                Some(TrashUnsupported::Unqualified),
                "{filesystem}"
            );
        }
        assert_eq!(
            reason(&mac_support(MNT_LOCAL | MNT_RDONLY, "apfs")),
            Some(TrashUnsupported::ReadOnly)
        );
        assert_eq!(reason(&mac_support(0, "smbfs")), Some(TrashUnsupported::DeletesImmediately));
    }

    /// The macOS move itself refuses, not only preflight: whatever the
    /// caller asked first, nothing is checked, opened or moved.
    #[test]
    fn macos_move_refuses_without_checking_or_touching_the_entry() {
        let refusal = mac_move_refusal(Path::new("/volume/light_001.fits"));
        assert!(
            matches!(&refusal, MoveRefused::Unsupported(detail)
                if detail.contains(MAC_MOVES_BEFORE_CHECK)
                    && detail.contains("/volume/light_001.fits stays in place")),
            "{refusal:?}"
        );
    }

    /// The public move method on a macOS host, over a real entry on any
    /// volume: it refuses at once, never asks whether the entry is the
    /// reviewed one, and leaves the entry where it is.
    #[cfg(target_os = "macos")]
    #[test]
    fn macos_system_trash_move_refuses_and_leaves_the_entry() {
        let temp = tempfile::tempdir().unwrap();
        let entry = temp.path().join("light_001.fits");
        std::fs::write(&entry, b"frame").unwrap();

        let refusal = SystemTrash::default()
            .move_to_trash(&entry, &|_| panic!("nothing is checked before the refusal"))
            .unwrap_err();

        assert!(matches!(refusal, MoveRefused::Unsupported(_)), "{refusal:?}");
        assert_eq!(std::fs::read(&entry).unwrap(), b"frame");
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
        let reviewed = |held: &HeldEntry| super::super::reviewed_held(&source, held);

        let refusal = trash.move_to_trash(&entry, &reviewed).unwrap_err();

        assert!(matches!(refusal, MoveRefused::Refused(_)), "{refusal}");
        assert!(refusal.to_string().contains("put back"), "{refusal}");
        assert_eq!(std::fs::read(&entry).unwrap(), b"other", "the stranger is back at its path");
        assert_eq!(beside(&entry), ["light_001.fits"]);
        assert!(trashed(&root).is_empty(), "{:?}", trashed(&root));
        assert_eq!(std::fs::read_dir(root.join("share/Trash/info")).unwrap().count(), 0);
    }

    /// another entry took the path meanwhile, is named where it is: in its
    /// owner-only staging folder beside the path, never in the Trash, and
    /// never reported as put back.
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_move_names_an_entry_it_could_not_put_back() {
        let (temp, entry, stranger, source) = swap_fixture();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let trash = SystemTrash::with_data_home(root.join("share"));
        std::fs::rename(&stranger, &entry).unwrap();
        let reviewed = |held: &HeldEntry| {
            let holds = super::super::reviewed_held(&source, held);
            if !holds {
                std::fs::write(&entry, b"third").unwrap();
            }
            holds
        };

        let refusal = trash.move_to_trash(&entry, &reviewed).unwrap_err();

        let MoveRefused::NotPutBack { at, .. } = refusal else {
            panic!("the entry was not put back: {refusal}");
        };
        assert_in_staging_folder(&at, &root);
        assert_eq!(std::fs::read(&at).unwrap(), b"other");
        assert_eq!(std::fs::read(&entry).unwrap(), b"third");
        assert!(trashed(&root).is_empty(), "{:?}", trashed(&root));
    }

    /// `at` is the entry's own name in a fresh owner-only staging folder
    /// directly beside the entry's path, under `root`.
    #[cfg(target_os = "linux")]
    fn assert_in_staging_folder(at: &Path, root: &Path) {
        use std::os::unix::fs::PermissionsExt;

        let folder = at.parent().unwrap();
        assert_eq!(folder.parent(), Some(root), "{}", at.display());
        assert_eq!(at.file_name().unwrap(), "light_001.fits", "{}", at.display());
        let folder_name = folder.file_name().unwrap().to_string_lossy().into_owned();
        assert!(folder_name.starts_with("light_001.fits.platevault-trash-"), "{folder_name}");
        let mode = std::fs::metadata(folder).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700, "{}", folder.display());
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
        let reviewed = |held: &HeldEntry| {
            let at = held.path();
            in_trash.set(in_trash.get() || at.starts_with(root.join("share")) && checks.get() == 0);
            let holds = super::super::reviewed_held(&source, held);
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
            reviewed: &dyn Fn(&HeldEntry) -> bool,
        ) -> Result<(), MoveRefused> {
            std::fs::rename(&self.stranger, entry).unwrap();
            let occupying = |at: &HeldEntry| {
                let holds = reviewed(at);
                if !holds && self.occupy {
                    std::fs::write(entry, b"third").unwrap();
                }
                holds
            };
            self.inner.move_to_trash(entry, &occupying)
        }
    }

    /// A stranger that cannot be put back (its original name taken again)
    /// leaves the item uncertain: the staging path is last known, and no
    /// current location is claimed, even though something is still there.
    #[cfg(target_os = "linux")]
    #[test]
    fn retire_reports_a_failed_put_back_as_uncertain_with_the_last_known_path() {
        let (temp, entry, stranger, source) = swap_fixture();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let trash = SwappedFirst {
            inner: SystemTrash::with_data_home(root.join("share")),
            stranger,
            occupy: true,
        };

        let outcome = retire(&trash, &source, &[], || Ok(()));

        let Retirement::Uncertain(reason) = outcome else {
            panic!("a failed put-back must be uncertain, never stayed or placed");
        };
        assert_eq!(reason.code, ReasonCode::PutBackFailed, "{}", reason.detail);
        assert_eq!(reason.now_at, None, "{}", reason.detail);
        assert!(reason.detail.contains("is not the reviewed entry"), "{}", reason.detail);
        let staged = last_known(&reason.detail);
        assert_in_staging_folder(&staged, &root);
        assert_eq!(std::fs::read(&staged).unwrap(), b"other", "{}", reason.detail);
        assert_eq!(std::fs::read(&entry).unwrap(), b"third");
        assert!(trashed(&root).is_empty(), "{:?}", trashed(&root));
    }

    /// A held read that failed, then a put-back that failed: the stop code
    /// stays `PutBackFailed` and the failed read keeps its detail.
    #[cfg(target_os = "linux")]
    #[test]
    fn retire_keeps_a_failed_held_read_when_the_put_back_also_fails() {
        let (temp, entry, stranger, source) = swap_fixture();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let trash = SwappedFirst {
            inner: SystemTrash::with_data_home(root.join("share")),
            stranger,
            occupy: true,
        };

        crate::inventory::HELD_METADATA_FAULT
            .with(|fault| fault.set(Some(std::io::ErrorKind::PermissionDenied)));
        let outcome = retire(&trash, &source, &[], || Ok(()));
        crate::inventory::HELD_METADATA_FAULT.with(|fault| fault.set(None));

        let Retirement::Uncertain(reason) = outcome else {
            panic!("a failed put-back must be uncertain");
        };
        assert_eq!(reason.code, ReasonCode::PutBackFailed, "{}", reason.detail);
        assert_eq!(reason.now_at, None, "{}", reason.detail);
        assert!(reason.detail.contains("metadata (permission denied)"), "{}", reason.detail);
        assert_in_staging_folder(&last_known(&reason.detail), &root);
        assert_eq!(std::fs::read(&entry).unwrap(), b"third");
    }

    /// The path a failed put-back's detail names as last known.
    #[cfg(target_os = "linux")]
    fn last_known(detail: &str) -> std::path::PathBuf {
        let (_, path) = detail.rsplit_once("last known at ").expect(detail);
        std::path::PathBuf::from(path)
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

    /// Where a rename in a failure case runs, from the paths it names; the
    /// staging folder's creation is seen as a rename of it to itself.
    #[cfg(target_os = "linux")]
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    enum Step {
        MakeStage,
        Stage,
        IntoTrash,
        OutOfTrash,
        OutOfStage,
    }

    #[cfg(target_os = "linux")]
    fn step_of(from: &Path, to: &Path) -> Step {
        let staged = |path: &Path| path.to_string_lossy().contains(".platevault-trash-");
        if from == to {
            Step::MakeStage
        } else if to.components().any(|part| part.as_os_str() == "Trash") {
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
    /// which errors renames answer, at each step.
    #[cfg(target_os = "linux")]
    struct FailureCase {
        name: &'static str,
        /// Swap the stranger in at the path before the move starts.
        swapped: bool,
        /// At this step, a third entry takes the original path first.
        occupy_at: Option<Step>,
        /// At each of these steps, the first rename (or folder creation)
        /// answers the error.
        fail_at: &'static [(Step, rustix::io::Errno)],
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
    fn failure_cases() -> [FailureCase; 9] {
        use rustix::io::Errno;
        [
            FailureCase {
                name: "the staging folder cannot be made",
                swapped: false,
                occupy_at: None,
                fail_at: &[(Step::MakeStage, Errno::IO)],
                reviewed_trashed: false,
            },
            FailureCase {
                name: "fails before staging",
                swapped: false,
                occupy_at: None,
                fail_at: &[(Step::Stage, Errno::IO)],
                reviewed_trashed: false,
            },
            FailureCase {
                name: "stranger found in the staging folder, path taken again",
                swapped: true,
                occupy_at: Some(Step::OutOfStage),
                fail_at: &[],
                reviewed_trashed: false,
            },
            FailureCase {
                name: "stranger found in the staging folder, return fails",
                swapped: true,
                occupy_at: None,
                fail_at: &[(Step::OutOfStage, Errno::IO)],
                reviewed_trashed: false,
            },
            FailureCase {
                name: "Trash refuses the reviewed entry",
                swapped: false,
                occupy_at: None,
                fail_at: &[(Step::IntoTrash, Errno::IO)],
                reviewed_trashed: false,
            },
            FailureCase {
                name: "Trash refuses the reviewed entry, path taken again",
                swapped: false,
                occupy_at: Some(Step::OutOfStage),
                fail_at: &[(Step::IntoTrash, Errno::IO)],
                reviewed_trashed: false,
            },
            FailureCase {
                name: "Trash refuses the reviewed entry, return fails",
                swapped: false,
                occupy_at: None,
                fail_at: &[(Step::IntoTrash, Errno::IO), (Step::OutOfStage, Errno::IO)],
                reviewed_trashed: false,
            },
            FailureCase {
                name: "Trash refuses with no space, return fails",
                swapped: false,
                occupy_at: None,
                fail_at: &[(Step::IntoTrash, Errno::NOSPC), (Step::OutOfStage, Errno::IO)],
                reviewed_trashed: false,
            },
            FailureCase {
                name: "no failure",
                swapped: false,
                occupy_at: None,
                fail_at: &[],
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
        let failed = std::sync::Mutex::new(Vec::new());
        let out_of_trash = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let entry_at = entry.clone();
        let occupy_at = case.occupy_at;
        let fail_at = case.fail_at;
        let left_trash = std::sync::Arc::clone(&out_of_trash);
        let fault = move |from: &Path, to: &Path| {
            let step = step_of(from, to);
            if step == Step::OutOfTrash {
                left_trash.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            if occupy_at == Some(step) && to == entry_at {
                std::fs::write(&entry_at, b"third").unwrap();
            }
            let mut failed = failed.lock().unwrap();
            let errno = fail_at.iter().find(|(at, _)| *at == step && !failed.contains(at));
            errno.map(|(at, errno)| {
                failed.push(*at);
                *errno
            })
        };
        let trash = faulty(&root, fault);
        let reviewed = |held: &HeldEntry| super::super::reviewed_held(&source, held);

        let outcome = trash.move_to_trash(&entry, &reviewed);

        check!(
            !out_of_trash.load(std::sync::atomic::Ordering::SeqCst),
            "{}: an entry left the Trash",
            case.name
        );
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
        problems.extend(outcome_problems(case, outcome, &entry, &root, &files));
        problems
    }

    /// What the outcome of one failure case got wrong: where a refusal says
    /// the entry is, and whether a staging folder is left.
    #[cfg(target_os = "linux")]
    fn outcome_problems(
        case: &FailureCase,
        outcome: Result<(), MoveRefused>,
        entry: &Path,
        root: &Path,
        files: &[(std::path::PathBuf, Vec<u8>)],
    ) -> Vec<String> {
        use std::os::unix::fs::PermissionsExt;

        let mut problems: Vec<String> = Vec::new();
        macro_rules! check {
            ($holds:expr, $($why:tt)+) => {
                if !$holds {
                    problems.push(format!($($why)+));
                }
            };
        }
        let staging: Vec<_> = std::fs::read_dir(root)
            .unwrap()
            .map(|item| item.unwrap().path())
            .filter(|path| path.to_string_lossy().contains(".platevault-trash-"))
            .collect();
        match outcome {
            Ok(()) => {
                check!(case.reviewed_trashed, "{}: moved", case.name);
                check!(staging.is_empty(), "{}: staging folder left: {staging:?}", case.name);
            }
            Err(MoveRefused::NotPutBack { at, detail }) => {
                check!(
                    !at.starts_with(root.join("share")),
                    "{}: named {}",
                    case.name,
                    at.display()
                );
                check!(
                    at.parent().is_some_and(|folder| staging == [folder]),
                    "{}: {staging:?}",
                    case.name
                );
                let mode = at
                    .parent()
                    .and_then(|folder| std::fs::metadata(folder).ok())
                    .map(|meta| meta.permissions().mode() & 0o777);
                check!(mode == Some(0o700), "{}: staging folder mode {mode:?}", case.name);
                check!(
                    at.file_name() == entry.file_name(),
                    "{}: named {}",
                    case.name,
                    at.display()
                );
                check!(detail.contains(&at.display().to_string()), "{}: {detail}", case.name);
                check!(!detail.contains("put back"), "{}: {detail}", case.name);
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
                check!(std::fs::symlink_metadata(entry).is_ok(), "{}: {detail}", case.name);
                check!(staging.is_empty(), "{}: staging folder left: {staging:?}", case.name);
            }
            Err(MoveRefused::TrashedOther(detail) | MoveRefused::TrashedUnverified(detail)) => {
                check!(false, "{}: reported after the rename: {detail}", case.name);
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
        SystemTrash {
            data_home: Some(root.join("share")),
            fault: Some(Box::new(fault)),
            after_trash: None,
        }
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

    /// The renames of a move, each with the entry checked just before it.
    #[cfg(target_os = "linux")]
    type Log = std::sync::Arc<std::sync::Mutex<Vec<(Step, std::path::PathBuf)>>>;

    /// The Trash receives only the entry that was checked, from the very
    /// path it was checked at in its owner-only staging folder, and no
    /// rename ever leaves the Trash; the empty staging folder is removed.
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_trash_only_receives_the_checked_entry_and_nothing_leaves_it() {
        let (temp, entry, _stranger, source) = swap_fixture();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let identity_before = {
            use std::os::unix::fs::MetadataExt;
            let meta = std::fs::symlink_metadata(&entry).unwrap();
            (meta.dev(), meta.ino())
        };
        let log: Log = Log::default();
        let renames = std::sync::Arc::clone(&log);
        let trash = faulty(&root, move |from: &Path, to: &Path| {
            renames.lock().unwrap().push((step_of(from, to), from.to_path_buf()));
            None
        });
        let checked = std::cell::RefCell::new(Vec::new());
        let reviewed = |held: &HeldEntry| {
            checked.borrow_mut().push(held.path().to_path_buf());
            super::super::reviewed_held(&source, held)
        };

        trash.move_to_trash(&entry, &reviewed).unwrap();

        let steps: Vec<Step> = log.lock().unwrap().iter().map(|(step, _)| *step).collect();
        assert_eq!(steps, [Step::MakeStage, Step::Stage, Step::IntoTrash]);
        let into_trash = log.lock().unwrap()[2].1.clone();
        assert_eq!(checked.borrow().as_slice(), std::slice::from_ref(&into_trash));
        let folder = into_trash.parent().unwrap();
        assert_eq!(folder.parent(), Some(root.as_path()));
        assert!(folder.to_string_lossy().contains("light_001.fits.platevault-trash-"));
        assert!(std::fs::symlink_metadata(folder).is_err(), "the staging folder is removed");
        assert_eq!(beside(&entry), ["stranger.fits"]);
        let [name] = trashed(&root).try_into().unwrap();
        let in_trash = root.join("share/Trash/files").join(name);
        assert_eq!(std::fs::read(&in_trash).unwrap(), b"frame");
        // The file that enters the Trash is the one reviewed, by inode, not
        // only a name or bytes that match.
        let identity = |path: &Path| {
            use std::os::unix::fs::MetadataExt;
            let meta = std::fs::symlink_metadata(path).unwrap();
            (meta.dev(), meta.ino())
        };
        assert_eq!(identity(&in_trash), identity_before);
    }

    /// A refused move after staging puts the entry back at its original
    /// path: it is there with its bytes, no staging folder is left beside it
    /// and nothing is in the Trash.
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_refused_move_restores_the_original_path() {
        let (temp, entry, _stranger, source) = swap_fixture();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let trash = faulty(&root, |from: &Path, to: &Path| {
            (step_of(from, to) == Step::IntoTrash).then_some(rustix::io::Errno::IO)
        });
        let reviewed = |held: &HeldEntry| super::super::reviewed_held(&source, held);

        let outcome = trash.move_to_trash(&entry, &reviewed);

        assert!(matches!(outcome, Err(MoveRefused::Refused(_))), "{outcome:?}");
        assert_eq!(std::fs::read(&entry).unwrap(), b"frame", "the original path holds the entry");
        assert_eq!(beside(&entry), ["light_001.fits", "stranger.fits"], "no staging folder");
        assert!(trashed(&root).is_empty(), "{:?}", trashed(&root));
    }

    /// An entry swapped into the staging folder after the last comparison
    /// and before the rename is not prevented but is reported: the held
    /// reference's device and inode differ from the Trash's entry, so the
    /// move is an error that says the other entry is in the Trash with its
    /// record, and `retire` reports the item uncertain. The reviewed entry
    /// is moved aside, never deleted, as another program would.
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_swap_after_the_check_is_reported_as_an_error() {
        let swap_in_stranger = |from: &Path, to: &Path| -> Option<rustix::io::Errno> {
            if step_of(from, to) == Step::IntoTrash {
                let aside = from.parent().unwrap().parent().unwrap().join("aside.fits");
                std::fs::rename(from, aside).unwrap();
                std::fs::write(from, b"other").unwrap();
            }
            None
        };
        let (temp, entry, _stranger, source) = swap_fixture();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let trash = faulty(&root, swap_in_stranger);
        let reviewed = |held: &HeldEntry| super::super::reviewed_held(&source, held);

        let outcome = trash.move_to_trash(&entry, &reviewed);

        let Err(MoveRefused::TrashedOther(detail)) = outcome else {
            panic!("a swapped entry must not read as moved: {outcome:?}");
        };
        assert!(detail.contains("in the Trash, with its record, is not the entry"), "{detail}");
        assert!(detail.contains("was not observed"), "{detail}");
        let [name] = trashed(&root).try_into().unwrap();
        assert_eq!(std::fs::read(root.join("share/Trash/files").join(name)).unwrap(), b"other");
        assert_eq!(std::fs::read(root.join("aside.fits")).unwrap(), b"frame", "the original");

        let (temp, _entry, _stranger, source) = swap_fixture();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let trash = faulty(&root, swap_in_stranger);
        let Retirement::Uncertain(reason) = retire(&trash, &source, &[], || Ok(())) else {
            panic!("a swapped entry must not read as moved");
        };
        assert_eq!(reason.code, ReasonCode::TrashFailed, "{}", reason.detail);
        assert!(reason.detail.contains("is not the entry that was checked"), "{}", reason.detail);
        assert_eq!(reason.now_at, None, "{}", reason.detail);
    }

    /// An entry in the Trash that cannot be compared with the checked one
    /// after the rename is unverified, not a confirmed other entry: the
    /// report says what entered the Trash is not known, and `retire` keeps
    /// the item uncertain without claiming a swap or a move.
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_an_entry_in_the_trash_that_cannot_be_compared_is_unverified() {
        let elsewhere = |destination: &Path| {
            let mut moved = destination.as_os_str().to_owned();
            moved.push(".moved");
            std::fs::rename(destination, moved).unwrap();
        };
        let (temp, entry, _stranger, source) = swap_fixture();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let trash = SystemTrash {
            data_home: Some(root.join("share")),
            fault: None,
            after_trash: Some(Box::new(elsewhere)),
        };
        let reviewed = |held: &HeldEntry| super::super::reviewed_held(&source, held);

        let outcome = trash.move_to_trash(&entry, &reviewed);

        let Err(MoveRefused::TrashedUnverified(detail)) = outcome else {
            panic!("an entry that could not be compared is unverified: {outcome:?}");
        };
        assert!(detail.contains("could not be compared with the checked entry"), "{detail}");
        assert!(detail.contains("what entered the Trash is not known"), "{detail}");
        assert!(!detail.contains("is not the entry"), "{detail}");

        let (temp, _entry, _stranger, source) = swap_fixture();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let trash = SystemTrash {
            data_home: Some(root.join("share")),
            fault: None,
            after_trash: Some(Box::new(elsewhere)),
        };
        let Retirement::Uncertain(reason) = retire(&trash, &source, &[], || Ok(())) else {
            panic!("an unverified move must be uncertain");
        };
        assert_eq!(reason.code, ReasonCode::TrashFailed, "{}", reason.detail);
        assert!(reason.detail.contains("is not known"), "{}", reason.detail);
        assert!(!reason.detail.contains("is not the entry"), "{}", reason.detail);
        assert_eq!(reason.now_at, None, "{}", reason.detail);
    }

    /// After a move the adapter did not report as a swap, each reason says
    /// only what the path's observation showed: an observation that failed
    /// is named as such, never read as the entry gone or replaced.
    #[test]
    fn settle_claims_only_what_was_observed() {
        let path = Path::new("/library/light_001.fits");
        let detail = |outcome: Retirement| match outcome {
            Retirement::Uncertain(reason) => {
                assert_eq!(reason.code, ReasonCode::TrashFailed, "{}", reason.detail);
                assert_eq!(reason.now_at, None, "{}", reason.detail);
                reason.detail
            }
            _ => panic!("an unproven outcome must be uncertain"),
        };
        let refused = || Some("busy".to_owned());
        let unknown = || Observed::Unknown("Permission denied".into());

        let failed = detail(settle(path, refused(), unknown(), None, || false));
        assert!(
            failed.contains("could not be observed afterwards (Permission denied)"),
            "{failed}"
        );
        assert!(!failed.contains("no longer in place"), "{failed}");
        let reported = detail(settle(path, None, unknown(), None, || false));
        assert!(reported.contains("reported the move"), "{reported}");
        assert!(reported.contains("could not be observed afterwards"), "{reported}");
        let present = detail(settle(path, None, Observed::Present, None, || false));
        assert!(present.contains("not proven to be the checked one"), "{present}");
        assert!(!present.contains("another entry"), "{present}");
        let empty = detail(settle(path, refused(), Observed::Empty, None, || false));
        assert!(empty.contains("nothing is at /library/light_001.fits"), "{empty}");
        assert!(matches!(settle(path, None, Observed::Empty, None, || false), Retirement::Moved));
    }

    /// A check whose read failed observed no identity, so a refusal after it
    /// is never drift: the entry put back in place is blocked as unreadable,
    /// and one not proven in place stays uncertain. Only a check that read
    /// another entry is drift.
    #[test]
    fn settle_reads_drift_only_from_a_check_that_read_another_entry() {
        let path = Path::new("/library/light_001.fits");
        let refused = || Some("the entry did not pass the check; it was put back".to_owned());
        let unread = || Some(Rejected::Unread("metadata (Permission denied)".into()));
        let blocked = |outcome: Retirement| match outcome {
            Retirement::Blocked(reason) => reason,
            _ => panic!("a refusal with the entry in place must be blocked"),
        };

        let read_failed = blocked(settle(path, refused(), Observed::Present, unread(), || true));
        assert_eq!(read_failed.code, ReasonCode::SourceUnavailable, "{}", read_failed.detail);
        assert!(read_failed.detail.contains("Permission denied"), "{}", read_failed.detail);
        let Retirement::Uncertain(unproven) =
            settle(path, refused(), Observed::Present, unread(), || false)
        else {
            panic!("an entry not proven in place must stay uncertain");
        };
        assert_eq!(unproven.code, ReasonCode::SourceUnavailable, "{}", unproven.detail);
        let different = Some(Rejected::Different("another entry".into()));
        let drift = blocked(settle(path, refused(), Observed::Present, different, || true));
        assert_eq!(drift.code, ReasonCode::SourceDrift, "{}", drift.detail);
    }

    /// `settle` observes whether the entry is in place once, so one answer
    /// decides the whole outcome and the held read's cause survives every
    /// answer: a second observation could disagree with the first and
    /// replace the cause with the generic refusal.
    #[test]
    fn settle_observes_the_entry_once_and_keeps_the_held_reads_cause() {
        let path = Path::new("/library/light_001.fits");
        let unread = || Some(Rejected::Unread("metadata (Permission denied)".into()));
        let observed = |refused: Option<&str>, rejected: Option<Rejected>, answer: bool| {
            let calls = std::cell::Cell::new(0_u32);
            let outcome =
                settle(path, refused.map(str::to_owned), Observed::Present, rejected, || {
                    calls.set(calls.get() + 1);
                    answer
                });
            // Whether the entry was blocked in place (not uncertain), its
            // reason, and how many times `settle` observed it.
            match outcome {
                Retirement::Blocked(reason) => (true, reason, calls.get()),
                Retirement::Uncertain(reason) => (false, reason, calls.get()),
                _ => panic!("a refusal does not move or support"),
            }
        };

        for refusal in [Some("it was put back"), None] {
            let (blocked, reason, calls) = observed(refusal, unread(), true);
            assert_eq!((blocked, calls), (true, 1), "unread, in place");
            assert_eq!(reason.code, ReasonCode::SourceUnavailable, "{}", reason.detail);
            assert!(reason.detail.contains("Permission denied"), "{}", reason.detail);

            let (blocked, reason, calls) = observed(refusal, unread(), false);
            assert_eq!((blocked, calls), (false, 1), "unread, not in place");
            assert_eq!(reason.code, ReasonCode::SourceUnavailable, "{}", reason.detail);
            assert!(reason.detail.contains("Permission denied"), "{}", reason.detail);
            assert!(
                reason.detail.contains("not proven to be the checked one"),
                "{}",
                reason.detail
            );
            assert_eq!(reason.now_at, None, "{}", reason.detail);

            let (blocked, reason, calls) = observed(refusal, None, true);
            assert_eq!((blocked, calls), (true, 1), "read, in place");
            assert_eq!(reason.code, ReasonCode::TrashFailed, "{}", reason.detail);

            let (blocked, reason, calls) = observed(refusal, None, false);
            assert_eq!((blocked, calls), (false, 1), "read, not in place");
            assert_eq!(reason.code, ReasonCode::TrashFailed, "{}", reason.detail);
        }
    }

    /// A failed held read keeps its cause when the path afterwards holds
    /// nothing or cannot be observed, and `settle` reports from what it has:
    /// it never observes the entry again.
    #[test]
    fn settle_keeps_the_held_reads_cause_when_the_path_is_empty_or_unobserved() {
        let path = Path::new("/library/light_001.fits");
        let unread = || Some(Rejected::Unread("held metadata denied".into()));
        let never = || -> bool { panic!("settle must not observe the entry again") };
        let uncertain = |outcome: Retirement| match outcome {
            Retirement::Uncertain(reason) => {
                assert_eq!(reason.code, ReasonCode::SourceUnavailable, "{}", reason.detail);
                assert_eq!(reason.now_at, None, "{}", reason.detail);
                assert!(reason.detail.contains("held metadata denied"), "{}", reason.detail);
                reason.detail
            }
            _ => panic!("an unproven outcome must be uncertain"),
        };
        let refused = || Some("returned".to_owned());

        let empty = uncertain(settle(path, refused(), Observed::Empty, unread(), never));
        assert!(empty.contains("nothing is at /library/light_001.fits"), "{empty}");
        for refusal in [refused(), None] {
            let unknown = Observed::Unknown("follow-up stat denied".into());
            let unknown = uncertain(settle(path, refusal, unknown, unread(), never));
            assert!(
                unknown.contains("could not be observed afterwards (follow-up stat denied)"),
                "{unknown}"
            );
        }
    }

    /// The reviewer's case (round 5): an unchanged file whose held metadata
    /// read fails. Nothing moves to the Trash, the file is put back at its
    /// path, and the refusal names the failed read, never drift.
    #[cfg(target_os = "linux")]
    #[test]
    fn retire_reports_a_failed_read_of_an_unchanged_entry_as_unreadable_not_drift() {
        let (temp, entry, _stranger, source) = swap_fixture();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let trash = SystemTrash::with_data_home(root.join("share"));

        crate::inventory::HELD_METADATA_FAULT
            .with(|fault| fault.set(Some(std::io::ErrorKind::PermissionDenied)));
        let outcome = retire(&trash, &source, &[], || Ok(()));
        crate::inventory::HELD_METADATA_FAULT.with(|fault| fault.set(None));

        let Retirement::Blocked(reason) = outcome else {
            panic!("a failed read must refuse the move with the entry put back");
        };
        assert_eq!(reason.code, ReasonCode::SourceUnavailable, "{}", reason.detail);
        assert!(reason.detail.contains("metadata"), "{}", reason.detail);
        assert!(!reason.detail.contains("not the reviewed"), "{}", reason.detail);
        assert_eq!(std::fs::read(&entry).unwrap(), b"frame", "the file is put back");
        assert!(super::super::in_place(&source), "the reviewed file is at its path");
        assert_nothing_trashed_nothing_lost(&root, &[b"frame", b"other"]);
    }

    /// The check judges the object the adapter holds, not what its path names
    /// while the check runs: another program parks the held stranger and puts
    /// the reviewed file under the staged name for exactly the length of the
    /// check, then swaps them back. A check by path would pass the reviewed
    /// file and let the stranger, still the held object at the comparison
    /// after it, into the Trash; the held check refuses it.
    #[cfg(target_os = "linux")]
    #[test]
    fn retire_judges_the_held_entry_not_what_its_path_names_during_the_check() {
        struct ShownDuringCheck {
            inner: SystemTrash,
            stranger: std::path::PathBuf,
            aside: std::path::PathBuf,
            parked: std::path::PathBuf,
        }

        impl OsTrash for ShownDuringCheck {
            fn support(&self, entry: &Path, size_bytes: u64) -> TrashSupport {
                self.inner.support(entry, size_bytes)
            }

            fn move_to_trash(
                &self,
                entry: &Path,
                reviewed: &dyn Fn(&HeldEntry) -> bool,
            ) -> Result<(), MoveRefused> {
                std::fs::rename(entry, &self.aside).unwrap();
                std::fs::rename(&self.stranger, entry).unwrap();
                let shown = |held: &HeldEntry| {
                    let staged = held.path();
                    std::fs::rename(staged, &self.parked).unwrap();
                    std::fs::rename(&self.aside, staged).unwrap();
                    let answer = reviewed(held);
                    std::fs::rename(staged, &self.aside).unwrap();
                    std::fs::rename(&self.parked, staged).unwrap();
                    answer
                };
                self.inner.move_to_trash(entry, &shown)
            }
        }

        let (temp, entry, stranger, source) = swap_fixture();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let trash = ShownDuringCheck {
            inner: SystemTrash::with_data_home(root.join("share")),
            stranger,
            aside: root.join("aside.fits"),
            parked: root.join("parked.fits"),
        };

        let outcome = retire(&trash, &source, &[], || Ok(()));

        let Retirement::Blocked(reason) = outcome else {
            panic!("the held stranger must be refused, not trashed");
        };
        assert_eq!(reason.code, ReasonCode::SourceDrift, "{}", reason.detail);
        assert_eq!(std::fs::read(&entry).unwrap(), b"other", "the stranger is put back");
        assert_eq!(std::fs::read(root.join("aside.fits")).unwrap(), b"frame");
        assert_nothing_trashed_nothing_lost(&root, &[b"frame", b"other"]);
    }

    /// An entry that takes the staged name while the check runs is not the
    /// entry the check judged, whatever the check answers: the held
    /// reference no longer matches the path, so the entry is put back and
    /// nothing reaches the Trash.
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_swap_during_the_check_never_reaches_the_trash() {
        let (temp, entry, _stranger, _source) = swap_fixture();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let trash = SystemTrash::with_data_home(root.join("share"));
        let aside = root.join("aside.fits");
        let reviewed = |held: &HeldEntry| {
            let at = held.path();
            std::fs::rename(at, &aside).unwrap();
            std::fs::write(at, b"other").unwrap();
            true
        };

        let outcome = trash.move_to_trash(&entry, &reviewed);

        let Err(MoveRefused::Refused(detail)) = outcome else {
            panic!("a swap during the check must be refused: {outcome:?}");
        };
        assert!(detail.contains("put back"), "{detail}");
        assert_eq!(std::fs::read(&entry).unwrap(), b"other", "the newcomer is put back");
        assert_eq!(std::fs::read(&aside).unwrap(), b"frame");
        assert_nothing_trashed_nothing_lost(&root, &[b"frame", b"other"]);
    }

    /// The comparison is with the entry the check judged, not with a path
    /// sample taken earlier: another entry stands at the path during the
    /// check, which answers yes, and the sampled entry is put back before
    /// the move. A path sample would match it and accept the move.
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_a_swap_back_after_the_check_is_not_the_checked_entry() {
        let (temp, entry, _stranger, _source) = swap_fixture();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let aside = root.join("aside.fits");
        let judged = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let after_check = std::sync::Arc::clone(&judged);
        let (aside_of, parked) = (aside.clone(), root.join("parked.fits"));
        let trash = faulty(&root, move |from: &Path, to: &Path| {
            if step_of(from, to) == Step::IntoTrash
                && after_check.load(std::sync::atomic::Ordering::SeqCst)
            {
                std::fs::rename(from, &parked).unwrap();
                std::fs::rename(&aside_of, from).unwrap();
            }
            None
        });
        let reviewed = |held: &HeldEntry| {
            let at = held.path();
            std::fs::rename(at, &aside).unwrap();
            std::fs::write(at, b"other").unwrap();
            judged.store(true, std::sync::atomic::Ordering::SeqCst);
            true
        };

        let outcome = trash.move_to_trash(&entry, &reviewed);

        assert!(matches!(outcome, Err(MoveRefused::Refused(_))), "{outcome:?}");
        assert_eq!(std::fs::read(&entry).unwrap(), b"other");
        assert_nothing_trashed_nothing_lost(&root, &[b"frame", b"other"]);
    }

    /// The checked entry's inode stays allocated while the move runs: once
    /// its only name is gone, a live reference still holds it, so an entry
    /// that replaces it cannot take its device and inode, and the Trash's
    /// entry is told apart from it.
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_the_checked_inode_is_not_reused_while_the_move_runs() {
        use std::os::unix::fs::MetadataExt;
        use std::sync::atomic::{AtomicU64, Ordering};

        /// Whether this process holds an open reference to the unlinked
        /// inode `(dev, ino)`: an entry of `/proc/self/fd` that resolves to
        /// it with no name left.
        fn held_unlinked(dev: u64, ino: u64) -> bool {
            std::fs::read_dir("/proc/self/fd").unwrap().any(|fd| {
                std::fs::metadata(fd.unwrap().path())
                    .is_ok_and(|meta| meta.nlink() == 0 && (meta.dev(), meta.ino()) == (dev, ino))
            })
        }

        let (temp, entry, _stranger, source) = swap_fixture();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let checked_dev = std::sync::Arc::new(AtomicU64::new(0));
        let checked_ino = std::sync::Arc::new(AtomicU64::new(0));
        let (hook_dev, hook_ino) =
            (std::sync::Arc::clone(&checked_dev), std::sync::Arc::clone(&checked_ino));
        let trash = faulty(&root, move |from: &Path, to: &Path| {
            if step_of(from, to) == Step::IntoTrash {
                // The only name of the checked entry goes; a new file takes
                // its place in the same folder, as a reuse would.
                std::fs::remove_file(from).unwrap();
                let (dev, ino) = (hook_dev.load(Ordering::SeqCst), hook_ino.load(Ordering::SeqCst));
                assert!(held_unlinked(dev, ino), "nothing holds the checked inode");
                std::fs::write(from, b"other").unwrap();
                let created = std::fs::symlink_metadata(from).unwrap().ino();
                assert_ne!(created, ino, "the inode was reused");
            }
            None
        });
        let reviewed = |held: &HeldEntry| {
            let meta = std::fs::symlink_metadata(held.path()).unwrap();
            checked_dev.store(meta.dev(), Ordering::SeqCst);
            checked_ino.store(meta.ino(), Ordering::SeqCst);
            super::super::reviewed_held(&source, held)
        };

        let outcome = trash.move_to_trash(&entry, &reviewed);

        let Err(MoveRefused::TrashedOther(detail)) = outcome else {
            panic!("a replaced entry must not read as moved: {outcome:?}");
        };
        assert!(detail.contains("not the entry that was checked"), "{detail}");
    }

    /// An I/O error moving the checked entry into the Trash, then another
    /// returning it to its free path: it stays in its staging folder,
    /// never in the Trash, and the refusal names that real path.
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_move_keeps_the_entry_in_its_staging_folder_when_trash_and_return_fail() {
        let (temp, entry, _stranger, source) = swap_fixture();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let trash = faulty(&root, |from: &Path, to: &Path| {
            matches!(step_of(from, to), Step::IntoTrash | Step::OutOfStage)
                .then_some(rustix::io::Errno::IO)
        });
        let reviewed = |held: &HeldEntry| super::super::reviewed_held(&source, held);

        let outcome = trash.move_to_trash(&entry, &reviewed);

        assert_nothing_trashed_nothing_lost(&root, &[b"frame", b"other"]);
        let Err(MoveRefused::NotPutBack { at, detail }) = outcome else {
            panic!("the entry is not at its path: {outcome:?}");
        };
        assert_in_staging_folder(&at, &root);
        assert_eq!(std::fs::read(&at).unwrap(), b"frame", "{detail}");
        assert!(detail.contains(&at.display().to_string()), "{detail}");
        assert!(std::fs::symlink_metadata(&entry).is_err(), "the path is free");
    }

    /// A reviewed entry that cannot be returned from its staging folder is
    /// uncertain: its reason names the staging path as last known and claims
    /// no current location. The fake rename that fails here is what leaves
    /// the entry in staging; the reason does not say so.
    #[cfg(target_os = "linux")]
    #[test]
    fn retire_names_the_staging_path_as_last_known_when_unstaging_fails() {
        let (temp, _entry, _stranger, source) = swap_fixture();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let trash = faulty(&root, |from: &Path, to: &Path| {
            matches!(step_of(from, to), Step::IntoTrash | Step::OutOfStage)
                .then_some(rustix::io::Errno::IO)
        });

        let outcome = retire(&trash, &source, &[], || Ok(()));

        let Retirement::Uncertain(reason) = outcome else {
            panic!("an entry left out of place must be uncertain");
        };
        assert_eq!(reason.code, ReasonCode::PutBackFailed, "{}", reason.detail);
        assert_eq!(reason.now_at, None, "{}", reason.detail);
        let staged = last_known(&reason.detail);
        assert_in_staging_folder(&staged, &root);
        assert_eq!(std::fs::read(&staged).unwrap(), b"frame");
        assert!(trashed(&root).is_empty(), "{:?}", trashed(&root));
    }

    /// An entry that could not be returned and is no longer at the path the
    /// adapter last put it is uncertain, with that path as last known and no
    /// claim of where it is.
    #[cfg(target_os = "linux")]
    #[test]
    fn retire_calls_an_unseen_staging_path_last_known_not_current() {
        let (temp, _entry, _stranger, source) = swap_fixture();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let trash = faulty(&root, |from: &Path, to: &Path| match step_of(from, to) {
            Step::IntoTrash => Some(rustix::io::Errno::IO),
            Step::OutOfStage => {
                std::fs::remove_file(from).unwrap();
                Some(rustix::io::Errno::IO)
            }
            _ => None,
        });

        let outcome = retire(&trash, &source, &[], || Ok(()));

        let Retirement::Uncertain(reason) = outcome else {
            panic!("a path nothing is at must not read as where the entry is");
        };
        assert_eq!(reason.code, ReasonCode::PutBackFailed, "{}", reason.detail);
        assert_eq!(reason.now_at, None, "{}", reason.detail);
        assert!(reason.detail.contains("last known at"), "{}", reason.detail);
        assert!(trashed(&root).is_empty(), "{:?}", trashed(&root));
    }

    /// The stranger the move refused: not put back, and at `at` in its
    /// owner-only staging folder beside the path, with the stranger's bytes.
    #[cfg(target_os = "linux")]
    fn assert_kept_beside(outcome: Result<(), MoveRefused>, root: &Path) {
        let Err(MoveRefused::NotPutBack { at, detail }) = outcome else {
            panic!("the stranger is not at its path: {outcome:?}");
        };
        assert_in_staging_folder(&at, root);
        assert_eq!(std::fs::read(&at).unwrap(), b"other", "{detail}");
        assert!(detail.contains(&at.display().to_string()), "{detail}");
    }

    /// A stranger swapped in for the staged entry during its check is not
    /// the object the check judged: the comparison after the check finds it,
    /// and with the path taken again it stays under the very staged name
    /// that was checked, never anywhere else.
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_move_keeps_an_entry_swapped_before_its_check_under_the_staged_name() {
        let (temp, entry, stranger, source) = swap_fixture();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let trash = SystemTrash::with_data_home(root.join("share"));
        let aside = root.join("aside.fits");
        let checked = std::cell::RefCell::new(Vec::new());
        let reviewed = |held: &HeldEntry| {
            let at = held.path();
            if checked.borrow().is_empty() {
                std::fs::rename(at, &aside).unwrap();
                std::fs::rename(&stranger, at).unwrap();
                std::fs::write(&entry, b"third").unwrap();
            }
            checked.borrow_mut().push(held.path().to_path_buf());
            super::super::reviewed_held(&source, held)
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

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
//!   beside it and checked there, so the check reads the entry that is about
//!   to enter the Trash, not whatever a concurrent writer put at the path
//!   since the review. An entry that fails the check is renamed back and the
//!   move refused; one that cannot be renamed back is named where it was last
//!   put. After the check the staged entry is renamed into the Trash with its
//!   record, and both are looked up at their Trash paths: one that is not
//!   there leaves the move unverified, never moved. A cross-device or unsupported rename is refused; nothing is
//!   copied and deleted. A missing home Trash is created owner-only, with its
//!   data home, as the Trash and base directory specifications ask.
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
    /// only while it is the reviewed entry: `reviewed` judges the entry at
    /// the path the adapter has moved it to for the check. An entry that
    /// fails the check is put back and the move refused.
    ///
    /// # Errors
    /// [`MoveRefused::Refused`] or [`MoveRefused::Unsupported`], with nothing
    /// in the Trash; [`MoveRefused::NotPutBack`] when an entry left the path
    /// and could not be returned, never into the Trash;
    /// [`MoveRefused::TrashedUnverified`] when the entry was renamed into the
    /// Trash but it or its record cannot be found there afterwards.
    fn move_to_trash(
        &self,
        entry: &Path,
        reviewed: &dyn Fn(&Path) -> bool,
    ) -> Result<(), MoveRefused>;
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
    /// The entry was renamed into the Trash, but it or its restore record
    /// cannot be found there afterwards (or the lookup failed): what is in
    /// the Trash is not known, so the move is not confirmed.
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
    /// Test-only: after the entry is renamed into the Trash, with the path
    /// it landed at, may act on the Trash as another program could.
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
    // The adapter checks the entry it has moved aside, so an entry that took
    // the path after the checks above fails that check and is put back. A
    // check whose read failed is kept apart from one that read another entry:
    // only the latter is drift.
    let rejected = std::cell::RefCell::new(None::<Rejected>);
    let reviewed = |staged: &Path| {
        let rejection = match super::check_staged(source, staged) {
            super::StagedCheck::Reviewed => return true,
            super::StagedCheck::Different(detail) => Rejected::Different(detail),
            super::StagedCheck::Unread(detail) => Rejected::Unread(detail),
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
        Err(MoveRefused::TrashedUnverified(detail)) => {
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

/// Why the adapter's check of the staged entry answered no.
enum Rejected {
    /// It read the staged entry and found another one: drift.
    Different(String),
    /// A read it needed failed: the staged entry's identity was not observed.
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
    // An unproven outcome after a failed check read keeps that read's cause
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
#[path = "trash/macos.rs"]
mod platform;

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
#[path = "trash/linux.rs"]
mod platform;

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
#[path = "trash/windows.rs"]
mod platform;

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
mod tests;

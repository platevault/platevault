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

    /// Move the held entry, named `name` in its set-aside slot `folder`, to
    /// the OS Trash. The caller has proven its bytes there in the slot; the
    /// adapter checks at that disposition that the entry that arrived is the
    /// held file and is still as proven ([`HeldEntry::still`]). On a failed
    /// check it returns the entry to `folder`/`name`. An adapter that cannot
    /// do that refuses (the default) and leaves the entry in its slot.
    fn move_held(&self, held: &HeldEntry<'_>) -> HeldMove {
        let _ = held;
        HeldMove::Unsupported("this Trash cannot prove which entry it moves".into())
    }
}

/// A reviewed file held open in its set-aside slot ([`OsTrash::move_held`]).
pub struct HeldEntry<'a> {
    /// The slot folder, below the registered location root.
    pub folder: &'a std::fs::File,
    /// The entry's name in `folder`.
    pub name: &'a std::ffi::OsStr,
    /// The entry itself, open; its inode cannot be reused while open.
    pub entry: &'a std::fs::File,
    /// The entry's original path, for the Trash record.
    pub path: &'a Path,
    /// The entry's current path in its slot, to find the Trash on its volume.
    pub at: &'a Path,
    /// Whether the held entry, proven in its slot before the move, still has
    /// the reviewed size and modification time, read now through its handle.
    /// The adapter calls it once the entry is in the Trash.
    pub still: &'a dyn Fn() -> Result<(), String>,
}

/// How [`OsTrash::move_held`] ended.
#[derive(Debug, Eq, PartialEq)]
pub enum HeldMove {
    /// The held file is in the OS Trash, checked there.
    Moved,
    /// Nothing moved: the entry is in its slot.
    Refused(String),
    /// The entry failed its check in the Trash and is back in its slot; its
    /// Trash record is removed.
    Returned(String),
    /// The entry is not where it belongs: at `at`, verified to hold it, or
    /// where it is is not known (`None`).
    Stranded { at: Option<std::path::PathBuf>, detail: String },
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
    /// An entry is away from its name: at `at`, verified to hold it, or
    /// where it is is not known (`None`); the reason says where it was last.
    Stranded { at: Option<std::path::PathBuf>, reason: ItemReason },
}

/// Retire one reviewed file bound to its registered root (STO-FR-12), by the
/// steps of `design-g881x-3zacf.md` section 1: every kept copy is re-verified and the
/// file is held open below the folder whose handle is the registered root
/// ([`super::hold`]), then set aside into its slot `slot` (the adoption
/// operation id) below that root, proven there to be the held file with the
/// reviewed bytes, and only then moved through [`OsTrash::move_held`], which
/// checks it at the disposition. Anything but a checked move ends with the
/// entry put back from its slot ([`super::staging::put_back`]) or reported
/// where it is. Only Linux can do this; elsewhere nothing moves.
pub(crate) fn retire_held(
    trash: &dyn OsTrash,
    source: &EntryEvidence,
    registered_root: &crate::FileIdentity,
    relied_on: &[KeptCopy],
    slot: &str,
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
    #[cfg(target_os = "linux")]
    {
        retire_staged(trash, &held, slot)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (held, slot);
        HeldRetirement::Kept(ItemReason::new(
            ReasonCode::TrashUnsupported,
            format!("no proven Trash move on this platform; {} stays in place", path.display()),
        ))
    }
}

/// Steps 2 to 9 of the design (`design-g881x-3zacf.md` section 1), for a
/// held file. The entry leaves its slot for the Trash only once its bytes
/// are proven in the slot, so a stop at any step leaves either the entry at
/// its name, in its slot for startup recovery, or proven in the Trash.
#[cfg(target_os = "linux")]
fn retire_staged(trash: &dyn OsTrash, held: &super::Held, slot: &str) -> HeldRetirement {
    use super::staging::{self, Back};
    let kept =
        |code: ReasonCode, detail: String| HeldRetirement::Kept(ItemReason::new(code, detail));
    let Some(name) = held.path.file_name() else {
        return kept(ReasonCode::SourceDrift, "no entry name".into());
    };
    let slot = std::ffi::OsStr::new(slot);
    let staging = match staging::open(held.root(), true) {
        Ok(Some(staging)) => staging,
        Ok(None) => return kept(ReasonCode::TrashFailed, "no staging folder".into()),
        Err(detail) => return kept(ReasonCode::TrashFailed, detail),
    };
    if staging::id_at(&staging, slot).is_some() {
        let (at, _) = staging::located(&staging, slot);
        let detail = format!("an earlier move of this copy is unresolved at {}", at.display());
        return kept(ReasonCode::TrashFailed, detail);
    }
    if let Err(detail) = staging::set_aside(held.folder(), name, &staging, slot) {
        return kept(ReasonCode::TrashFailed, detail);
    }
    let back = |code: ReasonCode, why: String| match staging::put_back(
        &staging,
        slot,
        held.folder(),
        name,
        &why,
    ) {
        Back::Back => kept(code, why),
        Back::Stays { at, detail } => HeldRetirement::Stranded {
            at,
            reason: ItemReason::new(ReasonCode::TrashFailed, detail),
        },
    };
    let durable =
        staging::sync(&staging, "staging").and_then(|()| staging::sync(held.folder(), "entry's"));
    if let Err(detail) = durable {
        return back(ReasonCode::TrashFailed, detail);
    }
    let staged = staging::id_at(&staging, slot);
    if staged.is_none() || staged != staging::id_of(&held.entry) {
        let why = format!("another entry had taken the place of {}", held.path.display());
        return back(ReasonCode::SourceDrift, why);
    }
    // Step 5: the proof, while the entry is still in PlateVault's own slot.
    if let Err(why) = held.unchanged() {
        return back(ReasonCode::SourceDrift, why);
    }
    let (at, _) = staging::located(&staging, slot);
    let still = || held.still();
    let entry = HeldEntry {
        folder: &staging,
        name: slot,
        entry: &held.entry,
        path: &held.path,
        at: &at,
        still: &still,
    };
    match trash.move_held(&entry) {
        HeldMove::Moved => HeldRetirement::Moved,
        HeldMove::Stranded { at, detail } => HeldRetirement::Stranded {
            at,
            reason: ItemReason::new(ReasonCode::TrashFailed, detail),
        },
        HeldMove::Unsupported(detail) | HeldMove::Refused(detail) | HeldMove::Returned(detail) => {
            back(ReasonCode::TrashFailed, detail)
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
        place(system, entry, None, |source, files, stem, _info| {
            rustix::fs::renameat_with(
                rustix::fs::CWD,
                source,
                rustix::fs::CWD,
                files.join(stem),
                rustix::fs::RenameFlags::NOREPLACE,
            )
        })
    }

    /// [`OsTrash::move_held`](super::OsTrash::move_held), steps 6 to 10 of
    /// `design-g881x-3zacf.md` section 1 (round 7).
    ///
    /// Design (keep the slot until the Trash holds it): the caller proved the
    /// entry's bytes in its slot. A durable Trash record is written, then the
    /// entry gets a second name in the Trash by a hard link, which is synced;
    /// the slot keeps its own name throughout. Only once the Trash name is
    /// durable and holds the held inode, still with the proven size and mtime
    /// ([`HeldEntry::still`]), is the slot name unlinked. So a stop before
    /// that leaves the entry in its slot for startup recovery, whatever was
    /// written meanwhile. A failed check takes the Trash name away again
    /// ([`undo`]) and leaves a Trash name that holds another entry untouched.
    /// shortcut: an open-handle write after the check lands in a file that is
    /// then in the Trash only (residual G3); a write lease would close that,
    /// but needs `unsafe`.
    pub(super) fn move_held(system: &SystemTrash, held: &HeldEntry<'_>) -> HeldMove {
        use rustix::fs::{linkat, openat, AtFlags, Mode, OFlags};

        use crate::custody::staging::id_of;
        let Some(own) = id_of(held.entry) else {
            return HeldMove::Refused("the held entry cannot be read".into());
        };
        let mut outcome = None;
        let placed = place(system, held.at, Some(held.path), |_, files, stem, info| {
            let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            let trash = fs::File::from(openat(rustix::fs::CWD, files, flags, Mode::empty())?);
            // A link never replaces: a taken name is EEXIST, and the next
            // free name is tried.
            linkat(held.folder, held.name, &trash, stem, AtFlags::empty())?;
            #[cfg(test)]
            crate::custody::staging::hooks::after_dispose();
            outcome = Some(disposed(held, &trash, stem, info, own));
            Ok(())
        });
        match (placed, outcome) {
            (Ok(()), Some(outcome)) => outcome,
            (Ok(()), None) => HeldMove::Refused("no Trash folder".into()),
            (Err(detail), _) => HeldMove::Refused(detail),
        }
    }

    /// Steps 8 to 10 for an entry just linked as `stem` in `trash`.
    fn disposed(
        held: &HeldEntry<'_>,
        trash: &fs::File,
        stem: &OsStr,
        info: &Path,
        own: crate::custody::staging::Id,
    ) -> HeldMove {
        use rustix::fs::{unlinkat, AtFlags};

        use crate::custody::staging::{find, id_at, located, sync, whereabouts};
        let checked = sync(trash, "Trash files").and_then(|()| (held.still)()).and_then(|()| {
            (id_at(trash, stem) == Some(own))
                .then_some(())
                .ok_or_else(|| "another entry is at its Trash name".to_owned())
        });
        if let Err(detail) = checked {
            return undo(held, trash, stem, info, own, detail);
        }
        if id_at(held.folder, held.name) != Some(own) {
            let last = located(held.folder, held.name);
            let at = find(&[(trash, stem)], Some(own));
            let detail =
                format!("another entry took its slot; {}", whereabouts(at.as_deref(), &last));
            tracing::error!(path = ?at, %detail, "a Trash move lost its slot");
            return HeldMove::Stranded { at, detail };
        }
        if let Err(errno) = unlinkat(held.folder, held.name, AtFlags::empty()) {
            let detail = format!("its slot name could not be removed ({errno})");
            return undo(held, trash, stem, info, own, detail);
        }
        // A power loss before this lands brings the slot name back beside
        // the Trash name (same file); startup recovery puts it back at its
        // destination, so the file is at its name again (residual G5).
        if let Err(detail) = sync(held.folder, "staging") {
            tracing::warn!(%detail, "a Trash move's slot removal may not be durable");
        }
        HeldMove::Moved
    }

    /// Take the Trash name `stem` of the held entry away again, while its
    /// slot still holds it: only a name that holds the held inode is touched,
    /// moved into the slot folder under a name of its own, checked there and
    /// only then unlinked, and its record removed. A Trash name that holds
    /// another entry, and its record, stay as they are. The caller then puts
    /// the slot back ([`super::super::staging::put_back`]).
    fn undo(
        held: &HeldEntry<'_>,
        trash: &fs::File,
        stem: &OsStr,
        info: &Path,
        own: crate::custody::staging::Id,
        detail: String,
    ) -> HeldMove {
        use rustix::fs::{renameat_with, unlinkat, AtFlags, RenameFlags};

        use crate::custody::staging::{id_at, locate};
        if id_at(trash, stem) != Some(own) {
            return HeldMove::Returned(format!(
                "{detail}; its Trash name holds another entry, which is left as it is"
            ));
        }
        let mut aside = held.name.to_os_string();
        aside.push(".undo");
        if let Err(errno) = renameat_with(trash, stem, held.folder, &aside, RenameFlags::NOREPLACE)
        {
            return HeldMove::Returned(format!(
                "{detail}; its Trash name could not be taken away ({errno}) and is a second name \
                 of the same file"
            ));
        }
        if id_at(held.folder, &aside) == Some(own)
            && unlinkat(held.folder, &aside, AtFlags::empty()).is_ok()
        {
            // A record whose removal does not last names no file: residual G1.
            let _ = fs::remove_file(info);
            return HeldMove::Returned(detail);
        }
        let moved = id_at(held.folder, &aside);
        if renameat_with(held.folder, &aside, trash, stem, RenameFlags::NOREPLACE).is_ok() {
            return HeldMove::Returned(format!(
                "{detail}; another entry reached its Trash name and is left there"
            ));
        }
        let kept = moved.and_then(|id| locate(held.folder, &aside, id));
        let kept =
            kept.map_or_else(|| "a place not known".to_owned(), |at| at.display().to_string());
        tracing::error!(%kept, "an entry taken from the Trash could not go back");
        HeldMove::Returned(format!(
            "{detail}; an entry taken from its Trash name could not go back and is at {kept}"
        ))
    }

    /// Find the Trash on the volume of `located`, write a fresh `.trashinfo`
    /// record naming `original` (the resolved `located` when `None`), and
    /// `rename` the entry under a free name; the record is removed when the
    /// rename fails. `rename` gets the resolved source, the Trash's `files`
    /// folder, the free name and the record's path.
    fn place(
        system: &SystemTrash,
        located: &Path,
        original: Option<&Path>,
        mut rename: impl FnMut(&Path, &Path, &OsStr, &Path) -> rustix::io::Result<()>,
    ) -> Result<(), String> {
        let (source, trash) = locate(system, located).map_err(|refusal| match refusal {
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
        // Every folder from the Trash up to the file system root is synced on
        // every move, so a folder name made here, or by an earlier attempt
        // whose sync failed, is durable before any record or file goes in.
        for folder in trash.path.ancestors() {
            sync_folder(folder, "Trash")
                .map_err(|error| format!("{}: {error}", folder.display()))?;
        }
        let original = original.unwrap_or(&source);
        let name = original.file_name().ok_or("the entry has no name")?.to_owned();
        let encoded = trashinfo_path(original.as_os_str().as_bytes());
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
            // fs_pathsafe::sync's fallback. The record's new name lasts only once
            // its folder is synced too.
            let written = write!(record, "[Trash Info]\nPath={encoded}\nDeletionDate={date}\n")
                .and_then(|()| record.sync_all())
                .and_then(|()| sync_folder(&info, "Trash info"));
            if let Err(error) = written {
                let _ = fs::remove_file(&info_path);
                return Err(format!("{}: {error}", info_path.display()));
            }
            #[cfg(test)]
            crate::custody::staging::hooks::after_record();
            match rename(&source, &files, &stem, &info_path) {
                Ok(()) => {
                    // The held path (`move_held`) syncs and checks inside
                    // `rename`; the plain `move_entry` keeps its best effort.
                    let _ = sync_folder(&files, "Trash files");
                    let _ =
                        sync_folder(source.parent().unwrap_or_else(|| Path::new("/")), "source");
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

    /// A real folder (not a link) on `device`, created owner-only when missing
    /// (its parent is synced by the caller).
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
    // fs_pathsafe::sync's fallback. `what` names the folder for the test seam.
    fn sync_folder(folder: &Path, what: &str) -> std::io::Result<()> {
        #[cfg(test)]
        if crate::custody::staging::hooks::sync_fails(what) {
            return Err(std::io::Error::other("injected sync failure"));
        }
        let _ = what;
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

    #[cfg(target_os = "linux")]
    const SLOT: &str = "0f9b8e2e-0000-4000-8000-000000000001";

    /// A Calibration root with one reviewed leftover and an isolated Trash.
    #[cfg(target_os = "linux")]
    struct Fixture {
        _temp: tempfile::TempDir,
        base: std::path::PathBuf,
        root: std::path::PathBuf,
        entry: std::path::PathBuf,
        registered: crate::FileIdentity,
        evidence: EntryEvidence,
        trash: SystemTrash,
    }

    #[cfg(target_os = "linux")]
    impl Fixture {
        /// `None` on a volume without stable file IDs (tmpfs), where no
        /// leftover is ever offered.
        fn new() -> Option<Self> {
            let temp = tempfile::tempdir().unwrap();
            let base = std::fs::canonicalize(temp.path()).unwrap();
            let root = base.join("Calibration");
            std::fs::create_dir_all(root.join("masters")).unwrap();
            let entry = root.join("masters/MasterFlat.fits");
            std::fs::write(&entry, b"master").unwrap();
            let registered = crate::inventory::observe_root_identity(&root).unwrap();
            if !registered.volume.file_ids_stable {
                eprintln!("skipped: {} keeps no stable file IDs", registered.volume.filesystem);
                return None;
            }
            let evidence = super::super::observe_source(&root, &entry).unwrap();
            let trash = SystemTrash::with_data_home(base.join("data"));
            Some(Self { _temp: temp, base, root, entry, registered, evidence, trash })
        }

        fn retire(&self) -> HeldRetirement {
            retire_held(&self.trash, &self.evidence, &self.registered, &[], SLOT)
        }

        fn slot(&self) -> std::path::PathBuf {
            self.root.join(super::super::staging::FOLDER).join(SLOT)
        }

        fn trashed(&self) -> Vec<std::ffi::OsString> {
            listed(&self.base.join("data/Trash/files"))
        }

        fn records(&self) -> Vec<std::ffi::OsString> {
            listed(&self.base.join("data/Trash/info"))
        }

        fn staged(&self) -> Vec<std::ffi::OsString> {
            listed(&self.root.join(super::super::staging::FOLDER))
        }

        /// A writer opened before the move, as an editor that keeps it open.
        fn writer(&self) -> std::fs::File {
            std::fs::OpenOptions::new().write(true).open(&self.entry).unwrap()
        }

        fn settle(&self) -> Vec<super::super::staging::Unsettled> {
            let slots = [(SLOT.to_owned(), std::path::PathBuf::from("masters/MasterFlat.fits"))];
            super::super::staging::settle(&self.root, &self.registered, &slots)
        }

        /// The disk after a stop right after step 3: the entry in its slot.
        fn stop_after_set_aside(&self) {
            std::fs::create_dir(self.root.join(super::super::staging::FOLDER)).unwrap();
            std::fs::rename(&self.entry, self.slot()).unwrap();
        }
    }

    /// STO-FR-12 steps 1-7: a proven leftover is in the Trash with its record,
    /// and its slot is empty.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_proven_leftover_goes_to_the_trash_and_leaves_its_slot_empty() {
        let Some(f) = Fixture::new() else { return };
        assert!(matches!(f.retire(), HeldRetirement::Moved));
        assert!(std::fs::symlink_metadata(&f.entry).is_err());
        assert_eq!(
            std::fs::read(f.base.join("data/Trash/files/MasterFlat.fits")).unwrap(),
            b"master"
        );
        let record =
            std::fs::read_to_string(f.base.join("data/Trash/info/MasterFlat.fits.trashinfo"))
                .unwrap();
        let path = trashinfo_path(std::os::unix::ffi::OsStrExt::as_bytes(f.entry.as_os_str()));
        assert!(record.contains(&format!("Path={path}\n")), "{record}");
        assert!(f.staged().is_empty(), "no slot is left");
    }

    /// Step 7: bytes written through an already open handle after the Trash
    /// record (between proof and disposition in the old order) fail the proof
    /// made at disposition; the file returns to its name and the Trash holds
    /// neither file nor record.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_file_written_after_its_trash_record_is_returned_not_trashed() {
        use std::io::Write as _;
        let Some(f) = Fixture::new() else { return };
        let mut writer = f.writer();
        super::super::staging::hooks::on_after_record(move || {
            writer.write_all(b"MASTER").unwrap();
            writer.sync_all().unwrap();
        });
        let retired = f.retire();
        assert!(matches!(retired, HeldRetirement::Kept(_)), "{retired:?}");
        assert_eq!(std::fs::read(&f.entry).unwrap(), b"MASTER", "back at its name");
        assert!(f.trashed().is_empty() && f.records().is_empty(), "nothing in the Trash");
        assert_eq!(f.staged().len(), 0);
    }

    /// Steps 3-4: another file that took the name is set aside, fails the
    /// identity proof and goes back; it never enters the Trash.
    #[cfg(target_os = "linux")]
    #[test]
    fn another_file_at_the_name_is_put_back_and_never_trashed() {
        use std::os::unix::fs::MetadataExt as _;
        let Some(f) = Fixture::new() else { return };
        let (entry, aside) = (f.entry.clone(), f.root.join("masters/moved-away.fits"));
        super::super::staging::hooks::on_before_set_aside(move || {
            std::fs::rename(&entry, aside).unwrap();
            std::fs::write(&entry, b"master").unwrap();
        });
        let retired = f.retire();
        assert!(matches!(retired, HeldRetirement::Kept(_)), "{retired:?}");
        let users = std::fs::metadata(&f.entry).unwrap().ino();
        let ours = std::fs::metadata(f.root.join("masters/moved-away.fits")).unwrap().ino();
        assert_ne!(users, ours, "the user's file is back at the name");
        assert!(f.trashed().is_empty() && f.records().is_empty() && f.staged().is_empty());
    }

    /// A rename of the file's folder during the move leaves the staged file
    /// anchored below the root, and a failed proof puts it back into that
    /// same folder, under its new name.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_renamed_folder_during_the_move_gets_its_file_back() {
        use std::io::Write as _;
        let Some(f) = Fixture::new() else { return };
        let mut writer = f.writer();
        let (masters, old) = (f.root.join("masters"), f.root.join("masters-old"));
        super::super::staging::hooks::on_after_record(move || {
            std::fs::rename(masters, old).unwrap();
            writer.write_all(b"MASTER").unwrap();
        });
        assert!(matches!(f.retire(), HeldRetirement::Kept(_)));
        assert_eq!(std::fs::read(f.root.join("masters-old/MasterFlat.fits")).unwrap(), b"MASTER");
        assert!(f.trashed().is_empty() && f.staged().is_empty());
    }

    /// Step 8 with the name taken by then: the file stays in its slot and
    /// the outcome names that verified place; nothing is in the Trash.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_file_that_cannot_go_back_stays_in_its_slot_and_is_named() {
        use std::io::Write as _;
        let Some(f) = Fixture::new() else { return };
        let mut writer = f.writer();
        let entry = f.entry.clone();
        super::super::staging::hooks::on_after_record(move || {
            writer.write_all(b"MASTER").unwrap();
            std::fs::write(&entry, b"new file").unwrap();
        });
        let HeldRetirement::Stranded { at, .. } = f.retire() else { panic!("not stranded") };
        assert_eq!(at, Some(f.slot()), "the verified slot");
        let at = at.unwrap();
        assert_eq!(std::fs::read(&at).unwrap(), b"MASTER");
        assert_eq!(std::fs::read(&f.entry).unwrap(), b"new file", "the new file is untouched");
        assert!(f.trashed().is_empty() && f.records().is_empty());
    }

    /// Step 2: an unresolved slot from an earlier stop refuses a new move.
    #[cfg(target_os = "linux")]
    #[test]
    fn an_unresolved_slot_refuses_a_new_move() {
        let Some(f) = Fixture::new() else { return };
        std::fs::create_dir(f.root.join(super::super::staging::FOLDER)).unwrap();
        std::fs::write(f.slot(), b"earlier").unwrap();
        assert!(matches!(f.retire(), HeldRetirement::Kept(_)));
        assert_eq!(std::fs::read(&f.entry).unwrap(), b"master");
        assert_eq!(std::fs::read(f.slot()).unwrap(), b"earlier");
    }

    /// Recovery, stop after step 3 (or 4 or 5): the staged file returns to
    /// its destination.
    #[cfg(target_os = "linux")]
    #[test]
    fn recovery_puts_a_staged_file_back_at_its_destination() {
        let Some(f) = Fixture::new() else { return };
        f.stop_after_set_aside();
        assert_eq!(f.settle().len(), 0);
        assert_eq!(std::fs::read(&f.entry).unwrap(), b"master");
        assert_eq!(f.staged().len(), 0);
    }

    /// Recovery never overwrites: a file saved at the destination after the
    /// stop keeps its place, and the staged file stays and is named.
    #[cfg(target_os = "linux")]
    #[test]
    fn recovery_never_overwrites_a_file_saved_at_the_destination() {
        let Some(f) = Fixture::new() else { return };
        f.stop_after_set_aside();
        std::fs::write(&f.entry, b"new file").unwrap();
        let unsettled = f.settle();
        assert_eq!(unsettled.len(), 1, "{unsettled:?}");
        assert_eq!(unsettled[0].at, Some(f.slot()));
        assert_eq!(std::fs::read(f.slot()).unwrap(), b"master");
        assert_eq!(std::fs::read(&f.entry).unwrap(), b"new file");
    }

    /// Recovery after the destination's folder was renamed: the staged file
    /// is still below the root, where recovery finds it; it stays and is
    /// named.
    #[cfg(target_os = "linux")]
    #[test]
    fn recovery_after_a_folder_rename_finds_and_keeps_the_staged_file() {
        let Some(f) = Fixture::new() else { return };
        f.stop_after_set_aside();
        std::fs::rename(f.root.join("masters"), f.root.join("masters-old")).unwrap();
        let unsettled = f.settle();
        assert_eq!(unsettled.len(), 1, "{unsettled:?}");
        assert_eq!(unsettled[0].at, Some(f.slot()));
        assert_eq!(std::fs::read(f.slot()).unwrap(), b"master");
    }

    /// Recovery leaves a slot no recorded adoption names.
    #[cfg(target_os = "linux")]
    #[test]
    fn recovery_leaves_an_unknown_slot() {
        let Some(f) = Fixture::new() else { return };
        std::fs::create_dir(f.root.join(super::super::staging::FOLDER)).unwrap();
        let stray = f.root.join(super::super::staging::FOLDER).join("stray");
        std::fs::write(&stray, b"x").unwrap();
        let unsettled = super::super::staging::settle(&f.root, &f.registered, &[]);
        assert_eq!(unsettled.len(), 1);
        assert_eq!(std::fs::read(&stray).unwrap(), b"x");
    }

    /// STO-FR-12: a different real folder put at the registered root's path,
    /// holding the very same file, is not the registered root: nothing moves.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_held_move_refuses_another_folder_at_the_roots_path() {
        let Some(f) = Fixture::new() else { return };
        std::fs::rename(&f.root, f.base.join("Calibration.old")).unwrap();
        std::fs::create_dir_all(f.root.join("masters")).unwrap();
        std::fs::hard_link(f.base.join("Calibration.old/masters/MasterFlat.fits"), &f.entry)
            .unwrap();
        assert!(matches!(f.retire(), HeldRetirement::Kept(_)), "refused");
        assert!(
            f.entry.exists() && f.base.join("Calibration.old/masters/MasterFlat.fits").exists()
        );
        assert_eq!(f.trashed().len(), 0);
    }

    /// Design row 3: a failed sync right after the set-aside is a refusal;
    /// the file goes back to its name and nothing reaches the Trash.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_failed_sync_after_set_aside_puts_the_file_back() {
        let Some(f) = Fixture::new() else { return };
        super::super::staging::hooks::fail_sync("staging");
        let retired = f.retire();
        assert!(matches!(retired, HeldRetirement::Kept(_)), "{retired:?}");
        assert_eq!(std::fs::read(&f.entry).unwrap(), b"master");
        assert!(f.trashed().is_empty() && f.records().is_empty() && f.staged().is_empty());
    }

    /// Design row 5: a file edited through an open handle since its review is
    /// proven in its slot, before the Trash, so even a stop right after the
    /// Trash rename could never leave the edited file there: the proof fails
    /// first and the file goes back to its name.
    #[cfg(target_os = "linux")]
    #[test]
    fn an_edited_file_never_reaches_the_trash_even_if_the_move_stops_there() {
        use std::io::Write as _;
        let Some(f) = Fixture::new() else { return };
        let mut writer = f.writer();
        super::super::staging::hooks::on_before_set_aside(move || {
            writer.write_all(b"MASTER").unwrap();
            writer.sync_all().unwrap();
        });
        super::super::staging::hooks::on_after_dispose(|| panic!("stopped after the Trash rename"));
        let retired = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f.retire()));
        assert_eq!(f.trashed().len(), 0, "the edited file reached the Trash");
        let retired = retired.expect("the move reached the Trash rename");
        assert!(matches!(retired, HeldRetirement::Kept(_)), "{retired:?}");
        assert_eq!(std::fs::read(&f.entry).unwrap(), b"MASTER", "back at its name");
        assert!(f.records().is_empty() && f.staged().is_empty());
    }

    /// Design row 6: the Trash record's new name must last before the file
    /// leaves its slot; a failed sync of its folder keeps the file.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_failed_sync_of_the_trash_record_folder_keeps_the_file() {
        let Some(f) = Fixture::new() else { return };
        super::super::staging::hooks::fail_sync("Trash info");
        let retired = f.retire();
        assert!(matches!(retired, HeldRetirement::Kept(_)), "{retired:?}");
        assert_eq!(std::fs::read(&f.entry).unwrap(), b"master");
        assert!(f.trashed().is_empty() && f.records().is_empty() && f.staged().is_empty());
    }

    /// Design row 8: a failed sync of the Trash name is a refusal; the Trash
    /// name and its record are taken away and the file goes back to its name.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_failed_sync_of_the_trash_name_keeps_the_file() {
        let Some(f) = Fixture::new() else { return };
        super::super::staging::hooks::fail_sync("Trash files");
        let retired = f.retire();
        assert!(matches!(retired, HeldRetirement::Kept(_)), "{retired:?}");
        assert_eq!(std::fs::read(&f.entry).unwrap(), b"master");
        assert!(f.trashed().is_empty() && f.records().is_empty() && f.staged().is_empty());
    }

    /// Design row 9: a put-back whose name another entry takes right after
    /// the rename names no place, never that other file.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_put_back_whose_name_is_then_taken_names_no_wrong_file() {
        use std::io::Write as _;
        let Some(f) = Fixture::new() else { return };
        let mut writer = f.writer();
        super::super::staging::hooks::on_before_set_aside(move || {
            writer.write_all(b"MASTER").unwrap();
        });
        let (entry, moved) = (f.entry.clone(), f.root.join("masters/moved.fits"));
        super::super::staging::hooks::on_after_put_back(move || {
            std::fs::rename(&entry, moved).unwrap();
            std::fs::write(&entry, b"new file").unwrap();
        });
        let HeldRetirement::Stranded { at, reason } = f.retire() else { panic!("not stranded") };
        assert_eq!(at, None, "no name holds the file now");
        assert!(reason.detail.contains("last seen"), "{}", reason.detail);
        assert_eq!(std::fs::read(&f.entry).unwrap(), b"new file");
        assert_eq!(std::fs::read(f.root.join("masters/moved.fits")).unwrap(), b"MASTER");
    }

    /// Design row 7 (review r6 B1): an edit through an open handle after the
    /// proof, with a stop right after the file reaches the Trash, leaves the
    /// file in its slot too, so startup recovery puts the edited file back.
    #[cfg(target_os = "linux")]
    #[test]
    fn an_edit_after_the_proof_stays_recoverable_if_the_move_stops_at_the_trash() {
        use std::io::Write as _;
        let Some(f) = Fixture::new() else { return };
        let mut writer = f.writer();
        super::super::staging::hooks::on_after_record(move || {
            writer.write_all(b"MASTER").unwrap();
            writer.sync_all().unwrap();
        });
        super::super::staging::hooks::on_after_dispose(|| panic!("stopped at the Trash"));
        let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f.retire()));
        assert!(stopped.is_err(), "the move stopped at the Trash");
        assert_eq!(std::fs::read(f.slot()).unwrap(), b"MASTER", "still in its slot");
        assert_eq!(f.settle().len(), 0);
        assert_eq!(std::fs::read(&f.entry).unwrap(), b"MASTER", "back at its name");
    }

    /// Design row 9 (review r6 B3): a Trash name that another entry holds
    /// when the check runs is left as it is, with its record; the held file
    /// goes back to its name from its slot.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_trash_name_taken_by_another_entry_is_left_alone() {
        let Some(f) = Fixture::new() else { return };
        let (trashed, restored) =
            (f.base.join("data/Trash/files/MasterFlat.fits"), f.base.join("restored.fits"));
        let other = trashed.clone();
        super::super::staging::hooks::on_after_dispose(move || {
            std::fs::rename(&other, restored).unwrap();
            std::fs::write(&other, b"other").unwrap();
        });
        let retired = f.retire();
        assert!(matches!(retired, HeldRetirement::Kept(_)), "{retired:?}");
        assert_eq!(std::fs::read(&trashed).unwrap(), b"other", "the other entry stays");
        assert_eq!(f.records().len(), 1, "with its record");
        assert_eq!(std::fs::read(&f.entry).unwrap(), b"master");
    }

    /// Design row 2 (review r6 B2): the slot folder's name is synced on every
    /// move, so a retry after a failed sync syncs it again.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_retry_after_a_failed_slot_folder_sync_syncs_it_again() {
        let Some(f) = Fixture::new() else { return };
        for _ in 0..2 {
            super::super::staging::hooks::fail_sync("location root");
            let retired = f.retire();
            assert!(matches!(retired, HeldRetirement::Kept(_)), "{retired:?}");
        }
        assert_eq!(std::fs::read(&f.entry).unwrap(), b"master");
        assert!(matches!(f.retire(), HeldRetirement::Moved));
    }

    /// Design row 6 (review r6 B2): every Trash folder name up to the root is
    /// synced on every move, so each retry after a failed sync syncs again,
    /// also once every Trash folder exists.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_retry_after_a_failed_trash_folder_sync_syncs_it_again() {
        let Some(f) = Fixture::new() else { return };
        for _ in 0..4 {
            super::super::staging::hooks::fail_sync("Trash");
            let retired = f.retire();
            assert!(matches!(retired, HeldRetirement::Kept(_)), "{retired:?}");
        }
        assert_eq!(std::fs::read(&f.entry).unwrap(), b"master");
        assert!(f.trashed().is_empty() && f.records().is_empty());
    }

    /// Startup (review r6 B4): a registered root that is gone from its path
    /// is reported as not inspected, never taken for an empty slot folder.
    #[cfg(target_os = "linux")]
    #[test]
    fn recovery_reports_a_root_it_cannot_inspect() {
        let Some(f) = Fixture::new() else { return };
        f.stop_after_set_aside();
        std::fs::rename(&f.root, f.base.join("Calibration-moved")).unwrap();
        let unsettled = f.settle();
        assert_eq!(unsettled.len(), 1, "{unsettled:?}");
        assert_eq!(unsettled[0].at, None);
        assert!(unsettled[0].detail.contains("not inspected"), "{}", unsettled[0].detail);
    }
}

// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

pub(super) const ASIDE_PREFIX: &str = ".pv-";
pub(super) const ASIDE_SUFFIX: &str = ".removing";
pub(super) const RESTORING_SUFFIX: &str = ".restoring-";

/// A hidden name [`aside_of`] or [`restoring_of`] gives.
#[derive(Clone, Copy)]
pub(super) enum AsideName {
    /// [`aside_of`]'s.
    Removing,
    /// [`restoring_of`]'s, claiming the put-back name with this number.
    Restoring(u32),
}

impl AsideName {
    /// `name` read as one; `None` for any other name.
    pub(super) fn of(name: &std::ffi::OsStr) -> Option<Self> {
        let (id, kind) = name.to_str()?.strip_prefix(ASIDE_PREFIX)?.split_at_checked(32)?;
        if !id.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')) {
            return None;
        }
        if kind == ASIDE_SUFFIX {
            return Some(Self::Removing);
        }
        let number = kind.strip_prefix(RESTORING_SUFFIX)?;
        if number.starts_with('0') || !number.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        number.parse().ok().map(Self::Restoring)
    }

    /// The put-back name's number it claims, if any. Windows moves by
    /// rename only and never looks for one.
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(super) const fn claimed(self) -> Option<u32> {
        match self {
            Self::Removing => None,
            Self::Restoring(number) => Some(number),
        }
    }
}

/// Whether `name` is one [`aside_of`] or [`restoring_of`] gives.
pub fn is_aside_name(name: &std::ffi::OsStr) -> bool {
    AsideName::of(name).is_some()
}

/// The `number`-th name a source left aside beside `from` is put back
/// under: `from` first, then [`layout::kept_name`]'s (`notes-2.txt`).
#[cfg(unix)]
pub(super) fn put_back_name(from: &Path, number: u32) -> Option<PathBuf> {
    Some(from.with_file_name(layout::kept_name(from.file_name()?, number)))
}

/// The entries beside `from` an interruption of [`remove_source`] or
/// [`restore_left_aside`] may have left of the regular file `source` that
/// a move made by copy took from `from`: each name [`aside_of`] or
/// [`restoring_of`] gives there that is still `source`, reached below
/// `root` without following a link, with `source`'s recorded identity, size
/// and modification time ([`open_unchanged`]), with the
/// put-back name's number it claimed, if any. Anything else under such a
/// name is the user's.
#[cfg(unix)]
pub(super) fn proven_asides(
    root: &Path,
    from: &Path,
    source: &EntryEvidence,
) -> Vec<(PathBuf, Opened, Option<u32>)> {
    let Some(folder) = from.parent() else { return Vec::new() };
    let Ok(entries) = fs::read_dir(folder) else { return Vec::new() };
    let root = NativePath::from_path(root);
    let expect = Expect { root: Some(&root), ..Expect::recorded(&source.fingerprint) };
    entries
        .flatten()
        .map(|entry| entry.file_name())
        .filter_map(|name| AsideName::of(&name).map(|kind| (name, kind.claimed())))
        .filter_map(|(name, claimed)| {
            let aside = folder.join(name);
            open_unchanged(&aside, &expect).ok().map(|opened| (aside, opened, claimed))
        })
        .collect()
}

/// The no-follow metadata of `copy` when it is a regular file, another
/// entry than the file `held` holds (`found`), with exactly its length and
/// bytes, `held` read from its start.
#[cfg(unix)]
pub(super) fn copy_of(
    copy: &Path,
    held: &mut fs::File,
    found: &fs::Metadata,
) -> Option<fs::Metadata> {
    let mut original = open_no_follow(copy).ok()?;
    let whole = original.metadata().ok()?;
    (whole.is_file()
        && whole.len() == found.len()
        && !super::super::same_entry(found, &whole)
        && starts_with(&mut original, held, found.len()))
    .then_some(whole)
}

/// Remove what an interruption of [`remove_source`] or
/// [`restore_left_aside`] left of the regular file `source` that a move
/// made by copy took from `from` to `copy`: the source moved aside beside
/// `from` and never unlinked ([`proven_asides`]). One is removed only when
/// `copy`, another regular file, holds exactly its bytes: removing it loses
/// nothing. One a put-back had claimed a name for takes along the
/// unfinished copy an interruption left there, which holds nothing it
/// doesn't ([`remove_unfinished_copy`]). It is removed only while its name
/// still names that handle's file. Anything else stays, whatever its name.
/// Returns whether it was removed.
#[cfg(unix)]
pub fn remove_left_aside(
    root: &Path,
    from: &Path,
    source: &EntryEvidence,
    copy: &Path,
) -> bool {
    for (aside, Opened { file: mut held, .. }, claimed) in proven_asides(root, from, source) {
        let Ok(found) = held.metadata() else { continue };
        if copy_of(copy, &mut held, &found).is_none() {
            continue;
        }
        if let Some(at) = claimed.and_then(|number| put_back_name(from, number)) {
            if at != copy && fs::symlink_metadata(&at).is_ok() {
                remove_unfinished_copy(&at, &aside);
            }
        }
        if names_and_close(&aside, held) && fs::remove_file(&aside).is_ok() {
            let _ = sync_folder(from.parent().unwrap_or_else(|| Path::new("")));
            return true;
        }
    }
    false
}

/// Windows moves by rename only and leaves no source aside.
#[cfg(not(unix))]
pub const fn remove_left_aside(
    _root: &Path,
    _from: &Path,
    _source: &EntryEvidence,
    _copy: &Path,
) -> bool {
    false
}

/// Put back what an interruption of [`remove_source`] left of the regular
/// file `source` that a move made by copy took from `from`, where no copy
/// holds its bytes any more: the source moved aside beside `from`, proven
/// to be it ([`proven_asides`]). It goes back to the first free name
/// [`put_back_name`] gives, `from` first, then `notes-2.txt` and on, with
/// a no-replace rename. Before each it is moved to a hidden name claiming
/// that one ([`restoring_of`]), since on a volume without a no-replace
/// rename the put-back is a copy that an interruption may leave unfinished
/// there: resumed, the put-back removes that unfinished copy, which holds
/// nothing the source doesn't ([`remove_unfinished_copy`]), and goes on
/// there, never past it. A taken name holding exactly its bytes, such as
/// the complete copy an interrupted put-back made, already holds all of
/// it, and the source is removed; so does a claimed name that is a second
/// link of it, which a link-and-unlink put-back stopped before its unlink
/// left, and the hidden name goes. It never stays hidden. Returns where it
/// is now; `None` when no entry beside `from` is proven to be the source.
///
/// # Errors
/// The rename's error, the source still at a hidden name.
#[cfg(unix)]
pub fn restore_left_aside(
    root: &Path,
    from: &Path,
    source: &EntryEvidence,
) -> std::io::Result<Option<PathBuf>> {
    restore_left_aside_with(root, from, source, rename_noreplace)
}

/// A rename that never replaces; tests stand in one closed mid copy.
#[cfg(unix)]
pub(super) type NoReplace = fn(&Path, &Path) -> std::io::Result<()>;

/// [`restore_left_aside`], putting the source back with `rename_noreplace`.
#[cfg(unix)]
pub(super) fn restore_left_aside_with(
    root: &Path,
    from: &Path,
    source: &EntryEvidence,
    rename_noreplace: NoReplace,
) -> std::io::Result<Option<PathBuf>> {
    let Some((mut aside, Opened { file, .. }, mut claimed)) =
        proven_asides(root, from, source).into_iter().next()
    else {
        return Ok(None);
    };
    // Closed first: a volume may refuse to rename an open entry (smbfs).
    drop(file);
    let mut number = claimed.unwrap_or(1);
    loop {
        let at = put_back_name(from, number).ok_or(std::io::ErrorKind::InvalidInput)?;
        match fs::symlink_metadata(&at) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                if claimed != Some(number) {
                    // A plain rename: the name is unguessable.
                    let claim = restoring_of(from, number);
                    fs::rename(&aside, &claim)?;
                    (aside, claimed) = (claim, Some(number));
                }
                match rename_noreplace(&aside, &at) {
                    Ok(()) => return Ok(Some(at)),
                    Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => {
                        return Err(error);
                    }
                    Err(_) => {}
                }
            }
            Err(error) => return Err(error),
            Ok(_) => {
                // A link-and-unlink put-back stopped before it removed the
                // hidden name: the claimed name is already the source.
                if claimed == Some(number) && second_link(&aside, &at) {
                    fs::remove_file(&aside)?;
                    let _ = sync_folder(from.parent().unwrap_or_else(|| Path::new("")));
                    return Ok(Some(at));
                }
                if remove_copied(&aside, &at, |_, _| true) {
                    let _ = sync_folder(from.parent().unwrap_or_else(|| Path::new("")));
                    return Ok(Some(at));
                }
                if claimed == Some(number) && remove_unfinished_copy(&at, &aside) {
                    continue;
                }
            }
        }
        number = number.checked_add(1).ok_or(std::io::ErrorKind::AlreadyExists)?;
    }
}

/// Windows moves by rename only and leaves no source aside.
#[cfg(not(unix))]
#[allow(clippy::unnecessary_wraps)]
pub const fn restore_left_aside(
    _root: &Path,
    _from: &Path,
    _source: &EntryEvidence,
) -> std::io::Result<Option<PathBuf>> {
    Ok(None)
}

/// Remove `aside` when it is what an interruption of [`remove_source`]
/// left of a partial copy [`install`] put at `copy` by copy, beside it: a
/// regular file, never a link, under a name [`aside_of`] gives, and `copy`,
/// another regular file, holds exactly its bytes and the modification time
/// [`copy_onto_new`] gives a copy, its source's. Removing it loses
/// nothing. It is removed only while its name still names the file
/// compared. Returns whether it was removed.
#[cfg(unix)]
pub fn remove_aside_of_copy(aside: &Path, copy: &Path) -> bool {
    aside.file_name().is_some_and(is_aside_name)
        && remove_copied(aside, copy, |found, whole| whole.modified().ok() == found.modified().ok())
}

/// Remove the regular file `aside`, never a link, when `copy`, another
/// regular file, holds exactly its bytes ([`copy_of`]) and `also` holds of
/// their metadata, `aside`'s first; only while its name still names the
/// file compared. Returns whether it was removed.
#[cfg(unix)]
pub(super) fn remove_copied(
    aside: &Path,
    copy: &Path,
    also: impl FnOnce(&fs::Metadata, &fs::Metadata) -> bool,
) -> bool {
    let Ok(mut held) = open_no_follow(aside) else { return false };
    let Ok(found) = held.metadata() else { return false };
    found.is_file()
        && copy_of(copy, &mut held, &found).is_some_and(|whole| also(&found, &whole))
        && names_and_close(aside, held)
        && fs::remove_file(aside).is_ok()
}

/// Windows installs by rename only and leaves no partial aside.
#[cfg(not(unix))]
pub const fn remove_aside_of_copy(_aside: &Path, _copy: &Path) -> bool {
    false
}

/// Remove `candidate` when it is an unfinished copy of the regular file
/// `of`: a regular file, never a link, holding no more bytes than `of` and
/// exactly its first ones, which is what an interrupted [`copy_onto_new`]
/// of `of` leaves under its final name. It holds nothing `of` doesn't, so
/// removing it loses nothing. It is compared through one handle and removed
/// only while `candidate` still names that handle's file; anything else
/// stays. Returns whether it was removed.
#[cfg(unix)]
pub fn remove_unfinished_copy(candidate: &Path, of: &Path) -> bool {
    let (Ok(mut held), Ok(mut original)) = (open_no_follow(candidate), open_no_follow(of)) else {
        return false;
    };
    let (Ok(found), Ok(whole)) = (held.metadata(), original.metadata()) else { return false };
    if !found.is_file()
        || !whole.is_file()
        || found.len() > whole.len()
        || super::super::same_entry(&found, &whole)
        || !starts_with(&mut original, &mut held, found.len())
    {
        return false;
    }
    names(candidate, &held) && fs::remove_file(candidate).is_ok()
}

/// Windows installs and moves by rename only and makes no unfinished copy.
#[cfg(not(unix))]
pub const fn remove_unfinished_copy(_candidate: &Path, _of: &Path) -> bool {
    false
}

#[cfg(unix)]
pub(super) fn open_no_follow(path: &Path) -> std::io::Result<fs::File> {
    use rustix::fs::{open, Mode, OFlags};
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    Ok(fs::File::from(open(path, flags, Mode::empty())?))
}

/// Whether the first `len` bytes of `whole` are those `prefix` holds.
#[cfg(unix)]
pub(super) fn starts_with(whole: &mut fs::File, prefix: &mut fs::File, len: u64) -> bool {
    use std::io::Read as _;
    const CHUNK: usize = 64 * 1024;
    let (mut left, mut right) = (vec![0_u8; CHUNK], vec![0_u8; CHUNK]);
    let mut remaining = len;
    while remaining > 0 {
        let step = usize::try_from(remaining).map_or(CHUNK, |rest| rest.min(CHUNK));
        if whole.read_exact(&mut left[..step]).is_err()
            || prefix.read_exact(&mut right[..step]).is_err()
            || left[..step] != right[..step]
        {
            return false;
        }
        remaining -= step as u64;
    }
    true
}

/// Whether `path` names the file `handle` holds open right now.
#[cfg(unix)]
pub(super) fn names(path: &Path, handle: &fs::File) -> bool {
    match (fs::symlink_metadata(path), handle.metadata()) {
        (Ok(named), Ok(held)) => super::super::same_entry(&held, &named),
        _ => false,
    }
}

/// [`names`], closing `handle`. Each caller removes `path` once this holds:
/// the handle is closed first, since a volume may refuse to remove an entry
/// that is still open (macOS smbfs answers `EBUSY`), and closing it frees no
/// inode, as the entry is still linked under `path`.
#[cfg(unix)]
pub(super) fn names_and_close(path: &Path, handle: fs::File) -> bool {
    let named = names(path, &handle);
    drop(handle);
    named
}

/// Rename the folder `from` over the empty `placeholder` this rename created
/// at `to` and holds open. Rename replaces only an empty folder, so a file
/// another process put in the placeholder fails it with `ENOTEMPTY`, and a
/// file in its place with `ENOTDIR`; either is reported as `to` taken,
/// nothing moved. A failed rename removes the placeholder while it is still
/// that folder and empty, closing it first ([`names_and_close`]). The open
/// handle keeps the placeholder's inode from being reused until then, so a
/// folder another process made in its place never reads as it: ext4 gives a
/// just-freed inode number to the next entry created.
///
/// It stays open during the rename, which is when the placeholder may be
/// swapped: closed before it, nothing would tell a folder made under its
/// freed number from it afterwards. A volume may refuse to rename over an
/// open folder (POSIX allows `EBUSY`); that fails closed, with nothing moved
/// and the placeholder removed.
#[cfg(unix)]
pub(super) fn over_placeholder(
    from: &Path,
    to: &Path,
    placeholder: fs::File,
) -> std::io::Result<()> {
    use std::io::ErrorKind;

    let Err(error) = fs::rename(from, to) else {
        return Ok(());
    };
    // Only while it lists nothing: macOS also removes a folder holding only
    // `._` AppleDouble files, and them with it.
    if fs::read_dir(to).is_ok_and(|mut entries| entries.next().is_none())
        && names_and_close(to, placeholder)
    {
        let _ = fs::remove_dir(to);
    }
    Err(match error.kind() {
        ErrorKind::DirectoryNotEmpty | ErrorKind::NotADirectory | ErrorKind::AlreadyExists => {
            std::io::Error::new(
                ErrorKind::AlreadyExists,
                format!("{} was taken while it was being claimed ({error})", to.display()),
            )
        }
        _ => error,
    })
}

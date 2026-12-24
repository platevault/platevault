// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use std::io;

use super::*;

/// [`without_noreplace`] as a [`Rename`](crate::apply::files::Rename).
#[cfg(unix)]
fn without_primitive(from: &Path, to: &Path) -> io::Result<()> {
    without_noreplace(from, to, true).map(drop)
}

/// `View/` holding one file, and the name beside it a rename targets.
fn view_in(temp: &tempfile::TempDir) -> (PathBuf, PathBuf) {
    let view = temp.path().join("View");
    fs::create_dir(&view).unwrap();
    fs::write(view.join("Light_001.fits"), b"old view").unwrap();
    (view, temp.path().join("View (previous)"))
}

fn kept(view: &Path) {
    assert_eq!(fs::read(view.join("Light_001.fits")).unwrap(), b"old view", "the old View");
}

#[test]
fn a_folder_rename_refuses_an_empty_destination_folder() {
    let temp = tempfile::tempdir().unwrap();
    let (view, previous) = view_in(&temp);
    fs::create_dir(&previous).unwrap();
    let error = rename_noreplace(&view, &previous).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
    kept(&view);
    assert_eq!(fs::read_dir(&previous).unwrap().count(), 0);
}

#[test]
fn a_folder_rename_refuses_a_destination_folder_that_holds_files() {
    let temp = tempfile::tempdir().unwrap();
    let (view, previous) = view_in(&temp);
    fs::create_dir(&previous).unwrap();
    fs::write(previous.join("theirs.txt"), b"theirs").unwrap();
    let error = rename_noreplace(&view, &previous).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
    kept(&view);
    assert_eq!(fs::read(previous.join("theirs.txt")).unwrap(), b"theirs");
}

#[test]
fn a_folder_rename_onto_a_free_name_moves_the_folder() {
    let temp = tempfile::tempdir().unwrap();
    let (view, previous) = view_in(&temp);
    rename_noreplace(&view, &previous).unwrap();
    assert!(!view.exists());
    kept(&previous);
}

/// A plain rename replaces an empty folder on Unix: why no check before
/// it is safe, and why a placeholder of its own can be renamed over.
#[cfg(unix)]
#[test]
fn a_plain_rename_replaces_an_empty_folder() {
    let temp = tempfile::tempdir().unwrap();
    let (view, previous) = view_in(&temp);
    fs::create_dir(&previous).unwrap();
    fs::rename(&view, &previous).unwrap();
    kept(&previous);
}

#[cfg(unix)]
#[test]
fn without_the_primitive_a_folder_moves_onto_a_free_name() {
    let temp = tempfile::tempdir().unwrap();
    let (view, previous) = view_in(&temp);
    without_noreplace(&view, &previous, true).unwrap();
    assert!(!view.exists());
    kept(&previous);
}

#[cfg(unix)]
#[test]
fn without_the_primitive_a_folder_rename_refuses_an_existing_destination() {
    let temp = tempfile::tempdir().unwrap();
    let (view, previous) = view_in(&temp);
    fs::create_dir(&previous).unwrap();
    let error = without_noreplace(&view, &previous, true).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "onto an empty folder: {error}");
    fs::write(previous.join("theirs.txt"), b"theirs").unwrap();
    let error = without_noreplace(&view, &previous, true).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "onto a folder with files: {error}");
    kept(&view);
    assert_eq!(fs::read(previous.join("theirs.txt")).unwrap(), b"theirs");
}

/// `to` claimed with an empty placeholder held open, as
/// [`without_noreplace`] does.
#[cfg(unix)]
fn claimed(to: &Path) -> fs::File {
    fs::create_dir(to).unwrap();
    open_no_follow(to).unwrap()
}

#[cfg(unix)]
#[test]
fn a_file_put_in_the_placeholder_refuses_the_rename_and_nothing_is_lost() {
    let temp = tempfile::tempdir().unwrap();
    let (view, previous) = view_in(&temp);
    let placeholder = claimed(&previous);
    fs::write(previous.join("theirs.txt"), b"theirs").unwrap();
    let error = over_placeholder(&view, &previous, placeholder).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
    kept(&view);
    assert_eq!(fs::read(previous.join("theirs.txt")).unwrap(), b"theirs");
}

#[cfg(unix)]
#[test]
fn a_file_in_place_of_the_placeholder_refuses_the_rename_and_stays() {
    let temp = tempfile::tempdir().unwrap();
    let (view, previous) = view_in(&temp);
    let placeholder = claimed(&previous);
    fs::remove_dir(&previous).unwrap();
    fs::write(&previous, b"theirs").unwrap();
    let error = over_placeholder(&view, &previous, placeholder).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
    kept(&view);
    assert_eq!(fs::read(&previous).unwrap(), b"theirs");
}

#[cfg(unix)]
#[test]
fn a_failed_rename_removes_only_its_own_placeholder() {
    let temp = tempfile::tempdir().unwrap();
    let (gone, to) = (temp.path().join("gone"), temp.path().join("to"));
    let placeholder = claimed(&to);
    let error = over_placeholder(&gone, &to, placeholder).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotFound, "{error}");
    assert!(!to.exists(), "its own empty placeholder is removed");

    let placeholder = claimed(&to);
    fs::remove_dir(&to).unwrap();
    claimed(&to);
    over_placeholder(&gone, &to, placeholder).unwrap_err();
    assert!(to.is_dir(), "another process's folder stays");
}

#[cfg(unix)]
#[test]
fn without_the_primitive_a_file_moves_only_onto_a_free_name() {
    let temp = tempfile::tempdir().unwrap();
    let (from, to) = (temp.path().join("a.fits"), temp.path().join("b.fits"));
    fs::write(&from, b"ours").unwrap();
    fs::write(&to, b"theirs").unwrap();
    let error = without_noreplace(&from, &to, true).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
    assert_eq!(fs::read(&to).unwrap(), b"theirs");
    fs::remove_file(&to).unwrap();
    without_noreplace(&from, &to, true).unwrap();
    assert!(!from.exists());
    assert_eq!(fs::read(&to).unwrap(), b"ours");
}

/// A source file and the free name a move targets.
#[cfg(unix)]
fn file_in(temp: &tempfile::TempDir) -> (PathBuf, PathBuf) {
    let (from, to) = (temp.path().join("notes.txt"), temp.path().join("moved.txt"));
    fs::write(&from, b"the user's notes").unwrap();
    (from, to)
}

#[cfg(unix)]
#[test]
fn a_verified_copy_moves_the_bytes_and_the_modification_time() {
    let temp = tempfile::tempdir().unwrap();
    let (from, to) = file_in(&temp);
    let modified = fs::metadata(&from).unwrap().modified().unwrap();
    let copied = copy_onto_new(&from, &to).unwrap();
    remove_source(&from, &to, copied).unwrap();
    assert!(!from.exists());
    assert_eq!(fs::read(&to).unwrap(), b"the user's notes");
    assert_eq!(fs::metadata(&to).unwrap().modified().unwrap(), modified);
}

#[cfg(unix)]
#[test]
fn a_verified_copy_never_replaces_an_existing_file() {
    let temp = tempfile::tempdir().unwrap();
    let (from, to) = file_in(&temp);
    fs::write(&to, b"theirs").unwrap();
    let Err(error) = copy_onto_new(&from, &to) else { panic!("not refused") };
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
    assert_eq!(fs::read(&from).unwrap(), b"the user's notes");
    assert_eq!(fs::read(&to).unwrap(), b"theirs");
}

/// Interrupted after the copy was verified, before the source was
/// removed: both hold the bytes, and a retry replaces and loses nothing.
#[cfg(unix)]
#[test]
fn a_retry_after_the_copy_but_before_the_source_removal_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let (from, to) = file_in(&temp);
    drop(copy_onto_new(&from, &to).unwrap());
    for retry in [rename_noreplace as fn(&Path, &Path) -> io::Result<()>, without_primitive] {
        let error = retry(&from, &to).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
        assert_eq!(fs::read(&from).unwrap(), b"the user's notes");
        assert_eq!(fs::read(&to).unwrap(), b"the user's notes");
    }
}

/// Interrupted while copying: the unfinished copy at `to` and the intact
/// source both stay, and a retry replaces and loses nothing.
#[cfg(unix)]
#[test]
fn a_retry_after_an_interrupted_copy_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let (from, to) = file_in(&temp);
    fs::write(&to, b"the user's").unwrap();
    for retry in [rename_noreplace as fn(&Path, &Path) -> io::Result<()>, without_primitive] {
        let error = retry(&from, &to).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
        assert_eq!(fs::read(&from).unwrap(), b"the user's notes");
        assert_eq!(fs::read(&to).unwrap(), b"the user's");
    }
}

#[cfg(unix)]
#[test]
fn a_failed_copy_removes_only_the_file_it_created_and_keeps_the_source() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let (from, to) = file_in(&temp);
    fs::set_permissions(&from, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::File::open(&from).is_ok() {
        // A volume mounted without owners (exFAT `noowners`) ignores the
        // mode, so the source can't be made unreadable there.
        eprintln!("skipped: {} ignores file modes", temp.path().display());
        return;
    }
    let failed = copy_onto_new(&from, &to);
    fs::set_permissions(&from, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(failed.is_err(), "the source can't be read");
    assert!(!to.exists(), "the created file is removed");
    assert_eq!(fs::read(&from).unwrap(), b"the user's notes");
}

#[cfg(unix)]
#[test]
fn a_source_replaced_after_the_copy_is_left_alone() {
    let temp = tempfile::tempdir().unwrap();
    let (from, to) = file_in(&temp);
    let copied = copy_onto_new(&from, &to).unwrap();
    fs::remove_file(&from).unwrap();
    fs::write(&from, b"another file").unwrap();
    remove_source(&from, &to, copied).unwrap();
    assert_eq!(fs::read(&from).unwrap(), b"another file");
    assert_eq!(fs::read(&to).unwrap(), b"the user's notes");
}

/// vmv9s: interrupted on the copy fallback after the source moved aside
/// ([`aside_of`]) and before it was unlinked. The source at its hidden
/// name is removed once proven to be the source whose bytes the copy
/// holds; a file under such a name that isn't the source, or a copy
/// that differs from it, leaves everything in place.
#[cfg(unix)]
#[test]
fn a_source_left_aside_is_removed_only_once_proven() {
    let temp = tempfile::tempdir().unwrap();
    let (from, to) = file_in(&temp);
    let source = super::super::observe_source(temp.path(), &from).unwrap();
    drop(copy_onto_new(&from, &to).unwrap());
    let theirs = aside_of(&from);
    fs::copy(&from, &theirs).unwrap();
    let aside = aside_of(&from);
    fs::rename(&from, &aside).unwrap();
    let other = temp.path().join("other.txt");
    fs::write(&other, b"the user's NOTES").unwrap();

    assert!(!remove_left_aside(temp.path(), &from, &source, &other), "the copy differs");
    assert!(aside.exists());
    assert!(remove_left_aside(temp.path(), &from, &source, &to));
    assert!(!aside.exists(), "the proven source is removed");
    assert!(!remove_left_aside(temp.path(), &from, &source, &to));
    assert_eq!(fs::read(&theirs).unwrap(), b"the user's notes", "their file stays");
    assert_eq!(fs::read(&to).unwrap(), b"the user's notes");
}

/// zx3l2: interrupted on the copy fallback after the source moved aside
/// and before it was unlinked, its copy then changed. The source proven
/// to be the recorded file goes back to its name; a file under such a
/// name that isn't the source stays where it is.
#[cfg(unix)]
#[test]
fn a_source_left_aside_its_copy_no_longer_holds_goes_back_to_its_name() {
    let temp = tempfile::tempdir().unwrap();
    let (from, to) = file_in(&temp);
    let source = super::super::observe_source(temp.path(), &from).unwrap();
    drop(copy_onto_new(&from, &to).unwrap());
    let theirs = aside_of(&from);
    fs::copy(&from, &theirs).unwrap();
    let aside = aside_of(&from);
    fs::rename(&from, &aside).unwrap();
    fs::write(&to, b"the user's edit").unwrap();

    assert!(!remove_left_aside(temp.path(), &from, &source, &to), "the copy differs");
    assert_eq!(restore_left_aside(temp.path(), &from, &source).unwrap(), Some(from.clone()));
    assert!(!aside.exists(), "nothing stays hidden");
    assert_eq!(fs::read(&from).unwrap(), b"the user's notes");
    assert_eq!(restore_left_aside(temp.path(), &from, &source).unwrap(), None);
    assert_eq!(fs::read(&theirs).unwrap(), b"the user's notes", "their file stays");
    assert_eq!(fs::read(&to).unwrap(), b"the user's edit");
}

/// zx3l2: the source left aside finds its name taken. A file there
/// holding exactly its bytes, the copy an interrupted put-back made,
/// already holds all of it, so it is removed; anything else keeps the
/// name, and the source takes a visible one beside it.
#[cfg(unix)]
#[test]
fn a_source_left_aside_whose_name_was_taken_never_stays_hidden() {
    let temp = tempfile::tempdir().unwrap();
    let (from, to) = file_in(&temp);
    let source = super::super::observe_source(temp.path(), &from).unwrap();
    drop(copy_onto_new(&from, &to).unwrap());
    let aside = aside_of(&from);
    fs::rename(&from, &aside).unwrap();
    fs::remove_file(&to).unwrap();
    fs::write(&from, b"another file").unwrap();
    let visible = temp.path().join("notes-2.txt");
    fs::write(&visible, b"theirs too").unwrap();

    let restored = restore_left_aside(temp.path(), &from, &source).unwrap();
    let at = temp.path().join("notes-3.txt");
    assert_eq!(restored, Some(at.clone()));
    assert!(!aside.exists(), "nothing stays hidden");
    assert_eq!(fs::read(&at).unwrap(), b"the user's notes");
    assert_eq!(fs::read(&from).unwrap(), b"another file", "their file keeps the name");
    assert_eq!(fs::read(&visible).unwrap(), b"theirs too");

    let source = super::super::observe_source(temp.path(), &at).unwrap();
    let aside = aside_of(&at);
    fs::rename(&at, &aside).unwrap();
    fs::copy(&aside, &at).unwrap();
    assert_eq!(restore_left_aside(temp.path(), &at, &source).unwrap(), Some(at.clone()));
    assert!(!aside.exists(), "the copy at its name holds all of it");
    assert_eq!(fs::read(&at).unwrap(), b"the user's notes");
}

/// The copy fallback of a put-back with `PlateVault` closing mid copy:
/// a file created at `to` holding the first half of `from`'s bytes.
/// `to` taken fails as the no-replace rename does.
#[cfg(unix)]
fn closed_mid_copy(from: &Path, to: &Path) -> io::Result<()> {
    let bytes = fs::read(from)?;
    let mut out = OpenOptions::new().write(true).create_new(true).open(to)?;
    out.write_all(&bytes[..bytes.len() / 2])?;
    panic!("PlateVault closed mid copy");
}

/// `F4ReviewCustody` on #1879 (3): a put-back on a volume with hard
/// links but no no-replace rename links the claimed name and then
/// unlinks the hidden one; `PlateVault` closing between the two leaves
/// both names on one file. The resumed put-back ends there: only the
/// claimed name stays, holding the bytes, and nothing stays hidden.
#[cfg(unix)]
#[test]
fn a_put_back_closed_between_its_link_and_unlink_ends_at_its_name() {
    let temp = tempfile::tempdir().unwrap();
    let (from, _) = file_in(&temp);
    let source = super::super::observe_source(temp.path(), &from).unwrap();
    let claim = restoring_of(&from, 1);
    fs::rename(&from, &claim).unwrap();
    fs::hard_link(&claim, &from).unwrap();

    assert_eq!(restore_left_aside(temp.path(), &from, &source).unwrap(), Some(from.clone()));
    let mut names: Vec<_> = fs::read_dir(temp.path())
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["notes.txt"], "one name, nothing hidden");
    assert_eq!(fs::read(&from).unwrap(), b"the user's notes");
}

/// `F4ReviewCustody` on #1879 (2): a source put back where its name was
/// taken, on a volume where the put-back is a copy, with `PlateVault`
/// closing mid copy. The next put-back removes the unfinished copy at
/// the name it took and finishes there, so no truncated file is left in
/// sight looking like the user's, and nothing stays hidden.
#[cfg(unix)]
#[test]
fn a_put_back_closed_mid_copy_leaves_no_unfinished_copy_in_sight() {
    let temp = tempfile::tempdir().unwrap();
    let (from, _) = file_in(&temp);
    let source = super::super::observe_source(temp.path(), &from).unwrap();
    fs::rename(&from, aside_of(&from)).unwrap();
    fs::write(&from, b"another file").unwrap();
    let closed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        restore_left_aside_with(temp.path(), &from, &source, closed_mid_copy)
    }));
    assert!(closed.is_err(), "closed mid copy");

    let visible = temp.path().join("notes-2.txt");
    assert_eq!(restore_left_aside(temp.path(), &from, &source).unwrap(), Some(visible.clone()));
    assert_eq!(fs::read(&visible).unwrap(), b"the user's notes");
    assert!(!temp.path().join("notes-3.txt").exists(), "no unfinished copy stays in sight");
    let hidden: Vec<_> = fs::read_dir(temp.path())
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name())
        .filter(|name| name.to_string_lossy().starts_with(".pv-"))
        .collect();
    assert!(hidden.is_empty(), "nothing stays hidden: {hidden:?}");
    assert_eq!(fs::read(&from).unwrap(), b"another file");
}

/// zx3l2: a partial installed by copy, interrupted after the copy was
/// verified and before the partial was unlinked, leaves the partial
/// moved aside beside the copy. It is removed once the copy holds its
/// bytes and time; one beside a copy that differs, a link under such a
/// name, or a file under another name stays.
#[cfg(unix)]
#[test]
fn a_partial_left_aside_is_removed_only_beside_its_copy() {
    let temp = tempfile::tempdir().unwrap();
    let (partial, file) = (temp.path().join(".pv-x-1-abc.partial"), temp.path().join("a.fits"));
    fs::write(&partial, b"SIMPLE  =                    T").unwrap();
    drop(copy_onto_new(&partial, &file).unwrap());
    let aside = aside_of(&partial);
    fs::rename(&partial, &aside).unwrap();
    let other = temp.path().join("b.fits");
    fs::write(&other, b"SIMPLE  =                    F").unwrap();
    let link = aside_of(&partial);
    std::os::unix::fs::symlink(&file, &link).unwrap();
    let named = temp.path().join("a copy.fits");
    fs::copy(&aside, &named).unwrap();

    assert!(!remove_aside_of_copy(&aside, &other), "the copy differs");
    assert!(!remove_aside_of_copy(&link, &file), "a link is never taken for one");
    assert!(!remove_aside_of_copy(&named, &file), "not a name an aside takes");
    assert!(remove_aside_of_copy(&aside, &file));
    assert!(!aside.exists());
    assert!(fs::symlink_metadata(&link).is_ok() && named.exists());
    assert_eq!(fs::read(&file).unwrap(), b"SIMPLE  =                    T");
}

/// An xattr name of the user's on this platform.
#[cfg(any(target_os = "macos", target_os = "linux"))]
const USERS: &str = if cfg!(target_os = "linux") { "user.platevault" } else { "com.platevault" };

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_copy_that_cant_take_a_carried_xattr_fails_and_keeps_the_source() {
    fn refuse(_file: &fs::File, _name: &[u8], _value: &[u8]) -> io::Result<()> {
        Err(rustix::io::Errno::PERM.into())
    }
    let temp = tempfile::tempdir().unwrap();
    let (from, to) = file_in(&temp);
    // The precondition, not the behaviour under test: tmpfs before Linux
    // 6.6 keeps no `user.*` xattrs.
    match rustix::fs::setxattr(&from, USERS, b"tagged", rustix::fs::XattrFlags::empty()) {
        Ok(()) => {}
        Err(errno)
            if [rustix::io::Errno::NOTSUP, rustix::io::Errno::OPNOTSUPP].contains(&errno) =>
        {
            eprintln!("skipped: {} keeps no {USERS} xattr ({errno})", temp.path().display());
            return;
        }
        Err(errno) => panic!("{USERS} can't be set on {}: {errno}", from.display()),
    }
    let Err(error) = copy_onto_new_with(&from, &to, refuse) else { panic!("not refused") };
    assert_eq!(error.raw_os_error(), Some(rustix::io::Errno::PERM.raw_os_error()), "{error}");
    assert!(!to.exists(), "the copy is removed");
    assert_eq!(fs::read(&from).unwrap(), b"the user's notes");
    let mut value = [0_u8; 16];
    let len = rustix::fs::getxattr(&from, USERS, &mut value[..]).unwrap();
    assert_eq!(&value[..len], b"tagged", "the source keeps its xattr");
}

#[cfg(target_os = "linux")]
#[test]
fn only_the_user_namespace_is_carried() {
    assert!(carries(b"user.platevault"));
    for name in ["security.selinux", "trusted.overlay.opaque", "system.posix_acl_access"] {
        assert!(!carries(name.as_bytes()), "{name}");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn every_name_but_the_systems_is_carried() {
    for name in ["com.platevault", "com.apple.metadata:_kMDItemUserTags", "com.apple.quarantine"] {
        assert!(carries(name.as_bytes()), "{name}");
    }
    for name in [
        "com.apple.system.Security",
        "com.apple.rootless",
        "com.apple.macl",
        "com.apple.root.installed",
        "com.apple.provenance",
    ] {
        assert!(!carries(name.as_bytes()), "{name}");
    }
}

/// A value that grows after its size-0 query is asked for again, never
/// carried empty.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_value_that_grew_since_its_size_was_asked_is_read_again() {
    let mut answers = [Ok(0), Ok(6), Ok(6)].into_iter();
    let value = sized(|buffer| {
        answers.next().unwrap_or_else(|| {
            buffer.copy_from_slice(b"tagged");
            Ok(6)
        })
    })
    .unwrap();
    assert_eq!(value, b"tagged");
}

/// Apply's move of a ticked foreign file from `View (previous)/` into the
/// new `View/`, and its refusal where the new View holds the name.
#[cfg(unix)]
#[test]
fn apply_moves_a_ticked_foreign_file_and_never_over_an_entry() {
    use crate::apply::files::{foreign_files, move_foreign};
    use crate::{ForeignItem, ForeignItemFailure, ForeignItemState};

    let temp = tempfile::tempdir().unwrap();
    let (previous, view) = (temp.path().join("View (previous)"), temp.path().join("View"));
    fs::create_dir_all(previous.join("notes")).unwrap();
    fs::create_dir(&view).unwrap();
    fs::write(previous.join("notes/session.txt"), b"the user's notes").unwrap();
    // macOS also writes `._` AppleDouble files beside these on exFAT.
    let (path, evidence) = foreign_files(&previous, &std::collections::BTreeSet::new())
        .unwrap()
        .into_iter()
        .find(|(path, _)| path == Path::new("notes/session.txt"))
        .unwrap();
    let item = ForeignItem {
        seq: 0,
        path: NativePath::from_path(&path),
        evidence,
        ticked: true,
        state: ForeignItemState::Pending,
        reason: None,
    };

    let none = std::collections::BTreeSet::new();
    fs::create_dir(view.join("notes")).unwrap();
    fs::write(view.join("notes/session.txt"), b"placed").unwrap();
    let refused = move_foreign(&previous, &view, &none, &item, false);
    assert_eq!(
        (refused.state, refused.reason),
        (ForeignItemState::Failed, Some(ForeignItemFailure::NameTaken)),
        "{refused:?}"
    );
    assert_eq!(fs::read(view.join("notes/session.txt")).unwrap(), b"placed");
    assert_eq!(fs::read(previous.join("notes/session.txt")).unwrap(), b"the user's notes");

    fs::remove_file(view.join("notes/session.txt")).unwrap();
    let placed = std::collections::BTreeSet::from([PathBuf::from("notes/session.txt")]);
    let refused = move_foreign(&previous, &view, &placed, &item, false);
    assert_eq!(
        (refused.state, refused.reason),
        (ForeignItemState::Failed, Some(ForeignItemFailure::NameTaken)),
        "a placed name: {refused:?}"
    );
    assert!(!view.join("notes/session.txt").exists());

    let moved = move_foreign(&previous, &view, &none, &item, false);
    assert_eq!(moved.state, ForeignItemState::Moved, "{moved:?}");
    assert!(!previous.join("notes/session.txt").exists());
    assert_eq!(fs::read(view.join("notes/session.txt")).unwrap(), b"the user's notes");
}

/// nfsgg, e6tgr: where a file moves as a verified copy (macOS exFAT), a
/// resumed move whose destination this Apply's journal claimed removes
/// the unfinished copy an interruption left in the new View and moves
/// again, and one whose source is gone accepts the reviewed bytes there
/// though the copy has an identity of its own. Without the claim
/// (5u6x7), whatever is there stays and the name is taken.
#[cfg(unix)]
#[test]
fn a_resumed_foreign_move_redoes_an_unfinished_copy_and_accepts_a_finished_one() {
    use crate::apply::files::{foreign_files, move_foreign};
    use crate::{ForeignItem, ForeignItemState};

    let temp = tempfile::tempdir().unwrap();
    let (previous, view) = (temp.path().join("View (previous)"), temp.path().join("View"));
    fs::create_dir_all(previous.join("notes")).unwrap();
    fs::create_dir_all(view.join("notes")).unwrap();
    fs::write(previous.join("notes/session.txt"), b"the user's notes").unwrap();
    let (path, evidence) = foreign_files(&previous, &std::collections::BTreeSet::new())
        .unwrap()
        .into_iter()
        .find(|(path, _)| path == Path::new("notes/session.txt"))
        .unwrap();
    let item = ForeignItem {
        seq: 0,
        path: NativePath::from_path(&path),
        evidence,
        ticked: true,
        state: ForeignItemState::Pending,
        reason: None,
    };
    let none = std::collections::BTreeSet::new();
    let moved_to = view.join("notes/session.txt");
    fs::write(&moved_to, b"the user's").unwrap();
    let unclaimed = move_foreign(&previous, &view, &none, &item, false);
    assert_eq!(unclaimed.reason, Some(crate::ForeignItemFailure::NameTaken), "{unclaimed:?}");
    assert_eq!(fs::read(&moved_to).unwrap(), b"the user's", "never removed unclaimed");
    let moved = move_foreign(&previous, &view, &none, &item, true);
    assert_eq!(moved.state, ForeignItemState::Moved, "{moved:?}");
    assert_eq!(fs::read(&moved_to).unwrap(), b"the user's notes");
    assert!(!previous.join("notes/session.txt").exists());

    // The copy a volume without a no-replace rename makes: same bytes,
    // another file.
    fs::remove_file(&moved_to).unwrap();
    fs::write(&moved_to, b"the user's notes").unwrap();
    let resumed = move_foreign(&previous, &view, &none, &item, true);
    assert_eq!(resumed.state, ForeignItemState::Moved, "{resumed:?}");
    assert_eq!(fs::read(&moved_to).unwrap(), b"the user's notes");
}

/// The swap's first step, `View/` → `View (previous)/`, onto a name an
/// empty folder took after the swap checked it was free.
#[tokio::test]
async fn the_swap_reports_the_refusal_and_keeps_the_old_view() {
    use crate::apply::files::{move_aside, Aside, Attempt, Rename};

    for rename in [
        rename_noreplace as Rename,
        #[cfg(unix)]
        without_primitive,
    ] {
        let temp = tempfile::tempdir().unwrap();
        let (view, previous) = view_in(&temp);
        fs::create_dir(&previous).unwrap();
        let moved = move_aside(rename, &view, &previous).await;
        assert!(matches!(moved, Attempt::Ended(Aside::Failed)), "not refused: {moved:?}");
        kept(&view);
        assert_eq!(fs::read_dir(&previous).unwrap().count(), 0, "the empty folder stays");
    }
}

/// A transfer's destination below `temp`, its file, and a partial copy
/// recorded for it holding `bytes`, as `begin` and a fill leave it.
#[cfg(unix)]
fn partial_for(
    temp: &tempfile::TempDir,
    bytes: &[u8],
) -> (TransferDestination, PathBuf, WrittenCopy) {
    let destination = TransferDestination {
        root: NativePath::from_path(temp.path()),
        relative: NativePath::from_path(Path::new("night/Light_001.fits")),
    };
    let file = temp.path().join("night/Light_001.fits");
    let written = begin(Uuid::new_v4(), 1, &destination).unwrap();
    fill_partial(&written, 0, |out| out.write_all(bytes).map_err(|e| write_failed(&file, &e)))
        .unwrap();
    (destination, file, written)
}

/// A resumed copy whose folder became unreadable reports the OS error as
/// a write failure: the partial was not observed, so it is not drift.
/// A partial that was observed to be another file is drift.
#[cfg(unix)]
#[test]
fn a_resumed_partial_reports_an_unreadable_folder_as_a_write_failure_not_drift() {
    use std::os::unix::fs::PermissionsExt;

    if rustix::process::geteuid().is_root() {
        eprintln!("skipped: root reads every folder");
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let (_destination, file, written) = partial_for(&temp, b"half");
    let folder = file.parent().unwrap().to_path_buf();

    fs::set_permissions(&folder, fs::Permissions::from_mode(0o000)).unwrap();
    let unobserved = settle_partial(&written, 0);
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();

    let refusal = unobserved.unwrap_err();
    assert_eq!(refusal.code, ReasonCode::WriteFailed, "{refusal:?}");
    assert!(refusal.detail.contains("ermission denied"), "{refusal:?}");

    let partial = written.partial.to_path_buf().unwrap();
    let other = folder.join("other");
    fs::write(&other, b"theirs").unwrap();
    fs::rename(&other, &partial).unwrap();
    let refusal = settle_partial(&written, 0).unwrap_err();
    assert_eq!(refusal.code, ReasonCode::DestinationChanged, "{refusal:?}");
    assert_eq!(fs::read(&partial).unwrap(), b"theirs");
}

/// e6tgr: an install interrupted while it copied left an unfinished copy
/// of the partial at the destination. The next install removes it and
/// installs; anything else there stays and refuses the install.
#[cfg(unix)]
#[test]
fn an_install_removes_only_the_unfinished_copy_an_interruption_left() {
    let temp = tempfile::tempdir().unwrap();
    let (destination, file, written) = partial_for(&temp, b"the frame's bytes");
    fs::write(&file, b"theirs").unwrap();
    let refused = install(&destination, &written).unwrap_err();
    assert_eq!(refused.code, ReasonCode::DestinationOccupied, "{refused:?}");
    assert_eq!(fs::read(&file).unwrap(), b"theirs", "another file is never replaced");
    fs::remove_file(&file).unwrap();

    let (destination, file, written) = partial_for(&temp, b"the frame's bytes");
    fs::write(&file, b"the frame").unwrap();
    let installed = install(&destination, &written).unwrap();
    assert_eq!(fs::read(&file).unwrap(), b"the frame's bytes");
    let digest = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(b"the frame's bytes"));
    verify_bytes(&destination, &installed, 17, Some(&digest)).unwrap();
    assert!(!written.partial.to_path_buf().unwrap().exists(), "the partial is gone");
}

/// e6tgr: a resumed `Writing` item whose destination holds an unfinished
/// copy never takes it for the installed entry, though its identity may
/// match on a volume without stable file IDs: the install runs again.
#[cfg(unix)]
#[test]
fn a_resumed_write_reinstalls_over_an_unfinished_copy() {
    let temp = tempfile::tempdir().unwrap();
    let source_path = temp.path().join("Light_001.fits");
    fs::write(&source_path, b"the frame's bytes").unwrap();
    let source = crate::custody::observe_entry(&source_path).unwrap();
    let (destination, file, written) = partial_for(&temp, b"half");
    fs::write(&file, b"the fr").unwrap();
    let installed = write(&source, &destination, &written).unwrap();
    verify(&source, &destination, &installed).unwrap();
    assert_eq!(fs::read(&file).unwrap(), b"the frame's bytes");
}

#[cfg(unix)]
#[test]
fn only_a_prefix_of_the_file_counts_as_its_unfinished_copy() {
    let temp = tempfile::tempdir().unwrap();
    let (of, candidate) = (temp.path().join("of"), temp.path().join("candidate"));
    fs::write(&of, b"the frame's bytes").unwrap();
    for (theirs, kept) in
        [(&b"the frame's bytes and more"[..], "longer"), (&b"the frAme"[..], "different bytes")]
    {
        fs::write(&candidate, theirs).unwrap();
        assert!(!remove_unfinished_copy(&candidate, &of), "{kept}");
        assert_eq!(fs::read(&candidate).unwrap(), theirs, "{kept}");
    }
    fs::remove_file(&candidate).unwrap();
    // exFAT makes neither links nor hard links.
    if std::os::unix::fs::symlink(&of, &candidate).is_ok() {
        assert!(!remove_unfinished_copy(&candidate, &of), "a link is never removed");
        fs::remove_file(&candidate).unwrap();
    }
    if fs::hard_link(&of, &candidate).is_ok() {
        assert!(!remove_unfinished_copy(&candidate, &of), "nor the file itself");
        fs::remove_file(&candidate).unwrap();
    }
    fs::write(&candidate, b"the frame").unwrap();
    assert!(remove_unfinished_copy(&candidate, &of));
    assert!(!candidate.exists());
    assert_eq!(fs::read(&of).unwrap(), b"the frame's bytes");
}

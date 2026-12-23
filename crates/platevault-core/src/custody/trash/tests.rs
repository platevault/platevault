// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

#[cfg(windows)]
#[test]
fn windows_recycle_bin_query_refuses_non_drive_device_paths() {
    for path in
        [Path::new(r"\\.\C:\x"), Path::new(r"\\?\Volume{00000000-0000-0000-0000-000000000000}\x")]
    {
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
fn reviewed_frame_and_stranger(
) -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf, EntryEvidence) {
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
    let (temp, entry, stranger, source) = reviewed_frame_and_stranger();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    let trash = SystemTrash::with_data_home(root.join("share"));
    std::fs::rename(&stranger, &entry).unwrap();
    let reviewed = |staged: &Path| super::super::reviewed_at(&source, staged);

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
    let (temp, entry, stranger, source) = reviewed_frame_and_stranger();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    let trash = SystemTrash::with_data_home(root.join("share"));
    std::fs::rename(&stranger, &entry).unwrap();
    let reviewed = |staged: &Path| {
        let holds = super::super::reviewed_at(&source, staged);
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
    let (temp, entry, stranger, source) = reviewed_frame_and_stranger();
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

/// A trash that lets another entry take the path before its own move, and
/// a third entry take the path once the adapter finds the stranger, so it
/// cannot go back.
#[cfg(target_os = "linux")]
struct SwappedFirst {
    inner: SystemTrash,
    stranger: std::path::PathBuf,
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
            if !holds {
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
    let (temp, entry, stranger, source) = reviewed_frame_and_stranger();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    let trash = SwappedFirst { inner: SystemTrash::with_data_home(root.join("share")), stranger };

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

/// The path a failed put-back's detail names as last known.
#[cfg(target_os = "linux")]
fn last_known(detail: &str) -> std::path::PathBuf {
    let (_, path) = detail.rsplit_once("last known at ").expect(detail);
    std::path::PathBuf::from(path)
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
    let (temp, entry, stranger, source) = reviewed_frame_and_stranger();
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
    let reviewed = |staged: &Path| super::super::reviewed_at(&source, staged);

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
    let records =
        std::fs::read_dir(root.join("share/Trash/info")).map(Iterator::count).unwrap_or_default();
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
            check!(!at.starts_with(root.join("share")), "{}: named {}", case.name, at.display());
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
            check!(at.file_name() == entry.file_name(), "{}: named {}", case.name, at.display());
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
        Err(MoveRefused::TrashedUnverified(detail)) => {
            check!(false, "{}: unverified: {detail}", case.name);
        }
        Err(MoveRefused::Refused(detail)) => {
            check!(!case.reviewed_trashed, "{}: {detail}", case.name);
            check!(std::fs::symlink_metadata(entry).is_ok(), "{}: {detail}", case.name);
            check!(staging.is_empty(), "{}: staging folder left: {staging:?}", case.name);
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
    let records =
        std::fs::read_dir(root.join("share/Trash/info")).map(Iterator::count).unwrap_or_default();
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
    let (temp, entry, _stranger, source) = reviewed_frame_and_stranger();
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
    let reviewed = |staged: &Path| {
        checked.borrow_mut().push(staged.to_path_buf());
        super::super::reviewed_at(&source, staged)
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
    let (temp, entry, _stranger, source) = reviewed_frame_and_stranger();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    let trash = faulty(&root, |from: &Path, to: &Path| {
        (step_of(from, to) == Step::IntoTrash).then_some(rustix::io::Errno::IO)
    });
    let reviewed = |staged: &Path| super::super::reviewed_at(&source, staged);

    let outcome = trash.move_to_trash(&entry, &reviewed);

    assert!(matches!(outcome, Err(MoveRefused::Refused(_))), "{outcome:?}");
    assert_eq!(std::fs::read(&entry).unwrap(), b"frame", "the original path holds the entry");
    assert_eq!(beside(&entry), ["light_001.fits", "stranger.fits"], "no staging folder");
    assert!(trashed(&root).is_empty(), "{:?}", trashed(&root));
}

/// A Trash whose `act` runs once the entry has been renamed into it, with
/// the path it landed at.
#[cfg(target_os = "linux")]
fn after_trash(root: &Path, act: impl Fn(&Path) + Send + Sync + 'static) -> SystemTrash {
    SystemTrash {
        data_home: Some(root.join("share")),
        fault: None,
        after_trash: Some(Box::new(act)),
    }
}

/// The `.trashinfo` record of the Trash entry at `destination`.
#[cfg(target_os = "linux")]
fn record_of(destination: &Path) -> std::path::PathBuf {
    let mut name = destination.file_name().unwrap().to_owned();
    name.push(".trashinfo");
    destination.parent().and_then(Path::parent).unwrap().join("info").join(name)
}

/// A rename into the Trash that succeeded is a move only if the entry and
/// its restore record are found in the Trash afterwards: one that left
/// the Trash again (the user emptying it, a cleaner running) leaves the
/// move unverified, and `retire` keeps the item uncertain though the
/// source path is empty.
#[cfg(target_os = "linux")]
#[test]
fn linux_an_entry_gone_from_the_trash_after_the_rename_is_unverified() {
    let gone: [(&str, fn(&Path)); 2] = [
        ("the entry", |destination| std::fs::remove_file(destination).unwrap()),
        ("its record", |destination| std::fs::remove_file(record_of(destination)).unwrap()),
    ];
    for (what, act) in gone {
        let (temp, entry, _stranger, source) = reviewed_frame_and_stranger();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let reviewed = |staged: &Path| super::super::reviewed_at(&source, staged);

        let outcome = after_trash(&root, act).move_to_trash(&entry, &reviewed);

        let Err(MoveRefused::TrashedUnverified(detail)) = outcome else {
            panic!("{what} gone from the Trash must not read as moved: {outcome:?}");
        };
        assert!(detail.contains("cannot be found there afterwards"), "{what}: {detail}");
        assert!(detail.contains("what is in the Trash is not known"), "{what}: {detail}");

        let (temp, _entry, _stranger, source) = reviewed_frame_and_stranger();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let outcome = retire(&after_trash(&root, act), &source, &[], || Ok(()));
        let Retirement::Uncertain(reason) = outcome else {
            panic!("{what} gone from the Trash must leave the item uncertain, not moved");
        };
        assert_eq!(reason.code, ReasonCode::TrashFailed, "{what}: {}", reason.detail);
        assert_eq!(reason.now_at, None, "{what}: {}", reason.detail);
    }
}

/// A lookup in the Trash that fails with an I/O error proves nothing
/// either way: the item is uncertain with the error, never moved.
#[cfg(target_os = "linux")]
#[test]
fn linux_a_failed_lookup_in_the_trash_leaves_the_item_uncertain() {
    use std::os::unix::fs::PermissionsExt;

    if rustix::process::geteuid().is_root() {
        eprintln!("skipped: root reads every folder");
        return;
    }
    let (temp, _entry, _stranger, source) = reviewed_frame_and_stranger();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    let files = root.join("share/Trash/files");
    let closed = files.clone();
    let trash = after_trash(&root, move |_| {
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o000)).unwrap();
    });

    let outcome = retire(&trash, &source, &[], || Ok(()));
    std::fs::set_permissions(&files, std::fs::Permissions::from_mode(0o700)).unwrap();

    let Retirement::Uncertain(reason) = outcome else {
        panic!("a lookup that failed must not read as moved");
    };
    assert_eq!(reason.code, ReasonCode::TrashFailed, "{}", reason.detail);
    assert!(reason.detail.contains("ermission denied"), "{}", reason.detail);
    assert_eq!(std::fs::read(files.join("light_001.fits")).unwrap(), b"frame");
}

/// A reviewed frame on a fake removable volume, which keeps no stable
/// file IDs, and a stranger of the same size and modification time: a
/// writer's replacement that stats and identity cannot tell apart, so only
/// the reviewed SHA-256 can.
#[cfg(target_os = "linux")]
fn reviewed_frame_and_lookalike_on_removable_volume() -> (
    tempfile::TempDir,
    std::path::PathBuf,
    std::path::PathBuf,
    EntryEvidence,
    crate::testing::volumes::Guard,
) {
    let temp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    let removable = crate::testing::volumes::on(
        &root,
        crate::testing::volumes::VolumeSpec::removable("0000-0001"),
    );
    let entry = root.join("light_001.fits");
    std::fs::write(&entry, b"frame").unwrap();
    let reviewed = super::super::observe(&entry, None).unwrap();
    assert!(!reviewed.fingerprint.identity.volume.file_ids_stable);
    let lookalike = root.join("lookalike.fits");
    std::fs::write(&lookalike, b"other").unwrap();
    let modified = std::fs::metadata(&entry).unwrap().modified().unwrap();
    std::fs::File::options().write(true).open(&lookalike).unwrap().set_modified(modified).unwrap();
    (temp, entry, lookalike, reviewed, removable)
}

/// Another program writes the published path after `retire`'s own checks
/// and before the move (NINA saving a frame under the same name, same
/// size and time): the entry staged for the Trash is not the reviewed one,
/// so it is put back, the item reports drift, and the Trash stays empty.
/// Only the staged SHA-256 tells the writer's bytes apart here.
#[cfg(target_os = "linux")]
#[test]
fn retire_never_trashes_an_entry_a_writer_replaced_after_the_checks() {
    let (temp, entry, lookalike, source, _volume) =
        reviewed_frame_and_lookalike_on_removable_volume();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    let published = entry.clone();
    let trash = faulty(&root, move |from: &Path, to: &Path| {
        if step_of(from, to) == Step::MakeStage {
            std::fs::rename(&lookalike, &published).unwrap();
        }
        None
    });

    let outcome = retire(&trash, &source, &[], || Ok(()));

    let Retirement::Blocked(reason) = outcome else {
        panic!("the writer's entry must block the item");
    };
    assert_eq!(reason.code, ReasonCode::SourceDrift, "{}", reason.detail);
    assert!(reason.detail.contains("SHA-256 differs"), "{}", reason.detail);
    assert_eq!(std::fs::read(&entry).unwrap(), b"other", "the writer's bytes survive");
    assert_eq!(beside(&entry), ["light_001.fits"], "no staging folder");
    assert!(trashed(&root).is_empty(), "{:?}", trashed(&root));
}

/// Takes every read permission from the entry once `retire`'s own checks
/// have read it, so the check of the staged entry cannot read its bytes.
#[cfg(target_os = "linux")]
fn unreadable_once_staging_starts(
    root: &Path,
    entry: &Path,
    also_fail: Option<Step>,
) -> SystemTrash {
    use std::os::unix::fs::PermissionsExt;

    let entry = entry.to_path_buf();
    faulty(root, move |from: &Path, to: &Path| {
        let step = step_of(from, to);
        if step == Step::MakeStage {
            std::fs::set_permissions(&entry, std::fs::Permissions::from_mode(0o000)).unwrap();
        }
        (Some(step) == also_fail).then_some(rustix::io::Errno::IO)
    })
}

/// An unchanged entry whose bytes cannot be read at the check is not
/// drift: nothing enters the Trash, the entry is put back, and the item
/// is blocked as unreadable with the read's cause.
#[cfg(target_os = "linux")]
#[test]
fn retire_reports_a_failed_read_of_an_unchanged_entry_as_unreadable_not_drift() {
    use std::os::unix::fs::PermissionsExt;

    if rustix::process::geteuid().is_root() {
        eprintln!("skipped: root reads every file");
        return;
    }
    let (temp, entry, _lookalike, source, _volume) =
        reviewed_frame_and_lookalike_on_removable_volume();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    let trash = unreadable_once_staging_starts(&root, &entry, None);

    let outcome = retire(&trash, &source, &[], || Ok(()));
    std::fs::set_permissions(&entry, std::fs::Permissions::from_mode(0o600)).unwrap();

    let Retirement::Blocked(reason) = outcome else {
        panic!("a failed read must refuse the move with the entry put back");
    };
    assert_eq!(reason.code, ReasonCode::SourceUnavailable, "{}", reason.detail);
    assert!(reason.detail.contains("ermission denied"), "{}", reason.detail);
    assert!(!reason.detail.contains("is not the reviewed entry"), "{}", reason.detail);
    assert_eq!(std::fs::read(&entry).unwrap(), b"frame", "the entry is put back");
    assert!(super::super::in_place(&source), "the reviewed entry is at its path");
    assert_eq!(beside(&entry), ["light_001.fits", "lookalike.fits"], "no staging folder");
    assert_nothing_trashed_nothing_lost(&root, &[b"frame", b"other"]);
}

/// A failed read of the staged entry, then a put-back that fails too: the
/// stop code stays `PutBackFailed`, the read's cause is kept, the entry
/// survives in its staging folder and the Trash stays empty.
#[cfg(target_os = "linux")]
#[test]
fn retire_keeps_a_failed_read_when_the_put_back_also_fails() {
    use std::os::unix::fs::PermissionsExt;

    if rustix::process::geteuid().is_root() {
        eprintln!("skipped: root reads every file");
        return;
    }
    let (temp, entry, _lookalike, source, _volume) =
        reviewed_frame_and_lookalike_on_removable_volume();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    let trash = unreadable_once_staging_starts(&root, &entry, Some(Step::OutOfStage));

    let outcome = retire(&trash, &source, &[], || Ok(()));

    let Retirement::Uncertain(reason) = outcome else {
        panic!("a failed put-back must be uncertain");
    };
    assert_eq!(reason.code, ReasonCode::PutBackFailed, "{}", reason.detail);
    assert_eq!(reason.now_at, None, "{}", reason.detail);
    assert!(reason.detail.contains("ermission denied"), "{}", reason.detail);
    let staged = last_known(&reason.detail);
    assert_in_staging_folder(&staged, &root);
    std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(std::fs::read(&staged).unwrap(), b"frame", "{}", reason.detail);
    assert!(std::fs::symlink_metadata(&entry).is_err(), "the path is free");
    assert!(trashed(&root).is_empty(), "{:?}", trashed(&root));
}

/// After a move the adapter reported as done or refused, each reason says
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
    assert!(failed.contains("could not be observed afterwards (Permission denied)"), "{failed}");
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
/// decides the whole outcome and the check read's cause survives every
/// answer: a second observation could disagree with the first and
/// replace the cause with the generic refusal.
#[test]
fn settle_observes_the_entry_once_and_keeps_the_check_reads_cause() {
    let path = Path::new("/library/light_001.fits");
    let unread = || Some(Rejected::Unread("metadata (Permission denied)".into()));
    let observed = |refused: Option<&str>, rejected: Option<Rejected>, answer: bool| {
        let calls = std::cell::Cell::new(0_u32);
        let outcome = settle(path, refused.map(str::to_owned), Observed::Present, rejected, || {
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
        assert!(reason.detail.contains("not proven to be the checked one"), "{}", reason.detail);
        assert_eq!(reason.now_at, None, "{}", reason.detail);

        let (blocked, reason, calls) = observed(refusal, None, true);
        assert_eq!((blocked, calls), (true, 1), "read, in place");
        assert_eq!(reason.code, ReasonCode::TrashFailed, "{}", reason.detail);

        let (blocked, reason, calls) = observed(refusal, None, false);
        assert_eq!((blocked, calls), (false, 1), "read, not in place");
        assert_eq!(reason.code, ReasonCode::TrashFailed, "{}", reason.detail);
    }
}

/// A failed check read keeps its cause when the path afterwards holds
/// nothing or cannot be observed, and `settle` reports from what it has:
/// it never observes the entry again.
#[test]
fn settle_keeps_the_check_reads_cause_when_the_path_is_empty_or_unobserved() {
    let path = Path::new("/library/light_001.fits");
    let unread = || Some(Rejected::Unread("metadata denied".into()));
    let never = || -> bool { panic!("settle must not observe the entry again") };
    let uncertain = |outcome: Retirement| match outcome {
        Retirement::Uncertain(reason) => {
            assert_eq!(reason.code, ReasonCode::SourceUnavailable, "{}", reason.detail);
            assert_eq!(reason.now_at, None, "{}", reason.detail);
            assert!(reason.detail.contains("metadata denied"), "{}", reason.detail);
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

/// An I/O error moving the checked entry into the Trash, then another
/// returning it to its free path: it stays in its staging folder,
/// never in the Trash, and the refusal names that real path.
#[cfg(target_os = "linux")]
#[test]
fn linux_move_keeps_the_entry_in_its_staging_folder_when_trash_and_return_fail() {
    let (temp, entry, _stranger, source) = reviewed_frame_and_stranger();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    let trash = faulty(&root, |from: &Path, to: &Path| {
        matches!(step_of(from, to), Step::IntoTrash | Step::OutOfStage)
            .then_some(rustix::io::Errno::IO)
    });
    let reviewed = |staged: &Path| super::super::reviewed_at(&source, staged);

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
    let (temp, _entry, _stranger, source) = reviewed_frame_and_stranger();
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
    let (temp, _entry, _stranger, source) = reviewed_frame_and_stranger();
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

/// A volume without a no-replace rename refuses the move as unsupported:
/// nothing is linked, unlinked or trashed, and the entry stays.
#[cfg(target_os = "linux")]
#[test]
fn retire_refuses_a_volume_without_a_no_replace_rename() {
    let (temp, entry, _stranger, source) = reviewed_frame_and_stranger();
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

// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;
use std::cell::{Cell, RefCell};

thread_local! {
    /// A folder this thread's checks see on another volume, as a mount
    /// below the Calibration location would be.
    static FOREIGN: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    static FOLDER_SYNCS: Cell<usize> = const { Cell::new(0) };
    /// Folder syncs still to fail on this thread.
    static FAIL_SYNCS: Cell<usize> = const { Cell::new(0) };
}

/// The identity a level's volume check sees (`FOREIGN` reads as another
/// volume).
pub(super) fn seen_level(path: &Path, identity: &crate::FileIdentity) -> crate::FileIdentity {
    let mut seen = identity.clone();
    if FOREIGN.with_borrow(|foreign| foreign.as_deref() == Some(path)) {
        seen.volume.stable_id = Some("ANOTHER-VOLUME".into());
    }
    seen
}

thread_local! {
    static FAIL_REMOVAL: Cell<bool> = const { Cell::new(false) };
}

pub(super) fn fail_attempt_removal() -> std::io::Result<()> {
    if FAIL_REMOVAL.replace(false) {
        return Err(std::io::Error::other("a test failed the removal"));
    }
    Ok(())
}

pub(super) fn count_folder_sync() -> Result<(), StepError> {
    if FAIL_SYNCS.get() > 0 {
        FAIL_SYNCS.set(FAIL_SYNCS.get() - 1);
        return Err(import_error("a test failed the folder sync"));
    }
    FOLDER_SYNCS.set(FOLDER_SYNCS.get() + 1);
    Ok(())
}

/// `folder` as a registered Calibration location.
fn root_at(folder: &Path) -> CalibrationRoot {
    let identity = crate::inventory::observe_folder_identity(folder).unwrap();
    CalibrationRoot {
        path: folder.to_path_buf(),
        location: crate::Location {
            id: Uuid::new_v4(),
            name: "Calibration".into(),
            path: NativePath::from_path(folder),
            role: LocationRole::Calibration,
            identity,
            decision_revision: 1,
            availability: Availability::Available,
            free_bytes: None,
            used_bytes: None,
            low_space: None,
            last_observed_at: None,
            lifecycle: LocationLifecycle::Active,
            volume_kind: crate::VolumeKind::Local,
        },
    }
}

/// Stage `source` for `target` under a fresh journaled staging name.
fn stage(
    root: &CalibrationRoot,
    source: &Path,
    target: &Path,
    expected: Option<&str>,
) -> Result<(PathBuf, crate::ObservationFingerprint), StepError> {
    let staging = target
        .parent()
        .unwrap()
        .join(format!(".platevault-import-{}.partial", Uuid::new_v4().simple()));
    stage_copy(root, source, &staging, expected, &mut |_| {})
}

/// The process journal an install of `staging` at `target` runs under.
fn journaled(
    target: &Path,
    staging: &Path,
    staged: &crate::ObservationFingerprint,
) -> CalibrationProcess {
    let mut process = CalibrationProcess::awaiting_stack(Uuid::new_v4(), InputKind::Dark, "t");
    process.import_target = Some(NativePath::from_path(target));
    process.import_staging = Some(NativePath::from_path(staging));
    process.import_staged = Some(staged.clone());
    process
}

fn staged_master(folder: &Path) -> (PathBuf, PathBuf, crate::ObservationFingerprint) {
    let (source, target) = (folder.join("source.fits"), folder.join("Masters/master.fits"));
    fs::write(&source, b"master bytes").unwrap();
    let (staging, staged) = stage(&root_at(folder), &source, &target, None).unwrap();
    let placed =
        place(&root_at(folder), &staging, &target, &staged, &journaled(&target, &staging, &staged))
            .unwrap();
    finish_install(&root_at(folder), &target, placed.import_installed.as_ref().unwrap()).unwrap();
    (source, target, staged)
}

/// Review 5, blocker 9: a resumed Import counts its own install only
/// once the install's sync succeeds again; a failed sync fails Import.
#[test]
fn a_resumed_install_counts_only_after_its_sync() {
    let temp = tempfile::tempdir().unwrap();
    let (_, target, staged) = staged_master(temp.path());
    let failing: SyncInstall = |_, _| Err(import_error("the volume refused the flush"));
    let error =
        resume_install(&root_at(temp.path()), &target, None, Some(&staged), None, false, failing)
            .err()
            .expect("a failed sync fails the resumed Import");
    assert_eq!(error.reason, ProcessReason::ImportFailed, "{}", error.detail);
    let resumed = resume_install(
        &root_at(temp.path()),
        &target,
        None,
        Some(&staged),
        None,
        false,
        sync_install,
    )
    .unwrap();
    assert!(matches!(resumed, Resume::Installed(..)));
}

/// Review 5, blocker 3: an install never replaces an entry that
/// appeared at its target; the entry's bytes stay.
#[test]
fn an_install_onto_a_taken_name_is_name_taken() {
    let temp = tempfile::tempdir().unwrap();
    let (source, target) = (temp.path().join("source.fits"), temp.path().join("master.fits"));
    fs::write(&source, b"master bytes").unwrap();
    let (staging, staged) = stage(&root_at(temp.path()), &source, &target, None).unwrap();
    fs::write(&target, b"someone else's").unwrap();
    let process = journaled(&target, &staging, &staged);
    let error = place(&root_at(temp.path()), &staging, &target, &staged, &process).unwrap_err();
    assert_eq!(error.reason, ProcessReason::NameTaken);
    assert_eq!(fs::read(&target).unwrap(), b"someone else's");
}

/// Review 6, blocker 3: the flush handle can write, which Windows'
/// `FlushFileBuffers` needs; a read-only handle cannot. It changes
/// nothing in the file.
#[cfg(windows)]
#[test]
fn the_flush_handle_is_write_capable() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("master.fits");
    fs::write(&file, b"master bytes").unwrap();
    let len = fs::metadata(&file).unwrap().len();
    assert!(fs::File::open(&file).unwrap().set_len(len).is_err(), "read-only control");
    flush_handle(&file).unwrap().set_len(len).expect("the flush handle can write");
    assert_eq!(fs::read(&file).unwrap(), b"master bytes");
}

/// Review 6, blocker 3, on Windows: both the initial install and its
/// resume flush the installed file.
#[cfg(windows)]
#[test]
fn windows_flushes_the_install_and_its_resume() {
    let temp = tempfile::tempdir().unwrap();
    let (_, target, staged) = staged_master(temp.path());
    sync_install(&fs::File::open(&target).unwrap(), &target).expect("the initial install flushes");
    let resumed = resume_install(
        &root_at(temp.path()),
        &target,
        None,
        Some(&staged),
        None,
        false,
        sync_install,
    )
    .unwrap();
    assert!(matches!(resumed, Resume::Installed(..)));
}

/// Review 6, blocker 4: an install copied onto its target (a volume
/// without a no-replace rename) has an identity of its own. Resume takes
/// it as this process's only through the journaled install; the same
/// bytes under another identity stay `NameTaken`.
#[test]
fn a_journaled_copied_install_resumes_and_same_bytes_do_not() {
    let temp = tempfile::tempdir().unwrap();
    let (source, target) = (temp.path().join("source.fits"), temp.path().join("master.fits"));
    fs::write(&source, b"master bytes").unwrap();
    let (staging, staged) = stage(&root_at(temp.path()), &source, &target, None).unwrap();
    // The copy fallback: a new object at the target, the stage gone.
    fs::copy(&staging, &target).unwrap();
    fs::remove_file(&staging).unwrap();
    let installed = crate::ObservationFingerprint {
        content_sha256: staged.content_sha256.clone(),
        ..InventoryProbe::default().fingerprint(&target).unwrap()
    };
    assert_ne!(installed.identity, staged.identity);
    let lookalike = temp.path().join("lookalike.fits");
    fs::copy(&target, &lookalike).unwrap();
    let other = crate::ObservationFingerprint {
        content_sha256: staged.content_sha256.clone(),
        ..InventoryProbe::default().fingerprint(&lookalike).unwrap()
    };
    for owned in [None, Some(&other)] {
        let error = resume_install(
            &root_at(temp.path()),
            &target,
            Some(&staging),
            Some(&staged),
            owned,
            false,
            sync_install,
        )
        .err()
        .expect("same bytes alone are not this install");
        assert_eq!(error.reason, ProcessReason::NameTaken);
    }
    let resumed = resume_install(
        &root_at(temp.path()),
        &target,
        Some(&staging),
        Some(&staged),
        Some(&installed),
        false,
        sync_install,
    )
    .unwrap();
    assert!(matches!(resumed, Resume::Installed(..)));
    assert_eq!(fs::read(&target).unwrap(), b"master bytes");
}

/// Review 6, blocker 4: the install journals the object it put at the
/// target.
#[test]
fn the_install_journals_its_target_object() {
    let temp = tempfile::tempdir().unwrap();
    let (source, target) = (temp.path().join("source.fits"), temp.path().join("master.fits"));
    fs::write(&source, b"master bytes").unwrap();
    let (staging, staged) = stage(&root_at(temp.path()), &source, &target, None).unwrap();
    let placed = place(
        &root_at(temp.path()),
        &staging,
        &target,
        &staged,
        &journaled(&target, &staging, &staged),
    )
    .unwrap();
    let installed = placed.import_installed.expect("the install is journaled");
    assert_eq!(
        installed.identity,
        InventoryProbe::default().fingerprint(&target).unwrap().identity
    );
    assert_eq!(installed.content_sha256, staged.content_sha256);
}

/// Review 6, blocker 5: right before the move, a stage that is no longer
/// the journaled object, or a journal that no longer names it, stays
/// where it is and nothing is installed.
#[test]
fn a_changed_stage_stays_where_it_is() {
    let temp = tempfile::tempdir().unwrap();
    let (source, target) = (temp.path().join("source.fits"), temp.path().join("master.fits"));
    fs::write(&source, b"master bytes").unwrap();
    let (staging, staged) = stage(&root_at(temp.path()), &source, &target, None).unwrap();
    let process = journaled(&target, &staging, &staged);

    let mut moved_on = process.clone();
    moved_on.import_staging = Some(NativePath::from_path(&temp.path().join("other.partial")));
    assert!(place(&root_at(temp.path()), &staging, &target, &staged, &moved_on).is_err());
    assert!(staging.exists() && !target.exists());

    fs::remove_file(&staging).unwrap();
    fs::write(&staging, b"other bytes!").unwrap();
    let error = place(&root_at(temp.path()), &staging, &target, &staged, &process).unwrap_err();
    assert_eq!(error.reason, ProcessReason::ImportFailed, "{}", error.detail);
    assert_eq!(fs::read(&staging).unwrap(), b"other bytes!");
    assert!(!target.exists());
}

/// Review 7, blocker 1: a missing Calibration folder is not recreated,
/// and neither it nor a replacement folder at its path gets a stage or
/// an install.
#[test]
fn only_the_registered_folder_takes_an_install() {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("Calibration");
    fs::create_dir(&folder).unwrap();
    let (source, target) = (temp.path().join("source.fits"), folder.join("Masters/m.fits"));
    fs::write(&source, b"master bytes").unwrap();
    let root = root_at(&folder);
    fs::rename(&folder, temp.path().join("unplugged")).unwrap();
    assert!(stage(&root, &source, &target, None).is_err());
    assert!(!folder.exists(), "the missing folder is not recreated");
    fs::create_dir(&folder).unwrap();
    assert!(stage(&root, &source, &target, None).is_err());
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 0, "the replacement gets nothing");

    // Replaced after staging: the placement refuses and the stage stays.
    let (folder, target) = (temp.path().join("unplugged"), temp.path().join("unplugged/m.fits"));
    let root = root_at(&folder);
    let (staging, staged) = stage(&root, &source, &target, None).unwrap();
    let journal = journaled(&target, &staging, &staged);
    let aside = temp.path().join("aside");
    fs::rename(&folder, &aside).unwrap();
    fs::create_dir(&folder).unwrap();
    fs::rename(aside.join(staging.file_name().unwrap()), &staging).unwrap();
    assert!(place(&root, &staging, &target, &staged, &journal).is_err());
    assert!(!target.exists(), "the replacement gets no install");
}

/// Review 7, blocker 2: the install is the journaled stage under its new
/// name, so a stop after the move and before the catalog commits its
/// receipt still resumes it as this process's; the same bytes under
/// another identity stay `NameTaken`.
#[test]
fn a_stop_before_the_receipt_commits_resumes_the_install() {
    let temp = tempfile::tempdir().unwrap();
    let (source, target) = (temp.path().join("source.fits"), temp.path().join("master.fits"));
    fs::write(&source, b"master bytes").unwrap();
    let root = root_at(temp.path());
    let (staging, staged) = stage(&root, &source, &target, None).unwrap();
    // The placement ran; its saved journal never committed.
    place(&root, &staging, &target, &staged, &journaled(&target, &staging, &staged)).unwrap();
    let resumed = resume_install(
        &root_at(temp.path()),
        &target,
        Some(&staging),
        Some(&staged),
        None,
        false,
        sync_install,
    )
    .unwrap();
    let Resume::Installed(_, identity) = resumed else { panic!("the install resumes") };
    assert_eq!(identity.identity, staged.identity);

    let moved = temp.path().join("moved.fits");
    fs::rename(&target, &moved).unwrap();
    fs::copy(&moved, &target).unwrap();
    let error = resume_install(
        &root_at(temp.path()),
        &target,
        Some(&staging),
        Some(&staged),
        None,
        false,
        sync_install,
    )
    .err()
    .expect("equal bytes are not this install");
    assert_eq!(error.reason, ProcessReason::NameTaken);
}

/// Review 7, blocker 3: a folder on another volume than the registered
/// one (a volume without stable file IDs mounted below it) gets no
/// partial copy, and a retry beside a journaled stage it cannot prove
/// its own adds no second one.
#[test]
fn an_unprovable_volume_or_stage_gets_no_partial_copy() {
    let temp = tempfile::tempdir().unwrap();
    let (source, target) = (temp.path().join("source.fits"), temp.path().join("m/master.fits"));
    fs::write(&source, b"master bytes").unwrap();
    let partials = || {
        fs::read_dir(temp.path().join("m")).map_or(0, |entries| {
            entries
                .filter(|entry| {
                    entry.as_ref().unwrap().file_name().to_string_lossy().ends_with(".partial")
                })
                .count()
        })
    };
    let root = root_at(temp.path());
    let folder = crate::inventory::observe_folder_identity(temp.path()).unwrap();
    assert!(installable(&folder, &root));
    let without_ids = crate::FileIdentity { file_id: None, ..folder.clone() };
    let mut other = folder;
    other.volume.stable_id = Some("ANOTHER-VOLUME".into());
    assert!(!installable(&without_ids, &root), "a volume without stable IDs (exFAT)");
    assert!(!installable(&other, &root), "another volume mounted below the location");

    let mut elsewhere = root_at(temp.path());
    elsewhere.location.identity.volume.stable_id = Some("ANOTHER-VOLUME".into());
    let error = stage(&elsewhere, &source, &target, None).unwrap_err();
    assert_eq!(error.reason, ProcessReason::ImportFailed, "{}", error.detail);
    assert_eq!(partials(), 0);

    let (staging, mut staged) = stage(&root_at(temp.path()), &source, &target, None).unwrap();
    staged.identity.file_id = None; // what restart evidence holds on exFAT
    let error = resume_install(
        &root_at(temp.path()),
        &target,
        Some(&staging),
        Some(&staged),
        None,
        false,
        sync_install,
    )
    .err()
    .expect("an unprovable stage is not restaged beside");
    assert_eq!(error.reason, ProcessReason::ImportFailed, "{}", error.detail);
    assert_eq!(partials(), 1, "no second partial");
    assert!(staging.exists(), "the stage stays");
}

/// Review 7, blocker 4: a file with the master's bytes that replaced the
/// install between placement and final verification is not registered;
/// verification returns the journaled identity, never the replacement's.
#[test]
fn a_replacement_before_final_verification_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let (source, target) = (temp.path().join("source.fits"), temp.path().join("master.fits"));
    fs::write(&source, b"master bytes").unwrap();
    let root = root_at(temp.path());
    let (staging, staged) = stage(&root, &source, &target, None).unwrap();
    let placed =
        place(&root, &staging, &target, &staged, &journaled(&target, &staging, &staged)).unwrap();
    let installed = placed.import_installed.unwrap();
    let held = temp.path().join("held.fits");
    fs::rename(&target, &held).unwrap();
    fs::write(&target, b"master bytes").unwrap();
    assert!(finish_install(&root, &target, &installed).is_err(), "the replacement is refused");
    fs::remove_file(&target).unwrap();
    fs::rename(&held, &target).unwrap();
    let (_, verified) = finish_install(&root, &target, &installed).unwrap();
    assert_eq!(verified, installed, "Register gets the journaled identity");
}

/// Review 8, blocker 1: Register reads the header and the digest from
/// the one object the path named when it was checked; an equal-bytes
/// replacement while it reads is refused, and a recheck before the
/// catalog write catches one after it.
#[test]
fn a_replacement_during_register_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let (_, target, staged) = staged_master(temp.path());
    let root = root_at(temp.path());
    let identity = crate::ObservationFingerprint { content_sha256: None, ..staged };
    let swap = || {
        let held = temp.path().join("held.fits");
        fs::copy(&target, &held).unwrap();
        fs::rename(&held, &target).unwrap();
    };
    // The control: the installed object gets past the identity checks
    // to its header (these test bytes are not a FITS image).
    let control = read_stored(&root, &target, &identity, &mut || {}).unwrap_err();
    assert!(matches!(control, LibraryError::MetadataUnreadable(_)), "{control:?}");
    let error = read_stored(&root, &target, &identity, &mut || swap()).unwrap_err();
    assert!(matches!(error, LibraryError::IdentityConflict(_)), "{error:?}");
    // Replaced after the read: the recheck against the held handle.
    fs::create_dir(temp.path().join("again")).unwrap();
    let (_, target, staged) = staged_master(&temp.path().join("again"));
    let identity = crate::ObservationFingerprint { content_sha256: None, ..staged };
    let handle = fs::File::open(&target).unwrap();
    assert!(stored_identity(&target, &handle, &identity).is_ok());
    let held = target.with_extension("held");
    fs::copy(&target, &held).unwrap();
    fs::rename(&held, &target).unwrap();
    assert!(stored_identity(&target, &handle, &identity).is_err());
}

/// Review 8, blocker 4: a file already at the journaled staging name
/// (a stop before its identity was journaled) is refused and left as it
/// is, and a stage that fails after its file was created stays (review 9, blocker 2).
#[test]
fn a_stage_without_a_receipt_is_refused_and_a_failed_one_kept() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source.fits");
    fs::write(&source, b"master bytes").unwrap();
    let root = root_at(temp.path());
    let staging = temp.path().join("m/.platevault-import-x.partial");
    fs::create_dir(temp.path().join("m")).unwrap();
    fs::write(&staging, b"half a co").unwrap();
    assert!(stage_copy(&root, &source, &staging, None, &mut |_| {}).is_err());
    assert_eq!(fs::read(&staging).unwrap(), b"half a co", "the partial stays");
    let resumed = resume_install(
        &root_at(temp.path()),
        &temp.path().join("m/master.fits"),
        Some(&staging),
        None,
        None,
        false,
        sync_install,
    );
    assert!(resumed.is_err(), "no second copy beside an unrecorded partial");
    fs::remove_file(&staging).unwrap();
    assert!(stage_copy(&root, &source, &staging, Some("not the digest"), &mut |_| {}).is_err());
    // Review 9, blocker 2: nothing is deleted on a failure path; the
    // journaled partial stays, and a retry refuses beside it.
    assert_eq!(fs::read(&staging).unwrap(), b"master bytes", "the failed stage stays");
    let again = resume_install(
        &root,
        &temp.path().join("m/master.fits"),
        Some(&staging),
        None,
        None,
        false,
        sync_install,
    );
    assert!(again.is_err(), "the attempt needs attention");
}

/// Review 9, blocker 1: a parent folder replaced after it was made and
/// before the next level is made receives nothing, and neither does the
/// folder it was swapped for; staging refuses.
#[test]
fn a_replaced_parent_folder_receives_no_write() {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("Calibration");
    fs::create_dir(&folder).unwrap();
    let source = temp.path().join("source.fits");
    fs::write(&source, b"master bytes").unwrap();
    let root = root_at(&folder);
    let staging = folder.join("masters/darks/.platevault-import-x.partial");
    let (masters, aside) = (folder.join("masters"), temp.path().join("masters-aside"));
    let mut swap = |path: &Path| {
        if path.ends_with("darks") && !aside.exists() {
            fs::rename(&masters, &aside).unwrap();
            fs::create_dir(&masters).unwrap();
        }
    };
    assert!(stage_copy(&root, &source, &staging, None, &mut swap).is_err());
    assert_eq!(fs::read_dir(&masters).unwrap().count(), 0, "the replacement gets nothing");
    assert_eq!(fs::read_dir(&aside).unwrap().count(), 0, "the moved folder gets nothing");
}

/// Review 9, blocker 3: a receipt that cannot be read (here a folder
/// without permission) is an error, never an absent file: Import does not
/// stage a new copy, and the journal and the files stay as they were.
#[cfg(unix)]
#[test]
fn an_unreadable_receipt_is_not_a_missing_file() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("m");
    fs::create_dir(&folder).unwrap();
    let staging = folder.join(".platevault-import-x.partial");
    fs::write(&staging, b"half a co").unwrap();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::symlink_metadata(&staging).is_ok() {
        // Running with privileges that ignore folder permissions.
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
        return;
    }
    let resumed = resume_install(
        &root_at(temp.path()),
        &folder.join("master.fits"),
        Some(&staging),
        None,
        None,
        false,
        sync_install,
    );
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(resumed.is_err(), "an unreadable receipt refuses, never Stage");
    assert_eq!(fs::read(&staging).unwrap(), b"half a co", "the partial stays");
}

/// Review 8, blocker 5: the Calibration folder lost, or replaced, after
/// its check and before the staging folders are made, is never
/// recreated, and the replacement keeps nothing.
#[test]
fn a_root_lost_during_folder_creation_is_not_recreated() {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("Calibration");
    fs::create_dir(&folder).unwrap();
    let source = temp.path().join("source.fits");
    fs::write(&source, b"master bytes").unwrap();
    let root = root_at(&folder);
    let staging = folder.join("masters/darks/.platevault-import-x.partial");
    let aside = temp.path().join("unplugged");
    let mut lose = |_: &Path| {
        if !aside.exists() {
            fs::rename(&folder, &aside).unwrap();
        }
    };
    assert!(stage_copy(&root, &source, &staging, None, &mut lose).is_err());
    assert!(!folder.exists(), "the lost folder is not recreated");
    assert_eq!(fs::read_dir(&aside).unwrap().count(), 0);

    let (folder, aside) = (aside, temp.path().join("unplugged-again"));
    let root = root_at(&folder);
    let staging = folder.join("masters/darks/.platevault-import-x.partial");
    let mut replace = |_: &Path| {
        if !aside.exists() {
            fs::rename(&folder, &aside).unwrap();
            fs::create_dir(&folder).unwrap();
        }
    };
    assert!(stage_copy(&root, &source, &staging, None, &mut replace).is_err());
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 0, "the replacement keeps nothing");
    assert_eq!(fs::read_dir(&aside).unwrap().count(), 0);
}
/// Review 10, blocker 5: a child folder on another volume (a mount below
/// the location) with a missing grandchild is refused before anything is
/// made in it, and nothing is staged.
#[test]
fn a_folder_on_another_volume_gets_no_new_child() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source.fits");
    fs::write(&source, b"master bytes").unwrap();
    let mount = temp.path().join("mount");
    fs::create_dir(&mount).unwrap();
    FOREIGN.with_borrow_mut(|foreign| *foreign = Some(mount.clone()));
    let staging = mount.join("darks/.platevault-import-x.partial");
    let staged = stage_copy(&root_at(temp.path()), &source, &staging, None, &mut |_| {});
    FOREIGN.with_borrow_mut(|foreign| *foreign = None);
    let error = staged.expect_err("a folder on another volume is refused");
    assert_eq!(error.reason, ProcessReason::ImportFailed, "{}", error.detail);
    assert_eq!(fs::read_dir(&mount).unwrap().count(), 0, "nothing made on the other volume");
}

/// Review 10, blocker 8, and review 11, blocker 3: each folder Import
/// opens for staging is synced through its parent, on every pass.
#[test]
fn each_new_folder_is_synced_through_its_parent() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source.fits");
    fs::write(&source, b"master bytes").unwrap();
    let root = root_at(temp.path());
    let before = FOLDER_SYNCS.get();
    let staging = temp.path().join("masters/darks/.platevault-import-a.partial");
    stage_copy(&root, &source, &staging, None, &mut |_| {}).unwrap();
    assert_eq!(FOLDER_SYNCS.get() - before, 2, "masters and darks, each through its parent");
    let again = temp.path().join("masters/darks/.platevault-import-b.partial");
    stage_copy(&root, &source, &again, None, &mut |_| {}).unwrap();
    assert_eq!(FOLDER_SYNCS.get() - before, 4, "existing folders are synced again");
}

/// Review 11, blocker 6: a refused attempt's folder is removed; a failed
/// removal is an error and keeps the folder.
#[test]
fn a_refused_attempt_is_removed() {
    let temp = tempfile::tempdir().unwrap();
    let made_attempt = |name: &str| {
        let folder = temp.path().join(name);
        let mut made = false;
        prepare_attempt(&folder, &mut made).unwrap();
        (folder, made)
    };
    let (folder, made) = made_attempt("one");
    remove_attempt(&folder, made).unwrap();
    assert!(!folder.exists(), "the attempt folder is gone");
    let (folder, made) = made_attempt("two");
    FAIL_REMOVAL.set(true);
    assert!(remove_attempt(&folder, made).is_err(), "a failed removal is reported");
    assert!(folder.is_dir(), "the folder stays for attention");
}

/// A folder that already exists is refused, never reused.
#[test]
fn an_existing_attempt_folder_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let mut made = false;
    assert!(prepare_attempt(temp.path(), &mut made).is_err());
    assert!(!made, "nothing was made, so nothing is removed");
}

/// Review 14: a private master gives a private stage and a private
/// installed file under umask 022. The umask is process-wide, so the case
/// runs alone in a child test process.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_private_master_gives_a_private_stage_and_install() {
    use std::os::unix::fs::PermissionsExt;
    const CHILD: &str = "PLATEVAULT_PRIVATE_MASTER_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "calibration_process::library::tests::a_private_master_gives_a_private_stage_and_install",
                "--exact",
                "--test-threads=1",
            ])
            .env(CHILD, "1")
            .status()
            .unwrap();
        assert!(status.success(), "the child test failed");
        return;
    }
    rustix::process::umask(rustix::fs::Mode::from_raw_mode(0o022));
    let temp = tempfile::tempdir().unwrap();
    let (source, target) =
        (temp.path().join("source.fits"), temp.path().join("Masters/master.fits"));
    fs::write(&source, b"master bytes").unwrap();
    fs::set_permissions(&source, fs::Permissions::from_mode(0o600)).unwrap();
    let root = root_at(temp.path());
    let (staging, staged) = stage(&root, &source, &target, None).unwrap();
    let bits = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(bits(&staging), 0o600, "the stage has no group or other access");
    place(&root, &staging, &target, &staged, &journaled(&target, &staging, &staged)).unwrap();
    assert_eq!(bits(&target), 0o600, "the installed master has no group or other access");
}

/// Review 12, blocker 2: a failed reopen or pixel read is an error, never
/// an incomplete image; truncated data is incomplete.
#[test]
fn a_failed_pixel_read_is_not_an_incomplete_image() {
    struct Failing;
    impl std::io::Read for Failing {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
        }
    }
    let fits = platevault_pixels::Container::Fits;
    assert!(decodes_whole(fits, &mut Failing).is_err(), "a read failure");
    assert!(!decodes_whole(fits, &mut &b"SIMPLE  =                    T"[..]).unwrap());
    let temp = tempfile::tempdir().unwrap();
    assert!(complete_image(&temp.path().join("gone.fits"), fits).is_err(), "a reopen");
}

/// Review 11, blocker 3: a parent sync that fails after its mkdirat is
/// performed by the retry, though the child already exists.
#[test]
fn a_failed_parent_sync_is_redone_on_retry() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source.fits");
    fs::write(&source, b"master bytes").unwrap();
    let root = root_at(temp.path());
    let staging = temp.path().join("masters/darks/.platevault-import-a.partial");
    FAIL_SYNCS.set(1);
    assert!(stage_copy(&root, &source, &staging, None, &mut |_| {}).is_err());
    assert!(temp.path().join("masters").is_dir(), "mkdirat ran, its sync failed");
    assert!(!staging.exists(), "nothing staged after a failed sync");
    let before = FOLDER_SYNCS.get();
    stage_copy(&root, &source, &staging, None, &mut |_| {}).unwrap();
    assert_eq!(FOLDER_SYNCS.get() - before, 2, "the retry syncs the root for masters too");
}

/// Review 10, blocker 6: a stage entry replaced between its last check
/// and its publication keeps its name; the replacement is not moved to
/// the target, and the attempt needs attention.
#[test]
fn a_stage_entry_replaced_before_publication_keeps_its_name() {
    let temp = tempfile::tempdir().unwrap();
    let (source, target) = (temp.path().join("source.fits"), temp.path().join("master.fits"));
    fs::write(&source, b"master bytes").unwrap();
    let root = root_at(temp.path());
    let (staging, staged) = stage(&root, &source, &target, None).unwrap();
    let journal = journaled(&target, &staging, &staged);
    let aside = temp.path().join("aside.partial");
    let mut swap = || {
        fs::rename(&staging, &aside).unwrap();
        fs::write(&staging, b"master bytes").unwrap();
    };
    let error = place_with(&root, &staging, &target, &staged, &journal, &mut swap)
        .expect_err("a changed entry is not published");
    assert!(error.detail.contains("needs attention"), "{}", error.detail);
    assert!(!target.exists(), "the replacement is not moved to the target");
    assert!(staging.exists() && aside.exists(), "both entries keep their names");
}

/// Review 10, blocker 7: a new stage clears every receipt of the attempt
/// before it, the installed one included; the fixed target stays.
#[test]
fn restaging_clears_every_earlier_receipt() {
    let temp = tempfile::tempdir().unwrap();
    let (_, target, staged) = staged_master(temp.path());
    let old = temp.path().join("Masters/.platevault-import-old.partial");
    let mut process = journaled(&target, &old, &staged);
    process.import_installed = Some(staged.clone());
    process.stored = Some(NativePath::from_path(&target));
    process.stored_sha256 = staged.content_sha256.clone();
    process.stored_fingerprint = Some(staged);
    let new = temp.path().join("Masters/.platevault-import-new.partial");
    assert!(restage(&mut process, &new));
    assert_eq!(process.import_target, Some(NativePath::from_path(&target)), "target fixed");
    assert_eq!(process.import_staging, Some(NativePath::from_path(&new)));
    assert_eq!(process.import_staged, None);
    assert_eq!(process.import_installed, None, "no obsolete install survives");
    assert_eq!(
        (process.stored.as_ref(), process.stored_sha256.as_ref()),
        (None, None),
        "no stored bytes survive"
    );
    assert_eq!(process.stored_fingerprint, None);
    assert!(!restage(&mut process, &new), "nothing more to clear");
}

thread_local! {
    /// What this thread's install volume lacks: 1 a no-replace rename,
    /// 2 hard links too (astro_plan-z7hm8).
    static LACKS: Cell<u8> = const { Cell::new(0) };
}

pub(super) fn volume_lacks() -> u8 {
    LACKS.get()
}

/// A volume that lacks what `level` names for the scope of `run`.
fn lacking<T>(level: u8, run: impl FnOnce() -> T) -> T {
    LACKS.set(level);
    let out = run();
    LACKS.set(0);
    out
}

/// [`place`] as [`Library::place_guarded`] runs it: once, and again
/// over the saved link mark when the first call only set it.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn publish(
    root: &CalibrationRoot,
    staging: &Path,
    target: &Path,
    staged: &crate::ObservationFingerprint,
    journal: &CalibrationProcess,
) -> Result<CalibrationProcess, StepError> {
    let next = place(root, staging, target, staged, journal)?;
    if next.import_installed.is_some() {
        return Ok(next);
    }
    place(root, staging, target, staged, &next)
}

/// astro_plan-z7hm8: without a no-replace rename, a hard link publishes
/// the stage under its own identity, so the install is the stage and the
/// stage's name stays (review 2113-1, blocker 3). Only Linux and macOS
/// link (review 2113-2, blocker 7). The link mark is returned on its own
/// first, before anything is published (review 2113-3).
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_volume_without_noreplace_rename_links_the_stage() {
    let temp = tempfile::tempdir().unwrap();
    let (source, target) = (temp.path().join("source.fits"), temp.path().join("master.fits"));
    fs::write(&source, b"master bytes").unwrap();
    let root = root_at(temp.path());
    let (staging, staged) = stage(&root, &source, &target, None).unwrap();
    let journal = journaled(&target, &staging, &staged);
    let marked = lacking(1, || place(&root, &staging, &target, &staged, &journal)).unwrap();
    assert!(marked.import_linking, "the link mark comes first");
    assert!(marked.import_installed.is_none() && !target.exists(), "nothing published yet");
    let placed = lacking(1, || place(&root, &staging, &target, &staged, &marked)).unwrap();
    let installed = placed.import_installed.expect("the linked install is journaled");
    assert!(placed.import_linking, "the mark stays with the install");
    assert_eq!(installed.identity, staged.identity, "the link keeps the stage's identity");
    assert!(names_one_entry(&staging, &target), "the stage's own name stays on the install");
    assert_eq!(fs::read(&target).unwrap(), b"master bytes");
}

/// Review 2113-3: a rename-published attempt carries no link mark.
#[test]
fn a_renamed_install_carries_no_link_mark() {
    let temp = tempfile::tempdir().unwrap();
    let (source, target) = (temp.path().join("source.fits"), temp.path().join("master.fits"));
    fs::write(&source, b"master bytes").unwrap();
    let root = root_at(temp.path());
    let (staging, staged) = stage(&root, &source, &target, None).unwrap();
    let placed =
        place(&root, &staging, &target, &staged, &journaled(&target, &staging, &staged)).unwrap();
    assert!(placed.import_installed.is_some() && !placed.import_linking);
}

/// Review 2113-2, blocker 7: Windows publishes with its native move,
/// which keeps the stage's identity and removes the stage's name.
#[cfg(windows)]
#[test]
fn windows_publishes_by_its_native_move() {
    let temp = tempfile::tempdir().unwrap();
    let (source, target) = (temp.path().join("source.fits"), temp.path().join("master.fits"));
    fs::write(&source, b"master bytes").unwrap();
    let root = root_at(temp.path());
    let (staging, staged) = stage(&root, &source, &target, None).unwrap();
    let placed = lacking(1, || {
        place(&root, &staging, &target, &staged, &journaled(&target, &staging, &staged))
    })
    .unwrap();
    let installed = placed.import_installed.expect("the moved install is journaled");
    assert_eq!(installed.identity, staged.identity, "the move keeps the stage's identity");
    assert!(!staging.exists(), "the move removes the stage's name");
    assert_eq!(fs::read(&target).unwrap(), b"master bytes");
}

/// A copy install set up to the point a stop can land: the mark saved,
/// then the claim made and saved (astro_plan-ih7r5).
#[cfg(any(target_os = "linux", target_os = "macos"))]
struct Copying {
    root: CalibrationRoot,
    staging: PathBuf,
    target: PathBuf,
    staged: crate::ObservationFingerprint,
    marked: CalibrationProcess,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn copy_setup(folder: &Path, mode: u32) -> Copying {
    use std::os::unix::fs::PermissionsExt;
    let (source, target) = (folder.join("source.fits"), folder.join("master.fits"));
    fs::write(&source, b"master bytes").unwrap();
    fs::set_permissions(&source, fs::Permissions::from_mode(mode)).unwrap();
    let root = root_at(folder);
    let (staging, staged) = stage(&root, &source, &target, None).unwrap();
    let journal = journaled(&target, &staging, &staged);
    let marked = lacking(2, || place(&root, &staging, &target, &staged, &journal)).unwrap();
    Copying { root, staging, target, staged, marked }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl Copying {
    fn claim(&self) -> (CalibrationProcess, fs::File) {
        claim_copy(&self.root, &self.staging, &self.target, &self.staged, &self.marked).unwrap()
    }

    fn fill(&self, claimed: &CalibrationProcess, file: fs::File) -> fs::File {
        let copy = claimed.import_copy.as_ref().unwrap();
        fill_copy(&self.root, &self.staging, &self.target, &self.staged, copy, file).unwrap()
    }

    fn resume(&self, process: &CalibrationProcess) -> Result<Resume, StepError> {
        resume_copied(
            &self.root,
            &self.target,
            Some(&self.staging),
            Some(&self.staged),
            process.import_installed.as_ref(),
            process.import_copy.as_ref().unwrap(),
            sync_install,
        )
    }
}

/// astro_plan-ih7r5: a volume with neither a no-replace rename nor hard
/// links marks the install as a copy and makes nothing yet: no file at
/// the target, the stage untouched.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_volume_without_rename_or_links_marks_a_copy() {
    let temp = tempfile::tempdir().unwrap();
    let set = copy_setup(temp.path(), 0o644);
    let copy = set.marked.import_copy.as_ref().expect("the copy mark is saved first");
    assert_eq!((copy.mode, copy.claimed.as_ref()), (0o644, None));
    assert!(!set.marked.import_linking && set.marked.import_installed.is_none());
    assert!(!set.target.exists(), "no claim before the mark is saved");
    assert_eq!(fs::read(&set.staging).unwrap(), b"master bytes", "the stage stays");
}

/// The claim's identity is journaled with the claim: the next journal
/// names the file just made, empty and private, before a byte is written.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn the_claim_is_journaled_before_any_byte_is_written() {
    let temp = tempfile::tempdir().unwrap();
    let set = copy_setup(temp.path(), 0o644);
    let (claimed, file) = set.claim();
    let identity = claimed.import_copy.unwrap().claimed.expect("the claim is journaled");
    assert!(held_is(&file, &InstallFolder::open(&set.root, temp.path(), None).unwrap(), &identity));
    assert_eq!(fs::read(&set.target).unwrap(), b"", "no byte yet");
}

/// A full copy installs the master with the stage's bytes and mode, and
/// the receipt carries the claim's identity.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_copy_installs_the_master() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let set = copy_setup(temp.path(), 0o640);
    let (claimed, file) = set.claim();
    let file = set.fill(&claimed, file);
    let (receipt, _) = receipt_copy(&set.root, &set.target, &set.staged, file, &claimed).unwrap();
    let installed = receipt.import_installed.expect("the receipt is journaled");
    assert_eq!(Some(&installed.identity), claimed.import_copy.unwrap().claimed.as_ref());
    assert_eq!(fs::read(&set.target).unwrap(), b"master bytes");
    let mode = fs::metadata(&set.target).unwrap().permissions().mode() & 0o7777;
    assert_eq!(mode, 0o640);
    finish_install(&set.root, &set.target, &installed).unwrap();
}

/// Point 5: a read-only master finishes, the final flush needing no
/// write-open, from a fresh copy and from a recovery after the stop. A
/// fresh install needs only the handle it holds; a recovery needs a file
/// ID that tells a reused number apart, which Linux has from its kernel
/// file handle and macOS lacks (review 2240-1, finding 2).
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_read_only_master_finishes() {
    use std::os::unix::fs::PermissionsExt;
    let read_only = |temp: &Path| {
        let set = copy_setup(temp, 0o444);
        let (claimed, file) = set.claim();
        let file = set.fill(&claimed, file);
        assert_eq!(fs::metadata(&set.target).unwrap().permissions().mode() & 0o7777, 0o444);
        (set, claimed, file)
    };
    // Fresh: the receipt is taken through the handle that filled it,
    // whatever the file ID can tell.
    for inode_only in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let fresh = || {
            let (set, claimed, file) = read_only(temp.path());
            let (receipt, _) =
                receipt_copy(&set.root, &set.target, &set.staged, file, &claimed).unwrap();
            finish_install(&set.root, &set.target, receipt.import_installed.as_ref().unwrap())
                .unwrap();
        };
        if inode_only {
            crate::inventory::with_inode_only_ids(fresh);
        } else {
            fresh();
        }
    }
    // Resumed with an inode-only ID, as on macOS: refused, and every
    // file stays as it was.
    let temp = tempfile::tempdir().unwrap();
    crate::inventory::with_inode_only_ids(|| {
        let (set, claimed, file) = read_only(temp.path());
        drop(file);
        let error = set.resume(&claimed).err().expect("an inode-only claim is not recovered");
        assert!(error.detail.contains("reused number"), "{}", error.detail);
        assert_eq!(fs::read(&set.target).unwrap(), b"master bytes", "the claim stays");
        assert_eq!(fs::read(&set.staging).unwrap(), b"master bytes", "the stage stays");
    });
    // Resumed with a kernel file handle, as on Linux: recovered.
    #[cfg(target_os = "linux")]
    {
        let temp = tempfile::tempdir().unwrap();
        let (set, claimed, file) = read_only(temp.path());
        drop(file);
        let Resume::Claimed(handle) = set.resume(&claimed).expect("a complete 0444 claim resumes")
        else {
            panic!("the claim is recovered")
        };
        let (receipt, _) =
            receipt_copy(&set.root, &set.target, &set.staged, handle, &claimed).unwrap();
        finish_install(&set.root, &set.target, receipt.import_installed.as_ref().unwrap()).unwrap();
    }
}

/// Recovery never writes: a partial claim, a claim holding other bytes
/// and a replaced claim all need attention and every file stays.
#[cfg(target_os = "linux")]
#[test]
fn recovery_refuses_a_claim_that_is_not_complete() {
    for case in ["empty", "other bytes", "replaced"] {
        let temp = tempfile::tempdir().unwrap();
        let set = copy_setup(temp.path(), 0o644);
        let (claimed, file) = set.claim();
        assert!(
            tells_reuse_apart(
                claimed.import_copy.as_ref().unwrap().claimed.as_ref().unwrap().file_id.as_deref()
            ),
            "no kernel file handle on {}; run on a disk that has them (not tmpfs)",
            temp.path().display()
        );
        drop(file);
        let after: &[u8] = match case {
            "empty" => b"",
            "other bytes" => {
                fs::write(&set.target, b"other bytes!").unwrap();
                b"other bytes!"
            }
            _ => {
                fs::remove_file(&set.target).unwrap();
                fs::write(&set.target, b"master bytes").unwrap();
                b"master bytes"
            }
        };
        let error = set.resume(&claimed).err().unwrap_or_else(|| panic!("{case}: recovered"));
        assert!(error.detail.contains("needs attention"), "{case}: {}", error.detail);
        assert_eq!(fs::read(&set.target).unwrap(), after, "{case}: target untouched");
        assert_eq!(fs::read(&set.staging).unwrap(), b"master bytes", "{case}: stage");
    }
}

/// Point 6: a stop between the create and the journal leaves an empty
/// file no journal names; it needs attention and stays. Without a file
/// at the target, recovery makes the claim.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_stop_between_create_and_journal_needs_attention() {
    let temp = tempfile::tempdir().unwrap();
    let set = copy_setup(temp.path(), 0o644);
    assert!(matches!(set.resume(&set.marked), Ok(Resume::Claim)), "nothing made yet");
    fs::write(&set.target, b"").unwrap();
    let error = set.resume(&set.marked).err().expect("an unnamed file is not adopted");
    assert!(error.detail.contains("needs attention"), "{}", error.detail);
    assert_eq!(fs::read(&set.target).unwrap(), b"", "the file stays");
}

/// Point 3: while a copy's fence is held, no operation can claim the
/// process, so a recovery never runs beside a thread still writing.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_held_copy_fence_blocks_a_new_claim() {
    let id = Uuid::new_v4();
    let fence = super::Copying::take(id).expect("the fence is free");
    assert!(super::Copying::take(id).is_none(), "one copy at a time");
    assert!(Claim::take(id).is_none(), "no claim while a copy writes");
    drop(fence);
    assert!(Claim::take(id).is_some(), "free again once the writer returned");
}

/// Review 2113-2, blocker 6: a linked install whose file IDs can't tell
/// a reused number apart is never recovered on a size and digest match;
/// both names stay for review.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_linked_install_with_indistinguishable_ids_needs_review() {
    let temp = tempfile::tempdir().unwrap();
    let (source, target) = (temp.path().join("source.fits"), temp.path().join("master.fits"));
    fs::write(&source, b"master bytes").unwrap();
    crate::inventory::with_inode_only_ids(|| {
        let root = root_at(temp.path());
        let (staging, staged) = stage(&root, &source, &target, None).unwrap();
        let placed = lacking(1, || {
            publish(&root, &staging, &target, &staged, &journaled(&target, &staging, &staged))
        })
        .unwrap();
        // A stop before the receipt commits, and after it.
        for installed in [None, placed.import_installed.as_ref()] {
            let error = resume_install(
                &root,
                &target,
                Some(&staging),
                Some(&staged),
                installed,
                true,
                sync_install,
            )
            .err()
            .expect("an indistinguishable linked install is not recovered");
            assert_eq!(error.reason, ProcessReason::ImportFailed, "{}", error.detail);
        }
        assert_eq!(fs::read(&target).unwrap(), b"master bytes", "the install stays");
        assert!(names_one_entry(&staging, &target), "the stage's name stays");
    });
}

/// What happens to one name of a linked install before the resume.
#[cfg(target_os = "linux")]
#[derive(Clone, Copy, Debug)]
enum Lost {
    StageMissing,
    StageReplaced,
    StageUnreadable,
    TargetMissing,
}

/// Review 2113-3, conductor ruling on blocker 6: a linked attempt whose
/// stage is missing, replaced or unreadable, or whose target is missing,
/// needs review before and after its receipt commits. Nothing is
/// touched: no target is made and the surviving files keep their bytes.
/// It runs where file IDs tell reuse apart, so only the names refuse.
#[cfg(target_os = "linux")]
#[test]
fn a_linked_install_missing_a_name_needs_review() {
    use std::os::unix::fs::PermissionsExt;
    for lost in
        [Lost::StageMissing, Lost::StageReplaced, Lost::StageUnreadable, Lost::TargetMissing]
    {
        for receipt in [false, true] {
            let temp = tempfile::tempdir().unwrap();
            let source = temp.path().join("source.fits");
            let target = temp.path().join("master.fits");
            fs::write(&source, b"master bytes").unwrap();
            let root = root_at(temp.path());
            let (staging, staged) = stage(&root, &source, &target, None).unwrap();
            assert!(
                tells_reuse_apart(staged.identity.file_id.as_deref()),
                "no kernel file handle on {}; run on a disk that has them (not tmpfs)",
                temp.path().display()
            );
            let journal = journaled(&target, &staging, &staged);
            let placed =
                lacking(1, || publish(&root, &staging, &target, &staged, &journal)).unwrap();
            let installed = placed.import_installed;
            match lost {
                Lost::StageMissing => fs::remove_file(&staging).unwrap(),
                Lost::StageReplaced => {
                    fs::remove_file(&staging).unwrap();
                    fs::write(&staging, b"master bytes").unwrap();
                }
                Lost::StageUnreadable => {
                    fs::set_permissions(&staging, fs::Permissions::from_mode(0o000)).unwrap();
                    assert!(fs::read(&staging).is_err(), "the stage must be unreadable");
                }
                Lost::TargetMissing => fs::remove_file(&target).unwrap(),
            }
            let resumed = resume_install(
                &root,
                &target,
                Some(&staging),
                Some(&staged),
                installed.as_ref().filter(|_| receipt),
                true,
                sync_install,
            );
            let error = resumed.err().unwrap_or_else(|| panic!("{lost:?}/{receipt}: recovered"));
            assert_eq!(error.reason, ProcessReason::ImportFailed, "{lost:?}: {}", error.detail);
            // The stage and the install share one object, so an
            // unreadable stage is an unreadable install too.
            if matches!(lost, Lost::StageUnreadable) {
                fs::set_permissions(&staging, fs::Permissions::from_mode(0o644)).unwrap();
            }
            let bytes = b"master bytes".to_vec();
            let stage_now = (!matches!(lost, Lost::StageMissing)).then(|| bytes.clone());
            let target_now = (!matches!(lost, Lost::TargetMissing)).then(|| bytes.clone());
            assert_eq!(fs::read(&staging).ok(), stage_now, "{lost:?}/{receipt}: stage");
            assert_eq!(fs::read(&target).ok(), target_now, "{lost:?}/{receipt}: target");
            if matches!(lost, Lost::TargetMissing) {
                assert!(!target.exists(), "{lost:?}/{receipt}: no new target");
            }
            let names: Vec<_> =
                fs::read_dir(temp.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
            assert!(names.len() <= 3, "{lost:?}/{receipt}: no new file: {names:?}");
        }
    }
}

/// Review 2113-3: a stop after the link mark and before the link needs
/// review too; the stage is not published on its own.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_marked_unpublished_link_needs_review() {
    let temp = tempfile::tempdir().unwrap();
    let (source, target) = (temp.path().join("source.fits"), temp.path().join("master.fits"));
    fs::write(&source, b"master bytes").unwrap();
    let root = root_at(temp.path());
    let (staging, staged) = stage(&root, &source, &target, None).unwrap();
    let marked = lacking(1, || {
        place(&root, &staging, &target, &staged, &journaled(&target, &staging, &staged))
    })
    .unwrap();
    assert!(marked.import_linking);
    let error =
        resume_install(&root, &target, Some(&staging), Some(&staged), None, true, sync_install)
            .err()
            .expect("a marked attempt without its link is not resumed");
    assert_eq!(error.reason, ProcessReason::ImportFailed, "{}", error.detail);
    assert!(!target.exists(), "no target is made");
    assert_eq!(fs::read(&staging).unwrap(), b"master bytes", "the stage stays");
}

/// astro_plan-z7hm8: with file IDs that tell reuse apart, a linked
/// install is recovered after a stop before its receipt commits, and
/// after it.
#[cfg(target_os = "linux")]
#[test]
fn a_linked_install_resumes_after_a_stop() {
    let temp = tempfile::tempdir().unwrap();
    let (source, target) = (temp.path().join("source.fits"), temp.path().join("master.fits"));
    fs::write(&source, b"master bytes").unwrap();
    let root = root_at(temp.path());
    let (staging, staged) = stage(&root, &source, &target, None).unwrap();
    assert!(
        tells_reuse_apart(staged.identity.file_id.as_deref()),
        "no kernel file handle on {}; run on a disk that has them (not tmpfs)",
        temp.path().display()
    );
    let placed = lacking(1, || {
        publish(&root, &staging, &target, &staged, &journaled(&target, &staging, &staged))
    })
    .unwrap();
    for installed in [None, placed.import_installed.as_ref()] {
        let resumed = resume_install(
            &root,
            &target,
            Some(&staging),
            Some(&staged),
            installed,
            true,
            sync_install,
        )
        .unwrap();
        assert!(matches!(resumed, Resume::Installed(..)));
    }
}

/// Review 2113-4, blocker B4: a read-only (0444) master keeps its mode
/// through the link publication, and its final verification and linked
/// recovery never reopen it for write. Root ignores the mode, so the
/// write-open control fails the test under root.
#[cfg(target_os = "linux")]
#[test]
fn a_read_only_master_installs_verifies_and_recovers() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let (source, target) = (temp.path().join("source.fits"), temp.path().join("master.fits"));
    fs::write(&source, b"master bytes").unwrap();
    fs::set_permissions(&source, fs::Permissions::from_mode(0o444)).unwrap();
    let root = root_at(temp.path());
    let (staging, staged) = stage(&root, &source, &target, None).unwrap();
    assert!(
        tells_reuse_apart(staged.identity.file_id.as_deref()),
        "no kernel file handle on {}; run on a disk that has them (not tmpfs)",
        temp.path().display()
    );
    let placed = lacking(1, || {
        publish(&root, &staging, &target, &staged, &journaled(&target, &staging, &staged))
    })
    .unwrap();
    let installed = placed.import_installed.expect("the link is journaled");
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&target), 0o444, "the install keeps the master's mode");
    assert!(fs::OpenOptions::new().write(true).open(&target).is_err(), "write-open control");
    finish_install(&root, &target, &installed).expect("final verification of a 0444 install");
    for receipt in [None, Some(&installed)] {
        let resumed = resume_install(
            &root,
            &target,
            Some(&staging),
            Some(&staged),
            receipt,
            true,
            sync_install,
        )
        .unwrap_or_else(|error| panic!("{receipt:?}: {}", error.detail));
        assert!(matches!(resumed, Resume::Installed(..)));
    }
    assert_eq!(mode(&target), 0o444, "the mode stays");
    assert_eq!(fs::read(&target).unwrap(), b"master bytes");
}

#[cfg(target_os = "linux")]
thread_local! {
    /// The stage name the test sync changes after it flushes, and how.
    static LATE_CHANGE: RefCell<Option<(PathBuf, Lost)>> = const { RefCell::new(None) };
}

/// [`sync_install`], then the change [`LATE_CHANGE`] holds: the window
/// after the both-name check and before the attempt is accepted.
#[cfg(target_os = "linux")]
fn sync_then_change_stage(held: &fs::File, file: &Path) -> Result<(), StepError> {
    sync_install(held, file)?;
    if let Some((staging, lost)) = LATE_CHANGE.take() {
        if matches!(lost, Lost::StageUnreadable) {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&staging, fs::Permissions::from_mode(0o000)).unwrap();
            return Ok(());
        }
        fs::remove_file(&staging).unwrap();
        if matches!(lost, Lost::StageReplaced) {
            fs::write(&staging, b"master bytes").unwrap();
        }
    }
    Ok(())
}

/// Review 2113-4, blocker B6: a stage name that goes or is replaced
/// during the final sync and digest read is caught before the linked
/// attempt is accepted, before and after its receipt commits. It needs
/// review and nothing is touched: the target keeps its bytes and no file
/// is made.
#[cfg(target_os = "linux")]
#[test]
fn a_stage_changed_during_linked_verification_needs_review() {
    for lost in [Lost::StageMissing, Lost::StageReplaced, Lost::StageUnreadable] {
        for receipt in [false, true] {
            let temp = tempfile::tempdir().unwrap();
            let source = temp.path().join("source.fits");
            let target = temp.path().join("master.fits");
            fs::write(&source, b"master bytes").unwrap();
            let root = root_at(temp.path());
            let (staging, staged) = stage(&root, &source, &target, None).unwrap();
            assert!(
                tells_reuse_apart(staged.identity.file_id.as_deref()),
                "no kernel file handle on {}; run on a disk that has them (not tmpfs)",
                temp.path().display()
            );
            let journal = journaled(&target, &staging, &staged);
            let placed =
                lacking(1, || publish(&root, &staging, &target, &staged, &journal)).unwrap();
            let installed = placed.import_installed;
            LATE_CHANGE.set(Some((staging.clone(), lost)));
            let resumed = resume_install(
                &root,
                &target,
                Some(&staging),
                Some(&staged),
                installed.as_ref().filter(|_| receipt),
                true,
                sync_then_change_stage,
            );
            assert!(LATE_CHANGE.take().is_none(), "{lost:?}/{receipt}: the sync ran");
            if matches!(lost, Lost::StageUnreadable) {
                use std::os::unix::fs::PermissionsExt;
                // Review 2113-5: neither name opens for reading now.
                assert!(fs::File::open(&staging).is_err(), "{receipt}: stage opens");
                assert!(fs::File::open(&target).is_err(), "{receipt}: target opens");
                fs::set_permissions(&target, fs::Permissions::from_mode(0o444)).unwrap();
            }
            let error = resumed.err().unwrap_or_else(|| panic!("{lost:?}/{receipt}: recovered"));
            assert_eq!(error.reason, ProcessReason::ImportFailed, "{lost:?}: {}", error.detail);
            assert_eq!(fs::read(&target).unwrap(), b"master bytes", "{lost:?}/{receipt}");
            let stage_now = (!matches!(lost, Lost::StageMissing)).then(|| b"master bytes".to_vec());
            assert_eq!(fs::read(&staging).ok(), stage_now, "{lost:?}/{receipt}: stage");
            let names: Vec<_> =
                fs::read_dir(temp.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
            assert!(names.len() <= 3, "{lost:?}/{receipt}: no new file: {names:?}");
        }
    }
}

/// Review 2113-2, blocker 4: the handle proof binds the volume. The same
/// local file ID on another volume is not the install.
#[test]
fn the_handle_proof_binds_the_volume() {
    let temp = tempfile::tempdir().unwrap();
    let target = temp.path().join("master.fits");
    fs::write(&target, b"master bytes").unwrap();
    let root = root_at(temp.path());
    #[allow(unused_mut)]
    let mut opened = InstallFolder::open(&root, temp.path(), None).unwrap();
    let file = fs::File::open(&target).unwrap();
    #[allow(unused_mut)]
    let mut claim = InventoryProbe::default().fingerprint(&target).unwrap().identity;
    assert!(held_is(&file, &opened, &claim), "the handle is the install");
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        opened.root_dev = opened.root_dev.wrapping_add(1);
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        claim.volume.stable_id = Some("00000000".into());
    }
    assert!(!held_is(&file, &opened, &claim), "the same local ID on another volume is not");
}

/// Review 2279-2, finding 3: on Windows the publishing rename checks the
/// handle it renames against the journaled identity. A stage whose handle
/// is another object is not published; the journaled one is.
#[cfg(windows)]
#[test]
fn a_stage_is_published_only_from_a_handle_on_the_journaled_object() {
    let temp = tempfile::tempdir().unwrap();
    let (source, target) = (temp.path().join("source.fits"), temp.path().join("master.fits"));
    fs::write(&source, b"master bytes").unwrap();
    let root = root_at(temp.path());
    let (staging, staged) = stage(&root, &source, &target, None).unwrap();
    let opened = InstallFolder::open(&root, temp.path(), None).unwrap();
    let (from, to) = (staging.file_name().unwrap(), target.file_name().unwrap());
    let mut other = staged.identity.clone();
    other.file_id = Some("FFFFFFFFFFFFFFFF".into());
    let error = opened.rename_noreplace(from, to, false, &other).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidData, "{error}");
    assert!(!target.exists(), "another object's handle publishes nothing");
    assert!(staging.exists(), "the stage keeps its name");
    opened.rename_noreplace(from, to, false, &staged.identity).unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"master bytes");
    assert!(!staging.exists());
}

/// Review 2113-1, blocker 3: removing the stage's name can't be bound to
/// the staged object, so cleanup leaves the name; a replacement that took
/// it survives.
#[cfg(unix)]
#[test]
fn stage_cleanup_never_removes_a_replacement() {
    let temp = tempfile::tempdir().unwrap();
    let (source, target) = (temp.path().join("source.fits"), temp.path().join("master.fits"));
    fs::write(&source, b"master bytes").unwrap();
    crate::inventory::with_inode_only_ids(|| {
        let root = root_at(temp.path());
        let (staging, staged) = stage(&root, &source, &target, None).unwrap();
        fs::remove_file(&staging).unwrap();
        fs::write(&staging, b"master bytes").unwrap();
        drop_stage(Some(&staging), Some(&staged));
        assert_eq!(fs::read(&staging).unwrap(), b"master bytes", "the replacement survives");
    });
}

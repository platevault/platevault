// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

/// Review 10, blocker 3: once the application started, a failed final save
/// keeps its output folder; nothing is removed by name. Run with
/// `--features test-pacing`.
#[cfg(feature = "test-pacing")]
#[tokio::test]
async fn a_failed_save_after_the_launch_keeps_the_folder() {
    use platevault_core::calibration_process::pacing;
    let fx = fixture().await;
    let id = fx.dark_process().await.id;
    pacing::set_refuse_save(
        id,
        Some(Box::new(|process: &CalibrationProcess| process.steps.stack.state == StepState::Done)),
    );
    let output = NativePath::from_path(&fx.output);
    let stacked = fx.library().calibration_stack(id, fx.profile, output, &fx.host).await;
    pacing::set_refuse_save(id, None);
    let error = stacked.expect_err("the final save failed");
    assert!(error.to_string().contains("needs attention"), "{error}");
    assert_eq!(fx.launcher.0.lock().unwrap().len(), 1, "the application started");
    let folders = fs::read_dir(&fx.output).unwrap().count();
    assert_eq!(folders, 1, "the launched folder stays");
}

/// Review 10, blocker 4: a store error on an ordinary watch pass, after
/// Detect saved Done and before Import saved Running, is reported, and the
/// next ordinary pass runs the process on, without an app restart. Run with
/// `--features test-pacing`.
#[cfg(feature = "test-pacing")]
#[tokio::test]
async fn a_watch_store_error_is_reported_and_the_next_pass_runs_on() {
    use platevault_core::calibration_process::pacing;
    let fx = fixture().await;
    let id = fx.stack().await.id;
    fx.write_master().await;
    pacing::set_refuse_save(
        id,
        Some(Box::new(|process: &CalibrationProcess| {
            process.steps.import.state == StepState::Running
        })),
    );
    let failed = fx.library().calibration_watch(&fx.host, false).await;
    pacing::set_refuse_save(id, None);
    assert!(failed.is_err(), "the store error is reported");
    let stranded = fx.library().catalog().calibration_process(id).await.unwrap();
    assert_eq!(stranded.steps.detect.state, StepState::Done);
    assert_eq!(stranded.steps.import.state, StepState::Todo);
    fx.library().calibration_watch(&fx.host, false).await.unwrap();
    let after = fx.library().catalog().calibration_process(id).await.unwrap();
    assert_eq!(after.status(), ProcessStatus::Done, "{:?}", after.failure());
}

/// Review 11, blocker 1: Detect now that saves Detect Done and then fails to
/// save Import Running leaves the process for the next ordinary watch pass,
/// which runs it on without a restart. Run with `--features test-pacing`.
#[cfg(feature = "test-pacing")]
#[tokio::test]
async fn detect_now_with_a_failed_save_is_repaired_by_the_next_pass() {
    use platevault_core::calibration_process::pacing;
    let fx = fixture().await;
    let id = fx.stack().await.id;
    fx.write_master().await;
    pacing::set_refuse_save(
        id,
        Some(Box::new(|process: &CalibrationProcess| {
            process.steps.import.state == StepState::Running
        })),
    );
    let detected = fx.library().calibration_detect_now(id, &fx.host).await;
    pacing::set_refuse_save(id, None);
    assert!(detected.is_err(), "the store error is returned");
    let stranded = fx.library().catalog().calibration_process(id).await.unwrap();
    assert_eq!(stranded.steps.detect.state, StepState::Done);
    assert_eq!(stranded.steps.import.state, StepState::Todo);
    fx.library().calibration_watch(&fx.host, false).await.unwrap();
    let after = fx.library().catalog().calibration_process(id).await.unwrap();
    assert_eq!(after.status(), ProcessStatus::Done, "{:?}", after.steps);
}

/// Review 11, blocker 1: the same for Retry. Run with `--features test-pacing`.
#[cfg(feature = "test-pacing")]
#[tokio::test]
async fn retry_with_a_failed_save_is_repaired_by_the_next_pass() {
    use platevault_core::calibration_process::pacing;
    let fx = fixture().await;
    let id = fx.stack().await.id;
    let failed = fx.library().calibration_detect_now(id, &fx.host).await.unwrap();
    assert_eq!(failed.failure().map(|f| f.step), Some(ProcessStep::Detect));
    fx.write_master().await;
    pacing::set_refuse_save(
        id,
        Some(Box::new(|process: &CalibrationProcess| {
            process.steps.import.state == StepState::Running
        })),
    );
    let retried = fx.library().calibration_retry(id, &fx.host).await;
    pacing::set_refuse_save(id, None);
    assert!(retried.is_err(), "the store error is returned");
    let stranded = fx.library().catalog().calibration_process(id).await.unwrap();
    assert_eq!(stranded.steps.detect.state, StepState::Done);
    assert_eq!(stranded.steps.import.state, StepState::Todo);
    fx.library().calibration_watch(&fx.host, false).await.unwrap();
    let after = fx.library().catalog().calibration_process(id).await.unwrap();
    assert_eq!(after.status(), ProcessStatus::Done, "{:?}", after.steps);
}

/// Review 11, blocker 2: a one-shot store failure saving the staged
/// fingerprint fails the watch pass; Import is not recorded as failed, and
/// the saved state is the last committed one. Run with `--features test-pacing`.
#[cfg(feature = "test-pacing")]
#[tokio::test]
async fn a_failed_receipt_save_is_an_error_not_an_import_failure() {
    use platevault_core::calibration_process::pacing;
    use std::sync::atomic::{AtomicBool, Ordering};
    let fx = fixture().await;
    let id = fx.stack().await.id;
    fx.write_master().await;
    let once = Arc::new(AtomicBool::new(false));
    let fired = once.clone();
    pacing::set_refuse_save(
        id,
        Some(Box::new(move |process: &CalibrationProcess| {
            process.import_staged.is_some()
                && process.steps.import.state == StepState::Running
                && !fired.swap(true, Ordering::SeqCst)
        })),
    );
    let watched = fx.library().calibration_watch(&fx.host, false).await;
    pacing::set_refuse_save(id, None);
    assert!(once.load(Ordering::SeqCst), "the staged save was reached");
    assert!(watched.is_err(), "the store error fails the pass");
    let after = fx.library().catalog().calibration_process(id).await.unwrap();
    assert!(after.failure().is_none(), "no step reads Failed: {:?}", after.steps);
    assert!(after.import_staged.is_none(), "the unsaved receipt is not on record");
}

/// Review 11, blocker 4: a Register whose caller is cancelled once its last
/// check passed still holds the stored master open through its COMMIT. Run
/// with `--features test-pacing`.
#[cfg(all(feature = "test-pacing", target_os = "linux"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancelled_register_holds_the_master_open_through_its_commit() {
    use platevault_core::calibration_process::pacing;
    let _serial = REGISTER_HOOKS.lock().await;
    let fx = fixture().await;
    let id = fx.stack().await.id;
    fx.write_master().await;
    let root = fx.world.calibration.path.to_path_buf().unwrap();
    let abort: Arc<Mutex<Option<tokio::task::AbortHandle>>> = Arc::default();
    let (aborter, check_root) = (abort.clone(), root.clone());
    pacing::set_before_register_writer(Some(Box::new(move |path: &Path| {
        if !path.starts_with(&check_root) {
            return;
        }
        for _ in 0..500 {
            if let Some(handle) = aborter.lock().unwrap().take() {
                handle.abort();
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    })));
    let open_at_commit = Arc::new(Mutex::new(None));
    let seen = open_at_commit.clone();
    pacing::set_after_register_commit(Some(Box::new(move |path: &Path| {
        if !path.starts_with(&root) {
            return;
        }
        let real = fs::canonicalize(path).unwrap();
        let open = fs::read_dir("/proc/self/fd")
            .unwrap()
            .filter_map(|entry| fs::read_link(entry.ok()?.path()).ok())
            .any(|target| target == real);
        *seen.lock().unwrap() = Some(open);
    })));
    let (library, host) = (Arc::clone(fx.library()), fx.host.clone());
    let caller = tokio::spawn(async move { library.calibration_watch(&host, false).await });
    *abort.lock().unwrap() = Some(caller.abort_handle());
    assert!(caller.await.unwrap_err().is_cancelled(), "the caller was cancelled");
    for _ in 0..500 {
        if open_at_commit.lock().unwrap().is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    pacing::set_before_register_writer(None);
    pacing::set_after_register_commit(None);
    assert_eq!(*open_at_commit.lock().unwrap(), Some(true), "the COMMIT ran with the handle open");
    let _ = id;
}

/// Review 11, blocker 5: an output folder Detect cannot read is an error,
/// never Tool output not found.
#[cfg(unix)]
#[tokio::test]
async fn a_denied_output_folder_needs_attention_not_not_found() {
    use std::os::unix::fs::PermissionsExt;
    let fx = fixture().await;
    let process = fx.stack().await;
    let folder = process.output_folder.unwrap().to_path_buf().unwrap();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read_dir(&folder).is_ok() {
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
        return;
    }
    let detected = fx.library().calibration_detect_now(process.id, &fx.host).await;
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
    let error = detected.expect_err("an unreadable folder is an error");
    assert!(error.to_string().contains("needs attention"), "{error}");
    let after = fx.library().catalog().calibration_process(process.id).await.unwrap();
    assert_needs_attention(&after, ProcessStep::Detect);
}

/// Review 11, blocker 5: a readable master beside an unreadable candidate is
/// not taken as the only master.
#[cfg(unix)]
#[tokio::test]
async fn an_unreadable_candidate_beside_a_master_needs_attention() {
    use std::os::unix::fs::PermissionsExt;
    let fx = fixture().await;
    let process = fx.stack().await;
    fx.write_master().await;
    let folder = process.output_folder.unwrap().to_path_buf().unwrap();
    let other = folder.join("master_dark_300s_b.fits");
    settled_fits(&other, &DARK_MASTER);
    fs::set_permissions(&other, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::File::open(&other).is_ok() {
        return;
    }
    let watched = fx.library().calibration_watch(&fx.host, false).await;
    let after = fx.library().catalog().calibration_process(process.id).await.unwrap();
    fs::set_permissions(&other, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(watched.is_err(), "the unreadable candidate is reported");
    assert!(after.master_id.is_none(), "nothing registered: {:?}", after.steps);
    assert_needs_attention(&after, ProcessStep::Detect);
}

/// Review 12, blocker 2: a settled candidate whose header cannot be read
/// beside a valid master stops selection; the process needs attention.
#[tokio::test]
async fn an_unreadable_header_beside_a_master_needs_attention() {
    let fx = fixture().await;
    let process = fx.stack().await;
    fx.write_master().await;
    let folder = process.output_folder.unwrap().to_path_buf().unwrap();
    let other = folder.join("master_dark_300s_b.fits");
    fs::write(&other, b"not a FITS header").unwrap();
    let file = fs::File::options().write(true).open(&other).unwrap();
    file.set_modified(SystemTime::now() - Duration::from_secs(60)).unwrap();
    let watched = fx.library().calibration_watch(&fx.host, false).await;
    assert!(watched.is_err(), "the unreadable header is reported");
    let after = fx.library().catalog().calibration_process(process.id).await.unwrap();
    assert!(after.master_id.is_none(), "nothing registered: {:?}", after.steps);
    assert_needs_attention(&after, ProcessStep::Detect);
}

/// Review 12, blocker 3: two matching masters are saved as needing
/// attention on an ordinary pass; an empty readable folder keeps waiting.
#[tokio::test]
async fn two_masters_need_attention_in_open_work() {
    let fx = fixture().await;
    let process = fx.stack().await;
    fx.library().calibration_watch(&fx.host, false).await.unwrap();
    let waiting = fx.library().catalog().calibration_process(process.id).await.unwrap();
    assert_eq!(waiting.steps.detect.state, StepState::Running, "an empty folder waits");
    fx.write_master().await;
    let folder = process.output_folder.unwrap().to_path_buf().unwrap();
    settled_fits(&folder.join("master_dark_300s_b.fits"), &DARK_MASTER);
    let watched = fx.library().calibration_watch(&fx.host, false).await;
    assert!(watched.is_err(), "two masters are reported");
    let after = fx.library().catalog().calibration_process(process.id).await.unwrap();
    assert!(after.master_id.is_none(), "nothing registered: {:?}", after.steps);
    assert_needs_attention(&after, ProcessStep::Detect);
}

/// Review 12, blocker 1: a failed catalog read in Import or Register is an
/// error up the call chain, never a Failed step; the next pass finishes.
/// Run with `--features test-pacing`.
#[cfg(feature = "test-pacing")]
#[tokio::test]
async fn a_failed_catalog_read_is_an_error_not_a_failed_step() {
    use platevault_core::calibration_process::pacing;
    for read in ["import locations", "naming overrides", "register locations"] {
        let fx = fixture().await;
        let id = fx.stack().await.id;
        fx.write_master().await;
        pacing::refuse_next_read(id, read);
        let watched = fx.library().calibration_watch(&fx.host, false).await;
        assert!(watched.is_err(), "{read}: the read error fails the pass");
        let after = fx.library().catalog().calibration_process(id).await.unwrap();
        assert!(after.failure().is_none(), "{read}: no step reads Failed: {:?}", after.steps);
        fx.library().calibration_watch(&fx.host, false).await.unwrap();
        let after = fx.library().catalog().calibration_process(id).await.unwrap();
        assert_eq!(after.status(), ProcessStatus::Done, "{read}: {:?}", after.steps);
    }
}

/// Review 11, blocker 6: a refused launch removes the attempt folder it
/// made, on each attempt.
#[tokio::test]
async fn a_refused_launch_removes_its_attempt_folder() {
    let fx = fixture().await;
    let program = fx.world.temp.path().join("other");
    fs::write(&program, b"").unwrap();
    let profile = fx
        .world
        .catalog()
        .create_profile(&ProfileInput {
            name: "Other".into(),
            kind: ProfileKind::Siril,
            executable: Some(NativePath::from_path(&program)),
            args: vec!["{view}".into()],
            capability_evidence: CapabilityEvidence::default(),
        })
        .await
        .unwrap()
        .id;
    let host = ProcessHost { launcher: Arc::new(Refusing) as Arc<dyn ViewLauncher> };
    let id = fx.dark_process().await.id;
    for _ in 0..2 {
        let output = NativePath::from_path(&fx.output);
        let refused = fx.library().calibration_stack(id, profile, output, &host).await;
        let error = refused.expect_err("the launch was refused");
        assert!(!error.to_string().contains("needs attention"), "{error}");
    }
    let left: Vec<_> = fs::read_dir(&fx.output).unwrap().collect();
    assert!(left.is_empty(), "no attempt folder is left: {left:?}");
    assert!(fx.raws_untouched(), "the raws are unchanged");
}

/// Review r12, blocker 1: a relative executable already in the catalog
/// never reaches the launcher, and no attempt folder is made for it.
#[tokio::test]
async fn a_stored_relative_executable_makes_no_launch() {
    let fx = fixture().await;
    let relative = serde_json::to_string(&NativePath::from_path(Path::new("siril"))).unwrap();
    let id = fx.profile.to_string();
    fx.world.sql("UPDATE profiles SET executable = ?1 WHERE id = ?2", &[&relative, &id]).await;
    let process = fx.dark_process().await;
    let output = NativePath::from_path(&fx.output);
    let error = fx
        .library()
        .calibration_stack(process.id, fx.profile, output, &fx.host)
        .await
        .expect_err("a relative executable is refused");
    assert!(error.to_string().contains("tool.path_not_absolute"), "{error}");
    assert!(fx.launcher.0.lock().unwrap().is_empty(), "the launcher was never called");
    let left: Vec<_> = fs::read_dir(&fx.output).map(Iterator::collect).unwrap_or_default();
    assert!(left.is_empty(), "no attempt folder is made: {left:?}");
}

/// Review 12, blocker 5: a refused launch whose attempt folder holds
/// something else could not remove it, so the folder is named on the process
/// as needing attention. Stack and Retry do not forget it while it is there.
#[tokio::test]
async fn a_refused_launch_that_cannot_clean_up_names_its_folder() {
    let fx = fixture().await;
    let program = fx.world.temp.path().join("other");
    fs::write(&program, b"").unwrap();
    let profile = fx
        .world
        .catalog()
        .create_profile(&ProfileInput {
            name: "Other".into(),
            kind: ProfileKind::Siril,
            executable: Some(NativePath::from_path(&program)),
            args: vec!["{view}".into()],
            capability_evidence: CapabilityEvidence::default(),
        })
        .await
        .unwrap()
        .id;
    let host = ProcessHost { launcher: Arc::new(ReplacingRefuser) as Arc<dyn ViewLauncher> };
    let id = fx.dark_process().await.id;
    let output = NativePath::from_path(&fx.output);
    let refused = fx.library().calibration_stack(id, profile, output.clone(), &host).await;
    let error = refused.expect_err("the launch was refused");
    assert!(error.to_string().contains("needs attention"), "{error}");
    let after = fx.library().catalog().calibration_process(id).await.unwrap();
    assert_needs_attention(&after, ProcessStep::Stack);
    let folder = after.output_folder.clone().unwrap().to_path_buf().unwrap();
    assert!(folder.starts_with(&fx.output) && folder.is_dir(), "{}", folder.display());
    let kept: Vec<_> = fs::read_dir(&folder)
        .unwrap()
        .map(|entry| fs::read(entry.unwrap().path()).unwrap())
        .collect();
    assert_eq!(kept, vec![b"someone else's file".to_vec()], "only the other file stays");
    let again = fx.library().calibration_stack(id, profile, output, &host).await;
    assert!(again.is_err(), "a new Stack does not forget the folder");
    assert!(fx.library().calibration_retry(id, &host).await.is_err(), "nor does Retry");
    let still = fx.library().catalog().calibration_process(id).await.unwrap();
    assert_eq!(still.output_folder, after.output_folder);
    assert!(fx.raws_untouched(), "the raws are unchanged");
}

/// A copy stopped before its claim, after its bytes or before its receipt
/// recovers on a reopened catalog: one install, the master's bytes and
/// permission bits, the receipt naming the journaled claim.
#[cfg(all(feature = "test-pacing", target_os = "linux"))]
#[tokio::test]
async fn a_copy_install_resumes_from_each_stop_on_a_reopened_catalog() {
    for point in ["marked", "written", "filled"] {
        let fx = fixture().await;
        let (saved, bytes, target) = copy_stopped(&fx, point, 0o640).await;
        let copy = saved.import_copy.clone().unwrap();
        assert_eq!(copy.mode, 0o640, "{point}");
        match point {
            "marked" => assert!(copy.claimed.is_none() && !target.exists(), "{point}: no claim"),
            "written" => assert_eq!(mode_of(&target), 0o600, "{point}: private until set"),
            _ => assert_eq!(mode_of(&target), 0o640, "{point}: set before the receipt"),
        }
        assert!(saved.import_installed.is_none(), "{point}: no receipt yet");
        let done = relaunched(&fx, saved.id).await;
        assert_eq!(done.status(), ProcessStatus::Done, "{point}: {:?}", done.steps);
        let stored = done.stored.clone().unwrap().to_path_buf().unwrap();
        assert_eq!(stored, target, "{point}: the journaled target");
        assert_eq!(fs::read(&stored).unwrap(), bytes, "{point}: the master's bytes");
        assert_eq!(mode_of(&stored), 0o640, "{point}: the master's mode");
        let claimed = done.import_copy.as_ref().and_then(|copy| copy.claimed.clone());
        let installed = done.import_installed.as_ref().map(|installed| installed.identity.clone());
        assert!(claimed.is_some() && claimed == installed, "{point}: the receipt is the claim");
        platevault_core::calibration_process::pacing::set_volume_lacks(
            &fx.world.calibration.path.to_path_buf().unwrap(),
            0,
        );
    }
}

/// An empty claim of a read-only master, its stop between the claim's commit
/// and the first byte, is never filled by a recovery: it needs attention,
/// and the claim, the stage and the master all stay.
#[cfg(all(feature = "test-pacing", any(target_os = "linux", target_os = "macos")))]
#[tokio::test]
async fn an_empty_claim_of_a_read_only_master_needs_attention() {
    let fx = fixture().await;
    let (saved, bytes, target) = copy_stopped(&fx, "claimed", 0o444).await;
    assert!(saved.import_copy.as_ref().unwrap().claimed.is_some(), "the claim is journaled");
    assert_eq!(fs::read(&target).unwrap(), b"", "the claim is empty");
    let stage = saved.import_staging.clone().unwrap().to_path_buf().unwrap();
    let after = relaunched(&fx, saved.id).await;
    copy_needs_attention(&after);
    assert_eq!(after.import_copy, saved.import_copy, "the journaled claim stays");
    assert_eq!(fs::read(&target).unwrap(), b"", "the claim stays empty");
    assert_eq!(mode_of(&target), 0o600, "the claim keeps its own bits");
    assert_eq!(fs::read(&stage).unwrap(), bytes, "the stage stays");
    platevault_core::calibration_process::pacing::set_volume_lacks(
        &fx.world.calibration.path.to_path_buf().unwrap(),
        0,
    );
}

/// A claim journaled on another volume with the same local file ID is not
/// the claim on this one: recovery needs attention before it sets any
/// permission bit, and the file stays as the stop left it.
#[cfg(all(feature = "test-pacing", any(target_os = "linux", target_os = "macos")))]
#[tokio::test]
async fn a_claim_journaled_on_another_volume_needs_attention() {
    let fx = fixture().await;
    let (mut saved, bytes, target) = copy_stopped(&fx, "written", 0o644).await;
    let claimed = saved.import_copy.as_mut().unwrap().claimed.as_mut().unwrap();
    claimed.volume.stable_id = Some("another-volume".into());
    let journaled = saved.import_copy.clone();
    fx.library().catalog().save_calibration_process(&mut saved).await.unwrap();
    let after = relaunched(&fx, saved.id).await;
    copy_needs_attention(&after);
    assert_eq!(after.import_copy, journaled, "the journal stays");
    assert_eq!(fs::read(&target).unwrap(), bytes, "the file's bytes stay");
    assert_eq!(mode_of(&target), 0o600, "no permission bit was set");
    platevault_core::calibration_process::pacing::set_volume_lacks(
        &fx.world.calibration.path.to_path_buf().unwrap(),
        0,
    );
}

/// Review 2240-1, finding 1: a recovery whose caller is dropped while its
/// worker is about to set the claim's permission bits keeps the process
/// fenced, so a second recovery stays busy until that worker has returned.
#[cfg(all(feature = "test-pacing", target_os = "linux"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dropped_recovery_keeps_its_worker_fenced() {
    use platevault_core::calibration_process::pacing;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;
    let _serial = REGISTER_HOOKS.lock().await;
    let fx = fixture().await;
    let (saved, bytes, target) = copy_stopped(&fx, "written", 0o644).await;
    let (reached_tx, reached) = mpsc::channel::<()>();
    let (release, release_rx) = mpsc::channel::<()>();
    let (reached_tx, release_rx) = (Mutex::new(reached_tx), Mutex::new(release_rx));
    let first = AtomicBool::new(true);
    let hook_target = target.clone();
    pacing::set_before_copy_chmod(Some(Arc::new(move |path: &Path| {
        if path != hook_target || !first.swap(false, Ordering::SeqCst) {
            return;
        }
        reached_tx.lock().unwrap().send(()).unwrap();
        let _ = release_rx.lock().unwrap().recv_timeout(Duration::from_secs(30));
    })));
    let reopened = Arc::new(Library::open(&fx.world.db, None).await.unwrap());
    let (library, host) = (Arc::clone(&reopened), fx.host.clone());
    let caller = tokio::spawn(async move { library.calibration_watch(&host, true).await });
    tokio::task::spawn_blocking(move || reached.recv_timeout(Duration::from_secs(30)))
        .await
        .unwrap()
        .expect("the first recovery reached the chmod");
    caller.abort();
    assert!(caller.await.unwrap_err().is_cancelled(), "the caller was dropped");
    // The worker still waits before its chmod: a second recovery is busy.
    let _ = reopened.calibration_watch(&fx.host, true).await;
    let busy = reopened.catalog().calibration_process(saved.id).await.unwrap();
    let retried = reopened.calibration_retry(saved.id, &fx.host).await;
    release.send(()).unwrap();
    pacing::set_before_copy_chmod(None);
    assert!(busy.import_installed.is_none(), "no second recovery committed: {:?}", busy.steps);
    assert!(retried.is_err(), "a retry is refused while the worker runs");
    assert_eq!(busy.steps.import.state, StepState::Running, "{:?}", busy.steps);
    // Once it has returned, the next recovery finishes the install.
    let mut done = busy;
    for _ in 0..100 {
        let _ = reopened.calibration_watch(&fx.host, true).await;
        done = reopened.catalog().calibration_process(saved.id).await.unwrap();
        if done.status() == ProcessStatus::Done {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(done.status(), ProcessStatus::Done, "{:?}", done.steps);
    assert_eq!(fs::read(&target).unwrap(), bytes);
    assert_eq!(mode_of(&target), 0o644);
    pacing::set_volume_lacks(&fx.world.calibration.path.to_path_buf().unwrap(), 0);
}

/// Finding 1 and 4: NCOMBINE 20 for 2 handed darks and no set temperature
/// on either side are both reported, each for the user to confirm; the read
/// moves nothing.
#[tokio::test]
async fn a_count_off_the_hand_off_and_an_unknown_value_need_confirmation() {
    let fx = fixture().await;
    let id = registered_dark(&fx, "master_dark_300s.fits", &DARK_MASTER).await;
    let (read, rows) = blockers_of(&fx, id).await;
    assert_eq!((read.handed, read.stack_count), (2, Some(20)));
    assert_eq!(
        rows,
        vec![
            (RetirementBlock::CountDiffers, None, true),
            (RetirementBlock::ValueUnknown, Some(EvidenceField::SetTemperature), true),
        ]
    );
    assert!(fx.raws_untouched(), "the read moves no raw");
}

/// The control: a master whose count is the hand-off and whose every
/// matching value is recorded leaves nothing in the way.
#[tokio::test]
async fn a_matching_count_and_known_values_leave_nothing_in_the_way() {
    let fx = fixture().await;
    fx.world
        .sql(
            "UPDATE assets SET effective = json_set(effective, '$.setTemperatureC', -10.0) \
             WHERE json_extract(effective, '$.imageType') = 'DARK'",
            &[],
        )
        .await;
    let keywords = dark_master_with(&[], &[("NCOMBINE", "2"), ("SET-TEMP", "-10.0")]);
    let id = registered_dark(&fx, "master_dark_300s.fits", &keywords).await;
    let (read, rows) = blockers_of(&fx, id).await;
    assert_eq!((read.handed, read.stack_count), (2, Some(2)));
    assert_eq!(rows, vec![]);
}

/// Finding 2: a master with no IMAGETYP, named as a dark master, is a
/// master by its count, but its kind came from the name: it blocks
/// retirement outright, and no count stands in for a missing one.
#[tokio::test]
async fn a_kind_read_from_the_name_blocks_retirement() {
    let fx = fixture().await;
    let keywords = dark_master_with(&["IMAGETYP"], &[("NCOMBINE", "2")]);
    let id = registered_dark(&fx, "masterDark_300s.fits", &keywords).await;
    let (_, rows) = blockers_of(&fx, id).await;
    assert!(rows.contains(&(RetirementBlock::KindNotInHeader, None, false)), "{rows:?}");
    assert!(!rows.iter().any(|row| row.0 == RetirementBlock::CountDiffers), "{rows:?}");
}

/// Review r1, finding 1: a set read before Stack has handed nothing over,
/// so retirement is held outright: the hard blocker is reported beside
/// the unregistered one, whatever else is unknown.
#[tokio::test]
async fn an_empty_hand_off_holds_retirement() {
    let fx = fixture().await;
    let process = fx.dark_process().await;
    assert!(process.raws_frozen.is_empty(), "the process is read before Stack");
    let (read, rows) = blockers_of(&fx, process.id).await;
    assert_eq!(read.handed, 0);
    assert!(rows.contains(&(RetirementBlock::NoHandedRaws, None, false)), "{rows:?}");
    assert!(rows.contains(&(RetirementBlock::NotRegistered, None, false)), "{rows:?}");
}

/// Review r1, finding 1: a registered master whose hand-off is empty is held
/// by the hard blocker even when its count is recorded and confirmable.
#[tokio::test]
async fn a_registered_master_with_an_empty_hand_off_stays_held() {
    let fx = fixture().await;
    let id = registered_dark(&fx, "master_dark_300s.fits", &DARK_MASTER).await;
    let mut process = fx.library().catalog().calibration_process(id).await.unwrap();
    process.raws_frozen.clear();
    fx.library().catalog().save_calibration_process(&mut process).await.unwrap();
    let (read, rows) = blockers_of(&fx, id).await;
    assert_eq!((read.handed, read.stack_count), (0, Some(20)));
    assert!(rows.contains(&(RetirementBlock::NoHandedRaws, None, false)), "{rows:?}");
    assert!(!rows.iter().any(|row| row.0 == RetirementBlock::NotRegistered), "{rows:?}");
}

/// Review r1, finding 1: a registered master with every matching value
/// known but neither NCOMBINE nor STACKCNT is held on the count alone, for
/// the user to confirm.
#[tokio::test]
async fn a_missing_count_alone_needs_confirmation() {
    let fx = fixture().await;
    fx.world
        .sql(
            "UPDATE assets SET effective = json_set(effective, '$.setTemperatureC', -10.0) \
             WHERE json_extract(effective, '$.imageType') = 'DARK'",
            &[],
        )
        .await;
    let keywords = dark_master_with(&["NCOMBINE"], &[("SET-TEMP", "-10.0")]);
    let id = registered_dark(&fx, "master_dark_300s.fits", &keywords).await;
    let (read, rows) = blockers_of(&fx, id).await;
    assert_eq!((read.handed, read.stack_count), (2, None));
    assert_eq!(rows, vec![(RetirementBlock::CountUnknown, None, true)]);
}

/// Review r1, finding 2: a process registered before Detect recorded the
/// header kind has no `headerKind` in its journal. It reads as a hard
/// blocker, never a kind taken from the file name, and a new Stack on it is
/// refused: the raws stay and the blocker names no remedy on this process.
#[tokio::test]
async fn a_process_registered_without_a_header_kind_is_held_for_good() {
    let fx = fixture().await;
    let id = registered_dark(&fx, "master_dark_300s.fits", &DARK_MASTER).await;
    fx.world
        .sql(
            "UPDATE calibration_processes \
             SET process = json_remove(process, '$.detected.headerKind') WHERE id = ?1",
            &[&id.to_string()],
        )
        .await;
    let stored = fx.library().catalog().calibration_process(id).await.unwrap();
    assert_eq!(stored.detected.as_ref().unwrap().header_kind, None, "the field is omitted");
    let (_, rows) = blockers_of(&fx, id).await;
    assert!(rows.contains(&(RetirementBlock::KindNotInHeader, None, false)), "{rows:?}");
    let output = NativePath::from_path(&fx.output);
    let again = fx.library().calibration_stack(id, fx.profile, output, &fx.host).await;
    assert!(again.is_err(), "a registered process refuses a new Stack");
    assert!(fx.raws_untouched(), "the read and the refused Stack move no raw");
}

/// Review r2 and r4: the blockers read before Stack and Register clear as
/// one process steps through its states. `NoHandedRaws` clears at Stack;
/// `NotRegistered` clears only once the master is registered and Raws is
/// Done (CAL-FR-27). One fixture and one process id throughout.
#[tokio::test]
async fn pre_registration_blockers_clear_on_registration() {
    let fx = fixture().await;
    let has = |rows: &[(RetirementBlock, Option<EvidenceField>, bool)], block| {
        rows.iter().any(|row| row.0 == block)
    };
    // Not registered: both blockers hold.
    let id = fx.dark_process().await.id;
    let (_, rows) = blockers_of(&fx, id).await;
    assert!(has(&rows, RetirementBlock::NotRegistered), "{rows:?}");
    assert!(has(&rows, RetirementBlock::NoHandedRaws), "{rows:?}");
    // Stacked: the hand-off is known, no master yet.
    assert_eq!(fx.stack().await.id, id, "the same process goes on to Stack");
    let (read, rows) = blockers_of(&fx, id).await;
    assert_eq!(read.handed, 2);
    assert!(!has(&rows, RetirementBlock::NoHandedRaws), "{rows:?}");
    assert!(has(&rows, RetirementBlock::NotRegistered), "{rows:?}");
    // Registered, Raws not Done (the runner saves Register Done, then Raws
    // Running, then Raws Done): still blocked.
    fx.write_master().await;
    fx.library().calibration_watch(&fx.host, false).await.unwrap();
    let catalog = fx.library().catalog();
    let mut process = catalog.calibration_process(id).await.unwrap();
    assert_eq!(process.steps.register.state, StepState::Done, "{:?}", process.steps);
    assert_eq!(process.steps.raws.state, StepState::Done, "{:?}", process.steps);
    assert!(process.master_id.is_some());
    // Registered, Raws To do (the first state the runner saves after Register
    // Done): still blocked. Outcome unset, as before Raws completes.
    process.raws = None;
    process.steps.raws = StepRecord::todo();
    catalog.save_calibration_process(&mut process).await.unwrap();
    let (_, rows) = blockers_of(&fx, id).await;
    assert_eq!(process.id, id, "the same process id throughout");
    assert!(has(&rows, RetirementBlock::NotRegistered), "{rows:?}");
    assert!(!has(&rows, RetirementBlock::NoHandedRaws), "{rows:?}");
    // Raws Running: still blocked.
    process.steps.raws = StepRecord { state: StepState::Running, ..StepRecord::todo() };
    catalog.save_calibration_process(&mut process).await.unwrap();
    let (_, rows) = blockers_of(&fx, id).await;
    assert!(has(&rows, RetirementBlock::NotRegistered), "{rows:?}");
    assert!(!has(&rows, RetirementBlock::NoHandedRaws), "{rows:?}");
    // The watch finishes Raws on the same process: both blockers clear.
    fx.library().calibration_watch(&fx.host, true).await.unwrap();
    let done = catalog.calibration_process(id).await.unwrap();
    assert_eq!(done.steps.raws.state, StepState::Done, "{:?}", done.steps);
    let (_, rows) = blockers_of(&fx, id).await;
    assert!(!has(&rows, RetirementBlock::NotRegistered), "{rows:?}");
    assert!(!has(&rows, RetirementBlock::NoHandedRaws), "{rows:?}");
}

/// A process still stacking has no registered master, no header kind and
/// no stack count.
#[tokio::test]
async fn an_unregistered_process_is_not_retirable() {
    let fx = fixture().await;
    let id = fx.stack().await.id;
    let (read, rows) = blockers_of(&fx, id).await;
    assert_eq!((read.handed, read.stack_count), (2, None));
    assert!(rows.contains(&(RetirementBlock::NotRegistered, None, false)), "{rows:?}");
    assert!(rows.contains(&(RetirementBlock::KindNotInHeader, None, false)), "{rows:?}");
    assert!(rows.contains(&(RetirementBlock::CountUnknown, None, true)), "{rows:?}");
}

/// With nothing in the way, Trash raws moves exactly the handed frames, and
/// the process reads Trashed. A second call is refused.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn trash_raws_moves_the_handed_frames_and_reads_trashed() {
    let fx = fixture().await;
    let id = clear_dark(&fx).await;
    let read = fx.library().calibration_raws_retirement(id).await.unwrap();
    assert!(read.blockers.is_empty(), "{:?}", read.blockers);
    let report =
        fx.library().calibration_trash_raws(id, read.revision, false, os_trash(&fx)).await.unwrap();
    assert_eq!(
        (report.outcome, report.moved, report.remaining.len()),
        (RawsOutcome::Trashed, 2, 0)
    );
    assert!(dark_raws(&fx).iter().all(|(path, _)| !path.exists()), "the darks left their place");
    let others = &fx.raws[apply_support::DARKS.len()..];
    assert!(others.iter().all(|(path, _)| path.exists()), "no other raw moved");
    let stored = fx.library().catalog().calibration_process(id).await.unwrap();
    assert_eq!(stored.raws, Some(RawsOutcome::Trashed));
    let again =
        fx.library().calibration_trash_raws(id, stored.revision, false, os_trash(&fx)).await;
    assert!(matches!(again, Err(LibraryError::InvalidInput(_))), "{again:?}");
}

/// A confirmable blocker needs the user's confirmation, and a read from an
/// older revision is a conflict: nothing moves either way.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn trash_raws_needs_confirmation_and_the_revision_the_user_read() {
    let fx = fixture().await;
    let id = registered_dark(&fx, "master_dark_300s.fits", &DARK_MASTER).await;
    let read = fx.library().calibration_raws_retirement(id).await.unwrap();
    assert_ne!(read.blockers.len(), 0, "a dark master with raws has a confirmable blocker");
    let refused =
        fx.library().calibration_trash_raws(id, read.revision, false, os_trash(&fx)).await;
    assert!(matches!(refused, Err(LibraryError::InvalidInput(_))), "{refused:?}");
    let stale =
        fx.library().calibration_trash_raws(id, read.revision + 1, true, os_trash(&fx)).await;
    assert!(matches!(stale, Err(LibraryError::Conflict { .. })), "{stale:?}");
    assert!(fx.raws_untouched(), "a refused Trash moves no raw");
    let report =
        fx.library().calibration_trash_raws(id, read.revision, true, os_trash(&fx)).await.unwrap();
    assert_eq!(report.outcome, RawsOutcome::Trashed);
}

/// Keep raw calibration frames turned on refuses the Trash, and a hard
/// blocker is never cleared by the confirmation.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn trash_raws_refuses_kept_raws_and_hard_blockers() {
    let fx = fixture().await;
    let id = clear_dark(&fx).await;
    let revision = fx.library().calibration_raws_retirement(id).await.unwrap().revision;
    fx.keep_raws().await;
    let kept = fx.library().calibration_trash_raws(id, revision, true, os_trash(&fx)).await;
    assert!(matches!(kept, Err(LibraryError::InvalidInput(_))), "{kept:?}");
    assert!(fx.raws_untouched());
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn confirmation_does_not_clear_a_hard_blocker() {
    let fx = fixture().await;
    let keywords = dark_master_with(&["IMAGETYP"], &[("NCOMBINE", "2")]);
    let id = registered_dark(&fx, "masterDark_300s.fits", &keywords).await;
    let revision = fx.library().calibration_raws_retirement(id).await.unwrap().revision;
    let refused = fx.library().calibration_trash_raws(id, revision, true, os_trash(&fx)).await;
    assert!(matches!(refused, Err(LibraryError::InvalidInput(_))), "{refused:?}");
    assert!(fx.raws_untouched());
}

/// A frame changed since Stack stays, the other moves, and the process reads
/// Partial. Once the frame is whole again, a second call moves the rest.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_changed_frame_stays_and_a_retry_moves_the_rest() {
    let fx = fixture().await;
    let id = clear_dark(&fx).await;
    let revision = fx.library().calibration_raws_retirement(id).await.unwrap().revision;
    let (changed, bytes) = &dark_raws(&fx)[0];
    fs::write(changed, b"edited since Stack").unwrap();
    let first =
        fx.library().calibration_trash_raws(id, revision, false, os_trash(&fx)).await.unwrap();
    assert_eq!((first.outcome, first.moved, first.remaining.len()), (RawsOutcome::Partial, 1, 1));
    assert_eq!(first.remaining[0].reason.code, ReasonCode::SourceDrift);
    assert!(changed.exists(), "the changed frame stays");
    fs::write(changed, bytes).unwrap();
    let second = fx
        .library()
        .calibration_trash_raws(id, first.revision, false, os_trash(&fx))
        .await
        .unwrap();
    assert_eq!(
        (second.outcome, second.moved, second.remaining.len()),
        (RawsOutcome::Trashed, 2, 0)
    );
}

/// A journaled intent no outcome followed reads Uncertain after the next
/// watch pass, and the process stays Partial.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_unrecorded_move_reads_uncertain_after_a_watch_pass() {
    let fx = fixture().await;
    let id = clear_dark(&fx).await;
    let mut process = fx.library().catalog().calibration_process(id).await.unwrap();
    process.raws = Some(RawsOutcome::Partial);
    process.raws_journal = process
        .raws_frozen
        .iter()
        .map(|raw| RawMove { asset_id: raw.asset_id, state: RawMoveState::Intent, reason: None })
        .collect();
    fx.library().catalog().save_calibration_process(&mut process).await.unwrap();
    fx.library().calibration_watch(&fx.host, true).await.unwrap();
    let after = fx.library().catalog().calibration_process(id).await.unwrap();
    assert!(after.raws_journal.iter().all(|e| e.state == RawMoveState::Uncertain));
    assert_eq!(after.raws, Some(RawsOutcome::Partial));
    let retry = fx
        .library()
        .calibration_trash_raws(id, after.revision, false, os_trash(&fx))
        .await
        .unwrap();
    assert_eq!(retry.outcome, RawsOutcome::Trashed, "the frames are still in place");
}

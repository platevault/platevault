// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Update checks on startup and the buttons of an earlier run's alert.

use super::verification::assert_refused;
#[allow(clippy::wildcard_imports)]
use super::*;

// ── "Check for updates automatically" (D8, astro-plan-bzzbp) ────────────────

#[tokio::test]
async fn with_automatic_checks_off_the_startup_check_makes_no_request() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));

    rig.updater.check_on_startup(false, false).await;

    assert_eq!(source.manifest_requests(), 0, "no request while the setting is off");
    assert_eq!(rig.phase(), UpdatePhase::Idle);
}

#[tokio::test]
async fn with_automatic_checks_on_the_startup_check_runs_once() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));

    rig.updater.check_on_startup(true, false).await;
    rig.updater.check_on_startup(true, false).await;

    assert_eq!(source.manifest_requests(), 1);
    assert_eq!(rig.phase(), UpdatePhase::Available);
}

#[tokio::test]
async fn a_manual_check_works_with_automatic_checks_off() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));

    rig.updater.check_on_startup(false, false).await;
    rig.updater.check(false).await;

    assert_eq!(source.manifest_requests(), 1);
    assert_eq!(rig.phase(), UpdatePhase::Available);
}

// ── A button from an earlier run's alert (astro-plan-fzwjn) ────────────────

#[tokio::test]
async fn a_launch_check_with_automatic_checks_off_checks_once_with_the_startup_preferences() {
    let signer = Signer::new();
    let source = candidate_source(&signer, RELEASE, listing(&[published_candidate()]));
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));

    // The press arrives before the webview's startup check, which waits for
    // nothing with the setting off.
    let launch = rig.updater.clone();
    let launched = tokio::spawn(async move { launch.check_for_launch().await });
    tokio::task::yield_now().await;
    assert_eq!(source.manifest_requests(), 0, "no request before the preferences arrive");
    rig.updater.check_on_startup(false, true).await;
    tokio::time::timeout(WAIT, launched).await.expect("the launch check settled").expect("task");

    assert_eq!(source.manifest_requests(), 1);
    assert_eq!(rig.updater.current_status().version.as_deref(), Some(CANDIDATE));
}

#[tokio::test]
async fn a_launch_check_after_the_startup_check_settled_makes_no_second_request() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));

    rig.updater.check_on_startup(true, false).await;
    tokio::time::timeout(WAIT, rig.updater.check_for_launch()).await.expect("settled");

    assert_eq!(source.manifest_requests(), 1);
    assert_eq!(rig.phase(), UpdatePhase::Available);
}

#[tokio::test]
async fn a_launch_check_waits_for_preferences_from_a_slow_launch_and_checks_once() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));

    let launch = rig.updater.clone();
    let launched = tokio::spawn(async move { launch.check_for_launch().await });
    // The webview sends the preferences ten minutes late.
    tokio::time::pause();
    tokio::time::sleep(Duration::from_secs(600)).await;
    tokio::time::resume();
    assert!(!launched.is_finished(), "the press was given up on a slow launch");
    rig.updater.check_on_startup(false, false).await;
    let result = tokio::time::timeout(WAIT, launched).await.expect("settled").expect("task");

    assert_eq!(source.manifest_requests(), 1);
    assert_eq!(result.map(|status| status.phase), Some(UpdatePhase::Available));
}

#[tokio::test]
async fn a_slow_ordinary_launch_with_automatic_checks_off_makes_no_request() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));

    tokio::time::pause();
    tokio::time::sleep(Duration::from_secs(600)).await;
    tokio::time::resume();
    rig.updater.check_on_startup(false, false).await;

    assert_eq!(source.manifest_requests(), 0);
    assert_eq!(rig.phase(), UpdatePhase::Idle);
}

#[tokio::test]
async fn a_launch_check_is_bound_when_asked_not_when_awaited() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));
    rig.updater.check_on_startup(false, false).await;
    // Check A is under way when the press arrives.
    assert!(rig.updater.begin_check());
    let bound = rig.updater.check_for_launch();
    // A finds nothing; a manual check B then finds RELEASE, both before the
    // press's wait first runs.
    rig.updater.set(&mut rig.updater.lock(), super::super::State::UpToDate);
    rig.updater.check(false).await;
    assert_eq!(rig.phase(), UpdatePhase::Available);

    let result = tokio::time::timeout(WAIT, bound).await.expect("settled");
    assert_eq!(result.map(|status| status.phase), Some(UpdatePhase::UpToDate));
    assert_eq!(source.manifest_requests(), 1, "the launch check made a request of its own");
}

#[tokio::test]
async fn each_status_is_stamped_with_its_check_and_a_rising_generation() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));
    rig.updater.check_on_startup(false, false).await;
    let before = rig.updater.stamped_status().current();
    assert!(rig.updater.begin_check());
    let bound = rig.updater.check_for_launch();
    let checking = rig.updater.stamped_status().current();
    rig.updater.finish_check(false).await;
    let found = rig.updater.stamped_status().current();

    assert_eq!(checking.status.phase, UpdatePhase::Checking);
    assert_eq!(found.status.phase, UpdatePhase::Available);
    assert_eq!((checking.check, found.check), (bound.check, bound.check), "another check's id");
    assert!(before.generation < checking.generation && checking.generation < found.generation);
}

#[tokio::test]
async fn a_press_after_a_check_settled_is_bound_to_the_check_then_under_way() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));
    rig.updater.check_on_startup(false, false).await;
    assert!(rig.updater.begin_check());
    let first = rig.updater.check_for_launch();
    // A finds nothing; B starts before anyone has read A's result.
    rig.updater.set(&mut rig.updater.lock(), super::super::State::UpToDate);
    assert!(rig.updater.begin_check());
    let second = rig.updater.check_for_launch();
    assert_ne!(first.check, second.check, "the second press joined the check that settled");
    rig.updater.finish_check(false).await;

    let first = tokio::time::timeout(WAIT, first).await.expect("settled");
    let second = tokio::time::timeout(WAIT, second).await.expect("settled");
    assert_eq!(first.map(|status| status.phase), Some(UpdatePhase::UpToDate));
    assert_eq!(second.map(|status| status.phase), Some(UpdatePhase::Available));
}

#[tokio::test]
async fn a_press_bound_on_a_thread_without_a_runtime_runs_its_check_where_it_is_awaited() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));
    rig.updater.check_on_startup(false, false).await;
    // The native callback thread binds the press: it has no runtime.
    let native = rig.updater.clone();
    let bound = std::thread::spawn(move || native.check_for_launch())
        .join()
        .expect("binding on a thread without a runtime panicked");
    assert_eq!(rig.phase(), UpdatePhase::Checking, "the press was not bound on receipt");

    let result = tokio::time::timeout(WAIT, bound).await.expect("settled");
    assert_eq!(result.map(|status| status.phase), Some(UpdatePhase::Available));
    assert_eq!(source.manifest_requests(), 1);
}

#[tokio::test]
async fn a_press_before_the_preferences_reserves_the_automatic_startup_check() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));

    let bound = rig.updater.check_for_launch();
    assert_eq!(source.manifest_requests(), 0, "no request before the preferences arrive");
    rig.updater.check_on_startup(true, false).await;
    let result = tokio::time::timeout(WAIT, bound).await.expect("settled");

    assert_eq!(source.manifest_requests(), 1, "the press started a second request");
    assert_eq!(result.map(|status| status.phase), Some(UpdatePhase::Available));
}

#[tokio::test]
async fn a_button_for_another_release_leaves_the_release_now_held_untouched() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let installer = FakeInstaller::answering(vec![]);
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));
    // The button was pressed for 0.6.9; a check replaced it with RELEASE
    // before the button's task took the release.
    rig.updater.check(false).await;

    rig.updater.install_release_now("0.6.9").await;
    rig.updater.install_release_on_quit("0.6.9").await;

    let status = rig.updater.current_status();
    assert_eq!((status.phase, status.version.as_deref()), (UpdatePhase::Available, Some(RELEASE)));
    assert_eq!(source.downloads(), 0, "the other release was downloaded");
    assert_eq!(installer.calls().len(), 0, "an install ran");
    assert!(matches!(&*rig.updater.lock(), super::super::State::Available { staged: None, .. }));

    rig.updater.install_release_on_quit(RELEASE).await;
    assert_eq!(rig.phase(), UpdatePhase::InstallOnQuit, "the clicked release itself installs");
}

#[tokio::test]
async fn a_candidate_signed_for_another_version_is_refused() {
    let signer = Signer::new();
    let candidate_signature = signer.sign_with_comment(
        b"new AppImage",
        "timestamp:1760000000\tfile:update\tversion:0.8.0-rc.2",
    );
    let candidate = manifest_json(
        CANDIDATE,
        &[("linux-x86_64-appimage", CANDIDATE_PAYLOAD_URL, &candidate_signature)],
    );
    let source = FakeSource::with_candidates(
        Some(manifest_json(RELEASE, &[("linux-x86_64-appimage", PAYLOAD_URL, "unused")])),
        b"new AppImage",
        listing(&[published_candidate()]),
        vec![(CANDIDATE_MANIFEST_URL, candidate)],
    );
    let installer = FakeInstaller::answering(vec![]);
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));

    rig.updater.check_for_update(true).await;
    assert_eq!(rig.updater.current_status().phase, UpdatePhase::Available);
    rig.updater.install_now().await;

    assert_refused(&rig, &installer, "signed for version 0.8.0-rc.2");
}

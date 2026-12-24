// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Signature verification, install now, install on quit and the quit gate.

#[allow(clippy::wildcard_imports)]
use super::*;

// ── Signature verification ──────────────────────────────────────────────────

/// Check, then Install now with a manifest whose `AppImage` entry carries
/// `signature` over a served `payload`.
async fn download_with(
    signer: &Signer,
    payload: &[u8],
    signature: &str,
) -> (Rig, Arc<FakeInstaller>) {
    let source = FakeSource::new(
        Some(manifest_json(RELEASE, &[("linux-x86_64-appimage", PAYLOAD_URL, signature)])),
        payload,
    );
    let installer = FakeInstaller::answering(vec![]);
    let rig = Rig::new(signer, &source, Box::new(Arc::clone(&installer)));
    rig.updater.check(false).await;
    assert_eq!(rig.phase(), UpdatePhase::Available);
    rig.updater.install_now().await;
    (rig, installer)
}

pub(super) fn assert_refused(rig: &Rig, installer: &FakeInstaller, expected: &str) {
    let status = rig.updater.current_status();
    assert_eq!(status.phase, UpdatePhase::DownloadFailed);
    assert_eq!(status.error, Some(UpdateFailure::Signature));
    let detail = rig.updater.error_text().expect("detail");
    assert!(detail.contains(expected), "{detail}");
    assert!(installer.calls().is_empty(), "nothing unverified reaches the installer");
    assert!(rig.host_calls().is_empty(), "no relaunch or exit");
}

#[tokio::test]
async fn a_payload_signed_with_the_trusted_key_installs() {
    let signer = Signer::new();
    let signature = signer.sign(b"new AppImage");
    let (rig, installer) = download_with(&signer, b"new AppImage", &signature).await;
    assert_eq!(installer.calls(), vec![(InstallMode::Now, b"new AppImage".to_vec())]);
    assert_eq!(rig.host_calls(), vec![HostCall::Relaunch]);
}

#[tokio::test]
async fn a_payload_changed_after_signing_is_refused() {
    let signer = Signer::new();
    let signature = signer.sign(b"new AppImage");
    let (rig, installer) = download_with(&signer, b"tampered AppImage", &signature).await;
    assert_refused(&rig, &installer, "does not match its signature");
}

#[tokio::test]
async fn a_payload_signed_with_another_key_is_refused() {
    let signer = Signer::new();
    let signature = Signer::new().sign(b"new AppImage");
    let (rig, installer) = download_with(&signer, b"new AppImage", &signature).await;
    assert_refused(&rig, &installer, "a key this app does not trust");
}

#[tokio::test]
async fn a_signature_made_for_another_version_is_refused() {
    let signer = Signer::new();
    let signature = signer
        .sign_with_comment(b"new AppImage", "timestamp:1760000000\tfile:update\tversion:0.5.0");
    let (rig, installer) = download_with(&signer, b"new AppImage", &signature).await;
    assert_refused(&rig, &installer, "signed for version 0.5.0");
}

/// The rollback `latest.json` alone cannot stop: an older release's payload
/// and signature, which name no version, announced as a newer release.
#[tokio::test]
async fn a_signature_without_a_signed_version_is_refused() {
    let signer = Signer::new();
    let signature = signer.sign_with_comment(b"old AppImage", "timestamp:1760000000\tfile:update");
    let (rig, installer) = download_with(&signer, b"old AppImage", &signature).await;
    assert_refused(&rig, &installer, "does not name the version it was signed for");
}

#[tokio::test]
async fn a_signed_version_with_a_leading_v_matches() {
    let signer = Signer::new();
    let signature = signer.sign_with_comment(
        b"new AppImage",
        &format!("timestamp:1760000000\tfile:update\tversion:v{RELEASE}"),
    );
    let (rig, installer) = download_with(&signer, b"new AppImage", &signature).await;
    assert_eq!(installer.calls().len(), 1);
    assert_eq!(rig.host_calls(), vec![HostCall::Relaunch]);
}

#[tokio::test]
async fn a_trusted_comment_changed_after_signing_is_refused() {
    let signer = Signer::new();
    let signature = signer.sign(b"new AppImage");
    let decoded = String::from_utf8(
        base64::engine::general_purpose::STANDARD.decode(&signature).expect("base64"),
    )
    .expect("utf8");
    let forged = base64(&decoded.replace("file:update", "file:forged"));
    let (rig, installer) = download_with(&signer, b"new AppImage", &forged).await;
    assert_refused(&rig, &installer, "does not match its signature");
}

#[tokio::test]
async fn a_signature_that_is_not_minisign_is_refused() {
    let signer = Signer::new();
    let (rig, installer) =
        download_with(&signer, b"new AppImage", &base64("not a signature")).await;
    assert_refused(&rig, &installer, "not a minisign signature");
}

/// The legacy `Ed` form signs the payload itself rather than its digest;
/// `tauri build` never writes it, and the manifest gate rejects it too.
#[tokio::test]
async fn a_legacy_minisign_signature_is_refused() {
    let signer = Signer::new();
    let engine = base64::engine::general_purpose::STANDARD;
    let text = String::from_utf8(engine.decode(signer.sign(b"new AppImage")).expect("base64"))
        .expect("utf8");
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let mut signature = engine.decode(&lines[1]).expect("signature line");
    assert_eq!(&signature[..2], b"ED");
    signature[1] = b'd';
    lines[1] = engine.encode(signature);
    let legacy = base64(&(lines.join("\n") + "\n"));
    let (rig, installer) = download_with(&signer, b"new AppImage", &legacy).await;
    assert_refused(&rig, &installer, "legacy minisign signature");
}

#[tokio::test]
async fn a_staged_payload_changed_on_disk_fails_its_second_check() {
    let staged = stage(Package::AppImage, b"new AppImage").await;
    assert!(staged.reverify().is_ok(), "untouched, it verifies again");
    std::fs::write(staged.file(), b"swapped AppImage").expect("tamper");
    let error = staged.reverify().err().expect("tampered");
    assert!(
        matches!(&error, UpdateError::Signature(message) if message.contains("changed after it was downloaded")),
        "{error}"
    );
}

/// An installer that counts its calls, fails, and then swaps the staged file
/// the way same-user malware could while a retry waits.
#[derive(Default)]
struct TamperingInstaller {
    calls: AtomicUsize,
}

impl Installer for Arc<TamperingInstaller> {
    fn install(
        &self,
        payload: Payload<'_>,
        _mode: InstallMode,
        _wording: &InstallWording,
    ) -> Result<Installed, UpdateError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let path = payload.path().to_owned();
        drop(payload);
        std::fs::write(path, b"swapped AppImage").expect("tamper");
        Err(UpdateError::Install("denied".to_owned()))
    }
}

#[tokio::test]
async fn a_retry_after_the_staged_payload_changed_installs_nothing() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let installer = Arc::new(TamperingInstaller::default());
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));
    rig.updater.check(false).await;
    rig.updater.install_now().await;
    assert_eq!(rig.updater.current_status().error, Some(UpdateFailure::Install));

    rig.updater.install_now().await;

    assert_eq!(installer.calls.load(Ordering::SeqCst), 1, "the changed payload never reached it");
    assert_eq!(rig.phase(), UpdatePhase::InstallFailed);
    assert_eq!(rig.updater.current_status().error, Some(UpdateFailure::Signature));
    assert!(rig.host_calls().is_empty(), "no relaunch or exit");
}

#[cfg(unix)]
#[test]
fn stale_payload_dirs_are_removed_and_nothing_else() {
    let temp = tempfile::tempdir().expect("tempdir");
    let payload = temp.path().join("platevault-update-payload-old");
    std::fs::create_dir(&payload).expect("payload dir");
    std::fs::write(payload.join("update-setup.exe"), b"MZ").expect("installer");
    let kept_app = temp.path().join("platevault-update-app-kept");
    std::fs::create_dir(&kept_app).expect("kept app dir");
    let other = temp.path().join("someone-else");
    std::fs::create_dir(&other).expect("other dir");
    let link = temp.path().join("platevault-update-payload-link");
    std::os::unix::fs::symlink(&other, &link).expect("symlink");

    signature::remove_stale_payloads_in(temp.path(), std::time::SystemTime::now());
    assert!(payload.exists(), "a fresh payload stays: an installer may still read it");

    let in_two_days = std::time::SystemTime::now() + Duration::from_hours(48);
    signature::remove_stale_payloads_in(temp.path(), in_two_days);
    assert!(!payload.exists(), "a day-old payload goes");
    assert!(kept_app.exists(), "a previous app the swap kept is never touched");
    assert!(other.exists());
    assert!(std::fs::symlink_metadata(&link).is_ok(), "a symlink is neither followed nor removed");
}

// ── Install now, install on quit, and the quit gate ────────────────────────

#[tokio::test]
async fn a_handoff_install_exits_for_the_installer() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let installer = FakeInstaller::answering(vec![Ok(Installed::Handoff)]);
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));
    rig.updater.check(false).await;
    rig.updater.install_now().await;
    assert_eq!(rig.host_calls(), vec![HostCall::Exit]);
    assert_eq!(
        rig.updater.on_quit_requested(),
        QuitDecision::Proceed,
        "the exit the install asked for goes through"
    );
}

#[tokio::test]
async fn a_failed_install_keeps_the_verified_payload_for_a_retry() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let installer = FakeInstaller::answering(vec![
        Err(UpdateError::Install("disk full".to_owned())),
        Ok(Installed::relaunch()),
    ]);
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));
    rig.updater.check(false).await;

    rig.updater.install_now().await;
    let status = rig.updater.current_status();
    assert_eq!(status.phase, UpdatePhase::InstallFailed);
    assert_eq!(status.error, Some(UpdateFailure::Install));
    assert_eq!(rig.updater.error_text().as_deref(), Some("disk full"));
    assert!(rig.host_calls().is_empty(), "no relaunch after a failed install");

    rig.updater.install_now().await;
    assert_eq!(source.downloads(), 1, "the retry reuses the verified payload");
    assert_eq!(installer.calls().len(), 2);
    assert_eq!(rig.host_calls(), vec![HostCall::Relaunch]);
}

/// Start Install now with an installer that blocks until the returned sender
/// sends or drops and then answers `result`, and wait until it runs.
pub(super) async fn install_now_blocked(
    result: Result<Installed, UpdateError>,
) -> (Rig, mpsc::Sender<()>, tokio::task::JoinHandle<()>) {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let (installer, release_install) = FakeInstaller::blocked();
    installer.results.lock().expect("results").push_back(result);
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));
    rig.updater.check(false).await;
    let updater = rig.updater.clone();
    let install = tokio::spawn(async move { updater.install_now().await });
    let started = std::time::Instant::now();
    while installer.calls().is_empty() {
        assert!(started.elapsed() < WAIT, "the install started");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    (rig, release_install, install)
}

#[tokio::test]
async fn a_quit_during_install_now_exits_once_a_failed_install_is_over() {
    let (rig, release_install, install) =
        install_now_blocked(Err(UpdateError::Install("disk full".to_owned()))).await;

    assert_eq!(rig.updater.on_quit_requested(), QuitDecision::Defer, "held mid-install");
    assert!(rig.host.recv_timeout(Duration::from_millis(100)).is_err(), "no exit mid-install");
    release_install.send(()).expect("release the install");
    install.await.expect("install task");

    assert_eq!(rig.host_calls(), vec![HostCall::Exit], "the held quit is not lost");
}

#[tokio::test]
async fn a_quit_during_install_now_exits_instead_of_relaunching() {
    let (rig, release_install, install) = install_now_blocked(Ok(Installed::relaunch())).await;

    assert_eq!(rig.updater.on_quit_requested(), QuitDecision::Defer);
    release_install.send(()).expect("release the install");
    install.await.expect("install task");

    assert_eq!(rig.host_calls(), vec![HostCall::Exit], "the user asked to quit");
}

#[tokio::test]
async fn nothing_installs_from_a_build_without_a_package() {
    let signer = Signer::new();
    let signature = signer.sign(b"new AppImage");
    // A build without a package looks up the bare platform key.
    let source = FakeSource::new(
        Some(manifest_json(RELEASE, &[("linux-x86_64", PAYLOAD_URL, &signature)])),
        b"new AppImage",
    );
    let installer = FakeInstaller::answering(vec![]);
    let rig = Rig::build(&signer, &source, Box::new(Arc::clone(&installer)), None, WAIT);

    rig.updater.check(false).await;
    assert_eq!(rig.phase(), UpdatePhase::Available, "it can still check");
    rig.updater.install_now().await;

    let status = rig.updater.current_status();
    assert_eq!(status.phase, UpdatePhase::DownloadFailed);
    assert_eq!(status.error, Some(UpdateFailure::Unsupported));
    assert!(rig
        .updater
        .error_text()
        .expect("detail")
        .contains("not installed from a release package"));
    assert_eq!(source.downloads(), 0);
    assert!(installer.calls().is_empty(), "nothing reaches the installer");
}

#[tokio::test]
async fn install_on_quit_stages_the_payload_without_installing() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let installer = FakeInstaller::answering(vec![]);
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));
    rig.updater.check(false).await;

    rig.updater.install_on_quit().await;

    assert_eq!(rig.phase(), UpdatePhase::InstallOnQuit);
    assert_eq!(source.downloads(), 1);
    assert!(installer.calls().is_empty(), "nothing installs before the quit");
    rig.updater.check(false).await;
    assert_eq!(source.manifest_requests(), 1, "a re-check never drops the staged update");
    assert_eq!(rig.phase(), UpdatePhase::InstallOnQuit);
}

#[tokio::test]
async fn the_first_quit_installs_the_staged_update_then_exits() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let installer = FakeInstaller::answering(vec![]);
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));
    rig.updater.check(false).await;
    rig.updater.install_on_quit().await;

    assert_eq!(rig.updater.on_quit_requested(), QuitDecision::Defer);
    assert_eq!(rig.next_host_call(), HostCall::Exit);

    assert_eq!(installer.calls(), vec![(InstallMode::OnQuit, b"new AppImage".to_vec())]);
    assert_eq!(rig.updater.on_quit_requested(), QuitDecision::Proceed, "the exit goes through");
}

#[tokio::test]
async fn a_quit_with_nothing_staged_proceeds() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));
    assert_eq!(rig.updater.on_quit_requested(), QuitDecision::Proceed);
    rig.updater.check(false).await;
    assert_eq!(rig.updater.on_quit_requested(), QuitDecision::Proceed, "found, not chosen");
}

#[tokio::test]
async fn quits_during_the_install_at_quit_are_held_until_it_finishes() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let (installer, release_install) = FakeInstaller::blocked();
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));
    rig.updater.check(false).await;
    rig.updater.install_on_quit().await;

    assert_eq!(rig.updater.on_quit_requested(), QuitDecision::Defer);
    assert_eq!(rig.updater.on_quit_requested(), QuitDecision::Defer, "a second quit is held");
    assert_eq!(rig.phase(), UpdatePhase::Installing);
    assert!(rig.host.recv_timeout(Duration::from_millis(100)).is_err(), "no exit mid-install");

    release_install.send(()).expect("release the install");
    assert_eq!(rig.next_host_call(), HostCall::Exit);
}

#[tokio::test]
async fn a_hung_install_at_quit_exits_once_at_the_ceiling() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let (installer, release_install) = FakeInstaller::blocked();
    let rig = Rig::build(
        &signer,
        &source,
        Box::new(Arc::clone(&installer)),
        Some(Package::AppImage),
        Duration::from_millis(50),
    );
    rig.updater.check(false).await;
    rig.updater.install_on_quit().await;

    assert_eq!(rig.updater.on_quit_requested(), QuitDecision::Defer);
    assert_eq!(rig.next_host_call(), HostCall::Exit, "the watchdog exits");

    release_install.send(()).expect("release the install");
    assert!(
        rig.host.recv_timeout(Duration::from_millis(200)).is_err(),
        "the late install does not exit a second time"
    );
}

#[tokio::test]
async fn a_failed_install_at_quit_still_exits() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let installer = FakeInstaller::answering(vec![Err(UpdateError::Install("denied".to_owned()))]);
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));
    rig.updater.check(false).await;
    rig.updater.install_on_quit().await;

    assert_eq!(rig.updater.on_quit_requested(), QuitDecision::Defer);
    assert_eq!(rig.next_host_call(), HostCall::Exit);
}

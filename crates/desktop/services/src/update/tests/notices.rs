// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! What the updater says outside the webview, what the UI is told, and configuration.

use super::verification::install_now_blocked;
#[allow(clippy::wildcard_imports)]
use super::*;

// ── What the updater says outside the webview (dwwup, gffqm) ────────────────

const KEPT: &str = "/Applications/PlateVault (set aside).app";

fn previous_app_not_restored() -> UpdateError {
    UpdateError::PreviousAppNotRestored {
        kept: std::path::PathBuf::from(KEPT),
        cause: Box::new(UpdateError::Install("the move back failed".to_owned())),
    }
}

/// The macOS app this process was launched from, in [`replaced_app`].
const APP: &str = "/Applications/PlateVault.app";

/// The install refused because the app at [`APP`] was moved or replaced
/// after launch; it kept what it found there at `kept`.
fn replaced_app(kept: &[&str]) -> UpdateError {
    UpdateError::AppReplaced {
        app: std::path::PathBuf::from(APP),
        kept: kept.iter().map(std::path::PathBuf::from).collect(),
    }
}

fn replaced_app_notice_en_gb() -> HostCall {
    HostCall::Notify {
        title: "Update not installed".to_owned(),
        body: "Could not install update: the PlateVault app was moved or replaced after it was opened. Restart PlateVault, then try again.".to_owned(),
    }
}

fn kept_aside_notice_en_gb() -> HostCall {
    HostCall::Notify {
        title: "Update installed".to_owned(),
        body: format!(
            "PlateVault found another app in its place while updating. It's saved at {KEPT}."
        ),
    }
}

fn kept_notice_en_gb() -> HostCall {
    HostCall::Notify {
        title: "Update not installed".to_owned(),
        body: format!(
            "Could not install update: the previous version couldn't be put back. It's saved at {KEPT}."
        ),
    }
}

#[test]
fn updater_wording_is_cached_from_every_shipped_locale() {
    let kept = std::path::Path::new(KEPT);
    for shipped in &crate::locale::SHIPPED_LOCALES {
        let wording = super::super::wording::Wording::from_locale(shipped);
        let install = wording.install("0.7.0");
        let (expected_prompt, expected_set_aside) = if shipped.tag == "pt-BR" {
            (
                "O PlateVault precisa do nome e da senha de um administrador para instalar a atualização 0.7.0.",
                "posto de lado",
            )
        } else {
            (
                "PlateVault needs an administrator's name and password to install update 0.7.0.",
                "set aside",
            )
        };
        assert_eq!(install.admin_prompt, expected_prompt);
        assert!(!install.admin_prompt.contains('{'), "{}: {}", shipped.tag, install.admin_prompt);
        // Part of a file name root renames to: one name, no placeholder, and
        // no character that ends it or the parentheses around it.
        assert_eq!(install.set_aside, expected_set_aside);
        assert!(
            !install.set_aside.contains(['/', ':', '{', '(', ')']),
            "{}: {}",
            shipped.tag,
            install.set_aside
        );

        let expected_failed = if shipped.tag == "pt-BR" {
            "Atualização não instalada"
        } else {
            "Update not installed"
        };
        let expected_installed =
            if shipped.tag == "pt-BR" { "Atualização instalada" } else { "Update installed" };
        for (notice, title, names_kept) in [
            (wording.previous_app_kept(kept), expected_failed, true),
            (wording.app_replaced(&[]), expected_failed, false),
            (wording.app_replaced(&[kept.to_path_buf()]), expected_failed, true),
            (wording.installed_kept_aside(&[kept.to_path_buf()]), expected_installed, true),
        ] {
            assert_eq!(notice.title, title, "{}", shipped.tag);
            assert!(!notice.body.contains('{'), "{}: {}", shipped.tag, notice.body);
            assert_eq!(
                notice.body.contains(&kept.display().to_string()),
                names_kept,
                "{}: {}",
                shipped.tag,
                notice.body
            );
        }
    }
}

#[test]
fn every_kept_path_is_named() {
    let wording = super::super::wording::Wording::from_locale(crate::locale::base());
    let kept = ["/Applications/A.app", "/Users/me/B.app"].map(std::path::PathBuf::from);

    for notice in [wording.app_replaced(&kept), wording.installed_kept_aside(&kept)] {
        assert!(notice.body.contains("/Applications/A.app, /Users/me/B.app"), "{}", notice.body);
    }
}

#[tokio::test]
async fn an_install_at_quit_that_kept_the_previous_app_says_where_before_exiting() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let installer = FakeInstaller::answering(vec![Err(previous_app_not_restored())]);
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));
    rig.updater.check(false).await;
    rig.updater.install_on_quit().await;

    assert_eq!(rig.updater.on_quit_requested(), QuitDecision::Defer);

    assert_eq!(rig.next_host_call(), kept_notice_en_gb(), "the notice comes first");
    assert_eq!(rig.next_host_call(), HostCall::Exit);
}

/// The notice can take longer than what is left of the ceiling: the watchdog
/// must not exit while it is still being delivered.
#[tokio::test]
async fn the_watchdog_waits_for_the_notice_of_a_kept_previous_app() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let installer = FakeInstaller::answering(vec![Err(previous_app_not_restored())]);
    let rig = Rig::with_host(
        &signer,
        &source,
        Box::new(Arc::clone(&installer)),
        Some(Package::AppImage),
        Duration::from_millis(50),
        Duration::from_millis(300),
    );
    rig.updater.check(false).await;
    rig.updater.install_on_quit().await;

    assert_eq!(rig.updater.on_quit_requested(), QuitDecision::Defer);

    assert_eq!(rig.next_host_call(), kept_notice_en_gb(), "the notice comes first");
    assert_eq!(rig.next_host_call(), HostCall::Exit);
    assert!(
        rig.host.recv_timeout(Duration::from_millis(200)).is_err(),
        "nothing exits a second time"
    );
}

#[tokio::test]
async fn a_quit_held_during_install_now_says_where_the_previous_app_was_kept() {
    let (rig, release_install, install) =
        install_now_blocked(Err(previous_app_not_restored())).await;
    rig.locale.set_locale("pt-BR");

    assert_eq!(rig.updater.on_quit_requested(), QuitDecision::Defer);
    release_install.send(()).expect("release the install");
    install.await.expect("install task");

    assert_eq!(
        rig.host_calls(),
        vec![
            HostCall::Notify {
                title: "Atualização não instalada".to_owned(),
                body: format!(
                    "Não foi possível instalar a atualização: não foi possível restaurar a versão anterior. Ela está salva em {KEPT}."
                ),
            },
            HostCall::Exit,
        ]
    );
}

/// Without a quit, the window stays and shows the kept path itself.
#[tokio::test]
async fn install_now_without_a_quit_shows_the_kept_path_in_the_app_instead() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let installer = FakeInstaller::answering(vec![Err(previous_app_not_restored())]);
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));
    rig.updater.check(false).await;

    rig.updater.install_now().await;

    assert!(rig.host_calls().is_empty(), "no notification, relaunch or exit");
    assert_eq!(
        rig.updater.current_status().error,
        Some(UpdateFailure::PreviousAppNotRestored { kept_at: KEPT.to_owned() })
    );
}

#[tokio::test]
async fn any_other_failed_install_at_quit_exits_without_a_notice() {
    let (rig, release_install, install) =
        install_now_blocked(Err(UpdateError::Permission("cancelled".to_owned()))).await;

    assert_eq!(rig.updater.on_quit_requested(), QuitDecision::Defer);
    release_install.send(()).expect("release the install");
    install.await.expect("install task");

    assert_eq!(rig.host_calls(), vec![HostCall::Exit], "the installed app is as it was");
}

/// An install at quit over an app replaced after launch installs nothing,
/// and the next launch would run whatever is there now: the notice asks the
/// user to restart and install again (Codex `PRRT_kwDOSdTu0s6tbUCL`).
#[tokio::test]
async fn an_install_at_quit_over_a_replaced_app_asks_for_a_restart_before_exiting() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let installer = FakeInstaller::answering(vec![Err(replaced_app(&[]))]);
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));
    rig.updater.check(false).await;
    rig.updater.install_on_quit().await;

    assert_eq!(rig.updater.on_quit_requested(), QuitDecision::Defer);

    assert_eq!(rig.next_host_call(), replaced_app_notice_en_gb(), "the notice comes first");
    assert_eq!(rig.next_host_call(), HostCall::Exit);
}

#[tokio::test]
async fn a_quit_held_during_install_now_over_a_replaced_app_says_where_what_was_found_is_kept() {
    let (rig, release_install, install) = install_now_blocked(Err(replaced_app(&[KEPT]))).await;
    rig.locale.set_locale("pt-BR");

    assert_eq!(rig.updater.on_quit_requested(), QuitDecision::Defer);
    release_install.send(()).expect("release the install");
    install.await.expect("install task");

    assert_eq!(
        rig.host_calls(),
        vec![
            HostCall::Notify {
                title: "Atualização não instalada".to_owned(),
                body: format!(
                    "Não foi possível instalar a atualização: o aplicativo PlateVault foi movido ou substituído depois de ser aberto. O que estava no lugar dele está salvo em {KEPT}. Reinicie o PlateVault e tente novamente."
                ),
            },
            HostCall::Exit,
        ]
    );
}

/// The update is in place, but the install kept aside another app it found
/// in the app's place: the user is told where before the restart, which
/// leaves no window to say it in.
#[tokio::test]
async fn an_install_that_kept_another_app_aside_says_where_before_relaunching() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let kept_aside = vec![std::path::PathBuf::from(KEPT)];
    let installer = FakeInstaller::answering(vec![Ok(Installed::Relaunch { kept_aside })]);
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));
    rig.updater.check(false).await;

    rig.updater.install_now().await;

    assert_eq!(rig.host_calls(), vec![kept_aside_notice_en_gb(), HostCall::Relaunch]);
}

#[tokio::test]
async fn an_install_at_quit_that_kept_another_app_aside_says_where_before_exiting() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let kept_aside = vec![std::path::PathBuf::from(KEPT)];
    let installer = FakeInstaller::answering(vec![Ok(Installed::Relaunch { kept_aside })]);
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));
    rig.updater.check(false).await;
    rig.updater.install_on_quit().await;

    assert_eq!(rig.updater.on_quit_requested(), QuitDecision::Defer);

    assert_eq!(rig.next_host_call(), kept_aside_notice_en_gb(), "the notice comes first");
    assert_eq!(rig.next_host_call(), HostCall::Exit);
}

/// A quit held during Install now wins over the relaunch: the install that
/// kept another app aside says where, then exits.
#[tokio::test]
async fn a_quit_held_during_install_now_that_kept_another_app_aside_says_where_then_exits() {
    let kept_aside = vec![KEPT.into()];
    let (rig, release_install, install) =
        install_now_blocked(Ok(Installed::Relaunch { kept_aside })).await;

    assert_eq!(rig.updater.on_quit_requested(), QuitDecision::Defer);
    release_install.send(()).expect("release the install");
    install.await.expect("install task");

    assert_eq!(rig.host_calls(), vec![kept_aside_notice_en_gb(), HostCall::Exit], "no relaunch");
}

/// Without a quit, the window stays and shows the kept path itself.
#[tokio::test]
async fn install_now_over_a_replaced_app_shows_the_kept_path_in_the_app() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let installer = FakeInstaller::answering(vec![Err(replaced_app(&[KEPT]))]);
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));
    rig.updater.check(false).await;

    rig.updater.install_now().await;

    assert!(rig.host_calls().is_empty(), "no notification, relaunch or exit");
    assert_eq!(
        rig.updater.current_status().error,
        Some(UpdateFailure::AppReplaced { kept_at: vec![KEPT.to_owned()] })
    );
}

/// The administrator prompt and the name of what an install keeps aside are
/// the active language's (astro-plan-rx07l).
#[tokio::test]
async fn each_install_is_worded_in_the_active_language() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let installer = FakeInstaller::answering(vec![Err(UpdateError::Install("denied".to_owned()))]);
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));
    rig.updater.check(false).await;
    rig.updater.install_now().await;

    rig.locale.set_locale("pt-BR");
    assert_eq!(rig.locale.get().tag, "pt-BR");
    rig.updater.install_on_quit().await;
    assert_eq!(rig.updater.on_quit_requested(), QuitDecision::Defer);
    assert_eq!(rig.next_host_call(), HostCall::Exit);

    assert_eq!(
        installer.wordings(),
        [
            InstallWording {
                admin_prompt: format!(
                    "PlateVault needs an administrator's name and password to install update {RELEASE}."
                ),
                set_aside: "set aside".to_owned(),
            },
            InstallWording {
                admin_prompt: format!(
                    "O PlateVault precisa do nome e da senha de um administrador para instalar a atualização {RELEASE}."
                ),
                set_aside: "posto de lado".to_owned(),
            },
        ]
    );
}

#[test]
fn a_locale_that_is_not_shipped_speaks_the_base_language() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));
    rig.locale.set_locale("pt-BR");
    rig.locale.set_locale("de-DE");
    assert_eq!(rig.locale.get().tag, "en-GB");
}

#[tokio::test]
async fn install_now_after_install_on_quit_installs_at_once() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let installer = FakeInstaller::answering(vec![]);
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));
    rig.updater.check(false).await;
    rig.updater.install_on_quit().await;

    rig.updater.install_now().await;

    assert_eq!(source.downloads(), 1);
    assert_eq!(installer.calls(), vec![(InstallMode::Now, b"new AppImage".to_vec())]);
    assert_eq!(rig.host_calls(), vec![HostCall::Relaunch]);
}

#[tokio::test]
async fn download_stages_the_payload_and_keeps_offering_both_choices() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let installer = FakeInstaller::answering(vec![]);
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));
    rig.updater.check(false).await;

    assert!(rig.updater.download().await);
    assert_eq!(rig.phase(), UpdatePhase::Available);
    rig.updater.install_on_quit().await;
    assert_eq!(source.downloads(), 1, "the choice reuses the staged payload");
    assert_eq!(rig.phase(), UpdatePhase::InstallOnQuit);
}

#[tokio::test]
async fn the_status_feed_starts_with_the_current_status() {
    use crate::channels::Feed as _;

    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));
    rig.updater.check(false).await;

    let mut feed = rig.updater.status();
    let first = feed.next().await.expect("status");
    assert_eq!(first.phase, UpdatePhase::Available);
}

// ── What the UI is told ─────────────────────────────────────────────────────

#[test]
fn every_error_reaches_the_ui_as_a_code() {
    let io = |kind| UpdateError::Io(std::io::Error::from(kind));
    let cases = [
        (UpdateError::Config(String::new()), UpdateFailure::Unsupported),
        (UpdateError::Unsupported(String::new()), UpdateFailure::Unsupported),
        (UpdateError::Network(String::new()), UpdateFailure::Network),
        (UpdateError::Manifest(String::new()), UpdateFailure::Manifest),
        (UpdateError::Signature(String::new()), UpdateFailure::Signature),
        (UpdateError::Identity(String::new()), UpdateFailure::Identity),
        (replaced_app(&[]), UpdateFailure::AppReplaced { kept_at: Vec::new() }),
        (UpdateError::Permission(String::new()), UpdateFailure::Permission),
        (UpdateError::Install(String::new()), UpdateFailure::Install),
        (io(std::io::ErrorKind::PermissionDenied), UpdateFailure::Permission),
        (io(std::io::ErrorKind::StorageFull), UpdateFailure::FileSystem),
    ];
    for (error, failure) in cases {
        assert_eq!(error.failure(), failure, "{error:?}");
    }
}

#[test]
fn a_previous_app_that_was_not_put_back_is_named_to_the_ui() {
    let error = UpdateError::PreviousAppNotRestored {
        kept: std::path::PathBuf::from(KEPT),
        cause: Box::new(UpdateError::Install("disk full".to_owned())),
    };
    assert_eq!(error.failure(), UpdateFailure::PreviousAppNotRestored { kept_at: KEPT.to_owned() });
    assert_eq!(
        error.to_string(),
        format!("disk full; the previous app could not be put back and is kept at {KEPT}")
    );
}

#[test]
fn what_was_kept_from_a_replaced_app_is_named_to_the_ui() {
    let error = replaced_app(&[KEPT]);
    assert_eq!(error.failure(), UpdateFailure::AppReplaced { kept_at: vec![KEPT.to_owned()] });
    assert_eq!(
        error.to_string(),
        format!("{APP} is no longer the app PlateVault was launched from, so nothing was installed; what could not be put back is kept at {KEPT}")
    );
    assert_eq!(
        replaced_app(&[]).to_string(),
        format!("{APP} is no longer the app PlateVault was launched from, so nothing was installed; a restart launches what is there now")
    );
}

#[test]
fn the_status_serializes_its_failure_as_a_tagged_code() {
    let status = super::super::UpdateStatus {
        error: Some(UpdateFailure::PreviousAppNotRestored { kept_at: "/tmp/x.app".to_owned() }),
        ..super::super::UpdateStatus::idle()
    };
    assert_eq!(
        serde_json::to_value(&status).expect("json")["error"],
        json!({ "code": "previous-app-not-restored", "keptAt": "/tmp/x.app" })
    );
    let network = super::super::UpdateStatus {
        error: Some(UpdateFailure::Network),
        ..super::super::UpdateStatus::idle()
    };
    assert_eq!(
        serde_json::to_value(&network).expect("json")["error"],
        json!({ "code": "network" })
    );
    let replaced = super::super::UpdateStatus {
        error: Some(UpdateFailure::AppReplaced { kept_at: vec!["/tmp/x.app".to_owned()] }),
        ..super::super::UpdateStatus::idle()
    };
    assert_eq!(
        serde_json::to_value(&replaced).expect("json")["error"],
        json!({ "code": "app-replaced", "keptAt": ["/tmp/x.app"] })
    );
}

// ── Configuration ───────────────────────────────────────────────────────────

struct NoHost;

impl UpdateHost for NoHost {
    fn relaunch(&self) {}
    fn exit(&self) {}
    fn notify(&self, _title: &str, _body: &str) {}
}

fn config(releases: &str, public_key: String) -> UpdaterConfig {
    UpdaterConfig {
        current_version: Version::parse(RUNNING).expect("version"),
        releases: releases.to_owned(),
        public_key,
        platform: Platform::current(None),
        launched: LaunchedApp::record(),
    }
}

#[test]
fn a_release_list_url_that_is_not_https_is_rejected() {
    let error = Updater::new(
        config(
            "http://api.github.com/repos/platevault/platevault/releases",
            Signer::new().public_key(),
        ),
        NoHost,
        ActiveLocale::new(),
    )
    .err()
    .expect("rejected");
    assert!(matches!(error, UpdateError::Config(_)), "{error}");
}

#[test]
fn a_public_key_that_is_not_minisign_is_rejected() {
    let error =
        Updater::new(config(RELEASES_URL, base64("not a key")), NoHost, ActiveLocale::new())
            .err()
            .expect("rejected");
    assert!(matches!(error, UpdateError::Config(_)), "{error}");
}

#[test]
fn the_shipped_public_key_decodes() {
    // `plugins.updater.pubkey` in apps/desktop/src-tauri/tauri.conf.json.
    let shipped = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEMzMzJFRjQzNUMxNkVBNTgKUldSWTZoWmNRKzh5d3hnZGNJSUl5dkpiN2RuQTVPYUcycHp6SzN1d0tIWWtWNG1vSGZ6bXE2cnYK";
    assert!(TrustedKey::from_config(shipped).is_ok());
}

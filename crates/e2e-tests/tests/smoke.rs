// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Spec 037 Layer-2 real-UI smoke test (FR-007, coverage-matrix #21).
//!
//! Verifies that every top-level route loads without an uncaught React
//! render error, using the app's REAL default error boundary
//! (`apps/desktop/src/app/AppErrorBoundary.tsx`, wrapping `RouterProvider` in
//! `main.tsx`) rather than an invented `window.__alm_lastError` global (that
//! name never existed in the frontend — checked before wiring this up).
//!
//! Run: `cargo nextest run -p e2e_tests --profile e2e --run-ignored all`
//! (serial,
//! `.config/nextest.toml`).

mod common;
use std::path::Path;
use std::time::Duration;

use anyhow::Context as _;
use common::{
    has_display, standin_path, AppExited, AppSpawnFailed, E2eApp, Profiles, ResetScope,
    CLEANUP_LIMIT,
};
use serde_json::json;

/// Real top-level routes (`apps/desktop/src/app/router.tsx`). `/setup` and
/// `/projects/new` are entry points reached via first-run/creation flows
/// rather than persistent nav items, so they're covered by the dedicated
/// journeys instead of this generic sweep.
const TOP_LEVEL_ROUTES: &[(&str, &str)] = &[
    ("Sessions", "/sessions"),
    ("Inbox", "/inbox"),
    ("Calibration", "/calibration"),
    ("Targets", "/targets"),
    ("Projects", "/projects"),
    ("Archive", "/archive"),
    ("Settings", "/settings"),
];

/// Navigate to every top-level route and assert no uncaught render error
/// surfaced the shared `AppErrorBoundary` fallback (FR-007).
#[tokio::test]
#[ignore = "Layer-2 real-UI journey: needs tauri-webdriver CLI + desktop_shell --features e2e + served frontend; run via e2e.yml (--run-ignored all)"]
async fn all_top_level_screens_load() -> anyhow::Result<()> {
    let app = E2eApp::launch().await?;

    // First-run gate: a fresh DB redirects every route to /setup — both via
    // the index route's beforeLoad AND the Shell's own `setupCompleted`
    // localStorage gate (`apps/desktop/src/app/Shell.tsx`). Register one raw
    // + one project source (real `roots.register` calls), then complete the
    // WHOLE gate (backend `firstrun.complete` + the localStorage preference +
    // reload) so the real app screens are what gets exercised below, not the
    // wizard. Without the localStorage half, every `goto_route` below lands
    // back on /setup and the sweep silently re-tests the wizard seven times.
    app.wait_bridge_ready(Duration::from_secs(30)).await?;
    let raw_dir = tempfile::tempdir()?;
    let project_dir = tempfile::tempdir()?;
    let _: serde_json::Value = app
        .invoke(
            "roots_register",
            json!({ "path": raw_dir.path().to_string_lossy(), "category": "light_frames", "scanSettings": null }),
        )
        .await?;
    let _: serde_json::Value = app
        .invoke(
            "roots_register",
            json!({ "path": project_dir.path().to_string_lossy(), "category": "project", "scanSettings": null }),
        )
        .await?;
    app.complete_first_run_gate().await?;

    for (name, path) in TOP_LEVEL_ROUTES {
        app.goto_route(path).await?;
        app.wait_bridge_ready(Duration::from_secs(15)).await?;
        let has_error = app.error_boundary_visible().await?;
        anyhow::ensure!(
            !has_error,
            "route {name} ({path}) surfaced the AppErrorBoundary fallback \
             (an uncaught render error) — see FR-007"
        );
    }

    app.shutdown().await
}

/// The localStorage key both apps of the pair write. Not one the app itself
/// uses, so nothing but this test writes it.
const STORAGE_PROBE_KEY: &str = "pv-e2e-storage-probe";

/// `ERROR_INVALID_STATE` as an HRESULT: WebView2's refusal to start a second
/// environment on a user-data folder already in use. wry passes it up when it
/// cannot create the webview, and the launch error carries the app's log.
const WEBVIEW2_PROFILE_IN_USE: &str = "0x8007139f";

/// A pair failure that only a shared webview profile explains. The negative
/// control passes only on this error, so it is raised at the step that saw
/// the sharing, never inferred from the pair's whole error chain.
#[derive(Debug)]
struct SharedProfileCaught(String);

impl std::fmt::Display for SharedProfileCaught {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "storage is shared between the two apps: {}", self.0)
    }
}

impl std::error::Error for SharedProfileCaught {}

/// One step of the pair that can fail.
enum PairStep<'a> {
    /// A launch failed with `error`. `shared` marks the second launch of the
    /// control, the one that reuses the first app's webview profile;
    /// `app_exited` that the app itself exited ([`AppExited`]).
    Launch { shared: bool, app_exited: bool, error: &'a str },
    /// An app read `read` from the probe key; `other` is the other app's
    /// sentinel.
    Read { read: Option<&'a str>, other: &'a str },
}

/// Whether a failed step shows a shared profile: an app read the other app's
/// exact sentinel, or on Windows the shared launch's app exited with
/// WebView2's profile-in-use refusal. A missing or unknown value, the first
/// launch, or any other launch error is not, so it fails the control.
fn shared_profile_caught(step: &PairStep<'_>, windows: bool) -> bool {
    match step {
        PairStep::Launch { shared, app_exited, error } => {
            *shared
                && *app_exited
                && windows
                && error.to_ascii_lowercase().contains(WEBVIEW2_PROFILE_IN_USE)
        }
        PairStep::Read { read, other } => *read == Some(*other),
    }
}

/// The error for the second app's failed launch: [`SharedProfileCaught`]
/// when [`shared_profile_caught`] says so, else a plain error.
fn second_launch_failed(shared_profile: bool, err: &anyhow::Error, windows: bool) -> anyhow::Error {
    let error = format!("{err:#}");
    let message =
        format!("the second app did not launch (shared profile: {shared_profile}): {error}");
    let app_exited = err.downcast_ref::<AppExited>().is_some();
    let step = PairStep::Launch { shared: shared_profile, app_exited, error: &error };
    if shared_profile_caught(&step, windows) {
        return SharedProfileCaught(message).into();
    }
    anyhow::anyhow!(message)
}

/// Fail a probe that read `read` where `expected` was due, as
/// [`SharedProfileCaught`] when that read is the other app's sentinel.
fn check_read(
    read: Option<&str>,
    expected: Option<&str>,
    other: &str,
    what: &str,
) -> anyhow::Result<()> {
    if read == expected {
        return Ok(());
    }
    let message = format!("{what} read {read:?}, expected {expected:?}");
    if shared_profile_caught(&PairStep::Read { read, other }, cfg!(target_os = "windows")) {
        return Err(SharedProfileCaught(message).into());
    }
    anyhow::bail!(message)
}

#[test]
fn only_a_shared_profile_failure_passes_the_control() {
    let refused = "failed to create webview: WebView2 error: (0x8007139F)";
    for windows in [false, true] {
        for unrelated in [
            "failed to pick ephemeral port pair on attempt 1",
            "WEBVIEW2_USER_DATA_FOLDER is not set for the other instance",
            "launch failed after 3 port-rebind attempts",
        ] {
            let step = PairStep::Launch { shared: true, app_exited: true, error: unrelated };
            assert!(!shared_profile_caught(&step, windows), "passed: {unrelated}");
        }
        // The refusal counts only at the shared (second) launch, on Windows,
        // and only when that launch's app exited.
        let first = PairStep::Launch { shared: false, app_exited: true, error: refused };
        assert!(!shared_profile_caught(&first, windows), "first launch passed");
        let alive = PairStep::Launch { shared: true, app_exited: false, error: refused };
        assert!(!shared_profile_caught(&alive, windows), "a timeout with the app alive passed");
        let second = PairStep::Launch { shared: true, app_exited: true, error: refused };
        assert_eq!(shared_profile_caught(&second, windows), windows);
        // Only the other app's exact sentinel is a cross-read.
        for (read, caught) in [(Some("second"), true), (None, false), (Some("third"), false)] {
            let step = PairStep::Read { read, other: "second" };
            assert_eq!(shared_profile_caught(&step, windows), caught, "read {read:?}");
        }
    }
    let caught =
        |r: anyhow::Result<()>| r.unwrap_err().downcast_ref::<SharedProfileCaught>().is_some();
    assert!(check_read(Some("first"), Some("first"), "second", "first").is_ok());
    assert!(caught(check_read(Some("second"), Some("first"), "second", "first")));
    assert!(!caught(check_read(None, Some("first"), "second", "first")));
    assert!(!caught(check_read(Some("third"), Some("first"), "second", "first")));
    assert!(caught(check_read(Some("first"), None, "first", "second before writing")));
}

/// An app that refuses to start while its driver stays up ends the launch at
/// once, on its first attempt, as [`AppExited`] carrying the app's refusal.
/// At the second, shared launch that is the control's typed catch; at the
/// first launch it fails. Driven through the real session loop with the
/// stand-in driver and app (`src/bin/e2e_launcher_standin.rs`): an app that
/// refuses before its session opens, one that opens a splash session, accepts
/// the timeouts and refuses at the `main`-window wait, one that refuses while
/// the driver holds its timeouts reply, and a driver that starts three
/// seconds late, which is not an exit, before its app refuses. Each app is
/// also run gone at once and reaped by the driver, the first before its
/// `main` could write anything, and each also under a driver that keeps a
/// live child of its own: the app wrapper's status file alone proves the
/// exit, whatever the process table shows. Only the app prints the refusal,
/// so the log proves the app itself ran and refused.
#[tokio::test]
async fn a_refusing_app_ends_its_launch_at_once() {
    let standin = standin_path();
    // The stand-in under the file names it keys on (`SPLASH`, `HOLD` and
    // `SLOW_DRIVER` in the stand-in).
    let dir = tempfile::tempdir().expect("temp dir");
    let copy = |name: &str| {
        let path = dir.path().join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        std::fs::copy(&standin, &path).expect("copy the stand-in");
        path
    };
    let (splash, hold, slow, sidecar) = (
        copy("pv-standin-splash"),
        copy("pv-standin-hold"),
        copy("pv-standin-slowdriver"),
        copy("pv-standin-sidecar"),
    );
    // Gone at once and reaped by the driver (`REAP`), the first before its
    // `main` could write anything: as on Windows, where an exited app leaves
    // the process list at once.
    let (reaped, reaped_splash, reaped_hold) =
        (copy("pv-reaped"), copy("pv-standin-splash-pv-reaped"), copy("pv-standin-hold-pv-reaped"));
    let refusing = Path::new(&standin);
    let cases = [
        (refusing, refusing),
        (refusing, splash.as_path()),
        (refusing, hold.as_path()),
        (slow.as_path(), refusing),
        (refusing, reaped.as_path()),
        (refusing, reaped_splash.as_path()),
        (refusing, reaped_hold.as_path()),
        // A driver with a live child of its own: its children are never all gone.
        (sidecar.as_path(), refusing),
        (sidecar.as_path(), splash.as_path()),
        (sidecar.as_path(), hold.as_path()),
        (sidecar.as_path(), reaped.as_path()),
    ];
    for (driver, app) in cases {
        for (shared, windows) in [(false, true), (true, true), (true, false)] {
            let started = std::time::Instant::now();
            let launch = E2eApp::launch_through(driver.as_os_str(), app, LAUNCH_DEADLINE);
            // Far inside nextest's 300 s limit; the old loop waited 240 s per attempt.
            let err = match tokio::time::timeout(Duration::from_secs(60), launch).await {
                Ok(Ok(_)) => panic!("the refusing app launched: {}", app.display()),
                Ok(Err(err)) => err,
                Err(_) => panic!(
                    "the launch outlived its refused app by 60 s: {} via {}",
                    app.display(),
                    driver.display()
                ),
            };
            let exited = err.downcast_ref::<AppExited>().unwrap_or_else(|| panic!("{err:#}"));
            assert_eq!(exited.attempt, 1, "retried on fresh ports: {err:#}");
            assert!(exited.log.contains("0x8007139F"), "the app never refused: {err:#}");
            let caught = second_launch_failed(shared, &err, windows)
                .downcast_ref::<SharedProfileCaught>()
                .is_some();
            assert_eq!(caught, shared && windows, "shared {shared}, windows {windows}: {err:#}");
            eprintln!(
                "{} via {} refused in {:?}",
                app.display(),
                driver.display(),
                started.elapsed()
            );
        }
    }
}

/// Each launch attempt's deadline in the stand-in tests: far below the real
/// [`common::LAUNCH_TIMEOUT`], so a launch that relies on it fails the test.
const LAUNCH_DEADLINE: Duration = Duration::from_secs(30);

/// A driver that never answers the session request, while its app stays up,
/// fails each launch attempt at that attempt's deadline: no wait outlives it,
/// and the launch is not mistaken for an exit.
#[tokio::test]
async fn a_hung_driver_cannot_outlast_the_launch_deadline() {
    let dir = tempfile::tempdir().expect("temp dir");
    let hung = dir.path().join(format!("pv-standin-hangdriver{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(standin_path(), &hung).expect("copy the stand-in");
    let deadline = Duration::from_secs(3);
    let started = std::time::Instant::now();
    let app = standin_path();
    let launch = E2eApp::launch_through(hung.as_os_str(), Path::new(&app), deadline);
    // Three attempts, each ending at its deadline and its bounded teardown
    // (on Windows that includes a process-table query); a driver that lost
    // a reply gets no cleanup request.
    let limit = 3 * (deadline + CLEANUP_LIMIT) + Duration::from_secs(5);
    let err = match tokio::time::timeout(limit, launch).await {
        Ok(Ok(_)) => panic!("a hung driver launched"),
        Ok(Err(err)) => err,
        Err(_) => panic!("the launch outlived its deadline: {:?}", started.elapsed()),
    };
    assert!(err.downcast_ref::<AppExited>().is_none(), "a live app counted as exited: {err:#}");
    assert!(format!("{err:#}").contains("launch deadline"), "{err:#}");
    eprintln!("hung driver gave up in {:?}", started.elapsed());
}

/// Copy the stand-in into `dir` under `name`, the file name it keys on.
fn standin_named(dir: &Path, name: &str) -> std::path::PathBuf {
    let path = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(standin_path(), &path).expect("copy the stand-in");
    path
}

/// A session request whose reply is lost ends its attempt: that driver gets
/// no second request naming the app, so each attempt launches the app at
/// most once, whether the reply was lost before the launch or after it.
/// The app counts its own launches, one line per attempt's instance id.
#[tokio::test]
async fn a_lost_session_reply_never_launches_a_second_app() {
    for (driver, launched) in [("pv-standin-lostbefore", false), ("pv-standin-lostafter", true)] {
        let dir = tempfile::tempdir().expect("temp dir");
        let driver = standin_named(dir.path(), driver);
        let app = standin_named(dir.path(), "pv-counted");
        let deadline = Duration::from_secs(3);
        let launch = E2eApp::launch_through(driver.as_os_str(), &app, deadline);
        let limit = 3 * (deadline + CLEANUP_LIMIT) + Duration::from_secs(5);
        let err = match tokio::time::timeout(limit, launch).await {
            Ok(Ok(_)) => panic!("a driver that drops every reply launched"),
            Ok(Err(err)) => err,
            Err(_) => panic!("the launch outlived its deadlines: {}", driver.display()),
        };
        assert!(err.downcast_ref::<AppExited>().is_none(), "{err:#}");
        // Let an app launched just before its driver was killed log itself.
        tokio::time::sleep(Duration::from_millis(500)).await;
        let log = std::fs::read_to_string(dir.path().join("launches.log")).unwrap_or_default();
        let mut per_attempt = std::collections::BTreeMap::<&str, usize>::new();
        for line in log.lines() {
            let id = line.split(' ').next().unwrap_or_default();
            *per_attempt.entry(id).or_default() += 1;
        }
        assert!(
            per_attempt.values().all(|&n| n == 1),
            "an attempt launched the app twice via {}: {per_attempt:?}",
            driver.display()
        );
        if launched {
            assert_eq!(per_attempt.len(), 3, "one launch per attempt: {per_attempt:?}");
        }
        eprintln!("{}: launches per attempt {per_attempt:?}", driver.display());
    }
}

/// A live app whose session opened, with the driver holding a reply, ends
/// the attempt at the deadline fixed when the attempt started: an open
/// session gives no extra time.
#[tokio::test]
async fn an_open_session_cannot_outlast_the_launch_deadline() {
    let dir = tempfile::tempdir().expect("temp dir");
    let app = standin_named(dir.path(), "pv-standin-stall");
    let deadline = Duration::from_secs(3);
    let started = std::time::Instant::now();
    let driver = standin_path();
    let launch = E2eApp::launch_through(&driver, &app, deadline);
    let err = match tokio::time::timeout(Duration::from_secs(20), launch).await {
        Ok(Ok(_)) => panic!("a stalled session launched"),
        Ok(Err(err)) => err,
        Err(_) => panic!("the open session outlived its deadline: {:?}", started.elapsed()),
    };
    let elapsed = started.elapsed();
    assert!(err.downcast_ref::<AppExited>().is_none(), "a live app counted as exited: {err:#}");
    assert!(format!("{err:#}").contains("launch deadline"), "{err:#}");
    assert!(
        elapsed < deadline + CLEANUP_LIMIT + Duration::from_secs(1),
        "took {elapsed:?}: {err:#}"
    );
    eprintln!("stalled session gave up in {elapsed:?}");
}

/// A driver that exits before it serves (it could not bind its port) gets
/// no network cleanup: a foreign listener that takes the port is never
/// sent a DELETE, which would make another `tauri-webdriver` kill its app.
#[tokio::test]
async fn a_failed_launch_sends_no_delete_to_a_foreign_listener() {
    let dir = tempfile::tempdir().expect("temp dir");
    let driver = standin_named(dir.path(), "pv-standin-foreign");
    let app = std::path::PathBuf::from(standin_path());
    let launch = E2eApp::launch_through(driver.as_os_str(), &app, Duration::from_secs(3));
    let err = match tokio::time::timeout(Duration::from_secs(20), launch).await {
        Ok(Ok(_)) => panic!("a driver that never served launched"),
        Ok(Err(err)) => err,
        Err(_) => panic!("the launch outlived its deadlines"),
    };
    assert!(err.downcast_ref::<AppExited>().is_none(), "{err:#}");
    // The listeners bind 300 ms after their drivers exit.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let log = std::fs::read_to_string(dir.path().join("foreign-requests.log")).unwrap_or_default();
    assert!(log.contains("listening"), "no foreign listener ran: {log:?}");
    assert!(!log.contains("DELETE"), "a foreign listener got a DELETE: {log:?}");
}

/// The launched apps' `launches.log` beside `dir`'s stand-ins: one
/// `(instance id, pid)` per launch.
fn launches(dir: &Path) -> Vec<(String, u32)> {
    let log = std::fs::read_to_string(dir.join("launches.log")).unwrap_or_default();
    log.lines()
        .filter_map(|l| {
            let (id, pid) = l.split_once(' ')?;
            Some((id.to_owned(), pid.parse().ok()?))
        })
        .collect()
}

/// Whether `pid` still runs (Linux: `/proc`; elsewhere unknown, `false`).
fn alive(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .is_ok_and(|stat| stat.rsplit_once(')').is_some_and(|(_, rest)| !rest.starts_with(" Z")))
}

/// Run `driver` (a stand-in name) against a counted app, expecting the
/// launch to fail inside `limit`; returns the error and the stand-ins' dir.
async fn failed_launch(driver: &str, limit: Duration) -> (anyhow::Error, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("temp dir");
    let driver = standin_named(dir.path(), driver);
    let app = standin_named(dir.path(), "pv-counted");
    let launch = E2eApp::launch_through(driver.as_os_str(), &app, Duration::from_secs(3));
    let err = match tokio::time::timeout(limit, launch).await {
        Ok(Ok(_)) => panic!("{} launched", driver.display()),
        Ok(Err(err)) => err,
        Err(_) => panic!("the launch outlived {limit:?}: {}", driver.display()),
    };
    (err, dir)
}

/// The data directories the counted apps beside `dir` ran on, in launch
/// order, each with whether an earlier app's marker was already there.
fn profiles_seen(dir: &Path) -> Vec<(String, bool)> {
    let log = std::fs::read_to_string(dir.join("profiles.log")).unwrap_or_default();
    log.lines()
        .filter_map(|l| {
            let (path, seen) = l.rsplit_once(' ')?;
            Some((path.to_owned(), seen == "true"))
        })
        .collect()
}

/// Every launch attempt runs on a brand-new profile: a retry never sees what
/// a killed attempt's app wrote, even when that app's teardown was
/// confirmed.
#[tokio::test]
async fn every_attempt_runs_on_a_profile_of_its_own() {
    let (err, dir) = failed_launch("pv-standin-hangdriver", Duration::from_secs(30)).await;
    assert!(err.downcast_ref::<AppExited>().is_none(), "{err:#}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    let seen = profiles_seen(dir.path());
    assert_eq!(seen.len(), 3, "one app per attempt: {seen:?}");
    let dirs: std::collections::BTreeSet<&str> = seen.iter().map(|(d, _)| d.as_str()).collect();
    assert_eq!(dirs.len(), 3, "an attempt reused a profile: {seen:?}");
    assert!(seen.iter().all(|(_, s)| !s), "an app saw an earlier app's marker: {seen:?}");
}

/// A shutdown whose process tree cannot be proven gone (a zombie stays in
/// the driver's group) fails. A restart that preserves state then refuses,
/// and a fresh launch runs on a new profile; neither touches the old
/// database. Once a shutdown is confirmed, a preserving restart carries the
/// webview storage into a new profile. Linux: the stand-in reads its own
/// process group from `/proc`.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_unconfirmed_shutdown_fails_and_retires_its_profile() {
    let chain: &'static Profiles = Box::leak(Box::new(Profiles::new()));
    let dir = tempfile::tempdir().expect("temp dir");
    let driver = standin_path();
    let zombie = standin_named(dir.path(), "pv-counted-pv-standin-main-pv-zombie");
    let plain = standin_named(dir.path(), "pv-counted-pv-standin-main");
    let launch = |scope, app| {
        E2eApp::launch_through_chain(chain, scope, driver.as_os_str(), app, LAUNCH_DEADLINE)
    };

    let first = launch(ResetScope::Full, &zombie).await.expect("the first launch");
    let (old_db, old_dir) = (first.db_path().to_owned(), first.data_dir());
    std::fs::write(&old_db, b"the first app's database").expect("write the old db");
    let err = first.shutdown().await.expect_err("an unproven teardown reported success");
    assert!(format!("{err:#}").contains("not confirmed"), "{err:#}");

    let refused = launch(ResetScope::PreserveWebviewStorage, &plain).await;
    let refused = refused.err().expect("a preserving restart ran on an unconfirmed profile");
    assert!(format!("{refused:#}").contains("not confirmed"), "{refused:#}");

    let second = launch(ResetScope::Full, &plain).await.expect("a fresh launch");
    assert_ne!(second.data_dir(), old_dir, "the fresh launch reused the old profile");
    let storage = second.data_dir().join("localstorage");
    std::fs::create_dir_all(&storage).expect("storage dir");
    std::fs::write(storage.join("kept"), "yes").expect("write storage");
    second.shutdown().await.expect("a proven teardown");

    let third = launch(ResetScope::PreserveWebviewStorage, &plain).await.expect("a restart");
    assert!(third.data_dir().join("localstorage/kept").is_file(), "storage was not carried");
    third.shutdown().await.expect("a proven teardown");

    assert_eq!(std::fs::read(&old_db).expect("old db"), b"the first app's database");
    let seen = profiles_seen(dir.path());
    assert_eq!(seen.len(), 3, "{seen:?}");
    assert!(seen.iter().all(|(_, s)| !s), "a launch reused a profile: {seen:?}");
}

/// A driver that answers the session request naming the app with HTTP 500
/// `unknown error` (the reply thirtyfour resends a session request on, and
/// `tauri-webdriver` relaunches its app on) launches the app exactly once
/// per attempt: the request is never resent to it.
#[tokio::test]
async fn an_unknown_error_reply_never_launches_a_second_app() {
    let (err, dir) = failed_launch("pv-standin-unknown500", Duration::from_secs(30)).await;
    assert!(err.downcast_ref::<AppExited>().is_none(), "{err:#}");
    tokio::time::sleep(Duration::from_millis(500)).await;
    let spawns = std::fs::read_to_string(dir.path().join("spawns.log")).unwrap_or_default();
    let mut per_attempt = std::collections::BTreeMap::<&str, usize>::new();
    for id in spawns.lines() {
        *per_attempt.entry(id).or_default() += 1;
    }
    assert_eq!(per_attempt.len(), 3, "one launch per attempt: {per_attempt:?}: {err:#}");
    assert!(per_attempt.values().all(|&n| n == 1), "a second launch: {per_attempt:?}");
}

/// A port that a process outside the driver's tree serves, while the
/// driver itself still runs, is never sent a request: neither the session
/// request naming the app nor a cleanup DELETE. Linux only: there the
/// harness can tell whose tree a listener is in.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_port_served_outside_the_drivers_tree_is_sent_nothing() {
    let (err, dir) = failed_launch("pv-standin-squatter", Duration::from_secs(30)).await;
    assert!(err.downcast_ref::<AppExited>().is_none(), "{err:#}");
    let log = std::fs::read_to_string(dir.path().join("foreign-requests.log")).unwrap_or_default();
    assert!(log.contains("listening"), "no squatter ran: {log:?}");
    assert!(!log.contains("POST") && !log.contains("DELETE"), "the squatter got: {log:?}");
    assert!(launches(dir.path()).is_empty(), "an app launched: {err:#}");
}

/// A reply lost during the timeout setup, or during the window list, ends
/// the attempt at once: the driver gets no further request (no second
/// window list, no cleanup DELETE), and its tree is killed, app included.
#[tokio::test]
async fn a_reply_lost_after_the_session_opened_ends_the_attempt() {
    for (driver, dropped) in
        [("pv-standin-droptimeouts", "/timeouts"), ("pv-standin-dropwindows", "/window/handles")]
    {
        let started = std::time::Instant::now();
        let (err, dir) = failed_launch(driver, Duration::from_secs(30)).await;
        assert!(err.downcast_ref::<AppExited>().is_none(), "{err:#}");
        assert!(started.elapsed() < Duration::from_secs(9), "{:?}: {err:#}", started.elapsed());
        let log =
            std::fs::read_to_string(dir.path().join("driver-requests.log")).unwrap_or_default();
        let lines: Vec<&str> = log.lines().collect();
        let dropped_at = lines.iter().position(|l| l.contains(dropped));
        let dropped_at = dropped_at.unwrap_or_else(|| panic!("{dropped} never sent: {lines:?}"));
        // Requests after the lost reply: only the next attempt's, which
        // starts with its own session request.
        let after: Vec<&&str> = lines[dropped_at + 1..]
            .iter()
            .take_while(|l| !l.starts_with("GET /status") && !l.starts_with("POST /session "))
            .collect();
        assert!(after.is_empty(), "{driver}: requests after the lost reply: {after:?}");
        assert!(!log.contains("DELETE"), "{driver}: a cleanup DELETE after a lost reply: {log:?}");
        if cfg!(target_os = "linux") {
            tokio::time::sleep(Duration::from_millis(300)).await;
            for (_, pid) in launches(dir.path()) {
                assert!(!alive(pid), "{driver}: app {pid} outlived its attempt");
            }
        }
    }
}

/// A launch cancelled mid-attempt (its future dropped, as an outer timeout
/// does) still kills the attempt's tree, app included.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_cancelled_launch_leaves_no_app_behind() {
    let dir = tempfile::tempdir().expect("temp dir");
    let driver = standin_named(dir.path(), "pv-standin-hangdriver");
    let app = standin_named(dir.path(), "pv-counted");
    let launch = E2eApp::launch_through(driver.as_os_str(), &app, Duration::from_secs(30));
    assert!(tokio::time::timeout(Duration::from_secs(3), launch).await.is_err(), "it ended");
    let pids: Vec<u32> = launches(dir.path()).into_iter().map(|(_, pid)| pid).collect();
    assert_eq!(pids.len(), 1, "one app launched before the cancel: {pids:?}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(pids.iter().all(|&pid| !alive(pid)), "an app outlived the cancelled launch");
}

/// An app path the wrapper cannot run (a regular file that is not
/// executable) is a setup error, [`AppSpawnFailed`], never an app exit.
#[tokio::test]
async fn a_non_executable_app_is_a_setup_error() {
    let dir = tempfile::tempdir().expect("temp dir");
    let app = dir.path().join("not-a-program");
    std::fs::write(&app, "not a program").expect("write the file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&app, std::fs::Permissions::from_mode(0o644)).expect("chmod");
    }
    let driver = standin_path();
    let launch = E2eApp::launch_through(&driver, &app, LAUNCH_DEADLINE);
    let err = match tokio::time::timeout(Duration::from_secs(60), launch).await {
        Ok(Ok(_)) => panic!("a non-executable app launched"),
        Ok(Err(err)) => err,
        Err(_) => panic!("the launch outlived its failed spawn"),
    };
    assert!(
        err.downcast_ref::<AppExited>().is_none(),
        "a spawn failure counted as an exit: {err:#}"
    );
    let failed = err.downcast_ref::<AppSpawnFailed>().unwrap_or_else(|| panic!("{err:#}"));
    assert_eq!(failed.attempt, 1, "retried on fresh ports: {err:#}");
}

/// Write `value` under [`STORAGE_PROBE_KEY`] when given, then read the key
/// back, through `app`'s WebDriver session.
async fn probe_storage(app: &E2eApp, value: Option<&str>) -> anyhow::Result<Option<String>> {
    app.driver
        .execute(
            "var k = arguments[0], v = arguments[1];\
             if (v !== null) { localStorage.setItem(k, v); }\
             return localStorage.getItem(k);",
            vec![json!(STORAGE_PROBE_KEY), json!(value)],
        )
        .await
        .context("localStorage probe failed")?
        .convert()
        .context("localStorage probe returned neither a string nor null")
}

/// Verify that each session drives its own app: register a folder through
/// each, then require each session's app to list its own folder and not the
/// other's. Each app has its own database, so a session that reached the
/// other app (or one app reached twice) lists the wrong folder.
async fn verify_sessions(apps: [&E2eApp; 2]) -> anyhow::Result<[tempfile::TempDir; 2]> {
    let dirs = [tempfile::tempdir()?, tempfile::tempdir()?];
    for (app, dir) in apps.iter().zip(&dirs) {
        let _: serde_json::Value = app
            .invoke(
                "roots_register",
                json!({ "path": dir.path().to_string_lossy(), "category": "light_frames", "scanSettings": null }),
            )
            .await?;
    }
    let name = |dir: &Path| dir.file_name().expect("temp dir name").to_string_lossy().into_owned();
    for (i, app) in apps.iter().enumerate() {
        let roots: Vec<serde_json::Value> = app.invoke("roots_list", json!({})).await?;
        let paths: Vec<&str> = roots.iter().filter_map(|root| root["path"].as_str()).collect();
        let lists = |dir: &tempfile::TempDir| paths.iter().any(|p| p.ends_with(&name(dir.path())));
        anyhow::ensure!(
            lists(&dirs[i]) && !lists(&dirs[1 - i]),
            "session {i} does not drive its own app: it lists {paths:?}"
        );
    }
    Ok(dirs)
}

/// Two apps alive at once, each launched through the production launcher on
/// its own instance and ports. The first writes `first` under one
/// localStorage key; once that can have reached disk the second starts, must
/// not see it, and writes `second` under the same key. With both writes
/// done, each verified session reads its own value, before and after a page
/// reload. `shared_profile` gives the second app the first's webview profile:
/// the negative control, which must fail with [`SharedProfileCaught`].
async fn pair_keeps_local_storage_apart(shared_profile: bool) -> anyhow::Result<()> {
    let first = E2eApp::launch_alongside(None).await?;
    first.wait_bridge_ready(Duration::from_secs(60)).await?;
    anyhow::ensure!(probe_storage(&first, Some("first")).await? == Some("first".into()));
    // WebKitGTK and WebView2 commit localStorage to their on-disk store
    // within about a second of a write; wait so that a profile shared with
    // the second app would already hand it the first's value.
    tokio::time::sleep(Duration::from_secs(5)).await;
    let second = match E2eApp::launch_alongside(shared_profile.then_some(&first)).await {
        Ok(second) => second,
        Err(err) => {
            return Err(second_launch_failed(shared_profile, &err, cfg!(target_os = "windows")))
        }
    };
    second.wait_bridge_ready(Duration::from_secs(60)).await?;
    let _dirs = verify_sessions([&first, &second]).await?;

    let before = probe_storage(&second, None).await?;
    check_read(before.as_deref(), None, "first", "the second app, before it wrote anything,")?;
    probe_storage(&second, Some("second")).await?;
    for reload in [false, true] {
        for (app, own, other) in [(&first, "first", "second"), (&second, "second", "first")] {
            if reload {
                app.reload_page(Duration::from_secs(60)).await.context("reload failed")?;
            }
            let read = probe_storage(app, None).await?;
            let what = format!("the {own} app (after reload: {reload})");
            check_read(read.as_deref(), Some(own), other, &what)?;
        }
    }
    first.shutdown().await?;
    second.shutdown().await
}

/// Two apps launched together through the production launcher keep their
/// browser storage apart (astro-plan-02vf).
#[tokio::test]
#[ignore = "Layer-2 real-UI journey: needs tauri-webdriver CLI + desktop_shell --features e2e + served frontend; run via e2e.yml (--run-ignored all)"]
async fn two_apps_launched_together_keep_local_storage_apart() -> anyhow::Result<()> {
    if !has_display() {
        return Ok(());
    }
    pair_keeps_local_storage_apart(false).await
}

/// The negative control: give the second app the first's webview profile and
/// the storage check above must fail, so it can see a shared store.
#[cfg(not(target_os = "macos"))]
#[tokio::test]
#[ignore = "Layer-2 real-UI journey: needs tauri-webdriver CLI + desktop_shell --features e2e + served frontend; run via e2e.yml (--run-ignored all)"]
async fn a_shared_webview_profile_fails_the_storage_check() -> anyhow::Result<()> {
    if !has_display() {
        return Ok(());
    }
    let err = pair_keeps_local_storage_apart(true)
        .await
        .expect_err("two apps on one webview profile passed the storage-isolation check");
    let message = format!("{err:#}");
    // WebView2 refuses a second process on one user-data folder with other
    // options, so there the second app may never launch; WebKitGTK shares
    // the store. Either way the step that saw it raised SharedProfileCaught.
    anyhow::ensure!(
        err.downcast_ref::<SharedProfileCaught>().is_some(),
        "the check failed for another reason: {message}"
    );
    eprintln!("shared profile caught: {message}");
    Ok(())
}

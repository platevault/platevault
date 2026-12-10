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
use common::{has_display, E2eApp};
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

/// In every error that only a shared webview profile explains, so the
/// negative control can tell one from an unrelated failure.
const SHARED_STORAGE: &str = "storage is shared between the two apps";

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
/// the negative control, which must fail with [`SHARED_STORAGE`].
async fn pair_keeps_local_storage_apart(shared_profile: bool) -> anyhow::Result<()> {
    let first = E2eApp::launch_alongside(None).await?;
    first.wait_bridge_ready(Duration::from_secs(60)).await?;
    anyhow::ensure!(probe_storage(&first, Some("first")).await? == Some("first".into()));
    // WebKitGTK and WebView2 commit localStorage to their on-disk store
    // within about a second of a write; wait so that a profile shared with
    // the second app would already hand it the first's value.
    tokio::time::sleep(Duration::from_secs(5)).await;
    let second =
        E2eApp::launch_alongside(shared_profile.then_some(&first)).await.with_context(|| {
            format!("the second app did not launch (shared profile: {shared_profile})")
        })?;
    second.wait_bridge_ready(Duration::from_secs(60)).await?;
    let _dirs = verify_sessions([&first, &second]).await?;

    let before = probe_storage(&second, None).await?;
    anyhow::ensure!(
        before.is_none(),
        "{SHARED_STORAGE}: the second app read {before:?} before it wrote anything"
    );
    probe_storage(&second, Some("second")).await?;
    for reload in [false, true] {
        for (app, own) in [(&first, "first"), (&second, "second")] {
            if reload {
                app.driver.refresh().await.context("reload failed")?;
                app.wait_bridge_ready(Duration::from_secs(60)).await?;
            }
            let read = probe_storage(app, None).await?;
            anyhow::ensure!(
                read.as_deref() == Some(own),
                "{SHARED_STORAGE}: the {own} app read {read:?} (after reload: {reload})"
            );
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
    // WebView2 refuses a second process on one user-data folder, so there
    // the second app never launches; WebKitGTK shares the store.
    let launch_refused =
        cfg!(target_os = "windows") && message.contains("the second app did not launch");
    anyhow::ensure!(
        message.contains(SHARED_STORAGE) || launch_refused,
        "the check failed for another reason: {message}"
    );
    eprintln!("shared profile caught: {message}");
    Ok(())
}

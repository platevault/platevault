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

/// Register a folder through each app, then require each session to list its
/// own folder and not the other's. Each app has its own database, so a
/// session that reached the other app (or one app twice) lists the wrong one.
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
    let name = |dir: &tempfile::TempDir| {
        dir.path().file_name().expect("temp dir name").to_string_lossy().into_owned()
    };
    for (i, app) in apps.iter().enumerate() {
        let roots: Vec<serde_json::Value> = app.invoke("roots_list", json!({})).await?;
        let paths: Vec<&str> = roots.iter().filter_map(|root| root["path"].as_str()).collect();
        let lists = |dir: &tempfile::TempDir| paths.iter().any(|p| p.ends_with(&name(dir)));
        anyhow::ensure!(
            lists(&dirs[i]) && !lists(&dirs[1 - i]),
            "session {i} does not drive its own app: it lists {paths:?}"
        );
    }
    Ok(dirs)
}

/// Two apps launched together keep their registered roots and their browser
/// storage apart (astro-plan-02vf). The first writes `first` under one
/// localStorage key; once that can have reached disk the second starts, must
/// not see it, and writes `second` under the same key. Each app then reads
/// its own value, before and after a page reload. On macOS this is the only
/// check that `data_store_identifier` (`apps/desktop/src-tauri/src/lib.rs`)
/// gives each instance its own WKWebView store; nextest separates processes,
/// not webview stores.
///
/// PR-justified: about 15 s of runtime per run (two app launches, a 5 s wait
/// for the first write to reach disk), kept because no unit test can see a
/// webview store shared between two running apps.
#[tokio::test]
#[ignore = "Layer-2 real-UI journey: needs tauri-webdriver CLI + desktop_shell --features e2e + served frontend; run via e2e.yml (--run-ignored all)"]
async fn two_apps_launched_together_keep_local_storage_apart() -> anyhow::Result<()> {
    if !has_display() {
        return Ok(());
    }
    let first = E2eApp::launch_alongside(None).await?;
    first.wait_bridge_ready(Duration::from_secs(60)).await?;
    anyhow::ensure!(probe_storage(&first, Some("first")).await? == Some("first".into()));
    // WebKitGTK and WebView2 commit localStorage to their on-disk store
    // within about a second of a write; wait so that a store shared with the
    // second app would already hand it the first's value.
    tokio::time::sleep(Duration::from_secs(5)).await;
    let second = E2eApp::launch_alongside(None).await?;
    second.wait_bridge_ready(Duration::from_secs(60)).await?;
    let _dirs = verify_sessions([&first, &second]).await?;

    let before = probe_storage(&second, None).await?;
    anyhow::ensure!(
        before.is_none(),
        "the second app, before it wrote anything, read {before:?}: storage is shared with the first"
    );
    probe_storage(&second, Some("second")).await?;
    for reload in [false, true] {
        for (app, own) in [(&first, "first"), (&second, "second")] {
            if reload {
                app.reload_page(Duration::from_secs(60)).await.context("reload failed")?;
            }
            let read = probe_storage(app, None).await?;
            anyhow::ensure!(
                read.as_deref() == Some(own),
                "the {own} app (after reload: {reload}) read {read:?}, expected {own:?}: storage is shared"
            );
        }
    }
    first.shutdown().await?;
    second.shutdown().await
}

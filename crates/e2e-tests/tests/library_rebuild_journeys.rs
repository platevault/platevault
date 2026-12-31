// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Real-UI journeys for the rebuilt frontend (apps/desktop-ui), astro-plan-sq6d7.
//!
//! Slice D: the Calibration surfaces (J08/J23, legacy `calibration_ui_journeys`).
//! They run the real `platevault-library` app against the rebuilt frontend built
//! with `VITE_PV_E2E=1`, read the rendered page, and use real IPC for fixtures.
//! The legacy binary stays until cutover; nextest excludes this one from the
//! legacy selections (`.config/nextest.toml`). Run it with
//! `PV_E2E_APP_BIN=<target>/debug/platevault-library PV_E2E_WINDOW_LABEL=library`
//! and `-E 'binary(library_rebuild_journeys)' --ignore-default-filter --no-tests=fail`.
//!
//! Masters enter the rebuilt library through the OS file chooser (Import
//! masters), which WebDriver cannot drive, so no journey here imports one. The
//! legacy "confirmed master shows kind-conditional detail" requirement stays
//! covered by the component tests in `calibration-page.test.tsx` until a
//! chooser-free seed exists; see the coverage matrix.

mod common;

// Slice B3a (jpak2.4): intake and plan review journeys, one file per slice so
// sibling slices do not collide. Unix only: they use the `#[cfg(unix)]` path
// helpers in `common::library`.
#[cfg(unix)]
#[path = "library_rebuild/intake.rs"]
mod intake;
#[cfg(unix)]
#[path = "library_rebuild/plan_review.rs"]
mod plan_review;

use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use common::library::ipc;
#[cfg(unix)]
use common::library::{register_calibration, write_flat};
use common::E2eApp;
use serde_json::{json, Value};
use thirtyfour::By;

fn rebuilt_shell() -> bool {
    std::env::var("PV_E2E_WINDOW_LABEL").as_deref() == Ok("library")
}

/// Launch the app with its first page rendered and first-run setup left.
///
/// `E2eApp::launch` returns once the window exists, before its page has
/// loaded: a script run then sees neither `__PV_E2E__` nor
/// `__TAURI_INTERNALS__`, so wait for the bridge first. A fresh catalog has
/// not started setup, and the app window's route guard sends every page to
/// `/setup`; "Set up later" (`defer`) lets the journey reach its page.
async fn launch() -> Result<E2eApp> {
    let app = E2eApp::launch().await?;
    app.wait_bridge_ready(Duration::from_secs(60)).await?;
    ipc(&app, "library_leave_setup", json!({ "exit": "defer" })).await?;
    Ok(app)
}

/// Go to `path` through the test bridge and wait for the page to render.
async fn navigate(app: &E2eApp, path: &str) -> Result<()> {
    let script = r"
      const cb = arguments[arguments.length - 1];
      const bridge = window.__PV_E2E__;
      if (!bridge) { cb('no __PV_E2E__ bridge: frontend not built with VITE_PV_E2E=1'); return; }
      bridge.ready().then(() => bridge.navigate(arguments[0])).then(() => cb('ok'), (e) => cb(String(e)));
    ";
    let reply: String = app.driver.execute_async(script, vec![json!(path)]).await?.convert()?;
    if reply != "ok" {
        bail!("navigate {path}: {reply}");
    }
    Ok(())
}

/// The page's visible text now.
async fn body_text(app: &E2eApp) -> Result<String> {
    Ok(app.driver.execute("return document.body.innerText", vec![]).await?.convert()?)
}

/// Poll until the page shows `needle`; the failure carries the page text.
async fn wait_text(app: &E2eApp, needle: &str) -> Result<()> {
    let start = Instant::now();
    loop {
        let text = body_text(app).await?;
        if text.contains(needle) {
            return Ok(());
        }
        if start.elapsed() > Duration::from_secs(20) {
            bail!("page never showed {needle:?}; it shows: {text}");
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// Click a page view tab (Masters, Hidden, Candidates, Raw sets) by its name.
async fn open_view(app: &E2eApp, name: &str) -> Result<()> {
    let tab =
        app.driver.find(By::XPath(format!("//*[@role='tab'][contains(., '{name}')]"))).await?;
    tab.click().await?;
    Ok(())
}

/// Serious and critical axe violations on the page now, from the real webview.
async fn axe(app: &E2eApp) -> Result<Vec<Value>> {
    let script = r"
      const cb = arguments[arguments.length - 1];
      window.__PV_E2E__.axe().then((v) => cb(v), (e) => cb([{ rule: 'axe-failed', help: String(e) }]));
    ";
    Ok(app.driver.execute_async(script, vec![]).await?.convert()?)
}

/// J23: with no masters, the Calibration page says so in each of its four views,
/// and the error boundary never shows.
#[tokio::test]
#[ignore = "needs the platevault-library e2e build and the rebuilt frontend (VITE_PV_E2E=1)"]
async fn calibration_views_show_their_empty_states() -> Result<()> {
    if !rebuilt_shell() {
        bail!("PV_E2E_WINDOW_LABEL=library is required: run against platevault-library");
    }
    let app = launch().await?;
    navigate(&app, "/calibration").await?;
    wait_text(&app, "No masters").await?;
    open_view(&app, "Hidden").await?;
    wait_text(&app, "Nothing hidden").await?;
    open_view(&app, "Raw sets").await?;
    wait_text(&app, "No raw calibration sets").await?;
    open_view(&app, "Candidates").await?;
    // The Candidates view lists what can be adopted; with no library it still renders its page.
    wait_text(&app, "Calibration").await?;
    assert!(!app.error_boundary_visible().await?, "the error boundary showed on /calibration");
    app.shutdown().await
}

/// J08/J23: raw flats registered under a Calibration location are library inputs,
/// but they are not masters: the Masters view stays empty and the Raw sets view
/// renders without an error. This is the "raws are not masters" half of the
/// legacy "masters ingest as individual items" requirement.
#[cfg(unix)]
#[tokio::test]
#[ignore = "needs the platevault-library e2e build and the rebuilt frontend (VITE_PV_E2E=1)"]
async fn calibration_raw_flats_are_inputs_not_masters() -> Result<()> {
    if !rebuilt_shell() {
        bail!("PV_E2E_WINDOW_LABEL=library is required: run against platevault-library");
    }
    let app = launch().await?;
    let dir = common::library::fixture_dir(&app)?;
    let calibration = dir.path().join("Calibration");
    for i in 0..4 {
        write_flat(&calibration, &format!("f{i:02}.fits"), "Ha", "2026-08-02", 18)?;
    }
    register_calibration(&app, &calibration, "Calibration").await?;
    let flats = ipc(
        &app,
        "calibration_list_inputs",
        json!({ "kind": "flat", "form": null, "locationId": null, "showHidden": null,
                "offset": 0, "limit": 50 }),
    )
    .await?;
    assert!(flats.as_array().is_some_and(|a| !a.is_empty()), "no flat input: {flats}");
    let masters = ipc(
        &app,
        "calibration_list_inputs",
        json!({ "kind": null, "form": "master", "locationId": null, "showHidden": null,
                "offset": 0, "limit": 50 }),
    )
    .await?;
    assert!(masters.as_array().is_some_and(Vec::is_empty), "raw flats read as masters: {masters}");

    navigate(&app, "/calibration").await?;
    wait_text(&app, "No masters").await?;
    open_view(&app, "Raw sets").await?;
    // Wait for the view to settle on either a set or its empty state, never an error page.
    let start = Instant::now();
    loop {
        let text = body_text(&app).await?;
        if text.contains("Flat") || text.contains("No raw calibration sets") {
            break;
        }
        if start.elapsed() > Duration::from_secs(20) {
            bail!("Raw sets view settled on neither a set nor its empty state: {text}");
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert!(!app.error_boundary_visible().await?, "the error boundary showed on Raw sets");
    app.shutdown().await
}

/// Accessibility of the real webview on the Calibration page in each view
/// (colour contrast included, which jsdom cannot compute): no serious or
/// critical axe violation.
#[tokio::test]
#[ignore = "needs the platevault-library e2e build and the rebuilt frontend (VITE_PV_E2E=1)"]
async fn calibration_views_have_no_serious_axe_violations() -> Result<()> {
    if !rebuilt_shell() {
        bail!("PV_E2E_WINDOW_LABEL=library is required: run against platevault-library");
    }
    let app = launch().await?;
    navigate(&app, "/calibration").await?;
    wait_text(&app, "No masters").await?;
    let mut found = Vec::new();
    for view in ["Masters", "Hidden", "Candidates", "Raw sets"] {
        open_view(&app, view).await?;
        tokio::time::sleep(Duration::from_millis(500)).await;
        for v in axe(&app).await? {
            found.push(json!({ "view": view, "violation": v }));
        }
    }
    assert!(found.is_empty(), "axe violations in the real webview: {found:#?}");
    app.shutdown().await
}

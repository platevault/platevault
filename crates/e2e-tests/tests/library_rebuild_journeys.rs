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

use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use common::library::ipc;
#[cfg(unix)]
use common::library::{
    eventually, fixture_dir, path_from_wire, path_wire, register_and_scan, seed_ngc7000_project,
    write_light,
};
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

/// Three NGC 7000 lights on three nights, scanned, and the seed Project
/// `NGC 7000 HOO` holding their sessions (`seed_ngc7000_project`). Returns the
/// fixture folder, the three light paths and the seeded Project's id.
#[cfg(unix)]
async fn seed_project_with_lights(
    app: &E2eApp,
) -> Result<(tempfile::TempDir, Vec<std::path::PathBuf>, String)> {
    let dir = fixture_dir(app)?;
    let captures = dir.path().join("Astro-T7 captures");
    let mut lights = Vec::new();
    for (i, night) in ["2026-08-01", "2026-08-02", "2026-08-03"].iter().enumerate() {
        let name = format!("l{i}.fits");
        write_light(&captures, &name, Some("NGC 7000"), "Ha", night, 22)?;
        lights.push(captures.join(name));
    }
    register_and_scan(app, &captures, "Astro-T7 captures").await?;
    let seeded = seed_ngc7000_project(app, "NGC 7000 HOO").await?;
    Ok((dir, lights, seeded.project_id))
}

/// Legacy `lifecycle_ui_journeys`: New Project… in the real page makes
/// a Project from a typed name, a saved Target picked in the subject search and
/// a ticked rig. Create opens the new Project, and the library lists it beside
/// the seeded one. The rebuilt Project has no folder yet: its folders appear at
/// Apply (see `project_apply_builds_the_view_on_disk`).
#[cfg(unix)]
#[tokio::test]
#[ignore = "needs the platevault-library e2e build and the rebuilt frontend (VITE_PV_E2E=1)"]
async fn new_project_dialog_creates_a_project_that_opens() -> Result<()> {
    if !rebuilt_shell() {
        bail!("PV_E2E_WINDOW_LABEL=library is required: run against platevault-library");
    }
    let app = launch().await?;
    let (_dir, _lights, _seeded) = seed_project_with_lights(&app).await?;

    navigate(&app, "/projects?new=open").await?;
    // The dialog opens from a useEffect after the route resolves: wait for it.
    let name = loop_find(&app, "//*[@role='dialog']//input[not(@readonly)]").await?;
    name.send_keys("Lifecycle Journey").await?;

    // Subject: search My targets for the saved NGC 7000 and pick it.
    let search = loop_find(&app, "//input[@placeholder='Name or catalogue number']").await?;
    search.send_keys("NGC 7000").await?;
    let option = loop_find(&app, "//*[@role='option'][contains(., 'NGC 7000')]").await?;
    option.click().await?;
    // Rig: the seeded `RedCat + ASI294MC`.
    // The option label is the checkbox's sibling inside the <label>, not its content.
    let rig = loop_find(&app, "//label[contains(., 'RedCat')]//*[@role='checkbox']").await?;
    rig.click().await?;

    let create = loop_find(&app, "//*[@role='dialog']//button[normalize-space(.)='Create Project' and not(@disabled) and not(@aria-disabled='true') and not(@data-disabled)]").await?;
    create.click().await?;

    // Create opens the new Project: the route is /projects/<id> and the page names it.
    wait_text(&app, "Lifecycle Journey").await?;
    let url = app.driver.current_url().await?.to_string();
    assert!(url.contains("/projects/"), "Create did not open the Project: {url}");

    let projects = ipc(
        &app,
        "project_list",
        json!({ "targetId": null, "includeClosed": null, "offset": 0, "limit": 50 }),
    )
    .await?;
    let text = projects.to_string();
    assert!(text.contains("Lifecycle Journey"), "the new Project is not listed: {text}");
    assert!(text.contains("NGC 7000 HOO"), "the seeded Project vanished: {text}");
    assert!(!app.error_boundary_visible().await?, "the error boundary showed after Create");
    app.shutdown().await
}

/// Legacy `source_view_journeys`: the Apply sheet for a Project with a
/// processing location shows the planned View, with no blocker. Apply in the
/// real sheet then builds that View on disk, one file per light, and the
/// library reports the Apply as applied.
#[cfg(unix)]
#[tokio::test]
#[ignore = "needs the platevault-library e2e build and the rebuilt frontend (VITE_PV_E2E=1)"]
async fn project_apply_builds_the_view_on_disk() -> Result<()> {
    if !rebuilt_shell() {
        bail!("PV_E2E_WINDOW_LABEL=library is required: run against platevault-library");
    }
    let app = launch().await?;
    let (dir, lights, project_id) = seed_project_with_lights(&app).await?;
    let root = dir.path().join("Processing root");
    std::fs::create_dir_all(&root)?;

    let sheet = ipc(&app, "project_apply_preview", json!({ "projectId": project_id })).await?;
    ipc(
        &app,
        "project_set_view_settings",
        json!({ "projectId": project_id, "expectedRevision": sheet["desiredRevision"],
                "settings": { "mode": "copies", "keywords": null, "profileId": null,
                              "parent": path_wire(&root) } }),
    )
    .await?;

    // The reviewable plan: one entry per light, no blocker, under the Project folder.
    let sheet = ipc(&app, "project_apply_preview", json!({ "projectId": project_id })).await?;
    assert_eq!(sheet["blockers"], json!([]), "Apply is blocked: {sheet}");
    let folder = path_from_wire(&sheet["projectFolder"])?;
    assert_eq!(folder, root.join("NGC 7000 HOO"), "{sheet}");
    let entries = sheet["entries"].as_array().cloned().unwrap_or_default();
    assert_eq!(entries.len(), lights.len(), "one planned entry per light: {sheet}");
    for light in &lights {
        let base = light.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        let planned = entries
            .iter()
            .filter_map(|e| path_from_wire(&e["path"]).ok())
            .any(|p| p.file_name().and_then(|n| n.to_str()) == Some(base));
        assert!(planned, "{base} is not in the planned View: {sheet}");
    }

    // Review and Apply in the real sheet.
    navigate(&app, &format!("/projects/{project_id}?stage=view&apply=open")).await?;
    // The sheet lists the planned folders ("1 copy"), not file names: wait for the reviewed plan, then for
    // the Apply button to enable (it stays disabled until the preview and change reads finish).
    wait_text(&app, "The new View").await?;
    let apply = loop_find(
        &app,
        "//*[@role='dialog']//button[normalize-space(.)='Apply' and not(@disabled) and not(@aria-disabled='true') and not(@data-disabled)]",
    )
    .await?;
    apply.click().await?;

    let report = eventually("the Apply to settle as applied", 60, || async {
        let latest = ipc(&app, "project_apply_latest", json!({ "projectId": project_id })).await?;
        Ok((latest["report"]["outcome"].as_str() == Some("applied")).then_some(latest))
    })
    .await?;
    assert_eq!(report["report"]["outcome"], json!("applied"), "{report}");

    // The View is on disk: one copy of each light, with the light's own bytes.
    let view = folder.join("View");
    let mut found = Vec::new();
    let mut stack = vec![view.clone()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d)? {
            let path = entry?.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                found.push(path);
            }
        }
    }
    for light in &lights {
        let base = light.file_name();
        let copy = found.iter().find(|p| p.file_name() == base);
        let copy = copy.unwrap_or_else(|| panic!("no copy of {light:?} under {view:?}: {found:?}"));
        assert_eq!(std::fs::read(copy)?, std::fs::read(light)?, "{copy:?} differs from its light");
    }
    assert!(!app.error_boundary_visible().await?, "the error boundary showed after Apply");
    app.shutdown().await
}

/// Poll for the element at `xpath` for up to 20 s.
#[cfg(unix)]
async fn loop_find(app: &E2eApp, xpath: &str) -> Result<thirtyfour::WebElement> {
    let start = Instant::now();
    loop {
        if let Ok(el) = app.driver.find(By::XPath(xpath.to_owned())).await {
            return Ok(el);
        }
        if start.elapsed() > Duration::from_secs(20) {
            bail!("no element at {xpath}; the page shows: {}", body_text(app).await?);
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

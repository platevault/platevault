// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Slice B3c (astro_plan-jpak2.6): the Sessions, Inventory and Targets
//! journeys of the rebuilt library, replacing the legacy `sessions_journeys`,
//! `inventory_journeys` and part of `targets_journeys`.
//!
//! They live in a submodule of `library_rebuild_journeys` so the one CI
//! selection (`binary(library_rebuild_journeys)`) runs them, and so sibling
//! slices adding journeys to that file do not collide with this one. Fixtures
//! are real files under a registered Captures location; the page is read from
//! the real webview.

use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

use super::common::library::ipc;
use super::common::library::{fixture_dir, register_and_scan, scan_and_wait, write_light};
use super::common::E2eApp;
use super::{body_text, launch, navigate, rebuilt_shell, wait_text};

/// Table rows the page draws now (`tr[data-row]`, one per list row).
async fn row_count(app: &E2eApp) -> Result<u64> {
    let n: u64 = app
        .driver
        .execute("return document.querySelectorAll('tr[data-row]').length", vec![])
        .await?
        .convert()?;
    Ok(n)
}

/// Poll until the page draws exactly `want` rows; the failure carries the page text.
async fn wait_rows(app: &E2eApp, want: u64) -> Result<()> {
    let start = Instant::now();
    loop {
        let got = row_count(app).await?;
        if got == want {
            return Ok(());
        }
        if start.elapsed() > Duration::from_secs(30) {
            let text = body_text(app).await?;
            bail!("expected {want} rows, the page draws {got}; it shows: {text}");
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// Buttons whose whole visible text is `label`.
async fn buttons_named(app: &E2eApp, label: &str) -> Result<u64> {
    let n: u64 = app
        .driver
        .execute(
            "return Array.from(document.querySelectorAll('button, [role=button]'))\
             .filter((b) => (b.innerText || '').trim() === arguments[0]).length",
            vec![json!(label)],
        )
        .await?
        .convert()?;
    Ok(n)
}

async fn list_sessions(app: &E2eApp) -> Result<Vec<Value>> {
    let v = ipc(
        app,
        "library_list_sessions",
        json!({ "locationId": null, "includeSuperseded": false, "filter": null,
                "offset": 0, "limit": 500 }),
    )
    .await?;
    Ok(v.as_array().cloned().unwrap_or_default())
}

/// Sessions J04 (legacy `sessions_ui_derived_view_invariants`): the Sessions
/// page is derived from the library. It is empty before anything is scanned, a
/// scanned frame becomes a session with no review or approval step, the list
/// offers no Reject or Ignore control, and a rescan with nothing new never
/// duplicates the session.
#[tokio::test]
#[ignore = "needs the platevault-library e2e build and the rebuilt frontend (VITE_PV_E2E=1)"]
async fn sessions_page_is_derived_from_the_library() -> Result<()> {
    if !rebuilt_shell() {
        bail!("PV_E2E_WINDOW_LABEL=library is required: run against platevault-library");
    }
    let app = launch().await?;

    // Nothing appears before anything is scanned.
    navigate(&app, "/sessions").await?;
    wait_text(&app, "No light sessions").await?;
    assert_eq!(row_count(&app).await?, 0, "a session row showed before any scan");
    assert!(list_sessions(&app).await?.is_empty());

    // A scan alone makes the session: no confirm, review or approve call is made.
    let dir = fixture_dir(&app)?;
    let captures = dir.path().join("Captures");
    write_light(&captures, "m31_001.fits", Some("M 31"), "Ha", "2026-08-02", 22)?;
    let location = register_and_scan(&app, &captures, "Captures").await?;
    assert_eq!(list_sessions(&app).await?.len(), 1, "one frame is one session");

    // Leave and come back so the page reads the library again.
    navigate(&app, "/calibration").await?;
    navigate(&app, "/sessions").await?;
    wait_rows(&app, 1).await?;
    let text = body_text(&app).await?;
    assert!(!text.contains("No light sessions"), "the empty state stayed with a session: {text}");

    // The list has no review-state controls to reject or ignore a session.
    for label in ["Reject", "Ignore"] {
        assert_eq!(buttons_named(&app, label).await?, 0, "a {label} control is on Sessions");
    }

    // A rescan with no new files never duplicates the session.
    scan_and_wait(&app, &location, false).await?;
    navigate(&app, "/calibration").await?;
    navigate(&app, "/sessions").await?;
    wait_rows(&app, 1).await?;
    assert_eq!(list_sessions(&app).await?.len(), 1, "a no-op rescan duplicated the session");
    assert!(!app.error_boundary_visible().await?, "the error boundary showed on /sessions");
    app.shutdown().await
}

/// Inventory (legacy `inventory_ui_reconcile_drops_externally_deleted_frame`):
/// a frame deleted behind the library's back reads Missing after the next scan.
/// The rebuilt library keeps the Missing copy in its capture (a session never
/// loses a frame silently), so the capture count stays and only that copy's
/// availability changes; the other frame stays Available.
#[tokio::test]
#[ignore = "needs the platevault-library e2e build and the rebuilt frontend (VITE_PV_E2E=1)"]
async fn inventory_rescan_marks_an_externally_deleted_frame_missing() -> Result<()> {
    if !rebuilt_shell() {
        bail!("PV_E2E_WINDOW_LABEL=library is required: run against platevault-library");
    }
    let app = launch().await?;
    let dir = fixture_dir(&app)?;
    let captures = dir.path().join("Captures");
    write_light(&captures, "keep.fits", Some("M 31"), "Ha", "2026-08-02", 22)?;
    write_light(&captures, "lose.fits", Some("M 31"), "Ha", "2026-08-02", 23)?;
    let location = register_and_scan(&app, &captures, "Captures").await?;

    let sessions = list_sessions(&app).await?;
    assert_eq!(sessions.len(), 1, "two lights of one night are one session: {sessions:?}");
    let session_id = sessions[0]["session"]["id"].as_str().context("no session id")?.to_owned();
    let detail =
        ipc(&app, "library_session", json!({ "sessionId": session_id })).await?["detail"].clone();
    let assets = detail["assets"].as_array().context("no assets")?;
    assert_eq!(assets.len(), 2, "{detail}");
    assert!(assets.iter().all(|a| a["availability"] == "available"), "{detail}");

    // The frame is lost outside the app, then the library is scanned again.
    std::fs::remove_file(captures.join("lose.fits"))?;
    scan_and_wait(&app, &location, false).await?;

    let detail =
        ipc(&app, "library_session", json!({ "sessionId": session_id })).await?["detail"].clone();
    let assets = detail["assets"].as_array().context("no assets")?;
    let missing = assets.iter().filter(|a| a["availability"] == "missing").count();
    let available = assets.iter().filter(|a| a["availability"] == "available").count();
    assert_eq!((missing, available), (1, 1), "after the rescan: {detail}");
    assert_eq!(detail["summary"]["captureCount"], json!(2), "the Missing copy stays: {detail}");

    // The page still draws the one session, without an error.
    navigate(&app, "/sessions").await?;
    wait_rows(&app, 1).await?;
    assert!(!app.error_boundary_visible().await?, "the error boundary showed on /sessions");
    app.shutdown().await
}

/// Click the first search result for `query` as the page does: a result
/// outside My targets is added, one already in it opens unchanged. Returns the
/// action (`added` or `open`) and the Target's id.
async fn search_and_choose(app: &E2eApp, query: &str) -> Result<(String, String)> {
    let found = ipc(app, "targets_search", json!({ "text": query })).await?;
    let result = found["results"]
        .as_array()
        .and_then(|r| r.first())
        .cloned()
        .with_context(|| format!("no search result for {query:?}: {found}"))?;
    let chosen = ipc(app, "targets_search_result_action", json!({ "result": result })).await?;
    let action = chosen["action"].as_str().context("no action")?.to_owned();
    let id = chosen["target"]["candidate"]["id"].as_str().context("no target id")?.to_owned();
    Ok((action, id))
}

/// Targets J09 (legacy `targets_ui_add_target_no_duplicate_on_reconfirm`):
/// choosing the same search result again never makes a second Target: the
/// first choice adds it to My targets, the second opens it, and the page draws
/// one row.
#[tokio::test]
#[ignore = "needs the platevault-library e2e build and the rebuilt frontend (VITE_PV_E2E=1)"]
async fn targets_choosing_the_same_result_again_makes_no_duplicate() -> Result<()> {
    if !rebuilt_shell() {
        bail!("PV_E2E_WINDOW_LABEL=library is required: run against platevault-library");
    }
    let app = launch().await?;
    let (first, id) = search_and_choose(&app, "M 31").await?;
    assert_eq!(first, "added");
    let (second, same) = search_and_choose(&app, "M 31").await?;
    assert_eq!(second, "open", "the Target is in My targets, so choosing it opens it");
    assert_eq!(same, id, "choosing the Target again resolved to another Target");
    navigate(&app, "/targets").await?;
    wait_rows(&app, 1).await?;
    assert!(!app.error_boundary_visible().await?, "the error boundary showed on /targets");
    app.shutdown().await
}

/// Targets J09 (legacy `targets_ui_astronomy_columns_disclose_placeholder_without_site`
/// and `targets_planner_real_astronomy_after_site_creation`): with no observing
/// site the Targets page says to add one rather than show planning values, and
/// once a site is saved the prompt is gone.
#[tokio::test]
#[ignore = "needs the platevault-library e2e build and the rebuilt frontend (VITE_PV_E2E=1)"]
async fn targets_ask_for_a_site_until_one_is_saved() -> Result<()> {
    if !rebuilt_shell() {
        bail!("PV_E2E_WINDOW_LABEL=library is required: run against platevault-library");
    }
    let app = launch().await?;
    search_and_choose(&app, "M 31").await?;
    navigate(&app, "/targets").await?;
    wait_text(&app, "Add an observing site in Settings").await?;
    wait_rows(&app, 1).await?;

    ipc(
        &app,
        "planning_save_site",
        json!({ "siteId": null, "expectedRevision": null,
                "site": { "name": "E2E Test Observatory", "latitudeDeg": 51.4778,
                          "longitudeDeg": -0.0015, "elevationM": 45.0,
                          "timeZone": "Europe/London" } }),
    )
    .await?;
    // The first saved site is not the default until it is chosen.
    let sites = ipc(&app, "planning_list_sites", json!({})).await?;
    if sites["defaultSiteId"].is_null() {
        let site_id = sites["sites"][0]["id"].clone();
        ipc(
            &app,
            "planning_set_default_site",
            json!({ "siteId": site_id, "expectedRevision": sites["settingsRevision"] }),
        )
        .await?;
    }
    // A reload reads the planning site again (a raw IPC write does not refresh the page).
    app.driver.refresh().await?;
    app.wait_bridge_ready(Duration::from_secs(60)).await?;
    wait_rows(&app, 1).await?;
    let start = Instant::now();
    loop {
        let text = body_text(&app).await?;
        if !text.contains("Add an observing site in Settings") && !text.contains("No planning site")
        {
            break;
        }
        if start.elapsed() > Duration::from_secs(20) {
            bail!("the site prompt stayed after a site was saved; the page shows: {text}");
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert!(!app.error_boundary_visible().await?, "the error boundary showed on /targets");
    app.shutdown().await
}

/// Targets J09 (legacy `targets_ui_identity_columns_stay_pinned_while_table_scrolls`,
/// spec 054 T026): the Favourite and Designation columns stay where they are
/// while the rest of the Targets table scrolls sideways. jsdom has no layout, so
/// this needs the real webview: the pinned header cell must not move while a
/// non-pinned one moves by the scrolled distance (without that control the
/// check would pass against a table that never scrolled).
#[tokio::test]
#[ignore = "needs the platevault-library e2e build and the rebuilt frontend (VITE_PV_E2E=1)"]
async fn targets_identity_columns_stay_pinned_while_the_table_scrolls() -> Result<()> {
    if !rebuilt_shell() {
        bail!("PV_E2E_WINDOW_LABEL=library is required: run against platevault-library");
    }
    let app = launch().await?;
    search_and_choose(&app, "M 31").await?;
    // A narrow window so the table overflows sideways whatever the display size.
    app.set_viewport(900, 900).await?;
    navigate(&app, "/targets").await?;
    wait_rows(&app, 1).await?;
    let script = r"
      const cb = arguments[arguments.length - 1];
      const frame = document.querySelector('[data-scroll-start]');
      if (!frame) { cb({ error: 'no pinned-table frame' }); return; }
      const heads = Array.from(frame.querySelectorAll('thead th'));
      const left = (el) => el.getBoundingClientRect().left - frame.getBoundingClientRect().left;
      const first = heads[0];
      // The control: a header pinned to neither side (Actions is pinned right).
      const unpinned = (el) => { const c = getComputedStyle(el); return c.left === 'auto' && c.right === 'auto'; };
      const last = heads.slice(1).find(unpinned);
      if (!last) { cb({ error: 'no unpinned header to compare against' }); return; }
      const before = { first: left(first), last: left(last) };
      frame.scrollLeft = 240;
      const scrolled = frame.scrollLeft;
      requestAnimationFrame(() => requestAnimationFrame(() => cb({
        overflow: frame.scrollWidth - frame.clientWidth, scrolled,
        before, after: { first: left(first), last: left(last) },
      })));
    ";
    let m: Value = app.driver.execute_async(script, vec![]).await?.convert()?;
    assert!(m["error"].is_null(), "{m}");
    let num = |v: &Value| v.as_f64().unwrap_or(f64::NAN);
    let scrolled = num(&m["scrolled"]);
    assert!(scrolled > 0.0, "the table did not scroll sideways (overflow {}): {m}", m["overflow"]);
    assert!(
        (num(&m["after"]["first"]) - num(&m["before"]["first"])).abs() <= 1.0,
        "the pinned identity column moved while the table scrolled: {m}"
    );
    let moved = num(&m["before"]["last"]) - num(&m["after"]["last"]);
    assert!((moved - scrolled).abs() <= 1.5, "a non-pinned column did not move by the scroll: {m}");
    app.shutdown().await
}

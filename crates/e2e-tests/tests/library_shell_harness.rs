// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Harness checks for the rebuilt library shell (astro_plan-s9d3t): window
//! label, restart that keeps user data, keys, and the J38/J42 Project
//! fixture. Run with `PV_E2E_APP_BIN=<target>/debug/platevault-library`,
//! `PV_E2E_WINDOW_LABEL=library` and the rebuilt frontend served on
//! `PV_DEV_URL`/`PV_LIBRARY_FRONTEND_URL`.

mod common;

use std::time::Duration;

use anyhow::Result;
use common::library::{ipc, press, seed_ngc7000_project, write_light};
use common::E2eApp;
use serde_json::json;

fn rebuilt_shell() -> bool {
    std::env::var("PV_E2E_WINDOW_LABEL").as_deref() == Ok("library")
}

/// A choice made before a quit is still stored after `relaunch_keeping_user_data`.
#[tokio::test]
#[ignore = "needs the platevault-library e2e build and the rebuilt frontend"]
async fn library_relaunch_keeps_settings_store() -> Result<()> {
    if !rebuilt_shell() {
        return Ok(());
    }
    let app = E2eApp::launch().await?;
    ipc(
        &app,
        "library_change_preference",
        json!({ "change": { "field": "singleKeyShortcuts", "enabled": false } }),
    )
    .await?;
    app.graceful_shutdown().await?;
    let app = E2eApp::relaunch_keeping_user_data().await?;
    let view = ipc(&app, "library_preferences", json!({})).await?;
    assert_eq!(view["preferences"]["singleKeyShortcuts"], json!(false), "{view}");
    app.shutdown().await
}

/// Home, End and F10 reach the page with their real `key`.
#[tokio::test]
#[ignore = "needs the platevault-library e2e build and the rebuilt frontend"]
async fn library_press_delivers_home_end_and_f10() -> Result<()> {
    if !rebuilt_shell() {
        return Ok(());
    }
    let app = E2eApp::launch().await?;
    for key in ["Home", "End", "PageDown", "F10", "Shift+F10"] {
        press(&app, key).await?;
    }
    let log: Vec<String> = app.driver.execute("return window.__klog", vec![]).await?.convert()?;
    for want in ["Home", "End", "PageDown", "F10"] {
        assert!(log.iter().any(|k| k.trim_end_matches('*') == want), "{want} missing from {log:?}");
    }
    app.shutdown().await
}

/// The Project fixture: `NGC 7000 HOO` with its sessions, through real IPC.
/// The temp dir must be on a volume the container can identify (see README).
#[cfg(unix)]
#[tokio::test]
#[ignore = "needs the platevault-library e2e build and the rebuilt frontend"]
async fn library_seeds_ngc7000_project() -> Result<()> {
    if !rebuilt_shell() {
        return Ok(());
    }
    let app = E2eApp::launch().await?;
    // A tempdir on a container overlay cannot register (README, "Volume
    // identity"): PV_E2E_FIXTURE_DIR names a directory on a bind mount.
    let dir = match std::env::var("PV_E2E_FIXTURE_DIR") {
        Ok(base) => {
            std::fs::create_dir_all(&base)?;
            tempfile::tempdir_in(base)?
        }
        Err(_) => tempfile::tempdir()?,
    };
    let captures = dir.path().join("Astro-T7 captures");
    for (i, night) in ["2026-08-01", "2026-08-02", "2026-08-03"].iter().enumerate() {
        write_light(&captures, &format!("l{i}.fits"), Some("NGC 7000"), "Ha", night, 22)?;
    }
    common::library::register_and_scan(&app, &captures, "Astro-T7 captures").await?;
    let seeded = seed_ngc7000_project(&app, "NGC 7000 HOO").await?;
    assert_eq!(seeded.session_ids.len(), 3, "{seeded:?}");
    let projects = ipc(
        &app,
        "project_list",
        json!({ "targetId": null, "includeClosed": null, "offset": 0, "limit": 50 }),
    )
    .await?;
    assert!(projects.to_string().contains("NGC 7000 HOO"), "{projects}");
    tokio::time::sleep(Duration::from_millis(100)).await;
    app.shutdown().await
}

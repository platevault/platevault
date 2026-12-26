// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Harness checks for the rebuilt library shell (astro_plan-s9d3t): window
//! label, restart that keeps user data, keys, the J38/J42 Project fixture and
//! the volume table (Card-2, Cold-1, eject and mount: J38 S5, S7, S11). Run with `PV_E2E_APP_BIN=<target>/debug/platevault-library`,
//! `PV_E2E_WINDOW_LABEL=library` and the rebuilt frontend served on
//! `PV_DEV_URL`/`PV_LIBRARY_FRONTEND_URL`.

mod common;

#[cfg(unix)]
use std::time::Duration;

use anyhow::Result;
#[cfg(unix)]
use common::library::{
    drift_pixels, register_calibration, scan_and_wait, seed_failed_apply_and_master_offer,
    seed_ngc7000_project, write_flat, write_light,
};
#[cfg(unix)]
use common::library::{eventually, VolumeTable};
use common::library::{ipc, press};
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

/// Tab, Enter, Space and Escape reach the page as trusted events when an X
/// display and `xdotool` are there (the fleet-desktop-test image); without
/// them `press` reports `synthetic` and the test has nothing to prove.
#[tokio::test]
#[ignore = "needs the platevault-library e2e build and the rebuilt frontend"]
async fn library_press_sends_trusted_tab_enter_space_escape() -> Result<()> {
    if !rebuilt_shell() || std::env::var_os("DISPLAY").is_none() {
        return Ok(());
    }
    let app = E2eApp::launch().await?;
    let mut how = Vec::new();
    for key in ["Tab", "Enter", " ", "Escape"] {
        how.push((key, press(&app, key).await?));
    }
    let log: Vec<String> = app.driver.execute("return window.__klog", vec![]).await?.convert()?;
    eprintln!("press routes {how:?}; page log {log:?}");
    assert!(
        how.iter().all(|(_, route)| *route == "trusted"),
        "a key fell back to a script event: {how:?}, page log {log:?}"
    );
    assert!(log.iter().all(|k| !k.ends_with('*')), "an untrusted key reached the page: {log:?}");
    app.shutdown().await
}

/// J38/P1 on top of the Project: 10 flats awaiting Stack, and one reviewed
/// frame whose pixel bytes were replaced in place so it reads Changed content.
#[cfg(unix)]
#[tokio::test]
#[ignore = "needs the platevault-library e2e build and the rebuilt frontend"]
async fn library_seeds_flats_and_drifted_frame() -> Result<()> {
    if !rebuilt_shell() {
        return Ok(());
    }
    let app = E2eApp::launch().await?;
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
    let captures_id =
        common::library::register_and_scan(&app, &captures, "Astro-T7 captures").await?;
    seed_ngc7000_project(&app, "NGC 7000 HOO").await?;

    let calibration = dir.path().join("Calibration");
    for i in 0..10 {
        write_flat(&calibration, &format!("f{i:02}.fits"), "Ha", "2026-08-02", 18)?;
    }
    register_calibration(&app, &calibration, "Astro-T7/Calibration").await?;
    let inputs = ipc(
        &app,
        "calibration_list_inputs",
        json!({ "kind": "flat", "form": null, "locationId": null, "showHidden": null,
                "offset": 0, "limit": 50 }),
    )
    .await?;
    eprintln!("flat inputs: {inputs}");
    assert!(inputs.as_array().is_some_and(|a| !a.is_empty()), "no flat input: {inputs}");

    drift_pixels(&captures.join("l0.fits"))?;
    scan_and_wait(&app, &captures_id, true).await?;
    let mut changed = 0;
    for s in ipc(
        &app,
        "library_list_sessions",
        json!({ "locationId": null, "includeSuperseded": false, "filter": null,
                "offset": 0, "limit": 500 }),
    )
    .await?
    .as_array()
    .into_iter()
    .flatten()
    {
        let list = ipc(
            &app,
            "pix_session_review_list",
            json!({ "sessionId": s["session"]["id"], "filter": "changed_content",
                    "sort": null, "names": null }),
        )
        .await?;
        changed += list["frames"].as_array().map_or(0, Vec::len);
    }
    assert_eq!(changed, 1, "exactly the drifted frame reads Changed content");
    app.shutdown().await
}

/// J38/P1 on top of the Project: a failed Apply on its View step and one
/// pending master offer on its Output step, and nothing else wrong.
#[cfg(unix)]
#[tokio::test]
#[ignore = "needs the platevault-library e2e build and the rebuilt frontend"]
async fn library_seeds_failed_apply_and_master_offer() -> Result<()> {
    if !rebuilt_shell() {
        return Ok(());
    }
    let app = E2eApp::launch().await?;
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
    let captures_id =
        common::library::register_and_scan(&app, &captures, "Astro-T7 captures").await?;
    let project = seed_ngc7000_project(&app, "NGC 7000 HOO").await?;
    let root = dir.path().join("Processing root");
    std::fs::create_dir_all(&root)?;
    seed_failed_apply_and_master_offer(
        &app,
        &project,
        &captures_id,
        &captures.join("l0.fits"),
        &root,
    )
    .await?;

    let latest =
        ipc(&app, "project_apply_latest", json!({ "projectId": project.project_id })).await?;
    eprintln!("latest apply: {latest}");
    assert_eq!(latest["report"]["outcome"], json!("failed"), "{latest}");
    let offers =
        ipc(&app, "project_processing_masters_list", json!({ "projectId": project.project_id }))
            .await?;
    assert_eq!(offers.as_array().map(Vec::len), Some(1), "{offers}");
    assert_eq!(offers[0]["hidden"], json!(false), "{offers}");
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

/// J38 S5/S7/S11 on a host with one disk: `Cold-1` is a registered, ejectable
/// library volume and `Card-2` a removable import device. Ejecting `Cold-1`
/// takes its location Offline, mounting it brings it back, and `Card-2` is
/// listed while its folder is there.
#[cfg(unix)]
#[tokio::test]
#[ignore = "needs the platevault-library e2e build and the rebuilt frontend"]
async fn library_second_volume_ejects_and_mounts() -> Result<()> {
    if !rebuilt_shell() {
        return Ok(());
    }
    let app = E2eApp::launch().await?;
    let dir = match std::env::var("PV_E2E_FIXTURE_DIR") {
        Ok(base) => {
            std::fs::create_dir_all(&base)?;
            tempfile::tempdir_in(base)?
        }
        Err(_) => tempfile::tempdir()?,
    };
    let mut volumes = VolumeTable::of(&app);
    let cold = volumes.add(&dir.path().join("Cold-1"), "E2E-COLD-1", true, false)?;
    let card = volumes.add(&dir.path().join("Card-2"), "E2E-CARD-2", true, true)?;
    let captures = cold.join("captures");
    write_light(&captures, "l0.fits", Some("NGC 7000"), "Ha", "2026-08-01", 22)?;
    let location = common::library::register_and_scan(&app, &captures, "Cold-1 captures").await?;

    // Card-2 is a device while mounted; Cold-1 is a library volume, not one.
    let device_names = || async {
        let devices = ipc(&app, "import_devices_list", json!({})).await?;
        Ok::<_, anyhow::Error>(
            devices
                .as_array()
                .map(|all| {
                    all.iter().filter_map(|d| d["name"].as_str().map(str::to_owned)).collect()
                })
                .unwrap_or_else(Vec::<String>::new),
        )
    };
    eventually("Card-2 listed", 20, || async {
        Ok((device_names().await? == ["Card-2"]).then_some(()))
    })
    .await?;

    let state = || async {
        let states = ipc(&app, "library_list_locations", json!({})).await?;
        Ok::<_, anyhow::Error>(
            states
                .as_array()
                .and_then(|all| all.iter().find(|s| s["location"]["id"] == location.as_str()))
                .and_then(|s| s["location"]["availability"].as_str().map(str::to_owned)),
        )
    };
    assert_eq!(state().await?.as_deref(), Some("available"));

    // The availability check runs every 30 s.
    volumes.eject(&cold)?;
    eventually("Cold-1 captures offline", 75, || async {
        Ok((state().await?.as_deref() == Some("offline")).then_some(()))
    })
    .await?;
    volumes.mount(&cold)?;
    eventually("Cold-1 captures back", 75, || async {
        Ok((state().await?.as_deref() == Some("available")).then_some(()))
    })
    .await?;

    volumes.eject(&card)?;
    eventually("Card-2 gone", 20, || async { Ok(device_names().await?.is_empty().then_some(())) })
        .await?;
    app.shutdown().await
}

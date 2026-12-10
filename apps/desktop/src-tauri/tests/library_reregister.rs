// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! J28 S13 through the shell's IPC: a retired archive folder registers again
//! and its new sessions inherit nothing retired.
//!
//! One journey over a temporary library. Every step is a registered
//! library-shell command, called as the webview calls it:
//! 1. Register `Archive/NGC7000`, scan it, confirm the Target and the rig on
//!    the pointed session and mark its frames Usable.
//! 2. Retire the location, then try to reselect it.
//! 3. Register the same folder again and scan it.
//!
//! The new sessions hold only Unreviewed frames and no confirmed association,
//! and add nothing to captured or usable integration. Pointing-based
//! association is not walked: the fixture frames carry no footprint.

#[path = "../../../../crates/platevault-core/tests/support/scan.rs"]
mod scan_support;
mod support;

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use fits_fixtures::FitsFixture;
use platevault_core::library::Library;
use platevault_core::{NativePath, ScanState};
use scan_support::{ScanWatch, PATIENCE};
use serde_json::{json, Value};
use support::Ipc;
use tauri::test::{mock_builder, mock_context, noop_assets, MockRuntime};
use tauri::{Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

struct Shell {
    webview: WebviewWindow<MockRuntime>,
    _app: tauri::App<MockRuntime>,
}

impl Shell {
    fn open(data_dir: &Path) -> Self {
        std::fs::create_dir_all(data_dir).expect("data dir");
        let library = tauri::async_runtime::block_on(Library::open(
            &data_dir.join(desktop_shell::library_shell::CATALOG_FILE),
            None,
        ))
        .expect("open library");
        let app = mock_builder()
            .invoke_handler(tauri::generate_handler![
                desktop_shell::commands::library::library_register_location,
                desktop_shell::commands::library::library_list_locations,
                desktop_shell::commands::library::library_start_scan,
                desktop_shell::commands::library::library_scan_status,
                desktop_shell::commands::library::library_list_sessions,
                desktop_shell::commands::library::library_session,
                desktop_shell::commands::library::library_set_quality,
                desktop_shell::commands::library::library_save_target,
                desktop_shell::commands::library::library_associate_target,
                desktop_shell::commands::library::library_save_equipment,
                desktop_shell::commands::library::library_confirm_equipment,
                desktop_shell::commands::library::library_target_coverage,
                desktop_shell::commands::library::library_reselect_location,
                desktop_shell::commands::library::library_review_retire_location,
                desktop_shell::commands::library::library_retire_location,
            ])
            .build(mock_context(noop_assets()))
            .expect("build mock app");
        app.manage(library);
        let webview = WebviewWindowBuilder::new(&app, "library", WebviewUrl::default())
            .build()
            .expect("library window");
        Self { webview, _app: app }
    }

    fn scan(&self, location: &Value) {
        let watch = ScanWatch::new(&self.webview.state::<Arc<Library>>());
        let started = self.call("library_start_scan", &json!({ "locationId": location }));
        let id = serde_json::from_value(started["id"].clone()).expect("scan id");
        let finished = tauri::async_runtime::block_on(watch.terminal(id, PATIENCE));
        assert_eq!(finished.state, ScanState::Completed, "{finished:?}");
    }

    fn sessions(&self, location: &Value) -> Vec<Value> {
        let listed = self.call(
            "library_list_sessions",
            &json!({
                "locationId": location,
                "includeSuperseded": null,
                "filter": null,
                "offset": 0,
                "limit": 50,
            }),
        );
        listed.as_array().expect("session list").clone()
    }

    fn detail(&self, session: &Value) -> Value {
        self.call("library_session", &json!({ "sessionId": session }))["detail"].clone()
    }
}

impl Ipc for Shell {
    fn webview(&self) -> &WebviewWindow<MockRuntime> {
        &self.webview
    }
}

fn expected(summary: &Value) -> Value {
    json!({
        "sessionId": summary["session"]["id"],
        "groupingRevision": summary["session"]["groupingRevision"],
        "decisionRevision": summary["session"]["decisionRevision"],
    })
}

fn native(path: &Path) -> Value {
    serde_json::to_value(NativePath::from_path(path)).expect("path JSON")
}

/// One Ha light from the rig, with pointing when `pointed`.
fn light(path: &Path, start: &str, pointed: bool) {
    std::fs::create_dir_all(path.parent().expect("folder")).expect("create folder");
    let fixture = FitsFixture::new()
        .card("SIMPLE  =                    T")
        .card("BITPIX  =                   16")
        .card("NAXIS   =                    0")
        .imagetyp("LIGHT")
        .filter("Ha")
        .exptime(300.0)
        .gain(100.0)
        .instrume("ASI2600MM")
        .telescop("RedCat 51")
        .date_obs(start);
    if pointed { fixture.ra(314.75).dec(44.33) } else { fixture }.write(path);
}

fn tree(root: &Path) -> BTreeSet<(String, u64)> {
    let mut found = BTreeSet::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(dir).expect("read dir").flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                let size = std::fs::metadata(&path).expect("metadata").len();
                found.insert((path.strip_prefix(root).unwrap().display().to_string(), size));
            }
        }
    }
    found
}

fn seconds(coverage: &Value, field: &str) -> f64 {
    coverage["contributions"]
        .as_array()
        .expect("contributions")
        .iter()
        .fold(0.0, |sum, c| sum + c[field].as_f64().expect(field))
}

// One journey, kept in one piece.
#[allow(clippy::too_many_lines)]
#[test]
fn a_re_registered_archive_folder_inherits_nothing_retired() {
    let root = tempfile::tempdir().unwrap();
    let archive = root.path().join("Archive/NGC7000");
    for (day, pointed, start) in
        [("2026-09-18", true, "22:00:00"), ("2026-09-24", false, "22:00:00")]
    {
        for n in 0..2 {
            let at = format!("{day}T{start}").replace("00:00", &format!("0{n}:00"));
            light(&archive.join(day).join(format!("Light_00{n}.fits")), &at, pointed);
        }
    }
    let before = tree(&archive);
    let shell = Shell::open(&root.path().join("library"));

    // Before: one registered folder, one Target, one confirmed rig, usable frames.
    let first = shell.call(
        "library_register_location",
        &json!({ "path": native(&archive), "displayName": "Archive", "role": "captures" }),
    )["id"]
        .clone();
    shell.scan(&first);
    let old = shell.sessions(&first);
    assert_eq!(old.len(), 2, "{old:#?}");
    let target = shell.call(
        "library_save_target",
        &json!({
            "target": {
                "source": "user",
                "designation": "NGC 7000",
                "objectType": "emission_nebula",
                "coordinates": { "raDeg": 314.75, "decDeg": 44.33, "frame": "icrs" },
            },
            "expectedRevision": null,
        }),
    )["candidate"]["id"]
        .clone();
    let rig = shell.call(
        "library_save_equipment",
        &json!({
            "equipment": {
                "id": null,
                "name": "RedCat 51",
                "camera": "ASI2600MM",
                "telescope": "RedCat 51",
                "focalLengthMm": 250.0,
                "pixelSizeUm": 3.76,
                "sensorWidthPx": 6248,
                "sensorHeightPx": 4176,
                "colorKind": "mono",
            },
            "expectedRevision": null,
        }),
    )["id"]
        .clone();
    for summary in &old {
        let pending = json!([expected(summary)]);
        shell.call("library_associate_target", &json!({ "expected": pending, "targetId": target }));
        let fresh = shell.sessions(&first);
        let current =
            fresh.iter().find(|s| s["session"]["id"] == summary["session"]["id"]).unwrap();
        shell.call(
            "library_confirm_equipment",
            &json!({ "expected": [expected(current)], "equipmentId": rig }),
        );
        let assets: Vec<Value> = shell.detail(&summary["session"]["id"])["assets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| {
                json!({
                    "assetId": a["id"],
                    "decisionRevision": a["decisionRevision"],
                    "fingerprint": a["fingerprint"],
                })
            })
            .collect();
        shell.call("library_set_quality", &json!({ "expected": assets, "state": "usable" }));
    }
    let coverage = shell.call("library_target_coverage", &json!({ "targetId": target }));
    assert_eq!(seconds(&coverage, "capturedSeconds"), 1200.0, "{coverage:#}");
    assert_eq!(seconds(&coverage, "usableSeconds"), 1200.0, "{coverage:#}");
    let old_ids: BTreeSet<String> =
        old.iter().map(|s| s["session"]["id"].as_str().unwrap().to_string()).collect();

    // Retire it: reselect is refused afterwards.
    let review = shell.call("library_review_retire_location", &json!({ "locationId": first }));
    let retired = shell.call(
        "library_retire_location",
        &json!({
            "reviewId": review["id"],
            "locationId": first,
            "expectedRevision": review["expectedRevision"],
        }),
    );
    assert_eq!(retired["lifecycle"], "retired", "{retired:#}");
    let reselect = shell.invoke(
        "library_reselect_location",
        &json!({
            "locationId": first,
            "path": native(&archive),
            "expectedDecisionRevision": retired["decisionRevision"],
        }),
    );
    assert!(reselect.is_err(), "a retired location is not reselected: {reselect:?}");

    // Register the same folder again, as a new location.
    let second = shell.call(
        "library_register_location",
        &json!({ "path": native(&archive), "displayName": "Archive", "role": "captures" }),
    )["id"]
        .clone();
    assert_ne!(second, first);
    shell.scan(&second);
    let renewed = shell.sessions(&second);
    assert_eq!(renewed.len(), 2, "{renewed:#?}");
    for summary in &renewed {
        let id = summary["session"]["id"].as_str().unwrap();
        assert!(!old_ids.contains(id), "a retired session absorbs nothing: {summary:#}");
        let detail = shell.detail(&summary["session"]["id"]);
        let assets = detail["assets"].as_array().unwrap();
        assert_eq!(assets.len(), 2, "{detail:#}");
        assert!(
            assets.iter().all(|a| a["quality"] == "unreviewed"),
            "no retired quality decision transfers: {detail:#}"
        );
        let associations = detail["associations"].as_array().unwrap();
        assert!(
            associations.iter().all(|a| a["state"] != "confirmed"),
            "no retired confirmation transfers: {detail:#}"
        );
    }

    // The new sessions add nothing to usable integration, and the unpointed one
    // counts toward no Target total.
    let coverage = shell.call("library_target_coverage", &json!({ "targetId": target }));
    assert_eq!(seconds(&coverage, "usableSeconds"), 0.0, "{coverage:#}");
    assert!(
        coverage["contributions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| !old_ids.contains(c["sessionId"].as_str().unwrap())),
        "retired sessions count toward nothing: {coverage:#}"
    );
    // Neither new session carries a confirmed Target, so nothing is counted twice.
    assert_eq!(seconds(&coverage, "capturedSeconds"), 0.0, "{coverage:#}");
    assert_eq!(tree(&archive), before, "originals unchanged");
}

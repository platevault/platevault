// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! J28 S13 through the shell's IPC: a retired archive folder registers again
//! and its new sessions inherit nothing retired.
//!
//! One journey over a temporary library. Every step is a registered
//! library-shell command, called as the webview calls it:
//! 1. Register `Archive/NGC7000`, scan it, correct one pointed session's
//!    OBJECT, confirm the Target and the rig on every session and mark its
//!    frames Usable. A Project holds one session.
//! 2. Retire the location, then try to reselect it. The held frames read
//!    Retired.
//! 3. Register the same folder again and scan it. No correction transfers,
//!    and the Project neither suggests nor counts a new session until its
//!    Target and rig are confirmed again.
//!
//! The archive holds S13's 158 lights: 46 on each of 18, 26 and 30 Sep, pointed
//! inside NGC 7000's footprint, and 20 on 24 Sep with no pointing. The new
//! sessions hold only Unreviewed frames and no confirmed association. The
//! three pointed ones read NGC 7000 from their pointing and add exactly
//! 11h 30m captured and no usable time; 24 Sep reads no Target. The retired
//! sessions stay out, a Project keeps holding what it held, and the archived
//! files keep their SHA-256 digests.

#[path = "../../../../crates/platevault-core/tests/support/membership.rs"]
mod membership_support;
#[path = "../../../../crates/platevault-core/tests/support/scan.rs"]
mod scan_support;
mod support;

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use fits_fixtures::FitsFixture;
use platevault_core::library::Library;
use platevault_core::{LibraryErrorCode, NativePath, ProjectInput, ScanState, SubjectInput};
use scan_support::{ScanWatch, PATIENCE};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use support::Ipc;
use tauri::test::{mock_builder, mock_context, noop_assets, MockRuntime};
use tauri::{Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use uuid::Uuid;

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
                desktop_shell::commands::library::library_preview_metadata,
                desktop_shell::commands::library::library_confirm_metadata,
                desktop_shell::commands::project_inputs::project_inputs,
                desktop_shell::commands::project_goals::project_candidates,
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

    /// The session ids Project `project` suggests, from its Sessions step.
    fn suggested(&self, project: Uuid) -> BTreeSet<String> {
        let inputs = self.call("project_inputs", &json!({ "projectId": project }));
        ids(&inputs["suggestions"])
    }

    /// The session ids Project `project` counts as candidates.
    fn candidates(&self, project: Uuid) -> BTreeSet<String> {
        ids(&self.call("project_candidates", &json!({ "projectId": project })))
    }
}

fn ids(rows: &Value) -> BTreeSet<String> {
    rows.as_array()
        .expect("rows")
        .iter()
        .map(|row| row["sessionId"].as_str().expect("session id").to_string())
        .collect()
}

fn expected_assets(detail: &Value) -> Vec<Value> {
    detail["assets"]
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
        .collect()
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

/// One 300 s Ha light from the rig. A pointed one carries the pointing and
/// the optics that give it a footprint; `object` is the label some carry.
fn light(path: &Path, start: &str, pointed: bool, object: Option<&str>) {
    std::fs::create_dir_all(path.parent().expect("folder")).expect("create folder");
    let mut fixture = FitsFixture::new()
        .card("SIMPLE  =                    T")
        .card("BITPIX  =                   16")
        .card("NAXIS   =                    2")
        .card("NAXIS1  =                 6248")
        .card("NAXIS2  =                 4176")
        .card("FOCALLEN=                  250")
        .card("XPIXSZ  =                 3.76")
        .imagetyp("LIGHT")
        .filter("Ha")
        .exptime(300.0)
        .gain(100.0)
        .instrume("ASI2600MM")
        .telescop("RedCat 51")
        .date_obs(start);
    if let Some(label) = object {
        fixture = fixture.object(label);
    }
    if pointed { fixture.ra(314.75).dec(44.33) } else { fixture }.write(path);
}

/// Every file under `root` with its SHA-256, the manifest the archive must keep.
fn tree(root: &Path) -> BTreeSet<(String, String)> {
    let mut found = BTreeSet::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(dir).expect("read dir").flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                let digest = hex::encode(Sha256::digest(std::fs::read(&path).expect("read file")));
                found.insert((path.strip_prefix(root).unwrap().display().to_string(), digest));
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
    // 46 + 46 + 46 pointed lights (11h 30m) and 20 without pointing: 158.
    for (day, count, pointed, object) in [
        ("2026-09-18", 46, true, None),
        ("2026-09-24", 20, false, None),
        ("2026-09-26", 46, true, Some("Cygnus field")),
        ("2026-09-30", 46, true, None),
    ] {
        for n in 0..count {
            let at = format!("{day}T{:02}:{:02}:00", 18 + n * 5 / 60, n * 5 % 60);
            light(&archive.join(day).join(format!("Light_{n:03}.fits")), &at, pointed, object);
        }
    }
    let before = tree(&archive);
    assert_eq!(before.len(), 158);
    let shell = Shell::open(&root.path().join("library"));

    // Before: one registered folder, one Target, one confirmed rig, usable frames.
    let first = shell.call(
        "library_register_location",
        &json!({ "path": native(&archive), "displayName": "Archive", "role": "captures" }),
    )["id"]
        .clone();
    shell.scan(&first);
    let old = shell.sessions(&first);
    assert_eq!(old.len(), 4, "{old:#?}");
    // A catalog correction on one pointed session's frames, before retirement.
    let corrected = old
        .iter()
        .map(|s| shell.detail(&s["session"]["id"]))
        .find(|d| {
            let assets = d["assets"].as_array().unwrap();
            assets.len() == 46 && assets.iter().all(|a| a["effective"]["object"].is_null())
        })
        .expect("a pointed session with no OBJECT");
    let preview = shell.call(
        "library_preview_metadata",
        &json!({
            "expected": expected_assets(&corrected),
            "field": "object",
            "value": "Corrected label",
        }),
    );
    shell.call(
        "library_confirm_metadata",
        &json!({ "previewId": preview["id"], "expected": expected_assets(&corrected) }),
    );
    let corrected_paths: BTreeSet<String> = corrected["assets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["relativePath"].to_string())
        .collect();
    assert_eq!(corrected_paths.len(), 46);
    let old = shell.sessions(&first);
    assert_eq!(old.len(), 4, "the correction regroups nothing: {old:#?}");
    let after: Vec<Value> = old
        .iter()
        .flat_map(|s| shell.detail(&s["session"]["id"])["assets"].as_array().unwrap().clone())
        .filter(|a| corrected_paths.contains(&a["relativePath"].to_string()))
        .collect();
    assert_eq!(after.len(), 46);
    assert!(
        after
            .iter()
            .all(|a| a["effective"]["object"] == "Corrected label"
                && a["observed"]["object"].is_null()),
        "the correction holds on the old copies: {after:#?}"
    );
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
        shell.call(
            "library_set_quality",
            &json!({
                "expected": expected_assets(&shell.detail(&summary["session"]["id"])),
                "state": "usable",
            }),
        );
    }
    let coverage = shell.call("library_target_coverage", &json!({ "targetId": target }));
    assert_eq!(seconds(&coverage, "capturedSeconds"), 47_400.0, "{coverage:#}");
    assert_eq!(seconds(&coverage, "usableSeconds"), 47_400.0, "{coverage:#}");
    // A Project holds the first session, with its rig confirmed.
    let held_session: Uuid =
        serde_json::from_value(old[0]["session"]["id"].clone()).expect("session id");
    let library = shell.webview.state::<Arc<Library>>();
    let project = tauri::async_runtime::block_on(async {
        let input = ProjectInput {
            name: "NGC 7000".into(),
            notes: None,
            subjects: vec![SubjectInput {
                target_id: serde_json::from_value(target.clone()).expect("target id"),
                name: None,
            }],
            rig_ids: vec![serde_json::from_value(rig.clone()).expect("rig id")],
            goals: Vec::new(),
        };
        let project = library.catalog().create_project(&input).await.expect("project");
        membership_support::hold(&library, project.id, held_session).await;
        project.id
    });
    let held = tauri::async_runtime::block_on(library.catalog().project_desired(project))
        .expect("project holds sessions")
        .sessions;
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
    let refused = reselect.expect_err("a retired location is not reselected");
    assert_eq!(refused["code"], json!(LibraryErrorCode::InvalidInput), "{refused}");
    // Retiring dropped every old copy from the totals; the Project still holds its session.
    let coverage = shell.call("library_target_coverage", &json!({ "targetId": target }));
    assert_eq!(seconds(&coverage, "capturedSeconds"), 0.0, "{coverage:#}");
    assert_eq!(
        tauri::async_runtime::block_on(library.catalog().project_desired(project))
            .expect("project")
            .sessions,
        held
    );
    // Every frame the Project holds is a copy that now reads Retired.
    // shortcut: no typed read names a Project frame unresolved yet (astro_plan-d3t9w).
    let held_assets: BTreeSet<String> = shell.detail(&json!(held_session))["assets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| {
            assert_eq!(a["availability"], "retired", "{a:#}");
            a["id"].as_str().unwrap().to_string()
        })
        .collect();
    let inputs = shell.call("project_inputs", &json!({ "projectId": project }));
    let held_copies: BTreeSet<String> = inputs["desired"]["captures"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|c| c["copies"].as_array().unwrap().clone())
        .map(|copy| copy["assetId"].as_str().unwrap().to_string())
        .collect();
    assert!(!held_copies.is_empty(), "{inputs:#}");
    assert!(held_copies.is_subset(&held_assets), "{inputs:#}");

    // Register the same folder again, as a new location.
    let second = shell.call(
        "library_register_location",
        &json!({ "path": native(&archive), "displayName": "Archive", "role": "captures" }),
    )["id"]
        .clone();
    assert_ne!(second, first);
    shell.scan(&second);
    let renewed = shell.sessions(&second);
    assert_eq!(renewed.len(), 4, "{renewed:#?}");
    let target_id: Uuid = serde_json::from_value(target.clone()).expect("target id");
    let mut needing_target = Vec::new();
    for summary in &renewed {
        let id = summary["session"]["id"].as_str().unwrap();
        assert!(!old_ids.contains(id), "a retired session absorbs nothing: {summary:#}");
        let detail = shell.detail(&summary["session"]["id"]);
        let assets = detail["assets"].as_array().unwrap();
        assert!(assets.len() == 46 || assets.len() == 20, "{detail:#}");
        assert!(
            assets.iter().all(|a| a["quality"] == "unreviewed"),
            "no retired quality decision transfers: {detail:#}"
        );
        let associations = detail["associations"].as_array().unwrap();
        assert!(
            associations.iter().all(|a| a["state"] != "confirmed"),
            "no retired confirmation transfers: {detail:#}"
        );
        let target_association =
            associations.iter().find(|a| a["kind"] == "target").expect("a Target association");
        if assets.len() == 46 {
            assert_eq!(target_association["state"], "suggested", "{detail:#}");
            assert_eq!(target_association["subjectId"], json!(target_id), "{detail:#}");
        } else {
            assert_eq!(target_association["state"], "unresolved", "{detail:#}");
            assert!(target_association["subjectId"].is_null(), "{detail:#}");
            needing_target.push(id.to_string());
        }
        // No catalog correction of a retired copy transfers to its new copy.
        for asset in assets {
            if corrected_paths.contains(&asset["relativePath"].to_string()) {
                assert!(asset["effective"]["object"].is_null(), "{asset:#}");
                assert!(asset["observed"]["object"].is_null(), "{asset:#}");
            }
        }
        // OBJECT is a label, never Target evidence.
        assert!(
            !target_association["evidence"].to_string().contains("Cygnus"),
            "OBJECT is no Target evidence: {detail:#}"
        );
        // No equipment confirmation transfers either.
        assert!(
            associations
                .iter()
                .filter(|a| a["kind"] == "equipment")
                .all(|a| a["state"] != "confirmed"),
            "{detail:#}"
        );
    }
    assert_eq!(needing_target.len(), 1, "only 24 Sep needs a Target: {renewed:#?}");

    // The three pointed sessions add exactly 11h 30m captured, no usable time,
    // and nothing from the retired copies.
    let coverage = shell.call("library_target_coverage", &json!({ "targetId": target }));
    assert_eq!(seconds(&coverage, "capturedSeconds"), 41_400.0, "{coverage:#}");
    assert_eq!(seconds(&coverage, "usableSeconds"), 0.0, "{coverage:#}");
    assert!(
        coverage["contributions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| !old_ids.contains(c["sessionId"].as_str().unwrap())
                && !needing_target.contains(&c["sessionId"].as_str().unwrap().to_string())),
        "retired and unpointed sessions count toward nothing: {coverage:#}"
    );
    // The Project keeps holding what it held, and none of the new sessions.
    assert_eq!(
        tauri::async_runtime::block_on(library.catalog().project_desired(project))
            .expect("project")
            .sessions,
        held
    );
    assert_eq!(tree(&archive), before, "archived files keep their SHA-256 digests");

    // The new copies of the corrected frames were each checked above.
    let renewed_paths: usize = renewed
        .iter()
        .flat_map(|s| shell.detail(&s["session"]["id"])["assets"].as_array().unwrap().clone())
        .filter(|a| corrected_paths.contains(&a["relativePath"].to_string()))
        .count();
    assert_eq!(renewed_paths, 46);

    // No Project suggests a new session while its rig is unconfirmed.
    let renewed_ids: BTreeSet<String> =
        renewed.iter().map(|s| s["session"]["id"].as_str().unwrap().to_string()).collect();
    let suggested = shell.suggested(project);
    assert!(suggested.is_disjoint(&renewed_ids), "{suggested:?}");
    let candidates = shell.candidates(project);
    assert!(candidates.is_disjoint(&renewed_ids), "{candidates:?}");
    // Control: once one pointed session's Target and rig are confirmed again,
    // the same read counts it.
    let pointed = renewed
        .iter()
        .find(|s| !needing_target.contains(&s["session"]["id"].as_str().unwrap().to_string()))
        .unwrap();
    shell.call(
        "library_associate_target",
        &json!({ "expected": [expected(pointed)], "targetId": target }),
    );
    let fresh = shell.sessions(&second);
    let current = fresh.iter().find(|s| s["session"]["id"] == pointed["session"]["id"]).unwrap();
    shell.call(
        "library_confirm_equipment",
        &json!({ "expected": [expected(current)], "equipmentId": rig }),
    );
    let pointed_id = pointed["session"]["id"].as_str().unwrap().to_string();
    let candidates = shell.candidates(project);
    assert!(candidates.contains(&pointed_id), "{candidates:?}");
    assert_eq!(
        candidates.intersection(&renewed_ids).count(),
        1,
        "only the reconfirmed session: {candidates:?}"
    );
}

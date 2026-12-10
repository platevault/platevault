// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! IPC tests for the plan criteria commands (D-W175, contract
//! `plan-criteria-ipc.md` v2): the library default and a Project's override,
//! run through Tauri's mock runtime with the JSON the webview sends.

mod support;

use platevault_core::library::Library;
use platevault_core::targets::TargetQuery;
use platevault_core::{
    AssociationState, ColorKind, Equipment, LibraryErrorCode, ProjectInput, Provenance,
    SubjectInput,
};
use serde_json::{json, Value};
use support::{Ipc, NOT_FOUND};
use tauri::test::{mock_builder, mock_context, noop_assets, MockRuntime};
use tauri::{Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use uuid::Uuid;

struct Shell {
    webview: WebviewWindow<MockRuntime>,
    _app: tauri::App<MockRuntime>,
    _dir: tempfile::TempDir,
}

impl Shell {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let library =
            tauri::async_runtime::block_on(Library::open(&dir.path().join("catalog.sqlite"), None))
                .expect("open library");
        let app = mock_builder()
            .invoke_handler(tauri::generate_handler![
                desktop_shell::commands::plan_criteria::planning_library_criteria,
                desktop_shell::commands::plan_criteria::planning_save_library_criteria,
                desktop_shell::commands::plan_criteria::planning_reset_library_criteria,
                desktop_shell::commands::plan_criteria::project_plan_criteria,
                desktop_shell::commands::plan_criteria::project_save_plan_criteria,
            ])
            .build(mock_context(noop_assets()))
            .expect("build mock app");
        app.manage(library);
        let webview = WebviewWindowBuilder::new(&app, "library", WebviewUrl::default())
            .build()
            .expect("library window");
        Self { webview, _app: app, _dir: dir }
    }

    /// An open Project on a saved seed Target and rig, with no goal.
    fn open_project(&self) -> Uuid {
        let library =
            std::sync::Arc::clone(self.webview.state::<std::sync::Arc<Library>>().inner());
        tauri::async_runtime::block_on(async move {
            let rig = Equipment {
                id: Uuid::new_v4(),
                name: "RedCat 51 + ASI2600MM".into(),
                camera: Some("ASI2600MM".into()),
                telescope: Some("RedCat 51".into()),
                focal_length_mm: Some(250.0),
                pixel_size_um: Some(3.76),
                sensor_width_px: Some(6248),
                sensor_height_px: Some(4176),
                color_kind: Some(ColorKind::Mono),
                decision_revision: 0,
                state: AssociationState::Confirmed,
                provenance: Provenance::User,
            };
            let rig_id = library.catalog().save_equipment(&rig, None).await.expect("rig").id;
            let query = TargetQuery { text: Some("NGC 7000".into()), cone: None, limit: 1 };
            let target =
                library.search_targets(&query).await.expect("seed search").remove(0).candidate;
            library.catalog().record_seed_target(&target).await.expect("save the Target");
            let input = ProjectInput {
                name: "NGC 7000".into(),
                notes: None,
                subjects: vec![SubjectInput { target_id: target.id, name: None }],
                rig_ids: vec![rig_id],
                goals: Vec::new(),
            };
            library.catalog().create_project(&input).await.expect("create the Project").id
        })
    }
}

impl Ipc for Shell {
    fn webview(&self) -> &WebviewWindow<MockRuntime> {
        &self.webview
    }
}

fn library_id() -> Uuid {
    persistence_library::LIBRARY_CRITERIA_ID
}

#[test]
fn the_library_criteria_read_save_and_reset_with_revisions() {
    let shell = Shell::new();
    let read = shell.call("planning_library_criteria", &json!({}));
    assert_eq!(read["revision"], json!(1), "{read}");
    assert_eq!(read["criteria"]["minAltitudeDeg"], json!(30.0));
    assert_eq!(read["criteria"]["darkness"], json!("astronomical"));
    assert_eq!(read["criteria"]["minDurationMinutes"], json!(60));
    assert_eq!(read["criteria"]["moon"]["OIII"]["distanceDeg"], json!(110.0));

    let mut changed = read["criteria"].clone();
    changed["minAltitudeDeg"] = json!(40.0);
    changed["moon"]["Ha"] = json!({ "distanceDeg": 45.0, "widthDays": 5.0 });
    let saved = shell.call(
        "planning_save_library_criteria",
        &json!({ "criteria": changed, "expectedRevision": 1 }),
    );
    assert_eq!(saved, json!({ "criteria": changed, "revision": 2 }));
    assert_eq!(shell.call("planning_library_criteria", &json!({})), saved);

    shell.refuses(
        "planning_save_library_criteria",
        &json!({ "criteria": changed, "expectedRevision": 1 }),
        LibraryErrorCode::Conflict,
        library_id(),
    );
    let mut invalid = changed.clone();
    invalid["moon"]["SII"] = json!({ "distanceDeg": 60.0, "widthDays": 0.0 });
    let refused = shell.refusal(
        "planning_save_library_criteria",
        &json!({ "criteria": invalid, "expectedRevision": 2 }),
        LibraryErrorCode::InvalidInput,
        library_id(),
    );
    assert_eq!(refused["field"], json!("moon.SII.widthDays"), "{refused}");
    assert_eq!(shell.call("planning_library_criteria", &json!({})), saved, "nothing stored");

    shell.refuses(
        "planning_reset_library_criteria",
        &json!({ "expectedRevision": 1 }),
        LibraryErrorCode::Conflict,
        library_id(),
    );
    let reset = shell.call("planning_reset_library_criteria", &json!({ "expectedRevision": 2 }));
    assert_eq!(reset["revision"], json!(3));
    assert_eq!(reset["criteria"], read["criteria"], "the seed again");
}

#[test]
fn a_project_override_reads_saves_and_carries_per_field_sources() {
    let shell = Shell::new();
    let unknown = Uuid::new_v4();
    shell.refuses("project_plan_criteria", &json!({ "projectId": unknown }), NOT_FOUND, unknown);
    let misnamed = shell.invoke("project_plan_criteria", &json!({ "id": unknown })).expect_err("x");
    assert!(misnamed.is_string(), "Tauri refuses the arguments itself: {misnamed}");

    let project = shell.open_project();
    let none = shell.call("project_plan_criteria", &json!({ "projectId": project }));
    assert_eq!(none["revision"], json!(0), "{none}");
    assert_eq!(none["override"]["minAltitudeDeg"], Value::Null);
    assert_eq!(none["override"]["moon"], json!({}));
    assert_eq!(none["effective"]["sources"]["minAltitudeDeg"], json!("library"));
    assert_eq!(none["effective"]["projectId"], json!(project));

    let set = json!({
        "minAltitudeDeg": 45.0,
        "darkness": null,
        "moon": { "OIII": { "distanceDeg": 120.0, "widthDays": 10.0 } },
        "minDurationMinutes": null,
    });
    let saved = shell.call(
        "project_save_plan_criteria",
        &json!({ "projectId": project, "override": set, "expectedRevision": 0 }),
    );
    assert_eq!(saved["revision"], json!(1), "{saved}");
    assert_eq!(saved["override"], set);
    let effective = &saved["effective"];
    assert_eq!(effective["values"]["minAltitudeDeg"], json!(45.0));
    assert_eq!(effective["values"]["darkness"], json!("astronomical"));
    assert_eq!(effective["sources"]["minAltitudeDeg"], json!("project"));
    assert_eq!(effective["sources"]["darkness"], json!("library"));
    assert_eq!(effective["sources"]["moon"]["OIII"], json!("project"));
    assert_eq!(effective["sources"]["moon"]["Ha"], json!("library"));
    assert_eq!(shell.call("project_plan_criteria", &json!({ "projectId": project })), saved);

    shell.refuses(
        "project_save_plan_criteria",
        &json!({ "projectId": project, "override": set, "expectedRevision": 0 }),
        LibraryErrorCode::Conflict,
        project,
    );
    let mut invalid = set.clone();
    invalid["moon"]["Ha"] = json!({ "distanceDeg": 60.0, "widthDays": 40.0 });
    let refused = shell.refusal(
        "project_save_plan_criteria",
        &json!({ "projectId": project, "override": invalid, "expectedRevision": 1 }),
        LibraryErrorCode::InvalidInput,
        project,
    );
    assert_eq!(refused["field"], json!("moon.Ha.widthDays"), "{refused}");
    shell.refuses(
        "project_save_plan_criteria",
        &json!({ "projectId": unknown, "override": set, "expectedRevision": 0 }),
        NOT_FOUND,
        unknown,
    );

    let cleared = json!({
        "minAltitudeDeg": null, "darkness": null, "moon": {}, "minDurationMinutes": null,
    });
    let back = shell.call(
        "project_save_plan_criteria",
        &json!({ "projectId": project, "override": cleared, "expectedRevision": 1 }),
    );
    assert_eq!(back["revision"], json!(2), "a clearing save keeps its row");
    assert_eq!(back["effective"]["sources"]["minAltitudeDeg"], json!("library"));
}

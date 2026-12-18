// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! IPC tests for the plan criteria commands (D-W175, contract
//! `plan-criteria-ipc.md` v4.1): the library default and a Project's override,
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
                desktop_shell::commands::project_goals::project_get,
                desktop_shell::commands::targets_list::planning_target_rows,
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

    let stale = shell.refusal(
        "planning_save_library_criteria",
        &json!({ "criteria": changed, "expectedRevision": 1 }),
        LibraryErrorCode::Conflict,
        library_id(),
    );
    assert_eq!(stale["currentRevision"], json!(2), "{stale}");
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

/// Contract v4.1, Override save: the save is a full replace, and a scalar left
/// out inherits exactly as one sent `null` does.
#[test]
fn an_omitted_scalar_inherits_exactly_like_null() {
    let shell = Shell::new();
    let project = shell.open_project();
    let full = json!({
        "minAltitudeDeg": 45.0, "darkness": "nautical", "moon": {}, "minDurationMinutes": 90,
    });
    let mut revision = 0;
    let mut save = |sent: &Value| {
        let reply = shell.call(
            "project_save_plan_criteria",
            &json!({ "projectId": project, "override": sent, "expectedRevision": revision }),
        );
        revision += 1;
        assert_eq!(reply["revision"], json!(revision), "{sent}: {reply}");
        reply
    };
    for key in ["minAltitudeDeg", "darkness", "minDurationMinutes"] {
        save(&full);
        let mut omitted = full.clone();
        omitted.as_object_mut().expect("an object").remove(key);
        let by_omission = save(&omitted);
        save(&full);
        let mut nulled = full.clone();
        nulled[key] = Value::Null;
        let by_null = save(&nulled);

        assert_eq!(by_omission["override"][key], Value::Null, "{key}: {by_omission}");
        assert_eq!(by_omission["effective"]["sources"][key], json!("library"), "{key}");
        assert_eq!(by_omission["override"], by_null["override"], "{key}");
        assert_eq!(by_omission["effective"]["values"], by_null["effective"]["values"], "{key}");
        assert_eq!(by_omission["effective"]["sources"], by_null["effective"]["sources"], "{key}");
        for other in
            ["minAltitudeDeg", "darkness", "minDurationMinutes"].into_iter().filter(|o| *o != key)
        {
            assert_eq!(by_omission["override"][other], full[other], "{key} left {other}");
        }
    }
}

/// Tauri decodes a typed argument before the handler runs, so a minute count
/// `u32` cannot hold would fail there without a field. The saves decode it
/// themselves: `InvalidInput` naming `minDurationMinutes`, nothing stored.
#[test]
fn negative_or_fractional_minutes_are_refused_by_field_through_both_saves() {
    let shell = Shell::new();
    let before = shell.call("planning_library_criteria", &json!({}));
    let project = shell.open_project();
    let set = json!({
        "minAltitudeDeg": null, "darkness": null, "moon": {}, "minDurationMinutes": 90,
    });
    let stored = shell.call(
        "project_save_plan_criteria",
        &json!({ "projectId": project, "override": set, "expectedRevision": 0 }),
    );
    for minutes in [json!(-1), json!(1.5)] {
        let mut criteria = before["criteria"].clone();
        criteria["minDurationMinutes"] = minutes.clone();
        let refused = shell.refusal(
            "planning_save_library_criteria",
            &json!({ "criteria": criteria, "expectedRevision": 1 }),
            LibraryErrorCode::InvalidInput,
            library_id(),
        );
        assert_eq!(refused["field"], json!("minDurationMinutes"), "{minutes}: {refused}");
        assert_eq!(shell.call("planning_library_criteria", &json!({})), before, "{minutes}");

        let mut fractional = set.clone();
        fractional["minDurationMinutes"] = minutes.clone();
        let refused = shell.refusal(
            "project_save_plan_criteria",
            &json!({ "projectId": project, "override": fractional, "expectedRevision": 1 }),
            LibraryErrorCode::InvalidInput,
            project,
        );
        assert_eq!(refused["field"], json!("minDurationMinutes"), "{minutes}: {refused}");
        let read = shell.call("project_plan_criteria", &json!({ "projectId": project }));
        assert_eq!(read, stored, "{minutes}: value and revision unchanged");
        assert_eq!(read["override"]["minDurationMinutes"], json!(90));
        assert_eq!(read["revision"], json!(1));
    }
}

/// A save replaces the whole override, so a band or field the decoder does
/// not know must be refused before the replacement: dropping it would clear
/// the stored curve under a new revision.
#[test]
fn an_unknown_band_or_field_leaves_the_stored_override_and_revision() {
    let shell = Shell::new();
    let project = shell.open_project();
    let oiii = json!({ "distanceDeg": 120.0, "widthDays": 10.0 });
    let set = json!({
        "minAltitudeDeg": null, "darkness": null, "moon": { "OIII": oiii },
        "minDurationMinutes": null,
    });
    let stored = shell.call(
        "project_save_plan_criteria",
        &json!({ "projectId": project, "override": set, "expectedRevision": 0 }),
    );
    assert_eq!(stored["override"]["moon"]["OIII"], oiii);

    let misspelled = json!({ "Oiii": { "distanceDeg": 32.0, "widthDays": 5.0 } });
    let unknown_field = json!({ "OIII": { "distanceDeg": 32.0, "widthDays": 5.0, "x": 1 } });
    let cases = [
        (
            json!({ "minAltitudeDeg": null, "darkness": null, "moon": misspelled, "minDurationMinutes": null }),
            "moon.Oiii",
        ),
        (
            json!({ "minAltitudeDeg": null, "darkness": null, "moon": { "OIII": null }, "minDurationMinutes": null }),
            "moon.OIII",
        ),
        (
            json!({ "minAltitudeDeg": null, "darkness": null, "moon": unknown_field, "minDurationMinutes": null }),
            "moon.OIII.x",
        ),
        (
            json!({ "minAltitudeDeg": null, "darkness": null, "moon": {}, "minDurationMinutes": null, "minAlt": 40 }),
            "minAlt",
        ),
        (json!({ "minAltitudeDeg": null, "darkness": null, "minDurationMinutes": null }), "moon"),
        (
            json!({ "minAltitudeDeg": null, "darkness": null, "moon": { "OIII": { "distanceDeg": 32.0 } }, "minDurationMinutes": null }),
            "moon.OIII.widthDays",
        ),
        (json!(3), "override"),
    ];
    for (sent, field) in cases {
        let refused = shell.refusal(
            "project_save_plan_criteria",
            &json!({ "projectId": project, "override": sent, "expectedRevision": 1 }),
            LibraryErrorCode::InvalidInput,
            project,
        );
        assert_eq!(refused["field"], json!(field), "{sent}: {refused}");
        let read = shell.call("project_plan_criteria", &json!({ "projectId": project }));
        assert_eq!(read, stored, "{sent}: the OIII override and revision 1 stay");
    }

    let library = shell.call("planning_library_criteria", &json!({}));
    let mut criteria = library["criteria"].clone();
    criteria["moon"]["Oiii"] = json!({ "distanceDeg": 32.0, "widthDays": 5.0 });
    let refused = shell.refusal(
        "planning_save_library_criteria",
        &json!({ "criteria": criteria, "expectedRevision": 1 }),
        LibraryErrorCode::InvalidInput,
        library_id(),
    );
    assert_eq!(refused["field"], json!("moon.Oiii"), "{refused}");
    assert_eq!(shell.call("planning_library_criteria", &json!({})), library);

    let mut criteria = library["criteria"].clone();
    criteria["moon"]["OIII"].as_object_mut().expect("a curve").remove("widthDays");
    let refused = shell.refusal(
        "planning_save_library_criteria",
        &json!({ "criteria": criteria, "expectedRevision": 1 }),
        LibraryErrorCode::InvalidInput,
        library_id(),
    );
    assert_eq!(refused["field"], json!("moon.OIII.widthDays"), "{refused}");
    assert_eq!(shell.call("planning_library_criteria", &json!({})), library);
}

/// A derived struct decodes an array positionally, so `moon: []` would read
/// as `moon: {}` and clear the stored bands. Every object-shaped input must
/// be an object: the record, its Moon map and each band's curve.
#[test]
fn an_array_where_an_object_belongs_leaves_the_stored_values_and_revision() {
    let shell = Shell::new();
    let project = shell.open_project();
    let set = json!({
        "minAltitudeDeg": null, "darkness": null,
        "moon": { "OIII": { "distanceDeg": 120.0, "widthDays": 10.0 } },
        "minDurationMinutes": null,
    });
    let stored = shell.call(
        "project_save_plan_criteria",
        &json!({ "projectId": project, "override": set, "expectedRevision": 0 }),
    );

    let cases = [
        (
            json!({ "minAltitudeDeg": null, "darkness": null, "moon": [], "minDurationMinutes": null }),
            "moon",
        ),
        (
            json!({ "minAltitudeDeg": null, "darkness": null, "moon": { "OIII": [32.0, 5.0] }, "minDurationMinutes": null }),
            "moon.OIII",
        ),
        (json!([null, null, {}, null]), "override"),
    ];
    for (sent, field) in cases {
        let refused = shell.refusal(
            "project_save_plan_criteria",
            &json!({ "projectId": project, "override": sent, "expectedRevision": 1 }),
            LibraryErrorCode::InvalidInput,
            project,
        );
        assert_eq!(refused["field"], json!(field), "{sent}: {refused}");
        let read = shell.call("project_plan_criteria", &json!({ "projectId": project }));
        assert_eq!(read, stored, "{sent}: the OIII override and revision 1 stay");
    }

    let library = shell.call("planning_library_criteria", &json!({}));
    let seed = library["criteria"].clone();
    let mut moon_list = seed.clone();
    moon_list["moon"] =
        json!(seed["moon"].as_object().expect("a map").values().collect::<Vec<_>>());
    let mut curve_list = seed.clone();
    curve_list["moon"]["OIII"] = json!([32.0, 5.0]);
    let record_list = json!(seed.as_object().expect("a record").values().collect::<Vec<_>>());
    for (sent, field) in [(moon_list, "moon"), (curve_list, "moon.OIII"), (record_list, "criteria")]
    {
        let refused = shell.refusal(
            "planning_save_library_criteria",
            &json!({ "criteria": sent, "expectedRevision": library["revision"] }),
            LibraryErrorCode::InvalidInput,
            library_id(),
        );
        assert_eq!(refused["field"], json!(field), "{sent}: {refused}");
        assert_eq!(shell.call("planning_library_criteria", &json!({})), library);
    }
}

/// A stale override save names the stored revision, and `moon: {}` still
/// clears an overridden band.
#[test]
fn a_stale_override_save_names_the_revision_and_an_empty_moon_clears() {
    let shell = Shell::new();
    let project = shell.open_project();
    let set = json!({
        "minAltitudeDeg": null, "darkness": null,
        "moon": { "OIII": { "distanceDeg": 120.0, "widthDays": 10.0 } },
        "minDurationMinutes": null,
    });
    shell.call(
        "project_save_plan_criteria",
        &json!({ "projectId": project, "override": set, "expectedRevision": 0 }),
    );
    let stale = shell.refusal(
        "project_save_plan_criteria",
        &json!({ "projectId": project, "override": set, "expectedRevision": 0 }),
        LibraryErrorCode::Conflict,
        project,
    );
    assert_eq!(stale["currentRevision"], json!(1), "{stale}");

    let cleared = json!({
        "minAltitudeDeg": null, "darkness": null, "moon": {}, "minDurationMinutes": null,
    });
    let back = shell.call(
        "project_save_plan_criteria",
        &json!({ "projectId": project, "override": cleared, "expectedRevision": 1 }),
    );
    assert_eq!(back["revision"], json!(2), "{back}");
    assert_eq!(back["override"]["moon"], json!({}), "`moon: {{}}` clears the OIII curve");
    assert_eq!(back["effective"]["sources"]["moon"]["OIII"], json!("library"));
}

/// `project_get` carries the Project's effective criteria with each field's
/// source, and the Targets read plans under them: without caller criteria the
/// Project's, with them the caller's, stored nowhere, each changed field with
/// source `request`.
#[test]
fn project_get_and_target_rows_carry_the_effective_criteria() {
    let shell = Shell::new();
    let project = shell.open_project();
    let read = shell.call("project_get", &json!({ "projectId": project }));
    let criteria = &read["planCriteria"];
    assert_eq!(criteria["values"]["minAltitudeDeg"], json!(30.0), "{read}");
    assert_eq!(criteria["sources"]["minAltitudeDeg"], json!("library"));
    assert_eq!(criteria["projectId"], json!(project));
    assert_eq!(criteria["overrideRevision"], json!(0));

    let set = json!({
        "minAltitudeDeg": 45.0, "darkness": null, "moon": {}, "minDurationMinutes": null,
    });
    shell.call(
        "project_save_plan_criteria",
        &json!({ "projectId": project, "override": set, "expectedRevision": 0 }),
    );
    let read = shell.call("project_get", &json!({ "projectId": project }));
    let criteria = &read["planCriteria"];
    assert_eq!(criteria["values"]["minAltitudeDeg"], json!(45.0), "{read}");
    assert_eq!(criteria["sources"]["minAltitudeDeg"], json!("project"));
    assert_eq!(criteria["sources"]["darkness"], json!("library"));
    assert_eq!(criteria["overrideRevision"], json!(1));

    // No caller criteria: the Project's effective values, with no site too.
    let page = shell.call("planning_target_rows", &json!({ "query": { "projectId": project } }));
    assert_eq!(page["criteria"], read["planCriteria"], "{page}");
    assert_eq!(page["basis"], Value::Null, "no site, no basis, and no basis criteria");

    // Caller criteria replace the values for this read and store nothing.
    let mut request = read["planCriteria"]["values"].clone();
    request["minAltitudeDeg"] = json!(20.0);
    request["darkness"] = json!("civil");
    let page = shell.call(
        "planning_target_rows",
        &json!({ "query": { "projectId": project, "criteria": request } }),
    );
    let sources = &page["criteria"]["sources"];
    assert_eq!(page["criteria"]["values"]["minAltitudeDeg"], json!(20.0), "{page}");
    assert_eq!(sources["minAltitudeDeg"], json!("request"));
    assert_eq!(sources["darkness"], json!("request"));
    assert_eq!(sources["minDurationMinutes"], json!("library"));
    assert_eq!(shell.call("project_get", &json!({ "projectId": project })), read, "nothing stored");
    let stored = shell.call("project_plan_criteria", &json!({ "projectId": project }));
    assert_eq!(stored["override"], set);

    // An equal value keeps its source; an invalid one is refused naming the field.
    let same = read["planCriteria"]["values"].clone();
    let page = shell.call(
        "planning_target_rows",
        &json!({ "query": { "projectId": project, "criteria": same } }),
    );
    assert_eq!(page["criteria"]["sources"]["minAltitudeDeg"], json!("project"), "{page}");
    let mut invalid = request;
    invalid["minAltitudeDeg"] = json!(95.0);
    let refused = shell
        .invoke("planning_target_rows", &json!({ "query": { "criteria": invalid } }))
        .expect_err("an invalid value is refused");
    assert_eq!(refused["field"], json!("criteria.minAltitudeDeg"), "{refused}");
}

// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! A settings save's outcome is recorded for Activity (astro_plan-bsgbt,
//! J12 S5, J13 S6): a refused or failed save is one row whose reason is its
//! error's code, a committed change is one settings edit with its value
//! before and after, and a committed save that changed nothing is no row.
#![cfg(unix)]

mod support;

use persistence_library::{
    Catalog, NamingChange, Preimage, SettingsAttempt, SettingsOutcome, LOOKUP_PROVIDER_ID,
    REMINDER_LEAD_TIME_ID, WORKFLOW_SETTINGS_ID,
};
use platevault_model::{
    ActivityChange, ActivityKind, ActivityRetry, ActivitySubject, LibraryError, LookupSettings,
    NamingFrameType, OperationStatus, WorkflowSettings,
};
use serde_json::json;
use support::Fixture;

fn attempt() -> SettingsAttempt {
    SettingsAttempt {
        action: "lookup_provider_save".into(),
        subject_id: Some(LOOKUP_PROVIDER_ID),
        label: "Target lookup".into(),
        retry: Some(ActivityRetry {
            command: "lookup_provider_save".into(),
            payload: r#"{"expectedRevision":0}"#.into(),
        }),
    }
}

fn subject() -> ActivitySubject {
    ActivitySubject {
        kind: "settings".into(),
        id: Some(LOOKUP_PROVIDER_ID),
        label: "Target lookup".into(),
    }
}

#[tokio::test]
async fn a_refused_settings_save_is_listed_with_its_code_not_its_text() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let refused = LibraryError::InvalidInput("unknown token: PRIVATE_MARKER".into());
    let outcome = SettingsOutcome::Refused(&refused);
    let recorded = catalog.record_settings_outcome(&attempt(), outcome).await.unwrap().unwrap();
    catalog.close().await.unwrap();

    let reopened = Catalog::open(&fx.db).await.unwrap();
    let rows = reopened.activity_operations(None, 0, 10).await.unwrap();
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.id, recorded.id);
    assert_eq!(row.kind, ActivityKind::Refusal);
    assert_eq!(row.status, OperationStatus::Failed);
    assert_eq!(row.action.as_deref(), Some("lookup_provider_save"));
    assert_eq!(row.subject, Some(subject()));
    assert_eq!(row.reasons, vec!["invalid_input".to_owned()]);
    assert_eq!(row.retry, attempt().retry);
    assert_eq!(row.change, None);
}

#[tokio::test]
async fn a_save_that_did_not_commit_is_a_failed_save() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let failed = LibraryError::PersistenceFailure("disk full".into());
    let outcome = SettingsOutcome::Refused(&failed);
    let row = catalog.record_settings_outcome(&attempt(), outcome).await.unwrap().unwrap();
    assert_eq!(row.kind, ActivityKind::FailedSave);
    assert_eq!(row.reasons, vec!["persistence_failure".to_owned()]);
}

#[tokio::test]
async fn a_committed_change_is_one_settings_edit_with_its_values() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let before = json!(LookupSettings::default());
    let after = json!({ "online": true, "provider": "simbad" });
    let outcome = SettingsOutcome::Committed { before: before.clone(), after: after.clone() };
    let recorded = catalog.record_settings_outcome(&attempt(), outcome).await.unwrap().unwrap();
    catalog.close().await.unwrap();

    let reopened = Catalog::open(&fx.db).await.unwrap();
    let rows = reopened.activity_operations(None, 0, 10).await.unwrap();
    assert_eq!(rows, vec![recorded]);
    let row = &rows[0];
    assert_eq!(row.kind, ActivityKind::SettingsEdit);
    assert_eq!(row.status, OperationStatus::Succeeded);
    assert_eq!(row.subject, Some(subject()));
    assert_eq!(row.retry, None);
    assert_eq!(
        row.change,
        Some(ActivityChange { before: before.to_string(), after: after.to_string() })
    );
}

#[tokio::test]
async fn a_committed_save_that_changed_nothing_records_nothing() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let value = json!(LookupSettings::default());
    let outcome = SettingsOutcome::Committed { before: value.clone(), after: value };
    assert!(catalog.record_settings_outcome(&attempt(), outcome).await.unwrap().is_none());
    assert_eq!(catalog.activity_operations(None, 0, 10).await.unwrap().len(), 0);
}

fn naming_attempt() -> SettingsAttempt {
    SettingsAttempt {
        action: "naming_save".into(),
        subject_id: None,
        label: "Naming".into(),
        retry: None,
    }
}

/// The effective template of Light frames: its override, or `default`.
fn light_value(overrides: &[(NamingFrameType, String)]) -> serde_json::Value {
    let stored = overrides.iter().find(|(class, _)| *class == NamingFrameType::Light);
    json!(stored.map_or("default", |(_, template)| template.as_str()))
}

async fn save_light(
    catalog: &Catalog,
    template: Option<&str>,
) -> Result<Option<String>, LibraryError> {
    let change = NamingChange::Set(NamingFrameType::Light, template);
    let (row, _) = catalog.save_naming_recorded(change, &naming_attempt(), light_value).await?;
    Ok(row.and_then(|row| row.change).map(|change| format!("{}>{}", change.before, change.after)))
}

/// Use default's Undo restores the override its own transaction replaced
/// (r3 finding 2), and is refused after any later save of that frame type.
#[tokio::test]
async fn a_naming_undo_restores_what_its_save_replaced_and_refuses_after_a_later_save() {
    async fn use_default(catalog: &Catalog) -> Option<persistence_library::Undo> {
        let change = NamingChange::Set(NamingFrameType::Light, None);
        catalog.save_naming_recorded(change, &naming_attempt(), light_value).await.unwrap().1
    }
    let fx = Fixture::new();
    let first = Catalog::open(&fx.db).await.unwrap();
    let second = Catalog::open(&fx.db).await.unwrap();
    let light = NamingFrameType::Light;
    // The page showed x, another window saved y, then x again before Use default:
    // the Undo holds x, the value the write replaced, never a separate read.
    save_light(&first, Some("x/{filter}")).await.unwrap();
    save_light(&second, Some("y/{filter}")).await.unwrap();
    save_light(&second, Some("x/{filter}")).await.unwrap();
    let undo = use_default(&first).await.unwrap();
    assert_eq!(
        undo.preimage,
        Preimage::Naming { frame_type: light, stored: Some("x/{filter}".into()) }
    );
    first.undo(&undo).await.unwrap();
    assert_eq!(first.naming_overrides().await.unwrap(), vec![(light, "x/{filter}".to_owned())]);
    // Double Undo: the first moved the version.
    assert!(matches!(first.undo(&undo).await, Err(LibraryError::Conflict { .. })));

    // Stale: another window saved C after Use default; Undo writes nothing.
    let undo = use_default(&first).await.unwrap();
    save_light(&second, Some("C")).await.unwrap();
    let refused = first.undo(&undo).await;
    assert!(matches!(refused, Err(LibraryError::Conflict { .. })), "{refused:?}");
    assert_eq!(first.naming_overrides().await.unwrap(), vec![(light, "C".to_owned())]);

    // A save of the value already stored offers no Undo.
    assert!(use_default(&first).await.is_some());
    assert!(use_default(&first).await.is_none());
}

/// Two connections open on one catalog file, both started from the default
/// (A). The first saves B, the second then saves A again: it changed B back to
/// A, so it records B to A, not an unchanged A to A.
#[tokio::test]
async fn two_connections_each_record_their_own_before_and_after() {
    let fx = Fixture::new();
    let first = Catalog::open(&fx.db).await.unwrap();
    let second = Catalog::open(&fx.db).await.unwrap();

    assert_eq!(save_light(&first, Some("B")).await.unwrap().as_deref(), Some("\"default\">\"B\""));
    assert_eq!(save_light(&second, None).await.unwrap().as_deref(), Some("\"B\">\"default\""));

    let rows = first.activity_operations(None, 0, 10).await.unwrap();
    assert_eq!(rows.len(), 2);
}

#[tokio::test]
async fn overlapping_naming_saves_record_one_edit_each_in_commit_order() {
    let fx = Fixture::new();
    let first = Catalog::open(&fx.db).await.unwrap();
    let second = Catalog::open(&fx.db).await.unwrap();
    let (a, b) = tokio::join!(save_light(&first, Some("B")), save_light(&second, Some("C")));
    let mut edits = [a.unwrap().unwrap(), b.unwrap().unwrap()];
    edits.sort();
    // One save saw the default, the other saw the first save's template.
    let chained = edits == ["\"B\">\"C\"", "\"default\">\"B\""]
        || edits == ["\"C\">\"B\"", "\"default\">\"C\""];
    assert!(chained, "{edits:?}");
}

#[tokio::test]
async fn a_naming_save_whose_edit_cannot_be_recorded_is_not_saved() {
    use sqlx::{Connection, Executor};
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let mut raw = sqlx::sqlite::SqliteConnection::connect(&format!("sqlite://{}", fx.db.display()))
        .await
        .unwrap();
    raw.execute(
        "CREATE TRIGGER refuse_edit BEFORE INSERT ON activity_records \
         WHEN NEW.kind = 'settings_edit' \
         BEGIN SELECT RAISE(ABORT, 'audit refused'); END",
    )
    .await
    .unwrap();

    let error = save_light(&catalog, Some("B")).await.unwrap_err();
    assert!(matches!(error, LibraryError::PersistenceFailure(_)), "{error:?}");
    assert_eq!(catalog.naming_overrides().await.unwrap(), []);
}

/// A lookup save records its edit in its own transaction, so a failed edit
/// insert rolls back the save too, and a recorded one names the stored value
/// it replaced.
#[tokio::test]
async fn a_lookup_save_whose_edit_cannot_be_recorded_is_not_saved() {
    use sqlx::{Connection, Executor};
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let online = LookupSettings { online: true, ..LookupSettings::default() };
    let stored = |settings, _| settings;
    let mut raw = sqlx::sqlite::SqliteConnection::connect(&format!("sqlite://{}", fx.db.display()))
        .await
        .unwrap();
    raw.execute(
        "CREATE TRIGGER refuse_edit BEFORE INSERT ON activity_records \
         WHEN NEW.kind = 'settings_edit' \
         BEGIN SELECT RAISE(ABORT, 'audit refused'); END",
    )
    .await
    .unwrap();

    let error =
        catalog.save_lookup_settings_recorded(0, &online, &attempt(), stored).await.unwrap_err();
    assert!(matches!(error, LibraryError::PersistenceFailure(_)), "{error:?}");
    assert_eq!(catalog.lookup_settings().await.unwrap(), (LookupSettings::default(), 0));
    assert_eq!(catalog.activity_operations(None, 0, 10).await.unwrap(), []);

    raw.execute("DROP TRIGGER refuse_edit").await.unwrap();
    let (revision, row) =
        catalog.save_lookup_settings_recorded(0, &online, &attempt(), stored).await.unwrap();
    assert_eq!(revision, 1);
    let row = row.unwrap();
    let change = ActivityChange {
        before: json!(LookupSettings::default()).to_string(),
        after: json!(online).to_string(),
    };
    assert_eq!(row.change, Some(change));
    assert_eq!(catalog.activity_operations(None, 0, 10).await.unwrap(), vec![row]);
}

/// FR-131: `activity_records` is the one Activity record, so an edit and a
/// refusal are both rows of it after a reopen, and no second table holds them.
#[tokio::test]
async fn an_edit_and_a_refusal_are_both_rows_of_activity_records_after_reopen() {
    use sqlx::{Connection, Row};
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let edit = SettingsOutcome::Committed { before: json!("a"), after: json!("b") };
    catalog.record_settings_outcome(&attempt(), edit).await.unwrap().unwrap();
    let refused = LibraryError::InvalidInput("stale".into());
    let outcome = SettingsOutcome::Refused(&refused);
    catalog.record_settings_outcome(&attempt(), outcome).await.unwrap().unwrap();
    catalog.close().await.unwrap();

    let reopened = Catalog::open(&fx.db).await.unwrap();
    let feed = reopened.activity_operations(None, 0, 10).await.unwrap();
    let mut kinds: Vec<_> = feed.iter().map(|row| row.kind).collect();
    kinds.sort_by_key(|kind| format!("{kind:?}"));
    assert_eq!(kinds, [ActivityKind::Refusal, ActivityKind::SettingsEdit]);

    let mut raw = sqlx::sqlite::SqliteConnection::connect(&format!("sqlite://{}", fx.db.display()))
        .await
        .unwrap();
    let rows = sqlx::query("SELECT kind FROM activity_records ORDER BY sequence")
        .fetch_all(&mut raw)
        .await
        .unwrap();
    let stored: Vec<String> = rows.iter().map(|row| row.get("kind")).collect();
    assert_eq!(stored, ["settings_edit", "refusal"]);
    let side_table: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM sqlite_master WHERE name = 'settings_edits'")
            .fetch_one(&mut raw)
            .await
            .unwrap();
    assert_eq!(side_table, 0);
}

fn workflow_attempt() -> SettingsAttempt {
    SettingsAttempt {
        action: "workflow_settings_save".into(),
        subject_id: Some(WORKFLOW_SETTINGS_ID),
        label: "Workflow settings".into(),
        retry: None,
    }
}

/// The workflow settings' Undo (063 FR-029): the settings the save replaced,
/// read in its transaction, go back while the revision is still the one it
/// left; a later save, a used Undo or a failed write leave them as they are.
#[tokio::test]
async fn a_workflow_settings_undo_is_one_versioned_write() {
    use sqlx::{Connection, Executor};
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let default = WorkflowSettings::default();
    let mut changed = default.clone();
    changed.calibration.keep_raw_frames = !default.calibration.keep_raw_frames;
    let save = |expected, settings: WorkflowSettings| {
        let catalog = &catalog;
        async move {
            catalog
                .save_workflow_settings_undoable(expected, &settings, &workflow_attempt())
                .await
                .unwrap()
        }
    };

    // Clean Undo, then double Undo.
    let (next, _, undo) = save(0, changed.clone()).await;
    let undo = undo.unwrap();
    assert_eq!(
        (undo.after, &undo.preimage),
        (
            next,
            &Preimage::Workflow {
                settings: Box::new(default.clone()),
                stored: None,
                archive: false
            }
        )
    );
    assert_eq!(catalog.undo(&undo).await.unwrap(), next + 1);
    assert_eq!(catalog.workflow_settings().await.unwrap(), (default.clone(), next + 1));
    // The save replaced no stored document: its Undo writes the absent
    // marker, which the previous build's reader (plain decode) accepts as the
    // defaults, never a bare `null` (r7 F3).
    let mut raw = sqlx::sqlite::SqliteConnection::connect(&format!("sqlite://{}", fx.db.display()))
        .await
        .unwrap();
    let document: String =
        sqlx::query_scalar("SELECT settings FROM workflow_settings WHERE id = 1")
            .fetch_one(&mut raw)
            .await
            .unwrap();
    assert_ne!(document, "null");
    let previous: WorkflowSettings = serde_json::from_str(&document).unwrap();
    assert_eq!(previous, default);
    assert_eq!(document, persistence_library::absent_document().unwrap());
    raw.close().await.unwrap();
    assert!(matches!(catalog.undo(&undo).await, Err(LibraryError::Conflict { .. })));

    // Stale: another window saved since; its settings stay.
    let (_, _, undo) = save(2, changed.clone()).await;
    let (later, _, _) = save(3, default.clone()).await;
    assert!(matches!(catalog.undo(&undo.unwrap()).await, Err(LibraryError::Conflict { .. })));
    assert_eq!(catalog.workflow_settings().await.unwrap(), (default.clone(), later));

    // A save of the settings already stored offers no Undo.
    assert!(save(later, default.clone()).await.2.is_none());

    // Failure mid-restore: the Undo's write cannot commit, so nothing changes and it can run again.
    let (next, _, undo) = save(later + 1, changed.clone()).await;
    let undo = undo.unwrap();
    let mut raw = sqlx::sqlite::SqliteConnection::connect(&format!("sqlite://{}", fx.db.display()))
        .await
        .unwrap();
    raw.execute(
        "CREATE TRIGGER refuse_edit BEFORE INSERT ON activity_records \
         WHEN NEW.kind = 'settings_edit' \
         BEGIN SELECT RAISE(ABORT, 'audit refused'); END",
    )
    .await
    .unwrap();
    assert!(matches!(catalog.undo(&undo).await, Err(LibraryError::PersistenceFailure(_))));
    assert_eq!(catalog.workflow_settings().await.unwrap(), (changed.clone(), next));
    raw.execute("DROP TRIGGER refuse_edit").await.unwrap();
    catalog.undo(&undo).await.unwrap();
    assert_eq!(catalog.workflow_settings().await.unwrap().0, default);

    // Unknown stored keys (a newer build's): a save keeps them, and its Undo
    // writes the document back byte for byte.
    let stored = || async {
        let mut conn =
            sqlx::sqlite::SqliteConnection::connect(&format!("sqlite://{}", fx.db.display()))
                .await
                .unwrap();
        sqlx::query_scalar::<_, String>("SELECT settings FROM workflow_settings WHERE id = 1")
            .fetch_one(&mut conn)
            .await
            .unwrap()
    };
    let mut doc: serde_json::Value = serde_json::from_str(&stored().await).unwrap();
    doc["newerSection"] = serde_json::json!({"x": 1});
    doc["calibration"]["newerField"] = serde_json::json!(true);
    let text = format!("{doc}");
    sqlx::query("UPDATE workflow_settings SET settings = ?1 WHERE id = 1")
        .bind(&text)
        .execute(&mut raw)
        .await
        .unwrap();
    let at = catalog.workflow_settings().await.unwrap().1;
    let (_, _, undo) = save(at, changed.clone()).await;
    let kept: serde_json::Value = serde_json::from_str(&stored().await).unwrap();
    assert_eq!(
        (&kept["newerSection"], &kept["calibration"]["newerField"]),
        (&doc["newerSection"], &serde_json::json!(true))
    );
    catalog.undo(&undo.unwrap()).await.unwrap();
    assert_eq!(stored().await, text, "the Undo wrote the stored document back exactly");
}

/// One workflow settings save is one edit holding the whole document before
/// and after it, written in the save's transaction; an edit that cannot be
/// recorded is not saved, and a save that changes nothing records nothing.
#[tokio::test]
async fn a_workflow_settings_save_is_one_edit_in_its_own_transaction() {
    use sqlx::{Connection, Executor};
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let default = WorkflowSettings::default();
    let mut changed = default.clone();
    changed.calibration.keep_raw_frames = !default.calibration.keep_raw_frames;
    let mut raw = sqlx::sqlite::SqliteConnection::connect(&format!("sqlite://{}", fx.db.display()))
        .await
        .unwrap();
    raw.execute(
        "CREATE TRIGGER refuse_edit BEFORE INSERT ON activity_records \
         WHEN NEW.kind = 'settings_edit' \
         BEGIN SELECT RAISE(ABORT, 'audit refused'); END",
    )
    .await
    .unwrap();

    let error = catalog
        .save_workflow_settings_recorded(0, &changed, &workflow_attempt())
        .await
        .unwrap_err();
    assert!(matches!(error, LibraryError::PersistenceFailure(_)), "{error:?}");
    assert_eq!(catalog.workflow_settings().await.unwrap(), (default.clone(), 0));
    assert_eq!(catalog.activity_operations(None, 0, 10).await.unwrap(), []);

    raw.execute("DROP TRIGGER refuse_edit").await.unwrap();
    let (revision, row) =
        catalog.save_workflow_settings_recorded(0, &changed, &workflow_attempt()).await.unwrap();
    assert_eq!(revision, 1);
    let row = row.unwrap();
    let change =
        ActivityChange { before: json!(default).to_string(), after: json!(changed).to_string() };
    assert_eq!(row.change, Some(change));
    assert_eq!(row.action.as_deref(), Some("workflow_settings_save"));
    assert_eq!(catalog.activity_operations(None, 0, 10).await.unwrap(), vec![row]);

    // The same value again moves the revision and records nothing.
    let (revision, row) =
        catalog.save_workflow_settings_recorded(1, &changed, &workflow_attempt()).await.unwrap();
    assert_eq!((revision, row), (2, None));
    assert_eq!(catalog.activity_operations(None, 0, 10).await.unwrap().len(), 1);
}

/// A save that conflicts or is invalid is stored nowhere and records no edit.
#[tokio::test]
async fn a_stale_or_invalid_workflow_settings_save_records_no_edit() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let mut changed = WorkflowSettings::default();
    changed.calibration.keep_raw_frames = true;
    let stale = catalog
        .save_workflow_settings_recorded(5, &changed, &workflow_attempt())
        .await
        .unwrap_err();
    assert!(matches!(stale, LibraryError::Conflict { .. }), "{stale:?}");
    let mut invalid = changed.clone();
    invalid.calibration.old_master_after_days = 0;
    let refused = catalog
        .save_workflow_settings_recorded(0, &invalid, &workflow_attempt())
        .await
        .unwrap_err();
    assert!(matches!(refused, LibraryError::InvalidField { .. }), "{refused:?}");
    assert_eq!(catalog.workflow_settings().await.unwrap().1, 0);
    assert_eq!(catalog.activity_operations(None, 0, 10).await.unwrap(), []);
}

fn lead_attempt() -> SettingsAttempt {
    SettingsAttempt {
        action: "planning_save_reminder_lead_time".into(),
        subject_id: Some(REMINDER_LEAD_TIME_ID),
        label: "Reminder lead time".into(),
        retry: None,
    }
}

/// A reminder lead time save is one edit with the minutes before and after;
/// a refused one (stale revision, out of range) and an unchanged one are none.
#[tokio::test]
async fn a_reminder_lead_time_save_is_one_edit_and_a_refused_one_is_none() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let (saved, row) =
        catalog.save_reminder_lead_time_recorded(0, 90, &lead_attempt()).await.unwrap();
    assert_eq!((saved.lead_minutes, saved.revision), (90, 1));
    let row = row.unwrap();
    let change = ActivityChange {
        before: json!({ "leadMinutes": 720 }).to_string(),
        after: json!({ "leadMinutes": 90 }).to_string(),
    };
    assert_eq!(row.change, Some(change));

    let stale = catalog.save_reminder_lead_time_recorded(0, 60, &lead_attempt()).await;
    assert!(matches!(stale, Err(LibraryError::Conflict { .. })), "{stale:?}");
    let short = catalog.save_reminder_lead_time_recorded(1, 30, &lead_attempt()).await;
    assert!(matches!(short, Err(LibraryError::InvalidField { .. })), "{short:?}");
    let (saved, unchanged) =
        catalog.save_reminder_lead_time_recorded(1, 90, &lead_attempt()).await.unwrap();
    assert_eq!((saved.revision, unchanged), (2, None));
    assert_eq!(catalog.activity_operations(None, 0, 10).await.unwrap(), vec![row]);
}

/// FR-130: creating a Project is a user decision, one `created` row naming it,
/// written in the creating transaction and announced after the commit.
#[tokio::test]
async fn a_created_project_is_one_created_row() {
    use platevault_model::{AssociationState, Equipment, ProjectInput, Provenance, SubjectInput};
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let heard = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = std::sync::Arc::clone(&heard);
    catalog.on_settings_edit(std::sync::Arc::new(move |row| sink.lock().unwrap().push(row.id)));
    let target = catalog.save_target(&support::target("NGC 7000", "ngc 7000"), None).await.unwrap();
    let rig = Equipment {
        id: uuid::Uuid::new_v4(),
        name: "RedCat 51".into(),
        camera: Some("ASI2600MM".into()),
        telescope: Some("RedCat 51".into()),
        focal_length_mm: Some(250.0),
        pixel_size_um: Some(3.76),
        sensor_width_px: Some(6248),
        sensor_height_px: Some(4176),
        color_kind: None,
        decision_revision: 0,
        state: AssociationState::Confirmed,
        provenance: Provenance::User,
    };
    let rig = catalog.save_equipment(&rig, None).await.unwrap();
    heard.lock().unwrap().clear();
    let input = ProjectInput {
        name: "Crab LRGB".into(),
        notes: None,
        subjects: vec![SubjectInput { target_id: target.candidate.id, name: None }],
        rig_ids: vec![rig.id],
        goals: Vec::new(),
    };
    let project = catalog.create_project(&input).await.unwrap();
    let created = |rows: Vec<platevault_model::ActivityOperation>| {
        rows.into_iter().filter(|row| row.kind == ActivityKind::Created).collect::<Vec<_>>()
    };
    let rows = created(catalog.activity_operations(None, 0, 10).await.unwrap());
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.kind, ActivityKind::Created);
    assert_eq!(row.status, OperationStatus::Succeeded);
    assert_eq!(row.action.as_deref(), Some("project_create"));
    assert_eq!(
        row.subject,
        Some(ActivitySubject {
            kind: "project".into(),
            id: Some(project.id),
            label: "Crab LRGB".into()
        })
    );
    assert_eq!(row.change, None);
    assert_eq!(*heard.lock().unwrap(), vec![row.id]);

    let refused = catalog.create_project(&ProjectInput { name: " ".into(), ..input }).await;
    assert!(refused.is_err());
    assert_eq!(
        created(catalog.activity_operations(None, 0, 10).await.unwrap()).len(),
        1,
        "a refused create records nothing"
    );
}

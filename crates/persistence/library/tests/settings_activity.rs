// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! A settings save's outcome is recorded for Activity (astro_plan-bsgbt,
//! J10 S3, J12 S5): a refused or failed save is one row whose reason is its
//! error's code, a committed change is one settings edit with its value
//! before and after, and a committed save that changed nothing is no row.
#![cfg(unix)]

mod support;

use persistence_library::{
    Catalog, NamingChange, SettingsAttempt, SettingsOutcome, LOOKUP_PROVIDER_ID,
};
use platevault_model::{
    ActivityChange, ActivityKind, ActivityRetry, ActivitySubject, LibraryError, LookupSettings,
    NamingFrameType, OperationStatus,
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
    let row = catalog.save_naming_recorded(change, &naming_attempt(), light_value).await?;
    Ok(row.and_then(|row| row.change).map(|change| format!("{}>{}", change.before, change.after)))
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
        "CREATE TRIGGER refuse_edit BEFORE INSERT ON settings_edits \
         BEGIN SELECT RAISE(ABORT, 'audit refused'); END",
    )
    .await
    .unwrap();

    let error = save_light(&catalog, Some("B")).await.unwrap_err();
    assert!(matches!(error, LibraryError::PersistenceFailure(_)), "{error:?}");
    assert_eq!(catalog.naming_overrides().await.unwrap(), []);
}

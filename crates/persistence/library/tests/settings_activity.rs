// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! A refused or failed settings save is recorded for Activity with the
//! settings it named, the error as its reason and the command that repeats it
//! (astro_plan-bsgbt, J12 S5); a save that committed records nothing.
#![cfg(unix)]

mod support;

use persistence_library::{Catalog, SettingsAttempt, LOOKUP_PROVIDER_ID};
use platevault_model::{
    ActivityKind, ActivityRetry, ActivitySubject, LibraryError, LookupSettings, OperationStatus,
};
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

#[tokio::test]
async fn a_refused_settings_save_is_listed_in_activity_with_its_reason_and_retry() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let settings = LookupSettings::default();
    catalog.save_lookup_settings(0, &settings).await.unwrap();
    let stale = catalog.save_lookup_settings(0, &settings).await;
    let reason = stale.as_ref().unwrap_err().to_string();
    let recorded = catalog.record_settings_outcome(&attempt(), &stale).await.unwrap().unwrap();
    catalog.close().await.unwrap();

    let reopened = Catalog::open(&fx.db).await.unwrap();
    let rows = reopened.activity_operations(None, 0, 10).await.unwrap();
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.id, recorded.id);
    assert_eq!(row.kind, ActivityKind::Refusal);
    assert_eq!(row.status, OperationStatus::Failed);
    assert_eq!(row.action.as_deref(), Some("lookup_provider_save"));
    assert_eq!(
        row.subject,
        Some(ActivitySubject {
            kind: "settings".into(),
            id: Some(LOOKUP_PROVIDER_ID),
            label: "Target lookup".into(),
        })
    );
    assert_eq!(row.reasons, vec![reason]);
    assert_eq!(row.retry, attempt().retry);
}

#[tokio::test]
async fn a_save_that_did_not_commit_is_a_failed_save() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let failed: Result<(), _> = Err(LibraryError::PersistenceFailure("disk full".into()));
    let row = catalog.record_settings_outcome(&attempt(), &failed).await.unwrap().unwrap();
    assert_eq!(row.kind, ActivityKind::FailedSave);
}

#[tokio::test]
async fn a_committed_settings_save_records_nothing() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let saved = catalog.save_lookup_settings(0, &LookupSettings::default()).await;
    assert!(catalog.record_settings_outcome(&attempt(), &saved).await.unwrap().is_none());
    assert_eq!(catalog.activity_operations(None, 0, 10).await.unwrap().len(), 0);
}

// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Home's stored planning criteria over the library facade (spec 072
//! PLAN-FR-11/12, spec 065 PRJ-FR-17): none at revision 0 until saved,
//! because no spec gives every criterion a default; a save checks its
//! revision, refuses invalid criteria and survives reopening the catalog;
//! and its revision is its own, apart from the planning settings'.

use std::path::Path;
use std::sync::Arc;

use persistence_library::HOME_CRITERIA_ID;
use platevault_core::library::Library;
use platevault_core::*;

async fn open(database: &Path) -> Arc<Library> {
    Library::open(database, None).await.unwrap()
}

fn criteria() -> PlanCriteria {
    PlanCriteria {
        min_altitude_deg: 30.0,
        darkness: Darkness::Astronomical,
        moon: MoonCriterion::None,
        min_duration_minutes: 30,
    }
}

/// A new catalog reads the library criteria's seed at revision 1: Home
/// needs no criteria set first (contract `plan-criteria-ipc.md` v4.1).
#[tokio::test]
async fn a_new_catalog_reads_the_library_seed_at_revision_one() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let seed = PlanCriteria {
        min_altitude_deg: 30.0,
        darkness: Darkness::Astronomical,
        moon: MoonCriterion::None,
        min_duration_minutes: 60,
    };
    assert_eq!(
        library.home_criteria().await.unwrap(),
        HomeCriteria { criteria: Some(seed), revision: 1 }
    );
}

/// A save over the current revision stores the criteria at the next revision,
/// they read back after reopening, and a stale revision is a Conflict naming
/// Home's criteria that changes nothing.
#[tokio::test]
async fn save_checks_revision_and_persists() {
    let temp = tempfile::tempdir().unwrap();
    let database = temp.path().join("library.sqlite");
    let library = open(&database).await;
    let first = library.save_home_criteria(1, &criteria()).await.unwrap();
    assert_eq!(first, HomeCriteria { criteria: Some(criteria()), revision: 2 });

    let nautical = PlanCriteria { darkness: Darkness::Nautical, ..criteria() };
    let stale = library.save_home_criteria(1, &nautical).await.unwrap_err();
    assert!(
        matches!(stale, LibraryError::Conflict { id, current: 2, .. } if id == HOME_CRITERIA_ID),
        "{stale:?}"
    );
    assert_eq!(library.home_criteria().await.unwrap(), first);

    let second = library.save_home_criteria(2, &nautical).await.unwrap();
    assert_eq!(second, HomeCriteria { criteria: Some(nautical), revision: 3 });
    drop(library);
    assert_eq!(open(&database).await.home_criteria().await.unwrap(), second);
}

/// Invalid criteria are refused naming the field, and nothing is stored.
#[tokio::test]
async fn invalid_criteria_are_refused() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let invalid = PlanCriteria { min_duration_minutes: 0, ..criteria() };
    let error = library
        .save_home_criteria(library.home_criteria().await.unwrap().revision, &invalid)
        .await
        .unwrap_err();
    assert_eq!(error.field().map(FieldPath::as_str), Some("minDurationMinutes"), "{error:?}");
    assert_eq!(library.home_criteria().await.unwrap().revision, 1);
}

/// Home's criteria and the planning settings keep separate revisions: saving
/// the criteria leaves the settings revision a reminder review confirmed.
#[tokio::test]
async fn criteria_revision_is_apart_from_planning_settings() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let before = library.catalog().list_sites().await.unwrap().settings_revision;
    library
        .save_home_criteria(library.home_criteria().await.unwrap().revision, &criteria())
        .await
        .unwrap();
    assert_eq!(library.catalog().list_sites().await.unwrap().settings_revision, before);
}

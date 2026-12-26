// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Moon penalty settings (spec 063 FR-044b): registry defaults at revision 0,
//! revision-checked saves that store nothing on failure, Project overrides
//! merged field by field, and the curve import that touches one band only.
#![cfg(unix)]

mod support;

use std::collections::BTreeSet;
use std::path::Path;

use persistence_library::{Catalog, LIBRARY_CRITERIA_ID, LIBRARY_MOON_SETTINGS_ID};
use platevault_model::{
    Band, CriteriaSource, LibraryError, MoonAvoidance, MoonAvoidanceCurve, MoonCurveFormat,
    MoonPenaltyOverride, MoonPenaltySettings,
};
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use sqlx::Connection;
use support::Fixture;
use uuid::Uuid;

async fn insert_project(db: &Path) -> Uuid {
    let id = Uuid::new_v4();
    let mut conn =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(db)).await.unwrap();
    sqlx::query(
        "INSERT INTO projects (id, name, revision, created_at, updated_at, lifecycle, closed_at) \
         VALUES (?1, 'M31', 1, '2026-12-10T00:00:00Z', '2026-12-10T00:00:00Z', 'open', NULL)",
    )
    .bind(id.to_string())
    .execute(&mut conn)
    .await
    .unwrap();
    id
}

fn field(error: &LibraryError) -> String {
    error.field().map_or_default(ToString::to_string)
}

#[tokio::test]
async fn a_fresh_catalog_reads_the_registry_defaults_at_revision_0() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let library = catalog.library_moon_settings().await.unwrap();
    assert_eq!(library.revision, 0);
    assert_eq!(library.settings, MoonPenaltySettings::registry_default());
}

#[tokio::test]
async fn a_save_is_revision_checked_validated_and_resettable() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let mut settings = MoonPenaltySettings::registry_default();
    settings.failing = 2.5;
    let saved = catalog.save_library_moon_settings(0, &settings).await.unwrap();
    assert_eq!((saved.revision, saved.settings.failing.to_bits()), (1, 2.5_f64.to_bits()));

    // Stale writer: Conflict at revision 1, nothing stored.
    let stale = catalog.save_library_moon_settings(0, &settings).await.unwrap_err();
    assert!(matches!(
        stale,
        LibraryError::Conflict { id, current: 1, .. } if id == LIBRARY_MOON_SETTINGS_ID
    ));

    // Out of order: refused naming the field, revision unchanged.
    settings.good = 4.0;
    let refused = catalog.save_library_moon_settings(1, &settings).await.unwrap_err();
    assert_eq!(field(&refused), "good");
    assert_eq!(catalog.library_moon_settings().await.unwrap().revision, 1);

    let reset = catalog.reset_library_moon_settings(1).await.unwrap();
    assert_eq!((reset.revision, reset.settings), (2, MoonPenaltySettings::registry_default()));
}

#[tokio::test]
async fn a_project_overrides_one_field_and_inherits_the_rest() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let project = insert_project(&fx.db).await;
    let read = catalog.project_moon_settings(project).await.unwrap();
    assert_eq!(read.revision, 0);
    assert_eq!(read.effective.values, MoonPenaltySettings::registry_default());

    let over = MoonPenaltyOverride { not_possible: Some(6.0), ..Default::default() };
    let saved = catalog.save_project_moon_settings(project, 0, &over).await.unwrap();
    assert_eq!(saved.revision, 1);
    assert!((saved.effective.values.not_possible - 6.0).abs() < f64::EPSILON);
    assert_eq!(saved.effective.sources["notPossible"], CriteriaSource::Project);
    assert_eq!(saved.effective.sources["failing"], CriteriaSource::Library);

    // A red stop of 7 is above the Project's own 6x limit once merged: refused.
    let bad = MoonPenaltyOverride { failing: Some(7.0), ..over.clone() };
    let refused = catalog.save_project_moon_settings(project, 1, &bad).await.unwrap_err();
    assert_eq!(field(&refused), "failing");

    let stale = catalog.save_project_moon_settings(project, 0, &over).await.unwrap_err();
    assert!(matches!(stale, LibraryError::Conflict { id, current: 1, .. } if id == project));

    // Clearing keeps the revision moving: it never resets to 0.
    let cleared = catalog
        .save_project_moon_settings(project, 1, &MoonPenaltyOverride::default())
        .await
        .unwrap();
    assert_eq!(cleared.revision, 2);
    assert_eq!(cleared.effective.values, MoonPenaltySettings::registry_default());
}

#[tokio::test]
async fn an_import_sets_one_band_curve_and_turns_only_that_override_on() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let before = catalog.library_plan_criteria().await.unwrap();
    let curve = MoonAvoidanceCurve { distance_deg: 60.0, width_days: 7.0 };

    let stale = catalog
        .import_moon_curve(Band::Ha, curve, MoonCurveFormat::TargetScheduler, 99, 0)
        .await
        .unwrap_err();
    assert!(matches!(
        stale,
        LibraryError::Conflict { id, .. } if id == LIBRARY_CRITERIA_ID
    ));

    let wide = MoonAvoidanceCurve { distance_deg: 60.0, width_days: 20.0 };
    let refused = catalog
        .import_moon_curve(Band::Ha, wide, MoonCurveFormat::TargetScheduler, before.revision, 0)
        .await
        .unwrap_err();
    assert_eq!(field(&refused), "curve.widthDays");

    let done = catalog
        .import_moon_curve(Band::Ha, curve, MoonCurveFormat::TargetScheduler, before.revision, 0)
        .await
        .unwrap();
    assert_eq!(done.criteria.criteria.moon.curve(Band::Ha), curve);
    assert_eq!(done.criteria.revision, before.revision + 1);
    assert_eq!(done.moon_settings.settings.curve_override, BTreeSet::from([Band::Ha]));
    let seed = MoonAvoidance::default();
    for band in [Band::L, Band::R, Band::G, Band::B, Band::Sii, Band::Oiii] {
        assert_eq!(done.criteria.criteria.moon.curve(band), seed.curve(band));
    }
    assert_eq!(catalog.library_moon_settings().await.unwrap(), done.moon_settings);
}

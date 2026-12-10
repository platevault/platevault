// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Library default and Project override planning criteria (D-W175): the
//! seeded library row, its carry-over from Home's criteria and the workflow
//! settings' Moon curves, revision-checked saves that store nothing on
//! failure, and Project overrides replaced whole and never reset.
#![cfg(unix)]

mod support;

use std::path::Path;

use persistence_library::{Catalog, LIBRARY_CRITERIA_ID};
use platevault_model::{
    Band, CriteriaSource, Darkness, LibraryError, MoonAvoidance, MoonAvoidanceCurve,
    PlanCriteriaOverride, PlanCriteriaValues,
};
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use sqlx::Connection;
use support::{kind, Fixture};
use uuid::Uuid;

async fn raw(db: &Path) -> SqliteConnection {
    SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(db)).await.unwrap()
}

fn field(error: &LibraryError) -> String {
    error.field().map(ToString::to_string).unwrap_or_default()
}

fn conflict(error: &LibraryError) -> (Uuid, u64) {
    match error {
        LibraryError::Conflict { id, current, .. } => (*id, *current),
        other => panic!("expected a conflict, got {other:?}"),
    }
}

async fn insert_project(db: &Path, lifecycle: &str) -> Uuid {
    let id = Uuid::new_v4();
    let mut conn = raw(db).await;
    let closed_at = (lifecycle != "open").then_some("2026-12-10T00:00:00Z");
    sqlx::query(
        "INSERT INTO projects (id, name, revision, created_at, updated_at, lifecycle, closed_at) \
         VALUES (?1, 'M31', 1, '2026-12-10T00:00:00Z', '2026-12-10T00:00:00Z', ?2, ?3)",
    )
    .bind(id.to_string())
    .bind(lifecycle)
    .bind(closed_at)
    .execute(&mut conn)
    .await
    .unwrap();
    id
}

#[tokio::test]
async fn a_fresh_catalog_reads_the_seed_at_revision_1() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let library = catalog.library_plan_criteria().await.unwrap();
    assert_eq!(library.criteria, PlanCriteriaValues::SEED);
    assert_eq!(library.revision, 1);
    catalog.close().await.unwrap();
    // Reopening does not seed again.
    let catalog = Catalog::open(&fx.db).await.unwrap();
    assert_eq!(catalog.library_plan_criteria().await.unwrap().revision, 1);
}

#[tokio::test]
async fn the_seed_carries_valid_home_fields_and_the_workflow_moon_curves() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let (mut settings, revision) = catalog.workflow_settings().await.unwrap();
    let ha = MoonAvoidanceCurve { distance_deg: 33.0, width_days: 3.0 };
    settings.moon_avoidance.set(Band::Ha, ha);
    catalog.save_workflow_settings(revision, &settings).await.unwrap();
    catalog.close().await.unwrap();

    let mut conn = raw(&fx.db).await;
    sqlx::query("DELETE FROM library_plan_criteria").execute(&mut conn).await.unwrap();
    sqlx::query(
        "INSERT INTO home_criteria (id, criteria, revision, updated_at) VALUES (1, ?1, 3, 'x')",
    )
    .bind(
        r#"{"minAltitudeDeg":40.0,"darkness":"nautical","moon":{"kind":"below_horizon"},"minDurationMinutes":120}"#,
    )
    .execute(&mut conn)
    .await
    .unwrap();
    conn.close().await.unwrap();

    let catalog = Catalog::open(&fx.db).await.unwrap();
    let library = catalog.library_plan_criteria().await.unwrap();
    assert_eq!(library.revision, 1);
    assert!((library.criteria.min_altitude_deg - 40.0).abs() < f64::EPSILON);
    assert_eq!(library.criteria.darkness, Darkness::Nautical);
    assert_eq!(library.criteria.min_duration_minutes, 120);
    assert_eq!(library.criteria.moon, settings.moon_avoidance);
}

#[tokio::test]
async fn an_invalid_home_field_takes_the_seed_and_keeps_the_valid_ones() {
    let fx = Fixture::new();
    Catalog::open(&fx.db).await.unwrap().close().await.unwrap();
    let mut conn = raw(&fx.db).await;
    sqlx::query("DELETE FROM library_plan_criteria").execute(&mut conn).await.unwrap();
    sqlx::query(
        "INSERT INTO home_criteria (id, criteria, revision, updated_at) VALUES (1, ?1, 1, 'x')",
    )
    .bind(r#"{"minAltitudeDeg":95.0,"darkness":"civil","moon":"garbage","minDurationMinutes":0}"#)
    .execute(&mut conn)
    .await
    .unwrap();
    conn.close().await.unwrap();

    let catalog = Catalog::open(&fx.db).await.unwrap();
    let library = catalog.library_plan_criteria().await.unwrap().criteria;
    assert!((library.min_altitude_deg - 30.0).abs() < f64::EPSILON);
    assert_eq!(library.darkness, Darkness::Civil);
    assert_eq!(library.min_duration_minutes, 60);
    assert_eq!(library.moon, MoonAvoidance::default());
}

/// A fresh catalog set back to the version before the plan criteria tables:
/// the library row removed and version 29 recorded, with `home_criteria` and
/// the workflow settings as given. The new tables stay, empty: their DDL is
/// `IF NOT EXISTS`, so the upgrade reads the same either way.
async fn version_29_catalog(db: &Path, home: Option<&str>, moon: Option<serde_json::Value>) {
    Catalog::open(db).await.unwrap().close().await.unwrap();
    let mut conn = raw(db).await;
    sqlx::query("DELETE FROM library_plan_criteria").execute(&mut conn).await.unwrap();
    sqlx::query("UPDATE catalog_meta SET value = 29 WHERE key = 'schema_version'")
        .execute(&mut conn)
        .await
        .unwrap();
    if let Some(home) = home {
        sqlx::query(
            "INSERT INTO home_criteria (id, criteria, revision, updated_at) VALUES (1, ?1, 3, 'x')",
        )
        .bind(home)
        .execute(&mut conn)
        .await
        .unwrap();
    }
    if let Some(moon) = moon {
        let mut settings =
            serde_json::to_value(platevault_model::WorkflowSettings::default()).unwrap();
        settings["moonAvoidance"] = moon;
        sqlx::query(
            "INSERT INTO workflow_settings (id, settings, revision, updated_at) \
             VALUES (1, ?1, 1, 'x')",
        )
        .bind(settings.to_string())
        .execute(&mut conn)
        .await
        .unwrap();
    }
    conn.close().await.unwrap();
}

fn seed_moon_with(changes: &[(&str, serde_json::Value)]) -> serde_json::Value {
    let mut moon = serde_json::to_value(MoonAvoidance::default()).unwrap();
    for (band, curve) in changes {
        moon[*band] = curve.clone();
    }
    moon
}

#[tokio::test]
async fn an_upgrade_keeps_valid_home_fields_and_retires_homes_row() {
    let fx = Fixture::new();
    let home = r#"{"minAltitudeDeg":25.0,"darkness":"nautical","moon":{"kind":"min_separation","minSeparationDeg":400.0},"minDurationMinutes":45}"#;
    version_29_catalog(&fx.db, Some(home), None).await;

    let catalog = Catalog::open(&fx.db).await.unwrap();
    let library = catalog.library_plan_criteria().await.unwrap();
    assert_eq!(library.revision, 1);
    assert!((library.criteria.min_altitude_deg - 25.0).abs() < f64::EPSILON);
    assert_eq!(library.criteria.darkness, Darkness::Nautical);
    assert_eq!(library.criteria.min_duration_minutes, 45);
    assert_eq!(library.criteria.moon, MoonAvoidance::default());
    catalog.close().await.unwrap();

    let mut conn = raw(&fx.db).await;
    let retired: String =
        sqlx::query_scalar("SELECT criteria FROM home_criteria_retired WHERE id = 1")
            .fetch_one(&mut conn)
            .await
            .unwrap();
    assert_eq!(retired, home);
    let version: i64 =
        sqlx::query_scalar("SELECT value FROM catalog_meta WHERE key = 'schema_version'")
            .fetch_one(&mut conn)
            .await
            .unwrap();
    assert_eq!(version, persistence_library::SCHEMA_VERSION);
    conn.close().await.unwrap();
    // A second open is a plain current-version open.
    let catalog = Catalog::open(&fx.db).await.unwrap();
    assert_eq!(catalog.library_plan_criteria().await.unwrap(), library);
}

#[tokio::test]
async fn an_upgrade_takes_the_seed_for_each_invalid_home_field() {
    let fx = Fixture::new();
    let home = r#"{"minAltitudeDeg":95.0,"darkness":"civil","moon":{"kind":"none"},"minDurationMinutes":90}"#;
    version_29_catalog(&fx.db, Some(home), None).await;
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let library = catalog.library_plan_criteria().await.unwrap().criteria;
    assert!((library.min_altitude_deg - 30.0).abs() < f64::EPSILON);
    assert_eq!(library.darkness, Darkness::Civil);
    assert_eq!(library.min_duration_minutes, 90);
}

#[tokio::test]
async fn an_upgrade_takes_the_catalogs_moon_curves_band_by_band() {
    let fx = Fixture::new();
    let moon = seed_moon_with(&[
        ("OIII", serde_json::json!({ "distanceDeg": 80.0, "widthDays": 5.0 })),
        ("Ha", serde_json::json!({ "distanceDeg": 60.0, "widthDays": 0.0 })),
        ("SII", serde_json::json!({ "distanceDeg": 70.0, "widthDays": 8.0 })),
    ]);
    version_29_catalog(&fx.db, None, Some(moon)).await;
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let library = catalog.library_plan_criteria().await.unwrap().criteria;
    let seed = MoonAvoidance::default();
    assert_eq!(
        library.moon.curve(Band::Oiii),
        MoonAvoidanceCurve { distance_deg: 80.0, width_days: 5.0 }
    );
    assert_eq!(library.moon.curve(Band::Ha), seed.curve(Band::Ha));
    assert_eq!(
        library.moon.curve(Band::Sii),
        MoonAvoidanceCurve { distance_deg: 70.0, width_days: 8.0 }
    );
    assert_eq!(library.moon.curve(Band::L), seed.curve(Band::L));
    assert_eq!(library.min_duration_minutes, 60);
}

#[tokio::test]
async fn an_upgrade_leaves_the_stored_workflow_settings_as_they_are() {
    let fx = Fixture::new();
    version_29_catalog(&fx.db, None, Some(seed_moon_with(&[]))).await;
    let mut conn = raw(&fx.db).await;
    let before: String = sqlx::query_scalar("SELECT settings FROM workflow_settings WHERE id = 1")
        .fetch_one(&mut conn)
        .await
        .unwrap();
    conn.close().await.unwrap();
    Catalog::open(&fx.db).await.unwrap().close().await.unwrap();
    let mut conn = raw(&fx.db).await;
    let after: String = sqlx::query_scalar("SELECT settings FROM workflow_settings WHERE id = 1")
        .fetch_one(&mut conn)
        .await
        .unwrap();
    assert_eq!(after, before);
}

#[tokio::test]
async fn a_catalog_at_another_older_version_is_still_refused() {
    let fx = Fixture::new();
    Catalog::open(&fx.db).await.unwrap().close().await.unwrap();
    let mut conn = raw(&fx.db).await;
    sqlx::query("UPDATE catalog_meta SET value = 28 WHERE key = 'schema_version'")
        .execute(&mut conn)
        .await
        .unwrap();
    conn.close().await.unwrap();
    let error = Catalog::open(&fx.db).await.err().expect("refused");
    assert_eq!(error.to_string(), "invalid input: unsupported catalog schema version 28");
}

#[tokio::test]
async fn library_saves_check_the_revision_and_store_nothing_on_failure() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let mut values = PlanCriteriaValues::SEED;
    values.min_altitude_deg = 20.0;
    let saved = catalog.save_library_plan_criteria(1, &values).await.unwrap();
    assert_eq!(saved.revision, 2);
    assert_eq!(catalog.library_plan_criteria().await.unwrap(), saved);

    let stale = catalog.save_library_plan_criteria(1, &values).await.unwrap_err();
    assert_eq!(conflict(&stale), (LIBRARY_CRITERIA_ID, 2));

    let mut invalid = values;
    invalid.moon.set(Band::Oiii, MoonAvoidanceCurve { distance_deg: 181.0, width_days: 10.0 });
    let error = catalog.save_library_plan_criteria(2, &invalid).await.unwrap_err();
    assert_eq!(kind(&error), "invalid_input");
    assert_eq!(field(&error), "moon.OIII.distanceDeg");
    assert_eq!(catalog.library_plan_criteria().await.unwrap(), saved);

    let stale_reset = catalog.reset_library_plan_criteria(1).await.unwrap_err();
    assert_eq!(conflict(&stale_reset), (LIBRARY_CRITERIA_ID, 2));
    let reset = catalog.reset_library_plan_criteria(2).await.unwrap();
    assert_eq!(reset.criteria, PlanCriteriaValues::SEED);
    assert_eq!(reset.revision, 3);
}

#[tokio::test]
async fn a_project_override_round_trips_with_nulls_and_only_its_bands() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let project = insert_project(&fx.db, "open").await;

    let none = catalog.project_plan_criteria(project).await.unwrap();
    assert_eq!(none.revision, 0);
    assert_eq!(none.r#override, PlanCriteriaOverride::default());
    assert_eq!(none.effective.values, PlanCriteriaValues::SEED);
    assert_eq!(none.effective.project_id, Some(project));
    assert_eq!(none.effective.override_revision, Some(0));

    let oiii = MoonAvoidanceCurve { distance_deg: 80.0, width_days: 6.0 };
    let mut set = PlanCriteriaOverride { darkness: Some(Darkness::Nautical), ..Default::default() };
    set.moon.set(Band::Oiii, Some(oiii));
    let saved = catalog.save_project_plan_criteria(project, 0, &set).await.unwrap();
    assert_eq!(saved.revision, 1);
    assert_eq!(saved.r#override, set);
    assert_eq!(saved.effective.values.darkness, Darkness::Nautical);
    assert_eq!(saved.effective.sources.darkness, CriteriaSource::Project);
    assert_eq!(saved.effective.values.moon.curve(Band::Oiii), oiii);
    assert_eq!(saved.effective.sources.moon.get(Band::Ha), CriteriaSource::Library);
    assert_eq!(saved.effective.library_revision, 1);
    assert_eq!(saved.effective.override_revision, Some(1));
    assert_eq!(catalog.project_plan_criteria(project).await.unwrap(), saved);

    let mut conn = raw(&fx.db).await;
    let (altitude, minutes, moon): (Option<f64>, Option<i64>, Option<String>) = sqlx::query_as(
        "SELECT min_altitude_deg, min_duration_minutes, moon \
         FROM project_plan_criteria_override WHERE project_id = ?1",
    )
    .bind(project.to_string())
    .fetch_one(&mut conn)
    .await
    .unwrap();
    assert_eq!((altitude, minutes), (None, None));
    let moon: serde_json::Value = serde_json::from_str(&moon.unwrap()).unwrap();
    assert_eq!(moon, serde_json::json!({ "OIII": { "distanceDeg": 80.0, "widthDays": 6.0 } }));
}

#[tokio::test]
async fn clearing_every_field_keeps_the_revision_so_a_stale_first_writer_conflicts() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let project = insert_project(&fx.db, "open").await;
    let set = PlanCriteriaOverride { min_altitude_deg: Some(45.0), ..Default::default() };
    catalog.save_project_plan_criteria(project, 0, &set).await.unwrap();
    let cleared = catalog
        .save_project_plan_criteria(project, 1, &PlanCriteriaOverride::default())
        .await
        .unwrap();
    assert_eq!(cleared.revision, 2);
    assert_eq!(cleared.effective.values, PlanCriteriaValues::SEED);
    assert_eq!(cleared.effective.sources.min_altitude_deg, CriteriaSource::Library);

    let stale = catalog.save_project_plan_criteria(project, 0, &set).await.unwrap_err();
    assert_eq!(conflict(&stale), (project, 2));
    assert_eq!(catalog.project_plan_criteria(project).await.unwrap(), cleared);
}

#[tokio::test]
async fn project_saves_refuse_unknown_closed_and_invalid_with_nothing_stored() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let set = PlanCriteriaOverride { min_duration_minutes: Some(30), ..Default::default() };

    let unknown = Uuid::new_v4();
    assert_eq!(kind(&catalog.project_plan_criteria(unknown).await.unwrap_err()), "not_found");
    let error = catalog.save_project_plan_criteria(unknown, 0, &set).await.unwrap_err();
    assert_eq!(kind(&error), "not_found");

    let closed = insert_project(&fx.db, "closed").await;
    let error = catalog.save_project_plan_criteria(closed, 0, &set).await.unwrap_err();
    assert_eq!(kind(&error), "invalid_input");
    assert_eq!(field(&error), "projectId");
    assert_eq!(catalog.project_plan_criteria(closed).await.unwrap().revision, 0);

    let open = insert_project(&fx.db, "open").await;
    let mut invalid = PlanCriteriaOverride::default();
    invalid.moon.set(Band::Ha, Some(MoonAvoidanceCurve { distance_deg: 60.0, width_days: 0.2 }));
    let error = catalog.save_project_plan_criteria(open, 0, &invalid).await.unwrap_err();
    assert_eq!(field(&error), "moon.Ha.widthDays");
    let stale = catalog.save_project_plan_criteria(open, 3, &set).await.unwrap_err();
    assert_eq!(conflict(&stale), (open, 0));
    assert_eq!(catalog.project_plan_criteria(open).await.unwrap().revision, 0);
}

#[tokio::test]
async fn a_library_save_moves_every_inheriting_project_field() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let project = insert_project(&fx.db, "open").await;
    let set = PlanCriteriaOverride { min_altitude_deg: Some(45.0), ..Default::default() };
    catalog.save_project_plan_criteria(project, 0, &set).await.unwrap();
    let mut values = PlanCriteriaValues::SEED;
    values.min_altitude_deg = 10.0;
    values.min_duration_minutes = 15;
    catalog.save_library_plan_criteria(1, &values).await.unwrap();
    let read = catalog.project_plan_criteria(project).await.unwrap();
    assert!((read.effective.values.min_altitude_deg - 45.0).abs() < f64::EPSILON);
    assert_eq!(read.effective.values.min_duration_minutes, 15);
    assert_eq!(read.effective.library_revision, 2);
    assert_eq!(read.revision, 1);
}

#[tokio::test]
async fn sites_carry_an_obstruction_floor_of_zero_after_create_and_upgrade() {
    for upgraded in [false, true] {
        let fx = Fixture::new();
        if upgraded {
            version_29_catalog(&fx.db, None, None).await;
        }
        Catalog::open(&fx.db).await.unwrap().close().await.unwrap();
        let mut conn = raw(&fx.db).await;
        sqlx::query(
            "INSERT INTO observing_sites (id, name, latitude_deg, longitude_deg, time_zone, \
             revision, created_at, updated_at) VALUES ('s', 'Home', 52, 5, 'UTC', 1, 'x', 'x')",
        )
        .execute(&mut conn)
        .await
        .unwrap();
        let floor: f64 =
            sqlx::query_scalar("SELECT obstruction_floor_deg FROM observing_sites WHERE id = 's'")
                .fetch_one(&mut conn)
                .await
                .unwrap();
        assert!(floor.abs() < f64::EPSILON, "upgraded={upgraded}");
        let refused = sqlx::query("UPDATE observing_sites SET obstruction_floor_deg = 90")
            .execute(&mut conn)
            .await;
        assert!(refused.is_err(), "the floor stays below 90");
        conn.close().await.unwrap();
        // A second open finds the column and changes nothing.
        Catalog::open(&fx.db).await.unwrap().close().await.unwrap();
    }
}

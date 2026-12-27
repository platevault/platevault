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
    PlanCriteriaOverride, PlanCriteriaValues, SiteInput,
};
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use sqlx::Connection;
use support::{kind, Fixture};
use uuid::Uuid;

async fn raw(db: &Path) -> SqliteConnection {
    SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(db)).await.unwrap()
}

fn field(error: &LibraryError) -> String {
    error.field().map_or_default(ToString::to_string)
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

/// A save over a recorded row whose Moon document is not valid replaces the
/// row at its own revision and reads valid again.
#[tokio::test]
async fn a_library_save_repairs_a_corrupt_row() {
    let fx = Fixture::new();
    Catalog::open(&fx.db).await.unwrap().close().await.unwrap();
    let moon =
        seed_moon_with(&[("Ha", serde_json::json!({"distanceDeg": 60.0, "widthDays": 0.0}))]);
    let mut conn = raw(&fx.db).await;
    sqlx::query("UPDATE library_plan_criteria SET moon = ?1 WHERE id = 1")
        .bind(moon.to_string())
        .execute(&mut conn)
        .await
        .unwrap();
    conn.close().await.unwrap();

    let catalog = Catalog::open(&fx.db).await.unwrap();
    assert!(catalog.library_criteria_corrupt().await.unwrap());
    assert_eq!(kind(&catalog.library_plan_criteria().await.unwrap_err()), "persistence_failure");
    let saved = catalog.save_library_plan_criteria(1, &PlanCriteriaValues::SEED).await.unwrap();
    assert_eq!(saved.revision, 2);
    assert!(!catalog.library_criteria_corrupt().await.unwrap());
    assert_eq!(catalog.library_plan_criteria().await.unwrap(), saved);
}

fn seed_moon_with(changes: &[(&str, serde_json::Value)]) -> serde_json::Value {
    let mut moon = serde_json::to_value(MoonAvoidance::default()).unwrap();
    for (band, curve) in changes {
        moon[*band] = curve.clone();
    }
    moon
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
async fn a_library_save_with_a_negative_min_altitude_names_it_and_stores_nothing() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let before = catalog.library_plan_criteria().await.unwrap();

    let mut invalid = PlanCriteriaValues::SEED;
    invalid.min_altitude_deg = -1.0;
    let error = catalog.save_library_plan_criteria(before.revision, &invalid).await.unwrap_err();
    assert_eq!(kind(&error), "invalid_input");
    assert_eq!(field(&error), "minAltitudeDeg");
    assert_eq!(catalog.library_plan_criteria().await.unwrap(), before);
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

/// The obstruction floor survives a save and a list; an edit without it,
/// such as a rename, keeps the stored floor; an explicit 0 sets 0; a new site
/// without it saves 0; a value outside [0, 90) is refused naming the field; a
/// site from a version 30 catalog, saved before the column existed, reads 0.
#[tokio::test]
async fn a_site_keeps_its_obstruction_floor_and_an_old_site_reads_zero() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let input = SiteInput {
        bortle_class: None,
        sqm_override: None,
        name: "Ridge".into(),
        latitude_deg: 52.0,
        longitude_deg: 5.0,
        elevation_m: None,
        time_zone: "UTC".into(),
        obstruction_floor_deg: Some(10.0),
    };
    let saved = catalog.save_site(None, None, &input).await.unwrap().site;
    assert!((saved.obstruction_floor_deg - 10.0).abs() < f64::EPSILON);
    assert!((saved.basis().obstruction_floor_deg - 10.0).abs() < f64::EPSILON);
    let listed = catalog.list_sites().await.unwrap().sites;
    assert!((listed[0].obstruction_floor_deg - 10.0).abs() < f64::EPSILON);
    for bad in [90.0, -1.0, f64::NAN] {
        let error = catalog
            .save_site(
                Some(saved.id),
                Some(saved.revision),
                &SiteInput { obstruction_floor_deg: Some(bad), ..input.clone() },
            )
            .await
            .unwrap_err();
        assert_eq!(field(&error), "obstructionFloorDeg", "{bad}");
    }
    // The sites dialog's rename sends no floor: the stored 10 stays.
    let renamed = catalog
        .save_site(
            Some(saved.id),
            Some(saved.revision),
            &SiteInput { name: "Ridge top".into(), obstruction_floor_deg: None, ..input.clone() },
        )
        .await
        .unwrap()
        .site;
    assert_eq!(renamed.name, "Ridge top");
    assert_eq!(renamed.revision, saved.revision + 1);
    assert!((renamed.obstruction_floor_deg - 10.0).abs() < f64::EPSILON, "a rename keeps 10");
    let reopened = catalog.site(saved.id).await.unwrap();
    assert!((reopened.obstruction_floor_deg - 10.0).abs() < f64::EPSILON);
    let lowered = catalog
        .save_site(
            Some(saved.id),
            Some(renamed.revision),
            &SiteInput { obstruction_floor_deg: Some(0.0), ..input.clone() },
        )
        .await
        .unwrap();
    assert_eq!(lowered.site.revision, renamed.revision + 1);
    assert!(lowered.site.obstruction_floor_deg.abs() < f64::EPSILON, "an explicit 0 sets 0");
    let wire: SiteInput = serde_json::from_value(serde_json::json!({
        "name": "Valley", "latitudeDeg": 52.0, "longitudeDeg": 5.0, "timeZone": "UTC"
    }))
    .unwrap();
    assert_eq!(wire.obstruction_floor_deg, None, "a request without it sends no floor");
    let fresh = catalog.save_site(None, None, &wire).await.unwrap().site;
    assert!(fresh.obstruction_floor_deg.abs() < f64::EPSILON, "a new site without it saves 0");
    assert!(catalog.site(fresh.id).await.unwrap().obstruction_floor_deg.abs() < f64::EPSILON);
    catalog.close().await.unwrap();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    assert_eq!(catalog.site(saved.id).await.unwrap(), lowered.site);
    catalog.close().await.unwrap();

    let mut conn = raw(&fx.db).await;
    let refused = sqlx::query("UPDATE observing_sites SET obstruction_floor_deg = 90")
        .execute(&mut conn)
        .await;
    assert!(refused.is_err(), "the floor stays below 90");
}

/// A library table without a required column is a broken schema: the reads
/// report it as a persistence failure, never as values to repair.
#[tokio::test]
async fn a_missing_library_column_is_an_error() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let mut conn = raw(&fx.db).await;
    sqlx::query(
        "ALTER TABLE library_plan_criteria RENAME COLUMN min_duration_minutes TO renamed_minutes",
    )
    .execute(&mut conn)
    .await
    .unwrap();
    conn.close().await.unwrap();

    for error in [
        catalog.library_plan_criteria().await.unwrap_err(),
        catalog.library_criteria_corrupt().await.unwrap_err(),
    ] {
        assert_eq!(kind(&error), "persistence_failure", "{error:?}");
    }
}

/// A query that fails while the library row is read is an error, never a row
/// to repair.
#[tokio::test]
async fn a_failed_library_query_is_an_error() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let mut conn = raw(&fx.db).await;
    // The view fails only when the values are read: the revision alone
    // still reads.
    sqlx::raw_sql(
        "ALTER TABLE library_plan_criteria RENAME TO library_plan_criteria_real; \
         CREATE VIEW library_plan_criteria AS SELECT id, min_altitude_deg, darkness, \
         abs(-9223372036854775808) AS moon, min_duration_minutes, revision, updated_at \
         FROM library_plan_criteria_real;",
    )
    .execute(&mut conn)
    .await
    .unwrap();
    conn.close().await.unwrap();

    for error in [
        catalog.library_plan_criteria().await.unwrap_err(),
        catalog.library_criteria_corrupt().await.unwrap_err(),
    ] {
        assert_eq!(kind(&error), "persistence_failure", "{error:?}");
    }
}

/// A read pairs one revision with that same save's values, never another's,
/// while saves land.
#[tokio::test]
async fn a_read_never_pairs_a_revision_with_another_saves_values() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let altitude = |revision: u64| 10.0 + f64::from(u32::try_from(revision).unwrap());
    let writes = async {
        for _ in 0..40 {
            let current = catalog.library_plan_criteria().await.unwrap().revision;
            let mut criteria = PlanCriteriaValues::SEED;
            criteria.min_altitude_deg = altitude(current + 1);
            criteria.darkness = Darkness::Nautical;
            criteria.min_duration_minutes = 30;
            catalog.save_library_plan_criteria(current, &criteria).await.unwrap();
            tokio::task::yield_now().await;
        }
    };
    let reads = async {
        for _ in 0..400 {
            let read = catalog.library_plan_criteria().await.unwrap();
            if read.revision > 1 {
                assert_eq!(read.criteria.min_altitude_deg, altitude(read.revision));
            }
            tokio::task::yield_now().await;
        }
    };
    tokio::join!(writes, reads);
}

async fn stored_override(db: &Path, project: Uuid, moon: &str) {
    let mut conn = raw(db).await;
    sqlx::query(
        "INSERT INTO project_plan_criteria_override (project_id, moon, revision, updated_at) \
         VALUES (?1, ?2, 1, 'x')",
    )
    .bind(project.to_string())
    .bind(moon)
    .execute(&mut conn)
    .await
    .unwrap();
    conn.close().await.unwrap();
}

/// A stored band left out inherits; a band stored as null or a key naming no
/// band is not a valid record and is refused, not read as inheritance.
#[tokio::test]
async fn a_stored_project_moon_override_refuses_null_and_unknown_bands() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();

    let absent = insert_project(&fx.db, "open").await;
    stored_override(&fx.db, absent, r#"{"OIII":{"distanceDeg":80.0,"widthDays":6.0}}"#).await;
    let read = catalog.project_plan_criteria(absent).await.unwrap();
    assert_eq!(read.effective.sources.moon.get(Band::Ha), CriteriaSource::Library);
    assert_eq!(read.effective.sources.moon.get(Band::Oiii), CriteriaSource::Project);

    for moon in [r#"{"Ha":null}"#, r#"{"HA":{"distanceDeg":80.0,"widthDays":6.0}}"#] {
        let project = insert_project(&fx.db, "open").await;
        stored_override(&fx.db, project, moon).await;
        let error = catalog.project_plan_criteria(project).await.unwrap_err();
        assert_eq!(kind(&error), "persistence_failure", "{moon}: {error:?}");
    }
}

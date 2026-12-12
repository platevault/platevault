// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Library default and Project override planning criteria (D-W175): the
//! seeded library row, its carry-over from Home's criteria and the workflow
//! settings' Moon curves, revision-checked saves that store nothing on
//! failure, and Project overrides replaced whole and never reset.
#![cfg(unix)]

mod support;

use std::path::Path;

use persistence_library::{
    Catalog, HOME_CRITERIA_ID, LIBRARY_CRITERIA_ID, SCHEMA_VERSION, UPGRADE_FROM,
};
use platevault_model::{
    Band, CriteriaSource, Darkness, HomeCriteria, LibraryError, MoonAvoidance, MoonAvoidanceCurve,
    MoonCriterion, PlanCriteria, PlanCriteriaOverride, PlanCriteriaValues, ProjectLifecycle,
    SiteInput,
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

/// Every schema version a catalog is upgraded from, each with a catalog as
/// that version created it: the schema modules of the commit that shipped it,
/// joined in `SCHEMA` order (`fixtures/catalog_v<N>.sql`). A new version adds
/// its predecessor here.
const KNOWN_VERSIONS: [(i64, &str); 7] = [
    (30, include_str!("fixtures/catalog_v30.sql")),
    (31, include_str!("fixtures/catalog_v31.sql")),
    (32, include_str!("fixtures/catalog_v32.sql")),
    (33, include_str!("fixtures/catalog_v33.sql")),
    (34, include_str!("fixtures/catalog_v34.sql")),
    (35, include_str!("fixtures/catalog_v35.sql")),
    (36, include_str!("fixtures/catalog_v36.sql")),
];

/// The site [`old_catalog`] saves.
const OLD_SITE: Uuid = Uuid::from_u128(0x5);
/// The Project [`old_catalog`] saves.
const OLD_PROJECT: Uuid = Uuid::from_u128(0x7);

/// A catalog at schema `version`, created from that version's own DDL, with
/// one saved site, one saved Project, and `home_criteria` and the workflow
/// settings as given.
async fn old_catalog(db: &Path, version: i64, home: Option<&str>, moon: Option<serde_json::Value>) {
    let (_, ddl) = KNOWN_VERSIONS
        .iter()
        .find(|(known, _)| *known == version)
        .unwrap_or_else(|| panic!("no fixture for version {version}"));
    let options = SqliteConnectOptions::new().filename(db).create_if_missing(true);
    let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
    sqlx::raw_sql(*ddl).execute(&mut conn).await.unwrap();
    let recorded: i64 =
        sqlx::query_scalar("SELECT value FROM catalog_meta WHERE key = 'schema_version'")
            .fetch_one(&mut conn)
            .await
            .unwrap();
    assert_eq!(recorded, version, "the fixture records its own version");
    if version >= 31 {
        // From version 31 a catalog's creation seeds the library criteria;
        // the DDL alone does not, so copy the row a fresh catalog seeds.
        let fresh = Fixture::new();
        Catalog::open(&fresh.db).await.unwrap().close().await.unwrap();
        let mut seeded = raw(&fresh.db).await;
        let row: (f64, String, String, i64, i64, String) = sqlx::query_as(
            "SELECT min_altitude_deg, darkness, moon, min_duration_minutes, revision, updated_at \
             FROM library_plan_criteria WHERE id = 1",
        )
        .fetch_one(&mut seeded)
        .await
        .unwrap();
        seeded.close().await.unwrap();
        sqlx::query(
            "INSERT INTO library_plan_criteria (id, min_altitude_deg, darkness, moon, \
             min_duration_minutes, revision, updated_at) VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6)",
        )
        .bind(row.0)
        .bind(row.1)
        .bind(row.2)
        .bind(row.3)
        .bind(row.4)
        .bind(row.5)
        .execute(&mut conn)
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO observing_sites (id, name, latitude_deg, longitude_deg, time_zone, \
         revision, created_at, updated_at) VALUES (?1, 'Backyard', 52, 5, 'UTC', 1, 'x', 'x')",
    )
    .bind(OLD_SITE.to_string())
    .execute(&mut conn)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO projects (id, name, notes, revision, created_at, updated_at) \
         VALUES (?1, 'M31', 'Andromeda mosaic', 2, '2026-01-02T03:04:05Z', '2026-02-03T04:05:06Z')",
    )
    .bind(OLD_PROJECT.to_string())
    .execute(&mut conn)
    .await
    .unwrap();
    if let Some(home) = home {
        sqlx::query(
            "INSERT INTO home_criteria (id, criteria, revision, updated_at) VALUES (1, ?1, 1, 'x')",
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

async fn version_30_catalog(db: &Path, home: Option<&str>, moon: Option<serde_json::Value>) {
    old_catalog(db, 30, home, moon).await;
}

async fn recorded_version(db: &Path) -> i64 {
    let mut conn = raw(db).await;
    let version = sqlx::query_scalar("SELECT value FROM catalog_meta WHERE key = 'schema_version'")
        .fetch_one(&mut conn)
        .await
        .unwrap();
    conn.close().await.unwrap();
    version
}

/// Every version from `UPGRADE_FROM` up to the current one has a fixture,
/// and a catalog at each opens at the current version with its site kept at
/// floor 0, its Project's saved values kept with no override, and the library
/// seeded; a second open changes nothing.
#[tokio::test]
async fn a_catalog_at_every_known_version_upgrades_to_the_current_one() {
    let known: Vec<i64> = KNOWN_VERSIONS.iter().map(|(version, _)| *version).collect();
    let expected: Vec<i64> = (UPGRADE_FROM..SCHEMA_VERSION).collect();
    assert_eq!(known, expected, "every upgradable version needs a fixture");
    for (version, _) in KNOWN_VERSIONS {
        let fx = Fixture::new();
        old_catalog(&fx.db, version, None, None).await;
        let catalog = Catalog::open(&fx.db).await.unwrap();
        assert_eq!(catalog.library_plan_criteria().await.unwrap().revision, 1, "v{version}");
        let sites = catalog.list_sites().await.unwrap().sites;
        assert_eq!(sites.len(), 1, "v{version}");
        assert!(sites[0].obstruction_floor_deg.abs() < f64::EPSILON, "v{version}");
        let project = catalog.project(OLD_PROJECT).await.unwrap();
        assert_eq!(
            (
                project.name.as_str(),
                project.notes.as_deref(),
                project.lifecycle,
                project.closed_at.as_deref(),
                project.revision,
                project.created_at.as_str(),
                project.updated_at.as_str(),
            ),
            (
                "M31",
                Some("Andromeda mosaic"),
                ProjectLifecycle::Open,
                None,
                2,
                "2026-01-02T03:04:05Z",
                "2026-02-03T04:05:06Z",
            ),
            "v{version}: the Project keeps its saved values"
        );
        let criteria = catalog.project_plan_criteria(OLD_PROJECT).await.unwrap();
        assert_eq!(criteria.r#override, PlanCriteriaOverride::default(), "v{version}");
        assert_eq!(criteria.revision, 0, "v{version}: no override row");
        assert_eq!(criteria.effective.values, PlanCriteriaValues::SEED, "v{version}");
        assert_eq!(criteria.effective.library_revision, 1, "v{version}");
        catalog.close().await.unwrap();
        assert_eq!(recorded_version(&fx.db).await, SCHEMA_VERSION, "v{version}");
        Catalog::open(&fx.db).await.unwrap().close().await.unwrap();
    }
}

/// The reviewer's case: Home saved 25°, nautical, 45 minutes at revision 1 on
/// a version 30 catalog. After the upgrade Home reads those values at that
/// revision, a Home save lands in the library criteria, and both survive a
/// reopen.
#[tokio::test]
async fn home_reads_and_saves_its_criteria_across_the_upgrade() {
    let fx = Fixture::new();
    let home = r#"{"minAltitudeDeg":25.0,"darkness":"nautical","moon":{"kind":"below_horizon"},"minDurationMinutes":45}"#;
    version_30_catalog(&fx.db, Some(home), None).await;
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let read = catalog.home_criteria().await.unwrap();
    let carried = PlanCriteria {
        min_altitude_deg: 25.0,
        darkness: Darkness::Nautical,
        moon: MoonCriterion::None,
        min_duration_minutes: 45,
    };
    assert_eq!(read, HomeCriteria { criteria: Some(carried), revision: 1 });
    assert_eq!(catalog.editable_home_criteria().await.unwrap(), read);
    assert!(!catalog.home_criteria_corrupt().await.unwrap());

    let changed = PlanCriteria { min_altitude_deg: 35.0, darkness: Darkness::Civil, ..carried };
    let stale = catalog.save_home_criteria(0, &changed).await.unwrap_err();
    assert_eq!(conflict(&stale), (HOME_CRITERIA_ID, 1));
    let saved = catalog.save_home_criteria(1, &changed).await.unwrap();
    assert_eq!(saved, HomeCriteria { criteria: Some(changed), revision: 2 });
    let library = catalog.library_plan_criteria().await.unwrap();
    assert_eq!(library.revision, 2);
    assert!((library.criteria.min_altitude_deg - 35.0).abs() < f64::EPSILON);
    assert_eq!(library.criteria.darkness, Darkness::Civil);
    assert_eq!(library.criteria.moon, MoonAvoidance::default(), "Home's save keeps the curves");
    catalog.close().await.unwrap();

    let catalog = Catalog::open(&fx.db).await.unwrap();
    assert_eq!(catalog.home_criteria().await.unwrap(), saved);
    assert_eq!(catalog.library_plan_criteria().await.unwrap(), library);
    catalog.close().await.unwrap();
    let mut conn = raw(&fx.db).await;
    let retired: String =
        sqlx::query_scalar("SELECT criteria FROM home_criteria_retired WHERE id = 1")
            .fetch_one(&mut conn)
            .await
            .unwrap();
    assert_eq!(retired, home, "Home's save never writes the retired row");
    let leftover: Option<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'home_criteria'",
    )
    .fetch_optional(&mut conn)
    .await
    .unwrap();
    assert_eq!(leftover, None, "no empty Home table is left behind");
}

/// A library save is what Home reads next.
#[tokio::test]
async fn home_reads_the_library_criteria() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let mut values = PlanCriteriaValues::SEED;
    values.min_altitude_deg = 15.0;
    values.min_duration_minutes = 20;
    catalog.save_library_plan_criteria(1, &values).await.unwrap();
    let home = catalog.home_criteria().await.unwrap();
    assert_eq!(home.revision, 2);
    let criteria = home.criteria.unwrap();
    assert!((criteria.min_altitude_deg - 15.0).abs() < f64::EPSILON);
    assert_eq!(criteria.min_duration_minutes, 20);
}

/// The library stores no flat Moon rule, so a Home save carrying one is
/// refused naming `moon`, and the revision and the stored criteria stay.
#[tokio::test]
async fn home_refuses_a_flat_moon_rule_it_cannot_store() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let before = catalog.library_plan_criteria().await.unwrap();
    let base = catalog.home_criteria().await.unwrap().criteria.unwrap();
    for moon in
        [MoonCriterion::BelowHorizon, MoonCriterion::MinSeparation { min_separation_deg: 30.0 }]
    {
        let error = catalog
            .save_home_criteria(before.revision, &PlanCriteria { moon, ..base })
            .await
            .unwrap_err();
        assert_eq!(kind(&error), "invalid_input", "{moon:?}");
        assert_eq!(field(&error), "moon", "{moon:?}");
    }
    assert_eq!(catalog.library_plan_criteria().await.unwrap(), before);
    assert_eq!(catalog.home_criteria().await.unwrap().revision, before.revision);
}

/// Home's save repairs a recorded Moon document band by band: a custom OIII
/// curve that is valid stays, and only Ha, whose width is zero, takes the
/// seed's curve.
#[tokio::test]
async fn home_repair_keeps_valid_bands_and_replaces_only_invalid_ones() {
    let fx = Fixture::new();
    Catalog::open(&fx.db).await.unwrap().close().await.unwrap();
    let moon = seed_moon_with(&[
        ("OIII", serde_json::json!({"distanceDeg": 80.0, "widthDays": 5.0})),
        ("Ha", serde_json::json!({"distanceDeg": 60.0, "widthDays": 0.0})),
    ]);
    let mut conn = raw(&fx.db).await;
    sqlx::query("UPDATE library_plan_criteria SET moon = ?1 WHERE id = 1")
        .bind(moon.to_string())
        .execute(&mut conn)
        .await
        .unwrap();
    conn.close().await.unwrap();

    let catalog = Catalog::open(&fx.db).await.unwrap();
    assert!(catalog.home_criteria_corrupt().await.unwrap());
    let editable = catalog.editable_home_criteria().await.unwrap();
    assert_eq!(editable.criteria, None);
    let repair = PlanCriteria {
        min_altitude_deg: 20.0,
        darkness: Darkness::Nautical,
        moon: MoonCriterion::None,
        min_duration_minutes: 30,
    };
    let saved = catalog.save_home_criteria(editable.revision, &repair).await.unwrap();
    assert_eq!(saved.revision, editable.revision + 1);
    let library = catalog.library_plan_criteria().await.unwrap();
    let mut expected = MoonAvoidance::default();
    expected.set(Band::Oiii, MoonAvoidanceCurve { distance_deg: 80.0, width_days: 5.0 });
    assert_eq!(library.criteria.moon, expected, "OIII keeps 80/5, Ha takes the seed's");
    assert!(!catalog.home_criteria_corrupt().await.unwrap());
}

/// An upgrade seeds from Home's valid fields and the catalog's own Moon
/// curves, not the defaults.
#[tokio::test]
async fn an_upgrade_carries_valid_home_fields_and_the_workflow_moon_curves() {
    let fx = Fixture::new();
    let moon =
        seed_moon_with(&[("Ha", serde_json::json!({ "distanceDeg": 33.0, "widthDays": 3.0 }))]);
    let home = r#"{"minAltitudeDeg":40.0,"darkness":"nautical","moon":{"kind":"below_horizon"},"minDurationMinutes":120}"#;
    version_30_catalog(&fx.db, Some(home), Some(moon)).await;
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let library = catalog.library_plan_criteria().await.unwrap();
    assert_eq!(library.revision, 1);
    assert!((library.criteria.min_altitude_deg - 40.0).abs() < f64::EPSILON);
    assert_eq!(library.criteria.darkness, Darkness::Nautical);
    assert_eq!(library.criteria.min_duration_minutes, 120);
    assert_eq!(
        library.criteria.moon.curve(Band::Ha),
        MoonAvoidanceCurve { distance_deg: 33.0, width_days: 3.0 }
    );
}

#[tokio::test]
async fn an_upgrade_with_garbage_home_fields_takes_the_seed_and_keeps_the_valid_ones() {
    let fx = Fixture::new();
    let home =
        r#"{"minAltitudeDeg":95.0,"darkness":"civil","moon":"garbage","minDurationMinutes":0}"#;
    version_30_catalog(&fx.db, Some(home), None).await;
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let library = catalog.library_plan_criteria().await.unwrap().criteria;
    assert!((library.min_altitude_deg - 30.0).abs() < f64::EPSILON);
    assert_eq!(library.darkness, Darkness::Civil);
    assert_eq!(library.min_duration_minutes, 60);
    assert_eq!(library.moon, MoonAvoidance::default());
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
    version_30_catalog(&fx.db, Some(home), None).await;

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
    version_30_catalog(&fx.db, Some(home), None).await;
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
    version_30_catalog(&fx.db, None, Some(moon)).await;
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
    version_30_catalog(&fx.db, None, Some(seed_moon_with(&[]))).await;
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

/// A version 23 catalog, as release `rc/v0.7.0-rc.2` created it.
const RELEASED_V23: &str = include_str!("fixtures/catalog_v23.sql");

/// Every table's schema and rows, and the recorded version, in one value.
async fn dump(db: &Path) -> (Vec<(String, String)>, i64, Vec<(String, Vec<String>)>) {
    let mut conn = raw(db).await;
    let schema: Vec<(String, String)> = sqlx::query_as(
        "SELECT name, sql FROM sqlite_master WHERE sql IS NOT NULL ORDER BY type, name",
    )
    .fetch_all(&mut conn)
    .await
    .unwrap();
    let version = sqlx::query_scalar("SELECT value FROM catalog_meta WHERE key = 'schema_version'")
        .fetch_one(&mut conn)
        .await
        .unwrap();
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' \
         ORDER BY name",
    )
    .fetch_all(&mut conn)
    .await
    .unwrap();
    let mut rows = Vec::new();
    for table in tables {
        let columns: Vec<String> =
            // AssertSqlSafe: `table` comes from this catalog's own sqlite_master.
            sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
                "SELECT name FROM pragma_table_info('{table}')"
            )))
                .fetch_all(&mut conn)
                .await
                .unwrap();
        let quoted: Vec<String> = columns.iter().map(|c| format!("quote(\"{c}\")")).collect();
        let values: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT {} FROM \"{table}\" ORDER BY 1",
            quoted.join(" || ',' || ")
        )))
        .fetch_all(&mut conn)
        .await
        .unwrap();
        rows.push((table, values));
    }
    conn.close().await.unwrap();
    (schema, version, rows)
}

/// A populated catalog from the released v23 build is refused, and neither
/// its schema, its version nor any row changes (contract v4.1).
#[tokio::test]
async fn a_released_version_23_catalog_is_refused_unchanged() {
    populated_catalog_is_refused_unchanged(RELEASED_V23, 23).await;
}

/// Main's version 29, before the equipment records took version 30, has no
/// step to 30: a populated v29 catalog is refused unchanged (D-W115).
#[tokio::test]
async fn a_version_29_catalog_is_refused_unchanged() {
    populated_catalog_is_refused_unchanged(include_str!("fixtures/catalog_v29.sql"), 29).await;
}

/// A WAL catalog built from `ddl`, recording `version`, with one site and one
/// Project: opening it is refused, and its schema, version, rows and file
/// bytes stay.
async fn populated_catalog_is_refused_unchanged(ddl: &'static str, version: i64) {
    let fx = Fixture::new();
    let options = SqliteConnectOptions::new().filename(&fx.db).create_if_missing(true);
    // A released catalog is in WAL mode: the release opened it that way.
    let options = options.journal_mode(sqlx::sqlite::SqliteJournalMode::Wal);
    let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
    sqlx::raw_sql(ddl).execute(&mut conn).await.unwrap();
    sqlx::query(
        "INSERT INTO observing_sites (id, name, latitude_deg, longitude_deg, time_zone, \
         revision, created_at, updated_at) VALUES (?1, 'Backyard', 52, 5, 'UTC', 4, 'x', 'x')",
    )
    .bind(OLD_SITE.to_string())
    .execute(&mut conn)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO projects (id, name, notes, revision, created_at, updated_at) \
         VALUES (?1, 'M31', 'Andromeda mosaic', 2, 'x', 'x')",
    )
    .bind(OLD_PROJECT.to_string())
    .execute(&mut conn)
    .await
    .unwrap();
    conn.close().await.unwrap();
    let before = dump(&fx.db).await;
    assert_eq!(before.1, version, "the fixture records its own version");
    let populated = |rows: &[(String, Vec<String>)], table: &str| {
        rows.iter().find(|(name, _)| name == table).map_or(0, |(_, values)| values.len())
    };
    assert_eq!(populated(&before.2, "observing_sites"), 1);
    assert_eq!(populated(&before.2, "projects"), 1);
    let bytes = std::fs::read(&fx.db).unwrap();

    let error = Catalog::open(&fx.db).await.err().expect("refused");
    assert_eq!(
        error.to_string(),
        format!("invalid input: unsupported catalog schema version {version}")
    );
    assert_eq!(dump(&fx.db).await, before, "schema, version and rows stay");
    assert_eq!(std::fs::read(&fx.db).unwrap(), bytes, "the file stays byte for byte");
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

    let old = Fixture::new();
    version_30_catalog(&old.db, None, None).await;
    let catalog = Catalog::open(&old.db).await.unwrap();
    let site = catalog.site(OLD_SITE).await.unwrap();
    assert!(site.obstruction_floor_deg.abs() < f64::EPSILON);
    assert_eq!(site.revision, 1);
    catalog.close().await.unwrap();
    let mut conn = raw(&old.db).await;
    let refused = sqlx::query("UPDATE observing_sites SET obstruction_floor_deg = 90")
        .execute(&mut conn)
        .await;
    assert!(refused.is_err(), "the floor stays below 90");
}

/// Until the Settings writer retires, a Moon edit saved through it after the
/// upgrade lands in the library criteria in the same transaction.
#[tokio::test]
async fn a_settings_moon_edit_after_the_upgrade_reaches_the_library_criteria() {
    let fx = Fixture::new();
    version_30_catalog(&fx.db, None, Some(seed_moon_with(&[]))).await;
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let before = catalog.library_plan_criteria().await.unwrap();

    let (mut settings, revision) = catalog.workflow_settings().await.unwrap();
    let edited = MoonAvoidanceCurve { distance_deg: 82.0, width_days: 3.0 };
    settings.moon_avoidance.set(Band::Oiii, edited);
    catalog.save_workflow_settings(revision, &settings).await.unwrap();

    let after = catalog.library_plan_criteria().await.unwrap();
    assert_eq!(after.criteria.moon.curve(Band::Oiii), edited);
    assert_eq!(after.revision, before.revision + 1);
    let mut expected = before.criteria;
    expected.moon.set(Band::Oiii, edited);
    assert_eq!(after.criteria, expected, "only the edited band changes");
    let project = insert_project(&fx.db, "open").await;
    let effective = catalog.project_plan_criteria(project).await.unwrap().effective;
    assert_eq!(effective.values.moon.curve(Band::Oiii), edited);
}

/// A Settings save that leaves the Moon curves as they were does not undo a
/// newer library edit.
#[tokio::test]
async fn a_settings_save_without_a_moon_edit_keeps_the_library_curves() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let library = catalog.library_plan_criteria().await.unwrap();
    let mut values = library.criteria;
    let newer = MoonAvoidanceCurve { distance_deg: 90.0, width_days: 4.0 };
    values.moon.set(Band::Oiii, newer);
    let saved = catalog.save_library_plan_criteria(library.revision, &values).await.unwrap();

    let (mut settings, revision) = catalog.workflow_settings().await.unwrap();
    settings
        .moon_avoidance
        .set(Band::Ha, MoonAvoidanceCurve { distance_deg: 50.0, width_days: 6.0 });
    catalog.save_workflow_settings(revision, &settings).await.unwrap();
    let after = catalog.library_plan_criteria().await.unwrap();
    assert_eq!(after.criteria.moon.curve(Band::Oiii), newer, "OIII was not edited in Settings");
    assert_eq!(
        after.criteria.moon.curve(Band::Ha),
        MoonAvoidanceCurve { distance_deg: 50.0, width_days: 6.0 }
    );
    assert_eq!(after.revision, saved.revision + 1);

    let (settings, revision) = catalog.workflow_settings().await.unwrap();
    catalog.save_workflow_settings(revision, &settings).await.unwrap();
    assert_eq!(catalog.library_plan_criteria().await.unwrap(), after, "no Moon edit, no write");
}

/// A Settings Moon edit with no library row to carry it into is refused, and
/// the transaction keeps the Settings revision and curves as they were.
#[tokio::test]
async fn a_settings_moon_edit_without_a_library_row_is_refused_and_rolls_back() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let (mut settings, revision) = catalog.workflow_settings().await.unwrap();
    let before = settings.clone();
    let mut conn = raw(&fx.db).await;
    sqlx::query("DELETE FROM library_plan_criteria WHERE id = 1").execute(&mut conn).await.unwrap();
    conn.close().await.unwrap();

    settings
        .moon_avoidance
        .set(Band::Oiii, MoonAvoidanceCurve { distance_deg: 82.0, width_days: 3.0 });
    let error = catalog.save_workflow_settings(revision, &settings).await.unwrap_err();
    assert_eq!(kind(&error), "persistence_failure", "{error:?}");
    let (after, after_revision) = catalog.workflow_settings().await.unwrap();
    assert_eq!(after_revision, revision, "the Settings revision did not move");
    assert_eq!(after.moon_avoidance, before.moon_avoidance, "the Settings curves did not change");
}

/// A library table without a required column is a broken schema: both Home
/// reads report it as a persistence failure, never as values to repair.
#[tokio::test]
async fn home_reports_a_missing_library_column_as_an_error() {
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
        catalog.editable_home_criteria().await.unwrap_err(),
        catalog.home_criteria_corrupt().await.unwrap_err(),
    ] {
        assert_eq!(kind(&error), "persistence_failure", "{error:?}");
    }
}

/// A query that fails while Home reads the library row is an error, never a
/// row to repair.
#[tokio::test]
async fn home_reports_a_failed_library_query_as_an_error() {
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
        catalog.editable_home_criteria().await.unwrap_err(),
        catalog.home_criteria_corrupt().await.unwrap_err(),
        catalog.home_criteria().await.unwrap_err(),
    ] {
        assert_eq!(kind(&error), "persistence_failure", "{error:?}");
    }
}

/// Home's editor reads its criteria and their revision from one row, so a
/// save landing between reads never pairs one revision with another's values.
#[tokio::test]
async fn home_never_pairs_a_revision_with_another_saves_values() {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let altitude = |revision: u64| 10.0 + f64::from(u32::try_from(revision).unwrap());
    let writes = async {
        for _ in 0..40 {
            let current = catalog.editable_home_criteria().await.unwrap().revision;
            let criteria = PlanCriteria {
                min_altitude_deg: altitude(current + 1),
                darkness: Darkness::Nautical,
                moon: MoonCriterion::None,
                min_duration_minutes: 30,
            };
            catalog.save_home_criteria(current, &criteria).await.unwrap();
            tokio::task::yield_now().await;
        }
    };
    let reads = async {
        for _ in 0..400 {
            let read = catalog.editable_home_criteria().await.unwrap();
            if read.revision > 1 {
                let criteria = read.criteria.expect("a valid row");
                assert_eq!(criteria.min_altitude_deg, altitude(read.revision));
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

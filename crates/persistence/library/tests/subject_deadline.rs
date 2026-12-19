// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! A subject's deadline and a goal template's deadline rule (spec 065
//! PRJ-FR-23; astro_plan-wre19.28, schema version 37): a version 36 catalog
//! takes both columns, empty, with the same columns a fresh catalog has, and
//! its saved template reads back with no rule.
#![cfg(unix)]

mod support;

use std::path::Path;

use std::collections::BTreeMap;

use persistence_library::{Catalog, SCHEMA_VERSION};
use platevault_model::{
    AssociationState, ColorKind, Equipment, GoalInput, GoalSpec, GoalTemplateInput, ProjectInput,
    Provenance, SubjectInput,
};
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use sqlx::Connection;
use support::{scan, target, Fixture};
use uuid::Uuid;

async fn raw(db: &Path) -> SqliteConnection {
    SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(db)).await.unwrap()
}

/// `table`'s columns as `pragma_table_info` lists them.
async fn columns(db: &Path, table: &str) -> Vec<(String, String, i64)> {
    let mut conn = raw(db).await;
    let columns = sqlx::query_as("SELECT name, type, \"notnull\" FROM pragma_table_info(?1)")
        .bind(table)
        .fetch_all(&mut conn)
        .await
        .unwrap();
    conn.close().await.unwrap();
    columns
}

#[tokio::test]
async fn a_version_36_catalog_takes_the_deadline_columns_empty() {
    let fx = Fixture::new();
    let options = SqliteConnectOptions::new().filename(&fx.db).create_if_missing(true);
    let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
    sqlx::raw_sql(include_str!("fixtures/catalog_v36.sql")).execute(&mut conn).await.unwrap();
    let template = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO goal_templates (id, name, goals, revision, updated_at) \
         VALUES (?1, 'Mine', '[]', 3, 'x')",
    )
    .bind(template.to_string())
    .execute(&mut conn)
    .await
    .unwrap();
    conn.close().await.unwrap();

    let catalog = Catalog::open(&fx.db).await.unwrap();
    let saved = catalog.goal_templates().await.unwrap();
    let saved = saved.iter().find(|saved| saved.id == template).unwrap();
    assert_eq!((saved.revision, saved.deadline), (3, None), "no rule, no revision moved");
    catalog.close().await.unwrap();

    let mut conn = raw(&fx.db).await;
    let version: i64 =
        sqlx::query_scalar("SELECT value FROM catalog_meta WHERE key = 'schema_version'")
            .fetch_one(&mut conn)
            .await
            .unwrap();
    conn.close().await.unwrap();
    assert_eq!(version, SCHEMA_VERSION);

    let fresh = Fixture::new();
    Catalog::open(&fresh.db).await.unwrap().close().await.unwrap();
    for table in ["project_subjects", "goal_templates"] {
        let upgraded = columns(&fx.db, table).await;
        assert!(upgraded.iter().any(|(name, _, _)| name == "deadline"), "{table}");
        assert_eq!(upgraded, columns(&fresh.db, table).await, "{table} as a fresh one");
    }
}

/// Every row of every table, each value quoted, by table; `skip` columns are
/// left out.
async fn rows(db: &Path, skip: &[&str]) -> BTreeMap<String, Vec<String>> {
    let mut conn = raw(db).await;
    let tables: Vec<String> =
        sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .fetch_all(&mut conn)
            .await
            .unwrap();
    let mut all = BTreeMap::new();
    for table in tables {
        let names: Vec<String> = sqlx::query_scalar("SELECT name FROM pragma_table_info(?1)")
            .bind(&table)
            .fetch_all(&mut conn)
            .await
            .unwrap();
        let kept: Vec<String> = names
            .iter()
            .filter(|name| !skip.contains(&name.as_str()))
            .map(|name| format!("quote(\"{name}\")"))
            .collect();
        let query = format!("SELECT {} FROM \"{table}\"", kept.join(" || '|' || "));
        let mut values: Vec<String> = // Names come from sqlite_master and pragma_table_info, not input.
        sqlx::query_scalar(sqlx::AssertSqlSafe(query)).fetch_all(&mut conn).await.unwrap();
        values.sort();
        all.insert(table, values);
    }
    conn.close().await.unwrap();
    all
}

/// A version 36 catalog holding sessions, a Project with subjects and goals
/// and a saved template keeps every row and value on upgrade; only the
/// version and the new, empty deadline columns change.
#[tokio::test]
#[allow(clippy::too_many_lines, reason = "one scenario over every table, with the rollback")]
async fn an_upgrade_from_version_36_keeps_every_row_and_value() {
    let fx = Fixture::new();
    let names = ["Ha_001.fits", "Ha_002.fits", "OIII_001.fits"];
    for name in names {
        fx.write(name, format!("frame {name}").as_bytes());
    }
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &location, &names).await;
    let ngc = catalog.save_target(&target("NGC 7000", "ngc 7000"), None).await.unwrap();
    let m81 = catalog.save_target(&target("M 81", "m 81"), None).await.unwrap();
    let rig = Equipment {
        id: Uuid::new_v4(),
        name: "RedCat 51".into(),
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
    let rig = catalog.save_equipment(&rig, None).await.unwrap();
    let goal = |target_id| GoalInput {
        target_id,
        group_id: None,
        goal: GoalSpec::Integration {
            channel: Some("Ha".into()),
            goal_seconds: 36_000,
            quality_bars: Vec::new(),
        },
    };
    let project = catalog
        .create_project(&ProjectInput {
            name: "Two".into(),
            notes: Some("kept".into()),
            subjects: vec![
                SubjectInput { target_id: ngc.candidate.id, name: Some("Wall".into()) },
                SubjectInput { target_id: m81.candidate.id, name: None },
            ],
            rig_ids: vec![rig.id],
            goals: vec![goal(ngc.candidate.id), goal(m81.candidate.id)],
        })
        .await
        .unwrap();
    let template = GoalTemplateInput {
        balance_band_percent: None,
        id: None,
        name: "Mine".into(),
        goals: vec![goal(ngc.candidate.id).goal],
        deadline: None,
    };
    catalog.save_goal_template(&template, None).await.unwrap();
    catalog.close().await.unwrap();

    // Back to version 36: no deadline columns.
    let mut conn = raw(&fx.db).await;
    sqlx::raw_sql(
        "ALTER TABLE project_subjects DROP COLUMN deadline; \
         ALTER TABLE goal_templates DROP COLUMN deadline; \
         CREATE TABLE night_plans (night TEXT PRIMARY KEY NOT NULL, revision INTEGER NOT NULL, \
         updated_at TEXT NOT NULL) STRICT; \
         CREATE TABLE night_plan_targets (night TEXT NOT NULL, target_id TEXT NOT NULL, \
         position INTEGER NOT NULL, PRIMARY KEY (night, target_id)) STRICT; \
         ALTER TABLE corrections DROP COLUMN confidence; \
         ALTER TABLE corrections DROP COLUMN source; \
         ALTER TABLE adoption_reviews DROP COLUMN spent_at; \
         ALTER TABLE import_operations DROP COLUMN started_margins; \
         ALTER TABLE projects DROP COLUMN goal_template_id; \
         ALTER TABLE projects DROP COLUMN goal_template_goals; \
         UPDATE catalog_meta SET value = 36 WHERE key = 'schema_version'",
    )
    .execute(&mut conn)
    .await
    .unwrap();
    conn.close().await.unwrap();
    let before = rows(&fx.db, &[]).await;
    assert!(before["project_subjects"].len() == 2 && !before["sessions"].is_empty(), "{before:?}");

    let catalog = Catalog::open(&fx.db).await.unwrap();
    let upgraded = catalog.project(project.id).await.unwrap();
    assert_eq!(upgraded.subjects.iter().map(|s| s.deadline).collect::<Vec<_>>(), [None, None]);
    assert_eq!(
        (upgraded.revision, upgraded.subjects.len(), upgraded.goals.len()),
        (project.revision, 2, 2)
    );
    catalog.close().await.unwrap();

    let mut after = rows(&fx.db, &["deadline", "goal_template_id", "goal_template_goals"]).await;
    let version = |rows: &BTreeMap<String, Vec<String>>| {
        rows["catalog_meta"]
            .iter()
            .filter(|row| row.starts_with("'schema_version'"))
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(version(&after), [format!("'schema_version'|{SCHEMA_VERSION}")]);
    let mut expected = before;
    // The version 42 step drops the per-night tables the rollback restored.
    expected.remove("night_plans");
    expected.remove("night_plan_targets");
    for rows in [&mut expected, &mut after] {
        rows.get_mut("catalog_meta").unwrap().retain(|row| !row.starts_with("'schema_version'"));
    }
    assert_eq!(after, expected, "every row and value kept");
    let deadlines = rows(&fx.db, &[]).await;
    for table in ["project_subjects", "goal_templates"] {
        assert!(
            deadlines[table].iter().all(|row| row.ends_with("|NULL")),
            "{table}: {deadlines:?}"
        );
    }
}

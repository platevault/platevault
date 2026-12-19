// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Who decided a correction (spec 053 FR-010; schema version 39): a version 38
//! catalog takes the provenance columns, every correction it holds reading as
//! the user's own, with the same columns a fresh catalog has.
#![cfg(unix)]

mod support;

use std::path::Path;

use persistence_library::{Catalog, SCHEMA_VERSION};
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use sqlx::Connection;
use support::Fixture;

async fn raw(db: &Path) -> SqliteConnection {
    SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(db).foreign_keys(false))
        .await
        .unwrap()
}

/// `corrections`' columns as `pragma_table_info` lists them.
async fn columns(db: &Path) -> Vec<(String, String, i64, Option<String>)> {
    let mut conn = raw(db).await;
    let columns = sqlx::query_as(
        "SELECT name, type, \"notnull\", dflt_value FROM pragma_table_info('corrections')",
    )
    .fetch_all(&mut conn)
    .await
    .unwrap();
    conn.close().await.unwrap();
    columns
}

#[tokio::test]
async fn a_version_38_catalog_takes_the_provenance_columns() {
    let fx = Fixture::new();
    Catalog::open(&fx.db).await.unwrap().close().await.unwrap();
    let fresh = columns(&fx.db).await;

    // Back to version 38: no provenance columns, no import margins (40), no goal template (43), and
    // one correction.
    let mut conn = raw(&fx.db).await;
    sqlx::raw_sql(
        "DROP TABLE corrections; \
         CREATE TABLE corrections (id INTEGER PRIMARY KEY AUTOINCREMENT, \
         correction_id TEXT NOT NULL, asset_id TEXT NOT NULL REFERENCES assets (id), \
         field TEXT NOT NULL CHECK (field <> 'raw'), value TEXT NOT NULL, \
         decision_revision INTEGER NOT NULL, observation_basis TEXT NOT NULL, \
         created_at TEXT NOT NULL) STRICT; \
         CREATE INDEX corrections_asset ON corrections (asset_id, field, id); \
         CREATE TABLE night_plans (night TEXT PRIMARY KEY NOT NULL, revision INTEGER NOT NULL, \
         updated_at TEXT NOT NULL) STRICT; \
         CREATE TABLE night_plan_targets (night TEXT NOT NULL, target_id TEXT NOT NULL, \
         position INTEGER NOT NULL, PRIMARY KEY (night, target_id)) STRICT; \
         INSERT INTO corrections (correction_id, asset_id, field, value, decision_revision, \
         observation_basis, created_at) VALUES ('c', 'a', 'filter', '\"L\"', 1, '{}', 'x'); \
         ALTER TABLE import_operations DROP COLUMN started_margins; \
         ALTER TABLE projects DROP COLUMN goal_template_id; \
         ALTER TABLE projects DROP COLUMN goal_template_goals; \
         UPDATE catalog_meta SET value = 38 WHERE key = 'schema_version'",
    )
    .execute(&mut conn)
    .await
    .unwrap();
    conn.close().await.unwrap();
    assert_ne!(columns(&fx.db).await, fresh, "the columns are gone");

    Catalog::open(&fx.db).await.unwrap().close().await.unwrap();
    assert_eq!(columns(&fx.db).await, fresh, "as a fresh catalog");
    let mut conn = raw(&fx.db).await;
    let kept: (String, Option<f64>) =
        sqlx::query_as("SELECT source, confidence FROM corrections WHERE correction_id = 'c'")
            .fetch_one(&mut conn)
            .await
            .unwrap();
    assert_eq!(kept, ("manual_override".to_owned(), None));
    let version: i64 =
        sqlx::query_scalar("SELECT value FROM catalog_meta WHERE key = 'schema_version'")
            .fetch_one(&mut conn)
            .await
            .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    conn.close().await.unwrap();
}

/// A version 37 catalog passes version 38 (spent adoption reviews), takes
/// version 39's provenance columns and goes on to 40 (import margins) in one
/// open, keeping its correction.
#[tokio::test]
async fn a_version_37_catalog_upgrades_through_38_to_39() {
    let fx = Fixture::new();
    let options =
        SqliteConnectOptions::new().filename(&fx.db).create_if_missing(true).foreign_keys(false);
    let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
    sqlx::raw_sql(include_str!("fixtures/catalog_v37.sql")).execute(&mut conn).await.unwrap();
    sqlx::raw_sql(
        "INSERT INTO corrections (correction_id, asset_id, field, value, decision_revision, \
         observation_basis, created_at) VALUES ('c', 'a', 'filter', '\"L\"', 1, '{}', 'x')",
    )
    .execute(&mut conn)
    .await
    .unwrap();
    conn.close().await.unwrap();
    assert_eq!(SCHEMA_VERSION, 43, "this chain ends at 43");

    Catalog::open(&fx.db).await.unwrap().close().await.unwrap();

    let mut conn = raw(&fx.db).await;
    let version: i64 =
        sqlx::query_scalar("SELECT value FROM catalog_meta WHERE key = 'schema_version'")
            .fetch_one(&mut conn)
            .await
            .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    // Version 38's additions.
    let spent_at: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pragma_table_info('adoption_reviews') WHERE name = 'spent_at'",
    )
    .fetch_one(&mut conn)
    .await
    .unwrap();
    assert_eq!(spent_at, 1, "version 38 added adoption_reviews.spent_at");
    // Version 39's additions.
    let kept: (String, Option<f64>) =
        sqlx::query_as("SELECT source, confidence FROM corrections WHERE correction_id = 'c'")
            .fetch_one(&mut conn)
            .await
            .unwrap();
    assert_eq!(kept, ("manual_override".to_owned(), None));
    conn.close().await.unwrap();
}

// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! A subject's deadline and a goal template's deadline rule (spec 065
//! PRJ-FR-23; astro_plan-wre19.28, schema version 36): a version 35 catalog
//! takes both columns, empty, with the same columns a fresh catalog has, and
//! its saved template reads back with no rule.
#![cfg(unix)]

mod support;

use std::path::Path;

use persistence_library::{Catalog, SCHEMA_VERSION};
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use sqlx::Connection;
use support::Fixture;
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
async fn a_version_35_catalog_takes_the_deadline_columns_empty() {
    let fx = Fixture::new();
    let options = SqliteConnectOptions::new().filename(&fx.db).create_if_missing(true);
    let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
    sqlx::raw_sql(include_str!("fixtures/catalog_v35.sql")).execute(&mut conn).await.unwrap();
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

// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The goal template a Project was created from (spec 065 PRJ-AC-50;
//! astro_plan-60tjw, schema version 43): a version 42 catalog upgrades to it,
//! keeps its Projects with no template, ends with the columns a fresh catalog
//! has, and a catalog recorded above this version is refused unchanged.
#![cfg(unix)]

mod support;

use std::path::Path;

use persistence_library::{Catalog, SCHEMA_VERSION};
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use sqlx::Connection;
use support::Fixture;
use uuid::Uuid;

const V42: &str = include_str!("fixtures/catalog_v42.sql");

async fn raw(db: &Path) -> SqliteConnection {
    SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(db)).await.unwrap()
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

/// A version 42 catalog holding one Project.
async fn old_catalog(db: &Path) -> Uuid {
    let options = SqliteConnectOptions::new().filename(db).create_if_missing(true);
    let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
    sqlx::raw_sql(V42).execute(&mut conn).await.unwrap();
    // A fresh catalog seeds the library criteria; the DDL alone does not.
    let fresh = Fixture::new();
    Catalog::open(&fresh.db).await.unwrap().close().await.unwrap();
    sqlx::query("ATTACH DATABASE ?1 AS fresh")
        .bind(fresh.db.display().to_string())
        .execute(&mut conn)
        .await
        .unwrap();
    sqlx::query("INSERT INTO library_plan_criteria SELECT * FROM fresh.library_plan_criteria")
        .execute(&mut conn)
        .await
        .unwrap();
    sqlx::query("DETACH DATABASE fresh").execute(&mut conn).await.unwrap();
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO projects (id, name, revision, created_at, updated_at) \
         VALUES (?1, 'M 31 HOO', 3, '2026-12-01T00:00:00Z', '2026-12-02T00:00:00Z')",
    )
    .bind(id.to_string())
    .execute(&mut conn)
    .await
    .unwrap();
    conn.close().await.unwrap();
    id
}

async fn columns(db: &Path) -> Vec<(String, String, i64)> {
    let mut conn = raw(db).await;
    let columns = sqlx::query_as(
        "SELECT name, type, \"notnull\" FROM pragma_table_info('projects') ORDER BY cid",
    )
    .fetch_all(&mut conn)
    .await
    .unwrap();
    conn.close().await.unwrap();
    columns
}

#[tokio::test]
async fn a_version_42_catalog_upgrades_and_keeps_its_projects_with_no_template() {
    let fx = Fixture::new();
    let id = old_catalog(&fx.db).await;
    assert_eq!(recorded_version(&fx.db).await, 42);

    let catalog = Catalog::open(&fx.db).await.unwrap();
    let project = catalog.project(id).await.unwrap();
    assert_eq!((project.name.as_str(), project.revision), ("M 31 HOO", 3));
    assert_eq!(project.goal_template_id, None, "an earlier Project recorded no template");
    catalog.close().await.unwrap();
    assert_eq!((recorded_version(&fx.db).await, SCHEMA_VERSION), (43, 43));

    let fresh = Fixture::new();
    Catalog::open(&fresh.db).await.unwrap().close().await.unwrap();
    let upgraded = columns(&fx.db).await;
    assert_eq!(upgraded, columns(&fresh.db).await, "the columns a fresh catalog has");
    assert!(upgraded.iter().any(|(name, _, _)| name == "goal_template_id"));
}

#[tokio::test]
async fn a_catalog_recorded_above_this_version_is_refused_and_left_unchanged() {
    let fx = Fixture::new();
    old_catalog(&fx.db).await;
    let mut conn = raw(&fx.db).await;
    sqlx::query("UPDATE catalog_meta SET value = ?1 WHERE key = 'schema_version'")
        .bind(SCHEMA_VERSION + 1)
        .execute(&mut conn)
        .await
        .unwrap();
    conn.close().await.unwrap();

    let error = Catalog::open(&fx.db).await.err().expect("a newer catalog is refused");
    assert!(error.to_string().contains("unsupported catalog schema version"), "{error}");
    assert_eq!(recorded_version(&fx.db).await, SCHEMA_VERSION + 1);
    assert_eq!(columns(&fx.db).await.iter().filter(|(n, _, _)| n == "goal_template_id").count(), 0);
}

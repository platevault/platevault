// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The framing margins an import started with (spec 064 LIB-FR-24;
//! astro_plan-c3vln, schema version 40): a catalog at main's version 38
//! upgrades through 39 (held for #2413) to 40, takes the column, empty, with
//! the same columns a fresh catalog has, and an import it started reads back
//! with no recorded margins.
#![cfg(unix)]

mod support;

use std::path::Path;

use persistence_library::{Catalog, SCHEMA_VERSION};
use platevault_model::{FileIdentity, ImportState, PathSensitivity, VolumeIdentity};
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use sqlx::Connection;
use support::Fixture;
use uuid::Uuid;

async fn raw(db: &Path) -> SqliteConnection {
    SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(db)).await.unwrap()
}

async fn columns(db: &Path) -> Vec<(String, String, i64)> {
    let mut conn = raw(db).await;
    let columns = sqlx::query_as(
        "SELECT name, type, \"notnull\" FROM pragma_table_info('import_operations')",
    )
    .fetch_all(&mut conn)
    .await
    .unwrap();
    conn.close().await.unwrap();
    columns
}

#[tokio::test]
async fn a_version_38_catalog_keeps_its_started_import_without_margins() {
    let fx = Fixture::new();
    let options = SqliteConnectOptions::new().filename(&fx.db).create_if_missing(true);
    let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
    sqlx::raw_sql(include_str!("fixtures/catalog_v38.sql")).execute(&mut conn).await.unwrap();
    let identity = FileIdentity {
        volume: VolumeIdentity {
            filesystem: "ext4".into(),
            stable_id: None,
            file_ids_stable: false,
            case: PathSensitivity::Sensitive,
            normalization: PathSensitivity::Sensitive,
        },
        file_id: None,
    };
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO import_operations (id, source_id, source_path, source_identity, mode, \
         state, choices, split_override, revision, created_at, updated_at, settled_at) \
         VALUES (?1, NULL, ?2, ?3, 'copy', 'running', '[]', NULL, 2, 'x', 'x', NULL)",
    )
    .bind(id.to_string())
    .bind(b"\0/card".to_vec())
    .bind(serde_json::to_string(&identity).unwrap())
    .execute(&mut conn)
    .await
    .unwrap();
    conn.close().await.unwrap();

    let catalog = Catalog::open(&fx.db).await.unwrap();
    let record = catalog.import_record(id).await.unwrap();
    assert_eq!(record.state, ImportState::Running);
    assert_eq!(record.started_margins, None, "an earlier start recorded none");
    catalog.close().await.unwrap();

    let mut conn = raw(&fx.db).await;
    let version: i64 =
        sqlx::query_scalar("SELECT value FROM catalog_meta WHERE key = 'schema_version'")
            .fetch_one(&mut conn)
            .await
            .unwrap();
    conn.close().await.unwrap();
    assert_eq!((version, SCHEMA_VERSION), (40, 40));

    let fresh = Fixture::new();
    Catalog::open(&fresh.db).await.unwrap().close().await.unwrap();
    let upgraded = columns(&fx.db).await;
    assert!(upgraded.iter().any(|(name, _, _)| name == "started_margins"));
    assert_eq!(upgraded, columns(&fresh.db).await, "as a fresh one");
}

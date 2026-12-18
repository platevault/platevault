// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The framing margins an import started with (spec 064 LIB-FR-24;
//! astro_plan-c3vln, schema version 40): a catalog at version 38 upgrades
//! through #2413's 39 (corrections' source and confidence) to 40, and one at
//! 39 to 40. Each takes the column, empty, ends with the columns a fresh
//! catalog has, and an import it started reads back with no margins.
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

async fn columns(db: &Path, table: &str) -> Vec<(String, String, i64)> {
    let mut conn = raw(db).await;
    let columns =
        sqlx::query_as("SELECT name, type, \"notnull\" FROM pragma_table_info(?1) ORDER BY cid")
            .bind(table)
            .fetch_all(&mut conn)
            .await
            .unwrap();
    conn.close().await.unwrap();
    columns
}

#[tokio::test]
async fn a_version_38_catalog_upgrades_through_39_to_40() {
    upgrades_to_40(include_str!("fixtures/catalog_v38.sql")).await;
}

#[tokio::test]
async fn a_version_39_catalog_upgrades_to_40() {
    upgrades_to_40(include_str!("fixtures/catalog_v39.sql")).await;
}

/// A catalog from `ddl` at `db` with one running import; its id.
async fn old_catalog_with_a_running_import(db: &Path, ddl: &str) -> Uuid {
    let options = SqliteConnectOptions::new().filename(db).create_if_missing(true);
    let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(ddl.to_owned())).execute(&mut conn).await.unwrap();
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
    id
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

async fn upgrades_to_40(ddl: &str) {
    let fx = Fixture::new();
    let id = old_catalog_with_a_running_import(&fx.db, ddl).await;

    let catalog = Catalog::open(&fx.db).await.unwrap();
    let record = catalog.import_record(id).await.unwrap();
    assert_eq!(record.state, ImportState::Running);
    assert_eq!(record.started_margins, None, "an earlier start recorded none");
    catalog.close().await.unwrap();
    assert_eq!((recorded_version(&fx.db).await, SCHEMA_VERSION), (40, 40));

    let fresh = Fixture::new();
    Catalog::open(&fresh.db).await.unwrap().close().await.unwrap();
    let upgraded = columns(&fx.db, "import_operations").await;
    assert!(upgraded.iter().any(|(name, _, _)| name == "started_margins"));
    assert_eq!(upgraded, columns(&fresh.db, "import_operations").await, "as a fresh one");
    // #2413's version 39 columns are there too, as on a fresh catalog.
    let corrections = columns(&fx.db, "corrections").await;
    for name in ["source", "confidence"] {
        assert!(corrections.iter().any(|(column, _, _)| column == name), "{name}");
    }
    assert_eq!(corrections, columns(&fresh.db, "corrections").await);
}

// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The framing margins an import started with (spec 064 LIB-FR-24;
//! astro_plan-c3vln, schema version 41): a catalog at version 39 upgrades
//! through #2354's 40 (who changed a calibration pin) to 41, and one at 40
//! to 41. Each keeps its rows, takes the column, empty, ends with the columns
//! a fresh catalog has, and an import it started reads back with no margins.
#![cfg(unix)]

mod support;

use std::path::Path;

use persistence_library::{Catalog, SCHEMA_VERSION};
use platevault_model::{FileIdentity, ImportState, PathSensitivity, VolumeIdentity};
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use sqlx::Connection;
use support::Fixture;
use uuid::Uuid;

/// One calibration history row as version 40 saves it, with its actor.
const HISTORY_ROW: &str = "INSERT INTO session_calibration_history \
    (session_id, kind, before_pin, after_pin, actor, recorded_at) VALUES \
    ('00000000-0000-0000-0000-000000000001', 'dark', '\"unresolved\"', '\"pinned\"', 'user', \
    '2026-12-01T00:00:00Z')";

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
async fn a_version_39_catalog_upgrades_through_40_to_41() {
    let fx = Fixture::new();
    let id =
        old_catalog_with_a_running_import(&fx.db, include_str!("fixtures/catalog_v39.sql"), None)
            .await;
    upgrades_to_41(&fx.db, id).await;
}

#[tokio::test]
async fn a_version_40_catalog_upgrades_to_41() {
    let fx = Fixture::new();
    let ddl = include_str!("fixtures/catalog_v40.sql");
    let id = old_catalog_with_a_running_import(&fx.db, ddl, Some(HISTORY_ROW)).await;
    upgrades_to_41(&fx.db, id).await;
    let mut conn = raw(&fx.db).await;
    let kept: Vec<(String, String)> =
        sqlx::query_as("SELECT after_pin, actor FROM session_calibration_history")
            .fetch_all(&mut conn)
            .await
            .unwrap();
    conn.close().await.unwrap();
    assert_eq!(kept, [("\"pinned\"".to_owned(), "user".to_owned())], "version 40's row is kept");
}

/// A catalog from `ddl` at `db` with one running import and the `extra`
/// rows; the import's id.
async fn old_catalog_with_a_running_import(db: &Path, ddl: &str, extra: Option<&str>) -> Uuid {
    let options = SqliteConnectOptions::new().filename(db).create_if_missing(true);
    let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(ddl.to_owned())).execute(&mut conn).await.unwrap();
    if let Some(extra) = extra {
        sqlx::raw_sql(sqlx::AssertSqlSafe(extra.to_owned())).execute(&mut conn).await.unwrap();
    }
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

async fn upgrades_to_41(db: &Path, id: Uuid) {
    let catalog = Catalog::open(db).await.unwrap();
    let record = catalog.import_record(id).await.unwrap();
    // Opening recovers it: no worker of this process runs it, so it is
    // Interrupted and Retry is offered.
    assert_eq!(record.state, ImportState::Interrupted);
    assert_eq!(record.started_margins, None, "an earlier start recorded none");
    catalog.close().await.unwrap();
    assert_eq!((recorded_version(db).await, SCHEMA_VERSION), (42, 42));

    let fresh = Fixture::new();
    Catalog::open(&fresh.db).await.unwrap().close().await.unwrap();
    for table in ["import_operations", "session_calibration_history", "corrections"] {
        assert_eq!(columns(db, table).await, columns(&fresh.db, table).await, "{table}");
    }
    let upgraded = columns(db, "import_operations").await;
    assert!(upgraded.iter().any(|(name, _, _)| name == "started_margins"));
    // #2354's version 40 column is there too.
    let history = columns(db, "session_calibration_history").await;
    assert!(history.iter().any(|(name, _, _)| name == "actor"));
}

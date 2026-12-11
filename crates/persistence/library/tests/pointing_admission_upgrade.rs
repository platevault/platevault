// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Version 33 (D-W124, J28 S13): a version 32 catalog's admission trigger,
//! which also required an agreeing `OBJECT` alias, is replaced by the one that
//! admits a Suggested Target on qualified pointing alone.
#![cfg(unix)]

mod support;

use std::path::Path;

use persistence_library::{Catalog, SCHEMA_VERSION};
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use sqlx::Connection;
use support::Fixture;

async fn raw(db: &Path) -> SqliteConnection {
    SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(db)).await.unwrap()
}

/// The recorded version and the `project_sessions_admit_ready` trigger's SQL.
async fn version_and_trigger(db: &Path) -> (i64, String) {
    let mut conn = raw(db).await;
    let version = sqlx::query_scalar("SELECT value FROM catalog_meta WHERE key = 'schema_version'")
        .fetch_one(&mut conn)
        .await
        .unwrap();
    let trigger = sqlx::query_scalar(
        "SELECT sql FROM sqlite_master WHERE type = 'trigger' \
         AND name = 'project_sessions_admit_ready'",
    )
    .fetch_one(&mut conn)
    .await
    .unwrap();
    conn.close().await.unwrap();
    (version, trigger)
}

#[tokio::test]
async fn a_version_32_catalog_upgrades_to_the_pointing_only_admission_trigger() {
    let fx = Fixture::new();
    let options = SqliteConnectOptions::new().filename(&fx.db).create_if_missing(true);
    let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
    sqlx::raw_sql(include_str!("fixtures/catalog_v32.sql")).execute(&mut conn).await.unwrap();
    conn.close().await.unwrap();
    let (version, old) = version_and_trigger(&fx.db).await;
    assert_eq!(version, 32, "the fixture records its own version");
    assert!(old.contains("'alias'"), "version 32 required an agreeing alias: {old}");

    Catalog::open(&fx.db).await.unwrap().close().await.unwrap();
    let (version, upgraded) = version_and_trigger(&fx.db).await;
    assert_eq!((version, SCHEMA_VERSION), (33, 33));
    assert!(!upgraded.contains("'alias'"), "no alias requirement survives: {upgraded}");

    let fresh = Fixture::new();
    Catalog::open(&fresh.db).await.unwrap().close().await.unwrap();
    assert_eq!(version_and_trigger(&fresh.db).await.1, upgraded, "same as a fresh catalog");

    // A second open changes nothing.
    Catalog::open(&fx.db).await.unwrap().close().await.unwrap();
    assert_eq!(version_and_trigger(&fx.db).await, (33, upgraded));
}

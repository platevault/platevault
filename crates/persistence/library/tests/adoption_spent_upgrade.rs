// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Spent adoption reviews and the own-copy Trash record (spec 068 CAL-AC-09,
//! CAL-FR-07; astro_plan-5aeq0, schema version 38): a version 37 catalog
//! takes `adoption_reviews.spent_at` and `own_copy_trash_attempts` with the
//! shape a fresh catalog has. Version 37 recorded a source drift as an
//! ordinary `identity_conflict` failure, so only such a review is spent;
//! a review in flight, interrupted or failed writing its registration stays
//! resumable.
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

/// One open version 37 review, with an operation in `state` that recorded
/// `error` and finished at `finished`, or none.
async fn review(conn: &mut SqliteConnection, id: &str, operation: Option<(&str, Option<&str>)>) {
    sqlx::query(
        "INSERT INTO adoption_reviews (id, revision, state, source, classification, observed, \
         origin, destination_location_id, destination_path_key, created_at) \
         VALUES (?1, 1, 'open', '{}', '{}', '{}', '{}', 'location', x'006d', 't0')",
    )
    .bind(id)
    .execute(&mut *conn)
    .await
    .unwrap();
    let Some((state, error)) = operation else { return };
    let finished = (state != "running").then(|| format!("t-{id}"));
    sqlx::query(
        "INSERT INTO adoption_operations (id, review_id, state, phase, error, started_at, \
         finished_at) VALUES (?1, ?2, ?3, 'verified', ?4, 't0', ?5)",
    )
    .bind(format!("op-{id}"))
    .bind(id)
    .bind(state)
    .bind(error)
    .bind(finished)
    .execute(&mut *conn)
    .await
    .unwrap();
}

fn failure(code: &str) -> String {
    format!(r#"{{"code":"{code}","identity":null,"scope":null,"retry":"review"}}"#)
}

#[tokio::test]
async fn a_version_37_catalog_spends_only_its_drift_failed_reviews() {
    let fx = Fixture::new();
    let options =
        SqliteConnectOptions::new().filename(&fx.db).create_if_missing(true).foreign_keys(false);
    let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
    sqlx::raw_sql(include_str!("fixtures/catalog_v37.sql")).execute(&mut conn).await.unwrap();
    let drift = failure("identity_conflict");
    let write = failure("persistence_failure");
    review(&mut conn, "drifted", Some(("failed", Some(&drift)))).await;
    review(&mut conn, "write-failed", Some(("failed", Some(&write)))).await;
    review(&mut conn, "interrupted", Some(("interrupted", None))).await;
    review(&mut conn, "running", Some(("running", None))).await;
    review(&mut conn, "unconfirmed", None).await;
    conn.close().await.unwrap();

    let catalog = Catalog::open(&fx.db).await.unwrap();
    catalog.close().await.unwrap();

    let mut conn = raw(&fx.db).await;
    let version: i64 =
        sqlx::query_scalar("SELECT value FROM catalog_meta WHERE key = 'schema_version'")
            .fetch_one(&mut conn)
            .await
            .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    let spent: Vec<(String, Option<String>)> =
        sqlx::query_as("SELECT id, spent_at FROM adoption_reviews ORDER BY id")
            .fetch_all(&mut conn)
            .await
            .unwrap();
    assert_eq!(
        spent,
        [
            ("drifted".to_owned(), Some("t-drifted".to_owned())),
            ("interrupted".to_owned(), None),
            ("running".to_owned(), None),
            ("unconfirmed".to_owned(), None),
            ("write-failed".to_owned(), None),
        ]
    );
    let running: String =
        sqlx::query_scalar("SELECT state FROM adoption_operations WHERE id = 'op-running'")
            .fetch_one(&mut conn)
            .await
            .unwrap();
    assert_eq!(running, "interrupted", "an operation in flight resumes as interrupted");
    conn.close().await.unwrap();

    let fresh = Fixture::new();
    Catalog::open(&fresh.db).await.unwrap().close().await.unwrap();
    for table in ["adoption_reviews", "adoption_operations", "own_copy_trash_attempts"] {
        assert_eq!(columns(&fx.db, table).await, columns(&fresh.db, table).await, "{table}");
    }
}

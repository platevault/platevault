// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Version 40 (J11 S6): `session_calibration_history` records who changed a
//! pin. Every catalog from version 32 on opens at the current version, through
//! each version's own step, and a second open changes nothing. A history table
//! without the actor column (#2354 at 330d9a752, on a version 39 catalog) keeps
//! each saved row, marked "legacy".
#![cfg(unix)]

mod support;

use std::path::Path;

use persistence_library::{Catalog, SCHEMA_VERSION};
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use sqlx::Connection;
use support::Fixture;

/// Every version a catalog is upgraded from on the way to 40, each as that
/// version created it.
const FIXTURES: [(i64, &str); 8] = [
    (32, include_str!("fixtures/catalog_v32.sql")),
    (33, include_str!("fixtures/catalog_v33.sql")),
    (34, include_str!("fixtures/catalog_v34.sql")),
    (35, include_str!("fixtures/catalog_v35.sql")),
    (36, include_str!("fixtures/catalog_v36.sql")),
    (37, include_str!("fixtures/catalog_v37.sql")),
    (38, include_str!("fixtures/catalog_v38.sql")),
    (39, include_str!("fixtures/catalog_v39.sql")),
];

/// The fixture of version 39, the catalog the actor step upgrades.
const V39: &str = FIXTURES[7].1;

/// The history table and trigger as #2354 created them before the actor
/// column: additive DDL on a version 39 catalog, with one saved row.
const HISTORY_WITHOUT_ACTOR: &str = "
CREATE TABLE session_calibration_history (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('bias', 'dark', 'flat')),
    before_pin TEXT NOT NULL,
    after_pin TEXT NOT NULL,
    recorded_at TEXT NOT NULL
) STRICT;
CREATE TRIGGER session_calibration_kinds_history
AFTER UPDATE OF pin ON session_calibration_kinds
WHEN NEW.pin IS NOT OLD.pin
BEGIN
    INSERT INTO session_calibration_history (session_id, kind, before_pin, after_pin, recorded_at)
    VALUES (NEW.session_id, NEW.kind, OLD.pin, NEW.pin, NEW.decided_at);
END;
INSERT INTO session_calibration_history (session_id, kind, before_pin, after_pin, recorded_at)
VALUES ('00000000-0000-0000-0000-000000000001', 'dark', '\"unresolved\"', '\"pinned\"',
    '2026-12-01T00:00:00Z');
";

async fn raw(db: &Path) -> SqliteConnection {
    let options = SqliteConnectOptions::new().filename(db).create_if_missing(true);
    SqliteConnection::connect_with(&options).await.unwrap()
}

async fn create(db: &Path, ddl: &[&'static str]) {
    let mut conn = raw(db).await;
    for &sql in ddl {
        sqlx::raw_sql(sql).execute(&mut conn).await.unwrap();
    }
    conn.close().await.unwrap();
}

/// The recorded version, the history table's columns, its rows' actors and
/// the names of the history triggers.
async fn state(db: &Path) -> (i64, Vec<String>, Vec<String>, Vec<String>) {
    let mut conn = raw(db).await;
    let version = sqlx::query_scalar("SELECT value FROM catalog_meta WHERE key = 'schema_version'")
        .fetch_one(&mut conn)
        .await
        .unwrap();
    let columns: Vec<String> =
        sqlx::query_scalar("SELECT name FROM pragma_table_info('session_calibration_history')")
            .fetch_all(&mut conn)
            .await
            .unwrap();
    let actors = if columns.iter().any(|column: &String| column == "actor") {
        sqlx::query_scalar("SELECT actor FROM session_calibration_history ORDER BY sequence")
            .fetch_all(&mut conn)
            .await
            .unwrap()
    } else {
        Vec::new()
    };
    let triggers = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'trigger' \
         AND tbl_name = 'session_calibration_kinds' AND name LIKE '%history%' ORDER BY name",
    )
    .fetch_all(&mut conn)
    .await
    .unwrap();
    conn.close().await.unwrap();
    (version, columns, actors, triggers)
}

#[tokio::test]
async fn every_catalog_from_version_32_opens_at_the_current_version() {
    for (version, ddl) in FIXTURES {
        let fx = Fixture::new();
        create(&fx.db, &[ddl]).await;
        let catalog =
            Catalog::open(&fx.db).await.unwrap_or_else(|error| panic!("v{version}: {error}"));
        catalog.close().await.unwrap();
        let opened = state(&fx.db).await;
        assert_eq!(opened.0, SCHEMA_VERSION, "v{version} reaches the current version");
        assert!(opened.1.iter().any(|column| column == "actor"), "v{version}: {:?}", opened.1);
        assert_eq!(opened.3, ["session_calibration_kinds_history_actor"], "v{version}");
        Catalog::open(&fx.db).await.unwrap().close().await.unwrap();
        assert_eq!(state(&fx.db).await, opened, "v{version}: a second open changes nothing");
    }
}

#[tokio::test]
async fn a_history_without_the_actor_keeps_its_saved_row_as_legacy() {
    let fx = Fixture::new();
    create(&fx.db, &[V39, HISTORY_WITHOUT_ACTOR]).await;
    let before = state(&fx.db).await;
    assert_eq!(before.0, 39);
    assert!(!before.1.iter().any(|column| column == "actor"));

    Catalog::open(&fx.db).await.unwrap().close().await.unwrap();
    let (version, columns, actors, triggers) = state(&fx.db).await;
    assert_eq!(version, SCHEMA_VERSION);
    assert!(columns.iter().any(|column| column == "actor"));
    assert_eq!(actors, ["legacy"], "the saved row is kept, its actor never recorded");
    assert_eq!(triggers, ["session_calibration_kinds_history_actor"], "the old trigger is gone");
    Catalog::open(&fx.db).await.unwrap().close().await.unwrap();
    assert_eq!(state(&fx.db).await.2, ["legacy"]);
}

/// The history table as #2354 created it at fe58c0c97: the actor column with
/// the check that predates "unknown", one saved "user" row.
const HISTORY_WITH_NARROW_ACTOR: &str = "
CREATE TABLE session_calibration_history (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('bias', 'dark', 'flat')),
    before_pin TEXT NOT NULL,
    after_pin TEXT NOT NULL,
    actor TEXT NOT NULL CHECK (actor IN ('user', 'system')),
    recorded_at TEXT NOT NULL
) STRICT;
CREATE INDEX session_calibration_history_session
    ON session_calibration_history (session_id, sequence);
CREATE TRIGGER session_calibration_history_kept
BEFORE UPDATE ON session_calibration_history
BEGIN SELECT RAISE(ABORT, 'calibration history is never rewritten'); END;
INSERT INTO session_calibration_history
    (session_id, kind, before_pin, after_pin, actor, recorded_at)
VALUES ('00000000-0000-0000-0000-000000000001', 'dark', '\"unresolved\"', '\"pinned\"',
    'user', '2026-12-01T00:00:00Z');
";

#[tokio::test]
async fn a_history_with_the_narrow_actor_check_takes_a_direct_pin_change() {
    let fx = Fixture::new();
    create(&fx.db, &[V39, HISTORY_WITH_NARROW_ACTOR]).await;
    Catalog::open(&fx.db).await.unwrap().close().await.unwrap();

    let mut conn = raw(&fx.db).await;
    sqlx::raw_sql("PRAGMA foreign_keys = OFF").execute(&mut conn).await.unwrap();
    let session = "00000000-0000-0000-0000-000000000002";
    sqlx::query(
        "INSERT INTO session_calibration (session_id, generation, matching_pending, updated_at) \
         VALUES (?1, 1, 0, '2026-12-02T00:00:00Z')",
    )
    .bind(session)
    .execute(&mut conn)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE session_calibration_kinds SET state = 'declined', \
         pin = '{\"state\":\"declined\",\"origin\":\"user\"}' \
         WHERE session_id = ?1 AND kind = 'dark'",
    )
    .bind(session)
    .execute(&mut conn)
    .await
    .unwrap();
    let rows: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT sequence, session_id, actor FROM session_calibration_history ORDER BY sequence",
    )
    .fetch_all(&mut conn)
    .await
    .unwrap();
    conn.close().await.unwrap();
    assert_eq!(
        rows,
        [
            (1, "00000000-0000-0000-0000-000000000001".to_string(), "user".to_string()),
            (2, session.to_string(), "unknown".to_string()),
        ],
        "the saved row is unchanged and the direct change adds one unknown row"
    );
}

#[tokio::test]
async fn a_deleted_highest_history_row_keeps_its_number_issued() {
    let fx = Fixture::new();
    create(&fx.db, &[V39, HISTORY_WITH_NARROW_ACTOR]).await;
    let mut conn = raw(&fx.db).await;
    sqlx::raw_sql(
        "INSERT INTO session_calibration_history \
         (session_id, kind, before_pin, after_pin, actor, recorded_at) \
         VALUES ('00000000-0000-0000-0000-000000000001', 'dark', 'a', 'b', 'user', 'x'); \
         DELETE FROM session_calibration_history WHERE sequence = 2;",
    )
    .execute(&mut conn)
    .await
    .unwrap();
    conn.close().await.unwrap();
    Catalog::open(&fx.db).await.unwrap().close().await.unwrap();

    let mut conn = raw(&fx.db).await;
    sqlx::raw_sql("PRAGMA foreign_keys = OFF").execute(&mut conn).await.unwrap();
    sqlx::raw_sql(
        "INSERT INTO session_calibration (session_id, generation, matching_pending, updated_at) \
         VALUES ('00000000-0000-0000-0000-000000000002', 1, 0, 'x'); \
         UPDATE session_calibration_kinds SET state = 'declined', \
         pin = '{\"state\":\"declined\",\"origin\":\"user\"}' \
         WHERE session_id = '00000000-0000-0000-0000-000000000002' AND kind = 'dark'",
    )
    .execute(&mut conn)
    .await
    .unwrap();
    let newest: i64 = sqlx::query_scalar("SELECT MAX(sequence) FROM session_calibration_history")
        .fetch_one(&mut conn)
        .await
        .unwrap();
    conn.close().await.unwrap();
    assert!(newest > 2, "the new row takes a number above the deleted 2, got {newest}");
}

// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Invariants for the pre-1.0 database reset.
//!
//! The schema is the 0001 baseline plus additive migrations. Version 1 shipped
//! in the public v0.7.0 release candidates, so 0001 is frozen and later changes
//! are new numbered files (see `docs/development/database-baseline-and-migrations.md`).
//! These tests verify the database the full migration set produces.

use std::collections::HashSet;

use persistence_core::Database;

async fn migrated() -> Database {
    let db = Database::in_memory().await.expect("in-memory database");
    db.migrate().await.expect("baseline applies cleanly");
    db
}

async fn count(pool: &sqlx::SqlitePool, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(pool).await.expect("scalar query")
}

async fn table_count(pool: &sqlx::SqlitePool, table: &str) -> i64 {
    match table {
        "calibration_tolerances" => {
            count(pool, "SELECT COUNT(*) FROM calibration_tolerances").await
        }
        "cleanup_policy" => count(pool, "SELECT COUNT(*) FROM cleanup_policy").await,
        "filters" => count(pool, "SELECT COUNT(*) FROM filters").await,
        "ingestion_settings" => count(pool, "SELECT COUNT(*) FROM ingestion_settings").await,
        "protection_defaults" => count(pool, "SELECT COUNT(*) FROM protection_defaults").await,
        "resolver_settings" => count(pool, "SELECT COUNT(*) FROM resolver_settings").await,
        "source_view_config" => count(pool, "SELECT COUNT(*) FROM source_view_config").await,
        "onboarding_state" => count(pool, "SELECT COUNT(*) FROM onboarding_state").await,
        "onboarding_flags" => count(pool, "SELECT COUNT(*) FROM onboarding_flags").await,
        _ => unreachable!("unlisted baseline table"),
    }
}

#[tokio::test]
async fn baseline_schema_and_seed_match_oracle_counts() {
    let db = migrated().await;
    let pool = db.pool();

    // Oracle excludes SQLite internals and _sqlx_migrations: 309 application
    // tables, indexes, and views come from 0001, and 0002 adds 4 tables and
    // 4 unique indexes for the relation evidence envelope, and 0003 adds the
    // manual relation review, proposal session evidence, proposal donor
    // revision and rotation bound tables.
    // (The rtree virtual table for frame footprints contributes 4 entries: the
    // virtual table itself plus 3 shadow tables created automatically.)
    assert_eq!(
        count(
            pool,
            "SELECT COUNT(*) FROM sqlite_master WHERE type IN ('table','index','view') \
             AND name NOT LIKE 'sqlite_%' AND name != '_sqlx_migrations'",
        )
        .await,
        321
    );

    for (table, expected) in [
        ("calibration_tolerances", 1),
        ("cleanup_policy", 15),
        ("filters", 11),
        ("ingestion_settings", 1),
        ("protection_defaults", 3),
        ("resolver_settings", 1),
        ("source_view_config", 1),
        ("onboarding_state", 0),
        ("onboarding_flags", 0),
    ] {
        assert_eq!(table_count(pool, table).await, expected, "seed row count for {table}");
    }
}

#[tokio::test]
async fn baseline_foreign_keys_are_clean() {
    let db = migrated().await;
    let violations: Vec<(String, i64, String, i64)> =
        sqlx::query_as("PRAGMA foreign_key_check").fetch_all(db.pool()).await.unwrap();
    assert!(violations.is_empty(), "foreign_key_check: {violations:?}");
}

#[tokio::test]
async fn representative_repository_queries_cover_seeded_and_empty_surfaces() {
    let db = migrated().await;
    let pool = db.pool();

    let filters: Vec<(String, String, String, i64)> =
        sqlx::query_as("SELECT id, name, category, auto_detected FROM filters ORDER BY name ASC")
            .fetch_all(pool)
            .await
            .unwrap();
    assert_eq!(filters.len(), 11);
    assert_eq!(filters.first().map(|row| row.1.as_str()), Some("B"));

    let settings: Vec<(String, String)> =
        sqlx::query_as("SELECT key, value FROM settings ORDER BY key ASC")
            .fetch_all(pool)
            .await
            .unwrap();
    assert_eq!(settings, [] as [(String, String); 0]);
    assert_eq!(count(pool, "SELECT COUNT(*) FROM library_root").await, 0);
    assert_eq!(count(pool, "SELECT COUNT(*) FROM calibration_master_view").await, 0);
    assert_eq!(count(pool, "SELECT COALESCE(MAX(number), 0) FROM plans").await, 0);
    assert_eq!(count(pool, "SELECT COUNT(*) FROM onboarding_state").await, 0);
    assert_eq!(count(pool, "SELECT COUNT(*) FROM onboarding_flags").await, 0);
    assert_eq!(count(pool, "SELECT COUNT(*) FROM projects").await, 0);
    assert_eq!(count(pool, "SELECT COUNT(*) FROM inbox_items").await, 0);
}

#[test]
fn migration_set_starts_at_baseline_with_unique_versions() {
    let mut migrations = Database::migrator().iter();
    let first = migrations.next().expect("baseline migration is embedded");
    assert_eq!(first.version, 1);
    assert_eq!(first.description, "initial schema");

    let mut versions = HashSet::new();
    for migration in migrations {
        assert!(migration.version >= 2, "no migration shares version 1 with the baseline");
        assert!(
            versions.insert(migration.version),
            "duplicate migration version {}",
            migration.version
        );
    }
}

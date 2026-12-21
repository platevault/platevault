// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Shared in-process test fixtures for persistence repository unit tests.
//!
//! Public so sub-crates can use `setup_db` in their own tests.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::SqlitePool;
use tokio::sync::OnceCell;

use crate::{production_options, Database};

/// Path of the migrated template database, built once per machine and schema.
static SCHEMA_TEMPLATE: OnceCell<PathBuf> = OnceCell::const_new();

/// A file-backed [`Database`] with all migrations applied, ready for a single
/// repository unit test.
///
/// Running the embedded migrations costs about 100 ms in a debug build, which
/// dwarfs most tests. The migrations therefore run once per schema, into a
/// template file in the temp directory that every test process shares. Each
/// call copies that file into a directory of its own, so tests stay isolated.
/// The directory is deleted when the last clone of the pool is dropped.
/// The tests at the end of this file pin that a copy equals a freshly migrated database.
///
/// # Panics
///
/// Panics if the template cannot be built or copied, or the pool cannot open.
pub async fn setup_db() -> Database {
    let template = SCHEMA_TEMPLATE
        .get_or_init(|| async { build_schema_template().await.expect("schema template") })
        .await;
    let scratch = Arc::new(tempfile::tempdir().expect("scratch directory"));
    let path = scratch.path().join("test.sqlite");
    std::fs::copy(template, &path).expect("copy schema template");
    let pool = SqlitePoolOptions::new()
        .max_connections(8)
        // Holds the directory for the pool's lifetime; the closure drops with the pool.
        .after_connect(move |_connection, _meta| {
            let _keep_alive = &scratch;
            Box::pin(async { Ok(()) })
        })
        .connect_with(production_options(SqliteConnectOptions::new().filename(&path)))
        .await
        .expect("open copied template");
    Database { pool }
}

/// A migrated database file for the embedded migration set, built if absent.
///
/// The file name carries the migrations' checksums, so editing the baseline
/// selects a new file. Concurrent processes each build into a name of their own
/// and rename into place; the rename is atomic, so a reader never sees a
/// half-built template.
async fn build_schema_template() -> Result<PathBuf, Box<dyn std::error::Error>> {
    let mut fingerprint = String::new();
    for migration in Database::migrator().iter() {
        write!(fingerprint, "{}-", migration.version)?;
        for byte in migration.checksum.iter().take(8) {
            write!(fingerprint, "{byte:02x}")?;
        }
        fingerprint.push('_');
    }
    let directory = std::env::temp_dir().join("platevault-schema-templates");
    std::fs::create_dir_all(&directory)?;
    let template = directory.join(format!("{fingerprint}.sqlite"));
    if template.is_file() {
        return Ok(template);
    }

    let building = directory.join(format!("{fingerprint}.{}.building", uuid::Uuid::new_v4()));
    let options =
        production_options(SqliteConnectOptions::new().filename(&building)).create_if_missing(true);
    let pool = SqlitePoolOptions::new().max_connections(1).connect_with(options).await?;
    let database = Database { pool };
    database.migrate().await?;
    // Fold the WAL into the main file and close, so the file alone is the database.
    sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)").execute(database.pool()).await?;
    database.pool().close().await;
    drop_sidecars(&building);
    std::fs::rename(&building, &template)?;
    Ok(template)
}

fn drop_sidecars(database: &Path) {
    for suffix in ["-wal", "-shm"] {
        let mut sidecar = database.as_os_str().to_owned();
        sidecar.push(suffix);
        // Absent after a clean close; ignoring a failed removal leaves a stray file only.
        let _ = std::fs::remove_file(sidecar);
    }
}

/// Insert a minimal `canonical_target` row sufficient to satisfy FK constraints.
///
/// # Panics
///
/// Panics on SQL failure.
pub async fn insert_target(pool: &SqlitePool, id: &str) {
    sqlx::query(
        "INSERT INTO canonical_target
         (id, simbad_oid, primary_designation, object_type, ra_deg, dec_deg, source, resolved_at)
         VALUES (?, NULL, 'Test Target', 'galaxy', 10.0, 20.0, 'seed', '2026-01-01T00:00:00Z')",
    )
    .bind(id)
    .execute(pool)
    .await
    .expect("insert_target failed");
}

/// Insert a minimal `projects` row sufficient to satisfy FK constraints.
///
/// # Panics
///
/// Panics on SQL failure.
pub async fn insert_project(pool: &SqlitePool, id: &str) {
    sqlx::query(
        "INSERT INTO projects \
         (id, name, tool, lifecycle, path, notes, channel_drift, created_at, updated_at) \
         VALUES (?,?,?,?,?,?,?,?,?)",
    )
    .bind(id)
    .bind(format!("Project {id}"))
    .bind("PixInsight")
    .bind("ready")
    .bind(format!("projects/{id}"))
    .bind::<Option<String>>(None)
    .bind(false)
    .bind("2026-01-01T00:00:00Z")
    .bind("2026-01-01T00:00:00Z")
    .execute(pool)
    .await
    .expect("insert_project failed");
}

#[cfg(test)]
mod tests {
    use super::setup_db;
    use crate::Database;

    /// `(type, name, table, sql)` of every schema object, in a fixed order.
    async fn schema(database: &Database) -> Vec<(String, String, String, Option<String>)> {
        sqlx::query_as("SELECT type, name, tbl_name, sql FROM sqlite_master ORDER BY type, name")
            .fetch_all(database.pool())
            .await
            .expect("read schema")
    }

    /// `setup_db` hands out a copy of a template instead of migrating. This pins
    /// the copy to what the migrations produce: same schema, same migration
    /// record, same seed row counts, same connection settings.
    #[tokio::test]
    async fn setup_db_matches_a_freshly_migrated_database() {
        let copied = setup_db().await;
        let migrated = Database::in_memory().await.expect("in-memory database");
        migrated.migrate().await.expect("migrations apply to a fresh database");

        let migrated_schema = schema(&migrated).await;
        assert_eq!(schema(&copied).await, migrated_schema);

        let record = "SELECT version, description, checksum, success FROM _sqlx_migrations \
                      ORDER BY version";
        let copied_record: Vec<(i64, String, Vec<u8>, bool)> =
            sqlx::query_as(record).fetch_all(copied.pool()).await.expect("copied record");
        let migrated_record: Vec<(i64, String, Vec<u8>, bool)> =
            sqlx::query_as(record).fetch_all(migrated.pool()).await.expect("migrated record");
        assert_ne!(copied_record.len(), 0, "the migration record is empty");
        assert_eq!(copied_record, migrated_record);

        for (kind, table, _, _) in &migrated_schema {
            if kind != "table" || table.contains("_rtree") || table.starts_with("sqlite_") {
                continue;
            }
            let sql = format!("SELECT COUNT(*) FROM \"{table}\"");
            let from_copy: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(sql.clone()))
                .fetch_one(copied.pool())
                .await
                .expect("count copy");
            let from_migration: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
                .fetch_one(migrated.pool())
                .await
                .expect("count migrated");
            assert_eq!(from_copy, from_migration, "rows in {table}");
        }

        let foreign_keys: i64 = sqlx::query_scalar("PRAGMA foreign_keys")
            .fetch_one(copied.pool())
            .await
            .expect("foreign_keys");
        assert_eq!(foreign_keys, 1);
    }

    /// Two databases from `setup_db` share nothing.
    #[tokio::test]
    async fn setup_db_copies_do_not_share_rows() {
        let (first, second) = (setup_db().await, setup_db().await);
        sqlx::query(
            "INSERT INTO settings (key, value, updated_at) \
             VALUES ('isolated', '\"yes\"', '2026-01-01T00:00:00Z')",
        )
        .execute(first.pool())
        .await
        .expect("insert into first");
        let in_second: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM settings WHERE key = 'isolated'")
                .fetch_one(second.pool())
                .await
                .expect("count second");
        assert_eq!(in_second, 0);
    }
}

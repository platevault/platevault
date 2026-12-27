// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Catalog connection, schema install, writer settings and crash recovery.

#[allow(clippy::wildcard_imports)]
use super::*;

#[cfg(target_os = "macos")]
pub fn durable(options: SqliteConnectOptions) -> SqliteConnectOptions {
    options.pragma("fullfsync", "ON").pragma("checkpoint_fullfsync", "ON")
}

#[cfg(not(target_os = "macos"))]
pub fn durable(options: SqliteConnectOptions) -> SqliteConnectOptions {
    options
}

/// Connect the single writer and refuse it unless WAL, FULL synchronous, foreign
/// keys and (on macOS) fullfsync are in effect.
pub async fn connect_writer(options: &SqliteConnectOptions) -> Result<SqliteConnection> {
    let mut writer = SqliteConnection::connect_with(options).await?;
    read_settings(&mut writer).await?.require_durable()?;
    Ok(writer)
}

pub async fn read_settings(conn: &mut SqliteConnection) -> Result<WriterSettings> {
    let journal_mode: String =
        sqlx::query_scalar("PRAGMA journal_mode").fetch_one(&mut *conn).await?;
    let synchronous: i64 = sqlx::query_scalar("PRAGMA synchronous").fetch_one(&mut *conn).await?;
    let foreign_keys: i64 = sqlx::query_scalar("PRAGMA foreign_keys").fetch_one(&mut *conn).await?;
    let fullfsync: i64 = sqlx::query_scalar("PRAGMA fullfsync").fetch_one(&mut *conn).await?;
    let checkpoint_fullfsync: i64 =
        sqlx::query_scalar("PRAGMA checkpoint_fullfsync").fetch_one(&mut *conn).await?;
    Ok(WriterSettings {
        journal_mode: journal_mode.to_ascii_lowercase(),
        synchronous,
        foreign_keys: foreign_keys == 1,
        fullfsync: fullfsync == 1,
        checkpoint_fullfsync: checkpoint_fullfsync == 1,
    })
}

pub async fn install_schema(conn: &mut SqliteConnection) -> Result<()> {
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
    )
    .fetch_all(&mut *conn)
    .await?;
    if !tables.is_empty() && !tables.iter().any(|name| name == "catalog_meta") {
        return Err(LibraryError::InvalidInput(
            "database is not a clean library catalog; legacy import is not supported".into(),
        ));
    }
    let mut txn = conn.begin_with("BEGIN IMMEDIATE").await?;
    // An older catalog is refused before any DDL of this version touches it,
    // and so is a nonempty one with no recorded version: it is damaged, and
    // this version's DDL would stamp it current without its columns.
    let fresh = tables.is_empty();
    if !fresh {
        let recorded: Option<i64> =
            sqlx::query_scalar("SELECT value FROM catalog_meta WHERE key = 'schema_version'")
                .fetch_optional(&mut *txn)
                .await?;
        match recorded {
            None => {
                return Err(LibraryError::InvalidInput("catalog has no schema version".into()));
            }
            Some(version) if version != SCHEMA_VERSION => {
                return Err(LibraryError::InvalidInput(format!(
                    "unsupported catalog schema version {version}: PlateVault is pre-release \
                     and does not upgrade catalogs, so delete this catalog file (and its -wal \
                     and -shm files) to start a new one"
                )));
            }
            Some(_) => {}
        }
    }
    sqlx::raw_sql(SCHEMA).execute(&mut *txn).await?;
    if !fresh {
        retire_results_locations(&mut txn).await?;
    }
    if fresh {
        plan_criteria::seed_library(&mut txn, None).await?;
    }
    let version: i64 =
        sqlx::query_scalar("SELECT value FROM catalog_meta WHERE key = 'schema_version'")
            .fetch_one(&mut *txn)
            .await?;
    if version != SCHEMA_VERSION {
        return Err(LibraryError::InvalidInput(format!(
            "unsupported catalog schema version {version}"
        )));
    }
    txn.commit().await?;
    Ok(())
}

/// LIB-FR-32: the Results role is dropped, so a location stored with role
/// `results` is retired once, at open. Catalog-only: no file is read or
/// changed, and the stored role text stays for [`location_from_row`] to decode.
/// Idempotent: a retired row no longer matches.
async fn retire_results_locations(conn: &mut SqliteConnection) -> Result<()> {
    crate::retired_results::record_notices(conn, LEGACY_RESULTS_ROLE).await?;
    sqlx::query(
        "UPDATE locations SET lifecycle = 'retired', decision_revision = decision_revision + 1 \
         WHERE role = ?1 AND lifecycle = 'active'",
    )
    .bind(LEGACY_RESULTS_ROLE)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub async fn recover_interrupted(conn: &mut SqliteConnection) -> Result<Vec<Uuid>> {
    let mut txn = conn.begin_with("BEGIN IMMEDIATE").await?;
    let ids: Vec<String> =
        sqlx::query_scalar("SELECT id FROM scan_operations WHERE state = 'running'")
            .fetch_all(&mut *txn)
            .await?;
    for id in ids {
        let op = load_operation_row(&mut txn, parse_uuid(&id)?).await?;
        let location = load_location(&mut txn, op.location_id).await?;
        let reason = "interrupted before completion; rescan before absence reconciliation";
        add_issue(
            &mut txn,
            op.id,
            &op.scope,
            reason,
            location.availability,
            ScanIssueKind::Interrupted,
        )
        .await?;
        let mut incomplete = op.incomplete.clone();
        push_unique(&mut incomplete, op.scope.clone());
        finalize_operation(&mut txn, op.id, ScanState::Partial, &op.progress, &[], &incomplete)
            .await?;
    }
    calibration::recover_adoptions(&mut txn).await?;
    let imports = import::recover_imports(&mut txn).await?;
    txn.commit().await?;
    Ok(imports)
}

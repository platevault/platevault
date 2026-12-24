// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The library-wide duplicate scan (LIB-AC-43, LIB-FR-22, D-W164).
//!
//! After a registered location finishes indexing, or an Import completes, the
//! library hashes every unhashed frame in registered locations that shares its
//! size and capture start with another live frame there, two in one location
//! included, so Sessions › Duplicates counts by digest. It reads files only and
//! binds each digest to the observation it was taken from; it moves, renames
//! and writes no file. Copies outside registered locations are never read.
//! Each scan is one Activity row, with what it found once settled.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use platevault_model::{
    ActivityOperation, DuplicateScanOutcome, DuplicateScanState, DuplicateScanTrigger, LibraryError,
};
use sqlx::sqlite::{SqliteConnection, SqliteRow};
use sqlx::{Connection, Row};
use uuid::Uuid;

use super::verification::bind_digests;
use super::{from_text, now, parse_uuid, to_text, Catalog, Result, SourceProbe};

/// The unhashed, Available frames of Active locations that share a size and a
/// known capture start with another live copy in an Active location.
/// shortcut: size and capture start pick the candidates, as the in-scan pass
/// does; frames with no capture time are never read; widen when a camera
/// records none.
const CANDIDATES: &str = "WITH c AS ( \
         SELECT a.id, a.size_bytes, a.capture_start, a.content_sha256, a.availability \
         FROM live_assets a JOIN locations l ON l.id = a.location_id \
         WHERE l.lifecycle = 'active' AND instr(a.capture_start, ':') > 0 \
           AND a.availability NOT IN ('missing', 'retired') \
     ), k AS ( \
         SELECT size_bytes, capture_start FROM c \
         GROUP BY size_bytes, capture_start HAVING COUNT(*) > 1 \
     ) \
     SELECT c.id FROM c JOIN k USING (size_bytes, capture_start) \
     WHERE c.content_sha256 IS NULL AND c.availability = 'available' ORDER BY c.id";

/// The copies beyond one per content, and their bytes, as the Duplicates
/// issue counts them (`storage_overview::DUPLICATE_COPIES`).
const EXTRA_COPIES: &str = "WITH copies AS ( \
         SELECT a.content_sha256, a.size_bytes \
         FROM live_assets a JOIN locations l ON l.id = a.location_id \
         WHERE l.lifecycle = 'active' AND a.content_sha256 IS NOT NULL \
           AND a.availability NOT IN ('missing', 'retired') \
     ), g AS ( \
         SELECT COUNT(*) - 1 AS extra, MAX(size_bytes) AS size FROM copies \
         GROUP BY content_sha256 HAVING COUNT(*) > 1 \
     ) \
     SELECT COALESCE(SUM(extra), 0) AS copies, COALESCE(SUM(extra * size), 0) AS bytes FROM g";

impl Catalog {
    /// Record a running duplicate scan and return its id.
    ///
    /// # Errors
    /// `PersistenceFailure` when the row cannot be written.
    pub async fn begin_duplicate_scan(&self, trigger: DuplicateScanTrigger) -> Result<Uuid> {
        let id = Uuid::new_v4();
        let started_at = now()?;
        write_txn!(self, |conn| {
            sqlx::query(
                "INSERT INTO duplicate_scans (id, trigger, state, started_at) \
                 VALUES (?1, ?2, 'running', ?3)",
            )
            .bind(id.to_string())
            .bind(to_text(&trigger)?)
            .bind(&started_at)
            .execute(&mut *conn)
            .await?;
        });
        Ok(id)
    }

    /// The frames the running scan `id` sets out to hash; their count goes
    /// into its row.
    ///
    /// # Errors
    /// `InvalidInput` when the scan is not running; `PersistenceFailure` otherwise.
    pub async fn duplicate_scan_work(&self, id: Uuid) -> Result<Vec<Uuid>> {
        let work = write_txn!(self, |conn| {
            require_running(conn, id).await?;
            let ids: Vec<String> = sqlx::query_scalar(CANDIDATES).fetch_all(&mut *conn).await?;
            let ids = ids.iter().map(|id| parse_uuid(id)).collect::<Result<Vec<_>>>()?;
            sqlx::query("UPDATE duplicate_scans SET candidates = ?1 WHERE id = ?2")
                .bind(i64::try_from(ids.len()).unwrap_or(i64::MAX))
                .bind(id.to_string())
                .execute(&mut *conn)
                .await?;
            ids
        });
        Ok(work)
    }

    /// Hash these candidates read-only and bind each digest to the observation
    /// it was taken from, counting the bound ones in the scan's row. A frame
    /// that cannot be read stays unhashed.
    ///
    /// # Errors
    /// `InvalidInput` when the scan is not running; `PersistenceFailure` otherwise.
    pub async fn hash_duplicate_candidates<P: SourceProbe>(
        &self,
        id: Uuid,
        assets: &[Uuid],
        probe: P,
    ) -> Result<()> {
        let (_, hashed) =
            self.hash_unbound(assets, probe, Arc::new(AtomicBool::new(false))).await?;
        write_txn!(self, |conn| {
            require_running(conn, id).await?;
            let bound = bind_digests(conn, &hashed).await?;
            sqlx::query("UPDATE duplicate_scans SET verified = verified + ?1 WHERE id = ?2")
                .bind(i64::try_from(bound).unwrap_or(i64::MAX))
                .bind(id.to_string())
                .execute(&mut *conn)
                .await?;
        });
        Ok(())
    }

    /// Settle the running scan `id` with what the registered locations now
    /// hold more than once: Completed when every candidate was hashed, else
    /// Partial.
    ///
    /// # Errors
    /// `InvalidInput` when the scan is not running; `PersistenceFailure` otherwise.
    pub async fn finish_duplicate_scan(&self, id: Uuid) -> Result<ActivityOperation> {
        let settled_at = now()?;
        let row = write_txn!(self, |conn| {
            require_running(conn, id).await?;
            let found = sqlx::query(EXTRA_COPIES).fetch_one(&mut *conn).await?;
            sqlx::query(
                "UPDATE duplicate_scans SET state = CASE WHEN verified < candidates \
                 THEN 'partial' ELSE 'completed' END, copies = ?1, bytes = ?2, settled_at = ?3 \
                 WHERE id = ?4",
            )
            .bind(found.try_get::<i64, _>("copies")?)
            .bind(found.try_get::<i64, _>("bytes")?)
            .bind(&settled_at)
            .bind(id.to_string())
            .execute(&mut *conn)
            .await?;
            load_rows(conn, &[id]).await?
        });
        row.into_iter().next().ok_or_else(|| missing(id))
    }

    /// Settle the running scan `id` as Failed; a settled one is left alone.
    ///
    /// # Errors
    /// `PersistenceFailure` when the row cannot be written.
    pub async fn fail_duplicate_scan(&self, id: Uuid) -> Result<()> {
        let settled_at = now()?;
        write_txn!(self, |conn| {
            sqlx::query(
                "UPDATE duplicate_scans SET state = 'failed', settled_at = ?1 \
                 WHERE id = ?2 AND state = 'running'",
            )
            .bind(&settled_at)
            .bind(id.to_string())
            .execute(&mut *conn)
            .await?;
        });
        Ok(())
    }
}

fn missing(id: Uuid) -> LibraryError {
    LibraryError::NotFound(format!("duplicate scan {id}"))
}

async fn require_running(conn: &mut SqliteConnection, id: Uuid) -> Result<()> {
    let state: Option<String> =
        sqlx::query_scalar("SELECT state FROM duplicate_scans WHERE id = ?1")
            .bind(id.to_string())
            .fetch_optional(&mut *conn)
            .await?;
    match state.as_deref() {
        None => Err(missing(id)),
        Some("running") => Ok(()),
        Some(_) => Err(LibraryError::InvalidInput(format!("duplicate scan {id} has settled"))),
    }
}

/// A restart settles every scan it finds still running as Interrupted, at the
/// time it noticed.
pub async fn recover_interrupted(conn: &mut SqliteConnection) -> Result<()> {
    let mut txn = conn.begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query(
        "UPDATE duplicate_scans SET state = 'interrupted', settled_at = ?1 WHERE state = 'running'",
    )
    .bind(now()?)
    .execute(&mut *txn)
    .await?;
    txn.commit().await?;
    Ok(())
}

/// The Activity rows of these scans.
pub async fn load_rows(
    conn: &mut SqliteConnection,
    ids: &[Uuid],
) -> Result<Vec<ActivityOperation>> {
    let list = serde_json::to_string(&ids.iter().map(Uuid::to_string).collect::<Vec<_>>())
        .map_err(|error| LibraryError::PersistenceFailure(error.to_string()))?;
    let rows = sqlx::query(
        "SELECT id, state, candidates, verified, copies, bytes, started_at, settled_at \
         FROM duplicate_scans WHERE id IN (SELECT value FROM json_each(?1))",
    )
    .bind(list)
    .fetch_all(&mut *conn)
    .await?;
    rows.iter().map(activity_row).collect()
}

fn activity_row(row: &SqliteRow) -> Result<ActivityOperation> {
    let count = |column: &str| -> Result<u64> {
        let value: i64 = row.try_get(column)?;
        u64::try_from(value).map_err(|_| {
            LibraryError::PersistenceFailure(format!("corrupt duplicate-scan {column} {value}"))
        })
    };
    let state: DuplicateScanState = from_text(&row.try_get::<String, _>("state")?)?;
    let found = match row.try_get::<Option<i64>, _>("copies")? {
        Some(_) => Some(DuplicateScanOutcome { copies: count("copies")?, bytes: count("bytes")? }),
        None => None,
    };
    Ok(ActivityOperation::from_duplicate_scan(
        parse_uuid(&row.try_get::<String, _>("id")?)?,
        state,
        count("candidates")?,
        count("verified")?,
        found,
        row.try_get("started_at")?,
        row.try_get("settled_at")?,
    ))
}

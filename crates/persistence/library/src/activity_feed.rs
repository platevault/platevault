// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! One ordered Activity feed over every durable operation kind, and the
//! durable record of refusals and failed saves (astro-plan-frbco,
//! astro-plan-wre19.24).
//!
//! The whole page is read in one read transaction, so a commit between the
//! per-kind reads cannot give a row that never existed or show a transfer
//! twice. Each source keeps its own durable outcome; the feed only maps it into
//! the shared vocabulary and orders it.

use std::cmp::Reverse;

use platevault_model::{
    ActivityKind, ActivityOperation, ActivityRecordInput, ActivityRecordKind, ActivityRetry,
    ActivitySubject, CountedState, LandCounts, LibraryError, RunState,
};
use sqlx::sqlite::{SqliteConnection, SqliteRow};
use sqlx::{Connection, Row};
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;
use uuid::Uuid;

use super::{from_text, now, parse_uuid, read_activity_page, Catalog, Result, MAX_PAGE};

impl Catalog {
    /// Durable Activity, newest first: scans, measurement runs, Imports and
    /// transfers, refusals and failed saves, in one snapshot. A location filter
    /// lists that location's scans only: the other kinds have no one location.
    /// A reviewed transfer and a previewed Import are not operations yet and
    /// are not listed; a Project operation keeps no outcome once settled and is
    /// not listed either.
    ///
    /// The feed reaches the newest `MAX_PAGE` rows; a page past that is empty.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn activity_operations(
        &self,
        location_id: Option<Uuid>,
        offset: u32,
        limit: u32,
    ) -> Result<Vec<ActivityOperation>> {
        let mut conn = self.reader().await?;
        read_activity_feed(&mut conn, location_id, offset, limit).await
    }

    /// Record a refusal or failed save and return its Activity row.
    ///
    /// # Errors
    /// `InvalidInput` for a blank action, subject kind or reason.
    pub async fn record_activity(&self, input: &ActivityRecordInput) -> Result<ActivityOperation> {
        for (name, text) in [
            ("action", &input.operation),
            ("subject kind", &input.subject.kind),
            ("reason", &input.reason),
        ] {
            if text.trim().is_empty() {
                return Err(LibraryError::InvalidInput(format!(
                    "an Activity record needs a {name}"
                )));
            }
        }
        let id = Uuid::new_v4();
        let recorded_at = now()?;
        write_txn!(self, |conn| {
            sqlx::query(
                "INSERT INTO activity_records (id, kind, action, subject_kind, subject_id, \
                 subject_label, reason, retry_command, retry_payload, recorded_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            )
            .bind(id.to_string())
            .bind(match input.kind {
                ActivityRecordKind::Refusal => "refusal",
                ActivityRecordKind::FailedSave => "failed_save",
            })
            .bind(&input.operation)
            .bind(&input.subject.kind)
            .bind(input.subject.id.map(|id| id.to_string()))
            .bind(&input.subject.label)
            .bind(&input.reason)
            .bind(input.retry.as_ref().map(|retry| retry.command.as_str()))
            .bind(input.retry.as_ref().map(|retry| retry.payload.as_str()))
            .bind(&recorded_at)
            .execute(&mut *conn)
            .await?;
        });
        Ok(ActivityOperation::from_record(id, input, recorded_at))
    }
}

// The page: every source's newest `offset + limit` rows from one snapshot,
// merged newest first, then cut. Each source is ordered by the same key the merge
// uses, so the cut never drops a row that belongs on the page.
async fn read_activity_feed(
    conn: &mut SqliteConnection,
    location_id: Option<Uuid>,
    offset: u32,
    limit: u32,
) -> Result<Vec<ActivityOperation>> {
    let depth = offset.saturating_add(limit).min(MAX_PAGE);
    let mut tx = conn.begin().await?;
    let mut rows = read_activity_page(&mut tx, location_id, 0, depth, || async {}).await?;
    if location_id.is_none() {
        rows.extend(measurement_rows(&mut tx, depth).await?);
        rows.extend(import_rows(&mut tx, depth).await?);
        rows.extend(transfer_rows(&mut tx, depth).await?);
        rows.extend(record_rows(&mut tx, depth).await?);
    }
    tx.commit().await?;
    rows.sort_by_cached_key(|row| Reverse((instant(&row.started_at), row.id)));
    Ok(rows
        .into_iter()
        .skip(usize::try_from(offset).unwrap_or(usize::MAX))
        .take(usize::try_from(limit).unwrap_or(usize::MAX))
        .collect())
}

// Text order is not time order once a stamp has fractional seconds, so rows
// order by instant; an unreadable stamp sorts as the oldest.
fn instant(stamp: &str) -> Option<OffsetDateTime> {
    OffsetDateTime::parse(stamp, &Rfc3339).ok()
}

async fn measurement_rows(
    conn: &mut SqliteConnection,
    depth: u32,
) -> Result<Vec<ActivityOperation>> {
    let rows = sqlx::query(
        "SELECT id, state, failed, unavailable, started_at, finished_at FROM measurement_runs \
         ORDER BY started_at DESC, id DESC LIMIT ?1",
    )
    .bind(i64::from(depth))
    .fetch_all(&mut *conn)
    .await?;
    rows.iter()
        .map(|row| {
            let state: RunState = from_text(&row.try_get::<String, _>("state")?)?;
            Ok(ActivityOperation::from_measurement_run(
                parse_uuid(&row.try_get::<String, _>("id")?)?,
                state,
                count(row, "failed")?,
                count(row, "unavailable")?,
                row.try_get("started_at")?,
                row.try_get("finished_at")?,
            ))
        })
        .collect()
}

// A previewed Import is a review, not an operation, and is left out. An
// interrupted Import settled when the restart noticed it, at its last update.
async fn import_rows(conn: &mut SqliteConnection, depth: u32) -> Result<Vec<ActivityOperation>> {
    let rows = sqlx::query(
        "SELECT o.id, o.state, o.created_at, COALESCE(o.settled_at, o.updated_at) AS ended_at, \
         (SELECT COUNT(*) FROM import_items i WHERE i.op_id = o.id \
          AND i.phase IN ('landed', 'copied', 'moved')) AS landed, \
         (SELECT COUNT(*) FROM import_items i WHERE i.op_id = o.id \
          AND i.phase IN ('failed', 'uncertain', 'source_kept')) AS not_landed \
         FROM import_operations o WHERE o.state <> 'previewed' \
         ORDER BY o.created_at DESC, o.id DESC LIMIT ?1",
    )
    .bind(i64::from(depth))
    .fetch_all(&mut *conn)
    .await?;
    rows.iter().map(|row| counted(row, ActivityKind::Import)).collect()
}

// Transfers an Import does not own: an Import lists its own.
async fn transfer_rows(conn: &mut SqliteConnection, depth: u32) -> Result<Vec<ActivityOperation>> {
    let rows = sqlx::query(
        "SELECT o.id, o.state, o.created_at, o.updated_at AS ended_at, \
         (SELECT COUNT(*) FROM storage_items i WHERE i.op_id = o.id \
          AND i.outcome IN ('copied', 'moved')) AS landed, \
         (SELECT COUNT(*) FROM storage_items i WHERE i.op_id = o.id \
          AND i.outcome IN ('source_kept', 'blocked', 'uncertain')) AS not_landed \
         FROM storage_operations o WHERE o.kind IN ('copy', 'move') AND o.state <> 'reviewed' \
         AND NOT EXISTS (SELECT 1 FROM import_items i WHERE i.storage_op_id = o.id) \
         ORDER BY o.created_at DESC, o.id DESC LIMIT ?1",
    )
    .bind(i64::from(depth))
    .fetch_all(&mut *conn)
    .await?;
    rows.iter().map(|row| counted(row, ActivityKind::Transfer)).collect()
}

fn counted(row: &SqliteRow, kind: ActivityKind) -> Result<ActivityOperation> {
    let state = match row.try_get::<String, _>("state")?.as_str() {
        "settled" => CountedState::Settled,
        "interrupted" => CountedState::Interrupted,
        _ => CountedState::Running,
    };
    Ok(ActivityOperation::from_counted(
        parse_uuid(&row.try_get::<String, _>("id")?)?,
        kind,
        state,
        LandCounts { landed: count(row, "landed")?, not_landed: count(row, "not_landed")? },
        row.try_get("created_at")?,
        row.try_get("ended_at")?,
    ))
}

async fn record_rows(conn: &mut SqliteConnection, depth: u32) -> Result<Vec<ActivityOperation>> {
    let rows = sqlx::query(
        "SELECT id, kind, action, subject_kind, subject_id, subject_label, reason, \
         retry_command, retry_payload, recorded_at FROM activity_records \
         ORDER BY sequence DESC LIMIT ?1",
    )
    .bind(i64::from(depth))
    .fetch_all(&mut *conn)
    .await?;
    rows.iter()
        .map(|row| {
            let retry = match (
                row.try_get::<Option<String>, _>("retry_command")?,
                row.try_get::<Option<String>, _>("retry_payload")?,
            ) {
                (Some(command), Some(payload)) => Some(ActivityRetry { command, payload }),
                _ => None,
            };
            let subject_id = row
                .try_get::<Option<String>, _>("subject_id")?
                .map(|id| parse_uuid(&id))
                .transpose()?;
            let input = ActivityRecordInput {
                kind: match row.try_get::<String, _>("kind")?.as_str() {
                    "refusal" => ActivityRecordKind::Refusal,
                    _ => ActivityRecordKind::FailedSave,
                },
                operation: row.try_get("action")?,
                subject: ActivitySubject {
                    kind: row.try_get("subject_kind")?,
                    id: subject_id,
                    label: row.try_get("subject_label")?,
                },
                reason: row.try_get("reason")?,
                retry,
            };
            Ok(ActivityOperation::from_record(
                parse_uuid(&row.try_get::<String, _>("id")?)?,
                &input,
                row.try_get("recorded_at")?,
            ))
        })
        .collect()
}

fn count(row: &SqliteRow, column: &str) -> Result<u64> {
    u64::try_from(row.try_get::<i64, _>(column)?)
        .map_err(|error| LibraryError::PersistenceFailure(format!("negative {column}: {error}")))
}

// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! One ordered Activity feed over every durable operation kind (duplicate scans included), and the
//! durable record of refusals and failed saves (astro-plan-frbco,
//! astro-plan-wre19.24).
//!
//! The whole page is read in one read transaction, so a commit between the
//! per-kind reads cannot give a row that never existed or show a transfer
//! twice. Each source keeps its own durable outcome; the feed only maps it into
//! the shared vocabulary and orders it.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use platevault_model::{
    ActivityActor, ActivityChange, ActivityItemOutcome, ActivityItemOutcomeKind, ActivityKind,
    ActivityLineage, ActivityMove, ActivityOperation, ActivityRecordInput, ActivityRecordKind,
    ActivityRetry, ActivitySubject, ArchiveStop, CountedState, LandCounts, LibraryError,
    ManifestEntry, ReasonCode, RunState,
};
use sqlx::sqlite::{SqliteConnection, SqliteRow};
use sqlx::{Connection, Row};
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;
use uuid::Uuid;

use super::{
    duplicate_scan, from_json, from_text, now, parse_uuid, path_from_key, scan_activity_rows,
    to_json, Catalog, Result, MAX_PAGE,
};

/// The running-ids read. `state <> 'settled'` is redundant with `= 'running'`
/// but lets SQLite use the partial index `storage_operations_open`, so the poll
/// never scans settled history.
#[doc(hidden)]
pub const RUNNING_IDS_SQL: &str = "SELECT o.id FROM storage_operations o \
     WHERE o.kind IN ('copy', 'move') AND o.state = 'running' AND o.state <> 'settled' \
     AND NOT EXISTS (SELECT 1 FROM import_transfers t WHERE t.storage_op_id = o.id) \
     ORDER BY o.created_at DESC, o.id DESC";

impl Catalog {
    /// Durable Activity, newest first: scans, measurement runs, Imports,
    /// transfers, master adoptions, confirmed regroups, kept-View repoints,
    /// refusals and failed
    /// saves, in one snapshot. A location filter
    /// lists that location's scans only: the other kinds have no one location.
    /// A reviewed transfer and a previewed Import are not operations yet and
    /// are not listed; a Project operation keeps no outcome once settled and is
    /// not listed either.
    ///
    /// A page holds at most `MAX_PAGE` rows; any offset is reachable.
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
        read_activity_feed(&mut conn, location_id, None, offset, limit).await
    }

    /// Durable Activity whose subject is one Project, newest first: its
    /// archives, kept-View repoints and the refusals, failed saves and settings
    /// edits recorded against it. The Project filter is applied to the keys
    /// before the page is cut, so a Project's rows are reachable behind any
    /// number of unrelated newer ones, and `offset` and `limit` count only its
    /// own rows.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn activity_project_operations(
        &self,
        project_id: Uuid,
        offset: u32,
        limit: u32,
    ) -> Result<Vec<ActivityOperation>> {
        let mut conn = self.reader().await?;
        read_activity_feed(&mut conn, None, Some(project_id), offset, limit).await
    }

    /// The transfers and archive moves running now, newest first, then the
    /// duplicate scans running now, newest first: the one read
    /// the status bar polls. It touches only running rows, so its cost follows
    /// the work in flight, not the size of the history.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn running_activity_operations(&self) -> Result<Vec<ActivityOperation>> {
        let mut conn = self.reader().await?;
        let mut tx = conn.begin().await?;
        let ids: Vec<String> = sqlx::query_scalar(RUNNING_IDS_SQL).fetch_all(&mut *tx).await?;
        let ids = ids.iter().map(|id| parse_uuid(id)).collect::<Result<Vec<_>>>()?;
        let mut rows = transfer_rows(&mut tx, &ids).await?;
        let scans: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM duplicate_scans WHERE state = 'running' ORDER BY started_at DESC, id DESC",
        )
        .fetch_all(&mut *tx)
        .await?;
        let scans = scans.iter().map(|id| parse_uuid(id)).collect::<Result<Vec<_>>>()?;
        let mut duplicates = duplicate_scan::load_rows(&mut tx, &scans).await?;
        duplicates.sort_by_cached_key(|row| Reverse((instant(&row.started_at), row.id)));
        rows.extend(duplicates);
        tx.commit().await?;
        Ok(rows)
    }

    /// Record a refusal or failed save and return its Activity row.
    ///
    /// # Errors
    /// `InvalidInput` for a blank action, subject kind or reason, a subject with
    /// neither id nor label, or a retry without a command or a JSON payload.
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
        if input.subject.id.is_none() && input.subject.label.trim().is_empty() {
            return Err(LibraryError::InvalidInput(
                "an Activity record needs a subject id or label".into(),
            ));
        }
        if let Some(retry) = &input.retry {
            if retry.command.trim().is_empty()
                || serde_json::from_str::<serde_json::Value>(&retry.payload).is_err()
            {
                return Err(LibraryError::InvalidInput(
                    "an Activity retry needs a command and a JSON payload".into(),
                ));
            }
        }
        let id = Uuid::new_v4();
        let recorded_at = now()?;
        write_txn!(self, |conn| {
            sqlx::query(
                "INSERT INTO activity_records (id, kind, action, subject_kind, subject_id, \
                 subject_label, reason, retry_command, retry_payload, recorded_at, actor) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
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
            .bind(RECORD_ACTOR.as_str())
            .execute(&mut *conn)
            .await?;
        });
        Ok(ActivityOperation::from_record(id, input, RECORD_ACTOR, recorded_at))
    }
}

/// Who the Activity store's writers record as the actor. shortcut: every
/// writer today is a command the user ran (a save, a Close, `activity_record`);
/// a writer the app starts on its own passes `System` once one exists.
pub const RECORD_ACTOR: ActivityActor = ActivityActor::User;

// The page: one snapshot, in two steps. First every source gives only its
// `(id, stamp)` key, the keys merge newest first by instant then id (one rule
// for every source, so a page never skips or repeats a row), and the page is
// cut from the merged keys. Only the page's rows are then loaded. The size of a
// page is bounded; how far back it reaches is not.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Source {
    Scan,
    Measurement,
    Import,
    Transfer,
    Adoption,
    Regroup,
    Record,
    /// The kept-View links of `project` one archive repointed.
    Repoint {
        storage: Uuid,
        project: Uuid,
    },
    DuplicateScan,
}

async fn read_activity_feed(
    conn: &mut SqliteConnection,
    location_id: Option<Uuid>,
    project_id: Option<Uuid>,
    offset: u32,
    limit: u32,
) -> Result<Vec<ActivityOperation>> {
    let mut tx = conn.begin().await?;
    let mut keys = page_keys(&mut tx, location_id, project_id).await?;
    keys.sort_by_cached_key(|(stamp, id, _)| Reverse((instant(stamp), *id)));
    let page: Vec<(String, Uuid, Source)> = keys
        .into_iter()
        .skip(usize::try_from(offset).unwrap_or(usize::MAX))
        .take(usize::try_from(limit.min(MAX_PAGE)).unwrap_or(usize::MAX))
        .collect();
    let ids_of = |wanted: Source| -> Vec<Uuid> {
        page.iter().filter(|(_, _, source)| *source == wanted).map(|(_, id, _)| *id).collect()
    };
    let mut rows = scan_activity_rows(&mut tx, &ids_of(Source::Scan), &mut || async {}).await?;
    rows.extend(measurement_rows(&mut tx, &ids_of(Source::Measurement)).await?);
    rows.extend(import_rows(&mut tx, &ids_of(Source::Import)).await?);
    rows.extend(transfer_rows(&mut tx, &ids_of(Source::Transfer)).await?);
    rows.extend(adoption_rows(&mut tx, &ids_of(Source::Adoption)).await?);
    rows.extend(regroup_rows(&mut tx, &ids_of(Source::Regroup)).await?);
    rows.extend(record_rows(&mut tx, &ids_of(Source::Record)).await?);
    for (_, id, source) in &page {
        if let Source::Repoint { storage, project } = *source {
            rows.push(repoint_row(&mut tx, *id, storage, project).await?);
        }
    }
    rows.extend(duplicate_scan::load_rows(&mut tx, &ids_of(Source::DuplicateScan)).await?);
    tx.commit().await?;
    rows.sort_by_cached_key(|row| Reverse((instant(&row.started_at), row.id)));
    Ok(rows)
}

// Every listed operation's `(start stamp, id, source)`, from the one snapshot.
async fn page_keys(
    conn: &mut SqliteConnection,
    location_id: Option<Uuid>,
    project_id: Option<Uuid>,
) -> Result<Vec<(String, Uuid, Source)>> {
    let mut keys = Vec::new();
    let mut add = |rows: Vec<(String, String)>, source: Source| -> Result<()> {
        for (id, stamp) in rows {
            keys.push((stamp, parse_uuid(&id)?, source));
        }
        Ok(())
    };
    // A Project's feed lists the rows that name the Project as their subject;
    // a scan, a measurement run, an Import, an adoption and a regroup name none.
    if project_id.is_none() {
        add(
            sqlx::query_as(
                "SELECT id, started_at FROM scan_operations WHERE (?1 IS NULL OR location_id = ?1)",
            )
            .bind(location_id.map(|id| id.to_string()))
            .fetch_all(&mut *conn)
            .await?,
            Source::Scan,
        )?;
    }
    if location_id.is_none() {
        if project_id.is_none() {
            add(
                sqlx::query_as("SELECT id, started_at FROM measurement_runs")
                    .fetch_all(&mut *conn)
                    .await?,
                Source::Measurement,
            )?;
            add(
                sqlx::query_as(
                    "SELECT id, created_at FROM import_operations WHERE state <> 'previewed'",
                )
                .fetch_all(&mut *conn)
                .await?,
                Source::Import,
            )?;
        }
        add(
            sqlx::query_as(
                "SELECT o.id, o.created_at FROM storage_operations o \
                 WHERE o.kind IN ('copy', 'move') AND o.state <> 'reviewed' \
                 AND NOT EXISTS (SELECT 1 FROM import_transfers t WHERE t.storage_op_id = o.id) \
                 AND (?1 IS NULL OR EXISTS (SELECT 1 FROM archive_moves m \
                  WHERE m.storage_operation_id = o.id AND m.project_id = ?1))",
            )
            .bind(project_id.map(|id| id.to_string()))
            .fetch_all(&mut *conn)
            .await?,
            Source::Transfer,
        )?;
        if project_id.is_none() {
            add(
                sqlx::query_as("SELECT id, started_at FROM adoption_operations")
                    .fetch_all(&mut *conn)
                    .await?,
                Source::Adoption,
            )?;
            // A correction regroups once, so its id names its one lineage. A
            // scan's regroup is not a user action and is not listed.
            add(
                sqlx::query_as(
                    "SELECT correction_id, created_at FROM session_lineage \
                     WHERE cause = 'correction'",
                )
                .fetch_all(&mut *conn)
                .await?,
                Source::Regroup,
            )?;
        }
        add(
            sqlx::query_as(
                "SELECT id, recorded_at FROM activity_records \
                 WHERE (?1 IS NULL OR (subject_kind = 'project' AND subject_id = ?1))",
            )
            .bind(project_id.map(|id| id.to_string()))
            .fetch_all(&mut *conn)
            .await?,
            Source::Record,
        )?;
        add(
            sqlx::query_as("SELECT id, started_at FROM duplicate_scans")
                .fetch_all(&mut *conn)
                .await?,
            Source::DuplicateScan,
        )?;
        // One row per archive and Project whose kept View it repointed, keyed
        // by its first repoint: SQLite gives the bare `repointed_at` of the
        // row `MIN` picked.
        let repoints: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT storage_operation_id, project_id, repointed_at FROM (SELECT \
             storage_operation_id, project_id, repointed_at, MIN(julianday(repointed_at)) \
             FROM view_entry_repoints GROUP BY storage_operation_id, project_id) \
             WHERE (?1 IS NULL OR project_id = ?1)",
        )
        .bind(project_id.map(|id| id.to_string()))
        .fetch_all(&mut *conn)
        .await?;
        for (storage, project, stamp) in repoints {
            let (storage, project) = (parse_uuid(&storage)?, parse_uuid(&project)?);
            keys.push((stamp, repoint_id(storage, project), Source::Repoint { storage, project }));
        }
    }
    Ok(keys)
}

// Text order is not time order once a stamp has fractional seconds, so rows
// order by instant; an unreadable stamp sorts as the oldest.
fn instant(stamp: &str) -> Option<OffsetDateTime> {
    OffsetDateTime::parse(stamp, &Rfc3339).ok()
}

fn id_list(ids: &[Uuid]) -> Result<String> {
    serde_json::to_string(&ids.iter().map(Uuid::to_string).collect::<Vec<_>>())
        .map_err(|error| LibraryError::PersistenceFailure(error.to_string()))
}

async fn measurement_rows(
    conn: &mut SqliteConnection,
    ids: &[Uuid],
) -> Result<Vec<ActivityOperation>> {
    let rows = sqlx::query(
        "SELECT id, state, failed, unavailable, started_at, finished_at FROM measurement_runs \
         WHERE id IN (SELECT value FROM json_each(?1))",
    )
    .bind(id_list(ids)?)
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

// One count per class an item falls into; an item with no class (one still
// pending) counts in none. `k` gives each item its class.
macro_rules! class_counts {
    () => {
        "COUNT(CASE k.class WHEN 'landed' THEN 1 END) AS landed, \
         COUNT(CASE k.class WHEN 'unverified' THEN 1 END) AS unverified, \
         COUNT(CASE k.class WHEN 'not_landed' THEN 1 END) AS not_landed, \
         COUNT(CASE k.class WHEN 'source_failed' THEN 1 END) AS source_failed, \
         COUNT(CASE k.class WHEN 'source_uncertain' THEN 1 END) AS source_uncertain"
    };
}

// Each item counts once, in the one class its CASE gives. A reason is read
// only when it is JSON, so a row with a plain-text reason is still counted.
//
// An Import item: a copy that verified landed. A kept source landed when the
// volume has no OS Trash, is unverified when the copy or the source failed
// verification (the Import list's own rule), and is a failed source step for
// any other reason, such as the OS Trash refusing. An uncertain item whose copy
// had landed is an uncertain source step, not a lost copy.
//
// A previewed Import is a review, not an operation, and is left out. An
// interrupted Import settled when the restart noticed it, at its last update.
async fn import_rows(conn: &mut SqliteConnection, ids: &[Uuid]) -> Result<Vec<ActivityOperation>> {
    let rows = sqlx::query(concat!(
        "SELECT o.id, o.state, o.created_at, COALESCE(o.settled_at, o.updated_at) AS ended_at, ",
        class_counts!(),
        " FROM import_operations o LEFT JOIN (SELECT i.op_id, CASE \
          WHEN i.phase IN ('landed', 'copied', 'moved') THEN 'landed' \
          WHEN i.phase = 'source_kept' AND i.code IN (SELECT value FROM json_each(?2)) \
           THEN 'unverified' \
          WHEN i.phase = 'source_kept' AND (i.code IS NULL \
           OR i.code IN (SELECT value FROM json_each(?3))) THEN 'landed' \
          WHEN i.phase = 'source_kept' THEN 'source_failed' \
          WHEN i.phase = 'uncertain' AND i.landed THEN 'source_uncertain' \
          WHEN i.phase IN ('failed', 'uncertain') THEN 'not_landed' \
         END AS class FROM (SELECT op_id, phase, \
          json_extract(CASE WHEN json_valid(reason) THEN reason END, '$.code') AS code, \
          IFNULL(json_extract(CASE WHEN json_valid(detail) THEN detail END, '$.landed'), 0) \
           AS landed FROM import_items) i) k ON k.op_id = o.id \
         WHERE o.id IN (SELECT value FROM json_each(?1)) GROUP BY o.id"
    ))
    .bind(id_list(ids)?)
    .bind(to_json(&ReasonCode::VERIFICATION)?)
    .bind(to_json(&[ReasonCode::TrashUnsupported])?)
    .fetch_all(&mut *conn)
    .await?;
    rows.iter().map(|row| counted(row, ActivityKind::Import, land_counts(row)?, &[])).collect()
}

// A transfer item: a copy that verified landed, and so did a Move whose volume
// has no OS Trash. Settling overwrites the phase, so whether a blocked or
// uncertain Move item's copy had verified is read from
// `storage_verified_copies`. One that had not did not land. One that had is a
// failed or uncertain source step, unless its reason says the copy or the
// source then failed verification: that one is unverified. So is a blocked
// Move item that settled before that table existed with a reason a step
// gives both before and after verification (`storage_undecided_copies`):
// whether its copy verified is unknown.
//
// An archive that keeps originals journals a Copy whose items settle Copied
// before the archive moves each record and link (D-W174), so its Activity is
// read in this one statement from the journal, `archive_moves` and the
// Project operation the moves name. It stays Running until every move and
// that operation settled, and ends when that operation settled, which Wrap
// up does after the journal; Sessions > Archive has none, so it ends when
// its last move settled, never when its last copy verified. Settle times are
// RFC 3339 text with varying fractional digits, so the latest is picked by
// `julianday`, not by text. A file still
// moving counts in no class; one the archive
// refused after its copy verified counts `archive_blocked`; one whose record
// moved counts `links_unrepaired` when a kept-View link refused it (or the
// move predates `archive_move_settlements`), else `archive_unfinished`; a Move
// whose source stayed because a kept-View link refused counts there too, as
// the copy verified. Every
// refused move gives its reason and what it was refused at, whatever its
// copy reached; a file whose copy never verified still counts once, as not
// landed. A plain Copy, and a Move, which an archive that trashes originals
// journals, keep their journal reading.
async fn transfer_rows(
    conn: &mut SqliteConnection,
    ids: &[Uuid],
) -> Result<Vec<ActivityOperation>> {
    let rows = sqlx::query(concat!(
        "SELECT o.id, CASE WHEN o.state = 'settled' AND o.kind = 'copy' AND EXISTS \
          (SELECT 1 FROM archive_moves m LEFT JOIN project_operations p \
           ON p.id = m.project_operation_id WHERE m.storage_operation_id = o.id \
           AND (m.outcome IS NULL OR p.state = 'active')) THEN 'running' \
          ELSE o.state END AS state, o.created_at, CASE WHEN o.kind = 'copy' THEN \
          COALESCE((SELECT p.settled_at FROM archive_moves m \
           JOIN project_operations p ON p.id = m.project_operation_id \
           WHERE m.storage_operation_id = o.id AND p.settled_at IS NOT NULL \
           ORDER BY julianday(p.settled_at) DESC LIMIT 1), \
           (SELECT z.settled_at FROM archive_move_settlements z \
           WHERE z.storage_operation_id = o.id \
           ORDER BY julianday(z.settled_at) DESC, z.rowid DESC LIMIT 1), o.updated_at) \
          ELSE o.updated_at END AS ended_at, ",
        class_counts!(),
        ", COUNT(CASE k.class WHEN 'archive_blocked' THEN 1 END) AS archive_blocked, \
         COUNT(CASE k.class WHEN 'links_unrepaired' THEN 1 END) AS links_unrepaired, \
         COUNT(CASE k.class WHEN 'archive_unfinished' THEN 1 END) AS archive_unfinished, \
         (SELECT json_group_array(json_array(code, refused)) FROM (SELECT DISTINCT \
           json_extract(CASE WHEN json_valid(m.reason) THEN m.reason END, '$.code') AS code, \
           r.refused FROM archive_moves m LEFT JOIN archive_move_settlements r \
           ON r.storage_operation_id = m.storage_operation_id AND r.seq = m.seq \
           WHERE m.storage_operation_id = o.id AND o.kind = 'copy' \
           AND m.outcome IN ('blocked', 'uncertain', 'source_retained') \
           AND json_extract(CASE WHEN json_valid(m.reason) THEN m.reason END, '$.code') \
           IS NOT NULL ORDER BY code, refused)) AS archive_codes",
        " FROM storage_operations o LEFT JOIN (SELECT i.op_id, CASE \
          WHEN i.archive_outcome = 'source_retained' AND i.refused = 'view_link' \
           THEN 'links_unrepaired' \
          WHEN i.outcome = 'copied' AND i.archive_outcome IN ('blocked', 'uncertain') \
           THEN 'archive_blocked' \
          WHEN i.outcome = 'copied' AND i.archive_outcome = 'source_retained' \
           AND (i.refused IS NULL OR i.refused = 'view_link') THEN 'links_unrepaired' \
          WHEN i.outcome = 'copied' AND i.archive_outcome = 'source_retained' \
           THEN 'archive_unfinished' \
          WHEN i.outcome = 'copied' AND i.archived AND i.archive_outcome IS NULL THEN NULL \
          WHEN i.outcome IN ('copied', 'moved') THEN 'landed' \
          WHEN i.outcome = 'source_kept' AND i.code IN (SELECT value FROM json_each(?2)) \
           THEN 'unverified' \
          WHEN i.outcome = 'source_kept' THEN 'landed' \
          WHEN i.outcome = 'blocked' AND NOT i.verified AND i.undecided THEN 'unverified' \
          WHEN i.outcome IN ('blocked', 'uncertain') AND NOT i.verified THEN 'not_landed' \
          WHEN i.outcome = 'uncertain' THEN 'source_uncertain' \
          WHEN i.outcome = 'blocked' AND i.code IN (SELECT value FROM json_each(?2)) \
           THEN 'unverified' \
          WHEN i.outcome = 'blocked' THEN 'source_failed' \
         END AS class FROM (SELECT s.op_id, s.outcome, \
          json_extract(CASE WHEN json_valid(s.reason) THEN s.reason END, '$.code') AS code, \
          EXISTS (SELECT 1 FROM storage_verified_copies v \
           WHERE v.op_id = s.op_id AND v.seq = s.seq) AS verified, \
          EXISTS (SELECT 1 FROM storage_undecided_copies u \
           WHERE u.op_id = s.op_id AND u.seq = s.seq) AS undecided, \
          m.storage_operation_id IS NOT NULL AS archived, m.outcome AS archive_outcome, \
          r.refused FROM storage_items s LEFT JOIN archive_moves m \
           ON m.storage_operation_id = s.op_id AND m.seq = s.seq \
          LEFT JOIN archive_move_settlements r \
           ON r.storage_operation_id = s.op_id AND r.seq = s.seq) i) k ON k.op_id = o.id \
         WHERE o.id IN (SELECT value FROM json_each(?1)) GROUP BY o.id"
    ))
    .bind(id_list(ids)?)
    .bind(to_json(&ReasonCode::VERIFICATION)?)
    .fetch_all(&mut *conn)
    .await?;
    let mut ops = rows
        .iter()
        .map(|row| {
            let counts = LandCounts {
                archive_blocked: count(row, "archive_blocked")?,
                links_unrepaired: count(row, "links_unrepaired")?,
                archive_unfinished: count(row, "archive_unfinished")?,
                ..land_counts(row)?
            };
            // A code or subject this build does not know is left out, not guessed.
            let stops: Vec<(serde_json::Value, serde_json::Value)> =
                serde_json::from_str(&row.try_get::<String, _>("archive_codes")?)
                    .map_err(|error| LibraryError::PersistenceFailure(error.to_string()))?;
            let stops: Vec<ArchiveStop> = stops
                .into_iter()
                .filter_map(|(code, refused)| {
                    Some(ArchiveStop {
                        code: serde_json::from_value(code).ok()?,
                        refused: match refused {
                            serde_json::Value::Null => None,
                            refused => Some(serde_json::from_value(refused).ok()?),
                        },
                    })
                })
                .collect();
            counted(row, ActivityKind::Transfer, counts, &stops)
        })
        .collect::<Result<Vec<_>>>()?;
    mark_project_archives(conn, ids, &mut ops).await?;
    Ok(ops)
}

// A Project's archive is a move `archive_moves` ties to the Project: it
// reads as that Project's archive and names it, so Activity can open it.
async fn mark_project_archives(
    conn: &mut SqliteConnection,
    ids: &[Uuid],
    ops: &mut [ActivityOperation],
) -> Result<()> {
    let projects: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT DISTINCT m.storage_operation_id, p.id, p.name FROM archive_moves m \
         JOIN projects p ON p.id = m.project_id \
         WHERE m.storage_operation_id IN (SELECT value FROM json_each(?1))",
    )
    .bind(id_list(ids)?)
    .fetch_all(&mut *conn)
    .await?;
    for (op_id, project_id, name) in projects {
        let op_id = parse_uuid(&op_id)?;
        if let Some(op) = ops.iter_mut().find(|op| op.id == op_id) {
            op.kind = ActivityKind::ProjectArchive;
            op.subject = Some(ActivitySubject {
                kind: "project".into(),
                id: Some(parse_uuid(&project_id)?),
                label: name,
            });
        }
    }
    Ok(())
}

fn land_counts(row: &SqliteRow) -> Result<LandCounts> {
    Ok(LandCounts {
        landed: count(row, "landed")?,
        unverified: count(row, "unverified")?,
        not_landed: count(row, "not_landed")?,
        source_failed: count(row, "source_failed")?,
        source_uncertain: count(row, "source_uncertain")?,
        ..LandCounts::default()
    })
}

fn counted(
    row: &SqliteRow,
    kind: ActivityKind,
    counts: LandCounts,
    archive_reasons: &[ArchiveStop],
) -> Result<ActivityOperation> {
    let state = match row.try_get::<String, _>("state")?.as_str() {
        "settled" => CountedState::Settled,
        "interrupted" => CountedState::Interrupted,
        _ => CountedState::Running,
    };
    Ok(ActivityOperation::from_counted(
        parse_uuid(&row.try_get::<String, _>("id")?)?,
        kind,
        state,
        counts,
        archive_reasons,
        row.try_get("created_at")?,
        row.try_get("ended_at")?,
    ))
}

async fn adoption_rows(
    conn: &mut SqliteConnection,
    ids: &[Uuid],
) -> Result<Vec<ActivityOperation>> {
    let rows = sqlx::query(
        "SELECT id, state, error, started_at, finished_at FROM adoption_operations \
         WHERE id IN (SELECT value FROM json_each(?1))",
    )
    .bind(id_list(ids)?)
    .fetch_all(&mut *conn)
    .await?;
    rows.iter()
        .map(|row| {
            Ok(ActivityOperation::from_adoption(
                parse_uuid(&row.try_get::<String, _>("id")?)?,
                &row.try_get::<String, _>("state")?,
                row.try_get("error")?,
                row.try_get("started_at")?,
                row.try_get("finished_at")?,
            ))
        })
        .collect()
}

// What a confirmed correction regrouped: the sessions it replaced, their
// successors and the frames it moved (LIB-FR-12, D-W141).
async fn regroup_rows(conn: &mut SqliteConnection, ids: &[Uuid]) -> Result<Vec<ActivityOperation>> {
    let rows = sqlx::query(
        "SELECT correction_id, predecessors, successors, moved_assets, created_at \
         FROM session_lineage WHERE cause = 'correction' \
         AND correction_id IN (SELECT value FROM json_each(?1))",
    )
    .bind(id_list(ids)?)
    .fetch_all(&mut *conn)
    .await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in &rows {
        let predecessors: Vec<Uuid> = from_json(&row.try_get::<String, _>("predecessors")?)?;
        let successors: Vec<Uuid> = from_json(&row.try_get::<String, _>("successors")?)?;
        let moved_assets: Vec<Uuid> = from_json(&row.try_get::<String, _>("moved_assets")?)?;
        let moves = regroup_moves(conn, &predecessors, &successors, &moved_assets).await?;
        out.push(ActivityOperation::from_regroup(
            parse_uuid(&row.try_get::<String, _>("correction_id")?)?,
            ActivityLineage { predecessors, successors, moved_assets, moves },
            row.try_get("created_at")?,
        ));
    }
    Ok(out)
}

// Each moved frame's old session (a predecessor holding it) and new one (a
// successor holding it, else the session it sits in now), grouped per pair.
// Superseded sessions keep their members, so the old side stays readable.
async fn regroup_moves(
    conn: &mut SqliteConnection,
    predecessors: &[Uuid],
    successors: &[Uuid],
    moved: &[Uuid],
) -> Result<Vec<ActivityMove>> {
    let rows = sqlx::query(
        "SELECT m.asset_id, m.session_id, a.session_id AS current_session \
         FROM session_members m JOIN assets a ON a.id = m.asset_id \
         WHERE m.asset_id IN (SELECT value FROM json_each(?1))",
    )
    .bind(id_list(moved)?)
    .fetch_all(&mut *conn)
    .await?;
    let mut by_asset: BTreeMap<Uuid, (Option<Uuid>, Option<Uuid>)> = BTreeMap::new();
    for row in &rows {
        let asset = parse_uuid(&row.try_get::<String, _>("asset_id")?)?;
        let session = parse_uuid(&row.try_get::<String, _>("session_id")?)?;
        let current: Option<String> = row.try_get("current_session")?;
        let entry = by_asset.entry(asset).or_default();
        if predecessors.contains(&session) {
            entry.0 = Some(session);
        }
        if successors.contains(&session) {
            entry.1 = Some(session);
        } else if entry.1.is_none() {
            entry.1 = current.as_deref().map(parse_uuid).transpose()?;
        }
    }
    let mut grouped: BTreeMap<(Uuid, Uuid), Vec<Uuid>> = BTreeMap::new();
    for (asset, (from, to)) in by_asset {
        if let (Some(from), Some(to)) = (from, to) {
            grouped.entry((from, to)).or_default().push(asset);
        }
    }
    Ok(grouped.into_iter().map(|((from, to), assets)| ActivityMove { from, to, assets }).collect())
}

async fn record_rows(conn: &mut SqliteConnection, ids: &[Uuid]) -> Result<Vec<ActivityOperation>> {
    let rows = sqlx::query(
        "SELECT id, kind, action, subject_kind, subject_id, subject_label, reason, \
         retry_command, retry_payload, recorded_at, before_value, after_value, actor \
         FROM activity_records \
         WHERE id IN (SELECT value FROM json_each(?1))",
    )
    .bind(id_list(ids)?)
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
            let actor = match row.try_get::<String, _>("actor")?.as_str() {
                "system" => ActivityActor::System,
                _ => ActivityActor::User,
            };
            let kind = row.try_get::<String, _>("kind")?;
            if kind == "created" {
                return Ok(ActivityOperation::from_created(
                    parse_uuid(&row.try_get::<String, _>("id")?)?,
                    row.try_get("action")?,
                    ActivitySubject {
                        kind: row.try_get("subject_kind")?,
                        id: subject_id,
                        label: row.try_get("subject_label")?,
                    },
                    actor,
                    row.try_get("recorded_at")?,
                ));
            }
            if kind == "settings_edit" {
                return Ok(ActivityOperation::from_settings_edit(
                    parse_uuid(&row.try_get::<String, _>("id")?)?,
                    row.try_get("action")?,
                    ActivitySubject {
                        kind: row.try_get("subject_kind")?,
                        id: subject_id,
                        label: row.try_get("subject_label")?,
                    },
                    ActivityChange {
                        before: row.try_get("before_value")?,
                        after: row.try_get("after_value")?,
                    },
                    actor,
                    row.try_get("recorded_at")?,
                ));
            }
            let input = ActivityRecordInput {
                kind: match kind.as_str() {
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
                actor,
                row.try_get("recorded_at")?,
            ))
        })
        .collect()
}

// A repoint row's id: stable for its archive and Project, and never the
// archive's own transfer id.
fn repoint_id(storage: Uuid, project: Uuid) -> Uuid {
    Uuid::new_v5(&storage, project.as_bytes())
}

// The kept-View links of `project` the archive `storage` repointed (STO-FR-06),
// each named by its path in the View, with the archive copy it now reads as its
// path. It runs while the archive has a move to settle: a later link joins it.
async fn repoint_row(
    conn: &mut SqliteConnection,
    id: Uuid,
    storage: Uuid,
    project: Uuid,
) -> Result<ActivityOperation> {
    let rows = sqlx::query(
        "SELECT r.target_location_id, r.target_path, r.repointed_at, e.entry \
         FROM view_entry_repoints r JOIN view_manifest_entries e ON e.project_id = r.project_id \
         AND e.generation = r.generation AND e.seq = r.seq \
         WHERE r.storage_operation_id = ?1 AND r.project_id = ?2 ORDER BY r.generation, r.seq",
    )
    .bind(storage.to_string())
    .bind(project.to_string())
    .fetch_all(&mut *conn)
    .await?;
    let mut links = Vec::with_capacity(rows.len());
    let mut stamps = Vec::with_capacity(rows.len());
    for row in &rows {
        let entry: ManifestEntry = from_json(&row.try_get::<String, _>("entry")?)?;
        links.push(ActivityItemOutcome {
            item: entry.path.display(),
            path: path_from_key(&row.try_get::<Vec<u8>, _>("target_path")?)?,
            location_id: parse_uuid(&row.try_get::<String, _>("target_location_id")?)?,
            outcome: ActivityItemOutcomeKind::Succeeded,
            reason: None,
        });
        stamps.push(row.try_get::<String, _>("repointed_at")?);
    }
    stamps.sort_by_cached_key(|stamp| instant(stamp));
    let (Some(started_at), Some(settled_at)) = (stamps.first(), stamps.last()) else {
        return Err(LibraryError::PersistenceFailure(format!(
            "repoint {storage} of {project} has no link"
        )));
    };
    let name: String = sqlx::query_scalar("SELECT name FROM projects WHERE id = ?1")
        .bind(project.to_string())
        .fetch_one(&mut *conn)
        .await?;
    let running: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM archive_moves \
         WHERE storage_operation_id = ?1 AND outcome IS NULL)",
    )
    .bind(storage.to_string())
    .fetch_one(&mut *conn)
    .await?;
    let subject = ActivitySubject { kind: "project".into(), id: Some(project), label: name };
    Ok(ActivityOperation::from_view_repoint(
        id,
        subject,
        links,
        running,
        started_at.clone(),
        settled_at.clone(),
    ))
}

fn count(row: &SqliteRow, column: &str) -> Result<u64> {
    u64::try_from(row.try_get::<i64, _>(column)?)
        .map_err(|error| LibraryError::PersistenceFailure(format!("negative {column}: {error}")))
}

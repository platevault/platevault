// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

// ── Plan CRUD ─────────────────────────────────────────────────────────────────

/// Parameters for inserting a new `materialization_update_plan` row.
pub struct InsertUpdatePlan<'a> {
    pub public_id: &'a str,
    pub project_row_id: i64,
    pub base_snapshot_row_id: Option<i64>,
    pub target_membership_revision_row_id: i64,
    pub content_digest: &'a str,
    pub session_count: i64,
    pub item_count: i64,
    pub source_frame_count: i64,
    pub source_byte_count: i64,
    pub remaining_session_count: i64,
    pub next_session_row_id: Option<i64>,
    pub actor_row_id: i64,
    pub created_sequence: i64,
    pub created_at: &'a str,
}

/// Insert a `materialization_update_plan` row in `draft` state. Returns `row_id`.
pub async fn insert_update_plan(
    conn: &mut SqliteConnection,
    p: InsertUpdatePlan<'_>,
) -> DbResult<i64> {
    let result = sqlx::query(
        "INSERT INTO materialization_update_plan (
             public_id, project_row_id, base_snapshot_row_id,
             target_membership_revision_row_id, state, content_digest,
             session_count, item_count, source_frame_count, source_byte_count,
             remaining_session_count, next_session_row_id,
             actor_row_id, created_sequence, created_at
         ) VALUES (?,?,?, ?,'draft',?, ?,?,?,?, ?,?, ?,?,?)",
    )
    .bind(p.public_id)
    .bind(p.project_row_id)
    .bind(p.base_snapshot_row_id)
    .bind(p.target_membership_revision_row_id)
    .bind(p.content_digest)
    .bind(p.session_count)
    .bind(p.item_count)
    .bind(p.source_frame_count)
    .bind(p.source_byte_count)
    .bind(p.remaining_session_count)
    .bind(p.next_session_row_id)
    .bind(p.actor_row_id)
    .bind(p.created_sequence)
    .bind(p.created_at)
    .execute(&mut *conn)
    .await?;
    Ok(result.last_insert_rowid())
}

/// Update final counts + digest on a plan row after item generation.
pub async fn update_plan_counts(
    conn: &mut SqliteConnection,
    plan_row_id: i64,
    session_count: i64,
    item_count: i64,
    source_frame_count: i64,
    source_byte_count: i64,
    remaining_session_count: i64,
    next_session_row_id: Option<i64>,
    content_digest: &str,
) -> DbResult<()> {
    sqlx::query(
        "UPDATE materialization_update_plan
         SET session_count = ?, item_count = ?, source_frame_count = ?,
             source_byte_count = ?, remaining_session_count = ?,
             next_session_row_id = ?, content_digest = ?
         WHERE row_id = ?",
    )
    .bind(session_count)
    .bind(item_count)
    .bind(source_frame_count)
    .bind(source_byte_count)
    .bind(remaining_session_count)
    .bind(next_session_row_id)
    .bind(content_digest)
    .bind(plan_row_id)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Insert a `materialization_update_plan_session` row.
pub async fn insert_plan_session(
    conn: &mut SqliteConnection,
    plan_row_id: i64,
    session_row_id: i64,
    ordinal: i64,
) -> DbResult<()> {
    sqlx::query(
        "INSERT INTO materialization_update_plan_session
             (plan_row_id, session_row_id, ordinal)
         VALUES (?,?,?)",
    )
    .bind(plan_row_id)
    .bind(session_row_id)
    .bind(ordinal)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Parameters for inserting a `materialization_plan_entry` row.
pub struct InsertPlanEntry<'a> {
    pub public_id: &'a str,
    pub plan_row_id: i64,
    pub session_row_id: i64,
    pub frame_row_id: i64,
    pub destination_root_row_id: i64,
    pub relative_path: &'a str,
    pub approved_fingerprint: &'a str,
    pub collision_state: &'a str,
    pub ordinal: i64,
}

/// Insert a `materialization_plan_entry` row. Returns `row_id`.
pub async fn insert_plan_entry(
    conn: &mut SqliteConnection,
    e: InsertPlanEntry<'_>,
) -> DbResult<i64> {
    let result = sqlx::query(
        "INSERT INTO materialization_plan_entry (
             public_id, plan_row_id, session_row_id, frame_row_id,
             destination_root_row_id, relative_path, approved_fingerprint,
             collision_state, ordinal
         ) VALUES (?,?,?,?, ?,?,?, ?,?)",
    )
    .bind(e.public_id)
    .bind(e.plan_row_id)
    .bind(e.session_row_id)
    .bind(e.frame_row_id)
    .bind(e.destination_root_row_id)
    .bind(e.relative_path)
    .bind(e.approved_fingerprint)
    .bind(e.collision_state)
    .bind(e.ordinal)
    .execute(&mut *conn)
    .await?;
    Ok(result.last_insert_rowid())
}

/// Fetch a plan row by public UUID.
pub async fn get_plan_by_public_id(
    conn: &mut SqliteConnection,
    public_id: &str,
) -> DbResult<UpdatePlanRow> {
    fetch_plan(conn, Some(public_id), None).await
}

/// Fetch a plan row by integer row_id.
pub async fn get_plan_by_row_id(
    conn: &mut SqliteConnection,
    row_id: i64,
) -> DbResult<UpdatePlanRow> {
    fetch_plan(conn, None, Some(row_id)).await
}

pub(super) async fn fetch_plan(
    conn: &mut SqliteConnection,
    public_id: Option<&str>,
    row_id: Option<i64>,
) -> DbResult<UpdatePlanRow> {
    let row: Option<(
        i64,
        String,
        i64,
        Option<i64>,
        i64,
        String,
        String,
        i64,
        i64,
        i64,
        i64,
        i64,
        Option<i64>,
        i64,
        String,
    )> = if let Some(pid) = public_id {
        sqlx::query_as(
            "SELECT row_id, public_id, project_row_id, base_snapshot_row_id,
                        target_membership_revision_row_id, state, content_digest,
                        session_count, item_count, source_frame_count, source_byte_count,
                        remaining_session_count, next_session_row_id, actor_row_id, created_at
                 FROM materialization_update_plan WHERE public_id = ?",
        )
        .bind(pid)
        .fetch_optional(&mut *conn)
        .await?
    } else {
        sqlx::query_as(
            "SELECT row_id, public_id, project_row_id, base_snapshot_row_id,
                        target_membership_revision_row_id, state, content_digest,
                        session_count, item_count, source_frame_count, source_byte_count,
                        remaining_session_count, next_session_row_id, actor_row_id, created_at
                 FROM materialization_update_plan WHERE row_id = ?",
        )
        .bind(row_id.unwrap_or(0))
        .fetch_optional(&mut *conn)
        .await?
    };

    row.map(
        |(
            rid,
            pub_id,
            proj,
            base,
            target,
            state,
            digest,
            sess,
            items,
            frames,
            bytes,
            remaining,
            next,
            actor,
            created,
        )| {
            UpdatePlanRow {
                row_id: rid,
                public_id: pub_id,
                project_row_id: proj,
                base_snapshot_row_id: base,
                target_membership_revision_row_id: target,
                state,
                content_digest: digest,
                session_count: sess,
                item_count: items,
                source_frame_count: frames,
                source_byte_count: bytes,
                remaining_session_count: remaining,
                next_session_row_id: next,
                actor_row_id: actor,
                created_at: created,
            }
        },
    )
    .ok_or_else(|| {
        let key =
            public_id.map_or_else(|| format!("row_id={}", row_id.unwrap_or(0)), ToOwned::to_owned);
        DbError::NotFound(format!("materialization_update_plan {key}"))
    })
}

/// Read a plan's state by row id. `None` when no such row exists.
///
/// # Errors
/// Returns [`DbError::Database`] on query failure.
pub async fn plan_state(conn: &mut SqliteConnection, plan_row_id: i64) -> DbResult<Option<String>> {
    Ok(sqlx::query_scalar("SELECT state FROM materialization_update_plan WHERE row_id = ?")
        .bind(plan_row_id)
        .fetch_optional(&mut *conn)
        .await?)
}

/// CAS state transition.
pub async fn transition_plan_state(
    conn: &mut SqliteConnection,
    plan_row_id: i64,
    expected_state: &str,
    new_state: &str,
) -> DbResult<()> {
    let result = sqlx::query(
        "UPDATE materialization_update_plan SET state = ?
         WHERE row_id = ? AND state = ?",
    )
    .bind(new_state)
    .bind(plan_row_id)
    .bind(expected_state)
    .execute(&mut *conn)
    .await?;

    if result.rows_affected() == 0 {
        Err(DbError::CasFailed(format!(
            "plan {plan_row_id}: {expected_state} → {new_state} CAS failed"
        )))
    } else {
        Ok(())
    }
}

/// Count collision entries for a plan.
pub async fn count_conflicts(conn: &mut SqliteConnection, plan_row_id: i64) -> DbResult<i64> {
    let row: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM materialization_plan_entry
         WHERE plan_row_id = ? AND collision_state = 'collision'",
    )
    .bind(plan_row_id)
    .fetch_one(&mut *conn)
    .await?;
    Ok(row.0)
}

// ── Plan pagination ───────────────────────────────────────────────────────────

/// List plan sessions ordered by ordinal.
pub async fn list_plan_sessions(
    conn: &mut SqliteConnection,
    plan_row_id: i64,
    after_ordinal: Option<i64>,
    limit: i64,
) -> DbResult<Vec<PlanSessionRow>> {
    let rows: Vec<(i64, String, i64)> = match after_ordinal {
        None => {
            sqlx::query_as(
                "SELECT mups.session_row_id, s.public_id, mups.ordinal
             FROM materialization_update_plan_session mups
             INNER JOIN session s ON s.row_id = mups.session_row_id
             WHERE mups.plan_row_id = ?
             ORDER BY mups.ordinal ASC LIMIT ?",
            )
            .bind(plan_row_id)
            .bind(limit)
            .fetch_all(&mut *conn)
            .await?
        }
        Some(after) => {
            sqlx::query_as(
                "SELECT mups.session_row_id, s.public_id, mups.ordinal
             FROM materialization_update_plan_session mups
             INNER JOIN session s ON s.row_id = mups.session_row_id
             WHERE mups.plan_row_id = ? AND mups.ordinal > ?
             ORDER BY mups.ordinal ASC LIMIT ?",
            )
            .bind(plan_row_id)
            .bind(after)
            .bind(limit)
            .fetch_all(&mut *conn)
            .await?
        }
    };
    Ok(rows
        .into_iter()
        .map(|(sess, pub_id, ord)| PlanSessionRow {
            session_row_id: sess,
            session_public_id: pub_id,
            ordinal: ord,
        })
        .collect())
}

/// List plan entries ordered by ordinal (all or collision-filtered).
pub async fn list_plan_entries(
    conn: &mut SqliteConnection,
    plan_row_id: i64,
    after_ordinal: Option<i64>,
    limit: i64,
) -> DbResult<Vec<PlanEntryRow>> {
    list_entries_filtered(conn, plan_row_id, None, after_ordinal, limit).await
}

/// List only collision entries.
pub async fn list_conflict_entries(
    conn: &mut SqliteConnection,
    plan_row_id: i64,
    after_ordinal: Option<i64>,
    limit: i64,
) -> DbResult<Vec<PlanEntryRow>> {
    list_entries_filtered(conn, plan_row_id, Some("collision"), after_ordinal, limit).await
}

pub(super) async fn list_entries_filtered(
    conn: &mut SqliteConnection,
    plan_row_id: i64,
    collision_state: Option<&str>,
    after_ordinal: Option<i64>,
    limit: i64,
) -> DbResult<Vec<PlanEntryRow>> {
    let rows: Vec<(i64, String, i64, i64, i64, i64, String, String, String, i64)> =
        match (collision_state, after_ordinal) {
            (None, None) => {
                sqlx::query_as(
                    "SELECT row_id, public_id, plan_row_id, session_row_id, frame_row_id,
                        destination_root_row_id, relative_path, approved_fingerprint,
                        collision_state, ordinal
                 FROM materialization_plan_entry WHERE plan_row_id = ?
                 ORDER BY ordinal ASC LIMIT ?",
                )
                .bind(plan_row_id)
                .bind(limit)
                .fetch_all(&mut *conn)
                .await?
            }
            (None, Some(after)) => {
                sqlx::query_as(
                    "SELECT row_id, public_id, plan_row_id, session_row_id, frame_row_id,
                        destination_root_row_id, relative_path, approved_fingerprint,
                        collision_state, ordinal
                 FROM materialization_plan_entry WHERE plan_row_id = ? AND ordinal > ?
                 ORDER BY ordinal ASC LIMIT ?",
                )
                .bind(plan_row_id)
                .bind(after)
                .bind(limit)
                .fetch_all(&mut *conn)
                .await?
            }
            (Some(coll), None) => {
                sqlx::query_as(
                    "SELECT row_id, public_id, plan_row_id, session_row_id, frame_row_id,
                        destination_root_row_id, relative_path, approved_fingerprint,
                        collision_state, ordinal
                 FROM materialization_plan_entry
                 WHERE plan_row_id = ? AND collision_state = ?
                 ORDER BY ordinal ASC LIMIT ?",
                )
                .bind(plan_row_id)
                .bind(coll)
                .bind(limit)
                .fetch_all(&mut *conn)
                .await?
            }
            (Some(coll), Some(after)) => {
                sqlx::query_as(
                    "SELECT row_id, public_id, plan_row_id, session_row_id, frame_row_id,
                        destination_root_row_id, relative_path, approved_fingerprint,
                        collision_state, ordinal
                 FROM materialization_plan_entry
                 WHERE plan_row_id = ? AND collision_state = ? AND ordinal > ?
                 ORDER BY ordinal ASC LIMIT ?",
                )
                .bind(plan_row_id)
                .bind(coll)
                .bind(after)
                .bind(limit)
                .fetch_all(&mut *conn)
                .await?
            }
        };

    Ok(rows
        .into_iter()
        .map(|(rid, pub_id, plan, sess, frame, dest, path, fp, coll, ord)| PlanEntryRow {
            row_id: rid,
            public_id: pub_id,
            plan_row_id: plan,
            session_row_id: sess,
            frame_row_id: frame,
            destination_root_row_id: dest,
            relative_path: path,
            approved_fingerprint: fp,
            collision_state: coll,
            ordinal: ord,
        })
        .collect())
}

/// List overlay mappings ordered by ordinal.
pub async fn list_overlay_mappings(
    conn: &mut SqliteConnection,
    plan_row_id: i64,
    after_ordinal: Option<i64>,
    limit: i64,
) -> DbResult<Vec<OverlayMappingRow>> {
    let rows: Vec<(i64, String, Option<i64>, Option<String>, Option<String>, i64)> =
        match after_ordinal {
            None => {
                sqlx::query_as(
                    "SELECT mom.predecessor_entry_row_id, me.public_id,
                        mom.replacement_plan_entry_row_id, mpe.public_id,
                        mom.exclusion_reason_code, mom.ordinal
                 FROM materialization_plan_overlay_mapping mom
                 INNER JOIN materialized_entry me ON me.row_id = mom.predecessor_entry_row_id
                 LEFT JOIN materialization_plan_entry mpe
                     ON mpe.row_id = mom.replacement_plan_entry_row_id
                 WHERE mom.plan_row_id = ?
                 ORDER BY mom.ordinal ASC LIMIT ?",
                )
                .bind(plan_row_id)
                .bind(limit)
                .fetch_all(&mut *conn)
                .await?
            }
            Some(after) => {
                sqlx::query_as(
                    "SELECT mom.predecessor_entry_row_id, me.public_id,
                        mom.replacement_plan_entry_row_id, mpe.public_id,
                        mom.exclusion_reason_code, mom.ordinal
                 FROM materialization_plan_overlay_mapping mom
                 INNER JOIN materialized_entry me ON me.row_id = mom.predecessor_entry_row_id
                 LEFT JOIN materialization_plan_entry mpe
                     ON mpe.row_id = mom.replacement_plan_entry_row_id
                 WHERE mom.plan_row_id = ? AND mom.ordinal > ?
                 ORDER BY mom.ordinal ASC LIMIT ?",
                )
                .bind(plan_row_id)
                .bind(after)
                .bind(limit)
                .fetch_all(&mut *conn)
                .await?
            }
        };

    Ok(rows
        .into_iter()
        .map(|(pred, pred_pub, repl, repl_pub, excl, ord)| OverlayMappingRow {
            predecessor_entry_row_id: pred,
            predecessor_entry_public_id: pred_pub,
            replacement_plan_entry_row_id: repl,
            replacement_plan_entry_public_id: repl_pub,
            exclusion_reason_code: excl,
            ordinal: ord,
        })
        .collect())
}

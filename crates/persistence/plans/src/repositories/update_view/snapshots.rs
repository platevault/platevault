// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

// ── Snapshot writes ───────────────────────────────────────────────────────────

/// Parameters for inserting a `materialized_entry` row.
pub struct InsertMaterializedEntry<'a> {
    pub public_id: &'a str,
    pub project_row_id: i64,
    pub first_snapshot_row_id: i64,
    pub source_session_row_id: i64,
    pub source_frame_row_id: i64,
    pub destination_root_row_id: i64,
    pub relative_path: &'a str,
    pub content_fingerprint: Option<&'a str>,
    pub created_by_plan_row_id: i64,
    pub created_sequence: i64,
    pub created_at: &'a str,
}

/// Insert a `materialized_entry` row. Returns `row_id`.
pub async fn insert_materialized_entry(
    conn: &mut SqliteConnection,
    e: InsertMaterializedEntry<'_>,
) -> DbResult<i64> {
    let result = sqlx::query(
        "INSERT INTO materialized_entry (
             public_id, project_row_id, first_snapshot_row_id,
             source_session_row_id, source_frame_row_id,
             destination_root_row_id, relative_path, content_fingerprint,
             created_by_plan_row_id, created_sequence, created_at
         ) VALUES (?,?,?, ?,?, ?,?,?, ?,?,?)",
    )
    .bind(e.public_id)
    .bind(e.project_row_id)
    .bind(e.first_snapshot_row_id)
    .bind(e.source_session_row_id)
    .bind(e.source_frame_row_id)
    .bind(e.destination_root_row_id)
    .bind(e.relative_path)
    .bind(e.content_fingerprint)
    .bind(e.created_by_plan_row_id)
    .bind(e.created_sequence)
    .bind(e.created_at)
    .execute(&mut *conn)
    .await?;
    Ok(result.last_insert_rowid())
}

/// Parameters for inserting a `project_materialization_snapshot` row.
pub struct InsertMatSnapshot<'a> {
    pub public_id: &'a str,
    pub project_row_id: i64,
    pub membership_revision_row_id: i64,
    pub predecessor_snapshot_row_id: Option<i64>,
    pub applied_plan_row_id: i64,
    pub entry_count: i64,
    pub session_count: i64,
    pub created_sequence: i64,
    pub created_at: &'a str,
}

/// Insert a `project_materialization_snapshot` row. Returns `row_id`.
pub async fn insert_mat_snapshot(
    conn: &mut SqliteConnection,
    s: InsertMatSnapshot<'_>,
) -> DbResult<i64> {
    let result = sqlx::query(
        "INSERT INTO project_materialization_snapshot (
             public_id, project_row_id, membership_revision_row_id,
             predecessor_snapshot_row_id, applied_plan_row_id,
             entry_count, session_count, created_sequence, created_at
         ) VALUES (?,?,?, ?,?, ?,?,?,?)",
    )
    .bind(s.public_id)
    .bind(s.project_row_id)
    .bind(s.membership_revision_row_id)
    .bind(s.predecessor_snapshot_row_id)
    .bind(s.applied_plan_row_id)
    .bind(s.entry_count)
    .bind(s.session_count)
    .bind(s.created_sequence)
    .bind(s.created_at)
    .execute(&mut *conn)
    .await?;
    Ok(result.last_insert_rowid())
}

/// Insert a `project_materialization_snapshot_session` row.
pub async fn insert_snapshot_session(
    conn: &mut SqliteConnection,
    snapshot_row_id: i64,
    session_row_id: i64,
    ordinal: i64,
) -> DbResult<()> {
    sqlx::query(
        "INSERT INTO project_materialization_snapshot_session
             (snapshot_row_id, session_row_id, ordinal) VALUES (?,?,?)",
    )
    .bind(snapshot_row_id)
    .bind(session_row_id)
    .bind(ordinal)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Insert a `project_materialization_snapshot_entry` row.
pub async fn insert_snapshot_entry(
    conn: &mut SqliteConnection,
    snapshot_row_id: i64,
    entry_row_id: i64,
    ordinal: i64,
) -> DbResult<()> {
    sqlx::query(
        "INSERT INTO project_materialization_snapshot_entry
             (snapshot_row_id, entry_row_id, ordinal) VALUES (?,?,?)",
    )
    .bind(snapshot_row_id)
    .bind(entry_row_id)
    .bind(ordinal)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Advance `materialization_head_snapshot_row_id` via CAS.
pub async fn advance_materialization_head(
    conn: &mut SqliteConnection,
    project_row_id: i64,
    new_snapshot_row_id: i64,
    expected_generation: i64,
    accepted_sequence: i64,
) -> DbResult<()> {
    let result = sqlx::query(
        "UPDATE spec062_project
         SET materialization_head_snapshot_row_id = ?,
             materialization_head_generation = materialization_head_generation + 1
         WHERE row_id = ? AND materialization_head_generation = ?",
    )
    .bind(new_snapshot_row_id)
    .bind(project_row_id)
    .bind(expected_generation)
    .execute(&mut *conn)
    .await?;

    if result.rows_affected() == 0 {
        return Err(DbError::CasFailed(format!(
            "project {project_row_id} mat head CAS failed at gen {expected_generation}"
        )));
    }

    let new_gen = expected_generation + 1;
    let _ = sqlx::query(
        "INSERT INTO project_materialization_head_history
             (project_row_id, generation, head_snapshot_row_id, accepted_sequence)
         VALUES (?,?,?,?)",
    )
    .bind(project_row_id)
    .bind(new_gen)
    .bind(new_snapshot_row_id)
    .bind(accepted_sequence)
    .execute(&mut *conn)
    .await;

    Ok(())
}

// ── Install-intent and journal ────────────────────────────────────────────────

/// Upsert a `materialization_install_intent` row in `prepared` state.
pub async fn upsert_install_intent(
    conn: &mut SqliteConnection,
    plan_item_row_id: i64,
    plan_row_id: i64,
    collision_key: &str,
    canonical_destination: &str,
    approved_fingerprint: &str,
    ownership_token: &str,
    command_row_id: i64,
    lease_owner: &str,
    lease_generation: i64,
    now: &str,
) -> DbResult<()> {
    sqlx::query(
        "INSERT INTO materialization_install_intent (
             plan_item_row_id, plan_row_id, collision_key, canonical_destination,
             approved_fingerprint, ownership_token, command_row_id,
             lease_owner, lease_generation, state, updated_at
         ) VALUES (?,?,?,?, ?,?,?, ?,?,'prepared',?)
         ON CONFLICT(plan_item_row_id) DO UPDATE SET
             ownership_token = excluded.ownership_token,
             command_row_id  = excluded.command_row_id,
             lease_owner     = excluded.lease_owner,
             lease_generation= excluded.lease_generation,
             state           = 'prepared',
             updated_at      = excluded.updated_at",
    )
    .bind(plan_item_row_id)
    .bind(plan_row_id)
    .bind(collision_key)
    .bind(canonical_destination)
    .bind(approved_fingerprint)
    .bind(ownership_token)
    .bind(command_row_id)
    .bind(lease_owner)
    .bind(lease_generation)
    .bind(now)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Mark an install intent as `installed`.
pub async fn mark_intent_installed(
    conn: &mut SqliteConnection,
    plan_item_row_id: i64,
    lease_owner: &str,
    lease_generation: i64,
    now: &str,
) -> DbResult<()> {
    sqlx::query(
        "UPDATE materialization_install_intent
         SET state = 'installed', updated_at = ?
         WHERE plan_item_row_id = ? AND lease_owner = ? AND lease_generation = ?",
    )
    .bind(now)
    .bind(plan_item_row_id)
    .bind(lease_owner)
    .bind(lease_generation)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Insert a `materialization_item_journal` row and advance intent to `journaled`.
pub async fn complete_item_journal(
    conn: &mut SqliteConnection,
    plan_item_row_id: i64,
    plan_row_id: i64,
    operation_command_row_id: i64,
    resulting_entry_row_id: i64,
    destination_root_row_id: i64,
    relative_path: &str,
    content_fingerprint: &str,
    lease_owner: &str,
    lease_generation: i64,
    now: &str,
) -> DbResult<()> {
    sqlx::query(
        "INSERT INTO materialization_item_journal (
             plan_item_row_id, plan_row_id, operation_command_row_id,
             resulting_entry_row_id, destination_root_row_id, relative_path,
             content_fingerprint, lease_owner, lease_generation, completed_at
         ) VALUES (?,?,?, ?,?,?, ?,?,?,?)",
    )
    .bind(plan_item_row_id)
    .bind(plan_row_id)
    .bind(operation_command_row_id)
    .bind(resulting_entry_row_id)
    .bind(destination_root_row_id)
    .bind(relative_path)
    .bind(content_fingerprint)
    .bind(lease_owner)
    .bind(lease_generation)
    .bind(now)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "UPDATE materialization_install_intent SET state = 'journaled', updated_at = ?
         WHERE plan_item_row_id = ?",
    )
    .bind(now)
    .bind(plan_item_row_id)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Fetch journal entries for a plan.
pub async fn list_journal_entries(
    conn: &mut SqliteConnection,
    plan_row_id: i64,
) -> DbResult<Vec<(i64, i64, String, String)>> {
    let rows: Vec<(i64, i64, String, String)> = sqlx::query_as(
        "SELECT plan_item_row_id, resulting_entry_row_id, relative_path, content_fingerprint
         FROM materialization_item_journal WHERE plan_row_id = ?",
    )
    .bind(plan_row_id)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows)
}

/// Fetch incomplete intents (prepared or installed) for recovery.
pub async fn list_incomplete_intents(
    conn: &mut SqliteConnection,
    plan_row_id: i64,
) -> DbResult<Vec<(i64, String, String, String, String, i64)>> {
    let rows: Vec<(i64, String, String, String, String, i64)> = sqlx::query_as(
        "SELECT plan_item_row_id, collision_key, canonical_destination,
                approved_fingerprint, ownership_token, lease_generation
         FROM materialization_install_intent
         WHERE plan_row_id = ? AND state IN ('prepared','installed')",
    )
    .bind(plan_row_id)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows)
}

// ── Actor / command helpers ───────────────────────────────────────────────────

/// Find or create a `spec062_actor` row. Returns `row_id`.
pub async fn ensure_actor(
    conn: &mut SqliteConnection,
    public_id: &str,
    now: &str,
) -> DbResult<i64> {
    let result =
        sqlx::query("INSERT OR IGNORE INTO spec062_actor (public_id, created_at) VALUES (?,?)")
            .bind(public_id)
            .bind(now)
            .execute(&mut *conn)
            .await?;
    if result.rows_affected() > 0 {
        return Ok(result.last_insert_rowid());
    }
    let row: (i64,) = sqlx::query_as("SELECT row_id FROM spec062_actor WHERE public_id = ?")
        .bind(public_id)
        .fetch_one(&mut *conn)
        .await?;
    Ok(row.0)
}

/// Insert a `command_execution` row in `executing` state. Returns `row_id`.
pub async fn ensure_command(
    conn: &mut SqliteConnection,
    public_id: &str,
    actor_row_id: i64,
    operation: &str,
    now: &str,
) -> DbResult<i64> {
    let result = sqlx::query(
        "INSERT OR IGNORE INTO command_execution (
             public_id, actor_row_id, operation, canonical_payload_digest,
             state, state_version, lease_generation, created_at
         ) VALUES (?,?,?,'n/a','executing',0,0,?)",
    )
    .bind(public_id)
    .bind(actor_row_id)
    .bind(operation)
    .bind(now)
    .execute(&mut *conn)
    .await?;
    if result.rows_affected() > 0 {
        return Ok(result.last_insert_rowid());
    }
    let row: (i64,) = sqlx::query_as("SELECT row_id FROM command_execution WHERE public_id = ?")
        .bind(public_id)
        .fetch_one(&mut *conn)
        .await?;
    Ok(row.0)
}

// ── Public-id resolution helpers ─────────────────────────────────────────────

/// Fetch `public_id` of a `session` by `row_id`.
pub async fn session_public_id(conn: &mut SqliteConnection, row_id: i64) -> DbResult<String> {
    let row: (String,) = sqlx::query_as("SELECT public_id FROM session WHERE row_id = ?")
        .bind(row_id)
        .fetch_one(&mut *conn)
        .await?;
    Ok(row.0)
}

/// Fetch `public_id` of a `project_membership_revision` by `row_id`.
pub async fn revision_public_id(conn: &mut SqliteConnection, row_id: i64) -> DbResult<String> {
    let row: (String,) =
        sqlx::query_as("SELECT public_id FROM project_membership_revision WHERE row_id = ?")
            .bind(row_id)
            .fetch_one(&mut *conn)
            .await?;
    Ok(row.0)
}

/// Fetch `public_id` of a `project_materialization_snapshot` by `row_id`.
pub async fn snapshot_public_id(conn: &mut SqliteConnection, row_id: i64) -> DbResult<String> {
    let row: (String,) =
        sqlx::query_as("SELECT public_id FROM project_materialization_snapshot WHERE row_id = ?")
            .bind(row_id)
            .fetch_one(&mut *conn)
            .await?;
    Ok(row.0)
}

/// Fetch `public_id` of a `spec062_actor` by `row_id`.
pub async fn actor_public_id(conn: &mut SqliteConnection, row_id: i64) -> DbResult<String> {
    let row: (String,) = sqlx::query_as("SELECT public_id FROM spec062_actor WHERE row_id = ?")
        .bind(row_id)
        .fetch_one(&mut *conn)
        .await?;
    Ok(row.0)
}

/// Fetch `public_id` of a `spec062_project` by `row_id`.
pub async fn project_public_id(conn: &mut SqliteConnection, row_id: i64) -> DbResult<String> {
    let row: (String,) = sqlx::query_as("SELECT public_id FROM spec062_project WHERE row_id = ?")
        .bind(row_id)
        .fetch_one(&mut *conn)
        .await?;
    Ok(row.0)
}

/// Count sessions in the base snapshot's materialized-session set.
pub async fn count_base_snapshot_sessions(
    conn: &mut SqliteConnection,
    base_snapshot_row_id: Option<i64>,
) -> DbResult<i64> {
    let Some(snap) = base_snapshot_row_id else {
        return Ok(0);
    };
    let row: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM project_materialization_snapshot_session
         WHERE snapshot_row_id = ?",
    )
    .bind(snap)
    .fetch_one(&mut *conn)
    .await?;
    Ok(row.0)
}

/// List base snapshot sessions ordered by ordinal.
pub async fn list_base_snapshot_sessions(
    conn: &mut SqliteConnection,
    base_snapshot_row_id: i64,
) -> DbResult<Vec<i64>> {
    let rows: Vec<(i64,)> = sqlx::query_as(
        "SELECT session_row_id FROM project_materialization_snapshot_session
         WHERE snapshot_row_id = ? ORDER BY ordinal ASC",
    )
    .bind(base_snapshot_row_id)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows.into_iter().map(|(s,)| s).collect())
}

/// List plan sessions for finalize (to add to successor snapshot).
pub async fn list_plan_session_row_ids(
    conn: &mut SqliteConnection,
    plan_row_id: i64,
) -> DbResult<Vec<i64>> {
    let rows: Vec<(i64,)> = sqlx::query_as(
        "SELECT session_row_id FROM materialization_update_plan_session
         WHERE plan_row_id = ? ORDER BY ordinal ASC",
    )
    .bind(plan_row_id)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows.into_iter().map(|(s,)| s).collect())
}

/// Fetch plan item details needed for snapshot entry creation.
pub async fn get_plan_item_details(
    conn: &mut SqliteConnection,
    item_row_id: i64,
) -> DbResult<(i64, i64, i64)> {
    let row: (i64, i64, i64) = sqlx::query_as(
        "SELECT session_row_id, frame_row_id, destination_root_row_id
         FROM materialization_plan_entry WHERE row_id = ?",
    )
    .bind(item_row_id)
    .fetch_one(&mut *conn)
    .await?;
    Ok(row)
}

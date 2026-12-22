// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

#[derive(Debug, FromRow)]
pub(super) struct CommandRow {
    pub(super) row_id: i64,
    pub(super) public_id: String,
    pub(super) actor_row_id: i64,
    pub(super) operation: String,
    pub(super) canonical_payload_digest: String,
    pub(super) state: String,
    pub(super) state_version: i64,
    pub(super) lease_generation: i64,
    pub(super) lease_owner: Option<String>,
    pub(super) lease_expires_at: Option<String>,
    pub(super) response_json: Option<String>,
    pub(super) error_code: Option<String>,
    pub(super) finished_at: Option<String>,
    pub(super) recovery_terminal_outcome: Option<String>,
    pub(super) recovery_response_json: Option<String>,
    pub(super) recovery_error_code: Option<String>,
    pub(super) recovery_expected_outbox_count: Option<i64>,
    pub(super) recovery_expected_outbox_digest: Option<String>,
}

impl CommandRow {
    pub(super) fn terminal(&self) -> Option<CommandTerminal> {
        Some(CommandTerminal {
            command_id: self.public_id.clone(),
            state: TerminalState::parse(&self.state)?,
            response_json: self.response_json.clone(),
            error_code: self.error_code.clone(),
            finished_at: self.finished_at.clone()?,
        })
    }
}

#[derive(Debug, FromRow)]
pub(super) struct RawOutboxRow {
    pub(super) row_id: i64,
    pub(super) public_id: String,
    pub(super) command_id: String,
    pub(super) event_ordinal: i64,
    pub(super) event_type: String,
    pub(super) payload_json: String,
    pub(super) occurred_at: String,
    pub(super) attempt_count: i64,
    pub(super) last_error: Option<String>,
}

impl From<RawOutboxRow> for OutboxRow {
    fn from(row: RawOutboxRow) -> Self {
        Self {
            row_id: row.row_id,
            public_id: row.public_id,
            command_id: row.command_id,
            event_ordinal: row.event_ordinal,
            event_type: row.event_type,
            payload_json: row.payload_json,
            occurred_at: row.occurred_at,
            attempt_count: row.attempt_count,
            last_error: row.last_error,
        }
    }
}

pub(super) async fn begin_immediate(
    connection: &mut sqlx::pool::PoolConnection<sqlx::Sqlite>,
) -> Result<()> {
    sqlx::query("BEGIN IMMEDIATE").execute(&mut **connection).await?;
    Ok(())
}

pub(super) async fn rollback_error<T>(
    connection: &mut sqlx::pool::PoolConnection<sqlx::Sqlite>,
    error: CommandLedgerError,
) -> Result<T> {
    let _ = sqlx::query("ROLLBACK").execute(&mut **connection).await;
    Err(error)
}

pub(super) async fn ensure_actor(
    connection: &mut sqlx::pool::PoolConnection<sqlx::Sqlite>,
    actor_id: &str,
    now: &str,
) -> Result<i64> {
    if actor_id.is_empty() {
        return Err(CommandLedgerError::InvalidInput("actor ID is empty".to_owned()));
    }
    sqlx::query(
        "INSERT INTO spec062_actor(public_id, created_at) VALUES (?, ?)
         ON CONFLICT(public_id) DO NOTHING",
    )
    .bind(actor_id)
    .bind(now)
    .execute(&mut **connection)
    .await?;
    let row: (i64,) = sqlx::query_as("SELECT row_id FROM spec062_actor WHERE public_id = ?")
        .bind(actor_id)
        .fetch_one(&mut **connection)
        .await?;
    Ok(row.0)
}

pub(super) async fn append_repository_change(
    connection: &mut sqlx::pool::PoolConnection<sqlx::Sqlite>,
    command_row_id: i64,
    now: &str,
) -> Result<i64> {
    let result =
        sqlx::query("INSERT INTO repository_change(command_row_id, created_at) VALUES (?, ?)")
            .bind(command_row_id)
            .bind(now)
            .execute(&mut **connection)
            .await?;
    Ok(result.last_insert_rowid())
}

pub(super) async fn load_command(
    connection: &mut sqlx::pool::PoolConnection<sqlx::Sqlite>,
    command_id: &str,
) -> Result<Option<CommandRow>> {
    Ok(sqlx::query_as::<_, CommandRow>(
        "SELECT row_id, public_id, actor_row_id, operation, canonical_payload_digest, state,
                state_version, lease_generation, lease_owner, lease_expires_at,
                response_json, error_code, finished_at, recovery_terminal_outcome,
                recovery_response_json, recovery_error_code, recovery_expected_outbox_count,
                recovery_expected_outbox_digest
         FROM command_execution WHERE public_id = ?",
    )
    .bind(command_id)
    .fetch_optional(&mut **connection)
    .await?)
}

/// Execute all finish steps within the open transaction. Returns the terminal
/// on success or an error that the caller should rollback.
#[allow(clippy::too_many_arguments)]
pub(super) async fn finish_transaction(
    connection: &mut sqlx::pool::PoolConnection<sqlx::Sqlite>,
    lease: &CommandLease,
    input: &TerminalInput,
    audit_outcome: AuditOutcome,
    response_json: Option<&str>,
    audit_payload: Option<String>,
    outbox_payloads: Vec<String>,
    outbox_digest: &str,
    now: &str,
) -> Result<CommandTerminal> {
    let Some(row) = load_command(connection, &lease.fence.command_id).await? else {
        return Err(CommandLedgerError::NotFound);
    };
    if let Some(terminal) = row.terminal() {
        return Ok(terminal);
    }
    validate_lease_preconditions(&row, lease, now)?;
    finish::guard_no_prior_evidence(connection, row.row_id).await?;
    finish::write_evidence_marker(
        connection,
        &row,
        audit_outcome,
        response_json,
        input.error_code.as_deref(),
        input.outbox.len(),
        outbox_digest,
        &lease.fence.lease_owner,
        lease.fence.lease_generation,
        now,
    )
    .await?;
    finish::write_audit_and_outbox(
        connection,
        &row,
        input,
        audit_outcome,
        audit_payload,
        outbox_payloads,
        now,
    )
    .await?;
    finish::verify_written_counts(connection, row.row_id, input.outbox.len()).await?;
    finish::commit_terminal_state(
        connection,
        row.row_id,
        input.state,
        response_json,
        input.error_code.as_deref(),
        &lease.fence.lease_owner,
        lease.fence.lease_generation,
        now,
    )
    .await?;
    Ok(CommandTerminal {
        command_id: lease.fence.command_id.clone(),
        state: input.state,
        response_json: response_json.map(str::to_owned),
        error_code: input.error_code.clone(),
        finished_at: now.to_owned(),
    })
}

/// Validate that the loaded row matches the presented lease.
pub(super) fn validate_lease_preconditions(
    row: &CommandRow,
    lease: &CommandLease,
    now: &str,
) -> Result<()> {
    if row.lease_owner.as_deref() != Some(&lease.fence.lease_owner)
        || row.lease_generation != lease.fence.lease_generation
        || row.state != "executing"
    {
        return Err(CommandLedgerError::StaleFence);
    }
    if !lease_is_active(row.lease_expires_at.as_deref(), now) {
        return Err(CommandLedgerError::LeaseExpired);
    }
    Ok(())
}

pub(super) async fn recover_expired_row(
    connection: &mut sqlx::pool::PoolConnection<sqlx::Sqlite>,
    row: &CommandRow,
    worker_id: &str,
    expiry: &str,
    now: &str,
) -> Result<ClaimOutcome> {
    let evidence = recovery::load_recovery_evidence(connection, row.row_id).await?;
    recovery::validate_evidence_shape(&evidence)?;

    if evidence.audit_rows.is_empty() && evidence.outbox_rows.is_empty() {
        recovery::validate_clean_execution(row)?;
    }

    if !evidence.audit_rows.is_empty() {
        let (state, response_json, error_code) =
            recovery::reconcile_discovered_evidence(row, &evidence)?;
        return recovery::commit_reconciled_terminal(
            connection,
            row,
            state,
            response_json.as_deref(),
            error_code.as_deref(),
            now,
        )
        .await;
    }

    recovery::reclaim_expired_lease(connection, row, worker_id, expiry, now).await
}

pub(super) fn validate_terminal(input: &TerminalInput) -> Result<()> {
    validate::validate_terminal(input)
}

pub(super) fn default_audit_outcome(state: TerminalState) -> AuditOutcome {
    match state {
        TerminalState::Applied => AuditOutcome::Applied,
        TerminalState::Refused => AuditOutcome::Refused,
        TerminalState::Failed => AuditOutcome::Failed,
    }
}

pub(super) fn audit_outcome_matches_state(outcome: AuditOutcome, state: TerminalState) -> bool {
    match state {
        TerminalState::Applied => matches!(outcome, AuditOutcome::Applied),
        TerminalState::Refused => matches!(outcome, AuditOutcome::Rejected | AuditOutcome::Refused),
        TerminalState::Failed => matches!(outcome, AuditOutcome::Failed),
    }
}

// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Durable command identity, lease fencing, terminal reconciliation, audit,
//! and the single trusted in-process outbox for Spec 062.
//!
//! The repository deliberately keeps command ownership in SQLite.  A caller
//! must acquire a [`CommandLease`] before doing domain work and pass that lease
//! to [`CommandLedger::finish`].  The same transaction writes the terminal
//! command result, one audit row, and its bounded outbox sequence.

#![allow(clippy::missing_errors_doc)]

use std::time::Duration;

use domain_core::ids::Timestamp;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use sqlx::{FromRow, SqlitePool};
use thiserror::Error;
use time::{format_description::well_known::Rfc3339, Duration as TimeDuration, OffsetDateTime};

mod finish;
mod recovery;
mod validate;

mod internals;
#[allow(clippy::wildcard_imports)]
use internals::*;
mod payload;
pub use payload::*;

const DEFAULT_LEASE_TTL: Duration = Duration::from_secs(30);
/// Prevents an accidentally unbounded command response from becoming a row.
pub const MAX_RESPONSE_BYTES: usize = 64 * 1024;
/// Event DTOs are intentionally small and bounded at this trusted boundary.
pub const MAX_OUTBOX_PAYLOAD_BYTES: usize = 16 * 1024;
/// A command may emit at most one bounded event sequence.
pub const MAX_OUTBOX_EVENTS: usize = 100;
const MAX_SAFE_STRING_BYTES: usize = 1024;

/// Errors returned by command-ledger operations.  Semantic errors are kept
/// separate from `persistence_core::DbError` so callers can project safe contract codes
/// without parsing SQLite's diagnostic text.
#[derive(Debug, Error)]
pub enum CommandLedgerError {
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
    #[error("idempotency.payload_mismatch")]
    PayloadMismatch,
    #[error("operation.in_progress")]
    InProgress,
    #[error("command lease fence is stale")]
    StaleFence,
    #[error("command lease has expired")]
    LeaseExpired,
    #[error("command terminal result is already recorded")]
    AlreadyTerminal,
    #[error("ambiguous command recovery; refusing to execute again")]
    AmbiguousRecovery,
    #[error("command not found")]
    NotFound,
    #[error("invalid command ledger input: {0}")]
    InvalidInput(String),
}

pub type Result<T> = std::result::Result<T, CommandLedgerError>;

/// Input identity for a command claim.  `payload` is canonicalized before it
/// is digested, so object key order cannot change command identity.
#[derive(Clone, Debug)]
pub struct CommandRequest {
    pub command_id: String,
    pub actor_id: String,
    pub operation: String,
    pub payload: Value,
    pub worker_id: String,
}

impl CommandRequest {
    #[must_use]
    pub fn new(
        command_id: impl Into<String>,
        actor_id: impl Into<String>,
        operation: impl Into<String>,
        payload: Value,
        worker_id: impl Into<String>,
    ) -> Self {
        Self {
            command_id: command_id.into(),
            actor_id: actor_id.into(),
            operation: operation.into(),
            payload,
            worker_id: worker_id.into(),
        }
    }

    fn digest(&self) -> Result<String> {
        canonical_payload_digest(&self.actor_id, &self.operation, &self.payload)
    }
}

/// The database-owned fencing token.  The owner is intentionally part of this
/// type even though the portable contract only exposes command ID and
/// generation; it prevents a worker from presenting another worker's token.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommandFence {
    pub command_id: String,
    pub lease_owner: String,
    pub lease_generation: i64,
}

/// An acquired command lease.  `state_version` is an optimistic CAS token for
/// heartbeat updates; generation + owner remain the irreversible-effect fence.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommandLease {
    pub fence: CommandFence,
    pub state_version: i64,
    pub lease_expires_at: String,
    pub heartbeat_at: String,
}

impl CommandLease {
    #[must_use]
    pub fn command_id(&self) -> &str {
        &self.fence.command_id
    }

    #[must_use]
    pub fn lease_generation(&self) -> i64 {
        self.fence.lease_generation
    }
}

/// Claim result.  Replays and live executions are values, not failures, so a
/// transport can project the stable idempotency error codes without inspecting
/// an exception string.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ClaimOutcome {
    Claimed(CommandLease),
    Replayed(CommandTerminal),
    PayloadMismatch,
    InProgress { command_id: String, operation: String },
}

/// The terminal command result stored in `command_execution`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommandTerminal {
    pub command_id: String,
    pub state: TerminalState,
    pub response_json: Option<String>,
    pub error_code: Option<String>,
    pub finished_at: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TerminalState {
    Applied,
    Refused,
    Failed,
}

impl TerminalState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Applied => "applied",
            Self::Refused => "refused",
            Self::Failed => "failed",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "applied" => Some(Self::Applied),
            "refused" => Some(Self::Refused),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }
}

/// The audit vocabulary is intentionally wider than the command state
/// vocabulary.  A rejected review decision is a refused command at the
/// transport boundary, but must remain `rejected` in the immutable audit log.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AuditOutcome {
    Applied,
    Rejected,
    Refused,
    Failed,
}

impl AuditOutcome {
    fn as_str(self) -> &'static str {
        match self {
            Self::Applied => "applied",
            Self::Rejected => "rejected",
            Self::Refused => "refused",
            Self::Failed => "failed",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "applied" => Some(Self::Applied),
            "rejected" => Some(Self::Rejected),
            "refused" => Some(Self::Refused),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }

    fn command_state(self) -> TerminalState {
        match self {
            Self::Applied => TerminalState::Applied,
            Self::Rejected | Self::Refused => TerminalState::Refused,
            Self::Failed => TerminalState::Failed,
        }
    }
}

/// One of the typed physical aggregate references required by the normalized
/// audit and outbox tables.  Exactly one reference is written per row.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AggregateRef {
    Operation(i64),
    Proposal(i64),
    Session(i64),
    PanelGroup(i64),
    Mosaic(i64),
    Project(i64),
    Handoff(i64),
}

impl AggregateRef {
    fn validate(self) -> Result<()> {
        let values = self.values();
        if values.into_iter().flatten().any(|id| id <= 0) {
            return Err(CommandLedgerError::InvalidInput(
                "aggregate row ID must be positive".to_owned(),
            ));
        }
        Ok(())
    }

    fn values(self) -> [Option<i64>; 7] {
        let mut values = [None; 7];
        match self {
            Self::Operation(id) => values[0] = Some(id),
            Self::Proposal(id) => values[1] = Some(id),
            Self::Session(id) => values[2] = Some(id),
            Self::PanelGroup(id) => values[3] = Some(id),
            Self::Mosaic(id) => values[4] = Some(id),
            Self::Project(id) => values[5] = Some(id),
            Self::Handoff(id) => values[6] = Some(id),
        }
        values
    }
}

/// Audit fields supplied by the trusted domain operation.  Actor and command
/// identity are always taken from the claimed command, never from this input.
#[derive(Clone, Debug)]
pub struct AuditInput {
    pub action: String,
    pub aggregate: AggregateRef,
    pub reason_code: String,
    pub payload: Option<Value>,
    /// Optional audit-only outcome.  When absent it follows the terminal
    /// command state (`refused` remains the default for rejected transport
    /// decisions); callers may set `Rejected` for review decisions.
    pub outcome: Option<AuditOutcome>,
}

impl AuditInput {
    #[must_use]
    pub fn new(
        action: impl Into<String>,
        aggregate: AggregateRef,
        reason_code: impl Into<String>,
    ) -> Self {
        Self {
            action: action.into(),
            aggregate,
            reason_code: reason_code.into(),
            payload: None,
            outcome: None,
        }
    }

    #[must_use]
    pub fn with_outcome(mut self, outcome: AuditOutcome) -> Self {
        self.outcome = Some(outcome);
        self
    }
}

/// One event in the transactional outbox sequence.  Ordinals are assigned by
/// [`CommandLedger::finish`], making retries naturally idempotent.
#[derive(Clone, Debug)]
pub struct OutboxInput {
    pub aggregate: AggregateRef,
    pub event_type: String,
    pub payload: Value,
}

impl OutboxInput {
    #[must_use]
    pub fn new(aggregate: AggregateRef, event_type: impl Into<String>, payload: Value) -> Self {
        Self { aggregate, event_type: event_type.into(), payload }
    }
}

/// Terminal data committed with the command result, audit row, and outbox.
#[derive(Clone, Debug)]
pub struct TerminalInput {
    pub state: TerminalState,
    pub response: Option<Value>,
    pub error_code: Option<String>,
    pub audit: AuditInput,
    pub outbox: Vec<OutboxInput>,
}

/// A safely projected, unpublished event returned by the bounded outbox poll.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OutboxRow {
    pub row_id: i64,
    pub public_id: String,
    pub command_id: String,
    pub event_ordinal: i64,
    pub event_type: String,
    pub payload_json: String,
    pub occurred_at: String,
    pub attempt_count: i64,
    pub last_error: Option<String>,
}

/// SQLite command-ledger repository.
#[derive(Clone)]
pub struct CommandLedger {
    pool: SqlitePool,
    lease_ttl: Duration,
}

impl CommandLedger {
    #[must_use]
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool, lease_ttl: DEFAULT_LEASE_TTL }
    }

    #[must_use]
    pub fn with_lease_ttl(pool: SqlitePool, lease_ttl: Duration) -> Self {
        Self { pool, lease_ttl }
    }

    #[must_use]
    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Claim a command or return its recorded/replayed state.
    pub async fn claim(&self, request: &CommandRequest) -> Result<ClaimOutcome> {
        self.claim_at(request, &Timestamp::now_iso()).await
    }

    /// Deterministic variant used by recovery tests and callers with a trusted
    /// clock.  `now` must be an RFC3339 timestamp in the same format as the DB.
    pub async fn claim_at(&self, request: &CommandRequest, now: &str) -> Result<ClaimOutcome> {
        let digest = request.digest()?;
        let lease_expires_at = add_ttl(now, self.lease_ttl)?;
        let mut connection = self.pool.acquire().await?;
        begin_immediate(&mut connection).await?;

        let actor_row_id = match ensure_actor(&mut connection, &request.actor_id, now).await {
            Ok(id) => id,
            Err(error) => return rollback_error(&mut connection, error).await,
        };
        let existing = match load_command(&mut connection, &request.command_id).await {
            Ok(row) => row,
            Err(error) => return rollback_error(&mut connection, error).await,
        };

        let outcome = if let Some(row) = existing {
            if row.actor_row_id != actor_row_id
                || row.operation != request.operation
                || row.canonical_payload_digest != digest
            {
                ClaimOutcome::PayloadMismatch
            } else if let Some(terminal) = row.terminal() {
                ClaimOutcome::Replayed(terminal)
            } else if lease_is_active(row.lease_expires_at.as_deref(), now) {
                ClaimOutcome::InProgress {
                    command_id: request.command_id.clone(),
                    operation: request.operation.clone(),
                }
            } else {
                match recover_expired_row(
                    &mut connection,
                    &row,
                    &request.worker_id,
                    &lease_expires_at,
                    now,
                )
                .await
                {
                    Ok(value) => value,
                    Err(error) => return rollback_error(&mut connection, error).await,
                }
            }
        } else {
            let result = sqlx::query(
                "INSERT INTO command_execution
                 (public_id, actor_row_id, operation, canonical_payload_digest, state,
                  state_version, lease_generation, lease_owner, lease_expires_at,
                  heartbeat_at, created_at, started_at)
                 VALUES (?, ?, ?, ?, 'executing', 1, 1, ?, ?, ?, ?, ?)",
            )
            .bind(&request.command_id)
            .bind(actor_row_id)
            .bind(&request.operation)
            .bind(&digest)
            .bind(&request.worker_id)
            .bind(&lease_expires_at)
            .bind(now)
            .bind(now)
            .execute(&mut *connection)
            .await;
            match result {
                Ok(result) => {
                    let row_id = result.last_insert_rowid();
                    if let Err(error) = append_repository_change(&mut connection, row_id, now).await
                    {
                        return rollback_error(&mut connection, error).await;
                    }
                    ClaimOutcome::Claimed(CommandLease {
                        fence: CommandFence {
                            command_id: request.command_id.clone(),
                            lease_owner: request.worker_id.clone(),
                            lease_generation: 1,
                        },
                        state_version: 1,
                        lease_expires_at,
                        heartbeat_at: now.to_owned(),
                    })
                }
                Err(error) => return rollback_error(&mut connection, error.into()).await,
            }
        };

        if let Err(error) = sqlx::query("COMMIT").execute(&mut *connection).await {
            return Err(error.into());
        }
        Ok(outcome)
    }

    /// Reclaim an expired command or reconcile an already committed outcome.
    /// This is an explicit alias for [`Self::claim`], retained to make recovery
    /// call sites read as a recovery operation.
    pub async fn recover(&self, request: &CommandRequest) -> Result<ClaimOutcome> {
        self.claim(request).await
    }

    /// Extend a lease using a state-version CAS.  A stale worker receives a
    /// stable fence error and cannot refresh a reclaimed execution.
    pub async fn heartbeat(&self, lease: &CommandLease) -> Result<CommandLease> {
        self.heartbeat_at(lease, &Timestamp::now_iso()).await
    }

    pub async fn heartbeat_at(&self, lease: &CommandLease, now: &str) -> Result<CommandLease> {
        let expiry = add_ttl(now, self.lease_ttl)?;
        let mut connection = self.pool.acquire().await?;
        begin_immediate(&mut connection).await?;
        let result = sqlx::query(
            "UPDATE command_execution
             SET state_version = state_version + 1, heartbeat_at = ?, lease_expires_at = ?
             WHERE public_id = ? AND state = 'executing' AND lease_owner = ?
               AND lease_generation = ? AND state_version = ? AND lease_expires_at > ?",
        )
        .bind(now)
        .bind(&expiry)
        .bind(&lease.fence.command_id)
        .bind(&lease.fence.lease_owner)
        .bind(lease.fence.lease_generation)
        .bind(lease.state_version)
        .bind(now)
        .execute(&mut *connection)
        .await;
        let result = match result {
            Ok(value) => value,
            Err(error) => return rollback_error(&mut connection, error.into()).await,
        };
        if result.rows_affected() != 1 {
            return rollback_error(&mut connection, CommandLedgerError::StaleFence).await;
        }
        let next = CommandLease {
            fence: lease.fence.clone(),
            state_version: lease.state_version + 1,
            lease_expires_at: expiry,
            heartbeat_at: now.to_owned(),
        };
        sqlx::query("COMMIT").execute(&mut *connection).await?;
        Ok(next)
    }

    /// Atomically publish one terminal result, exactly one audit row, and a
    /// bounded redacted outbox sequence.
    pub async fn finish(
        &self,
        lease: &CommandLease,
        input: &TerminalInput,
    ) -> Result<CommandTerminal> {
        self.finish_at(lease, input, &Timestamp::now_iso()).await
    }

    // CCN 11 tolerated: transaction orchestrator with preparation + commit/rollback.
    pub async fn finish_at(
        &self,
        lease: &CommandLease,
        input: &TerminalInput,
        now: &str,
    ) -> Result<CommandTerminal> {
        validate_terminal(input)?;
        let response_json = input.response.as_ref().map(canonical_json).transpose()?;
        let audit_payload = input.audit.payload.as_ref().map(safe_payload_json).transpose()?;
        let outbox_payloads: Vec<String> = input
            .outbox
            .iter()
            .map(|event| safe_payload_json(&event.payload))
            .collect::<Result<_>>()?;
        let outbox_digest = canonical_outbox_digest(&input.outbox, &outbox_payloads)?;
        let audit_outcome =
            input.audit.outcome.unwrap_or_else(|| default_audit_outcome(input.state));
        let mut connection = self.pool.acquire().await?;
        begin_immediate(&mut connection).await?;

        let result = finish_transaction(
            &mut connection,
            lease,
            input,
            audit_outcome,
            response_json.as_deref(),
            audit_payload,
            outbox_payloads,
            &outbox_digest,
            now,
        )
        .await;

        match result {
            Ok(terminal) => {
                sqlx::query("COMMIT").execute(&mut *connection).await?;
                Ok(terminal)
            }
            Err(e) => rollback_error(&mut connection, e).await,
        }
    }

    /// Poll unpublished events in deterministic `(occurred_at, row_id)` order.
    pub async fn poll_outbox(&self, limit: u32) -> Result<Vec<OutboxRow>> {
        let max_events = u32::try_from(MAX_OUTBOX_EVENTS).unwrap_or(u32::MAX);
        let limit = i64::from(limit.min(max_events));
        let rows = sqlx::query_as::<_, RawOutboxRow>(
            "SELECT o.row_id, o.public_id, c.public_id AS command_id, o.event_ordinal,
                    o.event_type, o.payload_json, o.occurred_at, o.attempt_count, o.last_error
             FROM outbox_event o JOIN command_execution c ON c.row_id = o.command_row_id
             WHERE o.published_at IS NULL ORDER BY o.occurred_at, o.row_id LIMIT ?",
        )
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(OutboxRow::from).collect())
    }

    /// Mark an event delivered.  Delivery fields are the only mutable outbox
    /// fields permitted by migration triggers.
    pub async fn mark_published(&self, row_id: i64, now: &str) -> Result<bool> {
        let result = sqlx::query(
            "UPDATE outbox_event SET published_at = ?, attempt_count = attempt_count + 1,
                    last_error = NULL WHERE row_id = ? AND published_at IS NULL",
        )
        .bind(now)
        .bind(row_id)
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    /// Record a bounded safe delivery failure without leaking raw diagnostics.
    pub async fn mark_delivery_failure(&self, row_id: i64, safe_code: &str) -> Result<bool> {
        let safe_code = bounded_safe_string(safe_code)?;
        let result = sqlx::query(
            "UPDATE outbox_event SET attempt_count = attempt_count + 1,
                    last_error = ? WHERE row_id = ? AND published_at IS NULL",
        )
        .bind(safe_code)
        .bind(row_id)
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected() == 1)
    }
}

#[cfg(test)]
mod tests;

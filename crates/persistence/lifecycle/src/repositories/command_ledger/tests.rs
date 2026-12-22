// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use std::sync::Arc;

use super::*;
use persistence_core::Database;
use serde_json::json;
use tokio::sync::Barrier;
use uuid::Uuid;

#[test]
fn lease_activity_ignores_rfc3339_rendering_differences() {
    let now = "2026-01-01T10:00:00Z";

    // Same instant as `now`, three legal renderings: none is still active.
    assert!(!lease_is_active(Some("2026-01-01T10:00:00Z"), now));
    assert!(!lease_is_active(Some("2026-01-01T12:00:00+02:00"), now));
    assert!(!lease_is_active(Some("2026-01-01T10:00:00.000000Z"), now));

    // Both expiries are one second past `now`, so both leases are live,
    // yet both sort BELOW `now` as strings — a string comparison steals
    // them.
    let negative_offset = "2026-01-01T05:00:01-05:00";
    let subsecond = "2026-01-01T10:00:00.5Z";
    assert!(negative_offset < now);
    assert!(subsecond < now);
    assert!(lease_is_active(Some(negative_offset), now));
    assert!(lease_is_active(Some(subsecond), now));
}

#[test]
fn an_unparseable_stored_expiry_counts_as_active() {
    assert!(lease_is_active(Some("not-a-timestamp"), "2026-01-01T12:00:00Z"));
    assert!(!lease_is_active(None, "2026-01-01T12:00:00Z"));
}

async fn database() -> Database {
    let db = persistence_core::test_support::setup_db().await;
    db
}

fn request(worker: &str) -> CommandRequest {
    CommandRequest::new(
        "00000000-0000-7000-8000-000000000101",
        "00000000-0000-7000-8000-000000000102",
        "session.test.apply",
        json!({ "b": 2, "a": 1 }),
        worker,
    )
}

async fn seed_session(db: &Database) {
    sqlx::query("INSERT INTO spec062_project (row_id, public_id, created_at) VALUES (1, 'project-1', '2026-01-01T00:00:00Z')")
        .execute(db.pool()).await.unwrap();
    sqlx::query("INSERT INTO repository_change(sequence, command_row_id, created_at) VALUES (1, NULL, '2026-01-01T00:00:00Z')")
        .execute(db.pool()).await.unwrap();
}

#[tokio::test]
async fn actor_bound_digest_is_order_independent() {
    let left = canonical_payload_digest("actor", "op", &json!({ "a": 1, "b": 2 })).unwrap();
    let right = canonical_payload_digest("actor", "op", &json!({ "b": 2, "a": 1 })).unwrap();
    assert_eq!(left, right);
    assert_ne!(left, canonical_payload_digest("other", "op", &json!({ "a": 1, "b": 2 })).unwrap());
}

#[tokio::test]
async fn claim_replay_mismatch_and_in_progress_are_global() {
    let db = database().await;
    let ledger = CommandLedger::with_lease_ttl(db.pool().clone(), Duration::from_secs(30));
    let first = ledger.claim_at(&request("worker-a"), "2026-01-01T00:00:00Z").await.unwrap();
    assert!(matches!(first, ClaimOutcome::Claimed(_)));
    let replay = ledger.claim_at(&request("worker-b"), "2026-01-01T00:00:01Z").await.unwrap();
    assert!(matches!(replay, ClaimOutcome::InProgress { .. }));
    let mut mismatch = request("worker-b");
    mismatch.payload = json!({ "a": 9 });
    let mismatch = ledger.claim_at(&mismatch, "2026-01-01T00:00:01Z").await.unwrap();
    assert!(matches!(mismatch, ClaimOutcome::PayloadMismatch));
}

#[tokio::test]
async fn independent_connections_share_global_command_identity() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("command-ledger.db");
    let url = format!("sqlite://{}?mode=rwc", path.display());
    let first_db = Database::connect(&url).await.unwrap();
    first_db.migrate_uncached().await.unwrap();
    let second_db = Database::connect(&url).await.unwrap();
    second_db.migrate().await.unwrap();
    let first_ledger = CommandLedger::new(first_db.pool().clone());
    let second_ledger = CommandLedger::new(second_db.pool().clone());
    assert!(matches!(
        first_ledger.claim_at(&request("worker-a"), "2026-01-01T00:00:00Z").await.unwrap(),
        ClaimOutcome::Claimed(_)
    ));
    assert!(matches!(
        second_ledger.claim_at(&request("worker-b"), "2026-01-01T00:00:01Z").await.unwrap(),
        ClaimOutcome::InProgress { .. }
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn independent_connections_race_has_one_winner_and_one_effect_sequence() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("command-ledger-race.db");
    let url = format!("sqlite://{}?mode=rwc", path.display());
    let first_db = Database::connect(&url).await.unwrap();
    first_db.migrate_uncached().await.unwrap();
    seed_session(&first_db).await;
    let second_db = Database::connect(&url).await.unwrap();
    second_db.migrate().await.unwrap();
    let first = CommandLedger::with_lease_ttl(first_db.pool().clone(), Duration::from_secs(30));
    let second = CommandLedger::with_lease_ttl(second_db.pool().clone(), Duration::from_secs(30));
    let barrier = Arc::new(Barrier::new(2));
    let first_barrier = Arc::clone(&barrier);
    let second_barrier = Arc::clone(&barrier);
    let first_task = {
        let ledger = first.clone();
        let command = request("worker-a");
        tokio::spawn(async move {
            first_barrier.wait().await;
            ledger.claim_at(&command, "2026-01-01T00:00:00Z").await
        })
    };
    let second_task = {
        let ledger = second.clone();
        let command = request("worker-b");
        tokio::spawn(async move {
            second_barrier.wait().await;
            ledger.claim_at(&command, "2026-01-01T00:00:00Z").await
        })
    };
    let first_result = first_task.await.unwrap().unwrap();
    let second_result = second_task.await.unwrap().unwrap();
    let (winning_ledger, winning_lease) = match (first_result, second_result) {
        (ClaimOutcome::Claimed(lease), ClaimOutcome::InProgress { .. }) => (first, lease),
        (ClaimOutcome::InProgress { .. }, ClaimOutcome::Claimed(lease)) => (second, lease),
        outcomes => panic!("expected exactly one winner, got {outcomes:?}"),
    };
    let terminal = TerminalInput {
        state: TerminalState::Applied,
        response: Some(json!({ "status": "applied" })),
        error_code: None,
        audit: AuditInput::new("session.race", AggregateRef::Project(1), "applied"),
        outbox: vec![OutboxInput::new(
            AggregateRef::Project(1),
            "session.race.applied",
            json!({ "status": "applied" }),
        )],
    };
    winning_ledger.finish_at(&winning_lease, &terminal, "2026-01-01T00:00:01Z").await.unwrap();
    assert!(matches!(
        winning_ledger.claim_at(&request("worker-c"), "2026-01-01T00:00:02Z").await.unwrap(),
        ClaimOutcome::Replayed(_)
    ));
    let counts: (i64, i64) = sqlx::query_as(
        "SELECT
             (SELECT COUNT(*) FROM audit_event WHERE command_row_id = c.row_id),
             (SELECT COUNT(*) FROM outbox_event WHERE command_row_id = c.row_id)
         FROM command_execution c WHERE c.public_id = ?",
    )
    .bind(request("worker-a").command_id)
    .fetch_one(winning_ledger.pool())
    .await
    .unwrap();
    assert_eq!(counts, (1, 1));
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn independent_connections_cover_reclaim_reconciliation_and_cardinality() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("command-ledger-concurrency.db");
    let url = format!("sqlite://{}?mode=rwc", path.display());
    let first_db = Database::connect(&url).await.unwrap();
    first_db.migrate_uncached().await.unwrap();
    seed_session(&first_db).await;
    let second_db = Database::connect(&url).await.unwrap();
    second_db.migrate().await.unwrap();
    let first = CommandLedger::with_lease_ttl(first_db.pool().clone(), Duration::from_secs(1));
    let second = CommandLedger::with_lease_ttl(second_db.pool().clone(), Duration::from_secs(1));

    let command = request("worker-a");
    let lease_a = match first.claim_at(&command, "2026-01-01T00:00:00Z").await.unwrap() {
        ClaimOutcome::Claimed(lease) => lease,
        outcome => panic!("expected first claim, got {outcome:?}"),
    };
    let mut mismatch = command.clone();
    mismatch.payload = json!({ "a": 9 });
    assert!(matches!(
        second.claim_at(&mismatch, "2026-01-01T00:00:00Z").await.unwrap(),
        ClaimOutcome::PayloadMismatch
    ));
    assert!(matches!(
        second.claim_at(&command, "2026-01-01T00:00:00.500Z").await.unwrap(),
        ClaimOutcome::InProgress { .. }
    ));
    let lease_b = match second.claim_at(&command, "2026-01-01T00:00:02Z").await.unwrap() {
        ClaimOutcome::Claimed(lease) => lease,
        outcome => panic!("expected reclaim, got {outcome:?}"),
    };
    assert_eq!(lease_b.lease_generation(), lease_a.lease_generation() + 1);

    let applied = TerminalInput {
        state: TerminalState::Applied,
        response: Some(json!({ "status": "applied" })),
        error_code: None,
        audit: AuditInput::new("session.apply", AggregateRef::Project(1), "applied"),
        outbox: vec![
            OutboxInput::new(
                AggregateRef::Project(1),
                "session.applied",
                json!({ "status": "applied", "count": 1 }),
            ),
            OutboxInput::new(
                AggregateRef::Project(1),
                "session.applied.summary",
                json!({ "status": "applied", "count": 2 }),
            ),
        ],
    };
    assert!(matches!(
        first.finish_at(&lease_a, &applied, "2026-01-01T00:00:02Z").await,
        Err(CommandLedgerError::StaleFence)
    ));
    let finished = second.finish_at(&lease_b, &applied, "2026-01-01T00:00:02Z").await.unwrap();
    assert_eq!(finished.response_json.as_deref(), Some(r#"{"status":"applied"}"#));
    assert!(matches!(
        first.claim_at(&command, "2026-01-01T00:00:03Z").await.unwrap(),
        ClaimOutcome::Replayed(_)
    ));
    // A worker retry returns the terminal row and cannot append a second
    // audit or event sequence.
    let retry = second.finish_at(&lease_b, &applied, "2026-01-01T00:00:03Z").await.unwrap();
    assert_eq!(retry, finished);
    let (audit_count, outbox_count): (i64, i64) = sqlx::query_as(
        "SELECT
             (SELECT COUNT(*) FROM audit_event WHERE command_row_id = c.row_id),
             (SELECT COUNT(*) FROM outbox_event WHERE command_row_id = c.row_id)
         FROM command_execution c WHERE c.public_id = ?",
    )
    .bind(&command.command_id)
    .fetch_one(first.pool())
    .await
    .unwrap();
    assert_eq!((audit_count, outbox_count), (1, 2));
    let ordinals: Vec<(i64,)> = sqlx::query_as(
        "SELECT event_ordinal FROM outbox_event
         WHERE command_row_id = (SELECT row_id FROM command_execution WHERE public_id = ?)
         ORDER BY event_ordinal",
    )
    .bind(&command.command_id)
    .fetch_all(first.pool())
    .await
    .unwrap();
    assert_eq!(ordinals, vec![(0,), (1,)]);

    let too_many_request = CommandRequest::new(
        "00000000-0000-7000-8000-000000000103",
        command.actor_id.clone(),
        command.operation.clone(),
        command.payload.clone(),
        "worker-a",
    );
    let too_many_lease =
        match first.claim_at(&too_many_request, "2026-01-01T00:00:04Z").await.unwrap() {
            ClaimOutcome::Claimed(lease) => lease,
            outcome => panic!("expected bounded-sequence claim, got {outcome:?}"),
        };
    let too_many = TerminalInput {
        state: TerminalState::Applied,
        response: None,
        error_code: None,
        audit: AuditInput::new("session.apply", AggregateRef::Project(1), "applied"),
        outbox: (0..=MAX_OUTBOX_EVENTS)
            .map(|ordinal| {
                OutboxInput::new(
                    AggregateRef::Project(1),
                    format!("session.event.{ordinal}"),
                    json!({ "count": ordinal }),
                )
            })
            .collect(),
    };
    assert!(matches!(
        second.finish_at(&too_many_lease, &too_many, "2026-01-01T00:00:04Z").await,
        Err(CommandLedgerError::InvalidInput(_))
    ));
    let evidence_counts: (i64, i64) = sqlx::query_as(
        "SELECT
             (SELECT COUNT(*) FROM audit_event WHERE command_row_id = c.row_id),
             (SELECT COUNT(*) FROM outbox_event WHERE command_row_id = c.row_id)
         FROM command_execution c WHERE c.public_id = ?",
    )
    .bind(&too_many_request.command_id)
    .fetch_one(first.pool())
    .await
    .unwrap();
    assert_eq!(evidence_counts, (0, 0));

    let rejected_request = CommandRequest::new(
        "00000000-0000-7000-8000-000000000104",
        command.actor_id.clone(),
        command.operation.clone(),
        command.payload.clone(),
        "worker-a",
    );
    let rejected_lease =
        match first.claim_at(&rejected_request, "2026-01-01T00:00:05Z").await.unwrap() {
            ClaimOutcome::Claimed(lease) => lease,
            outcome => panic!("expected rejected claim, got {outcome:?}"),
        };
    let rejected = TerminalInput {
        state: TerminalState::Refused,
        response: Some(json!({ "status": "rejected" })),
        error_code: Some("review.rejected".to_owned()),
        audit: AuditInput::new("session.review", AggregateRef::Project(1), "not_approved")
            .with_outcome(AuditOutcome::Rejected),
        outbox: Vec::new(),
    };
    second.finish_at(&rejected_lease, &rejected, "2026-01-01T00:00:05Z").await.unwrap();
    let rejected_replay = first.claim_at(&rejected_request, "2026-01-01T00:00:06Z").await.unwrap();
    assert!(matches!(
        rejected_replay,
        ClaimOutcome::Replayed(CommandTerminal {
            state: TerminalState::Refused,
            error_code: Some(ref code),
            ..
        }) if code == "review.rejected"
    ));
    let outcome: (String,) = sqlx::query_as(
        "SELECT outcome FROM audit_event
         WHERE command_row_id = (SELECT row_id FROM command_execution WHERE public_id = ?)",
    )
    .bind(&rejected_request.command_id)
    .fetch_one(first.pool())
    .await
    .unwrap();
    assert_eq!(outcome.0, "rejected");

    let recovery_request = CommandRequest::new(
        "00000000-0000-7000-8000-000000000105",
        command.actor_id,
        command.operation,
        command.payload,
        "worker-a",
    );
    let _ = first.claim_at(&recovery_request, "2026-01-01T00:00:00Z").await.unwrap();
    let recovery_row: (i64, i64) =
        sqlx::query_as("SELECT row_id, actor_row_id FROM command_execution WHERE public_id = ?")
            .bind(&recovery_request.command_id)
            .fetch_one(first.pool())
            .await
            .unwrap();
    sqlx::query(
        "UPDATE command_execution
         SET recovery_terminal_outcome = 'applied', recovery_response_json = ?,
             recovery_expected_outbox_count = 0, recovery_expected_outbox_digest = ?
         WHERE row_id = ?",
    )
    .bind(r#"{"status":"authoritative"}"#)
    .bind(canonical_outbox_digest(&[], &[]).unwrap())
    .bind(recovery_row.0)
    .execute(first.pool())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO audit_event
         (public_id, command_row_id, project_row_id, actor_row_id, action, outcome,
          reason_code, payload_json, created_sequence, occurred_at)
         VALUES (?, ?, 1, ?, 'session.recover', 'applied', 'reconciled',
                 '{\"status\":\"audit-only\"}', 1, '2026-01-01T00:00:02Z')",
    )
    .bind(Uuid::new_v4().to_string())
    .bind(recovery_row.0)
    .bind(recovery_row.1)
    .execute(first.pool())
    .await
    .unwrap();
    let recovered = second.claim_at(&recovery_request, "2026-01-01T00:00:02Z").await.unwrap();
    assert!(matches!(
        recovered,
        ClaimOutcome::Replayed(CommandTerminal {
            response_json: Some(ref response),
            ..
        }) if response == r#"{"status":"authoritative"}"#
    ));
}

#[tokio::test]
async fn finish_is_atomic_and_stale_fence_cannot_duplicate_effects() {
    let db = database().await;
    seed_session(&db).await;
    let ledger = CommandLedger::with_lease_ttl(db.pool().clone(), Duration::from_secs(30));
    let request = request("worker-a");
    let ClaimOutcome::Claimed(lease) =
        ledger.claim_at(&request, "2026-01-01T00:00:00Z").await.unwrap()
    else {
        unreachable!()
    };
    let input = TerminalInput {
        state: TerminalState::Applied,
        response: Some(json!({ "ok": true })),
        error_code: None,
        audit: AuditInput::new("session.apply", AggregateRef::Project(1), "applied"),
        outbox: vec![OutboxInput::new(
            AggregateRef::Project(1),
            "session.applied",
            json!({ "status": "applied", "ok": true }),
        )],
    };
    let terminal = ledger.finish_at(&lease, &input, "2026-01-01T00:00:01Z").await.unwrap();
    assert_eq!(terminal.state, TerminalState::Applied);
    let replay = ledger.claim_at(&request, "2026-01-01T00:00:02Z").await.unwrap();
    assert!(matches!(replay, ClaimOutcome::Replayed(_)));
    let rows = ledger.poll_outbox(100).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].payload_json, r#"{"ok":true,"status":"applied"}"#);
    let audit_count: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM audit_event WHERE command_row_id = 1")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(audit_count.0, 1);
}

#[tokio::test]
async fn outbox_payload_boundary_rejects_sensitive_and_unknown_fields() {
    let db = database().await;
    seed_session(&db).await;
    let ledger = CommandLedger::new(db.pool().clone());
    for (command_id, payload) in [
        ("00000000-0000-7000-8000-000000000106", json!({ "apiKey": "do-not-persist" })),
        ("00000000-0000-7000-8000-000000000107", json!({ "unreviewedField": "do-not-persist" })),
    ] {
        let command = CommandRequest::new(
            command_id,
            "00000000-0000-7000-8000-000000000102",
            "session.test.apply",
            json!({ "id": command_id }),
            "worker-a",
        );
        let lease = match ledger.claim_at(&command, "2026-01-01T00:00:00Z").await.unwrap() {
            ClaimOutcome::Claimed(lease) => lease,
            outcome => panic!("expected claim, got {outcome:?}"),
        };
        let input = TerminalInput {
            state: TerminalState::Applied,
            response: None,
            error_code: None,
            audit: AuditInput::new("session.apply", AggregateRef::Project(1), "applied"),
            outbox: vec![OutboxInput::new(AggregateRef::Project(1), "session.applied", payload)],
        };
        assert!(matches!(
            ledger.finish_at(&lease, &input, "2026-01-01T00:00:01Z").await,
            Err(CommandLedgerError::InvalidInput(_))
        ));
        let counts: (i64, i64) = sqlx::query_as(
            "SELECT
                 (SELECT COUNT(*) FROM audit_event WHERE command_row_id = c.row_id),
                 (SELECT COUNT(*) FROM outbox_event WHERE command_row_id = c.row_id)
             FROM command_execution c WHERE c.public_id = ?",
        )
        .bind(command_id)
        .fetch_one(db.pool())
        .await
        .unwrap();
        assert_eq!(counts, (0, 0));
    }
}

#[tokio::test]
async fn recovery_reconciles_authoritative_rejected_and_failed_results() {
    let db = database().await;
    seed_session(&db).await;
    let ledger = CommandLedger::with_lease_ttl(db.pool().clone(), Duration::from_secs(1));
    for (command_id, audit_outcome, expected_state, error_code) in [
        (
            "00000000-0000-7000-8000-000000000108",
            "rejected",
            TerminalState::Refused,
            "review.rejected",
        ),
        (
            "00000000-0000-7000-8000-000000000109",
            "failed",
            TerminalState::Failed,
            "operation.failed",
        ),
    ] {
        let command = CommandRequest::new(
            command_id,
            "00000000-0000-7000-8000-000000000102",
            "session.test.recover",
            json!({ "commandId": command_id }),
            "worker-a",
        );
        let _ = ledger.claim_at(&command, "2026-01-01T00:00:00Z").await.unwrap();
        let command_row: (i64, i64) = sqlx::query_as(
            "SELECT row_id, actor_row_id FROM command_execution WHERE public_id = ?",
        )
        .bind(command_id)
        .fetch_one(db.pool())
        .await
        .unwrap();
        sqlx::query(
            "UPDATE command_execution
             SET recovery_terminal_outcome = ?, recovery_response_json = ?,
                 recovery_error_code = ?, recovery_expected_outbox_count = 0,
                 recovery_expected_outbox_digest = ? WHERE row_id = ?",
        )
        .bind(audit_outcome)
        .bind(format!(r#"{{"status":"{audit_outcome}"}}"#))
        .bind(error_code)
        .bind(canonical_outbox_digest(&[], &[]).unwrap())
        .bind(command_row.0)
        .execute(db.pool())
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO audit_event
             (public_id, command_row_id, project_row_id, actor_row_id, action, outcome,
              reason_code, payload_json, created_sequence, occurred_at)
             VALUES (?, ?, 1, ?, 'session.test.recover', ?, 'recorded', '{}', 1,
                     '2026-01-01T00:00:02Z')",
        )
        .bind(Uuid::new_v4().to_string())
        .bind(command_row.0)
        .bind(command_row.1)
        .bind(audit_outcome)
        .execute(db.pool())
        .await
        .unwrap();
        let recovered = ledger.claim_at(&command, "2026-01-01T00:00:02Z").await.unwrap();
        assert!(matches!(
            recovered,
            ClaimOutcome::Replayed(CommandTerminal {
                state,
                error_code: Some(ref actual),
                ..
            }) if state == expected_state && actual == error_code
        ));
    }
}

#[tokio::test]
async fn expired_lease_reclaims_and_old_worker_is_fenced() {
    let db = database().await;
    seed_session(&db).await;
    let ledger = CommandLedger::with_lease_ttl(db.pool().clone(), Duration::from_secs(1));
    let request_a = request("worker-a");
    let ClaimOutcome::Claimed(first) =
        ledger.claim_at(&request_a, "2026-01-01T00:00:00Z").await.unwrap()
    else {
        unreachable!()
    };
    let request_b = request("worker-b");
    let second = match ledger.claim_at(&request_b, "2026-01-01T00:00:02Z").await.unwrap() {
        ClaimOutcome::Claimed(lease) => lease,
        other => panic!("expected reclaim, got {other:?}"),
    };
    assert_eq!(second.lease_generation(), first.lease_generation() + 1);
    let input = TerminalInput {
        state: TerminalState::Applied,
        response: Some(json!({ "ok": true })),
        error_code: None,
        audit: AuditInput::new("session.apply", AggregateRef::Project(1), "applied"),
        outbox: Vec::new(),
    };
    assert!(matches!(
        ledger.finish_at(&first, &input, "2026-01-01T00:00:02Z").await,
        Err(CommandLedgerError::StaleFence)
    ));
    ledger.finish_at(&second, &input, "2026-01-01T00:00:02Z").await.unwrap();
}

#[tokio::test]
async fn discovered_audit_reconciles_and_partial_evidence_fails_closed() {
    let db = database().await;
    seed_session(&db).await;
    let ledger = CommandLedger::with_lease_ttl(db.pool().clone(), Duration::from_secs(1));
    let request_a = request("worker-a");
    let _lease = ledger.claim_at(&request_a, "2026-01-01T00:00:00Z").await.unwrap();
    let command_row: (i64, i64) =
        sqlx::query_as("SELECT row_id, actor_row_id FROM command_execution WHERE public_id = ?")
            .bind(&request_a.command_id)
            .fetch_one(db.pool())
            .await
            .unwrap();
    sqlx::query(
        "UPDATE command_execution
         SET recovery_terminal_outcome = 'applied', recovery_expected_outbox_count = 0,
             recovery_expected_outbox_digest = ? WHERE row_id = ?",
    )
    .bind(canonical_outbox_digest(&[], &[]).unwrap())
    .bind(command_row.0)
    .execute(db.pool())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO audit_event
         (public_id, command_row_id, project_row_id, actor_row_id, action, outcome,
          reason_code, payload_json, created_sequence, occurred_at)
         VALUES (?, ?, 1, ?, 'session.apply', 'applied', 'reconciled', '{\"ok\":true}', 1,
                 '2026-01-01T00:00:02Z')",
    )
    .bind(Uuid::new_v4().to_string())
    .bind(command_row.0)
    .bind(command_row.1)
    .execute(db.pool())
    .await
    .unwrap();
    let reconciled = ledger.claim_at(&request("worker-b"), "2026-01-01T00:00:02Z").await.unwrap();
    assert!(matches!(
        reconciled,
        ClaimOutcome::Replayed(CommandTerminal { state: TerminalState::Applied, .. })
    ));

    let second_request = CommandRequest::new(
        "00000000-0000-7000-8000-000000000103",
        request_a.actor_id.clone(),
        request_a.operation.clone(),
        request_a.payload.clone(),
        "worker-a",
    );
    let _ = ledger.claim_at(&second_request, "2026-01-01T00:00:00Z").await.unwrap();
    let second_row: (i64,) =
        sqlx::query_as("SELECT row_id FROM command_execution WHERE public_id = ?")
            .bind(&second_request.command_id)
            .fetch_one(db.pool())
            .await
            .unwrap();
    sqlx::query(
        "INSERT INTO outbox_event
         (public_id, command_row_id, event_ordinal, project_row_id, event_type, payload_json,
          created_sequence, occurred_at)
         VALUES (?, ?, 0, 1, 'session.applied', '{}', 1, '2026-01-01T00:00:02Z')",
    )
    .bind(Uuid::new_v4().to_string())
    .bind(second_row.0)
    .execute(db.pool())
    .await
    .unwrap();
    sqlx::query(
        "UPDATE command_execution
         SET recovery_terminal_outcome = 'applied', recovery_expected_outbox_count = 0,
             recovery_expected_outbox_digest = ? WHERE row_id = ?",
    )
    .bind(canonical_outbox_digest(&[], &[]).unwrap())
    .bind(second_row.0)
    .execute(db.pool())
    .await
    .unwrap();
    assert!(matches!(
        ledger.claim_at(&second_request, "2026-01-01T00:00:02Z").await,
        Err(CommandLedgerError::AmbiguousRecovery)
    ));
}

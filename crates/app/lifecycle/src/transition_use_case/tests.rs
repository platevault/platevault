// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;
use contracts_core::lifecycle::{ProjectState, ProjectTransitionRequest};
use persistence_lifecycle::repositories::lifecycle::InMemoryLifecycleRepository;

async fn test_bus() -> EventBus {
    let pool = sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap();
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS events (\
         event_id INTEGER PRIMARY KEY AUTOINCREMENT,\
         topic TEXT NOT NULL, source TEXT NOT NULL, emitted_at TEXT NOT NULL, payload TEXT NOT NULL)",
    )
    .execute(&pool)
    .await
    .unwrap();
    EventBus::with_pool(pool)
}

fn project_request(
    current: ProjectState,
    next: ProjectState,
    actor: TransitionActor,
) -> TransitionRequest {
    TransitionRequest::Project(ProjectTransitionRequest {
        contract_version: "2.0.0".to_owned(),
        request_id: Uuid::new_v4(),
        entity_id: Uuid::new_v4(),
        current_state: current,
        next_state: next,
        action_label: None,
        actor,
    })
}

// ── parse_plan (audit T1-b sibling parser) ─────────────────────────────

#[test]
fn parse_plan_accepts_every_snake_case_variant() {
    for (raw, expected) in [
        ("draft", plan_lifecycle::PlanState::Draft),
        ("ready_for_review", plan_lifecycle::PlanState::ReadyForReview),
        ("approved", plan_lifecycle::PlanState::Approved),
        ("applying", plan_lifecycle::PlanState::Applying),
        ("paused", plan_lifecycle::PlanState::Paused),
        ("applied", plan_lifecycle::PlanState::Applied),
        ("partially_applied", plan_lifecycle::PlanState::PartiallyApplied),
        ("failed", plan_lifecycle::PlanState::Failed),
        ("cancelled", plan_lifecycle::PlanState::Cancelled),
        ("discarded", plan_lifecycle::PlanState::Discarded),
    ] {
        assert_eq!(parse_plan(raw), Some(expected), "for {raw:?}");
    }
}

#[test]
fn parse_plan_rejects_unknown_value() {
    assert_eq!(parse_plan("bogus_corrupt_state"), None);
}

#[tokio::test]
async fn rejects_disallowed_edge() {
    let repo = InMemoryLifecycleRepository;
    let bus = test_bus().await;

    // processing → ready is explicitly disallowed (research.md §2.1).
    let resp = apply_transition(
        &repo,
        &bus,
        project_request(ProjectState::Processing, ProjectState::Ready, TransitionActor::User),
    )
    .await;

    assert!(matches!(
        resp.error.as_ref().map(|e| e.code),
        Some(TransitionErrorCode::TransitionRefused)
    ));
}

#[tokio::test]
async fn rejects_system_on_non_blocked_edge() {
    let repo = InMemoryLifecycleRepository;
    let bus = test_bus().await;

    let resp = apply_transition(
        &repo,
        &bus,
        project_request(ProjectState::Ready, ProjectState::Processing, TransitionActor::System),
    )
    .await;

    assert_eq!(resp.error.as_ref().map(|e| e.code), Some(TransitionErrorCode::ActorNotAuthorised));
}

#[tokio::test]
async fn allows_system_on_blocked_recovery() {
    let repo = InMemoryLifecycleRepository;
    let bus = test_bus().await;

    // blocked → ready does not require a plan; system actor is allowed.
    let resp = apply_transition(
        &repo,
        &bus,
        project_request(ProjectState::Blocked, ProjectState::Ready, TransitionActor::System),
    )
    .await;

    // success or noop are both acceptable terminal states (the in-memory
    // repo returns Ok(record) by default); the important thing is that
    // it didn't refuse with ActorNotAuthorised.
    assert!(
        resp.error.is_none()
            || resp.error.as_ref().unwrap().code != TransitionErrorCode::ActorNotAuthorised
    );
}

#[tokio::test]
async fn flags_plan_required_for_ready_to_prepared() {
    let repo = InMemoryLifecycleRepository;
    let bus = test_bus().await;

    let resp = apply_transition(
        &repo,
        &bus,
        project_request(ProjectState::Ready, ProjectState::Prepared, TransitionActor::User),
    )
    .await;

    assert_eq!(resp.error.as_ref().map(|e| e.code), Some(TransitionErrorCode::PlanRequired));
}

#[tokio::test]
async fn same_state_returns_noop() {
    let repo = InMemoryLifecycleRepository;
    let bus = test_bus().await;

    let resp = apply_transition(
        &repo,
        &bus,
        project_request(ProjectState::Ready, ProjectState::Ready, TransitionActor::User),
    )
    .await;

    assert_eq!(resp.status, contracts_core::lifecycle::TransitionStatus::Noop);
}

// R-Ready-Trigger (A4): system actor IS permitted on setup_incomplete → ready
#[tokio::test]
async fn allows_system_on_setup_incomplete_to_ready() {
    let repo = InMemoryLifecycleRepository;
    let bus = test_bus().await;

    let resp = apply_transition(
        &repo,
        &bus,
        project_request(
            ProjectState::SetupIncomplete,
            ProjectState::Ready,
            TransitionActor::System,
        ),
    )
    .await;

    // Must NOT be ActorNotAuthorised
    assert!(
        resp.error.is_none()
            || resp.error.as_ref().map(|e| e.code) != Some(TransitionErrorCode::ActorNotAuthorised),
        "system actor must be permitted on setup_incomplete → ready"
    );
}

// A4: system actor must still be rejected on non-permitted non-blocked edges
#[tokio::test]
async fn rejects_system_on_ready_to_processing() {
    let repo = InMemoryLifecycleRepository;
    let bus = test_bus().await;

    let resp = apply_transition(
        &repo,
        &bus,
        project_request(ProjectState::Ready, ProjectState::Processing, TransitionActor::System),
    )
    .await;

    assert_eq!(resp.error.as_ref().map(|e| e.code), Some(TransitionErrorCode::ActorNotAuthorised));
}

// Plan-required: completed → archived requires plan
#[tokio::test]
async fn flags_plan_required_for_completed_to_archived() {
    let repo = InMemoryLifecycleRepository;
    let bus = test_bus().await;

    let resp = apply_transition(
        &repo,
        &bus,
        project_request(ProjectState::Completed, ProjectState::Archived, TransitionActor::User),
    )
    .await;

    assert_eq!(resp.error.as_ref().map(|e| e.code), Some(TransitionErrorCode::PlanRequired));
}

// Plan-required: blocked → archived requires plan
#[tokio::test]
async fn flags_plan_required_for_blocked_to_archived() {
    let repo = InMemoryLifecycleRepository;
    let bus = test_bus().await;

    // blocked → archived: system actor is permitted (touches blocked), but plan is required
    let resp = apply_transition(
        &repo,
        &bus,
        project_request(ProjectState::Blocked, ProjectState::Archived, TransitionActor::User),
    )
    .await;

    assert_eq!(resp.error.as_ref().map(|e| e.code), Some(TransitionErrorCode::PlanRequired));
}

// Plan-required: archived → ready requires plan (R-Unarchive)
#[tokio::test]
async fn flags_plan_required_for_archived_to_ready() {
    let repo = InMemoryLifecycleRepository;
    let bus = test_bus().await;

    let resp = apply_transition(
        &repo,
        &bus,
        project_request(ProjectState::Archived, ProjectState::Ready, TransitionActor::User),
    )
    .await;

    assert_eq!(resp.error.as_ref().map(|e| e.code), Some(TransitionErrorCode::PlanRequired));
}

// Plan-required: archived → processing requires plan
#[tokio::test]
async fn flags_plan_required_for_archived_to_processing() {
    let repo = InMemoryLifecycleRepository;
    let bus = test_bus().await;

    let resp = apply_transition(
        &repo,
        &bus,
        project_request(ProjectState::Archived, ProjectState::Processing, TransitionActor::User),
    )
    .await;

    assert_eq!(resp.error.as_ref().map(|e| e.code), Some(TransitionErrorCode::PlanRequired));
}

// Forbidden edge: processing → ready must be refused
#[tokio::test]
async fn rejects_processing_to_ready() {
    let repo = InMemoryLifecycleRepository;
    let bus = test_bus().await;

    let resp = apply_transition(
        &repo,
        &bus,
        project_request(ProjectState::Processing, ProjectState::Ready, TransitionActor::User),
    )
    .await;

    assert_eq!(resp.error.as_ref().map(|e| e.code), Some(TransitionErrorCode::TransitionRefused));
}

// Forbidden edge: blocked → completed must be refused (A3)
#[tokio::test]
async fn rejects_blocked_to_completed() {
    let repo = InMemoryLifecycleRepository;
    let bus = test_bus().await;

    let resp = apply_transition(
        &repo,
        &bus,
        project_request(ProjectState::Blocked, ProjectState::Completed, TransitionActor::User),
    )
    .await;

    assert_eq!(resp.error.as_ref().map(|e| e.code), Some(TransitionErrorCode::TransitionRefused));
}

// Forbidden edge: archived → completed must be refused
#[tokio::test]
async fn rejects_archived_to_completed() {
    let repo = InMemoryLifecycleRepository;
    let bus = test_bus().await;

    let resp = apply_transition(
        &repo,
        &bus,
        project_request(ProjectState::Archived, ProjectState::Completed, TransitionActor::User),
    )
    .await;

    assert_eq!(resp.error.as_ref().map(|e| e.code), Some(TransitionErrorCode::TransitionRefused));
}

// Allowed unrestricted edges: ready → processing (no plan, user actor)
#[tokio::test]
async fn allows_ready_to_processing_user() {
    let repo = InMemoryLifecycleRepository;
    let bus = test_bus().await;

    let resp = apply_transition(
        &repo,
        &bus,
        project_request(ProjectState::Ready, ProjectState::Processing, TransitionActor::User),
    )
    .await;

    assert!(resp.error.is_none(), "ready → processing (user) should be allowed");
}

// ── apply_transition_conn ──────────────────────────────────────────────

/// The transaction-bound path runs the gates `apply_transition` runs:
/// `completed → archived` needs an approved plan (spec 017 C5), so it is
/// refused, and the caller's transaction has nothing of it to commit.
#[tokio::test]
async fn apply_transition_conn_refuses_a_plan_required_edge_and_writes_nothing() {
    let db = persistence_core::test_support::setup_db().await;
    let project_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO projects \
         (id, name, tool, lifecycle, path, notes, channel_drift, created_at, updated_at) \
         VALUES (?, 'M42', 'PixInsight', 'completed', 'projects/m42', NULL, 0, \
                 '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
    )
    .bind(project_id.to_string())
    .execute(db.pool())
    .await
    .unwrap();

    let mut tx = db.pool().begin().await.unwrap();
    let err = apply_transition_conn(
        &mut tx,
        TransitionRequest::Project(ProjectTransitionRequest {
            contract_version: "2.0.0".to_owned(),
            request_id: Uuid::new_v4(),
            entity_id: project_id,
            current_state: ProjectState::Completed,
            next_state: ProjectState::Archived,
            action_label: None,
            actor: TransitionActor::User,
        }),
    )
    .await
    .expect_err("completed → archived needs an approved plan");
    tx.commit().await.unwrap();

    assert_eq!(err.code, TransitionErrorCode::PlanRequired);
    let lifecycle: String = sqlx::query_scalar("SELECT lifecycle FROM projects WHERE id = ?")
        .bind(project_id.to_string())
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(lifecycle, "completed");
    let audit_rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM audit_log_entry")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(audit_rows, 0);
}

/// A non-Project transition is refused on the transaction path, whose
/// event could not name the entity's owning project, and writes nothing.
/// The projection row is really `current`, so without the refusal the
/// `current → stale` write would go through.
#[tokio::test]
async fn apply_transition_conn_refuses_a_non_project_entity() {
    let db = persistence_core::test_support::setup_db().await;
    let now = "2026-01-01T00:00:00Z";
    sqlx::query(
        "INSERT INTO library_root (id, label, current_path, kind, state, created_at) \
         VALUES ('root1', 'r', '/tmp', 'local', 'active', ?)",
    )
    .bind(now)
    .execute(db.pool())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO file_record \
         (id, root_id, relative_path, size_bytes, mtime, state, first_seen_at, last_seen_at) \
         VALUES ('fr1', 'root1', 'a.fits', 1, ?, 'observed', ?, ?)",
    )
    .bind(now)
    .bind(now)
    .bind(now)
    .execute(db.pool())
    .await
    .unwrap();
    let artifact_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO processing_artifact \
         (id, project_id, file_record_id, kind, staleness, created_at) \
         VALUES (?, NULL, 'fr1', 'manifest', 'current', ?)",
    )
    .bind(artifact_id.to_string())
    .bind(now)
    .execute(db.pool())
    .await
    .unwrap();

    let mut tx = db.pool().begin().await.unwrap();
    let err = apply_transition_conn(
        &mut tx,
        TransitionRequest::Projection(contracts_core::lifecycle::ProjectionTransitionRequest {
            contract_version: "2.0.0".to_owned(),
            request_id: Uuid::new_v4(),
            entity_id: artifact_id,
            current_state: contracts_core::lifecycle::ProjectionState::Current,
            next_state: contracts_core::lifecycle::ProjectionState::Stale,
            action_label: None,
            actor: TransitionActor::User,
        }),
    )
    .await
    .expect_err("a projection transition must not run on the transaction path");
    tx.commit().await.unwrap();

    assert_eq!(err.code, TransitionErrorCode::TransitionRefused);
    let staleness: String =
        sqlx::query_scalar("SELECT staleness FROM processing_artifact WHERE id = ?")
            .bind(artifact_id.to_string())
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(staleness, "current", "the projection is not transitioned");
    let audit_rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM audit_log_entry")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(audit_rows, 0);
}

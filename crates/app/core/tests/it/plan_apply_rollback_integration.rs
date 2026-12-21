// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Spec 025 FR-007 / T025: a rollback attempt during plan apply is logged as
//! its own audit event carrying its real outcome, never assumed to succeed.
//!
//! `tempfile::tempdir()` is one filesystem, so the cross-device branch is
//! forced through `fs_executor::ops::move_op::fault` (the `test-move-faults`
//! dev-dependency feature): rename returns `EXDEV`, the copy is real, the
//! source delete fails, and the rollback delete of the copy succeeds or fails.

use crate::support;
use camino::Utf8PathBuf;
use fs_executor::ops::move_op::fault::{MoveFaultGuard, Rollback};
use persistence_plans::repositories::plans as plans_repo;
use uuid::Uuid;

async fn seed_approved_move(pool: &sqlx::SqlitePool, plan_id: &str, src: &str, dst: &str) {
    plans_repo::insert_plan(
        pool,
        &plans_repo::InsertPlan {
            id: plan_id,
            title: "Rollback Test Plan",
            origin: "cleanup",
            origin_path: None,
            plan_type: "cleanup",
            destructive_destination: "archive",
            parent_plan_id: None,
            total_bytes_required: 0,
        },
    )
    .await
    .expect("insert_plan");
    plans_repo::insert_plan_item(
        pool,
        &plans_repo::InsertPlanItem {
            id: &format!("{plan_id}-item-0"),
            plan_id,
            item_index: 1,
            name: "frame.fits",
            action: "move",
            from_root_id: None,
            from_relative_path: src,
            to_root_id: None,
            to_relative_path: dst,
            reason: "rollback test",
            protection: "normal",
            linked_entity: None,
            provenance_json: None,
            archive_path: None,
            source_id: None,
            category: None,
        },
    )
    .await
    .expect("insert_plan_item");
    plans_repo::update_plan_state(pool, plan_id, "ready_for_review")
        .await
        .expect("update to ready_for_review");
    support::set_approved(pool, plan_id, "2026-06-19T00:00:00Z", "tok-test-fixed")
        .await
        .expect("set_approved");
}

/// `(trigger, outcome, payload)` of every audit row for this plan's run, in
/// insertion order.
async fn plan_audit_rows(pool: &sqlx::SqlitePool, plan_id: &str) -> Vec<(String, String, String)> {
    sqlx::query_as(
        "SELECT trigger, outcome, payload FROM audit_log_entry \
         WHERE entity_type = 'filesystem_plan' AND json_extract(payload, '$.planId') = ? \
         ORDER BY rowid",
    )
    .bind(plan_id)
    .fetch_all(pool)
    .await
    .expect("query audit_log_entry")
}

async fn apply_with_fault(
    rollback: Rollback,
) -> (Vec<(String, String, String)>, Utf8PathBuf, Utf8PathBuf, tempfile::TempDir) {
    let (db, _repo, bus) = support::setup().await;
    let plan_id = Uuid::new_v4().to_string();
    let dir = tempfile::tempdir().expect("tempdir");
    let root = Utf8PathBuf::from_path_buf(dir.path().to_path_buf()).expect("utf-8 tempdir");
    let src = root.join("frame.fits");
    let dst = root.join("other-volume/frame.fits");
    std::fs::write(&src, b"light-frame").expect("write src");
    seed_approved_move(db.pool(), &plan_id, src.as_str(), dst.as_str()).await;

    let _fault = MoveFaultGuard::new(&src, rollback);
    app_core::plan_apply::apply_plan(db.pool(), &bus, &plan_id, "tok-test-fixed", None)
        .await
        .expect("apply_plan");
    support::wait_plan_terminal(db.pool(), &plan_id).await;

    let rows = plan_audit_rows(db.pool(), &plan_id).await;
    // The caller holds the tempdir until its paths are checked.
    (rows, src, dst, dir)
}

fn rollback_row(rows: &[(String, String, String)]) -> (String, serde_json::Value) {
    let matching: Vec<_> = rows.iter().filter(|(t, _, _)| t == "plan_item.rollback").collect();
    assert_eq!(matching.len(), 1, "expected one rollback audit event, got rows {rows:?}");
    let position = |trigger: &str| rows.iter().position(|(t, _, _)| t == trigger);
    assert!(
        matches!(
            (position("plan_item.failed"), position("plan_item.rollback")),
            (Some(failed), Some(rollback)) if failed < rollback
        ),
        "the item failure is written before its rollback: {rows:?}"
    );
    let (_, outcome, payload) = matching[0];
    (outcome.clone(), serde_json::from_str(payload).expect("payload json"))
}

#[tokio::test]
async fn rollback_that_succeeds_is_its_own_audit_event() {
    let (rows, src, dst, _dir) = apply_with_fault(Rollback::Succeeds).await;

    assert!(src.exists(), "a failed source delete leaves the source intact");
    assert!(!dst.exists(), "a successful rollback removes the copy");

    assert!(
        rows.iter().any(|(t, o, _)| t == "plan_item.failed" && o == "failed"),
        "the item failure keeps its own audit event: {rows:?}"
    );
    let (outcome, payload) = rollback_row(&rows);
    assert_eq!(outcome, "applied");
    assert_eq!(payload["rollbackOutcome"], "succeeded");
    assert_eq!(payload["failureCode"], "copy.succeeded.delete.failed");
}

#[tokio::test]
async fn rollback_that_fails_is_recorded_as_failed() {
    let (rows, src, dst, _dir) = apply_with_fault(Rollback::Fails).await;

    assert!(src.exists(), "a failed source delete leaves the source intact");
    assert!(dst.exists(), "a failed rollback leaves the copy behind");

    let (outcome, payload) = rollback_row(&rows);
    assert_eq!(outcome, "failed", "a rollback is never assumed to succeed");
    assert_eq!(payload["rollbackOutcome"], "failed");
    assert_eq!(payload["failureCode"], "copy.succeeded.delete.failed.rollback.failed");
    assert!(
        payload["rollbackMessage"].as_str().is_some_and(|m| m.contains("rollback remove")),
        "the rollback failure carries its message: {payload}"
    );
}

// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;
use persistence_core::test_support::setup_db;

fn sample_plan(id: &str) -> InsertPlan<'_> {
    InsertPlan {
        id,
        title: "Test plan",
        origin: "cleanup",
        origin_path: None,
        plan_type: "cleanup",
        destructive_destination: "archive",
        parent_plan_id: None,
        total_bytes_required: 0,
    }
}

#[tokio::test]
async fn insert_and_get_plan_roundtrip() {
    let db = setup_db().await;
    let number = insert_plan(db.pool(), &sample_plan("plan-1")).await.unwrap();
    assert_eq!(number, 1);

    let row = get_plan(db.pool(), "plan-1", false).await.unwrap();
    assert_eq!(row.id, "plan-1");
    assert_eq!(row.state, "draft");
    assert_eq!(row.origin, "cleanup");
}

// ── chosen_framing_id (F-Framing-10) ────────────────────────────────────

#[tokio::test]
async fn set_chosen_framing_id_reports_a_plan_that_is_gone() {
    let db = setup_db().await;

    let err = set_chosen_framing_id(db.pool(), "plan-gone", "framing-1")
        .await
        .expect_err("an attribution write that matches no plan must not report success");

    assert!(
        matches!(err, DbError::NotFound(ref m) if m.contains("plan-gone")),
        "error must name the missing plan: {err}"
    );
}

#[tokio::test]
async fn chosen_framing_id_defaults_to_none_and_round_trips() {
    let db = setup_db().await;
    insert_plan(db.pool(), &sample_plan("plan-attr")).await.unwrap();
    assert_eq!(get_chosen_framing_id(db.pool(), "plan-attr").await.unwrap(), None);

    sqlx::query(
        "INSERT INTO projects (id, name, tool, lifecycle, path, notes, channel_drift, is_mosaic, created_at, updated_at) \
         VALUES ('proj-attr', 'P', 'PixInsight', 'ready', 'projects/proj-attr', NULL, 0, 0, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
    )
    .execute(db.pool())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO framing (id, project_id, optic_train_key, pointing_ra_deg, pointing_dec_deg, \
         rotation_deg, tolerance_pointing, tolerance_rotation_deg, clustering, created_at, updated_at) \
         VALUES ('framing-attr', 'proj-attr', 'scope-a|cam-a', 10.0, 20.0, 0.0, 0.1, 3.0, 'suggested', \
         '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
    )
    .execute(db.pool())
    .await
    .unwrap();

    set_chosen_framing_id(db.pool(), "plan-attr", "framing-attr").await.unwrap();
    assert_eq!(
        get_chosen_framing_id(db.pool(), "plan-attr").await.unwrap().as_deref(),
        Some("framing-attr")
    );
}

#[tokio::test]
async fn display_numbers_increment() {
    let db = setup_db().await;
    insert_plan(db.pool(), &sample_plan("plan-a")).await.unwrap();
    insert_plan(db.pool(), &sample_plan("plan-b")).await.unwrap();
    let row_b = get_plan(db.pool(), "plan-b", false).await.unwrap();
    assert_eq!(row_b.number, 2);
}

#[tokio::test]
async fn get_plan_not_found_returns_error() {
    let db = setup_db().await;
    let err = get_plan(db.pool(), "nonexistent", false).await.unwrap_err();
    assert!(matches!(err, DbError::NotFound(_)));
}

#[tokio::test]
async fn soft_delete_sets_discarded_state() {
    let db = setup_db().await;
    insert_plan(db.pool(), &sample_plan("plan-x")).await.unwrap();
    soft_delete_plan(db.pool(), "plan-x", "2026-06-01T00:00:00Z").await.unwrap();

    // Non-discarded query returns NotFound.
    let err = get_plan(db.pool(), "plan-x", false).await.unwrap_err();
    assert!(matches!(err, DbError::NotFound(_)));

    // include_discarded query returns the row.
    let row = get_plan(db.pool(), "plan-x", true).await.unwrap();
    assert_eq!(row.state, "discarded");
    assert_eq!(row.discarded_at, Some("2026-06-01T00:00:00Z".to_owned()));
}

#[tokio::test]
async fn list_plans_excludes_discarded_by_default() {
    let db = setup_db().await;
    insert_plan(db.pool(), &sample_plan("p1")).await.unwrap();
    insert_plan(db.pool(), &sample_plan("p2")).await.unwrap();
    soft_delete_plan(db.pool(), "p2", "2026-06-01T00:00:00Z").await.unwrap();

    let rows = list_plans(db.pool(), &[], &[], None, 100).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "p1");
}

#[tokio::test]
async fn list_plans_with_state_filter() {
    let db = setup_db().await;
    insert_plan(db.pool(), &sample_plan("p1")).await.unwrap();
    insert_plan(db.pool(), &sample_plan("p2")).await.unwrap();
    // Update p2 to ready_for_review.
    update_plan_state(db.pool(), "p2", "ready_for_review").await.unwrap();

    let rows = list_plans(db.pool(), &["draft".to_owned()], &[], None, 100).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "p1");
}

/// State, origin, and `created_after` placeholders appear in that order in
/// the SQL text; a bind order that disagrees silently returns wrong rows.
#[tokio::test]
async fn list_plans_combines_state_origin_and_created_after_filters() {
    let db = setup_db().await;
    for (id, origin) in [("p-keep", "cleanup"), ("p-origin", "archive"), ("p-state", "cleanup")] {
        let mut plan = sample_plan(id);
        plan.origin = origin;
        plan.plan_type = origin;
        insert_plan(db.pool(), &plan).await.unwrap();
    }
    update_plan_state(db.pool(), "p-state", "ready_for_review").await.unwrap();

    let rows = list_plans(
        db.pool(),
        &["draft".to_owned()],
        &["cleanup".to_owned()],
        Some("2000-01-01T00:00:00Z"),
        100,
    )
    .await
    .unwrap();

    assert_eq!(rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), vec!["p-keep"]);
}

#[tokio::test]
async fn insert_plan_item_updates_counters() {
    let db = setup_db().await;
    insert_plan(db.pool(), &sample_plan("p1")).await.unwrap();

    let item = InsertPlanItem {
        id: "item-1",
        plan_id: "p1",
        item_index: 1,
        name: "file.fits",
        action: "move",
        from_root_id: None,
        from_relative_path: "raw/file.fits",
        to_root_id: None,
        to_relative_path: "archive/file.fits",
        reason: "cleanup",
        protection: "normal",
        linked_entity: None,
        provenance_json: None,
        archive_path: None,
        source_id: None,
        category: None,
    };
    insert_plan_item(db.pool(), &item).await.unwrap();

    let plan = get_plan(db.pool(), "p1", false).await.unwrap();
    assert_eq!(plan.items_total, 1);
    assert_eq!(plan.items_pending, 1);
}

#[tokio::test]
async fn delete_draft_plan_conn_takes_a_draft_with_its_items_and_keeps_other_plans() {
    let db = setup_db().await;
    for (plan_id, item_id) in [("p-draft", "item-draft"), ("p-ready", "item-ready")] {
        insert_plan(db.pool(), &sample_plan(plan_id)).await.unwrap();
        let item = InsertPlanItem {
            id: item_id,
            plan_id,
            item_index: 1,
            name: "file.fits",
            action: "move",
            from_root_id: None,
            from_relative_path: "raw/file.fits",
            to_root_id: None,
            to_relative_path: "archive/file.fits",
            reason: "cleanup",
            protection: "normal",
            linked_entity: None,
            provenance_json: None,
            archive_path: None,
            source_id: None,
            category: None,
        };
        insert_plan_item(db.pool(), &item).await.unwrap();
    }
    update_plan_state(db.pool(), "p-ready", "ready_for_review").await.unwrap();

    let mut conn = db.pool().acquire().await.unwrap();
    assert!(delete_draft_plan_conn(&mut conn, "p-draft").await.unwrap());
    assert!(
        !delete_draft_plan_conn(&mut conn, "p-ready").await.unwrap(),
        "a plan that left draft is never deleted"
    );
    drop(conn);

    let plans: Vec<String> =
        sqlx::query_scalar("SELECT id FROM plans").fetch_all(db.pool()).await.unwrap();
    assert_eq!(plans, ["p-ready"]);
    let items: Vec<String> =
        sqlx::query_scalar("SELECT id FROM plan_items").fetch_all(db.pool()).await.unwrap();
    assert_eq!(items, ["item-ready"], "the draft's items go with it");
}

#[tokio::test]
async fn set_ready_for_review_conn_moves_only_a_draft() {
    let db = setup_db().await;
    insert_plan(db.pool(), &sample_plan("p-draft")).await.unwrap();
    insert_plan(db.pool(), &sample_plan("p-discarded")).await.unwrap();
    soft_delete_plan(db.pool(), "p-discarded", "2026-01-01T00:00:00Z").await.unwrap();

    let mut conn = db.pool().acquire().await.unwrap();
    assert!(set_ready_for_review_conn(&mut conn, "p-draft").await.unwrap());
    assert!(
        !set_ready_for_review_conn(&mut conn, "p-discarded").await.unwrap(),
        "a discarded draft is not brought back"
    );
    assert!(!set_ready_for_review_conn(&mut conn, "p-gone").await.unwrap());
    drop(conn);

    assert_eq!(get_plan(db.pool(), "p-draft", false).await.unwrap().state, "ready_for_review");
    assert_eq!(get_plan(db.pool(), "p-discarded", true).await.unwrap().state, "discarded");
}

#[tokio::test]
async fn confirm_plan_destructive_items_confirms_only_destructive_actions() {
    let db = setup_db().await;
    insert_plan(db.pool(), &sample_plan("p-confirm")).await.unwrap();

    let move_item = InsertPlanItem {
        id: "item-move",
        plan_id: "p-confirm",
        item_index: 1,
        name: "keep.fits",
        action: "move",
        from_root_id: None,
        from_relative_path: "raw/keep.fits",
        to_root_id: None,
        to_relative_path: "archive/keep.fits",
        reason: "cleanup",
        protection: "normal",
        linked_entity: None,
        provenance_json: None,
        archive_path: None,
        source_id: None,
        category: None,
    };
    // `plan_items.action` CHECK never admits the literal 'trash' — the
    // archive/trash *destination* choice lives on `plans.destructive_destination`;
    // item-level destructive intent is always the 'delete' action (mirrors
    // `cleanup_generator::action_label` and `item_row_to_executor_item`).
    let delete_item = InsertPlanItem {
        id: "item-delete",
        plan_id: "p-confirm",
        item_index: 2,
        name: "junk.fits",
        action: "delete",
        from_root_id: None,
        from_relative_path: "raw/junk.fits",
        to_root_id: None,
        to_relative_path: "",
        reason: "cleanup",
        protection: "normal",
        linked_entity: None,
        provenance_json: None,
        archive_path: None,
        source_id: None,
        category: None,
    };
    insert_plan_item(db.pool(), &move_item).await.unwrap();
    insert_plan_item(db.pool(), &delete_item).await.unwrap();

    let confirmed = confirm_plan_destructive_items(db.pool(), "p-confirm").await.unwrap();
    assert_eq!(confirmed, 1, "only the delete item requires confirmation");

    let items = list_plan_items(db.pool(), "p-confirm").await.unwrap();
    let move_row = items.iter().find(|i| i.id == "item-move").unwrap();
    let delete_row = items.iter().find(|i| i.id == "item-delete").unwrap();
    assert_eq!(move_row.destructive_confirmed, 0);
    assert_eq!(delete_row.destructive_confirmed, 1);

    // Idempotent: a second confirm on an already-confirmed plan touches nothing.
    let confirmed_again = confirm_plan_destructive_items(db.pool(), "p-confirm").await.unwrap();
    assert_eq!(confirmed_again, 0);
}

// ── State CAS on approval and reopen ────────────────────────────────────
//
// Both statements are guarded `UPDATE`s, so the interesting cases are the
// ones that affect zero rows: a lost race must be distinguishable from a
// plan that is not there.

#[tokio::test]
async fn approval_requires_ready_for_review() {
    let db = setup_db().await;
    insert_plan(db.pool(), &sample_plan("p-cas")).await.unwrap();

    // Still a draft: approval must not force the state.
    let err = set_approved(db.pool(), "p-cas", "2026-08-01T00:00:00Z", "tok-1").await.unwrap_err();
    assert!(matches!(err, DbError::CasFailed(_)), "got {err:?}");
    let row = get_plan(db.pool(), "p-cas", false).await.unwrap();
    assert_eq!(row.state, "draft");
    assert_eq!(row.approval_token, None);

    update_plan_state(db.pool(), "p-cas", "ready_for_review").await.unwrap();
    set_approved(db.pool(), "p-cas", "2026-08-01T00:00:00Z", "tok-1").await.unwrap();
    let row = get_plan(db.pool(), "p-cas", false).await.unwrap();
    assert_eq!(row.state, "approved");
    assert_eq!(row.approval_token.as_deref(), Some("tok-1"));
}

#[tokio::test]
async fn approval_of_a_reopened_plan_loses() {
    // The concurrency case from the review: approval read `ready_for_review`,
    // a reopen landed first, and the approval must not resurrect the token.
    let db = setup_db().await;
    insert_plan(db.pool(), &sample_plan("p-race")).await.unwrap();
    update_plan_state(db.pool(), "p-race", "ready_for_review").await.unwrap();
    set_reopened(db.pool(), "p-race").await.unwrap();

    let err =
        set_approved(db.pool(), "p-race", "2026-08-01T00:00:00Z", "tok-race").await.unwrap_err();
    assert!(matches!(err, DbError::CasFailed(_)), "got {err:?}");
    let row = get_plan(db.pool(), "p-race", false).await.unwrap();
    assert_eq!(row.state, "draft");
    assert_eq!(row.approval_token, None);
}

#[tokio::test]
async fn approval_of_a_missing_plan_is_not_found() {
    let db = setup_db().await;
    let err = set_approved(db.pool(), "ghost", "2026-08-01T00:00:00Z", "tok").await.unwrap_err();
    assert!(matches!(err, DbError::NotFound(_)), "got {err:?}");
}

#[tokio::test]
async fn reopen_clears_the_approval() {
    let db = setup_db().await;
    insert_plan(db.pool(), &sample_plan("p-reopen")).await.unwrap();
    update_plan_state(db.pool(), "p-reopen", "ready_for_review").await.unwrap();
    set_approved(db.pool(), "p-reopen", "2026-08-01T00:00:00Z", "tok-r").await.unwrap();

    set_reopened(db.pool(), "p-reopen").await.unwrap();
    let row = get_plan(db.pool(), "p-reopen", false).await.unwrap();
    assert_eq!(row.state, "draft");
    assert_eq!(row.approval_token, None);
    assert_eq!(row.approved_at, None);
}

#[tokio::test]
async fn reopen_of_an_applying_plan_reports_invalid_state_not_missing() {
    // `applying` has no `→ draft` edge. Reporting this as NotFound told the
    // caller a plan it had just read had disappeared.
    let db = setup_db().await;
    insert_plan(db.pool(), &sample_plan("p-applying")).await.unwrap();
    update_plan_state(db.pool(), "p-applying", "applying").await.unwrap();

    let err = set_reopened(db.pool(), "p-applying").await.unwrap_err();
    assert!(matches!(err, DbError::CasFailed(_)), "got {err:?}");
    assert!(format!("{err}").contains("found 'applying'"), "{err}");
}

#[tokio::test]
async fn reopen_of_a_missing_plan_is_not_found() {
    let db = setup_db().await;
    let err = set_reopened(db.pool(), "ghost").await.unwrap_err();
    assert!(matches!(err, DbError::NotFound(_)), "got {err:?}");
}

#[tokio::test]
async fn failed_first_ordering() {
    let db = setup_db().await;
    insert_plan(db.pool(), &sample_plan("p-draft")).await.unwrap();
    insert_plan(db.pool(), &sample_plan("p-failed")).await.unwrap();
    update_plan_state(db.pool(), "p-failed", "failed").await.unwrap();

    let rows = list_plans(db.pool(), &["draft".to_owned(), "failed".to_owned()], &[], None, 100)
        .await
        .unwrap();
    assert_eq!(rows[0].id, "p-failed", "failed plan should be first");
    assert_eq!(rows[1].id, "p-draft");
}

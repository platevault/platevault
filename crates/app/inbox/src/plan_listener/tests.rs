// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;
use audit::bus::EventBus;
use audit::event_bus::{PlanApplyingCompleted, Source};
use persistence_core::Database;
use persistence_inbox::repositories::inbox::InsertInboxItem;
use persistence_plans::repositories::plans;
use targeting_resolver::cache::upsert_resolved;
use targeting_resolver::{AliasKind, ObjectType, ResolvedAlias, ResolvedIdentity, TargetSource};

pub async fn test_db() -> persistence_core::Database {
    persistence_core::test_support::setup_db().await
}

/// Poll `check` every 25 ms until it returns `Some(T)`, or panic after 2 s.
///
/// Mirrors `app_core/tests/support::poll_until` (PR #1470): replaces
/// fixed `tokio::time::sleep` barriers that fail on loaded Windows CI
/// runners where the scheduler may not wake within a short deadline.
async fn poll_until<F, Fut, T>(mut check: F, deadline_msg: &str) -> T
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Option<T>>,
{
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        if let Some(v) = check().await {
            return v;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "poll_until timed out after 2 s: {deadline_msg}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
}

/// Poll until `inbox_items.state` for `item_id` equals `expected`, panic
/// after 2 s. Replaces fixed-duration sleeps that are fragile on Windows.
async fn wait_item_state(pool: &sqlx::SqlitePool, item_id: &str, expected: &str) {
    let owned_id = item_id.to_owned();
    let owned_expected = expected.to_owned();
    poll_until(
        move || {
            let id = owned_id.clone();
            let exp = owned_expected.clone();
            let pool = pool.clone();
            async move {
                let row: Option<(String,)> =
                    sqlx::query_as("SELECT state FROM inbox_items WHERE id = ?")
                        .bind(&id)
                        .fetch_optional(&pool)
                        .await
                        .expect("poll inbox_items state");
                match row {
                    Some((s,)) if s == exp => Some(()),
                    _ => None,
                }
            }
        },
        &format!("inbox item {item_id} never reached state '{expected}'"),
    )
    .await;
}

/// Poll until the `inbox_plan_links` row for `item_id` is gone, panic after
/// 2 s.
///
/// `transition_via_plan_id` updates the item state and deletes the link as
/// two separate writes, so observing the new state does NOT imply the link
/// is already gone — asserting on it directly after `wait_item_state` is a
/// race that fails intermittently under load.
async fn wait_plan_link_deleted(pool: &sqlx::SqlitePool, item_id: &str) {
    let owned_id = item_id.to_owned();
    poll_until(
        move || {
            let id = owned_id.clone();
            let pool = pool.clone();
            async move {
                let link = inbox_repo::get_plan_link(&pool, &id).await.expect("poll plan link");
                link.is_none().then_some(())
            }
        },
        &format!("plan link for inbox item {item_id} was never deleted"),
    )
    .await;
}

fn make_bus(db: &Database) -> EventBus {
    EventBus::with_pool(db.pool().clone())
}

async fn setup_item_with_plan(db: &Database, item_id: &str, plan_id: &str) {
    inbox_repo::insert_inbox_item(
        db.pool(),
        &InsertInboxItem {
            id: item_id,
            root_id: "root-1",
            relative_path: "test",
            file_count: 1,
            content_signature: Some("sig"),
            lane: "fits",
        },
    )
    .await
    .unwrap();

    inbox_repo::upsert_classification(
        db.pool(),
        &inbox_repo::UpsertClassification {
            inbox_item_id: item_id,
            result: "classified",
            frame_type: Some("light"),
            content_signature: "sig",
            unclassified_file_count: 0,
        },
    )
    .await
    .unwrap();

    // A confirmable item carries its own frame type (spec 058 SC-003);
    // `insert_inbox_item` leaves it NULL, which would model an illegal row.
    sqlx::query("UPDATE inbox_items SET frame_type = 'light' WHERE id = ?")
        .bind(item_id)
        .execute(db.pool())
        .await
        .unwrap();

    inbox_repo::update_inbox_item_state(db.pool(), item_id, "plan_open").await.unwrap();

    let plan = plans::InsertPlan {
        id: plan_id,
        title: "Test plan",
        origin: "inbox",
        origin_path: None,
        plan_type: "split",
        destructive_destination: "archive",
        parent_plan_id: None,
        total_bytes_required: 0,
    };
    plans::insert_plan(db.pool(), &plan).await.unwrap();

    inbox_repo::insert_plan_link_conn(
        db.pool().acquire().await.unwrap().as_mut(),
        item_id,
        plan_id,
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn applied_plan_transitions_to_resolved() {
    let db = test_db().await;
    let bus = make_bus(&db);
    setup_item_with_plan(&db, "item-t1", "plan-t1").await;

    start_inbox_plan_listener(db.pool().clone(), &bus, ResolveCache::in_memory().unwrap());

    let payload = PlanApplyingCompleted {
        plan_id: "plan-t1".to_owned(),
        run_id: "run-1".to_owned(),
        terminal_state: "applied".to_owned(),
        items_applied: 1,
        items_failed: 0,
        items_skipped: 0,
        items_cancelled: 0,
        at: "2025-10-10T22:00:00Z".to_owned(),
    };

    bus.publish(TOPIC_PLAN_APPLYING_COMPLETED, Source::System, payload).await.unwrap();

    wait_item_state(db.pool(), "item-t1", "resolved").await;

    let item = inbox_repo::get_inbox_item(db.pool(), "item-t1").await.unwrap();
    assert_eq!(item.state, "resolved");

    wait_plan_link_deleted(db.pool(), "item-t1").await;
}

/// issue #1256: a `plan.applying.completed`("applied") event must trigger
/// prompt resolution of pending `ingest_resolution` rows on its own — no
/// periodic backstop task is running in this test at all, so if the event
/// path didn't drain-and-backfill immediately, this row would never
/// resolve within the test's short sleep window (it previously only
/// resolved on a ~30s timer this test doesn't run).
#[tokio::test]
async fn applied_plan_triggers_prompt_target_resolution() {
    let db = test_db().await;
    let bus = make_bus(&db);
    setup_item_with_plan(&db, "item-t9", "plan-t9").await;

    // A `library_root` + `file_record` so the `ingest_resolution` FK holds,
    // plus a `pending` row left over from an earlier (unrelated) ingest —
    // mirrors `app_core_targets::ingest_resolution`'s own
    // `drain_cache_hit_resolves_without_resolver` test fixture.
    let root_id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO library_root (id, label, current_path, kind, state, created_at)
         VALUES (?, 'test', '/tmp/test', 'local', 'active', '2026-01-01T00:00:00Z')",
    )
    .bind(&root_id)
    .execute(db.pool())
    .await
    .unwrap();
    let image_id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO file_record
            (id, root_id, relative_path, size_bytes, mtime, state, first_seen_at, last_seen_at)
         VALUES (?, ?, 'pending.fits', 1, '2026-01-01T00:00:00Z', 'observed',
                 '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
    )
    .bind(&image_id)
    .bind(&root_id)
    .execute(db.pool())
    .await
    .unwrap();

    // Seed a resolvable canonical target (cache/seed hit — no network
    // needed) and force a `pending` row directly, bypassing the inline
    // cache-hit path in `associate_or_enqueue`.
    upsert_resolved(
        db.pool(),
        &ResolvedIdentity {
            simbad_oid: Some(1_575_544),
            primary_designation: "M 31".to_owned(),
            common_name: Some("Andromeda Galaxy".to_owned()),
            object_type: ObjectType::Galaxy,
            otype_raw: String::new(),
            galdim_majaxis_arcmin: None,
            galdim_minaxis_arcmin: None,
            galdim_angle_deg: None,
            ra_deg: 10.684_708,
            dec_deg: 41.268_75,
            v_mag: None,
            aliases: vec![
                ResolvedAlias::new("M 31", AliasKind::Designation),
                ResolvedAlias::new("NGC 224", AliasKind::Designation),
            ],
            source: TargetSource::Resolved,
        },
    )
    .await
    .unwrap();
    app_core_targets::ingest_resolution::enqueue(db.pool(), &image_id, "NGC 224").await.unwrap();

    start_inbox_plan_listener(db.pool().clone(), &bus, ResolveCache::in_memory().unwrap());

    let payload = PlanApplyingCompleted {
        plan_id: "plan-t9".to_owned(),
        run_id: "run-t9".to_owned(),
        terminal_state: "applied".to_owned(),
        items_applied: 1,
        items_failed: 0,
        items_skipped: 0,
        items_cancelled: 0,
        at: "2026-07-20T00:00:00Z".to_owned(),
    };
    bus.publish(TOPIC_PLAN_APPLYING_COMPLETED, Source::System, payload).await.unwrap();

    // Well under the 30s periodic backstop interval — proves the event
    // path itself resolves promptly rather than depending on the timer.
    // Uses poll_until (25 ms poll, 2 s cap) instead of a fixed sleep so
    // Windows CI runners under load don't time out (PR #1470 pattern).
    let owned_image_id = image_id.clone();
    let pool_for_poll = db.pool().clone();
    poll_until(
        move || {
            let id = owned_image_id.clone();
            let pool = pool_for_poll.clone();
            async move {
                let row: Option<(String,)> =
                    sqlx::query_as("SELECT state FROM ingest_resolution WHERE image_id = ?")
                        .bind(&id)
                        .fetch_optional(&pool)
                        .await
                        .expect("poll ingest_resolution state");
                match row {
                    Some((s,)) if s == "resolved" => Some(()),
                    _ => None,
                }
            }
        },
        &format!("ingest_resolution row for image {image_id} never reached 'resolved'"),
    )
    .await;

    let (state, target_id): (String, Option<String>) =
        sqlx::query_as("SELECT state, target_id FROM ingest_resolution WHERE image_id = ?")
            .bind(&image_id)
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(
        state, "resolved",
        "plan-applied event must trigger prompt resolution, not wait on a 30s backstop"
    );
    assert!(target_id.is_some());
}

#[tokio::test]
async fn failed_plan_transitions_back_to_classified() {
    let db = test_db().await;
    let bus = make_bus(&db);
    setup_item_with_plan(&db, "item-t2", "plan-t2").await;

    start_inbox_plan_listener(db.pool().clone(), &bus, ResolveCache::in_memory().unwrap());

    let payload = PlanApplyingCompleted {
        plan_id: "plan-t2".to_owned(),
        run_id: "run-2".to_owned(),
        terminal_state: "failed".to_owned(),
        items_applied: 0,
        items_failed: 1,
        items_skipped: 0,
        items_cancelled: 0,
        at: "2025-10-10T22:00:00Z".to_owned(),
    };

    bus.publish(TOPIC_PLAN_APPLYING_COMPLETED, Source::System, payload).await.unwrap();

    wait_item_state(db.pool(), "item-t2", "classified").await;

    let item = inbox_repo::get_inbox_item(db.pool(), "item-t2").await.unwrap();
    assert_eq!(item.state, "classified");
}

#[tokio::test]
async fn discarded_plan_transitions_to_classified() {
    let db = test_db().await;
    let bus = make_bus(&db);
    setup_item_with_plan(&db, "item-t3", "plan-t3").await;

    start_inbox_plan_listener(db.pool().clone(), &bus, ResolveCache::in_memory().unwrap());

    let payload = audit::event_bus::PlanDiscarded {
        plan_id: "plan-t3".to_owned(),
        prior_state: "ready_for_review".to_owned(),
        discarded_at: "2025-10-10T22:00:00Z".to_owned(),
    };

    bus.publish(TOPIC_PLAN_DISCARDED, Source::User, payload).await.unwrap();

    wait_item_state(db.pool(), "item-t3", "classified").await;

    let item = inbox_repo::get_inbox_item(db.pool(), "item-t3").await.unwrap();
    assert_eq!(item.state, "classified");
}

/// spec 058 SC-003 on the `plan.discarded` listener — the sibling writer to
/// `cancel_inbox_plan`. Both used to stamp the literal `classified`, so a
/// guard on either one alone leaves the other lying about the row.
#[tokio::test]
async fn discarded_plan_does_not_report_classified_without_a_frame_type_sc003() {
    let db = test_db().await;
    let bus = make_bus(&db);
    setup_item_with_plan(&db, "item-sc003", "plan-sc003").await;
    sqlx::query("UPDATE inbox_items SET frame_type = NULL WHERE id = 'item-sc003'")
        .execute(db.pool())
        .await
        .unwrap();

    start_inbox_plan_listener(db.pool().clone(), &bus, ResolveCache::in_memory().unwrap());

    let payload = audit::event_bus::PlanDiscarded {
        plan_id: "plan-sc003".to_owned(),
        prior_state: "ready_for_review".to_owned(),
        discarded_at: "2025-10-10T22:00:00Z".to_owned(),
    };
    bus.publish(TOPIC_PLAN_DISCARDED, Source::User, payload).await.unwrap();

    wait_item_state(db.pool(), "item-sc003", "pending_classification").await;

    let item = inbox_repo::get_inbox_item(db.pool(), "item-sc003").await.unwrap();
    assert_eq!(
        item.state, "pending_classification",
        "an item with no frame type must not report `classified` after its plan is discarded"
    );
}

// ── spec 048 US1/T012: calibration master frame_ids population ─────────────

/// Set up a real-file, applied (`item_state='succeeded'`) master-item plan
/// linked to `item_id`/`plan_id`, with the master file written under
/// `tmp`/`rel` at `size` bytes. Returns `(root_id, rel)`.
pub async fn setup_master_item_plan(
    db: &Database,
    tmp: &std::path::Path,
    item_id: &str,
    plan_id: &str,
    size: usize,
) -> (&'static str, &'static str) {
    let root_id = "cal-root";
    let rel = "master_dark.fits";
    std::fs::write(tmp.join(rel), vec![0u8; size]).unwrap();

    sqlx::query(
        "INSERT INTO registered_sources (id, kind, path, scan_depth, created_at, created_via)
         VALUES (?, 'calibration', ?, 'recursive', '2026-01-01T00:00:00Z', 'first_run')",
    )
    .bind(root_id)
    .bind(tmp.to_str().unwrap())
    .execute(db.pool())
    .await
    .unwrap();

    inbox_repo::insert_inbox_item(
        db.pool(),
        &InsertInboxItem {
            id: item_id,
            root_id,
            relative_path: rel,
            file_count: 1,
            content_signature: Some("sig"),
            lane: "fits",
        },
    )
    .await
    .unwrap();
    sqlx::query(
        "UPDATE inbox_items SET is_master_item = 1, master_frame_type = 'dark' WHERE id = ?",
    )
    .bind(item_id)
    .execute(db.pool())
    .await
    .unwrap();
    inbox_repo::update_inbox_item_state(db.pool(), item_id, "plan_open").await.unwrap();

    plans::insert_plan(
        db.pool(),
        &plans::InsertPlan {
            id: plan_id,
            title: "Master apply",
            origin: "inbox",
            origin_path: None,
            plan_type: "split",
            destructive_destination: "archive",
            parent_plan_id: None,
            total_bytes_required: 0,
        },
    )
    .await
    .unwrap();
    plans::insert_plan_item(
        db.pool(),
        &plans::InsertPlanItem {
            id: "master-plan-1-item-0",
            plan_id,
            item_index: 0,
            name: "[DARK MASTER] master_dark.fits",
            action: "catalogue",
            from_root_id: Some(root_id),
            from_relative_path: rel,
            to_root_id: Some(root_id),
            to_relative_path: rel,
            reason: "inbox_master",
            protection: "normal",
            linked_entity: None,
            provenance_json: None,
            archive_path: None,
            source_id: None,
            category: None,
        },
    )
    .await
    .unwrap();
    sqlx::query("UPDATE plan_items SET item_state = 'succeeded' WHERE plan_id = ?")
        .bind(plan_id)
        .execute(db.pool())
        .await
        .unwrap();

    inbox_repo::insert_plan_link_conn(
        db.pool().acquire().await.unwrap().as_mut(),
        item_id,
        plan_id,
    )
    .await
    .unwrap();
    (root_id, rel)
}

/// A completed master-item plan must write a real-sized `file_record` for
/// the applied master file and reference it in `calibration_session.
/// frame_ids`, replacing the historical `'[]'` placeholder.
#[tokio::test]
async fn master_item_apply_writes_frame_record_and_frame_ids() {
    let db = test_db().await;
    let bus = make_bus(&db);
    let tmp = tempfile::tempdir().unwrap();
    let item_id = "master-item-1";
    let plan_id = "master-plan-1";
    let size: usize = 4096;
    let (root_id, rel) = setup_master_item_plan(&db, tmp.path(), item_id, plan_id, size).await;

    start_inbox_plan_listener(db.pool().clone(), &bus, ResolveCache::in_memory().unwrap());

    let payload = PlanApplyingCompleted {
        plan_id: plan_id.to_owned(),
        run_id: "run-master-1".to_owned(),
        terminal_state: "applied".to_owned(),
        items_applied: 1,
        items_failed: 0,
        items_skipped: 0,
        items_cancelled: 0,
        at: "2026-07-04T00:00:00Z".to_owned(),
    };
    bus.publish(TOPIC_PLAN_APPLYING_COMPLETED, Source::System, payload).await.unwrap();

    // Poll for the calibration_session row rather than sleeping a fixed
    // duration — same PR #1470 pattern applied to the master apply path.
    let item_id_for_poll = item_id.to_owned();
    let pool_for_poll = db.pool().clone();
    poll_until(
        move || {
            let id = item_id_for_poll.clone();
            let pool = pool_for_poll.clone();
            async move {
                let row: Option<(String,)> = sqlx::query_as(
                    "SELECT frame_ids FROM calibration_session \
                     WHERE source_inbox_item_id = ?",
                )
                .bind(&id)
                .fetch_optional(&pool)
                .await
                .expect("poll calibration_session");
                row.map(|_| ())
            }
        },
        &format!("calibration_session for item {item_id} never appeared"),
    )
    .await;

    let (frame_ids_json,): (String,) =
        sqlx::query_as("SELECT frame_ids FROM calibration_session WHERE source_inbox_item_id = ?")
            .bind(item_id)
            .fetch_one(db.pool())
            .await
            .unwrap();
    let frame_ids: Vec<String> = serde_json::from_str(&frame_ids_json).unwrap();
    assert_eq!(frame_ids.len(), 1, "frame_ids must reference the applied master file_record");

    let (size_bytes, stored_root, stored_rel): (i64, String, String) =
        sqlx::query_as("SELECT size_bytes, root_id, relative_path FROM file_record WHERE id = ?")
            .bind(&frame_ids[0])
            .fetch_one(db.pool())
            .await
            .unwrap();
    let expected_size = i64::try_from(size).unwrap();
    assert_eq!(size_bytes, expected_size, "real on-disk size, never 0");
    assert_eq!(stored_root, root_id);
    assert_eq!(stored_rel, rel);

    // Regression for #470 round 6's twin bug: `calibration_session.root_id`
    // (migration 0021) had the identical never-written gap as
    // `acquisition_session.root_id` — this test already drives the real
    // registered_sources → plan-apply → plan_listener path, so it is the
    // right place to lock the fix in rather than adding a parallel test.
    let (session_root_id,): (String,) =
        sqlx::query_as("SELECT root_id FROM calibration_session WHERE source_inbox_item_id = ?")
            .bind(item_id)
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(
        session_root_id, root_id,
        "calibration_session.root_id must be set to the real registered source id, not left \
         empty/unset"
    );
}

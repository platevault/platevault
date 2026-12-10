#![allow(clippy::doc_markdown)]
// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! astro-plan-2k9bh: a root lookup that fails with a database error stops the
//! operation before any claim, move, trash, delete or state record. Only a
//! genuine "not found" may take the unresolved-root path.
//!
//! Each test makes one lookup fail by dropping the table it reads, then calls
//! the public entry point and checks that no file changed and no state was
//! recorded. Every root id is a fresh UUID, so the process-global
//! `registered_sources` cache cannot answer for a dropped table.

mod support;

use contracts_core::error_code::ErrorCode;
use persistence_plans::repositories::plan_apply as apply_repo;
use persistence_plans::repositories::plans as plans_repo;
use sqlx::SqlitePool;
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// A root in the legacy `library_root` table (the first table a lookup reads).
async fn library_root(pool: &SqlitePool, path: &Path) -> String {
    let id = Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO library_root (id, label, current_path, kind, state, created_at) \
         VALUES (?, 'lib', ?, 'local', 'active', '2026-01-01T00:00:00Z')",
    )
    .bind(&id)
    .bind(path.to_str().expect("utf-8 path"))
    .execute(pool)
    .await
    .expect("insert library_root");
    id
}

/// A root in `registered_sources` (the fallback table a lookup reads second).
async fn registered_root(pool: &SqlitePool, path: &Path) -> String {
    let id = Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO registered_sources \
         (id, kind, path, scan_depth, created_at, created_via, organization_state) \
         VALUES (?, 'light_frames', ?, 'recursive', '2026-01-01T00:00:00Z', 'first_run', 'organized')",
    )
    .bind(&id)
    .bind(path.to_str().expect("utf-8 path"))
    .execute(pool)
    .await
    .expect("insert registered_sources");
    id
}

/// Make every `registered_sources` read fail with a database error.
async fn break_fallback_lookup(pool: &SqlitePool) {
    sqlx::query("DROP TABLE registered_sources").execute(pool).await.expect("drop table");
}

async fn insert_plan(pool: &SqlitePool, plan_id: &str) {
    plans_repo::insert_plan(
        pool,
        &plans_repo::InsertPlan {
            id: plan_id,
            title: "Root lookup error",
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
}

struct Item<'a> {
    index: i64,
    action: &'a str,
    from_root: &'a str,
    from: &'a str,
    to_root: Option<&'a str>,
    to: &'a str,
    archive_path: Option<&'a str>,
}

async fn insert_item(pool: &SqlitePool, plan_id: &str, item: &Item<'_>) -> String {
    let id = format!("{plan_id}-item-{}", item.index);
    plans_repo::insert_plan_item(
        pool,
        &plans_repo::InsertPlanItem {
            id: &id,
            plan_id,
            item_index: item.index,
            name: "file.fits",
            action: item.action,
            from_root_id: Some(item.from_root),
            from_relative_path: item.from,
            to_root_id: item.to_root,
            to_relative_path: item.to,
            reason: "test",
            protection: "normal",
            linked_entity: None,
            provenance_json: None,
            archive_path: item.archive_path,
            source_id: None,
            category: None,
        },
    )
    .await
    .expect("insert_plan_item");
    id
}

fn write_file(path: &Path) -> PathBuf {
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    std::fs::write(path, b"fits-data").expect("write");
    path.to_path_buf()
}

async fn plan_state(pool: &SqlitePool, plan_id: &str) -> String {
    plans_repo::get_plan(pool, plan_id, false).await.expect("get_plan").state
}

async fn item_state(pool: &SqlitePool, item_id: &str) -> String {
    sqlx::query_scalar("SELECT item_state FROM plan_items WHERE id = ?")
        .bind(item_id)
        .fetch_one(pool)
        .await
        .expect("item_state")
}

async fn count_rows(pool: &SqlitePool, table: &str, plan_id: &str) -> i64 {
    let sql = match table {
        "plan_apply_runs" => "SELECT COUNT(*) FROM plan_apply_runs WHERE plan_id = ?",
        "plan_apply_events" => "SELECT COUNT(*) FROM plan_apply_events WHERE plan_id = ?",
        other => panic!("count_rows: unknown table {other}"),
    };
    sqlx::query_scalar(sql).bind(plan_id).fetch_one(pool).await.expect("count rows")
}

/// A cross-root move: the source root resolves from `library_root`, the
/// destination root lives only in `registered_sources`.
async fn seed_cross_root_move(
    pool: &SqlitePool,
    plan_id: &str,
    src_dir: &Path,
    dst_dir: &Path,
) -> (PathBuf, String) {
    let src_root = library_root(pool, src_dir).await;
    let dst_root = registered_root(pool, dst_dir).await;
    let src = write_file(&src_dir.join("light.fits"));
    insert_plan(pool, plan_id).await;
    let item_id = insert_item(
        pool,
        plan_id,
        &Item {
            index: 1,
            action: "move",
            from_root: &src_root,
            from: "light.fits",
            to_root: Some(&dst_root),
            to: "sorted/light.fits",
            archive_path: None,
        },
    )
    .await;
    plans_repo::update_plan_state(pool, plan_id, "ready_for_review").await.expect("ready");
    plans_repo::set_approved(pool, plan_id, "2026-07-13T00:00:00Z", "tok").await.expect("approve");
    (src, item_id)
}

fn assert_no_move(src: &Path, src_dir: &Path, dst_dir: &Path) {
    assert!(src.exists(), "the source file must not move");
    assert!(!src_dir.join("sorted").exists(), "nothing may land in the source root");
    assert!(!dst_dir.join("sorted").exists(), "nothing may land in the destination root");
}

// ── Blocker 1: apply and resume root maps ──────────────────────────────────────

/// A destination lookup error must stop `apply_plan` before the claim and the
/// state CAS. A partial map would join the relative destination to the SOURCE
/// root and move the file within the wrong volume.
#[tokio::test]
async fn apply_refuses_when_destination_root_lookup_fails() {
    let (db, _repo, bus) = support::setup().await;
    let src_dir = tempfile::tempdir().expect("tempdir");
    let dst_dir = tempfile::tempdir().expect("tempdir");
    let plan_id = Uuid::new_v4().to_string();
    let (src, item_id) =
        seed_cross_root_move(db.pool(), &plan_id, src_dir.path(), dst_dir.path()).await;
    break_fallback_lookup(db.pool()).await;

    let result = app_core::plan_apply::apply_plan(db.pool(), &bus, &plan_id, "tok", None).await;
    // Let a wrongly spawned executor finish before checking the disk.
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;

    let err = result.expect_err("a failed destination lookup must refuse apply");
    assert_eq!(err.code, ErrorCode::InternalDatabase);
    assert_eq!(plan_state(db.pool(), &plan_id).await, "approved");
    assert_eq!(item_state(db.pool(), &item_id).await, "pending");
    assert_eq!(count_rows(db.pool(), "plan_apply_runs", &plan_id).await, 0);
    assert_no_move(&src, src_dir.path(), dst_dir.path());
}

/// Seed a paused run on a cross-root move whose pause reason has nothing to
/// re-validate, so resume reaches the root map.
async fn seed_paused_cross_root_move(
    pool: &SqlitePool,
    plan_id: &str,
    src_dir: &Path,
    dst_dir: &Path,
    pause_reason: &str,
) -> (PathBuf, String, String) {
    let (src, item_id) = seed_cross_root_move(pool, plan_id, src_dir, dst_dir).await;
    let run_id = Uuid::new_v4().to_string();
    apply_repo::cas_approved_to_applying(pool, plan_id, &run_id, "tok", 1, 1)
        .await
        .expect("cas_approved_to_applying");
    apply_repo::pause_run(pool, plan_id, &run_id, pause_reason, 0, 0, 0, 0, 1)
        .await
        .expect("pause_run");
    (src, item_id, run_id)
}

/// Assert a refused resume left the paused run exactly as it was.
async fn assert_still_paused(pool: &SqlitePool, plan_id: &str, run_id: &str, events_before: i64) {
    assert_eq!(plan_state(pool, plan_id).await, "paused", "a refused resume must stay paused");
    let run = apply_repo::get_active_run(pool, plan_id)
        .await
        .expect("get_active_run")
        .expect("the paused run row must remain");
    assert_eq!(run.id, run_id);
    assert_eq!(
        count_rows(pool, "plan_apply_events", plan_id).await,
        events_before,
        "a refused resume must record no transition"
    );
}

#[tokio::test]
async fn resume_refuses_when_destination_root_lookup_fails() {
    let (db, _repo, bus) = support::setup().await;
    let src_dir = tempfile::tempdir().expect("tempdir");
    let dst_dir = tempfile::tempdir().expect("tempdir");
    let plan_id = Uuid::new_v4().to_string();
    let (src, item_id, run_id) =
        seed_paused_cross_root_move(db.pool(), &plan_id, src_dir.path(), dst_dir.path(), "crash")
            .await;
    let events_before = count_rows(db.pool(), "plan_apply_events", &plan_id).await;
    break_fallback_lookup(db.pool()).await;

    let result = app_core::plan_apply::resume_plan(db.pool(), &bus, &plan_id, &run_id).await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;

    let err = result.expect_err("a failed destination lookup must refuse resume");
    assert_eq!(err.code, ErrorCode::InternalDatabase);
    assert_still_paused(db.pool(), &plan_id, &run_id, events_before).await;
    assert_eq!(item_state(db.pool(), &item_id).await, "pending");
    assert_no_move(&src, src_dir.path(), dst_dir.path());
}

// ── Blocker 2: resume probe-path lookups ───────────────────────────────────────

/// Two rooted moves under one `registered_sources` root; item 1 failed with
/// `pause_reason` and the run paused. Returns the item ids, sources and run id.
async fn seed_paused_two_item_plan(
    pool: &SqlitePool,
    plan_id: &str,
    dir: &Path,
    pause_reason: &str,
) -> (Vec<String>, Vec<PathBuf>, String) {
    let root = registered_root(pool, dir).await;
    insert_plan(pool, plan_id).await;
    let mut ids = Vec::new();
    let mut sources = Vec::new();
    for index in 1..=2 {
        let from = format!("raw/{index}.fits");
        sources.push(write_file(&dir.join(&from)));
        let to = format!("sorted/{index}.fits");
        let item = Item {
            index,
            action: "move",
            from_root: &root,
            from: &from,
            to_root: Some(&root),
            to: &to,
            archive_path: None,
        };
        ids.push(insert_item(pool, plan_id, &item).await);
    }
    plans_repo::update_plan_state(pool, plan_id, "ready_for_review").await.expect("ready");
    plans_repo::set_approved(pool, plan_id, "2026-07-13T00:00:00Z", "tok").await.expect("approve");
    let run_id = Uuid::new_v4().to_string();
    apply_repo::cas_approved_to_applying(pool, plan_id, &run_id, "tok", 2, 2)
        .await
        .expect("cas_approved_to_applying");
    sqlx::query(
        "UPDATE plan_items SET item_state = 'failed', failure_reason = ?, item_stale = 1 \
         WHERE id = ?",
    )
    .bind(format!("{pause_reason}: simulated"))
    .bind(&ids[0])
    .execute(pool)
    .await
    .expect("fail item 1");
    apply_repo::pause_run(pool, plan_id, &run_id, pause_reason, 0, 1, 0, 0, 1)
        .await
        .expect("pause_run");
    (ids, sources, run_id)
}

/// A failed fallback lookup while picking the stale, volume or disk probe
/// path must refuse resume, not skip the probe.
async fn resume_refuses_when_probe_root_lookup_fails(pause_reason: &str) {
    let (db, _repo, bus) = support::setup().await;
    let dir = tempfile::tempdir().expect("tempdir");
    let plan_id = Uuid::new_v4().to_string();
    let (ids, sources, run_id) =
        seed_paused_two_item_plan(db.pool(), &plan_id, dir.path(), pause_reason).await;
    let events_before = count_rows(db.pool(), "plan_apply_events", &plan_id).await;
    break_fallback_lookup(db.pool()).await;

    let result = app_core::plan_apply::resume_plan(db.pool(), &bus, &plan_id, &run_id).await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;

    let err = result.expect_err("a failed probe-root lookup must refuse resume");
    assert_eq!(err.code, ErrorCode::InternalDatabase, "{pause_reason}");
    assert_still_paused(db.pool(), &plan_id, &run_id, events_before).await;
    assert_eq!(item_state(db.pool(), &ids[1]).await, "pending");
    for src in &sources {
        assert!(src.exists(), "{pause_reason}: no source may move");
    }
    assert!(!dir.path().join("sorted").exists(), "{pause_reason}: nothing may be written");
}

#[tokio::test]
async fn resume_refuses_volume_recheck_when_root_lookup_fails() {
    resume_refuses_when_probe_root_lookup_fails("volume.unavailable").await;
}

#[tokio::test]
async fn resume_refuses_disk_recheck_when_root_lookup_fails() {
    resume_refuses_when_probe_root_lookup_fails("disk.full").await;
}

#[tokio::test]
async fn resume_refuses_stale_recheck_when_fallback_root_lookup_fails() {
    resume_refuses_when_probe_root_lookup_fails("item.stale").await;
}

// ── Blocker 3: approval ────────────────────────────────────────────────────────

#[tokio::test]
async fn approve_refuses_when_root_lookup_fails() {
    let (db, _repo, bus) = support::setup().await;
    let dir = tempfile::tempdir().expect("tempdir");
    let plan_id = Uuid::new_v4().to_string();
    let root = registered_root(db.pool(), dir.path()).await;
    let src = write_file(&dir.path().join("light.fits"));
    insert_plan(db.pool(), &plan_id).await;
    let item_id = insert_item(
        db.pool(),
        &plan_id,
        &Item {
            index: 1,
            action: "move",
            from_root: &root,
            from: "light.fits",
            to_root: Some(&root),
            to: "sorted/light.fits",
            archive_path: None,
        },
    )
    .await;
    plans_repo::update_plan_state(db.pool(), &plan_id, "ready_for_review").await.expect("ready");
    break_fallback_lookup(db.pool()).await;

    let err = app_core::plans::approve_plan(db.pool(), &bus, &plan_id, "tester")
        .await
        .expect_err("a failed root lookup must refuse approval");
    assert_eq!(err.code, ErrorCode::InternalDatabase);
    assert_eq!(plan_state(db.pool(), &plan_id).await, "ready_for_review");
    let size: Option<i64> =
        sqlx::query_scalar("SELECT approved_size_bytes FROM plan_items WHERE id = ?")
            .bind(&item_id)
            .fetch_one(db.pool())
            .await
            .expect("snapshot");
    assert_eq!(size, None, "no snapshot may be recorded");
    assert!(src.exists());
}

// ── Blocker 4: archive trash and permanent delete ──────────────────────────────

/// Two archived items: one under a root that resolves, one under a root whose
/// lookup fails. Neither file may be touched.
async fn seed_archive(
    pool: &SqlitePool,
    plan_id: &str,
    ok_dir: &Path,
    bad_dir: &Path,
) -> [PathBuf; 2] {
    let ok_root = library_root(pool, ok_dir).await;
    let bad_root = registered_root(pool, bad_dir).await;
    let ok_file = write_file(&ok_dir.join("archive/a.fits"));
    let bad_file = write_file(&bad_dir.join("archive/b.fits"));
    insert_plan(pool, plan_id).await;
    for (index, root, rel) in [(1, &ok_root, "archive/a.fits"), (2, &bad_root, "archive/b.fits")] {
        insert_item(
            pool,
            plan_id,
            &Item {
                index,
                action: "archive",
                from_root: root,
                from: rel,
                to_root: None,
                to: "",
                archive_path: Some(rel),
            },
        )
        .await;
    }
    break_fallback_lookup(pool).await;
    [ok_file, bad_file]
}

#[tokio::test]
async fn send_archive_to_trash_refuses_when_any_root_lookup_fails() {
    let (db, _repo, bus) = support::setup().await;
    let ok_dir = tempfile::tempdir().expect("tempdir");
    let bad_dir = tempfile::tempdir().expect("tempdir");
    let plan_id = Uuid::new_v4().to_string();
    let files = seed_archive(db.pool(), &plan_id, ok_dir.path(), bad_dir.path()).await;

    let err = app_core::plans::send_archive_to_trash(db.pool(), &bus, &plan_id)
        .await
        .expect_err("a failed root lookup must refuse the whole batch");
    assert_eq!(err.code, ErrorCode::InternalDatabase);
    for file in &files {
        assert!(file.exists(), "no archived file may be trashed: {}", file.display());
    }
}

#[tokio::test]
async fn permanently_delete_archive_refuses_when_any_root_lookup_fails() {
    let (db, _repo, bus) = support::setup().await;
    let ok_dir = tempfile::tempdir().expect("tempdir");
    let bad_dir = tempfile::tempdir().expect("tempdir");
    let plan_id = Uuid::new_v4().to_string();
    let files = seed_archive(db.pool(), &plan_id, ok_dir.path(), bad_dir.path()).await;

    let err = app_core::plans::permanently_delete_archive(
        db.pool(),
        &bus,
        &plan_id,
        app_core::plans::PERMANENT_DELETE_CONFIRM_TEXT,
        false,
    )
    .await
    .expect_err("a failed root lookup must refuse the whole batch");
    assert_eq!(err.code, ErrorCode::InternalDatabase);
    for file in &files {
        assert!(file.exists(), "no archived file may be deleted: {}", file.display());
    }
}

// ── Blocker 5: crash reconciliation ────────────────────────────────────────────

#[tokio::test]
async fn reconcile_refuses_when_root_lookup_fails() {
    let (db, _repo, _bus) = support::setup().await;
    let dir = tempfile::tempdir().expect("tempdir");
    let plan_id = Uuid::new_v4().to_string();
    let root = registered_root(db.pool(), dir.path()).await;
    let src = write_file(&dir.path().join("raw/light.fits"));
    insert_plan(db.pool(), &plan_id).await;
    let item_id = insert_item(
        db.pool(),
        &plan_id,
        &Item {
            index: 1,
            action: "move",
            from_root: &root,
            from: "raw/light.fits",
            to_root: Some(&root),
            to: "sorted/light.fits",
            archive_path: None,
        },
    )
    .await;
    plans_repo::update_plan_state(db.pool(), &plan_id, "ready_for_review").await.expect("ready");
    plans_repo::set_approved(db.pool(), &plan_id, "2026-07-13T00:00:00Z", "tok")
        .await
        .expect("approve");
    let run_id = Uuid::new_v4().to_string();
    apply_repo::cas_approved_to_applying(db.pool(), &plan_id, &run_id, "tok", 1, 1)
        .await
        .expect("cas_approved_to_applying");
    let swept = app_core::plan_apply::sweep_crashed_applying_plans(db.pool()).await.expect("sweep");
    assert!(swept.contains(&plan_id));
    let events_before = count_rows(db.pool(), "plan_apply_events", &plan_id).await;
    break_fallback_lookup(db.pool()).await;

    app_core::plan_apply::reconcile_crashed_plans(db.pool(), std::slice::from_ref(&plan_id))
        .await
        .expect_err("a failed root lookup must stop reconciliation");
    assert_eq!(item_state(db.pool(), &item_id).await, "pending", "no false failure");
    assert_eq!(count_rows(db.pool(), "plan_apply_events", &plan_id).await, events_before);
    assert!(src.exists());
}

// ── Crash recovery retried after a lookup error (review round 2, blocker 1) ────

/// Hide `registered_sources` so lookups fail, without losing its rows.
async fn hide_fallback_lookup(pool: &SqlitePool) {
    sqlx::query("ALTER TABLE registered_sources RENAME TO registered_sources_hidden")
        .execute(pool)
        .await
        .expect("hide table");
}

async fn restore_fallback_lookup(pool: &SqlitePool) {
    sqlx::query("ALTER TABLE registered_sources_hidden RENAME TO registered_sources")
        .execute(pool)
        .await
        .expect("restore table");
}

/// A cross-root move that reached its destination before a crash; the boot
/// sweep has paused the plan, and boot reconciliation failed on the
/// destination lookup. Returns the source, destination, item and run ids.
async fn seed_crashed_completed_move(
    pool: &SqlitePool,
    plan_id: &str,
    src_dir: &Path,
    dst_dir: &Path,
) -> (PathBuf, PathBuf, String, String) {
    let (src, item_id) = seed_cross_root_move(pool, plan_id, src_dir, dst_dir).await;
    let run_id = Uuid::new_v4().to_string();
    apply_repo::cas_approved_to_applying(pool, plan_id, &run_id, "tok", 1, 1)
        .await
        .expect("cas_approved_to_applying");
    // The move completed on disk; the crash came before its outcome was recorded.
    let dst = dst_dir.join("sorted/light.fits");
    std::fs::create_dir_all(dst.parent().expect("parent")).expect("mkdir");
    std::fs::rename(&src, &dst).expect("move");

    let swept = app_core::plan_apply::sweep_crashed_applying_plans(pool).await.expect("sweep");
    assert_eq!(swept, vec![plan_id.to_string()]);
    hide_fallback_lookup(pool).await;
    app_core::plan_apply::reconcile_crashed_plans(pool, &swept)
        .await
        .expect_err("boot reconciliation must stop on the failed lookup");
    assert_eq!(item_state(pool, &item_id).await, "pending");
    (src, dst, item_id, run_id)
}

fn assert_moved_once(src: &Path, dst: &Path) {
    assert!(!src.exists(), "the completed move must not be undone or replayed");
    assert_eq!(std::fs::read(dst).expect("destination file"), b"fits-data");
}

/// Crash resume must not replay a completed move whose boot reconciliation
/// failed: it refuses while the lookup still fails, then heals the move once
/// the lookup works again.
#[tokio::test]
async fn crash_resume_reconciles_before_running_and_heals_completed_move() {
    let (db, _repo, bus) = support::setup().await;
    let src_dir = tempfile::tempdir().expect("tempdir");
    let dst_dir = tempfile::tempdir().expect("tempdir");
    let plan_id = Uuid::new_v4().to_string();
    let (src, dst, item_id, run_id) =
        seed_crashed_completed_move(db.pool(), &plan_id, src_dir.path(), dst_dir.path()).await;
    let events_before = count_rows(db.pool(), "plan_apply_events", &plan_id).await;

    let err = app_core::plan_apply::resume_plan(db.pool(), &bus, &plan_id, &run_id)
        .await
        .expect_err("crash resume must refuse while reconciliation cannot run");
    assert_eq!(err.code, ErrorCode::InternalDatabase);
    assert_still_paused(db.pool(), &plan_id, &run_id, events_before).await;
    assert_eq!(item_state(db.pool(), &item_id).await, "pending");

    restore_fallback_lookup(db.pool()).await;
    app_core::plan_apply::resume_plan(db.pool(), &bus, &plan_id, &run_id)
        .await
        .expect("crash resume after the lookup works again");
    wait_until_not_applying(db.pool(), &plan_id).await;

    assert_eq!(item_state(db.pool(), &item_id).await, "succeeded", "healed, not failed");
    assert_moved_once(&src, &dst);
}

/// A later boot reconciles a plan an earlier boot paused but could not
/// reconcile, even though the sweep no longer returns it.
#[tokio::test]
async fn later_boot_reconciles_plan_whose_reconciliation_failed() {
    let (db, _repo, _bus) = support::setup().await;
    let src_dir = tempfile::tempdir().expect("tempdir");
    let dst_dir = tempfile::tempdir().expect("tempdir");
    let plan_id = Uuid::new_v4().to_string();
    let (src, dst, item_id, _run_id) =
        seed_crashed_completed_move(db.pool(), &plan_id, src_dir.path(), dst_dir.path()).await;

    restore_fallback_lookup(db.pool()).await;
    let swept = app_core::plan_apply::sweep_crashed_applying_plans(db.pool()).await.expect("sweep");
    assert!(swept.is_empty(), "the plan is already paused");
    let report = app_core::plan_apply::reconcile_crashed_plans(db.pool(), &swept)
        .await
        .expect("boot reconciliation");

    assert_eq!(report.healed, 1);
    assert_eq!(item_state(db.pool(), &item_id).await, "succeeded");
    assert_eq!(plan_state(db.pool(), &plan_id).await, "paused");
    assert_moved_once(&src, &dst);
}

/// Wait until the resumed executor has left `applying`.
async fn wait_until_not_applying(pool: &SqlitePool, plan_id: &str) {
    for _ in 0..200 {
        if plan_state(pool, plan_id).await != "applying" {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("the resumed run never left applying");
}

/// Success events the plan recorded for `item_id`.
async fn success_events(pool: &SqlitePool, item_id: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM plan_apply_events WHERE item_id = ? AND new_state = 'succeeded'",
    )
    .bind(item_id)
    .fetch_one(pool)
    .await
    .expect("count success events")
}

/// One approved item that crashed before it ran: the boot sweep pauses the
/// plan and a successful boot check finds the item not started. Returns the
/// run id.
async fn crash_before_item_ran(pool: &SqlitePool, plan_id: &str, item_id: &str) -> String {
    plans_repo::update_plan_state(pool, plan_id, "ready_for_review").await.expect("ready");
    plans_repo::set_approved(pool, plan_id, "2026-07-13T00:00:00Z", "tok").await.expect("approve");
    let run_id = Uuid::new_v4().to_string();
    apply_repo::cas_approved_to_applying(pool, plan_id, &run_id, "tok", 1, 1)
        .await
        .expect("cas_approved_to_applying");
    let swept = app_core::plan_apply::sweep_crashed_applying_plans(pool).await.expect("sweep");
    let report =
        app_core::plan_apply::reconcile_crashed_plans(pool, &swept).await.expect("boot check");
    assert_eq!(report.left_for_resume, 1, "the boot check finds the item not started");
    assert_eq!(item_state(pool, item_id).await, "pending");
    run_id
}

/// Resume a crash-paused run and wait for its executor to finish.
async fn resume_and_settle(pool: &SqlitePool, bus: &audit::EventBus, plan_id: &str, run_id: &str) {
    app_core::plan_apply::resume_plan(pool, bus, plan_id, run_id).await.expect("crash resume");
    wait_until_not_applying(pool, plan_id).await;
}

// ── Round 4: resume never reports work the executor did not do ────────────────

/// A delete whose source directory loses search permission while paused must
/// not count as done: the boot check found it not started, so resume hands it
/// to the executor, which cannot reach the file (astro-plan-2k9bh).
#[cfg(unix)]
#[tokio::test]
async fn crash_resume_does_not_count_an_unreachable_delete_as_done() {
    use std::os::unix::fs::PermissionsExt;
    let (db, _repo, bus) = support::setup().await;
    let root_dir = tempfile::tempdir().expect("tempdir");
    let locked = root_dir.path().join("locked");
    let src = write_file(&locked.join("light.fits"));
    let root = library_root(db.pool(), root_dir.path()).await;
    let plan_id = Uuid::new_v4().to_string();
    insert_plan(db.pool(), &plan_id).await;
    let item_id = insert_item(
        db.pool(),
        &plan_id,
        &Item {
            index: 1,
            action: "delete",
            from_root: &root,
            from: "locked/light.fits",
            to_root: None,
            to: "",
            archive_path: None,
        },
    )
    .await;
    let run_id = crash_before_item_ran(db.pool(), &plan_id, &item_id).await;

    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o600)).expect("chmod");
    let denied = std::fs::symlink_metadata(&src).is_err();
    resume_and_settle(db.pool(), &bus, &plan_id, &run_id).await;
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).expect("chmod");
    if !denied {
        return; // running as root: permissions are not enforced
    }

    assert_ne!(item_state(db.pool(), &item_id).await, "succeeded");
    assert_ne!(plan_state(db.pool(), &plan_id).await, "applied");
    assert_eq!(success_events(db.pool(), &item_id).await, 0, "no success event");
    assert_eq!(std::fs::read(&src).expect("source intact"), b"fits-data");
}

/// A link whose destination gets an unrelated file while paused must not
/// count as done: that file is not the link (astro-plan-2k9bh).
#[tokio::test]
async fn crash_resume_does_not_count_an_unrelated_destination_as_a_link() {
    let (db, _repo, bus) = support::setup().await;
    let src_dir = tempfile::tempdir().expect("tempdir");
    let dst_dir = tempfile::tempdir().expect("tempdir");
    write_file(&src_dir.path().join("light.fits"));
    let src_root = library_root(db.pool(), src_dir.path()).await;
    let dst_root = library_root(db.pool(), dst_dir.path()).await;
    let plan_id = Uuid::new_v4().to_string();
    insert_plan(db.pool(), &plan_id).await;
    let item_id = insert_item(
        db.pool(),
        &plan_id,
        &Item {
            index: 1,
            action: "link",
            from_root: &src_root,
            from: "light.fits",
            to_root: Some(&dst_root),
            to: "view/light.fits",
            archive_path: None,
        },
    )
    .await;
    let run_id = crash_before_item_ran(db.pool(), &plan_id, &item_id).await;

    let dst = dst_dir.path().join("view/light.fits");
    std::fs::create_dir_all(dst.parent().expect("parent")).expect("mkdir");
    std::fs::write(&dst, b"unrelated").expect("unrelated file");
    resume_and_settle(db.pool(), &bus, &plan_id, &run_id).await;

    assert_ne!(item_state(db.pool(), &item_id).await, "succeeded");
    assert_ne!(plan_state(db.pool(), &plan_id).await, "applied");
    assert_eq!(success_events(db.pool(), &item_id).await, 0, "no success event");
    let meta = std::fs::symlink_metadata(&dst).expect("destination");
    assert!(!meta.file_type().is_symlink(), "no link was made");
    assert_eq!(std::fs::read(&dst).expect("destination"), b"unrelated");
}

/// A boot check holds for its own crash only: after the run resumes and
/// crashes again, even on the same run id, recovery checks the item again.
#[tokio::test]
async fn a_new_crash_of_the_same_run_is_recovered_again() {
    let (db, _repo, _bus) = support::setup().await;
    let src_dir = tempfile::tempdir().expect("tempdir");
    let dst_dir = tempfile::tempdir().expect("tempdir");
    let plan_id = Uuid::new_v4().to_string();
    let (_src, item_id) =
        seed_cross_root_move(db.pool(), &plan_id, src_dir.path(), dst_dir.path()).await;
    let run_id = Uuid::new_v4().to_string();
    apply_repo::cas_approved_to_applying(db.pool(), &plan_id, &run_id, "tok", 1, 1)
        .await
        .expect("cas_approved_to_applying");

    let swept = app_core::plan_apply::sweep_crashed_applying_plans(db.pool()).await.expect("sweep");
    let first =
        app_core::plan_apply::reconcile_crashed_plans(db.pool(), &swept).await.expect("boot");
    assert_eq!(first.left_for_resume, 1);
    let again =
        app_core::plan_apply::reconcile_crashed_plans(db.pool(), &swept).await.expect("boot");
    assert_eq!(again, app_core::plan_apply::ReconcileReport::default(), "recovered once");

    // The same run resumes, then crashes again before the item ran.
    apply_repo::resume_run(db.pool(), &plan_id, &run_id).await.expect("resume_run");
    let swept = app_core::plan_apply::sweep_crashed_applying_plans(db.pool()).await.expect("sweep");
    let second =
        app_core::plan_apply::reconcile_crashed_plans(db.pool(), &swept).await.expect("boot");
    assert_eq!(second.left_for_resume, 1, "a new crash is recovered again");
    assert_eq!(item_state(db.pool(), &item_id).await, "pending");
}

// ── Round 5: one recovery per crash, exact proof only ─────────────────────────

/// Events that moved `item_id` to `state`.
async fn events_to(pool: &SqlitePool, item_id: &str, state: &str) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM plan_apply_events WHERE item_id = ? AND new_state = ?")
        .bind(item_id)
        .bind(state)
        .fetch_one(pool)
        .await
        .expect("count events")
}

/// Boot and resume racing on one crash: exactly one recovers it. The move
/// that completed before the crash is recorded once, and never replayed.
#[tokio::test]
async fn overlapping_boot_and_resume_recover_a_crash_once() {
    let (db, _repo, bus) = support::setup().await;
    let src_dir = tempfile::tempdir().expect("tempdir");
    let dst_dir = tempfile::tempdir().expect("tempdir");
    let plan_id = Uuid::new_v4().to_string();
    let (src, item_id) =
        seed_cross_root_move(db.pool(), &plan_id, src_dir.path(), dst_dir.path()).await;
    let run_id = Uuid::new_v4().to_string();
    apply_repo::cas_approved_to_applying(db.pool(), &plan_id, &run_id, "tok", 1, 1)
        .await
        .expect("cas_approved_to_applying");
    let dst = dst_dir.path().join("sorted/light.fits");
    std::fs::create_dir_all(dst.parent().expect("parent")).expect("mkdir");
    std::fs::rename(&src, &dst).expect("move");
    let swept = app_core::plan_apply::sweep_crashed_applying_plans(db.pool()).await.expect("sweep");

    // A claim another caller holds stops both boot and resume.
    assert!(apply_repo::claim_crash_recovery(db.pool(), &plan_id, &run_id).await.expect("claim"));
    let report =
        app_core::plan_apply::reconcile_crashed_plans(db.pool(), &swept).await.expect("boot");
    assert_eq!(report, app_core::plan_apply::ReconcileReport::default());
    let err = app_core::plan_apply::resume_plan(db.pool(), &bus, &plan_id, &run_id)
        .await
        .expect_err("a resume during another recovery must refuse");
    assert_eq!(err.code, ErrorCode::RunNotPaused);
    assert_eq!(item_state(db.pool(), &item_id).await, "pending");
    apply_repo::release_crash_recovery(db.pool(), &run_id, false).await.expect("release");

    let (boot, resume) = tokio::join!(
        app_core::plan_apply::reconcile_crashed_plans(db.pool(), &swept),
        app_core::plan_apply::resume_plan(db.pool(), &bus, &plan_id, &run_id),
    );
    let healed_by_boot = boot.expect("boot").healed;
    if resume.is_ok() {
        wait_until_not_applying(db.pool(), &plan_id).await;
    } else {
        app_core::plan_apply::resume_plan(db.pool(), &bus, &plan_id, &run_id)
            .await
            .expect("resume after boot recovered");
        wait_until_not_applying(db.pool(), &plan_id).await;
    }
    assert!(healed_by_boot <= 1);
    assert_eq!(item_state(db.pool(), &item_id).await, "succeeded");
    assert_eq!(success_events(db.pool(), &item_id).await, 1, "recorded once");
    assert_moved_once(&src, &dst);
}

/// Blocker 2: a retry that was `applying` at the crash but never started is
/// reset, and resume really runs it and records its outcome.
#[tokio::test]
async fn crash_resume_runs_an_unstarted_retry() {
    let (db, _repo, bus) = support::setup().await;
    let src_dir = tempfile::tempdir().expect("tempdir");
    let dst_dir = tempfile::tempdir().expect("tempdir");
    let plan_id = Uuid::new_v4().to_string();
    let (src, item_id) =
        seed_cross_root_move(db.pool(), &plan_id, src_dir.path(), dst_dir.path()).await;
    let run_id = Uuid::new_v4().to_string();
    apply_repo::cas_approved_to_applying(db.pool(), &plan_id, &run_id, "tok", 1, 1)
        .await
        .expect("cas_approved_to_applying");
    // A mid-run retry: the item went `failed -> applying`, then the app crashed.
    sqlx::query("UPDATE plan_items SET item_state = 'applying' WHERE id = ?")
        .bind(&item_id)
        .execute(db.pool())
        .await
        .expect("applying");
    let swept = app_core::plan_apply::sweep_crashed_applying_plans(db.pool()).await.expect("sweep");
    let report =
        app_core::plan_apply::reconcile_crashed_plans(db.pool(), &swept).await.expect("boot");
    assert_eq!(report.left_for_resume, 1);
    assert_eq!(item_state(db.pool(), &item_id).await, "pending", "reset to run");

    resume_and_settle(db.pool(), &bus, &plan_id, &run_id).await;
    assert_eq!(item_state(db.pool(), &item_id).await, "succeeded");
    assert_eq!(success_events(db.pool(), &item_id).await, 1, "terminal event written");
    assert_moved_once(&src, &dst_dir.path().join("sorted/light.fits"));
}

/// Blocker 3: a completed move whose destination cannot be read is not
/// replayed. Resume refuses and records nothing; once access is back, a later
/// resume heals the move.
#[cfg(unix)]
#[tokio::test]
async fn crash_resume_refuses_while_a_completed_move_is_unreadable() {
    use std::os::unix::fs::PermissionsExt;
    let (db, _repo, bus) = support::setup().await;
    let src_dir = tempfile::tempdir().expect("tempdir");
    let dst_dir = tempfile::tempdir().expect("tempdir");
    let plan_id = Uuid::new_v4().to_string();
    let (src, item_id) =
        seed_cross_root_move(db.pool(), &plan_id, src_dir.path(), dst_dir.path()).await;
    let run_id = Uuid::new_v4().to_string();
    apply_repo::cas_approved_to_applying(db.pool(), &plan_id, &run_id, "tok", 1, 1)
        .await
        .expect("cas_approved_to_applying");
    let sorted = dst_dir.path().join("sorted");
    let dst = sorted.join("light.fits");
    std::fs::create_dir_all(&sorted).expect("mkdir");
    std::fs::rename(&src, &dst).expect("move");
    app_core::plan_apply::sweep_crashed_applying_plans(db.pool()).await.expect("sweep");
    let events_before = count_rows(db.pool(), "plan_apply_events", &plan_id).await;

    std::fs::set_permissions(&sorted, std::fs::Permissions::from_mode(0o600)).expect("chmod");
    let denied = std::fs::symlink_metadata(&dst).is_err();
    let refused = app_core::plan_apply::resume_plan(db.pool(), &bus, &plan_id, &run_id).await;
    std::fs::set_permissions(&sorted, std::fs::Permissions::from_mode(0o700)).expect("chmod");
    if !denied {
        return; // running as root: permissions are not enforced
    }
    let err = refused.expect_err("resume must refuse while the disk cannot be read");
    assert_eq!(err.code, ErrorCode::RunNotPaused);
    assert_still_paused(db.pool(), &plan_id, &run_id, events_before).await;
    assert_eq!(item_state(db.pool(), &item_id).await, "pending");

    resume_and_settle(db.pool(), &bus, &plan_id, &run_id).await;
    assert_eq!(item_state(db.pool(), &item_id).await, "succeeded");
    assert_moved_once(&src, &dst);
}

/// Blocker 4: recovery checks the destination and action the executor uses:
/// a link stored as source-view generation stores it (absolute destination,
/// no destination root), and an archive the plan sends to system trash.
#[cfg(unix)]
#[tokio::test]
async fn recovery_checks_the_executor_destination_and_action() {
    let (db, _repo, _bus) = support::setup().await;
    let src_dir = tempfile::tempdir().expect("tempdir");
    let view_dir = tempfile::tempdir().expect("tempdir");
    let src = write_file(&src_dir.path().join("light.fits"));
    write_file(&src_dir.path().join("dark.fits"));
    let root = library_root(db.pool(), src_dir.path()).await;
    let plan_id = Uuid::new_v4().to_string();
    insert_plan(db.pool(), &plan_id).await;
    sqlx::query("UPDATE plans SET destructive_destination = 'trash' WHERE id = ?")
        .bind(&plan_id)
        .execute(db.pool())
        .await
        .expect("trash choice");
    // Generation stores the view root on the plan and an absolute destination.
    plans_repo::set_destination_root(db.pool(), &plan_id, view_dir.path().to_str().expect("utf-8"))
        .await
        .expect("destination root");
    let view = view_dir.path().join("light.fits");
    let link_id = insert_item(
        db.pool(),
        &plan_id,
        &Item {
            index: 1,
            action: "link",
            from_root: &root,
            from: "light.fits",
            to_root: None,
            to: view.to_str().expect("utf-8"),
            archive_path: None,
        },
    )
    .await;
    let archive_id = insert_item(
        db.pool(),
        &plan_id,
        &Item {
            index: 2,
            action: "archive",
            from_root: &root,
            from: "dark.fits",
            to_root: None,
            to: "",
            archive_path: Some(".astro-plan-archive/dark.fits"),
        },
    )
    .await;
    plans_repo::update_plan_state(db.pool(), &plan_id, "ready_for_review").await.expect("ready");
    plans_repo::set_approved(db.pool(), &plan_id, "2026-07-13T00:00:00Z", "tok")
        .await
        .expect("approve");
    let run_id = Uuid::new_v4().to_string();
    apply_repo::cas_approved_to_applying(db.pool(), &plan_id, &run_id, "tok", 2, 2)
        .await
        .expect("cas_approved_to_applying");
    // Both ran before the crash: the link exists, the file went to the trash.
    std::os::unix::fs::symlink(&src, &view).expect("symlink");
    std::fs::remove_file(src_dir.path().join("dark.fits")).expect("trashed");

    let swept = app_core::plan_apply::sweep_crashed_applying_plans(db.pool()).await.expect("sweep");
    let report =
        app_core::plan_apply::reconcile_crashed_plans(db.pool(), &swept).await.expect("boot");
    assert_eq!(report.healed, 2);
    assert!(!report.needs_user_review());
    assert_eq!(item_state(db.pool(), &link_id).await, "succeeded");
    assert_eq!(item_state(db.pool(), &archive_id).await, "succeeded");
    assert_eq!(std::fs::read_link(&view).expect("link"), src, "the link is kept");
}

/// Blocker 5: a directory where the moved file should be is not proof. The
/// item needs review: it is failed with no success event, it is not replayed
/// on resume, and the directory is left as it is.
#[tokio::test]
async fn a_directory_at_the_destination_needs_review() {
    let (db, _repo, bus) = support::setup().await;
    let src_dir = tempfile::tempdir().expect("tempdir");
    let dst_dir = tempfile::tempdir().expect("tempdir");
    let plan_id = Uuid::new_v4().to_string();
    let (src, item_id) =
        seed_cross_root_move(db.pool(), &plan_id, src_dir.path(), dst_dir.path()).await;
    let run_id = Uuid::new_v4().to_string();
    apply_repo::cas_approved_to_applying(db.pool(), &plan_id, &run_id, "tok", 1, 1)
        .await
        .expect("cas_approved_to_applying");
    std::fs::remove_file(&src).expect("source gone");
    let dst = dst_dir.path().join("sorted/light.fits");
    std::fs::create_dir_all(&dst).expect("a directory, not the file");

    let swept = app_core::plan_apply::sweep_crashed_applying_plans(db.pool()).await.expect("sweep");
    let report =
        app_core::plan_apply::reconcile_crashed_plans(db.pool(), &swept).await.expect("boot");
    assert_eq!(report.ambiguous_plan_ids, vec![plan_id.clone()]);
    assert_eq!(item_state(db.pool(), &item_id).await, "failed");
    let reason: Option<String> =
        sqlx::query_scalar("SELECT failure_reason FROM plan_items WHERE id = ?")
            .bind(&item_id)
            .fetch_one(db.pool())
            .await
            .expect("reason");
    assert_eq!(reason.as_deref(), Some("interrupted: needs review"));

    resume_and_settle(db.pool(), &bus, &plan_id, &run_id).await;
    assert_eq!(item_state(db.pool(), &item_id).await, "failed", "not replayed or cancelled");
    assert_eq!(events_to(db.pool(), &item_id, "succeeded").await, 0, "no success event");
    assert_eq!(events_to(db.pool(), &item_id, "cancelled").await, 0);
    assert!(dst.is_dir(), "the directory is left as it is");
}

/// Compile-time check, never run: the desktop shell spawns these entry points
/// and Tauri commands need their futures `Send` for every lifetime. A
/// borrowing iterator held across the root lookups broke that on CI.
#[allow(dead_code)]
fn root_lookup_entry_points_are_send(pool: SqlitePool, bus: audit::EventBus) {
    tokio::spawn(async move {
        let ids = vec![String::new()];
        let _ = app_core::plan_apply::reconcile_crashed_plans(&pool, &ids).await;
        let _ = app_core::plan_apply::apply_plan(&pool, &bus, "p", "t", None).await;
        let _ = app_core::plan_apply::resume_plan(&pool, &bus, "p", "r").await;
        let _ = app_core::plans::approve_plan(&pool, &bus, "p", "a").await;
        let _ = app_core::plans::send_archive_to_trash(&pool, &bus, "p").await;
    });
}

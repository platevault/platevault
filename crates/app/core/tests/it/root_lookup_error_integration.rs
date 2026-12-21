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

use crate::support;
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
    support::set_approved(pool, plan_id, "2026-07-13T00:00:00Z", "tok").await.expect("approve");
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
    apply_repo::pause_run_with_counts(pool, plan_id, &run_id, pause_reason, 0, 0, 0, 0, 1)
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
    support::set_approved(pool, plan_id, "2026-07-13T00:00:00Z", "tok").await.expect("approve");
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
    apply_repo::pause_run_with_counts(pool, plan_id, &run_id, pause_reason, 0, 1, 0, 0, 1)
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

// ── Blocker 5: crash recovery ──────────────────────────────────────────────────────

/// Seed an approved one-move plan under `root` and start its run, so boot
/// recovery pauses it as crashed.
async fn seed_crashed_move(pool: &SqlitePool, plan_id: &str, root: &str) -> String {
    insert_plan(pool, plan_id).await;
    let item_id = insert_item(
        pool,
        plan_id,
        &Item {
            index: 1,
            action: "move",
            from_root: root,
            from: "raw/light.fits",
            to_root: Some(root),
            to: "sorted/light.fits",
            archive_path: None,
        },
    )
    .await;
    plans_repo::update_plan_state(pool, plan_id, "ready_for_review").await.expect("ready");
    support::set_approved(pool, plan_id, "2026-07-13T00:00:00Z", "tok").await.expect("approve");
    let run_id = Uuid::new_v4().to_string();
    apply_repo::cas_approved_to_applying(pool, plan_id, &run_id, "tok", 1, 1)
        .await
        .expect("cas_approved_to_applying");
    item_id
}

/// Boot recovery reads no root (astro_plan-x21gg): a root lookup that fails
/// with a database error stops neither plan's recovery, and neither plan's
/// item is decided from the disk. Both plans are paused for the crash; their
/// never-started items stay `pending` for resume.
#[tokio::test]
async fn recovery_does_not_depend_on_root_lookup() {
    let (db, _repo, _bus) = support::setup().await;
    let a_dir = tempfile::tempdir().expect("tempdir");
    let b_dir = tempfile::tempdir().expect("tempdir");
    let plan_a = Uuid::new_v4().to_string();
    let plan_b = Uuid::new_v4().to_string();

    // Plan A: the disk looks like its move already happened.
    let a_root = library_root(db.pool(), a_dir.path()).await;
    let a_item = seed_crashed_move(db.pool(), &plan_a, &a_root).await;
    let a_dst = write_file(&a_dir.path().join("sorted/light.fits"));

    // Plan B: its root lives only in registered_sources, whose lookup will fail.
    let b_root = registered_root(db.pool(), b_dir.path()).await;
    let b_item = seed_crashed_move(db.pool(), &plan_b, &b_root).await;
    let b_src = write_file(&b_dir.path().join("raw/light.fits"));
    let events_before = [
        count_rows(db.pool(), "plan_apply_events", &plan_a).await,
        count_rows(db.pool(), "plan_apply_events", &plan_b).await,
    ];
    break_fallback_lookup(db.pool()).await;

    let recovered =
        app_core::plan_apply::sweep_crashed_applying_plans(db.pool()).await.expect("recover");
    assert!(recovered.contains(&plan_a) && recovered.contains(&plan_b), "{recovered:?}");
    let report =
        app_core::plan_apply::reconcile_crashed_plans(db.pool(), &recovered).await.expect("report");
    assert_eq!(report.healed, 0, "nothing is healed from the disk");

    for ((plan, item), before) in
        [(&plan_a, &a_item), (&plan_b, &b_item)].into_iter().zip(events_before)
    {
        assert_eq!(plan_state(db.pool(), plan).await, "paused");
        assert_eq!(item_state(db.pool(), item).await, "pending", "never started, so pending");
        assert_eq!(count_rows(db.pool(), "plan_apply_events", plan).await, before, "no event");
    }
    assert!(a_dst.exists() && b_src.exists(), "recovery touches no file");

    // The next boot recovers neither plan again.
    let next =
        app_core::plan_apply::sweep_crashed_applying_plans(db.pool()).await.expect("recover");
    assert!(!next.contains(&plan_a) && !next.contains(&plan_b), "next boot: {next:?}");
}

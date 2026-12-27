#![allow(clippy::doc_markdown)]
// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! astro_plan-x21gg PR-A: boot recovery of a crashed plan apply reads no path
//! and infers no outcome from disk.
//!
//! Each test seeds a plan the way a crash leaves it: the plan `applying`, its
//! run open, and some items `applying` (claimed or retried, so maybe started).
//! It then runs the boot sequence the desktop app runs (`sweep`, then
//! `reconcile`) and checks that every `applying` item is `failed` with the
//! `plan_apply.interrupted` code, that `pending` items stay `pending`, and that
//! no `succeeded` row or event is written. The disk states are the ones review
//! 6 of #2091 showed the old presence probe misreading (hazards 3 to 7).

use crate::support;
use contracts_core::error_code::ErrorCode;
use persistence_plans::repositories::plan_apply as apply_repo;
use persistence_plans::repositories::plans as plans_repo;
use sqlx::SqlitePool;
use std::path::{Path, PathBuf};
use uuid::Uuid;

const TOKEN: &str = "tok-x21gg";
const INTERRUPTED: &str = "plan_apply.interrupted";

/// A `registered_sources` root at `path`.
async fn register_root(pool: &SqlitePool, path: &Path) -> String {
    let id = Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO registered_sources \
         (id, kind, path, scan_depth, created_at, created_via, organization_state) \
         VALUES (?, 'light_frames', ?, 'recursive', '2026-01-01T00:00:00Z', 'first_run', 'organized')",
    )
    .bind(&id)
    .bind(path.to_str().expect("utf-8 root path"))
    .execute(pool)
    .await
    .expect("insert registered_sources");
    id
}

struct Item<'a> {
    action: &'a str,
    from: &'a str,
    to: &'a str,
    archive_path: Option<&'a str>,
    linked_entity: Option<&'a str>,
}

impl<'a> Item<'a> {
    fn new(action: &'a str, from: &'a str, to: &'a str) -> Self {
        Self { action, from, to, archive_path: None, linked_entity: None }
    }
}

/// Insert an approved plan with `items` under `root_id`, start its run, and
/// return the item ids in order. Snapshots are taken at approval, as
/// `approve_plan` does, so a later resume passes the snapshot check.
async fn seed_running_plan(
    pool: &SqlitePool,
    plan_id: &str,
    root_id: &str,
    items: &[Item<'_>],
) -> (Vec<String>, String) {
    seed_plan(pool, plan_id, root_id, items, true).await
}

/// Insert an approved plan with `items`, as [`seed_running_plan`] does, and
/// start its run only when `start_run` is set.
async fn seed_plan(
    pool: &SqlitePool,
    plan_id: &str,
    root_id: &str,
    items: &[Item<'_>],
    start_run: bool,
) -> (Vec<String>, String) {
    plans_repo::insert_plan(
        pool,
        &plans_repo::InsertPlan {
            id: plan_id,
            title: "Crash recovery",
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
    let mut ids = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let id = format!("{plan_id}-item-{i}");
        plans_repo::insert_plan_item(
            pool,
            &plans_repo::InsertPlanItem {
                id: &id,
                plan_id,
                item_index: i64::try_from(i + 1).expect("index"),
                name: "file.fits",
                action: item.action,
                from_root_id: Some(root_id),
                from_relative_path: item.from,
                to_root_id: Some(root_id),
                to_relative_path: item.to,
                reason: "test",
                protection: "normal",
                linked_entity: item.linked_entity,
                provenance_json: None,
                archive_path: item.archive_path,
                source_id: None,
                category: None,
            },
        )
        .await
        .expect("insert_plan_item");
        ids.push(id);
    }
    plans_repo::update_plan_state(pool, plan_id, "ready_for_review").await.expect("ready");
    support::set_approved(pool, plan_id, "2026-12-01T00:00:00Z", TOKEN).await.expect("approve");
    if !start_run {
        return (ids, String::new());
    }
    let run_id = Uuid::new_v4().to_string();
    let n = i64::try_from(items.len()).expect("count");
    apply_repo::cas_approved_to_applying(pool, plan_id, &run_id, TOKEN, n, n)
        .await
        .expect("cas_approved_to_applying");
    (ids, run_id)
}

/// Mark an item `applying`, as a claimed or retried item is at a crash.
async fn mark_applying(pool: &SqlitePool, item_id: &str) {
    sqlx::query("UPDATE plan_items SET item_state = 'applying' WHERE id = ?")
        .bind(item_id)
        .execute(pool)
        .await
        .expect("mark applying");
}

/// The boot sequence of `apps/desktop/src-tauri/src/lib.rs`.
async fn boot(pool: &SqlitePool) -> app_core::plan_apply::ReconcileReport {
    let ids = app_core::plan_apply::sweep_crashed_applying_plans(pool).await.expect("sweep");
    app_core::plan_apply::reconcile_crashed_plans(pool, &ids).await.expect("reconcile")
}

async fn item_row(pool: &SqlitePool, item_id: &str) -> (String, Option<String>) {
    sqlx::query_as("SELECT item_state, failure_reason FROM plan_items WHERE id = ?")
        .bind(item_id)
        .fetch_one(pool)
        .await
        .expect("item row")
}

async fn plan_state(pool: &SqlitePool, plan_id: &str) -> String {
    plans_repo::get_plan(pool, plan_id, false).await.expect("get_plan").state
}

/// `(item_id, prior, new, failure_code, recoverable)` for every event of a plan.
type EventRow = (Option<String>, String, String, Option<String>, Option<i64>);

async fn events(pool: &SqlitePool, plan_id: &str) -> Vec<EventRow> {
    sqlx::query_as(
        "SELECT item_id, prior_state, new_state, failure_code, failure_recoverable \
         FROM plan_apply_events WHERE plan_id = ? ORDER BY at ASC, id ASC",
    )
    .bind(plan_id)
    .fetch_all(pool)
    .await
    .expect("events")
}

/// The item is `failed` with the interrupted code, and one recoverable
/// `applying -> failed` event carries that code.
async fn assert_interrupted(pool: &SqlitePool, plan_id: &str, item_id: &str) {
    let (state, reason) = item_row(pool, item_id).await;
    assert_eq!(state, "failed", "item {item_id} must be failed, not healed");
    assert!(
        reason.as_deref().is_some_and(|r| r.starts_with(INTERRUPTED)),
        "item {item_id} must carry the interrupted reason, got {reason:?}"
    );
    let mine: Vec<EventRow> = events(pool, plan_id)
        .await
        .into_iter()
        .filter(|e| e.0.as_deref() == Some(item_id))
        .collect();
    assert_eq!(mine.len(), 1, "exactly one event for item {item_id}: {mine:?}");
    assert_eq!((mine[0].1.as_str(), mine[0].2.as_str()), ("applying", "failed"));
    assert_eq!(mine[0].3.as_deref(), Some(INTERRUPTED));
    assert_eq!(mine[0].4, Some(1), "an interrupted item is recoverable");
}

async fn assert_no_succeeded(pool: &SqlitePool, plan_id: &str) {
    assert!(
        events(pool, plan_id).await.iter().all(|e| e.2 != "succeeded"),
        "boot recovery must write no succeeded event"
    );
    let n: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM plan_items WHERE plan_id = ? AND item_state = 'succeeded'",
    )
    .bind(plan_id)
    .fetch_one(pool)
    .await
    .expect("count");
    assert_eq!(n, 0, "boot recovery must mark no item succeeded");
}

fn write(path: &Path, bytes: &[u8]) -> PathBuf {
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    std::fs::write(path, bytes).expect("write");
    path.to_path_buf()
}

// ── Hazard 1: owner ───────────────────────────────────────────────────────────

/// A plan that boot recovery has not paused yet cannot be resumed: it is
/// still `applying`, so resume refuses before it registers a run.
#[tokio::test]
async fn resume_before_recovery_is_refused_while_applying() {
    let (db, _repo, bus) = support::setup().await;
    let dir = tempfile::tempdir().expect("tempdir");
    let root = register_root(db.pool(), dir.path()).await;
    write(&dir.path().join("raw/a.fits"), b"a");
    let plan = Uuid::new_v4().to_string();
    let (ids, run_id) = seed_running_plan(
        db.pool(),
        &plan,
        &root,
        &[Item::new("move", "raw/a.fits", "out/a.fits")],
    )
    .await;

    let err = app_core::plan_apply::resume_plan(db.pool(), &bus, &plan, &run_id)
        .await
        .expect_err("an applying plan is not resumable");
    assert_eq!(err.code, ErrorCode::RunNotPaused);
    assert!(dir.path().join("raw/a.fits").exists(), "nothing ran");
    assert_eq!(item_row(db.pool(), &ids[0]).await.0, "pending");
}

// ── Hazard 3: a wrong move destination ────────────────────────────────────────

#[tokio::test]
async fn move_with_unrelated_destination_is_interrupted_not_succeeded() {
    let (db, _repo, _bus) = support::setup().await;
    let dir = tempfile::tempdir().expect("tempdir");
    let root = register_root(db.pool(), dir.path()).await;
    let src = write(&dir.path().join("raw/a.fits"), b"approved bytes");
    let plan = Uuid::new_v4().to_string();
    let (ids, _) = seed_running_plan(
        db.pool(),
        &plan,
        &root,
        &[Item::new("move", "raw/a.fits", "out/a.fits")],
    )
    .await;
    mark_applying(db.pool(), &ids[0]).await;
    // After the crash the source is removed outside the app and an unrelated
    // file sits at the destination.
    std::fs::remove_file(&src).expect("remove src");
    let dst = write(&dir.path().join("out/a.fits"), b"unrelated");

    boot(db.pool()).await;

    assert_interrupted(db.pool(), &plan, &ids[0]).await;
    assert_no_succeeded(db.pool(), &plan).await;
    assert_eq!(std::fs::read(&dst).expect("dst"), b"unrelated", "recovery touches no file");
    assert_eq!(plan_state(db.pool(), &plan).await, "paused");
}

// ── Hazard 4: an offline source volume ────────────────────────────────────────

#[tokio::test]
async fn delete_on_offline_volume_is_interrupted_not_succeeded() {
    let (db, _repo, _bus) = support::setup().await;
    let volume = tempfile::tempdir().expect("tempdir");
    let root = register_root(db.pool(), volume.path()).await;
    write(&volume.path().join("raw/a.fits"), b"a");
    let plan = Uuid::new_v4().to_string();
    let (ids, _) =
        seed_running_plan(db.pool(), &plan, &root, &[Item::new("delete", "raw/a.fits", "")]).await;
    mark_applying(db.pool(), &ids[0]).await;
    // The volume is gone at boot: the root directory itself does not exist.
    let root_path = volume.path().to_path_buf();
    volume.close().expect("unmount");
    assert!(!root_path.exists());

    boot(db.pool()).await;

    assert_interrupted(db.pool(), &plan, &ids[0]).await;
    assert_no_succeeded(db.pool(), &plan).await;
}

// ── Hazard 5: a dangling link ─────────────────────────────────────────────────

#[cfg(unix)]
#[tokio::test]
async fn link_with_dangling_destination_is_interrupted() {
    let (db, _repo, _bus) = support::setup().await;
    let dir = tempfile::tempdir().expect("tempdir");
    let root = register_root(db.pool(), dir.path()).await;
    write(&dir.path().join("raw/a.fits"), b"a");
    let plan = Uuid::new_v4().to_string();
    let (ids, _) = seed_running_plan(
        db.pool(),
        &plan,
        &root,
        &[Item::new("link", "raw/a.fits", "view/a.fits")],
    )
    .await;
    mark_applying(db.pool(), &ids[0]).await;
    // Source gone; the destination holds a link to nothing.
    std::fs::remove_file(dir.path().join("raw/a.fits")).expect("remove src");
    std::fs::create_dir_all(dir.path().join("view")).expect("mkdir view");
    std::os::unix::fs::symlink(dir.path().join("nowhere"), dir.path().join("view/a.fits"))
        .expect("dangling link");

    boot(db.pool()).await;

    assert_interrupted(db.pool(), &plan, &ids[0]).await;
    assert_no_succeeded(db.pool(), &plan).await;
}

// ── Hazard 6: an occupied manifest ────────────────────────────────────────────

#[tokio::test]
async fn occupied_manifest_is_interrupted_and_not_replayed() {
    let (db, _repo, _bus) = support::setup().await;
    let dir = tempfile::tempdir().expect("tempdir");
    let root = register_root(db.pool(), dir.path()).await;
    let plan = Uuid::new_v4().to_string();
    let mut item = Item::new("write_manifest", "", "proj/.astro-plan-project.json");
    item.linked_entity = Some("project-1");
    let (ids, _) = seed_running_plan(db.pool(), &plan, &root, &[item]).await;
    mark_applying(db.pool(), &ids[0]).await;
    // Another project's marker occupies the destination.
    let marker = write(&dir.path().join("proj/.astro-plan-project.json"), b"{\"id\":\"other\"}");

    boot(db.pool()).await;

    assert_interrupted(db.pool(), &plan, &ids[0]).await;
    assert_no_succeeded(db.pool(), &plan).await;
    assert_eq!(std::fs::read(&marker).expect("marker"), b"{\"id\":\"other\"}", "not replayed");
}

// ── Hazard 7: an unreadable archive parent ────────────────────────────────────

/// An archive under a directory the app cannot search is interrupted, not
/// decided, at boot. Once access returns, retrying the item archives it.
#[cfg(unix)]
#[tokio::test]
async fn unreadable_archive_parent_is_interrupted_and_retryable() {
    use std::os::unix::fs::PermissionsExt;

    let (db, _repo, bus) = support::setup().await;
    let dir = tempfile::tempdir().expect("tempdir");
    let root = register_root(db.pool(), dir.path()).await;
    let src = write(&dir.path().join("locked/a.fits"), b"archive me");
    write(&dir.path().join("raw/b.fits"), b"b");
    let plan = Uuid::new_v4().to_string();
    let mut archive = Item::new("archive", "locked/a.fits", "");
    archive.archive_path = Some(".astro-plan-archive/locked/a.fits");
    let (ids, run_id) = seed_running_plan(
        db.pool(),
        &plan,
        &root,
        &[archive, Item::new("move", "raw/b.fits", "out/b.fits")],
    )
    .await;
    mark_applying(db.pool(), &ids[0]).await;

    let locked = dir.path().join("locked");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("chmod 000");
    if std::fs::read_dir(&locked).is_ok() {
        // Running as root: permissions do not lock the directory.
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        eprintln!("skipped: permissions do not apply to this user");
        return;
    }

    boot(db.pool()).await;
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).expect("chmod back");

    assert_interrupted(db.pool(), &plan, &ids[0]).await;
    assert_eq!(item_row(db.pool(), &ids[1]).await.0, "pending", "never-started item stays");

    // Access is back: resume, and retry the interrupted item while the run is live.
    let gate = fs_executor::run::pacing::ItemGate::install(&plan);
    app_core::plan_apply::resume_plan(db.pool(), &bus, &plan, &run_id).await.expect("resume");
    gate.wait_for_arrival().await;
    app_core::plan_apply::retry_plan_item(db.pool(), &plan, &ids[0])
        .await
        .expect("an interrupted item is retryable");
    drop(gate);

    support::wait_item_state(db.pool(), &ids[0], "succeeded").await;
    support::wait_plan_terminal(db.pool(), &plan).await;
    assert!(!src.exists(), "the retry archived the source");
    assert!(dir.path().join(".astro-plan-archive/locked/a.fits").exists());
    assert_eq!(item_row(db.pool(), &ids[1]).await.0, "succeeded");
}

// ── Model properties ──────────────────────────────────────────────────────────

/// A second boot changes nothing: the plan is already paused for a crash and
/// its items already converted.
#[tokio::test]
async fn recovery_is_idempotent_across_two_boots() {
    let (db, _repo, _bus) = support::setup().await;
    let dir = tempfile::tempdir().expect("tempdir");
    let root = register_root(db.pool(), dir.path()).await;
    write(&dir.path().join("raw/a.fits"), b"a");
    write(&dir.path().join("raw/b.fits"), b"b");
    let plan = Uuid::new_v4().to_string();
    let (ids, _) = seed_running_plan(
        db.pool(),
        &plan,
        &root,
        &[
            Item::new("move", "raw/a.fits", "out/a.fits"),
            Item::new("move", "raw/b.fits", "out/b.fits"),
        ],
    )
    .await;
    mark_applying(db.pool(), &ids[0]).await;

    let first = boot(db.pool()).await;
    let events_after_first = events(db.pool(), &plan).await;
    let counters_after_first = plans_repo::get_plan(db.pool(), &plan, false).await.expect("plan");
    let second = boot(db.pool()).await;

    assert_eq!(first.ambiguous_plan_ids, vec![plan.clone()], "first boot reports the plan");
    assert!(second.ambiguous_plan_ids.is_empty(), "second boot recovers nothing: {second:?}");
    assert_eq!(events(db.pool(), &plan).await, events_after_first, "no new event");
    let counters = plans_repo::get_plan(db.pool(), &plan, false).await.expect("plan");
    assert_eq!(
        (counters.items_failed, counters.items_pending),
        (counters_after_first.items_failed, counters_after_first.items_pending)
    );
    assert_eq!((counters.items_failed, counters.items_pending), (1, 1));
    assert_interrupted(db.pool(), &plan, &ids[0]).await;
    assert_eq!(item_row(db.pool(), &ids[1]).await.0, "pending");
}

/// I4: whatever the disk shows, boot recovery writes no `succeeded` row or
/// event. Every case here is one the old presence probe healed.
#[cfg(unix)]
#[tokio::test]
async fn recovery_writes_no_succeeded_event() {
    let (db, _repo, _bus) = support::setup().await;
    let dir = tempfile::tempdir().expect("tempdir");
    let root = register_root(db.pool(), dir.path()).await;
    for f in ["raw/move.fits", "raw/del.fits", "raw/link.fits"] {
        write(&dir.path().join(f), b"x");
    }
    let plan = Uuid::new_v4().to_string();
    let (ids, _) = seed_running_plan(
        db.pool(),
        &plan,
        &root,
        &[
            Item::new("move", "raw/move.fits", "out/move.fits"),
            Item::new("delete", "raw/del.fits", ""),
            Item::new("link", "raw/link.fits", "view/link.fits"),
            Item::new("mkdir", "", "made"),
        ],
    )
    .await;
    for id in &ids {
        mark_applying(db.pool(), id).await;
    }
    // Disk shapes the presence probe read as done.
    std::fs::rename(dir.path().join("raw/move.fits"), {
        std::fs::create_dir_all(dir.path().join("out")).expect("mkdir");
        dir.path().join("out/move.fits")
    })
    .expect("move");
    std::fs::remove_file(dir.path().join("raw/del.fits")).expect("delete");
    std::fs::create_dir_all(dir.path().join("view")).expect("mkdir");
    std::os::unix::fs::symlink(dir.path().join("raw/link.fits"), dir.path().join("view/link.fits"))
        .expect("link");
    std::fs::create_dir_all(dir.path().join("made")).expect("mkdir");

    let report = boot(db.pool()).await;

    assert_eq!(report.healed, 0);
    assert_no_succeeded(db.pool(), &plan).await;
    for id in &ids {
        assert_interrupted(db.pool(), &plan, id).await;
    }
    let row = plans_repo::get_plan(db.pool(), &plan, false).await.expect("plan");
    assert_eq!((row.items_applied, row.items_failed, row.items_pending), (0, 4, 0));
}

/// A `pending` item never started, so boot leaves it `pending` whatever the
/// disk shows, and resume hands it to the executor, whose own gates decide it:
/// the untouched move succeeds, and the move whose source vanished (with an
/// unrelated file at its destination) fails instead of reading as done.
#[tokio::test]
async fn pending_items_stay_pending_and_resume_runs_them() {
    let (db, _repo, bus) = support::setup().await;
    let dir = tempfile::tempdir().expect("tempdir");
    let root = register_root(db.pool(), dir.path()).await;
    write(&dir.path().join("raw/a.fits"), b"a");
    let gone = write(&dir.path().join("raw/b.fits"), b"b");
    let plan = Uuid::new_v4().to_string();
    let (ids, run_id) = seed_running_plan(
        db.pool(),
        &plan,
        &root,
        &[
            Item::new("move", "raw/a.fits", "out/a.fits"),
            Item::new("move", "raw/b.fits", "out/b.fits"),
        ],
    )
    .await;
    std::fs::remove_file(&gone).expect("remove b");
    let unrelated = write(&dir.path().join("out/b.fits"), b"unrelated");

    let report = boot(db.pool()).await;

    assert_eq!(report.left_for_resume, 2);
    assert!(events(db.pool(), &plan).await.iter().all(|e| e.0.is_none()), "no item event at boot");
    for id in &ids {
        assert_eq!(item_row(db.pool(), id).await.0, "pending");
    }
    assert_eq!(plan_state(db.pool(), &plan).await, "paused");

    app_core::plan_apply::resume_plan(db.pool(), &bus, &plan, &run_id).await.expect("resume");
    support::wait_item_state(db.pool(), &ids[0], "succeeded").await;
    support::wait_item_state(db.pool(), &ids[1], "failed").await;
    support::wait_plan_terminal(db.pool(), &plan).await;
    assert!(dir.path().join("out/a.fits").exists());
    assert_eq!(std::fs::read(&unrelated).expect("dst"), b"unrelated", "never overwritten");
}

// ── The recovery message names a path that works ─────────────────────────────

/// The stored reason of an interrupted item keeps the uncertainty warning and
/// tells the user to inspect the affected files. It promises no Skip, Resume or
/// Retry: Skip takes only a `pending` item, and the desktop overlay cannot
/// offer Resume or live Retry for a paused plan after a restart. The backend
/// path still works: after resume finishes the plan, a retry of its failed
/// items carries the interrupted item.
#[tokio::test]
async fn interrupted_message_warns_and_promises_no_unavailable_action() {
    let (db, _repo, bus) = support::setup().await;
    let dir = tempfile::tempdir().expect("tempdir");
    let root = register_root(db.pool(), dir.path()).await;
    write(&dir.path().join("raw/a.fits"), b"a");
    let plan = Uuid::new_v4().to_string();
    let (ids, run_id) = seed_running_plan(
        db.pool(),
        &plan,
        &root,
        &[Item::new("move", "raw/a.fits", "out/a.fits")],
    )
    .await;
    mark_applying(db.pool(), &ids[0]).await;

    boot(db.pool()).await;

    let (_, reason) = item_row(db.pool(), &ids[0]).await;
    assert_eq!(reason.as_deref(), Some(apply_repo::INTERRUPTED_REASON));
    let message: String = sqlx::query_scalar(
        "SELECT failure_message FROM plan_apply_events WHERE item_id = ? AND new_state = 'failed'",
    )
    .bind(&ids[0])
    .fetch_one(db.pool())
    .await
    .expect("interrupted event");
    assert_eq!(message, apply_repo::INTERRUPTED_REASON);
    let lower = message.to_lowercase();
    assert!(lower.contains("may or may not have been applied"), "{message}");
    assert!(lower.contains("inspect the affected files"), "{message}");
    for unavailable in ["skip", "resume", "retry"] {
        assert!(!lower.contains(unavailable), "promises {unavailable}: {message}");
    }

    app_core::plan_apply::resume_plan(db.pool(), &bus, &plan, &run_id).await.expect("resume");
    support::wait_plan_terminal(db.pool(), &plan).await;
    assert_eq!(item_row(db.pool(), &ids[0]).await.0, "failed", "resume runs pending items only");

    let retry = app_core::plans::retry_plan(
        db.pool(),
        &bus,
        &plan,
        contracts_core::plans::RetryItemsFilter::Failed,
    )
    .await
    .expect("the finished plan's failed items are retryable");
    assert_eq!(retry.items_total, 1, "the retry carries the interrupted item");
}

// ── PR-B: durable start claim (I2) ───────────────────────────────────────────

/// A database on disk, so two runtimes (before and after the crash) can open it.
async fn open_file_db(path: &Path) -> persistence_core::Database {
    let url = format!("sqlite://{}?mode=rwc", path.to_str().expect("utf-8 db path"));
    let db = persistence_core::Database::connect(&url).await.expect("open db");
    db.migrate().await.expect("migrate");
    db
}

/// Run `apply_plan` on its own runtime until `finished` moves are done on disk
/// and the executor parks at the next item, then drop the runtime without a
/// flush: what a crash leaves. Returns the item ids and the gate, which
/// stays installed until the caller drops it.
fn apply_then_crash(
    db_path: &Path,
    dir: &Path,
    plan: &str,
    moves: usize,
) -> (Vec<String>, fs_executor::run::pacing::ItemGate) {
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let (ids, gate) = rt.block_on(async {
        let db = open_file_db(db_path).await;
        let bus = audit::bus::EventBus::with_pool(db.pool().clone());
        let root = register_root(db.pool(), dir).await;
        let names: Vec<(String, String)> =
            (0..=moves).map(|i| (format!("raw/{i}.fits"), format!("out/{i}.fits"))).collect();
        for (from, _) in &names {
            write(&dir.join(from), from.as_bytes());
        }
        let items: Vec<Item<'_>> =
            names.iter().map(|(f, t)| Item::new("move", f.as_str(), t.as_str())).collect();
        let (ids, _) = seed_plan(db.pool(), plan, &root, &items, false).await;

        let gate = fs_executor::run::pacing::ItemGate::install(plan);
        // The crash must find every outcome still buffered, however slow the
        // runner: only a mandatory flush may write them, and none runs.
        gate.hold_timed_flush();
        // Let the first `moves` items through; the next one parks.
        gate.release(moves);
        app_core::plan_apply::apply_plan(db.pool(), &bus, plan, TOKEN, None).await.expect("apply");
        for _ in 0..=moves {
            gate.wait_for_arrival().await;
        }
        for (_, to) in names.iter().take(moves) {
            assert!(dir.join(to).exists(), "move to {to} ran before the crash");
        }
        // The crash: the gate stays installed, so the executor stays parked
        // until the runtime drops it, with its buffered outcomes unflushed.
        (ids, gate)
    });
    // Wait for the workers to drop the parked executor: its owner entry in
    // `active_runs` goes with it, and boot recovery skips a plan that still
    // has an owner. `shutdown_background` returned first and left the item
    // `applying` on a loaded runner.
    rt.shutdown_timeout(std::time::Duration::from_secs(30));
    (ids, gate)
}

/// Crash after the move ran but before its outcome flushed. The start claim
/// left the item `applying`, so recovery marks it interrupted. On main it read
/// `pending`, as if it never started.
#[test]
fn item_in_flight_at_crash_is_interrupted_not_pending() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("crash.db");
    let plan = Uuid::new_v4().to_string();
    let (ids, _gate) = apply_then_crash(&db_path, dir.path(), &plan, 1);

    tokio::runtime::Runtime::new().expect("runtime").block_on(async {
        let db = open_file_db(&db_path).await;
        boot(db.pool()).await;
        assert_interrupted(db.pool(), &plan, &ids[0]).await;
        assert_no_succeeded(db.pool(), &plan).await;
        assert_eq!(plan_state(db.pool(), &plan).await, "paused");
    });
}

/// Five moves done, none flushed, then a crash. Recovery marks all five
/// interrupted and resume does not run them again: their sources are gone and
/// their destinations stay as the moves left them. On main they read `pending`
/// and resume re-ran them.
#[test]
fn finished_but_unflushed_items_are_interrupted_not_rerun() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("crash.db");
    let plan = Uuid::new_v4().to_string();
    let (ids, gate) = apply_then_crash(&db_path, dir.path(), &plan, 5);

    tokio::runtime::Runtime::new().expect("runtime").block_on(async {
        let db = open_file_db(&db_path).await;
        let bus = audit::bus::EventBus::with_pool(db.pool().clone());
        boot(db.pool()).await;
        for id in ids.iter().take(5) {
            assert_interrupted(db.pool(), &plan, id).await;
        }
        let run_id = apply_repo::get_active_run(db.pool(), &plan)
            .await
            .expect("run")
            .expect("an open run")
            .id;
        // Any event resume writes for an interrupted item means it ran again,
        // whatever the outcome: a replayed move fails, its source is gone.
        let item_events = |all: Vec<EventRow>| {
            all.into_iter()
                .filter(|e| ids.iter().take(5).any(|id| e.0.as_deref() == Some(id)))
                .count()
        };
        let before = item_events(events(db.pool(), &plan).await);
        // Item 5 never started, so it reads `pending` and resume runs it:
        // lift the crashed run's gate first.
        drop(gate);
        app_core::plan_apply::resume_plan(db.pool(), &bus, &plan, &run_id).await.expect("resume");
        support::wait_plan_terminal(db.pool(), &plan).await;

        for (i, id) in ids.iter().take(5).enumerate() {
            assert_eq!(item_row(db.pool(), id).await.0, "failed", "item {i} not re-run");
            assert!(dir.path().join(format!("out/{i}.fits")).exists());
        }
        let after = item_events(events(db.pool(), &plan).await);
        assert_eq!(after, before, "resume wrote no event for an interrupted item");
    });
}

// ── x21gg review 2119-4 #3: a queued retry survives a crash ──────────────────

/// A Retry was queued but had not started when the app stopped: the row reads
/// `failed` and its latest event `retry_queued`, and the in-memory queue is
/// gone. Resume re-queues it from that event, so the retry runs.
#[tokio::test]
async fn a_retry_queued_at_the_crash_runs_after_resume() {
    let (db, bus, plan, ids, run_id, dir) = retry_queued_at_crash().await;
    app_core::plan_apply::resume_plan(db.pool(), &bus, &plan, &run_id).await.expect("resume");
    support::wait_plan_terminal(db.pool(), &plan).await;

    assert_eq!(item_row(db.pool(), &ids[0]).await.0, "succeeded", "the queued retry ran");
    assert!(dir.path().join("out/a.fits").exists());
}

/// Review 2119-10: the same crash, then Cancel instead of resume. A queued
/// retry is pending work, so Cancel cancels it: none is left queued.
#[tokio::test]
async fn cancel_after_a_crash_cancels_the_queued_retry() {
    let (db, bus, plan, ids, _run_id, _dir) = retry_queued_at_crash().await;
    sqlx::query("UPDATE plans SET items_failed = 1 WHERE id = ?")
        .bind(&plan)
        .execute(db.pool())
        .await
        .expect("count the failure");
    let response = app_core::plan_apply::cancel_plan(db.pool(), &bus, &plan).await.expect("cancel");

    assert_eq!(plan_state(db.pool(), &plan).await, "cancelled");
    assert!(
        apply_repo::list_queued_retries(db.pool(), &plan).await.expect("read").is_empty(),
        "no queued retry is left"
    );
    assert_eq!(item_row(db.pool(), &ids[0]).await.0, "cancelled");
    assert_eq!(response.items_cancelled, 1);
    let row = plans_repo::get_plan(db.pool(), &plan, false).await.expect("plan");
    assert_eq!((row.items_failed, row.items_cancelled), (0, 1));
}

/// Review 2119-11: two Cancels overlap on the same crash-paused plan. The
/// second settles no retry; its terminal write must not put back the counts
/// it read before the first committed. The overlap depends on scheduling, so
/// the case runs on several fresh plans.
#[tokio::test]
async fn overlapping_cancels_keep_the_retry_counter_move() {
    for _ in 0..5 {
        overlapping_cancels_once().await;
    }
}

async fn overlapping_cancels_once() {
    let (db, bus, plan, ids, _run_id, _dir) = retry_queued_at_crash().await;
    sqlx::query("UPDATE plans SET items_failed = 1 WHERE id = ?")
        .bind(&plan)
        .execute(db.pool())
        .await
        .expect("count the failure");
    let (a, b) = tokio::join!(
        app_core::plan_apply::cancel_plan(db.pool(), &bus, &plan),
        app_core::plan_apply::cancel_plan(db.pool(), &bus, &plan),
    );
    assert!(a.is_ok() || b.is_ok(), "one Cancel succeeds");

    assert_eq!(plan_state(db.pool(), &plan).await, "cancelled");
    assert_eq!(item_row(db.pool(), &ids[0]).await.0, "cancelled");
    let row = plans_repo::get_plan(db.pool(), &plan, false).await.expect("plan");
    assert_eq!((row.items_failed, row.items_cancelled), (0, 1));
}

/// A plan whose one item failed and has a Retry queued, booted after a crash:
/// the plan reads `paused`.
async fn retry_queued_at_crash() -> (
    persistence_core::Database,
    audit::bus::EventBus,
    String,
    Vec<String>,
    String,
    tempfile::TempDir,
) {
    let (db, _repo, bus) = support::setup().await;
    let dir = tempfile::tempdir().expect("tempdir");
    let root = register_root(db.pool(), dir.path()).await;
    write(&dir.path().join("raw/a.fits"), b"a");
    let plan = Uuid::new_v4().to_string();
    let (ids, run_id) = seed_running_plan(
        db.pool(),
        &plan,
        &root,
        &[Item::new("move", "raw/a.fits", "out/a.fits")],
    )
    .await;
    sqlx::query("UPDATE plan_items SET item_state = 'failed' WHERE id = ?")
        .bind(&ids[0])
        .execute(db.pool())
        .await
        .expect("mark failed");
    let failure = apply_repo::EventFailure {
        code: "io.permission_denied",
        message: "denied",
        recoverable: true,
    };
    for (prior, new, at, fail) in [
        ("applying", "failed", "2026-12-01T00:00:01Z", Some(&failure)),
        ("failed", "retry_queued", "2026-12-01T00:00:02Z", None),
    ] {
        apply_repo::append_event(
            db.pool(),
            &Uuid::new_v4().to_string(),
            &run_id,
            &plan,
            Some(&ids[0]),
            prior,
            new,
            at,
            fail,
            None,
        )
        .await
        .expect("event");
    }

    boot(db.pool()).await;
    assert_eq!(plan_state(db.pool(), &plan).await, "paused");
    (db, bus, plan, ids, run_id, dir)
}

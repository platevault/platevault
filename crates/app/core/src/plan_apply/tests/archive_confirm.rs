// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

/// Builds an `action = "archive"` row, the only shape a generator ever stores
/// for a destructive-but-reversible item.
fn archive_row(id: &str) -> plans_repo::PlanItemRow {
    plans_repo::PlanItemRow {
        id: id.to_owned(),
        plan_id: "plan-confirm-derivation".to_owned(),
        item_index: 1,
        name: "intermediate.fits".to_owned(),
        action: "archive".to_owned(),
        from_root_id: None,
        from_relative_path: "raw/intermediate.fits".to_owned(),
        to_root_id: None,
        to_relative_path: String::new(),
        reason: "test".to_owned(),
        protection: "normal".to_owned(),
        linked_entity: None,
        item_state: "pending".to_owned(),
        failure_reason: None,
        provenance: None,
        approved_mtime: None,
        approved_size_bytes: None,
        archive_path: None,
        created_at: "2026-08-23T00:00:00Z".to_owned(),
        source_id: None,
        category: None,
        requires_destructive_confirm: None,
        resolved_pattern: None,
        destructive_confirmed: 0,
    }
}

/// The confirm-gate half of the trash-reroute fix: `requires_destructive_confirm`
/// must follow the EFFECTIVE executor action, so an `action = "archive"` item on
/// a `destructive_destination = "trash"` plan is gated, while the same row on an
/// `"archive"` plan is not (the archive arm is a real move, not a removal).
#[test]
fn archive_item_requires_confirm_only_under_a_trash_destination() {
    let root_map: HashMap<String, Utf8PathBuf> = HashMap::new();

    let trashed = item_row_to_executor_item(&archive_row("item-trash"), &root_map, "trash", None);
    assert!(
        matches!(trashed.action, ExecutorItemAction::Trash { .. }),
        "sanity: a trash-destination plan reroutes the archive item to Trash"
    );
    assert!(
        trashed.requires_destructive_confirm,
        "an archive item rerouted to OS trash removes the file and must be gated on confirmation"
    );

    let archived =
        item_row_to_executor_item(&archive_row("item-archive"), &root_map, "archive", None);
    assert!(
        matches!(archived.action, ExecutorItemAction::Archive { .. }),
        "sanity: an archive-destination plan keeps the archive action"
    );
    assert!(
        !archived.requires_destructive_confirm,
        "archiving is a reversible move — gating it would demand confirmation for every archive \
         plan"
    );
}

/// The writer half, which must stay at least as wide as the refuser above: a
/// user who confirms a trash plan has to actually clear the gate for its
/// archive-action items, and confirming an archive plan must still flip nothing.
#[tokio::test]
async fn confirm_covers_archive_items_only_under_a_trash_destination() {
    let (db, _bus) = setup().await;

    for (plan_id, destination) in [("p-cw-trash", "trash"), ("p-cw-archive", "archive")] {
        repo::insert_plan(
            db.pool(),
            &repo::InsertPlan {
                id: plan_id,
                title: "Test",
                origin: "cleanup",
                origin_path: None,
                plan_type: "cleanup",
                destructive_destination: destination,
                parent_plan_id: None,
                total_bytes_required: 0,
            },
        )
        .await
        .unwrap();
        repo::insert_plan_item(
            db.pool(),
            &repo::InsertPlanItem {
                id: &format!("{plan_id}-item-0"),
                plan_id,
                item_index: 1,
                name: "intermediate.fits",
                action: "archive",
                from_root_id: None,
                from_relative_path: &format!("{plan_id}/raw/intermediate.fits"),
                to_root_id: None,
                to_relative_path: &format!("{plan_id}/archive/intermediate.fits"),
                reason: "test",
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
    }

    let trash_confirmed = confirm_plan_destructive_items(db.pool(), "p-cw-trash").await.unwrap();
    assert_eq!(
        trash_confirmed, 1,
        "the confirm writer must cover every item the executor gates, or a confirmed trash plan \
         refuses all of its items"
    );
    let trash_items = repo::list_plan_items(db.pool(), "p-cw-trash").await.unwrap();
    assert_eq!(trash_items[0].destructive_confirmed, 1);

    let archive_confirmed =
        confirm_plan_destructive_items(db.pool(), "p-cw-archive").await.unwrap();
    assert_eq!(
        archive_confirmed, 0,
        "an archive-destination plan has nothing destructive to confirm"
    );
    let archive_items = repo::list_plan_items(db.pool(), "p-cw-archive").await.unwrap();
    assert_eq!(archive_items[0].destructive_confirmed, 0);

    // Idempotent: the widened predicate must not re-count a confirmed item.
    let again = confirm_plan_destructive_items(db.pool(), "p-cw-trash").await.unwrap();
    assert_eq!(again, 0);
}

/// End-to-end sibling of `archive_action_item_with_trash_destination_really_trashes`:
/// the same plan shape WITHOUT a confirm call must be refused before
/// `trash::delete` is reached, so the file is still on disk afterwards. The fake
/// trash guard turns a leaked removal into a deleted file rather than a real
/// OS-Trash move, keeping the assertion observable in a headless run.
#[tokio::test]
async fn unconfirmed_archive_item_under_trash_destination_is_refused_before_trashing() {
    let _fake_trash = fs_executor::ops::trash_op::fake::FakeTrashGuard::new();

    let dir = tempfile::tempdir().unwrap();
    let file_path = dir.path().join("intermediate.fits");
    std::fs::write(&file_path, b"data").unwrap();
    let abs = file_path.to_str().unwrap();

    let (db, bus) = setup().await;
    repo::insert_plan(
        db.pool(),
        &repo::InsertPlan {
            id: "p-trash-unconfirmed",
            title: "Test",
            origin: "cleanup",
            origin_path: None,
            plan_type: "cleanup",
            destructive_destination: "trash",
            parent_plan_id: None,
            total_bytes_required: 0,
        },
    )
    .await
    .unwrap();
    repo::insert_plan_item(
        db.pool(),
        &repo::InsertPlanItem {
            id: "p-trash-unconfirmed-item-0",
            plan_id: "p-trash-unconfirmed",
            item_index: 1,
            name: "intermediate.fits",
            action: "archive",
            from_root_id: None,
            from_relative_path: abs,
            to_root_id: None,
            to_relative_path: "",
            reason: "test",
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

    repo::update_plan_state(db.pool(), "p-trash-unconfirmed", "ready_for_review").await.unwrap();
    repo::set_approved(db.pool(), "p-trash-unconfirmed", "2026-06-01T00:00:00Z", "test-token")
        .await
        .unwrap();

    apply_plan(db.pool(), &bus, "p-trash-unconfirmed", "test-token", None).await.unwrap();
    wait_until_not_applying(&db, "p-trash-unconfirmed").await;

    assert!(
        file_path.exists(),
        "an unconfirmed archive-on-trash item must never reach trash::delete"
    );

    let failure_code: Option<String> = sqlx::query_scalar(
        "SELECT failure_code FROM plan_apply_events \
         WHERE plan_id = ? AND item_id = ? AND failure_code IS NOT NULL \
         ORDER BY rowid DESC LIMIT 1",
    )
    .bind("p-trash-unconfirmed")
    .bind("p-trash-unconfirmed-item-0")
    .fetch_optional(db.pool())
    .await
    .unwrap()
    .flatten();
    assert_eq!(
        failure_code.as_deref(),
        Some(FailureCode::DestructiveUnconfirmed.as_str()),
        "the refusal must be recorded as destructive_unconfirmed"
    );
}

/// #766: one durable `audit_log_entry` row per succeeded plan_item
/// (query DB, not the live EventBus) — the exact SUCCESS criterion from
/// the issue repro.
#[tokio::test]
async fn n766_apply_writes_one_durable_audit_row_per_succeeded_item() {
    let (db, bus) = setup().await;
    insert_approved_plan_with_items(&db, "p-audit", 2).await;

    apply_plan(db.pool(), &bus, "p-audit", "test-token", None).await.unwrap();
    wait_until_not_applying(&db, "p-audit").await;

    let plan = repo::get_plan(db.pool(), "p-audit", false).await.unwrap();
    // Items have no real file on disk (from_root_id: None, relative path
    // used as-is) so they resolve to a terminal `failed` state — still a
    // real "attempted action and outcome" that must be audited (§II).
    assert_eq!(plan.items_total, 2);

    let audit_count = count_audit_entries(db.pool(), &AuditLogFilter::default()).await.unwrap();
    assert!(
        i64::from(audit_count) >= plan.items_total,
        "expected at least one audit_log_entry row per plan item ({} items), got {audit_count}",
        plan.items_total
    );

    let entries = list_audit_entries(
        db.pool(),
        &AuditLogFilter { entity_type: Some("filesystem_plan".to_owned()), ..Default::default() },
    )
    .await
    .unwrap();
    assert!(
        entries.iter().any(|e| e.trigger.starts_with("plan_item.")),
        "expected a plan_item.* durable audit trigger"
    );
}

/// #750: `audit_item_cancelled` (the per-item write both bulk-cancel
/// paths — happy-path pending list and orphaned-`applying` sweep — funnel
/// through) must write a durable `audit_log_entry` row, not just a
/// run-events row, for each cancelled item.
#[tokio::test]
async fn n750_audit_item_cancelled_writes_durable_audit_row() {
    let (db, bus) = setup().await;
    insert_approved_plan_with_items(&db, "p-cancel", 1).await;
    repo::update_plan_state(db.pool(), "p-cancel", "applying").await.unwrap();

    audit_item_cancelled(
        db.pool(),
        &bus,
        "run-cancel",
        "p-cancel",
        "p-cancel-item-0",
        "pending",
        "2026-06-01T00:00:00Z",
    )
    .await;

    let audit_count = count_audit_entries(db.pool(), &AuditLogFilter::default()).await.unwrap();
    assert_eq!(audit_count, 1, "one durable audit_log_entry row per cancelled item");

    let entries = list_audit_entries(db.pool(), &AuditLogFilter::default()).await.unwrap();
    assert_eq!(entries[0].trigger, "plan_item.cancelled");
    assert_eq!(entries[0].outcome, "refused");
    assert_eq!(entries[0].to_state.as_deref(), Some("cancelled"));
}

#[tokio::test]
async fn get_apply_status_returns_plan_state() {
    let (db, _bus) = setup().await;
    insert_approved_plan_with_items(&db, "p4", 2).await;

    let status = get_apply_status(db.pool(), "p4").await.unwrap();
    assert_eq!(status.plan_id, "p4");
    assert_eq!(status.plan_state, "approved");
    assert_eq!(status.items_total, 2);
    assert!(status.run_id.is_none());
}

#[tokio::test]
async fn verify_approval_token_rejects_mismatched_token() {
    let result = verify_approval_token(Some("stored-token"), "different-token");
    assert!(result.is_err());
    let err = result.unwrap_err();
    assert_eq!(err.code, ErrorCode::PlanApprovalStale);
}

#[tokio::test]
async fn verify_approval_token_rejects_missing_token() {
    let result = verify_approval_token(None, "any-token");
    assert!(result.is_err());
}

#[tokio::test]
async fn verify_approval_token_accepts_matching_token() {
    let result = verify_approval_token(Some("tok-abc"), "tok-abc");
    assert!(result.is_ok());
}

// ── T023a tests ───────────────────────────────────────────────────────────

/// T023a: item_row_to_executor_item sets library_root from the root_map
/// so the path-gate fires on real plan items.
#[test]
fn t023a_library_root_resolved_from_map() {
    let row = plans_repo::PlanItemRow {
        id: "item-1".to_owned(),
        plan_id: "plan-1".to_owned(),
        item_index: 1,
        name: "file.fits".to_owned(),
        action: "move".to_owned(),
        from_root_id: Some("root-001".to_owned()),
        from_relative_path: "raw/file.fits".to_owned(),
        to_root_id: Some("root-001".to_owned()),
        to_relative_path: "archive/file.fits".to_owned(),
        reason: "test".to_owned(),
        protection: "normal".to_owned(),
        linked_entity: None,
        item_state: "pending".to_owned(),
        failure_reason: None,
        provenance: None,
        approved_mtime: None,
        approved_size_bytes: None,
        archive_path: None,
        created_at: "2026-06-17T00:00:00Z".to_owned(),
        source_id: None,
        category: None,
        requires_destructive_confirm: Some(0),
        resolved_pattern: None,
        destructive_confirmed: 0,
    };

    let mut root_map = HashMap::new();
    root_map.insert("root-001".to_owned(), Utf8PathBuf::from("/mnt/library"));

    let item = item_row_to_executor_item(&row, &root_map, "archive", None);
    assert_eq!(
        item.library_root,
        Some(Utf8PathBuf::from("/mnt/library")),
        "library_root must be populated from the root_map so the path gate fires"
    );
}

/// T023a: item without from_root_id gets library_root = None (legacy/unknown mode).
#[test]
fn t023a_no_root_id_gives_none_library_root() {
    let row = plans_repo::PlanItemRow {
        id: "item-2".to_owned(),
        plan_id: "plan-1".to_owned(),
        item_index: 1,
        name: "file.fits".to_owned(),
        action: "move".to_owned(),
        from_root_id: None,
        from_relative_path: "raw/file.fits".to_owned(),
        to_root_id: None,
        to_relative_path: "archive/file.fits".to_owned(),
        reason: "test".to_owned(),
        protection: "normal".to_owned(),
        linked_entity: None,
        item_state: "pending".to_owned(),
        failure_reason: None,
        provenance: None,
        approved_mtime: None,
        approved_size_bytes: None,
        archive_path: None,
        created_at: "2026-06-17T00:00:00Z".to_owned(),
        source_id: None,
        category: None,
        requires_destructive_confirm: Some(0),
        resolved_pattern: None,
        destructive_confirmed: 0,
    };

    let root_map: HashMap<String, Utf8PathBuf> = HashMap::new();
    let item = item_row_to_executor_item(&row, &root_map, "archive", None);
    assert_eq!(item.library_root, None);
}

/// #765: a cross-root item (`to_root_id != from_root_id`) must resolve
/// `destination_root` from `to_root_id`, independent of `library_root`
/// (which stays resolved from `from_root_id`) — otherwise the executor
/// joins the destination path against the wrong (source) root.
#[test]
fn n765_destination_root_resolves_independently_from_to_root_id() {
    let row = plans_repo::PlanItemRow {
        id: "item-cross-root".to_owned(),
        plan_id: "plan-1".to_owned(),
        item_index: 1,
        name: "file.fits".to_owned(),
        action: "move".to_owned(),
        from_root_id: Some("inbox-root".to_owned()),
        from_relative_path: "M51/LUM/file.fits".to_owned(),
        to_root_id: Some("lights-root".to_owned()),
        to_relative_path: "M51/LUM/file.fits".to_owned(),
        reason: "test".to_owned(),
        protection: "normal".to_owned(),
        linked_entity: None,
        item_state: "pending".to_owned(),
        failure_reason: None,
        provenance: None,
        approved_mtime: None,
        approved_size_bytes: None,
        archive_path: None,
        created_at: "2026-06-17T00:00:00Z".to_owned(),
        source_id: None,
        category: None,
        requires_destructive_confirm: Some(0),
        resolved_pattern: None,
        destructive_confirmed: 0,
    };

    let mut root_map = HashMap::new();
    root_map.insert("inbox-root".to_owned(), Utf8PathBuf::from("/mnt/inbox"));
    root_map.insert("lights-root".to_owned(), Utf8PathBuf::from("/mnt/lights/1"));

    let item = item_row_to_executor_item(&row, &root_map, "archive", None);
    assert_eq!(
        item.library_root,
        Some(Utf8PathBuf::from("/mnt/inbox")),
        "library_root (source) must resolve from from_root_id"
    );
    assert_eq!(
        item.destination_root,
        Some(Utf8PathBuf::from("/mnt/lights/1")),
        "destination_root must resolve from to_root_id, not from_root_id"
    );
}

/// #765: when `to_root_id` is absent or unresolvable, `destination_root`
/// falls back to `library_root` (same-root actions: archive/trash/
/// catalogue, or legacy rows without a recorded destination root).
#[test]
fn n765_destination_root_falls_back_to_library_root_when_to_root_id_absent() {
    let row = plans_repo::PlanItemRow {
        id: "item-same-root".to_owned(),
        plan_id: "plan-1".to_owned(),
        item_index: 1,
        name: "file.fits".to_owned(),
        action: "archive".to_owned(),
        from_root_id: Some("root-001".to_owned()),
        from_relative_path: "raw/file.fits".to_owned(),
        to_root_id: None,
        to_relative_path: "archive/file.fits".to_owned(),
        reason: "test".to_owned(),
        protection: "normal".to_owned(),
        linked_entity: None,
        item_state: "pending".to_owned(),
        failure_reason: None,
        provenance: None,
        approved_mtime: None,
        approved_size_bytes: None,
        archive_path: None,
        created_at: "2026-06-17T00:00:00Z".to_owned(),
        source_id: None,
        category: None,
        requires_destructive_confirm: Some(0),
        resolved_pattern: None,
        destructive_confirmed: 0,
    };

    let mut root_map = HashMap::new();
    root_map.insert("root-001".to_owned(), Utf8PathBuf::from("/mnt/library"));

    let item = item_row_to_executor_item(&row, &root_map, "archive", None);
    assert_eq!(item.destination_root, item.library_root);
    assert_eq!(item.destination_root, Some(Utf8PathBuf::from("/mnt/library")));
}

/// A path that `Utf8Path::is_absolute` accepts on the platform running the test.
///
/// A POSIX literal such as `/mnt/x` is root-relative on Windows, where
/// absoluteness needs a drive or UNC prefix. Hardcoding one makes an
/// absolute-destination test silently exercise the relative branch there
/// (astro-plan-d8cyr round 4: run 32580340909 job 97048640912).
/// `std::env::temp_dir` is prefixed on every platform and touches no disk,
/// which keeps these row-mapping tests pure.
fn absolute_test_path(tail: &str) -> Utf8PathBuf {
    let base =
        Utf8PathBuf::from_path_buf(std::env::temp_dir()).expect("temp dir path is UTF-8 in tests");
    let path = base.join(tail);
    assert!(path.is_absolute(), "test fixture must be absolute on this platform: {path}");
    path
}

fn source_view_item_row(to_relative_path: &str) -> plans_repo::PlanItemRow {
    plans_repo::PlanItemRow {
        id: "item-abs-dest".to_owned(),
        plan_id: "plan-pre-0003".to_owned(),
        item_index: 1,
        name: "frame.fits".to_owned(),
        action: "link".to_owned(),
        from_root_id: Some("root-001".to_owned()),
        from_relative_path: "raw/frame.fits".to_owned(),
        to_root_id: None,
        to_relative_path: to_relative_path.to_owned(),
        reason: "view_generation".to_owned(),
        protection: "normal".to_owned(),
        linked_entity: None,
        item_state: "pending".to_owned(),
        failure_reason: None,
        provenance: None,
        approved_mtime: None,
        approved_size_bytes: None,
        archive_path: None,
        created_at: "2026-06-17T00:00:00Z".to_owned(),
        source_id: None,
        category: None,
        requires_destructive_confirm: Some(0),
        resolved_pattern: None,
        destructive_confirmed: 0,
    }
}

/// astro-plan-d8cyr FIX 1: a `source_view_generation` plan row written before
/// migration 0003 has `to_root_id=None`, `from_root_id=Some` and an ABSOLUTE
/// `to_relative_path`. Falling back to `library_root` (the SOURCE root) gates
/// that destination against a root it never belonged to, so every item of the
/// user's existing plan is refused `root_escape`, which is non-retryable.
/// `destination_root` must stay `None` so the destination gate is inactive and
/// the plan applies as it did before the column existed.
#[test]
fn absolute_destination_takes_no_library_root_fallback() {
    let view_root = absolute_test_path("projects/m101/source-views/plan-pre-0003");
    let row = source_view_item_row(view_root.join("lights/frame.fits").as_str());

    let mut root_map = HashMap::new();
    root_map.insert("root-001".to_owned(), absolute_test_path("library"));

    let item = item_row_to_executor_item(&row, &root_map, "archive", None);
    assert_eq!(item.library_root, Some(absolute_test_path("library")));
    assert_eq!(
        item.destination_root, None,
        "an absolute destination must not inherit the source root"
    );

    // The same row in a plan that DOES record its destination root is gated.
    let gated = item_row_to_executor_item(&row, &root_map, "archive", Some(&view_root));
    assert_eq!(gated.destination_root, Some(view_root));
}

/// The sibling of the case above: a RELATIVE destination still takes the #765
/// `library_root` fallback, so the no-fallback rule is scoped to absolute
/// destinations rather than having disabled the fallback outright. Both cases
/// run on every platform.
#[test]
fn relative_destination_still_takes_library_root_fallback() {
    let library = absolute_test_path("library");
    let row = source_view_item_row("archive/frame.fits");

    let mut root_map = HashMap::new();
    root_map.insert("root-001".to_owned(), library.clone());

    let item = item_row_to_executor_item(&row, &root_map, "archive", None);
    assert_eq!(item.destination_root, Some(library));
}

/// T023a: root-escaping relative path is refused by the gate when library_root is set.
/// This proves the gate is active on real plan items (not inert).
#[test]
fn t023a_root_escape_gate_fires_when_library_root_is_set() {
    use fs_executor::ops::path_gate;

    let root = Utf8PathBuf::from(fs_pathsafe::test_support::abs("/mnt/library"));
    // A path that escapes the root via ".." — must be refused.
    let escaping_relative = Utf8PathBuf::from("../../etc/passwd");

    let result = path_gate::resolve_and_validate(&root, &escaping_relative);
    assert!(result.is_err(), "root-escaping path must be refused when library_root is set");
    let failure = result.unwrap_err();
    assert_eq!(failure.code.as_str(), "root_escape", "failure code must be root_escape");
}

/// T023a: destructive_confirmed is now a real DB column (migration 0033),
/// read directly (not defaulted via #[sqlx(default)]).
#[test]
fn t023a_destructive_confirmed_reads_from_db_column() {
    let row = plans_repo::PlanItemRow {
        id: "item-3".to_owned(),
        plan_id: "plan-1".to_owned(),
        item_index: 1,
        name: "file.fits".to_owned(),
        action: "delete".to_owned(),
        from_root_id: None,
        from_relative_path: "raw/file.fits".to_owned(),
        to_root_id: None,
        to_relative_path: String::new(),
        reason: "test".to_owned(),
        protection: "normal".to_owned(),
        linked_entity: None,
        item_state: "pending".to_owned(),
        failure_reason: None,
        provenance: None,
        approved_mtime: None,
        approved_size_bytes: None,
        archive_path: None,
        created_at: "2026-06-17T00:00:00Z".to_owned(),
        source_id: None,
        category: None,
        requires_destructive_confirm: Some(1),
        resolved_pattern: None,
        destructive_confirmed: 1, // user confirmed
    };

    let root_map: HashMap<String, Utf8PathBuf> = HashMap::new();
    let item = item_row_to_executor_item(&row, &root_map, "archive", None);
    assert!(item.destructive_confirmed, "destructive_confirmed=1 in DB must be read as true");
    assert!(item.requires_destructive_confirm, "delete action must require destructive confirm");
}

// ── FR-017: panic-safe registry removal (US12) ──────────────────────────────

/// FR-017: on a *normal* scope exit the guard's `Drop` removes the entry
/// exactly once. This is the Completed / Cancelled / Paused path.
#[test]
fn active_run_guard_removes_entry_on_normal_drop() {
    let registry: Arc<DashMap<String, ActiveRun>> = Arc::new(DashMap::new());
    let plan_id = "plan-guard-normal";
    registry.insert(plan_id.to_owned(), dummy_active_run());
    assert!(registry.contains_key(plan_id), "entry present after insert");

    {
        let _guard = ActiveRunGuard { registry: registry.clone(), plan_id: plan_id.to_owned() };
        // entry still present while the guard is held
        assert!(registry.contains_key(plan_id), "entry present while guard held");
    } // guard drops here

    assert!(
        !registry.contains_key(plan_id),
        "guard Drop must remove the entry on normal scope exit"
    );
}

/// FR-017 acceptance scenario 2: a plan run that panics mid-apply must still
/// have its registry entry removed. The guard is owned by the same scope
/// that runs `execute_plan`; a panic there unwinds that scope, running the
/// guard's `Drop`. We model that scope with `catch_unwind` around a panic
/// that occurs *after* the guard is constructed and the entry inserted —
/// exactly the shape of `tokio::spawn(async move { let _g = guard; execute_plan().await })`
/// when `execute_plan` panics.
#[test]
fn active_run_guard_removes_entry_when_scope_panics() {
    let registry: Arc<DashMap<String, ActiveRun>> = Arc::new(DashMap::new());
    let plan_id = "plan-guard-panic";
    registry.insert(plan_id.to_owned(), dummy_active_run());
    assert!(registry.contains_key(plan_id), "entry present after insert");

    let registry_for_scope = registry.clone();
    let plan_id_owned = plan_id.to_owned();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        // Guard is owned by this scope, mirroring the spawned task.
        let _guard = ActiveRunGuard { registry: registry_for_scope, plan_id: plan_id_owned };
        // Stand-in for `execute_plan(...).await` panicking mid-apply.
        panic!("execute_plan panicked mid-apply");
    }));

    assert!(result.is_err(), "the scope must have panicked");
    assert!(
        !registry.contains_key(plan_id),
        "FR-017: guard Drop must remove the registry entry even when the scope unwinds from a panic"
    );
}

// ── FR-017: cross-plan path-set overlap guard (R-Concur-1) ──────────────────

/// Build a fake active run claiming the given path prefixes.
fn fake_active_run(run_id: &str, prefixes: &[&str]) -> ActiveRun {
    ActiveRun {
        cancel_token: CancellationToken::new(),
        skip_set: SkipSet::new(),
        retry_queue: RetryQueue::new(),
        run_id: run_id.to_owned(),
        path_set: prefixes.iter().map(Utf8PathBuf::from).collect(),
    }
}

/// FR-017: a pending apply whose (source ∪ destination) path set overlaps
/// an active run's path set is rejected with `plan.conflict.overlap`,
/// the state CAS never runs (plan stays `approved`), and no registry
/// entry is leaked for the rejected plan.
#[tokio::test]
async fn apply_plan_rejects_overlapping_active_plan() {
    let (db, bus) = setup().await;
    // Items claim "p-ovl-b/raw/file-0.fits" + "p-ovl-b/archive/file-0.fits"
    // (unrooted).
    insert_approved_plan_with_items(&db, "p-ovl-b", 1).await;

    // Another plan's active run claims the "p-ovl-b/raw" subtree — an
    // ancestor of this plan's source path at subtree-prefix granularity.
    let registry = active_runs();
    registry.insert("p-ovl-a".to_owned(), fake_active_run("run-ovl-a", &["p-ovl-b/raw"]));

    let result = apply_plan(db.pool(), &bus, "p-ovl-b", "test-token", None).await;
    registry.remove("p-ovl-a");

    let err = result.unwrap_err();
    assert_eq!(err.code, ErrorCode::PlanConflictOverlap);
    assert!(!registry.contains_key("p-ovl-b"), "rejected plan must not leak a registry entry");

    // The CAS never ran: the plan is untouched and can be applied later.
    let plan = repo::get_plan(db.pool(), "p-ovl-b", false).await.unwrap();
    assert_eq!(plan.state, "approved");
}

/// FR-017: disjoint path sets may apply concurrently — the guard only
/// rejects overlap, not concurrency itself.
#[tokio::test]
async fn apply_plan_allows_disjoint_active_plan() {
    let (db, bus) = setup().await;
    insert_approved_plan_with_items(&db, "p-dis-b", 1).await;

    let registry = active_runs();
    registry.insert("p-dis-a".to_owned(), fake_active_run("run-dis-a", &["/somewhere/else"]));

    let result = apply_plan(db.pool(), &bus, "p-dis-b", "test-token", None).await;
    registry.remove("p-dis-a");

    let resp = result.unwrap();
    assert_eq!(resp.new_state, "applying");

    // Let the background executor finish so the run's own registry entry
    // is dropped before other tests run.
    tokio::time::sleep(tokio::time::Duration::from_millis(50)).await;
}

/// Apply `first`, hold its run's task at its terminal long-op event, and return
/// the state `first` reads there with the result of applying `second` while
/// the task is held.
///
/// The terminal handlers emit that event after the terminal state commits, so
/// `second` cannot be accepted merely because the first task went on to
/// finish. With `cancel_first`, the first run's token is cancelled from its
/// `Started` event, which `apply_plan` emits before it spawns the executor, so
/// the run stops at its first item boundary and ends `Cancelled`.
async fn apply_overlapping_plan_while_first_is_held(
    db: &Database,
    bus: &EventBus,
    first: &str,
    second: &str,
    cancel_first: bool,
) -> (String, Result<PlanApplyResponse, ContractError>) {
    let (finished_tx, finished_rx) = tokio::sync::oneshot::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let finished_tx = std::sync::Mutex::new(Some(finished_tx));
    let release_rx = std::sync::Mutex::new(release_rx);
    let first_id = first.to_owned();
    let sink: OperationEventSink = Arc::new(move |event: OperationEvent| match event.event_type {
        OperationEventType::ItemStarted if cancel_first => {
            active_runs().get(&first_id).expect("the run is registered").cancel_token.cancel();
        }
        OperationEventType::Completed | OperationEventType::Failed => {
            if let Some(tx) = finished_tx.lock().unwrap().take() {
                let _ = tx.send(());
            }
            // The deadline lets the task go on if the test fails before it
            // releases the task, instead of holding a worker thread forever.
            let _ = release_rx.lock().unwrap().recv_timeout(Duration::from_secs(10));
        }
        _ => {}
    });

    apply_plan(db.pool(), bus, first, "test-token", Some(sink)).await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), finished_rx)
        .await
        .expect("the first run emitted its terminal event within 10 s")
        .expect("the first run's sink signalled its terminal event");

    let first_state = repo::get_plan(db.pool(), first, false).await.unwrap().state;
    let second = apply_plan(db.pool(), bus, second, "test-token", None).await;
    release_tx.send(()).unwrap();
    (first_state, second)
}

/// FR-017 (astro-plan-4bk7e): once a plan reads finished, its run no longer
/// claims the plan's paths, so a plan over the same paths is accepted from that
/// moment, as a plan over a paused run's paths already was.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_overlapping_plan_is_accepted_once_the_first_plan_reads_finished() {
    let (db, bus) = setup().await;
    insert_approved_plan_with_items(&db, "p-claim-first", 1).await;
    // The same item paths as the first plan, so the two path sets overlap.
    insert_approved_plan_with_items_at(&db, "p-claim-second", "p-claim-first", 1).await;

    let (first_state, second) = apply_overlapping_plan_while_first_is_held(
        &db,
        &bus,
        "p-claim-first",
        "p-claim-second",
        false,
    )
    .await;

    assert_ne!(first_state, "applying", "the first plan reads finished at this point");
    let second = second.expect("a plan over a finished plan's paths must be accepted");
    assert_eq!(second.new_state, "applying");
}

/// The Cancelled counterpart (astro-plan-4bk7e): a cancelled run frees the
/// plan's paths before the plan reads `cancelled`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_overlapping_plan_is_accepted_once_the_first_plan_reads_cancelled() {
    let (db, bus) = setup().await;
    insert_approved_plan_with_items(&db, "p-claim-cancel-first", 1).await;
    insert_approved_plan_with_items_at(&db, "p-claim-cancel-second", "p-claim-cancel-first", 1)
        .await;

    let (first_state, second) = apply_overlapping_plan_while_first_is_held(
        &db,
        &bus,
        "p-claim-cancel-first",
        "p-claim-cancel-second",
        true,
    )
    .await;

    assert_eq!(first_state, "cancelled", "the first run took the Cancelled path");
    let second = second.expect("a plan over a cancelled plan's paths must be accepted");
    assert_eq!(second.new_state, "applying");
}

// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

#[tokio::test]
async fn plan_apply_callbacks_persist_every_producible_failure_code() {
    const PRODUCIBLE_CODES: [FailureCode; 19] = [
        FailureCode::PermissionDenied,
        FailureCode::ConflictDestinationExists,
        FailureCode::SourceMissing,
        FailureCode::SourceLocked,
        FailureCode::VolumeUnavailable,
        FailureCode::DiskFull,
        FailureCode::PathInvalid,
        FailureCode::RootEscape,
        FailureCode::SymlinkComponent,
        FailureCode::DestructiveUnconfirmed,
        FailureCode::ProtectedSource,
        FailureCode::TrashUnavailable,
        FailureCode::CopySucceededDeleteFailed,
        FailureCode::CopySucceededDeleteFailedRollbackFailed,
        FailureCode::ItemStale,
        FailureCode::OsTrashFull,
        FailureCode::OsTrashPermissionDenied,
        FailureCode::MaterializationUnsupported,
        FailureCode::Unknown,
    ];

    let (db, bus) = setup().await;
    let plan_id = "p-all-failure-codes";
    let run_id = "run-all-failure-codes";
    insert_approved_plan_with_items(&db, plan_id, PRODUCIBLE_CODES.len()).await;
    let item_count = i64::try_from(PRODUCIBLE_CODES.len()).unwrap();
    apply_repo::cas_approved_to_applying(
        db.pool(),
        plan_id,
        run_id,
        "test-token",
        item_count,
        item_count,
    )
    .await
    .unwrap();

    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        run_id.to_owned(),
        None,
    );

    // Buffer all events (group-commit design: rows aren't written until flush).
    for (index, code) in PRODUCIBLE_CODES.into_iter().enumerate() {
        let item_id = format!("{plan_id}-item-{index}");
        callbacks.on_item_start(&item_id).await.expect("the start journal commits");
        callbacks
            .on_item_progress(ItemProgressEvent {
                item_id: item_id.clone(),
                prior_state: "applying".to_owned(),
                new_state: "failed".to_owned(),
                at: Timestamp::now_iso(),
                failure: Some(PlanItemFailure::with_code(code, "natural-seam failure")),
                rollback_attempted: false,
                rollback_outcome: RollbackOutcome::NotApplicable,
                rollback_message: None,
                audit_reason: None,
            })
            .await;
    }

    // Mandatory flush: drains the buffer into the DB in one tx.
    callbacks.flush().await.expect("the flush commits");

    // Verify every failure code was persisted.
    for (index, code) in PRODUCIBLE_CODES.into_iter().enumerate() {
        let item_id = format!("{plan_id}-item-{index}");
        let persisted: Option<String> = sqlx::query_scalar(
            "SELECT failure_code FROM plan_apply_events WHERE plan_id = ? AND item_id = ?",
        )
        .bind(plan_id)
        .bind(&item_id)
        .fetch_one(db.pool())
        .await
        .unwrap();
        assert_eq!(persisted.as_deref(), Some(code.as_str()), "failed for {code:?}");
    }
}

/// Regression (FIX review, priority-check #2): `resolve_root_path`'s
/// `registered_sources` read-through must never resurface a
/// pre-remap path after `apply_root_remap` commits the new one.
#[tokio::test]
async fn resolve_root_path_reflects_remap_not_stale_cache() {
    use contracts_core::first_run::{
        OrganizationState, RegisterSourceRequest, ScanDepth, SourceKind,
    };

    // Needs two real, existing directories; "/tmp" and "/var/tmp" are Unix-only.
    if !cfg!(unix) {
        return;
    }

    let (db, bus) = setup().await;

    let reg = crate::first_run::register_source(
        db.pool(),
        &bus,
        &RegisterSourceRequest {
            kind: SourceKind::Project,
            path: "/tmp".to_owned(),
            kind_subtype: None,
            scan_depth: ScanDepth::Recursive,
            organization_state: OrganizationState::Organized,
        },
    )
    .await
    .unwrap();

    // Populate the cache via the same registered_sources fallback branch
    // apply_plan's root_map build resolves through.
    let resolved = resolve_root_path(db.pool(), &reg.source_id).await.unwrap();
    assert_eq!(resolved.as_deref(), Some("/tmp"), "must resolve the registered path");

    // Remap must invalidate the cache entry after its DB write commits.
    crate::first_run::apply_root_remap(db.pool(), &bus, &reg.source_id, "/var/tmp", true)
        .await
        .unwrap();

    let after_remap = resolve_root_path(db.pool(), &reg.source_id).await.unwrap();
    assert_eq!(
        after_remap.as_deref(),
        Some("/var/tmp"),
        "resolve_root_path must return the remapped path, not a stale cached one"
    );
}

/// astro-plan-2k9bh: the `item.stale` re-check itself refuses when its root
/// lookup fails. Calling it directly keeps the later resume root-map lookup
/// out of the picture, since that lookup can return the same error.
#[tokio::test]
async fn stale_recheck_refuses_when_root_lookup_fails() {
    let (db, _bus) = setup().await;
    let plan_id = Uuid::new_v4().to_string();
    insert_approved_plan_with_items(&db, &plan_id, 1).await;
    // A snapshot is present, so the check reaches the root lookup.
    sqlx::query(
        "UPDATE plan_items SET from_root_id = ?, item_stale = 1, \
         approved_mtime = '2026-01-01T00:00:00Z', approved_size_bytes = 1 WHERE plan_id = ?",
    )
    .bind(Uuid::new_v4().to_string())
    .bind(&plan_id)
    .execute(db.pool())
    .await
    .unwrap();
    sqlx::query("DROP TABLE registered_sources").execute(db.pool()).await.unwrap();

    let err = lifecycle::revalidate_pause_condition(db.pool(), &plan_id, Some("item.stale"))
        .await
        .expect_err("a failed root lookup must refuse the stale re-check, not skip it");
    assert_eq!(err.code, ErrorCode::InternalDatabase);
}

#[tokio::test]
async fn apply_plan_rejects_wrong_state() {
    let (db, bus) = setup().await;
    repo::insert_plan(
        db.pool(),
        &repo::InsertPlan {
            id: "p-draft",
            title: "Test",
            origin: "cleanup",
            origin_path: None,
            plan_type: "cleanup",
            destructive_destination: "archive",
            parent_plan_id: None,
            total_bytes_required: 0,
        },
    )
    .await
    .unwrap();

    let err = apply_plan(db.pool(), &bus, "p-draft", "tok", None).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::PlanInvalidState);
}

#[tokio::test]
async fn apply_plan_rejects_wrong_token() {
    let (db, bus) = setup().await;
    insert_approved_plan_with_items(&db, "p1", 1).await;

    let err = apply_plan(db.pool(), &bus, "p1", "wrong-token", None).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::PlanApprovalStale);
}

#[tokio::test]
async fn apply_plan_starts_successfully() {
    let (db, bus) = setup().await;
    insert_approved_plan_with_items(&db, "p1", 1).await;

    let resp = apply_plan(db.pool(), &bus, "p1", "test-token", None).await.unwrap();
    assert_eq!(resp.plan_id, "p1");
    assert_eq!(resp.new_state, "applying");
    assert_ne!(resp.run_id, "");

    // The background executor is spawned via `tokio::spawn`, and the
    // `#[tokio::test]` current-thread runtime only gives it a chance to
    // run at the next `.await` yield point — which is the `get_plan`
    // call right below. On a fast/loaded runner the executor can win that
    // race and finish (this test's item has no real file on disk, so it
    // resolves to a terminal `failed` state) before this read, which is
    // not a bug in `apply_plan` (the CAS to "applying" already succeeded,
    // per `resp.new_state` above) — it's a timing artifact of reading
    // back a state the caller does not otherwise synchronize on. Accept
    // either the transient "applying" state or a terminal state the
    // now-raced-ahead executor already reached.
    let plan = repo::get_plan(db.pool(), "p1", false).await.unwrap();
    assert!(
        matches!(plan.state.as_str(), "applying" | "completed" | "failed"),
        "unexpected plan state after apply_plan: {}",
        plan.state
    );

    // Wait briefly for the background task to complete.
    tokio::time::sleep(tokio::time::Duration::from_millis(50)).await;
}

/// T240 (spec 042 US16): a subscribed sink receives the long-op lifecycle —
/// a `Started` (ItemStarted carrying the running handle), per-item events,
/// then a terminal `Completed`/`Failed` carrying a terminal handle, with a
/// strictly increasing `sequence`. The durable audit rows are still written
/// (asserted separately) — the sink is an additive live projection (§II).
#[tokio::test]
async fn apply_plan_streams_operation_events() {
    let (db, bus) = setup().await;
    insert_approved_plan_with_items(&db, "p-evt", 1).await;

    let (sink, mut received) = channel_sink();
    let resp = apply_plan(db.pool(), &bus, "p-evt", "test-token", Some(sink)).await.unwrap();

    // Wait for the run's terminal event itself rather than a fixed delay, which
    // a slow terminal write outlasts (astro-plan-o82vv).
    let events = recv_until_terminal(&mut received).await;

    // First event is the Started projection carrying a Running handle.
    let first = &events[0];
    assert_eq!(first.event_type, OperationEventType::ItemStarted);
    assert_eq!(first.operation_id, OperationId(resp.run_id.clone()));
    assert_eq!(first.sequence, 0);

    // Sequence is strictly increasing across the run.
    for window in events.windows(2) {
        assert!(window[1].sequence > window[0].sequence, "sequence must be monotonic");
    }

    // The run terminates with its Completed (or Failed) event: nothing follows
    // it before the finished run drops the sink.
    let after = tokio::time::timeout(Duration::from_secs(10), received.recv())
        .await
        .expect("the finished run dropped its sink within 10 s");
    assert!(after.is_none(), "no event may follow the terminal one, got {after:?}");

    // Durable audit trail is retained: the DB still holds run events.
    let plan = repo::get_plan(db.pool(), "p-evt", false).await.unwrap();
    assert_ne!(plan.state, "approved", "plan must have progressed past approved in the DB");
}

// ── Spec 017 C5: archive lifecycle closure ──────────────────────────────

/// The finalize helper drives a completed project into `archived` and records
/// the owning plan id — the legitimate closure of the requires-plan gate.
#[tokio::test]
async fn finalize_archive_lifecycle_archives_completed_project() {
    use persistence_plans::repositories::projects as projects_repo;

    let (db, bus) = setup().await;
    let project_id = Uuid::new_v4().to_string();
    projects_repo::insert_project(
        db.pool(),
        &projects_repo::InsertProject {
            id: &project_id,
            name: "M31 LRGB",
            tool: "PixInsight",
            lifecycle: "completed",
            path: "projects/M31_LRGB",
            notes: None,
            canonical_target_id: None,
            is_mosaic: false,
        },
    )
    .await
    .unwrap();

    finalize_archive_lifecycle(db.pool(), &bus, "plan-arch-1", &project_id).await;

    let project = projects_repo::get_project(db.pool(), &project_id).await.unwrap();
    assert_eq!(project.lifecycle, "archived", "project must be driven to archived");

    // The link is recorded so archive-management commands act O(1).
    let archived = projects_repo::list_archived_projects(db.pool()).await.unwrap();
    assert_eq!(archived.len(), 1);
    assert_eq!(archived[0].archived_via_plan_id.as_deref(), Some("plan-arch-1"));
}

/// #665: a fully-applied `project_create` plan must fire the `Created`
/// manifest trigger — previously there was no emitter at all for it.
#[tokio::test]
async fn finalize_project_create_manifest_writes_created_manifest() {
    use persistence_plans::repositories::manifests::list_manifests_for_project;
    use persistence_plans::repositories::projects as projects_repo;

    let (db, bus) = setup().await;
    let dir = tempfile::tempdir().unwrap();
    let project_id = Uuid::new_v4().to_string();
    projects_repo::insert_project(
        db.pool(),
        &projects_repo::InsertProject {
            id: &project_id,
            name: "M31 LRGB",
            tool: "PixInsight",
            lifecycle: "setup_incomplete",
            path: dir.path().to_str().unwrap(),
            notes: None,
            canonical_target_id: None,
            is_mosaic: false,
        },
    )
    .await
    .unwrap();

    finalize_project_create_manifest(db.pool(), &bus, dir.path().to_str().unwrap()).await;

    let (rows, _) = list_manifests_for_project(db.pool(), &project_id, None, 10).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].reason, "created");
    let manifest = app_core_projects::project_manifests::get(db.pool(), &rows[0].id).await.unwrap();
    assert_eq!(manifest.manifest.body.lifecycle_state, "setup_incomplete");
}

/// An already-archived project is idempotent: the closure only (re)records
/// the plan link and never errors.
#[tokio::test]
async fn finalize_archive_lifecycle_is_idempotent_for_archived_project() {
    use persistence_plans::repositories::projects as projects_repo;

    let (db, bus) = setup().await;
    let project_id = Uuid::new_v4().to_string();
    projects_repo::insert_project(
        db.pool(),
        &projects_repo::InsertProject {
            id: &project_id,
            name: "M31",
            tool: "PixInsight",
            lifecycle: "archived",
            path: "projects/M31",
            notes: None,
            canonical_target_id: None,
            is_mosaic: false,
        },
    )
    .await
    .unwrap();

    finalize_archive_lifecycle(db.pool(), &bus, "plan-arch-2", &project_id).await;

    let project = projects_repo::get_project(db.pool(), &project_id).await.unwrap();
    assert_eq!(project.lifecycle, "archived");
    let archived = projects_repo::list_archived_projects(db.pool()).await.unwrap();
    assert_eq!(archived[0].archived_via_plan_id.as_deref(), Some("plan-arch-2"));
}

/// A non-UUID project id must not panic (best-effort logging only).
#[tokio::test]
async fn finalize_archive_lifecycle_non_uuid_is_noop() {
    let (db, bus) = setup().await;
    finalize_archive_lifecycle(db.pool(), &bus, "plan-x", "not-a-uuid").await;
    // No panic, no rows.
    let archived =
        persistence_plans::repositories::projects::list_archived_projects(db.pool()).await.unwrap();
    assert!(archived.is_empty());
}

/// Edge-legality guard (Constitution §II): if an archive plan somehow targets
/// a project that is NOT in a legal `* → archived` source state
/// (`completed`/`blocked`), the closure must refuse — leaving the lifecycle
/// unchanged and recording no archive link — rather than CAS an illegal edge
/// into `archived`.
#[tokio::test]
async fn finalize_archive_lifecycle_refuses_illegal_source_state() {
    use persistence_plans::repositories::projects as projects_repo;

    let (db, bus) = setup().await;
    let project_id = Uuid::new_v4().to_string();
    projects_repo::insert_project(
        db.pool(),
        &projects_repo::InsertProject {
            id: &project_id,
            name: "M31 Ready",
            tool: "PixInsight",
            lifecycle: "ready",
            path: "projects/M31_Ready",
            notes: None,
            canonical_target_id: None,
            is_mosaic: false,
        },
    )
    .await
    .unwrap();

    finalize_archive_lifecycle(db.pool(), &bus, "plan-arch-bad", &project_id).await;

    // Lifecycle untouched — no illegal edge recorded.
    let project = projects_repo::get_project(db.pool(), &project_id).await.unwrap();
    assert_eq!(project.lifecycle, "ready", "illegal archive source must leave lifecycle unchanged");
    // No archive link recorded.
    let archived = projects_repo::list_archived_projects(db.pool()).await.unwrap();
    assert!(archived.is_empty(), "no archive link may be recorded for a refused closure");
}

// ── #885: restore lifecycle closure ──────────────────────────────────────

/// Happy path: an archived project's finalize_restore_lifecycle drives it
/// back to `ready` and clears `archived_via_plan_id` (also exercises
/// `clear_archived_via_plan_id`, persistence_db repositories/projects.rs).
#[tokio::test]
async fn finalize_restore_lifecycle_restores_archived_project() {
    use persistence_plans::repositories::projects as projects_repo;

    let (db, bus) = setup().await;
    let project_id = Uuid::new_v4().to_string();
    projects_repo::insert_project(
        db.pool(),
        &projects_repo::InsertProject {
            id: &project_id,
            name: "M31 LRGB",
            tool: "PixInsight",
            lifecycle: "archived",
            path: "projects/M31_LRGB",
            notes: None,
            canonical_target_id: None,
            is_mosaic: false,
        },
    )
    .await
    .unwrap();
    projects_repo::set_archived_via_plan_id(db.pool(), &project_id, "plan-arch-1").await.unwrap();

    finalize_restore_lifecycle(db.pool(), &bus, &project_id).await;

    let project = projects_repo::get_project(db.pool(), &project_id).await.unwrap();
    assert_eq!(project.lifecycle, "ready", "project must be driven to ready (R-Unarchive)");

    let link: Option<String> =
        sqlx::query_scalar("SELECT archived_via_plan_id FROM projects WHERE id = ?")
            .bind(&project_id)
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(link, None, "archived_via_plan_id must be cleared on restore");
}

/// Edge-legality guard: the only legal source for R-Unarchive is `archived`
/// itself — a project in any other state must be left unchanged.
#[tokio::test]
async fn finalize_restore_lifecycle_refuses_non_archived_source_state() {
    use persistence_plans::repositories::projects as projects_repo;

    let (db, bus) = setup().await;
    let project_id = Uuid::new_v4().to_string();
    projects_repo::insert_project(
        db.pool(),
        &projects_repo::InsertProject {
            id: &project_id,
            name: "M31 Completed",
            tool: "PixInsight",
            lifecycle: "completed",
            path: "projects/M31_Completed",
            notes: None,
            canonical_target_id: None,
            is_mosaic: false,
        },
    )
    .await
    .unwrap();

    finalize_restore_lifecycle(db.pool(), &bus, &project_id).await;

    let project = projects_repo::get_project(db.pool(), &project_id).await.unwrap();
    assert_eq!(
        project.lifecycle, "completed",
        "illegal restore source must leave lifecycle unchanged"
    );
}

/// A non-UUID project id must not panic (best-effort logging only).
#[tokio::test]
async fn finalize_restore_lifecycle_non_uuid_is_noop() {
    let (db, bus) = setup().await;
    // No panic; nothing to assert beyond "returns".
    finalize_restore_lifecycle(db.pool(), &bus, "not-a-uuid").await;
}

// ── #886: calibration master archive lifecycle closure ──────────────────

async fn seed_calibration_master(db: &Database, id: &str) {
    sqlx::query(
        "INSERT INTO calibration_session (id, session_key, kind, created_at) \
         VALUES (?, 'k', 'dark', '2026-06-01T00:00:00Z')",
    )
    .bind(id)
    .execute(db.pool())
    .await
    .unwrap();
}

#[tokio::test]
async fn finalize_calibration_master_archive_records_flag_and_plan_link() {
    use persistence_calibration::repositories::q_calibration;

    let (db, _bus) = setup().await;
    seed_calibration_master(&db, "m-arch-1").await;

    finalize_calibration_master_archive(db.pool(), "plan-m-arch-1", "m-arch-1").await;

    let row = q_calibration::get_calibration_master(db.pool(), "m-arch-1").await.unwrap().unwrap();
    assert!(row.archived_at.is_some());
    assert_eq!(row.archived_via_plan_id.as_deref(), Some("plan-m-arch-1"));
}

#[tokio::test]
async fn finalize_calibration_master_restore_clears_flag() {
    use persistence_calibration::repositories::q_calibration;

    let (db, _bus) = setup().await;
    seed_calibration_master(&db, "m-rest-1").await;
    finalize_calibration_master_archive(db.pool(), "plan-m-rest-1", "m-rest-1").await;

    finalize_calibration_master_restore(db.pool(), "m-rest-1").await;

    let row = q_calibration::get_calibration_master(db.pool(), "m-rest-1").await.unwrap().unwrap();
    assert_eq!(row.archived_at, None);
    assert_eq!(row.archived_via_plan_id, None);
}

/// Regression: `calibration.masters.list` reads through
/// `app_core_calibration`'s process-global no-TTL snapshot cache
/// (`crates/app/cache/src/lib.rs` F0 contract — callers MUST invalidate
/// at write sites). The two tests above assert the DB write via
/// `q_calibration` directly, which bypasses the cache entirely and would
/// pass even if the finalize closures never invalidated it. This test
/// goes through the actual cache-backed read path
/// (`crate::calibration::masters_list`) both before and after
/// each closure, so a missing `invalidate_calibration_masters()` call
/// fails it (an archived master would incorrectly stay visible; a
/// restored one would incorrectly stay hidden).
#[tokio::test]
async fn finalize_calibration_master_archive_and_restore_invalidate_the_masters_cache() {
    let (db, _bus) = setup().await;
    seed_calibration_master(&db, "m-cache-1").await;

    // Defensive: this test is the only app_core (as opposed to
    // app_core_calibration) test touching the process-global cache
    // static today, but start from a known-clean slate regardless.
    crate::calibration::caches::invalidate_calibration_masters();

    // Prime the cache with the pre-archive snapshot (master visible).
    let before = crate::calibration::masters_list(db.pool()).await.unwrap();
    assert!(before.iter().any(|m| m.id == "m-cache-1"));

    finalize_calibration_master_archive(db.pool(), "plan-m-cache-1", "m-cache-1").await;

    let after_archive = crate::calibration::masters_list(db.pool()).await.unwrap();
    assert!(
        !after_archive.iter().any(|m| m.id == "m-cache-1"),
        "archived master must disappear from the CACHED masters.list read, not just the \
         direct q_calibration read — missing invalidate_calibration_masters() call"
    );

    finalize_calibration_master_restore(db.pool(), "m-cache-1").await;

    let after_restore = crate::calibration::masters_list(db.pool()).await.unwrap();
    assert!(
        after_restore.iter().any(|m| m.id == "m-cache-1"),
        "restored master must reappear in the CACHED masters.list read"
    );
}

#[tokio::test]
async fn cancel_plan_rejects_non_applying() {
    let (db, bus) = setup().await;
    repo::insert_plan(
        db.pool(),
        &repo::InsertPlan {
            id: "p2",
            title: "Test",
            origin: "cleanup",
            origin_path: None,
            plan_type: "cleanup",
            destructive_destination: "archive",
            parent_plan_id: None,
            total_bytes_required: 0,
        },
    )
    .await
    .unwrap();

    let err = cancel_plan(db.pool(), &bus, "p2").await.unwrap_err();
    assert_eq!(err.code, ErrorCode::PlanNotInApply);
}

#[tokio::test]
async fn skip_item_rejects_when_not_applying() {
    let (db, _bus) = setup().await;
    insert_approved_plan_with_items(&db, "p3", 1).await;

    let err = skip_plan_item(db.pool(), "p3", "p3-item-0").await.unwrap_err();
    assert_eq!(err.code, ErrorCode::PlanNotInApply);
}

/// T038 gap-fill: `retry_plan_item`'s success path had zero coverage at
/// any level prior to this test (only the not-applying rejection was
/// tested). Drives the item failed -> applying transition directly
/// (bypassing the real executor, but with a fake `ActiveRun` registered
/// so the review-fix "run must be active" gate passes) and asserts both
/// the response and the persisted item state.
#[tokio::test]
async fn retry_plan_item_transitions_failed_item_to_applying() {
    let (db, _bus) = setup().await;
    insert_approved_plan_with_items(&db, "p-retry", 1).await;
    apply_repo::cas_approved_to_applying(db.pool(), "p-retry", "fake-run", "test-token", 1, 1)
        .await
        .unwrap();
    {
        let mut conn = db.pool().acquire().await.unwrap();
        apply_repo::batch_flush_item_states(
            &mut conn,
            "p-retry",
            &[apply_repo::BatchItemState {
                item_id: "p-retry-item-0",
                new_state: "failed",
                failure_reason: Some("permission.denied"),
                is_stale: false,
            }],
            0,
            1,
            0,
        )
        .await
        .unwrap();
    }
    append_failure_event(&db, "p-retry", "p-retry-item-0").await;
    register_fake_active_run("p-retry");

    let resp = retry_plan_item(db.pool(), "p-retry", "p-retry-item-0").await.unwrap();
    assert_eq!(resp.item_id, "p-retry-item-0");
    assert_eq!(resp.new_state, "applying");

    let items = plans_repo::list_plan_items(db.pool(), "p-retry").await.unwrap();
    let item = items.iter().find(|i| i.id == "p-retry-item-0").unwrap();
    // The row stays `failed` until the executor claims the retry under the
    // claim limit (astro_plan-x21gg B5); the Retry is a queued event.
    assert_eq!(item.item_state, "failed", "a queued retry claims no slot");
    let latest: String = sqlx::query_scalar(
        "SELECT new_state FROM plan_apply_events WHERE item_id = ? ORDER BY rowid DESC LIMIT 1",
    )
    .bind("p-retry-item-0")
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(latest, "retry_queued");
}

/// Review fix: a retry attempted after the run has already finished
/// (no `ActiveRun` registered) must be rejected outright, not silently
/// flip the item to `applying` with nothing left to ever resolve it.
#[tokio::test]
async fn retry_plan_item_rejects_when_no_active_run() {
    let (db, _bus) = setup().await;
    insert_approved_plan_with_items(&db, "p-retry-no-run", 1).await;
    plans_repo::update_plan_state(db.pool(), "p-retry-no-run", "applying").await.unwrap();
    {
        let mut conn = db.pool().acquire().await.unwrap();
        apply_repo::batch_flush_item_states(
            &mut conn,
            "p-retry-no-run",
            &[apply_repo::BatchItemState {
                item_id: "p-retry-no-run-item-0",
                new_state: "failed",
                failure_reason: Some("permission.denied"),
                is_stale: false,
            }],
            0,
            1,
            0,
        )
        .await
        .unwrap();
    }
    // Deliberately NOT registering an ActiveRun.

    let err =
        retry_plan_item(db.pool(), "p-retry-no-run", "p-retry-no-run-item-0").await.unwrap_err();
    assert_eq!(err.code, ErrorCode::RunNotFound);

    // The DB write must never have happened — item stays failed, not
    // stuck applying with nothing to resolve it.
    let items = plans_repo::list_plan_items(db.pool(), "p-retry-no-run").await.unwrap();
    let item = items.iter().find(|i| i.id == "p-retry-no-run-item-0").unwrap();
    assert_eq!(item.item_state, "failed", "rejected retry must not mutate item state");
}

/// astro-plan-ts1z: the rollback that makes losing the retry race honest.
///
/// `retry_plan_item` flips the item to `applying` and only then enqueues it. If
/// the run disappears in that window, the enqueue finds no run and the item is
/// left `applying` with nothing that will ever execute it — and run completion
/// sweeps orphaned `applying` items to `cancelled` (`terminal.rs`). The user's
/// retry then reads as a cancellation they asked for: file unmoved, audit trail
/// saying cancelled. A Tier-1 custody failure (constitution II).
///
/// The window itself lives inside one function and cannot be opened from a test
/// without adding a production seam purely for testing, which is a worse trade.
/// So this drives the repair path directly: after a DB flip to `applying` with
/// no run to receive it, the rollback must restore `failed` AND the plan's
/// `items_failed` count, leaving the item genuinely retryable.
#[tokio::test]
async fn losing_the_retry_race_restores_the_item_to_failed_and_retryable() {
    let (db, _bus) = setup().await;
    insert_approved_plan_with_items(&db, "p-retry-race", 1).await;
    apply_repo::cas_approved_to_applying(db.pool(), "p-retry-race", "run-race", "test-token", 1, 1)
        .await
        .unwrap();
    {
        let mut conn = db.pool().acquire().await.unwrap();
        apply_repo::batch_flush_item_states(
            &mut conn,
            "p-retry-race",
            &[apply_repo::BatchItemState {
                item_id: "p-retry-race-item-0",
                new_state: "failed",
                failure_reason: Some("permission.denied"),
                is_stale: false,
            }],
            0,
            1,
            0,
        )
        .await
        .unwrap();
    }
    append_failure_event(&db, "p-retry-race", "p-retry-race-item-0").await;

    let failed_before =
        plans_repo::get_plan(db.pool(), "p-retry-race", false).await.unwrap().items_failed;

    // The accepted-then-orphaned state: a retry queued, no run to execute it.
    // The row stays `failed` throughout (astro_plan-x21gg: the executor
    // claims a retry only when it runs it).
    let observed = apply_repo::latest_item_event(db.pool(), "p-retry-race", "p-retry-race-item-0")
        .await
        .unwrap();
    assert!(apply_repo::queue_retry(
        db.pool(),
        "run-race",
        "p-retry-race",
        "p-retry-race-item-0",
        observed.as_deref(),
        "2026-12-11T00:00:00Z"
    )
    .await
    .unwrap()
    .is_some());
    super::apply::restore_unexecuted_retry(
        db.pool(),
        "p-retry-race",
        "run-race",
        "p-retry-race-item-0",
        None,
    )
    .await;

    let items = plans_repo::list_plan_items(db.pool(), "p-retry-race").await.unwrap();
    let item = items.iter().find(|i| i.id == "p-retry-race-item-0").unwrap();
    assert_eq!(
        item.item_state, "failed",
        "a retry that could not be handed to an executor must leave the item FAILED — \
         retryable and honest — not stranded `applying` for the sweep to cancel"
    );
    let failed_after =
        plans_repo::get_plan(db.pool(), "p-retry-race", false).await.unwrap().items_failed;
    assert_eq!(failed_after, failed_before, "items_failed is untouched by an unrun retry");
}

/// astro-plan-ts1z window (c): a retry the run accepted but never executed
/// must not be recorded as `cancelled`.
///
/// The completion sweep (`cancel_orphaned_applying_items`) turns any item left
/// `applying` into `cancelled`, which reads identically to a cancellation the
/// user asked for — the UI has nothing to distinguish them by and presents the
/// item as done. `restore_unexecuted_retries` runs first and puts the item back
/// to `failed` with a `retry.not_executed` audit event, so the item stays
/// retryable and the reason is on the record.
#[tokio::test]
async fn an_accepted_but_unexecuted_retry_is_restored_to_failed_not_cancelled() {
    let (db, _bus) = setup().await;
    insert_approved_plan_with_items(&db, "p-orphan", 1).await;
    // A real run row: the audit event's `run_id` is a foreign key, so a fake id
    // would make the append silently fail and the reason never be recorded.
    plans_repo::update_plan_state(db.pool(), "p-orphan", "ready_for_review").await.unwrap();
    plans_repo::set_approved(db.pool(), "p-orphan", "2026-06-01T00:00:00Z", "tok").await.unwrap();
    apply_repo::cas_approved_to_applying(db.pool(), "p-orphan", "run-orphan", "tok", 1, 1)
        .await
        .unwrap();
    {
        let mut conn = db.pool().acquire().await.unwrap();
        apply_repo::batch_flush_item_states(
            &mut conn,
            "p-orphan",
            &[apply_repo::BatchItemState {
                item_id: "p-orphan-item-0",
                new_state: "failed",
                failure_reason: Some("permission.denied"),
                is_stale: false,
            }],
            0,
            1,
            0,
        )
        .await
        .unwrap();
    }
    append_failure_event(&db, "p-orphan", "p-orphan-item-0").await;

    // The state `execute_plan` leaves behind when it halts over an accepted
    // retry: the item's row is `applying` and the queue reports it as an orphan.
    let retry_queue = RetryQueue::new();
    assert!(retry_queue.push("p-orphan-item-0"));
    retry_queue.close();
    let observed =
        apply_repo::latest_item_event(db.pool(), "p-orphan", "p-orphan-item-0").await.unwrap();
    assert!(apply_repo::queue_retry(
        db.pool(),
        "run-orphan",
        "p-orphan",
        "p-orphan-item-0",
        observed.as_deref(),
        "2026-12-11T00:00:00Z"
    )
    .await
    .unwrap()
    .is_some());

    super::apply::restore_unexecuted_retries(db.pool(), "p-orphan", "run-orphan", &retry_queue)
        .await;

    let items = plans_repo::list_plan_items(db.pool(), "p-orphan").await.unwrap();
    let item = items.iter().find(|i| i.id == "p-orphan-item-0").unwrap();
    assert_eq!(
        item.item_state, "failed",
        "an accepted retry that never ran must be FAILED — retryable — not left `applying` for \
         the completion sweep to record as `cancelled`"
    );

    let reason: Option<String> = sqlx::query_scalar(
        "SELECT failure_code FROM plan_apply_events \
         WHERE plan_id = ? AND item_id = ? AND new_state = 'failed' \
         ORDER BY rowid DESC LIMIT 1",
    )
    .bind("p-orphan")
    .bind("p-orphan-item-0")
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(
        reason.as_deref(),
        Some(super::apply::RETRY_NOT_EXECUTED_REASON),
        "the audit record must name WHY the retry did not run, so a surface can offer it again \
         instead of presenting a cancellation the user never asked for"
    );

    // Now the sweep the terminal handlers run: it must find nothing, because
    // the restore already happened.
    let swept = apply_repo::cancel_orphaned_applying_items(db.pool(), "p-orphan").await.unwrap();
    assert!(
        swept.is_empty(),
        "the restore runs before the sweep, so the sweep has no `applying` item to cancel"
    );
}

#[tokio::test]
async fn retry_plan_item_rejects_non_failed_item() {
    let (db, _bus) = setup().await;
    insert_approved_plan_with_items(&db, "p-retry2", 1).await;
    plans_repo::update_plan_state(db.pool(), "p-retry2", "applying").await.unwrap();

    // Item is still `pending` (never failed) — retry must reject it
    // before reaching the active-run check (which runs after).
    let err = retry_plan_item(db.pool(), "p-retry2", "p-retry2-item-0").await.unwrap_err();
    assert_eq!(err.code, ErrorCode::ItemNotFailed);
}

#[tokio::test]
async fn confirm_plan_destructive_items_rejects_unknown_plan() {
    let (db, _bus) = setup().await;
    let err = confirm_plan_destructive_items(db.pool(), "missing-plan").await.unwrap_err();
    assert_eq!(err.code, ErrorCode::PlanNotFound);
}

#[tokio::test]
async fn confirm_plan_destructive_items_persists_flag() {
    let (db, _bus) = setup().await;
    repo::insert_plan(
        db.pool(),
        &repo::InsertPlan {
            id: "p-del",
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
            id: "p-del-item-0",
            plan_id: "p-del",
            item_index: 1,
            name: "junk.fits",
            action: "delete",
            from_root_id: None,
            from_relative_path: "p-del/raw/junk.fits",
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

    let before = repo::list_plan_items(db.pool(), "p-del").await.unwrap();
    assert_eq!(before[0].destructive_confirmed, 0);

    let confirmed = confirm_plan_destructive_items(db.pool(), "p-del").await.unwrap();
    assert_eq!(confirmed, 1);

    let after = repo::list_plan_items(db.pool(), "p-del").await.unwrap();
    assert_eq!(after[0].destructive_confirmed, 1);

    // Idempotent second call.
    let confirmed_again = confirm_plan_destructive_items(db.pool(), "p-del").await.unwrap();
    assert_eq!(confirmed_again, 0);
}

/// End-to-end regression for issue #741: before this fix, a delete item
/// was refused *permanently* at apply time (`destructive_confirmed` had
/// no writer anywhere). Confirming via the new write path must let a
/// subsequent apply actually delete the file on disk.
#[tokio::test]
async fn confirm_then_apply_executes_previously_refused_delete_item() {
    let dir = tempfile::tempdir().unwrap();
    let file_path = dir.path().join("junk.fits");
    std::fs::write(&file_path, b"data").unwrap();
    let abs = file_path.to_str().unwrap();

    let (db, bus) = setup().await;
    repo::insert_plan(
        db.pool(),
        &repo::InsertPlan {
            id: "p-e2e",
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
            id: "p-e2e-item-0",
            plan_id: "p-e2e",
            item_index: 1,
            name: "junk.fits",
            action: "delete",
            // No from_root_id: item_row_to_executor_item leaves
            // library_root None, so `from_relative_path` is used as-is —
            // an absolute temp-file path works (mirrors the executor
            // crate's own "legacy" no-root test items).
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

    confirm_plan_destructive_items(db.pool(), "p-e2e").await.unwrap();

    repo::update_plan_state(db.pool(), "p-e2e", "ready_for_review").await.unwrap();
    repo::set_approved(db.pool(), "p-e2e", "2026-06-01T00:00:00Z", "test-token").await.unwrap();
    stamp_snapshots(&db, "p-e2e").await;

    apply_plan(db.pool(), &bus, "p-e2e", "test-token", None).await.unwrap();
    wait_until_not_applying(&db, "p-e2e").await;

    assert!(!file_path.exists(), "confirmed delete item must actually execute");
    let plan = repo::get_plan(db.pool(), "p-e2e", false).await.unwrap();
    assert_eq!(plan.state, "applied");

    // #766: a real, successful plan apply must write a durable
    // audit_log_entry row per succeeded plan_item — not just the
    // separate plan-apply run-events table.
    let audit_count = count_audit_entries(db.pool(), &AuditLogFilter::default()).await.unwrap();
    assert!(audit_count > 0, "apply_plan must write at least one durable audit_log_entry row");
}

/// Regression for the "trash destination is dead code" finding: both
/// `cleanup_generator` and `archive_generator` always store
/// `action = "archive"` for a destructive-but-reversible item; the
/// user's plan-level "System trash" choice (`plans.destructive_destination`)
/// was never consulted at apply time, so it silently archived into
/// `.astro-plan-archive` regardless of what the user picked in review.
/// `fs_executor::ops::trash_op::fake` (headless-safe OS-trash double, added for
/// the e2e harness) makes the OS-trash outcome deterministic here too.
#[tokio::test]
async fn archive_action_item_with_trash_destination_really_trashes() {
    // Restores real OS trash on drop, including on panic unwind, so a failed
    // assertion below cannot divert the trash path of the rest of this binary.
    let _fake_trash = fs_executor::ops::trash_op::fake::FakeTrashGuard::new();

    let dir = tempfile::tempdir().unwrap();
    let file_path = dir.path().join("intermediate.fits");
    std::fs::write(&file_path, b"data").unwrap();
    let abs = file_path.to_str().unwrap();

    let (db, bus) = setup().await;
    repo::insert_plan(
        db.pool(),
        &repo::InsertPlan {
            id: "p-trash-e2e",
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
            id: "p-trash-e2e-item-0",
            plan_id: "p-trash-e2e",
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

    // The trash reroute makes this item destructive, so it now has to clear the
    // executor's confirm gate like any other trash item.
    let confirmed = confirm_plan_destructive_items(db.pool(), "p-trash-e2e").await.unwrap();
    assert_eq!(confirmed, 1, "the archive-on-trash item must be confirmable");

    repo::update_plan_state(db.pool(), "p-trash-e2e", "ready_for_review").await.unwrap();
    repo::set_approved(db.pool(), "p-trash-e2e", "2026-06-01T00:00:00Z", "test-token")
        .await
        .unwrap();
    stamp_snapshots(&db, "p-trash-e2e").await;

    apply_plan(db.pool(), &bus, "p-trash-e2e", "test-token", None).await.unwrap();
    wait_until_not_applying(&db, "p-trash-e2e").await;

    assert!(
        !file_path.exists(),
        "an archive-action item under a trash-destination plan must actually be removed via trash"
    );
    assert!(
        !dir.path().join(".astro-plan-archive").exists(),
        "a trash-destination item must not fall through to the app archive folder"
    );
    let plan = repo::get_plan(db.pool(), "p-trash-e2e", false).await.unwrap();
    assert_eq!(plan.state, "applied");
    let items = repo::list_plan_items(db.pool(), "p-trash-e2e").await.unwrap();
    assert_eq!(items[0].item_state, "succeeded");
}

/// Sibling of the trash-routing regression above, guarding the inverse:
/// a plan whose `destructive_destination` stays `"archive"` must still
/// route its `action = "archive"` item through `ExecutorItemAction::Archive`
/// (file lands under the archive path, never removed). Without this, a
/// guard bug matching plain `"archive"` (routing every archive item to
/// Trash regardless of `destructive_destination`) would pass the trash
/// test above undetected — no existing `item_row_to_executor_item` test
/// asserts on `item.action`.
#[tokio::test]
async fn archive_action_item_with_archive_destination_stays_archived() {
    let dir = tempfile::tempdir().unwrap();
    let file_path = dir.path().join("intermediate.fits");
    std::fs::write(&file_path, b"data").unwrap();
    let abs = file_path.to_str().unwrap();
    let archive_dest_path = dir.path().join(".astro-plan-archive/p-archive-e2e-item-0.fits");
    let archive_dest = archive_dest_path.to_str().unwrap();

    let (db, bus) = setup().await;
    repo::insert_plan(
        db.pool(),
        &repo::InsertPlan {
            id: "p-archive-e2e",
            title: "Test",
            origin: "cleanup",
            origin_path: None,
            plan_type: "cleanup",
            destructive_destination: "archive",
            parent_plan_id: None,
            total_bytes_required: 0,
        },
    )
    .await
    .unwrap();
    repo::insert_plan_item(
        db.pool(),
        &repo::InsertPlanItem {
            id: "p-archive-e2e-item-0",
            plan_id: "p-archive-e2e",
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
            archive_path: Some(archive_dest),
            source_id: None,
            category: None,
        },
    )
    .await
    .unwrap();

    repo::update_plan_state(db.pool(), "p-archive-e2e", "ready_for_review").await.unwrap();
    repo::set_approved(db.pool(), "p-archive-e2e", "2026-06-01T00:00:00Z", "test-token")
        .await
        .unwrap();
    stamp_snapshots(&db, "p-archive-e2e").await;

    apply_plan(db.pool(), &bus, "p-archive-e2e", "test-token", None).await.unwrap();
    wait_until_not_applying(&db, "p-archive-e2e").await;

    assert!(!file_path.exists(), "source must be gone after a successful archive move");
    assert!(
        archive_dest_path.exists(),
        "an archive-destination plan's archive-action item must land at the archive path, not be trashed/deleted"
    );
    let plan = repo::get_plan(db.pool(), "p-archive-e2e", false).await.unwrap();
    assert_eq!(plan.state, "applied");
    let items = repo::list_plan_items(db.pool(), "p-archive-e2e").await.unwrap();
    assert_eq!(items[0].item_state, "succeeded");
}

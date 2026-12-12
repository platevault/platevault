use super::*;
use audit::EventBus;
use fs_executor::failure::{FailureCode, PlanItemFailure};
use fs_executor::RollbackOutcome;
use persistence_core::Database;
use persistence_lifecycle::repositories::audit::{
    count_audit_entries, list_audit_entries, AuditLogFilter,
};
use persistence_plans::repositories::plans as repo;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedReceiver;
use uuid::Uuid;

/// Stamp the approval-time CAS snapshot these tests skip by calling
/// `set_approved` directly (the executor refuses items without one,
/// astro_plan-h1bjk). A source that is already gone gets placeholder values,
/// so apply reports `SourceMissing`.
async fn stamp_snapshots(db: &Database, plan_id: &str) {
    for item in repo::list_plan_items(db.pool(), plan_id).await.unwrap() {
        let snap = fs_executor::ops::cas_check::snapshot_from_metadata(camino::Utf8Path::new(
            &item.from_relative_path,
        ));
        let (mtime, size) = match snap {
            Some(s) => (s.approved_mtime, s.approved_size_bytes),
            None => (Some("2026-01-01T00:00:00Z".to_owned()), Some(1)),
        };
        persistence_plans::test_support::update_item_fs_snapshot(
            db.pool(),
            &item.id,
            mtime.as_deref(),
            size,
        )
        .await
        .unwrap();
    }
}

async fn setup() -> (Database, EventBus) {
    let db = Database::in_memory().await.expect("in-memory DB");
    db.migrate().await.expect("migrations");
    let bus = EventBus::with_pool(db.pool().clone());
    (db, bus)
}

async fn insert_approved_plan_with_items(db: &Database, plan_id: &str, item_count: usize) {
    insert_approved_plan_with_items_at(db, plan_id, plan_id, item_count).await;
}

/// [`insert_approved_plan_with_items`] with the item paths under `path_prefix`
/// instead of the plan id, so a test can give two plans the same paths.
async fn insert_approved_plan_with_items_at(
    db: &Database,
    plan_id: &str,
    path_prefix: &str,
    item_count: usize,
) {
    repo::insert_plan(
        db.pool(),
        &repo::InsertPlan {
            id: plan_id,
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

    for i in 0..item_count {
        repo::insert_plan_item(
            db.pool(),
            &repo::InsertPlanItem {
                id: &format!("{plan_id}-item-{i}"),
                plan_id,
                item_index: i64::try_from(i + 1).unwrap(),
                name: "file.fits",
                action: "move",
                from_root_id: None,
                // Plan-scoped paths by default: tests share the process-global
                // ACTIVE_RUNS registry and run in parallel, so identical
                // relative paths across tests would trip the FR-017
                // overlap guard non-deterministically.
                from_relative_path: &format!("{path_prefix}/raw/file-{i}.fits"),
                to_root_id: None,
                to_relative_path: &format!("{path_prefix}/archive/file-{i}.fits"),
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

    repo::update_plan_state(db.pool(), plan_id, "ready_for_review").await.unwrap();
    repo::set_approved(db.pool(), plan_id, "2026-06-01T00:00:00Z", "test-token").await.unwrap();
}

/// Wait (up to 10 s) for a background apply to leave `applying`.
async fn wait_until_not_applying(db: &Database, plan_id: &str) {
    for _ in 0..400 {
        if repo::get_plan(db.pool(), plan_id, false).await.unwrap().state != "applying" {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// A long-op sink that forwards every event to the returned receiver.
fn channel_sink() -> (OperationEventSink, UnboundedReceiver<OperationEvent>) {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let sink: OperationEventSink = Arc::new(move |event: OperationEvent| {
        // A send fails only once the test has dropped the receiver, when no
        // one is left to read the event.
        let _ = tx.send(event);
    });
    (sink, rx)
}

/// Receive a run's long-op events up to and including its terminal
/// `Completed`/`Failed` event, which `terminal::handle_completed` emits after
/// its state, audit and bus writes. Panics if that event does not arrive
/// within 10 s.
async fn recv_until_terminal(
    events: &mut UnboundedReceiver<OperationEvent>,
) -> Vec<OperationEvent> {
    let received = async {
        let mut received = Vec::new();
        while let Some(event) = events.recv().await {
            let terminal = matches!(
                event.event_type,
                OperationEventType::Completed | OperationEventType::Failed
            );
            received.push(event);
            if terminal {
                return received;
            }
        }
        panic!("the long-op sink was dropped before the run's terminal event");
    };
    tokio::time::timeout(Duration::from_secs(10), received)
        .await
        .expect("the run emitted no terminal long-op event within 10 s")
}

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

/// Register a minimal `ActiveRun` directly in the process-global
/// registry, bypassing `apply_plan`/`resume_plan`'s executor spawn.
/// `retry_plan_item` requires a live entry before it will mutate any DB
/// state (review fix — see its doc comment); tests that exercise the
/// success path without driving a real executor need one of these.
/// Callers own removing it (or rely on process exit — the registry is a
/// `static`, so a leaked test entry cannot affect other plan ids).
fn register_fake_active_run(plan_id: &str) {
    register_fake_active_run_as(plan_id, "fake-run");
}

/// [`register_fake_active_run`] for a run whose row exists as `run_id`, so
/// what it writes (a queued retry's event) satisfies the run foreign key.
fn register_fake_active_run_as(plan_id: &str, run_id: &str) {
    active_runs().insert(
        plan_id.to_owned(),
        ActiveRun {
            cancel_token: CancellationToken::new(),
            skip_set: SkipSet::new(),
            retry_queue: RetryQueue::new(),
            run_id: run_id.to_owned(),
            path_set: crate::path_set::PlanPathSet::new(),
        },
    );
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

/// Build an [`ActiveRun`] with no control wiring of consequence — the guard
/// test only cares about presence/absence of the entry by key.
fn dummy_active_run() -> ActiveRun {
    ActiveRun {
        cancel_token: CancellationToken::new(),
        skip_set: SkipSet::new(),
        retry_queue: RetryQueue::new(),
        run_id: "run-guard-test".to_owned(),
        path_set: PlanPathSet::new(),
    }
}

/// A run's path claim for a terminal handler called directly, registered in a
/// registry of its own so it cannot overlap a concurrently running test's runs.
fn unshared_claim(plan_id: &str) -> ActiveRunGuard {
    let registry = Arc::new(DashMap::new());
    registry.insert(plan_id.to_owned(), dummy_active_run());
    ActiveRunGuard { registry, plan_id: plan_id.to_owned() }
}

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

/// FR-017: the claimed path set resolves item paths against the root map
/// the same way the executor does, and claims absolute archive paths
/// verbatim.
#[test]
fn compute_plan_path_set_resolves_roots_and_archive() {
    let row = plans_repo::PlanItemRow {
        id: "item-ps".to_owned(),
        plan_id: "plan-ps".to_owned(),
        item_index: 1,
        name: "file.fits".to_owned(),
        action: "archive".to_owned(),
        from_root_id: Some("root-001".to_owned()),
        from_relative_path: "raw/./file.fits".to_owned(),
        to_root_id: None,
        to_relative_path: "sorted/file.fits".to_owned(),
        reason: "test".to_owned(),
        protection: "normal".to_owned(),
        linked_entity: None,
        item_state: "pending".to_owned(),
        failure_reason: None,
        provenance: None,
        approved_mtime: None,
        approved_size_bytes: None,
        archive_path: Some("/vault/archive/file.fits".to_owned()),
        created_at: "2026-06-17T00:00:00Z".to_owned(),
        source_id: None,
        category: None,
        requires_destructive_confirm: Some(0),
        resolved_pattern: None,
        destructive_confirmed: 0,
    };

    let mut root_map = HashMap::new();
    root_map.insert("root-001".to_owned(), Utf8PathBuf::from("/mnt/library"));

    let set = compute_plan_path_set(std::slice::from_ref(&row), &root_map);
    assert_eq!(set.len(), 3);

    // Source: rooted + lexically normalized. Destination: falls back to
    // the source root (over-claiming, the safe direction). Archive:
    // absolute, claimed verbatim.
    let source: PlanPathSet =
        [Utf8PathBuf::from("/mnt/library/raw/file.fits")].into_iter().collect();
    let dest: PlanPathSet =
        [Utf8PathBuf::from("/mnt/library/sorted/file.fits")].into_iter().collect();
    let archive: PlanPathSet = [Utf8PathBuf::from("/vault/archive")].into_iter().collect();
    assert!(set.overlaps(&source), "source path must be claimed under its root");
    assert!(set.overlaps(&dest), "destination must fall back to the source root");
    assert!(set.overlaps(&archive), "absolute archive path must be claimed verbatim");

    let disjoint: PlanPathSet = [Utf8PathBuf::from("/elsewhere")].into_iter().collect();
    assert!(!set.overlaps(&disjoint));
}

/// Group-commit correctness: applying N items via the buffered
/// `PlanApplyCallbacks` produces exactly N `plan_apply_events` rows + 1
/// plan-level started row, and the `plans` counter ends at `items_applied = N`.
///
/// This also functions as a commit-reduction acceptance check: the design
/// replaces ~5N individual autocommit writes with ceil(N/100) flush txs +
/// plan-level bookends. For N=200 the former path issues ~1000 commits; the
/// buffered path issues at most ceil(200/100)+2 = 4 commits.
///
/// Commit count is not directly measurable in a unit test (SQLite
/// statement-count APIs are not exposed by sqlx), but row-count + counter
/// correctness proves the flush logic is correct without relying on timing.
#[tokio::test]
async fn group_commit_produces_correct_row_count_and_counters() {
    const N: usize = 200;

    let (db, bus) = setup().await;
    let plan_id = "gc-correctness";
    let run_id = "gc-run-1";
    insert_approved_plan_with_items(&db, plan_id, N).await;
    let n = i64::try_from(N).unwrap();
    apply_repo::cas_approved_to_applying(db.pool(), plan_id, run_id, "test-token", n, n)
        .await
        .unwrap();

    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        run_id.to_owned(),
        None,
    );

    // Emit N succeeded events — mix in a few failures to test delta accounting.
    let mut expected_applied = 0i64;
    let mut expected_failed = 0i64;
    for i in 0..N {
        let item_id = format!("{plan_id}-item-{i}");
        // Fail every 10th item so we exercise both counter paths.
        let (new_state, failure) = if i % 10 == 9 {
            expected_failed += 1;
            ("failed", Some(PlanItemFailure::with_code(FailureCode::SourceMissing, "test")))
        } else {
            expected_applied += 1;
            ("succeeded", None)
        };

        callbacks
            .on_item_progress(ItemProgressEvent {
                item_id,
                prior_state: "pending".to_owned(),
                new_state: new_state.to_owned(),
                at: domain_core::ids::Timestamp::now_iso(),
                failure,
                rollback_attempted: false,
                rollback_outcome: RollbackOutcome::NotApplicable,
                rollback_message: None,
                audit_reason: None,
            })
            .await;
    }

    // Final mandatory flush (mirrors what spawn_executor_run does before
    // complete_run).
    callbacks.flush().await.expect("the flush commits");

    // Verify plan_apply_events has exactly N item rows.
    let event_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM plan_apply_events WHERE plan_id = ? AND item_id IS NOT NULL",
    )
    .bind(plan_id)
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(event_count, n, "must have one plan_apply_events row per item");

    // Verify plans counters.
    let plan =
        persistence_plans::repositories::plans::get_plan(db.pool(), plan_id, false).await.unwrap();
    assert_eq!(plan.items_applied, expected_applied, "items_applied counter");
    assert_eq!(plan.items_failed, expected_failed, "items_failed counter");

    // Verify audit_log_entry has N rows for this plan's items (one per item,
    // written in the flush batch; entity_type = 'filesystem_plan').
    let audit_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_log_entry WHERE entity_type = 'filesystem_plan'",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert!(
        audit_count >= expected_applied + expected_failed,
        "must have at least one audit row per item; got {audit_count}, want >= {}",
        expected_applied + expected_failed
    );
}

/// Flush-on-timeout: items accumulated for longer than 250 ms trigger a flush
/// at the next item boundary even when the 100-item count threshold is not met.
#[tokio::test]
async fn group_commit_flush_on_timeout() {
    let (db, bus) = setup().await;
    let plan_id = "gc-timeout";
    let run_id = "gc-timeout-run";
    insert_approved_plan_with_items(&db, plan_id, 5).await;
    apply_repo::cas_approved_to_applying(db.pool(), plan_id, run_id, "test-token", 5, 5)
        .await
        .unwrap();

    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        run_id.to_owned(),
        None,
    );

    // Emit one item — well below the 100-item threshold.
    callbacks
        .on_item_progress(ItemProgressEvent {
            item_id: format!("{plan_id}-item-0"),
            prior_state: "pending".to_owned(),
            new_state: "succeeded".to_owned(),
            at: domain_core::ids::Timestamp::now_iso(),
            failure: None,
            rollback_attempted: false,
            rollback_outcome: RollbackOutcome::NotApplicable,
            rollback_message: None,
            audit_reason: None,
        })
        .await;

    // Before the 250 ms window expires the row must not be in the DB yet.
    let count_before: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM plan_apply_events WHERE plan_id = ?")
            .bind(plan_id)
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(count_before, 0, "row must be buffered, not yet flushed");

    // Advance past the 250 ms window.
    tokio::time::sleep(tokio::time::Duration::from_millis(300)).await;

    // A second item triggers the boundary check — the 250 ms elapsed flag
    // causes the buffer to flush (the second item is then also flushed).
    callbacks
        .on_item_progress(ItemProgressEvent {
            item_id: format!("{plan_id}-item-1"),
            prior_state: "pending".to_owned(),
            new_state: "succeeded".to_owned(),
            at: domain_core::ids::Timestamp::now_iso(),
            failure: None,
            rollback_attempted: false,
            rollback_outcome: RollbackOutcome::NotApplicable,
            rollback_message: None,
            audit_reason: None,
        })
        .await;

    let count_after: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM plan_apply_events WHERE plan_id = ?")
            .bind(plan_id)
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(count_after, 2, "both items must be flushed after the 250 ms window expires");
}

/// Crash-window recovery: items from a lost flush window (simulated by
/// executing the fs op but not flushing) re-execute on resume and land as
/// `source.missing` terminal failures (CAS gate refuses them), never
/// double-applying the mutation.
///
/// This validates the crash-safety claim in the batching design: fs ops for
/// items in the lost window already ran; re-execution hits the
/// `check_cas`/destination-exists gates and produces a reviewable failure
/// rather than a silent duplicate mutation.
#[tokio::test]
async fn crash_window_recovery_produces_source_missing_not_double_apply() {
    use std::fs;
    use tempfile::TempDir;

    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("light.fits");
    let dst = tmp.path().join("archive").join("light.fits");
    fs::write(&src, "fits-data").unwrap();

    let (db, bus) = setup().await;
    // Register a root so item_row_to_executor_item resolves the path.
    let root_id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO registered_sources \
         (id, kind, path, scan_depth, created_at, created_via, organization_state) \
         VALUES (?, 'light_frames', ?, 'recursive', '2026-01-01T00:00:00Z', 'first_run', 'organized')",
    )
    .bind(&root_id)
    .bind(tmp.path().to_str().unwrap())
    .execute(db.pool())
    .await
    .unwrap();

    // Insert a plan item that moves src → archive/light.fits.
    let plan_id = "crash-recovery";
    let run_id = "crash-recovery-run";
    repo::insert_plan(
        db.pool(),
        &repo::InsertPlan {
            id: plan_id,
            title: "Crash recovery test",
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
            id: &format!("{plan_id}-item-0"),
            plan_id,
            item_index: 1,
            name: "light.fits",
            action: "move",
            from_root_id: Some(&root_id),
            from_relative_path: "light.fits",
            to_root_id: Some(&root_id),
            to_relative_path: "archive/light.fits",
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
    repo::update_plan_state(db.pool(), plan_id, "ready_for_review").await.unwrap();
    repo::set_approved(db.pool(), plan_id, "2026-06-01T00:00:00Z", "test-token").await.unwrap();
    stamp_snapshots(&db, plan_id).await;

    // Simulate the crash-window scenario: the fs op ran (rename succeeded)
    // but the flush tx never committed — move the file manually to represent
    // a mutation that happened in a lost flush window.
    fs::create_dir_all(dst.parent().unwrap()).unwrap();
    fs::rename(&src, &dst).unwrap();
    assert!(!src.exists(), "source must be gone after simulated move");
    assert!(dst.exists(), "destination must exist after simulated move");

    // Apply the plan — the executor runs the move on a missing source. The
    // check_cas gate returns SourceMissing → terminal failed, no double-apply.
    let resp = apply_plan(db.pool(), &bus, plan_id, "test-token", None).await.unwrap();
    let _ = run_id; // not used after removing the manual CAS
    assert_eq!(resp.new_state, "applying");

    // Wait for the background executor to complete.
    for _ in 0..50 {
        tokio::time::sleep(tokio::time::Duration::from_millis(50)).await;
        let state: String = sqlx::query_scalar("SELECT state FROM plans WHERE id = ?")
            .bind(plan_id)
            .fetch_one(db.pool())
            .await
            .unwrap();
        if state != "applying" {
            break;
        }
    }

    // The plan must be terminal (failed or partially_applied, not applying).
    let final_state: String = sqlx::query_scalar("SELECT state FROM plans WHERE id = ?")
        .bind(plan_id)
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert!(
        matches!(final_state.as_str(), "failed" | "partially_applied"),
        "plan must be terminal after re-apply of already-moved item; got {final_state}"
    );

    // The item must be in a failed state (not succeeded — it didn't move again).
    let item_state: String = sqlx::query_scalar("SELECT item_state FROM plan_items WHERE id = ?")
        .bind(format!("{plan_id}-item-0"))
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(
        item_state, "failed",
        "re-applied item must be failed (source.missing), not succeeded"
    );

    // The destination must not have been touched a second time.
    assert!(dst.exists(), "destination file must still exist — no double-apply");
}

// ── GF-5: cancel_plan on paused plan transitions DB directly ─────────────────

/// GF-5 regression: cancel_plan on a plan in state "paused" with NO live
/// ActiveRun must transition the DB to "cancelled" directly, not silently
/// no-op. The old code only signalled the cancel token (which has no receiver
/// when the executor's ActiveRunGuard has already dropped).
#[tokio::test]
async fn gf5_cancel_paused_plan_transitions_db_directly() {
    let (db, bus) = setup().await;
    let plan_id = "p-gf5-cancel-paused";
    insert_approved_plan_with_items(&db, plan_id, 3).await;

    // Simulate a plan that reached "paused": CAS to applying (creates run
    // row), then pause_run (sets terminal_state=paused on that run).
    apply_repo::cas_approved_to_applying(db.pool(), plan_id, "run-gf5", "test-token", 3, 3)
        .await
        .unwrap();
    apply_repo::pause_run_with_counts(db.pool(), plan_id, "run-gf5", "item.stale", 0, 0, 0, 0, 3)
        .await
        .unwrap();

    // Crucially, do NOT register an ActiveRun in the process-global registry.
    // This mirrors the real state: executor's ActiveRunGuard dropped on pause.

    let response = cancel_plan(db.pool(), &bus, plan_id).await.unwrap();
    assert_eq!(response.plan_id, plan_id);
    assert_eq!(response.items_cancelled, 3);

    // The plan must now be in state "cancelled" in the DB.
    let row = repo::get_plan(db.pool(), plan_id, false).await.unwrap();
    assert_eq!(row.state, "cancelled", "paused plan must transition to cancelled in DB");
}

/// astro-plan-1fhmq: cancelling a paused plan records its plan-level
/// `paused -> cancelled` transition once, on the paused run, as every other
/// plan transition is recorded.
#[tokio::test]
async fn cancelling_a_paused_plan_appends_one_paused_to_cancelled_row() {
    let (db, bus) = setup().await;
    let plan_id = "p-cancel-audit";
    insert_approved_plan_with_items(&db, plan_id, 2).await;
    apply_repo::cas_approved_to_applying(
        db.pool(),
        plan_id,
        "run-cancel-audit",
        "test-token",
        2,
        2,
    )
    .await
    .unwrap();
    apply_repo::pause_run_with_counts(
        db.pool(),
        plan_id,
        "run-cancel-audit",
        "disk.full",
        0,
        0,
        0,
        0,
        2,
    )
    .await
    .unwrap();

    cancel_plan(db.pool(), &bus, plan_id).await.unwrap();

    let rows: Vec<(String,)> = sqlx::query_as(
        "SELECT run_id FROM plan_apply_events \
         WHERE plan_id = ? AND item_id IS NULL AND prior_state = 'paused' AND new_state = 'cancelled'",
    )
    .bind(plan_id)
    .fetch_all(db.pool())
    .await
    .unwrap();
    assert_eq!(rows, vec![("run-cancel-audit".to_owned(),)]);
}

// ── GF-29: skip_plan_item rejects when no active run ─────────────────────────

/// GF-29 regression: skip_plan_item on a plan that is "applying" in DB but
/// has NO live ActiveRun registered must return run.not_found, not fabricate
/// a success response with new_state=skipped.
#[tokio::test]
async fn gf29_skip_plan_item_rejects_when_no_active_run() {
    let (db, _bus) = setup().await;
    let plan_id = "p-gf29-skip-no-run";
    insert_approved_plan_with_items(&db, plan_id, 1).await;

    // Set plan to "applying" in DB without registering an ActiveRun.
    sqlx::query("UPDATE plans SET state = 'applying' WHERE id = ?")
        .bind(plan_id)
        .execute(db.pool())
        .await
        .unwrap();

    let err = skip_plan_item(db.pool(), plan_id, &format!("{plan_id}-item-0")).await.unwrap_err();
    assert_eq!(
        err.code,
        ErrorCode::RunNotFound,
        "skip with no ActiveRun must return run.not_found, not fabricate success"
    );
}

// ── GFD-2 regression: orphaned-applying sweep on Completed path ───────────────

/// GFD-2 regression (PR #1527 symmetric): handle_completed must sweep items
/// stuck in `applying` — items whose retry DB flip landed but whose
/// re-execution never started before run completion. Without the sweep, those
/// items are permanently stuck in `applying` with no terminal audit record.
///
/// Mirrors the Cancelled-path sweep; both now call
/// `cancel_orphaned_applying_items` before `cumulative_counts` so swept items
/// are included in the terminal counters.
#[tokio::test]
async fn gfd2_completed_path_sweeps_orphaned_applying_items() {
    let (db, bus) = setup().await;
    let plan_id = "p-gfd2-completed";
    let run_id = "run-gfd2-completed";

    insert_approved_plan_with_items(&db, plan_id, 2).await;

    // Drive plan to applying + create a run (the token matches insert_approved helper).
    apply_repo::cas_approved_to_applying(db.pool(), plan_id, run_id, "test-token", 2, 2)
        .await
        .unwrap();

    // item-0 succeeded, item-1 stuck in `applying` (the GFD-2 race window:
    // retry flip landed but executor never picked it up before completion).
    sqlx::query("UPDATE plan_items SET item_state = 'succeeded' WHERE id = ?")
        .bind(format!("{plan_id}-item-0"))
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::query("UPDATE plan_items SET item_state = 'applying' WHERE id = ?")
        .bind(format!("{plan_id}-item-1"))
        .execute(db.pool())
        .await
        .unwrap();

    // Call handle_completed — it should sweep item-1 and emit a durable audit row.
    super::terminal::handle_completed(
        db.pool(),
        &bus,
        plan_id,
        run_id,
        "cleanup",
        None,
        None,
        TerminalCounts { succeeded: 1, failed: 0, skipped: 0, cancelled: 0 },
        unshared_claim(plan_id),
    )
    .await;

    // item-1 must now be `cancelled` (swept by GFD-2 path).
    let item_state: String = sqlx::query_scalar("SELECT item_state FROM plan_items WHERE id = ?")
        .bind(format!("{plan_id}-item-1"))
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(
        item_state, "cancelled",
        "orphaned applying item must be swept to cancelled on Completed path"
    );

    // A durable audit row for the sweep must exist.
    let entries = list_audit_entries(
        db.pool(),
        &AuditLogFilter { entity_type: Some("filesystem_plan".to_owned()), ..Default::default() },
    )
    .await
    .unwrap();
    assert!(
        entries.iter().any(|e| e.trigger == "plan_item.cancelled"),
        "GFD-2 sweep on Completed path must emit a durable audit row for the swept item"
    );
}

// ── x21gg hazard 1: boot recovery owns the plan it recovers ─────────────────

/// A crashed plan with one `applying` item (index 1) and one `pending` move
/// (index 2) whose source exists under `dir`.
async fn seed_crashed_plan(
    db: &Database,
    plan_id: &str,
    dir: &std::path::Path,
) -> (String, String) {
    seed_crashed_plan_with(db, plan_id, dir, 2).await
}

/// [`seed_crashed_plan`] with `items` moves; every item after the first is
/// `pending`.
async fn seed_crashed_plan_with(
    db: &Database,
    plan_id: &str,
    dir: &std::path::Path,
    items: usize,
) -> (String, String) {
    insert_approved_plan_with_items_at(db, plan_id, dir.join(plan_id).to_str().unwrap(), items)
        .await;
    for item in repo::list_plan_items(db.pool(), plan_id).await.unwrap() {
        let p = std::path::Path::new(&item.from_relative_path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, b"x").unwrap();
    }
    stamp_snapshots(db, plan_id).await;
    let run_id = new_id();
    let n = i64::try_from(items).unwrap();
    apply_repo::cas_approved_to_applying(db.pool(), plan_id, &run_id, "test-token", n, n)
        .await
        .unwrap();
    let claimed = format!("{plan_id}-item-0");
    sqlx::query("UPDATE plan_items SET item_state = 'applying' WHERE id = ?")
        .bind(&claimed)
        .execute(db.pool())
        .await
        .unwrap();
    (run_id, claimed)
}

async fn item_events(db: &Database, item_id: &str) -> Vec<(String, String)> {
    sqlx::query_as(
        "SELECT prior_state, new_state FROM plan_apply_events WHERE item_id = ? ORDER BY at, id",
    )
    .bind(item_id)
    .fetch_all(db.pool())
    .await
    .unwrap()
}

/// A plan some live run already owns is not recovered: boot recovery skips
/// it and writes nothing to it.
#[tokio::test]
async fn recovery_skips_a_plan_with_a_live_owner() {
    let (db, _bus) = setup().await;
    let dir = tempfile::tempdir().unwrap();
    let plan_id = Uuid::new_v4().to_string();
    let (_run_id, claimed) = seed_crashed_plan(&db, &plan_id, dir.path()).await;
    let _owner = check_overlap_and_register(&plan_id, dummy_active_run()).unwrap();

    let recovered = sweep_crashed_applying_plans(db.pool()).await.unwrap();

    assert!(!recovered.contains(&plan_id), "an owned plan is not recovered: {recovered:?}");
    let plan = repo::get_plan(db.pool(), &plan_id, false).await.unwrap();
    assert_eq!(plan.state, "applying", "the owner's plan is left as it is");
    let items = repo::list_plan_items(db.pool(), &plan_id).await.unwrap();
    let item = items.iter().find(|i| i.id == claimed).unwrap();
    assert_eq!(item.item_state, "applying");
    assert_eq!(item_events(&db, &claimed).await, Vec::<(String, String)>::new());
}

/// Boot recovery holds the plan's owner entry while it writes. A resume that
/// lands in that window is refused, and after it each item has exactly one
/// terminal event.
#[tokio::test]
async fn recovery_holds_owner_resume_during_recovery_is_refused() {
    let (db, bus) = setup().await;
    let dir = tempfile::tempdir().unwrap();
    let plan_id = Uuid::new_v4().to_string();
    let (run_id, claimed) = seed_crashed_plan(&db, &plan_id, dir.path()).await;
    let pending = format!("{plan_id}-item-1");

    let hold = super::reconcile::test_hook::HoldOwner::install(&plan_id);
    let pool = db.pool().clone();
    let recovery = tokio::spawn(async move { sweep_crashed_applying_plans(&pool).await });
    hold.wait_held().await;

    let err = resume_plan(db.pool(), &bus, &plan_id, &run_id)
        .await
        .expect_err("resume must not run while recovery owns the plan");
    assert_eq!(err.code, ErrorCode::PlanInvalidState, "{err:?}");

    hold.release();
    let recovered = recovery.await.unwrap().unwrap();
    assert!(recovered.contains(&plan_id));

    resume_plan(db.pool(), &bus, &plan_id, &run_id).await.expect("resume after recovery");
    for _ in 0..400 {
        let state = repo::get_plan(db.pool(), &plan_id, false).await.unwrap().state;
        if state != "applying" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(
        item_events(&db, &claimed).await,
        vec![("applying".to_owned(), "failed".to_owned())],
        "the interrupted item has one event, from recovery only"
    );
    let pending_events = item_events(&db, &pending).await;
    assert_eq!(pending_events.len(), 1, "one event for the pending item: {pending_events:?}");
    assert_eq!(
        pending_events[0].1, "succeeded",
        "the pending item's one event comes from the resumed executor"
    );
}

/// `(items_applied, items_failed, items_skipped, items_pending)` of a plan.
async fn plan_counters(db: &Database, plan_id: &str) -> (i64, i64, i64, i64) {
    sqlx::query_as(
        "SELECT items_applied, items_failed, items_skipped, items_pending FROM plans WHERE id = ?",
    )
    .bind(plan_id)
    .fetch_one(db.pool())
    .await
    .unwrap()
}

async fn item_state_and_reason(db: &Database, item_id: &str) -> (String, Option<String>) {
    sqlx::query_as("SELECT item_state, failure_reason FROM plan_items WHERE id = ?")
        .bind(item_id)
        .fetch_one(db.pool())
        .await
        .unwrap()
}

/// While boot recovery holds a plan it has not yet written (the plan still
/// reads `applying`), Skip and Retry refuse with the held-plan error and
/// write nothing: no row, reason, event or counter changes. Nothing would
/// consume a skip or a retry handed to recovery's entry.
#[tokio::test]
async fn skip_and_retry_are_refused_while_recovery_holds_the_plan() {
    let (db, _bus) = setup().await;
    let dir = tempfile::tempdir().unwrap();
    let plan_id = Uuid::new_v4().to_string();
    let (_run_id, claimed) = seed_crashed_plan_with(&db, &plan_id, dir.path(), 3).await;
    let pending = format!("{plan_id}-item-1");
    let failed = format!("{plan_id}-item-2");
    sqlx::query(
        "UPDATE plan_items SET item_state = 'failed', failure_reason = 'permission.denied: x' \
         WHERE id = ?",
    )
    .bind(&failed)
    .execute(db.pool())
    .await
    .unwrap();
    let counters_before = plan_counters(&db, &plan_id).await;

    let hold = super::reconcile::test_hook::HoldOwner::install_at(
        &plan_id,
        super::reconcile::test_hook::Stage::BeforeWrite,
    );
    let pool = db.pool().clone();
    let recovery = tokio::spawn(async move { sweep_crashed_applying_plans(&pool).await });
    hold.wait_held().await;
    assert_eq!(
        repo::get_plan(db.pool(), &plan_id, false).await.unwrap().state,
        "applying",
        "the window: recovery owns the plan and has not paused it"
    );

    let err = skip_plan_item(db.pool(), &plan_id, &pending)
        .await
        .expect_err("a skip must not be handed to recovery's entry");
    assert_eq!(err.code, ErrorCode::PlanInvalidState, "{err:?}");
    let err = retry_plan_item(db.pool(), &plan_id, &failed)
        .await
        .expect_err("a retry must not be handed to recovery's entry");
    assert_eq!(err.code, ErrorCode::PlanInvalidState, "{err:?}");

    assert_eq!(item_state_and_reason(&db, &pending).await, ("pending".to_owned(), None));
    assert_eq!(
        item_state_and_reason(&db, &failed).await,
        ("failed".to_owned(), Some("permission.denied: x".to_owned())),
        "a refused retry keeps the reason the user needs"
    );
    assert_eq!(item_events(&db, &pending).await, Vec::<(String, String)>::new());
    assert_eq!(item_events(&db, &failed).await, Vec::<(String, String)>::new());
    assert_eq!(plan_counters(&db, &plan_id).await, counters_before);

    hold.release();
    let recovered = recovery.await.unwrap().unwrap();
    assert!(recovered.contains(&plan_id));
    assert_eq!(item_state_and_reason(&db, &pending).await.0, "pending");
    assert_eq!(
        item_state_and_reason(&db, &failed).await,
        ("failed".to_owned(), Some("permission.denied: x".to_owned()))
    );
    assert_eq!(
        item_events(&db, &claimed).await,
        vec![("applying".to_owned(), "failed".to_owned())],
        "recovery wrote its one event for the interrupted item"
    );
    let (_, failed_count, skipped, pending_count) = plan_counters(&db, &plan_id).await;
    assert_eq!((failed_count, skipped, pending_count), (2, 0, 1), "recount from the rows");
}

/// A Skip that commits after the executor's in-memory Skip check but before
/// its start journal must win: the item never touches the disk. A trigger
/// forces that order on the real apply path: when the start journal tries
/// `pending -> applying`, it first commits the Skip's `skipped` row and drops
/// the journal's write. The source stays, no destination appears, the row
/// reads `skipped`, the item has one skip event, and the counters agree.
#[tokio::test]
async fn a_skip_committed_before_the_start_journal_keeps_the_item_off_the_disk() {
    let (db, bus) = setup().await;
    let dir = tempfile::tempdir().unwrap();
    let plan_id = Uuid::new_v4().to_string();
    let prefix = dir.path().join(&plan_id);
    insert_approved_plan_with_items_at(&db, &plan_id, prefix.to_str().unwrap(), 1).await;
    let item_id = format!("{plan_id}-item-0");
    let src = prefix.join("raw/file-0.fits");
    let dst = prefix.join("archive/file-0.fits");
    std::fs::create_dir_all(src.parent().unwrap()).unwrap();
    std::fs::write(&src, b"source").unwrap();
    stamp_snapshots(&db, &plan_id).await;
    sqlx::query(
        "CREATE TRIGGER skip_wins_the_start BEFORE UPDATE OF item_state ON plan_items \
         WHEN OLD.item_state = 'pending' AND NEW.item_state = 'applying' \
         BEGIN \
           UPDATE plan_items SET item_state = 'skipped' WHERE id = NEW.id; \
           SELECT RAISE(IGNORE); \
         END",
    )
    .execute(db.pool())
    .await
    .unwrap();

    apply_plan(db.pool(), &bus, &plan_id, "test-token", None).await.unwrap();
    wait_until_not_applying(&db, &plan_id).await;

    assert_eq!(std::fs::read(&src).unwrap(), b"source", "the source is untouched");
    assert!(!dst.exists(), "no destination was written");
    assert_eq!(item_state_and_reason(&db, &item_id).await, ("skipped".to_owned(), None));
    assert_eq!(
        item_events(&db, &item_id).await,
        vec![("pending".to_owned(), "skipped".to_owned())],
        "one event: the skip"
    );
    assert_eq!(plan_counters(&db, &plan_id).await, (0, 0, 1, 0));
}

/// Skip loses to an item the executor already claimed, even when the item
/// ends in a refusal before any disk work (astro_plan-sg106). Two unconfirmed
/// archive-to-trash items; the run parks at the second item, after the first
/// one's refusal, and Skip is called on the first. Skip must be refused, and
/// the saved state, event and counters must agree with that answer.
#[tokio::test]
async fn skip_is_refused_for_an_item_claimed_before_its_destructive_refusal() {
    let _fake_trash = fs_executor::ops::trash_op::fake::FakeTrashGuard::new();
    let (db, bus) = setup().await;
    let dir = tempfile::tempdir().unwrap();
    let plan_id = Uuid::new_v4().to_string();
    repo::insert_plan(
        db.pool(),
        &repo::InsertPlan {
            id: &plan_id,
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
    let mut items = Vec::new();
    for i in 0..2 {
        let file = dir.path().join(format!("file-{i}.fits"));
        std::fs::write(&file, b"data").unwrap();
        let item_id = format!("{plan_id}-item-{i}");
        let name = format!("file-{i}.fits");
        repo::insert_plan_item(
            db.pool(),
            &repo::InsertPlanItem {
                id: &item_id,
                plan_id: &plan_id,
                item_index: i + 1,
                name: &name,
                action: "archive",
                from_root_id: None,
                from_relative_path: file.to_str().unwrap(),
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
        items.push((item_id, file));
    }
    repo::update_plan_state(db.pool(), &plan_id, "ready_for_review").await.unwrap();
    repo::set_approved(db.pool(), &plan_id, "2026-06-01T00:00:00Z", "test-token").await.unwrap();

    let gate = fs_executor::run::pacing::ItemGate::install(&plan_id);
    apply_plan(db.pool(), &bus, &plan_id, "test-token", None).await.unwrap();
    gate.wait_for_arrival().await; // at the first item
    gate.release(1);
    gate.wait_for_arrival().await; // at the second: the first is refused

    let first = &items[0].0;
    let skip = skip_plan_item(db.pool(), &plan_id, first).await;
    drop(gate);
    wait_until_not_applying(&db, &plan_id).await;

    let err = skip.expect_err("the executor claimed the item first; Skip must lose");
    assert_eq!(err.code, ErrorCode::ItemNotPending, "{err:?}");
    assert_eq!(item_state_and_reason(&db, first).await.0, "failed");
    assert_eq!(
        item_events(&db, first).await,
        vec![("applying".to_owned(), "refused".to_owned())],
        "one event: the refusal, from the claimed state"
    );
    assert_eq!(plan_counters(&db, &plan_id).await, (0, 2, 0, 0));
    for (_, file) in &items {
        assert_eq!(std::fs::read(file).unwrap(), b"data", "no source was touched");
    }
}

/// A start journal that moves no row for any reason but a committed Skip is
/// an error, so the executor does not run the item and pauses.
#[tokio::test]
async fn a_start_journal_that_moves_no_row_is_an_error() {
    let (db, bus) = setup().await;
    let plan_id = "p-start-missed";
    insert_approved_plan_with_items(&db, plan_id, 1).await;
    apply_repo::cas_approved_to_applying(db.pool(), plan_id, "run-missed", "test-token", 1, 1)
        .await
        .unwrap();
    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        "run-missed".to_owned(),
        None,
    );
    let item_id = format!("{plan_id}-item-0");
    sqlx::query("UPDATE plan_items SET item_state = 'cancelled' WHERE id = ?")
        .bind(&item_id)
        .execute(db.pool())
        .await
        .unwrap();
    let err = callbacks.on_item_start(&item_id).await.expect_err("no row moved");
    assert!(err.contains("cancelled"), "{err}");
    assert_eq!(
        callbacks.on_item_start("no-such-item").await.expect_err("no row"),
        "item start not journaled: row reads 'missing', not 'pending'"
    );
    assert_eq!(item_state_and_reason(&db, &item_id).await.0, "cancelled");
}

// ── x21gg review 2119-1: claim and skip races ────────────────────────────────

use super::reconcile::test_hook::{HoldOwner, Stage as HoldStage};
use persistence_plans::repositories::plan_apply::test_fail;

/// An applying plan with `n` pending items and a fake run registered.
async fn applying_plan(db: &Database, plan_id: &str, n: usize) {
    insert_approved_plan_with_items(db, plan_id, n).await;
    let count = i64::try_from(n).unwrap();
    let run_id = format!("run-{plan_id}");
    apply_repo::cas_approved_to_applying(db.pool(), plan_id, &run_id, "test-token", count, count)
        .await
        .unwrap();
    register_fake_active_run_as(plan_id, &run_id);
}

fn run_skip_set(plan_id: &str) -> SkipSet {
    active_runs().get(plan_id).unwrap().skip_set.clone()
}

async fn count_items_in(db: &Database, plan_id: &str, state: &str) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM plan_items WHERE plan_id = ? AND item_state = ?")
        .bind(plan_id)
        .bind(state)
        .fetch_one(db.pool())
        .await
        .unwrap()
}

/// B1: two overlapping Skips of an unstarted item. The second is refused, the
/// first succeeds, and its reservation still stops the executor: a Skip that
/// reports success never lets the item run.
#[tokio::test]
async fn two_overlapping_skips_leave_one_reservation_that_stops_the_item() {
    let (db, bus) = setup().await;
    let plan_id = "p-b1-two-skips";
    applying_plan(&db, plan_id, 2).await;
    let skip_set = run_skip_set(plan_id);
    let callbacks =
        PlanApplyCallbacks::new(db.pool().clone(), bus, plan_id.to_owned(), "run-x".into(), None);
    let first = format!("{plan_id}-item-0");
    let second = format!("{plan_id}-item-1");
    assert!(!skip_set.take_or_start(&first));
    assert_eq!(callbacks.on_item_start(&first).await, Ok(fs_executor::ItemStart::Started));

    let hold = HoldOwner::install_at(plan_id, HoldStage::SkipReserved);
    let (pool, id) = (db.pool().clone(), second.clone());
    let a = tokio::spawn(async move { skip_plan_item(&pool, "p-b1-two-skips", &id).await });
    hold.wait_held().await;

    // The second Skip is refused at its reservation, before the hold.
    let b =
        tokio::time::timeout(Duration::from_secs(5), skip_plan_item(db.pool(), plan_id, &second))
            .await
            .expect("the second Skip must be refused at once, not wait behind the first");
    assert_eq!(
        b.expect_err("the second Skip must not also succeed").code,
        ErrorCode::PlanInvalidState
    );
    hold.release();
    let a = a.await.unwrap().expect("the first Skip owns the reservation and commits");
    assert_eq!(a.new_state, "skipped");
    assert_eq!(item_state_and_reason(&db, &second).await.0, "skipped");
    assert!(skip_set.take_or_start(&second), "the executor still finds the reservation");
    active_runs().remove(plan_id);
}

/// B2: the executor consumed the reservation, but the Skip's own write
/// failed. Skip must not report success: nothing durable records the skip,
/// and a crash before the flush would leave the row eligible to run.
#[tokio::test]
async fn a_skip_whose_write_fails_is_not_success_even_if_the_executor_consumed_it() {
    let (db, _bus) = setup().await;
    let plan_id = "p-b2-failed-write";
    applying_plan(&db, plan_id, 1).await;
    let skip_set = run_skip_set(plan_id);
    let item = format!("{plan_id}-item-0");

    let hold = HoldOwner::install_at(plan_id, HoldStage::SkipReserved);
    let (pool, id) = (db.pool().clone(), item.clone());
    let skip = tokio::spawn(async move { skip_plan_item(&pool, "p-b2-failed-write", &id).await });
    hold.wait_held().await;
    assert!(skip_set.take_or_start(&item), "the executor consumes the reservation");
    test_fail::fail(plan_id, test_fail::Point::SkipWrite, 1);
    hold.release();

    let result = skip.await.unwrap();
    assert!(result.is_err(), "no committed skip row, so no success: {result:?}");
    assert_eq!(item_state_and_reason(&db, &item).await.0, "pending", "nothing was written");
    active_runs().remove(plan_id);
}

/// B3: a Skip reserved in one run and delayed across pause and resume must
/// not mark the item skipped after the resumed run claimed it.
#[tokio::test]
async fn a_skip_delayed_across_pause_and_resume_is_refused() {
    let (db, bus) = setup().await;
    let plan_id = "p-b3-stale-skip";
    applying_plan(&db, plan_id, 1).await;
    let old_set = run_skip_set(plan_id);
    let item = format!("{plan_id}-item-0");

    let hold = HoldOwner::install_at(plan_id, HoldStage::SkipReserved);
    let (pool, id) = (db.pool().clone(), item.clone());
    let skip = tokio::spawn(async move { skip_plan_item(&pool, "p-b3-stale-skip", &id).await });
    hold.wait_held().await;

    // The old run stops (pause) and a resume starts a new one, which claims
    // the item and starts it.
    old_set.close();
    active_runs().remove(plan_id);
    register_fake_active_run(plan_id);
    let new_set = run_skip_set(plan_id);
    let callbacks =
        PlanApplyCallbacks::new(db.pool().clone(), bus, plan_id.to_owned(), "run-x".into(), None);
    assert!(!new_set.take_or_start(&item), "the new run has no skip for it");
    assert_eq!(callbacks.on_item_start(&item).await, Ok(fs_executor::ItemStart::Started));
    hold.release();

    let err = skip.await.unwrap().expect_err("the old run's Skip is stale");
    assert_eq!(err.code, ErrorCode::PlanInvalidState);
    assert_eq!(item_state_and_reason(&db, &item).await.0, "applying", "the new claim stands");
    active_runs().remove(plan_id);
}

/// B4: two Retries both read `failed`. The first is queued and drained; the
/// second, which observed the same failure, must not queue another attempt.
#[tokio::test]
async fn a_second_retry_after_a_drain_is_refused_and_not_queued() {
    let (db, _bus) = setup().await;
    let plan_id = "p-b4-two-retries";
    applying_plan(&db, plan_id, 1).await;
    let item = format!("{plan_id}-item-0");
    sqlx::query("UPDATE plan_items SET item_state = 'failed' WHERE id = ?")
        .bind(&item)
        .execute(db.pool())
        .await
        .unwrap();
    append_failure_event(&db, plan_id, &item).await;
    let queue = active_runs().get(plan_id).unwrap().retry_queue.clone();

    let hold = HoldOwner::install_at(plan_id, HoldStage::RetryRead);
    let (pool_a, id_a) = (db.pool().clone(), item.clone());
    let a = tokio::spawn(async move { retry_plan_item(&pool_a, "p-b4-two-retries", &id_a).await });
    hold.wait_held().await;
    let (pool_b, id_b) = (db.pool().clone(), item.clone());
    let b = tokio::spawn(async move { retry_plan_item(&pool_b, "p-b4-two-retries", &id_b).await });
    hold.wait_held().await;

    // Both read `failed`. The semaphore wakes them in order: A first.
    hold.release();
    a.await.unwrap().expect("the first Retry takes the item");
    assert_eq!(queue.drain_all(), vec![item.clone()], "one attempt queued, then drained");

    hold.release();
    let err = b.await.unwrap().expect_err("the second Retry observed a handled failure");
    assert_eq!(err.code, ErrorCode::PlanInvalidState);
    assert!(queue.drain_all().is_empty(), "the losing Retry queued nothing");
    active_runs().remove(plan_id);
}

// ── x21gg review 2119-3: one claim limit, one start path ────────────────────

/// Review 2119-3 #1 (B5): outcome writes are denied for the first 32 items,
/// then restored. No 33rd item may start while 32 outcomes are unsaved: the
/// start journal finds the limit full, the flush it tries cannot save them,
/// and the start is refused, before and after writes come back. At most 32
/// rows ever read `applying` (the reviewer saw 64).
#[tokio::test]
async fn a_failed_flush_never_lets_a_33rd_item_start() {
    let (db, bus) = setup().await;
    let plan_id = "p-r3-b5-flush";
    applying_plan(&db, plan_id, 40).await;
    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        format!("run-{plan_id}"),
        None,
    );
    callbacks.hold_auto_flush();
    callbacks.faults.commits.store(u32::MAX, std::sync::atomic::Ordering::SeqCst);
    for i in 0..32 {
        let id = format!("{plan_id}-item-{i}");
        assert_eq!(callbacks.on_item_start(&id).await, Ok(fs_executor::ItemStart::Started));
        callbacks
            .on_item_progress(ItemProgressEvent::terminal(id, "applying", "succeeded", None, None))
            .await;
    }
    let item_33 = format!("{plan_id}-item-32");
    assert_eq!(
        callbacks.on_item_start(&item_33).await,
        Ok(fs_executor::ItemStart::WindowFull),
        "the flush fails, so no slot frees while the 32 outcomes are unsaved"
    );
    // Writes come back. The failed flush left the run diverged, so the
    // timed flush that follows still frees no slot.
    callbacks.faults.commits.store(0, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(
        callbacks.on_item_start(&item_33).await,
        Ok(fs_executor::ItemStart::WindowFull),
        "a failed flush never lets the next window start"
    );
    assert_eq!(count_items_in(&db, plan_id, "applying").await, 32, "never 64");
    assert_eq!(item_state_and_reason(&db, &item_33).await.0, "pending", "item 33 never ran");
    active_runs().remove(plan_id);
}

/// B5 (99820a6e, ported): a timed flush whose write fails keeps its batch and
/// writes it again. No new item is claimed until the batch commits, so 32
/// unsaved outcomes is the ceiling even across a failed write.
#[tokio::test]
async fn a_failed_timed_flush_blocks_the_next_claim_window() {
    let (db, bus) = setup().await;
    let plan_id = "p-b5-failed-flush";
    applying_plan(&db, plan_id, 64).await;
    // The run `applying_plan` opened: item events now commit with the state.
    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        format!("run-{plan_id}"),
        None,
    );
    callbacks.hold_auto_flush();
    for i in 0..32 {
        let id = format!("{plan_id}-item-{i}");
        assert_eq!(callbacks.on_item_start(&id).await, Ok(fs_executor::ItemStart::Started));
        callbacks
            .on_item_progress(ItemProgressEvent::terminal(id, "pending", "succeeded", None, None))
            .await;
    }
    let next = format!("{plan_id}-item-32");
    test_fail::fail(plan_id, test_fail::Point::BatchFlush, 1);
    assert_eq!(
        callbacks.on_item_start(&next).await,
        Ok(fs_executor::ItemStart::Started),
        "the first write fails, the kept batch is written again, then the item is claimed"
    );
    assert_eq!(callbacks.buffered_len(), 0, "the kept batch committed");
    assert_eq!(count_items_in(&db, plan_id, "succeeded").await, 32, "the batch is durable");
    assert_eq!(count_items_in(&db, plan_id, "applying").await, 1, "only the new claim");
    active_runs().remove(plan_id);
}

/// B5 (99820a6e, ported): while the batch cannot be written, no new item is
/// claimed at all.
#[tokio::test]
async fn a_persistently_failing_flush_claims_no_second_window() {
    let (db, bus) = setup().await;
    let plan_id = "p-b5-no-second-window";
    applying_plan(&db, plan_id, 64).await;
    let callbacks =
        PlanApplyCallbacks::new(db.pool().clone(), bus, plan_id.to_owned(), "run-x".into(), None);
    callbacks.hold_auto_flush();
    for i in 0..32 {
        let id = format!("{plan_id}-item-{i}");
        assert_eq!(callbacks.on_item_start(&id).await, Ok(fs_executor::ItemStart::Started));
        callbacks
            .on_item_progress(ItemProgressEvent::terminal(id, "pending", "succeeded", None, None))
            .await;
    }
    test_fail::fail(plan_id, test_fail::Point::BatchFlush, 10);
    let next = format!("{plan_id}-item-32");
    assert_eq!(callbacks.on_item_start(&next).await, Ok(fs_executor::ItemStart::WindowFull));
    assert_eq!(
        callbacks.on_item_start(&next).await,
        Ok(fs_executor::ItemStart::WindowFull),
        "a second try finds the batch still unwritten"
    );
    assert_eq!(count_items_in(&db, plan_id, "applying").await, 32, "no new claim");
    assert_eq!(item_state_and_reason(&db, &next).await.0, "pending");
    active_runs().remove(plan_id);
}

/// Review 2119-3 #2 (B5): a Retry queued while the executor holds all 32
/// slots does not raise the count. The row stays `failed` until the executor
/// claims the retry, and that claim waits for a slot like any item.
#[tokio::test]
async fn queuing_a_retry_with_a_full_limit_claims_no_slot() {
    let (db, bus) = setup().await;
    let plan_id = "p-r3-b5-retry";
    applying_plan(&db, plan_id, 40).await;
    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        format!("run-{plan_id}"),
        None,
    );
    // Item 39 failed earlier in the run.
    let failed = format!("{plan_id}-item-39");
    callbacks.hold_auto_flush();
    assert_eq!(callbacks.on_item_start(&failed).await, Ok(fs_executor::ItemStart::Started));
    callbacks
        .on_item_progress(ItemProgressEvent::terminal(
            failed.clone(),
            "applying",
            "failed",
            Some(PlanItemFailure {
                code: FailureCode::PermissionDenied,
                message: "denied".into(),
                recoverable: true,
            }),
            None,
        ))
        .await;
    callbacks.flush().await.unwrap();
    // The executor parks inside a full limit: 32 unsaved outcomes.
    callbacks.faults.commits.store(u32::MAX, std::sync::atomic::Ordering::SeqCst);
    for i in 0..32 {
        let id = format!("{plan_id}-item-{i}");
        assert_eq!(callbacks.on_item_start(&id).await, Ok(fs_executor::ItemStart::Started));
    }

    retry_plan_item(db.pool(), plan_id, &failed).await.expect("the Retry is accepted");
    assert_eq!(count_items_in(&db, plan_id, "applying").await, 32, "queuing claimed no slot");
    assert_eq!(item_state_and_reason(&db, &failed).await.0, "failed");
    assert_eq!(
        callbacks.on_item_start(&failed).await,
        Ok(fs_executor::ItemStart::WindowFull),
        "the retry's own claim waits for a slot"
    );
    assert_eq!(count_items_in(&db, plan_id, "applying").await, 32);
    active_runs().remove(plan_id);
}

/// Review 2119-3 #3 (B4): A and B both read one failure. A queues, its
/// attempt runs and fails again; B, still holding the first failure, must
/// lose. A fresh Retry of the new failure wins.
#[tokio::test]
async fn a_delayed_retry_of_an_old_failure_loses_to_the_new_failure() {
    let (db, bus) = setup().await;
    let plan_id = "p-r3-b4";
    applying_plan(&db, plan_id, 1).await;
    let item = format!("{plan_id}-item-0");
    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        format!("run-{plan_id}"),
        None,
    );
    let fail_once = || {
        ItemProgressEvent::terminal(
            item.clone(),
            "applying",
            "failed",
            Some(PlanItemFailure {
                code: FailureCode::PermissionDenied,
                message: "denied".into(),
                recoverable: true,
            }),
            None,
        )
    };
    assert_eq!(callbacks.on_item_start(&item).await, Ok(fs_executor::ItemStart::Started));
    callbacks.on_item_progress(fail_once()).await;
    callbacks.flush().await.unwrap();
    let queue = active_runs().get(plan_id).unwrap().retry_queue.clone();

    let hold = HoldOwner::install_at(plan_id, HoldStage::RetryRead);
    let (pool_a, id_a) = (db.pool().clone(), item.clone());
    let a = tokio::spawn(async move { retry_plan_item(&pool_a, "p-r3-b4", &id_a).await });
    hold.wait_held().await;
    let (pool_b, id_b) = (db.pool().clone(), item.clone());
    let b = tokio::spawn(async move { retry_plan_item(&pool_b, "p-r3-b4", &id_b).await });
    hold.wait_held().await;

    hold.release();
    a.await.unwrap().expect("A queues the attempt");
    assert_eq!(queue.drain_all(), vec![item.clone()]);
    // The executor runs A's attempt; it fails again.
    assert_eq!(callbacks.on_item_start(&item).await, Ok(fs_executor::ItemStart::Started));
    callbacks.on_item_progress(fail_once()).await;
    callbacks.flush().await.unwrap();

    hold.release();
    let err = b.await.unwrap().expect_err("B observed the old failure");
    assert_eq!(err.code, ErrorCode::PlanInvalidState);
    assert!(queue.drain_all().is_empty(), "B queued nothing");
    drop(hold);
    retry_plan_item(db.pool(), plan_id, &item).await.expect("a Retry of the new failure wins");
    assert_eq!(queue.drain_all(), vec![item.clone()]);
    active_runs().remove(plan_id);
}

/// Review 2119-3 #4 (B6): a durably skipped item is never held for review.
/// With one start path there are no unreleased claims to audit: a crash
/// interrupts only the item that started, and the skipped item stays skipped.
#[tokio::test]
async fn a_skipped_item_is_not_held_for_review_after_a_crash() {
    let (db, bus) = setup().await;
    let plan_id = "p-r3-b6";
    applying_plan(&db, plan_id, 3).await;
    let skip_set = run_skip_set(plan_id);
    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        format!("run-{plan_id}"),
        None,
    );
    let (started, skipped) = (format!("{plan_id}-item-0"), format!("{plan_id}-item-1"));
    assert!(!skip_set.take_or_start(&started));
    assert_eq!(callbacks.on_item_start(&started).await, Ok(fs_executor::ItemStart::Started));
    skip_plan_item(db.pool(), plan_id, &skipped).await.expect("the Skip commits");
    assert_eq!(callbacks.on_item_start(&skipped).await, Ok(fs_executor::ItemStart::Skipped));
    active_runs().remove(plan_id);

    // Crash: boot recovery takes the plan.
    assert!(apply_repo::recover_crashed_plan(db.pool(), plan_id, "2026-12-11T00:00:00Z")
        .await
        .unwrap());
    assert_eq!(item_state_and_reason(&db, &skipped).await.0, "skipped");
    assert_ne!(item_state_and_reason(&db, &started).await.0, "applying");
    let held: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM plan_apply_events WHERE plan_id = ? AND item_id = ? \
         AND failure_code = ?",
    )
    .bind(plan_id)
    .bind(&skipped)
    .bind(apply_repo::INTERRUPTED_CODE)
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(held, 0, "the skipped item is not marked for review");
    let needs_review: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_log_entry WHERE reason_code = 'needs_review'",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(needs_review, 0, "no review record counts the skip as released work");
}

/// B6 (4db9ac49, ported): items 1..=31 already failed in an earlier pass;
/// item 0 pauses the run (stale source). Only item 0 was claimed, so no row
/// stays `applying`, 32 read `failed` and 8 `pending`. Resume runs exactly
/// those 8, each once, and the 32 stay failed.
#[tokio::test]
async fn an_executor_pause_over_unreleased_claims_is_a_recovery_pause() {
    let (db, bus) = setup().await;
    let plan_id = "p-b6-executor";
    let run_id = "run-b6-executor";
    insert_approved_plan_with_items(&db, plan_id, 40).await;
    apply_repo::cas_approved_to_applying(db.pool(), plan_id, run_id, "test-token", 40, 40)
        .await
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let root = Utf8Path::from_path(dir.path()).unwrap().to_path_buf();
    let src = root.join("file.fits");
    std::fs::write(&src, b"data").unwrap();
    // Only rows still `pending` become executor items, as `apply_plan` builds them.
    let items: Vec<ExecutorItem> = std::iter::once(0)
        .chain(32..40)
        .map(|i| ExecutorItem {
            id: format!("{plan_id}-item-{i}"),
            plan_id: plan_id.to_owned(),
            action: ExecutorItemAction::Move,
            source_path: Some(src.clone()),
            destination_path: Some(root.join(format!("dest-{i}.fits"))),
            library_root: None,
            destination_root: None,
            // No approved snapshot: the source reads stale and pauses the run.
            cas_snapshot: CasSnapshot { approved_mtime: None, approved_size_bytes: None },
            is_protected: false,
            requires_destructive_confirm: false,
            destructive_confirmed: false,
            current_state: "pending".to_owned(),
        })
        .collect();
    sqlx::query(
        "UPDATE plan_items SET item_state = 'failed', failure_reason = 'earlier' \
         WHERE plan_id = ? AND item_index BETWEEN 2 AND 32",
    )
    .bind(plan_id)
    .execute(db.pool())
    .await
    .unwrap();
    spawn_executor_run(apply::SpawnExecutorParams {
        pool: db.pool().clone(),
        bus: bus.clone(),
        plan_id: plan_id.to_owned(),
        run_id: run_id.to_owned(),
        executor_items: items,
        plan_origin: "cleanup".to_owned(),
        plan_project_id: None,
        cancel_token: CancellationToken::new(),
        skip_set: SkipSet::new(),
        retry_queue: RetryQueue::new(),
        run_guard: unshared_claim(plan_id),
        op_emitter: None,
    });

    for _ in 0..400 {
        let state = repo::get_plan(db.pool(), plan_id, false).await.unwrap().state;
        if state != "applying" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let (state, reason): (String, Option<String>) = sqlx::query_as(
        "SELECT p.state, r.pause_reason FROM plans p JOIN plan_apply_runs r ON r.plan_id = p.id \
         WHERE p.id = ?",
    )
    .bind(plan_id)
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!((state.as_str(), reason.as_deref()), ("paused", Some("item.stale")));
    assert_eq!(count_items_in(&db, plan_id, "applying").await, 0, "no claim is left applying");
    assert_eq!(count_items_in(&db, plan_id, "failed").await, 32, "31 earlier and the stale item");
    assert_eq!(count_items_in(&db, plan_id, "pending").await, 8, "the rest is left for resume");

    // Resume must run exactly those eight. Point their rows at real sources
    // under the temp dir (the executor items above carried absolute paths;
    // resume rebuilds them from the rows), then stamp their snapshots.
    let pending_ids: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM plan_items WHERE plan_id = ? AND item_state = 'pending' ORDER BY item_index",
    )
    .bind(plan_id)
    .fetch_all(db.pool())
    .await
    .unwrap();
    assert_eq!(pending_ids.len(), 8);
    for (n, id) in pending_ids.iter().enumerate() {
        let from = root.join(format!("resume-src-{n}.fits"));
        std::fs::write(&from, b"data").unwrap();
        sqlx::query(
            "UPDATE plan_items SET from_relative_path = ?, to_relative_path = ? WHERE id = ?",
        )
        .bind(from.as_str())
        .bind(root.join(format!("resume-dest-{n}.fits")).as_str())
        .bind(id)
        .execute(db.pool())
        .await
        .unwrap();
    }
    stamp_snapshots(&db, plan_id).await;
    let run = apply_repo::get_active_run(db.pool(), plan_id).await.unwrap().unwrap();
    resume_plan(db.pool(), &bus, plan_id, &run.id).await.expect("resume");
    for _ in 0..400 {
        let state = repo::get_plan(db.pool(), plan_id, false).await.unwrap().state;
        if state != "applying" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(count_items_in(&db, plan_id, "pending").await, 0, "resume ran the pending rows");
    assert_eq!(count_items_in(&db, plan_id, "applying").await, 0);
    assert_eq!(count_items_in(&db, plan_id, "succeeded").await, 8, "all eight succeeded");
    assert_eq!(count_items_in(&db, plan_id, "failed").await, 32, "the failed rows stay failed");
    for (n, id) in pending_ids.iter().enumerate() {
        let (state, reason) = item_state_and_reason(&db, id).await;
        assert_eq!((state.as_str(), reason), ("succeeded", None), "{id}");
        assert!(root.join(format!("resume-dest-{n}.fits")).exists(), "{id} moved");
        assert!(!root.join(format!("resume-src-{n}.fits")).exists(), "{id} source gone");
        let events = item_events(&db, id).await;
        assert_eq!(events.len(), 1, "{id}: one terminal event, {events:?}");
        assert_eq!(events[0].1, "succeeded");
    }
}

// ── G-RUNSTATE-TRUTH: a reported lifecycle state is a written one ────────────

/// `pause_run`'s last argument is `items_pending`. It received the settled sum
/// (succeeded + failed + skipped + cancelled), so a pause recorded the count of
/// items that had finished as the count still to run.
#[tokio::test]
async fn a_pause_records_the_items_still_to_run_not_the_settled_ones() {
    let (db, bus) = setup().await;
    insert_approved_plan_with_items(&db, "p-pause-count", 3).await;
    apply_repo::cas_approved_to_applying(
        db.pool(),
        "p-pause-count",
        "run-pause-count",
        "test-token",
        3,
        3,
    )
    .await
    .unwrap();
    {
        let mut conn = db.pool().acquire().await.unwrap();
        apply_repo::batch_flush_item_states(
            &mut conn,
            "p-pause-count",
            &[apply_repo::BatchItemState {
                item_id: "p-pause-count-item-0",
                new_state: "succeeded",
                failure_reason: None,
                is_stale: false,
            }],
            1,
            0,
            0,
        )
        .await
        .unwrap();
    }

    terminal::handle_paused(
        db.pool(),
        &bus,
        "p-pause-count",
        "run-pause-count",
        "item.stale",
        None,
        unshared_claim("p-pause-count"),
    )
    .await;

    let pending: i64 = sqlx::query_scalar("SELECT items_pending FROM plan_apply_runs WHERE id = ?")
        .bind("run-pause-count")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(pending, 2, "1 of 3 items settled, so 2 remain pending");

    let state: String = sqlx::query_scalar("SELECT state FROM plans WHERE id = ?")
        .bind("p-pause-count")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(state, "paused");
}

/// A pause whose write fails leaves the plan `applying` for boot recovery, so
/// the long-op stream carries the failure rather than a pause the row denies.
#[tokio::test]
async fn a_pause_that_cannot_be_written_is_not_reported_as_paused() {
    use std::sync::Mutex;

    let (db, bus) = setup().await;
    insert_approved_plan_with_items(&db, "p-pause-fail", 1).await;
    apply_repo::cas_approved_to_applying(
        db.pool(),
        "p-pause-fail",
        "run-pause-fail",
        "test-token",
        1,
        1,
    )
    .await
    .unwrap();
    sqlx::query("DROP TABLE plan_apply_runs").execute(db.pool()).await.unwrap();

    let captured: Arc<Mutex<Vec<OperationEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let sink_store = captured.clone();
    let sink: OperationEventSink = Arc::new(move |event: OperationEvent| {
        sink_store.lock().unwrap().push(event);
    });
    let emitter = OpEventEmitter::new(OperationId("run-pause-fail".to_owned()), sink);

    terminal::handle_paused(
        db.pool(),
        &bus,
        "p-pause-fail",
        "run-pause-fail",
        "disk.full",
        Some(&emitter),
        unshared_claim("p-pause-fail"),
    )
    .await;

    let events = captured.lock().unwrap().clone();
    assert_eq!(events.len(), 1, "exactly one long-op event for a failed pause");
    assert_eq!(events[0].event_type, OperationEventType::Failed);

    let state: String = sqlx::query_scalar("SELECT state FROM plans WHERE id = ?")
        .bind("p-pause-fail")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(state, "applying", "the plan is left for the boot sweep to classify");
}

/// Cancelling a paused plan whose item write fails is refused. The plan stays
/// `paused` with its items `pending` instead of reporting a cancellation the
/// items contradict.
#[tokio::test]
async fn a_paused_cancel_whose_item_write_fails_is_refused() {
    let (db, bus) = setup().await;
    insert_approved_plan_with_items(&db, "p-cancel-refuse", 2).await;
    apply_repo::cas_approved_to_applying(
        db.pool(),
        "p-cancel-refuse",
        "run-cancel-refuse",
        "test-token",
        2,
        2,
    )
    .await
    .unwrap();
    apply_repo::pause_run_with_counts(
        db.pool(),
        "p-cancel-refuse",
        "run-cancel-refuse",
        "disk.full",
        0,
        0,
        0,
        0,
        2,
    )
    .await
    .unwrap();
    sqlx::query(
        "CREATE TRIGGER block_item_cancel BEFORE UPDATE OF item_state ON plan_items \
         WHEN NEW.item_state = 'cancelled' BEGIN SELECT RAISE(ABORT, 'write refused'); END",
    )
    .execute(db.pool())
    .await
    .unwrap();

    let err = cancel_plan(db.pool(), &bus, "p-cancel-refuse").await.unwrap_err();
    assert_eq!(err.code, ErrorCode::InternalDatabase);

    let state: String = sqlx::query_scalar("SELECT state FROM plans WHERE id = ?")
        .bind("p-cancel-refuse")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(state, "paused", "a refused cancel leaves the plan cancellable again");

    let pending = apply_repo::list_pending_items(db.pool(), "p-cancel-refuse").await.unwrap();
    assert_eq!(pending.len(), 2, "both items are still pending");
}

/// The user's skip is committed before the item stops being eligible to run, so
/// a pause or crash cannot put a deliberately skipped item back on the forward
/// pass (`resume_plan` re-reads `pending`/`failed` rows only).
#[tokio::test]
async fn a_skip_is_persisted_before_the_item_is_bypassed() {
    let (db, _bus) = setup().await;
    insert_approved_plan_with_items(&db, "p-skip-persist", 2).await;
    plans_repo::update_plan_state(db.pool(), "p-skip-persist", "applying").await.unwrap();
    register_fake_active_run("p-skip-persist");

    let resp = skip_plan_item(db.pool(), "p-skip-persist", "p-skip-persist-item-0").await.unwrap();
    assert_eq!(resp.new_state, "skipped");

    let state: String = sqlx::query_scalar("SELECT item_state FROM plan_items WHERE id = ?")
        .bind("p-skip-persist-item-0")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(state, "skipped", "the reported state is the stored state");

    let pending = apply_repo::list_pending_items(db.pool(), "p-skip-persist").await.unwrap();
    assert_eq!(pending, vec!["p-skip-persist-item-1".to_owned()]);

    active_runs().remove("p-skip-persist");
}

/// A skip whose write fails is refused with the item left `pending`, rather
/// than answered `skipped` from an in-memory set the next resume discards.
#[tokio::test]
async fn a_skip_that_cannot_be_written_is_refused() {
    let (db, _bus) = setup().await;
    insert_approved_plan_with_items(&db, "p-skip-refuse", 1).await;
    plans_repo::update_plan_state(db.pool(), "p-skip-refuse", "applying").await.unwrap();
    register_fake_active_run("p-skip-refuse");
    sqlx::query(
        "CREATE TRIGGER block_item_skip BEFORE UPDATE OF item_state ON plan_items \
         WHEN NEW.item_state = 'skipped' BEGIN SELECT RAISE(ABORT, 'write refused'); END",
    )
    .execute(db.pool())
    .await
    .unwrap();

    let err = skip_plan_item(db.pool(), "p-skip-refuse", "p-skip-refuse-item-0").await.unwrap_err();
    assert_eq!(err.code, ErrorCode::InternalDatabase);

    let state: String = sqlx::query_scalar("SELECT item_state FROM plan_items WHERE id = ?")
        .bind("p-skip-refuse-item-0")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(state, "pending", "a refused skip leaves the item eligible to run");

    active_runs().remove("p-skip-refuse");
}

/// A cancelled run whose terminal write fails is not announced as cancelled:
/// finding .5.17 on the live-executor branch, where `handle_cancelled` performs
/// the write (review FIX 1).
#[tokio::test]
async fn a_cancelled_run_whose_terminal_write_fails_is_not_reported_as_cancelled() {
    use std::sync::Mutex;

    let (db, bus) = setup().await;
    insert_approved_plan_with_items(&db, "p-cancel-write", 1).await;
    apply_repo::cas_approved_to_applying(
        db.pool(),
        "p-cancel-write",
        "run-cancel-write",
        "test-token",
        1,
        1,
    )
    .await
    .unwrap();
    sqlx::query("DROP TABLE plan_apply_runs").execute(db.pool()).await.unwrap();

    let captured: Arc<Mutex<Vec<OperationEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let sink_store = captured.clone();
    let sink: OperationEventSink = Arc::new(move |event: OperationEvent| {
        sink_store.lock().unwrap().push(event);
    });
    let emitter = OpEventEmitter::new(OperationId("run-cancel-write".to_owned()), sink);

    terminal::handle_cancelled(
        db.pool(),
        &bus,
        "p-cancel-write",
        "run-cancel-write",
        Some(&emitter),
        unshared_claim("p-cancel-write"),
    )
    .await;

    let events = captured.lock().unwrap().clone();
    assert_eq!(events.len(), 1, "exactly one long-op event for a failed terminal write");
    assert_eq!(events[0].event_type, OperationEventType::Failed);

    let state: String = sqlx::query_scalar("SELECT state FROM plans WHERE id = ?")
        .bind("p-cancel-write")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(state, "applying", "the plan is left for the boot sweep to classify");
}

/// The same gate on the completed path: a terminal state the plan row denies is
/// reported as a failure, not as the terminal the run computed.
#[tokio::test]
async fn a_completed_run_whose_terminal_write_fails_is_not_reported_as_terminal() {
    use std::sync::Mutex;

    let (db, bus) = setup().await;
    insert_approved_plan_with_items(&db, "p-complete-write", 1).await;
    apply_repo::cas_approved_to_applying(
        db.pool(),
        "p-complete-write",
        "run-complete-write",
        "test-token",
        1,
        1,
    )
    .await
    .unwrap();
    // The item is flushed succeeded so the computed terminal is `applied`. An
    // all-zero counter set computes `failed`, which the emitter reports as a
    // Failed event of its own accord.
    {
        let mut conn = db.pool().acquire().await.unwrap();
        apply_repo::batch_flush_item_states(
            &mut conn,
            "p-complete-write",
            &[apply_repo::BatchItemState {
                item_id: "p-complete-write-item-0",
                new_state: "succeeded",
                failure_reason: None,
                is_stale: false,
            }],
            1,
            0,
            0,
        )
        .await
        .unwrap();
    }
    sqlx::query("DROP TABLE plan_apply_runs").execute(db.pool()).await.unwrap();

    let captured: Arc<Mutex<Vec<OperationEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let sink_store = captured.clone();
    let sink: OperationEventSink = Arc::new(move |event: OperationEvent| {
        sink_store.lock().unwrap().push(event);
    });
    let emitter = OpEventEmitter::new(OperationId("run-complete-write".to_owned()), sink);

    terminal::handle_completed(
        db.pool(),
        &bus,
        "p-complete-write",
        "run-complete-write",
        "cleanup",
        None,
        Some(&emitter),
        TerminalCounts { succeeded: 1, ..TerminalCounts::default() },
        unshared_claim("p-complete-write"),
    )
    .await;

    let events = captured.lock().unwrap().clone();
    assert_eq!(events.len(), 1, "exactly one long-op event for a failed terminal write");
    assert_eq!(events[0].event_type, OperationEventType::Failed);

    let state: String = sqlx::query_scalar("SELECT state FROM plans WHERE id = ?")
        .bind("p-complete-write")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(state, "applying");
}

/// Records the fields of every `ERROR` event emitted while it is the default
/// subscriber, each field rendered as text.
struct ErrorFieldCapture(Arc<std::sync::Mutex<Vec<HashMap<String, String>>>>);

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for ErrorFieldCapture {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        struct Fields<'a>(&'a mut HashMap<String, String>);
        impl tracing::field::Visit for Fields<'_> {
            fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
                self.0.insert(field.name().to_owned(), value.to_owned());
            }
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                self.0.insert(field.name().to_owned(), format!("{value:?}"));
            }
        }

        if *event.metadata().level() != tracing::Level::ERROR {
            return;
        }
        let mut fields = HashMap::new();
        event.record(&mut Fields(&mut fields));
        self.0.lock().unwrap().push(fields);
    }
}

/// The `(prior_state, new_state)` of every captured error that names this plan
/// and run, in emission order.
fn logged_transitions(
    errors: &std::sync::Mutex<Vec<HashMap<String, String>>>,
    plan_id: &str,
    run_id: &str,
) -> Vec<(String, String)> {
    errors
        .lock()
        .unwrap()
        .iter()
        .filter(|f| {
            f.get("plan_id").map(String::as_str) == Some(plan_id)
                && f.get("run_id").map(String::as_str) == Some(run_id)
        })
        .filter_map(|f| Some((f.get("prior_state")?.clone(), f.get("new_state")?.clone())))
        .collect()
}

/// Reject every plan-level `plan_apply_events` insert, leaving item rows alone.
async fn reject_plan_level_audit_rows(db: &Database) {
    sqlx::query(
        "CREATE TRIGGER reject_plan_level_rows BEFORE INSERT ON plan_apply_events \
         WHEN NEW.item_id IS NULL BEGIN SELECT RAISE(ABORT, 'audit writer unavailable'); END",
    )
    .execute(db.pool())
    .await
    .unwrap();
}

/// astro-plan-fjhq6: a plan-level audit row that cannot be written is logged
/// with its plan, run and transition, and the apply still reaches its terminal
/// state. The row is Tier 2 and may lag or be lost (constitution §II, §V), but
/// not without trace.
#[tokio::test]
async fn a_lost_plan_level_audit_row_is_logged_and_the_apply_still_finishes() {
    use tracing_subscriber::layer::SubscriberExt as _;

    let (db, bus) = setup().await;
    let plan_id = "p-audit-lost";
    insert_approved_plan_with_items(&db, plan_id, 1).await;
    reject_plan_level_audit_rows(&db).await;

    // The current-thread test runtime runs the spawned executor on this
    // thread, so the thread-local subscriber sees its events too.
    let errors = Arc::new(std::sync::Mutex::new(Vec::new()));
    let _subscriber = tracing::subscriber::set_default(
        tracing_subscriber::registry().with(ErrorFieldCapture(errors.clone())),
    );

    let (sink, mut received) = channel_sink();
    let resp = apply_plan(db.pool(), &bus, plan_id, "test-token", Some(sink))
        .await
        .expect("a lost audit row must not fail the apply");
    recv_until_terminal(&mut received).await;

    let plan = repo::get_plan(db.pool(), plan_id, false).await.unwrap();
    assert_ne!(plan.state, "applying", "the run reached its terminal state");
    assert_eq!(
        logged_transitions(&errors, plan_id, &resp.run_id),
        vec![("approved".to_owned(), "applying".to_owned()), ("applying".to_owned(), plan.state)],
    );
}

/// astro-plan-fjhq6 on the paused-cancel path: the user's cancel stands when its
/// `paused -> cancelled` row cannot be written, and the loss is logged.
#[tokio::test]
async fn a_paused_cancel_whose_audit_row_is_lost_is_logged_and_still_cancels() {
    use tracing_subscriber::layer::SubscriberExt as _;

    let (db, bus) = setup().await;
    let plan_id = "p-cancel-audit-lost";
    insert_approved_plan_with_items(&db, plan_id, 1).await;
    apply_repo::cas_approved_to_applying(db.pool(), plan_id, "run-cancel-lost", "test-token", 1, 1)
        .await
        .unwrap();
    apply_repo::pause_run_with_counts(
        db.pool(),
        plan_id,
        "run-cancel-lost",
        "disk.full",
        0,
        0,
        0,
        0,
        1,
    )
    .await
    .unwrap();
    reject_plan_level_audit_rows(&db).await;

    let errors = Arc::new(std::sync::Mutex::new(Vec::new()));
    let _subscriber = tracing::subscriber::set_default(
        tracing_subscriber::registry().with(ErrorFieldCapture(errors.clone())),
    );

    cancel_plan(db.pool(), &bus, plan_id)
        .await
        .expect("a lost audit row must not refuse the cancel");

    let plan = repo::get_plan(db.pool(), plan_id, false).await.unwrap();
    assert_eq!(plan.state, "cancelled");
    assert_eq!(
        logged_transitions(&errors, plan_id, "run-cancel-lost"),
        vec![("paused".to_owned(), "cancelled".to_owned())],
    );
}

/// The pause record counts the item rows still `pending`, so a skip the run
/// never reached cannot inflate it through the lagging plan counter
/// (astro-plan-ajy4v).
#[tokio::test]
async fn a_pause_after_a_skip_counts_the_rows_not_the_lagging_plan_counter() {
    let (db, bus) = setup().await;
    insert_approved_plan_with_items(&db, "p-pause-skip", 3).await;
    apply_repo::cas_approved_to_applying(
        db.pool(),
        "p-pause-skip",
        "run-pause-skip",
        "test-token",
        3,
        3,
    )
    .await
    .unwrap();
    register_fake_active_run("p-pause-skip");
    skip_plan_item(db.pool(), "p-pause-skip", "p-pause-skip-item-0").await.unwrap();

    let counter: i64 = sqlx::query_scalar("SELECT items_pending FROM plans WHERE id = ?")
        .bind("p-pause-skip")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(counter, 2, "the Skip takes the item off the plan counter at once");
    assert_eq!(plan_counters(&db, "p-pause-skip").await, (0, 0, 1, 2), "counters follow the rows");

    terminal::handle_paused(
        db.pool(),
        &bus,
        "p-pause-skip",
        "run-pause-skip",
        "disk.full",
        None,
        unshared_claim("p-pause-skip"),
    )
    .await;

    let pending: i64 = sqlx::query_scalar("SELECT items_pending FROM plan_apply_runs WHERE id = ?")
        .bind("run-pause-skip")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(pending, 2, "the skipped item is not part of the work still to run");
    assert_eq!(plan_counters(&db, "p-pause-skip").await, (0, 0, 1, 2), "after the pause");

    active_runs().remove("p-pause-skip");
}

// ── astro-plan-krqge: prepared lifecycle closure ─────────────────────────────

/// Review 2119-12: a terminal plan state is final. A pause that reaches its
/// write after Cancel has committed must change nothing: the plan and run stay
/// `cancelled` and the run keeps Cancel's counts.
#[tokio::test]
async fn a_late_pause_after_cancel_leaves_the_plan_cancelled() {
    let (db, bus) = setup().await;
    let plan_id = "p-late-pause";
    let run_id = "run-late-pause";
    insert_approved_plan_with_items(&db, plan_id, 3).await;
    apply_repo::cas_approved_to_applying(db.pool(), plan_id, run_id, "test-token", 3, 3)
        .await
        .unwrap();
    apply_repo::pause_run_with_counts(db.pool(), plan_id, run_id, "item.stale", 0, 0, 0, 0, 3)
        .await
        .unwrap();

    cancel_plan(db.pool(), &bus, plan_id).await.expect("cancel succeeds");

    // The resumed executor's pause lands after Cancel committed.
    terminal::handle_paused(
        db.pool(),
        &bus,
        plan_id,
        run_id,
        "item.stale",
        None,
        unshared_claim(plan_id),
    )
    .await;

    let plan = repo::get_plan(db.pool(), plan_id, false).await.unwrap();
    assert_eq!(plan.state, "cancelled", "a terminal plan state is final");
    let run: (Option<String>, i64, i64) = sqlx::query_as(
        "SELECT terminal_state, items_cancelled, items_pending FROM plan_apply_runs WHERE id = ?",
    )
    .bind(run_id)
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(run, (Some("cancelled".to_owned()), plan.items_cancelled, 0));
    assert_eq!(plan.items_cancelled, 3);
}

// ── astro-plan-krqge: prepared lifecycle closure ─────────────────────────────

async fn insert_ready_project(db: &Database, project_id: &str) {
    use persistence_plans::repositories::projects as projects_repo;

    projects_repo::insert_project(
        db.pool(),
        &projects_repo::InsertProject {
            id: project_id,
            name: "JV Archive Prepared",
            tool: "PixInsight",
            lifecycle: "ready",
            path: "projects/JV_Archive_Prepared",
            notes: None,
            canonical_target_id: None,
            is_mosaic: false,
        },
    )
    .await
    .unwrap();
}

/// A clean `prepared_view_generation` apply closes the requires-plan gate on
/// `ready → prepared`: `apply_transition` refuses that edge unconditionally, so
/// without this closure the project can never leave `ready` and stays unlinked.
#[tokio::test]
async fn completed_view_generation_apply_prepares_the_project() {
    use persistence_plans::repositories::projects as projects_repo;

    let (db, bus) = setup().await;
    let plan_id = "p-krqge-prepared";
    let run_id = "run-krqge-prepared";
    let project_id = Uuid::new_v4().to_string();
    insert_ready_project(&db, &project_id).await;
    insert_approved_plan_with_items(&db, plan_id, 1).await;
    apply_repo::cas_approved_to_applying(db.pool(), plan_id, run_id, "test-token", 1, 1)
        .await
        .unwrap();
    sqlx::query("UPDATE plan_items SET item_state = 'succeeded' WHERE plan_id = ?")
        .bind(plan_id)
        .execute(db.pool())
        .await
        .unwrap();
    // The terminal state is derived from the plan row's cumulative counters
    // (`cumulative_counts`), not from item states.
    sqlx::query("UPDATE plans SET items_applied = 1, items_failed = 0 WHERE id = ?")
        .bind(plan_id)
        .execute(db.pool())
        .await
        .unwrap();

    terminal::handle_completed(
        db.pool(),
        &bus,
        plan_id,
        run_id,
        "prepared_view_generation",
        Some(&project_id),
        None,
        TerminalCounts { succeeded: 1, failed: 0, skipped: 0, cancelled: 0 },
        unshared_claim(plan_id),
    )
    .await;

    let project = projects_repo::get_project(db.pool(), &project_id).await.unwrap();
    assert_eq!(
        project.lifecycle, "prepared",
        "applying the source-view plan must drive the project to prepared"
    );

    let entries = list_audit_entries(
        db.pool(),
        &AuditLogFilter { entity_id: Some(project_id.clone()), ..AuditLogFilter::default() },
    )
    .await
    .unwrap();
    assert!(
        entries.iter().any(|e| e.trigger == "sourceview.plan.applied"),
        "the lifecycle closure must leave a durable audit record: {entries:?}"
    );
}

/// A `partially_applied` terminal leaves the lifecycle alone — only a clean
/// apply materialises every planned link (mirrors the archive closure, which
/// runs on `applied` only).
#[tokio::test]
async fn partially_applied_view_generation_leaves_lifecycle_ready() {
    use persistence_plans::repositories::projects as projects_repo;

    let (db, bus) = setup().await;
    let plan_id = "p-krqge-partial";
    let run_id = "run-krqge-partial";
    let project_id = Uuid::new_v4().to_string();
    insert_ready_project(&db, &project_id).await;
    insert_approved_plan_with_items(&db, plan_id, 2).await;
    apply_repo::cas_approved_to_applying(db.pool(), plan_id, run_id, "test-token", 2, 2)
        .await
        .unwrap();
    sqlx::query("UPDATE plan_items SET item_state = 'succeeded' WHERE id = ?")
        .bind(format!("{plan_id}-item-0"))
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::query("UPDATE plan_items SET item_state = 'failed' WHERE id = ?")
        .bind(format!("{plan_id}-item-1"))
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::query("UPDATE plans SET items_applied = 1, items_failed = 1 WHERE id = ?")
        .bind(plan_id)
        .execute(db.pool())
        .await
        .unwrap();

    terminal::handle_completed(
        db.pool(),
        &bus,
        plan_id,
        run_id,
        "prepared_view_generation",
        Some(&project_id),
        None,
        TerminalCounts { succeeded: 1, failed: 1, skipped: 0, cancelled: 0 },
        unshared_claim(plan_id),
    )
    .await;

    let project = projects_repo::get_project(db.pool(), &project_id).await.unwrap();
    assert_eq!(
        project.lifecycle, "ready",
        "a partial apply must not claim the project is prepared"
    );
}

// ── FR-007: rollback audit rows survive flush DB failures ────────────────────

/// Callbacks for a one-item applying plan, with that item's failed rollback
/// buffered and not yet flushed.
async fn buffered_failed_rollback(
    db: &Database,
    bus: EventBus,
    plan_id: &str,
) -> PlanApplyCallbacks {
    let run_id = format!("run-{plan_id}");
    insert_approved_plan_with_items(db, plan_id, 1).await;
    apply_repo::cas_approved_to_applying(db.pool(), plan_id, &run_id, "test-token", 1, 1)
        .await
        .unwrap();
    let callbacks =
        PlanApplyCallbacks::new(db.pool().clone(), bus, plan_id.to_owned(), run_id, None);
    callbacks.hold_auto_flush();
    callbacks
        .on_item_progress(ItemProgressEvent {
            item_id: format!("{plan_id}-item-0"),
            prior_state: "applying".to_owned(),
            new_state: "failed".to_owned(),
            at: Timestamp::now_iso(),
            failure: Some(PlanItemFailure::with_code(
                FailureCode::CopySucceededDeleteFailedRollbackFailed,
                "source delete failed; rollback delete failed",
            )),
            rollback_attempted: true,
            rollback_outcome: RollbackOutcome::Failed,
            rollback_message: Some("rollback delete failed".to_owned()),
            audit_reason: None,
        })
        .await;
    callbacks
}

/// Every audit trigger for this plan, in insertion order.
async fn audit_triggers_in_order(db: &Database, plan_id: &str) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT trigger FROM audit_log_entry \
         WHERE json_extract(payload, '$.planId') = ? ORDER BY rowid",
    )
    .bind(plan_id)
    .fetch_all(db.pool())
    .await
    .unwrap()
}

async fn item_state(db: &Database, plan_id: &str) -> String {
    sqlx::query_scalar("SELECT item_state FROM plan_items WHERE plan_id = ?")
        .bind(plan_id)
        .fetch_one(db.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn commit_retry_writes_the_item_failure_then_its_rollback() {
    let (db, bus) = setup().await;
    let plan_id = "p-flush-commit-retry";
    let callbacks = buffered_failed_rollback(&db, bus, plan_id).await;
    callbacks.faults.commits.store(1, std::sync::atomic::Ordering::SeqCst);

    callbacks.flush().await.expect("the flush commits");

    assert_eq!(
        audit_triggers_in_order(&db, plan_id).await,
        ["plan_item.failed", "plan_item.rollback"],
        "the retry replays both audit rows, item first"
    );
    assert_eq!(item_state(&db, plan_id).await, "failed");
}

#[tokio::test]
async fn a_failed_rollback_audit_insert_aborts_and_the_retry_writes_both_rows() {
    let (db, bus) = setup().await;
    let plan_id = "p-flush-audit-retry";
    let callbacks = buffered_failed_rollback(&db, bus, plan_id).await;
    callbacks.faults.rollback_audit_inserts.store(1, std::sync::atomic::Ordering::SeqCst);

    callbacks.flush().await.expect("the flush commits");

    assert_eq!(
        audit_triggers_in_order(&db, plan_id).await,
        ["plan_item.failed", "plan_item.rollback"],
        "a lost rollback row must not commit; the retry writes the whole trail"
    );
    assert_eq!(item_state(&db, plan_id).await, "failed");
}

#[tokio::test]
async fn a_rollback_audit_insert_that_fails_twice_commits_nothing_and_records_divergence() {
    let (db, bus) = setup().await;
    let plan_id = "p-flush-audit-twice";
    let callbacks = buffered_failed_rollback(&db, bus, plan_id).await;
    callbacks.faults.rollback_audit_inserts.store(2, std::sync::atomic::Ordering::SeqCst);

    assert!(callbacks.flush().await.is_err(), "a double failure reports divergence");

    assert_eq!(
        audit_triggers_in_order(&db, plan_id).await,
        ["plan_item.persist_divergence"],
        "no partial trail commits; the item is marked for review"
    );
    assert_ne!(item_state(&db, plan_id).await, "failed", "the item state must not commit");
}

// ── GF-15: a flush that fails twice never finalizes the plan ─────────────────

/// A two-item applying `prepared_view_generation` plan: item 0 succeeded and
/// is flushed; item 1's failed rollback is buffered. Returns the callbacks.
async fn one_saved_success_then_failed_rollback(
    db: &Database,
    bus: EventBus,
    plan_id: &str,
    project_id: &str,
) -> PlanApplyCallbacks {
    let run_id = format!("run-{plan_id}");
    insert_ready_project(db, project_id).await;
    insert_approved_plan_with_items(db, plan_id, 2).await;
    apply_repo::cas_approved_to_applying(db.pool(), plan_id, &run_id, "test-token", 2, 2)
        .await
        .unwrap();
    let callbacks =
        PlanApplyCallbacks::new(db.pool().clone(), bus, plan_id.to_owned(), run_id, None);
    callbacks.hold_auto_flush();
    callbacks
        .on_item_progress(ItemProgressEvent {
            item_id: format!("{plan_id}-item-0"),
            prior_state: "applying".to_owned(),
            new_state: "succeeded".to_owned(),
            at: Timestamp::now_iso(),
            failure: None,
            rollback_attempted: false,
            rollback_outcome: RollbackOutcome::NotApplicable,
            rollback_message: None,
            audit_reason: None,
        })
        .await;
    callbacks.flush().await.expect("the first flush commits");
    callbacks
        .on_item_progress(ItemProgressEvent {
            item_id: format!("{plan_id}-item-1"),
            prior_state: "applying".to_owned(),
            new_state: "failed".to_owned(),
            at: Timestamp::now_iso(),
            failure: Some(PlanItemFailure::with_code(
                FailureCode::CopySucceededDeleteFailedRollbackFailed,
                "source delete failed; rollback delete failed",
            )),
            rollback_attempted: true,
            rollback_outcome: RollbackOutcome::Failed,
            rollback_message: Some("rollback delete failed".to_owned()),
            audit_reason: None,
        })
        .await;
    callbacks.faults.rollback_audit_inserts.store(2, std::sync::atomic::Ordering::SeqCst);
    callbacks
}

async fn assert_left_for_recovery(db: &Database, plan_id: &str, project_id: &str) {
    use persistence_plans::repositories::projects as projects_repo;

    let plan = repo::get_plan(db.pool(), plan_id, false).await.unwrap();
    assert_eq!(plan.state, "applying", "a diverged run must not publish a terminal state");
    assert!(
        apply_repo::list_applying_plan_ids(db.pool()).await.unwrap().contains(&plan_id.to_owned()),
        "boot recovery must find the plan"
    );
    let project = projects_repo::get_project(db.pool(), project_id).await.unwrap();
    assert_eq!(project.lifecycle, "ready", "clean-run finalizers must not run");
}

#[tokio::test]
async fn a_double_flush_failure_leaves_the_plan_applying_for_recovery() {
    let (db, bus) = setup().await;
    let plan_id = "p-gf15-diverged";
    let project_id = Uuid::new_v4().to_string();
    let callbacks = one_saved_success_then_failed_rollback(&db, bus, plan_id, &project_id).await;

    apply::finish_run(
        &callbacks,
        ApplyOutcome::Completed(TerminalCounts {
            succeeded: 1,
            failed: 1,
            skipped: 0,
            cancelled: 0,
        }),
        &RetryQueue::new(),
        "prepared_view_generation",
        Some(&project_id),
        unshared_claim(plan_id),
    )
    .await;

    assert_left_for_recovery(&db, plan_id, &project_id).await;
    assert!(
        audit_triggers_in_order(&db, plan_id)
            .await
            .contains(&"plan_item.persist_divergence".to_owned()),
        "the divergence marker is saved"
    );

    // The unsaved item never journaled a start here, so only the marker
    // tells the boot sweep the plan needs review.
    let recovered = sweep_crashed_applying_plans(db.pool()).await.unwrap();
    assert!(recovered.contains(&plan_id.to_owned()), "boot recovery claims the plan");
    let report = reconcile_crashed_plans(db.pool(), &recovered).await.unwrap();
    assert!(report.needs_user_review(), "a divergence marker needs review: {report:?}");
    assert!(report.ambiguous_plan_ids.contains(&plan_id.to_owned()));
}

#[tokio::test]
async fn a_lost_divergence_marker_still_leaves_the_plan_applying() {
    let (db, bus) = setup().await;
    let plan_id = "p-gf15-marker-lost";
    let project_id = Uuid::new_v4().to_string();
    let callbacks = one_saved_success_then_failed_rollback(&db, bus, plan_id, &project_id).await;
    callbacks.faults.divergence_inserts.store(1, std::sync::atomic::Ordering::SeqCst);

    apply::finish_run(
        &callbacks,
        ApplyOutcome::Completed(TerminalCounts {
            succeeded: 1,
            failed: 1,
            skipped: 0,
            cancelled: 0,
        }),
        &RetryQueue::new(),
        "prepared_view_generation",
        Some(&project_id),
        unshared_claim(plan_id),
    )
    .await;

    assert_left_for_recovery(&db, plan_id, &project_id).await;
    assert!(
        !audit_triggers_in_order(&db, plan_id)
            .await
            .contains(&"plan_item.persist_divergence".to_owned()),
        "the injected marker failure took effect"
    );
}

#[tokio::test]
async fn a_divergence_in_an_auto_flush_is_returned_by_the_final_flush() {
    let (db, bus) = setup().await;
    let plan_id = "p-gf15-sticky";
    let project_id = Uuid::new_v4().to_string();
    let callbacks = one_saved_success_then_failed_rollback(&db, bus, plan_id, &project_id).await;

    assert!(callbacks.flush().await.is_err(), "the failing flush reports divergence");
    assert_eq!(callbacks.buffered_len(), 0);
    assert!(callbacks.flush().await.is_err(), "a later, empty flush still reports it");
}

// ── GF-15: an item whose outcome was lost is not run again by resume ─────────

/// What the original move's rollback left on disk before its outcome was lost.
#[derive(Clone, Copy, Debug)]
enum RollbackLeft {
    /// The rollback removed the copy: only the source remains.
    SourceOnly,
    /// The rollback failed: source and copy both remain.
    Both,
}

/// The run: a journaled move whose rollback left `left` on disk, and whose
/// outcome flush fails twice. Returns `(plan_id, run_id, item_id, src, dst)`.
async fn lose_a_rollback_outcome(
    db: &Database,
    bus: &EventBus,
    dir: &std::path::Path,
    left: RollbackLeft,
) -> (String, String, String, std::path::PathBuf, std::path::PathBuf) {
    let plan_id = Uuid::new_v4().to_string();
    let prefix = dir.join(&plan_id);
    insert_approved_plan_with_items_at(db, &plan_id, prefix.to_str().unwrap(), 1).await;
    let item_id = format!("{plan_id}-item-0");
    let src = prefix.join("raw/file-0.fits");
    let dst = prefix.join("archive/file-0.fits");
    std::fs::create_dir_all(src.parent().unwrap()).unwrap();
    std::fs::write(&src, b"source").unwrap();
    stamp_snapshots(db, &plan_id).await;
    let run_id = new_id();
    apply_repo::cas_approved_to_applying(db.pool(), &plan_id, &run_id, "test-token", 1, 1)
        .await
        .unwrap();

    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus.clone(),
        plan_id.clone(),
        run_id.clone(),
        None,
    );
    callbacks.hold_auto_flush();
    callbacks.on_item_start(&item_id).await.expect("the start journal commits");
    // The move copied, failed to delete the source, and rolled back.
    let (code, rollback_outcome) = match left {
        RollbackLeft::SourceOnly => {
            (FailureCode::CopySucceededDeleteFailed, RollbackOutcome::Succeeded)
        }
        RollbackLeft::Both => {
            std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
            std::fs::write(&dst, b"copy").unwrap();
            (FailureCode::CopySucceededDeleteFailedRollbackFailed, RollbackOutcome::Failed)
        }
    };
    callbacks
        .on_item_progress(ItemProgressEvent {
            item_id: item_id.clone(),
            prior_state: "applying".to_owned(),
            new_state: "failed".to_owned(),
            at: Timestamp::now_iso(),
            failure: Some(PlanItemFailure::with_code(code, "source delete failed")),
            rollback_attempted: true,
            rollback_outcome,
            rollback_message: Some("rollback".to_owned()),
            audit_reason: None,
        })
        .await;
    callbacks.faults.rollback_audit_inserts.store(2, std::sync::atomic::Ordering::SeqCst);
    apply::finish_run(
        &callbacks,
        ApplyOutcome::Completed(TerminalCounts {
            succeeded: 0,
            failed: 1,
            skipped: 0,
            cancelled: 0,
        }),
        &RetryQueue::new(),
        "cleanup",
        None,
        unshared_claim(&plan_id),
    )
    .await;
    (plan_id, run_id, item_id, src, dst)
}

/// A move ran and rolled back, its outcome flush failed twice, the app
/// restarted and the user pressed Resume. The item must come back interrupted
/// and needing review, and Resume must not touch its files without an
/// explicit retry (review 3 of #2176).
async fn lost_rollback_outcome_survives_boot_and_resume(left: RollbackLeft) {
    let (db, bus) = setup().await;
    let dir = tempfile::tempdir().unwrap();
    let (plan_id, run_id, item_id, src, dst) =
        lose_a_rollback_outcome(&db, &bus, dir.path(), left).await;
    let dst_before = std::fs::read(&dst).ok();

    // Next boot.
    let recovered = sweep_crashed_applying_plans(db.pool()).await.unwrap();
    assert!(recovered.contains(&plan_id), "{left:?}: boot recovery claims the plan");
    let report = reconcile_crashed_plans(db.pool(), &recovered).await.unwrap();
    assert!(report.needs_user_review(), "{left:?}: the item needs review: {report:?}");
    assert_eq!(report.left_for_resume, 0, "{left:?}: nothing is left for ordinary resume");
    let (state, reason) = item_state_and_reason(&db, &item_id).await;
    assert_eq!(state, "failed", "{left:?}");
    assert!(
        reason.as_deref().is_some_and(|r| r.starts_with(apply_repo::INTERRUPTED_CODE)),
        "{left:?}: the item is interrupted, got {reason:?}"
    );

    // Ordinary Resume, no item retry.
    resume_plan(db.pool(), &bus, &plan_id, &run_id).await.expect("resume after recovery");
    wait_until_not_applying(&db, &plan_id).await;
    assert_eq!(
        item_events(&db, &item_id).await,
        vec![("applying".to_owned(), "failed".to_owned())],
        "{left:?}: the one event is recovery's; resume did not run the item"
    );
    assert_eq!(item_state_and_reason(&db, &item_id).await, (state, reason), "{left:?}");
    assert_eq!(std::fs::read(&src).unwrap(), b"source", "{left:?}: the source is untouched");
    assert_eq!(std::fs::read(&dst).ok(), dst_before, "{left:?}: the destination is untouched");
}

#[tokio::test]
async fn a_lost_outcome_after_the_rollback_removed_the_copy_is_not_moved_on_resume() {
    lost_rollback_outcome_survives_boot_and_resume(RollbackLeft::SourceOnly).await;
}

#[tokio::test]
async fn a_lost_outcome_after_a_failed_rollback_is_not_retried_on_resume() {
    lost_rollback_outcome_survives_boot_and_resume(RollbackLeft::Both).await;
}

/// The executor runs no item whose start journal failed: the row stays
/// `pending` and the callbacks report the failure.
#[tokio::test]
async fn a_failed_item_start_journal_is_reported_and_leaves_the_item_pending() {
    let (db, bus) = setup().await;
    let plan_id = "p-gf15-start-unsaved";
    insert_approved_plan_with_items(&db, plan_id, 1).await;
    apply_repo::cas_approved_to_applying(db.pool(), plan_id, "run-unsaved", "test-token", 1, 1)
        .await
        .unwrap();
    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        "run-unsaved".to_owned(),
        None,
    );
    callbacks.faults.item_starts.store(1, std::sync::atomic::Ordering::SeqCst);
    let item_id = format!("{plan_id}-item-0");

    assert!(callbacks.on_item_start(&item_id).await.is_err());
    assert_eq!(item_state(&db, plan_id).await, "pending");
    callbacks.on_item_start(&item_id).await.expect("the next journal commits");
    assert_eq!(item_state(&db, plan_id).await, "applying");
}

// ── x21gg review 2119-4: Retry is one persisted compare-and-set ─────────────

fn denied(item_id: &str) -> ItemProgressEvent {
    ItemProgressEvent::terminal(
        item_id.to_owned(),
        "applying",
        "failed",
        Some(PlanItemFailure {
            code: FailureCode::PermissionDenied,
            message: "denied".into(),
            recoverable: true,
        }),
        None,
    )
}

async fn latest_event_state(db: &Database, plan_id: &str, item_id: &str) -> Option<String> {
    sqlx::query_scalar(
        "SELECT new_state FROM plan_apply_events WHERE plan_id = ? AND item_id = ? \
         ORDER BY rowid DESC LIMIT 1",
    )
    .bind(plan_id)
    .bind(item_id)
    .fetch_optional(db.pool())
    .await
    .unwrap()
}

/// Review 2119-4 #1: A and B both check the item `failed`. A queues, its
/// attempt runs and fails again, and only then does B go on. B read the
/// failure and the row together, so it holds the first failure and loses; it
/// must not pick up the new failure's id.
#[tokio::test]
async fn a_retry_reads_the_state_and_failure_in_one_snapshot() {
    let (db, bus) = setup().await;
    let plan_id = "p-r4-b1";
    applying_plan(&db, plan_id, 1).await;
    let item = format!("{plan_id}-item-0");
    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        format!("run-{plan_id}"),
        None,
    );
    assert_eq!(callbacks.on_item_start(&item).await, Ok(fs_executor::ItemStart::Started));
    callbacks.on_item_progress(denied(&item)).await;
    callbacks.flush().await.unwrap();
    let queue = active_runs().get(plan_id).unwrap().retry_queue.clone();

    let hold = HoldOwner::install_at(plan_id, HoldStage::RetryChecked);
    let (pool_a, id_a) = (db.pool().clone(), item.clone());
    let a = tokio::spawn(async move { retry_plan_item(&pool_a, "p-r4-b1", &id_a).await });
    hold.wait_held().await;
    let (pool_b, id_b) = (db.pool().clone(), item.clone());
    let b = tokio::spawn(async move { retry_plan_item(&pool_b, "p-r4-b1", &id_b).await });
    hold.wait_held().await;

    hold.release();
    a.await.unwrap().expect("A queues the attempt");
    assert_eq!(queue.drain_all(), vec![item.clone()]);
    assert_eq!(callbacks.on_item_start(&item).await, Ok(fs_executor::ItemStart::Started));
    callbacks.on_item_progress(denied(&item)).await;
    callbacks.flush().await.unwrap();

    hold.release();
    let err = b.await.unwrap().expect_err("B observed the first failure");
    assert_eq!(err.code, ErrorCode::PlanInvalidState);
    assert!(queue.drain_all().is_empty(), "B queued nothing");
    active_runs().remove(plan_id);
}

/// Review 2119-4 #2: one item's flush fails twice with every other slot
/// free. Its outcome is unsaved, so no new item may be claimed.
#[tokio::test]
async fn a_failed_flush_below_the_limit_blocks_new_claims() {
    let (db, bus) = setup().await;
    let plan_id = "p-r4-b2";
    applying_plan(&db, plan_id, 2).await;
    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        format!("run-{plan_id}"),
        None,
    );
    callbacks.hold_auto_flush();
    let first = format!("{plan_id}-item-0");
    assert_eq!(callbacks.on_item_start(&first).await, Ok(fs_executor::ItemStart::Started));
    callbacks
        .on_item_progress(ItemProgressEvent::terminal(
            first.clone(),
            "applying",
            "succeeded",
            None,
            None,
        ))
        .await;
    callbacks.faults.commits.store(2, std::sync::atomic::Ordering::SeqCst);
    assert!(callbacks.flush().await.is_err(), "both commits fail");
    assert_eq!(callbacks.buffered_len(), 0);
    assert_eq!(item_state_and_reason(&db, &first).await.0, "applying", "outcome unsaved");

    let second = format!("{plan_id}-item-1");
    assert_eq!(
        callbacks.on_item_start(&second).await,
        Ok(fs_executor::ItemStart::WindowFull),
        "an unsaved batch blocks the claim with 31 slots free"
    );
    assert_eq!(item_state_and_reason(&db, &second).await.0, "pending", "item 2 never ran");
    active_runs().remove(plan_id);
}

/// Review 2119-4 #4: the failure event insert is rejected while the outcome
/// flushes. The failed state must not commit without the event a Retry needs.
#[tokio::test]
async fn a_failed_state_never_commits_without_its_failure_event() {
    let (db, bus) = setup().await;
    let plan_id = "p-r4-b4";
    applying_plan(&db, plan_id, 1).await;
    let item = format!("{plan_id}-item-0");
    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        format!("run-{plan_id}"),
        None,
    );
    callbacks.hold_auto_flush();
    assert_eq!(callbacks.on_item_start(&item).await, Ok(fs_executor::ItemStart::Started));
    callbacks.on_item_progress(denied(&item)).await;
    sqlx::query(
        "CREATE TRIGGER r4_b4_reject_failure_event BEFORE INSERT ON plan_apply_events \
         WHEN NEW.new_state = 'failed' AND NEW.plan_id = 'p-r4-b4' \
         BEGIN SELECT RAISE(ABORT, 'injected failure event insert'); END",
    )
    .execute(db.pool())
    .await
    .unwrap();

    assert!(callbacks.flush().await.is_err(), "the flush cannot save the failure");
    sqlx::query("DROP TRIGGER r4_b4_reject_failure_event").execute(db.pool()).await.unwrap();
    assert_eq!(
        item_state_and_reason(&db, &item).await.0,
        "applying",
        "the row stays claimed for recovery, never `failed` without its event"
    );
    assert_ne!(latest_event_state(&db, plan_id, &item).await.as_deref(), Some("failed"));
    active_runs().remove(plan_id);
}

/// Review 2119-4 #5: Retry, then Skip, with no drain between. Skip wins
/// against the queued attempt that has not started, by its own event. A
/// failed row with no queued retry stays unskippable.
#[tokio::test]
async fn skip_wins_against_a_queued_retry_that_has_not_started() {
    let (db, _bus) = setup().await;
    let plan_id = "p-r4-b5";
    applying_plan(&db, plan_id, 2).await;
    let queued = format!("{plan_id}-item-0");
    let failed = format!("{plan_id}-item-1");
    fail_with_event(&db, plan_id, &queued).await;
    fail_with_event(&db, plan_id, &failed).await;
    retry_plan_item(db.pool(), plan_id, &queued).await.expect("the Retry is queued");

    let skipped = skip_plan_item(db.pool(), plan_id, &queued).await.expect("Skip wins");
    assert_eq!(skipped.new_state, "skipped");
    assert_eq!(item_state_and_reason(&db, &queued).await.0, "skipped");
    assert_eq!(latest_event_state(&db, plan_id, &queued).await.as_deref(), Some("skipped"));
    // Review 2119-5: the Skip's own transaction owns the move; it reserves
    // nothing and drops the queued entry, so the drain never runs it.
    assert!(!run_skip_set(plan_id).take_or_start(&queued), "Skip reserves no queued retry");
    assert!(!run_retry_queue(plan_id).take(&queued), "the queued entry is dropped");
    let err = retry_plan_item(db.pool(), plan_id, &queued).await.expect_err("nothing to retry");
    assert_eq!(err.code, ErrorCode::ItemNotFailed);

    let err = skip_plan_item(db.pool(), plan_id, &failed).await.expect_err("not queued");
    assert_eq!(err.code, ErrorCode::ItemNotPending);
    assert_eq!(item_state_and_reason(&db, &failed).await.0, "failed");
    active_runs().remove(plan_id);
}

// ── x21gg review 2119-5: Skip of a queued retry ──────────────────────────────

fn run_retry_queue(plan_id: &str) -> RetryQueue {
    active_runs().get(plan_id).unwrap().retry_queue.clone()
}

/// Fail an item the way a flush does: the row, its counters and its
/// `applying -> failed` event.
async fn fail_with_event(db: &Database, plan_id: &str, item_id: &str) {
    sqlx::query("UPDATE plan_items SET item_state = 'failed' WHERE id = ?")
        .bind(item_id)
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::query(
        "UPDATE plans SET items_failed = items_failed + 1, \
         items_pending = items_pending - 1 WHERE id = ?",
    )
    .bind(plan_id)
    .execute(db.pool())
    .await
    .unwrap();
    append_failure_event(db, plan_id, item_id).await;
}

/// The `applying -> failed` event a flush writes with a failed row: the
/// failure a Retry observes.
async fn append_failure_event(db: &Database, plan_id: &str, item_id: &str) {
    let run_id: String = sqlx::query_scalar(
        "SELECT id FROM plan_apply_runs WHERE plan_id = ? ORDER BY rowid DESC LIMIT 1",
    )
    .bind(plan_id)
    .fetch_one(db.pool())
    .await
    .unwrap();
    apply_repo::append_event(
        db.pool(),
        &domain_core::ids::new_id(),
        &run_id,
        plan_id,
        Some(item_id),
        "applying",
        "failed",
        "2026-12-12T00:00:00Z",
        None,
        None,
    )
    .await
    .unwrap();
}

async fn skip_events(db: &Database, item_id: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM plan_apply_events WHERE item_id = ? AND new_state = 'skipped'",
    )
    .bind(item_id)
    .fetch_one(db.pool())
    .await
    .unwrap()
}

/// Review 2119-5 #1: a Skip held after it read the queued retry, while the
/// drain reaches the item. Skip reserves nothing, so the drain claims the
/// retry; the Skip is then refused, and no skip event lands on the row.
#[tokio::test]
async fn a_skip_that_loses_to_the_drain_claim_is_refused_and_writes_nothing() {
    let (db, bus) = setup().await;
    let plan_id = "p-r5-b1";
    applying_plan(&db, plan_id, 2).await;
    let item = format!("{plan_id}-item-0");
    fail_with_event(&db, plan_id, &item).await;
    retry_plan_item(db.pool(), plan_id, &item).await.expect("the Retry is queued");
    let before = plan_counters(&db, plan_id).await;

    let hold = HoldOwner::install_at(plan_id, HoldStage::SkipReserved);
    let (pool, id) = (db.pool().clone(), item.clone());
    let skip = tokio::spawn(async move { skip_plan_item(&pool, "p-r5-b1", &id).await });
    hold.wait_held().await;

    // The drain: it takes the queued id and marks the attempt started.
    assert!(run_retry_queue(plan_id).take(&item));
    assert!(!run_skip_set(plan_id).take_or_start(&item), "no reservation holds the retry back");
    let callbacks =
        PlanApplyCallbacks::new(db.pool().clone(), bus, plan_id.to_owned(), "run-x".into(), None);
    assert_eq!(callbacks.on_item_start(&item).await, Ok(fs_executor::ItemStart::Started));
    hold.release();

    let err = skip.await.unwrap().expect_err("the drain claimed the retry first");
    assert_eq!(err.code, ErrorCode::PlanInvalidState);
    assert_eq!(item_state_and_reason(&db, &item).await.0, "applying");
    assert_eq!(skip_events(&db, &item).await, 0, "no skip event on the claimed row");
    let after = plan_counters(&db, plan_id).await;
    // The claim moved the item back to pending (I5, x21gg hazard 8); the
    // refused Skip changed nothing.
    assert_eq!((after.2, after.3), (before.2, before.3 + 1), "only the claim counted");
    active_runs().remove(plan_id);
}

/// Review 2119-5 #1 and #3: Skip commits first, then the drain reaches the
/// item. The row and its latest event read `skipped`, one count moves from
/// failed to skipped, the untouched item keeps its pending count, and the
/// drain neither finds the id nor may start it.
#[tokio::test]
async fn skipping_a_queued_retry_moves_one_count_from_failed_to_skipped() {
    let (db, bus) = setup().await;
    let plan_id = "p-r5-b3";
    applying_plan(&db, plan_id, 2).await;
    let item = format!("{plan_id}-item-0");
    let untouched = format!("{plan_id}-item-1");
    fail_with_event(&db, plan_id, &item).await;
    retry_plan_item(db.pool(), plan_id, &item).await.expect("the Retry is queued");
    assert_eq!(plan_counters(&db, plan_id).await, (0, 1, 0, 1));

    skip_plan_item(db.pool(), plan_id, &item).await.expect("Skip wins the unstarted retry");
    assert_eq!(plan_counters(&db, plan_id).await, (0, 0, 1, 1), "failed -> skipped, once");
    assert_eq!(item_state_and_reason(&db, &item).await.0, "skipped");
    assert_eq!(latest_event_state(&db, plan_id, &item).await.as_deref(), Some("skipped"));

    // The drain: the id is gone, and a drain that took it earlier finds the
    // row skipped at its start journal.
    assert!(!run_retry_queue(plan_id).take(&item), "the queued entry is dropped");
    assert!(!run_skip_set(plan_id).take_or_start(&item), "no reservation to flush");
    let callbacks =
        PlanApplyCallbacks::new(db.pool().clone(), bus, plan_id.to_owned(), "run-x".into(), None);
    assert_eq!(callbacks.on_item_start(&item).await, Ok(fs_executor::ItemStart::Skipped));
    callbacks.flush().await.unwrap();
    assert_eq!(plan_counters(&db, plan_id).await, (0, 0, 1, 1));
    assert_eq!(item_state_and_reason(&db, &untouched).await.0, "pending");
    assert_eq!(skip_events(&db, &item).await, 1);
    active_runs().remove(plan_id);
}

/// Review 2119-5 #2: a `failed` row whose latest event is a skip, or that has
/// no event, is no failure to retry.
#[tokio::test]
async fn retry_refuses_a_failed_row_whose_latest_event_is_no_failure() {
    let (db, _bus) = setup().await;
    let plan_id = "p-r5-b2";
    applying_plan(&db, plan_id, 2).await;
    let skipped = format!("{plan_id}-item-0");
    let bare = format!("{plan_id}-item-1");
    fail_with_event(&db, plan_id, &skipped).await;
    apply_repo::append_event(
        db.pool(),
        &domain_core::ids::new_id(),
        &format!("run-{plan_id}"),
        plan_id,
        Some(&skipped),
        "applying",
        "skipped",
        "2026-12-12T00:00:01Z",
        None,
        None,
    )
    .await
    .unwrap();
    sqlx::query("UPDATE plan_items SET item_state = 'failed' WHERE id = ?")
        .bind(&bare)
        .execute(db.pool())
        .await
        .unwrap();

    for item in [&skipped, &bare] {
        let err = retry_plan_item(db.pool(), plan_id, item).await.expect_err("no failure");
        assert_eq!(err.code, ErrorCode::PlanInvalidState, "{item}");
        assert!(!run_retry_queue(plan_id).take(item), "{item}: nothing queued");
        assert_ne!(latest_event_state(&db, plan_id, item).await.as_deref(), Some("retry_queued"));
    }
    active_runs().remove(plan_id);
}

// ── x21gg review 2119-6: bind Skip, drain and close to the queued event ─────

/// Review 2119-6 #1: a Skip held after it read retry A. The drain claims A,
/// A fails, and Retry queues B. The Skip must be refused: the event it read is
/// gone. B stays queued and no count moves to skipped.
#[tokio::test]
async fn a_delayed_skip_of_retry_a_never_cancels_retry_b() {
    let (db, bus) = setup().await;
    let plan_id = "p-r6-b1";
    applying_plan(&db, plan_id, 1).await;
    let item = format!("{plan_id}-item-0");
    fail_with_event(&db, plan_id, &item).await;
    retry_plan_item(db.pool(), plan_id, &item).await.expect("retry A is queued");

    let hold = HoldOwner::install_at(plan_id, HoldStage::SkipReserved);
    let (pool, id) = (db.pool().clone(), item.clone());
    let skip = tokio::spawn(async move { skip_plan_item(&pool, "p-r6-b1", &id).await });
    hold.wait_held().await;

    // The drain claims A, and A fails again.
    let drained = run_retry_queue(plan_id).drain_queued();
    assert_eq!(drained.len(), 1, "A is queued");
    let a_event = drained[0].1.clone().expect("A carries its queued event");
    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        format!("run-{plan_id}"),
        None,
    );
    assert_eq!(
        callbacks.on_retry_start(&item, Some(&a_event)).await,
        Ok(fs_executor::ItemStart::Started)
    );
    callbacks
        .on_item_progress(ItemProgressEvent::terminal(
            item.clone(),
            "applying",
            "failed",
            Some(PlanItemFailure {
                code: FailureCode::PermissionDenied,
                message: "denied".into(),
                recoverable: true,
            }),
            None,
        ))
        .await;
    callbacks.flush().await.unwrap();
    // Retry queues B.
    retry_plan_item(db.pool(), plan_id, &item).await.expect("retry B is queued");
    let before = plan_counters(&db, plan_id).await;
    hold.release();

    let err = skip.await.unwrap().expect_err("the Skip read A, which the drain claimed");
    assert_eq!(err.code, ErrorCode::PlanInvalidState);
    assert_eq!(item_state_and_reason(&db, &item).await.0, "failed");
    assert_eq!(latest_event_state(&db, plan_id, &item).await.as_deref(), Some("retry_queued"));
    assert_eq!(plan_counters(&db, plan_id).await, before, "no count moves to skipped");
    assert_eq!(skip_events(&db, &item).await, 0);
    assert!(run_retry_queue(plan_id).take(&item), "B stays queued");
    active_runs().remove(plan_id);
}

/// Review 2119-6 #2: Retry commits its event, Skip commits, then Retry
/// pushes the id late. The late entry must never run, and closing the run
/// must not write a `failed` event on the skipped row.
#[tokio::test]
async fn a_late_retry_push_after_skip_never_runs_or_writes() {
    let (db, bus) = setup().await;
    let plan_id = "p-r6-b2";
    applying_plan(&db, plan_id, 2).await;
    let item = format!("{plan_id}-item-0");
    fail_with_event(&db, plan_id, &item).await;

    let hold = HoldOwner::install_at(plan_id, HoldStage::RetryQueued);
    let (pool, id) = (db.pool().clone(), item.clone());
    let retry = tokio::spawn(async move { retry_plan_item(&pool, "p-r6-b2", &id).await });
    hold.wait_held().await;
    skip_plan_item(db.pool(), plan_id, &item).await.expect("Skip wins the unstarted retry");
    hold.release();
    let _ = retry.await.unwrap();
    let skipped = plan_counters(&db, plan_id).await;
    assert_eq!(skipped, (0, 0, 1, 1));

    // The drain takes the late entry: its claim misses, so nothing runs.
    let queue = run_retry_queue(plan_id);
    let drained = queue.drain_queued();
    assert_eq!(drained.len(), 1, "the late push landed in memory");
    let (id, queued) = &drained[0];
    let callbacks =
        PlanApplyCallbacks::new(db.pool().clone(), bus, plan_id.to_owned(), "run-x".into(), None);
    assert_eq!(
        callbacks.on_retry_start(id, queued.as_deref()).await,
        Ok(fs_executor::ItemStart::Dropped),
        "a skipped row's retry is dropped, never started"
    );
    callbacks.flush().await.unwrap();

    // Close the run over the late entry too.
    queue.orphan_queued(drained);
    queue.close();
    let run_id = active_runs().get(plan_id).unwrap().run_id.clone();
    super::apply::restore_unexecuted_retries(db.pool(), plan_id, &run_id, &queue).await;

    assert_eq!(item_state_and_reason(&db, &item).await.0, "skipped");
    assert_eq!(latest_event_state(&db, plan_id, &item).await.as_deref(), Some("skipped"));
    assert_eq!(plan_counters(&db, plan_id).await, skipped);
    active_runs().remove(plan_id);
}

/// Review 2119-6 #2, close path alone: the old id-only queue entry of a
/// skipped row is closed without any event.
#[tokio::test]
async fn closing_a_run_never_writes_failed_on_a_skipped_row() {
    let (db, _bus) = setup().await;
    let plan_id = "p-r6-b2c";
    applying_plan(&db, plan_id, 1).await;
    let item = format!("{plan_id}-item-0");
    fail_with_event(&db, plan_id, &item).await;
    retry_plan_item(db.pool(), plan_id, &item).await.expect("the Retry is queued");
    skip_plan_item(db.pool(), plan_id, &item).await.expect("Skip wins");
    let queue = RetryQueue::new();
    assert!(queue.push(&item));
    queue.close();
    super::apply::restore_unexecuted_retries(db.pool(), plan_id, &format!("run-{plan_id}"), &queue)
        .await;
    assert_eq!(latest_event_state(&db, plan_id, &item).await.as_deref(), Some("skipped"));
    active_runs().remove(plan_id);
}

// ── x21gg review 2119-7: a late push of retry A must not replace retry B ────

fn failure_progress(item: &str) -> ItemProgressEvent {
    ItemProgressEvent::terminal(
        item.to_owned(),
        "applying",
        "failed",
        Some(PlanItemFailure {
            code: FailureCode::PermissionDenied,
            message: "denied".into(),
            recoverable: true,
        }),
        None,
    )
}

/// Review 2119-7: Retry A is held after its commit, before its push. The queue
/// is rebuilt from the database, the drain claims A, A fails, and Retry B is
/// queued. A's late push must not replace B: the drain drops A and starts B.
#[tokio::test]
async fn a_late_push_of_retry_a_never_replaces_retry_b() {
    let (db, bus) = setup().await;
    let plan_id = "p-r7-b1";
    applying_plan(&db, plan_id, 1).await;
    let item = format!("{plan_id}-item-0");
    fail_with_event(&db, plan_id, &item).await;

    let hold = HoldOwner::install_at(plan_id, HoldStage::RetryQueued);
    let (pool, id) = (db.pool().clone(), item.clone());
    let retry_a = tokio::spawn(async move { retry_plan_item(&pool, "p-r7-b1", &id).await });
    hold.wait_held().await;
    hold.disarm();

    // Rebuild the queue from the database, as resume does.
    let queue = run_retry_queue(plan_id);
    for (id, queued) in apply_repo::list_queued_retries(db.pool(), plan_id).await.unwrap() {
        assert!(queue.push_queued(&id, &queued));
    }
    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        format!("run-{plan_id}"),
        None,
    );
    let drained = queue.drain_queued();
    assert_eq!(drained.len(), 1, "A is rebuilt from the database");
    assert_eq!(
        callbacks.on_retry_start(&drained[0].0, drained[0].1.as_deref()).await,
        Ok(fs_executor::ItemStart::Started),
        "the drain claims A"
    );
    callbacks.on_item_progress(failure_progress(&item)).await;
    callbacks.flush().await.unwrap();
    retry_plan_item(db.pool(), plan_id, &item).await.expect("retry B is queued");

    hold.release();
    retry_a.await.unwrap().expect("retry A was accepted");

    let mut started = 0;
    for (id, queued) in queue.drain_queued() {
        if callbacks.on_retry_start(&id, queued.as_deref()).await
            == Ok(fs_executor::ItemStart::Started)
        {
            started += 1;
        }
    }
    assert_eq!(started, 1, "B starts once; A's late push dropped nothing");
    assert_eq!(item_state_and_reason(&db, &item).await.0, "applying");
    assert!(queue.close_if_empty());
    active_runs().remove(plan_id);
}

// ── x21gg review 2119-8: one close barrier per run ──────────────────────────

/// Review 2119-8 #1: Retry's push is refused (the run closed its queue), but
/// the record shows its event already claimed. Retry reports acceptance, not
/// `RunNotFound`.
#[tokio::test]
async fn a_refused_push_of_a_retry_already_claimed_is_accepted() {
    let (db, bus) = setup().await;
    let plan_id = "p-r8-b1";
    applying_plan(&db, plan_id, 1).await;
    let item = format!("{plan_id}-item-0");
    fail_with_event(&db, plan_id, &item).await;

    let hold = HoldOwner::install_at(plan_id, HoldStage::RetryQueued);
    let (pool, id) = (db.pool().clone(), item.clone());
    let retry = tokio::spawn(async move { retry_plan_item(&pool, "p-r8-b1", &id).await });
    hold.wait_held().await;

    // The run claims the committed event from the record and stops.
    let queued = apply_repo::list_queued_retries(db.pool(), plan_id).await.unwrap();
    assert_eq!(queued.len(), 1);
    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        format!("run-{plan_id}"),
        None,
    );
    assert_eq!(
        callbacks.on_retry_start(&queued[0].0, Some(&queued[0].1)).await,
        Ok(fs_executor::ItemStart::Started)
    );
    callbacks.flush().await.unwrap();
    run_retry_queue(plan_id).close();

    hold.release();
    let response = retry.await.unwrap().expect("the claimed retry was accepted");
    assert_eq!(response.new_state, "applying");
    assert_eq!(item_state_and_reason(&db, &item).await.0, "applying");
    active_runs().remove(plan_id);
}

/// Review 2119-8 #2: a queued-retry read that fails is an error, never an
/// empty queue.
#[tokio::test]
async fn an_unreadable_queued_retry_record_is_an_error() {
    let (db, bus) = setup().await;
    let plan_id = "p-r8-b2";
    applying_plan(&db, plan_id, 1).await;
    let item = format!("{plan_id}-item-0");
    fail_with_event(&db, plan_id, &item).await;
    retry_plan_item(db.pool(), plan_id, &item).await.expect("the Retry is queued");

    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        format!("run-{plan_id}"),
        None,
    );
    assert_eq!(callbacks.queued_retries().await.unwrap().len(), 1);
    active_runs().remove(plan_id);
    db.pool().close().await;
    assert!(callbacks.queued_retries().await.is_err(), "a failed read is not empty");
}

/// Review 2119-8 #3: the run closes while Retry waits before its commit.
/// Retry then refuses before writing anything: the item keeps the failure
/// it had.
#[tokio::test]
async fn a_retry_after_the_close_refuses_before_committing() {
    let (db, _bus) = setup().await;
    let plan_id = "p-r8-b3";
    applying_plan(&db, plan_id, 1).await;
    let item = format!("{plan_id}-item-0");
    fail_with_event(&db, plan_id, &item).await;
    let before = apply_repo::latest_item_event(db.pool(), plan_id, &item).await.unwrap();

    let hold = HoldOwner::install_at(plan_id, HoldStage::RetryRead);
    let (pool, id) = (db.pool().clone(), item.clone());
    let retry = tokio::spawn(async move { retry_plan_item(&pool, "p-r8-b3", &id).await });
    hold.wait_held().await;

    let queue = run_retry_queue(plan_id);
    let close = queue.hold_close().await;
    assert!(queue.close_if_empty());
    drop(close);

    hold.release();
    let err = retry.await.unwrap().expect_err("a closed run refuses the Retry");
    assert_eq!(err.code, ErrorCode::RunNotFound);
    assert_eq!(
        apply_repo::latest_item_event(db.pool(), plan_id, &item).await.unwrap(),
        before,
        "nothing was committed"
    );
    assert_eq!(item_state_and_reason(&db, &item).await.0, "failed");
    active_runs().remove(plan_id);
}

/// Review 2119-8 #3: a Retry between its commit and its push holds the close
/// barrier, so the close waits and then finds the pushed entry.
#[tokio::test]
async fn the_close_waits_for_a_retry_between_commit_and_push() {
    let (db, _bus) = setup().await;
    let plan_id = "p-r8-b3b";
    applying_plan(&db, plan_id, 1).await;
    let item = format!("{plan_id}-item-0");
    fail_with_event(&db, plan_id, &item).await;

    let hold = HoldOwner::install_at(plan_id, HoldStage::RetryQueued);
    let (pool, id) = (db.pool().clone(), item.clone());
    let retry = tokio::spawn(async move { retry_plan_item(&pool, "p-r8-b3b", &id).await });
    hold.wait_held().await;

    let queue = run_retry_queue(plan_id);
    let close = {
        let queue = queue.clone();
        tokio::spawn(async move {
            let _barrier = queue.hold_close().await;
            queue.close_if_empty()
        })
    };
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
    assert!(!close.is_finished(), "the close waits for the Retry");

    hold.release();
    retry.await.unwrap().expect("the Retry is accepted");
    assert!(!close.await.unwrap(), "the close finds the pushed entry");
    assert_eq!(queue.drain_queued().len(), 1);
    active_runs().remove(plan_id);
}

// ── x21gg review 2119-9: the close barrier belongs to the plan ──────────────

/// Review 2119-9: two queue segments of one plan close through one barrier,
/// so a Retry holding the paused segment's barrier holds off the resumed
/// segment's close.
#[tokio::test]
async fn two_segments_of_a_plan_share_one_close_barrier() {
    let paused = plan_retry_queue("p-r9-shared");
    let open = paused.hold_open().await;
    let resumed = plan_retry_queue("p-r9-shared");
    let other = plan_retry_queue("p-r9-other");
    assert!(
        tokio::time::timeout(Duration::from_millis(50), resumed.hold_close()).await.is_err(),
        "the resumed segment's close waits for the paused segment's Retry"
    );
    drop(other.hold_close().await);
    drop(open);
    drop(resumed.hold_close().await);
}

/// Review 2119-9 probe: Retry holds the barrier before its database write.
/// Another item's start journal fails and the run pauses; resume starts the
/// next segment, whose final scan closes it. No close may pass the held
/// Retry: the resumed segment does not close until the Retry settles, and
/// the plan ends with no live `retry_queued`.
#[tokio::test]
async fn a_paused_segments_retry_cannot_commit_across_the_resumed_close() {
    let (db, bus) = setup().await;
    let plan_id = "p-r9-pause";
    let run_id = format!("run-{plan_id}");
    applying_plan(&db, plan_id, 2).await;
    // The run's queue closes through the plan's barrier, as `apply_plan` builds it.
    active_runs().get_mut(plan_id).unwrap().retry_queue = plan_retry_queue(plan_id);
    let failed = format!("{plan_id}-item-0");
    fail_with_event(&db, plan_id, &failed).await;
    let before = apply_repo::latest_item_event(db.pool(), plan_id, &failed).await.unwrap();

    let hold = HoldOwner::install_at(plan_id, HoldStage::RetryOpen);
    let (pool, id) = (db.pool().clone(), failed.clone());
    let retry = tokio::spawn(async move { retry_plan_item(&pool, "p-r9-pause", &id).await });
    hold.wait_held().await;

    // Segment one: item 1's start journal fails, so the run pauses.
    let old_queue = run_retry_queue(plan_id);
    let dir = tempfile::tempdir().unwrap();
    let root = Utf8Path::from_path(dir.path()).unwrap().to_path_buf();
    let items = vec![ExecutorItem {
        id: format!("{plan_id}-item-1"),
        plan_id: plan_id.to_owned(),
        action: ExecutorItemAction::Move,
        source_path: Some(root.join("src.fits")),
        destination_path: Some(root.join("dest.fits")),
        library_root: None,
        destination_root: None,
        cas_snapshot: CasSnapshot { approved_mtime: None, approved_size_bytes: None },
        is_protected: false,
        requires_destructive_confirm: false,
        destructive_confirmed: false,
        current_state: "pending".to_owned(),
    }];
    let pause = {
        let (pool, bus, run_id, queue) =
            (db.pool().clone(), bus.clone(), run_id.clone(), old_queue.clone());
        tokio::spawn(async move {
            let callbacks = PlanApplyCallbacks::new(pool, bus, plan_id.to_owned(), run_id, None);
            callbacks.faults.item_starts.store(1, std::sync::atomic::Ordering::SeqCst);
            execute_plan(items, &callbacks, &CancellationToken::new(), &SkipSet::new(), &queue)
                .await
        })
    };

    // Resume: once the pause settles its orphans, a new segment registers,
    // re-queues the record's queued retries and runs its final scan and close.
    let resumed = {
        let (pool, bus, run_id) = (db.pool().clone(), bus.clone(), run_id.clone());
        tokio::spawn(async move {
            let outcome = pause.await.unwrap();
            assert!(matches!(outcome, ApplyOutcome::Paused { .. }), "got {outcome:?}");
            super::apply::restore_unexecuted_retries(&pool, plan_id, &run_id, &old_queue).await;
            let queue = plan_retry_queue(plan_id);
            for (item, queued) in apply_repo::list_queued_retries(&pool, plan_id).await.unwrap() {
                let _ = queue.push_queued(&item, &queued);
            }
            active_runs().get_mut(plan_id).unwrap().retry_queue = queue.clone();
            let callbacks = PlanApplyCallbacks::new(pool, bus, plan_id.to_owned(), run_id, None);
            let outcome = execute_plan(
                Vec::new(),
                &callbacks,
                &CancellationToken::new(),
                &SkipSet::new(),
                &queue,
            )
            .await;
            // The run is terminal: its registry entry goes.
            active_runs().remove(plan_id);
            outcome
        })
    };
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!resumed.is_finished(), "no segment closes past the held Retry");

    hold.release();
    let outcome = tokio::time::timeout(Duration::from_secs(10), resumed)
        .await
        .expect("the resumed segment closes once the Retry settles")
        .unwrap();
    assert!(matches!(outcome, ApplyOutcome::Completed(_)), "got {outcome:?}");
    match retry.await.unwrap() {
        // Accepted into the paused segment, whose halt closed it unexecuted.
        Ok(response) => assert_eq!(response.new_state, "applying"),
        // Refused: then nothing was written.
        Err(_) => assert_eq!(
            apply_repo::latest_item_event(db.pool(), plan_id, &failed).await.unwrap(),
            before
        ),
    }
    assert!(
        apply_repo::list_queued_retries(db.pool(), plan_id).await.unwrap().is_empty(),
        "the plan ends with no live retry_queued"
    );
    assert_eq!(item_state_and_reason(&db, &failed).await.0, "failed");
}

/// A live run with one failed item whose Retry is queued only in the record,
/// then cancelled: what `finish_run` gets after the executor halts.
async fn live_cancel_with_a_queued_retry(db: &Database, plan_id: &str) -> String {
    applying_plan(db, plan_id, 2).await;
    let item = format!("{plan_id}-item-0");
    fail_with_event(db, plan_id, &item).await;
    retry_plan_item(db.pool(), plan_id, &item).await.expect("the Retry is queued");
    sqlx::query("UPDATE plans SET items_failed = 1 WHERE id = ?")
        .bind(plan_id)
        .execute(db.pool())
        .await
        .unwrap();
    active_runs().remove(plan_id);
    item
}

/// Review 2119-10: a live Cancel cancels a retry the record still holds, so
/// the plan reads `cancelled` with no queued retry left.
#[tokio::test]
async fn a_live_cancel_cancels_the_queued_retry() {
    let (db, bus) = setup().await;
    let plan_id = "p-r10-live";
    let item = live_cancel_with_a_queued_retry(&db, plan_id).await;
    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        format!("run-{plan_id}"),
        None,
    );

    apply::finish_run(
        &callbacks,
        ApplyOutcome::Cancelled(TerminalCounts::default()),
        &RetryQueue::new(),
        "manual",
        None,
        unshared_claim(plan_id),
    )
    .await;

    let plan = repo::get_plan(db.pool(), plan_id, false).await.unwrap();
    assert_eq!(plan.state, "cancelled");
    assert!(
        apply_repo::list_queued_retries(db.pool(), plan_id).await.unwrap().is_empty(),
        "no queued retry is left"
    );
    assert_eq!(item_state_and_reason(&db, &item).await.0, "cancelled");
    assert_eq!(plan.items_failed, 0);
}

/// Review 2119-10 probe: a live Cancel whose queued-retry settlement fails
/// leaves the plan recoverable: it pauses, and the retry stays queued.
#[tokio::test]
async fn a_live_cancel_whose_settlement_fails_pauses() {
    let (db, bus) = setup().await;
    let plan_id = "p-r10-fail";
    let item = live_cancel_with_a_queued_retry(&db, plan_id).await;
    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        format!("run-{plan_id}"),
        None,
    );
    test_fail::fail(plan_id, test_fail::Point::CancelQueuedRetries, 1);

    apply::finish_run(
        &callbacks,
        ApplyOutcome::Cancelled(TerminalCounts::default()),
        &RetryQueue::new(),
        "manual",
        None,
        unshared_claim(plan_id),
    )
    .await;

    let plan = repo::get_plan(db.pool(), plan_id, false).await.unwrap();
    assert_eq!(plan.state, "paused", "never cancelled over a queued retry");
    assert_eq!(apply_repo::list_queued_retries(db.pool(), plan_id).await.unwrap().len(), 1);
    assert_eq!(item_state_and_reason(&db, &item).await.0, "failed");
}

// ── x21gg PR-C: paused cancel owns the plan; counters follow the rows ────────

/// A paused plan whose run left `pending` item rows: each is held by no
/// executor. `seed_crashed_plan` leaves item 0 `applying` and item 1 `pending`.
async fn seed_paused_plan(db: &Database, plan_id: &str, dir: &std::path::Path) -> (String, String) {
    let (run_id, claimed) = seed_crashed_plan(db, plan_id, dir).await;
    apply_repo::pause_run_with_counts(db.pool(), plan_id, &run_id, "crash", 0, 0, 0, 0, 2)
        .await
        .unwrap();
    (run_id, claimed)
}

/// Hazard 2: an item a paused plan still reads `applying` has no owner and its
/// move may be on disk. A cancel marks it interrupted (`failed`), never
/// `cancelled`, and sets the counters from the rows.
#[tokio::test]
async fn paused_cancel_marks_ownerless_applying_interrupted_not_cancelled() {
    let (db, bus) = setup().await;
    let dir = tempfile::tempdir().unwrap();
    let plan_id = Uuid::new_v4().to_string();
    let (_run_id, claimed) = seed_paused_plan(&db, &plan_id, dir.path()).await;
    let pending = format!("{plan_id}-item-1");

    let response = cancel_plan(db.pool(), &bus, &plan_id).await.expect("cancel");

    let (state, reason) = item_state_and_reason(&db, &claimed).await;
    assert_eq!(state, "failed", "an ownerless applying item is never cancelled");
    assert!(
        reason.as_deref().is_some_and(|r| r.starts_with("plan_apply.interrupted")),
        "{reason:?}"
    );
    assert_eq!(
        item_events(&db, &claimed).await,
        vec![("applying".to_owned(), "failed".to_owned())],
        "one interrupted event"
    );
    assert_eq!(item_state_and_reason(&db, &pending).await.0, "cancelled");
    assert_eq!(response.items_cancelled, 1);
    let plan = repo::get_plan(db.pool(), &plan_id, false).await.unwrap();
    assert_eq!(plan.state, "cancelled");
    assert_eq!(
        (plan.items_failed, plan.items_cancelled, plan.items_pending),
        (1, 1, 0),
        "counters follow the rows"
    );
}

/// Hazard 2: a cancel that starts while a resume holds the paused plan is
/// refused with nothing written; the resume then goes ahead.
#[tokio::test]
async fn paused_cancel_refuses_while_resume_holds_the_plan() {
    let (db, bus) = setup().await;
    let dir = tempfile::tempdir().unwrap();
    let plan_id = Uuid::new_v4().to_string();
    let (run_id, _claimed) = seed_crashed_plan(&db, &plan_id, dir.path()).await;
    assert!(apply_repo::recover_crashed_plan(db.pool(), &plan_id, "2026-12-12T00:00:00Z")
        .await
        .unwrap());
    let pending = format!("{plan_id}-item-1");

    let hold = HoldOwner::install_at(&plan_id, HoldStage::ResumeRegistered);
    let (pool, resume_bus, id, run) = (db.pool().clone(), bus.clone(), plan_id.clone(), run_id);
    let resume = tokio::spawn(async move { resume_plan(&pool, &resume_bus, &id, &run).await });
    hold.wait_held().await;

    let err = cancel_plan(db.pool(), &bus, &plan_id)
        .await
        .expect_err("cancel must not run while resume owns the plan");
    assert_eq!(err.code, ErrorCode::PlanInvalidState, "{err:?}");
    assert_eq!(repo::get_plan(db.pool(), &plan_id, false).await.unwrap().state, "paused");
    assert_eq!(item_state_and_reason(&db, &pending).await.0, "pending", "nothing was cancelled");

    hold.release();
    resume.await.unwrap().expect("resume goes ahead");
    wait_until_not_applying(&db, &plan_id).await;
    assert_ne!(item_state_and_reason(&db, &pending).await.0, "cancelled");
}

/// Hazard 2: resume and Skip are refused while a paused cancel holds the
/// plan; the cancel then completes.
#[tokio::test]
async fn resume_refused_while_paused_cancel_runs() {
    let (db, bus) = setup().await;
    let dir = tempfile::tempdir().unwrap();
    let plan_id = Uuid::new_v4().to_string();
    let (run_id, _claimed) = seed_crashed_plan(&db, &plan_id, dir.path()).await;
    assert!(apply_repo::recover_crashed_plan(db.pool(), &plan_id, "2026-12-12T00:00:00Z")
        .await
        .unwrap());
    let pending = format!("{plan_id}-item-1");

    let hold = HoldOwner::install_at(&plan_id, HoldStage::CancelHeld);
    let (pool, cancel_bus, id) = (db.pool().clone(), bus.clone(), plan_id.clone());
    let cancel = tokio::spawn(async move { cancel_plan(&pool, &cancel_bus, &id).await });
    hold.wait_held().await;

    let err = resume_plan(db.pool(), &bus, &plan_id, &run_id)
        .await
        .expect_err("resume must not run while cancel owns the plan");
    assert_eq!(err.code, ErrorCode::PlanInvalidState, "{err:?}");
    assert!(skip_plan_item(db.pool(), &plan_id, &pending).await.is_err());
    assert_eq!(repo::get_plan(db.pool(), &plan_id, false).await.unwrap().state, "paused");

    hold.release();
    cancel.await.unwrap().expect("cancel completes");
    assert_eq!(repo::get_plan(db.pool(), &plan_id, false).await.unwrap().state, "cancelled");
    assert_eq!(item_state_and_reason(&db, &pending).await.0, "cancelled");
}

/// Hazard 8: a retried item's outcome must not take another item off
/// `items_pending`. #1 fails, #2 succeeds, #3 stays pending; #1 is retried
/// and succeeds; one item is still pending.
#[tokio::test]
async fn retry_success_keeps_other_pending_count() {
    let (db, bus) = setup().await;
    let plan_id = "p-x21gg-retry-pending";
    let run_id = "run-x21gg-retry-pending";
    insert_approved_plan_with_items(&db, plan_id, 3).await;
    apply_repo::cas_approved_to_applying(db.pool(), plan_id, run_id, "test-token", 3, 3)
        .await
        .unwrap();
    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        run_id.to_owned(),
        None,
    );
    let outcome = |item_id: &str, new_state: &str| ItemProgressEvent {
        item_id: item_id.to_owned(),
        prior_state: "applying".to_owned(),
        new_state: new_state.to_owned(),
        at: Timestamp::now_iso(),
        failure: (new_state == "failed")
            .then(|| PlanItemFailure::with_code(FailureCode::SourceMissing, "test")),
        rollback_attempted: false,
        rollback_outcome: RollbackOutcome::NotApplicable,
        rollback_message: None,
        audit_reason: None,
    };
    let (first, second) = (format!("{plan_id}-item-0"), format!("{plan_id}-item-1"));
    assert_eq!(callbacks.on_item_start(&first).await, Ok(fs_executor::ItemStart::Started));
    callbacks.on_item_progress(outcome(&first, "failed")).await;
    assert_eq!(callbacks.on_item_start(&second).await, Ok(fs_executor::ItemStart::Started));
    callbacks.on_item_progress(outcome(&second, "succeeded")).await;
    callbacks.flush().await.expect("the flush commits");
    assert_eq!(repo::get_plan(db.pool(), plan_id, false).await.unwrap().items_pending, 1);

    let observed = apply_repo::latest_item_event(db.pool(), plan_id, &first).await.unwrap();
    let queued = apply_repo::queue_retry(
        db.pool(),
        run_id,
        plan_id,
        &first,
        observed.as_deref(),
        "2026-12-12T00:00:00Z",
    )
    .await
    .unwrap()
    .expect("the retry is queued");
    assert_eq!(
        callbacks.on_retry_start(&first, Some(&queued)).await,
        Ok(fs_executor::ItemStart::Started)
    );
    callbacks.on_item_progress(outcome(&first, "succeeded")).await;
    callbacks.flush().await.expect("the flush commits");

    let plan = repo::get_plan(db.pool(), plan_id, false).await.unwrap();
    assert_eq!(
        (plan.items_applied, plan.items_failed, plan.items_pending),
        (2, 0, 1),
        "item #3 is still pending"
    );
}

/// I5: each counter equals the count of its item rows (`items_pending` counts
/// `pending` and `applying`) after live retries of failed items, after boot
/// recovery, and after a cancel of the recovered plan.
#[test]
fn recovery_counters_equal_item_counts() {
    use proptest::prelude::*;

    const STATES: [&str; 6] =
        ["pending", "applying", "succeeded", "failed", "skipped", "cancelled"];
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let config = ProptestConfig { cases: 24, ..ProptestConfig::default() };
    proptest!(config, |(
        items in proptest::collection::vec((0..STATES.len(), any::<bool>(), any::<bool>()), 1..8),
    )| {
        runtime.block_on(async {
            let (db, bus) = setup().await;
            let plan_id = Uuid::new_v4().to_string();
            let run_id = "run-prop";
            let n = i64::try_from(items.len()).unwrap();
            insert_approved_plan_with_items(&db, &plan_id, items.len()).await;
            apply_repo::cas_approved_to_applying(db.pool(), &plan_id, run_id, "test-token", n, n)
                .await
                .unwrap();
            let mut states: Vec<usize> = items.iter().map(|item| item.0).collect();
            for (index, &state) in states.iter().enumerate() {
                sqlx::query("UPDATE plan_items SET item_state = ? WHERE id = ?")
                    .bind(STATES[state])
                    .bind(format!("{plan_id}-item-{index}"))
                    .execute(db.pool())
                    .await
                    .unwrap();
            }
            let count = |states: &[usize], wanted: &[usize]| {
                i64::try_from(states.iter().filter(|s| wanted.contains(s)).count()).unwrap()
            };
            sqlx::query(
                "UPDATE plans SET items_applied = ?, items_failed = ?, items_skipped = ?, \
                 items_cancelled = ?, items_pending = ? WHERE id = ?",
            )
            .bind(count(&states, &[2]))
            .bind(count(&states, &[3]))
            .bind(count(&states, &[4]))
            .bind(count(&states, &[5]))
            .bind(count(&states, &[0, 1]))
            .bind(&plan_id)
            .execute(db.pool())
            .await
            .unwrap();
            let counters = |plan: &persistence_plans::repositories::plans::PlanRow| {
                (plan.items_applied, plan.items_failed, plan.items_skipped,
                 plan.items_cancelled, plan.items_pending)
            };

            // Live retries: each chosen failed item is claimed again and its
            // new outcome flushed, as the executor's retry drain does.
            let callbacks = PlanApplyCallbacks::new(
                db.pool().clone(), bus.clone(), plan_id.clone(), run_id.to_owned(), None,
            );
            for (index, &(_, retry, succeeds)) in items.iter().enumerate() {
                if states[index] != 3 || !retry {
                    continue;
                }
                let item_id = format!("{plan_id}-item-{index}");
                append_failure_event(&db, &plan_id, &item_id).await;
                let observed =
                    apply_repo::latest_item_event(db.pool(), &plan_id, &item_id).await.unwrap();
                let queued = apply_repo::queue_retry(
                    db.pool(), run_id, &plan_id, &item_id, observed.as_deref(),
                    "2026-12-12T00:00:00Z",
                )
                .await
                .unwrap()
                .expect("the retry is queued");
                assert_eq!(
                    callbacks.on_retry_start(&item_id, Some(&queued)).await,
                    Ok(fs_executor::ItemStart::Started)
                );
                let new_state = if succeeds { "succeeded" } else { "failed" };
                callbacks
                    .on_item_progress(ItemProgressEvent {
                        item_id,
                        prior_state: "applying".to_owned(),
                        new_state: new_state.to_owned(),
                        at: Timestamp::now_iso(),
                        failure: (!succeeds)
                            .then(|| PlanItemFailure::with_code(FailureCode::SourceMissing, "t")),
                        rollback_attempted: false,
                        rollback_outcome: RollbackOutcome::NotApplicable,
                        rollback_message: None,
                        audit_reason: None,
                    })
                    .await;
                callbacks.flush().await.expect("the flush commits");
                states[index] = if succeeds { 2 } else { 3 };
            }
            let plan = repo::get_plan(db.pool(), &plan_id, false).await.unwrap();
            assert_eq!(
                counters(&plan),
                (count(&states, &[2]), count(&states, &[3]), count(&states, &[4]),
                 count(&states, &[5]), count(&states, &[0, 1])),
                "after live retries: {items:?}"
            );

            assert!(apply_repo::recover_crashed_plan(db.pool(), &plan_id, "2026-12-12T00:00:00Z")
                .await
                .unwrap());
            let plan = repo::get_plan(db.pool(), &plan_id, false).await.unwrap();
            assert_eq!(
                counters(&plan),
                (count(&states, &[2]), count(&states, &[1, 3]), count(&states, &[4]),
                 count(&states, &[5]), count(&states, &[0])),
                "after recovery: {items:?}"
            );

            cancel_plan(db.pool(), &bus, &plan_id).await.expect("cancel");
            let plan = repo::get_plan(db.pool(), &plan_id, false).await.unwrap();
            assert_eq!(
                counters(&plan),
                (count(&states, &[2]), count(&states, &[1, 3]), count(&states, &[4]),
                 count(&states, &[0, 5]), 0),
                "after cancel: {items:?}"
            );
        });
    });
}

// ── x21gg PR-C review round 1: every item ends in one state; counters follow ─

/// The plan's `(applied, failed, skipped, pending)` counted from its item rows,
/// `pending` counting `pending` and `applying`: what [`plan_counters`] must read.
async fn row_counts(db: &Database, plan_id: &str) -> (i64, i64, i64, i64) {
    sqlx::query_as(
        "SELECT \
           COUNT(*) FILTER (WHERE item_state = 'succeeded'), \
           COUNT(*) FILTER (WHERE item_state = 'failed'), \
           COUNT(*) FILTER (WHERE item_state = 'skipped'), \
           COUNT(*) FILTER (WHERE item_state IN ('pending', 'applying')) \
         FROM plan_items WHERE plan_id = ?",
    )
    .bind(plan_id)
    .fetch_one(db.pool())
    .await
    .unwrap()
}

/// Review C-1: an item a paused plan still reads `applying` has no owner. A
/// resume marks it interrupted under its own owner before work starts; the
/// resumed run never records it `cancelled`.
#[tokio::test]
async fn resume_marks_ownerless_applying_interrupted_not_cancelled() {
    let (db, bus) = setup().await;
    let dir = tempfile::tempdir().unwrap();
    let plan_id = Uuid::new_v4().to_string();
    let (run_id, claimed) = seed_paused_plan(&db, &plan_id, dir.path()).await;

    resume_plan(db.pool(), &bus, &plan_id, &run_id).await.expect("resume");
    wait_until_not_applying(&db, &plan_id).await;

    let (state, reason) = item_state_and_reason(&db, &claimed).await;
    assert_eq!(state, "failed", "an ownerless applying item is never cancelled");
    assert!(
        reason.as_deref().is_some_and(|r| r.starts_with("plan_apply.interrupted")),
        "{reason:?}"
    );
    assert_eq!(
        item_events(&db, &claimed).await,
        vec![("applying".to_owned(), "failed".to_owned())],
        "one interrupted event, no cancel"
    );
    assert_eq!(plan_counters(&db, &plan_id).await, row_counts(&db, &plan_id).await);
}

/// Review C-2: a paused cancel settles its `pending` and `applying` rows and
/// the counters in one transaction. A failure between the two leaves the plan
/// paused with every row and count as before; no commit ever reads zero
/// pending while an item is still `applying`.
#[tokio::test]
async fn paused_cancel_failure_leaves_counters_on_the_rows() {
    let (db, bus) = setup().await;
    let dir = tempfile::tempdir().unwrap();
    let plan_id = Uuid::new_v4().to_string();
    let (_run_id, claimed) = seed_paused_plan(&db, &plan_id, dir.path()).await;
    let pending = format!("{plan_id}-item-1");
    test_fail::fail(&plan_id, test_fail::Point::PausedCancelInterrupt, 1);

    cancel_plan(db.pool(), &bus, &plan_id).await.expect_err("the injected failure refuses");

    assert_eq!(repo::get_plan(db.pool(), &plan_id, false).await.unwrap().state, "paused");
    assert_eq!(item_state_and_reason(&db, &pending).await.0, "pending", "nothing cancelled");
    assert_eq!(item_state_and_reason(&db, &claimed).await.0, "applying");
    assert_eq!(plan_counters(&db, &plan_id).await, row_counts(&db, &plan_id).await);
    assert_eq!(plan_counters(&db, &plan_id).await.3, 2);

    cancel_plan(db.pool(), &bus, &plan_id).await.expect("cancel");
    assert_eq!(item_state_and_reason(&db, &pending).await.0, "cancelled");
    assert_eq!(item_state_and_reason(&db, &claimed).await.0, "failed");
    assert_eq!(plan_counters(&db, &plan_id).await, row_counts(&db, &plan_id).await);
}

/// Review C-3: a Skip moves the counters with its row, and the executor's own
/// `skipped` outcome for the same item, which lands on that row, adds nothing.
#[tokio::test]
async fn skip_counts_once_with_its_row() {
    let (db, bus) = setup().await;
    let plan_id = "p-x21gg-skip-count";
    let run_id = "run-x21gg-skip-count";
    insert_approved_plan_with_items(&db, plan_id, 3).await;
    apply_repo::cas_approved_to_applying(db.pool(), plan_id, run_id, "test-token", 3, 3)
        .await
        .unwrap();
    register_fake_active_run_as(plan_id, run_id);
    let item = format!("{plan_id}-item-0");

    skip_plan_item(db.pool(), plan_id, &item).await.expect("skip");
    assert_eq!(plan_counters(&db, plan_id).await, (0, 0, 1, 2), "right after the Skip");

    let callbacks = PlanApplyCallbacks::new(
        db.pool().clone(),
        bus,
        plan_id.to_owned(),
        run_id.to_owned(),
        None,
    );
    callbacks
        .on_item_progress(ItemProgressEvent {
            item_id: item.clone(),
            prior_state: "pending".to_owned(),
            new_state: "skipped".to_owned(),
            at: Timestamp::now_iso(),
            failure: None,
            rollback_attempted: false,
            rollback_outcome: RollbackOutcome::NotApplicable,
            rollback_message: None,
            audit_reason: None,
        })
        .await;
    callbacks.flush().await.expect("the flush commits");

    assert_eq!(plan_counters(&db, plan_id).await, (0, 0, 1, 2), "the flush counts nothing again");
    assert_eq!(plan_counters(&db, plan_id).await, row_counts(&db, plan_id).await);
    active_runs().remove(plan_id);
}

/// Review C-4: a pause drops its executor's owner entry before it commits
/// `paused`. A cancel in that gap finds `applying` and no owner: it is refused
/// with nothing written, never answered as a success the pause then undoes.
#[tokio::test]
async fn cancel_in_the_pause_gap_is_refused_then_cancels() {
    let (db, bus) = setup().await;
    let plan_id = "p-x21gg-pause-gap";
    let run_id = "run-x21gg-pause-gap";
    insert_approved_plan_with_items(&db, plan_id, 2).await;
    apply_repo::cas_approved_to_applying(db.pool(), plan_id, run_id, "test-token", 2, 2)
        .await
        .unwrap();
    let guard = check_overlap_and_register(plan_id, dummy_active_run()).unwrap();

    let hold = HoldOwner::install_at(plan_id, HoldStage::PauseReleased);
    let (pool, pause_bus) = (db.pool().clone(), bus.clone());
    let pause = tokio::spawn(async move {
        terminal::handle_paused(&pool, &pause_bus, plan_id, run_id, "disk.full", None, guard).await;
    });
    hold.wait_held().await;

    let err = cancel_plan(db.pool(), &bus, plan_id)
        .await
        .expect_err("an ownerless applying plan is not cancelled");
    assert_eq!(err.code, ErrorCode::PlanInvalidState, "{err:?}");
    assert!(err.retryable, "{err:?}");
    assert_eq!(plan_counters(&db, plan_id).await, (0, 0, 0, 2), "nothing written");

    hold.release();
    pause.await.unwrap();
    assert_eq!(repo::get_plan(db.pool(), plan_id, false).await.unwrap().state, "paused");

    let response = cancel_plan(db.pool(), &bus, plan_id).await.expect("cancel");
    assert_eq!(response.items_cancelled, 2);
    assert_eq!(repo::get_plan(db.pool(), plan_id, false).await.unwrap().state, "cancelled");
    for index in 0..2 {
        let item = format!("{plan_id}-item-{index}");
        assert_eq!(item_state_and_reason(&db, &item).await.0, "cancelled");
    }
}

// ── x21gg PR-C review round 2: resume and cancel leave one known state ──────

/// Review r2 C-1: a read that fails inside the resume rolls the whole
/// transaction back. The plan stays `paused` with no owner entry, and a later
/// resume succeeds.
#[tokio::test]
async fn resume_read_failure_leaves_plan_paused_and_resumable() {
    let (db, bus) = setup().await;
    let dir = tempfile::tempdir().unwrap();
    let plan_id = Uuid::new_v4().to_string();
    let (run_id, _) = seed_paused_plan(&db, &plan_id, dir.path()).await;
    // Leaving `paused` writes text the item read cannot decode.
    sqlx::query(
        "CREATE TRIGGER break_resume_read AFTER UPDATE OF state ON plans \
         WHEN NEW.state = 'applying' BEGIN \
           UPDATE plan_items SET failure_reason = CAST(X'80' AS TEXT) \
           WHERE plan_id = NEW.id AND item_state = 'pending'; END",
    )
    .execute(db.pool())
    .await
    .unwrap();

    resume_plan(db.pool(), &bus, &plan_id, &run_id).await.expect_err("the read fails");
    assert!(!active_runs().contains_key(&plan_id), "no owner entry is left");
    assert_eq!(repo::get_plan(db.pool(), &plan_id, false).await.unwrap().state, "paused");

    sqlx::query("DROP TRIGGER break_resume_read").execute(db.pool()).await.unwrap();
    resume_plan(db.pool(), &bus, &plan_id, &run_id).await.expect("resume after the fault");
}

/// Review r2 C-3: an older build counted a skipped row as pending. A resume
/// with no interrupted item still sets the counters from the rows.
#[tokio::test]
async fn resume_recounts_stale_skip_counters() {
    let (db, _) = setup().await;
    let dir = tempfile::tempdir().unwrap();
    let plan_id = Uuid::new_v4().to_string();
    let (run_id, claimed) = seed_paused_plan(&db, &plan_id, dir.path()).await;
    sqlx::query("UPDATE plan_items SET item_state = 'skipped' WHERE id = ?")
        .bind(&claimed)
        .execute(db.pool())
        .await
        .unwrap();
    assert_eq!(plan_counters(&db, &plan_id).await, (0, 0, 0, 2), "stale counters");

    let outcome =
        apply_repo::resume_run(db.pool(), &plan_id, &run_id, &Timestamp::now_iso()).await.unwrap();
    assert_eq!(outcome.interrupted, Vec::<String>::new());
    assert_eq!(plan_counters(&db, &plan_id).await, (0, 0, 1, 1));
    assert_eq!(plan_counters(&db, &plan_id).await, row_counts(&db, &plan_id).await);
}

/// Review r2 C-4: the run completes between Cancel's two reads. Cancel returns
/// `plan.not_in_apply` and writes nothing.
#[tokio::test]
async fn cancel_after_completion_refuses_already_finished() {
    let (db, bus) = setup().await;
    let plan_id = "p-r2-cancel-after-completion";
    let run_id = "r-r2-cancel-after-completion";
    insert_approved_plan_with_items(&db, plan_id, 1).await;
    apply_repo::cas_approved_to_applying(db.pool(), plan_id, run_id, "test-token", 1, 1)
        .await
        .unwrap();
    sqlx::query("UPDATE plan_items SET item_state = 'succeeded' WHERE plan_id = ?")
        .bind(plan_id)
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::query("UPDATE plans SET items_applied = 1, items_pending = 0 WHERE id = ?")
        .bind(plan_id)
        .execute(db.pool())
        .await
        .unwrap();

    let hold = HoldOwner::install_at(plan_id, HoldStage::CancelReread);
    let (pool, cancel_bus) = (db.pool().clone(), bus.clone());
    let cancel = tokio::spawn(async move { cancel_plan(&pool, &cancel_bus, plan_id).await });
    hold.wait_held().await;
    apply_repo::complete_run_committed(db.pool(), plan_id, run_id, "applied").await.unwrap();
    hold.release();

    let err = cancel.await.unwrap().expect_err("a finished run is not cancelled");
    assert_eq!(err.code, ErrorCode::PlanNotInApply, "{err:?}");
    assert!(!err.retryable, "{err:?}");
    let plan = repo::get_plan(db.pool(), plan_id, false).await.unwrap();
    assert_eq!(plan.state, "applied");
    assert_eq!((plan.items_applied, plan.items_cancelled), (1, 0));
}

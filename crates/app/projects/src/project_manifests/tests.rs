// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;
use sqlx::SqlitePool;

async fn setup() -> SqlitePool {
    let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
    sqlx::migrate!("../../../crates/persistence/core/migrations").run(&pool).await.unwrap();
    pool
}

async fn insert_project(pool: &SqlitePool, id: &str) {
    sqlx::query(
        "INSERT INTO projects (id, name, tool, lifecycle, path, notes, channel_drift, created_at, updated_at) \
         VALUES (?,?,?,?,?,?,?,?,?)",
    )
    .bind(id)
    .bind("Test")
    .bind("PixInsight")
    .bind("ready")
    .bind("projects/test")
    .bind::<Option<String>>(None)
    .bind(false)
    .bind("2026-01-01T00:00:00Z")
    .bind("2026-01-01T00:00:00Z")
    .execute(pool)
    .await
    .unwrap();
}

fn make_bus(pool: &SqlitePool) -> EventBus {
    EventBus::with_pool(pool.clone())
}

#[tokio::test]
async fn write_creates_row_and_file() {
    let pool = setup().await;
    insert_project(&pool, "proj-w1").await;
    let bus = make_bus(&pool);
    let dir = tempfile::tempdir().unwrap();

    let path = write(
        &pool,
        &bus,
        WriteManifestParams {
            project_id: "proj-w1",
            reason: DtoManifestReason::Created,
            project_root: dir.path(),
            lifecycle_state: "setup_incomplete",
            source_map: None,
            calibration: None,
            workflow_profile: None,
        },
    )
    .await
    .unwrap();

    assert!(path.starts_with("notes/manifest-"));
    // Verify file exists on disk.
    let abs = dir.path().join(&path);
    assert!(abs.exists(), "manifest file should exist at {}", abs.display());
    // Verify DB row.
    let (rows, _) = list_manifests_for_project(&pool, "proj-w1", None, 10).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].reason, "created");
}

#[tokio::test]
async fn list_returns_newest_first() {
    let pool = setup().await;
    insert_project(&pool, "proj-list").await;
    let bus = make_bus(&pool);
    let dir = tempfile::tempdir().unwrap();

    for _ in 0..3 {
        write(
            &pool,
            &bus,
            WriteManifestParams {
                project_id: "proj-list",
                reason: DtoManifestReason::SourceChange,
                project_root: dir.path(),
                lifecycle_state: "ready",
                source_map: None,
                calibration: None,
                workflow_profile: None,
            },
        )
        .await
        .unwrap();
        // Tiny sleep to ensure timestamp ordering.
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }

    let resp = list(
        &pool,
        ManifestListRequest { project_id: "proj-list".to_owned(), cursor: None, limit: Some(10) },
    )
    .await
    .unwrap();
    assert_eq!(resp.manifests.len(), 3);
    // Newest first: timestamps should be descending.
    let ts: Vec<&str> = resp.manifests.iter().map(|m| m.timestamp.as_str()).collect();
    assert!(ts[0] >= ts[1] && ts[1] >= ts[2]);
}

#[tokio::test]
async fn get_returns_manifest_not_found() {
    let pool = setup().await;
    let err = get(&pool, "no-such-id").await.unwrap_err();
    assert_eq!(err.code, "manifest.not_found");
}

#[tokio::test]
async fn get_returns_manifest_body() {
    let pool = setup().await;
    insert_project(&pool, "proj-get").await;
    let bus = make_bus(&pool);
    let dir = tempfile::tempdir().unwrap();

    let path = write(
        &pool,
        &bus,
        WriteManifestParams {
            project_id: "proj-get",
            reason: DtoManifestReason::Created,
            project_root: dir.path(),
            lifecycle_state: "ready",
            source_map: None,
            calibration: None,
            workflow_profile: None,
        },
    )
    .await
    .unwrap();

    let (rows, _) = list_manifests_for_project(&pool, "proj-get", None, 1).await.unwrap();
    let manifest_id = rows[0].id.clone();
    let _ = path; // used above

    let resp = get(&pool, &manifest_id).await.unwrap();
    assert_eq!(resp.manifest.body.lifecycle_state, "ready");
}

#[tokio::test]
async fn write_embeds_notes_snapshot() {
    let pool = setup().await;
    insert_project(&pool, "proj-notes").await;
    // Insert a note for the project.
    persistence_plans::repositories::project_notes::upsert_note(
        &pool,
        "note-001",
        "proj-notes",
        "My telescope notes",
    )
    .await
    .unwrap();

    let bus = make_bus(&pool);
    let dir = tempfile::tempdir().unwrap();

    write(
        &pool,
        &bus,
        WriteManifestParams {
            project_id: "proj-notes",
            reason: DtoManifestReason::Created,
            project_root: dir.path(),
            lifecycle_state: "ready",
            source_map: None,
            calibration: None,
            workflow_profile: None,
        },
    )
    .await
    .unwrap();

    let (rows, _) = list_manifests_for_project(&pool, "proj-notes", None, 1).await.unwrap();
    let body: ManifestBody = serde_json::from_str(&rows[0].body_json).unwrap();
    assert_eq!(body.notes.as_deref(), Some("My telescope notes"));
}

// ── T027: spawn_workflow_run_subscriber integration test (FR-008) ─────────

#[tokio::test]
async fn workflow_run_subscriber_generates_and_persists_manifest() {
    // Arrange: in-memory DB with a real project row.
    let pool = setup().await;
    let dir = tempfile::tempdir().unwrap();
    // Insert project whose path points to our temp dir.
    sqlx::query(
        "INSERT INTO projects (id, name, tool, lifecycle, path, notes, channel_drift, created_at, updated_at) \
         VALUES (?,?,?,?,?,?,?,?,?)",
    )
    .bind("proj-sub-1")
    .bind("SubTest")
    .bind("PixInsight")
    .bind("ready")
    .bind(dir.path().to_str().unwrap())
    .bind::<Option<String>>(None)
    .bind(false)
    .bind("2026-01-01T00:00:00Z")
    .bind("2026-01-01T00:00:00Z")
    .execute(&pool)
    .await
    .unwrap();

    let bus = make_bus(&pool);

    // Spawn the subscriber (it listens on the bus).
    let _handle = spawn_workflow_run_subscriber(pool.clone(), bus.clone());

    // Act: publish a workflow.run_completed event.
    let _ = bus
        .publish(
            "workflow.run_completed",
            audit::event_bus::Source::System,
            serde_json::json!({
                "projectId": "proj-sub-1",
                "toolId": "pixinsight",
                "toolLaunchId": "tl-sub-1",
                "completedAt": "2026-06-01T10:00:00Z",
                "artifactIds": [],
            }),
        )
        .await;

    // Assert: manifest row appears within a short timeout.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        let (rows, _) = list_manifests_for_project(&pool, "proj-sub-1", None, 10).await.unwrap();
        if !rows.is_empty() {
            // Verify reason and file existence.
            assert_eq!(rows[0].reason, "workflow_run");
            let abs_path = dir.path().join(&rows[0].path);
            assert!(abs_path.exists(), "manifest file should exist at {}", abs_path.display());
            // #740: lifecycle_state must be the project's REAL lifecycle
            // ("ready", from the inserted row), never the hardcoded "unknown".
            let resp = get(&pool, &rows[0].id).await.unwrap();
            assert_eq!(resp.manifest.body.lifecycle_state, "ready");
            return; // success
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "manifest row not found within 2 s after workflow.run_completed event"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

/// A `Lagged` replay must never skip a durable event the live path never
/// delivered — regression test for the cursor-jump defect (astro-plan-hyk0).
///
/// The live branch used to advance the cursor with `max_event_id`, the
/// TABLE-WIDE max, rather than the row it had just handled. An event that
/// reached the table without reaching this subscriber therefore sat *below*
/// the new cursor and was never replayed, so its manifest was never written
/// — lost, not merely late.
///
/// Deterministic by ordering rather than by racing: the never-broadcast row
/// is inserted FIRST, so it always holds the lower `event_id`.
#[tokio::test]
async fn lag_replay_writes_the_manifest_for_an_event_the_live_path_never_saw() {
    let pool = setup().await;
    let dir = tempfile::tempdir().unwrap();
    for id in ["proj-lost", "proj-live"] {
        // `projects.path` is UNIQUE, so each project needs its own directory.
        let project_dir = dir.path().join(id);
        std::fs::create_dir_all(&project_dir).unwrap();
        sqlx::query(
            "INSERT INTO projects (id, name, tool, lifecycle, path, notes, channel_drift, created_at, updated_at) \
             VALUES (?,?,?,?,?,?,?,?,?)",
        )
        .bind(id)
        .bind(id)
        .bind("PixInsight")
        .bind("ready")
        .bind(project_dir.to_str().unwrap())
        .bind::<Option<String>>(None)
        .bind(false)
        .bind("2026-01-01T00:00:00Z")
        .bind("2026-01-01T00:00:00Z")
        .execute(&pool)
        .await
        .unwrap();
    }

    // Capacity 1 so a lag is reachable at all.
    let bus = EventBus::new(pool.clone(), 1);
    let _handle = spawn_workflow_run_subscriber(pool.clone(), bus.clone());

    // The event the subscriber can never see live: durable row, no broadcast.
    // Inserted first, so a jumped cursor would strand it.
    persistence_lifecycle::repositories::events::insert_event(
        &pool,
        "workflow.run_completed",
        "system",
        "2026-01-01T00:00:00Z",
        &serde_json::json!({
            "projectId": "proj-lost",
            "toolId": "pixinsight",
            "toolLaunchId": "tl-lost",
            "completedAt": "2026-06-01T10:00:00Z",
            "artifactIds": [],
        })
        .to_string(),
    )
    .await
    .unwrap();

    // A live event, which is what used to jump the cursor past the row above.
    let _ = bus
        .publish(
            "workflow.run_completed",
            audit::event_bus::Source::System,
            serde_json::json!({
                "projectId": "proj-live",
                "toolId": "pixinsight",
                "toolLaunchId": "tl-live",
                "completedAt": "2026-06-01T10:00:00Z",
                "artifactIds": [],
            }),
        )
        .await;

    // Wait for the live one to be handled, so the cursor logic has run.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        let (rows, _) = list_manifests_for_project(&pool, "proj-live", None, 10).await.unwrap();
        if !rows.is_empty() {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "live manifest not written in time");
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }

    // Force a lag: two broadcasts with no await between them, so the
    // subscriber cannot drain the channel in between.
    let _ = bus.broadcast_only("tick.heartbeat");
    let _ = bus.broadcast_only("tick.heartbeat");

    // The replay must reach the stranded row and write ITS manifest.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        let (rows, _) = list_manifests_for_project(&pool, "proj-lost", None, 10).await.unwrap();
        if !rows.is_empty() {
            return; // success
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the lag replay never wrote a manifest for the event the live path \
             never saw: the cursor jumped past it"
        );
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
}

/// #740: a project with a linked source (and a calibration assignment for
/// that source's session) must produce a manifest whose body actually
/// documents them, not `source_map: null, calibration: null` forever.
#[tokio::test]
async fn workflow_run_subscriber_documents_source_map_and_calibration() {
    let pool = setup().await;
    let dir = tempfile::tempdir().unwrap();
    sqlx::query(
        "INSERT INTO projects (id, name, tool, lifecycle, path, notes, channel_drift, created_at, updated_at) \
         VALUES (?,?,?,?,?,?,?,?,?)",
    )
    .bind("proj-snap-1")
    .bind("SnapTest")
    .bind("PixInsight")
    .bind("ready")
    .bind(dir.path().to_str().unwrap())
    .bind::<Option<String>>(None)
    .bind(false)
    .bind("2026-01-01T00:00:00Z")
    .bind("2026-01-01T00:00:00Z")
    .execute(&pool)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO project_sources (id, project_id, inventory_session_id, name_snapshot, frames_snapshot, filter_snapshot, exposure_snapshot, linked_at)
         VALUES ('src-1', 'proj-snap-1', 'sess-1', 'M31 Lum', 42, 'L', '300', '2026-01-01T00:00:00Z')",
    )
    .execute(&pool)
    .await
    .unwrap();

    persistence_calibration::repositories::calibration_assignment::upsert(
        &pool,
        persistence_calibration::repositories::calibration_assignment::UpsertParams {
            id: "calib-1",
            session_id: "sess-1",
            calibration_type: "dark",
            master_id: "master-1",
            confidence: 0.95,
            was_override: false,
            mismatched_dimensions: &[],
            assigned_at: None,
        },
    )
    .await
    .unwrap();

    let bus = make_bus(&pool);
    let _handle = spawn_workflow_run_subscriber(pool.clone(), bus.clone());
    let _ = bus
        .publish(
            "workflow.run_completed",
            audit::event_bus::Source::System,
            serde_json::json!({
                "projectId": "proj-snap-1",
                "toolId": "pixinsight",
                "toolLaunchId": "tl-snap-1",
                "completedAt": "2026-06-01T10:00:00Z",
                "artifactIds": [],
            }),
        )
        .await;

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        let (rows, _) = list_manifests_for_project(&pool, "proj-snap-1", None, 10).await.unwrap();
        if !rows.is_empty() {
            let resp = get(&pool, &rows[0].id).await.unwrap();
            let source_map = resp.manifest.body.source_map.expect("source_map must be populated").0;
            assert_eq!(source_map[0]["name"], "M31 Lum");
            let calibration =
                resp.manifest.body.calibration.expect("calibration must be populated").0;
            assert_eq!(calibration[0]["calibrationType"], "dark");
            assert_eq!(calibration[0]["masterId"], "master-1");
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "manifest row not found within 2 s after workflow.run_completed event"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn list_pagination_works() {
    let pool = setup().await;
    insert_project(&pool, "proj-pag").await;
    let bus = make_bus(&pool);
    let dir = tempfile::tempdir().unwrap();

    for i in 0..55u32 {
        write(
            &pool,
            &bus,
            WriteManifestParams {
                project_id: "proj-pag",
                reason: DtoManifestReason::SourceChange,
                project_root: dir.path(),
                lifecycle_state: "ready",
                source_map: None,
                calibration: None,
                workflow_profile: None,
            },
        )
        .await
        .unwrap();
        let _ = i;
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    }

    let resp1 = list(
        &pool,
        ManifestListRequest { project_id: "proj-pag".to_owned(), cursor: None, limit: Some(50) },
    )
    .await
    .unwrap();
    assert_eq!(resp1.manifests.len(), 50);
    assert!(resp1.next_cursor.is_some(), "should have next cursor");

    let resp2 = list(
        &pool,
        ManifestListRequest {
            project_id: "proj-pag".to_owned(),
            cursor: resp1.next_cursor.clone(),
            limit: Some(50),
        },
    )
    .await
    .unwrap();
    assert_eq!(resp2.manifests.len(), 5);
    assert!(resp2.next_cursor.is_none());
}

// ── FR-005: export copy is audited ────────────────────────────────────────

async fn insert_project_at(pool: &SqlitePool, id: &str, root: &Path) {
    sqlx::query(
        "INSERT INTO projects (id, name, tool, lifecycle, path, notes, channel_drift, created_at, updated_at) \
         VALUES (?,?,?,?,?,?,?,?,?)",
    )
    .bind(id)
    .bind("Export")
    .bind("PixInsight")
    .bind("ready")
    .bind(root.to_string_lossy().into_owned())
    .bind::<Option<String>>(None)
    .bind(false)
    .bind("2026-01-01T00:00:00Z")
    .bind("2026-01-01T00:00:00Z")
    .execute(pool)
    .await
    .unwrap();
}

/// The authoritative `audit_log_entry` rows for exports, oldest first,
/// each payload with the row's `outcome` column added.
async fn export_events(pool: &SqlitePool) -> Vec<serde_json::Value> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT outcome, payload FROM audit_log_entry WHERE trigger = ? ORDER BY rowid",
    )
    .bind(TOPIC_MANIFEST_EXPORT_COPY)
    .fetch_all(pool)
    .await
    .unwrap();
    rows.into_iter()
        .map(|(outcome, p)| {
            let mut v: serde_json::Value = serde_json::from_str(&p).unwrap();
            v["auditOutcome"] = outcome.into();
            v
        })
        .collect()
}

async fn written_manifest(pool: &SqlitePool, bus: &EventBus, root: &Path) -> String {
    insert_project_at(pool, "proj-exp", root).await;
    write(
        pool,
        bus,
        WriteManifestParams {
            project_id: "proj-exp",
            reason: DtoManifestReason::Created,
            project_root: root,
            lifecycle_state: "ready",
            source_map: None,
            calibration: None,
            workflow_profile: None,
        },
    )
    .await
    .unwrap();
    let (rows, _) = list_manifests_for_project(pool, "proj-exp", None, 10).await.unwrap();
    rows[0].id.clone()
}

#[tokio::test]
async fn export_copy_writes_file_and_records_success() {
    let pool = setup().await;
    let bus = make_bus(&pool);
    let root = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let id = written_manifest(&pool, &bus, root.path()).await;

    let out = export_copy(&pool, &bus, &id, dest.path()).await.unwrap();

    let copied = std::path::PathBuf::from(&out);
    assert_eq!(copied.parent(), Some(dest.path().canonicalize().unwrap().as_path()));
    assert!(copied.file_name().unwrap().to_string_lossy().starts_with("manifest-"));
    assert!(std::fs::read_to_string(&copied).unwrap().contains("proj-exp"));
    let events = export_events(&pool).await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["auditOutcome"], "applied");
    assert_eq!(events[0]["outcome"], "success");
    assert_eq!(events[0]["manifestId"], id.as_str());
    assert_eq!(events[0]["destination"], out.as_str());
}

#[tokio::test]
async fn export_copy_to_missing_folder_records_failure() {
    let pool = setup().await;
    let bus = make_bus(&pool);
    let root = tempfile::tempdir().unwrap();
    let id = written_manifest(&pool, &bus, root.path()).await;
    let missing = root.path().join("no-such-folder");

    let err = export_copy(&pool, &bus, &id, &missing).await.unwrap_err();

    assert_eq!(err.code, "manifest.export_failed");
    let events = export_events(&pool).await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["auditOutcome"], "failed");
    assert_eq!(events[0]["outcome"], "failure");
    assert!(events[0]["error"].as_str().is_some_and(|e| !e.is_empty()));
}

#[tokio::test]
async fn export_copy_never_overwrites_and_records_failure() {
    let pool = setup().await;
    let bus = make_bus(&pool);
    let root = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let id = written_manifest(&pool, &bus, root.path()).await;
    let first = export_copy(&pool, &bus, &id, dest.path()).await.unwrap();
    std::fs::write(&first, "edited by hand").unwrap();

    let err = export_copy(&pool, &bus, &id, dest.path()).await.unwrap_err();

    assert_eq!(err.code, "manifest.export_exists");
    assert_eq!(std::fs::read_to_string(&first).unwrap(), "edited by hand");
    let outcomes: Vec<_> =
        export_events(&pool).await.iter().map(|e| e["outcome"].clone()).collect();
    assert_eq!(outcomes, vec!["success", "failure"]);
}

#[tokio::test]
async fn export_copy_of_unknown_manifest_records_failure() {
    let pool = setup().await;
    let bus = make_bus(&pool);
    let dest = tempfile::tempdir().unwrap();

    let err = export_copy(&pool, &bus, "nope", dest.path()).await.unwrap_err();

    assert_eq!(err.code, "manifest.not_found");
    let events = export_events(&pool).await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["outcome"], "failure");
}

#[tokio::test]
async fn export_copy_to_relative_folder_records_failure() {
    let pool = setup().await;
    let bus = make_bus(&pool);
    let root = tempfile::tempdir().unwrap();
    let id = written_manifest(&pool, &bus, root.path()).await;

    let err = export_copy(&pool, &bus, &id, Path::new("exports")).await.unwrap_err();

    assert_eq!(err.code, "path.invalid");
    let events = export_events(&pool).await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["auditOutcome"], "failed");
    assert_eq!(events[0]["projectId"], "proj-exp");
}

#[tokio::test]
async fn export_copy_names_the_unaudited_copy_when_the_audit_entry_fails() {
    let pool = setup().await;
    let bus = make_bus(&pool);
    let root = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let id = written_manifest(&pool, &bus, root.path()).await;
    sqlx::query(
        "CREATE TRIGGER refuse_audit BEFORE INSERT ON audit_log_entry \
         BEGIN SELECT RAISE(ABORT, 'audit store unavailable'); END",
    )
    .execute(&pool)
    .await
    .unwrap();

    let err = export_copy(&pool, &bus, &id, dest.path()).await.unwrap_err();

    assert_eq!(err.code, "internal");
    let left: Vec<_> = std::fs::read_dir(dest.path()).unwrap().map(|e| e.unwrap().path()).collect();
    assert_eq!(left.len(), 1);
    assert!(err.message.contains(&*left[0].file_name().unwrap().to_string_lossy()));
    assert!(err.message.contains("unaudited copy was written to"));
    let source = std::fs::read_dir(root.path().join("notes"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.file_name() == left[0].file_name())
        .unwrap();
    assert_eq!(std::fs::read(&left[0]).unwrap(), std::fs::read(source).unwrap());
}

#[tokio::test]
async fn export_copy_refuses_a_linked_manifest_and_records_failure() {
    let pool = setup().await;
    let bus = make_bus(&pool);
    let root = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let id = written_manifest(&pool, &bus, root.path()).await;
    let (rel,): (String,) = sqlx::query_as("SELECT path FROM manifests WHERE id = ?")
        .bind(&id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let manifest = root.path().join(&rel);
    let elsewhere = root.path().join("unrelated.txt");
    std::fs::write(&elsewhere, "unrelated bytes").unwrap();
    std::fs::remove_file(&manifest).unwrap();
    fs_pathsafe::create_symlink(&elsewhere, &manifest).unwrap();

    let err = export_copy(&pool, &bus, &id, dest.path()).await.unwrap_err();

    assert_eq!(err.code, "manifest.export_failed");
    assert_eq!(std::fs::read_dir(dest.path()).unwrap().count(), 0);
    let events = export_events(&pool).await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["auditOutcome"], "failed");
    assert_eq!(events[0]["outcome"], "failure");
}

#[tokio::test]
async fn export_copy_refuses_a_manifest_outside_the_notes_folder() {
    let pool = setup().await;
    let bus = make_bus(&pool);
    let root = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let id = written_manifest(&pool, &bus, root.path()).await;
    std::fs::write(root.path().join("elsewhere.md"), "unrelated").unwrap();
    sqlx::query("UPDATE manifests SET path = 'elsewhere.md' WHERE id = ?")
        .bind(&id)
        .execute(&pool)
        .await
        .unwrap();

    let err = export_copy(&pool, &bus, &id, dest.path()).await.unwrap_err();

    assert_eq!(err.code, "manifest.export_failed");
    assert_eq!(std::fs::read_dir(dest.path()).unwrap().count(), 0);
    assert_eq!(export_events(&pool).await[0]["outcome"], "failure");
}

// ── FR-006: onboarding detects existing manifests ─────────────────────────

#[tokio::test]
async fn detect_existing_checks_the_type_of_matching_names_only() {
    let unreadable = || async { Err(std::io::Error::other("stat failed")) };

    assert!(!is_listed_manifest("notes.md", unreadable()).await.unwrap());
    assert!(is_listed_manifest("manifest-a.md", unreadable()).await.is_err());
    assert!(is_listed_manifest("manifest-a.MD", async { Ok(true) }).await.unwrap());
    assert!(!is_listed_manifest("manifest-a.md", async { Ok(false) }).await.unwrap());
}

#[tokio::test]
async fn detect_existing_reports_an_unreadable_notes_folder_as_a_scan_failure() {
    let pool = setup().await;
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("notes"), "not a folder").unwrap();

    let err = detect_existing(&pool, &root.path().to_string_lossy()).await.unwrap_err();

    assert_eq!(err.code, "manifest.scan_failed");
}

#[tokio::test]
async fn detect_existing_keeps_a_database_error_from_the_root_lookup() {
    let pool = setup().await;
    sqlx::query("DROP TABLE registered_sources").execute(&pool).await.unwrap();

    let err = detect_existing(&pool, "projects/m31").await.unwrap_err();

    assert_eq!(err.code, "internal");
}

#[tokio::test]
async fn detect_existing_lists_only_manifest_markdown_in_notes() {
    let pool = setup().await;
    let root = tempfile::tempdir().unwrap();
    let notes = root.path().join("notes");
    std::fs::create_dir_all(&notes).unwrap();
    for f in ["manifest-b.md", "manifest-a.md", "notes.md", "manifest-c.txt"] {
        std::fs::write(notes.join(f), "x").unwrap();
    }
    std::fs::create_dir(notes.join("manifest-dir.md")).unwrap();

    let found = detect_existing(&pool, &root.path().to_string_lossy()).await.unwrap();

    assert_eq!(found.files, vec!["notes/manifest-a.md", "notes/manifest-b.md"]);
    assert_eq!(found.skipped, Vec::<SkippedManifest>::new());
}

#[tokio::test]
async fn detect_existing_is_empty_for_a_new_folder() {
    let pool = setup().await;
    let root = tempfile::tempdir().unwrap();

    let found = detect_existing(&pool, &root.path().join("fresh").to_string_lossy()).await.unwrap();

    assert_eq!(found, ExistingManifests::default());
}

// Linux: macOS file systems refuse names that are not valid UTF-8.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn detect_existing_skips_a_manifest_whose_name_is_not_utf8() {
    use std::os::unix::ffi::OsStrExt;
    let pool = setup().await;
    let root = tempfile::tempdir().unwrap();
    let notes = root.path().join("notes");
    std::fs::create_dir_all(&notes).unwrap();
    std::fs::write(notes.join("manifest-a.md"), "x").unwrap();
    // Two names that render the same lossily.
    for raw in [&b"manifest-\xff.md"[..], &b"manifest-\xfe.md"[..]] {
        std::fs::write(notes.join(std::ffi::OsStr::from_bytes(raw)), "x").unwrap();
    }

    let found = detect_existing(&pool, &root.path().to_string_lossy()).await.unwrap();

    assert_eq!(found.files, vec!["notes/manifest-a.md"]);
    // Same display, distinct stable ids from the raw bytes.
    let skipped = |id: &str| SkippedManifest::NameNotUtf8 {
        display: "manifest-\u{fffd}.md".into(),
        id: id.into(),
    };
    assert_eq!(
        found.skipped,
        vec![skipped("6d616e69666573742dfe2e6d64"), skipped("6d616e69666573742dff2e6d64")]
    );
}

#[cfg(unix)]
#[test]
fn export_refuses_a_notes_folder_that_is_a_link() {
    let root = tempfile::tempdir().unwrap();
    let real = tempfile::tempdir().unwrap();
    std::fs::write(real.path().join("manifest-a.md"), "outside").unwrap();
    std::os::unix::fs::symlink(real.path(), root.path().join("notes")).unwrap();

    let err = open_confined_manifest(root.path(), "notes/manifest-a.md").unwrap_err();

    assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
}

#[test]
fn a_manifest_path_must_be_one_plain_file_directly_in_notes() {
    for rel in ["notes", "notes/a/b.md", "notes/../b.md", "../notes/b.md", "other/b.md", "b.md"] {
        assert_eq!(
            manifest_file_name(rel).unwrap_err().kind(),
            std::io::ErrorKind::InvalidInput,
            "{rel}"
        );
    }
    assert_eq!(manifest_file_name("notes/b.md").unwrap(), "b.md");
}

/// A drive-prefixed leaf parses as a prefix on its own, and `join` would
/// then drop `notes`. The check runs on the name, with no file opened.
#[cfg(windows)]
#[test]
fn a_drive_prefixed_manifest_name_is_refused_before_any_join() {
    for rel in ["notes/C:", "notes/C:b.md"] {
        assert_eq!(
            manifest_file_name(rel).unwrap_err().kind(),
            std::io::ErrorKind::InvalidInput,
            "{rel}"
        );
    }
}

#[test]
fn export_refuses_a_directory_named_as_the_manifest() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join("notes/manifest-a.md")).unwrap();

    let err = open_confined_manifest(root.path(), "notes/manifest-a.md").unwrap_err();

    assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
}

#[test]
fn export_opens_a_regular_manifest_in_notes() {
    use std::io::Read;
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("notes")).unwrap();
    std::fs::write(root.path().join("notes/manifest-a.md"), "inside").unwrap();

    let mut text = String::new();
    open_confined_manifest(root.path(), "notes/manifest-a.md")
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();

    assert_eq!(text, "inside");
}

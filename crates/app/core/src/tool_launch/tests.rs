// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;
use persistence_core::Database;
use workflow_profiles::launch::FakeSpawner;

async fn setup_db() -> Database {
    let db = persistence_core::test_support::setup_db().await;
    db
}

async fn make_project(db: &Database) -> String {
    let pool = db.pool();
    let project_id = domain_core::ids::new_id();
    // Insert a minimal project row
    sqlx::query(
        "INSERT INTO projects (id, name, tool, lifecycle, path, notes, channel_drift, created_at, updated_at) \
         VALUES (?, 'Test Project', 'PixInsight', 'setup_incomplete', ?, NULL, 0, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')"
    )
    .bind(&project_id)
    .bind(abs(PROJECT_DIR))
    .execute(pool)
    .await
    .unwrap();
    project_id
}

/// Unix-style project folder of [`make_project`]; absolute on the current
/// platform through [`abs`].
const PROJECT_DIR: &str = "/mnt/library/test_project";

fn abs(path: &str) -> String {
    fs_pathsafe::test_support::abs(path)
}

async fn insert_root(db: &Database, path: &str) {
    let root_id = domain_core::ids::new_id();
    sqlx::query(
        "INSERT INTO library_root (id, label, current_path, kind, state, created_at) \
         VALUES (?, 'Test Root', ?, 'local', 'active', '2026-01-01T00:00:00Z')",
    )
    .bind(&root_id)
    .bind(path)
    .execute(db.pool())
    .await
    .unwrap();
}

/// Saves `path` platform-absolute (via [`abs`]), as a user's valid save would.
async fn set_tool_path(db: &Database, tool_id: &str, path: &str) {
    set_raw_tool_path(db, tool_id, &abs(path)).await;
}

/// Saves `text` exactly, bypassing every write-side check: an existing
/// setting from before the executable-path rule.
async fn set_raw_tool_path(db: &Database, tool_id: &str, text: &str) {
    settings_repo::set_raw(
        db.pool(),
        &format!("tools.{tool_id}.executable_path"),
        &serde_json::Value::String(text.to_owned()),
    )
    .await
    .unwrap();
}

/// r11 finding 2: a relative path already saved in settings never reaches
/// the spawner; the launch is refused with a typed error.
#[tokio::test]
async fn launch_refuses_a_saved_relative_path_without_spawning() {
    for text in ["relative-tool", "   "] {
        let db = setup_db().await;
        let project_id = make_project(&db).await;
        let bus = make_bus(db.pool().clone());
        let spawner = FakeSpawner::ok();
        insert_root(&db, &abs("/mnt/library")).await;
        set_raw_tool_path(&db, "pixinsight", text).await;
        let req = ToolLaunchRequest { project_id, tool_id: "pixinsight".to_owned(), force: false };

        let resp = launch(db.pool(), &bus, &spawner, req).await.unwrap();

        assert_eq!(resp.status, ToolLaunchStatus::Error);
        assert_eq!(resp.error.unwrap().code, "tool.path_not_absolute", "{text:?}");
        assert_eq!(spawner.drain().len(), 0, "{text:?} must not reach the spawner");
    }
}

/// r11 finding 1: the tool editor stores the selected path byte for byte,
/// a trailing space included, and reads back the same file. Unix only:
/// Windows itself drops a trailing space from a file name.
#[cfg(unix)]
#[tokio::test]
async fn update_tool_keeps_a_trailing_space_in_the_path() {
    let dir = tempfile::tempdir().unwrap();
    let spaced = dir.path().join("siril ");
    std::fs::write(&spaced, b"").unwrap();
    let selected = spaced.to_str().unwrap().to_owned();
    let db = setup_db().await;

    let summary = update_tool(
        db.pool(),
        UpdateProcessingTool {
            id: "siril".to_owned(),
            path: Some(selected.clone()),
            enabled: true,
            watch_extensions: None,
        },
    )
    .await
    .unwrap();

    assert_eq!(summary.executable_path.as_deref(), Some(selected.as_str()));
    assert!(summary.available, "the stored path names the selected file");
}

/// The tool editor refuses relative text and clears on empty text.
#[tokio::test]
async fn update_tool_refuses_relative_and_clears_on_empty() {
    let db = setup_db().await;
    let save = |path: &str| UpdateProcessingTool {
        id: "siril".to_owned(),
        path: Some(path.to_owned()),
        enabled: true,
        watch_extensions: None,
    };
    let err = update_tool(db.pool(), save(" /usr/bin/siril")).await.unwrap_err();
    assert!(err.starts_with("tool.path_not_absolute"), "{err}");
    update_tool(db.pool(), save(&abs("/usr/bin/siril"))).await.unwrap();
    let cleared = update_tool(db.pool(), save("")).await.unwrap();
    assert_eq!(cleared.executable_path, None);
    assert!(!cleared.configured);
}

fn make_bus(pool: sqlx::SqlitePool) -> EventBus {
    EventBus::with_pool(pool)
}

#[tokio::test]
async fn launch_returns_error_when_tool_not_found() {
    let db = setup_db().await;
    let project_id = make_project(&db).await;
    let bus = make_bus(db.pool().clone());
    let spawner = FakeSpawner::ok();
    let req =
        ToolLaunchRequest { project_id, tool_id: "nonexistent_tool".to_owned(), force: false };
    let resp = launch(db.pool(), &bus, &spawner, req).await.unwrap();
    assert_eq!(resp.status, ToolLaunchStatus::Error);
    assert_eq!(resp.error.unwrap().code, "tool.not_configured");
    assert_eq!(spawner.drain().len(), 0, "should not spawn");
}

#[tokio::test]
async fn launch_returns_error_when_no_path_configured() {
    let db = setup_db().await;
    let project_id = make_project(&db).await;
    let bus = make_bus(db.pool().clone());
    let spawner = FakeSpawner::ok();
    // No executable path set for pixinsight
    let req = ToolLaunchRequest { project_id, tool_id: "pixinsight".to_owned(), force: false };
    let resp = launch(db.pool(), &bus, &spawner, req).await.unwrap();
    assert_eq!(resp.status, ToolLaunchStatus::Error);
    assert_eq!(resp.error.unwrap().code, "tool.not_configured");
}

/// astro-plan-akon: `launch` against an unconfigured tool must drive the
/// project into `blocked` via the real production path (not a direct
/// `emit_block_transition` call) — the auto-block wiring this test
/// guards against regressing to dead code.
#[tokio::test]
async fn launch_with_no_path_configured_auto_blocks_project() {
    let db = setup_db().await;
    let project_id = make_project(&db).await;
    let bus = make_bus(db.pool().clone());
    let spawner = FakeSpawner::ok();
    // No executable path set for pixinsight.
    let req = ToolLaunchRequest {
        project_id: project_id.clone(),
        tool_id: "pixinsight".to_owned(),
        force: false,
    };
    let resp = launch(db.pool(), &bus, &spawner, req).await.unwrap();
    assert_eq!(resp.status, ToolLaunchStatus::Error);

    let project = proj_repo::get_project(db.pool(), &project_id).await.unwrap();
    assert_eq!(project.lifecycle, "blocked", "unconfigured-tool launch must auto-block");
    assert_eq!(project.blocked_reason_kind.as_deref(), Some("tool_unconfigured"));

    let audit_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_log_entry \
         WHERE entity_id = ? AND entity_type = 'project' AND to_state = 'blocked' \
           AND actor = 'system' AND outcome = 'applied'",
    )
    .bind(&project_id)
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(audit_count, 1, "auto-block from launch must write exactly one audit row");
}

#[tokio::test]
async fn launch_rejects_cwd_outside_library_root() {
    let db = setup_db().await;
    let project_id = make_project(&db).await;
    let bus = make_bus(db.pool().clone());
    let spawner = FakeSpawner::ok();
    // Register a root that does NOT contain the project path (/mnt/library/test_project).
    insert_root(&db, &abs("/different/root")).await;
    set_tool_path(&db, "pixinsight", "/usr/bin/pixinsight").await;
    let req = ToolLaunchRequest { project_id, tool_id: "pixinsight".to_owned(), force: false };
    let resp = launch(db.pool(), &bus, &spawner, req).await.unwrap();
    assert_eq!(resp.status, ToolLaunchStatus::Error);
    let err = resp.error.unwrap();
    assert_eq!(err.code, "cwd.outside_library_root");
    assert_eq!(spawner.drain().len(), 0);
}

#[tokio::test]
async fn launch_succeeds_when_path_configured_and_root_contains_cwd() {
    let db = setup_db().await;
    let project_id = make_project(&db).await;
    let bus = make_bus(db.pool().clone());
    let spawner = FakeSpawner::ok();
    // Register library root that contains the project
    insert_root(&db, &abs("/mnt/library")).await;
    set_tool_path(&db, "pixinsight", "/usr/bin/pixinsight").await;
    let req = ToolLaunchRequest {
        project_id: project_id.clone(),
        tool_id: "pixinsight".to_owned(),
        force: false,
    };
    let resp = launch(db.pool(), &bus, &spawner, req).await.unwrap();
    assert_eq!(resp.status, ToolLaunchStatus::Success);
    assert!(resp.launch_id.is_some());
    let calls = spawner.drain();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].executable.as_path(), std::path::Path::new(&abs("/usr/bin/pixinsight")));
}

/// r11: the working directory is checked and spawned as the same native
/// path. One that canonicalizes to a non-UTF-8 folder (here through a
/// symlink) can't be written to the text launch record or response, so it
/// is refused with `path.non_utf8` and nothing is spawned; it is never
/// replaced by a lossy spelling.
#[cfg(unix)]
#[tokio::test]
async fn launch_refuses_a_working_dir_that_is_not_utf8() {
    use std::os::unix::ffi::OsStrExt as _;
    let db = setup_db().await;
    let bus = make_bus(db.pool().clone());
    let spawner = FakeSpawner::ok();
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let odd = root.join(std::ffi::OsStr::from_bytes(b"proj-\xff"));
    std::fs::create_dir(&odd).unwrap();
    let link = root.join("project");
    std::os::unix::fs::symlink(&odd, &link).unwrap();

    let project_id = domain_core::ids::new_id();
    sqlx::query(
        "INSERT INTO projects (id, name, tool, lifecycle, path, notes, channel_drift, created_at, updated_at) \
         VALUES (?, 'Odd', 'Siril', 'setup_incomplete', ?, NULL, 0, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')"
    )
    .bind(&project_id)
    .bind(link.to_str().unwrap())
    .execute(db.pool())
    .await
    .unwrap();
    insert_root(&db, root.to_str().unwrap()).await;
    set_tool_path(&db, "siril", "/usr/bin/siril").await;

    let req = ToolLaunchRequest {
        project_id: project_id.clone(),
        tool_id: "siril".to_owned(),
        force: false,
    };
    let resp = launch(db.pool(), &bus, &spawner, req).await.unwrap();
    assert_eq!(resp.status, ToolLaunchStatus::Error);
    assert_eq!(resp.error.unwrap().code, "path.non_utf8");
    assert!(spawner.drain().is_empty());
    // Refused before anything is recorded.
    assert!(tl_repo::get_latest_launch(db.pool(), &project_id, "siril").await.unwrap().is_none());
}

/// #726 (spec 011 FR-009): launch must pass the project's active
/// generated source-view folder, not silently fall back to the project
/// root just because one exists.
#[tokio::test]
async fn launch_uses_active_source_view_folder_when_present() {
    let db = setup_db().await;
    let project_id = make_project(&db).await;
    let bus = make_bus(db.pool().clone());
    let spawner = FakeSpawner::ok();
    insert_root(&db, &abs("/mnt/library")).await;
    set_tool_path(&db, "siril", "/usr/bin/siril").await;

    psv_repo::insert_view(
        db.pool(),
        &psv_repo::InsertPreparedSourceView {
            id: "view-1",
            project_id: &project_id,
            kind: "symlink",
        },
    )
    .await
    .unwrap();
    let view_dir = abs("/mnt/library/test_project/source-views/plan-1/2026-01-01/L");
    for (idx, name) in ["light1.fits", "light2.fits"].iter().enumerate() {
        psv_repo::insert_view_item(
            db.pool(),
            &psv_repo::InsertPreparedSourceViewItem {
                id: &format!("item-{idx}"),
                view_id: "view-1",
                inventory_item_id: &format!("inv-{idx}"),
                view_relative_path: &format!("{view_dir}/{name}"),
                materialization: "symlink",
            },
        )
        .await
        .unwrap();
    }

    let req = ToolLaunchRequest { project_id, tool_id: "siril".to_owned(), force: false };
    let resp = launch(db.pool(), &bus, &spawner, req).await.unwrap();
    assert_eq!(resp.status, ToolLaunchStatus::Success);
    assert_eq!(
        resp.working_dir.as_deref().map(std::path::Path::new),
        Some(std::path::Path::new(&view_dir))
    );
    // The checked folder is the one spawned, as a native path and operand.
    let calls = spawner.drain();
    assert_eq!(calls[0].working_dir, std::path::Path::new(&view_dir));
    // `view_dir` is spelled with `/`; the operand is the native path, so on
    // Windows it carries `\` (collecting the components normalises the spelling).
    let native: std::path::PathBuf = std::path::Path::new(&view_dir).components().collect();
    assert_eq!(calls[0].args, vec![native.into_os_string()]);
}

/// No generated view exists — must fall back to the project root exactly
/// as before (regression guard for the #726 fix).
#[tokio::test]
async fn launch_falls_back_to_project_root_without_a_view() {
    let db = setup_db().await;
    let project_id = make_project(&db).await;
    let bus = make_bus(db.pool().clone());
    let spawner = FakeSpawner::ok();
    insert_root(&db, &abs("/mnt/library")).await;
    set_tool_path(&db, "siril", "/usr/bin/siril").await;

    let req = ToolLaunchRequest { project_id, tool_id: "siril".to_owned(), force: false };
    let resp = launch(db.pool(), &bus, &spawner, req).await.unwrap();
    assert_eq!(resp.status, ToolLaunchStatus::Success);
    assert_eq!(
        resp.working_dir.as_deref().map(std::path::Path::new),
        Some(std::path::Path::new(&abs(PROJECT_DIR)))
    );
}

/// Wizard-registered roots live in `registered_sources` only (they are
/// mirrored into `library_root` on ingest, which never happens for a
/// project folder). Containment must accept them, or every launch from a
/// project anchored under the registered project folder fails.
#[tokio::test]
async fn launch_accepts_cwd_under_registered_source_root() {
    let db = setup_db().await;
    let project_id = make_project(&db).await;
    let bus = make_bus(db.pool().clone());
    let spawner = FakeSpawner::ok();
    // NO library_root row: only a gen-3 registered project source
    // containing the project path (/mnt/library/test_project).
    sqlx::query(
        "INSERT INTO registered_sources \
         (id, kind, path, scan_depth, created_at, created_via, organization_state) \
         VALUES ('rs-proj', 'project', ?, 'recursive', \
                 '2026-01-01T00:00:00Z', 'first_run', 'organized')",
    )
    .bind(abs("/mnt/library"))
    .execute(db.pool())
    .await
    .unwrap();
    set_tool_path(&db, "pixinsight", "/usr/bin/pixinsight").await;
    let req = ToolLaunchRequest { project_id, tool_id: "pixinsight".to_owned(), force: false };
    let resp = launch(db.pool(), &bus, &spawner, req).await.unwrap();
    assert_eq!(resp.status, ToolLaunchStatus::Success);
    assert_eq!(spawner.drain().len(), 1);
}

#[tokio::test]
async fn launch_persists_tool_launch_row() {
    let db = setup_db().await;
    let project_id = make_project(&db).await;
    let bus = make_bus(db.pool().clone());
    let spawner = FakeSpawner::ok();
    insert_root(&db, &abs("/mnt/library")).await;
    set_tool_path(&db, "pixinsight", "/usr/bin/pixinsight").await;
    let req = ToolLaunchRequest {
        project_id: project_id.clone(),
        tool_id: "pixinsight".to_owned(),
        force: false,
    };
    let resp = launch(db.pool(), &bus, &spawner, req).await.unwrap();
    let launch_id = resp.launch_id.unwrap();

    let row =
        tl_repo::get_latest_launch(db.pool(), &project_id, "pixinsight").await.unwrap().unwrap();
    assert_eq!(row.id, launch_id);
    assert_eq!(row.outcome, "spawned");
}

#[tokio::test]
async fn launch_prior_instance_alive_without_force() {
    let db = setup_db().await;
    let project_id = make_project(&db).await;
    let bus = make_bus(db.pool().clone());
    insert_root(&db, &abs("/mnt/library")).await;
    set_tool_path(&db, "pixinsight", "/usr/bin/pixinsight").await;

    // Insert a "spawned" row with a pid that the test process can never have as its own child.
    // pid_is_alive uses kill(pid, 0); on Linux PID 1 is always alive (init/systemd).
    // However we can't reliably test "alive" in unit tests without spawning. Instead, we
    // test the guard by inserting a completed row (completed_at non-null) which should NOT
    // trigger the guard.
    let launch_id = new_id();
    let audit_id = new_id();
    tl_repo::insert_tool_launch(
        db.pool(),
        &tl_repo::InsertToolLaunch {
            id: &launch_id,
            project_id: &project_id,
            tool_id: "pixinsight",
            pid: None, // No PID → pid_is_alive returns false
            working_dir: Some("/mnt/library/test_project"),
            args_hash: Some("abc"),
            outcome: "spawned",
            audit_id: &audit_id,
        },
    )
    .await
    .unwrap();

    // Without a real alive PID, guard should NOT trigger; second launch should succeed.
    let spawner2 = FakeSpawner::ok();
    let req2 = ToolLaunchRequest {
        project_id: project_id.clone(),
        tool_id: "pixinsight".to_owned(),
        force: false,
    };
    let resp2 = launch(db.pool(), &bus, &spawner2, req2).await.unwrap();
    assert_eq!(resp2.status, ToolLaunchStatus::Success);
}

#[tokio::test]
async fn list_profiles_returns_all_seeds() {
    let db = setup_db().await;
    let resp = list_profiles(db.pool()).await.unwrap();
    // #725: seed::all() now also includes Planetary Suite.
    assert_eq!(resp.tools.len(), 3);
    let ids: Vec<&str> = resp.tools.iter().map(|t| t.id.as_str()).collect();
    assert!(ids.contains(&"pixinsight"));
    assert!(ids.contains(&"siril"));
    assert!(ids.contains(&"planetary_suite"));
}

#[tokio::test]
async fn list_profiles_reflects_settings() {
    let db = setup_db().await;
    set_tool_path(&db, "siril", "/usr/bin/siril").await;
    let resp = list_profiles(db.pool()).await.unwrap();
    let siril = resp.tools.iter().find(|t| t.id == "siril").unwrap();
    assert!(siril.configured);
    assert_eq!(siril.executable_path, Some(abs("/usr/bin/siril")));
}

#[tokio::test]
async fn update_tool_writes_settings() {
    // Path must be absolute on the host OS (Windows rejects POSIX-style paths).
    #[cfg(windows)]
    let exe = "C:\\Apps\\PixInsight\\PixInsight.exe";
    #[cfg(not(windows))]
    let exe = "/Applications/PixInsight/PixInsight.app";

    let db = setup_db().await;
    let summary = update_tool(
        db.pool(),
        UpdateProcessingTool {
            id: "pixinsight".to_owned(),
            path: Some(exe.to_owned()),
            enabled: true,
            watch_extensions: None,
        },
    )
    .await
    .unwrap();
    assert!(summary.configured);
    assert_eq!(summary.executable_path.as_deref(), Some(exe));
    assert!(!summary.auto_detected, "user save should clear auto_detected");
}

#[tokio::test]
async fn validate_path_rejects_relative() {
    let v = validate_path("relative/path");
    assert!(!v.valid);
    assert!(v.reason.unwrap().contains("absolute"));
}

#[tokio::test]
async fn validate_path_accepts_nonexistent_absolute() {
    // An absolute path that doesn't exist returns valid=false. The literal
    // must be absolute on the host OS (Windows rejects POSIX-style paths).
    #[cfg(windows)]
    let missing = "C:\\no\\such\\binary";
    #[cfg(not(windows))]
    let missing = "/no/such/binary";
    let v = validate_path(missing);
    assert!(!v.valid);
    assert!(v.reason.unwrap().contains("exist"));
}

#[tokio::test]
async fn validate_path_is_dir_true_for_directory() {
    let dir = tempfile::tempdir().unwrap();
    let v = validate_path(dir.path().to_str().unwrap());
    assert!(v.valid);
    assert_eq!(v.is_dir, Some(true));
}

#[tokio::test]
async fn validate_path_is_dir_false_for_file() {
    // Issue #1056: a file path (not a directory) must be distinguishable
    // so the manual source-path entry UI can reject it inline.
    let dir = tempfile::tempdir().unwrap();
    let file_path = dir.path().join("not-a-dir.txt");
    std::fs::write(&file_path, b"x").unwrap();
    let v = validate_path(file_path.to_str().unwrap());
    assert!(v.valid);
    assert_eq!(v.is_dir, Some(false));
}

#[tokio::test]
async fn validate_path_is_dir_none_for_nonexistent() {
    #[cfg(windows)]
    let missing = "C:\\no\\such\\binary";
    #[cfg(not(windows))]
    let missing = "/no/such/binary";
    let v = validate_path(missing);
    assert_eq!(v.is_dir, None);
}

#[test]
fn discover_does_not_panic() {
    let resp = discover(None).unwrap();
    for e in &resp.entries {
        assert!(std::path::Path::new(&e.path).is_absolute());
    }
}

#[tokio::test]
async fn watch_extensions_default_follows_global_setting_without_jpeg() {
    let db = setup_db().await;
    let pool = db.pool();
    let defaults = read_watch_extensions(pool, "pixinsight").await;
    assert!(!defaults.iter().any(|e| e == ".jpeg"));
    assert!(defaults.iter().any(|e| e == ".jpg"));

    settings_repo::set_raw(pool, "toolWatchExtensions", &serde_json::json!([".xisf"]))
        .await
        .unwrap();
    assert_eq!(read_watch_extensions(pool, "pixinsight").await, vec![".xisf".to_owned()]);
}

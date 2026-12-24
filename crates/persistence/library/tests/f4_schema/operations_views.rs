// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

// ── Operations ───────────────────────────────────────────────────────────────

/// PREP-FR-19: one `PlateVault` operation per Project at a time; a Closing
/// Project only runs its archive transfer, a Closed one none.
#[tokio::test]
async fn one_active_operation_per_project_and_none_once_closed() {
    let mut f4 = F4::new().await;
    for kind in [
        ProjectOperationKind::Apply,
        ProjectOperationKind::CopyToOutput,
        ProjectOperationKind::CleanUp,
        ProjectOperationKind::Trash,
        ProjectOperationKind::Archive,
    ] {
        let name = serde_json::to_value(kind).unwrap().as_str().unwrap().to_owned();
        let id = f4.reserve(&name).await.unwrap();
        let error = f4.reserve("copy_to_output").await.unwrap_err();
        assert!(error.contains("UNIQUE"), "{error}");
        f4.settle_operation(&id).await;
    }
    let id = f4.reserve("apply").await.unwrap();
    f4.settle_operation(&id).await;
    refused(
        &mut f4.conn,
        "UPDATE project_operations SET state = 'active', settled_at = NULL WHERE id = ?1",
        &[&id],
        "settles once",
    )
    .await;

    for step in ["clean_up", "trash"] {
        f4.wrap_up(step, "skipped").await.unwrap();
    }
    f4.wrap_up("archive", "finished").await.unwrap();
    let error = f4.close("closing").await.unwrap_err();
    assert!(error.contains("snapshot"), "Close records its snapshot first: {error}");
    f4.snapshot().await;
    f4.close("closing").await.unwrap();
    let error = f4.reserve("apply").await.unwrap_err();
    assert!(error.contains("Closed Project takes no operation"), "{error}");
    let archive = f4.reserve("archive").await.unwrap();
    f4.settle_operation(&archive).await;
    f4.close("archived").await.unwrap();
    let error = f4.reserve("archive").await.unwrap_err();
    assert!(error.contains("Closed Project takes no operation"), "{error}");
}

// ── Lifecycle ────────────────────────────────────────────────────────────────

/// PRJ-FR-14/25, D-W97: Close records its snapshot after every Wrap up step,
/// the closing states only move forward, and a locked Project refuses edits.
/// Whether a Closed Project may reopen is the model's provisional
/// `ClosePolicy` alone (decision record section 2), which refuses it today.
#[tokio::test]
async fn close_needs_its_snapshot_and_wrap_up_and_a_closed_project_is_locked() {
    let mut f4 = F4::new().await;
    f4.admissible().await;
    f4.add_session().await.unwrap();
    let error = f4.wrap_up("trash", "skipped").await.unwrap_err();
    assert!(error.contains("Wrap up runs Clean up, Trash, then Archive"), "{error}");
    f4.wrap_up("clean_up", "finished").await.unwrap();
    f4.wrap_up("trash", "skipped").await.unwrap();
    f4.snapshot().await;
    let error = f4.close("closed").await.unwrap_err();
    assert!(error.contains("after every Wrap up step"), "{error}");
    f4.wrap_up("archive", "skipped").await.unwrap();
    let error = f4.close("closing").await.unwrap_err();
    assert!(error.contains("archive transfer"), "Closing runs an archive: {error}");
    f4.close("closed").await.unwrap();

    let error = f4.close("closing").await.unwrap_err();
    assert!(error.contains("closes forward"), "{error}");
    assert!(!ProjectLifecycle::Closed.can_become(ProjectLifecycle::Open), "no Reopen today");
    refused(
        &mut f4.conn,
        "UPDATE projects SET name = 'Renamed' WHERE id = ?1",
        &[&f4.project],
        "Closed Project is locked",
    )
    .await;
    refused(
        &mut f4.conn,
        "DELETE FROM project_sessions WHERE project_id = ?1",
        &[&f4.project],
        "Closed Project is locked",
    )
    .await;
    refused(
        &mut f4.conn,
        "UPDATE project_groups SET name = 'Renamed', name_key = 'renamed' WHERE project_id = ?1",
        &[&f4.project],
        "Closed Project is locked",
    )
    .await;
    refused(
        &mut f4.conn,
        "DELETE FROM project_goals WHERE project_id = ?1",
        &[&f4.project],
        "Closed Project is locked",
    )
    .await;
    refused(
        &mut f4.conn,
        "INSERT INTO project_hidden_goals (id, project_id, target_id, kind, channel, \
         goal_frames, quality_bars, position) \
         VALUES ('hidden', ?1, ?2, 'frame_count', 'Ha', 10, '[]', 0)",
        &[&f4.project, &f4.world.ngc.candidate.id.to_string()],
        "Closed Project is locked",
    )
    .await;
    refused(
        &mut f4.conn,
        "DELETE FROM project_wrap_up_steps WHERE project_id = ?1 AND step = 'archive'",
        &[&f4.project],
        "Closed Project is locked",
    )
    .await;
    refused(
        &mut f4.conn,
        "UPDATE project_snapshots SET taken_at = 'later' WHERE project_id = ?1",
        &[&f4.project],
        "snapshot is immutable",
    )
    .await;
    let lifecycle: String = sqlx::query_scalar("SELECT lifecycle FROM projects WHERE id = ?1")
        .bind(&f4.project)
        .fetch_one(&mut f4.conn)
        .await
        .unwrap();
    let parsed: ProjectLifecycle = serde_json::from_value(lifecycle.into()).unwrap();
    assert_eq!(parsed, ProjectLifecycle::Closed);
}

// ── View and Apply ───────────────────────────────────────────────────────────

/// PREP-FR-06/09, STO-FR-10, D-W81, D-W100, D-W110: one building, installed
/// and previous View per Project; entries are fixed once installed; links
/// only in Symlinks mode and never a hard link, so each Copies entry is its
/// own file; the journal moves forward; unreviewed leftovers hold the next
/// Apply.
#[tokio::test]
async fn manifests_entries_and_the_apply_journal_hold_their_invariants() {
    let mut f4 = F4::new().await;
    let apply = f4.reserve("apply").await.unwrap();
    f4.building(&apply, "1", "copies").await.unwrap();
    let error = f4.building(&apply, "2", "copies").await.unwrap_err();
    assert!(error.contains("UNIQUE"), "one building View: {error}");
    f4.entry("1", "0", "copy").await.unwrap();
    f4.entry("1", "1", "clone").await.unwrap();
    let error = f4.entry("1", "2", "symlink").await.unwrap_err();
    assert!(error.contains("Symlinks mode"), "{error}");
    let error = f4.entry("1", "3", "hardlink").await.unwrap_err();
    assert!(error.contains("placement IN ('symlink', 'copy', 'clone')"), "{error}");
    let linking: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM pragma_table_info('view_manifest_entries') \
         WHERE name = 'linked_seq') + (SELECT count(*) FROM sqlite_master \
         WHERE type = 'trigger' AND sql LIKE '%hard link%')",
    )
    .fetch_one(&mut f4.conn)
    .await
    .unwrap();
    assert_eq!(linking, 0, "no column or trigger places a hard link");

    let insert_journal = "INSERT INTO apply_operations (operation_id, project_id, generation, \
         phase, expected, updated_at) VALUES (?1, ?2, 1, 'reserved', '{}', ?3)";
    ok(&mut f4.conn, insert_journal, &[&apply, &f4.project, AT]).await;
    for phase in ApplyPhase::ORDER.iter().skip(1).take(7) {
        let name = serde_json::to_value(phase).unwrap().as_str().unwrap().to_owned();
        ok(
            &mut f4.conn,
            "UPDATE apply_operations SET phase = ?2 WHERE operation_id = ?1",
            &[&apply, &name],
        )
        .await;
    }
    refused(
        &mut f4.conn,
        "UPDATE apply_operations SET phase = 'building' WHERE operation_id = ?1",
        &[&apply],
        "moves forward",
    )
    .await;
    refused(
        &mut f4.conn,
        "UPDATE project_operations SET state = 'settled', settled_at = ?2 WHERE id = ?1",
        &[&apply, AT],
        "settles its journal first",
    )
    .await;
    refused(
        &mut f4.conn,
        "UPDATE apply_operations SET phase = 'settled', outcome = 'canceled', \
         settled_from = phase WHERE operation_id = ?1",
        &[&apply],
        "CHECK",
    )
    .await;
    f4.manifest_state("1", "installed").await.unwrap();
    let error = f4.entry("1", "4", "copy").await.unwrap_err();
    assert!(error.contains("fixed once built"), "{error}");
    ok(
        &mut f4.conn,
        "UPDATE apply_operations SET phase = 'settled', outcome = 'applied', \
         settled_from = phase, report = '{}' WHERE operation_id = ?1",
        &[&apply],
    )
    .await;
    f4.settle_operation(&apply).await;

    ok(
        &mut f4.conn,
        "INSERT INTO view_previous_items (project_id, path_key, reason, evidence, review, \
         operation_id, recorded_at) VALUES (?1, X'01', 'unticked_file', '{}', 'pending', ?2, ?3)",
        &[&f4.project, &apply, AT],
    )
    .await;
    let error = f4.reserve("apply").await.unwrap_err();
    assert!(error.contains("View (previous)/"), "{error}");
    let other = f4.reserve("copy_to_output").await.unwrap();
    f4.settle_operation(&other).await;
    ok(
        &mut f4.conn,
        "UPDATE view_previous_items SET review = 'kept', reviewed_at = ?2 WHERE project_id = ?1",
        &[&f4.project, AT],
    )
    .await;
    refused(
        &mut f4.conn,
        "UPDATE view_previous_items SET review = 'pending', reviewed_at = NULL WHERE project_id = ?1",
        &[&f4.project],
        "not asked about again",
    )
    .await;
    let second = f4.reserve("apply").await.unwrap();
    let error = f4.building(&second, "1", "symlinks").await.unwrap_err();
    assert!(error.contains("generation"), "generations only grow: {error}");
    f4.building(&second, "2", "symlinks").await.unwrap();
    f4.manifest_state("1", "previous").await.unwrap();
    f4.manifest_state("2", "installed").await.unwrap();
    let error = f4.manifest_state("1", "installed").await.unwrap_err();
    assert!(error.contains("View state"), "{error}");
}

/// A settled Failed or Canceled journal records one of the `ApplyStop` codes,
/// `canceled` exactly when the outcome is Canceled; an unknown code, a stop
/// without a code and a code that disagrees with the outcome are refused.
/// A wait for a tool is recorded only at `build_verified`, with when it
/// began, and a journal settles only with its report.
#[tokio::test]
async fn an_apply_journal_stops_with_a_known_code_that_agrees_with_its_outcome() {
    let mut f4 = F4::new().await;
    let apply = f4.reserve("apply").await.unwrap();
    f4.building(&apply, "1", "copies").await.unwrap();
    ok(
        &mut f4.conn,
        "INSERT INTO apply_operations (operation_id, project_id, generation, phase, expected, \
         updated_at) VALUES (?1, ?2, 1, 'reserved', '{}', ?3)",
        &[&apply, &f4.project, AT],
    )
    .await;
    let wait = "UPDATE apply_operations SET waiting_held = ?2, waiting_since = ?3 \
         WHERE operation_id = ?1";
    let held = r#"{"unix":"/p/View"}"#;
    refused(&mut f4.conn, wait, &[&apply, held, AT], "CHECK").await;
    ok(
        &mut f4.conn,
        "UPDATE apply_operations SET phase = 'build_verified' WHERE operation_id = ?1",
        &[&apply],
    )
    .await;
    refused(
        &mut f4.conn,
        "UPDATE apply_operations SET waiting_held = ?2 WHERE operation_id = ?1",
        &[&apply, held],
        "CHECK",
    )
    .await;
    ok(&mut f4.conn, wait, &[&apply, held, AT]).await;
    let settle = "UPDATE apply_operations SET phase = 'settled', settled_from = phase, \
         outcome = ?2, stop = ?3, report = '{}', waiting_held = NULL, waiting_since = NULL \
         WHERE operation_id = ?1";
    for (outcome, stop) in [
        ("failed", r#"{"code":"made_up"}"#),
        ("failed", r#"{"count":2}"#),
        ("failed", r#"{"code":"canceled"}"#),
        ("canceled", r#"{"code":"catalog_moved"}"#),
    ] {
        refused(&mut f4.conn, settle, &[&apply, outcome, stop], "CHECK").await;
    }
    let unreported = "UPDATE apply_operations SET phase = 'settled', settled_from = phase, \
         outcome = 'failed', stop = ?2, waiting_held = NULL, waiting_since = NULL \
         WHERE operation_id = ?1";
    refused(
        &mut f4.conn,
        unreported,
        &[&apply, r#"{"code":"view_unreadable","count":2}"#],
        "CHECK",
    )
    .await;
    ok(&mut f4.conn, settle, &[&apply, "failed", r#"{"code":"view_unreadable","count":2}"#]).await;
}

/// PREP-FR-18 (astro_plan-b5497): the wait names the application Windows
/// Restart Manager found holding the View, and a wait recorded before the
/// holder was stored, a bare `NativePath`, reads as naming none.
#[tokio::test]
async fn the_recorded_wait_names_its_holder_and_an_older_wait_names_none() {
    let mut f4 = F4::new().await;
    let apply = f4.reserve("apply").await.unwrap();
    f4.building(&apply, "1", "copies").await.unwrap();
    ok(
        &mut f4.conn,
        "INSERT INTO apply_operations (operation_id, project_id, generation, phase, expected, \
         updated_at) VALUES (?1, ?2, 1, 'reserved', '{}', ?3)",
        &[&apply, &f4.project, AT],
    )
    .await;
    ok(
        &mut f4.conn,
        "UPDATE apply_operations SET phase = 'build_verified' WHERE operation_id = ?1",
        &[&apply],
    )
    .await;
    let operation: Uuid = apply.parse().unwrap();
    let held = NativePath::from_path(Path::new("/p/NGC 7000/View"));
    let catalog = &f4.world.catalog;
    let wait = catalog.record_apply_wait(operation, &held, Some("PixInsight")).await.unwrap();
    assert_eq!(wait.holder.as_deref(), Some("PixInsight"));
    let ApplyRecord::Unsettled(progress) = catalog.apply_record(operation).await.unwrap() else {
        panic!("unsettled")
    };
    assert_eq!(progress.waiting, Some(wait), "the status read names the holder");

    let bare = serde_json::to_string(&held).unwrap();
    ok(
        &mut f4.conn,
        "UPDATE apply_operations SET waiting_held = ?2 WHERE operation_id = ?1",
        &[&apply, &bare],
    )
    .await;
    let ApplyRecord::Unsettled(progress) = catalog.apply_record(operation).await.unwrap() else {
        panic!("unsettled")
    };
    let waiting = progress.waiting.unwrap();
    assert_eq!((waiting.held, waiting.holder), (held, None));
}

/// PREP-FR-03/04: a Symlinks View places links and, for a corrected frame,
/// its isolated patched copy, never a plain copy or a clone.
#[tokio::test]
async fn a_symlinks_view_holds_links_and_patched_copies_only() {
    let mut f4 = F4::new().await;
    let apply = f4.reserve("apply").await.unwrap();
    f4.building(&apply, "1", "symlinks").await.unwrap();
    f4.entry("1", "0", "symlink").await.unwrap();
    let error = f4.entry("1", "1", "copy").await.unwrap_err();
    assert!(error.contains("patched copies"), "a plain copy in Symlinks mode: {error}");
    let error = f4.entry("1", "2", "clone").await.unwrap_err();
    assert!(error.contains("patched copies"), "a clone in Symlinks mode: {error}");
    f4.patched_entry("1", "3").await.unwrap();
}

/// PREP-FR-19, D-W114: an entry's name is fixed for life.
#[tokio::test]
async fn entry_names_are_reserved_for_life() {
    let mut f4 = F4::new().await;
    let insert = "INSERT INTO project_entry_names (project_id, input, input_id, basename, \
         reserved_at) VALUES (?1, 'capture', ?2, ?3, ?4)";
    let input = Uuid::new_v4().to_string();
    ok(&mut f4.conn, insert, &[&f4.project, &input, "Ha_001.fits", AT]).await;
    refused(&mut f4.conn, insert, &[&f4.project, &input, "Ha_001-2.fits", AT], "UNIQUE").await;
    refused(&mut f4.conn, insert, &[&f4.project, &Uuid::new_v4().to_string(), "a/b", AT], "CHECK")
        .await;
    refused(
        &mut f4.conn,
        "UPDATE project_entry_names SET basename = 'other.fits' WHERE project_id = ?1",
        &[&f4.project],
        "fixed for life",
    )
    .await;
    refused(
        &mut f4.conn,
        "DELETE FROM project_entry_names WHERE project_id = ?1",
        &[&f4.project],
        "fixed for life",
    )
    .await;
}

// ── Calibration pins ─────────────────────────────────────────────────────────

/// LIB-FR-23, D-W105, D-W113: a calibration record holds every kind, a pin
/// names its input in columns and JSON alike, and every kind change advances
/// the generation a CAS compares.
#[tokio::test]
async fn a_calibration_record_holds_every_kind_and_pins_agree_with_their_columns() {
    let mut f4 = F4::new().await;
    // Ingestion recorded the light session with matching pending (CAL).
    let recorded: (i64, i64) = sqlx::query_as(
        "SELECT generation, matching_pending FROM session_calibration WHERE session_id = ?1",
    )
    .bind(&f4.session)
    .fetch_one(&mut f4.conn)
    .await
    .unwrap();
    assert_eq!(recorded, (1, 1));
    let kinds: Vec<String> = sqlx::query_scalar(
        "SELECT kind FROM session_calibration_kinds WHERE session_id = ?1 AND state = 'unresolved' \
         ORDER BY kind",
    )
    .bind(&f4.session)
    .fetch_all(&mut f4.conn)
    .await
    .unwrap();
    assert_eq!(kinds, ["bias", "dark", "flat"]);
    refused(
        &mut f4.conn,
        "DELETE FROM session_calibration_kinds WHERE session_id = ?1 AND kind = 'dark'",
        &[&f4.session],
        "every calibration kind",
    )
    .await;
    refused(
        &mut f4.conn,
        "UPDATE session_calibration_kinds SET state = 'pinned', \
         pin = '{\"state\":\"pinned\"}' WHERE session_id = ?1 AND kind = 'dark'",
        &[&f4.session],
        "CHECK",
    )
    .await;
    let raw = Uuid::new_v4().to_string();
    refused(
        &mut f4.conn,
        "UPDATE session_calibration_kinds SET state = 'pinned', input_session_id = ?2, \
         input_revision = 3, pin = json_object('state', 'pinned', 'target', json_object('input', \
         json_object('form', 'raw_set', 'sessionId', ?3, 'groupingRevision', 3))) \
         WHERE session_id = ?1 AND kind = 'flat'",
        &[&f4.session, &f4.session, &raw],
        "CHECK",
    )
    .await;
    ok(
        &mut f4.conn,
        "UPDATE session_calibration SET matching_pending = 0 WHERE session_id = ?1",
        &[&f4.session],
    )
    .await;
    ok(
        &mut f4.conn,
        "UPDATE session_calibration_kinds SET state = 'declined', \
         pin = '{\"state\":\"declined\",\"origin\":\"camera_default\"}' \
         WHERE session_id = ?1 AND kind = 'bias'",
        &[&f4.session],
    )
    .await;
    let generation: i64 =
        sqlx::query_scalar("SELECT generation FROM session_calibration WHERE session_id = ?1")
            .bind(&f4.session)
            .fetch_one(&mut f4.conn)
            .await
            .unwrap();
    assert_eq!(generation, 3, "the pending flag and the kind change each advanced it");
    let admission = f4.world.catalog.session_admission(f4.session.parse().unwrap()).await.unwrap();
    assert_eq!(admission.calibration.generation, 3);
    assert!(matches!(admission.calibration.bias, PinState::Declined { .. }));
    assert_eq!(admission.calibration.unsettled_kinds(), [InputKind::Dark, InputKind::Flat]);
}

// ── Rig versions ─────────────────────────────────────────────────────────────

/// LIB-FR-26, D-W104: rig versions are immutable and dated; a session keeps
/// the version of its confirmed rig it was captured with.
#[tokio::test]
async fn rig_versions_are_immutable_and_a_session_keeps_its_version() {
    let mut f4 = F4::new().await;
    let insert = "INSERT INTO rig_versions (id, equipment_id, valid_from, camera_id, optics, \
         rotator, created_at) VALUES (?1, ?2, ?3, NULL, ?4, 'absent', ?5)";
    let first = Uuid::new_v4().to_string();
    let second = Uuid::new_v4().to_string();
    ok(&mut f4.conn, insert, &[&first, &f4.rig, "2026-01-01", OPTICS, AT]).await;
    ok(&mut f4.conn, insert, &[&second, &f4.rig, "2026-06-01", OPTICS, AT]).await;
    refused(
        &mut f4.conn,
        insert,
        &[&Uuid::new_v4().to_string(), &f4.rig, "2026-06-01", OPTICS, AT],
        "UNIQUE",
    )
    .await;
    refused(
        &mut f4.conn,
        insert,
        &[&Uuid::new_v4().to_string(), &f4.rig, "June", OPTICS, AT],
        "CHECK",
    )
    .await;
    refused(
        &mut f4.conn,
        "UPDATE rig_versions SET rotator = 'present' WHERE id = ?1",
        &[&first],
        "rig version is immutable",
    )
    .await;
    ok(
        &mut f4.conn,
        "INSERT INTO session_rig_versions (session_id, rig_version_id, recorded_at) VALUES (?1, ?2, ?3)",
        &[&f4.session, &first, AT],
    )
    .await;
    refused(
        &mut f4.conn,
        "UPDATE session_rig_versions SET rig_version_id = ?2 WHERE session_id = ?1",
        &[&f4.session, &second],
        "keeps the rig version it was captured with",
    )
    .await;
    let camera = Uuid::new_v4().to_string();
    let insert_camera = "INSERT INTO cameras (id, model, model_key, alias, alias_key, no_darks, \
         no_bias, revision, updated_at) VALUES (?1, 'ASI2600MM', 'asi2600mm', ?2, ?3, 0, 1, 1, ?4)";
    ok(&mut f4.conn, insert_camera, &[&camera, "Mono A", "mono a", AT]).await;
    refused(
        &mut f4.conn,
        insert_camera,
        &[&Uuid::new_v4().to_string(), "MONO A", "mono a", AT],
        "UNIQUE",
    )
    .await;
}

// ── Output ───────────────────────────────────────────────────────────────────

/// RES-FR-01/02/08/11: an Output path once per Project, a panel only of a
/// panel group, Copy to Output with its digest, a master digest offered once.
#[tokio::test]
async fn output_paths_panels_and_master_offers_hold_once() {
    let mut f4 = F4::new().await;
    let panel = Uuid::new_v4().to_string();
    add_group(&mut f4.conn, &f4.project, &panel, &f4.rig, "Panel 1", 1).await;
    let insert = "INSERT INTO project_outputs (project_id, path_key, observation, state, origin, \
         panel_group_id, sha256, first_seen_at, last_observed_at) \
         VALUES (?1, CAST(?2 AS BLOB), json_object('state', 'settled', 'origin', ?3, \
         'panelGroupId', nullif(?4, ''), 'sha256', nullif(?5, '')), 'settled', ?3, \
         nullif(?4, ''), nullif(?5, ''), ?6, ?6)";
    ok(&mut f4.conn, insert, &[&f4.project, "Panels/Panel-1/a.xisf", "observed", &panel, "", AT])
        .await;
    refused(
        &mut f4.conn,
        insert,
        &[&f4.project, "Panels/Panel-1/a.xisf", "observed", &panel, "", AT],
        "UNIQUE",
    )
    .await;
    let error = run(&mut f4.conn, insert, &[&f4.project, "b.xisf", "observed", &f4.group, "", AT])
        .await
        .unwrap_err();
    assert!(error.contains("panel group"), "{error}");
    refused(&mut f4.conn, insert, &[&f4.project, "c.xisf", "copied", "", "", AT], "CHECK").await;
    ok(&mut f4.conn, insert, &[&f4.project, "c.xisf", "copied", "", SHA, AT]).await;

    let offer = "INSERT INTO processing_master_offers (id, project_id, path_key, sha256, kind, \
         offer, state, offered_at) VALUES (?1, ?2, CAST(?3 AS BLOB), ?4, 'flat', '{}', 'offered', ?5)";
    ok(&mut f4.conn, offer, &[&Uuid::new_v4().to_string(), &f4.project, "WBPP/a.xisf", SHA, AT])
        .await;
    refused(
        &mut f4.conn,
        offer,
        &[&Uuid::new_v4().to_string(), &f4.project, "WBPP/b.xisf", SHA, AT],
        "UNIQUE",
    )
    .await;
}
/// The Output catalog read remains available for a closed Project and a missing
/// Output folder and returns records sorted by their relative path.
#[tokio::test]
async fn project_outputs_reads_recorded_rows_after_close_without_walking() {
    use platevault_model::{NativePath, OutputObservation, OutputOrigin, OutputState};

    let mut f4 = F4::new().await;
    let make = |name: &str| OutputObservation {
        path: NativePath::from_path(Path::new(name)),
        kind: None,
        channel: None,
        panel_group_id: None,
        state: OutputState::Settled,
        size_bytes: 0,
        fingerprint: None,
        sha256: None,
        origin: OutputOrigin::Observed,
    };
    let z = make("z.fit");
    let a = make("a.fit");
    for observation in [&z, &a] {
        let mut key = vec![0];
        key.extend_from_slice(observation.path.display().as_bytes());
        sqlx::query(
            "INSERT INTO project_outputs (project_id, path_key, observation, state, origin, \
             panel_group_id, sha256, first_seen_at, last_observed_at) \
             VALUES (?1, ?2, ?3, 'settled', 'observed', NULL, NULL, ?4, ?4)",
        )
        .bind(&f4.project)
        .bind(key)
        .bind(serde_json::to_string(observation).unwrap())
        .bind(AT)
        .execute(&mut f4.conn)
        .await
        .unwrap();
    }
    let id = f4.project.parse().unwrap();
    for step in ["clean_up", "trash", "archive"] {
        f4.wrap_up(step, "skipped").await.unwrap();
    }
    f4.snapshot().await;
    f4.close("closed").await.unwrap();
    let listed = f4.world.catalog.project_outputs(id).await.unwrap();
    assert_eq!(listed, [a, z]);
    f4.conn.close().await.unwrap();
}

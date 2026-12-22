// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

async fn setup_db() -> sqlx::SqlitePool {
    let db = persistence_core::test_support::setup_db().await;
    db.pool().clone()
}

/// Seed the minimal FK chain needed for handoff tests:
/// actor, config, repo_change, command, operation, session, calibration session,
/// spec062_project (for handoff FK), matching_settings_revision, source_root,
/// file_identity, frame_record, spec062_calibration_session.
async fn seed_handoff_prerequisites(pool: &sqlx::SqlitePool) {
    let ts = "2026-07-22T00:00:00.000000Z";
    sqlx::query("INSERT INTO spec062_actor VALUES (1,'00000000-0000-7000-d000-000000000001',?)")
        .bind(ts)
        .execute(pool)
        .await
        .expect("actor");
    sqlx::query("INSERT INTO spec062_config_revision VALUES (1,'00000000-0000-7000-d000-000000000002',1,'cfg-digest',?)").bind(ts).execute(pool).await.expect("config");
    sqlx::query("INSERT INTO repository_change(command_row_id,created_at) VALUES (NULL,?)")
        .bind(ts)
        .execute(pool)
        .await
        .expect("repo_change");
    sqlx::query("INSERT INTO command_execution (row_id,public_id,actor_row_id,operation,canonical_payload_digest,state,response_json,created_at,finished_at) VALUES (1,'00000000-0000-7000-d000-000000000003',1,'calibration.handoff.create','pd','applied','{}',?,?)").bind(ts).bind(ts).execute(pool).await.expect("command");
    sqlx::query("INSERT INTO session_materialization_operation (row_id,public_id,kind,command_row_id,config_revision_row_id,state,created_sequence,created_at) VALUES (1,'00000000-0000-7000-d000-000000000004','inbox_ingestion',1,1,'ready',1,?)").bind(ts).execute(pool).await.expect("operation");

    // spec062_project
    sqlx::query(
        "INSERT INTO spec062_project (row_id,public_id,created_at) VALUES (1,'proj-pub-001',?)",
    )
    .bind(ts)
    .execute(pool)
    .await
    .expect("project");

    // matching_settings_revision (minimal: all constraints require reasonable defaults)
    sqlx::query(
        "INSERT INTO matching_settings_revision (
            row_id,public_id,revision_number,
            same_session_coverage_min_ppm,same_session_centre_max_ppm,same_session_rotation_max_udeg,
            sibling_coverage_min_ppm,sibling_centre_max_ppm,sibling_rotation_max_udeg,
            mosaic_overlap_min_ppm,mosaic_overlap_max_ppm,
            dark_thermal_moderate_millic,dark_thermal_severe_millic,
            flat_orientation_normal_udeg,flat_orientation_red_udeg,flat_red_age_days,
            canonical_digest,actor_row_id,command_row_id,created_sequence,created_at
         ) VALUES (1,'msr-pub-001',1,950000,20000,1000000,900000,50000,5000000,50000,400000,500,2000,2000000,5000000,7,'msr-digest',1,1,1,?)"
    ).bind(ts).execute(pool).await.expect("matching_settings_revision");
    sqlx::query("INSERT INTO matching_settings_head (singleton,head_revision_row_id,head_generation) VALUES (1,1,0)").execute(pool).await.expect("settings_head");

    // spec062_source_root
    sqlx::query(
        "INSERT INTO spec062_source_root (row_id,public_id,created_at) VALUES (1,'sr-pub-001',?)",
    )
    .bind(ts)
    .execute(pool)
    .await
    .expect("source_root");

    // file_identity + frame_record + session + spec062_calibration_session
    sqlx::query("INSERT INTO spec062_file_identity VALUES (1,'fi-pub-001',NULL,?)")
        .bind(ts)
        .execute(pool)
        .await
        .expect("file_identity");
    sqlx::query("INSERT INTO frame_record (row_id,public_id,file_row_id,byte_size,captured_metadata_digest,created_sequence,created_at) VALUES (1,'frame-pub-001',1,4096,'fmd-001',1,?)").bind(ts).execute(pool).await.expect("frame_record");
    sqlx::query("INSERT INTO session (row_id,public_id,materialization_operation_row_id,kind,ordinal_in_operation,identity_digest,observing_night_date,night_derivation,created_sequence,created_at) VALUES (1,'ses-pub-001',1,'dark',0,'dark-id-001','2026-01-15','reviewed_local_fallback',1,?)").bind(ts).execute(pool).await.expect("session");
    sqlx::query("INSERT INTO spec062_calibration_session (session_row_id,kind,family_row_id,assignment_state,age_anchor_at_utc,cooling_setpoint_state,representative_sensor_temperature_state,created_sequence,created_at) VALUES (1,'dark',NULL,'blocked_unknown_temperature','2026-01-15T22:00:00.000000Z','absent','absent',1,?)").bind(ts).execute(pool).await.expect("calibration_session");
}

#[tokio::test]
async fn insert_handoff_and_snapshot_with_head_advance() {
    let pool = setup_db().await;
    seed_handoff_prerequisites(&pool).await;
    let ts = "2026-07-22T00:00:00.000000Z";

    let mut conn = pool.acquire().await.expect("conn");
    let handoff_row_id = insert_handoff(
        &mut conn,
        &InsertHandoff {
            public_id: "ho-pub-001",
            project_row_id: 1,
            external_processor: "pixinsight_wbpp",
            created_at: ts,
        },
    )
    .await
    .expect("insert handoff");

    let snapshot_row_id = insert_handoff_snapshot(
        &mut conn,
        &InsertHandoffSnapshot {
            public_id: "hs-pub-001",
            handoff_row_id,
            predecessor_snapshot_row_id: None,
            evaluation_at: ts,
            matching_settings_revision_row_id: 1,
            basis_digest: "basis-001",
            requirement_count: 0,
            selection_count: 0,
            frame_count: 0,
            source_byte_count: 0,
            actor_row_id: 1,
            command_row_id: 1,
            created_sequence: 1,
            created_at: ts,
        },
    )
    .await
    .expect("insert snapshot");

    advance_handoff_head(&mut conn, handoff_row_id, snapshot_row_id, 0)
        .await
        .expect("advance head");

    let handoff = get_handoff_by_public_id(&pool, "ho-pub-001").await.expect("get handoff");
    assert_eq!(handoff.head_snapshot_row_id, Some(snapshot_row_id));
    assert_eq!(handoff.head_generation, 1);

    let snap = get_snapshot_by_public_id(&pool, "hs-pub-001").await.expect("get snapshot");
    assert_eq!(snap.handoff_row_id, handoff_row_id);
    assert_eq!(snap.basis_digest, "basis-001");
}

#[tokio::test]
async fn advance_head_cas_fails_on_stale_generation() {
    let pool = setup_db().await;
    seed_handoff_prerequisites(&pool).await;
    let ts = "2026-07-22T00:00:00.000000Z";

    let mut conn = pool.acquire().await.expect("conn");
    let handoff_row_id = insert_handoff(
        &mut conn,
        &InsertHandoff {
            public_id: "ho-pub-002",
            project_row_id: 1,
            external_processor: "siril",
            created_at: ts,
        },
    )
    .await
    .expect("handoff");
    let snap_id = insert_handoff_snapshot(
        &mut conn,
        &InsertHandoffSnapshot {
            public_id: "hs-pub-002",
            handoff_row_id,
            predecessor_snapshot_row_id: None,
            evaluation_at: ts,
            matching_settings_revision_row_id: 1,
            basis_digest: "b1",
            requirement_count: 0,
            selection_count: 0,
            frame_count: 0,
            source_byte_count: 0,
            actor_row_id: 1,
            command_row_id: 1,
            created_sequence: 1,
            created_at: ts,
        },
    )
    .await
    .expect("snap");

    // First advance succeeds
    advance_handoff_head(&mut conn, handoff_row_id, snap_id, 0).await.expect("first advance");
    // Second advance with stale generation fails
    let err = advance_handoff_head(&mut conn, handoff_row_id, snap_id, 0).await;
    assert!(matches!(err, Err(DbError::CasFailed(_))));
}

#[tokio::test]
async fn handoff_requirement_and_candidate_evidence_roundtrip() {
    let pool = setup_db().await;
    seed_handoff_prerequisites(&pool).await;
    let ts = "2026-07-22T00:00:00.000000Z";

    let mut conn = pool.acquire().await.expect("conn");
    let handoff_row_id = insert_handoff(
        &mut conn,
        &InsertHandoff {
            public_id: "ho-pub-003",
            project_row_id: 1,
            external_processor: "pixinsight_wbpp",
            created_at: ts,
        },
    )
    .await
    .expect("handoff");
    let snap_id = insert_handoff_snapshot(
        &mut conn,
        &InsertHandoffSnapshot {
            public_id: "hs-pub-003",
            handoff_row_id,
            predecessor_snapshot_row_id: None,
            evaluation_at: ts,
            matching_settings_revision_row_id: 1,
            basis_digest: "b3",
            requirement_count: 1,
            selection_count: 0,
            frame_count: 0,
            source_byte_count: 0,
            actor_row_id: 1,
            command_row_id: 1,
            created_sequence: 1,
            created_at: ts,
        },
    )
    .await
    .expect("snap");
    advance_handoff_head(&mut conn, handoff_row_id, snap_id, 0).await.expect("head");

    let req_id = insert_handoff_requirement(
        &mut conn,
        &InsertHandoffRequirement {
            public_id: "req-pub-001",
            handoff_row_id,
            kind: "dark",
            camera_row_id: None,
            family_row_id: None,
            recipe_revision: 1,
            evidence_digest: "ev-digest-001",
            required_field_state: "complete",
        },
    )
    .await
    .expect("requirement");

    insert_snapshot_requirement_mapping(&mut conn, snap_id, req_id, handoff_row_id, 0)
        .await
        .expect("mapping");

    let ev_id = insert_handoff_candidate_evidence(
        &mut conn,
        &InsertHandoffCandidateEvidence {
            public_id: "cev-pub-001",
            handoff_row_id,
            snapshot_row_id: snap_id,
            requirement_row_id: req_id,
            session_row_id: 1,
            recipe_compatible: true,
            recipe_complete: true,
            age_days: 50,
            age_severity: "normal",
            thermal_state: "normal",
            available_frame_count: 100,
            readable_frame_count: 100,
            automatic_eligible: true,
            evidence_digest: "ev-001",
            observed_at: ts,
            warning_codes: &[],
        },
    )
    .await
    .expect("candidate evidence");
    assert!(ev_id > 0);

    let reqs = list_snapshot_requirements(&pool, snap_id).await.expect("list reqs");
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].kind, "dark");
}

#[tokio::test]
async fn handoff_operation_state_transition() {
    let pool = setup_db().await;
    seed_handoff_prerequisites(&pool).await;
    let ts = "2026-07-22T00:00:00.000000Z";

    let mut conn = pool.acquire().await.expect("conn");
    let handoff_row_id = insert_handoff(
        &mut conn,
        &InsertHandoff {
            public_id: "ho-pub-004",
            project_row_id: 1,
            external_processor: "siril",
            created_at: ts,
        },
    )
    .await
    .expect("handoff");
    let op_id = insert_handoff_operation(
        &mut conn,
        &InsertHandoffOperation {
            public_id: "op-pub-001",
            handoff_row_id,
            command_row_id: 1,
            created_at: ts,
        },
    )
    .await
    .expect("operation");

    // ready → verifying
    transition_handoff_operation_state(&mut conn, op_id, "ready", "verifying", 0, None)
        .await
        .expect("to verifying");

    let op = get_operation_by_public_id(&pool, "op-pub-001").await.expect("get op");
    assert_eq!(op.state, "verifying");
    assert_eq!(op.state_version, 1);
}

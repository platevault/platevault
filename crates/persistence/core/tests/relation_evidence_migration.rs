// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Migration 2 adds the spec 062 relation evidence envelope and its links
//! (beads astro_plan-ucpii, astro_plan-sgupp). Version 1 shipped in the public
//! release candidates, so a database already at version 1 must upgrade in
//! place and keep its rows.

use persistence_core::Database;
use sqlx::{Executor, SqlitePool};

const TS: &str = "2026-12-11T00:00:00.000000Z";

async fn file_database(dir: &tempfile::TempDir) -> Database {
    let path = dir.path().join("relation-evidence.db");
    let url = format!("sqlite://{}?mode=rwc", path.display());
    Database::connect(&url).await.expect("connect database")
}

/// Rows a version-1 database can hold that migration 2 touches: a proposal
/// and a matching-settings revision.
async fn seed_v1(pool: &SqlitePool) {
    let mut conn = pool.acquire().await.unwrap();
    for sql in [
        "INSERT INTO spec062_actor VALUES (1, '00000000-0000-7000-8000-000000000001', '2026-12-11T00:00:00.000000Z')",
        "INSERT INTO spec062_config_revision VALUES (1, '00000000-0000-7000-8000-000000000002', 1, 'config-digest', '2026-12-11T00:00:00.000000Z')",
        "INSERT INTO repository_change(command_row_id, created_at) VALUES (NULL, '2026-12-11T00:00:00.000000Z')",
        "INSERT INTO command_execution (row_id, public_id, actor_row_id, operation, canonical_payload_digest, state, response_json, created_at, finished_at)
         VALUES (1, '00000000-0000-7000-8000-000000000003', 1, 'matching_settings.update', 'payload-digest', 'applied', '{}', '2026-12-11T00:00:00.000000Z', '2026-12-11T00:00:01.000000Z')",
        "INSERT INTO matching_settings_revision (row_id, public_id, revision_number, predecessor_revision_row_id,
             same_session_coverage_min_ppm, same_session_centre_max_ppm, same_session_rotation_max_udeg,
             sibling_coverage_min_ppm, sibling_centre_max_ppm, sibling_rotation_max_udeg,
             mosaic_overlap_min_ppm, mosaic_overlap_max_ppm, dark_thermal_moderate_millic,
             dark_thermal_severe_millic, flat_orientation_normal_udeg, flat_orientation_red_udeg,
             flat_red_age_days, canonical_digest, actor_row_id, command_row_id, created_sequence, created_at)
         VALUES (1, '00000000-0000-7000-8000-000000000004', 1, NULL, 950000, 20000, 1000000, 900000, 50000,
             5000000, 100000, 300000, 500, 1500, 1000000, 3000000, 30, 'settings-digest', 1, 1, 1,
             '2026-12-11T00:00:00.000000Z')",
        "INSERT INTO relation_proposal (row_id, public_id, proposal_revision, kind, basis_digest, evidence_digest,
             config_revision_row_id, state, created_sequence, created_at)
         VALUES (1, '00000000-0000-7000-8000-000000000005', 1, 'panel_add', 'basis', 'evidence', 1, 'pending', 1,
             '2026-12-11T00:00:00.000000Z')",
    ] {
        conn.execute(sql).await.unwrap_or_else(|e| panic!("seed failed: {e}\n{sql}"));
    }
}

async fn insert_evidence(pool: &SqlitePool, row_id: i64) {
    sqlx::query(
        "INSERT INTO relation_evidence (row_id, public_id, target_compatibility, parity,
             acquisition_geometry, equipment, footprint_coverage_ppm, centre_separation_ppm,
             residual_sky_rotation_udeg, settings_revision_row_id, input_digest,
             created_sequence, created_at)
         VALUES (?, ?, 'same_target', 'match', 'compatible', 'unknown', 950000, 1000, 250000, 1,
             'input', 1, ?)",
    )
    .bind(row_id)
    .bind(format!("00000000-0000-7000-8000-0000000001{row_id:02}"))
    .bind(TS)
    .execute(pool)
    .await
    .expect("insert relation_evidence");
}

async fn table_exists(pool: &SqlitePool, name: &str) -> bool {
    sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?",
    )
    .bind(name)
    .fetch_one(pool)
    .await
    .unwrap()
        == 1
}

async fn has_column(pool: &SqlitePool, table: &str, column: &str) -> bool {
    sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM pragma_table_info(?) WHERE name = ?")
        .bind(table)
        .bind(column)
        .fetch_one(pool)
        .await
        .unwrap()
        == 1
}

const NEW_TABLES: [&str; 4] = [
    "relation_evidence",
    "relation_evidence_missing_code",
    "relation_evidence_allowed_rotation",
    "relation_evidence_measurement",
];

const NEW_LINKS: [(&str, &str); 6] = [
    ("relation_proposal", "evidence_row_id"),
    ("panel_group_revision", "representative_evidence_row_id"),
    ("panel_group_revision", "matching_settings_revision_row_id"),
    ("mosaic_revision", "captured_union_evidence_row_id"),
    ("mosaic_revision", "matching_settings_revision_row_id"),
    ("mosaic_edge_evidence", "evidence_row_id"),
];

async fn assert_new_schema(pool: &SqlitePool) {
    for table in NEW_TABLES {
        assert!(table_exists(pool, table).await, "{table} missing");
    }
    for (table, column) in NEW_LINKS {
        assert!(has_column(pool, table, column).await, "{table}.{column} missing");
    }
}

#[tokio::test]
async fn version_one_database_with_rows_upgrades_and_keeps_its_data() {
    let dir = tempfile::tempdir().unwrap();
    let db = file_database(&dir).await;
    {
        let mut conn = db.pool().acquire().await.unwrap();
        Database::migrator().run_to(1, &mut *conn).await.expect("apply version 1 only");
    }
    assert!(!table_exists(db.pool(), "relation_evidence").await, "version 1 has no envelope table");
    seed_v1(db.pool()).await;
    assert!(db.has_pending_migrations().await.unwrap(), "a version-1 database has pending work");

    db.migrate().await.expect("upgrade from version 1");

    assert_new_schema(db.pool()).await;
    let versions: Vec<i64> =
        sqlx::query_scalar("SELECT version FROM _sqlx_migrations ORDER BY version")
            .fetch_all(db.pool())
            .await
            .unwrap();
    assert_eq!(versions, vec![1, 2, 3]);
    let (public_id, state, evidence): (String, String, Option<i64>) = sqlx::query_as(
        "SELECT public_id, state, evidence_row_id FROM relation_proposal WHERE row_id = 1",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(public_id, "00000000-0000-7000-8000-000000000005");
    assert_eq!(state, "pending");
    assert_eq!(evidence, None, "an upgraded proposal has no envelope");
    let settings: (String,) =
        sqlx::query_as("SELECT canonical_digest FROM matching_settings_revision WHERE row_id = 1")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(settings.0, "settings-digest");
    let violations: Vec<(String,)> =
        sqlx::query_as("SELECT \"table\" FROM pragma_foreign_key_check")
            .fetch_all(db.pool())
            .await
            .unwrap();
    assert!(violations.is_empty(), "foreign keys after upgrade: {violations:?}");

    // The upgraded database takes new envelopes and links.
    insert_evidence(db.pool(), 1).await;
    sqlx::query("UPDATE relation_proposal SET evidence_row_id = 1 WHERE row_id = 1")
        .execute(db.pool())
        .await
        .expect_err("a proposal's envelope is write-once");
    assert!(!db.has_pending_migrations().await.unwrap());
}

#[tokio::test]
async fn fresh_database_has_the_envelope_schema() {
    let dir = tempfile::tempdir().unwrap();
    let db = file_database(&dir).await;
    db.migrate().await.expect("fresh migrate");
    assert_new_schema(db.pool()).await;
    seed_v1(db.pool()).await;
    insert_evidence(db.pool(), 1).await;
}

#[tokio::test]
async fn envelope_children_are_bounded_not_null_and_append_only() {
    let dir = tempfile::tempdir().unwrap();
    let db = file_database(&dir).await;
    db.migrate().await.unwrap();
    seed_v1(db.pool()).await;
    insert_evidence(db.pool(), 1).await;
    let pool = db.pool();
    let ok = |sql: &'static str| async move { sqlx::query(sql).execute(pool).await };

    ok("INSERT INTO relation_evidence_missing_code VALUES (1, 0, 'equipment.unknown', 1)")
        .await
        .unwrap();
    ok("INSERT INTO relation_evidence_allowed_rotation VALUES (1, 15, -500000, 500000, 1)")
        .await
        .unwrap();
    ok("INSERT INTO relation_evidence_measurement VALUES (1, 0, 'coverage', 950000, 'percent', 'gte', 900000, 'pass', 'src', 1)")
        .await
        .unwrap();

    for refused in [
        "INSERT INTO relation_evidence_missing_code VALUES (1, 100, 'x', 1)",
        "INSERT INTO relation_evidence_missing_code VALUES (1, 1, NULL, 1)",
        "INSERT INTO relation_evidence_allowed_rotation VALUES (1, 16, 0, 1, 1)",
        "INSERT INTO relation_evidence_allowed_rotation VALUES (1, 1, 2, 1, 1)",
        "INSERT INTO relation_evidence_allowed_rotation VALUES (1, 1, NULL, 1, 1)",
        "INSERT INTO relation_evidence_measurement VALUES (1, 1, 'coverage', 1, 'percent', 'gte', 1, 'pass', 'src', 1)",
        "INSERT INTO relation_evidence_measurement VALUES (1, 100, 'k', 1, 'u', 'gte', 1, 'pass', 'src', 1)",
        "INSERT INTO relation_evidence_measurement VALUES (1, 2, 'k2', 1, 'u', 'about', 1, 'pass', 'src', 1)",
        "INSERT INTO relation_evidence_measurement VALUES (1, 3, 'k3', 1, 'u', 'gte', 1, 'pass', NULL, 1)",
        "UPDATE relation_evidence SET input_digest = 'other' WHERE row_id = 1",
        "DELETE FROM relation_evidence WHERE row_id = 1",
        "UPDATE relation_evidence_missing_code SET code = 'other'",
        "DELETE FROM relation_evidence_missing_code",
        "UPDATE relation_evidence_allowed_rotation SET upper_udeg = 600000",
        "DELETE FROM relation_evidence_allowed_rotation",
        "UPDATE relation_evidence_measurement SET outcome = 'fail'",
        "DELETE FROM relation_evidence_measurement",
    ] {
        assert!(ok(refused).await.is_err(), "accepted: {refused}");
    }
}

#[tokio::test]
async fn one_envelope_backs_at_most_one_proposal() {
    let dir = tempfile::tempdir().unwrap();
    let db = file_database(&dir).await;
    db.migrate().await.unwrap();
    seed_v1(db.pool()).await;
    insert_evidence(db.pool(), 1).await;
    let insert = "INSERT INTO relation_proposal (public_id, proposal_revision, kind, basis_digest,
             evidence_digest, config_revision_row_id, state, created_sequence, created_at, evidence_row_id)
         VALUES (?, 1, 'panel_add', ?, 'evidence', 1, 'pending', 1, '2026-12-11T00:00:00.000000Z', 1)";
    sqlx::query(insert)
        .bind("00000000-0000-7000-8000-000000000201")
        .bind("basis-a")
        .execute(db.pool())
        .await
        .expect("first proposal on the envelope");
    sqlx::query(insert)
        .bind("00000000-0000-7000-8000-000000000202")
        .bind("basis-b")
        .execute(db.pool())
        .await
        .expect_err("a second proposal on the same envelope");
    // Many proposals may have no envelope.
    for n in 0..2 {
        sqlx::query(
            "INSERT INTO relation_proposal (public_id, proposal_revision, kind, basis_digest,
                 evidence_digest, config_revision_row_id, state, created_sequence, created_at)
             VALUES (?, 1, 'panel_add', ?, 'evidence', 1, 'pending', 1, '2026-12-11T00:00:00.000000Z')",
        )
        .bind(format!("00000000-0000-7000-8000-00000000030{n}"))
        .bind(format!("basis-null-{n}"))
        .execute(db.pool())
        .await
        .expect("null envelope links do not collide");
    }
    let unique: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'index' AND name LIKE 'ux_%evidence' ORDER BY name",
    )
    .fetch_all(db.pool())
    .await
    .unwrap();
    assert_eq!(
        unique,
        vec![
            "ux_mosaic_edge_evidence_evidence",
            "ux_mosaic_revision_captured_union_evidence",
            "ux_panel_group_revision_representative_evidence",
            "ux_relation_proposal_evidence",
        ]
    );
}

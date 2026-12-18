// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Migration 3 adds the proposal creator and the manual relation review
//! (beads astro_plan-hdfkb, astro_plan-sgupp). A database already at version
//! 2 must upgrade in place and keep its rows.

use persistence_core::Database;
use sqlx::{Executor, SqlitePool};

async fn file_database(dir: &tempfile::TempDir) -> Database {
    let path = dir.path().join("relation-proposal.db");
    let url = format!("sqlite://{}?mode=rwc", path.display());
    Database::connect(&url).await.expect("connect database")
}

async fn seed_v2(pool: &SqlitePool) {
    let mut conn = pool.acquire().await.unwrap();
    for sql in [
        "INSERT INTO spec062_actor VALUES (1, '00000000-0000-7000-8000-000000000001', '2026-12-11T00:00:00.000000Z')",
        "INSERT INTO spec062_config_revision VALUES (1, '00000000-0000-7000-8000-000000000002', 1, 'config-digest', '2026-12-11T00:00:00.000000Z')",
        "INSERT INTO repository_change(command_row_id, created_at) VALUES (NULL, '2026-12-11T00:00:00.000000Z')",
        "INSERT INTO relation_proposal (row_id, public_id, proposal_revision, kind, basis_digest, evidence_digest,
             config_revision_row_id, state, created_sequence, created_at)
         VALUES (1, '00000000-0000-7000-8000-000000000005', 1, 'manual_relation', 'basis', 'evidence', 1, 'pending', 1,
             '2026-12-11T00:00:00.000000Z')",
    ] {
        conn.execute(sql).await.unwrap_or_else(|e| panic!("seed failed: {e}\n{sql}"));
    }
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

async fn insert_review(
    pool: &SqlitePool,
    scope: &str,
    association: Option<i64>,
    purpose: Option<&str>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO relation_proposal_manual_review
             (proposal_row_id, relation_kind, review_reason, scope_kind,
              cross_target_association_row_id, purpose, created_sequence)
         VALUES (1, 'panel_add', 'because', ?, ?, ?, 1)",
    )
    .bind(scope)
    .bind(association)
    .bind(purpose)
    .execute(pool)
    .await
    .map(|_| ())
}

#[tokio::test]
async fn version_two_database_with_rows_upgrades_and_keeps_its_data() {
    let dir = tempfile::tempdir().unwrap();
    let db = file_database(&dir).await;
    {
        let mut conn = db.pool().acquire().await.unwrap();
        Database::migrator().run_to(2, &mut *conn).await.expect("apply versions 1 and 2");
    }
    assert!(!has_column(db.pool(), "relation_proposal", "created_by_actor_row_id").await);
    seed_v2(db.pool()).await;
    assert!(db.has_pending_migrations().await.unwrap());

    db.migrate().await.expect("upgrade from version 2");

    assert!(has_column(db.pool(), "relation_proposal", "created_by_actor_row_id").await);
    let creator: Option<i64> = sqlx::query_scalar(
        "SELECT created_by_actor_row_id FROM relation_proposal WHERE row_id = 1",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(creator, None, "an upgraded proposal has no recorded creator");
    let violations: Vec<(String,)> =
        sqlx::query_as("SELECT \"table\" FROM pragma_foreign_key_check")
            .fetch_all(db.pool())
            .await
            .unwrap();
    assert!(violations.is_empty(), "foreign keys after upgrade: {violations:?}");

    // The creator is set with the row and never changes.
    sqlx::query("UPDATE relation_proposal SET created_by_actor_row_id = 1 WHERE row_id = 1")
        .execute(db.pool())
        .await
        .expect_err("a proposal's creator is write-once");
    assert!(!db.has_pending_migrations().await.unwrap());
}

#[tokio::test]
async fn manual_review_checks_its_scope_shape_and_is_append_only() {
    let dir = tempfile::tempdir().unwrap();
    let db = file_database(&dir).await;
    db.migrate().await.expect("fresh migrate");
    seed_v2(db.pool()).await;

    insert_review(db.pool(), "new_reviewed_cross_target", None, None)
        .await
        .expect_err("a new reviewed scope needs a purpose");
    insert_review(db.pool(), "new_reviewed_cross_target", None, Some("  "))
        .await
        .expect_err("a blank purpose is refused");
    insert_review(db.pool(), "existing_cross_target", None, None)
        .await
        .expect_err("an existing scope needs its association");
    insert_review(db.pool(), "same_target", None, None).await.expect("same target review");
    sqlx::query(
        "UPDATE relation_proposal_manual_review SET review_reason = 'x' WHERE proposal_row_id = 1",
    )
    .execute(db.pool())
    .await
    .expect_err("a review is append-only");
    sqlx::query("DELETE FROM relation_proposal_manual_review WHERE proposal_row_id = 1")
        .execute(db.pool())
        .await
        .expect_err("a review is append-only");
}

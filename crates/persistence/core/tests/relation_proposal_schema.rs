// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The proposal creator and the manual relation review (beads
//! astro_plan-hdfkb, astro_plan-sgupp), part of the version 1 baseline.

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

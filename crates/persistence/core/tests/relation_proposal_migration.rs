// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Migration 3 adds who created a relation proposal and the manual review a
//! `manual_relation` proposal carries (bead astro_plan-sgupp). Versions 1 and 2
//! shipped, so a database already at version 2 must upgrade in place and keep
//! its rows.

use persistence_core::Database;
use sqlx::{Executor, SqlitePool};

const TS: &str = "2026-12-14T00:00:00.000000Z";

async fn file_database(dir: &tempfile::TempDir) -> Database {
    let path = dir.path().join("relation-proposal.db");
    let url = format!("sqlite://{}?mode=rwc", path.display());
    Database::connect(&url).await.expect("connect database")
}

/// What a version-2 database holds that migration 3 touches: a pending proposal.
async fn seed_v2(pool: &SqlitePool) {
    let mut conn = pool.acquire().await.unwrap();
    for sql in [
        "INSERT INTO spec062_actor VALUES (1, '00000000-0000-7000-8000-000000000001', '2026-12-14T00:00:00.000000Z')",
        "INSERT INTO spec062_config_revision VALUES (1, '00000000-0000-7000-8000-000000000002', 1, 'config-digest', '2026-12-14T00:00:00.000000Z')",
        "INSERT INTO repository_change(command_row_id, created_at) VALUES (NULL, '2026-12-14T00:00:00.000000Z')",
        "INSERT INTO relation_proposal (row_id, public_id, proposal_revision, kind, basis_digest, evidence_digest,
             config_revision_row_id, state, created_sequence, created_at)
         VALUES (1, '00000000-0000-7000-8000-000000000005', 1, 'manual_relation', 'basis', 'evidence', 1, 'pending', 1,
             '2026-12-14T00:00:00.000000Z')",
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

async fn insert_review(pool: &SqlitePool, columns: &str, values: &str) -> Result<(), sqlx::Error> {
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "INSERT INTO relation_proposal_manual_review (proposal_row_id, relation_kind, review_reason,
             created_sequence, {columns}) VALUES (1, 'panel_add', 'Reviewed by hand', 1, {values})"
    )))
    .execute(pool)
    .await
    .map(|_| ())
}

#[tokio::test]
async fn version_two_database_with_a_proposal_upgrades_and_keeps_it() {
    let dir = tempfile::tempdir().unwrap();
    let db = file_database(&dir).await;
    {
        let mut conn = db.pool().acquire().await.unwrap();
        Database::migrator().run_to(2, &mut *conn).await.expect("apply versions 1 and 2 only");
    }
    assert!(!has_column(db.pool(), "relation_proposal", "created_by_actor_row_id").await);
    seed_v2(db.pool()).await;
    assert!(db.has_pending_migrations().await.unwrap(), "a version-2 database has pending work");

    db.migrate().await.expect("upgrade from version 2");

    assert!(has_column(db.pool(), "relation_proposal", "created_by_actor_row_id").await);
    let versions: Vec<i64> =
        sqlx::query_scalar("SELECT version FROM _sqlx_migrations ORDER BY version")
            .fetch_all(db.pool())
            .await
            .unwrap();
    assert_eq!(versions, vec![1, 2, 3]);
    let (state, created_by): (String, Option<i64>) = sqlx::query_as(
        "SELECT state, created_by_actor_row_id FROM relation_proposal WHERE row_id = 1",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(state, "pending");
    assert_eq!(created_by, None, "an upgraded proposal has no recorded creator");
    let violations: Vec<(String,)> =
        sqlx::query_as("SELECT \"table\" FROM pragma_foreign_key_check")
            .fetch_all(db.pool())
            .await
            .unwrap();
    assert!(violations.is_empty(), "foreign keys after upgrade: {violations:?}");
    assert!(!db.has_pending_migrations().await.unwrap());
    // The upgraded proposal takes a review like a new one.
    insert_review(db.pool(), "target_scope_kind", "'same_target'")
        .await
        .expect("review on an upgraded proposal");
}

#[tokio::test]
async fn fresh_database_has_the_manual_review_schema() {
    let dir = tempfile::tempdir().unwrap();
    let db = file_database(&dir).await;
    db.migrate().await.expect("fresh migrate");
    assert!(has_column(db.pool(), "relation_proposal_manual_review", "review_reason").await);
    assert!(has_column(db.pool(), "relation_proposal", "created_by_actor_row_id").await);
}

#[tokio::test]
async fn manual_review_is_consistent_and_append_only() {
    let dir = tempfile::tempdir().unwrap();
    let db = file_database(&dir).await;
    db.migrate().await.unwrap();
    seed_v2(db.pool()).await;
    let pool = db.pool();

    // Each scope kind needs exactly its own columns.
    for (columns, values) in [
        ("target_scope_kind", "'bogus'"),
        ("target_scope_kind", "'existing_cross_target'"),
        ("target_scope_kind", "'new_reviewed_cross_target'"),
        ("target_scope_kind, purpose", "'same_target', 'a purpose'"),
        ("target_scope_kind, purpose", "'new_reviewed_cross_target', '   '"),
    ] {
        assert!(
            insert_review(pool, columns, values).await.is_err(),
            "accepted: {columns} = {values}"
        );
    }
    sqlx::query(
        "INSERT INTO relation_proposal_manual_review (proposal_row_id, relation_kind, review_reason,
             target_scope_kind, created_sequence) VALUES (1, 'panel_add', '   ', 'same_target', 1)",
    )
    .execute(pool)
    .await
    .expect_err("a blank review reason");
    sqlx::query(
        "INSERT INTO relation_proposal_manual_review (proposal_row_id, relation_kind, review_reason,
             target_scope_kind, created_sequence) VALUES (1, 'manual_relation', 'x', 'same_target', 1)",
    )
    .execute(pool)
    .await
    .expect_err("manual_relation is not a relation kind");

    insert_review(pool, "target_scope_kind, purpose", "'new_reviewed_cross_target', 'Mosaic'")
        .await
        .unwrap();
    for refused in [
        "UPDATE relation_proposal_manual_review SET review_reason = 'other'",
        "DELETE FROM relation_proposal_manual_review",
    ] {
        assert!(sqlx::query(refused).execute(pool).await.is_err(), "accepted: {refused}");
    }
}

#[tokio::test]
async fn a_proposals_creator_is_write_once() {
    let dir = tempfile::tempdir().unwrap();
    let db = file_database(&dir).await;
    db.migrate().await.unwrap();
    seed_v2(db.pool()).await;
    let pool = db.pool();
    sqlx::query(
        "INSERT INTO relation_proposal (public_id, proposal_revision, kind, basis_digest,
             evidence_digest, config_revision_row_id, state, created_sequence, created_at,
             created_by_actor_row_id)
         VALUES ('00000000-0000-7000-8000-000000000006', 1, 'manual_relation', 'b2', 'e2', 1,
             'pending', 1, ?, 1)",
    )
    .bind(TS)
    .execute(pool)
    .await
    .expect("a proposal records its creator");
    sqlx::query("UPDATE relation_proposal SET created_by_actor_row_id = NULL WHERE row_id = 2")
        .execute(pool)
        .await
        .expect_err("the creator never changes");
}

#[tokio::test]
async fn a_merge_successor_is_append_only_and_may_repeat_across_proposals() {
    let dir = tempfile::tempdir().unwrap();
    let db = file_database(&dir).await;
    db.migrate().await.unwrap();
    seed_v2(db.pool()).await;
    let pool = db.pool();
    let id = "00000000-0000-7000-8000-000000000009";
    sqlx::query("INSERT INTO proposal_merge_successor VALUES (1, ?)")
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("UPDATE proposal_merge_successor SET successor_public_id = 'x'")
        .execute(pool)
        .await
        .expect_err("the named identity never changes");
    sqlx::query("DELETE FROM proposal_merge_successor")
        .execute(pool)
        .await
        .expect_err("the named identity is never removed");
    // A rejected proposal's name must not block a later one: acceptance, not
    // storage, decides which proposal creates the identity.
    sqlx::query(
        "INSERT INTO relation_proposal (public_id, proposal_revision, kind, basis_digest,
             evidence_digest, config_revision_row_id, state, created_sequence, created_at)
         VALUES ('00000000-0000-7000-8000-000000000007', 1, 'manual_relation', 'b3', 'e3', 1,
             'pending', 1, ?)",
    )
    .bind(TS)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO proposal_merge_successor VALUES (2, ?)")
        .bind(id)
        .execute(pool)
        .await
        .expect("a second proposal may name the same identity");
}

#[tokio::test]
async fn a_mosaic_revision_edge_needs_both_endpoints_pinned() {
    let dir = tempfile::tempdir().unwrap();
    let db = file_database(&dir).await;
    db.migrate().await.unwrap();
    let trigger: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master
         WHERE type = 'trigger' AND name = 'guard_i_mosaic_revision_edge_endpoints'",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(trigger, 1);
}

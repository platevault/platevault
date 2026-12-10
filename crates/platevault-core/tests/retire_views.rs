// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Retire location review names the installed View entries that place the
//! location's copies (LIB-FR-15, VSEL-FR-09; J28 S11; astro_plan-31cwu).

#[path = "support/apply.rs"]
mod apply_support;

use std::collections::BTreeSet;

use apply_support::world;
use platevault_core::*;
use uuid::Uuid;

/// After Apply, the Project's View places the captures it holds: the review of
/// the captures location names that View, at its generation, with exactly
/// the copies its entries place, and records that Views were consulted.
#[tokio::test]
async fn retire_review_names_the_view_entries_placing_the_copies() {
    let world = world(ViewMode::Symlinks).await;
    assert_eq!(world.apply().await.outcome, Some(ApplyOutcome::Applied));
    let placed: BTreeSet<Uuid> = sqlx_ids(&world).await;
    assert!(!placed.is_empty(), "the View places captures copies");

    let review = world.library.review_retire_location(world.captures.id).await.unwrap();

    let views: Vec<&AssetReference> = review
        .references
        .iter()
        .filter(|reference| reference.kind == ReferenceKind::View)
        .collect();
    assert_eq!(views.len(), 1, "{:#?}", review.references);
    assert_eq!(views[0].id, world.project);
    assert_eq!(views[0].name, apply_support::PROJECT);
    let held: BTreeSet<Uuid> = views[0].asset_ids.iter().copied().collect();
    assert_eq!(held, placed);
    assert!(review.consulted.contains(&ReferenceKind::View), "{:?}", review.consulted);
}

/// Before any Apply there is no View: Views are consulted and name nothing.
#[tokio::test]
async fn retire_review_without_a_view_names_no_view_entry() {
    let world = world(ViewMode::Symlinks).await;

    let review = world.library.review_retire_location(world.captures.id).await.unwrap();

    assert!(review.references.iter().all(|reference| reference.kind != ReferenceKind::View));
    assert!(review.consulted.contains(&ReferenceKind::View), "{:?}", review.consulted);
}

/// One copy placed twice in one View is two entries: the review names both,
/// each by the entry's own path under `View/`, not the copy's source path.
#[tokio::test]
async fn retire_review_names_each_view_entry_by_its_own_path() {
    use sqlx::Row;
    let world = world(ViewMode::Symlinks).await;
    assert_eq!(world.apply().await.outcome, Some(ApplyOutcome::Applied));
    let mut conn = world.conn().await;
    let row = sqlx::query(
        "SELECT e.generation, e.seq, e.asset_id, e.entry FROM view_manifest_entries e \
         JOIN view_manifests m ON m.project_id = e.project_id AND m.generation = e.generation \
         JOIN assets a ON a.id = e.asset_id WHERE m.state = 'installed' AND a.location_id = ?1 \
         ORDER BY e.seq LIMIT 1",
    )
    .bind(world.captures.id.to_string())
    .fetch_one(&mut conn)
    .await
    .unwrap();
    let asset: Uuid = row.get::<String, _>("asset_id").parse().unwrap();
    let first: serde_json::Value = serde_json::from_str(&row.get::<String, _>("entry")).unwrap();
    let first_path: NativePath = serde_json::from_value(first["path"].clone()).unwrap();
    let max_seq: i64 = sqlx::query_scalar(
        "SELECT MAX(seq) FROM view_manifest_entries WHERE project_id = ?1 AND generation = ?2",
    )
    .bind(world.project.to_string())
    .bind(row.get::<i64, _>("generation"))
    .fetch_one(&mut conn)
    .await
    .unwrap();
    let seq = max_seq + 1;
    let second_path = NativePath::from_path(std::path::Path::new("Extra/Light_again.fits"));
    let mut second = first.clone();
    second["seq"] = serde_json::json!(seq);
    second["path"] = serde_json::to_value(&second_path).unwrap();
    // A second placement, added past the triggers that keep an installed View fixed.
    sqlx::query("DROP TRIGGER view_manifest_entries_built_insert")
        .execute(&mut conn)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO view_manifest_entries (project_id, generation, seq, path_key, input, placement, \
         capture_key, asset_id, master_id, group_id, source_sha256, entry) \
         SELECT project_id, generation, ?1, CAST(?2 AS BLOB), input, placement, capture_key, asset_id, \
         master_id, group_id, source_sha256, ?3 FROM view_manifest_entries \
         WHERE project_id = ?4 AND generation = ?5 AND seq = ?6",
    )
    .bind(seq)
    .bind("Extra/Light_again.fits")
    .bind(second.to_string())
    .bind(world.project.to_string())
    .bind(row.get::<i64, _>("generation"))
    .bind(row.get::<i64, _>("seq"))
    .execute(&mut conn)
    .await
    .unwrap();

    let review = world.library.review_retire_location(world.captures.id).await.unwrap();

    let view = review.references.iter().find(|r| r.kind == ReferenceKind::View).unwrap();
    let source = &review.assets.iter().find(|a| a.asset_id == asset).unwrap().relative_path;
    let paths: Vec<&NativePath> =
        view.entries.iter().filter(|e| e.asset_id == asset).map(|e| &e.path).collect();
    assert_eq!(paths, [&first_path, &second_path], "{:#?}", view.entries);
    assert_ne!(&first_path, source, "an entry names its View path, not the copy's source path");
    assert_eq!(view.asset_ids.iter().filter(|a| **a == asset).count(), 1);
}

/// A View whose entries outlive its header is unreadable, not absent: the
/// review fails naming the Project's View, and so does confirming an earlier review.
#[tokio::test]
async fn retire_fails_when_the_view_header_is_gone() {
    let world = world(ViewMode::Symlinks).await;
    assert_eq!(world.apply().await.outcome, Some(ApplyOutcome::Applied));
    let earlier = world.library.review_retire_location(world.captures.id).await.unwrap();
    let mut conn = world.conn().await;
    for sql in [
        "PRAGMA foreign_keys = OFF",
        "DROP TRIGGER view_manifests_kept",
        "DELETE FROM view_manifests WHERE state = 'installed'",
    ] {
        sqlx::query(sql).execute(&mut conn).await.unwrap();
    }
    assert_view_unreadable(&world, &earlier).await;
}

/// An installed entry that does not decode (its path is gone) fails the
/// review and confirmation, naming the Project's View.
#[tokio::test]
async fn retire_fails_when_a_view_entry_is_unreadable() {
    let world = world(ViewMode::Symlinks).await;
    assert_eq!(world.apply().await.outcome, Some(ApplyOutcome::Applied));
    let earlier = world.library.review_retire_location(world.captures.id).await.unwrap();
    let mut conn = world.conn().await;
    for sql in [
        "DROP TRIGGER view_manifest_entries_built_update",
        "UPDATE view_manifest_entries SET entry = json_remove(entry, '$.path') \
         WHERE asset_id IS NOT NULL",
    ] {
        sqlx::query(sql).execute(&mut conn).await.unwrap();
    }
    assert_view_unreadable(&world, &earlier).await;
}

/// Only the index of the entries is wrong (it names a calibration copy outside
/// the location) while each stored entry still places a captures copy: the
/// review and the confirmation fail instead of dropping the entries.
#[tokio::test]
async fn retire_fails_when_only_the_view_index_names_other_assets() {
    let world = world(ViewMode::Symlinks).await;
    assert_eq!(world.apply().await.outcome, Some(ApplyOutcome::Applied));
    let earlier = world.library.review_retire_location(world.captures.id).await.unwrap();
    let mut conn = world.conn().await;
    let other: String = sqlx::query_scalar("SELECT id FROM assets WHERE location_id != ?1 LIMIT 1")
        .bind(world.captures.id.to_string())
        .fetch_one(&mut conn)
        .await
        .unwrap();
    sqlx::query("DROP TRIGGER view_manifest_entries_built_update")
        .execute(&mut conn)
        .await
        .unwrap();
    sqlx::query("UPDATE view_manifest_entries SET asset_id = ?1 WHERE asset_id IS NOT NULL")
        .bind(other)
        .execute(&mut conn)
        .await
        .unwrap();
    assert_view_unreadable(&world, &earlier).await;
}

/// A calibration Master placed in the View is indexed by its Master id with no
/// asset id. It is not damage: reviewing the location still succeeds.
#[tokio::test]
async fn retire_review_accepts_a_master_entry_with_no_asset_id() {
    let world = world(ViewMode::Symlinks).await;
    assert_eq!(world.apply().await.outcome, Some(ApplyOutcome::Applied));
    let mut conn = world.conn().await;
    for sql in ["PRAGMA foreign_keys = OFF", "DROP TRIGGER view_manifest_entries_built_update"] {
        sqlx::query(sql).execute(&mut conn).await.unwrap();
    }
    let changed = sqlx::query(
        "UPDATE view_manifest_entries SET asset_id = NULL, master_id = ?1, \
         entry = json_set(entry, '$.source', json_object('source', 'master', \
         'kind', input, 'masterId', ?1, 'revision', 1)) \
         WHERE seq = (SELECT MIN(seq) FROM view_manifest_entries WHERE input != 'light')",
    )
    .bind(Uuid::new_v4().to_string())
    .execute(&mut conn)
    .await
    .unwrap()
    .rows_affected();
    assert!(changed > 0, "the View holds a calibration entry to turn into a Master entry");

    world.library.review_retire_location(world.captures.id).await.unwrap();
}

async fn assert_view_unreadable(world: &apply_support::World, earlier: &RetireReview) {
    let named = |error: LibraryError| {
        let text = error.to_string();
        assert!(text.contains(apply_support::PROJECT), "{text}");
        assert!(matches!(error, LibraryError::PersistenceFailure(_)), "{error:?}");
    };
    named(world.library.review_retire_location(world.captures.id).await.unwrap_err());
    named(
        world
            .library
            .retire_location(earlier.id, world.captures.id, earlier.expected_revision)
            .await
            .unwrap_err(),
    );
}

/// The captures copies the installed View's entries place, read from the catalog.
async fn sqlx_ids(world: &apply_support::World) -> BTreeSet<Uuid> {
    use sqlx::Row;
    let mut conn = world.conn().await;
    let rows = sqlx::query(
        "SELECT DISTINCT e.asset_id FROM view_manifest_entries e JOIN view_manifests m \
         ON m.project_id = e.project_id AND m.generation = e.generation \
         JOIN assets a ON a.id = e.asset_id \
         WHERE m.state = 'installed' AND a.location_id = ?1",
    )
    .bind(world.captures.id.to_string())
    .fetch_all(&mut conn)
    .await
    .unwrap();
    rows.iter().map(|row| row.get::<String, _>("asset_id").parse().unwrap()).collect()
}

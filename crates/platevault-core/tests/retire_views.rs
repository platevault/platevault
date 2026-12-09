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

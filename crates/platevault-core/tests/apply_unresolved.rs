// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Unresolved inputs on the Apply sheet (spec 066 VSEL-FR-09, VSEL-FR-15,
//! VSEL-AC-09; astro_plan-pu85p): a held, included capture that can't be
//! placed is listed with its session, capture and reason, and Apply refuses
//! instead of leaving it out of the build.

#[path = "support/apply.rs"]
mod apply_support;

use std::fs;

use apply_support::{catalogued, World, HA, OIII};
use platevault_core::apply::Unattended;
use platevault_core::*;
use uuid::Uuid;

fn unresolved_of(preview: &ApplyPreview, session: Uuid) -> Vec<&UnresolvedInput> {
    preview.unresolved.iter().filter(|input| input.session_id == session).collect()
}

/// Apply refuses this sheet and the View is left as it was.
async fn refused(world: &World, preview: &ApplyPreview) {
    assert!(!preview.blockers.is_empty(), "{preview:#?}");
    world.library.apply(&World::request(preview), &Unattended).await.unwrap_err();
    assert!(!world.view().exists(), "nothing was built");
}

#[tokio::test]
async fn a_capture_whose_only_copy_left_the_library_is_listed_and_refuses_apply() {
    for (availability, reason) in
        [("trashed", UnresolvedReason::Trashed), ("retired", UnresolvedReason::Retired)]
    {
        let world = catalogued(ViewMode::Copies).await;
        let held = world.hold(HA[0]).await;
        let other = world.hold(OIII[0]).await;
        let before = world.preview().await;
        assert!(before.unresolved.is_empty(), "{before:#?}");
        assert!(before.blockers.is_empty(), "{before:#?}");

        world
            .sql(
                "UPDATE assets SET availability = ?2 WHERE session_id = ?1",
                &[&held.to_string(), availability],
            )
            .await;
        let preview = world.preview().await;

        let listed = unresolved_of(&preview, held);
        assert!(!listed.is_empty(), "{availability}: {preview:#?}");
        assert!(listed.iter().all(|input| input.reason == reason), "{listed:#?}");
        assert!(
            listed.iter().all(|input| input.path.display().contains("Light_00")),
            "the last path is named: {listed:#?}"
        );
        assert!(unresolved_of(&preview, other).is_empty(), "the other session is placed");
        refused(&world, &preview).await;
    }
}

#[tokio::test]
async fn a_missing_or_unreadable_original_is_listed_with_its_reason() {
    let world = catalogued(ViewMode::Copies).await;
    let gone = world.hold(HA[0]).await;
    let odd = world.hold(OIII[0]).await;
    let root = world.captures.path.to_path_buf().unwrap();
    for frame in HA {
        fs::remove_file(root.join(frame)).unwrap();
    }
    for frame in OIII {
        let path = root.join(frame);
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
    }

    let preview = world.preview().await;

    let missing = unresolved_of(&preview, gone);
    assert!(!missing.is_empty(), "{preview:#?}");
    assert!(missing.iter().all(|input| input.reason == UnresolvedReason::Missing), "{missing:#?}");
    let unreadable = unresolved_of(&preview, odd);
    assert!(!unreadable.is_empty(), "{preview:#?}");
    assert!(
        unreadable.iter().all(|input| input.reason == UnresolvedReason::Unreadable),
        "{unreadable:#?}"
    );
    refused(&world, &preview).await;
}

#[tokio::test]
async fn an_offline_original_is_listed_with_its_reason() {
    let world = catalogued(ViewMode::Copies).await;
    let held = world.hold(HA[0]).await;
    let root = world.captures.path.to_path_buf().unwrap();
    fs::rename(&root, root.with_file_name("Captures (unmounted)")).unwrap();

    let preview = world.preview().await;

    let listed = unresolved_of(&preview, held);
    assert!(!listed.is_empty(), "{preview:#?}");
    assert!(listed.iter().all(|input| input.reason == UnresolvedReason::Offline), "{listed:#?}");
    refused(&world, &preview).await;
}

#[tokio::test]
async fn an_excluded_capture_is_not_unresolved() {
    let world = catalogued(ViewMode::Copies).await;
    let held = world.hold(HA[0]).await;
    world
        .sql(
            "UPDATE project_captures SET inclusion = 'excluded', basis = 'user' \
             WHERE session_id = ?1",
            &[&held.to_string()],
        )
        .await;
    world
        .sql(
            "UPDATE assets SET availability = 'trashed' WHERE session_id = ?1",
            &[&held.to_string()],
        )
        .await;

    let preview = world.preview().await;

    assert!(preview.unresolved.is_empty(), "{preview:#?}");
}

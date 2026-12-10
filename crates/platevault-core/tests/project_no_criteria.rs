// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! J20 S9 (astro_plan-sqs0j.1): a Project may hold no subject and no rig while
//! it is edited; Apply and suggestions need one of each.

#[path = "support/apply.rs"]
mod apply_support;

use apply_support::{catalogued, World};
use platevault_core::apply::Unattended;
use platevault_core::*;

async fn emptied(subjects: bool, rigs: bool) -> World {
    let world = catalogued(ViewMode::Symlinks).await;
    let catalog = world.catalog();
    // The hand-made group sits on the rig; a rig with groups can't leave.
    let revision = catalog.project(world.project).await.unwrap().revision;
    catalog.remove_project_group(world.project, revision, world.group).await.unwrap();
    if subjects {
        let revision = catalog.project(world.project).await.unwrap().revision;
        catalog.set_project_subjects(world.project, revision, &[]).await.unwrap();
    }
    if rigs {
        let revision = catalog.project(world.project).await.unwrap().revision;
        catalog.set_project_rigs(world.project, revision, &[]).await.unwrap();
    }
    world
}

fn refusal(error: &LibraryError) -> &str {
    match error {
        LibraryError::InvalidInput(message) => message,
        other => panic!("expected InvalidInput, got {other:?}"),
    }
}

#[tokio::test]
async fn apply_is_refused_with_no_subject_or_no_rig() {
    for (subjects, rigs, named) in [
        (true, false, "no subject"),
        (false, true, "no rig"),
        (true, true, "no subject and no rig"),
    ] {
        let world = emptied(subjects, rigs).await;
        let request = World::request(&world.preview().await);
        let error = world.library.apply(&request, &Unattended).await.unwrap_err();
        assert!(refusal(&error).contains(named), "{error:?}");
    }
}

#[tokio::test]
async fn no_subject_or_no_rig_suggests_nothing() {
    for (subjects, rigs) in [(true, false), (false, true)] {
        let world = emptied(subjects, rigs).await;
        let inputs = world.library.project_inputs(world.project).await.unwrap();
        assert!(inputs.suggestions.is_empty(), "{subjects} {rigs}");
    }
}

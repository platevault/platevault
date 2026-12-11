// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! J20 S9 (astro_plan-sqs0j.1): a Project may hold no subject and no rig while
//! it is edited; the Apply sheet, Apply and suggestions need one of each.
//! Recovery after a restart may still restore or settle an interrupted swap,
//! but never installs a build for a Project without them.

#[path = "support/apply.rs"]
mod apply_support;

use std::fs;
use std::sync::Arc;

use apply_support::{catalogued, world, Recorder, World};
use platevault_core::apply::{ApplyControl, Unattended};
use platevault_core::*;

/// Each missing list, then both, with what the refusal names.
const CASES: [(bool, bool, &str); 3] =
    [(true, false, "no subject"), (false, true, "no rig"), (true, true, "no subject and no rig")];

/// A Project nothing holds; the hand-made group sits on the rig, and a rig
/// with groups can't leave, so it goes first.
async fn ungrouped() -> World {
    let world = catalogued(ViewMode::Symlinks).await;
    let catalog = world.catalog();
    let revision = catalog.project(world.project).await.unwrap().revision;
    catalog.remove_project_group(world.project, revision, world.group).await.unwrap();
    world
}

async fn clear(world: &World, subjects: bool, rigs: bool) {
    let catalog = world.catalog();
    if subjects {
        let revision = catalog.project(world.project).await.unwrap().revision;
        catalog.set_project_subjects(world.project, revision, &[]).await.unwrap();
    }
    if rigs {
        let revision = catalog.project(world.project).await.unwrap().revision;
        catalog.set_project_rigs(world.project, revision, &[]).await.unwrap();
    }
}

/// The refusal's diagnostic; it names the empty list (063 FR-045).
fn refusal(error: &LibraryError) -> &str {
    match error {
        LibraryError::InvalidField { field, message } => {
            let list = if message.contains("no subject") { "subjects" } else { "rigIds" };
            assert_eq!(field.as_str(), list, "{message}");
            message
        }
        other => panic!("expected InvalidInput, got {other:?}"),
    }
}

/// The sheet, a direct Apply and a background start each refuse for what
/// is missing, never as a stale sheet, and nothing is reserved or made.
#[tokio::test(flavor = "multi_thread")]
async fn the_sheet_apply_and_start_refuse_with_no_subject_or_no_rig() {
    for (subjects, rigs, named) in CASES {
        let world = ungrouped().await;
        // The sheet is reviewed while the Project still has both.
        let request = World::request(&world.preview().await);
        clear(&world, subjects, rigs).await;

        let error = world.library.apply_preview(world.project).await.unwrap_err();
        assert_eq!(refusal(&error), format!("the Project has {named}"), "preview");
        let error = world.library.apply(&request, &Unattended).await.unwrap_err();
        assert_eq!(refusal(&error), format!("the Project has {named}"), "apply");
        let control: Arc<dyn ApplyControl> = Arc::new(Unattended);
        let error = world.library.start_apply(&request, control).await.unwrap_err();
        assert_eq!(refusal(&error), format!("the Project has {named}"), "start");

        assert_eq!(world.catalog().unsettled_applies().await.unwrap().len(), 0, "nothing reserved");
        assert!(!world.folder().exists(), "no Project folder was made");
    }
}

#[tokio::test]
async fn no_subject_or_no_rig_suggests_nothing() {
    for (subjects, rigs, _) in CASES {
        let world = ungrouped().await;
        clear(&world, subjects, rigs).await;
        let inputs = world.library.project_inputs(world.project).await.unwrap();
        assert!(inputs.suggestions.is_empty(), "{subjects} {rigs}");
    }
}

// ── Recovery after a restart ────────────────────────────────────────────────

async fn interrupted_at(world: &World, phase: ApplyPhase) -> ApplyReport {
    let control = Recorder::default();
    *control.stop_at.lock().unwrap() = Some(phase);
    let preview = world.preview().await;
    let report = world.library.apply(&World::request(&preview), &control).await.unwrap();
    assert_eq!(report.outcome, None, "stopped at {phase:?}");
    report
}

/// A Project whose View is applied, with a second Apply reviewed and
/// stopped at `phase`; the View as it was before the second.
async fn swapping(phase: ApplyPhase) -> (World, Vec<String>, ApplyReport) {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let before = World::tree(&world.view());
    world.bump().await;
    let report = interrupted_at(&world, phase).await;
    (world, before, report)
}

/// The rigs leave behind the catalog's back: a group of the Project is on
/// the rig, which the setter refuses.
async fn drop_rigs(world: &World) {
    world
        .sql("DELETE FROM project_rigs WHERE project_id = ?1", &[&world.project.to_string()])
        .await;
}

/// The new View was renamed in, then moved out again: only renaming the
/// build in once more would continue the install.
fn uninstall(world: &World) {
    assert!(world.view().exists() && !world.building().exists());
    fs::rename(world.view(), world.building()).unwrap();
}

/// Restoring the old View after its move aside is no install: it still
/// runs for a Project with no rig.
#[tokio::test]
async fn a_restart_restores_the_old_view_with_no_rig() {
    let (mut world, before, report) = swapping(ApplyPhase::OldMoved).await;
    drop_rigs(&world).await;

    world.reopen().await;
    assert_eq!(World::tree(&world.view()), before);
    assert!(!world.previous().exists());
    assert_eq!(world.journal(report.operation_id).await.outcome, Some(ApplyOutcome::Failed));
}

/// Past `NewInstalled` only renaming the build in again settles the swap.
/// With both lists that runs; with no rig nothing moves and recovery
/// refuses until the Project has a rig again, then finishes.
#[tokio::test]
async fn a_restart_installs_no_build_until_the_project_has_a_rig() {
    let (mut world, _, report) = swapping(ApplyPhase::NewInstalled).await;
    uninstall(&world);
    world.reopen().await;
    assert_eq!(world.journal(report.operation_id).await.outcome, Some(ApplyOutcome::Applied));
    assert!(world.view().exists() && !world.building().exists(), "the build was installed");

    let (mut world, _, report) = swapping(ApplyPhase::NewInstalled).await;
    uninstall(&world);
    drop_rigs(&world).await;
    world.reopen().await;
    assert!(!world.view().exists() && world.building().exists(), "nothing moved");
    assert!(world.previous().exists(), "the old View stays aside");
    assert_eq!(world.journal(report.operation_id).await.outcome, None);
    let error = world.library.recover_applies().await.unwrap_err();
    assert_eq!(refusal(&error), "the Project has no rig");

    world
        .sql(
            "INSERT INTO project_rigs (project_id, equipment_id, position) VALUES (?1, ?2, 0)",
            &[&world.project.to_string(), &world.rig.to_string()],
        )
        .await;
    let reports = world.library.recover_applies().await.unwrap();
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].outcome, Some(ApplyOutcome::Applied), "{reports:#?}");
    assert!(world.view().exists() && !world.building().exists());
}

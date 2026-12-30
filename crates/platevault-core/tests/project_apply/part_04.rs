// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use uuid::Uuid;

use super::*;

/// Hold a started Apply once `at` is recorded; its operation id and the
/// release for the gate.
async fn held_at(world: &World, at: ApplyPhase) -> (Uuid, std::sync::mpsc::Sender<()>) {
    let preview = world.preview().await;
    let (gate, arrived, release) = Gate::at(at);
    let started =
        world.library.start_apply(&World::request(&preview), Arc::new(gate)).await.unwrap();
    let ApplyStatus::Running { progress, .. } = started else { panic!("{started:#?}") };
    tokio::task::block_in_place(|| arrived.recv_timeout(PATIENCE)).expect("the run reaches it");
    (progress.operation_id, release)
}

/// Every long-lived process shows progress: the Apply is recorded, and reads
/// Running through both status reads, before the first original is
/// snapshotted.
#[tokio::test(flavor = "multi_thread")]
async fn the_apply_is_recorded_before_its_snapshot_starts() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    world.bump().await;
    let (operation, release) = held_at(&world, ApplyPhase::Reserved).await;

    let status = world.library.apply_status(operation).await.unwrap();
    assert!(
        matches!(&status, ApplyStatus::Running { progress, .. } if progress.phase == ApplyPhase::Reserved),
        "{status:#?}"
    );
    let latest = world.library.latest_apply_status(world.project).await.unwrap();
    assert!(
        matches!(&latest, Some(ApplyStatus::Running { progress, .. }) if progress.operation_id == operation),
        "the Project's latest Apply is this one: {latest:#?}"
    );
    release.send(()).unwrap();
    world.settled(operation).await;
}

/// The snapshot phase counts the originals it checked against the ones it
/// must check, as the build counts placed against total; the build then
/// counts from zero again.
#[tokio::test(flavor = "multi_thread")]
async fn the_snapshot_reports_how_many_sources_it_checked() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    world.bump().await;
    let (operation, release) = held_at(&world, ApplyPhase::SourcesVerified).await;

    let status = world.library.apply_status(operation).await.unwrap();
    let ApplyStatus::Running { progress, .. } = status else { panic!("{status:#?}") };
    assert_eq!(progress.phase, ApplyPhase::SourcesVerified);
    assert!(progress.total > 0, "the snapshot knows how many sources it checks: {progress:#?}");
    assert_eq!(progress.placed, progress.total, "every source was checked: {progress:#?}");
    release.send(()).unwrap();

    let report = world.settled(operation).await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
}

// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

/// PREP-FR-09 (astro-plan-wre19.6): starting Apply returns Running with its
/// operation id once the reservation committed, while the build runs on;
/// Cancel by that id reads Running with Cancel requested, never an outcome
/// of its own, and the Apply then settles Canceled with the old View kept,
/// its report durable. A Cancel once it settled reads that report.
#[tokio::test(flavor = "multi_thread")]
async fn a_started_apply_returns_its_id_at_once_and_cancel_settles_it_canceled() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let before = World::tree(&world.view());
    world.bump().await;
    let preview = world.preview().await;
    let (gate, arrived, release) = Gate::at(ApplyPhase::SourcesVerified);

    let started =
        world.library.start_apply(&World::request(&preview), Arc::new(gate)).await.unwrap();
    let ApplyStatus::Running { progress, cancel_requested: false } = started else {
        panic!("not running as it starts: {started:#?}");
    };
    assert_eq!(progress.project_id, world.project);
    assert_eq!(progress.waiting, None);
    let operation = progress.operation_id;
    tokio::task::block_in_place(|| arrived.recv_timeout(PATIENCE)).expect("the build runs on");
    let canceling = world.library.cancel_apply(operation).await.unwrap();
    assert!(
        matches!(canceling, ApplyStatus::Running { cancel_requested: true, .. }),
        "Cancel reports no outcome of its own: {canceling:#?}"
    );
    release.send(()).unwrap();

    let report = world.settled(operation).await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Canceled), "{report:#?}");
    assert_eq!(report.stop, Some(ApplyStop::Canceled), "{report:#?}");
    assert_eq!(World::tree(&world.view()), before, "the old View is unchanged");
    assert!(!world.building().exists());
    let journal = world.journal(operation).await;
    assert_eq!(
        (journal.phase, journal.outcome),
        (ApplyPhase::Settled, Some(ApplyOutcome::Canceled))
    );
    assert_eq!(
        world.library.cancel_apply(operation).await.unwrap(),
        ApplyStatus::Settled { report },
        "a Cancel after it settled changes nothing"
    );
}

/// PREP-FR-09: an Apply `PlateVault` stopped during reads Stopped, never
/// Running, since nothing runs it; after a restart it reads the report the
/// recovery settled it with.
#[tokio::test]
async fn an_apply_nothing_runs_never_reads_running_across_a_restart() {
    let mut world = world(ViewMode::Copies).await;
    world.apply().await;
    world.bump().await;
    let report = interrupted_at(&world, ApplyPhase::Building).await;
    let operation = report.operation_id;

    let stopped = world.library.apply_status(operation).await.unwrap();
    assert!(
        matches!(&stopped, ApplyStatus::Stopped { progress, error: None }
            if progress.phase == ApplyPhase::Building),
        "{stopped:#?}"
    );
    assert!(matches!(
        world.library.cancel_apply(operation).await.unwrap(),
        ApplyStatus::Stopped { .. }
    ));

    world.reopen().await;
    let ApplyStatus::Settled { report } = world.library.apply_status(operation).await.unwrap()
    else {
        panic!("the restart settles it");
    };
    assert_eq!(report.outcome, Some(ApplyOutcome::Failed), "{report:#?}");
    assert_eq!(report.stop, Some(ApplyStop::Interrupted), "{report:#?}");
    let unknown = world.library.apply_status(uuid::Uuid::new_v4()).await.unwrap_err();
    assert_eq!(unknown.code(), LibraryErrorCode::NotFound);
}

/// PREP-FR-09: a started Apply whose run breaks off with an error, here
/// with `View/` left without the old View, reads Stopped with that error,
/// never as if `PlateVault` closed during it, and the next start still
/// restores the old View and settles it.
#[tokio::test(flavor = "multi_thread")]
async fn a_started_apply_that_breaks_off_reads_stopped_with_its_error() {
    let mut world = world(ViewMode::Copies).await;
    world.apply().await;
    let before = World::tree(&world.view());
    world.bump().await;
    let preview = world.preview().await;

    let started = world
        .library
        .start_apply(&World::request(&preview), Arc::new(TakesView(world.view())))
        .await
        .unwrap();
    let ApplyStatus::Running { progress: began, cancel_requested: false } = started else {
        panic!("not running as it starts: {started:#?}");
    };
    assert_eq!((began.project_id, began.phase), (world.project, ApplyPhase::Reserved));
    let operation = began.operation_id;
    let deadline = std::time::Instant::now() + PATIENCE;
    let stopped = loop {
        match world.library.apply_status(operation).await.unwrap() {
            ApplyStatus::Running { .. } => {}
            status => break status,
        }
        assert!(std::time::Instant::now() < deadline, "Apply {operation} never stopped");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    };

    let ApplyStatus::Stopped { progress, error: Some(error) } = &stopped else {
        panic!("it reads Stopped with why: {stopped:#?}");
    };
    assert_eq!(progress.phase, ApplyPhase::OldMoved, "{stopped:#?}");
    assert_eq!(progress.started_at, began.started_at, "it started when it reserved the Project");
    assert_eq!(error.code, LibraryErrorCode::IdentityConflict, "{error:#?}");
    assert_eq!(error.identity, Some(world.project), "{error:#?}");
    assert_eq!(world.library.cancel_apply(operation).await.unwrap(), stopped, "Cancel leaves it");
    assert_eq!(fs::read_dir(world.view()).unwrap().count(), 0, "View/ holds no View");
    assert_eq!(World::tree(&world.previous()), before, "the old View is kept whole");

    fs::remove_dir(world.view()).unwrap();
    world.reopen().await;
    assert_eq!(World::tree(&world.view()), before, "the restart restores the old View");
    let ApplyStatus::Settled { report } = world.library.apply_status(operation).await.unwrap()
    else {
        panic!("the restart settles it");
    };
    assert_eq!(report.outcome, Some(ApplyOutcome::Failed), "{report:#?}");
}

/// CAL-AC-21: a session the user switched from its master flat to its raw
/// flats gets the raw flats in the next Apply, and the master no longer.
#[cfg(unix)]
#[tokio::test]
async fn switching_a_session_from_its_master_flat_to_raw_flats_places_the_raw_flats_next() {
    let world = catalogued(ViewMode::Symlinks).await;
    let session = world.hold(HA[0]).await;
    let master = Box::pin(adopted_siril_master_flat(&world)).await;
    let reassign = |input: InputRef| {
        let world = &world;
        async move {
            let generation = world
                .catalog()
                .session_calibration(session, InventoryProbe::default())
                .await
                .unwrap()
                .calibration
                .generation;
            world
                .library
                .reassign_calibration(session, InputKind::Flat, input, generation, None)
                .await
        }
    };
    reassign(InputRef::Master { master_id: master.id, revision: master.revision }).await.unwrap();
    world.bump().await;
    let flats = |preview: &ApplyPreview| -> Vec<EntrySource> {
        preview
            .entries
            .iter()
            .filter(|entry| entry.source.calibration_kind() == Some(InputKind::Flat))
            .map(|entry| entry.source)
            .collect()
    };
    let with_master = world.preview().await;
    assert_eq!(
        flats(&with_master),
        [EntrySource::Master {
            kind: InputKind::Flat,
            master_id: master.id,
            revision: master.revision
        }],
        "the master flat"
    );
    assert_eq!(world.apply().await.outcome, Some(ApplyOutcome::Applied));

    let raw = world.session_of(&world.calibration, HA_FLATS[0]).await;
    reassign(InputRef::RawSet { session_id: raw.id, grouping_revision: raw.grouping_revision })
        .await
        .unwrap();
    world.bump().await;
    let with_raw = world.preview().await;
    let placed = flats(&with_raw);
    assert_eq!(placed.len(), HA_FLATS.len(), "{placed:#?}");
    assert!(
        placed.iter().all(|source| matches!(source,
            EntrySource::CalibrationFrame { kind: InputKind::Flat, session_id, .. }
                if *session_id == raw.id)),
        "the raw flats, never the master: {placed:#?}"
    );
    assert_eq!(world.apply().await.outcome, Some(ApplyOutcome::Applied));
    let tree = World::tree(&world.view());
    assert!(!tree.iter().any(|path| path.contains("masterFlat")), "{tree:#?}");
    // Apply placed both raw flats: each is in the View and reads its HA_FLATS source.
    let view = world.view();
    let mut placed_nodes: Vec<_> = tree
        .iter()
        .filter(|path| path.to_lowercase().contains("flat"))
        .map(|path| file_node(&view.join(path)))
        .collect();
    let mut source_nodes: Vec<_> =
        HA_FLATS.iter().map(|path| file_node(&world.calibration_file(path))).collect();
    placed_nodes.sort_unstable();
    source_nodes.sort_unstable();
    assert_eq!(placed_nodes, source_nodes, "both raw flats, each from its source: {tree:#?}");
}

/// PREP-FR-03, PREP-FR-08: a Symlinks View with patched copies reports the
/// linked count beside the copies, the entries that can't be links with
/// their paths, the operation count, and the footprint of the other mode.
#[tokio::test]
async fn the_sheet_reports_the_review_facts_and_the_linked_count() {
    let world = corrected(ViewMode::Symlinks).await;
    let preview = world.preview().await;
    let total = u64::try_from(preview.entries.len()).unwrap();
    assert_eq!(preview.operation_count, total);
    assert_eq!(preview.footprint.frames, 2);
    assert_eq!(preview.footprint.linked, total - 2);
    assert_eq!(preview.mode_incompatible.len(), 2, "{:#?}", preview.mode_incompatible);
    assert_eq!(
        preview.mode_incompatible.iter().map(|entry| entry.size_bytes).sum::<u64>(),
        preview.footprint.bytes
    );
    assert_eq!(preview.other_mode_footprint.frames, total, "Copies makes every entry a file");
    assert_eq!(preview.other_mode_footprint.linked, 0);
    assert_eq!(preview.excluded_count, 0);
    assert!(preview.unsupported.is_empty() && preview.blockers.is_empty(), "{preview:#?}");
    assert!(preview.calibration.iter().all(|set| set.entries > 0), "{:#?}", preview.calibration);
    assert_ne!(preview.calibration.len(), 0);
}

/// PREP-FR-09: Apply reports the entries placed of the entries to place;
/// started, it reads 0 of the operation count, and it ends at all of them.
#[tokio::test]
async fn a_started_apply_reports_placed_of_total_items() {
    let world = world(ViewMode::Symlinks).await;
    let preview = world.preview().await;
    let status =
        world.library.start_apply(&World::request(&preview), Arc::new(Unattended)).await.unwrap();
    let ApplyStatus::Running { progress, .. } = &status else { panic!("{status:#?}") };
    assert_eq!(progress.total, preview.operation_count);
    let operation = progress.operation_id;
    let settled = loop {
        match world.library.apply_status(operation).await.unwrap() {
            ApplyStatus::Settled { report } => break report,
            ApplyStatus::Running { progress, .. } => {
                assert!(progress.placed <= progress.total, "{progress:#?}");
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            other @ ApplyStatus::Stopped { .. } => panic!("{other:#?}"),
        }
    };
    assert_eq!(settled.outcome, Some(ApplyOutcome::Applied), "{settled:#?}");
}

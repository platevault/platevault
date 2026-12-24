// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

/// STO-FR-06/07 (C5): the destination root is checked again before each
/// write. A folder replaced while Close was stopped receives nothing: every
/// file is Blocked with its source catalogued and its links unchanged, and
/// the Project closes without an archive.
#[tokio::test]
async fn a_resumed_archive_writes_nothing_into_a_replaced_destination_folder() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let request = close_all(&world, &archive, &review).await;
    let stop = StopAfter(AtomicUsize::new(1));
    let report = world.library.close_project(&request, trash.dyn_trash(), &stop).await.unwrap();
    assert_eq!(report.lifecycle, ProjectLifecycle::Closing, "{report:#?}");
    assert_eq!(World::tree(&archive_root), Vec::<String>::new(), "stopped before any write");
    replace_folder(&archive_root);

    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    assert!(progress.settled, "{progress:#?}");
    for step in &progress.moves {
        assert_eq!(step.outcome, Some(ArchiveMoveOutcome::Blocked), "{step:#?}");
        assert_eq!(
            step.reason.as_ref().map(|reason| reason.code),
            Some(ReasonCode::DestinationChanged)
        );
        assert!(!step.repointed);
        assert!(catalogued_at_source(&world, step.file.asset_id).await, "{step:#?}");
    }
    assert_eq!(World::tree(&archive_root), Vec::<String>::new(), "nothing is written");
    let status = world.library.wrap_up_status(world.project).await.unwrap();
    assert_eq!(status.lifecycle, ProjectLifecycle::Closed);
    assert!(world.light(HA[0]).exists() && world.light(OIII[0]).exists(), "originals stay");
    assert_eq!(trash.moved(), Vec::<std::path::PathBuf>::new());
    links_read_originals(&world, &review);
}

/// STO-FR-06/07 (C6): the archive copy is hashed again through a handle
/// proven to be it before its record or any kept-View link moves. A copy
/// changed in place after its verification is refused: the original stays
/// catalogued and at its path, and every link still reads it.
#[tokio::test]
async fn a_copy_changed_after_its_verification_moves_no_record_or_link() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, _) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let request = close_all(&world, &archive, &review).await;
    // Stops with the first file installed, before its verification.
    let installed = StopAfter(AtomicUsize::new(3));
    let report =
        world.library.close_project(&request, trash.dyn_trash(), &installed).await.unwrap();
    let progress = report.archive.unwrap();
    let first = progress.moves[0].clone();
    let operation = world
        .library
        .step_storage_operation(progress.storage_operation_id, trash.dyn_trash())
        .await
        .unwrap();
    let item = operation.items.iter().find(|item| item.seq == first.seq).unwrap();
    assert_eq!(item.phase, ItemPhase::DestinationVerified, "{item:#?}");
    // The verified copy is rewritten in place: same file, same size.
    let copy = first.file.to.to_path_buf().unwrap();
    let mut bytes = fs::read(&copy).unwrap();
    bytes[0] ^= 0xFF;
    fs::OpenOptions::new().write(true).open(&copy).unwrap().write_all(&bytes).unwrap();

    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    let step = progress.moves.iter().find(|step| step.seq == first.seq).unwrap();
    assert_eq!(step.outcome, Some(ArchiveMoveOutcome::Blocked), "{step:#?}");
    assert_eq!(
        step.reason.as_ref().map(|reason| reason.code),
        Some(ReasonCode::DestinationMismatch)
    );
    assert!(!step.repointed, "the record never moved to the changed copy");
    assert!(catalogued_at_source(&world, step.file.asset_id).await, "{step:#?}");
    assert!(first.file.from.to_path_buf().unwrap().exists(), "the original stays");
    let captures = world.captures.path.to_path_buf().unwrap();
    for link in review.links.iter().filter(|link| link.asset_id == step.file.asset_id) {
        let path = link.link.to_path_buf().unwrap();
        assert!(reads_below(&path, &captures), "{} was repointed", link.link.display());
    }
    assert!(
        !progress.repointed_links.iter().any(|link| link.asset_id == step.file.asset_id),
        "{progress:#?}"
    );
}

/// STO-FR-07/08, D06 (J28 S5-S9a): the progress names each file's journal
/// phase, each kept-View link's state and the expected and observed
/// reclaim; a blocked file retries alone from its verified copy, checked
/// again, while every other file keeps its outcome.
#[tokio::test]
async fn a_blocked_archive_file_retries_alone_from_its_recorded_phase() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, _) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let request = close_all(&world, &archive, &review).await;
    let installed = StopAfter(AtomicUsize::new(3));
    let report =
        world.library.close_project(&request, trash.dyn_trash(), &installed).await.unwrap();
    let progress = report.archive.unwrap();
    let expected: u64 = progress.moves.iter().map(|step| step.file.size_bytes).sum();
    assert_eq!(progress.expected_reclaim_bytes, expected, "{progress:#?}");
    assert_eq!(progress.trashed_bytes, 0, "nothing retired yet");
    let first = progress.moves[0].clone();
    assert_eq!(first.phase, ItemPhase::Installed, "{first:#?}");
    assert!(!first.destination_verified && !first.retryable, "{first:#?}");
    assert!(
        first.references.iter().all(|reference| reference.state == ArchiveReferenceState::Pending),
        "{first:#?}"
    );
    world
        .library
        .step_storage_operation(progress.storage_operation_id, trash.dyn_trash())
        .await
        .unwrap();
    let copy = first.file.to.to_path_buf().unwrap();
    let original = fs::read(&copy).unwrap();
    let mut bytes = original.clone();
    bytes[0] ^= 0xFF;
    fs::OpenOptions::new().write(true).open(&copy).unwrap().write_all(&bytes).unwrap();

    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    let blocked = progress.moves.iter().find(|step| step.seq == first.seq).unwrap().clone();
    assert_eq!(blocked.outcome, Some(ArchiveMoveOutcome::Blocked), "{blocked:#?}");
    assert_eq!(blocked.phase, ItemPhase::Settled);
    assert!(blocked.destination_verified && blocked.retryable, "{blocked:#?}");
    assert!(
        blocked
            .references
            .iter()
            .all(|reference| reference.state == ArchiveReferenceState::Blocked),
        "{blocked:#?}"
    );
    let others: Vec<_> = progress.moves.iter().filter(|step| step.seq != first.seq).collect();
    assert!(
        others.iter().all(|step| step.outcome == Some(ArchiveMoveOutcome::Archived)),
        "{progress:#?}"
    );
    assert!(others.iter().all(|step| step
        .references
        .iter()
        .all(|reference| { reference.state == ArchiveReferenceState::Completed })));
    let retired: u64 = others.iter().map(|step| step.file.size_bytes).sum();
    assert_eq!(progress.trashed_bytes, retired, "{progress:#?}");

    let retry = ArchiveRetryRequest {
        storage_operation_id: progress.storage_operation_id,
        seq: blocked.seq,
        item_revision: blocked.item_revision,
    };
    // Still changed: the retry checks the copy again and blocks again.
    let again =
        world.library.retry_archive_move(&retry, trash.dyn_trash(), &Unattended).await.unwrap();
    let step = again.moves.iter().find(|step| step.seq == blocked.seq).unwrap().clone();
    assert_eq!(step.outcome, Some(ArchiveMoveOutcome::Blocked), "{step:#?}");
    assert!(!step.repointed && first.file.from.to_path_buf().unwrap().exists());
    let stale =
        world.library.retry_archive_move(&retry, trash.dyn_trash(), &Unattended).await.unwrap_err();
    assert!(matches!(stale, LibraryError::Conflict { .. }), "{stale}");

    fs::OpenOptions::new().write(true).open(&copy).unwrap().write_all(&original).unwrap();
    let retry = ArchiveRetryRequest { item_revision: step.item_revision, ..retry };
    let done =
        world.library.retry_archive_move(&retry, trash.dyn_trash(), &Unattended).await.unwrap();
    assert!(done.settled, "{done:#?}");
    assert!(
        done.moves.iter().all(|step| step.outcome == Some(ArchiveMoveOutcome::Archived)),
        "{done:#?}"
    );
    assert_eq!(done.trashed_bytes, done.expected_reclaim_bytes);
    assert!(!first.file.from.to_path_buf().unwrap().exists(), "the original retired");
    let archived = done.moves.iter().find(|step| step.seq == blocked.seq).unwrap();
    assert!(!archived.retryable);
    assert!(archived.references.iter().all(|r| r.state == ArchiveReferenceState::Completed));
    for link in review.links.iter().filter(|link| link.asset_id == archived.file.asset_id) {
        let path = link.link.to_path_buf().unwrap();
        assert!(!reads_below(&path, &world.captures.path.to_path_buf().unwrap()), "{path:?}");
    }
    let status = world.library.wrap_up_status(world.project).await.unwrap();
    assert_eq!(status.lifecycle, ProjectLifecycle::Archived);
    let refused = world
        .library
        .retry_archive_move(
            &ArchiveRetryRequest { item_revision: archived.item_revision, ..retry },
            trash.dyn_trash(),
            &Unattended,
        )
        .await
        .unwrap_err();
    assert!(matches!(refused, LibraryError::InvalidInput(_)), "{refused}");
}

/// STO-FR-07 (J28 S9a): a retry checks every kept-View link of its file
/// first, a link an earlier run repointed too. One changed since to read
/// the original again refuses the retry, and the original stays.
#[tokio::test]
#[cfg(unix)] // The test retargets with std::os::unix::fs::symlink.
async fn a_retry_refuses_while_a_repointed_link_reads_the_original_again() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let request = close_all(&world, &archive, &review).await;
    // Stops with the first file's record and links repointed, its original
    // not yet retired.
    let linked = StopAfter(AtomicUsize::new(5));
    let report = world.library.close_project(&request, trash.dyn_trash(), &linked).await.unwrap();
    let first = report.archive.unwrap().moves[0].clone();
    assert!(first.repointed && first.outcome.is_none(), "{first:#?}");
    replace_folder(&archive_root);

    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    let retained = progress.moves.iter().find(|step| step.seq == first.seq).unwrap();
    assert_eq!(retained.outcome, Some(ArchiveMoveOutcome::SourceRetained), "{retained:#?}");
    assert!(retained.retryable, "{retained:#?}");
    fs::remove_dir(&archive_root).unwrap();
    fs::rename(archive_root.with_file_name("Archive-T7 (old)"), &archive_root).unwrap();
    let original = first.file.from.to_path_buf().unwrap();
    let link = review.links.iter().find(|link| link.asset_id == first.file.asset_id).unwrap();
    let link = link.link.to_path_buf().unwrap();
    fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&original, &link).unwrap();

    let refused = world
        .library
        .retry_archive_move(&retry_of(progress, retained), trash.dyn_trash(), &Unattended)
        .await
        .unwrap_err();
    assert!(matches!(refused, LibraryError::InvalidInput(_)), "{refused}");
    assert!(original.exists(), "the original stays");
    assert!(!trash.moved().contains(&original), "{:?}", trash.moved());
}

/// STO-FR-07 (J28 S9a), first run: a link repointed in this run and then
/// changed to read the original again keeps the source when the archive
/// resumes, whichever target the link recorded before.
#[tokio::test]
#[cfg(unix)] // The test retargets with std::os::unix::fs::symlink.
async fn a_link_changed_after_its_repoint_keeps_the_source_on_resume() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, _) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let request = close_all(&world, &archive, &review).await;
    let linked = StopAfter(AtomicUsize::new(5));
    let report = world.library.close_project(&request, trash.dyn_trash(), &linked).await.unwrap();
    let first = report.archive.unwrap().moves[0].clone();
    assert!(first.repointed && first.outcome.is_none(), "{first:#?}");
    let original = first.file.from.to_path_buf().unwrap();
    let link = review.links.iter().find(|link| link.asset_id == first.file.asset_id).unwrap();
    let link = link.link.to_path_buf().unwrap();
    fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&original, &link).unwrap();

    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    let kept = progress.moves.iter().find(|step| step.seq == first.seq).unwrap();
    assert_eq!(kept.outcome, Some(ArchiveMoveOutcome::SourceRetained), "{kept:#?}");
    assert!(original.exists(), "the original stays");
    assert!(!trash.moved().contains(&original), "{:?}", trash.moved());
}

/// STO-FR-07 (J28 S9a), recovery: a source whose retirement was requested
/// (`Retiring`) checks every link again before its second Trash attempt. A
/// link changed while the app was down keeps the source in place.
#[tokio::test(flavor = "multi_thread")]
#[cfg(unix)] // The test retargets with std::os::unix::fs::symlink.
async fn a_link_changed_while_retiring_keeps_the_source_on_recovery() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, _) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let request = close_all(&world, &archive, &review).await;
    let dies: Arc<dyn platevault_core::custody::trash::OsTrash> = Arc::new(DiesAtRetire);
    assert!(world.library.close_project(&request, dies, &Unattended).await.is_err());
    let storage = world.library.catalog().unsettled_storage_operations().await.unwrap();
    let item = storage.iter().flat_map(|operation| operation.items.iter()).next().unwrap();
    assert_eq!(item.phase, ItemPhase::Retiring, "{storage:#?}");
    let original = item.source.path.to_path_buf().unwrap();
    let seq = item.seq;
    assert!(original.exists());
    let asset = world.library.catalog().archive_run(storage[0].id).await.unwrap().moves[0].asset_id;
    let link = review.links.iter().find(|link| link.asset_id == asset).unwrap();
    let link = link.link.to_path_buf().unwrap();
    fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&original, &link).unwrap();

    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    let kept = progress.moves.iter().find(|step| step.seq == seq).unwrap();
    assert_eq!(kept.outcome, Some(ArchiveMoveOutcome::SourceRetained), "{kept:#?}");
    assert!(original.exists(), "the original stays");
    assert!(!trash.moved().contains(&original), "{:?}", trash.moved());
}

/// A link refused at the retirement's final check is the one progress and
/// Activity point to: its reference reads blocked, not as the completed
/// repoint it once was, and Activity counts the file as archived with an
/// unrepaired link, not as a copy that could not be verified.
#[tokio::test(flavor = "multi_thread")]
#[cfg(unix)] // The test retargets with std::os::unix::fs::symlink.
async fn a_link_refused_at_retirement_is_named_in_progress_and_activity() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, _) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let request = close_all(&world, &archive, &review).await;
    let dies: Arc<dyn platevault_core::custody::trash::OsTrash> = Arc::new(DiesAtRetire);
    assert!(world.library.close_project(&request, dies, &Unattended).await.is_err());
    let storage = world.library.catalog().unsettled_storage_operations().await.unwrap();
    let item = storage.iter().flat_map(|operation| operation.items.iter()).next().unwrap();
    assert_eq!(item.phase, ItemPhase::Retiring, "{storage:#?}");
    let (original, seq, id) = (item.source.path.to_path_buf().unwrap(), item.seq, storage[0].id);
    let asset = world.library.catalog().archive_run(id).await.unwrap().moves[0].asset_id;
    let link = review.links.iter().find(|link| link.asset_id == asset).unwrap();
    let link = link.link.to_path_buf().unwrap();
    fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&original, &link).unwrap();

    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    let kept = progress.moves.iter().find(|step| step.seq == seq).unwrap();
    assert_eq!(kept.outcome, Some(ArchiveMoveOutcome::SourceRetained), "{kept:#?}");
    let [reference] = kept.references.as_slice() else { panic!("{kept:#?}") };
    assert_eq!(reference.state, ArchiveReferenceState::Blocked, "{kept:#?}");

    let row = activity_row(&world, id).await;
    assert_eq!(row.status, OperationStatus::Partial, "{row:#?}");
    assert_eq!(
        row.reasons,
        ["1 of 4 items were archived, but a kept View link to them could not be repaired"]
    );
}

/// STO-FR-08 (D06): a retry moves only the file it names. A file not yet
/// started when the archive stopped keeps its phase, revision and source.
#[tokio::test]
async fn a_retry_leaves_a_file_not_yet_started_untouched() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let request = close_all(&world, &archive, &review).await;
    let control = BlockFirstThenStop { calls: AtomicUsize::new(0), root: archive_root };
    let report = world.library.close_project(&request, trash.dyn_trash(), &control).await.unwrap();
    let progress = report.archive.unwrap();
    let blocked = progress.moves[0].clone();
    assert_eq!(blocked.outcome, Some(ArchiveMoveOutcome::Blocked), "{progress:#?}");
    assert!(blocked.retryable, "{blocked:#?}");
    let sibling = progress.moves[1].clone();
    assert_eq!(sibling.outcome, None, "{sibling:#?}");

    let after = world
        .library
        .retry_archive_move(&retry_of(&progress, &blocked), trash.dyn_trash(), &Unattended)
        .await
        .unwrap();
    let still = after.moves.iter().find(|step| step.seq == sibling.seq).unwrap();
    assert_eq!(
        (still.outcome, still.phase, still.item_revision, still.repointed),
        (None, sibling.phase, sibling.item_revision, false),
        "{still:#?}"
    );
    assert!(!after.settled, "{after:#?}");
    assert!(sibling.file.from.to_path_buf().unwrap().exists(), "its original stays");
    assert!(catalogued_at_source(&world, sibling.file.asset_id).await);
}

/// STO-FR-07 (J28 S5): an original moved to the OS Trash still takes its
/// space, so it counts as trashed, never as observed reclaim.
#[tokio::test]
async fn originals_moved_to_the_trash_are_not_counted_as_reclaimed() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, _) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let request = close_all(&world, &archive, &review).await;
    let report =
        world.library.close_project(&request, trash.dyn_trash(), &Unattended).await.unwrap();
    let progress = report.archive.unwrap();
    assert!(
        progress.moves.iter().all(|step| step.outcome == Some(ArchiveMoveOutcome::Archived)),
        "{progress:#?}"
    );
    assert_ne!(trash.moved(), Vec::<std::path::PathBuf>::new());
    let wire = serde_json::to_value(&progress).unwrap();
    assert_eq!(wire["observedReclaimBytes"], serde_json::Value::Null, "{wire}");
    assert_eq!(wire["trashedBytes"], serde_json::json!(progress.expected_reclaim_bytes), "{wire}");
}

/// STO-FR-08, J28 S6-S7: an archive that verified no copy before its
/// destination went away closes its Project, which can't become Archived.
/// Its blocked files offer no retry, and a retry of one is refused.
#[tokio::test]
async fn a_project_closed_with_every_file_blocked_offers_no_retry() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let request = close_all(&world, &archive, &review).await;
    let stop = StopAfter(AtomicUsize::new(1));
    world.library.close_project(&request, trash.dyn_trash(), &stop).await.unwrap();
    replace_folder(&archive_root);

    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    let status = world.library.wrap_up_status(world.project).await.unwrap();
    assert_eq!(status.lifecycle, ProjectLifecycle::Closed);
    assert!(
        progress.moves.iter().all(|step| step.outcome == Some(ArchiveMoveOutcome::Blocked)),
        "{progress:#?}"
    );
    assert!(progress.moves.iter().all(|step| !step.retryable), "{progress:#?}");
    let refused = world
        .library
        .retry_archive_move(&retry_of(progress, &progress.moves[0]), trash.dyn_trash(), &Unattended)
        .await
        .unwrap_err();
    assert!(matches!(refused, LibraryError::InvalidInput(_)), "{refused}");
}

/// PREP-FR-10, D-W111: Archive records a new link identity, target and
/// digest beside the frozen manifest. Open verifies each kept link against
/// that record: the repointed View opens, and a link replaced since the
/// repoint is refused.
#[cfg(unix)]
#[tokio::test]
async fn a_repointed_kept_view_opens_and_a_link_replaced_since_does_not() {
    use std::os::unix::fs::PermissionsExt as _;
    let world = world(ViewMode::Symlinks).await;
    let program = world.temp.path().join("siril");
    fs::write(&program, b"#!/bin/sh\n").unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let profile = world
        .catalog()
        .create_profile(&ProfileInput {
            name: "Siril".into(),
            kind: ProfileKind::Generic,
            executable: Some(NativePath::from_path(&program)),
            args: vec!["{view}".into()],
            capability_evidence: CapabilityEvidence {
                input_behavior: InputBehavior::ReadOnly,
                proofs: vec![CapabilityProof {
                    capability: Capability::Input,
                    evidence: "opens View/ read-only".into(),
                }],
                ..CapabilityEvidence::default()
            },
        })
        .await
        .unwrap();
    world
        .sql(
            "UPDATE projects SET profile_id = ?2 WHERE id = ?1",
            &[&world.project.to_string(), &profile.id.to_string()],
        )
        .await;
    world.apply().await;
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let request = close_all(&world, &archive, &review).await;
    let report =
        world.library.close_project(&request, trash.dyn_trash(), &Unattended).await.unwrap();
    assert_eq!(report.lifecycle, ProjectLifecycle::Archived, "{report:#?}");
    let launches = Launches::default();

    world.library.open_view(world.project, &launches).await.unwrap();
    assert_eq!(*launches.0.lock().unwrap(), 1, "the repointed View opens");

    // A link put in its place after the repoint has another identity.
    let link = review.links[0].link.to_path_buf().unwrap();
    let target = fs::read_link(&link).unwrap();
    assert!(reads_below(&link, &archive_root));
    fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let refused = world.library.open_view(world.project, &launches).await.unwrap_err();
    assert_eq!(kind(&refused), "identity_conflict", "{refused:?}");
    assert_eq!(*launches.0.lock().unwrap(), 1, "nothing more launched");
}

/// An Open that has verified the View starts its process before Clean up can
/// reserve the Project and remove an input from under it: Clean up waits for
/// the launch, then removes what was ticked.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn clean_up_waits_until_a_pending_open_has_started_its_process() {
    use std::os::unix::fs::PermissionsExt as _;
    use std::time::Duration;

    struct Gate {
        entered: mpsc::Sender<()>,
        release: Mutex<mpsc::Receiver<()>>,
    }
    impl platevault_core::handoff::ViewLauncher for Gate {
        fn launch(&self, _: &platevault_core::handoff::ViewLaunch) -> Result<(), String> {
            self.entered.send(()).unwrap();
            self.release.lock().unwrap().recv().unwrap();
            Ok(())
        }
    }

    let world = world(ViewMode::Copies).await;
    let program = world.temp.path().join("siril");
    fs::write(&program, b"#!/bin/sh\n").unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let profile = world
        .catalog()
        .create_profile(&ProfileInput {
            name: "Siril".into(),
            kind: ProfileKind::Generic,
            executable: Some(NativePath::from_path(&program)),
            args: vec!["{view}".into()],
            capability_evidence: CapabilityEvidence {
                input_behavior: InputBehavior::ReadOnly,
                proofs: vec![CapabilityProof {
                    capability: Capability::Input,
                    evidence: "opens View/ read-only".into(),
                }],
                ..CapabilityEvidence::default()
            },
        })
        .await
        .unwrap();
    world
        .sql(
            "UPDATE projects SET profile_id = ?2 WHERE id = ?1",
            &[&world.project.to_string(), &profile.id.to_string()],
        )
        .await;
    world.apply().await;
    let trash = bin(&world);
    let review = world
        .library
        .clean_up_review(world.project, cleanup_support::review_trash())
        .await
        .unwrap();
    let chosen = review.entries[0].path.clone();
    let request = CleanUpRequest {
        project_id: world.project,
        desired_revision: review.desired_revision,
        generation: review.generation,
        digest: review.digest.clone(),
        selected: vec![chosen.clone()],
    };

    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let gate = Arc::new(Gate { entered: entered_tx, release: Mutex::new(release_rx) });
    let library = Arc::clone(&world.library);
    let project = world.project;
    let open = tokio::spawn(async move { library.open_view(project, gate.as_ref()).await });
    tokio::task::spawn_blocking(move || entered_rx.recv().unwrap()).await.unwrap();

    let library = Arc::clone(&world.library);
    let dyn_trash = trash.dyn_trash();
    let mut clean_up =
        tokio::spawn(async move { library.clean_up(&request, dyn_trash).await.map(drop) });
    let early = tokio::time::timeout(Duration::from_millis(400), &mut clean_up).await;
    assert!(early.is_err(), "Clean up ran while a verified Open was still starting: {early:?}");
    assert!(world.folder().join(chosen.to_path_buf().unwrap()).exists(), "the input is kept");

    release_tx.send(()).unwrap();
    open.await.unwrap().unwrap();
    clean_up.await.unwrap().unwrap();
    assert_eq!(trash.moved(), [world.folder().join(chosen.to_path_buf().unwrap())]);
}

/// STO-FR-06: the archive's own record says what the archived copy must hold,
/// and Open checks against it, not against Apply's digest: a copy the record
/// vouches for opens even when its digest differs from Apply's, and one that
/// no longer matches its record is refused.
#[cfg(unix)]
#[tokio::test]
async fn a_repointed_link_is_checked_against_the_archive_record_not_the_apply_digest() {
    use sha2::{Digest as _, Sha256};
    use std::os::unix::fs::PermissionsExt as _;
    let world = world(ViewMode::Symlinks).await;
    let program = world.temp.path().join("siril");
    fs::write(&program, b"#!/bin/sh\n").unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let profile = world
        .catalog()
        .create_profile(&ProfileInput {
            name: "Siril".into(),
            kind: ProfileKind::Generic,
            executable: Some(NativePath::from_path(&program)),
            args: vec!["{view}".into()],
            capability_evidence: CapabilityEvidence {
                input_behavior: InputBehavior::ReadOnly,
                proofs: vec![CapabilityProof {
                    capability: Capability::Input,
                    evidence: "opens View/ read-only".into(),
                }],
                ..CapabilityEvidence::default()
            },
        })
        .await
        .unwrap();
    world
        .sql(
            "UPDATE projects SET profile_id = ?2 WHERE id = ?1",
            &[&world.project.to_string(), &profile.id.to_string()],
        )
        .await;
    world.apply().await;
    let (archive, _) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let request = close_all(&world, &archive, &review).await;
    world.library.close_project(&request, trash.dyn_trash(), &Unattended).await.unwrap();
    let launches = Launches::default();
    world.library.open_view(world.project, &launches).await.unwrap();

    // The archived copy changes and the archive's record is the one that says so.
    let link = review.links[0].link.to_path_buf().unwrap();
    let archived = fs::canonicalize(&link).unwrap();
    let mut bytes = fs::read(&archived).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0xff;
    let modified = fs::metadata(&archived).unwrap().modified().unwrap();
    fs::write(&archived, &bytes).unwrap();
    fs::File::options().write(true).open(&archived).unwrap().set_modified(modified).unwrap();
    let refused = world.library.open_view(world.project, &launches).await.unwrap_err();
    assert_eq!(kind(&refused), "identity_conflict", "bytes the record doesn't vouch for");

    let digest = format!("{:x}", Sha256::digest(&bytes));
    world.sql("DROP TRIGGER view_entry_repoints_kept_update", &[]).await;
    let seq = review.links[0].seq.to_string();
    world
        .sql(
            "UPDATE view_entry_repoints SET sha256 = ?1 WHERE seq = CAST(?2 AS INTEGER)",
            &[&digest, &seq],
        )
        .await;
    world.library.open_view(world.project, &launches).await.unwrap();
    assert_eq!(*launches.0.lock().unwrap(), 2, "the record's digest, not Apply's, decides");
}

/// A group the last installed View recorded still refers to its camera,
/// telescope and reducer after Clean up retired that View and the Project
/// removed the group: Close freezes that View's basis, so deleting any of the
/// records is refused, Close still succeeds, and every id its snapshot froze
/// resolves.
#[tokio::test]
async fn close_freezes_records_a_retired_view_named_so_their_delete_is_refused() {
    let world = world(ViewMode::Copies).await;
    let catalog = world.catalog();
    let camera = Camera {
        id: Uuid::new_v4(),
        model: "ASI183MM".into(),
        alias: None,
        no_darks: false,
        no_bias: false,
        color_kind: None,
        pixel_size_um: None,
        sensor_width_px: None,
        sensor_height_px: None,
        revision: 0,
    };
    let camera = catalog.save_cameras(&[camera]).await.unwrap().remove(0);
    let telescope = Telescope {
        id: Uuid::new_v4(),
        name: "Esprit 100".into(),
        focal_length_mm: Some(550.0),
        revision: 0,
    };
    let telescope = catalog.save_telescope(&telescope).await.unwrap();
    let reducer = Reducer { id: Uuid::new_v4(), name: "0.8x".into(), factor: 0.8, revision: 0 };
    let reducer = catalog.save_reducer(&reducer).await.unwrap();
    let group = persistence_library::NewGroup {
        id: Uuid::new_v4(),
        rig_id: world.rig,
        name: GroupName::new("Esprit nights").unwrap(),
        origin: GroupOrigin::User,
        optics: OpticsSignature::new(
            Some(camera.id),
            Some(telescope.id),
            Some(550.0),
            Some(reducer.id),
        )
        .unwrap(),
        framing: None,
    };
    catalog.create_project_group(world.project, revision(&world).await, &group, &[]).await.unwrap();
    world.apply().await;

    // Clean up removes the whole View, which retires its manifest.
    let trash = bin(&world);
    let review = world
        .library
        .clean_up_review(world.project, cleanup_support::review_trash())
        .await
        .unwrap();
    let request = CleanUpRequest {
        project_id: world.project,
        desired_revision: review.desired_revision,
        generation: review.generation,
        digest: review.digest.clone(),
        selected: review.entries.iter().map(|entry| entry.path.clone()).collect(),
    };
    assert!(world.library.clean_up(&request, trash.dyn_trash()).await.unwrap().view_removed);
    catalog.remove_project_group(world.project, revision(&world).await, group.id).await.unwrap();

    let error = catalog.delete_telescope(telescope.id, telescope.revision).await.unwrap_err();
    assert_eq!(kind(&error), "invalid_input", "{error:?}");
    assert!(error.to_string().contains("telescope Esprit 100 is used by 1 Project(s)"), "{error}");
    let error = catalog.delete_reducer(reducer.id, reducer.revision).await.unwrap_err();
    assert_eq!(kind(&error), "invalid_input", "{error:?}");
    assert!(error.to_string().contains("reducer 0.8x is used by 1 Project(s)"), "{error}");
    let error = catalog.delete_camera(camera.id, camera.revision).await.unwrap_err();
    assert_eq!(kind(&error), "invalid_input", "{error:?}");
    assert!(error.to_string().contains("camera ASI183MM is used by 1 Project(s)"), "{error}");

    let review = world.library.trash_review(world.project, trash.dyn_trash()).await.unwrap();
    let request =
        TrashRequest { project_id: world.project, digest: review.digest, ticked: Vec::new() };
    world.library.wrap_up_trash(&request, trash.dyn_trash()).await.unwrap();
    let request = CloseRequest {
        project_id: world.project,
        desired_revision: revision(&world).await,
        archive: None,
    };
    let report =
        world.library.close_project(&request, trash.dyn_trash(), &Unattended).await.unwrap();
    let frozen = report.snapshot.basis.groups.iter().find(|held| held.id == group.id).unwrap();
    assert_eq!(frozen.optics, group.optics, "Close froze the retired View's group");
    catalog.camera(camera.id).await.unwrap();
    assert!(catalog.telescopes().await.unwrap().iter().any(|t| t.id == telescope.id));
    assert!(catalog.reducers().await.unwrap().iter().any(|r| r.id == reducer.id));
}

/// A Keep archive's copies settle `Copied` as soon as they verify, so the
/// journal's Copy items are its evidence that each destination verified. A
/// folder replaced and restored after the last record moved leaves that
/// evidence, and the file's unfinished link work resumes on a retry, which
/// never retires a source.
#[tokio::test]
#[cfg(unix)] // The test replaces the archive folder.
async fn a_keep_archive_resumes_its_verified_copies_after_the_folder_reconnects() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    // Stops with every copy verified, the last record moved and its link not
    // yet repointed.
    let (_, progress) = stopped_keep_archive(&world, &archive, &trash, 22).await;
    assert!(progress.moves.last().unwrap().repointed, "{progress:#?}");
    replace_folder(&archive_root);
    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    let last = progress.moves.last().unwrap().clone();
    assert_eq!(last.outcome, Some(ArchiveMoveOutcome::SourceRetained), "{last:#?}");
    assert!(progress.moves.iter().all(|step| step.destination_verified), "{progress:#?}");
    assert!(last.retryable, "{last:#?}");
    assert_eq!(progress.expected_reclaim_bytes, 0, "a kept original reclaims nothing");

    fs::remove_dir(&archive_root).unwrap();
    fs::rename(archive_root.with_file_name("Archive-T7 (old)"), &archive_root).unwrap();
    let after = world
        .library
        .retry_archive_move(&retry_of(progress, &last), trash.dyn_trash(), &Unattended)
        .await
        .unwrap();
    let done = after.moves.last().unwrap();
    assert_eq!(done.outcome, Some(ArchiveMoveOutcome::Archived), "{done:#?}");
    assert!(
        done.references.iter().all(|reference| reference.state == ArchiveReferenceState::Completed),
        "{done:#?}"
    );
    assert!(after.settled, "{after:#?}");
    assert!(trash.moved().is_empty(), "{:?}", trash.moved());
    for step in &after.moves {
        assert!(step.file.from.to_path_buf().unwrap().exists(), "the original stays");
    }
}

/// A Keep archive's final link check reads the records as the swaps just
/// left them, in the same invocation: a link whose recorded identity no
/// longer matches keeps the file and is the reference progress blocks.
/// (The identity is changed by a trigger on the repoint record, since
/// nothing runs between a swap and the check.)
#[tokio::test]
#[cfg(unix)] // The test installs a trigger on the repoint records.
async fn a_keep_archive_checks_a_fresh_swap_against_the_records_the_swap_wrote() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, _) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let request = close_all_with(&world, &archive, &review, ArchiveOriginals::Keep).await;
    world.sql("DROP TRIGGER IF EXISTS view_entry_repoints_kept_update", &[]).await;
    world
        .sql(
            "CREATE TRIGGER pv_test_link_replaced_after_swap AFTER INSERT ON view_entry_repoints \
             BEGIN UPDATE view_entry_repoints \
             SET link_identity = json_set(link_identity, '$.fileId', 'replaced') \
             WHERE rowid = NEW.rowid; END",
            &[],
        )
        .await;
    let report =
        world.library.close_project(&request, trash.dyn_trash(), &Unattended).await.unwrap();
    let progress = report.archive.unwrap();
    let first = progress.moves.first().unwrap();
    assert_eq!(first.outcome, Some(ArchiveMoveOutcome::SourceRetained), "{progress:#?}");
    let [reference] = first.references.as_slice() else { panic!("{first:#?}") };
    assert_eq!(reference.state, ArchiveReferenceState::Blocked, "{first:#?}");
    assert!(trash.moved().is_empty(), "{:?}", trash.moved());
}

/// A restart between the journal settling a refused retirement and the
/// move's settlement still settles the move refused at the changed link:
/// the original stays, the reference reads Blocked and Activity names the
/// kept View link. (A trigger fails the move's settlement once, standing in
/// for the stop between the two writes.)
#[tokio::test(flavor = "multi_thread")]
#[cfg(unix)] // The test retargets with std::os::unix::fs::symlink.
async fn a_restart_between_the_journal_and_the_move_keeps_the_refused_link() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, _) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let request = close_all(&world, &archive, &review).await;
    let dies: Arc<dyn platevault_core::custody::trash::OsTrash> = Arc::new(DiesAtRetire);
    assert!(world.library.close_project(&request, dies, &Unattended).await.is_err());
    let storage = world.library.catalog().unsettled_storage_operations().await.unwrap();
    let item = storage.iter().flat_map(|operation| operation.items.iter()).next().unwrap();
    assert_eq!(item.phase, ItemPhase::Retiring, "{storage:#?}");
    let (original, seq, id) = (item.source.path.to_path_buf().unwrap(), item.seq, storage[0].id);
    let asset = world.library.catalog().archive_run(id).await.unwrap().moves[0].asset_id;
    let link = review.links.iter().find(|link| link.asset_id == asset).unwrap();
    let link = link.link.to_path_buf().unwrap();
    fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&original, &link).unwrap();
    world
        .sql(
            "CREATE TRIGGER pv_test_stop_before_settlement BEFORE INSERT ON \
             archive_move_settlements BEGIN SELECT RAISE(ABORT, 'stopped'); END",
            &[],
        )
        .await;

    world.reopen().await;
    assert!(world.library.recover_wrap_up(trash.dyn_trash()).await.is_err());
    let journal = world.catalog().storage_operation(id).await.unwrap();
    let held = journal.items.iter().find(|item| item.seq == seq).unwrap();
    assert_eq!(held.outcome, Some(ItemOutcome::Blocked), "the journal settled first: {held:#?}");
    world.sql("DROP TRIGGER pv_test_stop_before_settlement", &[]).await;

    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    let kept = progress.moves.iter().find(|step| step.seq == seq).unwrap();
    assert!(original.exists(), "the original stays");
    assert!(!trash.moved().contains(&original), "{:?}", trash.moved());
    assert_eq!(kept.outcome, Some(ArchiveMoveOutcome::SourceRetained), "{kept:#?}");
    let [reference] = kept.references.as_slice() else { panic!("{kept:#?}") };
    assert_eq!(reference.state, ArchiveReferenceState::Blocked, "{kept:#?}");
    let row = activity_row(&world, id).await;
    assert_eq!(
        row.reasons,
        ["1 of 4 items were archived, but a kept View link to them could not be repaired"]
    );
}

/// A Keep retry that settles blocked again (the archive folder is still
/// unavailable) is a new attempt: the request made before it conflicts, one
/// with the new revision succeeds, and no original goes to Trash.
#[tokio::test]
#[cfg(unix)] // The test replaces the archive folder.
async fn a_failed_keep_retry_retires_the_request_it_answered() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    let (_, progress) = stopped_keep_archive(&world, &archive, &trash, 22).await;
    assert!(progress.moves.last().unwrap().repointed, "{progress:#?}");
    replace_folder(&archive_root);
    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    let last = progress.moves.last().unwrap().clone();
    assert!(last.retryable, "{last:#?}");
    let old = retry_of(progress, &last);

    let failed =
        world.library.retry_archive_move(&old, trash.dyn_trash(), &Unattended).await.unwrap();
    let again = failed.moves.last().unwrap().clone();
    assert_ne!(again.outcome, Some(ArchiveMoveOutcome::Archived), "{again:#?}");
    assert!(again.retryable, "{again:#?}");
    assert_ne!(again.item_revision, last.item_revision, "{again:#?}");

    fs::remove_dir(&archive_root).unwrap();
    fs::rename(archive_root.with_file_name("Archive-T7 (old)"), &archive_root).unwrap();
    let replayed =
        world.library.retry_archive_move(&old, trash.dyn_trash(), &Unattended).await.unwrap_err();
    assert!(matches!(replayed, LibraryError::Conflict { .. }), "{replayed}");
    let after = world
        .library
        .retry_archive_move(&retry_of(&failed, &again), trash.dyn_trash(), &Unattended)
        .await
        .unwrap();
    let done = after.moves.last().unwrap();
    assert_eq!(done.outcome, Some(ArchiveMoveOutcome::Archived), "{done:#?}");
    assert!(trash.moved().is_empty(), "{:?}", trash.moved());
}

/// A recovery attempt that settles for another reason than the link leaves
/// no link evidence from the attempt before: Trash unsupported for the
/// source keeps it, the reference stays Completed and Activity does not
/// blame the repaired link.
#[tokio::test(flavor = "multi_thread")]
#[cfg(unix)] // The test retargets with std::os::unix::fs::symlink.
async fn a_repaired_link_is_not_blamed_for_a_trash_failure_after_a_restart() {
    let mut state = refused_at_retiring_then_repaired().await;
    let unsupported = cleanup_support::NoTrashBelow::new(state.original.parent().unwrap());
    state.world.reopen().await;
    let settled = state.world.library.recover_wrap_up(unsupported.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    let kept = progress.moves.iter().find(|step| step.seq == state.seq).unwrap();
    assert!(state.original.exists(), "the original stays");
    assert_eq!(kept.outcome, Some(ArchiveMoveOutcome::SourceRetained), "{kept:#?}");
    assert_eq!(
        kept.reason.as_ref().map(|reason| reason.code),
        Some(ReasonCode::TrashUnsupported),
        "{kept:#?}"
    );
    let [reference] = kept.references.as_slice() else { panic!("{kept:#?}") };
    assert_eq!(reference.state, ArchiveReferenceState::Completed, "{kept:#?}");
    let row = activity_row(&state.world, state.storage).await;
    assert!(
        row.reasons.iter().all(|reason| !reason.contains("View link")),
        "Activity does not blame the link: {row:#?}"
    );
}

/// A recovery attempt with the link repaired and the Trash available
/// retires the source and leaves no refusal evidence.
#[tokio::test(flavor = "multi_thread")]
#[cfg(unix)] // The test retargets with std::os::unix::fs::symlink.
async fn a_repaired_link_archives_after_a_restart_and_leaves_no_refusal() {
    let mut state = refused_at_retiring_then_repaired().await;
    state.world.reopen().await;
    let settled = state.world.library.recover_wrap_up(state.trash.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    let done = progress.moves.iter().find(|step| step.seq == state.seq).unwrap();
    assert_eq!(done.outcome, Some(ArchiveMoveOutcome::Archived), "{done:#?}");
    assert!(!state.original.exists(), "the original went to Trash");
    let run = state.world.library.catalog().archive_run(state.storage).await.unwrap();
    assert!(run.refused_links.is_empty(), "{:?}", run.refused_links);
}

/// STO-AC-17 (D-W26, D-W20, D-W46, D-W94, D-W97, D-W111, D-W120): Project A
/// holds S1 to S4. Open B also holds S2; open C only has S3 as a suggestion;
/// Archived E holds S4. Only B's hold keeps a session at its path, named in
/// the review; S1, S3 and S4 move, A reads Closing until the transfer
/// settles and then Archived, and B's and E's sessions stay as they were.
#[tokio::test]
async fn archive_moves_suggested_and_archived_held_sessions_and_leaves_the_open_holder_alone() {
    let mut world = catalogued(ViewMode::Symlinks).await;
    world.add_lights(&[apply_support::sep24_frame()]).await;
    world.correct(SEP24, &[("filter", serde_json::json!("Sii"))]).await;
    let s1 = world.hold(HA[0]).await;
    let s2 = world.hold(OIII[0]).await;
    let s3 = world.hold(SEP24).await;
    let add = |project: Uuid, session: Uuid| {
        let library = Arc::clone(&world.library);
        async move {
            let expected = library.catalog().project_desired(project).await.unwrap().revision;
            let target_id =
                library.catalog().session_current_target(session).await.unwrap().unwrap();
            let adds = [SessionToAdd {
                session_id: session,
                expected: None,
                decision_revision: library
                    .catalog()
                    .session(session)
                    .await
                    .unwrap()
                    .summary
                    .session
                    .decision_revision,
                target_id,
            }];
            library.add_project_sessions(project, expected, &adds, None).await.unwrap();
        }
    };
    let e = other_project(&world, "E").await;
    let s4 = e.admissible(HA_GAIN_0).await.id;
    add(e.project, s4).await;
    e.apply().await;

    let b = other_project(&world, "B").await;
    add(b.project, s2).await;
    let c = other_project(&world, "C").await;

    // E reaches Archived through its own Close, which moved S4 to E's archive.
    let (e_archive, e_root) = archive_location(&e).await;
    let e_trash = bin(&e);
    skip_to_archive(&e, &e_trash).await;
    let e_review = e.library.wrap_up_archive_review(e.project, e_archive.id).await.unwrap();
    let close_e = close_all_with(&e, &e_archive, &e_review, ArchiveOriginals::Trash).await;
    let closed = e.library.close_project(&close_e, e_trash.dyn_trash(), &Unattended).await.unwrap();
    assert_eq!(closed.lifecycle, ProjectLifecycle::Archived, "{closed:#?}");
    add(world.project, s4).await;
    world.apply().await;
    let (b_before, c_before) =
        (desired_of(&world, b.project).await, desired_of(&world, c.project).await);
    let e_before = desired_of(&world, e.project).await;

    let b_held = held_of(&world, b.project).await;
    assert_eq!(b_held.len(), 2, "B starts holding both S2 frames: {b_held:#?}");
    let c_inputs = world.library.project_inputs(c.project).await.unwrap();
    assert!(
        c_inputs.suggestions.iter().any(|suggestion| suggestion.session_id == s3),
        "C suggests S3: {:#?}",
        c_inputs.suggestions
    );
    assert!(
        c_inputs.desired.sessions.iter().all(|member| member.session_id != s3),
        "S3 is not a member of C"
    );

    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let offer = |id: Uuid| review.sessions.iter().find(|offer| offer.session_id == id).unwrap();
    assert_eq!(offer(s2).kept_by, ["B".to_owned()], "{review:#?}");
    for moving in [s1, s3, s4] {
        assert!(offer(moving).kept_by.is_empty(), "{:#?}", offer(moving));
    }

    let close = CloseRequest {
        project_id: world.project,
        desired_revision: revision(&world).await,
        archive: Some(ArchiveSelection {
            destination: archive.id,
            sessions: vec![s1, s3, s4],
            digest: review.digest.clone(),
            originals: ArchiveOriginals::Trash,
        }),
    };
    let stop = StopAfter(AtomicUsize::new(2));
    let report = world.library.close_project(&close, trash.dyn_trash(), &stop).await.unwrap();
    assert_eq!(report.lifecycle, ProjectLifecycle::Closing, "{report:#?}");
    world.reopen().await;
    world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let status = world.library.wrap_up_status(world.project).await.unwrap();
    assert_eq!(status.lifecycle, ProjectLifecycle::Archived);

    assert!(world.light(OIII[0]).exists(), "S2 stays at its path");
    for moved in [HA[0], SEP24] {
        assert!(!world.light(moved).exists(), "{moved} moved to the archive");
    }
    let archived = world.catalog().location_assets(archive.id).await.unwrap();
    check_transfer(&review, [s1, s2, s3, s4], &archived, &archive_root);
    assert_eq!(held_of(&world, b.project).await, b_held, "B's held totals are unchanged");
    let held_by_e = world.catalog().location_assets(e_archive.id).await.unwrap();
    assert!(held_by_e.is_empty(), "S4 left E's archive for A's: {held_by_e:#?}");
    assert!(!e_root.join(HA_GAIN_0).exists());
    assert_eq!(desired_of(&world, b.project).await, b_before, "B's sessions are unchanged");
    assert_eq!(desired_of(&world, c.project).await, c_before, "C is unchanged");
    assert_eq!(desired_of(&world, e.project).await, e_before, "E keeps its sessions");
    let e_status = world.library.wrap_up_status(e.project).await.unwrap();
    assert_eq!(e_status.lifecycle, ProjectLifecycle::Archived);
}

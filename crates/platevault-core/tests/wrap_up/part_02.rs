// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

/// PRJ-FR-25, PRJ-AC-34: a Closed Project reads the goals recorded at Close.
/// A later Library rejection or calibration reassignment changes neither its
/// numbers nor its pending changes; an open Project stays live.
#[tokio::test]
async fn a_closed_project_reads_its_goals_frozen_at_close() {
    let world = world(ViewMode::Symlinks).await;
    let project = world.catalog().project(world.project).await.unwrap();
    let goals = [GoalInput {
        target_id: project.subjects[0].target_id,
        group_id: None,
        goal: GoalSpec::FrameCount {
            channel: Some("Ha".into()),
            goal_frames: 1_000,
            quality_bars: Vec::new(),
        },
    }];
    world.catalog().set_project_goals(project.id, project.revision, &goals).await.unwrap();
    world.apply().await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let request = CloseRequest {
        project_id: world.project,
        desired_revision: revision(&world).await,
        archive: None,
    };
    let report =
        world.library.close_project(&request, trash.dyn_trash(), &Unattended).await.unwrap();
    let frozen = report.snapshot.goals.clone();
    assert!(frozen[0].in_project.frames > 0, "{frozen:#?}");

    let ha = world.session_of(&world.captures, HA[0]).await;
    world.mark(&ha, Quality::Unusable).await;
    world.pin(ha.id, "flat", &world.raw_set(OIII_FLATS[0], "2026-10-13").await).await;

    let progress = world.library.project_progress(world.project).await.unwrap();
    assert_eq!(progress.goals, frozen, "a Closed Project keeps the goals of its Close");
    let pending = world.library.catalog().project_pending_changes(world.project).await.unwrap();
    assert_eq!(pending, Vec::<PendingChange>::new(), "Library changes never touch it");

    let oiii = world.session_of(&world.captures, OIII[0]).await;
    let open = world
        .library
        .duplicate_project(&DuplicateRequest {
            project_id: world.project,
            name: "NGC 7000 · 2".into(),
            sessions: vec![ha.id, oiii.id],
            goals: true,
            notes: true,
            settings: true,
        })
        .await
        .unwrap();
    let live = world.library.project_progress(open.id).await.unwrap();
    assert!(
        live.goals[0].in_project.frames < frozen[0].in_project.frames,
        "an open Project counts live: {live:#?}"
    );
}

/// STO-FR-06/13, D-W111, PRJ-AC-31: Close with Archive moves the sessions'
/// files to the archive, repoints the kept View's links to the verified
/// copies and records it beside the frozen manifest; the snapshot, sessions
/// and Wrap up record stay. A stop while Closing leaves the Project locked
/// and Closing; the next start resumes it to Archived, never half-closed.
#[tokio::test]
async fn a_stopped_close_resumes_to_archived_with_its_kept_view_repointed() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    assert_eq!(review.sessions.len(), 2, "{review:#?}");
    assert!(review.sessions.iter().all(|offer| offer.kept_by.is_empty() && offer.hold.is_none()));
    assert_eq!(review.links.len(), 4, "every light link of the kept View is repointed");
    let sessions: Vec<Uuid> = review.sessions.iter().map(|offer| offer.session_id).collect();
    let desired = world.library.catalog().project_desired(world.project).await.unwrap();
    let request = CloseRequest {
        project_id: world.project,
        desired_revision: revision(&world).await,
        archive: Some(ArchiveSelection {
            destination: archive.id,
            sessions,
            digest: review.digest,
            originals: ArchiveOriginals::Trash,
        }),
    };
    let stop = StopAfter(AtomicUsize::new(9));
    let report = world.library.close_project(&request, trash.dyn_trash(), &stop).await.unwrap();
    assert_eq!(report.lifecycle, ProjectLifecycle::Closing, "{report:#?}");
    assert!(!report.archive.as_ref().unwrap().settled);
    let query = ProjectQuery { include_closed: true, ..ProjectQuery::default() };
    let id = world.project;
    let row = move |rows: Vec<ProjectRow>| rows.into_iter().find(|row| row.project.id == id);
    let closing = row(world.library.project_rows(&query).await.unwrap()).unwrap();
    assert_eq!(closing.project.lifecycle, ProjectLifecycle::Closing);
    assert_eq!(closing.work, None);
    let status = world.library.wrap_up_status(world.project).await.unwrap();
    assert_eq!(
        status.blocker,
        Some(WrapUpBlocker::NotOpen { lifecycle: ProjectLifecycle::Closing })
    );

    world.reopen().await;
    let stopped = world.library.project_close_status(world.project).await.unwrap().unwrap();
    assert_eq!(stopped, ProjectCloseStatus::Stopped { progress: report.archive.clone().unwrap() });
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    assert_eq!(settled.len(), 1);
    let progress = &settled[0];
    assert!(progress.settled, "{progress:#?}");
    assert!(progress.moves.iter().all(|step| step.outcome == Some(ArchiveMoveOutcome::Archived)));
    assert_eq!(progress.repointed_links.len(), 4);
    let status = world.library.wrap_up_status(world.project).await.unwrap();
    assert_eq!(status.lifecycle, ProjectLifecycle::Archived);
    let archived = row(world.library.project_rows(&query).await.unwrap()).unwrap();
    assert_eq!(archived.project.lifecycle, ProjectLifecycle::Archived);
    assert_eq!(archived.work, None);
    let steps: Vec<_> = status.records.iter().map(|record| (record.step, record.outcome)).collect();
    assert_eq!(steps[2], (WrapUpStep::Archive, WrapUpOutcome::Finished));

    for link in &review.links {
        let path = link.link.to_path_buf().unwrap();
        assert!(reads_below(&path, &archive_root), "{} reads outside the archive", path.display());
        assert!(fs::read_link(&path).unwrap().exists());
    }
    assert!(!world.light(HA[0]).exists() && !world.light(OIII[0]).exists(), "originals retired");
    assert_eq!(trash.moved().len(), 4, "only the four originals went to the OS Trash");
    assert_eq!(
        world.library.closed_snapshot(world.project).await.unwrap().unwrap(),
        report.snapshot
    );
    let after = world.library.catalog().project_desired(world.project).await.unwrap();
    assert_eq!(after.sessions, desired.sessions, "archiving changes no Project's sessions");
}

/// D-W174: Archive keeping the originals copies and verifies each file,
/// moves its catalog record and every kept-View link to the copy, and
/// leaves the original where it is with its bytes; nothing goes to the OS
/// Trash. The choice is durable: a stop resumes it as Keep.
#[tokio::test]
async fn archive_keeping_originals_leaves_each_original_in_place() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let originals: Vec<(Uuid, std::path::PathBuf, Vec<u8>)> = review
        .sessions
        .iter()
        .flat_map(|offer| &offer.files)
        .map(|file| {
            let path = file.from.to_path_buf().unwrap();
            let bytes = fs::read(&path).unwrap();
            (file.asset_id, path, bytes)
        })
        .collect();
    assert_eq!(originals.len(), 4, "{review:#?}");
    let request = close_all_with(&world, &archive, &review, ArchiveOriginals::Keep).await;

    let stop = StopAfter(AtomicUsize::new(9));
    let report = world.library.close_project(&request, trash.dyn_trash(), &stop).await.unwrap();
    assert_eq!(report.lifecycle, ProjectLifecycle::Closing, "{report:#?}");
    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    assert_eq!(settled.len(), 1);
    let progress = &settled[0];
    assert!(progress.settled, "{progress:#?}");
    assert!(progress.moves.iter().all(|step| step.outcome == Some(ArchiveMoveOutcome::Archived)));
    assert!(progress.moves.iter().all(|step| step.repointed && step.reason.is_none()));
    assert_eq!(progress.repointed_links.len(), 4);
    let status = world.library.wrap_up_status(world.project).await.unwrap();
    assert_eq!(status.lifecycle, ProjectLifecycle::Archived);

    assert!(trash.moved().is_empty(), "no original went to the OS Trash");
    for (asset, path, bytes) in &originals {
        assert_eq!(&fs::read(path).unwrap(), bytes, "{} stays as it was", path.display());
        assert!(!catalogued_at_source(&world, *asset).await, "the record moved to the copy");
    }
    let archived = world.catalog().location_assets(archive.id).await.unwrap();
    for (asset, _, bytes) in &originals {
        let record = archived.iter().find(|record| record.id == *asset).expect("catalogued");
        let copy = archive_root.join(record.relative_path.relative_path().unwrap());
        assert_eq!(&fs::read(copy).unwrap(), bytes, "the archive copy holds the bytes");
    }
    for link in &review.links {
        let path = link.link.to_path_buf().unwrap();
        assert!(reads_below(&path, &archive_root), "{} reads outside the archive", path.display());
    }
}

/// D-W174: a Keep archive journals a Copy, which settles once each copy
/// verifies, before the archive moves the file's record. Activity reads the
/// archive too: the transfer stays Running while a file is still moving, and
/// a destination refused after its copy verified is reported with its
/// reason, never as a success. The original stays catalogued and in place.
#[tokio::test]
async fn a_keep_archive_refused_after_its_copy_verified_reports_it_in_activity() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let request = close_all_with(&world, &archive, &review, ArchiveOriginals::Keep).await;
    // Stops with three files archived and the last copy not yet verified.
    let stop = StopAfter(AtomicUsize::new(21));
    let report = world.library.close_project(&request, trash.dyn_trash(), &stop).await.unwrap();
    let progress = report.archive.unwrap();
    let storage = progress.storage_operation_id;
    let last = progress.moves.last().unwrap().clone();
    assert_eq!(last.outcome, None, "{progress:#?}");
    assert!(!last.repointed);
    // The last copy verifies: the journal settles, its record has not moved.
    let operation = loop {
        let operation =
            world.library.step_storage_operation(storage, trash.dyn_trash()).await.unwrap();
        if operation.state == StorageOperationState::Settled {
            break operation;
        }
    };
    assert!(operation.items.iter().all(|item| item.outcome == Some(ItemOutcome::Copied)));
    let running = activity_row(&world, storage).await;
    assert_eq!(running.status, OperationStatus::Running, "{running:#?}");
    assert_eq!(running.settled_at, None);

    // The archive disk is replaced before the record moves to the copy.
    replace_folder(&archive_root);
    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    assert!(progress.settled, "{progress:#?}");
    let (last, archived) = progress.moves.split_last().unwrap();
    assert!(archived.iter().all(|step| step.outcome == Some(ArchiveMoveOutcome::Archived)));
    assert_eq!(last.outcome, Some(ArchiveMoveOutcome::Blocked), "{last:#?}");
    assert_eq!(
        last.reason.as_ref().map(|reason| reason.code),
        Some(ReasonCode::DestinationChanged)
    );
    assert!(!last.repointed);
    assert!(catalogued_at_source(&world, last.file.asset_id).await, "the record stays");
    assert!(last.file.from.to_path_buf().unwrap().exists(), "the original stays");
    assert!(trash.moved().is_empty(), "no original went to the OS Trash");

    let row = activity_row(&world, storage).await;
    assert_eq!(row.status, OperationStatus::Partial, "{row:#?}");
    assert!(row.settled_at.is_some());
    assert_eq!(
        row.reasons,
        vec![
            "1 of 4 items were copied and verified, but the archive did not take them: their \
             record stays on the original"
                .to_string(),
            "The archive stopped at the archive folder: it changed or is not connected".to_string(),
        ]
    );
}

/// Review 2b, B1: Activity reads a Keep archive Running until its Close
/// settles, not only its files: one read gives the journal, the moves and
/// the Project operation. A stop after the last file archived but before
/// Close settled stays Running; once it settles, the row ends at Close.
#[tokio::test]
async fn a_keep_archive_stays_running_until_its_close_settles() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, _) = archive_location(&world).await;
    let trash = bin(&world);
    // Stops with the last record moved and every link repointed.
    let (_, progress) = stopped_keep_archive(&world, &archive, &trash, 23).await;
    let storage = progress.storage_operation_id;
    let last = progress.moves.last().unwrap();
    assert!(last.repointed && last.outcome.is_none(), "{progress:#?}");
    assert_eq!(progress.repointed_links.len(), 4);
    // The process stops between the last file's settle and Close's.
    let catalog = world.catalog();
    let journal = catalog.storage_operation(storage).await.unwrap();
    let journal = if journal.state == StorageOperationState::Settled {
        journal
    } else {
        catalog.settle_storage_operation(storage).await.unwrap()
    };
    catalog
        .settle_archive_move(storage, last.seq, ArchiveMoveOutcome::Archived, None, None, None)
        .await
        .unwrap();
    let running = activity_row(&world, storage).await;
    assert_eq!(running.status, OperationStatus::Running, "{running:#?}");
    assert_eq!(running.settled_at, None);

    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    assert!(progress.settled, "{progress:#?}");
    let row = activity_row(&world, storage).await;
    assert_eq!(row.status, OperationStatus::Succeeded, "{row:#?}");
    let at = |text: &str| {
        time::OffsetDateTime::parse(text, &time::format_description::well_known::Rfc3339).unwrap()
    };
    assert!(
        at(row.settled_at.as_deref().unwrap()) > at(&journal.updated_at),
        "the row ends when Close settled, after the copy: {row:#?} {journal:#?}"
    );
}

/// Review 2b, B2: a Keep archive refused before the last copy verified
/// counts that file once, as not landed, and still says why: the archive
/// folder changed.
#[tokio::test]
async fn a_keep_archive_refused_before_its_copy_verified_says_why() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    // Stops with three files archived and the last copy not yet verified.
    let (_, progress) = stopped_keep_archive(&world, &archive, &trash, 21).await;
    let storage = progress.storage_operation_id;
    assert!(!progress.moves.last().unwrap().repointed, "{progress:#?}");
    replace_folder(&archive_root);
    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    let last = progress.moves.last().unwrap();
    assert_eq!(last.outcome, Some(ArchiveMoveOutcome::Blocked), "{last:#?}");
    assert_eq!(
        last.reason.as_ref().map(|reason| reason.code),
        Some(ReasonCode::DestinationChanged)
    );
    let journal = world.catalog().storage_operation(storage).await.unwrap();
    assert_eq!(journal.items.last().unwrap().outcome, Some(ItemOutcome::Blocked));

    let row = activity_row(&world, storage).await;
    assert_eq!(row.status, OperationStatus::Partial, "{row:#?}");
    assert_eq!(
        row.reasons,
        [
            "1 of 4 items did not land",
            "The archive stopped at the archive folder: it changed or is not connected",
        ]
    );
}

/// Review 2b, B3: a kept View link changed outside the app is named as
/// the link, never as the archive folder, which is intact.
#[cfg(unix)] // The test replaces the link with std::os::unix::fs::symlink.
#[tokio::test]
async fn a_keep_archive_refused_at_a_changed_link_names_the_link() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, _) = archive_location(&world).await;
    let trash = bin(&world);
    // Stops with the last record moved and its link not yet repointed.
    let (review, progress) = stopped_keep_archive(&world, &archive, &trash, 22).await;
    let storage = progress.storage_operation_id;
    assert!(progress.moves.last().unwrap().repointed, "{progress:#?}");
    let pending: Vec<_> = review
        .links
        .iter()
        .filter(|link| !progress.repointed_links.iter().any(|done| done.link == link.link))
        .collect();
    let [pending] = pending.as_slice() else { panic!("{pending:#?} {progress:#?}") };
    // The same target, but not the link the View recorded.
    let path = pending.link.to_path_buf().unwrap();
    let target = fs::read_link(&path).unwrap();
    fs::remove_file(&path).unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();
    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    let last = progress.moves.last().unwrap();
    assert_eq!(last.outcome, Some(ArchiveMoveOutcome::SourceRetained), "{last:#?}");
    assert_eq!(
        last.reason.as_ref().map(|reason| reason.code),
        Some(ReasonCode::DestinationChanged)
    );

    let row = activity_row(&world, storage).await;
    assert_eq!(row.status, OperationStatus::Partial, "{row:#?}");
    assert_eq!(
        row.reasons,
        [
            "1 of 4 items were archived, but a kept View link to them could not be repaired",
            "The archive stopped at a kept View link: it changed outside PlateVault",
        ]
    );
}

/// Review 2b, B3: a recovery whose archive folder check fails after the
/// record moved names the folder and counts no link as unrepaired: no link
/// refused the file.
#[tokio::test]
async fn a_keep_archive_folder_refused_after_its_record_moved_blames_no_link() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    let (_, progress) = stopped_keep_archive(&world, &archive, &trash, 22).await;
    let storage = progress.storage_operation_id;
    assert!(progress.moves.last().unwrap().repointed, "{progress:#?}");
    replace_folder(&archive_root);
    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    let last = progress.moves.last().unwrap();
    assert_eq!(last.outcome, Some(ArchiveMoveOutcome::SourceRetained), "{last:#?}");
    assert_eq!(
        last.reason.as_ref().map(|reason| reason.code),
        Some(ReasonCode::DestinationChanged)
    );

    let row = activity_row(&world, storage).await;
    assert_eq!(row.status, OperationStatus::Partial, "{row:#?}");
    assert_eq!(
        row.reasons,
        [
            "1 of 4 items were moved to the archive copy, but the archive stopped before it \
             finished with them",
            "The archive stopped at the archive folder: it changed or is not connected",
        ]
    );
}

/// Review 3, B1: the process stops after the journal records a folder
/// refusal and before the move's outcome and subject land. Both commit in
/// one transaction, so the restart refuses the file at the archive folder
/// again, never as a copy that changed after it verified.
#[tokio::test]
async fn a_keep_archive_folder_refusal_survives_a_stop_between_its_records() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    // Stops with three files archived and the last copy not yet verified.
    let (_, progress) = stopped_keep_archive(&world, &archive, &trash, 21).await;
    let storage = progress.storage_operation_id;
    let journal = world.catalog().storage_operation(storage).await.unwrap();
    let item = journal.items.last().unwrap();
    // Its copy is written, unverified: only the move's own record can say
    // the folder refused it.
    assert!(item.written.is_some() && item.outcome.is_none(), "{item:#?}");
    replace_folder(&archive_root);
    // The move's outcome cannot be written: the process stops there.
    world
        .sql(
            "CREATE TRIGGER stop_before_move_outcome BEFORE UPDATE ON archive_moves \
             WHEN NEW.outcome IS NOT NULL BEGIN SELECT RAISE(ABORT, 'stopped'); END",
            &[],
        )
        .await;
    world.reopen().await;
    let _stopped = world.library.recover_wrap_up(trash.dyn_trash()).await;
    world.sql("DROP TRIGGER stop_before_move_outcome", &[]).await;
    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    let last = progress.moves.last().unwrap();
    assert_eq!(last.outcome, Some(ArchiveMoveOutcome::Blocked), "{last:#?}");

    let row = activity_row(&world, storage).await;
    assert_eq!(row.status, OperationStatus::Partial, "{row:#?}");
    assert_eq!(
        row.reasons,
        [
            "1 of 4 items did not land",
            "The archive stopped at the archive folder: it changed or is not connected",
        ]
    );
}

/// Review 3, B2: with the registered root intact, a regular file where a
/// required subfolder belongs refuses the file at the archive folder before
/// any byte is written; it never reads as a verified copy that changed.
#[tokio::test]
async fn a_keep_archive_with_an_obstructed_subfolder_blames_the_folder() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let files: Vec<&ArchiveFile> = review.sessions.iter().flat_map(|offer| &offer.files).collect();
    let folder = files.last().unwrap().to.to_path_buf().unwrap().parent().unwrap().to_path_buf();
    assert!(folder.starts_with(&archive_root) && folder != archive_root, "{folder:?}");
    let blocked =
        files.iter().filter(|file| file.to.to_path_buf().unwrap().starts_with(&folder)).count();
    fs::create_dir_all(folder.parent().unwrap()).unwrap();
    fs::write(&folder, b"not a folder").unwrap();
    let request = close_all_with(&world, &archive, &review, ArchiveOriginals::Keep).await;
    let report =
        world.library.close_project(&request, trash.dyn_trash(), &Unattended).await.unwrap();
    let progress = report.archive.unwrap();
    assert!(progress.settled, "{progress:#?}");
    let refused: Vec<_> = progress
        .moves
        .iter()
        .filter(|step| step.outcome == Some(ArchiveMoveOutcome::Blocked))
        .collect();
    assert_eq!(refused.len(), blocked, "{progress:#?}");
    assert!(refused.iter().all(|step| step.reason.as_ref().map(|reason| reason.code)
        == Some(ReasonCode::DestinationChanged)));

    let row = activity_row(&world, progress.storage_operation_id).await;
    assert_eq!(row.status, OperationStatus::Partial, "{row:#?}");
    assert_eq!(
        row.reasons,
        [
            format!("{blocked} of 4 items did not land"),
            "The archive stopped at the archive folder: it changed or is not connected".into(),
        ]
    );
}

/// Review 3, B3: Sessions > Archive has no Project operation, so a Keep
/// archive ends when its last move settled, not when its last copy
/// verified, even when a restart settles the moves later.
#[tokio::test]
async fn a_sessions_keep_archive_ends_when_its_last_move_settles() {
    let mut world = world(ViewMode::Symlinks).await;
    let (archive, _) = archive_location(&world).await;
    let trash = bin(&world);
    // A Closed Project holds no session.
    skip_to_archive(&world, &trash).await;
    let close = CloseRequest {
        project_id: world.project,
        desired_revision: revision(&world).await,
        archive: None,
    };
    world.library.close_project(&close, trash.dyn_trash(), &Unattended).await.unwrap();
    let oiii = world.session_of(&world.captures, OIII[0]).await.id;
    let review = world.library.sessions_archive_review(&[oiii], archive.id).await.unwrap();
    let selection = ArchiveSelection {
        destination: archive.id,
        sessions: vec![oiii],
        digest: review.digest.clone(),
        originals: ArchiveOriginals::Keep,
    };
    let stop = StopAfter(AtomicUsize::new(0));
    let progress =
        world.library.sessions_archive(&selection, trash.dyn_trash(), &stop).await.unwrap();
    let storage = progress.storage_operation_id;
    assert!(!progress.settled, "{progress:#?}");
    // Every copy verifies: the journal settles while every move is open.
    let journal = loop {
        let operation =
            world.library.step_storage_operation(storage, trash.dyn_trash()).await.unwrap();
        if operation.state == StorageOperationState::Settled {
            break operation;
        }
    };
    assert!(journal.items.iter().all(|item| item.outcome == Some(ItemOutcome::Copied)));
    let running = activity_row(&world, storage).await;
    assert_eq!(running.status, OperationStatus::Running, "{running:#?}");
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;

    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let [progress] = settled.as_slice() else { panic!("{settled:#?}") };
    assert!(progress.settled, "{progress:#?}");
    assert!(progress.moves.iter().all(|step| step.outcome == Some(ArchiveMoveOutcome::Archived)));
    let row = activity_row(&world, storage).await;
    assert_eq!(row.status, OperationStatus::Succeeded, "{row:#?}");
    let at = |text: &str| {
        time::OffsetDateTime::parse(text, &time::format_description::well_known::Rfc3339).unwrap()
    };
    assert!(
        at(row.settled_at.as_deref().unwrap()) > at(&journal.updated_at),
        "the row ends when the last move settled, after the copies: {row:#?} {journal:#?}"
    );
}

/// Review 4, B1: the archive root refuses every file of a Sessions > Archive
/// Keep, which has no Project operation. The last refusal settles the
/// storage operation in its own transaction, so a stop right after it never
/// leaves the operation Running with every file settled, and a restart
/// settles it with the folder's reason.
#[tokio::test]
async fn a_sessions_keep_archive_stopped_after_its_last_refusal_settles_on_restart() {
    let mut world = world(ViewMode::Symlinks).await;
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    let storage = stopped_sessions_keep_archive(&world, &archive, &trash).await;
    replace_folder(&archive_root);
    // The process stops once the last refusal commits, before anything else
    // settles the storage operation.
    world
        .sql(
            "CREATE TRIGGER stop_after_last_refusal BEFORE UPDATE ON storage_operations \
             WHEN NEW.state = 'settled' BEGIN SELECT RAISE(ABORT, 'stopped'); END",
            &[],
        )
        .await;
    world.reopen().await;
    let _stopped = world.library.recover_wrap_up(trash.dyn_trash()).await;
    let progress = world.catalog().archive_run(storage).await.unwrap();
    let journal = world.catalog().storage_operation(storage).await.unwrap();
    assert!(
        progress.moves.iter().any(|step| step.outcome.is_none())
            || journal.state == StorageOperationState::Settled,
        "every file settled while the operation stayed Running: {progress:#?} {journal:#?}"
    );
    world.sql("DROP TRIGGER stop_after_last_refusal", &[]).await;
    world.reopen().await;
    world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    let journal = world.catalog().storage_operation(storage).await.unwrap();
    assert_eq!(journal.state, StorageOperationState::Settled, "{journal:#?}");

    let row = activity_row(&world, storage).await;
    assert_ne!(row.status, OperationStatus::Running, "{row:#?}");
    assert!(
        row.reasons.iter().any(|reason| reason
            == "The archive stopped at the archive folder: it changed or is not connected"),
        "{row:#?}"
    );
}

/// Review 4, B1: an archive an older build left with every file settled
/// and its storage operation Running resumes on restart and settles.
#[tokio::test]
async fn a_keep_archive_left_running_with_every_file_settled_settles_on_restart() {
    let mut world = world(ViewMode::Symlinks).await;
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    let storage = stopped_sessions_keep_archive(&world, &archive, &trash).await;
    replace_folder(&archive_root);
    world.reopen().await;
    world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    // What an older build left: the moves and items settled, the operation not.
    world
        .sql(
            "UPDATE storage_operations SET state = 'running' WHERE id = ?1",
            &[&storage.to_string()],
        )
        .await;
    assert_eq!(activity_row(&world, storage).await.status, OperationStatus::Running);
    world.reopen().await;
    let settled = world.library.recover_wrap_up(trash.dyn_trash()).await.unwrap();
    assert_eq!(settled.len(), 1, "{settled:#?}");
    let journal = world.catalog().storage_operation(storage).await.unwrap();
    assert_eq!(journal.state, StorageOperationState::Settled, "{journal:#?}");
    assert_ne!(activity_row(&world, storage).await.status, OperationStatus::Running);
}

/// Review 4, B2: the finish time is the latest settle by time, not by
/// RFC 3339 text, whose fractional precision varies: `.12Z` sorts after
/// `.123Z` as text.
#[tokio::test]
async fn a_sessions_keep_archive_ends_at_its_latest_settle_by_time() {
    let world = world(ViewMode::Symlinks).await;
    let (archive, _) = archive_location(&world).await;
    let trash = bin(&world);
    let progress = sessions_keep_archive(&world, &archive, &trash, &Unattended).await;
    let storage = progress.storage_operation_id;
    assert!(progress.settled, "{progress:#?}");
    let [first, second] = progress.moves.as_slice() else { panic!("{progress:#?}") };
    let id = storage.to_string();
    let (first, second) = (first.seq.to_string(), second.seq.to_string());
    world
        .sql(
            "UPDATE archive_move_settlements SET settled_at = '2026-01-01T05:42:00.12Z' \
             WHERE storage_operation_id = ?1 AND seq = ?2",
            &[&id, &first],
        )
        .await;
    world
        .sql(
            "UPDATE archive_move_settlements SET settled_at = '2026-01-01T05:42:00.123Z' \
             WHERE storage_operation_id = ?1 AND seq = ?2",
            &[&id, &second],
        )
        .await;
    let row = activity_row(&world, storage).await;
    assert_eq!(row.settled_at.as_deref(), Some("2026-01-01T05:42:00.123Z"), "{row:#?}");
}

/// STO-FR-06, STO-AC-27: Wrap up's Close with archive repoints the kept
/// View, and Activity records the repoint for the Project, naming each link.
#[tokio::test]
async fn close_with_archive_records_each_kept_view_repoint_in_activity() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, _) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    assert_eq!(review.links.len(), 4, "{review:#?}");
    let request = close_all(&world, &archive, &review).await;
    let report =
        world.library.close_project(&request, trash.dyn_trash(), &Unattended).await.unwrap();
    assert_eq!(report.lifecycle, ProjectLifecycle::Archived, "{report:#?}");
    assert_repoint_recorded(&world, &archive, &review.links).await;
}

/// STO-FR-06/13, STO-AC-29: Sessions > Archive of a session only a Closed
/// Project holds repoints that Project's kept View, and Activity records the
/// repoint for it, naming each link.
#[tokio::test]
async fn sessions_archive_records_each_kept_view_repoint_in_activity() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, _) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let close = CloseRequest {
        project_id: world.project,
        desired_revision: revision(&world).await,
        archive: None,
    };
    world.library.close_project(&close, trash.dyn_trash(), &Unattended).await.unwrap();
    assert!(repoint_rows(&world).await.is_empty(), "Close without archive repoints nothing");
    let oiii = world.session_of(&world.captures, OIII[0]).await.id;
    let review = world.library.sessions_archive_review(&[oiii], archive.id).await.unwrap();
    assert!(!review.links.is_empty(), "{review:#?}");
    let selection = ArchiveSelection {
        destination: archive.id,
        sessions: vec![oiii],
        digest: review.digest.clone(),
        originals: ArchiveOriginals::Trash,
    };
    let progress =
        world.library.sessions_archive(&selection, trash.dyn_trash(), &Unattended).await.unwrap();
    assert!(progress.settled, "{progress:#?}");
    assert_repoint_recorded(&world, &archive, &review.links).await;
}

/// D-W174: a request without `originals` trashes them, as before.
#[test]
fn an_archive_selection_without_originals_trashes_them() {
    let selection: ArchiveSelection = serde_json::from_value(serde_json::json!({
        "destination": Uuid::nil(),
        "sessions": [],
        "digest": "",
    }))
    .unwrap();
    assert_eq!(selection.originals, ArchiveOriginals::Trash);
}

/// STO-IMP-FR-07, D-W107, D-W129: `{target}` is the session's confirmed
/// Target. A different OBJECT stays an informational label.
#[tokio::test]
async fn archive_target_folder_uses_confirmed_target_not_object() {
    let world = world(ViewMode::Copies).await;
    world.correct(HA[0], &[("object", serde_json::json!("M31"))]).await;
    let (archive, _) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;

    let session = world.session_of(&world.captures, HA[0]).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let offer = review.sessions.iter().find(|offer| offer.session_id == session.id).unwrap();
    let file = offer
        .files
        .iter()
        .find(|file| file.from.to_path_buf().unwrap() == world.light(HA[0]))
        .unwrap();
    assert!(
        file.to
            .to_path_buf()
            .unwrap()
            .ends_with(Path::new("NGC 7000").join("Ha/2026-10-12/light/Light_001.fits")),
        "the confirmed Target, not the M31 OBJECT label, names the archive folder: {}",
        file.to.display()
    );
}

/// D-W129: a session without a confirmed Target archives with `{target}` left
/// out (STO-IMP-FR-07, ruling 2026-12-10), even when its OBJECT label names a
/// Target.
#[tokio::test]
async fn archive_unclassified_target_leaves_target_out_not_object() {
    let world = world(ViewMode::Copies).await;
    world.correct(OIII[0], &[("object", serde_json::json!("M31"))]).await;
    let session = world.session_of(&world.captures, OIII[0]).await;
    world
        .sql(
            "UPDATE associations SET state = 'unresolved', evidence = '[]' \
             WHERE session_id = ?1 AND kind = 'target'",
            &[&session.id.to_string()],
        )
        .await;
    let (archive, _) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;

    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let offer = review.sessions.iter().find(|offer| offer.session_id == session.id).unwrap();
    let file = offer
        .files
        .iter()
        .find(|file| file.from.to_path_buf().unwrap() == world.light(OIII[0]))
        .unwrap();
    assert!(
        file.to
            .to_path_buf()
            .unwrap()
            .ends_with(Path::new("Archive-T7").join("OIII/2026-10-13/light/Light_001.fits")),
        "an Unclassified session leaves {{target}} out, never its M31 OBJECT label: {}",
        file.to.display()
    );
}

/// STO-FR-13, record §8 line 203 (a session an open Project holds can't be
/// selected; the F4 form of the Done archive's holder refusal): the session
/// another open Project holds stays at its path, named by that Project, and
/// Close refuses to archive it with nothing changed. The session only this
/// Project holds archives, and Storage names the transfer as this Project's
/// Wrap up archive.
#[tokio::test]
async fn archive_refuses_a_session_another_open_project_holds() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let ha = world.session_of(&world.captures, HA[0]).await.id;
    let oiii = world.session_of(&world.captures, OIII[0]).await.id;
    let catalog = world.catalog();
    let target_id = catalog.project(world.project).await.unwrap().subjects[0].target_id;
    let other = catalog
        .create_project(&ProjectInput {
            name: "Sadr region".into(),
            notes: None,
            subjects: vec![SubjectInput { target_id, name: None }],
            rig_ids: vec![world.rig],
            goals: Vec::new(),
        })
        .await
        .unwrap();
    let expected = catalog.project_desired(other.id).await.unwrap().revision;
    let adds = [SessionToAdd {
        session_id: ha,
        expected: None,
        decision_revision: world
            .catalog()
            .session(ha)
            .await
            .unwrap()
            .summary
            .session
            .decision_revision,
        target_id: world.library.catalog().session_current_target(ha).await.unwrap().unwrap(),
    }];
    world.library.add_project_sessions(other.id, expected, &adds, None).await.unwrap();
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;

    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let offer = |id: Uuid| review.sessions.iter().find(|offer| offer.session_id == id).unwrap();
    assert_eq!(offer(ha).kept_by, ["Sadr region".to_owned()], "{review:#?}");
    assert!(offer(oiii).kept_by.is_empty() && offer(oiii).hold.is_none(), "{review:#?}");
    assert_eq!(review.empty_reason, None, "OIII can move");
    let close = |sessions: Vec<Uuid>, desired_revision: u64| CloseRequest {
        project_id: world.project,
        desired_revision,
        archive: Some(ArchiveSelection {
            destination: archive.id,
            sessions,
            digest: review.digest.clone(),
            originals: ArchiveOriginals::Trash,
        }),
    };

    let refused = world
        .library
        .close_project(
            &close(vec![ha, oiii], revision(&world).await),
            trash.dyn_trash(),
            &Unattended,
        )
        .await
        .unwrap_err();
    assert_eq!(kind(&refused), "invalid_input", "{refused}");
    assert!(refused.to_string().contains("Sadr region holds it"), "{refused}");
    let status = world.library.wrap_up_status(world.project).await.unwrap();
    assert_eq!(status.lifecycle, ProjectLifecycle::Open);
    assert!(world.light(HA[0]).exists() && world.light(OIII[0]).exists(), "nothing moved");
    assert_eq!(trash.moved(), Vec::<std::path::PathBuf>::new(), "nothing went to the OS Trash");

    let report = world
        .library
        .close_project(&close(vec![oiii], revision(&world).await), trash.dyn_trash(), &Unattended)
        .await
        .unwrap();
    assert_eq!(report.lifecycle, ProjectLifecycle::Archived, "{report:#?}");
    assert!(world.light(HA[0]).exists(), "the held session stays at its path");
    assert!(!world.light(OIII[0]).exists(), "the OIII original is retired");
    let overview = world.library.storage_overview().await.unwrap();
    let [transfer] = overview.transfers.as_slice() else {
        panic!("{:#?}", overview.transfers);
    };
    assert_eq!(
        transfer.archive,
        Some(persistence_library::ArchiveOwner::Project {
            project_id: world.project,
            project_name: PROJECT.into(),
        })
    );
    let root = NativePath::from_path(&archive_root);
    assert!(transfer
        .items
        .iter()
        .all(|item| item.destination.as_ref().is_some_and(|destination| destination.root == root)));
}

/// J12 S1/S2: Wrap up status names each lifecycle move and why Close can't
/// happen yet, and an archive review with nothing to move says why.
#[tokio::test]
async fn wrap_up_names_why_close_waits_and_why_an_archive_review_is_empty() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let close = |status: &WrapUpStatus| {
        status.transitions.iter().find(|edge| edge.to == ProjectLifecycle::Closed).cloned()
    };
    let status = world.library.wrap_up_status(world.project).await.unwrap();
    assert_eq!(
        close(&status).and_then(|edge| edge.refusal),
        Some(TransitionRefusal::StepOutstanding { step: WrapUpStep::CleanUp }),
        "{status:#?}"
    );
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let status = world.library.wrap_up_status(world.project).await.unwrap();
    let edge = close(&status).unwrap();
    assert_eq!((edge.trigger, edge.refusal), (Some(TransitionTrigger::CloseProject), None));

    let (archive, _) = archive_location(&world).await;
    let ha = world.session_of(&world.captures, HA[0]).await.id;
    let kept = world.library.sessions_archive_review(&[ha], archive.id).await.unwrap();
    assert_eq!(
        kept.empty_reason,
        Some(ArchiveEmptyReason::NoneMovable { kept: 1, held: 0 }),
        "{kept:#?}"
    );

    let catalog = world.catalog();
    let target_id = catalog.project(world.project).await.unwrap().subjects[0].target_id;
    let empty = catalog
        .create_project(&ProjectInput {
            name: "Empty".into(),
            notes: None,
            subjects: vec![SubjectInput { target_id, name: None }],
            rig_ids: vec![world.rig],
            goals: Vec::new(),
        })
        .await
        .unwrap();
    let review = world.library.wrap_up_archive_review(empty.id, archive.id).await.unwrap();
    assert!(review.sessions.is_empty(), "{review:#?}");
    assert_eq!(review.empty_reason, Some(ArchiveEmptyReason::NoSessions));
}

/// LIB-FR-18, LIB-AC-19 (astro_plan-efr8w): a frame trashed while a Closed or an
/// Archived Project held it is still listed by that Project's own member row,
/// marked Trashed; its sibling held frame is untouched. Both lifecycles close
/// through `close_project`.
#[tokio::test]
async fn a_frozen_project_lists_its_trashed_frame_marked_trashed() {
    for archive in [false, true] {
        let world = world(ViewMode::Symlinks).await;
        world.apply().await;
        let trash = bin(&world);
        skip_to_archive(&world, &trash).await;
        let request = if archive {
            let (location, _) = archive_location(&world).await;
            let review =
                world.library.wrap_up_archive_review(world.project, location.id).await.unwrap();
            close_all(&world, &location, &review).await
        } else {
            CloseRequest {
                project_id: world.project,
                desired_revision: revision(&world).await,
                archive: None,
            }
        };
        let report = world.library.close_project(&request, trash.dyn_trash(), &Unattended).await;
        let lifecycle = report.unwrap().lifecycle;
        let expected = if archive { ProjectLifecycle::Archived } else { ProjectLifecycle::Closed };
        assert_eq!(lifecycle, expected);

        let catalog = world.catalog();
        let (desired, before) =
            catalog.project_desired_and_held_frames(world.project).await.unwrap();
        let live: Vec<_> =
            before.iter().filter(|frame| frame.state == HeldFrameState::Resolved).collect();
        let [gone, kept, ..] = live.as_slice() else {
            panic!("archive={archive}: needs two live held frames: {before:#?}");
        };
        let sha256 = catalog
            .asset(gone.asset_id)
            .await
            .unwrap()
            .fingerprint
            .content_sha256
            .expect("a hashed frame");
        let frame = persistence_library::TrashedFrame { asset_id: gone.asset_id, sha256 };
        catalog.record_trashed(Uuid::new_v4(), &[frame]).await.unwrap();

        let (after_desired, after) =
            catalog.project_desired_and_held_frames(world.project).await.unwrap();
        assert_eq!(after_desired.captures, desired.captures, "archive={archive}: captures");
        let state = |id: Uuid| after.iter().find(|frame| frame.asset_id == id).map(|f| f.state);
        assert_eq!(state(gone.asset_id), Some(HeldFrameState::Trashed), "archive={archive}");
        assert_eq!(state(kept.asset_id), Some(HeldFrameState::Resolved), "archive={archive}");
        assert_eq!(after.len(), before.len(), "archive={archive}: still listed");
    }
}

/// A Close/archive's read state is durable and includes its per-file report.
#[tokio::test]
async fn close_status_reads_durable_archive_progress_before_and_after_restart() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, _) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let request = close_all(&world, &archive, &review).await;

    let (entered, wait_for_release) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let gated = Arc::new(GatedArchive {
        entered,
        resume: Mutex::new(resume),
        pause: AtomicBool::new(true),
    });
    let library = Arc::clone(&world.library);
    let worker_trash = trash.clone();
    let worker_control = gated.clone();
    drop(gated);
    let close = thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(
            library.close_project(&request, worker_trash.dyn_trash(), worker_control.as_ref()),
        )
    });
    match wait_for_release.recv_timeout(Duration::from_secs(120)) {
        Ok(()) => {}
        // The gate is dropped only when close ended without reaching it: name why.
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            let ended = close.join().expect("close thread panicked");
            panic!("close ended before the archive gate opened: {ended:#?}");
        }
        Err(mpsc::RecvTimeoutError::Timeout) => {
            panic!(
                "archive never reached its first durable step in 120s; close finished: {}",
                close.is_finished()
            )
        }
    }

    let running = world.library.project_close_status(world.project).await.unwrap().unwrap();
    let ProjectCloseStatus::Running { progress } = running else { panic!("{running:#?}") };
    assert!(!progress.settled);
    assert_eq!(progress.moves.len(), 4);
    assert!(progress.moves.iter().all(|step| step.outcome.is_none()));

    release.send(()).unwrap();
    let report = close.join().unwrap().unwrap();
    assert_eq!(report.lifecycle, ProjectLifecycle::Archived);
    let settled = world.library.project_close_status(world.project).await.unwrap().unwrap();
    let ProjectCloseStatus::Settled { report } = settled else { panic!("{settled:#?}") };
    assert!(report.settled);
    assert_eq!(report.moves.len(), 4);
    assert!(report.moves.iter().all(|step| step.outcome == Some(ArchiveMoveOutcome::Archived)));

    // Reopening the Library must recover this report from the catalog/journal,
    // rather than the process-local archive run registry.
    world.reopen().await;
    let reopened = world.library.project_close_status(world.project).await.unwrap().unwrap();
    assert_eq!(reopened, ProjectCloseStatus::Settled { report });
}

/// STO-FR-06/07 (C5): a folder replaced at the destination's path is not
/// the registered location. Close refuses the reviewed archive before
/// anything is written, and a fresh review holds every session on it.
#[tokio::test]
async fn archive_refuses_a_destination_folder_replaced_at_its_path() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    assert!(review.sessions.iter().all(|offer| offer.hold.is_none()), "{review:#?}");
    assert_eq!(review.destination_refusal, None);
    let check = &review.destination_check;
    assert_eq!(check.identity_matches, Some(true), "{check:#?}");
    assert_eq!(check.writability, Writability::Writable);
    assert!(check.free_bytes.is_some_and(|free| free > 0), "{check:#?}");
    replace_folder(&archive_root);

    let request = close_all(&world, &archive, &review).await;
    let refused =
        world.library.close_project(&request, trash.dyn_trash(), &Unattended).await.unwrap_err();
    assert!(matches!(refused, LibraryError::Conflict { .. }), "{refused}");
    assert_eq!(World::tree(&archive_root), Vec::<String>::new(), "nothing is written");
    let status = world.library.wrap_up_status(world.project).await.unwrap();
    assert_eq!(status.lifecycle, ProjectLifecycle::Open);
    assert!(world.light(HA[0]).exists() && world.light(OIII[0]).exists(), "nothing moved");
    links_read_originals(&world, &review);

    let again = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();
    let refusal = again.destination_refusal.as_ref().expect("the destination refuses");
    assert_eq!(refusal.code, ReasonCode::DestinationChanged, "{again:#?}");
    assert_eq!(again.destination_check.identity_matches, Some(false));
    assert_eq!(again.destination_check.free_bytes, None, "an impostor's free space is not read");
    assert!(again.sessions.iter().all(|offer| offer.hold.is_none()), "{again:#?}");
    assert!(again.links.is_empty(), "nothing is repointed: {again:#?}");
}

/// STO-FR-06 (astro_plan-rdq5a): an online destination that can't be
/// written names its own refusal; a session's naming error stays that
/// session's hold, and Close refuses before anything moves.
#[cfg(unix)]
#[tokio::test]
async fn archive_review_names_an_unwritable_destination_beside_a_naming_error() {
    use std::os::unix::fs::PermissionsExt as _;
    let world = world(ViewMode::Copies).await;
    let named = world.session_of(&world.captures, OIII[0]).await.id;
    let asset = world.asset_at(&world.captures, OIII[0]).await.id.to_string();
    // A frame with no frame-type header can't be laid out by a template.
    world
        .sql(
            "UPDATE assets SET effective = json_remove(effective, '$.imageType') WHERE id = ?1",
            &[&asset],
        )
        .await;
    let (archive, archive_root) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    fs::set_permissions(&archive_root, fs::Permissions::from_mode(0o555)).unwrap();
    let review = world.library.wrap_up_archive_review(world.project, archive.id).await;
    let request = match &review {
        Ok(review) => Some(close_all(&world, &archive, review).await),
        Err(_) => None,
    };
    let refused = match &request {
        Some(request) => {
            Some(world.library.close_project(request, trash.dyn_trash(), &Unattended).await)
        }
        None => None,
    };
    fs::set_permissions(&archive_root, fs::Permissions::from_mode(0o755)).unwrap();
    let review = review.unwrap();

    let refusal = review.destination_refusal.as_ref().expect("the destination refuses");
    assert_eq!(refusal.code, ReasonCode::WriteFailed, "{review:#?}");
    assert!(refusal.detail.contains("not writable"), "{refusal:#?}");
    assert_eq!(review.destination_check.identity_matches, Some(true));
    assert!(
        matches!(review.destination_check.writability, Writability::NotWritable { .. }),
        "{review:#?}"
    );
    for offer in &review.sessions {
        if offer.session_id == named {
            let hold = offer.hold.as_ref().expect("the naming error holds its session");
            assert!(hold.detail.starts_with("naming: "), "{hold:#?}");
        } else {
            assert_eq!(offer.hold, None, "the destination's refusal is not a session hold");
        }
    }
    let refused = refused.unwrap().unwrap_err();
    assert!(matches!(refused, LibraryError::InvalidInput(_)), "{refused}");
    assert_eq!(World::tree(&archive_root), Vec::<String>::new(), "nothing is written");
    let status = world.library.wrap_up_status(world.project).await.unwrap();
    assert_eq!(status.lifecycle, ProjectLifecycle::Open);
}

/// A frame whose value the template refuses holds only its own session; the
/// other sessions of the review stay offered.
#[tokio::test]
async fn archive_review_holds_only_the_session_whose_frame_the_template_refuses() {
    let world = world(ViewMode::Copies).await;
    let refused = world.session_of(&world.captures, OIII[0]).await.id;
    let asset = world.asset_at(&world.captures, OIII[0]).await.id.to_string();
    world
        .sql(
            "UPDATE assets SET effective = json_set(effective, '$.filter', 'CON') WHERE id = ?1",
            &[&asset],
        )
        .await;
    let (archive, _root) = archive_location(&world).await;
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;

    let review = world.library.wrap_up_archive_review(world.project, archive.id).await.unwrap();

    for offer in &review.sessions {
        if offer.session_id == refused {
            let hold = offer.hold.as_ref().expect("the refused frame holds its session");
            assert!(hold.detail.starts_with("naming: "), "{hold:#?}");
        } else {
            assert_eq!(offer.hold, None, "{offer:#?}");
        }
    }
}

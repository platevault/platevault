// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

/// 5u6x7 (4): where the volume has no no-replace rename (macOS exFAT) a
/// kept file moves as a copy made under its kept name, so `PlateVault`
/// closing mid copy leaves that name holding the copy's first bytes and the
/// file still in `View (previous)/`. Simulated here where the platform
/// renames: the next start removes the unfinished copy, which the move's
/// claim names, and the next Apply moves the file to that name. Nothing
/// unrecorded stays.
// Windows always moves by MoveFileExW rename, so it never makes an unfinished
// copy under a kept name (`transfer::remove_unfinished_copy`).
#[cfg(unix)]
#[tokio::test]
async fn an_interrupted_kept_copy_leaves_no_unrecorded_partial() {
    let mut world = world(ViewMode::Copies).await;
    world.apply().await;
    let note = format!("{HA_DIR}notes.txt");
    keep(&world, &[(&note, b"my notes")]).await;
    closed_after_a_kept_move(&mut world).await;
    let (from, to) = (world.previous().join(&note), kept_folder(&world).join(&note));
    fs::create_dir_all(from.parent().unwrap()).unwrap();
    fs::rename(&to, &from).unwrap();
    fs::write(&to, b"my no").unwrap();
    world.reopen().await;

    world.bump().await;
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert!(report.kept_missing.is_empty(), "{:#?}", report.kept_missing);
    assert_eq!(World::tree(&kept_folder(&world).join(HA_DIR)), ["notes.txt"]);
    assert_eq!(fs::read(&to).unwrap(), b"my notes");
}

/// vmv9s: `PlateVault` closing mid way through a kept file's move where the
/// volume has no no-replace rename, after its verified copy under its kept
/// name and before its source is unlinked
/// ([`closed_before_the_source_unlink`]). The next start, which finds the
/// claimed copy under the kept name, removes the source it proves the copy
/// holds, so the next Apply keeps no hidden duplicate in `View (kept)/`.
// Windows always moves by MoveFileExW rename, so it never leaves a verified
// copy beside a source moved aside (`transfer::remove_left_aside`).
#[cfg(unix)]
#[tokio::test]
async fn a_kept_move_closed_before_its_source_unlink_keeps_no_hidden_duplicate() {
    let mut world = world(ViewMode::Copies).await;
    world.apply().await;
    let note = format!("{HA_DIR}notes.txt");
    keep(&world, &[(&note, b"my notes")]).await;
    closed_after_a_kept_move(&mut world).await;
    let to = kept_folder(&world).join(&note);
    let aside = closed_before_the_source_unlink(&world.previous().join(&note), &to);
    world.reopen().await;
    assert!(!aside.exists(), "the source its copy holds is removed");

    world.bump().await;
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert!(report.kept_missing.is_empty(), "{:#?}", report.kept_missing);
    assert_eq!(World::tree(&kept_folder(&world).join(HA_DIR)), ["notes.txt"]);
    assert_eq!(fs::read(&to).unwrap(), b"my notes");
}

/// vmv9s: beside a claimed kept move, a file under the hidden name a moved
/// source takes, holding the kept file's bytes but not being that file, is
/// the user's: the next start leaves it, and the next Apply keeps it.
#[tokio::test]
async fn a_file_named_like_a_moved_source_is_never_taken_for_one() {
    let mut world = world(ViewMode::Copies).await;
    world.apply().await;
    let note = format!("{HA_DIR}notes.txt");
    keep(&world, &[(&note, b"my notes")]).await;
    closed_after_a_kept_move(&mut world).await;
    let to = kept_folder(&world).join(&note);
    let name = format!(".pv-{}.removing", uuid::Uuid::new_v4().simple());
    let theirs = world.previous().join(HA_DIR).join(&name);
    fs::create_dir_all(theirs.parent().unwrap()).unwrap();
    fs::copy(&to, &theirs).unwrap();
    world.reopen().await;
    assert_eq!(fs::read(&theirs).unwrap(), b"my notes", "their file stays");

    world.bump().await;
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert_eq!(World::tree(&kept_folder(&world).join(HA_DIR)), [name.as_str(), "notes.txt"]);
    assert_eq!(fs::read(kept_folder(&world).join(HA_DIR).join(&name)).unwrap(), b"my notes");
}

/// zx3l2: as [`a_kept_move_closed_before_its_source_unlink_keeps_no_hidden_duplicate`],
/// but the copy under the kept name changed before the restart, so it no
/// longer holds the file's bytes. The next start puts the file it proves
/// moved aside back at its name, never leaving it hidden, and the next
/// Apply keeps it beside the changed copy.
// Windows always moves by MoveFileExW rename, so it never leaves a verified
// copy beside a source moved aside (`transfer::restore_left_aside`).
#[cfg(unix)]
#[tokio::test]
async fn a_kept_move_closed_before_its_source_unlink_puts_back_what_its_copy_lost() {
    let mut world = world(ViewMode::Copies).await;
    world.apply().await;
    let note = format!("{HA_DIR}notes.txt");
    keep(&world, &[(&note, b"my notes")]).await;
    closed_after_a_kept_move(&mut world).await;
    let (from, to) = (world.previous().join(&note), kept_folder(&world).join(&note));
    let aside = closed_before_the_source_unlink(&from, &to);
    fs::write(&to, b"my edit").unwrap();
    world.reopen().await;
    assert!(!aside.exists(), "nothing stays hidden");
    assert_eq!(fs::read(&from).unwrap(), b"my notes", "it is back at its name");

    world.bump().await;
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert!(report.kept_missing.is_empty(), "{:#?}", report.kept_missing);
    let kept = kept_folder(&world).join(HA_DIR);
    assert_eq!(World::tree(&kept), ["notes-2.txt", "notes.txt"]);
    assert_eq!(fs::read(kept.join("notes-2.txt")).unwrap(), b"my notes");
    assert_eq!(fs::read(&to).unwrap(), b"my edit");
}

/// zx3l2: as above, with another file saved at the kept file's name before
/// the restart. That file keeps the name, and the kept file goes back
/// under a visible name beside it, never hidden; the next Apply keeps both.
// Windows always moves by MoveFileExW rename, so it never leaves a verified
// copy beside a source moved aside (`transfer::restore_left_aside`).
#[cfg(unix)]
#[tokio::test]
async fn a_kept_file_put_back_where_its_name_was_taken_takes_a_visible_name() {
    let mut world = world(ViewMode::Copies).await;
    world.apply().await;
    let note = format!("{HA_DIR}notes.txt");
    keep(&world, &[(&note, b"my notes")]).await;
    closed_after_a_kept_move(&mut world).await;
    let (from, to) = (world.previous().join(&note), kept_folder(&world).join(&note));
    let aside = closed_before_the_source_unlink(&from, &to);
    fs::write(&to, b"my edit").unwrap();
    fs::write(&from, b"their notes").unwrap();
    world.reopen().await;
    assert!(!aside.exists(), "nothing stays hidden");
    assert_eq!(fs::read(&from).unwrap(), b"their notes", "their file keeps the name");
    assert_eq!(fs::read(from.with_file_name("notes-2.txt")).unwrap(), b"my notes");

    world.bump().await;
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    let kept = World::tree(&kept_folder(&world).join(HA_DIR));
    assert_eq!(kept, ["notes-2.txt", "notes-3.txt", "notes.txt"]);
}

/// zx3l2: `PlateVault` closing mid way through a leftover's Move review
/// where the volume has no no-replace rename, after its verified copy in
/// `View/` and before its source is unlinked ([`closed_mid_leftover_move`]).
/// The Move asked again ends the move: the source it proves the copy holds
/// is removed, nothing hidden stays, and `View (previous)/` goes.
// Windows always moves by MoveFileExW rename, so it never leaves a verified
// copy beside a source moved aside (`transfer::remove_left_aside`).
#[cfg(unix)]
#[tokio::test]
async fn a_move_review_closed_before_its_source_unlink_ends_when_asked_again() {
    let mut world = world(ViewMode::Copies).await;
    world.apply().await;
    let note = format!("{HA_DIR}notes.txt");
    let leftover = left_over(&world, &note, b"the user's notes").await;
    let aside = closed_mid_leftover_move(&world, &note);
    world.reopen().await;

    let trash = FolderTrash(world.temp.path().join("Trash"));
    world
        .library
        .review_view_leftover(world.project, leftover, PreviousItemReview::Moved, &trash)
        .await
        .unwrap();
    assert!(!aside.exists(), "the source its copy holds is removed");
    assert_eq!(fs::read(world.view().join(&note)).unwrap(), b"the user's notes");
    assert!(!world.previous().exists(), "an empty View (previous)/ is removed");
}

/// zx3l2: as above, the user then keeping the leftover instead. It is back
/// at its name, never hidden, and the next Apply keeps it there.
// Windows always moves by MoveFileExW rename, so it never leaves a verified
// copy beside a source moved aside (`transfer::restore_left_aside`).
#[cfg(unix)]
#[tokio::test]
async fn a_keep_review_after_a_closed_move_review_keeps_the_file_at_its_name() {
    let mut world = world(ViewMode::Copies).await;
    world.apply().await;
    let note = format!("{HA_DIR}notes.txt");
    let leftover = left_over(&world, &note, b"the user's notes").await;
    let aside = closed_mid_leftover_move(&world, &note);
    world.reopen().await;

    let trash = FolderTrash(world.temp.path().join("Trash"));
    world
        .library
        .review_view_leftover(world.project, leftover, PreviousItemReview::Kept, &trash)
        .await
        .unwrap();
    assert!(!aside.exists(), "nothing stays hidden");
    assert_eq!(fs::read(world.previous().join(&note)).unwrap(), b"the user's notes");

    world.bump().await;
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert!(report.kept_missing.is_empty(), "{:#?}", report.kept_missing);
    assert_eq!(World::tree(&kept_folder(&world).join(HA_DIR)), ["notes.txt"]);
}

/// `F4ReviewCustody` on #1879 (1): as above, where the put-back itself was a
/// copy, as on a volume without a no-replace rename or hard links, and an
/// interruption left that copy complete at the leftover's name beside the
/// file moved aside. The Keep review ends the put-back on the copy, which
/// has an identity of its own: the leftover's record takes it, so a later
/// Trash review acts on the file now there instead of refusing it as
/// changed.
// Windows always moves by MoveFileExW rename, so it never leaves a verified
// copy beside a source moved aside (`transfer::restore_left_aside`).
#[cfg(unix)]
#[tokio::test]
async fn a_leftover_put_back_as_a_copy_is_recorded_as_that_copy() {
    let mut world = world(ViewMode::Copies).await;
    world.apply().await;
    let note = format!("{HA_DIR}notes.txt");
    let leftover = left_over(&world, &note, b"the user's notes").await;
    let aside = closed_mid_leftover_move(&world, &note);
    fs::remove_file(world.view().join(&note)).unwrap();
    let back = world.previous().join(&note);
    fs::copy(&aside, &back).unwrap();
    world.reopen().await;

    let trash = FolderTrash(world.temp.path().join("Trash"));
    for review in [PreviousItemReview::Kept, PreviousItemReview::Trashed] {
        world
            .library
            .review_view_leftover(world.project, leftover.clone(), review, &trash)
            .await
            .unwrap_or_else(|error| panic!("{review:?}: {error}"));
    }
    assert!(!aside.exists() && !back.exists(), "the copy put back went to the Trash");
    assert!(!world.previous().exists(), "an empty View (previous)/ is removed");
}

/// zx3l2: a kept file's Move review closed mid way as above. The next
/// Apply, which finds it gone from its name, puts it back first, so it
/// keeps it under its own name, never hidden, and never names it missing.
// Windows always moves by MoveFileExW rename, so it never leaves a verified
// copy beside a source moved aside (`transfer::restore_left_aside`).
#[cfg(unix)]
#[tokio::test]
async fn a_kept_file_a_closed_move_review_left_aside_is_kept_at_its_name() {
    let mut world = world(ViewMode::Copies).await;
    world.apply().await;
    let note = format!("{HA_DIR}notes.txt");
    keep(&world, &[(&note, b"my notes")]).await;
    let aside = closed_mid_leftover_move(&world, &note);
    world.reopen().await;

    world.bump().await;
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert!(report.kept_missing.is_empty(), "{:#?}", report.kept_missing);
    assert!(!aside.exists(), "nothing stays hidden");
    assert_eq!(World::tree(&kept_folder(&world).join(HA_DIR)), ["notes.txt"]);
    assert_eq!(fs::read(kept_folder(&world).join(&note)).unwrap(), b"my notes");
}

#[tokio::test]
async fn switching_to_copies_unlinks_old_links_without_following_them() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let tree = World::tree(&world.view());
    let replaced = tree.iter().find(|path| path.starts_with("Darks/")).unwrap().clone();
    fs::remove_file(world.view().join(&replaced)).unwrap();
    fs::write(world.view().join(&replaced), b"a regular file where a link was").unwrap();
    let originals: Vec<String> =
        DARKS.iter().map(|dark| digest(&world.calibration_file(dark))).collect();
    world
        .sql(
            "UPDATE projects SET view_mode = 'copies' WHERE id = ?1",
            &[&world.project.to_string()],
        )
        .await;
    world.bump().await;

    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert_eq!(World::tree(&world.previous()), std::slice::from_ref(&replaced));
    assert_eq!(report.leftovers.len(), 1);
    assert_eq!(report.leftovers[0].reason, PreviousItemReason::UnverifiedLink);
    for (dark, before) in DARKS.iter().zip(originals) {
        assert_eq!(digest(&world.calibration_file(dark)), before, "no original changed");
    }
    assert!(fs::symlink_metadata(world.view().join(&replaced)).unwrap().is_file());
}

#[tokio::test]
async fn cancel_keeps_the_old_view() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let before = World::tree(&world.view());
    world.bump().await;
    let control = Recorder::default();
    control.cancel.store(true, Ordering::SeqCst);
    let preview = world.preview().await;
    let report = world.library.apply(&World::request(&preview), &control).await.unwrap();
    assert_eq!(report.outcome, Some(ApplyOutcome::Canceled));
    assert_eq!(World::tree(&world.view()), before);
    assert!(!world.building().exists() && !world.previous().exists());
    assert_eq!(world.apply().await.outcome, Some(ApplyOutcome::Applied));
}

#[tokio::test]
async fn one_operation_runs_per_project() {
    let world = world(ViewMode::Symlinks).await;
    let running = uuid::Uuid::new_v4();
    world
        .sql(
            "INSERT INTO project_operations (id, project_id, kind, state, reserved_at) \
             VALUES (?1, ?2, 'copy_to_output', 'active', ?3)",
            &[&running.to_string(), &world.project.to_string(), apply_support::AT],
        )
        .await;
    let preview = world.preview().await;
    assert!(preview.blockers.contains(&ApplyBlocker::OperationRunning {
        operation_id: running,
        kind: ProjectOperationKind::CopyToOutput
    }));
    let refused = world.library.apply(&World::request(&preview), &Unattended).await.unwrap_err();
    assert!(
        matches!(refused, LibraryError::InvalidInput(ref message) if message.contains(&running.to_string()))
    );
}

#[tokio::test]
async fn a_restart_after_the_old_view_moved_restores_it() {
    let mut world = world(ViewMode::Copies).await;
    world.apply().await;
    let before = World::tree(&world.view());
    world.bump().await;
    let report = interrupted_at(&world, ApplyPhase::OldMoved).await;
    assert!(!world.view().exists() && world.previous().exists());

    world.reopen().await;
    assert_eq!(World::tree(&world.view()), before);
    assert!(!world.previous().exists());
    let journal = world.journal(report.operation_id).await;
    assert_eq!(journal.outcome, Some(ApplyOutcome::Failed));
    assert_eq!(world.apply().await.outcome, Some(ApplyOutcome::Applied));
}

#[tokio::test]
async fn a_restart_after_a_move_the_journal_missed_restores_the_old_view() {
    let mut world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let before = World::tree(&world.view());
    world.bump().await;
    let report = interrupted_at(&world, ApplyPhase::BuildVerified).await;
    fs::rename(world.view(), world.previous()).unwrap();

    world.reopen().await;
    assert_eq!(World::tree(&world.view()), before);
    assert_eq!(world.journal(report.operation_id).await.outcome, Some(ApplyOutcome::Failed));
}

#[tokio::test]
async fn a_restart_after_the_install_finishes_the_apply() {
    let mut world = world(ViewMode::Copies).await;
    world.apply().await;
    world.bump().await;
    let report = interrupted_at(&world, ApplyPhase::NewInstalled).await;
    assert!(world.view().exists() && world.previous().exists());

    world.reopen().await;
    let journal = world.journal(report.operation_id).await;
    assert_eq!(journal.outcome, Some(ApplyOutcome::Applied));
    assert_eq!(journal.settled_from, Some(ApplyPhase::RetiringPrevious));
    assert!(!world.previous().exists(), "the verified old copies were retired");
    assert_eq!(World::tree(&world.view()).len(), 10, "4 lights, 4 flats, 2 darks");
}

#[tokio::test]
async fn a_failed_build_keeps_the_current_view_and_its_building_folder_for_retry() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let before = World::tree(&world.view());
    world.bump().await;
    let preview = world.preview().await;
    // The original changes after the sheet, before its snapshot.
    let ha = world.light(HA[0]);
    let original = fs::read(&ha).unwrap();
    let mut changed = original.clone();
    changed[100] ^= 1;
    let modified = fs::metadata(&ha).unwrap().modified().unwrap();
    fs::write(&ha, &changed).unwrap();
    fs::File::options().write(true).open(&ha).unwrap().set_modified(modified).unwrap();
    let report = world.library.apply(&World::request(&preview), &Unattended).await.unwrap();
    assert_eq!(report.outcome, Some(ApplyOutcome::Failed), "{report:#?}");
    assert_eq!(report.failures.len(), 1);
    assert_eq!(report.failures[0].reason.code, ReasonCode::SourceDrift);
    assert_eq!(World::tree(&world.view()), before, "the current View stays as it was");

    fs::write(&ha, &original).unwrap();
    fs::File::options().write(true).open(&ha).unwrap().set_modified(modified).unwrap();
    assert_eq!(world.apply().await.outcome, Some(ApplyOutcome::Applied));
}

/// PREP-AC-05: three inputs that become unreadable during the build are all
/// named in the Failed report, `View (building)/` is kept for Retry, and the
/// current View and the sources are as they were.
// chmod makes the originals unreadable; Windows files have no mode bits.
#[cfg(unix)]
#[tokio::test]
async fn three_inputs_unreadable_mid_build_are_all_named_and_the_build_is_kept() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let before = World::tree(&world.view());
    world.bump().await;
    let preview = world.preview().await;
    let blocked = vec![world.light(HA[0]), world.light(HA[1]), world.light(OIII[0])];
    let control = UnreadableMidBuild(blocked.clone());
    let report = world.library.apply(&World::request(&preview), &control).await.unwrap();
    for path in &blocked {
        set_mode(path, 0o644);
    }
    assert_eq!(report.outcome, Some(ApplyOutcome::Failed), "{report:#?}");
    assert_eq!(report.stop, Some(ApplyStop::EntryNotPlaced), "{report:#?}");
    assert_eq!(report.failures.len(), 3, "{report:#?}");
    assert!(world.building().exists(), "the build stays for Retry");
    assert_eq!(World::tree(&world.view()), before, "the current View stays as it was");

    assert_eq!(world.apply().await.outcome, Some(ApplyOutcome::Applied));
}

/// PREP-AC-05: when the snapshot of three originals fails, all three are
/// named and `View (building)/` still exists for Retry.
// chmod makes the originals unreadable; Windows files have no mode bits.
#[cfg(unix)]
#[tokio::test]
async fn three_originals_unreadable_at_the_snapshot_are_named_and_the_build_is_kept() {
    struct AtStart(Vec<PathBuf>);
    impl ApplyControl for AtStart {
        fn interrupted(&self, phase: ApplyPhase) -> bool {
            if phase == ApplyPhase::Reserved {
                for path in &self.0 {
                    set_mode(path, 0o000);
                }
            }
            false
        }
    }
    let world = world(ViewMode::Copies).await;
    let preview = world.preview().await;
    let blocked = vec![world.light(HA[0]), world.light(HA[1]), world.light(OIII[0])];
    let control = AtStart(blocked.clone());
    let report = world.library.apply(&World::request(&preview), &control).await.unwrap();
    for path in &blocked {
        set_mode(path, 0o644);
    }
    assert_eq!(report.outcome, Some(ApplyOutcome::Failed), "{report:#?}");
    assert_eq!(report.stop, Some(ApplyStop::OriginalsUnverified { count: 3 }), "{report:#?}");
    assert_eq!(report.failures.len(), 3, "{report:#?}");
    assert!(world.building().exists(), "the build stays for Retry");
    assert!(!world.view().exists());

    assert_eq!(world.apply().await.outcome, Some(ApplyOutcome::Applied));
}

/// PREP-FR-03, PREP-FR-20, PREP-AC-06, PREP-AC-39; J23 S11, SC7 and SC8
/// (D-W122, provisional D-W123): in a Copies View each held frame with a
/// recorded correction is an isolated patched copy whose cards carry the
/// corrected values and `PlateVault`'s FITS reader returns them; its present
/// aliases, its HIERARCH `TELESCOPE` among them, are overwritten in their
/// own units, an absent alias isn't added, and the original keeps its
/// bytes. The report reads "2 corrected values written to 2 patched copies"
/// and claims nothing about what a tool reads.
#[tokio::test]
async fn corrected_frames_reach_a_copies_view_as_isolated_patched_copies() {
    let world = corrected(ViewMode::Copies).await;
    let originals = [world.light(SEP24), world.light(SEP28)];
    let before: Vec<String> = originals.iter().map(|path| digest(path)).collect();

    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    let wire = serde_json::to_value(&report).unwrap();
    assert_eq!(wire["correctedValues"], json!(2), "24 Sep's Target, 28 Sep's rig: {wire:#}");
    assert_eq!(wire["patchedCopies"], json!(2), "{wire:#}");

    let sep24 = placed(&world, SEP24);
    assert_eq!(read_fits(&sep24).object.as_deref(), Some("NGC 7000"));
    assert_eq!(value(&sep24, "OBJECT").as_deref(), Some("'NGC 7000'"));
    assert_eq!(read_fits(&originals[0]).object, None, "the original still lacks OBJECT");

    let sep28 = placed(&world, SEP28);
    let read = read_fits(&sep28);
    assert_eq!(read.telescop.as_deref(), Some("RedCat 51"));
    assert_eq!(read.instrume.as_deref(), Some("ZWO ASI2600MM Pro"));
    assert_eq!(read.focal_length_mm, Some(250.0));
    assert_eq!(value(&sep28, "FOCAL").as_deref(), Some("250.0"), "Siril FOCAL is in mm");
    assert_eq!(value(&sep28, "FLENGTH").as_deref(), Some("0.25"), "Siril FLENGTH is in m");
    assert_eq!(value(&sep28, "DETECTOR").as_deref(), Some("'ZWO ASI2600MM Pro'"));
    assert_eq!(value(&sep28, "EXPOSURE").as_deref(), Some("300.0"), "uncorrected");
    assert_eq!(value(&sep28, "TARGET"), None, "an absent alias is never added");
    let hierarch = |path: &Path| -> Vec<String> {
        cards(path).into_iter().filter(|card| card.starts_with("HIERARCH")).collect()
    };
    assert_eq!(hierarch(&sep28), ["HIERARCH TELESCOPE = 'RedCat 51'"]);
    assert_eq!(hierarch(&sep24), Vec::<String>::new(), "no HIERARCH card is added");

    for ((copy, original), digested) in [&sep24, &sep28].into_iter().zip(&originals).zip(&before) {
        assert_eq!(&digest(original), digested, "the original keeps its bytes");
        let (copied, source) = (fs::read(copy).unwrap(), fs::read(original).unwrap());
        assert_ne!(copied, source, "{} carries the corrected cards", copy.display());
        assert_eq!(copied.len(), source.len());
        assert_eq!(copied[2880..], source[2880..], "only the header differs");
        assert!(fs::symlink_metadata(copy).unwrap().is_file(), "a patched copy is never a link");
        assert_eq!(hard_links(copy), 1, "never a hard link");
        assert_ne!(file_node(copy), file_node(original));
    }

    // Every other entry is a byte-for-byte copy of its original.
    let sources: BTreeSet<String> = [&world.captures, &world.calibration]
        .into_iter()
        .map(|location| location.path.to_path_buf().unwrap())
        .flat_map(|root| World::tree(&root).into_iter().map(move |file| digest(&root.join(file))))
        .collect();
    let tree = World::tree(&world.view());
    let patched: Vec<&String> =
        tree.iter().filter(|entry| !sources.contains(&digest(&world.view().join(entry)))).collect();
    assert_eq!(patched.len(), 2, "only the corrected frames are patched: {patched:#?}");
}

/// J23 S10 (PREP-FR-03): before Apply the sheet lists each corrected value
/// the new View's patched copies will carry, with its session, field,
/// header value and corrected value; Apply then reports exactly that list.
#[tokio::test]
async fn the_sheet_lists_the_corrected_values_apply_then_reports() {
    let world = corrected(ViewMode::Copies).await;
    let sheet = world.preview().await;
    let fields: Vec<(&str, Option<&str>, Option<&str>)> = sheet
        .corrected
        .iter()
        .map(|value| (value.field.as_str(), value.header.as_deref(), value.corrected.as_deref()))
        .collect();
    assert_eq!(
        fields,
        [("object", None, Some("NGC 7000")), ("equipment", None, Some("RedCat 51")),],
        "24 Sep's Target and 28 Sep's rig, each \"–\" at ingestion (J19 S10): {sheet:#?}"
    );
    assert!(sheet
        .corrected
        .iter()
        .all(|value| value.session_id.is_some() && value.night.is_some()));
    assert_ne!(sheet.corrected[0].session_id, sheet.corrected[1].session_id, "two sessions");

    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert_eq!(report.corrected, sheet.corrected, "the sheet and the report never disagree");
    assert_eq!(report.corrected_values, 2);
}

/// J23 S10: two frames of one held session corrected to different targets
/// list both values, never only the first frame's.
#[tokio::test]
async fn the_sheet_lists_each_distinct_corrected_value_of_a_session() {
    let world = catalogued(ViewMode::Copies).await;
    let (first, metadata, bytes) = sep24_frame();
    let second = first.replace("_001", "_002");
    let mut other = bytes.clone();
    *other.last_mut().unwrap() ^= 1;
    world
        .add_lights(&[(first.clone(), metadata.clone(), bytes), (second.clone(), metadata, other)])
        .await;
    world.correct(&first, &[("object", json!("NGC 7000"))]).await;
    world.correct(&second, &[("object", json!("M 31"))]).await;
    world.hold(&first).await;
    let sheet = world.preview().await;
    assert_eq!(sheet.blockers, [], "{sheet:#?}");
    let mut targets: Vec<Option<&str>> =
        sheet.corrected.iter().map(|value| value.corrected.as_deref()).collect();
    targets.sort_unstable();
    assert_eq!(targets, [Some("M 31"), Some("NGC 7000")], "{sheet:#?}");
    assert!(sheet.corrected.iter().all(|value| value.field == "object"));
}

/// PREP-FR-03 with PREP-FR-06: a further correction on a held session reaches
/// the View at the next Apply, whose fresh patched copy replaces the old one;
/// the sheet doesn't list the untouched old copy as changed, it leaves
/// `View (previous)/` as a copy `PlateVault` placed, and the original never
/// changes.
#[tokio::test]
async fn a_reapply_after_a_further_correction_replaces_the_patched_copy() {
    let world = corrected(ViewMode::Copies).await;
    let original = digest(&world.light(SEP24));
    assert_eq!(world.apply().await.outcome, Some(ApplyOutcome::Applied));
    assert_eq!(read_fits(&placed(&world, SEP24)).object.as_deref(), Some("NGC 7000"));

    world.correct(SEP24, &[("object", json!("North America Nebula"))]).await;
    // A tool opens the patched copy for writing, changes nothing but its
    // modification time and closes it, so the sheet reads its bytes. (A file
    // still open in View holds the swap on Windows: PREP-FR-18's wait.)
    let touched = fs::File::options().write(true).open(placed(&world, SEP24)).unwrap();
    touched.set_modified(std::time::SystemTime::now()).unwrap();
    drop(touched);
    let sheet = world.preview().await;
    assert_eq!(sheet.changed_copies, Vec::<NativePath>::new(), "{sheet:#?}");
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert!(report.leftovers.is_empty(), "the old patched copy was retired: {report:#?}");
    assert!(!world.previous().exists());
    assert_eq!(read_fits(&placed(&world, SEP24)).object.as_deref(), Some("North America Nebula"));
    assert_eq!(read_fits(&placed(&world, SEP28)).telescop.as_deref(), Some("RedCat 51"));
    assert_eq!(digest(&world.light(SEP24)), original);
    assert_eq!(read_fits(&world.light(SEP24)).object, None);
}

/// PREP-FR-09: Cancel keeps the old View with its patched copy, and the
/// canceled build's patched copies are cleared as its own.
#[tokio::test]
async fn cancel_keeps_the_old_patched_view_and_clears_the_new_patched_copies() {
    let world = corrected(ViewMode::Copies).await;
    world.apply().await;
    let kept = digest(&placed(&world, SEP24));
    world.correct(SEP24, &[("object", json!("North America Nebula"))]).await;
    let preview = world.preview().await;
    let control = CancelAfterBuild::default();
    let report = world.library.apply(&World::request(&preview), &control).await.unwrap();
    assert_eq!(report.outcome, Some(ApplyOutcome::Canceled), "{report:#?}");
    assert!(!world.building().exists(), "{:#?}", World::tree(&world.building()));
    assert_eq!(digest(&placed(&world, SEP24)), kept);
    assert_eq!(read_fits(&placed(&world, SEP24)).object.as_deref(), Some("NGC 7000"));
}

/// PREP-AC-05 and the partial copies an interruption leaves: an Apply
/// stopped after its build leaves its FITS and XISF patched copies in
/// `View (building)/`, and one killed mid-write a partial copy and the file
/// `xisf-header` writes beside one; the restart settles it Failed and the
/// next Apply clears them all as its own and succeeds.
#[tokio::test]
async fn the_next_apply_clears_what_an_interrupted_build_left() {
    let mut world = catalogued(ViewMode::Copies).await;
    let metadata = meta("LIGHT", Some("Ha"), 300.0, 100.0, "2026-10-12");
    world.add_lights(&[sep24_frame(), (XISF.to_owned(), metadata, xisf_light(true))]).await;
    world.correct(SEP24, &[("object", json!("NGC 7000"))]).await;
    world.correct(XISF, &[("object", json!("NGC 7000"))]).await;
    world.hold(HA[0]).await;
    let report = interrupted_at(&world, ApplyPhase::BuildVerified).await;
    let built = World::tree(&world.building());
    let xisf = built.iter().find(|path| path.ends_with("J23_Light_001.xisf")).unwrap();
    let night = world.building().join(xisf).parent().unwrap().to_path_buf();
    let partial = format!(".pv-{}-99-a1b2c3.partial", report.operation_id.simple());
    fs::write(night.join(&partial), b"SIMPLE  =                    T half a copy").unwrap();
    fs::write(night.join(format!(".{partial}.tmp-4242")), b"XISF0100 half an edit").unwrap();
    world.reopen().await;
    assert_eq!(world.journal(report.operation_id).await.outcome, Some(ApplyOutcome::Failed));
    assert!(world.building().exists(), "the failed build stays for Retry");

    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert!(!world.building().exists());
    assert_eq!(read_fits(&placed(&world, SEP24)).object.as_deref(), Some("NGC 7000"));
    let read = metadata_xisf::XisfExtractor.extract(&placed(&world, XISF)).unwrap().unwrap();
    assert_eq!(read.object.as_deref(), Some("NGC 7000"));
}

/// zx3l2: where the volume has no no-replace rename a partial copy is
/// installed as a verified copy under its entry's name, so an interruption
/// before the partial is unlinked leaves it moved aside under a hidden
/// name beside the copy ([`closed_before_the_source_unlink`]). Beside a
/// patched copy it matches no snapshot nor planned path, yet the copy holds
/// its bytes and time: the next Apply removes it as its own, and
/// `View (building)/` goes.
// Windows always installs by MoveFileExW rename, so it never leaves a
// partial aside (`transfer::remove_aside_of_copy`).
#[cfg(unix)]
#[tokio::test]
async fn the_next_apply_clears_a_partial_an_interrupted_copy_left_aside() {
    let mut world = catalogued(ViewMode::Copies).await;
    let metadata = meta("LIGHT", Some("Ha"), 300.0, 100.0, "2026-10-12");
    world.add_lights(&[sep24_frame(), (XISF.to_owned(), metadata, xisf_light(true))]).await;
    world.correct(SEP24, &[("object", json!("NGC 7000"))]).await;
    world.correct(XISF, &[("object", json!("NGC 7000"))]).await;
    world.hold(HA[0]).await;
    let report = interrupted_at(&world, ApplyPhase::BuildVerified).await;
    let built = World::tree(&world.building());
    let xisf = built.iter().find(|path| path.ends_with("J23_Light_001.xisf")).unwrap();
    let copy = world.building().join(xisf);
    let partial = format!(".pv-{}-1-a1b2c3.partial", report.operation_id.simple());
    let aside = closed_before_the_source_unlink(&copy.with_file_name(partial), &copy);
    world.reopen().await;
    assert_eq!(world.journal(report.operation_id).await.outcome, Some(ApplyOutcome::Failed));

    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert!(!aside.exists() && !world.building().exists());
    let read = metadata_xisf::XisfExtractor.extract(&placed(&world, XISF)).unwrap().unwrap();
    assert_eq!(read.object.as_deref(), Some("NGC 7000"));
}

/// PREP-AC-11 (owner ruling 2026-12-18): Apply reads the profile the Project
/// names, and none refuses a Symlinks View, whatever input behaviour it
/// records. The mode stays Symlinks.
#[tokio::test]
async fn a_symlinks_apply_takes_a_profile_whose_input_behaviour_is_unknown() {
    let world = world(ViewMode::Symlinks).await;
    let unknown = generic_profile(CapabilityEvidence::default());
    let profile = world.catalog().create_profile(&unknown).await.unwrap();
    world
        .sql(
            "UPDATE projects SET profile_id = ?2 WHERE id = ?1",
            &[&world.project.to_string(), &profile.id.to_string()],
        )
        .await;

    assert_eq!(world.preview().await.blockers, []);
    assert_eq!(world.apply().await.outcome, Some(ApplyOutcome::Applied));
    assert_eq!(world.preview().await.mode, ViewMode::Symlinks, "the mode never changes");
}

/// D-W123 owner decisions and the FITS limits: a corrected value no patched
/// copy can carry refuses Apply before anything is built, so the source
/// value never reaches the tool. Recording such a value is refused too, so
/// these were recorded below that check. An image in an extension refuses
/// even where the primary header holds the keyword, and a HIERARCH alias
/// in a spelling the header crate can't address refuses rather than keep
/// the old value. The sheet names each frame and field; Apply's coded
/// error names the session, one frame and its field, in no English.
#[tokio::test]
async fn a_correction_no_patched_copy_can_carry_refuses_apply_before_building() {
    let world = catalogued(ViewMode::Copies).await;
    let long = "NGC 7000 ".repeat(8);
    let hierarch = frame("Hierarch", true, &["HIERARCH Telescope = 'RedCat 51'"]);
    let ascii = frame("Ascii", true, &[]);
    let too_long = frame("Long", true, &[]);
    let extension = frame("Extension", false, &["OBJECT  = 'M 31'"]);
    let closed = apply_support::xisf_frame(None, &[9_u8; 16], None);
    let cases: [(&str, Vec<u8>, &str, &str, &str); 5] = [
        ("2026-10-12/J23_Ascii.fits", ascii, "object", "Hα NGC 7000", "not_printable_ascii"),
        ("2026-10-12/J23_Long.fits", too_long, "object", &long, "too_long"),
        ("2026-10-12/J23_Extension.fits", extension, "object", "NGC 7000", "image_in_extension"),
        ("2026-10-12/J23_Hierarch.fits", hierarch, "telescope", "Samyang 135", "hierarch_alias"),
        ("2026-10-12/J23_Closed.xisf", closed, "object", "NGC 7000", "xisf_layout"),
    ];
    let frames: Vec<(String, CaptureMetadata, Vec<u8>)> = cases
        .iter()
        .map(|(relative, bytes, _, _, _)| {
            let metadata = meta("LIGHT", Some("Ha"), 300.0, 100.0, "2026-10-12");
            ((*relative).to_owned(), metadata, bytes.clone())
        })
        .collect();
    world.add_lights(&frames).await;
    for (relative, _, field, value, _) in &cases {
        world.correct(relative, &[(*field, json!(value))]).await;
    }
    let session = world.hold(HA[0]).await;
    let path = |relative: &str| serde_json::to_value(NativePath::from_path(&world.light(relative)));

    let preview = world.preview().await;
    let mut named = undeliverable(&preview);
    named.sort_by_key(|(path, _, _)| path.to_string());
    let mut expected: Vec<(Value, Value, Value)> = cases
        .iter()
        .map(|(relative, _, field, _, refusal)| {
            (path(relative).unwrap(), json!(field), json!(refusal))
        })
        .collect();
    expected.sort_by_key(|(path, _, _)| path.to_string());
    assert_eq!(named, expected, "{:#?}", preview.blockers);

    let refused = world.library.apply(&World::request(&preview), &Unattended).await.unwrap_err();
    assert_eq!(refused.code().as_str(), "correction_unpatchable", "{refused}");
    let response = serde_json::to_value(refused.response(None, None)).unwrap();
    assert_eq!(response["identity"], json!(session), "{response:#}");
    assert!(
        expected.iter().any(|(path, field, refusal)| response["scope"] == *path
            && response["correction"]["field"] == *field
            && response["correction"]["refusal"] == *refusal),
        "{response:#}"
    );
    assert!(!response.to_string().contains("can't"), "no English crosses IPC: {response}");
    nothing_built(&world);
}

/// Owner decisions (D-W123, LIB-FR-20): a correction no patched copy can
/// deliver, a value FITS can't hold or a field no header keyword carries,
/// is refused where it is recorded, at the preview and again at the
/// confirm, with a coded error naming the frame and field, and nothing is
/// recorded. The framing label is no header correction and is taken.
#[tokio::test]
async fn recording_a_correction_no_patched_copy_can_deliver_is_refused() {
    let world = catalogued(ViewMode::Copies).await;
    let asset = world.asset_at(&world.captures, HA[0]).await;
    let correction = |field: &str, value: Value| {
        [CorrectionInput { asset_id: asset.id, field: field.into(), value }]
    };
    for (field, value, refusal) in [
        ("object", json!("Hα"), "not_printable_ascii"),
        ("dateObs", json!("2026-10-12T20:00:00"), "no_keyword"),
        ("readoutMode", json!("High Gain"), "no_keyword"),
    ] {
        let refused = json!({ "field": field, "refusal": refusal });
        let found = refused_at_entry(&world, &expected(&asset), &correction(field, value)).await;
        assert_eq!(found, [refused.clone(), refused]);
    }
    assert_eq!(world.asset_at(&world.captures, HA[0]).await, asset, "nothing was recorded");
    let framing = correction(platevault_core::FRAMING_LABEL_FIELD, json!("Ha 2"));
    assert!(world.library.preview_correction(&expected(&asset), &framing).await.is_ok());
}

/// Owner decision 2026-10-19: clearing a value the frame's header holds
/// is refused where it is recorded, at the preview and again at the
/// confirm, as no header card holds an empty value, and nothing is
/// recorded. Clearing a field the header lacks undoes an earlier
/// correction and is taken.
#[tokio::test]
async fn clearing_a_value_the_header_holds_is_refused_and_undoing_a_correction_is_taken() {
    let world = catalogued(ViewMode::Copies).await;
    world.correct(HA[0], &[("object", json!("NGC 7000"))]).await;
    let asset = world.asset_at(&world.captures, HA[0]).await;
    assert_eq!(asset.observed.filter.as_deref(), Some("Ha"));
    assert_eq!(asset.observed.object, None);
    let cleared = |field: &str| {
        [CorrectionInput { asset_id: asset.id, field: field.into(), value: Value::Null }]
    };

    let refused = json!({ "field": "filter", "refusal": "no_value" });
    let found = refused_at_entry(&world, &expected(&asset), &cleared("filter")).await;
    assert_eq!(found, [refused.clone(), refused]);
    assert_eq!(world.asset_at(&world.captures, HA[0]).await, asset, "nothing was recorded");

    let preview =
        world.library.preview_correction(&expected(&asset), &cleared("object")).await.unwrap();
    world.library.confirm_correction(preview.id, &expected(&asset)).await.unwrap();
    let undone = world.asset_at(&world.captures, HA[0]).await;
    assert_eq!(undone.effective.object, None, "the correction is undone");
}

/// A HIERARCH alias leaves its value less room than a card on its own:
/// beside `HIERARCH TELESCOPE` a telescope value fits 57 characters, as
/// the FITS patcher works it out. A 60-character one is refused where it
/// is recorded, at the preview and again at the confirm, rather than at
/// Apply; on a frame without the alias it is taken.
#[tokio::test]
async fn a_value_longer_than_its_hierarch_alias_holds_is_refused_where_it_is_recorded() {
    let world = catalogued(ViewMode::Copies).await;
    let relative = "2026-10-12/J23_Hierarch_Light_001.fits";
    let alias = "HIERARCH TELESCOPE = 'Samyang 135'";
    let metadata = meta("LIGHT", Some("Ha"), 300.0, 100.0, "2026-10-12");
    world.add_lights(&[(relative.to_owned(), metadata, frame(relative, true, &[alias]))]).await;
    let rig = "William Optics RedCat 51 WIFD 250 mm f/4.9 with 0.8x reducer";
    assert_eq!(rig.len(), 60);
    let telescope = |asset: &Asset| {
        [CorrectionInput { asset_id: asset.id, field: "telescope".into(), value: json!(rig) }]
    };

    let aliased = world.asset_at(&world.captures, relative).await;
    let refused = json!({ "field": "telescope", "refusal": "too_long" });
    let found = refused_at_entry(&world, &expected(&aliased), &telescope(&aliased)).await;
    assert_eq!(found, [refused.clone(), refused]);

    let plain = world.asset_at(&world.captures, HA[0]).await;
    assert!(world.library.preview_correction(&expected(&plain), &telescope(&plain)).await.is_ok());
}

/// A correction is reverted by entering the header's own value, which is
/// taken at the preview and the confirm even where that value breaks an
/// entry rule: here the UTF-8 OBJECT an XISF header holds, which FITS
/// can't. The frame reads its header value again.
#[tokio::test]
async fn reverting_to_the_header_value_is_taken_where_the_value_breaks_an_entry_rule() {
    let world = catalogued(ViewMode::Copies).await;
    let relative = "2026-10-12/J23_Coeur_Light_001.xisf";
    let coeur = "Cœur NGC 7000";
    let body = format!("<FITSKeyword name=\"OBJECT\" value=\"'{coeur}'\" comment=\"\"/>");
    let bytes = apply_support::xisf_frame(Some(body.as_str()), &[9_u8; 16], None);
    let metadata = CaptureMetadata {
        object: Some(coeur.into()),
        ..meta("LIGHT", Some("Ha"), 300.0, 100.0, "2026-10-12")
    };
    world.add_lights(&[(relative.to_owned(), metadata, bytes)]).await;
    world.correct(relative, &[("object", json!("NGC 7000"))]).await;
    let corrected = world.asset_at(&world.captures, relative).await;
    assert_eq!(corrected.effective.object.as_deref(), Some("NGC 7000"));

    let object = |value: &str| {
        [CorrectionInput { asset_id: corrected.id, field: "object".into(), value: json!(value) }]
    };
    let refused = json!({ "field": "object", "refusal": "not_printable_ascii" });
    let found = refused_at_entry(&world, &expected(&corrected), &object("Cœur")).await;
    assert_eq!(found, [refused.clone(), refused], "another UTF-8 value is refused");

    let preview =
        world.library.preview_correction(&expected(&corrected), &object(coeur)).await.unwrap();
    world.library.confirm_correction(preview.id, &expected(&corrected)).await.unwrap();
    let reverted = world.asset_at(&world.captures, relative).await;
    assert_eq!(reverted.effective.object.as_deref(), Some(coeur), "the correction is reverted");
    assert_eq!(reverted.effective, reverted.observed);
}

/// The corrected frames are loaded as one batch for preview and confirm, and
/// a successful in-process preview lets confirm reuse its header findings.
#[tokio::test]
async fn correction_entry_checks_batch_frames_and_reuse_preview_header_results() {
    let world = catalogued(ViewMode::Copies).await;
    let first = world.asset_at(&world.captures, HA[0]).await;
    let second = world.asset_at(&world.captures, HA[1]).await;
    let expected = [expected(&first)[0].clone(), expected(&second)[0].clone()];
    let corrections = [
        CorrectionInput { asset_id: first.id, field: "object".into(), value: json!("NGC 7000") },
        CorrectionInput { asset_id: second.id, field: "object".into(), value: json!("M 31") },
    ];
    let preview = world.library.preview_correction(&expected, &corrections).await.unwrap();
    world.library.confirm_correction(preview.id, &expected).await.unwrap();
}

#[tokio::test]
async fn a_correction_of_a_frame_the_expectations_do_not_name_is_invalid_input() {
    let world = catalogued(ViewMode::Copies).await;
    let (named, other) = (
        world.asset_at(&world.captures, HA[0]).await,
        world.asset_at(&world.captures, HA[1]).await,
    );
    assert_eq!(other.observed.filter.as_deref(), Some("Ha"));
    for asset_id in [other.id, uuid::Uuid::new_v4()] {
        let cleared = [CorrectionInput { asset_id, field: "filter".into(), value: Value::Null }];
        let refused =
            world.library.preview_correction(&expected(&named), &cleared).await.unwrap_err();
        assert_eq!(refused.code().as_str(), "invalid_input", "{refused}");
    }
    assert_eq!(world.asset_at(&world.captures, HA[1]).await, other, "nothing was recorded");
}

/// A card's comment never refuses a value that fits a card on its own:
/// NINA's `OBJECT` comment leaves 35 characters, and "Heart and Soul
/// Nebulae (IC 1805 / IC 1848)" reaches the patched copy in one card, its
/// comment cut to the room left.
#[tokio::test]
async fn a_value_longer_than_the_room_a_card_comment_leaves_reaches_the_copy() {
    let world = catalogued(ViewMode::Copies).await;
    let relative = "2026-10-12/J23_NINA_Light_001.fits";
    let nina = "OBJECT  = 'IC 1805'            / Name of the object of interest";
    let metadata = CaptureMetadata {
        object: Some("IC 1805".into()),
        ..meta("LIGHT", Some("Ha"), 300.0, 100.0, "2026-10-12")
    };
    world.add_lights(&[(relative.to_owned(), metadata, frame(relative, true, &[nina]))]).await;
    let heart = "Heart and Soul Nebulae (IC 1805 / IC 1848)";
    world.correct(relative, &[("object", json!(heart))]).await;
    world.hold(HA[0]).await;

    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    let copy = placed(&world, relative);
    assert_eq!(read_fits(&copy).object.as_deref(), Some(heart));
    let object: Vec<String> =
        cards(&copy).into_iter().filter(|card| card.starts_with("OBJECT")).collect();
    assert_eq!(object, [format!("OBJECT  = '{heart}' / Name of the object of")]);
    assert!(!cards(&copy).iter().any(|card| card.starts_with("CONTINUE")));
}

/// Owner decision (D-W123): a corrected XISF frame is patched too, an
/// Image with a Thumbnail among them. Its copy is a byte copy of the
/// original whose header keywords carry the corrected value, read back by
/// `PlateVault`'s XISF reader, with both data blocks unchanged; its entry
/// is a Copy that records the digest it was proven to hold, and the
/// original keeps its bytes.
#[tokio::test]
async fn a_corrected_xisf_frame_reaches_the_view_as_a_patched_copy() {
    let world = catalogued(ViewMode::Copies).await;
    let metadata = meta("LIGHT", Some("Ha"), 300.0, 100.0, "2026-10-12");
    world.add_lights(&[(XISF.to_owned(), metadata, xisf_light(true))]).await;
    world.correct(XISF, &[("object", json!("NGC 7000"))]).await;
    world.hold(HA[0]).await;
    let original = digest(&world.light(XISF));

    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert_eq!((report.corrected_values, report.patched_copies), (1, 1));
    let copy = placed(&world, XISF);
    let read = metadata_xisf::XisfExtractor.extract(&copy).unwrap().unwrap();
    assert_eq!(read.object.as_deref(), Some("NGC 7000"));
    assert_eq!(read.filter.as_deref(), Some("Ha"));
    let blocks: Vec<u8> = [[9_u8; 16].as_slice(), &[5_u8; 4]].concat();
    assert!(fs::read(&copy).unwrap().ends_with(&blocks), "both data blocks are unchanged");
    assert_eq!(digest(&world.light(XISF)), original, "the original keeps its bytes");
    let read = metadata_xisf::XisfExtractor.extract(&world.light(XISF)).unwrap().unwrap();
    assert_eq!(read.object, None);

    let installed = world.catalog().apply_inputs(world.project).await.unwrap().installed.unwrap();
    let entry = installed.entries.iter().find(|entry| !entry.header_patch.is_empty()).unwrap();
    assert_eq!(entry.placement, EntryPlacement::Copy, "a patched copy is never a clone");
    assert_eq!(entry.patched_sha256.as_deref(), Some(digest(&copy).as_str()));
}

/// PREP-FR-04 with PREP-FR-03: a Symlinks View holds symlinks beside the
/// isolated patched copies of its corrected frames, never dropping a
/// correction; the sheet's footprint counts those copies' bytes, and a
/// re-Apply after a further correction replaces the copy and retires the
/// old one as `PlateVault`'s own.
#[tokio::test]
async fn a_symlinks_view_holds_patched_copies_of_its_corrected_frames() {
    let world = corrected(ViewMode::Symlinks).await;
    let preview = world.preview().await;
    let copies =
        preview.entries.iter().filter(|entry| entry.placement == EntryPlacement::Copy).count();
    assert_eq!(copies, 2, "{:#?}", preview.entries);
    let corrected_bytes: u64 = [SEP24, SEP28]
        .iter()
        .map(|relative| fs::metadata(world.light(relative)).unwrap().len())
        .sum();
    assert_eq!(
        preview.footprint,
        ViewFootprint {
            frames: 2,
            bytes: corrected_bytes,
            cloned: 0,
            linked: u64::try_from(preview.entries.len() - 2).unwrap()
        },
        "the footprint counts the patched copies, never as clones"
    );

    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert_eq!(report.patched_copies, 2);
    assert_eq!(report.footprint, preview.footprint);
    let (sep24, sep28) = (placed(&world, SEP24), placed(&world, SEP28));
    for copy in [&sep24, &sep28] {
        assert!(fs::symlink_metadata(copy).unwrap().is_file(), "{} is a copy", copy.display());
    }
    assert_eq!(read_fits(&sep24).object.as_deref(), Some("NGC 7000"));
    assert_eq!(read_fits(&sep28).telescop.as_deref(), Some("RedCat 51"));
    let links = World::tree(&world.view())
        .into_iter()
        .filter(|entry| !entry.ends_with("J23_24Sep_Light_001.fits"))
        .filter(|entry| !entry.ends_with("J23_28Sep_Light_001.fits"))
        .map(|entry| fs::symlink_metadata(world.view().join(entry)).unwrap())
        .collect::<Vec<_>>();
    assert!(!links.is_empty() && links.iter().all(|link| link.file_type().is_symlink()));

    world.correct(SEP24, &[("object", json!("North America Nebula"))]).await;
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert!(report.leftovers.is_empty(), "the old patched copy was retired: {report:#?}");
    let read = read_fits(&placed(&world, SEP24));
    assert_eq!(read.object.as_deref(), Some("North America Nebula"));
}

/// A corrected input neither FITS nor XISF can't be patched, and PREP-FR-03
/// forbids letting the source value reach the tool: Apply refuses before
/// building, with its own code naming the input.
#[tokio::test]
async fn a_corrected_input_neither_fits_nor_xisf_refuses_apply_naming_it() {
    let world = catalogued(ViewMode::Copies).await;
    let raw = "2026-10-12/J23_Light_001.cr2";
    let metadata = meta("LIGHT", Some("Ha"), 300.0, 100.0, "2026-10-12");
    world.add_lights(&[(raw.to_owned(), metadata, b"II*\0 J23 raw light".to_vec())]).await;
    world.correct(raw, &[("object", json!("NGC 7000"))]).await;
    let session = world.hold(HA[0]).await;
    let input = serde_json::to_value(NativePath::from_path(&world.light(raw))).unwrap();

    let preview = world.preview().await;
    let named = undeliverable(&preview);
    assert_eq!(named, [(input.clone(), json!("object"), json!("unsupported_format"))]);
    let refused = world.library.apply(&World::request(&preview), &Unattended).await.unwrap_err();
    assert_eq!(refused.code().as_str(), "correction_format_unpatchable", "{refused}");
    let response = serde_json::to_value(refused.response(None, None)).unwrap();
    assert_eq!(response["identity"], json!(session), "{response:#}");
    assert_eq!(response["scope"], input);
    assert_eq!(
        response["correction"],
        json!({ "field": "object", "refusal": "unsupported_format" })
    );
    nothing_built(&world);
}

/// PREP-FR-04, PREP-AC-25: with the originals and the Project folder on one
/// APFS volume, every Copies entry is a clone, and the sheet says so before
/// the build makes them.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn copies_on_one_clone_capable_volume_are_cloned_in_the_sheet_and_the_report() {
    let world = world(ViewMode::Copies).await;
    let preview = world.preview().await;
    assert_ne!(preview.entries.len(), 0);
    assert!(
        preview.entries.iter().all(|entry| entry.placement == EntryPlacement::Clone),
        "{:#?}",
        preview.entries
    );
    let frames = u64::try_from(preview.entries.len()).unwrap();
    let bytes = preview.entries.iter().map(|entry| entry.size_bytes).sum();
    assert_eq!(
        preview.footprint,
        ViewFootprint { frames, bytes, cloned: frames, linked: 0 },
        "(cloned)"
    );
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert_eq!(report.footprint, preview.footprint, "the build cloned what the sheet said");
    let installed = world.catalog().apply_inputs(world.project).await.unwrap().installed.unwrap();
    assert!(installed.entries.iter().all(|entry| entry.placement == EntryPlacement::Clone));
}

/// CT3: an original whose folder can't be searched and a processing
/// location that is gone are blockers that name the path, never the OS
/// error text.
// chmod makes the night folder unsearchable; Windows files have no mode bits.
#[cfg(unix)]
#[tokio::test]
async fn no_blocker_carries_os_error_text() {
    let world = world(ViewMode::Copies).await;
    let night = world.light(HA[0]).parent().unwrap().to_path_buf();
    let gone = world.temp.path().join("SENTINEL-gone/Processing");
    process_in(&world, &gone).await;
    set_mode(&night, 0o000);
    let preview = world.preview().await;
    set_mode(&night, 0o755);
    let tags: Vec<Value> = preview
        .blockers
        .iter()
        .map(|blocker| serde_json::to_value(blocker).unwrap()["blocker"].clone())
        .collect();
    assert!(tags.contains(&json!("original_changed")), "{:#?}", preview.blockers);
    assert!(tags.contains(&json!("processing_location_unavailable")), "{:#?}", preview.blockers);
    assert_no_os_text(&preview.blockers, Path::new("/SENTINEL-unused"));
}

/// CT3: an original that can't be read when Apply snapshots it is a named
/// failure, and a swap the OS refuses ends Failed; each reports its stop
/// code, and neither the report's failures nor anything else in it carry
/// the OS text or the absolute Project folder (the sentinel) it named.
// chmod makes the original unreadable and the Project folder read-only;
// Windows files have no mode bits.
#[cfg(unix)]
#[tokio::test]
async fn an_apply_the_os_refuses_reports_no_os_text() {
    let world = world(ViewMode::Symlinks).await;
    let sentinel = world.temp.path().join("SENTINEL-9f3c/Processing");
    fs::create_dir_all(&sentinel).unwrap();
    let sentinel = fs::canonicalize(sentinel).unwrap();
    process_in(&world, &sentinel).await;
    let folder = sentinel.join(apply_support::PROJECT);

    let original = world.light(HA[0]);
    let preview = world.preview().await;
    assert!(preview.blockers.is_empty(), "{:#?}", preview.blockers);
    let unread = world
        .library
        .apply(&World::request(&preview), &UnreadableAtStart(original.clone()))
        .await
        .unwrap();
    set_mode(&original, 0o644);
    assert_eq!(unread.outcome, Some(ApplyOutcome::Failed), "{unread:#?}");
    assert!(!unread.failures.is_empty(), "{unread:#?}");
    let count = u64::try_from(unread.failures.len()).unwrap();
    assert_eq!(unread.stop, Some(ApplyStop::OriginalsUnverified { count }), "{unread:#?}");
    assert_no_os_text(&unread, &folder);

    let first = world.apply().await;
    assert_eq!(first.outcome, Some(ApplyOutcome::Applied), "{first:#?}");
    let preview = world.preview().await;
    let control = ReadOnlyAtSwap(folder.clone());
    let refused = world.library.apply(&World::request(&preview), &control).await;
    set_mode(&folder, 0o755);
    let refused = refused.unwrap();
    assert_eq!(refused.outcome, Some(ApplyOutcome::Failed), "{refused:#?}");
    assert_eq!(refused.stop, Some(ApplyStop::AsideFailed), "{refused:#?}");
    assert_no_os_text(&refused, &folder);
}

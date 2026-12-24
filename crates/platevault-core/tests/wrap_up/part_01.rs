// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

/// STO-FR-01/04, RES-FR-06: Clean up offers the View's copies ticked and
/// nothing of `Output/` or `Processing/`; only the confirmed row goes, to
/// the OS Trash after its original re-verifies, and everything else stays.
#[tokio::test]
async fn clean_up_retires_only_the_reviewed_rows_and_never_output() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let output = write(&world, "Output/NGC7000_final.xisf");
    let processing = write(&world, "Processing/WBPP/master/masterLight_Ha.xisf");
    let trash = bin(&world);

    let review = world
        .library
        .clean_up_review(world.project, cleanup_support::review_trash())
        .await
        .unwrap();
    assert!(review.entries.len() > 1, "{review:#?}");
    assert!(review.entries.iter().all(|entry| entry.preselected), "Copies are ticked");
    assert!(review.entries.iter().all(|entry| entry.path.display().starts_with("View")));
    let request = |selected: Vec<NativePath>| CleanUpRequest {
        project_id: world.project,
        desired_revision: review.desired_revision,
        generation: review.generation,
        digest: review.digest.clone(),
        selected,
    };
    let stray = request(vec![NativePath::from_path(Path::new("Output/NGC7000_final.xisf"))]);
    let refused = world.library.clean_up(&stray, trash.dyn_trash()).await.unwrap_err();
    assert_eq!(kind(&refused), "invalid_input", "{refused}");

    let chosen = review.entries[0].path.clone();
    let report =
        world.library.clean_up(&request(vec![chosen.clone()]), trash.dyn_trash()).await.unwrap();
    assert_eq!(report.results.len(), 1, "{report:#?}");
    assert_eq!(report.results[0].outcome, CleanUpOutcome::Trashed);
    assert_eq!(
        (report.record.step, report.record.outcome),
        (WrapUpStep::CleanUp, WrapUpOutcome::Finished)
    );
    assert!(!report.view_removed);
    assert_eq!(trash.moved(), [world.folder().join(chosen.to_path_buf().unwrap())]);
    for entry in &review.entries[1..] {
        assert!(
            world.folder().join(entry.path.to_path_buf().unwrap()).exists(),
            "unticked rows stay"
        );
    }
    assert!(output.exists() && processing.exists(), "Output/ and Processing/ are never touched");
    assert!(world.light(HA[0]).exists(), "originals are never Clean up's");
    let status = world.library.wrap_up_status(world.project).await.unwrap();
    assert_eq!(status.current, Some(WrapUpStep::Trash));
}
/// STO-FR-02: each Clean up row names the other open Projects that still
/// reference its original, by name, and the retained original the catalogue
/// records for it. A referenced copy is not preselected; a leftover, which
/// has no retained original on record, says so and never claims one.
#[tokio::test]
async fn clean_up_rows_name_other_project_references_and_retained_original_evidence() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let ha = world.session_of(&world.captures, HA[0]).await.id;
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
    // A file the user left unticked at the next Apply becomes a leftover.
    fs::write(world.view().join("notes.txt"), b"my notes").unwrap();
    world.bump().await;
    let preview = world.preview().await;
    world.library.apply(&World::request(&preview), &Unattended).await.unwrap();

    let review = world
        .library
        .clean_up_review(world.project, cleanup_support::review_trash())
        .await
        .unwrap();
    // Light names repeat across nights, so a row is found by its original.
    let row = |light: &str| {
        let found = review.entries.iter().find(|entry| match &entry.retained_original {
            RetainedOriginal::OnRecord { path, .. } => {
                world.light(light).ends_with(path.to_path_buf().unwrap())
            }
            RetainedOriginal::PlacedFrom { .. } | RetainedOriginal::Missing => false,
        });
        found.unwrap_or_else(|| panic!("{light} is no row: {review:#?}")).clone()
    };
    let held = row(HA[0]);
    assert_eq!(
        held.other_projects,
        [CleanUpReference { project_id: other.id, name: "Sadr region".into() }],
        "{review:#?}"
    );
    assert!(!held.preselected, "a copy another Project references is not ticked");
    let RetainedOriginal::OnRecord { path, sha256, size_bytes, .. } = &held.retained_original
    else {
        panic!("the HA copy's original is on record: {held:#?}");
    };
    assert!(matches!(held.kind, CleanUpEntryKind::Placed { .. }), "{held:#?}");
    assert!(world.light(HA[0]).ends_with(path.to_path_buf().unwrap()), "{path:?}");
    assert_eq!(*sha256, digest(&world.light(HA[0])));
    assert_eq!(*size_bytes, fs::metadata(world.light(HA[0])).unwrap().len());

    let free = row(OIII[0]);
    assert!(free.other_projects.is_empty(), "{free:#?}");
    assert!(free.preselected, "an unreferenced copy stays ticked");
    assert!(matches!(free.retained_original, RetainedOriginal::OnRecord { .. }), "{free:#?}");

    let leftover = review
        .entries
        .iter()
        .find(|entry| matches!(entry.kind, CleanUpEntryKind::Leftover { .. }))
        .unwrap_or_else(|| panic!("the unticked note is a leftover: {review:#?}"));
    assert_eq!(leftover.retained_original, RetainedOriginal::Missing, "{leftover:#?}");
    assert!(leftover.other_projects.is_empty() && !leftover.preselected);

    // The size shown is what the leftover holds now, not what Apply saw.
    let note = world.previous().join("notes.txt");
    fs::OpenOptions::new().append(true).open(&note).unwrap().write_all(b" and more").unwrap();
    let review = world
        .library
        .clean_up_review(world.project, cleanup_support::review_trash())
        .await
        .unwrap();
    let leftover = review
        .entries
        .iter()
        .find(|entry| matches!(entry.kind, CleanUpEntryKind::Leftover { .. }))
        .unwrap();
    assert_eq!(leftover.size_bytes, fs::metadata(&note).unwrap().len(), "{leftover:#?}");
    assert_eq!(leftover.size_bytes, 17);
}

/// STO-FR-02: a calibration copy another open Project's settled pin uses is
/// referenced and never preselected, though that Project holds neither the
/// frame's session nor a View; once its pin no longer uses it and its
/// next Apply retired the copy, the previous View it left for an unrelated
/// note no longer counts.
#[tokio::test]
async fn clean_up_counts_other_projects_pins_and_only_the_previous_entries_that_remain() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let other = other_project(&world, "Sadr region").await;
    let gain_0 = world.admissible(HA_GAIN_0).await.id;
    let expected = world.catalog().project_desired(other.project).await.unwrap().revision;
    let adds = [SessionToAdd {
        session_id: gain_0,
        expected: None,
        decision_revision: world
            .catalog()
            .session(gain_0)
            .await
            .unwrap()
            .summary
            .session
            .decision_revision,
        target_id: world.library.catalog().session_current_target(gain_0).await.unwrap().unwrap(),
    }];
    world.library.add_project_sessions(other.project, expected, &adds, None).await.unwrap();
    let sadr = [CleanUpReference { project_id: other.project, name: "Sadr region".into() }];

    let review = world
        .library
        .clean_up_review(world.project, cleanup_support::review_trash())
        .await
        .unwrap();
    let dark = row_of(&review, &world.calibration_file(DARKS[0]));
    assert_eq!(dark.other_projects, sadr, "its pin uses the dark: {dark:#?}");
    assert!(!dark.preselected, "a copy another Project's pin uses is not ticked");

    // Sadr region applies, leaves a note, stops using the darks and applies
    // again: Apply retires its verified dark copy; the note keeps its
    // previous View, whose manifest still names the dark.
    let report = other.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    // `World`'s folder helpers name the first Project's folder.
    let folder = other.parent.join("Sadr region");
    fs::write(folder.join("View").join("notes.txt"), b"my notes").unwrap();
    other.pin(gain_0, "dark", &PinState::Declined { origin: DeclineOrigin::User }).await;
    other.bump().await;
    let report = other.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");
    assert_eq!(
        World::tree(&folder.join("View (previous)")),
        ["notes.txt"],
        "only the note is left"
    );

    let review = world
        .library
        .clean_up_review(world.project, cleanup_support::review_trash())
        .await
        .unwrap();
    let dark = row_of(&review, &world.calibration_file(DARKS[0]));
    assert!(dark.other_projects.is_empty(), "a retired previous entry is no reference: {dark:#?}");
    assert!(dark.preselected, "{dark:#?}");
}

/// Protection is judged per pin: while another Project's flat (or bias) is
/// unresolved, so the session is unsettled, as a regroup's successor can be,
/// its unchanged dark pin still references and protects the dark copy.
#[tokio::test]
async fn an_unresolved_pin_does_not_drop_the_protection_of_a_still_pinned_one() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let other = other_project(&world, "Sadr region").await;
    let gain_0 = world.admissible(HA_GAIN_0).await.id;
    let expected = world.catalog().project_desired(other.project).await.unwrap().revision;
    let adds = [SessionToAdd {
        session_id: gain_0,
        expected: None,
        decision_revision: world
            .catalog()
            .session(gain_0)
            .await
            .unwrap()
            .summary
            .session
            .decision_revision,
        target_id: world.library.catalog().session_current_target(gain_0).await.unwrap().unwrap(),
    }];
    world.library.add_project_sessions(other.project, expected, &adds, None).await.unwrap();
    let sadr = [CleanUpReference { project_id: other.project, name: "Sadr region".into() }];

    for kinds in [&["flat"][..], &["flat", "bias"][..]] {
        for kind in kinds {
            other.pin(gain_0, kind, &PinState::Unresolved).await;
        }
        let review = world
            .library
            .clean_up_review(world.project, cleanup_support::review_trash())
            .await
            .unwrap();
        let dark = row_of(&review, &world.calibration_file(DARKS[0]));
        assert_eq!(dark.other_projects, sadr, "{kinds:?} unresolved: {dark:#?}");
        assert!(!dark.preselected, "{kinds:?} unresolved: {dark:#?}");
    }
}

/// A leftover an earlier Apply placed (an edited copy) keeps its history:
/// the original it was placed from and the Projects that still reference
/// that original, distinct from a file the user added, and never claimed
/// to still match.
#[tokio::test]
async fn a_placed_leftover_names_the_original_it_was_placed_from() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let other = other_project(&world, "Sadr region").await;
    let ha = world.session_of(&world.captures, HA[0]).await.id;
    let expected = world.catalog().project_desired(other.project).await.unwrap().revision;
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
    world.library.add_project_sessions(other.project, expected, &adds, None).await.unwrap();
    let placed = row_of(
        &world
            .library
            .clean_up_review(world.project, cleanup_support::review_trash())
            .await
            .unwrap(),
        &world.light(HA[0]),
    );
    let edited = placed.path.relative_path().unwrap();
    fs::write(world.folder().join(&edited), b"a tool rewrote this copy's header").unwrap();
    world.bump().await;
    let report = world.apply().await;
    assert_eq!(report.outcome, Some(ApplyOutcome::Applied), "{report:#?}");

    let review = world
        .library
        .clean_up_review(world.project, cleanup_support::review_trash())
        .await
        .unwrap();
    let changed = review
        .entries
        .iter()
        .find(|entry| {
            matches!(
                entry.kind,
                CleanUpEntryKind::Leftover { reason: PreviousItemReason::ChangedCopy }
            )
        })
        .unwrap_or_else(|| panic!("the edited copy is a leftover: {review:#?}"));
    let RetainedOriginal::PlacedFrom { path, sha256, size_bytes, .. } = &changed.retained_original
    else {
        panic!("the edited copy names its original: {changed:#?}");
    };
    assert!(world.light(HA[0]).ends_with(path.to_path_buf().unwrap()), "{path:?}");
    assert_eq!(*sha256, digest(&world.light(HA[0])));
    assert_eq!(*size_bytes, fs::metadata(world.light(HA[0])).unwrap().len());
    assert_eq!(
        changed.other_projects,
        [CleanUpReference { project_id: other.project, name: "Sadr region".into() }],
        "{changed:#?}"
    );
    assert!(!changed.preselected);
}

/// Clean up removes every View copy without changing originals or work output.
#[tokio::test]
async fn clean_up_removes_every_view_copy_without_changing_originals_output_or_processing() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let output = write(&world, "Output/NGC7000_final.xisf");
    let processing = write(&world, "Processing/WBPP/master/masterLight_Ha.xisf");
    let output_before = fs::read(&output).unwrap();
    let processing_before = fs::read(&processing).unwrap();
    let originals_before = [HA[0], OIII[0]].map(|path| fs::read(world.light(path)).unwrap());
    let trash = bin(&world);

    let review = world
        .library
        .clean_up_review(world.project, cleanup_support::review_trash())
        .await
        .unwrap();
    assert!(!review.entries.is_empty(), "the View has copies to remove");
    assert!(review.entries.iter().all(|entry| entry.preselected), "every Copy is ticked");
    let request = CleanUpRequest {
        project_id: world.project,
        desired_revision: review.desired_revision,
        generation: review.generation,
        digest: review.digest.clone(),
        selected: review.entries.iter().map(|entry| entry.path.clone()).collect(),
    };
    let report = world.library.clean_up(&request, trash.dyn_trash()).await.unwrap();

    assert_eq!(report.results.len(), review.entries.len(), "every View copy was handled");
    assert!(report.results.iter().all(|result| result.outcome == CleanUpOutcome::Trashed));
    assert!(report.view_removed, "the emptied View is removed");
    assert!(!world.view().exists());
    assert_eq!(fs::read(&output).unwrap(), output_before, "Output stays byte-identical");
    assert_eq!(
        fs::read(&processing).unwrap(),
        processing_before,
        "Processing stays byte-identical"
    );
    assert_eq!(
        [HA[0], OIII[0]].map(|path| fs::read(world.light(path)).unwrap()),
        originals_before,
        "originals stay byte-identical",
    );
}

/// STO-FR-18: a Project Clean up whose first entry could not put back an
/// entry that took its path keeps that entry uncertain: the reason names the
/// last known path and claims no current place, and no later entry is asked
/// to move.
#[tokio::test]
async fn clean_up_keeps_an_entry_not_put_back_uncertain_and_stops() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let stranded = world.view().join("light_001.fits.platevault-returned-1");
    let trash = Arc::new(StrandingTrash { stranded: stranded.clone(), calls: AtomicUsize::new(0) });
    let review = world.library.clean_up_review(world.project, trash.clone()).await.unwrap();
    assert!(review.entries.len() > 1, "{review:#?}");
    let request = CleanUpRequest {
        project_id: world.project,
        desired_revision: review.desired_revision,
        generation: review.generation,
        digest: review.digest.clone(),
        selected: review.entries.iter().map(|entry| entry.path.clone()).collect(),
    };

    let report = world.library.clean_up(&request, trash.clone()).await.unwrap();

    assert_eq!(trash.calls.load(Ordering::SeqCst), 1, "{report:#?}");
    let [first, rest @ ..] = report.results.as_slice() else { panic!("{report:#?}") };
    let CleanUpOutcome::Uncertain { reason: failed } = &first.outcome else {
        panic!("an entry not put back is uncertain, never kept: {report:#?}");
    };
    let reasons: Vec<&ItemReason> = rest
        .iter()
        .map(|result| match &result.outcome {
            CleanUpOutcome::Kept { reason } => reason,
            other => panic!("{other:?}: {report:#?}"),
        })
        .collect();
    assert_eq!(failed.code, ReasonCode::PutBackFailed, "{report:#?}");
    assert_eq!(failed.now_at, None, "{report:#?}");
    assert!(failed.detail.ends_with(&stranded.display().to_string()), "{report:#?}");
    assert!(!reasons.is_empty() && reasons.iter().all(|reason| reason.code == ReasonCode::Stopped));
}

/// STO-FR-04 with PREP-FR-03: Clean up moves an isolated patched copy to the
/// OS Trash once it still differs from its re-verified original only by its
/// planned header cards; one a tool rewrote stays, named.
#[tokio::test]
async fn clean_up_trashes_a_patched_copy_only_while_it_holds_its_patch() {
    let world = corrected(ViewMode::Copies).await;
    world.apply().await;
    let trash = bin(&world);
    let review = world
        .library
        .clean_up_review(world.project, cleanup_support::review_trash())
        .await
        .unwrap();
    let row = |relative: &str| {
        let name = Path::new(relative).file_name().unwrap().to_string_lossy().into_owned();
        let found = review.entries.iter().find(|entry| entry.path.display().ends_with(&name));
        found.unwrap_or_else(|| panic!("{name} is no row: {review:#?}")).path.clone()
    };
    let (sep24, sep28) = (row(SEP24), row(SEP28));
    let at = |row: &NativePath| world.folder().join(row.to_path_buf().unwrap());
    let patched = String::from_utf8_lossy(&fs::read(at(&sep24)).unwrap()).into_owned();
    assert!(patched.contains("OBJECT  = 'NGC 7000'"), "the View holds the patched copy");
    // A tool rewrites the 28 Sep copy's first card in place, keeping its size.
    let mut rewritten = fs::read(at(&sep28)).unwrap();
    rewritten[..80].copy_from_slice(format!("{:<80}", "SIMPLE  = T / rewritten").as_bytes());
    fs::write(at(&sep28), &rewritten).unwrap();

    let request = CleanUpRequest {
        project_id: world.project,
        desired_revision: review.desired_revision,
        generation: review.generation,
        digest: review.digest.clone(),
        selected: vec![sep24.clone(), sep28.clone()],
    };
    let report = world.library.clean_up(&request, trash.dyn_trash()).await.unwrap();
    let outcome = |row: &NativePath| {
        report.results.iter().find(|result| result.path == *row).map(|result| &result.outcome)
    };
    assert_eq!(outcome(&sep24), Some(&CleanUpOutcome::Trashed), "{report:#?}");
    assert!(matches!(outcome(&sep28), Some(CleanUpOutcome::Kept { .. })), "{report:#?}");
    assert_eq!(trash.moved(), [at(&sep24)]);
    assert!(at(&sep28).exists(), "the rewritten copy stays");
}

/// STO-FR-04: a View link goes only after its no-follow check proves it is
/// still the link `PlateVault` placed to its original; a link the user
/// retargeted stays, named, and nothing is ever followed.
#[tokio::test]
#[cfg(unix)] // The test retargets with std::os::unix::fs::symlink.
async fn symlinks_are_deleted_after_their_no_follow_check() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let trash = bin(&world);
    let review = world
        .library
        .clean_up_review(world.project, cleanup_support::review_trash())
        .await
        .unwrap();
    assert!(review.entries.iter().all(|entry| !entry.preselected), "Symlinks are unticked");
    let changed = world.folder().join(review.entries[0].path.to_path_buf().unwrap());
    let elsewhere = write(&world, "elsewhere.fits");
    fs::remove_file(&changed).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &changed).unwrap();

    let request = CleanUpRequest {
        project_id: world.project,
        desired_revision: review.desired_revision,
        generation: review.generation,
        digest: review.digest.clone(),
        selected: review.entries.iter().map(|entry| entry.path.clone()).collect(),
    };
    let report = world.library.clean_up(&request, trash.dyn_trash()).await.unwrap();
    assert!(matches!(report.results[0].outcome, CleanUpOutcome::Kept { .. }), "{report:#?}");
    assert!(report.results[1..].iter().all(|result| result.outcome == CleanUpOutcome::Deleted));
    assert!(fs::symlink_metadata(&changed).is_ok() && elsewhere.exists());
    assert_eq!(trash.moved(), Vec::<std::path::PathBuf>::new(), "a link is deleted, not trashed");
    assert!(!report.view_removed, "the kept link holds the View");
    assert!(world.light(HA[0]).exists() && world.light(OIII[0]).exists());
}

/// STO-FR-05, STO-AC-25: Clean up reports `done of total` once at zero and
/// after every confirmed row, kept rows included, ending at the total. Two
/// of the Symlinks View's links changed (one replaced by a regular file, one
/// retargeted): the rest are deleted, the two stay and are named, and nothing
/// goes to the OS Trash. The View here holds the Apply world's links, fewer
/// than the 40 of the acceptance example; the count is not special-cased.
#[tokio::test]
#[cfg(unix)] // The test retargets with std::os::unix::fs::symlink.
async fn clean_up_reports_progress_for_every_row_with_two_changed_links_kept() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let trash = bin(&world);
    let review = world
        .library
        .clean_up_review(world.project, cleanup_support::review_trash())
        .await
        .unwrap();
    let total = review.entries.len();
    assert!(total > 2, "{review:#?}");
    let replaced = world.folder().join(review.entries[0].path.to_path_buf().unwrap());
    let retargeted = world.folder().join(review.entries[1].path.to_path_buf().unwrap());
    let elsewhere = write(&world, "elsewhere.fits");
    fs::remove_file(&replaced).unwrap();
    fs::write(&replaced, b"a regular file where a link was").unwrap();
    fs::remove_file(&retargeted).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &retargeted).unwrap();

    let request = CleanUpRequest {
        project_id: world.project,
        desired_revision: review.desired_revision,
        generation: review.generation,
        digest: review.digest.clone(),
        selected: review.entries.iter().map(|entry| entry.path.clone()).collect(),
    };
    let seen = Mutex::new(Vec::new());
    let report = world
        .library
        .clean_up_with_progress(&request, trash.dyn_trash(), &|done, of| {
            seen.lock().unwrap().push((done, of));
        })
        .await
        .unwrap();

    let total = u32::try_from(total).unwrap();
    let expected: Vec<(u32, u32)> = (0..=total).map(|done| (done, total)).collect();
    assert_eq!(*seen.lock().unwrap(), expected);
    let kept: Vec<&NativePath> = report
        .results
        .iter()
        .filter(|result| matches!(result.outcome, CleanUpOutcome::Kept { .. }))
        .map(|result| &result.path)
        .collect();
    assert_eq!(kept, [&review.entries[0].path, &review.entries[1].path]);
    assert_eq!(
        report.results.iter().filter(|r| r.outcome == CleanUpOutcome::Deleted).count(),
        usize::try_from(total).unwrap() - 2
    );
    assert_eq!(trash.moved(), Vec::<std::path::PathBuf>::new(), "a link is deleted, not trashed");
    assert!(replaced.is_file() && fs::symlink_metadata(&retargeted).is_ok());
}

/// STO-FR-04, J27 S7: review reports Trash support per folder with movable
/// and blocked counts, and each row the evidence execution re-verifies: a
/// copy's identity and placed digest, and a link's identity and target.
#[tokio::test]
#[cfg(unix)] // Symlinks mode places links.
async fn clean_up_review_reports_trash_support_and_entry_evidence() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let review = world
        .library
        .clean_up_review(world.project, cleanup_support::review_trash())
        .await
        .unwrap();
    assert_eq!(review.locations.len(), 1, "{review:#?}");
    let view = &review.locations[0];
    assert_eq!(view.folder, NativePath::from_path(Path::new("View")));
    assert_eq!(view.support, TrashSupport::Supported);
    assert_eq!((view.movable, view.blocked), (review.entries.len(), 0));
    for entry in &review.entries {
        assert_eq!(entry.action, CleanUpAction::Trash, "{entry:#?}");
        assert!(entry.evidence.identity.is_some(), "{entry:#?}");
        let RetainedOriginal::OnRecord { sha256, .. } = &entry.retained_original else {
            panic!("{entry:#?}")
        };
        assert_eq!(
            entry.evidence.sha256.as_ref(),
            Some(sha256),
            "an unpatched copy holds its original's bytes"
        );
        assert_eq!(entry.evidence.link_target, None);
    }
    assert_eq!(review.digest.len(), 64, "a SHA-256 of the review");

    let links = world_links().await;
    let review = links
        .library
        .clean_up_review(links.project, cleanup_support::review_trash())
        .await
        .unwrap();
    for entry in &review.entries {
        assert_eq!(entry.action, CleanUpAction::Delete, "a placed link is deleted");
        assert_eq!(entry.evidence.sha256, None, "a link holds no bytes");
        let RetainedOriginal::OnRecord { path, .. } = &entry.retained_original else {
            panic!("{entry:#?}")
        };
        assert_eq!(entry.evidence.link_target.as_ref(), Some(path), "{entry:#?}");
    }
}

/// STO-FR-04/05, J27 S10: a View on a folder with no safe OS Trash blocks
/// every copy at review, before anything moves, and preselects none. Clean
/// up then moves nothing, asks the OS for nothing and keeps each copy,
/// naming why; there is no permanent-delete fallback.
#[tokio::test]
async fn clean_up_without_safe_trash_blocks_every_copy_before_it_moves() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let scratch = NoTrashBelow::new(&world.folder());
    let review = world.library.clean_up_review(world.project, scratch.dyn_trash()).await.unwrap();
    assert_ne!(review.entries.len(), 0);
    let view = &review.locations[0];
    assert!(matches!(view.support, TrashSupport::Unsupported { .. }), "{view:#?}");
    assert_eq!((view.movable, view.blocked), (0, review.entries.len()));
    for entry in &review.entries {
        let CleanUpAction::Blocked { reason } = &entry.action else { panic!("{entry:#?}") };
        assert_eq!(reason.code, ReasonCode::TrashUnsupported, "{entry:#?}");
        assert!(!entry.preselected, "a copy the Trash can't take is never ticked");
    }

    let request = CleanUpRequest {
        project_id: world.project,
        desired_revision: review.desired_revision,
        generation: review.generation,
        digest: review.digest.clone(),
        selected: review.entries.iter().map(|entry| entry.path.clone()).collect(),
    };
    let report = world.library.clean_up(&request, scratch.dyn_trash()).await.unwrap();
    assert_eq!(scratch.asked.load(Ordering::SeqCst), 0, "the OS Trash is never asked");
    for (entry, result) in review.entries.iter().zip(&report.results) {
        let CleanUpOutcome::Kept { reason } = &result.outcome else { panic!("{report:#?}") };
        assert_eq!(reason.code, ReasonCode::TrashUnsupported);
        assert!(world.folder().join(entry.path.to_path_buf().unwrap()).exists(), "it stays");
    }
    assert!(!report.view_removed);
}

/// STO-FR-04: Clean up runs only the review the user saw. Once a row's
/// evidence or Trash support changes, the old review's digest no longer
/// matches and Clean up refuses it, moving nothing.
#[tokio::test]
async fn clean_up_refuses_a_review_whose_trash_support_changed() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let trash = bin(&world);
    let review = world.library.clean_up_review(world.project, trash.dyn_trash()).await.unwrap();
    let request = CleanUpRequest {
        project_id: world.project,
        desired_revision: review.desired_revision,
        generation: review.generation,
        digest: review.digest.clone(),
        selected: vec![review.entries[0].path.clone()],
    };
    let scratch = NoTrashBelow::new(&world.folder());
    let refused = world.library.clean_up(&request, scratch.dyn_trash()).await.unwrap_err();
    assert_eq!(kind(&refused), "conflict", "{refused}");
    let stale = CleanUpRequest { digest: "0".repeat(64), ..request.clone() };
    let refused = world.library.clean_up(&stale, trash.dyn_trash()).await.unwrap_err();
    assert_eq!(kind(&refused), "conflict", "{refused}");
    assert_eq!(trash.moved(), Vec::<std::path::PathBuf>::new(), "nothing moved");
    assert!(world.folder().join(review.entries[0].path.to_path_buf().unwrap()).exists());
    let report = world.library.clean_up(&request, trash.dyn_trash()).await.unwrap();
    assert_eq!(report.results[0].outcome, CleanUpOutcome::Trashed, "the matching review runs");
}

/// STO-FR-04/05: Clean up runs the review the user confirmed. A copy the
/// review blocked because its Trash couldn't take it stays, named, even
/// when the Trash comes back between the review and the move.
#[tokio::test]
async fn clean_up_keeps_a_blocked_copy_when_the_trash_returns_mid_run() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let probe = cleanup_support::TrashReturns::new(&world.temp.path().join("probe"), 1_000);
    let review = world.library.clean_up_review(world.project, probe.dyn_trash()).await.unwrap();
    let checks = 1_000 - probe.unsupported.load(Ordering::SeqCst);
    assert!(review
        .entries
        .iter()
        .all(|entry| matches!(entry.action, CleanUpAction::Blocked { .. })));
    // The run's own review sees no Trash; every check after it does.
    let trash = cleanup_support::TrashReturns::new(&world.temp.path().join("bin"), checks);
    let request = CleanUpRequest {
        project_id: world.project,
        desired_revision: review.desired_revision,
        generation: review.generation,
        digest: review.digest.clone(),
        selected: review.entries.iter().map(|entry| entry.path.clone()).collect(),
    };
    let report = world.library.clean_up(&request, trash.dyn_trash()).await.unwrap();
    assert_eq!(trash.bin.moved(), Vec::<std::path::PathBuf>::new(), "{report:#?}");
    for (entry, result) in review.entries.iter().zip(&report.results) {
        let CleanUpOutcome::Kept { reason } = &result.outcome else { panic!("{report:#?}") };
        assert_eq!(reason.code, ReasonCode::TrashUnsupported, "{report:#?}");
        assert!(world.folder().join(entry.path.to_path_buf().unwrap()).exists(), "it stays");
    }
}

/// STO-FR-02/04: consent covers the other-Project warnings the user saw.
/// Once another open Project starts referencing a ticked copy's original,
/// the old review no longer matches and Clean up moves nothing.
#[tokio::test]
async fn clean_up_refuses_a_review_once_another_project_references_a_copy() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let trash = bin(&world);
    let review = world.library.clean_up_review(world.project, trash.dyn_trash()).await.unwrap();
    let held = review
        .entries
        .iter()
        .find(|entry| match &entry.retained_original {
            RetainedOriginal::OnRecord { path, .. } => {
                world.light(HA[0]).ends_with(path.to_path_buf().unwrap())
            }
            RetainedOriginal::PlacedFrom { .. } | RetainedOriginal::Missing => false,
        })
        .unwrap_or_else(|| panic!("{review:#?}"));
    assert!(held.preselected && held.other_projects.is_empty(), "{held:#?}");

    let ha = world.session_of(&world.captures, HA[0]).await.id;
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

    let request = CleanUpRequest {
        project_id: world.project,
        desired_revision: review.desired_revision,
        generation: review.generation,
        digest: review.digest.clone(),
        selected: vec![held.path.clone()],
    };
    let refused = world.library.clean_up(&request, trash.dyn_trash()).await.unwrap_err();
    assert_eq!(kind(&refused), "conflict", "{refused}");
    assert_eq!(trash.moved(), Vec::<std::path::PathBuf>::new(), "nothing moved");
    assert!(world.folder().join(held.path.to_path_buf().unwrap()).exists());
}

/// Consent given for one Project never executes against another: two
/// Projects whose empty reviews share revision and generation still differ
/// in digest, so executing A's review for B conflicts and leaves B as it was.
#[tokio::test]
async fn clean_up_consent_for_one_project_conflicts_for_another() {
    let world = world(ViewMode::Copies).await;
    let trash = bin(&world);
    let catalog = world.catalog();
    let target_id = catalog.project(world.project).await.unwrap().subjects[0].target_id;
    let mut ids = Vec::new();
    for name in ["Twin A", "Twin B"] {
        let input = ProjectInput {
            name: name.into(),
            notes: None,
            subjects: vec![SubjectInput { target_id, name: None }],
            rig_ids: vec![world.rig],
            goals: Vec::new(),
        };
        ids.push(catalog.create_project(&input).await.unwrap().id);
    }
    let (a, b) = (ids[0], ids[1]);
    let review_a = world.library.clean_up_review(a, trash.dyn_trash()).await.unwrap();
    let review_b = world.library.clean_up_review(b, trash.dyn_trash()).await.unwrap();
    assert!(review_a.entries.is_empty() && review_b.entries.is_empty());
    assert_eq!(review_a.desired_revision, review_b.desired_revision);
    assert_eq!(review_a.generation, review_b.generation);
    let before = catalog.project_desired(b).await.unwrap().revision;

    let request = CleanUpRequest {
        project_id: b,
        desired_revision: review_a.desired_revision,
        generation: review_a.generation,
        digest: review_a.digest.clone(),
        selected: Vec::new(),
    };
    let refused = world.library.clean_up(&request, trash.dyn_trash()).await.unwrap_err();
    assert_eq!(kind(&refused), "conflict", "{refused}");
    assert_eq!(catalog.project_desired(b).await.unwrap().revision, before);
    let again = world.library.clean_up_review(b, trash.dyn_trash()).await.unwrap();
    assert_eq!(again.digest, review_b.digest, "B's review is unchanged");
}

/// STO-FR-04/05: a copy Clean up could never prove, here one with no
/// identity recorded when it was written, is blocked at review, named,
/// unticked and never counted as movable.
#[tokio::test]
async fn clean_up_review_blocks_a_copy_it_can_never_prove() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let project = world.project.to_string();
    // A built View's entries are fixed; lift that guard to record the copy
    // as one written without an identity.
    world.sql("DROP TRIGGER view_manifest_entries_built_update", &[]).await;
    world
        .sql(
            "UPDATE view_manifest_entries SET entry = json_set(entry, '$.written', json('null')) \
             WHERE project_id = ?1 AND seq = \
             (SELECT MIN(seq) FROM view_manifest_entries WHERE project_id = ?1)",
            &[&project],
        )
        .await;
    let review = world
        .library
        .clean_up_review(world.project, cleanup_support::review_trash())
        .await
        .unwrap();
    let unproven: Vec<_> = review
        .entries
        .iter()
        .filter(|entry| matches!(entry.action, CleanUpAction::Blocked { .. }))
        .collect();
    assert_eq!(unproven.len(), 1, "{review:#?}");
    let CleanUpAction::Blocked { reason } = &unproven[0].action else { unreachable!() };
    assert_eq!(reason.code, ReasonCode::KeptCopyUnproven, "{reason:#?}");
    assert!(!unproven[0].preselected, "an unprovable copy is never ticked");
    let view = &review.locations[0];
    assert_eq!((view.movable, view.blocked), (review.entries.len() - 1, 1), "{view:#?}");
}

/// STO-AC-04: with every original intact, every copy is offered.
#[tokio::test]
async fn clean_up_review_offers_every_copy_while_originals_are_unchanged() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let review = world
        .library
        .clean_up_review(world.project, cleanup_support::review_trash())
        .await
        .unwrap();
    assert!(review.entries.iter().all(|entry| entry.action == CleanUpAction::Trash), "{review:#?}");
}

/// STO-AC-04: a copy whose original was deleted on disk before review holds
/// the last bytes, so review holds it back with why and never ticks it.
#[tokio::test]
async fn clean_up_review_blocks_a_copy_whose_original_is_gone_from_disk() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    fs::remove_file(world.light(OIII[0])).unwrap();
    assert_one_copy_held_back(&world).await;
}

/// STO-AC-04: an original whose bytes changed but whose size and
/// modification time did not is not the original the copy was placed from,
/// so a size match is not enough: review holds the copy back.
#[tokio::test]
async fn clean_up_review_blocks_a_copy_whose_original_changed_at_the_same_size() {
    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let path = world.light(OIII[0]);
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    let mut bytes = fs::read(&path).unwrap();
    let size = bytes.len();
    bytes[size / 2] ^= 0xFF;
    fs::write(&path, &bytes).unwrap();
    fs::File::options().write(true).open(&path).unwrap().set_modified(modified).unwrap();
    assert_eq!(fs::metadata(&path).unwrap().len(), bytes.len() as u64);
    assert_one_copy_held_back(&world).await;
}

/// STO-AC-04: an original review cannot read is unproven, not assumed fine.
#[cfg(unix)]
#[tokio::test]
async fn clean_up_review_blocks_a_copy_whose_original_cannot_be_read() {
    use std::os::unix::fs::PermissionsExt;

    let world = world(ViewMode::Copies).await;
    world.apply().await;
    let path = world.light(OIII[0]);
    let mode = fs::metadata(&path).unwrap().permissions().mode();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::File::open(&path).is_ok() {
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        eprintln!("skipped: this user reads a mode 000 file");
        return;
    }
    let detail = assert_one_copy_held_back(&world).await;
    fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
    assert!(detail.contains("could not be verified"), "{detail}");
}

/// PRJ-FR-15, D-W43: the Trash step moves a row only when it is ticked.
/// Rejected frames stay while only the `Processing/` row is ticked, and
/// `Output/` is never offered.
#[tokio::test]
async fn trash_moves_a_row_only_when_it_is_ticked() {
    let world = world(ViewMode::Symlinks).await;
    let ha = world.session_of(&world.captures, HA[0]).await;
    world.apply().await;
    world.mark(&ha, Quality::Unusable).await;
    world.apply().await;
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
        selected: Vec::new(),
    };
    world.library.clean_up(&request, trash.dyn_trash()).await.unwrap();
    let output = write(&world, "Output/NGC7000_final.xisf");
    let intermediate = write(&world, "Processing/WBPP/registered/Light_001_r.xisf");

    let review = world.library.trash_review(world.project, trash.dyn_trash()).await.unwrap();
    let rejected = &review.groups[0];
    assert_eq!(rejected.group, TrashGroup::RejectedFrames);
    assert_eq!(rejected.items.len(), 2, "{review:#?}");
    let processing = &review.groups[1];
    let offered: Vec<&NativePath> = processing.items.iter().flat_map(|item| &item.files).collect();
    assert_eq!(offered, [&NativePath::from_path(&intermediate)], "Output/ is never offered");

    let request = TrashRequest {
        project_id: world.project,
        digest: review.digest.clone(),
        ticked: vec![TrashGroup::ProcessingFiles],
    };
    let report = world.library.wrap_up_trash(&request, trash.dyn_trash()).await.unwrap();
    assert_eq!(report.moved, [NativePath::from_path(&intermediate)], "{report:#?}");
    assert_eq!(
        (report.record.step, report.record.outcome),
        (WrapUpStep::Trash, WrapUpOutcome::Finished)
    );
    assert!(world.light(HA[0]).exists() && world.light(HA[1]).exists(), "the unticked row stays");
    assert!(output.exists());
    let assets = world.library.catalog().session(ha.id).await.unwrap().assets;
    assert!(assets.iter().all(|asset| asset.availability != Availability::Trashed));
}

/// CAL-FR-06: the Output step's Hide and Restore are for a generated offer
/// only; an adopted master's offer is neither hidden nor restored, and stays
/// adopted.
#[cfg(unix)]
#[tokio::test]
async fn an_adopted_master_offer_is_neither_hidden_nor_restored() {
    let (world, _, offer) = Box::pin(adopted_master()).await;

    let hidden = world.library.dismiss_processing_master(offer.id, &offer.sha256).await;
    assert_eq!(hidden.unwrap_err().code(), LibraryErrorCode::InvalidInput);
    let restored = world.library.restore_processing_master(offer.id, &offer.sha256).await;
    assert_eq!(restored.unwrap_err().code(), LibraryErrorCode::InvalidInput);
    let offer = world.catalog().processing_master_offer(offer.id).await.unwrap();
    assert_eq!(offer.state, MasterOfferState::Adopted);
}

/// PRJ-AC-28, D-W70/D-W80/D-W97/D-W98: an adopted master's generated source
/// is listed as a verified duplicate of its retained Calibration copy.
#[tokio::test]
#[cfg(unix)] // Adopts a master, which only Unix supports.
async fn trash_offers_an_adopted_master_source_as_a_duplicate_and_never_output() {
    let (world, source) = Box::pin(adopted_master_at_trash()).await;
    let source_native = NativePath::from_path(&source);
    let output = write(&world, "Output/NGC7000_final.xisf");
    let registered = write(&world, "Processing/WBPP/registered/r_Ha_0001.xisf");
    let review = world.library.trash_review(world.project, bin(&world).dyn_trash()).await.unwrap();
    let processing_group =
        review.groups.iter().find(|group| group.group == TrashGroup::ProcessingFiles).unwrap();
    let duplicate =
        processing_group.items.iter().find(|item| item.files == [source_native.clone()]).unwrap();
    assert_eq!(
        duplicate.kept,
        Some(adopted_copy(&world)),
        "processing group: {processing_group:#?}"
    );
    assert!(!review
        .groups
        .iter()
        .find(|group| group.group == TrashGroup::DuplicateCopies)
        .unwrap()
        .items
        .iter()
        .any(|item| item.files.contains(&source_native)));
    assert!(review.protected_masters.is_empty(), "adopted sources are not protected");
    assert!(output.exists());
    assert!(processing_group
        .items
        .iter()
        .all(|item| !item.files.iter().any(|path| path.display().contains("Output"))));
    let intermediate = processing_group
        .items
        .iter()
        .find(|item| item.files == [NativePath::from_path(&registered)])
        .unwrap();
    assert_eq!(intermediate.kept, None, "an intermediate names no kept copy");
    assert_eq!(processing_group.items.len(), 2, "the source counts in N: {review:#?}");
    let trash = bin(&world);
    let report = world
        .library
        .wrap_up_trash(
            &TrashRequest {
                project_id: world.project,
                digest: review.digest,
                ticked: vec![TrashGroup::ProcessingFiles],
            },
            trash.dyn_trash(),
        )
        .await
        .unwrap();
    assert_eq!(
        report.moved.len(),
        processing_group.items.len(),
        "all Processing files move under one confirmation: {report:#?}",
    );
    assert!(report.moved.contains(&source_native));
    assert!(!source.exists());
    assert!(!registered.exists());
    assert_eq!(fs::read(&output).unwrap(), b"Output/NGC7000_final.xisf");
    assert!(adopted_copy(&world).to_path_buf().unwrap().exists(), "the adopted copy stays");
}

/// wre19.5 review: two byte-identical copies of an offered master are both
/// kept out of Trash, wherever the single offer points.
#[tokio::test]
async fn trash_keeps_every_copy_of_an_offered_master() {
    let world = world(ViewMode::Copies).await;
    let first = write(&world, "Processing/WBPP/master/masterFlat_Ha.fit");
    let second = world.folder().join("Processing/WBPP/rerun/masterFlat_Ha.fit");
    fs::create_dir_all(second.parent().unwrap()).unwrap();
    fs::copy(&first, &second).unwrap();
    let classification = Classification {
        kind: InputKind::Flat,
        master: Some(MasterEvidence {
            basis: MasterBasis::HeaderStackCount,
            stack_count: Some(30),
            detector: "test".into(),
        }),
    };
    let digest = apply_support::digest(&first);
    for relative in ["WBPP/master/masterFlat_Ha.fit", "WBPP/rerun/masterFlat_Ha.fit"] {
        world
            .catalog()
            .offer_processing_master(
                world.project,
                &NativePath::from_path(Path::new(relative)),
                &digest,
                &classification,
                None,
            )
            .await
            .unwrap();
    }
    let review = world.library.trash_review(world.project, bin(&world).dyn_trash()).await.unwrap();
    for path in [&first, &second] {
        let native = NativePath::from_path(path);
        assert!(review.protected_masters.contains(&native), "{native:?}: {review:#?}");
        assert!(
            !review
                .groups
                .iter()
                .any(|group| group.items.iter().any(|i| i.files.contains(&native))),
            "{native:?} is listed: {review:#?}"
        );
    }
}

/// PRJ-AC-28's verified duplicate is checked against the source's bytes: a
/// source rewritten after its master was adopted no longer duplicates the
/// kept copy, so it is refused by name, never offered without one.
#[tokio::test]
#[cfg(unix)] // Adopts a master, which only Unix supports.
async fn trash_refuses_an_adopted_master_source_rewritten_since_adoption() {
    let (world, source) = Box::pin(adopted_master_at_trash()).await;
    fs::OpenOptions::new().append(true).open(&source).unwrap().write_all(b"rewritten").unwrap();
    let review = world.library.trash_review(world.project, bin(&world).dyn_trash()).await.unwrap();
    let processing_group =
        review.groups.iter().find(|group| group.group == TrashGroup::ProcessingFiles).unwrap();
    let source_native = NativePath::from_path(&source);
    assert!(processing_group.items.iter().all(|item| !item.files.contains(&source_native)));
    assert!(
        processing_group.refused.iter().any(|refusal| refusal.path == source_native
            && refusal.reason.code == ReasonCode::SourceDrift),
        "{processing_group:#?}"
    );
}

/// PRJ-FR-25, PRJ-AC-34, PRJ-AC-43: Close freezes the applied basis with the
/// calibration each night used and locks the Project: a later reassignment
/// leaves the snapshot alone, nothing applies, nothing reopens. Duplicate
/// takes the sessions' current pins, not the snapshot's.
#[tokio::test]
async fn close_locks_with_its_calibration_and_duplicate_takes_current_pins() {
    let world = world(ViewMode::Symlinks).await;
    world.apply().await;
    let installed =
        world.library.catalog().apply_inputs(world.project).await.unwrap().installed.unwrap();
    let trash = bin(&world);
    skip_to_archive(&world, &trash).await;
    let request = CloseRequest {
        project_id: world.project,
        desired_revision: revision(&world).await,
        archive: None,
    };
    let report =
        world.library.close_project(&request, trash.dyn_trash(), &Unattended).await.unwrap();

    assert_eq!(report.lifecycle, ProjectLifecycle::Closed);
    assert_eq!(report.snapshot.applied_generation, Some(installed.generation));
    assert_eq!(report.snapshot.basis, installed.basis, "the snapshot is what the View used");
    let ha = world.session_of(&world.captures, HA[0]).await;
    let frozen_flat = |basis: &ProjectBasis| {
        basis
            .groups
            .iter()
            .flat_map(|group| &group.sessions)
            .find(|session| session.session_id == ha.id)
            .map(|session| session.calibration.flat.clone())
            .unwrap()
    };
    let before = frozen_flat(&report.snapshot.basis);

    world.pin(ha.id, "flat", &world.raw_set(OIII_FLATS[0], "2026-10-13").await).await;
    let snapshot = world.library.closed_snapshot(world.project).await.unwrap().unwrap();
    assert_eq!(snapshot, report.snapshot, "a reassignment never changes a Closed Project");
    let pending = world.library.catalog().project_pending_changes(world.project).await.unwrap();
    assert_eq!(pending, Vec::<PendingChange>::new(), "Library changes never touch it");
    let locked = world
        .library
        .apply_preview(world.project)
        .await
        .map_or(true, |preview| !preview.blockers.is_empty());
    assert!(locked, "a Closed Project takes no Apply");
    assert!(world.view().exists(), "the kept View stays");
    let reopen =
        world.library.reopen_wrap_up_step(world.project, WrapUpStep::Archive).await.unwrap_err();
    assert_eq!(kind(&reopen), "invalid_input");

    let oiii = world.session_of(&world.captures, OIII[0]).await;
    let duplicate = world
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
    let inputs = world.library.catalog().apply_inputs(duplicate.id).await.unwrap();
    assert!(inputs.installed.is_none(), "no View and no file until its first Apply");
    let now = frozen_flat(&inputs.basis);
    assert_ne!(now, before, "the duplicate uses the current pin");
    assert_eq!(frozen_flat(&snapshot.basis), before, "the original keeps its snapshot");
}

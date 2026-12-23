// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

// ── Restart ──────────────────────────────────────────────────────────────────
/// Startup: an interrupted Copy to Output finishes and is listed; files
/// settled before the restart stay Settled; files saved while the app was
/// closed are found; shutdown stops the watcher.
#[tokio::test]
async fn a_restart_finishes_copies_and_finds_what_arrived_while_closed() {
    let world = World::new().await;
    write(&world.output().join("settled.fit"), b"settled before");
    let watch = world.watch();
    world.settled(&watch).await;
    watch.shutdown().await;
    refused(&watch.rescan(world.project).await.unwrap_err(), "stopped");

    write(&world.output().join("while-closed.fit"), b"saved while the app was closed");
    let source = world.processing().join("WBPP/master/masterLight_Ha.xisf");
    write(&source, b"master");
    let source_path = source.clone();
    let evidence = tokio::task::spawn_blocking(move || {
        let fingerprint = inventory::probe_fingerprint(&source_path).unwrap();
        EntryEvidence {
            path: NativePath::from_path(&source_path),
            root: None,
            kind: EntryKind::File,
            fingerprint,
            sha256: Some(digest(&source_path)),
        }
    })
    .await
    .unwrap();
    let planned = OutputObservation {
        path: native("interrupted.xisf"),
        kind: None,
        channel: None,
        panel_group_id: None,
        state: OutputState::Settled,
        size_bytes: evidence.fingerprint.size_bytes,
        fingerprint: None,
        sha256: evidence.sha256.clone(),
        origin: OutputOrigin::Copied,
    };
    let destination = TransferDestination {
        root: NativePath::from_path(&world.folder()),
        relative: NativePath::from_path(&Path::new(layout::OUTPUT_FOLDER).join("interrupted.xisf")),
    };
    // The process stopped right after the copy was reserved and journaled.
    world
        .library
        .catalog()
        .begin_output_copy(world.project, &evidence, &destination, &planned)
        .await
        .unwrap();

    let slow = OutputWatchSettings { window: Duration::from_secs(60), ..FAST };
    let restarted = OutputWatch::start_with(&world.library, slow);
    let outputs = world.until(|outputs| outputs.len() == 3).await;
    assert_eq!(paths(&outputs), ["interrupted.xisf", "settled.fit", "while-closed.fit"]);
    assert_eq!(
        find(&outputs, "settled.fit").state,
        OutputState::Settled,
        "settled before the restart"
    );
    assert_eq!(find(&outputs, "while-closed.fit").state, OutputState::Settling);
    let interrupted = find(&outputs, "interrupted.xisf");
    assert_eq!(
        (interrupted.origin, interrupted.sha256.as_deref()),
        (OutputOrigin::Copied, Some(digest(&source).as_str()))
    );
    assert_eq!(digest(&world.output().join("interrupted.xisf")), digest(&source));
    assert!(world
        .library
        .catalog()
        .active_project_operation(world.project)
        .await
        .unwrap()
        .is_none());
    restarted.shutdown().await;
}

// ── The catalog contract ─────────────────────────────────────────────────────
/// A pass read before a Copy to Output started is stale and writes nothing;
/// the copy's own record settles before its operation.
#[tokio::test]
async fn a_pass_read_before_a_copy_started_is_stale() {
    let world = World::new().await;
    let catalog = world.library.catalog();
    let basis = catalog.output_basis(world.project).await.unwrap();
    assert!(!basis.copying);
    let source = world.processing().join("WBPP/master/masterLight_Ha.xisf");
    write(&source, b"master");
    let fingerprint = inventory::probe_fingerprint(&source).unwrap();
    let evidence = EntryEvidence {
        path: NativePath::from_path(&source),
        root: None,
        kind: EntryKind::File,
        fingerprint,
        sha256: Some(digest(&source)),
    };
    let planned = OutputObservation {
        path: native("copy.xisf"),
        kind: None,
        channel: None,
        panel_group_id: None,
        state: OutputState::Settled,
        size_bytes: evidence.fingerprint.size_bytes,
        fingerprint: None,
        sha256: evidence.sha256.clone(),
        origin: OutputOrigin::Copied,
    };
    let destination = TransferDestination {
        root: NativePath::from_path(&world.folder()),
        relative: native("Output/copy.xisf"),
    };
    let copy =
        catalog.begin_output_copy(world.project, &evidence, &destination, &planned).await.unwrap();
    let scan = persistence_library::OutputScan {
        project_id: world.project,
        copies: basis.copies,
        folder: persistence_library::OutputFolder::Absent,
    };
    assert!(matches!(
        catalog.record_output_scan(&scan).await.unwrap(),
        persistence_library::OutputScanRecord::Stale
    ));
    let error = world
        .sql(
            "UPDATE project_operations SET state = 'settled', settled_at = ?2 WHERE id = ?1",
            &[&copy.operation_id.to_string(), AT],
        )
        .await
        .unwrap_err();
    assert!(error.contains("settles its copy first"), "{error}");
    let again = catalog.begin_output_copy(world.project, &evidence, &destination, &planned).await;
    refused(&again.unwrap_err(), "Copy to Output is already running");
}

#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn an_offered_master_is_reviewed_as_itself_and_adopted_verified() {
    let world = World::new().await;
    let (calibration, root) = calibration_location(&world).await;
    let (offer, dark) = offered_dark(&world).await;
    let before = fs::read(&dark).unwrap();

    let review = world
        .library
        .calibration_review_adoption(&offer_source(&offer), &into_masters(&calibration))
        .await
        .unwrap();
    assert_eq!(review.source.asset_id, None, "an offer is never an asset");
    assert_eq!(review.source.location_id, None);
    let offered = review.source.offer.as_ref().expect("the review names the offer");
    assert_eq!((offered.offer_id, offered.project_id), (offer.id, world.project));
    assert_eq!(offered.folder, NativePath::from_path(&world.processing()));
    assert_eq!(review.source.relative_path, offer.path);
    assert_eq!(review.source.sha256, digest(&dark));
    assert_eq!(review.classification.kind, InputKind::Dark);
    assert!(matches!(
        &review.origin,
        MasterOrigin::Processing { offer_id, project_id, .. }
            if *offer_id == offer.id && *project_id == world.project
    ));
    assert!(!root.join("masters/masterDark_300s.fit").exists(), "review writes no file");

    let operation = world.library.calibration_adopt(review.id, review.revision).await.unwrap();
    assert_eq!(operation.state, AdoptionState::Completed, "{operation:#?}");
    let installed = root.join("masters/masterDark_300s.fit");
    assert_eq!(digest(&installed), offer.sha256, "the copy holds the offered bytes");
    assert_eq!(fs::read(&dark).unwrap(), before, "the Processing file is left in place");
    assert_eq!(world.offers().await[0].state, MasterOfferState::Adopted);
    let again = world
        .library
        .calibration_review_adoption(
            &offer_source(&offer),
            &AdoptionDestination {
                location_id: calibration.id,
                relative_path: native("masters/again.fit"),
            },
        )
        .await
        .unwrap_err();
    refused(&again, "already adopted");
}

/// RES-FR-07, CAL-FR-16: Calibration's Hide and Restore of a master a Closed or
/// Archived Project generated are refused with the typed reason and the
/// Project's name; the master keeps its state and its file is unchanged.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn a_closed_or_archived_projects_master_cannot_be_hidden_or_restored_in_calibration() {
    const HIDDEN: &str = "SELECT COUNT(*) FROM adopted_masters WHERE hidden_at IS NOT NULL \
         AND json_extract(provenance, '$.origin.projectId') = ?1";
    for (lifecycle, reason) in [
        ("closed", MasterRefusalReason::ProjectClosed),
        ("archived", MasterRefusalReason::ProjectArchived),
    ] {
        for hidden_first in [false, true] {
            let world = World::new().await;
            let (calibration, root) = calibration_location(&world).await;
            let (offer, _dark) = offered_dark(&world).await;
            let review = world
                .library
                .calibration_review_adoption(&offer_source(&offer), &into_masters(&calibration))
                .await
                .unwrap();
            let adopted =
                world.library.calibration_adopt(review.id, review.revision).await.unwrap();
            let master = adopted.master_id.expect("the adopted master");
            let installed = root.join("masters/masterDark_300s.fit");
            let bytes = fs::read(&installed).unwrap();
            if hidden_first {
                world.library.hide_master(master).await.unwrap();
            }

            world.lock(lifecycle).await;
            let refusal = if hidden_first {
                world.library.restore_master(master).await.unwrap_err()
            } else {
                world.library.hide_master(master).await.unwrap_err()
            };
            locked(&refusal, reason, master);
            assert_eq!(world.count(HIDDEN).await, i64::from(hidden_first));
            assert_eq!(fs::read(&installed).unwrap(), bytes);
        }
    }
}

#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn an_offer_whose_bytes_changed_after_review_registers_nothing() {
    let world = World::new().await;
    let (calibration, root) = calibration_location(&world).await;
    let (offer, dark) = offered_dark(&world).await;
    let review = world
        .library
        .calibration_review_adoption(&offer_source(&offer), &into_masters(&calibration))
        .await
        .unwrap();
    stack(&dark, &[("IMAGETYP", "'Dark'"), ("STACKCNT", "21")]);

    let operation = world.library.calibration_adopt(review.id, review.revision).await.unwrap();
    assert_eq!(operation.state, AdoptionState::Failed, "{operation:#?}");
    assert!(operation.master.is_none(), "nothing is registered");
    assert!(!root.join("masters/masterDark_300s.fit").exists(), "no copy is kept");
    assert_eq!(world.offers().await[0].state, MasterOfferState::Offered, "the offer stays");
}

#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn an_offer_review_refuses_stale_bytes_and_an_occupied_destination() {
    let world = World::new().await;
    let (calibration, root) = calibration_location(&world).await;
    let (offer, dark) = offered_dark(&world).await;

    let stale = AdoptionSource::Offer { offer_id: offer.id, expected_sha256: "00".repeat(32) };
    let error = world
        .library
        .calibration_review_adoption(&stale, &into_masters(&calibration))
        .await
        .unwrap_err();
    refused(&error, "refresh the offer");

    write(&root.join("masters/masterDark_300s.fit"), b"someone else's file");
    let error = world
        .library
        .calibration_review_adoption(&offer_source(&offer), &into_masters(&calibration))
        .await
        .unwrap_err();
    assert_eq!(error.code(), LibraryErrorCode::IdentityConflict, "{error}");
    assert_eq!(fs::read(root.join("masters/masterDark_300s.fit")).unwrap(), b"someone else's file");

    fs::remove_file(root.join("masters/masterDark_300s.fit")).unwrap();
    stack(&dark, &[("IMAGETYP", "'Dark'"), ("STACKCNT", "21")]);
    let error = world
        .library
        .calibration_review_adoption(&offer_source(&offer), &into_masters(&calibration))
        .await
        .unwrap_err();
    refused(&error, "no longer holds the offered master's bytes");
}

/// CAL-AC-08, CAL-AC-09 (D-W119): an adoption that source drift blocked leaves
/// `PlateVault`'s own verified copy. Restoring the source does not revive that
/// review; a new review is refused naming the copy as `PlateVault`'s own and a
/// reviewed Move to Trash takes it to the OS Trash; adoption then copies,
/// verifies and registers at that destination.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn an_own_copy_left_by_source_drift_is_trashed_after_review_then_adoption_retries() {
    let world = World::new().await;
    let (calibration, root) = calibration_location(&world).await;
    let (offer, dark) = offered_dark(&world).await;
    let destination = into_masters(&calibration);
    let review = world
        .library
        .calibration_review_adoption(&offer_source(&offer), &destination)
        .await
        .unwrap();
    let copy = root.join("masters/masterDark_300s.fit");
    let probe = DriftAfterInstall {
        inner: platevault_core::library::InventoryProbe::default(),
        installed: copy.clone(),
        source: dark.clone(),
        fired: std::sync::atomic::AtomicBool::new(false),
    };
    let failed =
        Box::pin(world.library.catalog().adopt_master(review.id, review.revision, probe)).await;
    let failed = failed.unwrap();
    assert_eq!(failed.state, AdoptionState::Failed, "{failed:#?}");
    assert!(failed.master.is_none() && copy.exists(), "the copy stays, unregistered");
    let copied = fs::read(&copy).unwrap();

    stack(&dark, &MASTER_DARK);
    let retry = world.library.calibration_adopt(review.id, review.revision).await.unwrap_err();
    assert_eq!(retry.code(), LibraryErrorCode::Conflict, "spent: {retry}");
    assert_eq!(retry.response(None, None).scope, Some(NativePath::from_path(&copy)));
    assert_eq!(fs::read(&copy).unwrap(), copied, "the copy is never reused");

    let own = world
        .library
        .calibration_review_adoption(&offer_source(&offer), &destination)
        .await
        .unwrap_err();
    assert_eq!(own.code(), LibraryErrorCode::OwnCopy, "{own}");
    assert_eq!(own.response(None, None).identity, Some(failed.id));

    let bin = Arc::new(Bin { dir: world.temp.path().join("bin") });
    let offered =
        world.library.calibration_review_own_copy_trash(failed.id, bin.clone()).await.unwrap();
    assert_eq!(offered.path, NativePath::from_path(&copy));
    assert_eq!(offered.sha256, review.source.sha256);
    assert_eq!(offered.support, TrashSupport::Supported);
    let stale = world.library.calibration_trash_own_copy(failed.id, "00", bin.clone()).await;
    assert_eq!(stale.unwrap_err().code(), LibraryErrorCode::Conflict);
    assert!(copy.exists(), "a stale review moves nothing");

    let report = world
        .library
        .calibration_trash_own_copy(failed.id, &offered.digest, bin.clone())
        .await
        .unwrap();
    assert_eq!(report.result, OwnCopyTrashOutcome::Moved, "{report:#?}");
    assert!(!copy.exists());
    assert_eq!(fs::read(bin.dir.join("trashed")).unwrap(), copied, "the copy is in the Trash");
    let attempts = world.library.catalog().own_copy_trash_attempts(failed.id).await.unwrap();
    let outcomes: Vec<_> = attempts.iter().map(|attempt| attempt.outcome.clone()).collect();
    assert!(
        matches!(
            outcomes.as_slice(),
            [Some(OwnCopyTrashOutcome::Refused { .. }), Some(OwnCopyTrashOutcome::Moved)]
        ),
        "each attempt records its outcome: {attempts:#?}"
    );

    let fresh = world
        .library
        .calibration_review_adoption(&offer_source(&offer), &destination)
        .await
        .unwrap();
    let adopted = world.library.calibration_adopt(fresh.id, fresh.revision).await.unwrap();
    assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:#?}");
    assert_eq!(digest(&copy), offer.sha256, "copied, verified and registered");
}

/// STO-FR-04: only the copy `PlateVault` left moves. A file that took its path
/// since is refused by the review and stays byte-identical.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn an_own_copy_trash_review_refuses_a_file_that_replaced_the_copy() {
    let world = World::new().await;
    let (calibration, root) = calibration_location(&world).await;
    let (offer, dark) = offered_dark(&world).await;
    let review = world
        .library
        .calibration_review_adoption(&offer_source(&offer), &into_masters(&calibration))
        .await
        .unwrap();
    let copy = root.join("masters/masterDark_300s.fit");
    let probe = DriftAfterInstall {
        inner: platevault_core::library::InventoryProbe::default(),
        installed: copy.clone(),
        source: dark,
        fired: std::sync::atomic::AtomicBool::new(false),
    };
    let failed = Box::pin(world.library.catalog().adopt_master(review.id, review.revision, probe))
        .await
        .unwrap();
    fs::remove_file(&copy).unwrap();
    write(&copy, b"someone else's file");

    let bin = Arc::new(Bin { dir: world.temp.path().join("bin") });
    let error = world.library.calibration_review_own_copy_trash(failed.id, bin).await.unwrap_err();
    assert_eq!(error.code(), LibraryErrorCode::IdentityConflict, "{error}");
    assert_eq!(fs::read(&copy).unwrap(), b"someone else's file");
}

/// Two confirmations of one offer, reviewed for different destinations, overlap:
/// exactly one master registers; the other registers nothing.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn two_overlapping_confirmations_of_one_offer_register_one_master() {
    let world = World::new().await;
    let (calibration, _root) = calibration_location(&world).await;
    let (offer, _dark) = offered_dark(&world).await;
    let review_to = |name: &str| {
        let destination = AdoptionDestination {
            location_id: calibration.id,
            relative_path: native(&format!("masters/{name}.fit")),
        };
        let source = offer_source(&offer);
        let library = &world.library;
        async move { library.calibration_review_adoption(&source, &destination).await.unwrap() }
    };
    let first = review_to("first").await;
    let second = review_to("second").await;

    let (a, b) = tokio::join!(
        world.library.calibration_adopt(first.id, first.revision),
        world.library.calibration_adopt(second.id, second.revision),
    );

    let completed = [&a, &b]
        .iter()
        .filter(|outcome| matches!(outcome, Ok(op) if op.state == AdoptionState::Completed))
        .count();
    assert_eq!(completed, 1, "exactly one confirmation registers: {a:#?} {b:#?}");
    let registered = world
        .library
        .calibration_list_adoptions(Some(AdoptionState::Completed), 0, 50)
        .await
        .unwrap();
    assert_eq!(registered.len(), 1, "{registered:#?}");
}

/// Off unix every adoption review is refused before it touches a file, so Windows
/// keeps coverage of the refusal the gated tests above cannot exercise.
#[cfg(not(unix))]
#[tokio::test]
async fn an_offer_review_is_refused_where_master_adoption_is_unsupported() {
    let world = World::new().await;
    let (calibration, root) = calibration_location(&world).await;
    let (offer, _dark) = offered_dark(&world).await;

    let error = world
        .library
        .calibration_review_adoption(&offer_source(&offer), &into_masters(&calibration))
        .await
        .unwrap_err();
    assert_eq!(error.code(), LibraryErrorCode::SourceUnavailable, "{error}");
    assert!(error.to_string().contains("folder sync"), "{error}");
    assert!(!root.join("masters/masterDark_300s.fit").exists(), "nothing is written");
    assert_eq!(world.offers().await[0].state, MasterOfferState::Offered, "the offer stays");
}

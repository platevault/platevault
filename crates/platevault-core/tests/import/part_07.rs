// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

/// Red team r13 F1: a flat joins the accepted library raw set between the
/// Accept and Start. Start is a Conflict: the set moved since review.
#[tokio::test]
async fn start_conflicts_when_an_accepted_raw_set_gained_a_flat_after_review() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    flat(&fixture.captures.join("flats/F1_001.fits"), "Ha", "2026-04-09T21:00:00");
    index_captures(&fixture).await;
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let seq = preview.sessions[0].items[0];
    let shown = suggested_flat(&preview.sessions[0]);
    let f1 = shown.input_id.expect("premise: a library raw set");
    let accept = Some(ImportCalibrationChoice::Accept);
    let accepted = library
        .choose_import_calibration(
            preview.id,
            preview.revision,
            seq,
            InputKind::Flat,
            accept,
            Some(&shown),
        )
        .await
        .unwrap();
    flat(&fixture.captures.join("flats/F1_002.fits"), "Ha", "2026-04-09T21:00:05");
    index_captures(&fixture).await;
    assert_eq!(library.catalog().session(f1).await.unwrap().assets.len(), 2, "premise");

    let started = library.start_import(accepted.id, accepted.revision, ImportMode::Copy).await;
    let started = started.map(|view| view.state);
    assert!(matches!(started, Err(LibraryError::Conflict { .. })), "{started:?}");
    assert!(light_sessions(&fixture).await.is_empty(), "nothing was imported");
}

/// Astra r6 finding 1 (r7, the 19:56Z ruling): a master imported on A is
/// rewritten in place with another observation. The inode stays, the digest
/// changes, and no record chose a camera for the new bytes: it is adopted
/// with no camera, never on A.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn bytes_rewritten_in_place_inherit_no_camera() {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    let (_a, _b, calibration, original) = Box::pin(imported_master_on_a(&fixture)).await;
    let before = digest(&original);
    rewrite(&original);
    assert_ne!(digest(&original), before, "the bytes changed");
    fs::create_dir_all(fixture.calibration.join("adopted")).unwrap();
    let adopted = Box::pin(adopt_file_where(
        &library,
        calibration,
        |path| path.ends_with("master_dark_300s.fits") && !path.contains("adopted/"),
        "adopted/rewritten.fits",
    ))
    .await
    .expect("the rewritten master is indexed")
    .unwrap();
    assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:#?}");
    assert_eq!(stored_camera(&fixture, adopted.master_id.unwrap()).await, None);
}

/// Astra r6 finding 3 and r7 (r8, conductor 22:49Z): the records of a digest
/// chose A and B. After A's model changes so its header names only B, a
/// light of B is matched: the master is never suggested, pinned or offered
/// for Reassign, even though its row stores a camera.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn a_digest_in_conflict_is_never_offered() {
    // Astra's probe stored B on the master row; a second import choosing B is
    // the same conflict reached another way.
    for on_master_row in [true, false] {
        Box::pin(conflict_never_offered(on_master_row)).await;
    }
}

/// r8: a suggestion made before the records of its master's bytes came to
/// disagree is refused on confirm with the typed `CameraConflict`. The stored
/// suggestion stays for the user to resolve later, and every read the views
/// use shows the kind unresolved, so none offers its Confirm (Astra r8).
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn confirm_refuses_a_master_whose_digest_conflicts() {
    for on_master_row in [true, false] {
        Box::pin(confirm_refuses_conflict(on_master_row)).await;
    }
}

/// The user names one of the cameras of a conflict: the decision is a new
/// row, the listing stops showing the conflict and the master is offered to
/// the light of that camera. The wrong camera, an unknown master and a
/// master with no conflict are refused with typed reasons, and no row is
/// edited.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn naming_a_camera_resolves_the_conflict() {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    let (a, b, master_id) = Box::pin(adopted_master_in_conflict(&fixture, false, false)).await;
    retire_model(&library, &a).await;
    light(
        &fixture.captures.join("lights/light_1.fits"),
        Some("NGC7000"),
        "Ha",
        "2026-10-14T22:00:00",
    );
    scan_support::scan_to_end(&library, fixture.captures_id).await;
    let light = light_sessions(&fixture).await.remove(0).id;
    assert_eq!(listed_conflict(&fixture, master_id).await, BTreeSet::from([a.id, b.id]));
    assert!(!is_offered(&fixture, light, master_id).await, "a conflicted master is left out");

    let outside = library.resolve_master_camera(master_id, Uuid::new_v4()).await.unwrap_err();
    let LibraryError::MasterRefused { refusal, .. } = unscoped(&outside) else {
        panic!("{outside:?}");
    };
    assert_eq!(refusal.reason, MasterRefusalReason::CameraOutsideConflict);
    let unknown = library.resolve_master_camera(Uuid::new_v4(), b.id).await.unwrap_err();
    assert!(matches!(unscoped(&unknown), LibraryError::NotFound(_)), "{unknown:?}");
    assert_eq!(decisions(&fixture).await, 0, "a refusal records nothing");
    assert!(!is_offered(&fixture, light, master_id).await);

    library.resolve_master_camera(master_id, b.id).await.unwrap();
    assert_eq!(decisions(&fixture).await, 1);
    assert!(listed_conflict(&fixture, master_id).await.is_empty());
    assert!(is_offered(&fixture, light, master_id).await, "the master is matchable again");
    assert_eq!(stored_camera(&fixture, master_id).await, Some(a.id), "no record was edited");

    let again = library.resolve_master_camera(master_id, b.id).await.unwrap_err();
    let LibraryError::MasterRefused { refusal, .. } = unscoped(&again) else {
        panic!("{again:?}");
    };
    assert_eq!(refusal.reason, MasterRefusalReason::NoCameraConflict);
    assert_eq!(decisions(&fixture).await, 1);

    let mut conn = raw_catalog(&fixture).await;
    let edited = sqlx::query("UPDATE master_camera_decisions SET camera_id = camera_id")
        .execute(&mut conn)
        .await;
    assert!(edited.is_err(), "decisions are append-only");
    let removed = sqlx::query("DELETE FROM master_camera_decisions").execute(&mut conn).await;
    assert!(removed.is_err(), "decisions are append-only");
}

/// A record made after the decision that chooses another camera is a new
/// disagreement: the conflict shows again, the master is left out again, and
/// a second decision, appended beside the first, lifts it.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn a_record_after_the_decision_conflicts_again() {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    let (a, b, master_id) = Box::pin(adopted_master_in_conflict(&fixture, false, false)).await;
    retire_model(&library, &a).await;
    light(
        &fixture.captures.join("lights/light_1.fits"),
        Some("NGC7000"),
        "Ha",
        "2026-10-14T22:00:00",
    );
    scan_support::scan_to_end(&library, fixture.captures_id).await;
    let light = light_sessions(&fixture).await.remove(0).id;
    let sha = stored_digest(&fixture, master_id).await;
    library.resolve_master_camera(master_id, b.id).await.unwrap();
    assert!(is_offered(&fixture, light, master_id).await);

    later_choice(&fixture, &sha, a.id).await;
    assert_eq!(listed_conflict(&fixture, master_id).await, BTreeSet::from([a.id, b.id]));
    assert!(!is_offered(&fixture, light, master_id).await, "left out again");

    library.resolve_master_camera(master_id, b.id).await.unwrap();
    assert_eq!(decisions(&fixture).await, 2, "the first decision stays");
    assert!(listed_conflict(&fixture, master_id).await.is_empty());
    assert!(is_offered(&fixture, light, master_id).await);
}

// PR-justified: a master's digest alone decides its camera whatever the records and path spelling; nightly is too late for a wrong camera adoption.
/// r7 matrix (the 19:56Z ruling): (same or changed bytes) x (same path,
/// case-only path, new path) x (Chosen, Conflict, None). Only the digest
/// decides: the same bytes adopt on A, refuse on a conflict, or adopt with
/// no camera; changed bytes have a digest no record chose for, wherever
/// they sit, so they adopt with no camera.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn the_digest_alone_decides_the_camera_in_every_cell() {
    let places = [Place::Same, Place::CaseOnly, Place::New];
    for (at, records) in [Records::Chosen, Records::Conflict, Records::None].into_iter().enumerate()
    {
        for (place_at, place) in places.into_iter().enumerate() {
            for changed in [false, true] {
                // Sampled lane: each (records, changed) pair under one place,
                // the place rotating, 6 of the 18 cells.
                if !support::exhaustive() && (at + usize::from(changed)) % 3 != place_at {
                    continue;
                }
                // APFS folds case, so this cell's two files would be one.
                if cfg!(target_os = "macos") && matches!(place, Place::CaseOnly) {
                    continue;
                }
                let cell = format!("{records:?} {place:?} changed={changed}");
                Box::pin(master_matrix_cell(records, place, changed, &cell)).await;
            }
        }
    }
}

/// r10 review finding 1: a flat the import itself brings, accepted in
/// review, keeps its confirmation when recovery stops right after indexing
/// was recorded, through two more opens and two Retries.
#[cfg(unix)]
#[tokio::test]
async fn an_accepted_imported_flat_survives_recovery_stopped_after_indexing() {
    let indexing = indexing_step(false).await;
    let (fixture, import) = started_with_accepted_flat(false).await;
    stopped_run(&fixture, import, regression_check(indexing)).await;
    let catalog = fixture.temp.path().join("catalog.sqlite");
    // A recovery that runs through, to find the step after indexing.
    let (probe, probe_import) = started_with_accepted_flat(false).await;
    stopped_run(&probe, probe_import, regression_check(indexing)).await;
    Library::open_checked(&probe.temp.path().join("catalog.sqlite"), regression_check(0))
        .await
        .unwrap();
    let recovery = regression_steps();
    let after_indexed = 1 + recovery.iter().position(|step| step == "indexed").expect("indexed");
    let path = catalog.clone();
    let check = regression_check(after_indexed);
    let opened = tokio::spawn(async move { Library::open_checked(&path, check).await }).await;
    assert!(opened.is_err_and(|stopped| stopped.is_panic()), "recovery stopped");
    let mut reopened = Library::open(&catalog, None).await.unwrap();
    reopened = {
        drop(reopened);
        Library::open(&catalog, None).await.unwrap()
    };
    for _ in 0..2 {
        reopened.run_import(import, as_dyn(&fixture.trash())).await.unwrap();
    }
    let flat = light_flat(&reopened).await;
    assert!(
        matches!(flat, PinState::Pinned { origin: PinOrigin::Confirmed, .. }),
        "the accepted imported flat stays confirmed: {flat:?}"
    );
}

/// r10 review finding 2: a confirmation the catalog refuses to write during
/// recovery is not treated as applied; Retry applies it once the catalog
/// takes writes again.
#[cfg(unix)]
#[tokio::test]
async fn a_refused_confirmation_write_leaves_the_answer_to_retry() {
    let indexing = indexing_step(true).await;
    let (fixture, import) = started_with_accepted_flat(true).await;
    stopped_run(&fixture, import, regression_check(indexing)).await;
    let catalog = fixture.temp.path().join("catalog.sqlite");
    let raw = sqlx::SqlitePool::connect(&format!("sqlite://{}", catalog.display())).await.unwrap();
    sqlx::raw_sql(
        "CREATE TRIGGER refuse_pinned_insert BEFORE INSERT ON session_calibration_kinds \
         WHEN NEW.state = 'pinned' BEGIN SELECT RAISE(ABORT, 'refused'); END; \
         CREATE TRIGGER refuse_pinned_update BEFORE UPDATE ON session_calibration_kinds \
         WHEN NEW.state = 'pinned' BEGIN SELECT RAISE(ABORT, 'refused'); END;",
    )
    .execute(&raw)
    .await
    .unwrap();
    let recovered = Library::open(&catalog, None).await.unwrap();
    assert!(
        !matches!(light_flat(&recovered).await, PinState::Pinned { .. }),
        "the premise: the confirmation write was refused"
    );
    sqlx::raw_sql("DROP TRIGGER refuse_pinned_insert; DROP TRIGGER refuse_pinned_update;")
        .execute(&raw)
        .await
        .unwrap();
    raw.close().await;
    // The refusal is a settled outcome: the import settles, and Retry of
    // the answer applies it (r12 ruling 3).
    for _ in 0..2 {
        let state = recovered.import_operation(import).await.unwrap().state;
        if state == ImportState::Interrupted {
            recovered.run_import(import, as_dyn(&fixture.trash())).await.unwrap();
        }
    }
    let settled = recovered.import_operation(import).await.unwrap();
    assert_eq!(settled.state, ImportState::Settled);
    let refusal = item(&settled, "ha_001.fits").answer_refusals.clone();
    assert_eq!(refusal.len(), 1, "{refusal:?}");
    recovered.retry_import_answer(import, refusal[0].answer_seq).await.unwrap();
    let flat = light_flat(&recovered).await;
    assert!(
        matches!(flat, PinState::Pinned { origin: PinOrigin::Confirmed, .. }),
        "the refused confirmation applies on its Retry: {flat:?}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn every_run_fault_keeps_an_accepted_library_flat() {
    Box::pin(every_run_fault_ends_as_no_fault(true)).await;
}

#[cfg(unix)]
#[tokio::test]
async fn every_run_fault_keeps_an_accepted_imported_flat() {
    Box::pin(every_run_fault_ends_as_no_fault(false)).await;
}

#[cfg(unix)]
#[tokio::test]
async fn every_recovery_fault_keeps_an_accepted_library_flat() {
    Box::pin(every_recovery_fault_ends_as_no_fault(true)).await;
}

#[cfg(unix)]
#[tokio::test]
async fn every_recovery_fault_keeps_an_accepted_imported_flat() {
    Box::pin(every_recovery_fault_ends_as_no_fault(false)).await;
}

/// An answer the catalog cannot write is refused with its error; the
/// earlier answer and the preview stay as they were (LIB-FR-24).
#[cfg(unix)]
#[tokio::test]
async fn a_failed_answer_write_keeps_the_earlier_answer() {
    let fixture = Fixture::new().await;
    flat(&fixture.captures.join("flats/F1_001.fits"), "Ha", "2026-04-09T21:00:00");
    index_captures(&fixture).await;
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let seq = preview.sessions[0].items[0];
    let shown = suggested_flat(&preview.sessions[0]);
    let accepted = fixture
        .library
        .choose_import_calibration(
            preview.id,
            preview.revision,
            seq,
            InputKind::Flat,
            Some(ImportCalibrationChoice::Accept),
            Some(&shown),
        )
        .await
        .unwrap();
    let catalog = fixture.temp.path().join("catalog.sqlite");
    let raw = sqlx::SqlitePool::connect(&format!("sqlite://{}", catalog.display())).await.unwrap();
    sqlx::raw_sql(
        "CREATE TRIGGER refuse_answers BEFORE INSERT ON import_answers \
         BEGIN SELECT RAISE(ABORT, 'refused'); END;",
    )
    .execute(&raw)
    .await
    .unwrap();
    let refused = fixture
        .library
        .choose_import_calibration(
            preview.id,
            accepted.revision,
            seq,
            InputKind::Flat,
            Some(ImportCalibrationChoice::No),
            None,
        )
        .await;
    assert!(refused.is_err(), "the failed write is the answer: {refused:?}");
    let now = fixture.library.import_operation(preview.id).await.unwrap();
    assert_eq!(now.revision, accepted.revision, "nothing else changed");
    assert_eq!(
        item(&now, "ha_001.fits").calibration_choice,
        item(&accepted, "ha_001.fits").calibration_choice,
        "the earlier Accept stands"
    );
    for change in ["UPDATE import_answers SET items = '[]'", "DELETE FROM import_answers"] {
        assert!(sqlx::query(change).execute(&raw).await.is_err(), "{change}: append-only");
    }
    sqlx::raw_sql("DROP TRIGGER refuse_answers;").execute(&raw).await.unwrap();
    raw.close().await;
    let declined = fixture
        .library
        .choose_import_calibration(
            preview.id,
            accepted.revision,
            seq,
            InputKind::Flat,
            Some(ImportCalibrationChoice::No),
            None,
        )
        .await
        .unwrap();
    let answers = fixture.library.catalog().import_record(preview.id).await.unwrap().answers;
    assert_eq!(answers.iter().map(|answer| answer.seq).collect::<Vec<_>>(), [1, 2]);
    assert_eq!(
        item(&declined, "ha_001.fits").calibration_choice[0].choice,
        ImportCalibrationChoice::No,
        "a change is a new record"
    );
    let settings = fixture.library.catalog().writer_settings().await.unwrap();
    assert_eq!(settings.synchronous, 2, "an answer commits with the catalog writer, at FULL");
}

/// An answer a catalog written before the answers table kept in an item's
/// detail is copied in once, at open, and reads as before.
#[cfg(unix)]
#[tokio::test]
async fn an_answer_kept_in_item_detail_is_copied_in_once() {
    let fixture = Fixture::new().await;
    flat(&fixture.captures.join("flats/F1_001.fits"), "Ha", "2026-04-09T21:00:00");
    index_captures(&fixture).await;
    light(&fixture.card.join("ha_001.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = fixture.preview().await;
    let seq = preview.sessions[0].items[0];
    let legacy = ImportKindChoice {
        kind: InputKind::Flat,
        choice: ImportCalibrationChoice::Accept,
        reviewed: Some(suggested_flat(&preview.sessions[0])),
    };
    let catalog = fixture.temp.path().join("catalog.sqlite");
    let raw = sqlx::SqlitePool::connect(&format!("sqlite://{}", catalog.display())).await.unwrap();
    sqlx::query(
        "UPDATE import_items SET detail = json_set(detail, '$.calibrationChoice', json(?1)) \
         WHERE op_id = ?2 AND seq = ?3",
    )
    .bind(serde_json::to_string(&[&legacy]).unwrap())
    .bind(preview.id.to_string())
    .bind(i64::from(seq))
    .execute(&raw)
    .await
    .unwrap();
    raw.close().await;
    for open in 0..2 {
        let reopened = Library::open(&catalog, None).await.unwrap();
        let record = reopened.catalog().import_record(preview.id).await.unwrap();
        assert_eq!(record.answers.len(), 1, "open {open}: copied in once");
        let item = record.items.iter().find(|item| item.item.seq == seq).unwrap();
        assert_eq!(item.item.calibration_choice, std::slice::from_ref(&legacy), "open {open}");
    }
}

/// r11 review finding 1: the latest answer decides, so a pause between the
/// two lights leaves the session as the Move with no pause does.
#[cfg(unix)]
#[tokio::test]
async fn a_pause_between_a_no_and_a_later_answer_changes_nothing() {
    let whole = Box::pin(no_then_later_rejoining_one_session(false)).await;
    assert_eq!(whole, PinState::Unresolved, "Later, the latest answer, decides");
    let paused = Box::pin(no_then_later_rejoining_one_session(true)).await;
    assert_eq!(paused, whole, "the pause changes nothing");
}

/// r11 review finding 2: a catalog an r10 process left stopped right after
/// indexing an accepted flat, its answer still pending in the item detail
/// (r10 kept no answers table), keeps that Accept: upgrade copies it in
/// once and recovery applies it.
#[cfg(unix)]
#[tokio::test]
async fn an_answer_an_r10_run_left_pending_after_indexing_is_kept() {
    // The step after indexing was recorded, from a run that never stops.
    let (fixture, import) = started_with_accepted_flat(true).await;
    let ran = fixture
        .library
        .run_import_checked(import, as_dyn(&fixture.trash()), regression_check(0))
        .await
        .unwrap();
    assert_eq!(ran.state, ImportState::Settled);
    let indexed = 1 + regression_steps().iter().position(|step| step == "indexed").unwrap();

    let (fixture, import) = started_with_accepted_flat(true).await;
    let shown = fixture.library.import_operation(import).await.unwrap();
    let light = item(&shown, "ha_001.fits");
    let (seq, choice) = (light.seq, light.calibration_choice.clone());
    assert_eq!(choice.len(), 1, "the Accept");
    stopped_run(&fixture, import, regression_check(indexed)).await;
    let catalog = fixture.temp.path().join("catalog.sqlite");
    // The catalog as r10 left it: no answers table; the answer in the
    // item's detail, marked pending.
    let raw = sqlx::SqlitePool::connect(&format!("sqlite://{}", catalog.display())).await.unwrap();
    sqlx::raw_sql(
        "DROP TRIGGER IF EXISTS import_answer_outcomes_never_changed; \
         DROP TRIGGER IF EXISTS import_answer_outcomes_never_removed; \
         DROP TRIGGER IF EXISTS import_answers_applied_never_changed; \
         DROP TRIGGER IF EXISTS import_answers_applied_never_removed; \
         DROP TRIGGER IF EXISTS import_answers_never_changed; \
         DROP TRIGGER IF EXISTS import_answers_never_removed; \
         DROP TABLE IF EXISTS import_answer_outcomes; \
         DROP TABLE IF EXISTS import_answers_applied; \
         DROP TABLE import_answers;",
    )
    .execute(&raw)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE import_items SET detail = json_set(detail, '$.calibrationChoice', json(?1), \
         '$.answersPending', json('true')) WHERE op_id = ?2 AND seq = ?3",
    )
    .bind(serde_json::to_string(&choice).unwrap())
    .bind(import.to_string())
    .bind(i64::from(seq))
    .execute(&raw)
    .await
    .unwrap();
    let (state, indexed): (String, bool) = sqlx::query_as(
        "SELECT o.state, json_extract(i.detail, '$.indexed') FROM import_operations o \
         JOIN import_items i ON i.op_id = o.id WHERE o.id = ?1 AND i.seq = ?2",
    )
    .bind(import.to_string())
    .bind(i64::from(seq))
    .fetch_one(&raw)
    .await
    .unwrap();
    assert_eq!((state.as_str(), indexed), ("running", true), "the r10 boundary");
    raw.close().await;

    let upgraded = Library::open(&catalog, None).await.unwrap();
    for _ in 0..2 {
        upgraded.run_import(import, as_dyn(&fixture.trash())).await.unwrap();
    }
    let settled = upgraded.import_operation(import).await.unwrap();
    assert_eq!(settled.state, ImportState::Settled);
    let flat = light_flat(&upgraded).await;
    assert!(
        matches!(flat, PinState::Pinned { origin: PinOrigin::Confirmed, .. }),
        "the pending Accept stands: {flat:?}"
    );
    drop(upgraded);
    for open in 0..2 {
        let reopened = Library::open(&catalog, None).await.unwrap();
        let record = reopened.catalog().import_record(import).await.unwrap();
        assert_eq!(record.answers.len(), 1, "open {open}: copied in once");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn the_order_two_started_imports_run_in_changes_nothing() {
    let older_first = Box::pin(two_started_imports_answering_one_session(false)).await;
    assert_eq!(older_first, PinState::Unresolved, "Later, the latest answer, decides");
    assert_eq!(Box::pin(two_started_imports_answering_one_session(true)).await, older_first);
}

/// r11 review finding 3: a calibration write the catalog keeps refusing is
/// a settled outcome: every file indexed, the import settles (LIB-FR-24,
/// "Import never waits for calibration"), through any Retry.
#[cfg(unix)]
#[tokio::test]
async fn a_refused_calibration_write_never_holds_the_import() {
    let (fixture, import) = started_with_accepted_flat(true).await;
    let catalog = fixture.temp.path().join("catalog.sqlite");
    let raw = refuse_pins(&catalog).await;
    let ran = fixture.library.run_import(import, as_dyn(&fixture.trash())).await.unwrap();
    assert!(ran.items.iter().all(|item| item.indexed || item.excluded), "every file is in");
    let mut state = ran.state;
    for _ in 0..3 {
        if state != ImportState::Interrupted {
            break;
        }
        state = fixture.library.run_import(import, as_dyn(&fixture.trash())).await.unwrap().state;
    }
    assert_eq!(state, ImportState::Settled, "the refusal does not hold the import");
    assert!(
        !matches!(light_flat(&fixture.library).await, PinState::Pinned { .. }),
        "the premise: the write was refused"
    );
    raw.close().await;
}

/// r12 ruling 3: the refusal shows on its answer, recorded once; Retry of
/// that answer alone, once the catalog takes the write, applies it.
#[cfg(unix)]
#[tokio::test]
async fn a_refused_answer_shows_on_it_and_its_retry_applies_it() {
    let (fixture, import) = started_with_accepted_flat(true).await;
    let catalog = fixture.temp.path().join("catalog.sqlite");
    let raw = refuse_pins(&catalog).await;
    let ran = fixture.library.run_import(import, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(ran.state, ImportState::Settled);
    let refusals = item(&ran, "ha_001.fits").answer_refusals.clone();
    assert_eq!(refusals.len(), 1, "the refusal shows on its answer: {refusals:?}");
    assert!(refusals[0].reason.contains("refused"), "{refusals:?}");
    assert_eq!(refusals[0].kind, Some(InputKind::Flat));
    assert_eq!(refusals[0].code, LibraryErrorCode::PersistenceFailure, "typed: {refusals:?}");
    // Refused again: still one refusal, still settled.
    let again = fixture.library.retry_import_answer(import, refusals[0].answer_seq).await.unwrap();
    assert_eq!(item(&again, "ha_001.fits").answer_refusals, refusals);
    assert_eq!(again.state, ImportState::Settled);
    sqlx::raw_sql("DROP TRIGGER refuse_pinned_insert; DROP TRIGGER refuse_pinned_update;")
        .execute(&raw)
        .await
        .unwrap();
    raw.close().await;
    let retried =
        fixture.library.retry_import_answer(import, refusals[0].answer_seq).await.unwrap();
    assert!(item(&retried, "ha_001.fits").answer_refusals.is_empty(), "applied now");
    let flat = light_flat(&fixture.library).await;
    assert!(
        matches!(flat, PinState::Pinned { origin: PinOrigin::Confirmed, .. }),
        "the Retry applies the answer: {flat:?}"
    );
    let statuses = fixture.library.import_answer_statuses(import).await.unwrap();
    assert!(statuses.iter().all(|status| !status.outstanding()));
}

// PR-justified: two overlapping imports must end at the newer answer in every order, ordinary concurrency under ADR-0010; nightly is too late for a stale answer applied.
/// #2407 r13 proof: every order of start A, start B, run A, run B, lift the
/// refusal and Retry, for (No, Later), (No, Accept) and (Later, Accept),
/// ends at the newer answer, the target.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn every_schedule_of_two_answers_ends_at_the_newer_one() {
    let mut runs = tokio::task::JoinSet::new();
    let gate = Arc::new(tokio::sync::Semaphore::new(8));
    let mut count = 0;
    for (pair_at, pair) in
        [Pair::NoLater, Pair::NoAccept, Pair::LaterAccept].into_iter().enumerate()
    {
        for (at, schedule) in schedules().into_iter().enumerate() {
            // Sampled lane: every 45th schedule under one pair each, 12 of
            // the 540 runs. The full product runs when PV_EXHAUSTIVE is set.
            if !support::exhaustive() && at % 45 != pair_at * 15 {
                continue;
            }
            count += 1;
            let gate = Arc::clone(&gate);
            runs.spawn(async move {
                let _permit = gate.acquire_owned().await.unwrap();
                let shown = format!("{pair:?} {schedule:?}");
                (shown, Box::pin(run_schedule(pair, schedule)).await)
            });
        }
    }
    // The six steps have 180 orders. The sampled lane runs 4 under each pair.
    let expected = if support::exhaustive() { 3 * 180 } else { 12 };
    assert_eq!(count, expected, "every schedule of the six steps");
    let mut failed = Vec::new();
    while let Some(done) = runs.join_next().await {
        let (shown, result) = done.unwrap();
        if let Err(why) = result {
            failed.push(format!("{shown}: {why}"));
        }
    }
    failed.sort();
    assert!(failed.is_empty(), "{} of {count} schedules:\n{}", failed.len(), failed.join("\n"));
}

// ── Astra's r12 probes (review-2407-r12.md), as schedules ──
/// r12 finding 1: an older No never overrides a newer refused Accept.
#[cfg(unix)]
#[tokio::test]
async fn astra_r12_an_older_no_never_overrides_a_newer_refused_accept() {
    use RaceStep::{Lift, Retry, RunA, RunB, StartA, StartB};
    let ran = Box::pin(run_schedule(Pair::NoAccept, vec![StartA, StartB, RunB, RunA, Lift, Retry]));
    ran.await.unwrap();
}

/// r12 finding 2: once both finish, the later answer decides, whenever
/// either import started.
#[cfg(unix)]
#[tokio::test]
async fn astra_r12_start_timing_never_decides_no_versus_later() {
    use RaceStep::{Lift, Retry, RunA, RunB, StartA, StartB};
    for schedule in [
        vec![Lift, StartA, StartB, RunA, RunB, Retry],
        vec![Lift, StartA, RunA, StartB, RunB, Retry],
    ] {
        Box::pin(run_schedule(Pair::NoLater, schedule)).await.unwrap();
    }
}

/// r12 finding 3: a refusal a later answer outranks offers no Retry.
#[cfg(unix)]
#[tokio::test]
async fn astra_r12_an_outranked_refusal_offers_no_retry() {
    use RaceStep::{Lift, Retry, RunA, RunB, StartA, StartB};
    let ran = Box::pin(run_schedule(Pair::NoLater, vec![StartA, RunA, StartB, RunB, Lift, Retry]));
    ran.await.unwrap();
}

// PR-justified: a user decision made between or after two started imports must end every schedule (named orders kept in the sample); nightly is too late for an overwritten decision.
/// #2407 r13 proof, rule 2: a user's decision newer than both answers ends
/// every order of start A, start B, run A, run B and the decision (made once
/// a run has formed the session), for each pair of answers.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn a_newer_user_decision_ends_every_schedule() {
    use RaceStep::{Retry, RunA, RunB, StartA, StartB};
    let orders: Vec<Vec<RaceStep>> = schedules()
        .into_iter()
        .filter(|order| order[0] == RaceStep::Lift)
        .map(|order| order.into_iter().filter(|step| *step != RaceStep::Lift).collect::<Vec<_>>())
        .filter(|order| {
            let decided = order.iter().position(|step| *step == RaceStep::Retry).unwrap();
            order[..decided].iter().any(|step| matches!(step, RaceStep::RunA | RaceStep::RunB))
        })
        .collect();
    let named = [
        vec![StartA, StartB, RunA, Retry, RunB],
        vec![StartA, StartB, RunB, Retry, RunA],
        vec![StartA, StartB, RunA, RunB, Retry],
    ];
    for order in &named {
        assert!(orders.contains(order), "{order:?} is one of the orders");
    }
    let mut runs = tokio::task::JoinSet::new();
    // Each run holds a catalog and its files open: a few at a time.
    let gate = Arc::new(tokio::sync::Semaphore::new(4));
    let mut count = 0;
    for pair in [Pair::NoLater, Pair::NoAccept, Pair::LaterAccept] {
        for (at, order) in orders.iter().enumerate() {
            // Sampled lane: both imports started, the user's decision between
            // the two runs (in each order of the runs), the decision after both
            // runs, and every 6th order, each under every pair.
            if !support::exhaustive() && at % 6 != 0 && !named.contains(order) {
                continue;
            }
            count += 1;
            let order = order.clone();
            let gate = Arc::clone(&gate);
            runs.spawn(async move {
                let _permit = gate.acquire_owned().await.unwrap();
                let shown = format!("{pair:?} {order:?}");
                (shown, Box::pin(run_decided(pair, order)).await)
            });
        }
    }
    let mut failed = Vec::new();
    while let Some(done) = runs.join_next().await {
        let (shown, result) = done.unwrap();
        if let Err(why) = result {
            failed.push(format!("{shown}: {why}"));
        }
    }
    failed.sort();
    assert!(failed.is_empty(), "{} of {count} schedules:\n{}", failed.len(), failed.join("\n"));
}

/// #2407 r13 proof, rule 2 the other way: an answer given after the user's
/// decision outranks it, whatever it asks.
#[cfg(unix)]
#[tokio::test]
async fn a_newer_answer_outranks_an_older_user_decision() {
    for choice in [
        ImportCalibrationChoice::No,
        ImportCalibrationChoice::Later,
        ImportCalibrationChoice::Accept,
    ] {
        let fixture = Fixture::new().await;
        flat(&fixture.captures.join("flats/F1_001.fits"), "Ha", "2026-04-09T21:00:00");
        index_captures(&fixture).await;
        let library = Arc::clone(&fixture.library);
        let trash = fixture.trash();
        // A first import forms the session; the user then reassigns its
        // flat (for a later No) or declines it (for a Later or an Accept).
        let card = fixture.temp.path().join("share").join("a");
        light(&card.join("ha_a.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
        let preview = preview_of(&fixture, &card).await;
        let f1 = suggested_flat(&preview.sessions[0]).input_id.unwrap();
        let f1 = library.catalog().current_input(f1).await.unwrap();
        let started = library.start_import(preview.id, preview.revision, ImportMode::Copy).await;
        library.run_import(started.unwrap().id, as_dyn(&trash)).await.unwrap();
        let pair =
            if choice == ImportCalibrationChoice::No { Pair::NoLater } else { Pair::NoAccept };
        user_decides(&library, pair, f1).await.unwrap();
        // Then an answer in a second import's review, given after it.
        let card = fixture.temp.path().join("share").join("b");
        light(&card.join("ha_b.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:10:00");
        let preview = preview_of(&fixture, &card).await;
        let session = &preview.sessions[0];
        let shown = (choice == ImportCalibrationChoice::Accept).then(|| suggested_flat(session));
        let answered = library
            .choose_import_calibration(
                preview.id,
                preview.revision,
                session.items[0],
                InputKind::Flat,
                Some(choice),
                shown.as_ref(),
            )
            .await
            .unwrap();
        let started = library.start_import(answered.id, answered.revision, ImportMode::Copy).await;
        let ran = library.run_import(started.unwrap().id, as_dyn(&trash)).await.unwrap();
        assert_eq!(ran.state, ImportState::Settled, "{choice:?}");
        let flat_now = light_flat(&library).await;
        let ends = match choice {
            ImportCalibrationChoice::No => {
                matches!(flat_now, PinState::Declined { origin: DeclineOrigin::User })
            }
            ImportCalibrationChoice::Later => !matches!(
                flat_now,
                PinState::Declined { .. } | PinState::Pinned { origin: PinOrigin::Reassigned, .. }
            ),
            ImportCalibrationChoice::Accept => matches!(flat_now, PinState::Pinned { .. }),
        };
        assert!(ends, "{choice:?} after the user's decision: the flat reads {flat_now:?}");
    }
}

/// #2407 r2 merge with #2404, the guard's one loosening: an answer reaches a
/// library session its lights rejoined only while this import holds it. The
/// second import's No on the session its light rejoined, replayed once the
/// import no longer holds it, is refused and left unapplied on its item;
/// the session's flat is not written.
#[cfg(unix)]
#[tokio::test]
async fn an_answer_on_a_rejoined_session_this_import_does_not_hold_is_refused() {
    use platevault_core::import::AnswerState;
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let trash = fixture.trash();
    // A first import forms the session, with no answer.
    let card = fixture.temp.path().join("share").join("a");
    light(&card.join("ha_a.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:00:00");
    let preview = preview_of(&fixture, &card).await;
    let started = library.start_import(preview.id, preview.revision, ImportMode::Copy).await;
    library.run_import(started.unwrap().id, as_dyn(&trash)).await.unwrap();
    // A second import's light rejoins it, with No flats.
    let card = fixture.temp.path().join("share").join("b");
    light(&card.join("ha_b.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:10:00");
    let preview = preview_of(&fixture, &card).await;
    let no = Some(ImportCalibrationChoice::No);
    let seq = preview.sessions[0].items[0];
    let answered = library
        .choose_import_calibration(preview.id, preview.revision, seq, InputKind::Flat, no, None)
        .await
        .unwrap();
    let started = library.start_import(answered.id, answered.revision, ImportMode::Copy).await;
    let done = library.run_import(started.unwrap().id, as_dyn(&trash)).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    let (session_id, applied) = session_flat(&fixture).await;
    assert!(
        matches!(applied.flat, PinState::Declined { .. }),
        "premise: held while it ran, the No reached the rejoined session: {:?}",
        applied.flat
    );

    // The No not applied yet, the import Interrupted and holding nothing.
    let mut conn = raw_catalog(&fixture).await;
    let id = done.id.to_string();
    sqlx::query(
        "UPDATE session_calibration_kinds SET state = 'unresolved', input_session_id = NULL, \
         input_master_id = NULL, input_revision = NULL, pin = '{\"state\":\"unresolved\"}' \
         WHERE session_id = ?1 AND kind = 'flat'",
    )
    .bind(session_id.to_string())
    .execute(&mut conn)
    .await
    .unwrap();
    sqlx::query("DROP TRIGGER import_answer_outcomes_never_removed")
        .execute(&mut conn)
        .await
        .unwrap();
    sqlx::query(
        "DELETE FROM import_answer_outcomes WHERE answer_seq IN \
         (SELECT seq FROM import_answers WHERE op_id = ?1)",
    )
    .bind(&id)
    .execute(&mut conn)
    .await
    .unwrap();
    sqlx::query("DELETE FROM session_holds WHERE op_id = ?1")
        .bind(&id)
        .execute(&mut conn)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE import_operations SET state = 'interrupted', settled_at = NULL WHERE id = ?1",
    )
    .bind(&id)
    .execute(&mut conn)
    .await
    .unwrap();
    sqlx::Connection::close(conn).await.unwrap();

    let reopened = Library::open(&fixture.temp.path().join("catalog.sqlite"), None).await.unwrap();
    let (_, now) = session_flat(&fixture).await;
    assert!(matches!(now.flat, PinState::Unresolved), "not written: {:?}", now.flat);
    let statuses = reopened.import_answer_statuses(done.id).await.unwrap();
    let states: Vec<AnswerState> =
        statuses.iter().flat_map(|status| status.sessions.iter().map(|s| s.state)).collect();
    assert_eq!(states, [AnswerState::Refused], "{statuses:?}");
    assert_eq!(
        unapplied(&fixture, done.id, "ha_b.fits").await,
        [ImportDecisionKind::Calibration { input: InputKind::Flat }]
    );
}

/// #2407 r2 merge with #2404, ruling C: the user's Retry of a settled
/// import's refused answer reaches the session its light rejoined, but never
/// while another job holds it. B's Accept is refused, both imports settle,
/// the refusal lifts; with another job holding the session the Retry is
/// refused again and the flat is not written; once that hold is gone the
/// same Retry applies.
#[cfg(unix)]
#[tokio::test]
async fn a_retry_on_a_rejoined_session_another_job_holds_is_refused() {
    use RaceStep::{RunA, RunB, StartA, StartB};
    let (fixture, answered, _) = Box::pin(answer_both(Pair::NoAccept)).await;
    let library = Arc::clone(&fixture.library);
    let catalog = fixture.temp.path().join("catalog.sqlite");
    let raw = refuse_decisions(&catalog).await;
    let mut ids = [answered[0].id, answered[1].id];
    for step in [StartA, RunA, StartB, RunB] {
        Box::pin(take_step(&fixture, &answered, &mut ids, step)).await.unwrap();
    }
    lift_refusal(&raw).await;
    let refused = |library: Arc<Library>, id: Uuid| async move {
        let shown = library.import_operation(id).await.unwrap();
        shown.items.iter().flat_map(|item| &item.answer_refusals).any(offers_retry)
    };
    assert!(refused(Arc::clone(&library), ids[1]).await, "premise: B's Accept is refused");
    let sessions = light_sessions(&fixture).await;
    assert_eq!(sessions.len(), 1, "premise: B's light rejoined A's session");
    let session = sessions[0].id.to_string();

    // Another job holds the session.
    sqlx::query("INSERT INTO session_holds (session_id, op_id) VALUES (?1, ?2)")
        .bind(&session)
        .bind(ids[0].to_string())
        .execute(&raw)
        .await
        .unwrap();
    retry_shown(&library, &ids[1..]).await;
    let flat_now = light_flat(&library).await;
    assert!(!matches!(flat_now, PinState::Pinned { .. }), "not written: {flat_now:?}");
    assert!(refused(Arc::clone(&library), ids[1]).await, "still refused, Retry offered");

    // Control: the hold gone, the same Retry applies.
    sqlx::query("DELETE FROM session_holds WHERE session_id = ?1")
        .bind(&session)
        .execute(&raw)
        .await
        .unwrap();
    raw.close().await;
    retry_shown(&library, &ids[1..]).await;
    let flat_now = light_flat(&library).await;
    assert!(matches!(flat_now, PinState::Pinned { .. }), "applied: {flat_now:?}");
}

/// #2407 r2 merge with #2404, ruling G: an answer reaches a session its
/// lights rejoined only when every other member is a frame another import
/// indexed. A session a scan formed is refused, fail closed: the import's No
/// leaves its flat as it was and is recorded unapplied on the item.
#[cfg(unix)]
#[tokio::test]
async fn an_answer_on_a_rejoined_scan_formed_session_is_refused() {
    use platevault_core::import::AnswerState;
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    light(&fixture.captures.join("ha_scan.fits"), Some("NGC7000"), "Ha", "2026-04-12T21:50:00");
    index_captures(&fixture).await;
    assert_eq!(light_sessions(&fixture).await.len(), 1, "premise: a scan formed the session");
    let card = fixture.temp.path().join("share").join("b");
    light(&card.join("ha_b.fits"), Some("NGC7000"), "Ha", "2026-04-12T22:10:00");
    let preview = preview_of(&fixture, &card).await;
    let no = Some(ImportCalibrationChoice::No);
    let seq = preview.sessions[0].items[0];
    let answered = library
        .choose_import_calibration(preview.id, preview.revision, seq, InputKind::Flat, no, None)
        .await
        .unwrap();
    let started = library.start_import(answered.id, answered.revision, ImportMode::Copy).await;
    let done = library.run_import(started.unwrap().id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    let sessions = light_sessions(&fixture).await;
    assert_eq!(sessions.len(), 1, "premise: the light rejoined the scan's session");
    let (_, now) = session_flat(&fixture).await;
    assert!(!matches!(now.flat, PinState::Declined { .. }), "not written: {:?}", now.flat);
    let statuses = library.import_answer_statuses(done.id).await.unwrap();
    let states: Vec<AnswerState> =
        statuses.iter().flat_map(|status| status.sessions.iter().map(|s| s.state)).collect();
    assert_eq!(states, [AnswerState::Refused], "{statuses:?}");
    assert_eq!(
        unapplied(&fixture, done.id, "ha_b.fits").await,
        [ImportDecisionKind::Calibration { input: InputKind::Flat }]
    );
}

/// Import solves a light that has no sky angle, keeps the header angle of one
/// that has it, and never solves a calibration frame (astro_plan-z463y).
#[tokio::test]
async fn import_solves_only_lights_without_a_sky_angle() {
    let fixture = Fixture::new().await;
    let solver =
        Arc::new(FixedAngle { angle: 200.0, calls: std::sync::atomic::AtomicUsize::default() });
    fixture.library.set_plate_solver(Some(solver.clone()));
    let optics = [("RA", "83.8"), ("DEC", "-5.4"), ("FOCALLEN", "500"), ("XPIXSZ", "3.76")];
    let with = |name: &str, extra: &[(&str, &str)]| {
        let mut keywords = vec![
            ("IMAGETYP", "'LIGHT'"),
            ("FILTER", "'Ha'"),
            ("EXPTIME", "300"),
            ("DATE-OBS", "'2026-04-12T22:00:00'"),
            ("INSTRUME", CAMERA),
            ("OBJECT", "'M42'"),
        ];
        keywords.extend_from_slice(&optics);
        keywords.extend_from_slice(extra);
        frame(&fixture.card.join(name), &keywords);
    };
    with("unsolved.fits", &[]);
    with("header.fits", &[("OBJCTROT", "42")]);
    dark(&fixture.card.join("dark.fits"), "2026-04-12T21:00:00");

    let preview = fixture.preview().await;
    let trash = fixture.trash();
    fixture.run(&preview, ImportMode::Copy, &trash).await;

    // The solve runs after the import returns; wait for the angle to land.
    let mut angles = Vec::new();
    for _ in 0..100 {
        let lights = fixture.library.catalog().location_assets(fixture.captures_id).await.unwrap();
        angles = lights.iter().map(|asset| asset.effective.sky_rotation_deg).collect();
        angles.sort_by(|a: &Option<f64>, b| a.partial_cmp(b).unwrap());
        if angles == [Some(42.0), Some(200.0)] {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(angles, [Some(42.0), Some(200.0)], "header angle kept, missing one solved");
    assert_eq!(solver.calls.load(Ordering::Relaxed), 1, "one light needed a solve");
}

/// The setting turns the automatic solve off; the frame stays unknown.
#[tokio::test]
async fn import_does_not_solve_when_the_setting_is_off() {
    let fixture = Fixture::new().await;
    let solver =
        Arc::new(FixedAngle { angle: 200.0, calls: std::sync::atomic::AtomicUsize::default() });
    fixture.library.set_plate_solver(Some(solver.clone()));
    let record = fixture.library.workflow_settings().await.unwrap();
    let mut settings = record.settings;
    settings.plate_solve.auto = false;
    fixture.library.save_workflow_settings(record.revision, &settings).await.unwrap();
    let keywords = [
        ("IMAGETYP", "'LIGHT'"),
        ("EXPTIME", "300"),
        ("DATE-OBS", "'2026-04-12T22:00:00'"),
        ("INSTRUME", CAMERA),
        ("OBJECT", "'M42'"),
        ("RA", "83.8"),
        ("DEC", "-5.4"),
        ("FOCALLEN", "500"),
        ("XPIXSZ", "3.76"),
    ];
    frame(&fixture.card.join("unsolved.fits"), &keywords);

    let preview = fixture.preview().await;
    let trash = fixture.trash();
    fixture.run(&preview, ImportMode::Copy, &trash).await;
    tokio::time::sleep(Duration::from_millis(500)).await;

    let lights = fixture.library.catalog().location_assets(fixture.captures_id).await.unwrap();
    assert_eq!(lights.len(), 1);
    assert_eq!(lights[0].effective.sky_rotation_deg, None);
    assert_eq!(solver.calls.load(Ordering::Relaxed), 0);
}

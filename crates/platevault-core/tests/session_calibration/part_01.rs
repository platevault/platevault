// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

#[tokio::test]
async fn ingestion_records_light_calibration_and_matching_pins_it_once_the_rig_is_known() {
    let world = world(false).await;
    world.ingest(true, &calibration()).await;
    world.ingest(false, &lights()).await;
    let before = world.status().await;
    assert!(before.calibration.matching_pending, "recorded in the ingestion transaction");
    assert!(before.calibration.generation > 0);
    assert_eq!(
        before.calibration.unsettled_kinds(),
        [InputKind::Bias, InputKind::Dark, InputKind::Flat]
    );
    let dark = world.raw_set(DARKS[0]).await;
    let raw_dark =
        world.catalog().session_calibration(dark.id(), InventoryProbe::default()).await.unwrap();
    assert_eq!(raw_dark.calibration.generation, 0, "a calibration session has no record");

    let light = world.light().await.id;
    assert_eq!(world.library.match_pending_calibration().await.unwrap(), [light]);
    let matched = world.status().await;
    assert!(!matched.calibration.matching_pending);
    assert_eq!(pinned(&matched.calibration.dark), Some((dark, PinOrigin::Automatic)));
    assert_eq!(
        pinned(&matched.calibration.bias),
        Some((world.raw_set(BIAS[0]).await, PinOrigin::Automatic)),
        "a bias needs no exposure (CAL-AC-30)"
    );
    let flats = world.raw_set(FLATS[0]).await;
    assert_eq!(
        suggested(&matched.calibration.flat),
        Some(flats),
        "the lights' rig is not confirmed"
    );
    let frame = world.asset(true, DARKS[0]).await;
    assert_eq!(
        frame.fingerprint.content_sha256.as_deref(),
        Some(support::digest(&world.calibration.1.join(DARKS[0])).as_str()),
        "matching hashed and recorded what it pinned"
    );

    world.confirm_rig().await;
    assert!(world.status().await.calibration.matching_pending, "a rig confirmation matches again");
    world.library.match_pending_calibration().await.unwrap();
    let confirmed = world.status().await;
    assert_eq!(pinned(&confirmed.calibration.flat), Some((flats, PinOrigin::Automatic)));
    assert_eq!(confirmed.calibration.dark, matched.calibration.dark, "a pin is never replaced");
    assert_eq!(confirmed.needs, []);

    assert_eq!(world.library.match_pending_calibration().await.unwrap(), Vec::<Uuid>::new());
    assert_eq!(world.status().await.calibration.generation, confirmed.calibration.generation);
}

#[tokio::test]
async fn calibration_imported_later_fills_only_kinds_still_waiting() {
    let world = world(false).await;
    world.ingest(false, &lights()).await;
    world.confirm_rig().await;
    world.library.match_pending_calibration().await.unwrap();
    let waiting = world.status().await;
    assert_eq!(waiting.calibration.unsettled_kinds().len(), 3, "nothing to match yet");
    let light = world.light().await.id;
    world
        .catalog()
        .decline_calibration(&[(light, waiting.calibration.generation)], InputKind::Bias)
        .await
        .unwrap();

    world.ingest(true, &calibration()).await;
    assert!(world.status().await.calibration.matching_pending, "calibration arrived");
    world.library.match_pending_calibration().await.unwrap();
    let filled = world.status().await;
    assert_eq!(
        filled.calibration.bias,
        PinState::Declined { origin: DeclineOrigin::User },
        "a No is never replaced"
    );
    let dark = world.raw_set(DARKS[0]).await;
    assert_eq!(pinned(&filled.calibration.dark), Some((dark, PinOrigin::Automatic)));
    assert!(pinned(&filled.calibration.flat).is_some());

    let mut closer = calibration();
    closer.extend(frames(&CLOSER_DARKS, "DARK", None, 300.0, "2026-09-30"));
    world.ingest(true, &closer).await;
    world.library.match_pending_calibration().await.unwrap();
    assert_eq!(
        world.status().await.calibration.dark,
        filled.calibration.dark,
        "closer darks arriving later never replace the pin"
    );
}

/// CAL-FR-05: a No over many sessions is one transaction. A session it can't
/// take names itself as the refusal's identity, and no session takes the No.
#[tokio::test]
async fn a_no_over_many_sessions_names_the_session_it_refuses_and_declines_none() {
    let world = world(false).await;
    world.ingest(false, &lights()).await;
    world.confirm_rig().await;
    world.library.match_pending_calibration().await.unwrap();
    let before = world.status().await.calibration;
    let light = world.light().await.id;
    let unknown = Uuid::new_v4();
    let refused = world
        .catalog()
        .decline_calibration(&[(light, before.generation), (unknown, 1)], InputKind::Bias)
        .await
        .unwrap_err();
    let response = refused.response(None, None);
    assert_eq!(
        (response.code, response.identity),
        (LibraryErrorCode::NotFound, Some(unknown)),
        "{refused}"
    );
    assert_eq!(world.status().await.calibration, before, "the known session took no No");
}

/// CAL-FR-05, CAL-AC-26: a suggestion keeps the cautions it was offered with
/// after a reload, and the candidates read lists every input matching offers
/// for the kind, best first, without changing any pin.
#[tokio::test]
async fn a_suggestion_keeps_its_cautions_and_candidates_list_every_offer() {
    let world = world(false).await;
    let mut all = calibration();
    all.extend(frames(&FARTHER_DARKS, "DARK", None, 300.0, "2026-08-01"));
    world.ingest(true, &all).await;
    world.ingest(false, &lights()).await;
    world.library.match_pending_calibration().await.unwrap();
    let light = world.light().await.id;
    let before = world.status().await.calibration;
    let PinState::Suggested { target, cautions } = &before.flat else {
        panic!("the lights' rig is not confirmed: {:?}", before.flat);
    };
    assert!(!cautions.is_empty(), "a suggestion records why it is not pinned");

    let World { _temp, db, library, .. } = world;
    drop(library);
    let reopened = Library::open(&db, None).await.unwrap();
    let reloaded =
        reopened.catalog().session_calibration(light, InventoryProbe::default()).await.unwrap();
    assert_eq!(reloaded.calibration.flat, before.flat, "its cautions survive a reload");

    let flats = reopened.calibration_candidates(light, InputKind::Flat).await.unwrap();
    assert_eq!(flats.first().map(|offer| &offer.target.input), Some(&target.input));
    assert_eq!(flats[0].cautions, *cautions);
    let darks = reopened.calibration_candidates(light, InputKind::Dark).await.unwrap();
    assert_eq!(darks.len(), 2, "the pinned dark and the farther one: {darks:#?}");
    assert_eq!(Some(&darks[0].target.input), before.dark.target().map(|t| &t.input));
    for offer in &darks {
        offer.target.validate().expect("a candidate carries a target a pin could record");
    }
    let after =
        reopened.catalog().session_calibration(light, InventoryProbe::default()).await.unwrap();
    assert_eq!(after.calibration, reloaded.calibration, "reading changes no pin");
}

/// CAL-FR-05: a Choose pick is refused when the input's cautions are no
/// longer the ones the user reviewed, same input and same generation; the old
/// state stays, and the pick with the current cautions pins it.
#[tokio::test]
async fn a_pick_whose_reviewed_cautions_changed_keeps_the_old_pin() {
    let world = world(false).await;
    world.ingest(true, &calibration()).await;
    world.ingest(false, &lights()).await;
    world.library.match_pending_calibration().await.unwrap();
    let light = world.light().await.id;
    let before = world.status().await.calibration;
    let flats = world.library.calibration_candidates(light, InputKind::Flat).await.unwrap();
    let offer = flats.first().expect("a flat is offered").clone();
    assert!(!offer.cautions.is_empty(), "the offered flat is cautioned: {offer:#?}");

    // The user reviewed it with one caution fewer than it has now.
    let reviewed = &offer.cautions[1..];
    let refused = world
        .library
        .reassign_calibration(
            light,
            InputKind::Flat,
            offer.target.input,
            before.generation,
            Some(reviewed),
        )
        .await;
    assert!(matches!(refused, Err(LibraryError::Conflict { .. })), "{refused:?}");
    let kept = world.status().await.calibration;
    assert_eq!(kept, before, "the old state survives and the generation is unchanged");

    let taken = world
        .library
        .reassign_calibration(
            light,
            InputKind::Flat,
            offer.target.input,
            before.generation,
            Some(&offer.cautions),
        )
        .await
        .unwrap();
    assert_eq!(pinned(&taken.flat).map(|(input, _)| input), Some(offer.target.input));
}

/// CAL-FR-05: a tie that began after the user reviewed the top dark refuses
/// the pick, though the input and generation are the same.
#[tokio::test]
async fn a_pick_reviewed_before_a_ranking_tie_keeps_the_old_pin() {
    let world = world(false).await;
    world.ingest(true, &calibration()).await;
    world.ingest(false, &lights()).await;
    world.confirm_rig().await;
    world.library.match_pending_calibration().await.unwrap();
    let light = world.light().await.id;
    let reviewed = world.library.calibration_candidates(light, InputKind::Dark).await.unwrap();
    assert_eq!(reviewed.len(), 1, "one dark, no tie yet: {reviewed:#?}");

    // A distinct set the same distance from the light, on the other side.
    let mut tied = calibration();
    tied.extend(frames(&TIED_DARKS, "DARK", None, 300.0, "2026-10-12"));
    world.ingest(true, &tied).await;
    world.library.match_pending_calibration().await.unwrap();
    let darks = world.library.calibration_candidates(light, InputKind::Dark).await.unwrap();
    let top = &darks[0];
    assert!(top.cautions.contains(&MatchCaution::RankingTie), "{darks:#?}");
    let earlier = reviewed.iter().find(|offer| offer.target.input == top.target.input);
    let earlier = earlier.map_or(&[][..], |offer| &offer.cautions[..]);
    assert!(!earlier.contains(&MatchCaution::RankingTie));
    assert_pick_refused(&world, InputKind::Dark, top.target.input, earlier, &top.cautions).await;
}

/// CAL-FR-05: a tie the user reviewed that is gone refuses the pick.
#[tokio::test]
async fn a_pick_reviewed_with_a_ranking_tie_now_gone_keeps_the_old_pin() {
    let world = world(false).await;
    world.ingest(true, &calibration()).await;
    world.ingest(false, &lights()).await;
    world.library.match_pending_calibration().await.unwrap();
    let light = world.light().await.id;
    let flats = world.library.calibration_candidates(light, InputKind::Flat).await.unwrap();
    let offer = &flats[0];
    assert!(!offer.cautions.contains(&MatchCaution::RankingTie), "{offer:#?}");
    let mut reviewed = offer.cautions.clone();
    reviewed.push(MatchCaution::RankingTie);
    assert_pick_refused(&world, InputKind::Flat, offer.target.input, &reviewed, &offer.cautions)
        .await;
}

/// CAL-FR-05: one caution's value changed since the review refuses the pick;
/// the same cautions in another order are the same review and pin it.
#[tokio::test]
async fn a_pick_whose_reviewed_caution_changed_value_keeps_the_old_pin() {
    let world = world(false).await;
    world.ingest(true, &calibration()).await;
    world.ingest(false, &lights()).await;
    world.library.match_pending_calibration().await.unwrap();
    let light = world.light().await.id;
    let flats = world.library.calibration_candidates(light, InputKind::Flat).await.unwrap();
    let offer = flats[0].clone();
    let changed: Vec<MatchCaution> = offer
        .cautions
        .iter()
        .map(|caution| match caution {
            // The review settled one check that is unknown now, and left another open.
            MatchCaution::CriterionUnknown { criteria } => MatchCaution::CriterionUnknown {
                criteria: criteria
                    .iter()
                    .map(|id| {
                        if *id == CriterionId::Rotation {
                            CriterionId::RigVersion
                        } else {
                            CriterionId::Rotation
                        }
                    })
                    .collect(),
            },
            other => other.clone(),
        })
        .collect();
    assert_ne!(changed, offer.cautions, "one caution's value differs: {offer:#?}");
    assert_pick_refused(&world, InputKind::Flat, offer.target.input, &changed, &offer.cautions)
        .await;

    let before = world.status().await.calibration;
    let reordered: Vec<MatchCaution> = offer.cautions.iter().rev().cloned().collect();
    let taken = world
        .library
        .reassign_calibration(
            light,
            InputKind::Flat,
            offer.target.input,
            before.generation,
            Some(&reordered),
        )
        .await
        .unwrap();
    assert_eq!(pinned(&taken.flat).map(|(input, _)| input), Some(offer.target.input));
}

#[tokio::test]
async fn opening_the_library_matches_what_a_crash_left_pending() {
    let world = world(false).await;
    world.ingest(true, &calibration()).await;
    world.ingest(false, &lights()).await;
    assert!(world.status().await.calibration.matching_pending);
    let light = world.light().await.id;
    let World { _temp, db, library, .. } = world;
    drop(library);
    let reopened = Library::open(&db, None).await.unwrap();
    let status =
        reopened.catalog().session_calibration(light, InventoryProbe::default()).await.unwrap();
    assert!(!status.calibration.matching_pending, "matched on restart");
    assert!(pinned(&status.calibration.dark).is_some());
    let generation = status.calibration.generation;
    drop(reopened);
    let again = Library::open(&db, None).await.unwrap();
    let status =
        again.catalog().session_calibration(light, InventoryProbe::default()).await.unwrap();
    assert_eq!(status.calibration.generation, generation, "a second start changes nothing");
}

#[tokio::test]
async fn a_cameras_dont_use_darks_settles_new_sessions_as_no_darks() {
    let world = world(true).await;
    world.ingest(false, &lights()).await;
    world.confirm_rig().await;
    let status = world.status().await;
    assert_eq!(
        status.calibration.dark,
        PinState::Declined { origin: DeclineOrigin::CameraDefault },
        "settled in the confirmation, with no warning"
    );
    assert_eq!(status.calibration.bias, PinState::Unresolved);
    world.ingest(true, &calibration()).await;
    world.library.match_pending_calibration().await.unwrap();
    let matched = world.status().await;
    assert_eq!(matched.calibration.dark, status.calibration.dark, "no dark is matched over it");
    assert!(pinned(&matched.calibration.bias).is_some());
}

#[tokio::test]
async fn a_camera_default_never_replaces_a_pin_or_a_users_choice() {
    let world = world(true).await;
    world.ingest(true, &calibration()).await;
    world.ingest(false, &lights()).await;
    world.library.match_pending_calibration().await.unwrap();
    let matched = world.status().await.calibration;
    let dark = world.raw_set(DARKS[0]).await;
    assert_eq!(pinned(&matched.dark), Some((dark, PinOrigin::Automatic)), "pinned before the rig");
    let light = world.light().await.id;
    let bias = world
        .catalog()
        .decline_calibration(&[(light, matched.generation)], InputKind::Bias)
        .await
        .unwrap()
        .remove(0)
        .bias;
    world.confirm_rig().await;
    let confirmed = world.status().await.calibration;
    assert_eq!(confirmed.dark, matched.dark, "Don't use darks applies to waiting kinds only");
    assert_eq!(confirmed.bias, bias, "the user's No stays");
}

#[tokio::test]
async fn confirm_no_and_reassign_check_the_generation_the_user_saw() {
    let world = world(false).await;
    world.ingest(true, &calibration()).await;
    world.ingest(false, &lights()).await;
    world.library.match_pending_calibration().await.unwrap();
    let light = world.light().await.id;
    let seen = world.status().await.calibration;
    assert!(suggested(&seen.flat).is_some());
    let catalog = world.catalog();
    let stale = catalog
        .confirm_calibration(light, InputKind::Flat, seen.generation - 1, InventoryProbe::default())
        .await;
    assert!(matches!(stale, Err(LibraryError::Conflict { .. })), "{stale:?}");
    let confirmed = catalog
        .confirm_calibration(light, InputKind::Flat, seen.generation, InventoryProbe::default())
        .await
        .unwrap();
    assert_eq!(
        pinned(&confirmed.flat),
        Some((world.raw_set(FLATS[0]).await, PinOrigin::Confirmed))
    );
    assert!(confirmed.generation > seen.generation);

    let dark = world.raw_set(DARKS[0]).await;
    let wrong_kind = world
        .library
        .reassign_calibration(light, InputKind::Flat, dark, confirmed.generation, None)
        .await;
    assert!(matches!(wrong_kind, Err(LibraryError::InvalidInput(_))), "{wrong_kind:?}");
    let declined = catalog
        .decline_calibration(&[(light, confirmed.generation)], InputKind::Dark)
        .await
        .unwrap()
        .remove(0);
    assert_eq!(declined.dark, PinState::Declined { origin: DeclineOrigin::User });
    let reassigned = world
        .library
        .reassign_calibration(light, InputKind::Dark, dark, declined.generation, None)
        .await
        .unwrap();
    assert_eq!(pinned(&reassigned.dark), Some((dark, PinOrigin::Reassigned)), "over a No too");
}

/// J11 S6: a mis-assigned pin is replaced or removed outright. Removal returns
/// the kind to no input assigned, the session needs calibration again, the
/// history keeps the replaced and the removed pin, and no file changes.
#[tokio::test]
async fn removing_a_pin_leaves_the_kind_unassigned_and_the_history_keeps_each_pin() {
    let world = world(false).await;
    let mut calibration = calibration();
    calibration.extend(frames(&CLOSER_DARKS, "DARK", None, 300.0, "2026-09-30"));
    world.ingest(true, &calibration).await;
    world.ingest(false, &lights()).await;
    world.library.match_pending_calibration().await.unwrap();
    let light = world.light().await.id;
    let files = || {
        DARKS
            .iter()
            .chain(&CLOSER_DARKS)
            .map(|path| std::fs::read(world.calibration.1.join(path)).unwrap())
            .collect::<Vec<_>>()
    };
    let bytes = files();
    let seen = world.status().await.calibration;
    let wrong = world.raw_set(DARKS[0]).await;
    let right = world.raw_set(CLOSER_DARKS[0]).await;
    let first = world
        .library
        .reassign_calibration(light, InputKind::Dark, wrong, seen.generation, None)
        .await
        .unwrap();
    let replaced = world
        .library
        .reassign_calibration(light, InputKind::Dark, right, first.generation, None)
        .await
        .unwrap();
    assert_eq!(pinned(&replaced.dark), Some((right, PinOrigin::Reassigned)));

    let catalog = world.catalog();
    let stale = catalog.unassign_calibration(light, InputKind::Dark, first.generation).await;
    assert!(matches!(stale, Err(LibraryError::Conflict { .. })), "{stale:?}");
    let removed =
        catalog.unassign_calibration(light, InputKind::Dark, replaced.generation).await.unwrap();
    assert_eq!(removed.dark, PinState::Unresolved, "no dark is assigned");
    assert!(removed.generation > replaced.generation);
    let again = catalog.unassign_calibration(light, InputKind::Dark, removed.generation).await;
    assert!(matches!(again, Err(LibraryError::InvalidInput(_))), "{again:?}");
    let (queue, _) = world.waiting().await;
    assert!(queue.iter().any(|needs| needs.session_id == light), "{queue:?}");

    let changes = history(&world, light, InputKind::Dark).await;
    let tail: Vec<(Option<InputRef>, Option<InputRef>)> = changes[changes.len() - 3..]
        .iter()
        .map(|(before, after)| (before.target().map(|t| t.input), after.target().map(|t| t.input)))
        .collect();
    assert_eq!(
        tail,
        [
            (seen.dark.target().map(|t| t.input), Some(wrong)),
            (Some(wrong), Some(right)),
            (Some(right), None),
        ],
        "each change records the pin it replaced and the new one"
    );
    assert_eq!(changes.last().unwrap().1, PinState::Unresolved);
    let actors = actors(&world, light, InputKind::Dark).await;
    assert_eq!(
        actors[actors.len() - 3..],
        ["user", "user", "user"],
        "an assign, a replacement and a removal are each the user's"
    );
    assert_eq!(files(), bytes, "no calibration file changes");
}

/// J11 S6: every pin change writes exactly one history row, whoever makes it:
/// matching is "system", a removal the user asked for is "user", and a change
/// made straight in SQL, past the catalog's write path, is "unknown".
#[tokio::test]
async fn every_pin_change_writes_one_history_row_with_its_actor() {
    use sqlx::Connection as _;
    let world = world(false).await;
    let mut calibration = calibration();
    calibration.extend(frames(&CLOSER_DARKS, "DARK", None, 300.0, "2026-09-30"));
    world.ingest(true, &calibration).await;
    world.ingest(false, &lights()).await;
    world.library.match_pending_calibration().await.unwrap();
    let light = world.light().await.id;
    let matched = actors(&world, light, InputKind::Dark).await;
    assert_eq!(matched, ["system"], "matching pinned the dark once");

    let mut conn = sqlx::sqlite::SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new().filename(&world.db),
    )
    .await
    .unwrap();
    // The pinned row as matching left it, put back in SQL below.
    let pinned: (String, Option<String>, Option<String>, Option<i64>, String) = sqlx::query_as(
        "SELECT state, input_session_id, input_master_id, input_revision, pin \
         FROM session_calibration_kinds WHERE session_id = ?1 AND kind = 'dark'",
    )
    .bind(light.to_string())
    .fetch_one(&mut conn)
    .await
    .unwrap();
    conn.close().await.unwrap();

    let seen = world.status().await.calibration;
    world.catalog().unassign_calibration(light, InputKind::Dark, seen.generation).await.unwrap();
    assert_eq!(actors(&world, light, InputKind::Dark).await, ["system", "user"]);

    let mut conn = sqlx::sqlite::SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new().filename(&world.db),
    )
    .await
    .unwrap();
    let changed = sqlx::query(
        "UPDATE session_calibration_kinds SET state = ?2, input_session_id = ?3, \
         input_master_id = ?4, input_revision = ?5, pin = ?6 \
         WHERE session_id = ?1 AND kind = 'dark'",
    )
    .bind(light.to_string())
    .bind(&pinned.0)
    .bind(&pinned.1)
    .bind(&pinned.2)
    .bind(pinned.3)
    .bind(&pinned.4)
    .execute(&mut conn)
    .await
    .unwrap();
    assert_eq!(changed.rows_affected(), 1);
    conn.close().await.unwrap();
    assert_eq!(
        actors(&world, light, InputKind::Dark).await,
        ["system", "user", "unknown"],
        "the direct change is recorded once, its actor unknown"
    );
}

#[tokio::test]
async fn a_changed_pinned_flat_keeps_its_pin_and_waits_in_needs_calibration() {
    let world = world(false).await;
    world.ingest(true, &calibration()).await;
    world.ingest(false, &lights()).await;
    world.confirm_rig().await;
    world.library.match_pending_calibration().await.unwrap();
    let light = world.light().await.id;
    assert_eq!(world.catalog().needs_calibration(InventoryProbe::default()).await.unwrap(), []);
    let pinned_flat = world.status().await.calibration.flat;
    assert!(pinned(&pinned_flat).is_some());

    std::fs::write(world.calibration.1.join(FLATS[0]), "other bytes of another length").unwrap();
    index(
        &world.library,
        &world.calibration.0,
        &world.calibration.1,
        &calibration(),
        group_by_night,
    )
    .await;
    let drifted = world.status().await;
    assert_eq!(drifted.calibration.flat, pinned_flat, "the pin stays");
    assert_eq!(drifted.health.flat, PinHealth::Changed);
    let queue = world.catalog().needs_calibration(InventoryProbe::default()).await.unwrap();
    assert_eq!(
        queue,
        [SessionNeeds {
            session_id: light,
            needs: vec![CalibrationNeed::PinDrift {
                kind: InputKind::Flat,
                health: PinHealth::Changed
            }],
        }]
    );
    let counts = world.catalog().session_filter_counts(InventoryProbe::default()).await.unwrap();
    assert_eq!(counts.needs_calibration, 1);
}

/// LIB-AC-33 (astro_plan-15mt2): a pinned flat's recorded bytes return as a
/// new file, with a new inode and mtime. Matching after the re-index hashes
/// the drifted file, so the pin reads intact and the session leaves Needs
/// calibration; other bytes in its place stay changed.
#[tokio::test]
async fn a_pinned_flat_whose_recorded_bytes_return_as_a_new_file_is_intact() {
    let world = world(false).await;
    world.ingest(true, &calibration()).await;
    world.ingest(false, &lights()).await;
    world.confirm_rig().await;
    world.library.match_pending_calibration().await.unwrap();
    let light = world.light().await.id;
    let pinned_flat = world.status().await.calibration.flat;
    assert!(pinned(&pinned_flat).is_some());
    let path = world.calibration.1.join(FLATS[0]);
    let recorded = std::fs::read(&path).unwrap();
    let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
    let reindex = || async {
        index(
            &world.library,
            &world.calibration.0,
            &world.calibration.1,
            &calibration(),
            group_by_night,
        )
        .await;
        world.library.match_pending_calibration().await.unwrap();
    };

    let other: Vec<u8> = recorded.iter().rev().copied().collect();
    assert_ne!(other, recorded, "same length, other bytes");
    std::fs::write(&path, &other).unwrap();
    let edited = modified + std::time::Duration::from_secs(30);
    std::fs::File::options().write(true).open(&path).unwrap().set_modified(edited).unwrap();
    reindex().await;
    assert_eq!(world.status().await.health.flat, PinHealth::Changed, "other bytes");

    // A new file beside the old one, so it gets its own inode, then moved in
    // with a later mtime.
    let copy = path.with_extension("copy");
    std::fs::write(&copy, &recorded).unwrap();
    let later = modified + std::time::Duration::from_secs(60);
    std::fs::File::options().write(true).open(&copy).unwrap().set_modified(later).unwrap();
    std::fs::rename(&copy, &path).unwrap();
    assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), later);
    reindex().await;
    let restored = world.status().await;
    assert_eq!(restored.calibration.flat, pinned_flat, "the same flat stays pinned");
    assert_eq!(restored.health.flat, PinHealth::Intact, "the recorded bytes are back");
    // The digest is kept on the new observation, so the next read hashes nothing.
    let PinState::Pinned { target, .. } = &restored.calibration.flat else { unreachable!() };
    let mut kept = None;
    for file in &target.files {
        let asset = world.catalog().asset(file.asset_id.unwrap()).await.unwrap();
        if asset.relative_path.relative_path().unwrap() == std::path::Path::new(FLATS[0]) {
            kept = Some(asset.fingerprint.content_sha256 == Some(file.sha256.clone()));
        }
    }
    assert_eq!(kept, Some(true), "the restored flat keeps its digest");
    let queue = world.catalog().needs_calibration(InventoryProbe::default()).await.unwrap();
    assert!(queue.iter().all(|row| row.session_id != light), "{queue:?}");
}

#[tokio::test]
async fn an_unused_input_releases_its_sessions_and_a_used_one_is_refused() {
    let world = world(false).await;
    world.ingest(true, &calibration()).await;
    world.ingest(false, &lights()).await;
    world.library.match_pending_calibration().await.unwrap();
    let light = world.light().await.id;
    let dark = world.raw_set(DARKS[0]).await;
    let used = world.catalog().calibration_input_use(&dark).await.unwrap();
    assert_eq!(used, CalibrationInputUse { projects: Vec::new(), sessions: vec![light] });
    assert_eq!(world.catalog().release_calibration_input(&dark).await.unwrap(), [light]);
    let released = world.status().await.calibration;
    assert_eq!(released.dark, PinState::Unresolved, "it needs calibration again");
    assert!(released.matching_pending);

    let held = apply_support::world(ViewMode::Symlinks).await;
    let dark = held.session_of(&held.calibration, apply_support::DARKS[0]).await;
    let input = InputRef::RawSet { session_id: dark.id, grouping_revision: dark.grouping_revision };
    let used = held.catalog().calibration_input_use(&input).await.unwrap();
    assert_eq!(used.projects.len(), 1);
    assert_eq!(used.projects[0].name, apply_support::PROJECT);
    let refused = held.catalog().release_calibration_input(&input).await;
    assert!(
        matches!(&refused, Err(LibraryError::InvalidInput(message)) if message.contains(apply_support::PROJECT)),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_reassignment_shows_on_the_applied_project_and_writes_nothing_into_it() {
    let world = apply_support::world(ViewMode::Symlinks).await;
    world.apply().await;
    let catalog = world.catalog();
    assert_eq!(catalog.calibration_changes(world.project).await.unwrap(), []);
    let ha = world.session_of(&world.captures, apply_support::HA[0]).await.id;
    let before =
        catalog.session_calibration(ha, InventoryProbe::default()).await.unwrap().calibration;
    let revision = || async {
        let mut conn = world.conn().await;
        sqlx::query_scalar::<_, i64>("SELECT revision FROM projects WHERE id = ?1")
            .bind(world.project.to_string())
            .fetch_one(&mut conn)
            .await
            .unwrap()
    };
    let desired = revision().await;
    catalog.decline_calibration(&[(ha, before.generation)], InputKind::Dark).await.unwrap();
    let changes = catalog.calibration_changes(world.project).await.unwrap();
    assert_eq!(
        changes,
        [PendingChange::CalibrationChanged {
            session_id: ha,
            kind: InputKind::Dark,
            from: before.dark.settled().unwrap(),
            to: Some(SettledPin::Declined),
        }]
    );
    assert_eq!(changes[0].source(), ChangeSource::Library);
    assert_eq!(revision().await, desired, "nothing is written into the Project");
}

/// A Project keeps only settled sessions (PRJ-FR-09), so a pin of one of its
/// sessions is reassigned, never removed.
#[tokio::test]
async fn a_pin_of_a_session_in_a_project_is_not_removed() {
    let world = apply_support::world(ViewMode::Symlinks).await;
    world.apply().await;
    let catalog = world.catalog();
    let ha = world.session_of(&world.captures, apply_support::HA[0]).await.id;
    let before =
        catalog.session_calibration(ha, InventoryProbe::default()).await.unwrap().calibration;
    let kind = [InputKind::Dark, InputKind::Flat, InputKind::Bias]
        .into_iter()
        .find(|kind| matches!(before.kind(*kind), PinState::Pinned { .. }))
        .expect("the applied session has a pin");
    let refused = catalog.unassign_calibration(ha, kind, before.generation).await;
    assert!(
        matches!(&refused, Err(LibraryError::InvalidInput(reason)) if reason.contains("Project")),
        "{refused:?}"
    );
    let after =
        catalog.session_calibration(ha, InventoryProbe::default()).await.unwrap().calibration;
    assert_eq!(after, before, "the refusal changes nothing");
}

#[tokio::test]
async fn a_processing_master_offer_hidden_once_stays_a_candidate() {
    let world = apply_support::world(ViewMode::Symlinks).await;
    let catalog = world.catalog();
    let classification = Classification {
        kind: InputKind::Flat,
        master: Some(MasterEvidence {
            basis: MasterBasis::HeaderStackCount,
            stack_count: Some(20),
            detector: "test".into(),
        }),
    };
    let offer = catalog
        .offer_processing_master(
            world.project,
            &NativePath::from_path(Path::new("WBPP/master/masterFlat_Ha.xisf")),
            &"ab".repeat(32),
            &classification,
            None,
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(catalog.processing_master_candidates().await.unwrap(), std::slice::from_ref(&offer));
    let hidden = catalog.dismiss_processing_master(offer.id, &offer.sha256).await.unwrap();
    assert_eq!(hidden.state, MasterOfferState::Dismissed);
    assert!(hidden.decided_at.is_some());
    let offers = catalog.processing_master_offers(world.project).await.unwrap();
    assert_eq!(offers, std::slice::from_ref(&hidden));
    assert_eq!(
        catalog.processing_master_candidates().await.unwrap(),
        std::slice::from_ref(&hidden),
        "it stays listed in Calibration"
    );
    assert_eq!(
        catalog.dismiss_processing_master(offer.id, &offer.sha256).await.unwrap(),
        hidden,
        "once"
    );
    let restored =
        catalog.restore_processing_master(offer.id, &offer.sha256, &offer.path).await.unwrap();
    assert_eq!(restored.state, MasterOfferState::Offered);
    assert_eq!(catalog.processing_master_candidates().await.unwrap(), [restored]);
    assert!(catalog
        .restore_processing_master(offer.id, &"00".repeat(32), &offer.path)
        .await
        .is_err());
}

/// CAL-FR-25, LIB-FR-29: a calibration that ranks strictly above a session's
/// pin is a better match, however it arrived; a farther one and a tie are not.
/// Reading it never repins, and the session never waits in Needs calibration.
#[tokio::test]
async fn a_strictly_closer_dark_is_a_better_match_and_never_replaces_the_pin() {
    let world = world(false).await;
    world.ingest(true, &calibration()).await;
    world.ingest(false, &lights()).await;
    world.confirm_rig().await;
    world.library.match_pending_calibration().await.unwrap();
    let pin = world.status().await.calibration;
    assert_eq!(world.library.better_matches().await.unwrap(), [], "nothing else offered yet");

    let mut farther = calibration();
    farther.extend(frames(&FARTHER_DARKS, "DARK", None, 300.0, "2026-08-01"));
    world.ingest(true, &farther).await;
    world.library.match_pending_calibration().await.unwrap();
    assert_eq!(world.library.better_matches().await.unwrap(), [], "a farther dark is not better");

    // A distinct set the same distance from the light as the pin (11 days on
    // the other side) ranks equal: not better.
    let mut tied = farther.clone();
    tied.extend(frames(&TIED_DARKS, "DARK", None, 300.0, "2026-10-12"));
    world.ingest(true, &tied).await;
    world.library.match_pending_calibration().await.unwrap();
    assert_eq!(
        world.library.better_matches().await.unwrap(),
        [],
        "an equal-ranked set is not better"
    );

    let mut closer = tied.clone();
    closer.extend(frames(&CLOSER_DARKS, "DARK", None, 300.0, "2026-09-30"));
    // The same scan grows the pinned set by one frame, which advances its
    // revision; the pin still names the old one and is still ranked.
    closer.extend(frames(&[GROWN_DARK], "DARK", None, 300.0, "2026-09-20"));
    world.ingest(true, &closer).await;
    world.library.match_pending_calibration().await.unwrap();
    let better = world.library.better_matches().await.unwrap();
    let closer_set = world.raw_set(CLOSER_DARKS[0]).await;
    let light = world.light().await.id;
    let pinned = pin.dark.target().expect("the dark is pinned").clone();
    let grown = world.raw_set(DARKS[0]).await;
    assert_eq!(grown.id(), pinned.input.id(), "the same raw set");
    assert_ne!(grown.revision(), pinned.input.revision(), "adding a frame advanced it");
    assert_eq!(better.len(), 1, "{better:#?}");
    for offer in &better[0].better {
        offer.target.validate().expect("a hint carries a target a pin could record");
        assert!(offer.target.files.iter().all(|file| file.sha256.len() == 64), "{offer:#?}");
    }
    assert_eq!((better[0].session_id, better[0].kind), (light, InputKind::Dark));
    assert_eq!(better[0].pinned, pinned.input, "the recorded pin, at its own revision");
    assert_eq!(
        better[0].better.iter().map(|offer| offer.target.input).collect::<Vec<_>>(),
        [closer_set]
    );
    let after = world.status().await;
    assert_eq!(after.calibration.dark, pin.dark, "the pin stays");
    assert_eq!(
        after.calibration.dark.target().map(|target| (&target.input, &target.files)),
        Some((&pinned.input, &pinned.files)),
        "its revision and files stay: the new frame is not pinned"
    );
    let needs = world.catalog().needs_calibration(InventoryProbe::default()).await.unwrap();
    assert!(
        needs.iter().all(|queued| queued
            .needs
            .iter()
            .all(|need| matches!(need, CalibrationNeed::PinDrift { .. }))),
        "a better match adds no Needs calibration entry: {needs:?}"
    );

    // Reassign takes it; then nothing is better.
    world
        .library
        .reassign_calibration(
            light,
            InputKind::Dark,
            closer_set,
            after.calibration.generation,
            None,
        )
        .await
        .unwrap();
    assert_eq!(world.library.better_matches().await.unwrap(), []);
}

/// A frame a pinned flat set gained since it was pinned is not the pin's: its
/// rotation never makes a farther flat look better (production grouping).
#[tokio::test]
async fn a_grown_flat_set_is_ranked_by_its_recorded_files_only() {
    let margins = FramingMargins::default();
    let world = world(false).await;
    let mut scan = calibration();
    world.ingest_with(true, &scan, Intake(&margins)).await;
    world.ingest_with(false, &lights(), Intake(&margins)).await;
    world.confirm_rig().await;
    world.library.match_pending_calibration().await.unwrap();
    let pin = world.status().await.calibration;
    let pinned = pin.flat.target().expect("the flat is pinned").clone();
    assert_eq!(pinned.input, world.raw_set(FLATS[0]).await);
    assert_eq!(world.library.better_matches().await.unwrap(), [], "nothing else offered yet");

    // A flat a day farther from the light, at the same 10°: not better.
    scan.extend(frames(&[EARLIER_FLAT], "FLAT", Some("Ha"), 2.0, "2026-09-30"));
    world.ingest_with(true, &scan, Intake(&margins)).await;
    world.library.match_pending_calibration().await.unwrap();
    assert_eq!(world.library.better_matches().await.unwrap(), [], "a farther flat is not better");

    // The pinned set gains a frame at 13°. The pin never held it.
    let mut turned = frames(&[GROWN_FLAT], "FLAT", Some("Ha"), 2.0, "2026-10-01");
    turned[0].1.mechanical_rotation_deg = Some(13.0);
    scan.extend(turned);
    world.ingest_with(true, &scan, Intake(&margins)).await;
    world.library.match_pending_calibration().await.unwrap();
    let grown = world.raw_set(GROWN_FLAT).await;
    assert_eq!(grown.id(), pinned.input.id(), "the frame joined the pinned set");
    assert_ne!(grown.revision(), pinned.input.revision(), "adding a frame advanced it");
    assert_eq!(
        world.library.better_matches().await.unwrap(),
        [],
        "the new frame's angle does not count against the pin"
    );
    let after = world.status().await;
    assert_eq!(after.calibration.flat, pin.flat, "the pin stays");
}

/// A quality mark changes a raw set's listing, not its grouping revision. A
/// frame marked Unusable when the flat was pinned is not the pin's, so
/// clearing the mark never makes a farther flat look better.
#[tokio::test]
async fn clearing_a_quality_mark_never_counts_against_the_pin() {
    let margins = FramingMargins::default();
    let world = world(false).await;
    let mut scan = calibration();
    scan.extend(frames(&[EARLIER_FLAT], "FLAT", Some("Ha"), 2.0, "2026-09-30"));
    let mut turned = frames(&[GROWN_FLAT], "FLAT", Some("Ha"), 2.0, "2026-10-01");
    turned[0].1.mechanical_rotation_deg = Some(13.0);
    scan.extend(turned);
    world.ingest_with(true, &scan, Intake(&margins)).await;
    let mark = |asset: Asset| ExpectedAsset {
        asset_id: asset.id,
        decision_revision: asset.decision_revision,
        fingerprint: asset.fingerprint,
    };
    let frame = world.asset(true, GROWN_FLAT).await;
    world
        .catalog()
        .set_quality(&[mark(frame)], Quality::Unusable, InventoryProbe::default())
        .await
        .unwrap();
    world.ingest_with(false, &lights(), Intake(&margins)).await;
    world.confirm_rig().await;
    world.library.match_pending_calibration().await.unwrap();
    let pin = world.status().await.calibration;
    let pinned = pin.flat.target().expect("the flat is pinned").clone();
    assert_eq!(pinned.input, world.raw_set(FLATS[0]).await);
    assert_eq!(pinned.files.len(), 2, "the Unusable frame is not pinned");
    assert_eq!(world.library.better_matches().await.unwrap(), [], "a farther flat is not better");

    // Clear the mark without a rescan: the frame is listed again at 13°.
    let frame = world.asset(true, GROWN_FLAT).await;
    world
        .catalog()
        .set_quality(&[mark(frame)], Quality::Unreviewed, InventoryProbe::default())
        .await
        .unwrap();
    assert_eq!(
        world.raw_set(GROWN_FLAT).await,
        pinned.input,
        "the frame is back in the pinned set at the same revision"
    );
    assert_eq!(
        world.library.better_matches().await.unwrap(),
        [],
        "the unmarked frame's angle does not count against the pin"
    );
    let after = world.status().await.calibration;
    assert_eq!(after.flat, pin.flat, "the pin stays");
    assert_eq!(after.flat.target().unwrap().files.len(), 2);
}

/// LIB-AC-42, CAL-FR-16/19/25 (astro_plan-sydyp): Hide and Restore of a flat
/// master. Restore matches the session that waits for a flat at once. The
/// session pinned to the raw flats keeps its pin, gets the master as a better
/// match, and enters neither Needs calibration nor any issue count. Hiding the
/// master again takes the hint away.
#[cfg(unix)]
#[tokio::test]
#[allow(clippy::too_many_lines, reason = "one scenario: hide, restore and hide again")]
async fn restoring_a_hidden_flat_master_matches_the_waiting_and_hints_the_pinned() {
    const WAITING: [&str; 2] = ["2026-10-03/Ha_001.fits", "2026-10-03/Ha_002.fits"];

    let world = world(false).await;
    world.ingest(true, &calibration()).await;
    world.ingest(false, &lights()).await;
    world.confirm_rig().await;
    world.library.match_pending_calibration().await.unwrap();
    let pinned_light = world.light().await.id;
    let raw_flats = world.raw_set(FLATS[0]).await;
    let pin = world.status().await.calibration.flat;
    assert_eq!(pinned(&pin).map(|(input, _)| input), Some(raw_flats), "P takes the raw flats");

    let master = Box::pin(adopt_flat_master(&world)).await;

    // Hide it before any session uses it; then the waiting lights arrive.
    assert!(world.library.hide_master(master).await.unwrap().is_empty(), "no session used it yet");
    let mut all_lights = lights();
    all_lights.extend(frames(&WAITING, "LIGHT", Some("Ha"), 300.0, "2026-10-03"));
    world.ingest(false, &all_lights).await;
    let waiting = session_of(&world, WAITING[0]).await;
    world.catalog().confirm_equipment(&[expected_session(&waiting)], world.rig.id).await.unwrap();
    world.library.match_pending_calibration().await.unwrap();
    let waiting_flat = || world.flat_of(waiting.id);
    assert_eq!(
        suggested(&waiting_flat().await),
        Some(raw_flats),
        "the raw flats are two nights away: only suggested while the master is hidden"
    );
    assert_eq!(world.library.better_matches().await.unwrap(), [], "a hidden master is not offered");
    assert_eq!(world.status().await.calibration.flat, pin, "P keeps its pin");

    let hidden = world.library.issues().await.unwrap();
    assert_eq!(
        library_counts(&hidden),
        [(IssueKind::NeedsTarget, 2), (IssueKind::NeedsCalibration, 1)],
        "hidden: only the waiting session is Needs calibration, no NotInProject"
    );
    world.library.restore_master(master).await.unwrap();

    let matched = waiting_flat().await;
    assert!(
        matches!(pinned(&matched), Some((InputRef::Master { master_id, .. }, _)) if master_id == master),
        "Restore matched the waiting session to the master with no later call: {matched:?}"
    );
    assert_eq!(world.status().await.calibration.flat, pin, "F1 stays pinned to P");
    let better = world.library.better_matches().await.unwrap();
    assert_eq!(better.len(), 1, "{better:#?}");
    assert_eq!((better[0].session_id, better[0].kind), (pinned_light, InputKind::Flat));
    assert_eq!(better[0].pinned, raw_flats, "the hint names the pin it would replace");
    assert!(
        matches!(
            better[0].better.iter().map(|offer| offer.target.input).collect::<Vec<_>>()[..],
            [InputRef::Master { master_id, .. }] if master_id == master
        ),
        "F2 is the better match for P: {better:#?}"
    );
    let restored = world.library.issues().await.unwrap();
    assert_eq!(
        issues_but_calibration(&restored),
        issues_but_calibration(&hidden),
        "a restore changes no library count and no other issue row"
    );
    assert_eq!(
        library_counts(&restored),
        [(IssueKind::NeedsTarget, 2)],
        "restore clears the waiting count and adds no library count"
    );
    assert_eq!(world.waiting().await, (Vec::new(), 0), "P is not waiting");
    assert!(
        restored
            .issues
            .iter()
            .all(|issue| !matches!(issue.owner, IssueOwner::Session { id } if id == pinned_light)),
        "a better match is no issue on P: {restored:#?}"
    );

    assert_eq!(
        world.library.hide_master(master).await.unwrap(),
        [waiting.id],
        "Hide releases the session that took the master"
    );
    assert_eq!(world.library.better_matches().await.unwrap(), [], "the hint for P is gone");
    assert_eq!(world.status().await.calibration.flat, pin, "P still keeps its pin");
    assert_eq!(
        world.library.issues().await.unwrap(),
        hidden,
        "hiding again restores the issue view exactly as it was while hidden"
    );
}

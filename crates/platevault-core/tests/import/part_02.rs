// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

#[tokio::test]
async fn review_shows_the_framing_split_and_merges_and_resplits_before_anything_is_written() {
    let fixture = Fixture::new().await;
    flip_night(&fixture.card);
    for index in 0..2_u32 {
        let path = fixture.card.join(format!("short/NGC7000_Ha_120s_{index}.fits"));
        Pointed::at(130 + index).exposure(120).write(&path);
    }
    let library = &fixture.library;

    let preview = fixture.preview().await;

    let long: Vec<&ImportSession> =
        preview.sessions.iter().filter(|s| s.exposure_seconds == Some(300.0)).collect();
    let (first, second) = (long[0], long[1]);
    assert_eq!(long.len(), 2, "the flip does not split; the shifted framing does");
    assert_eq!((first.framing, first.items.len()), (Some(1), 8));
    assert_eq!((second.framing, second.items.len()), (Some(2), 4), "\"· framing 2\"");
    assert_eq!(first.key, second.key);
    assert_eq!(first.filter.as_deref(), Some("Ha"));
    assert_eq!(first.object.as_deref(), Some("NGC7000"));
    assert_eq!(first.night.map(|night| night.to_string()).as_deref(), Some("2026-10-14"));
    let short = preview.sessions.iter().find(|s| s.exposure_seconds == Some(120.0)).unwrap();
    assert_eq!(short.items.len(), 2, "exposure still splits");

    let refused = library
        .merge_import_sessions(preview.id, preview.revision, &[first.items[0], short.items[0]])
        .await;
    assert!(
        matches!(refused, Err(LibraryError::InvalidInput(_))),
        "sessions of two exposures never merge: {refused:?}"
    );
    let merged = library
        .merge_import_sessions(preview.id, preview.revision, &[first.items[0], second.items[2]])
        .await
        .unwrap();
    let merged_long: Vec<_> =
        merged.sessions.iter().filter(|s| s.exposure_seconds == Some(300.0)).collect();
    assert_eq!(merged_long.len(), 1, "the review shows one session");
    assert_eq!((merged_long[0].items.len(), merged_long[0].merged), (12, true));
    assert!(merged.revision > preview.revision);
    let stale = library.resplit_import_session(preview.id, preview.revision, first.items[0]).await;
    assert!(matches!(stale, Err(LibraryError::Conflict { .. })), "{stale:?}");

    let resplit =
        library.resplit_import_session(merged.id, merged.revision, second.items[0]).await.unwrap();
    assert_eq!(session_sizes(&resplit), session_sizes(&preview), "the two sessions return");
    let nothing =
        library.resplit_import_session(resplit.id, resplit.revision, first.items[0]).await;
    assert!(matches!(nothing, Err(LibraryError::InvalidInput(_))), "{nothing:?}");

    assert!(files_below(&fixture.captures).is_empty(), "nothing is written before Start");
    let sessions = library.catalog().list_sessions(&SessionQuery::default()).await.unwrap();
    assert!(sessions.is_empty(), "no session exists before the import is confirmed");
}

#[tokio::test]
async fn intake_creates_the_sessions_review_showed() {
    let fixture = Fixture::new().await;
    flip_night(&fixture.card);
    let preview = fixture.preview().await;

    let done = fixture.run(&preview, ImportMode::Copy, &fixture.trash()).await;

    assert_eq!(done.state, ImportState::Settled);
    let sessions = light_sessions(&fixture).await;
    let shape: Vec<(Option<u32>, usize)> = sessions
        .iter()
        .map(|session| (session.framing.as_ref().map(|f| f.ordinal), session.asset_ids.len()))
        .collect();
    assert_eq!(shape, [(Some(1), 8), (Some(2), 4)], "one session per framing (LIB-AC-31)");
}

#[tokio::test]
async fn a_merge_made_in_review_sets_the_session_intake_creates() {
    let fixture = Fixture::new().await;
    flip_night(&fixture.card);
    let preview = fixture.preview().await;
    let seqs: Vec<u32> = preview.sessions.iter().map(|session| session.items[0]).collect();
    let merged =
        fixture.library.merge_import_sessions(preview.id, preview.revision, &seqs).await.unwrap();

    let done = fixture.run(&merged, ImportMode::Copy, &fixture.trash()).await;

    assert_eq!(done.state, ImportState::Settled);
    let sessions = light_sessions(&fixture).await;
    assert_eq!(sessions.len(), 1, "the merged session, not the split");
    assert_eq!(sessions[0].asset_ids.len(), 12);
    let framing = sessions[0].framing.as_ref().unwrap();
    assert!(framing.label.is_some(), "the merge is recorded on the frames");
    let assets = fixture.library.catalog().location_assets(fixture.captures_id).await.unwrap();
    assert!(assets.iter().all(|asset| asset.effective.framing_label == framing.label));
    assert!(assets.iter().all(|asset| asset.observed.framing_label.is_none()));
}

#[tokio::test]
async fn several_pointing_matches_keep_unclassified_and_recommend_the_nearest() {
    let fixture = Fixture::new().await;
    // Designation order is the reverse of distance, so only the ranking
    // by field-centre separation recommends "Zeta Near".
    let near = saved_target_north(&fixture.library, "Zeta Near", 1.0).await;
    saved_target_north(&fixture.library, "Alpha Far", 4.0).await;
    for minute in 0..2_u32 {
        Pointed::at(minute).write(&fixture.card.join(format!("lights/both_{minute}.fits")));
    }

    let preview = fixture.preview().await;

    let [session] = preview.sessions.as_slice() else { panic!("{:?}", preview.sessions) };
    assert_eq!(session.target, None, "Unclassified stays preselected");
    assert!(!session.target_chosen);
    let recommended = session.recommended.as_ref().expect("the nearer Target is recommended");
    assert_eq!((recommended.id, recommended.designation.as_str()), (near.id, "Zeta Near"));
    for light in &preview.items {
        // Nothing files under a recommended Target: `{target}` is left out.
        let name = Path::new(&light.relative_path.display()).file_name().unwrap().to_owned();
        let expected = rel(&format!("Ha/2026-10-14/light/{}", name.to_string_lossy()));
        assert_eq!(destination_text(light), expected.display());
        assert_eq!(light.target_id, None);
    }

    let chosen = fixture
        .library
        .choose_import_target(preview.id, preview.revision, session.items[0], Some(recommended.id))
        .await
        .unwrap();
    assert_eq!(chosen.sessions[0].target.as_ref().map(|target| target.id), Some(near.id));
    assert!(chosen.items.iter().all(|light| destination_text(light).starts_with("Zeta Near")));
}

#[tokio::test]
async fn a_pointed_session_is_prefilled_with_the_target_its_pointing_matches() {
    let fixture = Fixture::new().await;
    let target = saved_target_at_the_pointing(&fixture.library).await;
    for minute in 0..3_u32 {
        let path = fixture.card.join(format!("lights/M31_Ha_{minute}.fits"));
        Pointed::at(minute).object("M31").write(&path);
    }

    let preview = fixture.preview().await;

    let [session] = preview.sessions.as_slice() else { panic!("{:?}", preview.sessions) };
    let prefilled = session.target.as_ref().expect("the pointing matches the saved Target");
    assert_eq!((prefilled.id, prefilled.designation.as_str()), (target.id, "Pelican West"));
    assert!(!session.target_chosen, "prefilled, not chosen");
    assert_eq!(session.object.as_deref(), Some("M31"), "OBJECT is shown, only as a hint");
    for light in &preview.items {
        assert!(
            destination_text(light).starts_with(&rel("Pelican West/Ha/2026-10-14/light").display()),
            "{{target}} is the Target, never OBJECT: {}",
            destination_text(light)
        );
        assert_eq!(light.fallbacks, []);
    }

    fixture.run(&preview, ImportMode::Copy, &fixture.trash()).await;
    assert_eq!(confirmed_targets(&fixture).await, [(3, Some(target.id))], "filed under it");
}

#[tokio::test]
async fn a_session_with_no_pointing_or_no_match_imports_under_unclassified() {
    let fixture = Fixture::new().await;
    // No Target lies in these lights' field, and OBJECT names a seed Target.
    for minute in 0..2_u32 {
        Pointed::at(minute).write(&fixture.card.join(format!("pointed_{minute}.fits")));
    }
    light(&fixture.card.join("plain_1.fits"), Some("NGC7000"), "OIII", "2026-10-14T23:00:00");
    light(&fixture.card.join("plain_2.fits"), Some("NGC7000"), "OIII", "2026-10-14T23:05:00");

    let preview = fixture.preview().await;

    assert_eq!(preview.sessions.len(), 2);
    for session in &preview.sessions {
        assert_eq!(session.target, None, "Unclassified is preselected: {session:?}");
        assert!(!session.target_chosen, "and no Target is chosen");
        assert_eq!(session.object.as_deref(), Some("NGC7000"), "OBJECT stays a hint");
    }
    for light in &preview.items {
        // OBJECT names no folder: `{target}` is left out.
        let name = Path::new(&light.relative_path.display()).file_name().unwrap().to_owned();
        let name = name.to_string_lossy();
        let filter = if name.starts_with("plain") { "OIII" } else { "Ha" };
        let expected = rel(&format!("{filter}/2026-10-14/light/{name}"));
        assert_eq!(destination_text(light), expected.display());
        assert_eq!(light.fallbacks, [], "the missing Target is left out, not a fallback");
    }
    assert_eq!(preview.summary.ready, 4, "Import is available with no Target chosen");

    fixture.run(&preview, ImportMode::Copy, &fixture.trash()).await;
    let confirmed = confirmed_targets(&fixture).await;
    assert_eq!(confirmed.len(), 2);
    assert!(confirmed.iter().all(|(_, target)| target.is_none()), "{confirmed:?}");
}

#[tokio::test]
async fn choosing_a_target_files_that_session_under_it() {
    let fixture = Fixture::new().await;
    let target = saved_target_at_the_pointing(&fixture.library).await;
    // One session without pointing, one prefilled from its pointing.
    light(&fixture.card.join("plain_1.fits"), Some("NGC7000"), "Ha", "2026-10-14T23:00:00");
    light(&fixture.card.join("plain_2.fits"), Some("NGC7000"), "Ha", "2026-10-14T23:05:00");
    Pointed::at(0).exposure(120).write(&fixture.card.join("pointed_1.fits"));
    let library = &fixture.library;
    let preview = fixture.preview().await;
    let plain = item(&preview, "plain_1.fits").seq;
    let pointed = item(&preview, "pointed_1.fits").seq;

    let stale = library.choose_import_target(preview.id, 0, plain, Some(target.id)).await;
    assert!(matches!(stale, Err(LibraryError::Conflict { .. })), "{stale:?}");
    let unknown = library
        .choose_import_target(preview.id, preview.revision, plain, Some(Uuid::new_v4()))
        .await;
    assert!(matches!(unknown, Err(LibraryError::NotFound(_))), "{unknown:?}");
    let chosen = library
        .choose_import_target(preview.id, preview.revision, plain, Some(target.id))
        .await
        .unwrap();
    let chosen =
        library.choose_import_target(chosen.id, chosen.revision, pointed, None).await.unwrap();

    let session_of = |seq: u32| {
        chosen.sessions.iter().find(|session| session.items.contains(&seq)).unwrap().clone()
    };
    let (plain_session, pointed_session) = (session_of(plain), session_of(pointed));
    assert_eq!(plain_session.target.as_ref().map(|t| t.id), Some(target.id));
    assert!(plain_session.target_chosen);
    assert_eq!(pointed_session.target, None, "the user picked Unclassified over the prefill");
    assert!(pointed_session.target_chosen);
    assert_eq!(
        destination_text(item(&chosen, "plain_2.fits")),
        rel("Pelican West/Ha/2026-10-14/light/plain_2.fits").display(),
        "the whole session moves under the chosen Target at once"
    );
    assert_eq!(
        destination_text(item(&chosen, "pointed_1.fits")),
        rel("Ha/2026-10-14/light/pointed_1.fits").display(),
        "an Unclassified session leaves `{{target}}` out"
    );

    fixture.run(&chosen, ImportMode::Copy, &fixture.trash()).await;
    let mut confirmed = confirmed_targets(&fixture).await;
    confirmed.sort_by_key(|(count, _)| *count);
    assert_eq!(confirmed, [(1, None), (2, Some(target.id))]);
}

/// LIB-AC-28: with two cameras of the darks' model, import review asks which
/// one they were taken with; the alias chosen is confirmed on the session the
/// darks form, so matching needs no unique model.
#[tokio::test]
async fn darks_of_a_model_two_cameras_share_ask_which_and_the_choice_links_their_session() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let model = "ZWO ASI2600MM Pro";
    let cameras = library
        .catalog()
        .save_cameras(&[camera(model, Some("2600 A")), camera(model, Some("2600 B"))])
        .await
        .unwrap();
    let first = cameras.iter().find(|c| c.alias.as_deref() == Some("2600 A")).unwrap().clone();
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    dark(&fixture.card.join("darks/dark_2.fits"), "2026-10-14T12:10:00");
    light(&fixture.card.join("light_1.fits"), Some("NGC7000"), "Ha", "2026-10-14T23:00:00");
    let preview = fixture.preview().await;

    let question = item(&preview, "darks/dark_1.fits").camera.clone().expect("asks which camera");
    assert_eq!(question.model, model);
    let mut names: Vec<_> = question.choices.iter().map(|c| c.name.clone()).collect();
    names.sort();
    assert_eq!(names, ["2600 A", "2600 B"]);
    assert_eq!(question.chosen, None, "nothing is preselected");
    assert_eq!(item(&preview, "light_1.fits").camera, None, "a light is never asked");

    let darks = [item(&preview, "darks/dark_1.fits").seq, item(&preview, "darks/dark_2.fits").seq];
    let light_seq = [item(&preview, "light_1.fits").seq];
    let other =
        library.choose_import_camera(preview.id, preview.revision, &darks, Uuid::new_v4()).await;
    assert!(matches!(other, Err(LibraryError::InvalidInput(_))), "{other:?}");
    let unasked =
        library.choose_import_camera(preview.id, preview.revision, &light_seq, first.id).await;
    assert!(matches!(unasked, Err(LibraryError::InvalidInput(_))), "{unasked:?}");
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &darks, first.id).await.unwrap();
    for name in ["darks/dark_1.fits", "darks/dark_2.fits"] {
        assert_eq!(item(&chosen, name).camera.as_ref().unwrap().chosen, Some(first.id), "{name}");
    }
    let reread = library.import_operation(chosen.id).await.unwrap();
    assert_eq!(item(&reread, "darks/dark_1.fits").camera.as_ref().unwrap().chosen, Some(first.id));

    let done = fixture.run(&chosen, ImportMode::Copy, &fixture.trash()).await;
    let raw_sets: Vec<Uuid> = library
        .calibration_inputs(&InputQuery::default())
        .await
        .unwrap()
        .iter()
        .filter_map(|input| match input.input.input() {
            Some(InputRef::RawSet { session_id, .. }) => Some(session_id),
            _ => None,
        })
        .collect();
    assert_eq!(raw_sets.len(), 1, "the two darks form one raw set");
    let mut cameras = Vec::new();
    for session_id in raw_sets {
        if let Some(camera) = library.catalog().session_camera(session_id).await.unwrap() {
            cameras.push(camera.id);
        }
    }
    assert_eq!(
        cameras,
        [first.id],
        "the darks' raw set is confirmed on the chosen alias: {:?}",
        done.summary
    );
}

/// With one camera of the darks' model, they match by model: nothing asks.
#[tokio::test]
async fn darks_of_a_model_one_camera_has_are_not_asked() {
    let fixture = Fixture::new().await;
    fixture.library.catalog().save_cameras(&[camera("ZWO ASI2600MM Pro", None)]).await.unwrap();
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    assert_eq!(item(&preview, "darks/dark_1.fits").camera, None);
}

/// B2: darks of one session given different cameras, or only some of them
/// answered, refuse Start naming the files; nothing is approved.
#[tokio::test]
async fn darks_of_one_session_with_disagreeing_or_partial_cameras_refuse_start() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    dark(&fixture.card.join("darks/dark_2.fits"), "2026-10-14T12:10:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let two = seqs(&preview, &["darks/dark_2.fits"]);

    let partial =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    let start = library.start_import(partial.id, partial.revision, ImportMode::Copy).await;
    refused_camera(&start, "dark_2.fits");

    let split =
        library.choose_import_camera(partial.id, partial.revision, &two, b.id).await.unwrap();
    let start = library.start_import(split.id, split.revision, ImportMode::Copy).await;
    refused_camera(&start, "dark_1.fits");
    refused_camera(&start, "dark_2.fits");
    let unchanged = library.import_operation(split.id).await.unwrap();
    assert_eq!(unchanged.state, ImportState::Previewed, "nothing started");

    let agreed = library.choose_import_camera(split.id, split.revision, &two, a.id).await.unwrap();
    fixture.run(&agreed, ImportMode::Copy, &fixture.trash()).await;
    assert_eq!(raw_set_cameras(library).await, [a.id]);
}

/// B2: a later import into a raw set confirmed on a camera keeps that link:
/// another camera, or no answer, refuses Start; the same camera imports.
#[tokio::test]
async fn a_later_import_into_a_confirmed_raw_set_never_relabels_it() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let first = fixture.preview().await;
    let one = seqs(&first, &["darks/dark_1.fits"]);
    let first = library.choose_import_camera(first.id, first.revision, &one, a.id).await.unwrap();
    fixture.run(&first, ImportMode::Copy, &fixture.trash()).await;
    assert_eq!(raw_set_cameras(library).await, [a.id]);

    dark(&fixture.card.join("darks/dark_2.fits"), "2026-10-14T12:10:00");
    let later = fixture.preview().await;
    let two = seqs(&later, &["darks/dark_2.fits"]);
    let unanswered = library.start_import(later.id, later.revision, ImportMode::Copy).await;
    refused_camera(&unanswered, "dark_2.fits");
    let other = library.choose_import_camera(later.id, later.revision, &two, b.id).await.unwrap();
    let start = library.start_import(other.id, other.revision, ImportMode::Copy).await;
    refused_camera(&start, "dark_2.fits");
    assert_eq!(raw_set_cameras(library).await, [a.id], "the earlier link stays");

    let same = library.choose_import_camera(other.id, other.revision, &two, a.id).await.unwrap();
    fixture.run(&same, ImportMode::Copy, &fixture.trash()).await;
    assert_eq!(raw_set_cameras(library).await, [a.id]);
}

/// B3: a dark replaced at the same path after review is asked again; the
/// unchanged one keeps its answer across the recheck.
#[tokio::test]
async fn recheck_clears_the_camera_of_a_replaced_file_only() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, _) = two_cameras(library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    dark(&fixture.card.join("darks/dark_2.fits"), "2026-10-14T12:10:00");
    let preview = fixture.preview().await;
    let both = seqs(&preview, &["darks/dark_1.fits", "darks/dark_2.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &both, a.id).await.unwrap();

    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:20:00");
    let rechecked = library.recheck_import(chosen.id, chosen.revision, CHECK).await.unwrap();
    let replaced = item(&rechecked, "darks/dark_1.fits").camera.clone().expect("asked again");
    assert_eq!(replaced.chosen, None, "the replacement file has no answer yet");
    let kept = item(&rechecked, "darks/dark_2.fits").camera.clone().unwrap();
    assert_eq!(kept.chosen, Some(a.id), "the unchanged file keeps its answer");
}

/// B4: a camera a started import chose for its darks is not deleted, so the
/// import never strands after its files moved.
#[tokio::test]
async fn a_camera_a_started_import_chose_is_not_deleted() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    library.start_import(chosen.id, chosen.revision, ImportMode::Copy).await.unwrap();

    let error = library.catalog().delete_camera(a.id, a.revision).await.unwrap_err();
    refused_for_import(&error, chosen.id);
    assert!(library.catalog().camera(a.id).await.is_ok());
    library.catalog().delete_camera(b.id, b.revision).await.unwrap();
}

/// Round 4 (B): a preview holds no camera. A camera deleted after it was
/// chosen refuses Start, naming the file, with nothing moved, and the file
/// asks again.
#[tokio::test]
async fn a_camera_deleted_after_its_choice_refuses_start_and_moves_nothing() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    let source = dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    library.catalog().delete_camera(a.id, a.revision).await.unwrap();

    let start = library.start_import(chosen.id, chosen.revision, ImportMode::Move).await;
    refused_camera(&start, "dark_1.fits");
    let shown = library.import_operation(chosen.id).await.unwrap();
    assert_eq!(shown.state, ImportState::Previewed, "never started");
    assert!(source.exists(), "the source stays");
    let calibration = fixture.calibration_id.unwrap();
    assert_eq!(library.catalog().location_assets(calibration).await.unwrap().len(), 0);
    let asked = item(&shown, "darks/dark_1.fits").camera.clone().expect("asked again");
    assert_eq!(asked.chosen, None);
    assert!(asked.choices.iter().all(|option| option.camera_id == b.id), "{asked:?}");
}

/// Round 5 (B): after the chosen camera is deleted, Recheck still asks the
/// file, offering what is left with none chosen, and Start still refuses:
/// the source stays. Choosing the camera that is left permits Start.
#[tokio::test]
async fn a_recheck_after_deleting_the_chosen_camera_asks_again_and_start_refuses() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    let source = dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    library.catalog().delete_camera(a.id, a.revision).await.unwrap();
    refused_camera(
        &library.start_import(chosen.id, chosen.revision, ImportMode::Move).await,
        "dark_1.fits",
    );

    let rechecked = library.recheck_import(chosen.id, chosen.revision, CHECK).await.unwrap();
    let asked = item(&rechecked, "darks/dark_1.fits").camera.clone().expect("still asked");
    assert_eq!(asked.chosen, None, "a deleted answer is no answer");
    let offered: Vec<Uuid> = asked.choices.iter().map(|option| option.camera_id).collect();
    assert_eq!(offered, vec![b.id]);
    refused_camera(
        &library.start_import(rechecked.id, rechecked.revision, ImportMode::Move).await,
        "dark_1.fits",
    );
    let shown = library.import_operation(rechecked.id).await.unwrap();
    assert_eq!(shown.state, ImportState::Previewed, "never started");
    assert!(source.exists(), "the source stays");

    let again = seqs(&rechecked, &["darks/dark_1.fits"]);
    let answered =
        library.choose_import_camera(rechecked.id, rechecked.revision, &again, b.id).await.unwrap();
    let started = library.start_import(answered.id, answered.revision, ImportMode::Move).await;
    assert_eq!(started.unwrap().state, ImportState::Running);
}

/// Round 5 (B): the catalog's Start refuses a Ready file whose saved answer
/// names a deleted camera, whatever its question shows, so no path can
/// start it: nothing is approved and the source stays.
#[tokio::test]
async fn the_catalog_start_refuses_a_saved_answer_whose_camera_was_deleted() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, _) = two_cameras(library).await;
    let source = dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    library.catalog().delete_camera(a.id, a.revision).await.unwrap();
    let rechecked = library.recheck_import(chosen.id, chosen.revision, CHECK).await.unwrap();

    let epoch = library.catalog().import_record(rechecked.id).await.unwrap().items[0].read_epoch;
    let start = library
        .catalog()
        .start_import(
            rechecked.id,
            rechecked.revision,
            epoch.unwrap(),
            ImportMode::Move,
            &FramingMargins::default(),
            &[],
        )
        .await;
    match start {
        Err(LibraryError::InvalidField { field, message }) => {
            assert_eq!(field.as_str(), "cameraChoice", "{message}");
            assert!(message.contains("dark_1.fits"), "{message}");
        }
        other => panic!("the catalog's Start must refuse: {other:?}"),
    }
    let shown = library.import_operation(rechecked.id).await.unwrap();
    assert_eq!(shown.state, ImportState::Previewed, "never started");
    assert!(source.exists(), "the source stays");
}

/// Round 6 (1): a chosen camera whose model was edited away no longer
/// answers. Recheck asks again offering only the camera of the model left,
/// with none chosen, and Move refuses with nothing moved: the dark is never
/// linked to a camera the user did not choose.
#[tokio::test]
async fn an_answer_whose_camera_model_was_edited_away_asks_again_and_start_refuses() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    let source = dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    let edited = Camera { model: "ZWO ASI294MM Pro".into(), ..a.clone() };
    library.catalog().save_cameras(&[edited]).await.unwrap();

    let rechecked = library.recheck_import(chosen.id, chosen.revision, CHECK).await.unwrap();
    let asked = item(&rechecked, "darks/dark_1.fits").camera.clone().expect("asked again");
    assert_eq!(asked.chosen, None, "an answer no longer of the model is no answer");
    let offered: Vec<Uuid> = asked.choices.iter().map(|option| option.camera_id).collect();
    assert_eq!(offered, vec![b.id]);
    refused_camera(
        &library.start_import(rechecked.id, rechecked.revision, ImportMode::Move).await,
        "dark_1.fits",
    );
    let shown = library.import_operation(rechecked.id).await.unwrap();
    assert_eq!(shown.state, ImportState::Previewed, "never started");
    assert!(source.exists(), "the source stays");
    assert!(raw_set_cameras(library).await.is_empty(), "nothing links to B");
}

/// Round 7 (1): Start records the camera it checked. Choose A, edit A's
/// model, Recheck (the saved question loses its answer), restore A's model:
/// with no second Recheck the view shows A chosen, and Copy confirms the raw
/// set on A, never on the answerless question Recheck saved.
#[tokio::test]
async fn start_records_the_camera_it_checked_not_an_earlier_recheck() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, _) = two_cameras(library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    let edited = Camera { model: "ZWO ASI294MM Pro".into(), ..a.clone() };
    let edited = library.catalog().save_cameras(&[edited]).await.unwrap();
    let rechecked = library.recheck_import(chosen.id, chosen.revision, CHECK).await.unwrap();
    assert_eq!(item(&rechecked, "darks/dark_1.fits").camera.as_ref().unwrap().chosen, None);
    let restored = Camera { model: a.model.clone(), ..edited[0].clone() };
    library.catalog().save_cameras(&[restored]).await.unwrap();

    let shown = library.import_operation(rechecked.id).await.unwrap();
    assert_eq!(item(&shown, "darks/dark_1.fits").camera.as_ref().unwrap().chosen, Some(a.id));
    fixture.run(&shown, ImportMode::Copy, &fixture.trash()).await;
    assert_eq!(raw_set_cameras(library).await, [a.id], "the raw set is on the camera Start saw");
}

/// Round 7 (2): a dark of one matching camera is never asked, but it may not
/// join a session confirmed on another camera. Import a dark on A, edit A's
/// model so only B matches, then a dark of the same capture key: Start
/// refuses it rather than filing B's frame under A.
#[tokio::test]
async fn a_dark_of_one_matching_camera_never_joins_a_session_confirmed_on_another() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, _) = two_cameras(library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let first = fixture.preview().await;
    let one = seqs(&first, &["darks/dark_1.fits"]);
    let first = library.choose_import_camera(first.id, first.revision, &one, a.id).await.unwrap();
    fixture.run(&first, ImportMode::Copy, &fixture.trash()).await;
    assert_eq!(raw_set_cameras(library).await, [a.id]);
    let edited = Camera { model: "ZWO ASI294MM Pro".into(), ..a.clone() };
    library.catalog().save_cameras(&[edited]).await.unwrap();

    let source = dark(&fixture.card.join("darks/dark_2.fits"), "2026-10-14T12:10:00");
    let later = fixture.preview().await;
    assert_eq!(item(&later, "darks/dark_2.fits").camera, None, "one matching camera: not asked");
    refused_camera(
        &library.start_import(later.id, later.revision, ImportMode::Copy).await,
        "dark_2.fits",
    );
    assert!(source.exists(), "the source stays");
    assert_eq!(raw_set_cameras(library).await, [a.id], "the earlier link stays");
}

/// Round 8: an import never changes an existing raw set's camera, however
/// it was linked. Scan a dark while only camera A matches (linked by model),
/// edit A's model and add B with the original model, then Copy a dark of
/// the same capture key: it is not asked, Start refuses naming both
/// cameras, the source stays and the raw set still reads A.
#[tokio::test]
async fn a_copy_never_moves_a_raw_set_linked_by_model_to_another_camera() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let model = "ZWO ASI2600MM Pro";
    let a = library.catalog().save_cameras(&[camera(model, Some("2600 A"))]).await.unwrap();
    let a = a[0].clone();
    dark(&fixture.calibration.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let calibration = fixture.calibration_id.unwrap();
    assert_eq!(scan_support::scan_to_end(library, calibration).await.state, ScanState::Completed);
    let before = raw_set_sessions(library).await;
    assert_eq!(before.len(), 1);
    let (session_id, camera_id) = before[0];
    assert_eq!(camera_id, Some(a.id), "the scanned dark is linked to A by model");

    let edited = Camera { model: "ZWO ASI294MM Pro".into(), ..a.clone() };
    library.catalog().save_cameras(&[edited, camera(model, Some("2600 B"))]).await.unwrap();
    let held = library.catalog().session_camera(session_id).await.unwrap().map(|c| c.id);
    assert_eq!(held, Some(a.id), "a camera edit reassigns nothing");

    let source = dark(&fixture.card.join("darks/dark_2.fits"), "2026-10-14T12:10:00");
    let later = fixture.preview().await;
    assert_eq!(item(&later, "darks/dark_2.fits").camera, None, "one matching camera: not asked");
    let start = library.start_import(later.id, later.revision, ImportMode::Copy).await;
    refused_camera(&start, "dark_2.fits");
    let Err(LibraryError::InvalidField { message, .. }) = &start else { unreachable!() };
    assert!(message.contains("2600 A") && message.contains("2600 B"), "{message}");
    assert!(source.exists(), "the source stays");
    let held = library.catalog().session_camera(session_id).await.unwrap().map(|c| c.id);
    assert_eq!(held, Some(a.id), "the raw set still reads A");
}

/// Round 6 (2): with every camera of the model deleted, Recheck still asks
/// the answered dark, with no choice left, and Start refuses it.
#[tokio::test]
async fn an_answer_with_no_camera_of_its_model_left_stays_asked_and_start_refuses() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    let source = dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    library.catalog().delete_camera(a.id, a.revision).await.unwrap();
    library.catalog().delete_camera(b.id, b.revision).await.unwrap();

    let rechecked = library.recheck_import(chosen.id, chosen.revision, CHECK).await.unwrap();
    let asked = item(&rechecked, "darks/dark_1.fits").camera.clone().expect("still asked");
    assert_eq!(asked.chosen, None);
    assert!(asked.choices.is_empty(), "no matching camera: {asked:?}");
    refused_camera(
        &library.start_import(rechecked.id, rechecked.revision, ImportMode::Move).await,
        "dark_1.fits",
    );
    assert!(source.exists(), "the source stays");
}

/// Round 6 (3): a frame retyped as a flat needs no camera, so the stale
/// answer it kept from its dark days neither asks nor blocks Start.
#[tokio::test]
async fn a_frame_retyped_as_a_flat_ignores_its_stale_camera_answer() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, _) = two_cameras(library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    let flat = library
        .set_import_type(chosen.id, chosen.revision, one[0], Some(NamingFrameType::Flat))
        .await
        .unwrap();
    library.catalog().delete_camera(a.id, a.revision).await.unwrap();

    let rechecked = library.recheck_import(flat.id, flat.revision, CHECK).await.unwrap();
    let shown = item(&rechecked, "darks/dark_1.fits");
    assert_eq!(shown.phase, ImportItemPhase::Ready, "{shown:?}");
    assert_eq!(shown.camera, None, "a flat is never asked");
    let started =
        library.start_import(rechecked.id, rechecked.revision, ImportMode::Copy).await.unwrap();
    assert_eq!(started.state, ImportState::Running);
}

/// Round 4 (B): neither an abandoned preview nor an excluded file of a
/// started import holds the camera chosen for it.
#[tokio::test]
async fn abandoned_and_excluded_choices_never_block_deleting_a_camera() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    light(&fixture.card.join("other/light_1.fits"), Some("NGC7000"), "Ha", "2026-10-15T23:00:00");
    let abandoned = fixture.preview().await;
    let one = seqs(&abandoned, &["darks/dark_1.fits"]);
    library.choose_import_camera(abandoned.id, abandoned.revision, &one, b.id).await.unwrap();

    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    let excluded =
        library.set_import_excluded(chosen.id, chosen.revision, one[0], true).await.unwrap();
    let started =
        library.start_import(excluded.id, excluded.revision, ImportMode::Copy).await.unwrap();
    assert_eq!(started.state, ImportState::Running);

    library.catalog().delete_camera(a.id, a.revision).await.unwrap();
    library.catalog().delete_camera(b.id, b.revision).await.unwrap();
}

/// B1 (LIB-AC-28): a master dark imported as camera A is adopted linked to
/// A, the answer its raw frames' sessions get, not left to its shared model.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn a_master_imported_as_one_camera_is_adopted_on_that_camera() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    frame(
        &fixture.card.join("masters/master_dark_300s.fits"),
        &[
            ("IMAGETYP", "'Master Dark'"),
            ("NCOMBINE", "20"),
            ("EXPTIME", "300"),
            ("DATE-OBS", "'2026-10-14T12:00:00'"),
            ("INSTRUME", CAMERA),
        ],
    );
    let preview = fixture.preview().await;
    let master = seqs(&preview, &["masters/master_dark_300s.fits"]);
    assert!(item(&preview, "masters/master_dark_300s.fits").camera.is_some(), "asks");
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &master, a.id).await.unwrap();
    fixture.run(&chosen, ImportMode::Copy, &fixture.trash()).await;

    let calibration = fixture.calibration_id.unwrap();
    let asset = library
        .catalog()
        .location_assets(calibration)
        .await
        .unwrap()
        .into_iter()
        .find(|asset| asset.relative_path.display().ends_with("master_dark_300s.fits"))
        .expect("the master is indexed");
    fs::create_dir_all(fixture.calibration.join("adopted")).unwrap();
    let review = library
        .calibration_review_adoption(
            &AdoptionSource::Asset {
                asset_id: asset.id,
                expected: ExpectedAsset {
                    asset_id: asset.id,
                    decision_revision: asset.decision_revision,
                    fingerprint: asset.fingerprint.clone(),
                },
            },
            &AdoptionDestination {
                location_id: calibration,
                relative_path: rel("adopted/master_dark_300s.fits"),
            },
        )
        .await
        .unwrap();
    let adopted = library.calibration_adopt(review.id, review.revision).await.unwrap();
    assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:#?}");

    // The adopted master names A: A is in use by it, B by nothing.
    let error = library.catalog().delete_camera(a.id, a.revision).await.unwrap_err();
    assert!(error.to_string().contains("1 calibration master(s)"), "{error}");
    library.catalog().delete_camera(b.id, b.revision).await.unwrap();
}

/// Round 3 (1): two imports started before either runs, of one raw set:
/// the first confirms A; the second's B never replaces it.
#[tokio::test]
async fn a_second_import_never_replaces_a_confirmed_camera() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    dark(&fixture.card.join("darks/dark_2.fits"), "2026-10-14T12:10:00");
    let only = |preview: &ImportOperation, kept: &str, dropped: &str, camera: Uuid| {
        let preview = preview.clone();
        let kept = seqs(&preview, &[kept]);
        let dropped = seqs(&preview, &[dropped])[0];
        async move {
            let excluded = library
                .set_import_excluded(preview.id, preview.revision, dropped, true)
                .await
                .unwrap();
            library
                .choose_import_camera(excluded.id, excluded.revision, &kept, camera)
                .await
                .unwrap()
        }
    };
    let first = fixture.preview().await;
    let first = only(&first, "darks/dark_1.fits", "darks/dark_2.fits", a.id).await;
    let second = fixture.preview().await;
    let second = only(&second, "darks/dark_2.fits", "darks/dark_1.fits", b.id).await;
    let first = library.start_import(first.id, first.revision, ImportMode::Copy).await.unwrap();
    let second = library.start_import(second.id, second.revision, ImportMode::Copy).await.unwrap();

    library.run_import(first.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(raw_set_cameras(library).await, [a.id]);
    let relabel = library.run_import(second.id, as_dyn(&fixture.trash())).await;
    assert_eq!(raw_set_cameras(library).await, [a.id], "B never replaces A: {relabel:?}");
}

/// Review 8 (1): Copy on A and Move on B of one raw set, both started before
/// either runs. Copy indexes its dark, so the raw set reads A; Move then
/// refuses B before any file moves: its source stays, no destination appears, and it settles.
#[tokio::test]
async fn a_move_started_beside_a_copy_of_another_camera_refuses_before_moving() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    dark(&fixture.card.join("darks/dark_2.fits"), "2026-10-14T12:10:00");
    let only = |preview: &ImportOperation, kept: &str, dropped: &str, camera: Uuid| {
        let preview = preview.clone();
        let kept = seqs(&preview, &[kept]);
        let dropped = seqs(&preview, &[dropped])[0];
        async move {
            let excluded = library
                .set_import_excluded(preview.id, preview.revision, dropped, true)
                .await
                .unwrap();
            library
                .choose_import_camera(excluded.id, excluded.revision, &kept, camera)
                .await
                .unwrap()
        }
    };
    let first = fixture.preview().await;
    let first = only(&first, "darks/dark_1.fits", "darks/dark_2.fits", a.id).await;
    let second = fixture.preview().await;
    let second = only(&second, "darks/dark_2.fits", "darks/dark_1.fits", b.id).await;
    let first = library.start_import(first.id, first.revision, ImportMode::Copy).await.unwrap();
    let second = library.start_import(second.id, second.revision, ImportMode::Move).await.unwrap();
    let source = fixture.card.join("darks/dark_2.fits");
    let destination = fixture.destination(item(&second, "darks/dark_2.fits"));

    library.run_import(first.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(raw_set_cameras(library).await, [a.id]);
    let refused = library.run_import(second.id, as_dyn(&fixture.trash())).await.unwrap();

    assert_eq!(refused.state, ImportState::Settled, "never left Running");
    let dark_2 = item(&refused, "darks/dark_2.fits");
    assert_eq!(dark_2.phase, ImportItemPhase::Failed);
    assert_eq!(dark_2.reason.as_ref().map(|reason| reason.code), Some(ReasonCode::CameraMismatch));
    assert!(source.is_file(), "the source stays");
    assert!(!destination.exists(), "no destination appears");
    assert_eq!(raw_set_cameras(library).await, [a.id]);
}

/// Review 8 (2): a camera model edited after Start never refiles a dark.
/// Move was started on A; A's model then stops matching the header, which
/// only B still names. The new raw set is linked to A, as Start saved.
#[tokio::test]
async fn a_camera_model_edited_after_start_keeps_the_raw_set_on_the_saved_camera() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, _b) = two_cameras(library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    let started = library.start_import(chosen.id, chosen.revision, ImportMode::Move).await.unwrap();
    library
        .catalog()
        .save_cameras(&[Camera { model: "ZWO ASI294MM Pro".into(), ..a.clone() }])
        .await
        .unwrap();

    let done = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    assert_eq!(item(&done, "darks/dark_1.fits").phase, ImportItemPhase::Moved);
    assert_eq!(raw_set_cameras(library).await, [a.id], "filed under the camera Start saved");
}

/// Review 9 (1), review 11 (1): a raw set scanned after Start with no
/// camera is never given the import's camera: with the source gone nothing
/// lands, and the set still needs an answer.
#[tokio::test]
async fn a_raw_set_scanned_after_start_never_takes_the_import_camera() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, _b) = two_cameras(library).await;
    let source = dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    let started = library.start_import(chosen.id, chosen.revision, ImportMode::Move).await.unwrap();
    scan_unlinked_dark(&fixture).await;
    fs::remove_file(&source).unwrap();

    let done = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    assert_eq!(item(&done, "darks/dark_1.fits").phase, ImportItemPhase::Failed);
    assert_eq!(raw_set_sessions(library).await[0].1, None, "A never reaches the scanned dark");
    let _ = a;
}

/// Review 9 (1): a raw set linked to B after Start refuses the item at the
/// check right before its transfer: the source stays, no destination
/// appears, the set still reads B and the import settles.
#[tokio::test]
async fn a_raw_set_linked_to_another_camera_after_start_refuses_before_moving() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, b) = two_cameras(library).await;
    let source = dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    let started = library.start_import(chosen.id, chosen.revision, ImportMode::Move).await.unwrap();
    let destination = fixture.destination(item(&started, "darks/dark_1.fits"));
    scan_unlinked_dark(&fixture).await;
    let assets: BTreeSet<Uuid> = library
        .catalog()
        .location_assets(fixture.calibration_id.unwrap())
        .await
        .unwrap()
        .into_iter()
        .map(|asset| asset.id)
        .collect();
    let sessions = library.catalog().sessions_holding(&assets).await.unwrap();
    library.catalog().confirm_session_camera(&sessions, b.id).await.unwrap();

    let refused = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(refused.state, ImportState::Settled, "never left Running");
    let dark_1 = item(&refused, "darks/dark_1.fits");
    assert_eq!(dark_1.phase, ImportItemPhase::Failed);
    assert_eq!(reason_code(dark_1), Some(ReasonCode::CameraMismatch));
    assert!(source.is_file(), "the source stays");
    assert!(!destination.exists(), "no destination appears");
    assert_eq!(raw_set_cameras(library).await, [b.id]);
}

/// Review 9 (2): an import's camera reaches only the files it transfers. A
/// dark scanned after Move started on A, while its own source is gone, keeps
/// no camera: nothing landed, so A never reaches it.
#[tokio::test]
async fn an_unrelated_scan_never_inherits_an_import_camera() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, _b) = two_cameras(library).await;
    let source = dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    let started = library.start_import(chosen.id, chosen.revision, ImportMode::Move).await.unwrap();
    fs::remove_file(&source).unwrap();
    scan_unlinked_dark(&fixture).await;

    let done = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    assert_eq!(item(&done, "darks/dark_1.fits").phase, ImportItemPhase::Failed);
    assert_eq!(done.summary.imported, 0);
    assert_eq!(raw_set_sessions(library).await[0].1, None, "the scanned set keeps no camera");
}

/// Ruling 3, under the r12 hold: a raw set the import's landed A frame is in
/// is held by the import while it runs, so confirming it on B from the
/// library during the transfer is a `Conflict` and changes nothing; the
/// import settles with its own answer.
#[tokio::test(flavor = "multi_thread")]
async fn a_raw_set_confirmed_elsewhere_during_the_transfer_conflicts_and_the_import_settles() {
    let fixture = Fixture::new().await;
    let library = Arc::clone(&fixture.library);
    let (a, b) = two_cameras(&library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    let started = library.start_import(chosen.id, chosen.revision, ImportMode::Move).await.unwrap();
    let destination = fixture.destination(item(&started, "darks/dark_1.fits"));
    let mut trash = FakeTrash::new(&fixture.temp.path().join("bin"));
    {
        let (library, calibration, root) =
            (Arc::clone(&library), fixture.calibration_id.unwrap(), fixture.calibration.clone());
        let handle = tokio::runtime::Handle::current();
        trash.on_support = Some(Box::new(move |_| {
            tokio::task::block_in_place(|| {
                handle.block_on(async {
                    dark(&root.join("darks/dark_0.fits"), "2026-10-14T12:10:00");
                    scan_support::scan_to_end(&library, calibration).await;
                    let assets: BTreeSet<Uuid> = library
                        .catalog()
                        .location_assets(calibration)
                        .await
                        .unwrap()
                        .into_iter()
                        .map(|asset| asset.id)
                        .collect();
                    let sessions = library.catalog().sessions_holding(&assets).await.unwrap();
                    let refused = library.catalog().confirm_session_camera(&sessions, b.id).await;
                    assert!(
                        matches!(refused, Err(LibraryError::Conflict { .. })),
                        "{:?}",
                        refused.map(drop)
                    );
                });
            });
        }));
    }

    let done = library.run_import(started.id, as_dyn(&Arc::new(trash))).await.unwrap();
    assert_eq!(done.state, ImportState::Settled, "never left Running");
    let dark_1 = item(&done, "darks/dark_1.fits");
    assert_ne!(reason_code(dark_1), Some(ReasonCode::CameraMismatch));
    assert!(dark_1.landed && destination.is_file(), "the frame is in the library");
    assert!(!raw_set_cameras(&library).await.contains(&b.id), "B was never confirmed");
}

/// Ruling 3: any other error after Start settles the import too. With the
/// Calibration location retired after Start, the dark still moves but its
/// indexing fails: Run returns the error and the import settles instead of
/// staying Running.
#[tokio::test]
async fn an_error_after_start_settles_the_import_instead_of_running() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, _b) = two_cameras(library).await;
    let source = dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    let started = library.start_import(chosen.id, chosen.revision, ImportMode::Move).await.unwrap();
    let calibration = fixture.calibration_id.unwrap();
    let review = library.review_retire_location(calibration).await.unwrap();
    library.retire_location(review.id, calibration, review.expected_revision).await.unwrap();

    let failed = library.run_import(started.id, as_dyn(&fixture.trash())).await;
    assert!(failed.is_err(), "{failed:?}");
    let after = library.import_operation(started.id).await.unwrap();
    assert_eq!(after.state, ImportState::Settled, "never left Running");
    let dark_1 = item(&after, "darks/dark_1.fits");
    assert!(dark_1.landed && !dark_1.indexed, "the transfer landed, indexing did not");
    assert_eq!(dark_1.phase, ImportItemPhase::Uncertain);
    assert_eq!(reason_code(dark_1), Some(ReasonCode::Interrupted));
    assert!(!source.exists());
    assert_eq!((after.summary.imported, after.summary.uncertain), (1, 1));
    assert!(after.summary.falls_short(), "{:?}", after.summary);
    let clean = listed(library, &[ImportListState::Settled]).await;
    assert_eq!(clean, Vec::<Uuid>::new(), "never clean Settled");
    let short = listed(library, &[ImportListState::Failed, ImportListState::Partial]).await;
    assert_eq!(short, [started.id]);
}

/// Review 10 (1): a raw set formed after Start by a dark from elsewhere
/// and the dark Move transfers holds both: the import's camera is never
/// applied to the dark it did not transfer, so the set stays unlinked.
#[tokio::test]
async fn a_mixed_raw_set_formed_after_start_keeps_no_camera_after_a_move() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, _b) = two_cameras(library).await;
    let source = dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    let started = library.start_import(chosen.id, chosen.revision, ImportMode::Move).await.unwrap();
    scan_unlinked_dark(&fixture).await;

    let done = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(done.state, ImportState::Settled);
    assert_eq!(item(&done, "darks/dark_1.fits").phase, ImportItemPhase::Moved);
    assert!(!source.exists());
    let sets = raw_set_sessions(library).await;
    assert_eq!(sets.len(), 1, "{sets:?}");
    let detail = library.catalog().session(sets[0].0).await.unwrap();
    assert_eq!(detail.assets.len(), 2, "the scanned dark and the moved one");
    assert_eq!(sets[0].1, None, "A is never applied to the dark it did not transfer");
}

/// Review 11 (1): a dark copied with no camera answer and a dark moved on A
/// form one raw set. The import never writes A onto it: one member has no
/// import camera, so the set reads no camera and needs an answer.
#[tokio::test]
async fn a_dark_copied_without_a_camera_keeps_a_later_import_camera_off_its_set() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    dark(&fixture.card.join("darks/dark_2.fits"), "2026-10-14T12:10:00");
    let first = fixture.preview().await;
    let dropped = seqs(&first, &["darks/dark_2.fits"])[0];
    let first = library.set_import_excluded(first.id, first.revision, dropped, true).await.unwrap();
    let first = library.start_import(first.id, first.revision, ImportMode::Copy).await.unwrap();
    let (a, _b) = two_cameras(library).await;
    let second = fixture.preview().await;
    let dropped = seqs(&second, &["darks/dark_1.fits"])[0];
    let second =
        library.set_import_excluded(second.id, second.revision, dropped, true).await.unwrap();
    let kept = seqs(&second, &["darks/dark_2.fits"]);
    let second =
        library.choose_import_camera(second.id, second.revision, &kept, a.id).await.unwrap();
    let second = library.start_import(second.id, second.revision, ImportMode::Move).await.unwrap();

    let copied = library.run_import(first.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(item(&copied, "darks/dark_1.fits").phase, ImportItemPhase::Copied);
    let moved = library.run_import(second.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(item(&moved, "darks/dark_2.fits").phase, ImportItemPhase::Moved);
    let sets = raw_set_sessions(library).await;
    assert_eq!(sets.len(), 1, "{sets:?}");
    assert_eq!(library.catalog().session(sets[0].0).await.unwrap().assets.len(), 2);
    assert_eq!(sets[0].1, None, "A never labels the dark Copy brought");
}

/// Review 11 (2): a raw set formed by one import alone reads the camera
/// Start saved; a scan that later adds a member under the same session
/// leaves it with no camera, since the new member has no import answer.
#[tokio::test]
async fn a_raw_set_that_grows_after_an_import_reads_no_camera() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, _b) = two_cameras(library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    let started = library.start_import(chosen.id, chosen.revision, ImportMode::Move).await.unwrap();
    let done = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(item(&done, "darks/dark_1.fits").phase, ImportItemPhase::Moved);
    assert_eq!(raw_set_cameras(library).await, [a.id], "the import alone formed it");

    dark(&fixture.calibration.join("darks/dark_0.fits"), "2026-10-14T12:10:00");
    scan_support::scan_to_end(library, fixture.calibration_id.unwrap()).await;
    let sets = raw_set_sessions(library).await;
    assert_eq!(sets.len(), 1, "{sets:?}");
    assert_eq!(library.catalog().session(sets[0].0).await.unwrap().assets.len(), 2);
    assert_eq!(sets[0].1, None, "A never labels the scanned dark");
}

/// Review 11 (3): a foreign dark hidden from the set while Move indexes
/// still counts, and so does it once it is back: the set never reads A.
#[tokio::test]
async fn a_hidden_foreign_dark_still_keeps_the_import_camera_off_its_set() {
    let fixture = Fixture::new().await;
    let library = &fixture.library;
    let (a, _b) = two_cameras(library).await;
    dark(&fixture.card.join("darks/dark_1.fits"), "2026-10-14T12:00:00");
    let preview = fixture.preview().await;
    let one = seqs(&preview, &["darks/dark_1.fits"]);
    let chosen =
        library.choose_import_camera(preview.id, preview.revision, &one, a.id).await.unwrap();
    let started = library.start_import(chosen.id, chosen.revision, ImportMode::Move).await.unwrap();
    scan_unlinked_dark(&fixture).await;
    let foreign = fixture.calibration.join("darks/dark_0.fits");
    let kept = fixture.temp.path().join("dark_0.kept");
    fs::rename(&foreign, &kept).unwrap();
    let calibration = fixture.calibration_id.unwrap();
    scan_support::scan_to_end(library, calibration).await;

    let done = library.run_import(started.id, as_dyn(&fixture.trash())).await.unwrap();
    assert_eq!(item(&done, "darks/dark_1.fits").phase, ImportItemPhase::Moved);
    assert_eq!(raw_set_sessions(library).await[0].1, None, "the hidden dark still counts");
    fs::rename(&kept, &foreign).unwrap();
    scan_support::scan_to_end(library, calibration).await;
    let sets = raw_set_sessions(library).await;
    assert_eq!(sets.len(), 1, "{sets:?}");
    assert_eq!(sets[0].1, None, "back in the set, it still keeps A off");
}

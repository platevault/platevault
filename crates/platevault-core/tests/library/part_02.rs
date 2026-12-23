use super::*;

/// A library Target with no extent pointed at, with the camera field unknown:
/// containment is unknown, so the session asks for a review.
#[tokio::test]
async fn a_library_target_of_unknown_extent_pointed_at_needs_review() {
    let unknown_field = pointed_fields("120.0", "-10.0", false);
    let state = scanned_target_state(&unknown_field, |library| async move {
        let mine = user_target_at("My nebula", 120.0, -10.0);
        library.catalog().save_target(&mine, None).await.unwrap();
    })
    .await;
    assert_eq!(state, (AssociationState::NeedsReview, None));
}

/// A stored extent survives the save: a user Target's own extent associates
/// after a reopen, and a saved size smaller than the seed's is the one used.
#[tokio::test]
async fn a_saved_targets_extent_survives_a_reopen_and_decides_containment() {
    let off_centre = pointed_fields("120.1", "-10.0", true);
    let mine = user_target_at("My nebula", 120.0, -10.0);
    let id = mine.id;
    let state = scanned_target_state(&off_centre, |library| async move {
        let mut sized = mine;
        sized.angular_size = Some(extent(30.0, 30.0));
        library.catalog().save_target(&sized, None).await.unwrap();
    })
    .await;
    assert_eq!(state, (AssociationState::Suggested, Some(id)), "its own extent holds the pointing");

    // 10' east of M 31's centre: inside the seed's 199.5' x 70.8', outside 2'.
    let near_m31 = pointed_fields("10.907", "41.26875", true);
    let state = scanned_target_state(&near_m31, |library| async move {
        let query = TargetQuery { text: Some("M31".into()), cone: None, limit: 1 };
        let mut m31 = library.search_targets(&query).await.unwrap().remove(0).candidate;
        assert!(m31.angular_size.is_some_and(|size| size.major_arcmin > 100.0));
        m31.angular_size = Some(extent(2.0, 2.0));
        library.catalog().record_seed_target(&m31).await.unwrap();
    })
    .await;
    assert_eq!(state, (AssociationState::Unresolved, None), "the saved 2' extent, not the seed's");
}

/// D-W124: admission recomputes containment against the current library
/// Targets instead of trusting the stored suggestion. A scan with only M 31
/// saved suggests M 31 for frames pointed at M 32, inside both footprints.
/// Adding M 32 afterwards, with no rescan, makes the pointing ambiguous:
/// M 31 no longer counts as confirmed, though the stored row still names it.
#[tokio::test]
async fn a_target_added_after_the_scan_makes_the_pointing_ambiguous_at_admission() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("captures");
    std::fs::create_dir(&root).unwrap();
    support::fits(&root.join("light.fits"), &pointed_fields("10.67427", "40.86517", true)).unwrap();
    let library = Library::open(&temp.path().join("library.sqlite"), None).await.unwrap();
    keep_m31(&library).await;
    let location = library
        .register_location(NativePath::from_path(&root), "Captured".into(), LocationRole::Captures)
        .await
        .unwrap();
    assert_eq!(scan_to_end(&library, location.id).await.state, ScanState::Completed);
    let stored_target = |detail: &persistence_library::SessionDetail| {
        detail
            .associations
            .iter()
            .find(|association| association.kind == AssociationKind::Target)
            .map(|association| (association.state.clone(), association.subject_id))
            .unwrap()
    };
    let sessions = library.catalog().list_sessions(&SessionQuery::default()).await.unwrap();
    let session = sessions[0].session.id;
    let stored = library.catalog().session(session).await.unwrap();
    let (state, subject) = stored_target(&stored);
    assert_eq!(state, AssociationState::Suggested, "M 31 is the one saved match");
    let confirmed = || async {
        library.catalog().session_admission(session).await.unwrap().intake.target_confirmed
    };
    assert!(confirmed().await, "the sole containing Target counts as confirmed");

    let query = TargetQuery { text: Some("M32".into()), cone: None, limit: 1 };
    let m32 = library.search_targets(&query).await.unwrap().remove(0).candidate;
    assert_eq!(m32.designation, "M 32");
    library.catalog().act_on_target_search_result(&m32, true).await.unwrap();

    let stored = library.catalog().session(session).await.unwrap();
    assert_eq!(stored_target(&stored), (state, subject), "no rescan: the row is unchanged");
    assert!(!confirmed().await, "two containing Targets: M 31 no longer counts as confirmed");
}

/// D-W124: the one current Target holding the pointing is the session's
/// Target, whatever the stored suggestion names. After M 32 is added and
/// M 31 shrinks to 2', only M 32 holds the lights: admission takes it and
/// Create Project prefills it, with no rescan. Adding the first matching
/// Target after a scan of an empty library does the same.
#[tokio::test]
async fn the_sole_current_match_is_the_target_after_a_shrink_or_a_first_add() {
    let (_temp, library, session) = scanned_at_m32(true).await;
    let m31 = seed_target(&library, "M31").await;
    let stored = library.catalog().session(session).await.unwrap();
    assert_eq!(stored_target(&stored), (AssociationState::Suggested, Some(m31.id)));
    let m32 = seed_target(&library, "M32").await;
    library.catalog().act_on_target_search_result(&m32, true).await.unwrap();
    let narrow = TargetCandidate { angular_size: Some(extent(2.0, 2.0)), ..m31.clone() };
    library.catalog().record_seed_target(&narrow).await.unwrap();
    let stored = library.catalog().session(session).await.unwrap();
    assert_eq!(stored_target(&stored), (AssociationState::Suggested, Some(m31.id)), "no rescan");
    let intake = library.catalog().session_admission(session).await.unwrap().intake;
    assert!(intake.target_confirmed, "M 32 alone holds the lights");
    let read = library.session(session).await.unwrap();
    assert_eq!(read.current_target, Some(m32.id), "the session read names the resolved Target");
    let prefill = library.catalog().project_prefill(session).await.unwrap();
    assert_eq!(prefill.subjects[0].target_id, m32.id, "the joined Target is M 32");
    assert_eq!(prefill.name, "M 32");
    assert_eq!(
        library
            .catalog()
            .session_filter_counts(InventoryProbe::default())
            .await
            .unwrap()
            .needs_target,
        0
    );

    let (_temp, library, session) = scanned_at_m32(false).await;
    let stored = library.catalog().session(session).await.unwrap();
    assert_eq!(stored_target(&stored).1, None, "nothing was saved at the scan");
    assert_eq!(library.session(session).await.unwrap().current_target, None);
    let m32 = seed_target(&library, "M32").await;
    library.catalog().act_on_target_search_result(&m32, true).await.unwrap();
    let intake = library.catalog().session_admission(session).await.unwrap().intake;
    assert!(intake.target_confirmed, "the first matching Target is the session's");
    assert_eq!(library.session(session).await.unwrap().current_target, Some(m32.id));
    let prefill = library.catalog().project_prefill(session).await.unwrap();
    assert_eq!(prefill.subjects[0].target_id, m32.id);
}

/// D-W124, review probe: every reader of a session's Target follows the
/// current association, never the stored suggestion. Two 300 s lights scanned
/// with only M 31 saved store M 31; adding M 32 and shrinking M 31 to 2', with
/// no rescan, moves them to M 32. Archive naming, coverage, Target activity,
/// My Targets marks and Project candidates all name M 32 and credit M 31
/// nothing.
#[tokio::test]
async fn every_target_reader_follows_the_current_association_not_the_stored_row() {
    let (_temp, library, session) = scanned_at_m32(true).await;
    let catalog = library.catalog();
    let m31 = seed_target(&library, "M31").await;
    let m32 = seed_target(&library, "M32").await;
    let rig = Equipment {
        id: Uuid::new_v4(),
        name: "Probe rig".into(),
        camera: None,
        telescope: None,
        focal_length_mm: None,
        pixel_size_um: None,
        sensor_width_px: None,
        sensor_height_px: None,
        color_kind: None,
        decision_revision: 0,
        state: AssociationState::Confirmed,
        provenance: Provenance::User,
    };
    let rig = catalog.save_equipment(&rig, None).await.unwrap();
    let current = catalog.session(session).await.unwrap().summary.session;
    catalog.confirm_equipment(&[expected_session_of(&current)], rig.id).await.unwrap();
    let project_on = |name: &'static str, target: Uuid| {
        let input = ProjectInput {
            name: name.into(),
            notes: None,
            subjects: vec![SubjectInput { target_id: target, name: None }],
            rig_ids: vec![rig.id],
            goals: Vec::new(),
        };
        async move { catalog.create_project(&input).await.unwrap() }
    };
    let on_m31 = project_on("On M 31", m31.id).await;
    let sessions = BTreeSet::from([session]);
    let captured = |coverage: TargetCoverage| -> f64 {
        coverage.contributions.iter().map(|c| c.captured_seconds).sum()
    };
    let candidate_sessions = |project: Uuid| async move {
        let found = catalog.project_candidates(project).await.unwrap();
        found.into_iter().map(|candidate| candidate.session_id).collect::<Vec<_>>()
    };

    // Before: M 31 is the one current match, as stored.
    let names = catalog.archive_assets(&sessions).await.unwrap();
    assert!(names.iter().all(|a| a.target.as_deref() == Some("M 31")), "{names:?}");
    assert!((captured(catalog.target_coverage(m31.id).await.unwrap()) - 600.0).abs() < 1e-9);
    assert_eq!(candidate_sessions(on_m31.id).await, [session]);

    library.catalog().act_on_target_search_result(&m32, true).await.unwrap();
    let narrow = TargetCandidate { angular_size: Some(extent(2.0, 2.0)), ..m31.clone() };
    catalog.record_seed_target(&narrow).await.unwrap();
    let stored = catalog.session(session).await.unwrap();
    assert_eq!(stored_target(&stored), (AssociationState::Suggested, Some(m31.id)), "no rescan");
    let on_m32 = project_on("On M 32", m32.id).await;

    let names = catalog.archive_assets(&sessions).await.unwrap();
    assert_eq!(names.len(), 2);
    assert!(names.iter().all(|a| a.target.as_deref() == Some("M 32")), "{names:?}");
    assert!(captured(catalog.target_coverage(m31.id).await.unwrap()).abs() < 1e-9);
    assert!((captured(catalog.target_coverage(m32.id).await.unwrap()) - 600.0).abs() < 1e-9);
    let activity = catalog.target_activity().await.unwrap();
    assert!(!activity.contains_key(&m31.id), "M 31 has no session now");
    assert_eq!(activity.get(&m32.id).map(|a| a.sessions), Some(1));
    let marks = catalog.my_target_marks().await.unwrap();
    assert!(marks.sessions.contains(&m32.id) && !marks.sessions.contains(&m31.id));
    assert_eq!(candidate_sessions(on_m31.id).await, Vec::<Uuid>::new());
    assert_eq!(candidate_sessions(on_m32.id).await, [session]);
}

/// D-W124: with both M 31 and M 32 holding the lights, the session needs a
/// Target: it is counted in "Needs a Target", not ready, and Create Project
/// prefills no Target.
#[tokio::test]
async fn an_ambiguous_pointing_needs_a_target_in_the_filter_and_the_prefill() {
    let (_temp, library, session) = scanned_at_m32(true).await;
    let m32 = seed_target(&library, "M32").await;
    library.catalog().act_on_target_search_result(&m32, true).await.unwrap();
    let intake = library.catalog().session_admission(session).await.unwrap().intake;
    assert!(!intake.target_confirmed);
    let counts = library.catalog().session_filter_counts(InventoryProbe::default()).await.unwrap();
    assert_eq!((counts.needs_target, counts.not_in_any_project), (1, 0));
    let query =
        SessionQuery { filter: Some(SessionFilter::NeedsTarget), ..SessionQuery::default() };
    let listed = library.catalog().list_sessions(&query).await.unwrap();
    assert_eq!(listed.iter().map(|row| row.session.id).collect::<Vec<_>>(), [session]);
    let prefill = library.catalog().project_prefill(session).await.unwrap_err();
    assert!(matches!(prefill, LibraryError::InvalidInput(_)), "{prefill:?}");
}

// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

/// D-W125: an indexed session Target appears in My targets alongside saved
/// favourites and Project subjects; listing it does not favourite it.
#[tokio::test]
async fn my_targets_page_includes_a_target_with_an_indexed_session() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("captures");
    std::fs::create_dir_all(&root).unwrap();
    let fits = root.join("ngc7000.fits");
    support::fits(
        &fits,
        &[
            ("IMAGETYP", "'LIGHT'"),
            ("FILTER", "'Ha'"),
            ("EXPTIME", "300"),
            ("DATE-OBS", "'2026-09-18T22:00:00Z'"),
            ("OBJECT", "'NGC 7000'"),
            ("RA", "314.75"),
            ("DEC", "44.33"),
            ("FOCALLEN", "400"),
            ("XPIXSZ", "3.76"),
        ],
    )
    .unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let location = library
        .register_location(NativePath::from_path(&root), "Captured".into(), LocationRole::Captures)
        .await
        .unwrap();
    let candidate = user_target(&UserTargetInput {
        designation: "NGC 7000".into(),
        aliases: Vec::new(),
        common_name: None,
        object_type: ObjectType::EmissionNebula,
        coordinates: Some(SkyCoordinates {
            ra_deg: 314.75,
            dec_deg: 44.33,
            frame: ICRS_FRAME.into(),
        }),
    })
    .unwrap();
    library.catalog().save_target(&candidate, None).await.unwrap();
    let generation = library.catalog().target_generation().await.unwrap();

    let watch = scan_support::ScanWatch::new(&library);
    let started = library.start_scan(location.id, None).await.unwrap();
    let terminal = watch.terminal(started.id, std::time::Duration::from_secs(120)).await;
    assert_eq!(terminal.state, ScanState::Completed, "{terminal:?}");
    let session = library
        .catalog()
        .list_sessions(&SessionQuery::default())
        .await
        .unwrap()
        .into_iter()
        .find(|summary| !summary.session.asset_ids.is_empty())
        .unwrap()
        .session;
    library
        .catalog()
        .associate_target(
            &[ExpectedSession {
                session_id: session.id,
                grouping_revision: session.grouping_revision,
                decision_revision: session.decision_revision,
            }],
            candidate.id,
        )
        .await
        .unwrap();
    let detail = library.catalog().session(session.id).await.unwrap();
    let association = detail
        .associations
        .iter()
        .find(|association| association.kind == AssociationKind::Target)
        .expect("the indexed session has a Target association");
    assert_eq!(association.subject_id, Some(candidate.id));
    assert_eq!(association.state, AssociationState::Confirmed);
    let page = library
        .target_rows(&query(TargetsShow::MyTargets, None, date!(2026 - 10 - 10)))
        .await
        .unwrap();
    assert_eq!(designations(&page), ["NGC 7000"]);
    let target = row(&page, candidate.id);
    assert!(target.saved, "an indexed session's Target record remains saved");
    assert!(!target.favourite, "a session does not make its Target a favourite");
    assert!(target.in_my_targets, "an indexed session makes it a My targets member");
    assert_eq!(target.sessions, 1);
    assert_eq!(library.catalog().target_generation().await.unwrap(), generation);
}

// ---------------------------------------------------------------------------
// My targets and Browse
// ---------------------------------------------------------------------------
/// PLAN-TGT-AC-01/16, D-W60: My targets lists the ★ favourites and the subjects
/// of open Projects; IC 1396, not ★, carries its "Summer nebulae" badge, and ★
/// on and off leaves it listed.
#[tokio::test]
async fn my_targets_is_favourites_plus_open_project_subjects_with_badge() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let m31 = seed(&library, "M 31").await;
    let ic1396 = seed(&library, "IC 1396").await;
    let ngc7000 = seed(&library, "NGC 7000").await;
    library.catalog().record_seed_target(&m31).await.unwrap();
    library.catalog().set_favourite(m31.id, true).await.unwrap();
    library.catalog().record_seed_target(&ic1396).await.unwrap();
    library.catalog().record_seed_target(&ngc7000).await.unwrap();
    let summer = library
        .catalog()
        .create_project(&ProjectInput {
            name: "Summer nebulae".into(),
            notes: None,
            subjects: vec![SubjectInput { target_id: ic1396.id, name: None }],
            rig_ids: vec![rig(&library).await],
            goals: Vec::new(),
        })
        .await
        .unwrap();

    let page =
        library.target_rows(&query(TargetsShow::MyTargets, None, date!(2026 - 10 - 10))).await;
    let page = page.unwrap();
    assert_eq!(designations(&page), ["IC 1396", "M 31"], "NGC 7000 is recorded but not listed");
    let ic = row(&page, ic1396.id);
    assert!(!ic.favourite);
    assert!(ic.in_my_targets, "an open-Project subject is in My targets");
    assert_eq!(
        ic.projects,
        [ProjectBadge { project_id: summer.id, name: "Summer nebulae".into() }]
    );
    let andromeda = row(&page, m31.id);
    assert!(andromeda.favourite && andromeda.saved && andromeda.projects.is_empty());
    assert!(
        andromeda.target.catalogues.iter().any(|entry| entry.catalogue == Catalogue::Messier),
        "a saved seed Target reads back its catalogue facts"
    );

    for favourite in [true, false] {
        library.set_favourite(ic1396.id, favourite).await.unwrap();
        let page =
            library.target_rows(&query(TargetsShow::MyTargets, None, date!(2026 - 10 - 10))).await;
        let page = page.unwrap();
        assert_eq!(designations(&page), ["IC 1396", "M 31"]);
        assert_eq!(row(&page, ic1396.id).favourite, favourite);
        assert_eq!(row(&page, ic1396.id).projects.len(), 1);
    }
}

/// PLAN-TGT-FR-01/14: one saved Target's row under a list's planning context
/// is its list row, and says whether it is in My targets as the favourite
/// goes on and off; an unsaved catalogue Target or an unknown id is `NotFound`.
#[tokio::test]
async fn targets_get_reads_one_saved_row_under_the_list_context() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let backyard = site(&library, "Backyard", BACKYARD, "Europe/Amsterdam").await;
    store_criteria(&library, criteria(MoonCriterion::None)).await;
    let m31 = seed(&library, "M 31").await;
    let m33 = seed(&library, "M 33").await;
    library.catalog().record_seed_target(&m31).await.unwrap();
    let mut context = query(TargetsShow::Browse, Some(backyard), date!(2026 - 10 - 10));
    context.catalogues = vec![Catalogue::Messier];

    let detail = library.targets_get(m31.id, &context).await.unwrap();
    let outside = &detail.row;
    assert!(outside.saved && !outside.favourite && !outside.in_my_targets);
    assert!(outside.img_time_minutes.is_some(), "planned at the context's site and night");
    let page = library.target_rows(&context).await.unwrap();
    assert_eq!(outside, row(&page, m31.id), "the Target page shows its list row");
    assert_eq!(
        (&detail.basis, &detail.moon, &detail.darkness, detail.planning_unavailable),
        (&page.basis, &page.moon, &page.darkness, None),
        "and the night its list plans for"
    );

    library.set_favourite(m31.id, true).await.unwrap();
    let inside = library.targets_get(m31.id, &context).await.unwrap().row;
    assert!(inside.favourite && inside.in_my_targets);
    library.set_favourite(m31.id, false).await.unwrap();
    let left = library.targets_get(m31.id, &TargetsQuery::default()).await.unwrap();
    assert!(left.row.saved && !left.row.in_my_targets, "the record stays, out of My targets");
    let default = library.target_rows(&TargetsQuery::default()).await.unwrap();
    assert_eq!(
        (&left.basis, left.planning_unavailable),
        (&default.basis, default.planning_unavailable),
        "the default context is the list's default"
    );

    for unsaved in [m33.id, Uuid::new_v4()] {
        let missing = library.targets_get(unsaved, &context).await.unwrap_err();
        let response = missing.response(None, None);
        assert_eq!(response.code, LibraryErrorCode::NotFound, "{missing:?}");
        assert_eq!(response.identity, Some(unsaved), "names the missing Target");
    }
}

/// PLAN-TGT-FR-15/17, PLAN-FR-10: the Favourite and Project filters apply
/// before the page, so `total` counts every match and a list longer than one
/// page filters whole; a search result carries its Favourite state.
#[tokio::test]
async fn favourite_and_project_filters_apply_before_the_page() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let m31 = seed(&library, "M 31").await;
    let m33 = seed(&library, "M 33").await;
    for candidate in [&m31, &m33] {
        library.catalog().record_seed_target(candidate).await.unwrap();
    }
    library.set_favourite(m33.id, true).await.unwrap();
    let autumn = library
        .catalog()
        .create_project(&ProjectInput {
            name: "Autumn galaxies".into(),
            notes: None,
            subjects: vec![SubjectInput { target_id: m31.id, name: None }],
            rig_ids: vec![rig(&library).await],
            goals: Vec::new(),
        })
        .await
        .unwrap();

    let mut browse = query(TargetsShow::Browse, None, date!(2026 - 10 - 10));
    browse.catalogues = vec![Catalogue::Messier];
    let all = library.target_rows(&browse).await.unwrap().total;
    browse.limit = Some(1);
    let first = library.target_rows(&browse).await.unwrap();
    assert!(first.rows[0].target.id != m33.id, "unfiltered, M 33 is past the first page");

    browse.favourite = Some(true);
    let page = library.target_rows(&browse).await.unwrap();
    assert_eq!((page.total, page.rows[0].target.id), (1, m33.id));
    browse.favourite = Some(false);
    let page = library.target_rows(&browse).await.unwrap();
    assert_eq!(page.total, all - 1);

    browse.favourite = None;
    browse.project_id = Some(autumn.id);
    let page = library.target_rows(&browse).await.unwrap();
    assert_eq!((page.total, page.rows[0].target.id), (1, m31.id));

    let search = library.targets_search("M33").await.unwrap();
    let result = search.results.iter().find(|result| result.target.id == m33.id).unwrap();
    assert!(result.favourite && result.in_my_targets);
    let search = library.targets_search("M31").await.unwrap();
    let result = search.results.iter().find(|result| result.target.id == m31.id).unwrap();
    assert!(!result.favourite && result.in_my_targets, "a Project subject, not a favourite");
}

/// The filter bar (astro_plan-1pnd5): the search and, in My targets, the
/// chosen catalogues narrow every row before the page, so a match past the
/// first page is found and counted.
#[tokio::test]
async fn filter_bar_search_and_catalogues_apply_before_the_page() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let m33 = seed(&library, "M 33").await;
    library.catalog().record_seed_target(&m33).await.unwrap();
    library.set_favourite(m33.id, true).await.unwrap();
    let comet = mine(&library, "My comet", None).await;

    let mut browse = query(TargetsShow::Browse, None, date!(2026 - 10 - 10));
    browse.catalogues = vec![Catalogue::Messier];
    browse.limit = Some(1);
    assert_ne!(
        library.target_rows(&browse).await.unwrap().rows[0].target.id,
        m33.id,
        "M 33 is past the first page"
    );
    browse.text = Some("m33".into());
    let page = library.target_rows(&browse).await.unwrap();
    assert_eq!((page.total, page.rows[0].target.id), (1, m33.id), "found past the first page");
    browse.text = Some("Triangulum".into());
    assert_eq!(library.target_rows(&browse).await.unwrap().total, 1, "by common name");

    let mut mine_query = query(TargetsShow::MyTargets, None, date!(2026 - 10 - 10));
    assert_eq!(library.target_rows(&mine_query).await.unwrap().total, 2);
    mine_query.catalogues = vec![Catalogue::Messier];
    let page = library.target_rows(&mine_query).await.unwrap();
    assert_eq!(designations(&page), [m33.designation.as_str()]);
    mine_query.catalogues = Vec::new();
    mine_query.text = Some("comet".into());
    let page = library.target_rows(&mine_query).await.unwrap();
    assert_eq!((page.total, page.rows[0].target.id), (1, comet.candidate.id));
}

/// The filter bar's edited criteria (astro_plan-1pnd5): the rows plan under
/// them, at the chosen darkness level, and only rows with their minimum time
/// stay; nothing is saved and the stored criteria come back unchanged.
#[tokio::test]
async fn edited_criteria_plan_at_the_chosen_darkness_without_saving() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let backyard = site(&library, "Backyard", BACKYARD, "Europe/Amsterdam").await;
    let stored = criteria(MoonCriterion::None);
    store_criteria(&library, stored).await;
    let m31 = seed(&library, "M 31").await;
    library.catalog().record_seed_target(&m31).await.unwrap();
    library.set_favourite(m31.id, true).await.unwrap();

    let mut request = query(TargetsShow::MyTargets, Some(backyard), date!(2026 - 10 - 10));
    let civil = PlanCriteriaValues {
        darkness: Darkness::Civil,
        min_duration_minutes: 1,
        ..values_of(&stored)
    };
    request.criteria = Some(civil);
    let page = library.target_rows(&request).await.unwrap();
    assert_eq!(page.criteria.values, civil, "planned under the edited criteria");
    assert_eq!(page.criteria.sources.darkness, CriteriaSource::Request);
    assert_eq!(page.criteria.sources.min_altitude_deg, CriteriaSource::Library);
    let civil_minutes = row(&page, m31.id).img_time_minutes.unwrap();

    let astronomical = PlanCriteriaValues { darkness: Darkness::Astronomical, ..civil };
    request.criteria = Some(astronomical);
    let page = library.target_rows(&request).await.unwrap();
    let dark_minutes = row(&page, m31.id).img_time_minutes.unwrap();
    assert!(dark_minutes < civil_minutes, "astronomical {dark_minutes} < civil {civil_minutes}");

    request.criteria =
        Some(PlanCriteriaValues { min_duration_minutes: civil_minutes, ..astronomical });
    assert_eq!(
        library.target_rows(&request).await.unwrap().total,
        0,
        "short of the minimum at astronomical"
    );
    request.criteria = Some(PlanCriteriaValues { min_duration_minutes: civil_minutes, ..civil });
    assert_eq!(library.target_rows(&request).await.unwrap().total, 1, "enough at civil");
    let after = library
        .target_rows(&query(TargetsShow::MyTargets, Some(backyard), date!(2026 - 10 - 10)))
        .await
        .unwrap();
    assert_eq!(after.criteria.values, values_of(&stored), "nothing saved");
    assert_eq!(after.criteria.sources, CriteriaSources::all(CriteriaSource::Library));
}

/// PLAN-TGT-FR-15: Suitable filters keep the rows where a chosen band is good
/// or marginal and, without a sort, order them by the longest clear time
/// among the chosen bands, descending; a header sort still applies.
#[tokio::test]
async fn suitable_filters_keep_suited_rows_by_clear_time() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let backyard = site(&library, "Backyard", BACKYARD, "Europe/Amsterdam").await;
    let andromeda = mine(&library, "Andromeda", Some((10.684_708, 41.268_75))).await.candidate.id;
    let alcyone = mine(&library, "Alcyone", Some((56.75, 24.116_667))).await.candidate.id;
    mine(&library, "Unplaced", None).await;
    store_criteria(&library, criteria(MoonCriterion::None)).await;
    // Under a curve asking 180° no band suits; one asking nothing suits.
    let mut moon = library_moon(&library).await;
    let never = MoonAvoidanceCurve { distance_deg: 180.0, width_days: 30.0 };
    for band in [Band::L, Band::R, Band::G, Band::B, Band::Ha, Band::Sii] {
        moon.set(band, never);
    }
    let always = MoonAvoidanceCurve { distance_deg: 0.0, width_days: 7.0 };
    moon.set(Band::Oiii, always);
    save_moon(&library, &moon).await;

    let mut request = query(TargetsShow::MyTargets, Some(backyard), date!(2026 - 10 - 25));
    let all = library.target_rows(&request).await.unwrap();
    assert_eq!(all.total, 3);
    request.suitable_bands = vec![Band::Ha];
    assert_eq!(library.target_rows(&request).await.unwrap().total, 0, "Ha suits no Target");

    request.suitable_bands = vec![Band::Ha, Band::Oiii];
    let oiii = |id: Uuid| {
        row(&all, id).bands.iter().find(|state| state.band == Band::Oiii).unwrap().clear_minutes
    };
    let mut expected = vec![alcyone, andromeda];
    expected.sort_by_key(|id| std::cmp::Reverse(oiii(*id)));
    let page = library.target_rows(&request).await.unwrap();
    let ids: Vec<Uuid> = page.rows.iter().map(|row| row.target.id).collect();
    assert_eq!(ids, expected, "Unplaced has no grades; the longest clear time leads");
    assert_ne!(oiii(alcyone), oiii(andromeda), "the clear times differ, so the order says so");

    request.sort = Some(TargetsSort { column: TargetsColumn::Designation, descending: false });
    let page = library.target_rows(&request).await.unwrap();
    assert_eq!(designations(&page), ["Alcyone", "Andromeda"], "a header sort wins");
}

/// PLAN-TGT-AC-02, PV-PLAN-SC-05: Browse with no catalogue and no preset lists
/// zero rows and asks for one; Messier then lists the Messier objects.
#[tokio::test]
async fn browse_without_catalogue_or_preset_lists_zero() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let backyard = site(&library, "Backyard", BACKYARD, "Europe/Amsterdam").await;
    let mut browse = query(TargetsShow::Browse, Some(backyard), date!(2026 - 10 - 10));

    let empty = library.target_rows(&browse).await.unwrap();
    assert_eq!(empty.rows, [] as [platevault_core::TargetRow; 0]);
    assert_eq!(empty.total, 0);
    assert!(empty.needs_catalogue_or_preset);

    browse.catalogues = vec![Catalogue::Messier];
    let messier = library.target_rows(&browse).await.unwrap();
    assert!(!messier.needs_catalogue_or_preset);
    assert!(messier.total >= 100, "{} Messier rows", messier.total);
    assert!(messier.rows.iter().all(|row| {
        row.target.catalogues.iter().any(|entry| entry.catalogue == Catalogue::Messier)
    }));
    let messier_named: Vec<&str> =
        designations(&messier).into_iter().filter(|name| name.starts_with("M ")).collect();
    assert_eq!(&messier_named[..4], ["M 1", "M 2", "M 3", "M 4"], "Designation sorts naturally");
    assert!(messier.rows.iter().all(|row| !row.saved && !row.favourite));

    browse.limit = Some(10);
    browse.offset = 5;
    let page = library.target_rows(&browse).await.unwrap();
    assert_eq!(page.total, messier.total);
    assert_eq!(designations(&page), designations(&messier)[5..15]);
}

/// PLAN-TGT-AC-03/15, PLAN-TGT-FR-03: search is read-only; clicking resolves
/// current library state, opening an existing member unchanged or adding it as a favourite.
#[tokio::test]
async fn search_is_read_only_and_result_action_uses_current_membership() {
    let endpoint = serve_tap(
        "oid\tmain_id\tra\tdec\totype_txt\tV\tgaldim_majaxis\tgaldim_minaxis\tgaldim_angle\n\
         9001\t\"PVQ  Nebula\"\t300.0\t40.0\t\"HII\"\t12.0\t\t\t\n",
        "id\n\"PVQ  Nebula\"\n",
    );
    let temp = tempfile::tempdir().unwrap();
    let config = SimbadConfig::from_settings(endpoint, 5);
    let library = Library::open(&temp.path().join("library.sqlite"), Some(&config)).await.unwrap();
    let m31 = seed(&library, "M 31").await;

    let generation = library.catalog().target_generation().await.unwrap();
    let stale_unmarked = library.targets_search("M31").await.unwrap().results.remove(0);
    assert_eq!(stale_unmarked.source, TargetsSearchSource::Catalogue);
    assert_eq!(
        library.catalog().target_generation().await.unwrap(),
        generation,
        "search alone writes nothing"
    );
    library.catalog().record_seed_target(&m31).await.unwrap();
    library.catalog().set_favourite(m31.id, true).await.unwrap();
    let existing = library.targets_search_result_action(&stale_unmarked).await.unwrap();
    let current = library.catalog().target(m31.id).await.unwrap();
    let mine = library
        .target_rows(&query(TargetsShow::MyTargets, None, date!(2026 - 10 - 10)))
        .await
        .unwrap();
    let with_facts = TargetRecord { candidate: row(&mine, m31.id).target.clone(), ..current };
    assert!(with_facts.candidate.angular_size.is_some(), "Open carries the catalogue facts");
    assert_eq!(existing, TargetsSearchAction::Open { target: with_facts });
    assert_eq!(library.catalog().target_generation().await.unwrap(), generation + 1);
    assert!(library.catalog().my_target_marks().await.unwrap().favourites.contains(&m31.id));

    let stale_marked = library.targets_search("M31").await.unwrap().results.remove(0);
    library.set_favourite(m31.id, false).await.unwrap();
    let readded = library.targets_search_result_action(&stale_marked).await.unwrap();
    assert!(
        matches!(readded, TargetsSearchAction::Added { target } if target.candidate.id == m31.id)
    );
    assert!(library.catalog().my_target_marks().await.unwrap().favourites.contains(&m31.id));

    let generation = library.catalog().target_generation().await.unwrap();
    for text in ["M31", "M 31", "m31", " m 31 "] {
        let found = library.targets_search(text).await.unwrap();
        let first = &found.results[0];
        assert_eq!(first.target.id, m31.id, "{text:?}");
        assert_eq!(first.source, TargetsSearchSource::MyTargets, "{text:?}");
        assert!(first.in_my_targets, "{text:?}");
        assert_eq!(found.results.iter().filter(|r| r.target.id == m31.id).count(), 1);
    }

    let found = library.targets_search("ngc 7000").await.unwrap();
    let catalogue = found.results.iter().find(|r| r.target.designation == "NGC 7000").unwrap();
    let catalogue = catalogue.clone();
    assert_eq!(catalogue.source, TargetsSearchSource::Catalogue);
    assert!(!catalogue.in_my_targets);
    assert_eq!(found.simbad, SimbadSearch::Searched);

    let found = library.targets_search("PVQ Nebula").await.unwrap();
    let simbad = found.results.iter().find(|r| r.source == TargetsSearchSource::Simbad).unwrap();
    let simbad = simbad.clone();
    assert_eq!(simbad.target.designation, "PVQ Nebula");
    assert!(!simbad.in_my_targets);
    assert_eq!(
        library.catalog().target_generation().await.unwrap(),
        generation,
        "search writes nothing"
    );

    let added = library.targets_search_result_action(&catalogue).await.unwrap();
    assert!(matches!(
        added,
        TargetsSearchAction::Added { target } if target.candidate.id == catalogue.target.id
    ));
    let again = library.targets_search("NGC7000").await.unwrap();
    let ngc = again.results.iter().find(|r| r.target.id == catalogue.target.id).unwrap();
    assert_eq!(ngc.source, TargetsSearchSource::MyTargets);

    let TargetsSearchAction::Added { target } =
        library.targets_search_result_action(&simbad).await.unwrap()
    else {
        panic!("a SIMBAD result outside My targets is added");
    };
    assert!(matches!(target.candidate.provenance, Provenance::Provider { .. }));
    let mine =
        library.target_rows(&query(TargetsShow::MyTargets, None, date!(2026 - 10 - 10))).await;
    assert_eq!(designations(&mine.unwrap()), ["M 31", "NGC 7000", "PVQ Nebula"]);
}

/// A stale candidate that no longer resolves through the live library, seed or
/// provider cannot use its client-supplied Target fields to create a record.
#[tokio::test]
async fn stale_search_result_without_canonical_target_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let missing = TargetsSearchResult {
        target: user_target(&UserTargetInput {
            designation: "Gone custom target".into(),
            aliases: Vec::new(),
            common_name: None,
            object_type: ObjectType::Galaxy,
            coordinates: None,
        })
        .unwrap(),
        source: TargetsSearchSource::Catalogue,
        favourite: false,
        in_my_targets: false,
        matched_alias: None,
    };
    assert!(matches!(
        library.targets_search_result_action(&missing).await,
        Err(LibraryError::NotFound(_))
    ));
}

/// PLAN-TGT-AC-19: clicking an open Project's subject that is not a favourite
/// opens it; being in My targets through the Project does not star it.
#[tokio::test]
async fn result_action_opens_open_project_subject_without_starring() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let ic1396 = seed(&library, "IC 1396").await;
    library.catalog().record_seed_target(&ic1396).await.unwrap();
    library
        .catalog()
        .create_project(&ProjectInput {
            name: "Summer nebulae".into(),
            notes: None,
            subjects: vec![SubjectInput { target_id: ic1396.id, name: None }],
            rig_ids: vec![rig(&library).await],
            goals: Vec::new(),
        })
        .await
        .unwrap();
    let generation = library.catalog().target_generation().await.unwrap();

    let found = library.targets_search("IC 1396").await.unwrap();
    let result = found.results.iter().find(|r| r.target.id == ic1396.id).unwrap();
    assert!(matches!(
        library.targets_search_result_action(result).await.unwrap(),
        TargetsSearchAction::Open { target } if target.candidate.id == ic1396.id
    ));
    assert!(!library.catalog().my_target_marks().await.unwrap().favourites.contains(&ic1396.id));
    assert_eq!(library.catalog().target_generation().await.unwrap(), generation);
}

/// PLAN-TGT-AC-04: with SIMBAD unreachable the local matches are listed and
/// the results say SIMBAD was not searched; with lookup off they say off.
#[tokio::test]
async fn simbad_unreachable_results_say_not_searched() {
    let closed = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/simbad/sim-tap/sync", closed.local_addr().unwrap());
    drop(closed);
    let temp = tempfile::tempdir().unwrap();
    let config = SimbadConfig::from_settings(endpoint, 2);
    let library = Library::open(&temp.path().join("library.sqlite"), Some(&config)).await.unwrap();

    let found = library.targets_search("m 31").await.unwrap();
    assert_eq!(found.results[0].target.designation, "M 31");
    assert_eq!(found.results[0].source, TargetsSearchSource::Catalogue);
    assert!(matches!(found.simbad, SimbadSearch::NotSearched { .. }), "{:?}", found.simbad);

    let offline = open(&temp.path().join("offline.sqlite")).await;
    let found = offline.targets_search("M31").await.unwrap();
    assert_eq!(found.results[0].target.designation, "M 31");
    assert_eq!(found.simbad, SimbadSearch::Off);
    let blank = offline.targets_search("  ").await.unwrap_err();
    assert!(matches!(blank, LibraryError::InvalidInput(_)), "{blank:?}");
}

/// PLAN-TGT-AC-24: a row's best window is the clear span of the band that
/// gives Img time, so it lies in the night and holds all of Img time; a row
/// with no Img time has none. The unit test `best_window_is_the_clear_span...`
/// in the core crate pins which band and which span.
#[tokio::test]
async fn best_window_spans_the_img_time_bands_clear_minutes() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let backyard = site(&library, "Backyard", BACKYARD, "Europe/Amsterdam").await;
    let andromeda = mine(&library, "Andromeda", Some((10.684_708, 41.268_75))).await.candidate.id;
    let southern = mine(&library, "Southern", Some((84.0, -69.0))).await.candidate.id;
    store_criteria(&library, criteria(MoonCriterion::None)).await;
    let page = library
        .target_rows(&query(TargetsShow::MyTargets, Some(backyard), date!(2026 - 10 - 10)))
        .await
        .unwrap();
    let basis = page.basis.as_ref().unwrap();
    let up = row(&page, andromeda);
    let window = up.best_window.as_ref().expect("Andromeda has clear minutes");
    assert!(window.start_utc < window.end_utc);
    assert!(window.start_utc >= basis.night_start_utc && window.end_utc <= basis.night_end_utc);
    let minutes = u32::try_from((window.end_utc - window.start_utc).whole_minutes()).unwrap();
    assert!(minutes >= up.img_time_minutes.unwrap() && minutes > 0, "{minutes}");
    assert_eq!(row(&page, southern).best_window, None);
}

/// PLAN-TGT-AC-06, PLAN-TGT-FR-05: an Img time of zero names altitude, the
/// Moon or darkness, and every Img time equals the Plan area windows' total
/// under the same site, night and criteria (PV-PLAN-SC-04).
#[tokio::test]
async fn img_time_zero_names_altitude_moon_or_darkness() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let backyard = site(&library, "Backyard", BACKYARD, "Europe/Amsterdam").await;
    let tromso = site(&library, "Tromsø", TROMSO, "Europe/Oslo").await;
    let andromeda = mine(&library, "Andromeda", Some((10.684_708, 41.268_75))).await.candidate.id;
    let southern = mine(&library, "Southern", Some((84.0, -69.0))).await.candidate.id;
    store_criteria(&library, criteria(MoonCriterion::None)).await;
    let avoidance = library_moon(&library).await;

    // A moonless autumn night: Andromeda is up, the southern Target never clears 30°.
    let night = date!(2026 - 10 - 10);
    let page = library.target_rows(&query(TargetsShow::MyTargets, Some(backyard), night)).await;
    let page = page.unwrap();
    let up = row(&page, andromeda);
    assert!(up.img_time_minutes.unwrap() > 0 && up.img_time_zero_reason.is_none());
    let low = row(&page, southern);
    assert_eq!(low.img_time_minutes, Some(0));
    assert_eq!(low.img_time_zero_reason, Some(ImgTimeZeroReason::Altitude));
    assert!(low.max_altitude_deg.unwrap() < 30.0);
    assert_eq!(page.basis.as_ref().unwrap().night, night);

    // Full Moon with the Moon required below the horizon.
    let full = criteria(MoonCriterion::BelowHorizon);
    store_criteria(&library, full).await;
    let page = library
        .target_rows(&query(TargetsShow::MyTargets, Some(backyard), date!(2026 - 10 - 25)))
        .await
        .unwrap();
    assert!(page.moon.as_ref().unwrap().illumination > 0.95);
    let moonlit = row(&page, andromeda);
    assert_eq!(moonlit.img_time_minutes, Some(0));
    assert_eq!(moonlit.img_time_zero_reason, Some(ImgTimeZeroReason::Moon));

    // Midsummer in Tromsø is never astronomically dark.
    let page = library
        .target_rows(&query(TargetsShow::MyTargets, Some(tromso), date!(2026 - 06 - 21)))
        .await;
    let page = page.unwrap();
    for id in [andromeda, southern] {
        assert_eq!(row(&page, id).img_time_minutes, Some(0));
        assert_eq!(row(&page, id).img_time_zero_reason, Some(ImgTimeZeroReason::Darkness));
    }

    // PV-PLAN-SC-04: Img time is the Plan area total; Max alt is no lower than
    // any window's peak.
    for (site, night, criteria) in [
        (backyard, night, full),
        (backyard, night, criteria(MoonCriterion::None)),
        (
            backyard,
            date!(2026 - 10 - 20),
            criteria(MoonCriterion::MinSeparation { min_separation_deg: 60.0 }),
        ),
        (tromso, date!(2026 - 12 - 01), full),
    ] {
        store_criteria(&library, criteria).await;
        // The library criteria keep no flat Moon rule: Home reads none.
        let criteria = PlanCriteria { moon: MoonCriterion::None, ..criteria };
        let page =
            library.target_rows(&query(TargetsShow::MyTargets, Some(site), night)).await.unwrap();
        assert_eq!(page.criteria.values.min_altitude_deg, criteria.min_altitude_deg);
        assert_eq!(page.criteria.values.darkness, criteria.darkness);
        for id in [andromeda, southern] {
            let windows = plan_area(&library, id, site, night, criteria).await;
            let listed = row(&page, id);
            // Img time is the best band's Plan area total under its own curve
            // (PLAN-FR-02), not under the stored Moon criterion.
            let age = planning::NightContext::new(
                &library.catalog().site(site).await.unwrap(),
                night,
                &criteria,
            )
            .unwrap()
            .moon_age_days();
            let mut total = 0;
            for band in [Band::L, Band::R, Band::G, Band::B, Band::Ha, Band::Sii, Band::Oiii] {
                let moon = planning::curve_criterion(avoidance.curve(band), age);
                let curved =
                    plan_area(&library, id, site, night, PlanCriteria { moon, ..criteria }).await;
                total = total.max(curved.windows().map(|window| window.duration_minutes).sum());
            }
            assert_eq!(listed.img_time_minutes, Some(total), "{night} {criteria:?}");
            let max = listed.max_altitude_deg.unwrap();
            assert!(windows.windows().all(|window| window.peak_altitude_deg <= max + 1e-9));
            assert!(listed.lunar_separation_deg.is_some_and(|sep| (0.0..=180.0).contains(&sep)));
            assert!(listed.next_opposition.is_some_and(|date| date >= night));
            assert_eq!(listed.bands.len(), 7);
        }
    }
}

/// 047 FR-012: the page carries each strip band's required Moon separation at
/// the night's Moon age, and the Moon's age in days from full.
#[tokio::test]
async fn page_carries_per_band_required_separation_and_moon_age() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let backyard = site(&library, "Backyard", BACKYARD, "Europe/Amsterdam").await;
    mine(&library, "Andromeda", Some((10.684_708, 41.268_75))).await;
    store_criteria(&library, criteria(MoonCriterion::None)).await;
    let mut moon = library_moon(&library).await;
    let ha = MoonAvoidanceCurve { distance_deg: 30.0, width_days: 7.0 };
    let lum = MoonAvoidanceCurve { distance_deg: 90.0, width_days: 7.0 };
    moon.set(Band::Ha, ha);
    moon.set(Band::L, lum);
    save_moon(&library, &moon).await;
    let full = query(TargetsShow::MyTargets, Some(backyard), date!(2026 - 10 - 25));
    let page = library.target_rows(&full).await.unwrap();
    let age = page.moon.as_ref().unwrap().age_days;
    assert!((0.0..3.0).contains(&age), "full Moon age {age}");
    assert_eq!(page.band_separations.len(), page.bands.len());
    let required = |band| {
        page.band_separations
            .iter()
            .find(|s| s.band == band)
            .unwrap()
            .required_separation_deg
            .unwrap()
    };
    assert!((required(Band::Ha) - ha.min_separation_deg(age)).abs() < 1e-9);
    assert!((required(Band::L) - lum.min_separation_deg(age)).abs() < 1e-9);
    assert!(required(Band::L) > required(Band::Ha));
    let new = query(TargetsShow::MyTargets, Some(backyard), date!(2026 - 11 - 9));
    let new_age = library.target_rows(&new).await.unwrap().moon.unwrap().age_days;
    assert!(new_age > 10.0, "new Moon age {new_age}");
}

/// astro_plan-9vpwc: the page's required separations and its band grades take
/// the saved library Moon curves, as Tonight does: a library save moves them
/// and leaves the workflow settings as they were.
#[tokio::test]
async fn page_takes_the_saved_library_moon_curves() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let backyard = site(&library, "Backyard", BACKYARD, "Europe/Amsterdam").await;
    let andromeda = mine(&library, "Andromeda", Some((10.684_708, 41.268_75))).await.candidate.id;
    store_criteria(&library, criteria(MoonCriterion::None)).await;
    let before = library.workflow_settings().await.unwrap();
    let catalog = library.catalog();
    let saved = catalog.library_plan_criteria().await.unwrap();
    let mut values = saved.criteria;
    let ha = MoonAvoidanceCurve { distance_deg: 177.0, width_days: 7.0 };
    values.moon.set(Band::Ha, ha);
    catalog.save_library_plan_criteria(saved.revision, &values).await.unwrap();
    assert_eq!(library.workflow_settings().await.unwrap(), before);
    let full = query(TargetsShow::MyTargets, Some(backyard), date!(2026 - 10 - 25));
    let page = library.target_rows(&full).await.unwrap();
    let age = page.moon.as_ref().unwrap().age_days;
    curve_all(&library).await;
    let page = library.target_rows(&full).await.unwrap();
    let required = page
        .band_separations
        .iter()
        .find(|s| s.band == Band::Ha)
        .unwrap()
        .required_separation_deg
        .unwrap();
    assert!((required - ha.min_separation_deg(age)).abs() < 1e-9, "Ha required {required}");
    assert!((required - 176.32).abs() < 0.01, "Ha required {required}");
    // 176° from a full Moon that is up all night leaves Ha no window.
    let ha_state = row(&page, andromeda).bands.iter().find(|s| s.band == Band::Ha).unwrap();
    assert_eq!((ha_state.grade, ha_state.clear_minutes), (BandGrade::Poor, 0));
}

/// astro_plan-9vpwc: a Project's list row and the Target page opened from it
/// grade one band the same, under the Project's Moon curve over the library's.
#[tokio::test]
async fn list_and_detail_grade_alike_under_a_project_moon_curve() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let backyard = site(&library, "Backyard", BACKYARD, "Europe/Amsterdam").await;
    let andromeda = mine(&library, "Andromeda", Some((10.684_708, 41.268_75))).await.candidate.id;
    store_criteria(&library, criteria(MoonCriterion::None)).await;
    let esprit = rig(&library).await;
    let ha = RigFilter {
        curve_override: false,
        passbands: platevault_model::passband::legacy_passbands(&[Band::Ha]),
        id: Uuid::new_v4(),
        name: "Ha".into(),
        match_values: vec!["Ha".into()],
        bands: vec![Band::Ha],
    };
    library.save_rig_filters(esprit, &[ha], 0).await.unwrap();
    let catalog = library.catalog();
    let saved = catalog.library_plan_criteria().await.unwrap();
    let mut values = saved.criteria;
    values.moon.set(Band::Ha, MoonAvoidanceCurve { distance_deg: 0.0, width_days: 7.0 });
    catalog.save_library_plan_criteria(saved.revision, &values).await.unwrap();
    let project = catalog
        .create_project(&ProjectInput {
            name: "Galaxies".into(),
            notes: None,
            subjects: vec![SubjectInput { target_id: andromeda, name: None }],
            rig_ids: vec![esprit],
            goals: Vec::new(),
        })
        .await
        .unwrap();
    let over = PlanCriteriaOverride {
        moon: MoonAvoidanceOverride {
            ha: Some(MoonAvoidanceCurve { distance_deg: 177.0, width_days: 7.0 }),
            ..Default::default()
        },
        ..Default::default()
    };
    catalog.save_project_plan_criteria(project.id, 0, &over).await.unwrap();
    let mut list = query(TargetsShow::MyTargets, Some(backyard), date!(2026 - 10 - 25));
    list.rigs = RigSelection::Project { project_id: project.id };
    list.project_id = Some(project.id);
    let page = library.target_rows(&list).await.unwrap();
    let detail = library.targets_get(andromeda, &list).await.unwrap();
    let band = |row: &TargetRow| {
        let s = row.bands.iter().find(|s| s.band == Band::Ha).unwrap();
        (s.grade, s.clear_minutes)
    };
    let listed = band(row(&page, andromeda));
    assert_eq!(listed, (BandGrade::Poor, 0), "the Project curve applies in the list");
    assert_eq!(band(&detail.row), listed, "the detail grades as the list does");
}

/// Spec 047 FR-030 (astro_plan-l61p3, j6uwh): a band is graded by the physical
/// model unless a curve overrides it, per band in the library, per band in the
/// Project, or on every selected filter that passes it; the page's per-band line
/// is the usable multiplier for the first and the separation for the rest.
#[tokio::test]
async fn a_band_is_graded_by_its_curve_only_where_an_override_says_so() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let backyard = site(&library, "Backyard", BACKYARD, "Europe/Amsterdam").await;
    let andromeda = mine(&library, "Andromeda", Some((10.684_708, 41.268_75))).await.candidate.id;
    store_criteria(&library, criteria(MoonCriterion::None)).await;
    let esprit = rig(&library).await;
    let ha = RigFilter {
        curve_override: false,
        passbands: platevault_model::passband::legacy_passbands(&[Band::Ha]),
        id: Uuid::new_v4(),
        name: "Ha".into(),
        match_values: vec!["Ha".into()],
        bands: vec![Band::Ha],
    };
    library.save_rig_filters(esprit, std::slice::from_ref(&ha), 0).await.unwrap();
    let catalog = library.catalog();
    // A curve that asks for no separation: graded by it, the full Moon costs nothing.
    let saved = catalog.library_plan_criteria().await.unwrap();
    let mut values = saved.criteria;
    values.moon.set(Band::Ha, MoonAvoidanceCurve { distance_deg: 0.0, width_days: 7.0 });
    catalog.save_library_plan_criteria(saved.revision, &values).await.unwrap();
    let project = catalog
        .create_project(&ProjectInput {
            name: "Galaxies".into(),
            notes: None,
            subjects: vec![SubjectInput { target_id: andromeda, name: None }],
            rig_ids: vec![esprit],
            goals: Vec::new(),
        })
        .await
        .unwrap();
    let mut list = query(TargetsShow::MyTargets, Some(backyard), date!(2026 - 10 - 25));
    list.rigs = RigSelection::Rig { equipment_id: esprit };
    let read = |list: TargetsQuery| {
        let library = &library;
        async move {
            let page = library.target_rows(&list).await.unwrap();
            let state = *row(&page, andromeda).bands.iter().find(|s| s.band == Band::Ha).unwrap();
            let line = *page.band_separations.iter().find(|s| s.band == Band::Ha).unwrap();
            (state.clear_minutes, line)
        }
    };
    let (physics_minutes, line) = read(list.clone()).await;
    assert_eq!(line.required_separation_deg, None, "physics asks no separation");
    assert_eq!(line.usable_limit, Some(3.0), "the registry's usable limit");
    // The Plan area plans the same night by the same window (astro_plan-l61p3):
    // its minutes are the row's Img time, and its Moon limit is the multiplier.
    let plan_area = || async {
        let request = WindowQuery {
            target_id: andromeda,
            site_id: backyard,
            first_night: date!(2026 - 10 - 25),
            nights: 1,
            criteria: None,
            project_id: None,
            moon_curves: Some(RigSelection::Rig { equipment_id: esprit }),
        };
        let set = library.compute_windows(&request).await.unwrap();
        let minutes: u32 = set.nights[0].windows.iter().map(|w| w.duration_minutes).sum();
        (minutes, set.moon_limits[0])
    };
    let (plan_minutes, limit) = plan_area().await;
    assert_eq!(plan_minutes, physics_minutes, "Plan area and Img time agree by physics");
    assert_eq!((limit.moon, limit.usable_limit), (MoonCriterion::None, Some(3.0)));
    // The library's band override.
    let mut settings = catalog.library_moon_settings().await.unwrap();
    settings.settings.curve_override.insert(Band::Ha);
    catalog.save_library_moon_settings(settings.revision, &settings.settings).await.unwrap();
    let (band_minutes, line) = read(list.clone()).await;
    assert_eq!((line.required_separation_deg.is_some(), line.usable_limit), (true, None));
    let (plan_minutes, limit) = plan_area().await;
    assert_eq!(plan_minutes, band_minutes, "Plan area and Img time agree by the curve");
    assert_eq!(limit.usable_limit, None);
    assert!(
        band_minutes > physics_minutes,
        "{band_minutes} under the curve, {physics_minutes} by physics"
    );
    // The Project turns it off again: the Project's settings win in its own list.
    let off =
        MoonPenaltyOverride { curve_override: [(Band::Ha, false)].into(), ..Default::default() };
    catalog.save_project_moon_settings(project.id, 0, &off).await.unwrap();
    let mut project_list = list.clone();
    project_list.project_id = Some(project.id);
    assert_eq!(read(project_list).await.0, physics_minutes, "the Project override applies");
    assert_eq!(read(list.clone()).await.0, band_minutes, "and only inside the Project");
    // The filter's own override, with the band override back off.
    settings = catalog.library_moon_settings().await.unwrap();
    settings.settings.curve_override.clear();
    catalog.save_library_moon_settings(settings.revision, &settings.settings).await.unwrap();
    assert_eq!(read(list.clone()).await.0, physics_minutes);
    let record = catalog.filter_records().await.unwrap().remove(0);
    let flagged = FilterRecord { curve_override: true, ..record };
    catalog.save_filter_record(&flagged).await.unwrap();
    assert_eq!(
        read(list).await.0,
        band_minutes,
        "the filter's override grades its band by the curve"
    );
}

/// PLAN-FR-02, PLAN-TGT-FR-06 (D-W88): each band of the Filters strip is
/// graded under its own saved Moon-avoidance curve, saved through the
/// library's revision-checked planning criteria (D-W175).
#[tokio::test]
async fn bands_are_graded_under_the_saved_moon_avoidance_curves() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let backyard = site(&library, "Backyard", BACKYARD, "Europe/Amsterdam").await;
    let andromeda = mine(&library, "Andromeda", Some((10.684_708, 41.268_75))).await.candidate.id;
    store_criteria(&library, criteria(MoonCriterion::None)).await;
    curve_all(&library).await;
    // Full Moon, up all night, with no Moon criterion: Img time is above zero
    // and every band is judged by its curve.
    let full = query(TargetsShow::MyTargets, Some(backyard), date!(2026 - 10 - 25));
    let suited = |page: &TargetsPage| -> Vec<Band> {
        let row = row(page, andromeda);
        let img = row.img_time_minutes.unwrap();
        assert!(img > 0);
        for state in &row.bands {
            // A curve asking 180° leaves only the Moon below the horizon, which
            // it never is tonight; a curve asking nothing leaves the Img time.
            let expected =
                if state.suits() { (BandGrade::Good, img) } else { (BandGrade::Poor, 0) };
            assert_eq!((state.grade, state.clear_minutes), expected, "{:?}", state.band);
        }
        row.bands.iter().filter(|state| state.suits()).map(|state| state.band).collect()
    };

    let catalog = library.catalog();
    let record = catalog.library_plan_criteria().await.unwrap();
    assert_eq!(record.criteria.moon, MoonAvoidance::default());
    let read = record.revision;
    let mut values = record.criteria;
    let never = MoonAvoidanceCurve { distance_deg: 180.0, width_days: 30.0 };
    for band in [Band::L, Band::R, Band::G, Band::B, Band::Sii, Band::Oiii] {
        values.moon.set(band, never);
    }
    values.moon.set(Band::Ha, MoonAvoidanceCurve { distance_deg: 0.0, width_days: 7.0 });
    let saved = catalog.save_library_plan_criteria(read, &values).await.unwrap();
    assert_eq!((saved.criteria, saved.revision), (values, read + 1));
    assert_eq!(suited(&library.target_rows(&full).await.unwrap()), [Band::Ha]);

    values.moon.set(Band::Ha, never);
    values.moon.set(Band::Oiii, MoonAvoidanceCurve { distance_deg: 0.0, width_days: 7.0 });
    let stale = catalog.save_library_plan_criteria(read, &values).await.unwrap_err();
    assert!(
        matches!(stale, LibraryError::Conflict { current, .. } if current == saved.revision),
        "{stale:?}"
    );
    assert_eq!(suited(&library.target_rows(&full).await.unwrap()), [Band::Ha], "stale: unchanged");
    catalog.save_library_plan_criteria(saved.revision, &values).await.unwrap();
    assert_eq!(suited(&library.target_rows(&full).await.unwrap()), [Band::Oiii]);
}

/// PLAN-TGT-FR-06/15, PLAN-TGT-AC-18 (D-W88): each band's clear minutes are
/// the Plan area total under its curve's Moon criterion at the night's Moon
/// age, and its grade follows R10-MOON-MODEL §3 from the longest of those
/// windows against the longest Moon-free window: good from 75%, marginal
/// below, poor with none.
#[tokio::test]
async fn band_grades_and_clear_minutes_follow_the_plan_area_under_each_curve() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let backyard = site(&library, "Backyard", BACKYARD, "Europe/Amsterdam").await;
    let andromeda = mine(&library, "Andromeda", Some((10.684_708, 41.268_75))).await.candidate.id;
    let pleiades = mine(&library, "Pleiades", Some((56.75, 24.116_667))).await.candidate.id;
    let stored = criteria(MoonCriterion::MinSeparation { min_separation_deg: 20.0 });
    store_criteria(&library, stored).await;
    curve_all(&library).await;
    let avoidance = library_moon(&library).await;
    let site_record = library.catalog().site(backyard).await.unwrap();
    let mut grades = Vec::new();
    for night in [date!(2026 - 10 - 10), date!(2026 - 10 - 18), date!(2026 - 10 - 25)] {
        let page = library.target_rows(&query(TargetsShow::MyTargets, Some(backyard), night)).await;
        let page = page.unwrap();
        let age =
            planning::NightContext::new(&site_record, night, &stored).unwrap().moon_age_days();
        for id in [andromeda, pleiades] {
            let free =
                plan_area(&library, id, backyard, night, criteria(MoonCriterion::None)).await;
            let free_longest = free.windows().map(|window| window.duration_minutes).max();
            let listed = row(&page, id);
            assert_eq!(listed.bands.len(), 7);
            for state in &listed.bands {
                let moon = planning::curve_criterion(avoidance.curve(state.band), age);
                let curved =
                    plan_area(&library, id, backyard, night, PlanCriteria { moon, ..stored }).await;
                let total: u32 = curved.windows().map(|window| window.duration_minutes).sum();
                let longest = curved.windows().map(|window| window.duration_minutes).max();
                let grade = match (longest, free_longest) {
                    (None, _) => BandGrade::Poor,
                    (Some(curved), Some(free)) if 4 * curved < 3 * free => BandGrade::Marginal,
                    (Some(_), _) => BandGrade::Good,
                };
                assert_eq!(
                    (state.grade, state.clear_minutes),
                    (grade, total),
                    "{night} {id} {:?}",
                    state.band
                );
                grades.push(grade);
            }
        }
    }
    for grade in [BandGrade::Good, BandGrade::Marginal, BandGrade::Poor] {
        assert!(grades.contains(&grade), "the sweep grades a band {grade:?}");
    }
}

/// PLAN-TGT-FR-04/18, PLAN-TGT-AC-24: each row carries its altitude across
/// the night for the sparkline, at [`ALTITUDE_SAMPLES`] instants evenly
/// spaced from the night's start to its end, which the basis names; a
/// Target without coordinates has none.
#[tokio::test]
async fn rows_carry_altitude_samples_across_the_night() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let backyard = site(&library, "Backyard", BACKYARD, "Europe/Amsterdam").await;
    let andromeda = mine(&library, "Andromeda", Some((10.684_708, 41.268_75))).await.candidate.id;
    let unknown = mine(&library, "Unknown", None).await.candidate.id;
    store_criteria(&library, criteria(MoonCriterion::None)).await;
    let night = date!(2026 - 10 - 10);
    let page = library.target_rows(&query(TargetsShow::MyTargets, Some(backyard), night)).await;
    let page = page.unwrap();

    // The night runs from local noon (CEST, UTC+2) to the next local noon.
    let basis = page.basis.as_ref().unwrap();
    assert_eq!(basis.night_start_utc, time::macros::datetime!(2026-10-10 10:00 UTC));
    assert_eq!(basis.night_end_utc, time::macros::datetime!(2026-10-11 10:00 UTC));

    // Andromeda is circumpolar at 52.09° N: geometric altitude peaks at
    // 90° - (52.09° - 41.27°) = 79.18° and bottoms at 41.27° + 52.09° - 90° =
    // 3.36°, each culmination within 15 minutes of a sample.
    let samples = &row(&page, andromeda).altitude_samples_deg;
    assert_eq!(samples.len(), ALTITUDE_SAMPLES);
    let highest = samples.iter().copied().fold(f64::MIN, f64::max);
    let lowest = samples.iter().copied().fold(f64::MAX, f64::min);
    // J2000 coordinates precessed to 2026 move the declination by under 0.5°.
    assert!((78.6..=79.7).contains(&highest), "{highest}");
    assert!((2.8..=3.9).contains(&lowest), "{lowest}");
    assert!(row(&page, andromeda).max_altitude_deg.unwrap() <= highest + 0.1);
    assert_eq!(row(&page, unknown).altitude_samples_deg, Vec::<f64>::new());
    // The Moon penalty series sits on the same instants as the altitude samples.
    let series = row(&page, andromeda).moon_penalty.as_ref().unwrap();
    assert_eq!(series.samples.len(), ALTITUDE_SAMPLES);
    assert_eq!(series.night_start_utc, basis.night_start_utc);
    assert_eq!(series.night_end_utc, basis.night_end_utc);
    assert!(row(&page, unknown).moon_penalty.is_none());
}

/// PLAN-TGT-FR-07: the page carries the night's darkness window at the
/// planning site, at the stored criteria's level, as the night sky gives it;
/// a night never that dark has none.
#[tokio::test]
async fn the_page_carries_the_darkness_window_of_its_night_and_site() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let backyard = site(&library, "Backyard", BACKYARD, "Europe/Amsterdam").await;
    let tromso = site(&library, "Tromsø", TROMSO, "Europe/Oslo").await;
    mine(&library, "Andromeda", Some((10.684_708, 41.268_75))).await;
    store_criteria(&library, criteria(MoonCriterion::None)).await;
    let night = date!(2026 - 10 - 10);
    let page = library.target_rows(&query(TargetsShow::MyTargets, Some(backyard), night)).await;
    let darkness = page.unwrap().darkness.expect("an autumn night is astronomically dark");
    let sky = library.night_sky(backyard, night, Darkness::Astronomical).await.unwrap();
    assert_eq!(Some(darkness), sky.darkness);

    let summer = query(TargetsShow::MyTargets, Some(tromso), date!(2026 - 06 - 21));
    let page = library.target_rows(&summer).await.unwrap();
    assert!(page.basis.is_some() && page.darkness.is_none());
}

/// PLAN-TGT-FR-01: the Targets list reads Home's criteria, the library
/// criteria seeded on creation (contract `plan-criteria-ipc.md` v3). Without
/// a site, My targets still lists with planning unavailable naming the site;
/// with one, the seed computes and a saved change is what the page reads.
#[tokio::test]
async fn without_a_site_rows_list_with_planning_unavailable() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let andromeda = mine(&library, "Andromeda", Some((10.684_708, 41.268_75))).await.candidate.id;
    let night = date!(2026 - 10 - 10);
    let page = library.target_rows(&query(TargetsShow::MyTargets, None, night)).await.unwrap();
    assert_eq!(page.planning_unavailable, Some(PlanningUnknownReason::NoSite));

    let backyard = site(&library, "Backyard", BACKYARD, "Europe/Amsterdam").await;
    let request = query(TargetsShow::MyTargets, Some(backyard), night);
    let page = library.target_rows(&request).await.unwrap();
    assert_eq!(page.planning_unavailable, None, "the seeded library criteria apply");
    assert_eq!((page.total, designations(&page)), (1, vec!["Andromeda"]));
    assert!(row(&page, andromeda).favourite);

    store_criteria(&library, criteria(MoonCriterion::None)).await;
    let page = library.target_rows(&request).await.unwrap();
    assert_eq!(page.planning_unavailable, None);
    assert_eq!(page.criteria.values, values_of(&criteria(MoonCriterion::None)));
    assert!(row(&page, andromeda).img_time_minutes.is_some());
}

/// PLAN-TGT-AC-07, PLAN-TGT-FR-04: unknown values sort last in either
/// direction, and a Target without catalogued coordinates names the reason.
#[tokio::test]
async fn unknown_sorts_last() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let backyard = site(&library, "Backyard", BACKYARD, "Europe/Amsterdam").await;
    let high = mine(&library, "B high", Some((10.684_708, 41.268_75))).await.candidate.id;
    let unknown = mine(&library, "A unknown", None).await.candidate.id;
    let low = mine(&library, "C low", Some((300.0, 5.0))).await.candidate.id;
    store_criteria(&library, criteria(MoonCriterion::None)).await;
    let mut request = query(TargetsShow::MyTargets, Some(backyard), date!(2026 - 10 - 10));
    let page = library.target_rows(&request).await.unwrap();
    assert_eq!(designations(&page), ["A unknown", "B high", "C low"]);
    let blank = row(&page, unknown);
    assert_eq!(blank.unknown_reason, Some(PlanningUnknownReason::TargetCoordinatesUnknown));
    assert!(blank.max_altitude_deg.is_none() && blank.lunar_separation_deg.is_none());
    assert!(blank.img_time_minutes.is_none() && blank.next_opposition.is_none());
    assert!(blank.bands.is_empty() && blank.recommendation.is_none());
    assert_eq!(blank.altitude_samples_deg, Vec::<f64>::new());

    for column in [
        TargetsColumn::Altitude,
        TargetsColumn::MaxAlt,
        TargetsColumn::Lunar,
        TargetsColumn::ImgTime,
        TargetsColumn::Filters,
        TargetsColumn::Opposition,
    ] {
        for descending in [false, true] {
            request.sort = Some(TargetsSort { column, descending });
            let page = library.target_rows(&request).await.unwrap();
            let order: Vec<Uuid> = page.rows.iter().map(|row| row.target.id).collect();
            assert_eq!(order[2], unknown, "{column:?} descending={descending}");
        }
    }
    request.sort = Some(TargetsSort { column: TargetsColumn::MaxAlt, descending: true });
    let page = library.target_rows(&request).await.unwrap();
    assert_eq!(page.rows.iter().map(|row| row.target.id).collect::<Vec<_>>(), [high, low, unknown]);
    request.sort = Some(TargetsSort { column: TargetsColumn::MaxAlt, descending: false });
    let page = library.target_rows(&request).await.unwrap();
    assert_eq!(page.rows.iter().map(|row| row.target.id).collect::<Vec<_>>(), [low, high, unknown]);
}

/// PLAN-TGT-FR-04: Favourite sorts like every column; favourites first when
/// descending, ties by Designation.
#[tokio::test]
async fn favourite_column_sorts_both_ways() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let m31 = seed(&library, "M 31").await;
    let ic1396 = seed(&library, "IC 1396").await;
    library.catalog().record_seed_target(&m31).await.unwrap();
    library.catalog().set_favourite(m31.id, true).await.unwrap();
    library.catalog().record_seed_target(&ic1396).await.unwrap();
    library
        .catalog()
        .create_project(&ProjectInput {
            name: "Summer nebulae".into(),
            notes: None,
            subjects: vec![SubjectInput { target_id: ic1396.id, name: None }],
            rig_ids: vec![rig(&library).await],
            goals: Vec::new(),
        })
        .await
        .unwrap();
    let mut request = query(TargetsShow::MyTargets, None, date!(2026 - 10 - 10));
    for (descending, expected) in [(true, ["M 31", "IC 1396"]), (false, ["IC 1396", "M 31"])] {
        request.sort = Some(TargetsSort { column: TargetsColumn::Favourite, descending });
        let page = library.target_rows(&request).await.unwrap();
        assert_eq!(designations(&page), expected, "descending={descending}");
    }
}

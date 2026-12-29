// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

/// PLAN-TGT-FR-04: Projects sorts by Project name, and a Target with no
/// Project sorts last either way.
#[tokio::test]
async fn projects_column_sorts_by_name_with_none_last() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let m31 = seed(&library, "M 31").await;
    let ic1396 = seed(&library, "IC 1396").await;
    let ngc7000 = seed(&library, "NGC 7000").await;
    for target in [&m31, &ic1396, &ngc7000] {
        library.catalog().record_seed_target(target).await.unwrap();
    }
    library.catalog().set_favourite(m31.id, true).await.unwrap();
    for (name, target) in [("Zeta", &ic1396), ("Alpha", &ngc7000)] {
        library
            .catalog()
            .create_project(&ProjectInput {
                name: name.into(),
                notes: None,
                subjects: vec![SubjectInput { target_id: target.id, name: None }],
                rig_ids: vec![rig(&library).await],
                goals: Vec::new(),
            })
            .await
            .unwrap();
    }
    let mut request = query(TargetsShow::MyTargets, None, date!(2026 - 10 - 10));
    for (descending, expected) in
        [(false, ["NGC 7000", "IC 1396", "M 31"]), (true, ["IC 1396", "NGC 7000", "M 31"])]
    {
        request.sort = Some(TargetsSort { column: TargetsColumn::Projects, descending });
        let page = library.target_rows(&request).await.unwrap();
        assert_eq!(designations(&page), expected, "descending={descending}");
    }
}

/// A Target with several Projects sorts by its first Project in natural order
/// (case-insensitive, digit runs by value), the order the column compares with.
#[tokio::test]
async fn projects_column_uses_natural_order_for_multi_project_targets() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let mixed = seed(&library, "IC 1396").await;
    let beta = seed(&library, "NGC 7000").await;
    let ten_nine = seed(&library, "M 31").await;
    let five = seed(&library, "NGC 281").await;
    for target in [&mixed, &beta, &ten_nine, &five] {
        library.catalog().record_seed_target(target).await.unwrap();
    }
    for (name, target) in [
        ("alpha", &mixed),
        ("Zeta", &mixed),
        ("Beta", &beta),
        ("Project 10", &ten_nine),
        ("Project 9", &ten_nine),
        ("Project 5", &five),
    ] {
        library
            .catalog()
            .create_project(&ProjectInput {
                name: name.into(),
                notes: None,
                subjects: vec![SubjectInput { target_id: target.id, name: None }],
                rig_ids: vec![rig(&library).await],
                goals: Vec::new(),
            })
            .await
            .unwrap();
    }
    let mut request = query(TargetsShow::MyTargets, None, date!(2026 - 10 - 10));
    request.sort = Some(TargetsSort { column: TargetsColumn::Projects, descending: false });
    let page = library.target_rows(&request).await.unwrap();
    // Byte-wise min would give Beta, Project 10, Project 5, Zeta.
    assert_eq!(designations(&page), ["IC 1396", "NGC 7000", "NGC 281", "M 31"]);
}

/// PLAN-TGT-AC-15: with no saved planning site the planning columns read "-"
/// with "Add an observing site in Settings"; ★, Sessions and search still work,
/// and the toolbar has no Moon.
#[tokio::test]
async fn no_site_shows_dash_and_add_site_reason() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let m31 = seed(&library, "M 31").await;
    library.catalog().record_seed_target(&m31).await.unwrap();
    library.catalog().set_favourite(m31.id, true).await.unwrap();

    let page =
        library.target_rows(&query(TargetsShow::MyTargets, None, date!(2026 - 10 - 10))).await;
    let page = page.unwrap();
    assert_eq!(page.planning_unavailable, Some(PlanningUnknownReason::NoSite));
    assert!(page.basis.is_none() && page.moon.is_none());
    let andromeda = row(&page, m31.id);
    assert_eq!(andromeda.unknown_reason, Some(PlanningUnknownReason::NoSite));
    assert!(andromeda.max_altitude_deg.is_none() && andromeda.img_time_minutes.is_none());
    assert!(andromeda.lunar_separation_deg.is_none() && andromeda.next_opposition.is_none());
    assert!(andromeda.favourite);
    assert_eq!(andromeda.sessions, 0);
    assert!(library.targets_search("M 31").await.unwrap().results[0].in_my_targets);
    library.set_favourite(m31.id, false).await.unwrap();
    let page =
        library.target_rows(&query(TargetsShow::MyTargets, None, date!(2026 - 10 - 10))).await;
    assert_eq!(page.unwrap().rows, [] as [platevault_core::TargetRow; 0]);

    // A saved default site becomes the planning site when the query names none.
    library.catalog().set_favourite(m31.id, true).await.unwrap();
    let backyard = site(&library, "Backyard", BACKYARD, "Europe/Amsterdam").await;
    let settings = library.catalog().list_sites().await.unwrap().settings_revision;
    library.set_default_site(Some(backyard), settings).await.unwrap();
    store_criteria(&library, criteria(MoonCriterion::None)).await;
    let page =
        library.target_rows(&query(TargetsShow::MyTargets, None, date!(2026 - 10 - 10))).await;
    let page = page.unwrap();
    assert_eq!(page.basis.as_ref().unwrap().site.id, backyard);
    assert!(page.moon.is_some() && page.darkness.is_some() && page.planning_unavailable.is_none());
    assert!(row(&page, m31.id).img_time_minutes.is_some());

    let unknown = query(TargetsShow::MyTargets, Some(Uuid::new_v4()), date!(2026 - 10 - 10));
    let missing = library.target_rows(&unknown).await.unwrap_err();
    assert!(matches!(missing, LibraryError::NotFound(_)), "{missing:?}");
}

// ---------------------------------------------------------------------------
// Presets
// ---------------------------------------------------------------------------
/// PLAN-TGT-AC-09/10, PLAN-TGT-FR-09/10/17: exactly the five built-ins by id,
/// no "Avoid tonight"; a saved preset survives a restart with its filters,
/// the Favourite filter, Suitable filters and the Fit filter's rig among
/// them, is renamed and deleted, and a built-in cannot be.
#[tokio::test]
async fn saved_preset_persists_rename_delete_builtin_immutable() {
    let temp = tempfile::tempdir().unwrap();
    let database = temp.path().join("library.sqlite");
    let library = open(&database).await;
    let presets = library.targets_presets(RigSelection::None).await.unwrap();
    let ids: Vec<BuiltinPreset> = presets.builtin.iter().map(|info| info.preset).collect();
    assert_eq!(
        ids,
        [
            BuiltinPreset::BestTonightBroadband,
            BuiltinPreset::NarrowbandMoonUp,
            BuiltinPreset::EmissionNebulaeHa,
            BuiltinPreset::GalaxiesDarkSky,
            BuiltinPreset::PlanetaryNebulaeOiii,
        ]
    );
    assert_eq!(presets.saved, [] as [platevault_core::SavedPreset; 0]);

    let filters = PresetFilters {
        show: TargetsShow::Browse,
        catalogues: vec![Catalogue::Ngc],
        preset: Some(BuiltinPreset::GalaxiesDarkSky),
        favourite: Some(true),
        suitable_bands: vec![Band::Ha],
        rig_id: Some(rig(&library).await),
        sort: TargetsSort { column: TargetsColumn::ImgTime, descending: true },
    };
    let saved = library.save_targets_preset("Autumn galaxies", &filters).await.unwrap();
    drop(library);

    let library = open(&database).await;
    let presets = library.targets_presets(RigSelection::None).await.unwrap();
    assert_eq!(presets.saved, std::slice::from_ref(&saved));
    assert_eq!(presets.saved[0].filters, filters, "applying it restores the same filters");

    let renamed = library
        .rename_targets_preset(
            PresetRef::Saved { id: saved.id },
            "Autumn galaxies 2026",
            saved.revision,
        )
        .await
        .unwrap();
    assert_eq!(renamed.name, "Autumn galaxies 2026");
    for preset in BuiltinPreset::ALL {
        let rename = library.rename_targets_preset(PresetRef::Builtin { preset }, "Mine", 1).await;
        assert!(matches!(rename.unwrap_err(), LibraryError::InvalidInput(_)));
        let delete = library.delete_targets_preset(PresetRef::Builtin { preset }, 1).await;
        assert!(matches!(delete.unwrap_err(), LibraryError::InvalidInput(_)));
    }
    library
        .delete_targets_preset(PresetRef::Saved { id: saved.id }, renamed.revision)
        .await
        .unwrap();
    let presets = library.targets_presets(RigSelection::None).await.unwrap();
    assert_eq!(presets.saved, [] as [platevault_core::SavedPreset; 0]);
    assert_eq!(presets.builtin.len(), 5);
}

/// PLAN-TGT-FR-09: each built-in preset lists only the rows its definition
/// admits, and Best tonight sorts by Img time descending.
#[tokio::test]
async fn builtin_presets_follow_their_definitions() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let backyard = site(&library, "Backyard", BACKYARD, "Europe/Amsterdam").await;
    store_criteria(&library, criteria(MoonCriterion::None)).await;
    let mut request = query(TargetsShow::Browse, Some(backyard), date!(2026 - 10 - 20));
    request.catalogues = vec![Catalogue::Messier];
    let all = library.target_rows(&request).await.unwrap();

    let viable = |row: &TargetRow, bands: &[Band]| {
        row.bands.iter().any(|state| state.suits() && bands.contains(&state.band))
    };
    let menu = library.targets_presets(RigSelection::None).await.unwrap().builtin;
    for preset in menu.into_iter().map(|info| info.preset) {
        request.preset = Some(preset);
        let page = library.target_rows(&request).await.unwrap();
        assert!(page.total <= all.total);
        for row in &page.rows {
            let img = row.img_time_minutes.unwrap_or(0);
            match preset {
                BuiltinPreset::BestTonightBroadband => {
                    assert!(img > 0 && viable(row, &[Band::L, Band::R, Band::G, Band::B]));
                }
                BuiltinPreset::NarrowbandMoonUp => {
                    assert!(img > 0 && viable(row, &[Band::Ha, Band::Sii, Band::Oiii]));
                }
                BuiltinPreset::EmissionNebulaeHa => {
                    assert_eq!(row.target.object_type, "emission_nebula");
                    assert!(viable(row, &[Band::Ha]));
                }
                BuiltinPreset::GalaxiesDarkSky => {
                    assert_eq!(row.target.object_type, "galaxy");
                    assert!(img > 0);
                }
                BuiltinPreset::PlanetaryNebulaeOiii => {
                    assert_eq!(row.target.object_type, "planetary_nebula");
                    assert!(viable(row, &[Band::Oiii]));
                }
                BuiltinPreset::MosaicCandidates | BuiltinPreset::FitsNicely => {
                    unreachable!("offered only with a rig selected")
                }
            }
        }
        if preset == BuiltinPreset::BestTonightBroadband {
            assert!(page.total > 0);
            let times: Vec<u32> = page.rows.iter().filter_map(|row| row.img_time_minutes).collect();
            assert!(times.windows(2).all(|pair| pair[0] >= pair[1]), "{times:?}");
        }
    }

    // A preset alone browses every bundled catalogue.
    request.catalogues.clear();
    request.preset = Some(BuiltinPreset::PlanetaryNebulaeOiii);
    let page = library.target_rows(&request).await.unwrap();
    assert!(!page.needs_catalogue_or_preset);
    assert!(page.total > 0);
}

/// PLAN-FR-02, PLAN-TGT-AC-18: the Plan area windows, Img time and the
/// Filters strip take the same per-band curves. Asked as the Plan area asks,
/// with the page's own criteria and rig selection, each night's windows total
/// the row's Img time, the best strip band's clear time, whatever Moon
/// criterion Home's criteria store.
#[tokio::test]
async fn plan_area_windows_and_img_time_take_the_band_curves() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let backyard = site(&library, "Backyard", BACKYARD, "Europe/Amsterdam").await;
    let andromeda = mine(&library, "Andromeda", Some((10.684_708, 41.268_75))).await.candidate.id;
    let pleiades = mine(&library, "Pleiades", Some((56.75, 24.116_667))).await.candidate.id;
    store_criteria(&library, criteria(MoonCriterion::None)).await;
    let mut moon = library_moon(&library).await;
    for band in [Band::L, Band::R, Band::G, Band::B, Band::Sii, Band::Oiii] {
        moon.set(band, MoonAvoidanceCurve { distance_deg: 140.0, width_days: 7.0 });
    }
    moon.set(Band::Ha, MoonAvoidanceCurve { distance_deg: 60.0, width_days: 4.0 });
    save_moon(&library, &moon).await;
    let first = date!(2026 - 10 - 20);
    let page =
        library.target_rows(&query(TargetsShow::MyTargets, Some(backyard), first)).await.unwrap();
    let basis = page.basis.unwrap();
    let mut limited = false;
    for id in [andromeda, pleiades] {
        let request = WindowQuery {
            target_id: id,
            site_id: backyard,
            first_night: basis.night,
            nights: 7,
            criteria: None,
            project_id: None,
            moon_curves: Some(RigSelection::None),
        };
        let windows = library.compute_windows(&request).await.unwrap();
        let stored =
            fixed_windows(&library, &request, &page.criteria.values.with_moon(MoonCriterion::None))
                .await;
        assert_eq!(windows.nights.len(), 7);
        for (night, unlimited) in windows.nights.iter().zip(&stored.nights) {
            let total: u32 = night.windows.iter().map(|window| window.duration_minutes).sum();
            let request = query(TargetsShow::MyTargets, Some(backyard), night.night);
            let page = library.target_rows(&request).await.unwrap();
            let listed = row(&page, id);
            let best = listed.bands.iter().map(|state| state.clear_minutes).max().unwrap();
            assert_eq!(listed.img_time_minutes, Some(best), "{} {id}", night.night);
            assert_eq!(total, best, "{} {id}", night.night);
            let unlimited: u32 = unlimited.windows.iter().map(|w| w.duration_minutes).sum();
            limited |= total < unlimited;
        }
    }
    assert!(limited, "the sweep must exercise a night the curves limit");
}

/// PLAN-TGT-FR-09: Narrowband (Moon up) and Galaxies dark sky read each
/// band's Moon-up or Moon-down minutes under its own curve. A Target visible
/// only while the Moon is up, with a permissive Ha curve and Home's criteria
/// storing Moon below the horizon, is Narrowband (Moon up) and not Galaxies
/// dark sky.
#[tokio::test]
async fn moon_presets_read_the_band_curve_windows() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let backyard = site(&library, "Backyard", BACKYARD, "Europe/Amsterdam").await;
    let andromeda = mine(&library, "Andromeda", Some((10.684_708, 41.268_75))).await.candidate.id;
    let stored = criteria(MoonCriterion::BelowHorizon);
    store_criteria(&library, stored).await;
    let mut moon = library_moon(&library).await;
    moon.set(Band::Ha, MoonAvoidanceCurve { distance_deg: 0.0, width_days: 7.0 });
    save_moon(&library, &moon).await;
    let mut found = false;
    for night in [date!(2026 - 10 - 24), date!(2026 - 10 - 25), date!(2026 - 10 - 26)] {
        // Visible only while the Moon is up: no window with the Moon below
        // the horizon, yet Ha has clear time.
        let below = plan_area(&library, andromeda, backyard, night, stored).await;
        let request = query(TargetsShow::MyTargets, Some(backyard), night);
        let page = library.target_rows(&request).await.unwrap();
        let ha = row(&page, andromeda).bands.iter().find(|state| state.band == Band::Ha).copied();
        if below.windows().next().is_some() || ha.map_or(0, |state| state.clear_minutes) == 0 {
            continue;
        }
        found = true;
        let mut request = query(TargetsShow::MyTargets, Some(backyard), night);
        request.preset = Some(BuiltinPreset::NarrowbandMoonUp);
        let narrowband = library.target_rows(&request).await.unwrap();
        assert!(designations(&narrowband).contains(&"Andromeda"), "{night}");
        request.preset = Some(BuiltinPreset::GalaxiesDarkSky);
        let galaxies = library.target_rows(&request).await.unwrap();
        assert!(!designations(&galaxies).contains(&"Andromeda"), "{night}");
    }
    assert!(found, "a night must have Andromeda only while the Moon is up");
}

/// PLAN-TGT-FR-09: a selected mono rig without filters has no strip band, so
/// its Img time is the stored rule's windows; Galaxies dark sky reads their
/// Moon-down minutes and keeps a galaxy with Img time under Moon below the
/// horizon.
#[tokio::test]
async fn galaxies_dark_sky_keeps_a_galaxy_for_a_rig_without_bands() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let backyard = site(&library, "Backyard", BACKYARD, "Europe/Amsterdam").await;
    let andromeda = mine(&library, "Andromeda", Some((10.684_708, 41.268_75))).await.candidate.id;
    store_criteria(&library, criteria(MoonCriterion::BelowHorizon)).await;
    let equipment_id = rig(&library).await;
    let mut request = query(TargetsShow::MyTargets, Some(backyard), date!(2026 - 11 - 09));
    request.rigs = RigSelection::Rig { equipment_id };
    let page = library.target_rows(&request).await.unwrap();
    let listed = row(&page, andromeda);
    assert!(listed.bands.is_empty(), "a mono rig with no filters has no strip band");
    assert!(listed.img_time_minutes.unwrap_or(0) > 0, "{:?}", listed.img_time_minutes);
    request.preset = Some(BuiltinPreset::GalaxiesDarkSky);
    let galaxies = library.target_rows(&request).await.unwrap();
    assert!(designations(&galaxies).contains(&"Andromeda"));
}

/// PV-PLAN-SC-04, PLAN-FR-02: Tonight's best window of a Target is the best
/// of the Plan area's windows with no rig, under the saved curves of every
/// band, not under Home's stored Moon rule.
#[tokio::test]
async fn tonight_takes_the_no_rig_plan_area_windows() {
    let temp = tempfile::tempdir().unwrap();
    let (library, backyard, andromeda, stored) =
        moon_up_andromeda(&temp.path().join("library.sqlite")).await;
    let settings = library.catalog().list_sites().await.unwrap().settings_revision;
    library.set_default_site(Some(backyard), settings).await.unwrap();
    let mut found = false;
    for night in MOON_UP_NIGHTS {
        let query = one_night(andromeda, backyard, night);
        let below = fixed_windows(&library, &query, &stored).await;
        let plan = WindowQuery { moon_curves: Some(RigSelection::None), ..query };
        let plan = library.compute_windows(&plan).await.unwrap();
        let best = plan.windows().max_by(|first, second| {
            first
                .duration_minutes
                .cmp(&second.duration_minutes)
                .then_with(|| first.peak_altitude_deg.total_cmp(&second.peak_altitude_deg))
                .then_with(|| second.start_utc.cmp(&first.start_utc))
        });
        let tonight = library.tonight(&TonightQuery { night: Some(night) }).await.unwrap();
        let listed = tonight.windows.iter().find(|listed| listed.target_id == andromeda);
        assert_eq!(listed.map(|listed| &listed.window), best, "{night}");
        found |= below.windows().next().is_none() && best.is_some();
    }
    assert!(found, "a night must have Andromeda only while the Moon is up");
}

/// PLAN-FR-09, PLAN-FR-02: a Project's subject windows are the Target's Plan
/// area windows with the Project as its rig selection, under the saved curves
/// of the Project's bands, not under the stored Moon rule.
#[tokio::test]
async fn project_subject_windows_take_the_project_band_curves() {
    let temp = tempfile::tempdir().unwrap();
    let (library, backyard, andromeda, stored) =
        moon_up_andromeda(&temp.path().join("library.sqlite")).await;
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
    let project = library
        .catalog()
        .create_project(&ProjectInput {
            name: "Galaxies".into(),
            notes: None,
            subjects: vec![SubjectInput { target_id: andromeda, name: None }],
            rig_ids: vec![esprit],
            goals: Vec::new(),
        })
        .await
        .unwrap();
    let mut found = false;
    for night in MOON_UP_NIGHTS {
        let planning = library
            .project_planning(&ProjectPlanningQuery {
                project_id: project.id,
                site_id: Some(backyard),
                first_night: night,
                nights: 1,
                criteria: None,
            })
            .await
            .unwrap();
        let query = one_night(andromeda, backyard, night);
        let below = fixed_windows(&library, &query, &stored).await;
        let rigs = RigSelection::Project { project_id: project.id };
        let target_page =
            WindowQuery { moon_curves: Some(rigs), project_id: Some(project.id), ..query };
        let target_page = library.compute_windows(&target_page).await.unwrap();
        assert_eq!(planning.subjects[0].windows.as_ref(), Some(&target_page), "{night}");
        found |= below.windows().next().is_none() && target_page.windows().next().is_some();
    }
    assert!(found, "a night must have Andromeda only while the Moon is up");
}

/// PLAN-FR-02, PLAN-FR-13: an exported window planned under a saved band
/// curve states that curve's Moon limit, not the stored Moon rule the night
/// was not planned under.
#[tokio::test]
async fn calendar_export_states_the_band_curve_it_planned_under() {
    let temp = tempfile::tempdir().unwrap();
    let (library, backyard, andromeda, stored) =
        moon_up_andromeda(&temp.path().join("library.sqlite")).await;
    let mut found = false;
    for night in MOON_UP_NIGHTS {
        let query = one_night(andromeda, backyard, night);
        let below = fixed_windows(&library, &query, &stored).await;
        let query = WindowQuery { moon_curves: Some(RigSelection::None), ..query };
        let plan = library.compute_windows(&query).await.unwrap();
        if below.windows().next().is_some() || plan.windows().next().is_none() {
            continue;
        }
        found = true;
        let window_keys = plan.windows().map(|window| window.key).collect();
        let review =
            library.review_calendar_export(&ExportSelection { query, window_keys }).await.unwrap();
        let limits = &review.snapshot.moon_limits;
        assert_eq!(limits.iter().map(|limit| limit.night).collect::<Vec<_>>(), [night]);
        let text = render_ics(&review.snapshot, datetime!(2026-10-20 09:30 UTC));
        let text = text.replace("\r\n ", "");
        let descriptions: Vec<&str> =
            text.split("\r\n").filter_map(|line| line.strip_prefix("DESCRIPTION:")).collect();
        assert!(!descriptions.is_empty(), "{night}");
        for description in descriptions {
            assert!(description.contains("band Moon-avoidance curve)"), "{night}: {description}");
            assert!(!description.contains("Moon below the horizon"), "{night}: {description}");
        }
    }
    assert!(found, "a night must have Andromeda only while the Moon is up");
}

/// J29 S2, PLAN-FR-02: the Planned view's review gives each Planned Target
/// every Filters strip band's own windows and clear minutes per planned
/// night, each under its own Moon-avoidance curve. Raising OIII's curve
/// from 60° to 90° at full Moon changes OIII's windows and leaves R, G, B
/// and Ha's unchanged.
#[tokio::test]
async fn plan_review_gives_each_band_its_own_windows_per_night() {
    let temp = tempfile::tempdir().unwrap();
    let library = open(&temp.path().join("library.sqlite")).await;
    let backyard = site(&library, "Backyard", BACKYARD, "Europe/Amsterdam").await;
    let target = mine(&library, "NGC 7000", Some((314.75, 44.53))).await.candidate.id;
    let night = date!(2026 - 10 - 25);
    library.catalog().set_planned(target, true, 0).await.unwrap();
    // The library's altitude, so the library's curves (saved below) still apply.
    store_criteria(
        &library,
        PlanCriteria { min_altitude_deg: 25.0, ..criteria(MoonCriterion::None) },
    )
    .await;
    let query = PlanCalendarQuery {
        site_id: backyard,
        first_night: night,
        nights: 1,
        criteria: None,
        moon_curves: Some(RigSelection::None),
    };
    let save_oiii = |distance_deg: f64| {
        let library = library.clone();
        async move {
            let mut moon = library_moon(&library).await;
            moon.set(Band::Oiii, MoonAvoidanceCurve { distance_deg, width_days: 7.0 });
            save_moon(&library, &moon).await;
        }
    };
    save_oiii(60.0).await;
    let before = library.review_plan_calendar_export(&query).await.unwrap();
    save_oiii(90.0).await;
    let after = library.review_plan_calendar_export(&query).await.unwrap();

    let bands = |review: &PlanCalendarReview| -> Vec<BandNight> {
        assert_eq!(review.bands.len(), 1, "one Planned Target with windows");
        assert_eq!(review.bands[0].target_id, target);
        review.bands[0].nights.clone()
    };
    let (before, after) = (bands(&before), bands(&after));
    assert_eq!(before.len(), 7, "one row per Filters strip band on the planned night");
    for row in &before {
        assert_eq!(row.night, night);
        let minutes: u32 = row.windows.iter().map(|window| window.duration_minutes).sum();
        assert_eq!(row.clear_minutes, minutes, "{:?}", row.band);
    }
    let pick =
        |rows: &[BandNight], band: Band| rows.iter().find(|row| row.band == band).cloned().unwrap();
    assert!(pick(&before, Band::Oiii).clear_minutes > 0, "OIII is clear under 60°");
    assert!(
        pick(&after, Band::Oiii).clear_minutes < pick(&before, Band::Oiii).clear_minutes,
        "raising OIII's curve to 90° costs it time"
    );
    // J29 S2: each Per filter row reads its grade; OIII is Good under 60°
    // and Poor under 90°.
    assert_eq!(pick(&before, Band::Oiii).grade, BandGrade::Good);
    assert_eq!(pick(&after, Band::Oiii).grade, BandGrade::Poor);
    for band in [Band::R, Band::G, Band::B, Band::Ha] {
        assert_eq!(pick(&before, band), pick(&after, band), "{band:?} is unchanged by OIII");
    }
}

// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The Targets list over the library facade (spec 072 PLAN-TGT-FR-01..05/07..10,
//! PLAN-TGT-AC-01..10/15/16, PV-PLAN-SC-04/05): My targets with Project badges,
//! Browse catalogues, unified search with its sources and "SIMBAD not searched",
//! tonight's planning columns against the Plan area windows, zero-Img-time
//! reasons, unknown values sorting last, no-site rows, and saved presets.

#[path = "support/scan.rs"]
mod scan_support;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::Arc;

use persistence_library::SessionQuery;
use platevault_core::calendar::render_ics;
use platevault_core::library::Library;
use platevault_core::planning_project::ProjectPlanningQuery;
use platevault_core::targets::{
    user_target, ObjectType, SimbadConfig, TargetQuery, UserTargetInput, ICRS_FRAME,
};
use platevault_core::tonight::TonightQuery;
use platevault_core::*;
use time::macros::{date, datetime};
use time::Date;
use uuid::Uuid;
#[path = "support/mod.rs"]
mod support;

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

const BACKYARD: (f64, f64) = (52.09, 5.12);
const TROMSO: (f64, f64) = (69.65, 18.96);

async fn open(database: &Path) -> Arc<Library> {
    Library::open(database, None).await.unwrap()
}

async fn site(library: &Library, name: &str, (lat, lon): (f64, f64), zone: &str) -> Uuid {
    let input = SiteInput {
        name: name.into(),
        latitude_deg: lat,
        longitude_deg: lon,
        elevation_m: None,
        time_zone: zone.into(),
        obstruction_floor_deg: None,
    };
    library.save_site(None, None, &input).await.unwrap().site.id
}

fn criteria(moon: MoonCriterion) -> PlanCriteria {
    PlanCriteria {
        min_altitude_deg: 30.0,
        darkness: Darkness::Astronomical,
        moon,
        min_duration_minutes: 30,
    }
}

/// Store `criteria`'s scalar fields as the library criteria, the default every
/// Targets list read plans under. The library stores no flat Moon rule (its
/// band curves grade the Moon), so the flat rule is not stored.
async fn store_criteria(library: &Library, criteria: PlanCriteria) {
    let catalog = library.catalog();
    let current = catalog.library_plan_criteria().await.unwrap();
    let values = PlanCriteriaValues { moon: current.criteria.moon, ..values_of(&criteria) };
    catalog.save_library_plan_criteria(current.revision, &values).await.unwrap();
}

/// A flat criteria's scalar fields as library values, with the seed's curves.
fn values_of(criteria: &PlanCriteria) -> PlanCriteriaValues {
    PlanCriteriaValues {
        min_altitude_deg: criteria.min_altitude_deg,
        darkness: criteria.darkness,
        moon: PlanCriteriaValues::SEED.moon,
        min_duration_minutes: criteria.min_duration_minutes,
    }
}

/// The library criteria's Moon curves, which grade every band (D-W175).
async fn library_moon(library: &Library) -> MoonAvoidance {
    library.catalog().library_plan_criteria().await.unwrap().criteria.moon
}

/// Save `moon` as the library criteria's Moon curves.
async fn save_moon(library: &Library, moon: &MoonAvoidance) {
    let catalog = library.catalog();
    let mut saved = catalog.library_plan_criteria().await.unwrap();
    saved.criteria.moon = *moon;
    catalog.save_library_plan_criteria(saved.revision, &saved.criteria).await.unwrap();
}

fn query(show: TargetsShow, site: Option<Uuid>, night: Date) -> TargetsQuery {
    TargetsQuery {
        show,
        catalogues: Vec::new(),
        preset: None,
        site_id: site,
        night: Some(night),
        sort: None,
        offset: 0,
        limit: None,
        rigs: RigSelection::None,
        ..TargetsQuery::default()
    }
}

async fn seed(library: &Library, text: &str) -> TargetCandidate {
    let query = TargetQuery { text: Some(text.into()), cone: None, limit: 1 };
    library.search_targets(&query).await.unwrap().remove(0).candidate
}

/// A saved user Target in My targets.
async fn mine(library: &Library, designation: &str, at: Option<(f64, f64)>) -> TargetRecord {
    let candidate = user_target(&UserTargetInput {
        designation: designation.into(),
        aliases: Vec::new(),
        common_name: None,
        object_type: ObjectType::Galaxy,
        coordinates: at.map(|(ra_deg, dec_deg)| SkyCoordinates {
            ra_deg,
            dec_deg,
            frame: ICRS_FRAME.into(),
        }),
    })
    .unwrap();
    library.catalog().save_target(&candidate, None).await.unwrap();
    library.catalog().set_favourite(candidate.id, true).await.unwrap();
    library.catalog().target(candidate.id).await.unwrap()
}

fn designations(page: &TargetsPage) -> Vec<&str> {
    page.rows.iter().map(|row| row.target.designation.as_str()).collect()
}

fn row(page: &TargetsPage, id: Uuid) -> &TargetRow {
    page.rows.iter().find(|row| row.target.id == id).unwrap()
}

/// A saved mono rig, so a Project can be created.
async fn rig(library: &Library) -> Uuid {
    let rig = Equipment {
        id: Uuid::new_v4(),
        name: "Esprit 100 + ASI2600MM".into(),
        camera: Some("ASI2600MM".into()),
        telescope: Some("Esprit 100".into()),
        focal_length_mm: Some(550.0),
        pixel_size_um: Some(3.76),
        sensor_width_px: Some(6248),
        sensor_height_px: Some(4176),
        color_kind: Some(ColorKind::Mono),
        decision_revision: 0,
        state: AssociationState::Confirmed,
        provenance: Provenance::User,
    };
    library.catalog().save_equipment(&rig, None).await.unwrap().id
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

// ---------------------------------------------------------------------------
// Search
// ---------------------------------------------------------------------------

/// Serve one canned SIMBAD TAP answer: the alias query gets `ident`, any other `basic`.
fn serve_tap(basic: &'static str, ident: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/simbad/sim-tap/sync", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut request = Vec::new();
            let mut buffer = [0_u8; 4096];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                match stream.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => request.extend_from_slice(&buffer[..read]),
                }
            }
            let body = if String::from_utf8_lossy(&request).contains("FROM+ident") {
                ident
            } else {
                basic
            };
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/tab-separated-values\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    endpoint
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

// ---------------------------------------------------------------------------
// Planning columns
// ---------------------------------------------------------------------------

async fn plan_area(
    library: &Library,
    target: Uuid,
    site: Uuid,
    night: Date,
    criteria: PlanCriteria,
) -> WindowSet {
    let query = one_night(target, site, night);
    fixed_windows(library, &query, &criteria).await
}

/// `query`'s windows under one flat Moon criterion every night: the
/// fixed-criterion calculator, which no command exposes.
async fn fixed_windows(
    library: &Library,
    query: &WindowQuery,
    criteria: &PlanCriteria,
) -> WindowSet {
    let target = library.catalog().target(query.target_id).await.unwrap();
    let site = library.catalog().site(query.site_id).await.unwrap();
    planning::compute_windows_fixed(&target, &site, query, criteria).unwrap()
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
        page.band_separations.iter().find(|s| s.band == band).unwrap().required_separation_deg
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
    let required =
        page.band_separations.iter().find(|s| s.band == Band::Ha).unwrap().required_separation_deg;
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

/// Andromeda at Backyard, seen only while the Moon is up on the nights
/// [`MOON_UP_NIGHTS`] probes, with a 0 degree Ha curve and Home's criteria
/// storing Moon below the horizon. Returns the library, the site, the Target
/// and the stored criteria.
async fn moon_up_andromeda(database: &Path) -> (Arc<Library>, Uuid, Uuid, PlanCriteria) {
    let library = open(database).await;
    let backyard = site(&library, "Backyard", BACKYARD, "Europe/Amsterdam").await;
    let andromeda = mine(&library, "Andromeda", Some((10.684_708, 41.268_75))).await.candidate.id;
    let stored = criteria(MoonCriterion::BelowHorizon);
    store_criteria(&library, stored).await;
    let mut moon = library_moon(&library).await;
    moon.set(Band::Ha, MoonAvoidanceCurve { distance_deg: 0.0, width_days: 7.0 });
    save_moon(&library, &moon).await;
    (library, backyard, andromeda, stored)
}

const MOON_UP_NIGHTS: [Date; 3] =
    [date!(2026 - 10 - 24), date!(2026 - 10 - 25), date!(2026 - 10 - 26)];

fn one_night(target: Uuid, site: Uuid, night: Date) -> WindowQuery {
    WindowQuery {
        target_id: target,
        site_id: site,
        first_night: night,
        nights: 1,
        criteria: None,
        project_id: None,
        moon_curves: None,
    }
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

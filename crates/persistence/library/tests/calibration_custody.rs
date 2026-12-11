// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Calibration custody facts and references (spec 068, R19): the STO seam that
//! names candidate masters, adopted masters and retained adoption sources with
//! their no-follow fingerprints, and the Retire location references of adopted
//! masters and of the sessions whose calibration pins a file. Both are reads
//! that touch no file.
#![cfg(unix)]

#[path = "support/calibration.rs"]
mod calibration_support;
mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use calibration_support::*;
use persistence_library::{Catalog, InputQuery, LocationReferences};
use platevault_model::{
    AdoptedMaster, AdoptionDestination, AdoptionSource, Asset, AssetReference, Availability,
    CustodyFact, CustodyKind, InputKind, InputRef, Location, LocationRole, MasterKeptCopy,
    NativePath, ProjectInput, ReferenceKind, RetireBlock,
};
use sqlx::Connection;
use support::*;
use uuid::Uuid;

const MASTER_DARK: &str = "masters/MasterDark_300s.xisf";
const SOURCE: &str = "NGC7000-HOO-Siril/output/master_flat_Ha.fit";
const DESTINATION: &str = "masters/master_flat_Ha.fit";

struct Lib {
    fx: Fixture,
    catalog: Catalog,
    calibration: Location,
    calibration_root: PathBuf,
    results: Location,
}

fn dark() -> platevault_model::CaptureMetadata {
    calibration_frame("DARK", None, 300.0, "2026-09-18")
}

fn master_dark() -> platevault_model::CaptureMetadata {
    let mut metadata = calibration_frame("Master Dark", None, 300.0, "2026-09-20");
    metadata.stack_count = None;
    metadata
}

fn master_flat() -> platevault_model::CaptureMetadata {
    let mut metadata = with_train(calibration_frame("Flat", Some("Ha"), 2.0, "2026-09-20"));
    metadata.stack_count = Some(30);
    metadata
}

/// 300 s darks and a `PixInsight` master dark in the Calibration location, and
/// a Siril master flat (STACKCNT 30) in `Work/Processing`.
async fn library() -> Lib {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let (calibration, calibration_root) =
        location_at(&catalog, &fx, "Astro-T7/Calibration", LocationRole::Calibration).await;
    scan_frames(&catalog, &calibration, calibration_files(&calibration_root, false)).await;
    let (results, results_root) =
        location_at(&catalog, &fx, "Work/Processing", LocationRole::Results).await;
    scan_frames(&catalog, &results, vec![frame(&results_root, SOURCE, master_flat())]).await;
    Lib { fx, catalog, calibration, calibration_root, results }
}

/// The Calibration location's files; with `adopted`, the adopted copy too.
fn calibration_files(root: &Path, adopted: bool) -> Vec<platevault_model::ScanFile> {
    let mut files = vec![
        frame(root, "darks/Dark_300s_001.fits", dark()),
        frame(root, "darks/Dark_300s_002.fits", dark()),
        frame(root, MASTER_DARK, master_dark()),
    ];
    if adopted {
        files.push(frame(root, DESTINATION, master_flat()));
    }
    files
}

fn rules() -> TestRules {
    TestRules
}

async fn asset_at(catalog: &Catalog, location: &Location, name: &str) -> Asset {
    let assets = catalog.location_assets(location.id).await.unwrap();
    assets.into_iter().find(|asset| asset.relative_path.display() == name).unwrap()
}

/// Adopt the Siril master flat into `masters/` of the Calibration location.
async fn adopt(lib: &Lib) -> AdoptedMaster {
    let source = asset_at(&lib.catalog, &lib.results, SOURCE).await;
    let review = lib
        .catalog
        .review_adoption(
            &AdoptionSource::Asset { asset_id: source.id, expected: expected(&source) },
            &AdoptionDestination {
                location_id: lib.calibration.id,
                relative_path: NativePath::from_path(Path::new(DESTINATION)),
            },
            &rules(),
            DiskProbe,
        )
        .await
        .unwrap();
    let operation =
        Box::pin(lib.catalog.adopt_master(review.id, review.revision, DiskProbe)).await.unwrap();
    operation.master.expect("the adoption completed")
}

/// Rescan the Calibration location with the adopted copy and bind its digest,
/// so the master links to its indexed destination asset.
async fn index_destination(lib: &Lib) -> Asset {
    scan_frames(&lib.catalog, &lib.calibration, calibration_files(&lib.calibration_root, true))
        .await;
    let destination = asset_at(&lib.catalog, &lib.calibration, DESTINATION).await;
    lib.catalog.verify_digest(destination.id, DiskProbe).await.unwrap();
    destination
}

fn candidate_fact(asset: &Asset) -> CustodyFact {
    CustodyFact {
        kind: CustodyKind::CandidateMaster,
        asset_id: Some(asset.id),
        master_id: None,
        location_id: asset.location_id,
        relative_path: asset.relative_path.clone(),
        fingerprint: asset.fingerprint.clone(),
        kept_copy: None,
    }
}

fn master_fact(master: &AdoptedMaster) -> CustodyFact {
    CustodyFact {
        kind: CustodyKind::AdoptedMaster,
        asset_id: master.asset_id,
        master_id: Some(master.id),
        location_id: master.location_id,
        relative_path: master.relative_path.clone(),
        fingerprint: master.fingerprint.clone(),
        kept_copy: None,
    }
}

fn source_fact(source: &Asset, master: &AdoptedMaster) -> CustodyFact {
    CustodyFact {
        kind: CustodyKind::GeneratedSource,
        asset_id: Some(source.id),
        master_id: None,
        location_id: source.location_id,
        relative_path: source.relative_path.clone(),
        fingerprint: source.fingerprint.clone(),
        kept_copy: Some(MasterKeptCopy {
            master_id: master.id,
            location_id: master.location_id,
            relative_path: master.relative_path.clone(),
            fingerprint: master.fingerprint.clone(),
        }),
    }
}

/// Facts keyed by kind and file, so the comparison does not pin their order.
fn keyed(facts: Vec<CustodyFact>) -> BTreeMap<(String, String), CustodyFact> {
    let mut keyed = BTreeMap::new();
    for fact in facts {
        let key = (format!("{:?}", fact.kind), fact.relative_path.display());
        assert!(keyed.insert(key, fact).is_none(), "each file is one fact of its kind");
    }
    keyed
}

async fn facts(lib: &Lib) -> BTreeMap<(String, String), CustodyFact> {
    keyed(lib.catalog.calibration_custody_facts(&rules()).await.unwrap())
}

/// Fixture files other than the catalog's own database files.
fn sources(root: &Path) -> BTreeMap<PathBuf, (u64, String)> {
    tree(root)
        .into_iter()
        .filter(|(path, _)| !path.to_string_lossy().starts_with("catalog"))
        .collect()
}

fn ids<'a>(assets: impl IntoIterator<Item = &'a Asset>) -> BTreeSet<Uuid> {
    assets.into_iter().map(|asset| asset.id).collect()
}

#[tokio::test]
async fn custody_facts_name_candidates_adopted_masters_and_retained_sources() {
    let lib = library().await;
    let catalog = &lib.catalog;
    let detected = asset_at(catalog, &lib.calibration, MASTER_DARK).await;
    let source = asset_at(catalog, &lib.results, SOURCE).await;
    assert_eq!(
        facts(&lib).await,
        keyed(vec![candidate_fact(&detected), candidate_fact(&source)]),
        "before adoption both detected masters are candidates; raw darks are not custody facts"
    );

    let master = adopt(&lib).await;
    assert_eq!(master.asset_id, None, "no scan indexed the copy yet");
    assert_eq!(
        facts(&lib).await,
        keyed(
            vec![candidate_fact(&detected), master_fact(&master), source_fact(&source, &master),]
        ),
        "the adopted source is retained with its kept copy, no longer a candidate"
    );

    let destination = index_destination(&lib).await;
    let rows = catalog.calibration_inputs(&InputQuery::default(), &rules()).await.unwrap();
    let indexed = rows
        .iter()
        .find(|row| row.member_assets.contains(&destination.id))
        .expect("the indexed copy lists as the master");
    assert_eq!(indexed.form, platevault_model::InputForm::Master);
    let before = sources(lib.fx.temp.path());
    let read = facts(&lib).await;
    let adopted = read
        .values()
        .find(|fact| fact.kind == CustodyKind::AdoptedMaster)
        .expect("the master stays a fact");
    assert_eq!(adopted.asset_id, Some(destination.id), "the indexed destination is named");
    assert_eq!(
        read.values().filter(|fact| fact.kind == CustodyKind::CandidateMaster).count(),
        1,
        "the indexed destination is not a new candidate"
    );
    assert_eq!(sources(lib.fx.temp.path()), before, "reading custody facts touches no file");

    // A source whose location is Retired is no longer retained there.
    let held = catalog.location_assets(lib.results.id).await.unwrap();
    let references = LocationReferences {
        references: catalog.calibration_references(&ids(&held)).await.unwrap(),
        assets: ids(&held),
        consulted: vec![ReferenceKind::Calibration],
    };
    catalog
        .mark_location_unavailable(lib.results.id, Availability::Offline, "unplugged")
        .await
        .unwrap();
    let review = catalog.review_retire_location(lib.results.id, &references).await.unwrap();
    catalog
        .retire_location(review.id, lib.results.id, review.expected_revision, &references)
        .await
        .unwrap();
    let after = facts(&lib).await;
    assert!(
        after.values().all(|fact| fact.kind != CustodyKind::GeneratedSource),
        "a Retired source is not retained: {after:#?}"
    );
    assert!(after.values().any(|fact| fact.kind == CustodyKind::AdoptedMaster));
}

#[tokio::test]
async fn references_name_adopted_masters_with_their_revisions() {
    let lib = library().await;
    let catalog = &lib.catalog;
    assert_eq!(
        catalog.calibration_references(&BTreeSet::new()).await.unwrap(),
        [] as [platevault_model::AssetReference; 0]
    );
    let source = asset_at(catalog, &lib.results, SOURCE).await;
    let held = catalog.location_assets(lib.calibration.id).await.unwrap();
    let mut asked = ids(&held);
    asked.insert(source.id);
    assert!(
        catalog.calibration_references(&asked).await.unwrap().is_empty(),
        "before adoption no calibration record holds a raw frame or a candidate"
    );

    let master = adopt(&lib).await;
    let master_reference = |asset_id: Uuid| AssetReference {
        kind: ReferenceKind::Calibration,
        id: master.id,
        name: format!("flat master {DESTINATION}"),
        revision: master.revision,
        asset_ids: vec![asset_id],
        entries: Vec::new(),
    };
    assert_eq!(
        catalog.calibration_references(&BTreeSet::from([source.id])).await.unwrap(),
        [master_reference(source.id)],
        "an adopted master holds its source, at the master revision"
    );
    let destination = index_destination(&lib).await;
    let before = sources(lib.fx.temp.path());
    assert_eq!(
        catalog.calibration_references(&BTreeSet::from([destination.id])).await.unwrap(),
        [master_reference(destination.id)],
        "an adopted master holds its indexed destination"
    );
    let detected = asset_at(catalog, &lib.calibration, MASTER_DARK).await;
    assert!(
        catalog.calibration_references(&BTreeSet::from([detected.id])).await.unwrap().is_empty(),
        "an unadopted candidate is no calibration record"
    );
    assert_eq!(sources(lib.fx.temp.path()), before, "reading references touches no file");
}

/// A light session of 300 s Ha frames on the `RedCat 51` train in a Captures
/// location: the darks and the Siril master flat both fit it.
async fn light_session(lib: &Lib) -> Uuid {
    let (captures, root) =
        location_at(&lib.catalog, &lib.fx, "Astro-T7/Captures", LocationRole::Captures).await;
    let light = with_train(calibration_frame("LIGHT", Some("Ha"), 300.0, "2026-09-18"));
    scan_frames(&lib.catalog, &captures, vec![frame(&root, "lights/Ha_001.fits", light)]).await;
    let asset = asset_at(&lib.catalog, &captures, "lights/Ha_001.fits").await;
    let query = persistence_library::SessionQuery::default();
    let sessions = lib.catalog.list_sessions(&query).await.unwrap();
    sessions.into_iter().find(|s| s.session.asset_ids.contains(&asset.id)).unwrap().session.id
}

/// The calibration input listing `asset` among its members.
async fn input_holding(lib: &Lib, asset: Uuid) -> InputRef {
    let rows = lib.catalog.calibration_inputs(&InputQuery::default(), &rules()).await.unwrap();
    let row = rows.iter().find(|row| row.member_assets.contains(&asset)).unwrap();
    row.input.input().expect("a raw set or an adopted master")
}

/// Pin `kind` of `session` to `input` at its current calibration generation.
async fn pin(lib: &Lib, session: Uuid, kind: InputKind, input: InputRef) -> u64 {
    let catalog = &lib.catalog;
    let generation =
        catalog.session_calibration(session, DiskProbe).await.unwrap().calibration.generation;
    let rules = rules();
    let pinned = catalog.reassign_calibration(session, kind, input, generation, &rules, DiskProbe);
    pinned.await.unwrap().generation
}

/// Record §6 (Hide and Move to Trash of a master list the sessions that use
/// it), R19: a session's pins hold the files they bind, a raw set's frames and
/// a pinned master's file, so Retire location names the session at its
/// calibration generation, and a pin change since the review makes it stale.
/// Only pins hold files; reading them touches no file.
#[tokio::test]
async fn references_name_sessions_whose_pins_bind_the_files() {
    let lib = library().await;
    let catalog = &lib.catalog;
    let master = adopt(&lib).await;
    let destination = index_destination(&lib).await;
    let light = light_session(&lib).await;
    let darks = [
        asset_at(catalog, &lib.calibration, "darks/Dark_300s_001.fits").await.id,
        asset_at(catalog, &lib.calibration, "darks/Dark_300s_002.fits").await.id,
    ];
    let asked = ids(&catalog.location_assets(lib.calibration.id).await.unwrap());
    let master_reference = AssetReference {
        kind: ReferenceKind::Calibration,
        id: master.id,
        name: format!("flat master {DESTINATION}"),
        revision: master.revision,
        asset_ids: vec![destination.id],
        entries: Vec::new(),
    };
    assert_eq!(
        catalog.calibration_references(&asked).await.unwrap(),
        std::slice::from_ref(&master_reference),
        "no session pins anything yet"
    );

    let raw_set = input_holding(&lib, darks[0]).await;
    pin(&lib, light, InputKind::Dark, raw_set).await;
    let flat = input_holding(&lib, destination.id).await;
    assert_eq!(flat, InputRef::Master { master_id: master.id, revision: master.revision });
    let generation = pin(&lib, light, InputKind::Flat, flat).await;
    let before = sources(lib.fx.temp.path());
    let mut held = BTreeSet::from(darks);
    held.insert(destination.id);
    let pins = AssetReference {
        kind: ReferenceKind::Calibration,
        id: light,
        name: format!("dark, flat pinned on session {light}"),
        revision: generation,
        asset_ids: held.into_iter().collect(),
        entries: Vec::new(),
    };
    assert_eq!(
        catalog.calibration_references(&asked).await.unwrap(),
        [master_reference.clone(), pins.clone()],
        "the session holds the raw darks and the master's file it pins"
    );
    assert_eq!(
        catalog.calibration_references(&BTreeSet::from([darks[1]])).await.unwrap(),
        [AssetReference {
            name: format!("dark pinned on session {light}"),
            asset_ids: vec![darks[1]],
            entries: Vec::new(),
            ..pins.clone()
        }],
        "only the asked files count"
    );
    assert_eq!(sources(lib.fx.temp.path()), before, "reading references touches no file");

    let references = LocationReferences {
        references: catalog.calibration_references(&asked).await.unwrap(),
        assets: asked.clone(),
        consulted: vec![ReferenceKind::Calibration],
    };
    catalog
        .mark_location_unavailable(lib.calibration.id, Availability::Offline, "unplugged")
        .await
        .unwrap();
    let review = catalog.review_retire_location(lib.calibration.id, &references).await.unwrap();
    assert!(review.references.contains(&pins), "the review names the session: {review:#?}");

    assert_eq!(catalog.release_calibration_input(&raw_set).await.unwrap(), [light]);
    let released = LocationReferences {
        references: catalog.calibration_references(&asked).await.unwrap(),
        ..references.clone()
    };
    let session = released.references.iter().find(|reference| reference.id == light).unwrap();
    assert_eq!(
        (session.name.clone(), session.asset_ids.clone()),
        (format!("flat pinned on session {light}"), vec![destination.id]),
        "a released raw set is held no more"
    );
    let stale = catalog
        .retire_location(review.id, lib.calibration.id, review.expected_revision, &released)
        .await
        .unwrap_err();
    assert_eq!(kind(&stale), "conflict", "the pins changed since the review: {stale}");
}

async fn assert_location_pin_refused(world: &Lib, location: &Location, session: Uuid, file: Uuid) {
    let catalog = &world.catalog;
    let generation =
        catalog.session_calibration(session, DiskProbe).await.unwrap().calibration.generation;
    catalog
        .reassign_calibration(
            session,
            InputKind::Dark,
            input_holding(world, file).await,
            generation,
            &rules(),
            DiskProbe,
        )
        .await
        .unwrap();
    catalog
        .mark_location_unavailable(location.id, Availability::Offline, "unplugged")
        .await
        .unwrap();
    let references = references_for(location, catalog).await;
    let review = catalog.review_retire_location(location.id, &references).await.unwrap();
    assert_eq!(review.blocked.len(), 1, "one current blocker per pinned session");
    let [RetireBlock::PinnedCalibration { session_id, capture_key, kinds, .. }] =
        review.blocked.as_slice()
    else {
        panic!("{:#?}", review.blocked)
    };
    assert_eq!(*session_id, session);
    assert!(capture_key.starts_with("capture-v1|"));
    assert_eq!(kinds, &[InputKind::Dark]);
    let refusal = catalog
        .retire_location(review.id, location.id, review.expected_revision, &references)
        .await
        .unwrap_err();
    assert!(refusal.to_string().contains("pinned"), "{refusal}");
    assert_eq!(
        catalog.location(location.id).await.unwrap().lifecycle,
        platevault_model::LocationLifecycle::Active,
        "a blocked retirement changes nothing"
    );
}
#[tokio::test]
async fn retiring_a_pinned_calibration_location_is_refused_and_names_its_session() {
    let lib = library().await;
    let location = lib.calibration.clone();
    let session = light_session(&lib).await;
    let file = asset_at(&lib.catalog, &location, "darks/Dark_300s_001.fits").await.id;
    assert_location_pin_refused(&lib, &location, session, file).await;
}
#[tokio::test]
async fn retire_review_lists_projects_holding_pinned_sessions_at_all_lifecycles() {
    let world = library().await;
    let catalog = &world.catalog;
    let session = light_session(&world).await;
    let dark = asset_at(catalog, &world.calibration, "darks/Dark_300s_001.fits").await.id;
    let generation =
        catalog.session_calibration(session, DiskProbe).await.unwrap().calibration.generation;
    catalog
        .reassign_calibration(
            session,
            InputKind::Dark,
            input_holding(&world, dark).await,
            generation,
            &rules(),
            DiskProbe,
        )
        .await
        .unwrap();
    let target = catalog.save_target(&support::target("NGC 7000", "ngc 7000"), None).await.unwrap();
    let rig = catalog.save_equipment(&test_rig(), None).await.unwrap();
    let assets = catalog.session(session).await.unwrap().assets;
    let marks: Vec<_> = assets.iter().map(support::expected).collect();
    catalog.set_quality(&marks, platevault_model::Quality::Usable, DiskProbe).await.unwrap();
    let current = catalog.session(session).await.unwrap().summary.session;
    catalog
        .associate_target(&[support::expected_session(&current)], target.candidate.id)
        .await
        .unwrap();
    let current = catalog.session(session).await.unwrap().summary.session;
    catalog.confirm_equipment(&[support::expected_session(&current)], rig.id).await.unwrap();
    for kind in [InputKind::Bias, InputKind::Flat] {
        let generation =
            catalog.session_calibration(session, DiskProbe).await.unwrap().calibration.generation;
        catalog.decline_calibration(&[(session, generation)], kind).await.unwrap();
    }
    let current = catalog.session(session).await.unwrap().summary.session;
    catalog.finish_session_review(session, current.grouping_revision).await.unwrap();
    let expected =
        project_holders_for_lifecycles(&world, session, target.candidate.id, rig.id).await;
    let review = catalog
        .review_retire_location(
            world.calibration.id,
            &references_for(&world.calibration, catalog).await,
        )
        .await
        .unwrap();
    assert_project_holders(&review, &expected, session);
}
#[tokio::test]
async fn confirmation_rechecks_pin_added_after_review() {
    assert_pin_change_after_review_conflicts().await;
}

async fn assert_pin_change_after_review_conflicts() {
    let lib = library().await;
    let catalog = &lib.catalog;
    let dark = asset_at(catalog, &lib.calibration, "darks/Dark_300s_001.fits").await.id;
    let references = references_for(&lib.calibration, catalog).await;
    let review = catalog.review_retire_location(lib.calibration.id, &references).await.unwrap();
    assert_eq!(review.blocked, []);
    let session = light_session(&lib).await;
    let generation =
        catalog.session_calibration(session, DiskProbe).await.unwrap().calibration.generation;
    catalog
        .reassign_calibration(
            session,
            InputKind::Dark,
            input_holding(&lib, dark).await,
            generation,
            &rules(),
            DiskProbe,
        )
        .await
        .unwrap();
    let current = references_for(&lib.calibration, catalog).await;
    let refused = catalog
        .retire_location(review.id, lib.calibration.id, review.expected_revision, &current)
        .await
        .unwrap_err();
    assert_eq!(kind(&refused), "conflict");
    assert_eq!(
        catalog.location(lib.calibration.id).await.unwrap().lifecycle,
        platevault_model::LocationLifecycle::Active
    );
}

#[tokio::test]
async fn retire_review_allows_files_without_pins_to_retire() {
    let lib = library().await;
    let catalog = &lib.catalog;
    let (location, root) =
        location_at(catalog, &lib.fx, "Nobody pins", LocationRole::Calibration).await;
    std::fs::write(root.join("unassigned.fit"), b"not a pinned file").unwrap();
    let file = frame(&root, "unassigned.fit", calibration_frame("DARK", None, 300.0, "2026-09-20"));
    scan_frames(catalog, &location, vec![file]).await;
    let references = references_for(&location, catalog).await;
    let review = catalog.review_retire_location(location.id, &references).await.unwrap();
    assert_eq!(review.blocked, []);
    let retired = catalog
        .retire_location(review.id, location.id, review.expected_revision, &references)
        .await
        .unwrap();
    assert_eq!(retired.lifecycle, platevault_model::LocationLifecycle::Retired);
}
#[tokio::test]
async fn retirement_block_reports_capture_key_not_session_display_name() {
    let lib = library().await;
    let session = light_session(&lib).await;
    let file = asset_at(&lib.catalog, &lib.calibration, "darks/Dark_300s_001.fits").await.id;
    let generation =
        lib.catalog.session_calibration(session, DiskProbe).await.unwrap().calibration.generation;
    lib.catalog
        .reassign_calibration(
            session,
            InputKind::Dark,
            input_holding(&lib, file).await,
            generation,
            &rules(),
            DiskProbe,
        )
        .await
        .unwrap();
    let references = references_for(&lib.calibration, &lib.catalog).await;
    let review = lib.catalog.review_retire_location(lib.calibration.id, &references).await.unwrap();
    let [RetireBlock::PinnedCalibration { capture_key, .. }] = review.blocked.as_slice() else {
        panic!("{:#?}", review.blocked)
    };
    assert!(capture_key.starts_with("capture-v1|"));
    let serialized = serde_json::to_value(&review.blocked).unwrap();
    assert_eq!(serialized[0]["captureKey"], capture_key.as_str());
    assert!(serialized[0].get("sessionName").is_none());
}

fn test_rig() -> platevault_model::Equipment {
    platevault_model::Equipment {
        id: Uuid::new_v4(),
        name: "RedCat 51".into(),
        camera: Some("ASI2600MM".into()),
        telescope: Some("RedCat 51".into()),
        focal_length_mm: Some(250.0),
        pixel_size_um: Some(3.76),
        sensor_width_px: None,
        sensor_height_px: None,
        color_kind: None,
        decision_revision: 0,
        state: platevault_model::AssociationState::Confirmed,
        provenance: platevault_model::Provenance::User,
    }
}

async fn references_for(location: &Location, catalog: &Catalog) -> LocationReferences {
    let assets = ids(&catalog.location_assets(location.id).await.unwrap());
    LocationReferences {
        references: catalog.calibration_references(&assets).await.unwrap(),
        assets,
        consulted: vec![ReferenceKind::Calibration],
    }
}

fn assert_project_holders(
    review: &platevault_model::RetireReview,
    expected: &[(Uuid, &'static str)],
    session: Uuid,
) {
    assert_eq!(review.projects.len(), expected.len());
    assert_eq!(review.blocked.len(), 1);
    for (id, lifecycle) in expected {
        assert!(
            review
                .projects
                .iter()
                .any(|project| project.project_id == *id
                    && project.lifecycle.to_string() == *lifecycle),
            "missing {lifecycle}: {:?}",
            review.projects
        );
    }
    let [RetireBlock::PinnedCalibration { session_id, capture_key, projects, .. }] =
        review.blocked.as_slice()
    else {
        panic!("{:#?}", review.blocked)
    };
    assert_eq!(*session_id, session);
    assert!(capture_key.starts_with("capture-v1|"));
    assert_eq!(projects.len(), expected.len());
    for (id, lifecycle) in expected {
        assert!(
            review
                .projects
                .iter()
                .any(|project| project.project_id == *id
                    && project.lifecycle.to_string() == *lifecycle),
            "missing {lifecycle}: {:?}",
            review.projects
        );
        assert!(projects.iter().any(
            |project| project.project_id == *id && project.lifecycle.to_string() == *lifecycle
        ));
    }
}

async fn project_holders_for_lifecycles(
    world: &Lib,
    session: Uuid,
    target: Uuid,
    rig: Uuid,
) -> Vec<(Uuid, &'static str)> {
    let mut conn = raw(&world.fx.db).await;
    let mut expected = Vec::new();
    for lifecycle in ["open", "closed", "archived"] {
        let project = world
            .catalog
            .create_project(&ProjectInput {
                name: format!("{lifecycle} pin holder"),
                notes: None,
                subjects: vec![platevault_model::SubjectInput { target_id: target, name: None }],
                rig_ids: vec![rig],
                goals: Vec::new(),
            })
            .await
            .unwrap();
        let desired = world
            .catalog
            .create_project_group(
                project.id,
                project.revision,
                &persistence_library::NewGroup {
                    id: Uuid::new_v4(),
                    rig_id: rig,
                    name: platevault_model::GroupName::new(&format!("Rig {lifecycle}")).unwrap(),
                    origin: platevault_model::GroupOrigin::User,
                    optics: platevault_model::OpticsSignature::new(None, None, Some(250.0), None)
                        .unwrap(),
                    framing: None,
                },
                &[],
            )
            .await
            .unwrap();
        sqlx::query("INSERT INTO project_sessions (project_id, session_id, group_id, placement, target_id, grouping_revision, calibration_generation, added_at) VALUES (?1, ?2, ?3, 'user', ?4, (SELECT grouping_revision FROM sessions WHERE id = ?2), (SELECT generation FROM session_calibration WHERE session_id = ?2), '2026-10-20')")
            .bind(project.id.to_string()).bind(session.to_string()).bind(desired.groups[0].id.to_string())
            .bind(target.to_string()).execute(&mut conn).await.unwrap();
        if lifecycle != "open" {
            let snapshot = serde_json::json!({"projectId":project.id,"takenAt":"2026-10-20","appliedGeneration":null,"basis":{},"goals":[]});
            sqlx::query("INSERT INTO project_snapshots (project_id, applied_generation, snapshot, taken_at) VALUES (?1, NULL, ?2, '2026-10-20')")
                .bind(project.id.to_string()).bind(snapshot.to_string()).execute(&mut conn).await.unwrap();
            for (step, outcome) in [
                ("clean_up", "skipped"),
                ("trash", "skipped"),
                ("archive", if lifecycle == "archived" { "finished" } else { "skipped" }),
            ] {
                sqlx::query("INSERT INTO project_wrap_up_steps (project_id, step, outcome, recorded_at) VALUES (?1, ?2, ?3, '2026-10-20')")
                    .bind(project.id.to_string()).bind(step).bind(outcome).execute(&mut conn).await.unwrap();
            }
            let state = if lifecycle == "archived" { "closing" } else { "closed" };
            sqlx::query(
                "UPDATE projects SET lifecycle = ?2, closed_at = '2026-10-20' WHERE id = ?1",
            )
            .bind(project.id.to_string())
            .bind(state)
            .execute(&mut conn)
            .await
            .unwrap();
            if lifecycle == "archived" {
                sqlx::query("UPDATE projects SET lifecycle = 'archived' WHERE id = ?1")
                    .bind(project.id.to_string())
                    .execute(&mut conn)
                    .await
                    .unwrap();
            }
        }
        expected.push((project.id, lifecycle));
    }
    conn.close().await.unwrap();
    expected
}

/// 1dhpb, CAL-FR-16/19: Hide takes a master out of matching without touching
/// its file, releases the sessions that used it, and Restore offers it again.
#[tokio::test]
async fn hiding_a_master_keeps_its_file_releases_sessions_and_restore_matches_again() {
    let lib = library().await;
    let catalog = &lib.catalog;
    let master = adopt(&lib).await;
    let destination = index_destination(&lib).await;
    let light = light_session(&lib).await;
    let flat = input_holding(&lib, destination.id).await;
    pin(&lib, light, InputKind::Flat, flat).await;
    let before = sources(lib.fx.temp.path());
    // The master's row: `Some(hidden)` when listed under `show_hidden`.
    let listed = |show_hidden: bool| async move {
        let query = InputQuery { show_hidden, ..InputQuery::default() };
        let rows = catalog.calibration_inputs(&query, &rules()).await.unwrap();
        rows.iter()
            .find(|row| row.member_assets.contains(&destination.id))
            .map(|row| row.state.hidden)
    };
    assert_eq!(listed(false).await, Some(false));
    assert_eq!(listed(true).await, Some(false));

    assert_eq!(catalog.hide_master(master.id).await.unwrap(), [light], "the pinned session");
    assert_eq!(sources(lib.fx.temp.path()), before, "Hide leaves the file where it is");
    assert_eq!(listed(false).await, None, "out of the default listing");
    assert_eq!(listed(true).await, Some(true), "Show hidden lists it, as hidden");
    let first_page = InputQuery { limit: 1, show_hidden: false, ..InputQuery::default() };
    let page = catalog.calibration_inputs(&first_page, &rules()).await.unwrap();
    assert_eq!(page.len(), 1, "the page fills with the next visible row, not an empty cut");
    assert!(page.iter().all(|row| !row.state.hidden), "hidden rows leave before the page is cut");
    let released = catalog.session_calibration(light, DiskProbe).await.unwrap().calibration;
    assert_eq!(released.flat, platevault_model::PinState::Unresolved);
    assert!(released.matching_pending);
    catalog.match_pending_calibration(&rules(), DiskProbe).await.unwrap();
    let after_match = catalog.session_calibration(light, DiskProbe).await.unwrap().calibration;
    assert_eq!(
        after_match.flat,
        platevault_model::PinState::Unresolved,
        "never matched while hidden"
    );

    let again = catalog.hide_master(master.id).await.unwrap_err();
    assert_eq!(kind(&again), "invalid_input", "{again}");
    let unknown = catalog.hide_master(Uuid::new_v4()).await.unwrap_err();
    assert_eq!(kind(&unknown), "not_found", "{unknown}");

    catalog.restore_master(master.id).await.unwrap();
    assert_eq!(listed(false).await, Some(false));
    assert_eq!(sources(lib.fx.temp.path()), before);
    assert!(
        catalog.session_calibration(light, DiskProbe).await.unwrap().calibration.matching_pending
    );
    catalog.match_pending_calibration(&rules(), DiskProbe).await.unwrap();
    let rematched = catalog.session_calibration(light, DiskProbe).await.unwrap().calibration;
    assert_ne!(rematched.flat, platevault_model::PinState::Unresolved, "offered again");
    let twice = catalog.restore_master(master.id).await.unwrap_err();
    assert_eq!(kind(&twice), "invalid_input", "{twice}");
}

/// 1dhpb review, CAL-FR-16: a hidden row leaves the listing before the page
/// is cut. At the hidden master's own offset, Show hidden pages to it, and the
/// default listing pages to the next visible row instead.
#[tokio::test]
async fn a_hidden_first_row_leaves_before_the_page_is_cut() {
    let lib = library().await;
    let catalog = &lib.catalog;
    let master = adopt(&lib).await;
    let destination = index_destination(&lib).await;
    // OIII raw flats sort after the Ha master flat in group order.
    let mut files = calibration_files(&lib.calibration_root, true);
    for name in ["flats/Flat_OIII_001.fits", "flats/Flat_OIII_002.fits"] {
        let metadata = with_train(calibration_frame("Flat", Some("OIII"), 2.0, "2026-09-20"));
        files.push(frame(&lib.calibration_root, name, metadata));
    }
    scan_frames(catalog, &lib.calibration, files).await;
    catalog.hide_master(master.id).await.unwrap();

    let flats = |show_hidden: bool, offset: u32, limit: u32| InputQuery {
        kind: Some(InputKind::Flat),
        show_hidden,
        offset,
        limit,
        ..InputQuery::default()
    };
    let all = catalog.calibration_inputs(&flats(true, 0, 0), &rules()).await.unwrap();
    let at = all
        .iter()
        .position(|row| row.member_assets.contains(&destination.id))
        .expect("Show hidden lists the hidden master");
    assert_eq!(at, 0, "the hidden master is the first flat: {all:#?}");
    let next_visible = all[at + 1..]
        .iter()
        .find(|row| !row.state.hidden)
        .expect("a visible flat follows the hidden master");
    let offset = u32::try_from(at).unwrap();

    let shown = catalog.calibration_inputs(&flats(true, offset, 1), &rules()).await.unwrap();
    assert_eq!(shown.len(), 1);
    assert!(shown[0].member_assets.contains(&destination.id), "Show hidden: the hidden master");
    assert!(shown[0].state.hidden);
    let default = catalog.calibration_inputs(&flats(false, offset, 1), &rules()).await.unwrap();
    assert_eq!(default.len(), 1, "the page is not cut empty");
    assert_eq!(default[0].member_assets, next_visible.member_assets, "the next visible flat");
    assert!(!default[0].state.hidden);
}

/// 1dhpb review, CAL-FR-16/19: Hide and Restore reconcile in the same call,
/// without a later scan or a separate matcher call: Hide matches the sessions
/// it released again (never to the hidden master), Restore offers the master
/// to the sessions that wait.
#[tokio::test]
async fn hide_and_restore_match_the_waiting_sessions_themselves() {
    let lib = library().await;
    let catalog = &lib.catalog;
    let master = adopt(&lib).await;
    let destination = index_destination(&lib).await;
    let light = light_session(&lib).await;
    let flat = input_holding(&lib, destination.id).await;
    pin(&lib, light, InputKind::Flat, flat).await;

    let (released, matched) =
        catalog.hide_master_and_match(master.id, &rules(), DiskProbe).await.unwrap();
    assert_eq!(released, [light]);
    matched.expect("matching ran");
    let after_hide = catalog.session_calibration(light, DiskProbe).await.unwrap().calibration;
    assert_eq!(after_hide.flat, platevault_model::PinState::Unresolved, "not while hidden");

    let ((), matched) =
        catalog.restore_master_and_match(master.id, &rules(), DiskProbe).await.unwrap();
    assert_eq!(matched.expect("matching ran"), [light]);
    let after = catalog.session_calibration(light, DiskProbe).await.unwrap().calibration;
    assert_ne!(after.flat, platevault_model::PinState::Unresolved, "offered again");
    assert!(!after.matching_pending, "nothing is left pending");
}

// ── Spec 068 regression tests (bead astro_plan-9rh9k, gap G7) ──────────────

/// CAL-AC-04: the Siril master flat in `Work/Processing` is a candidate until
/// it is adopted. Matching neither pins nor suggests it; once adopted, the
/// same session takes it.
#[tokio::test]
async fn matching_never_pins_or_suggests_an_unadopted_candidate() {
    let lib = library().await;
    let catalog = &lib.catalog;
    let source = asset_at(catalog, &lib.results, SOURCE).await;
    let rows = catalog.calibration_inputs(&InputQuery::default(), &rules()).await.unwrap();
    let candidate = rows.iter().find(|row| row.member_assets.contains(&source.id)).unwrap();
    assert_eq!(candidate.form, platevault_model::InputForm::Candidate);
    assert_eq!(candidate.kind, InputKind::Flat);

    let light = light_session(&lib).await;
    catalog.match_pending_calibration(&rules(), DiskProbe).await.unwrap();
    let matched = catalog.session_calibration(light, DiskProbe).await.unwrap().calibration;
    assert_eq!(matched.flat, platevault_model::PinState::Unresolved, "the candidate is no input");

    let master = adopt(&lib).await;
    catalog.match_pending_calibration(&rules(), DiskProbe).await.unwrap();
    let adopted = catalog.session_calibration(light, DiskProbe).await.unwrap().calibration;
    assert_eq!(
        adopted.flat.target().map(|target| target.input.id()),
        Some(master.id),
        "the adopted master is offered: {:?}",
        adopted.flat
    );
}

/// CAL-AC-18: Hide is refused for a master a Project's session pins, and the
/// refusal names the Project. The master stays listed and the pin stays.
#[tokio::test]
async fn hiding_a_master_a_projects_session_pins_is_refused_and_names_the_project() {
    let lib = library().await;
    let catalog = &lib.catalog;
    let master = adopt(&lib).await;
    let destination = index_destination(&lib).await;
    let light = light_session(&lib).await;
    let flat = input_holding(&lib, destination.id).await;
    pin(&lib, light, InputKind::Flat, flat).await;
    let target = catalog.save_target(&support::target("NGC 7000", "ngc 7000"), None).await.unwrap();
    let rig = catalog.save_equipment(&test_rig(), None).await.unwrap();
    // Settle the session so it may join a Project, as Retire's test does.
    let assets = catalog.session(light).await.unwrap().assets;
    let marks: Vec<_> = assets.iter().map(support::expected).collect();
    catalog.set_quality(&marks, platevault_model::Quality::Usable, DiskProbe).await.unwrap();
    let current = catalog.session(light).await.unwrap().summary.session;
    catalog
        .associate_target(&[support::expected_session(&current)], target.candidate.id)
        .await
        .unwrap();
    let current = catalog.session(light).await.unwrap().summary.session;
    catalog.confirm_equipment(&[support::expected_session(&current)], rig.id).await.unwrap();
    for kind in [InputKind::Bias, InputKind::Dark] {
        let generation =
            catalog.session_calibration(light, DiskProbe).await.unwrap().calibration.generation;
        catalog.decline_calibration(&[(light, generation)], kind).await.unwrap();
    }
    let current = catalog.session(light).await.unwrap().summary.session;
    catalog.finish_session_review(light, current.grouping_revision).await.unwrap();
    project_holders_for_lifecycles(&lib, light, target.candidate.id, rig.id).await;
    let before = catalog.session_calibration(light, DiskProbe).await.unwrap().calibration;

    let refused = catalog.hide_master(master.id).await.unwrap_err();
    assert_eq!(kind(&refused), "invalid_input", "{refused}");
    assert!(refused.to_string().contains("open pin holder"), "{refused}");
    let rows = catalog.calibration_inputs(&InputQuery::default(), &rules()).await.unwrap();
    let row = rows.iter().find(|row| row.member_assets.contains(&destination.id)).unwrap();
    assert!(!row.state.hidden, "the master is not hidden");
    assert_eq!(catalog.session_calibration(light, DiskProbe).await.unwrap().calibration, before);
}

/// CAL-FR-15: only dark and bias masters age. With the Old threshold at one
/// day, the master dark from 2026-09-20 is Old; the flat candidate of the
/// same date, and the master flat adopted from it, are not and carry no age.
#[tokio::test]
async fn an_old_flat_gets_no_old_badge() {
    let lib = library().await;
    let catalog = &lib.catalog;
    let (settings, revision) = catalog.workflow_settings().await.unwrap();
    let settings = platevault_model::WorkflowSettings {
        calibration: platevault_model::CalibrationSettings {
            old_master_after_days: 1,
            ..settings.calibration
        },
        ..settings
    };
    catalog.save_workflow_settings(revision, &settings).await.unwrap();
    let row = |asset: Uuid| async move {
        let rows = catalog.calibration_inputs(&InputQuery::default(), &rules()).await.unwrap();
        rows.into_iter().find(|row| row.member_assets.contains(&asset)).unwrap()
    };
    let dark = row(asset_at(catalog, &lib.calibration, MASTER_DARK).await.id).await;
    assert_eq!((dark.form, dark.kind), (platevault_model::InputForm::Candidate, InputKind::Dark));
    assert!(dark.old && dark.age_days.is_some(), "the master dark is Old: {dark:?}");
    let candidate = row(asset_at(catalog, &lib.results, SOURCE).await.id).await;

    adopt(&lib).await;
    let master = row(index_destination(&lib).await.id).await;
    assert_eq!(master.form, platevault_model::InputForm::Master);
    for flat in [candidate, master] {
        assert_eq!(flat.kind, InputKind::Flat);
        assert_eq!((flat.age_days, flat.old), (None, false), "{flat:?}");
    }
}

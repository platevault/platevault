// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Master adoption (spec 068, D05): a durable review that writes no file, then a
//! confirmed copy into a registered Calibration location that is re-read and
//! hash-verified before the master is registered with its provenance. Every
//! scenario compares the fixture's hash manifest before and after.
#![cfg(unix)]

#[path = "support/calibration.rs"]
mod calibration_support;
mod support;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use calibration_support::*;
use persistence_library::{Catalog, InputQuery, LocationReferences};
use platevault_model::{
    AdoptionDestination, AdoptionPhase, AdoptionSource, AdoptionState, Asset, Availability,
    CalibrationRules, CalibrationSettings, CandidateRef, InputForm, InputKind, Location,
    LocationRole, MasterBasis, MasterOrigin, NativePath, ReferenceKind, ReviewState,
    WorkflowSettings,
};
use support::*;

const ADOPTION_TABLES: [&str; 3] = ["adoption_reviews", "adoption_operations", "adopted_masters"];

struct Lib {
    fx: Fixture,
    catalog: Catalog,
    results: Location,
    results_root: PathBuf,
    calibration: Location,
    calibration_root: PathBuf,
}

/// A Results location holding a Siril master flat (STACKCNT 30) and a
/// Calibration location with an existing `masters/` folder and raw Ha flats.
async fn library() -> Lib {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let (results, results_root) =
        location_at(&catalog, &fx, "Work/Processing", LocationRole::Captures).await;
    let mut master = with_train(calibration_frame("Flat", Some("Ha"), 2.0, "2026-09-20"));
    master.stack_count = Some(30);
    scan_frames(
        &catalog,
        &results,
        vec![frame(&results_root, "NGC7000-HOO-Siril/output/master_flat_Ha.fit", master)],
    )
    .await;
    let (calibration, calibration_root) =
        location_at(&catalog, &fx, "Astro-T7/Calibration", LocationRole::Calibration).await;
    std::fs::create_dir_all(calibration_root.join("masters")).unwrap();
    let flat = || with_train(calibration_frame("FLAT", Some("Ha"), 2.0, "2026-09-18"));
    scan_frames(
        &catalog,
        &calibration,
        vec![
            frame(&calibration_root, "flats/Ha/Flat_Ha_001.fits", flat()),
            frame(&calibration_root, "flats/Ha/Flat_Ha_002.fits", flat()),
        ],
    )
    .await;
    Lib { fx, catalog, results, results_root, calibration, calibration_root }
}

const MASTER: &str = "NGC7000-HOO-Siril/output/master_flat_Ha.fit";

async fn asset_at(catalog: &Catalog, location: &Location, name: &str) -> Asset {
    let assets = catalog.location_assets(location.id).await.unwrap();
    assets.into_iter().find(|asset| asset.relative_path.display() == name).unwrap()
}

async fn master_source(lib: &Lib) -> AdoptionSource {
    let asset = asset_at(&lib.catalog, &lib.results, MASTER).await;
    AdoptionSource::Asset { asset_id: asset.id, expected: expected(&asset) }
}

fn into(location: &Location, relative: &str) -> AdoptionDestination {
    AdoptionDestination {
        location_id: location.id,
        relative_path: NativePath::from_path(Path::new(relative)),
    }
}

/// Fixture files other than the catalog's own database files.
fn sources(root: &Path) -> BTreeMap<PathBuf, (u64, String)> {
    tree(root)
        .into_iter()
        .filter(|(path, _)| !path.to_string_lossy().starts_with("catalog"))
        .collect()
}

async fn adoption_rows(lib: &Lib) -> BTreeMap<String, Vec<String>> {
    dump_tables(&lib.fx.db, &ADOPTION_TABLES).await
}

async fn candidates(lib: &Lib) -> Vec<CandidateRef> {
    let query = InputQuery { form: Some(InputForm::Candidate), ..InputQuery::default() };
    let rows = lib.catalog.calibration_inputs(&query, &TestRules).await.unwrap();
    rows.into_iter().map(|row| row.input).collect()
}

#[tokio::test]
async fn review_hashes_the_source_checks_the_destination_and_writes_no_file() {
    let lib = library().await;
    let before = sources(lib.fx.temp.path());
    let source = asset_at(&lib.catalog, &lib.results, MASTER).await;
    let review = lib
        .catalog
        .review_adoption(
            &master_source(&lib).await,
            &into(&lib.calibration, "masters/master_flat_Ha.fit"),
            &TestRules,
            DiskProbe,
        )
        .await
        .unwrap();

    assert_eq!((review.state, review.revision), (ReviewState::Open, 1));
    assert_eq!(review.source.asset_id, Some(source.id));
    assert_eq!(review.source.sha256, sha_of(&lib.results_root.join(MASTER)));
    assert_eq!(review.source.location_id, Some(lib.results.id));
    assert_eq!(review.source.relative_path.display(), MASTER);
    assert_eq!(review.source.fingerprint.identity, source.fingerprint.identity);
    assert_eq!(review.classification.kind, InputKind::Flat);
    assert_eq!(review.classification.master.as_ref().unwrap().basis, MasterBasis::HeaderStackCount);
    assert_eq!(review.observed.stack_count, Some(30));
    let MasterOrigin::Location { location_id, relative_path, .. } = &review.origin else {
        panic!("a location origin")
    };
    assert_eq!((*location_id, relative_path.display()), (lib.results.id, MASTER.to_owned()));
    assert_eq!(review.destination, into(&lib.calibration, "masters/master_flat_Ha.fit"));
    assert_eq!(sources(lib.fx.temp.path()), before, "review writes no file");
    assert_eq!(adoption_rows(&lib).await["adoption_reviews"].len(), 1);
    assert_eq!(adoption_rows(&lib).await["adoption_operations"].len(), 0);
}

#[tokio::test]
async fn review_refuses_each_unadoptable_request_and_writes_nothing() {
    let lib = library().await;
    let catalog = &lib.catalog;
    std::fs::write(lib.calibration_root.join("masters/taken.fit"), b"already here").unwrap();
    let raw = asset_at(catalog, &lib.calibration, "flats/Ha/Flat_Ha_001.fits").await;
    let captures = catalog.register_location(&lib.fx.registration()).await.unwrap();
    let (spare, spare_root) =
        location_at(catalog, &lib.fx, "Spare/Calibration", LocationRole::Calibration).await;
    std::fs::create_dir_all(spare_root.join("masters")).unwrap();
    let before = sources(lib.fx.temp.path());
    let refuse = |source: AdoptionSource, destination: AdoptionDestination| async move {
        catalog.review_adoption(&source, &destination, &TestRules, DiskProbe).await.unwrap_err()
    };
    let master = master_source(&lib).await;

    let taken = refuse(master.clone(), into(&lib.calibration, "masters/taken.fit")).await;
    assert_eq!(kind(&taken), "identity_conflict", "{taken}");
    assert_eq!(
        taken.response(None, None).scope,
        Some(NativePath::from_path(&lib.calibration_root.join("masters/taken.fit"))),
        "the conflict is scoped to the destination path"
    );
    let missing = refuse(master.clone(), into(&lib.calibration, "absent/master.fit")).await;
    assert_eq!(kind(&missing), "not_found", "CAL creates no directories: {missing}");
    let wrong_role = refuse(master.clone(), into(&captures, "master.fit")).await;
    assert_eq!(kind(&wrong_role), "invalid_input", "{wrong_role}");
    let traversal = refuse(master.clone(), into(&lib.calibration, "../escape.fit")).await;
    assert_eq!(kind(&traversal), "invalid_input", "{traversal}");
    let not_master = refuse(
        AdoptionSource::Asset { asset_id: raw.id, expected: expected(&raw) },
        into(&lib.calibration, "masters/raw.fit"),
    )
    .await;
    assert_eq!(kind(&not_master), "invalid_input", "{not_master}");

    catalog
        .mark_location_unavailable(lib.calibration.id, Availability::Offline, "unplugged")
        .await
        .unwrap();
    let offline = refuse(master.clone(), into(&lib.calibration, "masters/master.fit")).await;
    assert_eq!(kind(&offline), "source_unavailable", "{offline}");

    let assets = catalog.location_assets(lib.results.id).await.unwrap();
    let references = LocationReferences {
        references: Vec::new(),
        assets: assets.iter().map(|asset| asset.id).collect(),
        consulted: vec![ReferenceKind::Calibration],
    };
    catalog
        .mark_location_unavailable(lib.results.id, Availability::Offline, "unplugged")
        .await
        .unwrap();
    let retire = catalog.review_retire_location(lib.results.id, &references).await.unwrap();
    catalog
        .retire_location(retire.id, lib.results.id, retire.expected_revision, &references)
        .await
        .unwrap();
    let retired = asset_at(catalog, &lib.results, MASTER).await;
    let retired = refuse(
        AdoptionSource::Asset { asset_id: retired.id, expected: expected(&retired) },
        into(&spare, "masters/master.fit"),
    )
    .await;
    assert_eq!(kind(&retired), "invalid_input", "{retired}");

    assert!(adoption_rows(&lib).await.values().all(Vec::is_empty), "no review was recorded");
    assert_eq!(sources(lib.fx.temp.path()), before, "no file was written");
}

#[tokio::test]
async fn adoption_copies_verifies_and_registers_the_master_with_provenance() {
    let lib = library().await;
    let rules = TestRules;
    let source_path = lib.results_root.join(MASTER);
    let source_sha = sha_of(&source_path);
    let before = sources(lib.fx.temp.path());
    let destination = into(&lib.calibration, "masters/master_flat_Ha.fit");
    let review = lib
        .catalog
        .review_adoption(&master_source(&lib).await, &destination, &rules, DiskProbe)
        .await
        .unwrap();
    let operation =
        Box::pin(lib.catalog.adopt_master(review.id, review.revision, DiskProbe)).await.unwrap();

    assert_eq!(
        (operation.state, operation.phase),
        (AdoptionState::Completed, AdoptionPhase::Registered)
    );
    assert!(operation.error.is_none(), "{:?}", operation.error);
    let installed = operation.installed.clone().expect("the installed identity is recorded");
    assert_eq!(installed.relative_path, destination.relative_path);
    let temporary = operation.temporary.clone().expect("the temporary file is recorded");
    assert!(!lib.calibration_root.join(temporary.relative_path.to_path_buf().unwrap()).exists());
    let master = operation.master.clone().expect("a completed operation carries its master");
    assert_eq!(operation.master_id, Some(master.id));
    let copy = lib.calibration_root.join("masters/master_flat_Ha.fit");
    assert_eq!(sha_of(&copy), source_sha, "the destination re-read equals the source digest");
    assert_eq!(master.fingerprint.content_sha256.as_deref(), Some(source_sha.as_str()));
    assert_eq!(master.fingerprint.identity, installed.identity);
    assert_eq!(master.fingerprint.size_bytes, std::fs::metadata(&copy).unwrap().len());
    assert_eq!((master.kind, master.revision), (InputKind::Flat, 1));
    assert_eq!(
        (master.location_id, &master.relative_path),
        (lib.calibration.id, &destination.relative_path)
    );
    assert_eq!(master.observed.stack_count, Some(30));
    assert_eq!(master.provenance.review_id, review.id);
    assert_eq!(master.provenance.source.sha256, source_sha);
    assert_eq!(master.provenance.source, review.source);
    assert_eq!(master.provenance.origin, review.origin);
    assert_eq!(master.classification, review.classification);

    let mut after = before.clone();
    let copied = before[&PathBuf::from("Work/Processing").join(MASTER)].clone();
    after.insert(PathBuf::from("Astro-T7/Calibration/masters/master_flat_Ha.fit"), copied);
    assert_eq!(sources(lib.fx.temp.path()), after, "only the adopted copy is new");

    let rows = lib.catalog.calibration_inputs(&InputQuery::default(), &rules).await.unwrap();
    let listed = rows.iter().find(|row| row.form == InputForm::Master).expect("the master lists");
    assert_eq!(listed.input, CandidateRef::Master { master_id: master.id, revision: 1 });
    assert!(listed.reusable);
    assert_eq!(listed.provenance.as_ref(), Some(&master.provenance));
    assert!(candidates(&lib).await.is_empty(), "the adopted source is no longer a candidate");

    let retry = Box::pin(lib.catalog.adopt_master(review.id, review.revision, DiskProbe))
        .await
        .unwrap_err();
    assert_eq!(kind(&retry), "conflict", "the adopted review moved on: {retry}");

    let operations = lib.catalog.list_adoptions(None, 0, 0).await.unwrap();
    assert_eq!(operations.len(), 1);
    assert_eq!(operations[0].master.as_ref(), Some(&master));
    let rows_before = adoption_rows(&lib).await;
    let Lib { fx, catalog, .. } = lib;
    catalog.close().await.unwrap();
    let reopened = Catalog::open(&fx.db).await.unwrap();
    assert_eq!(dump_tables(&fx.db, &ADOPTION_TABLES).await, rows_before, "restart keeps every row");
    let operations = reopened.list_adoptions(Some(AdoptionState::Completed), 0, 0).await.unwrap();
    assert_eq!(operations.len(), 1);
    assert_eq!(operations[0].master.as_ref(), Some(&master), "the master returns unchanged");
    assert!(reopened
        .list_adoptions(Some(AdoptionState::Interrupted), 0, 0)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn calibration_master_rows_report_age_from_capture_date_and_current_threshold() {
    use time::Duration;

    let lib = library().await;
    let today = time::OffsetDateTime::now_utc().date();
    let capture = today - Duration::days(100);
    let mut dark = calibration_frame("MASTER DARK", None, 300.0, &capture.to_string());
    dark.date_obs = Some(format!("{capture}T22:00:00Z"));
    dark.stack_count = Some(20);
    let generated = frame(&lib.results_root, "dark/master_dark.fit", dark);
    scan_frames(&lib.catalog, &lib.results, vec![generated]).await;
    let source = asset_at(&lib.catalog, &lib.results, "dark/master_dark.fit").await;
    let destination = into(&lib.calibration, "masters/master_dark.fit");
    let review = lib
        .catalog
        .review_adoption(
            &AdoptionSource::Asset { asset_id: source.id, expected: expected(&source) },
            &destination,
            &TestRules,
            DiskProbe,
        )
        .await
        .unwrap();
    let master = Box::pin(lib.catalog.adopt_master(review.id, review.revision, DiskProbe))
        .await
        .unwrap()
        .master
        .unwrap();

    let read_master = || async {
        lib.catalog
            .calibration_inputs(
                &InputQuery { form: Some(InputForm::Master), ..InputQuery::default() },
                &TestRules,
            )
            .await
            .unwrap()
            .into_iter()
            .find(|row| row.input.id() == master.id)
            .unwrap()
    };
    let old = read_master().await;
    assert_eq!((old.age_days, old.old), (Some(100), true));

    let (settings, revision) = lib.catalog.workflow_settings().await.unwrap();
    let settings = WorkflowSettings {
        calibration: CalibrationSettings { old_master_after_days: 100, ..settings.calibration },
        ..settings
    };
    lib.catalog.save_workflow_settings(revision, &settings).await.unwrap();
    let exact = read_master().await;
    assert_eq!((exact.age_days, exact.old), (Some(100), false));
}
/// CAL-FR-15: a record is Old by its newest version, on every version's row.
#[tokio::test]
async fn a_master_record_is_old_by_its_newest_version_on_every_row() {
    use time::Duration;

    let lib = library().await;
    let today = time::OffsetDateTime::now_utc().date();
    let mut adopted = Vec::new();
    for (name, days) in [("dark_v1.fit", 100), ("dark_v2.fit", 10)] {
        let capture = today - Duration::days(days);
        let mut dark = calibration_frame("MASTER DARK", None, 300.0, &capture.to_string());
        dark.date_obs = Some(format!("{capture}T22:00:00Z"));
        dark.stack_count = Some(20);
        let generated = frame(&lib.results_root, &format!("dark/{name}"), dark);
        scan_frames(&lib.catalog, &lib.results, vec![generated]).await;
        let source = asset_at(&lib.catalog, &lib.results, &format!("dark/{name}")).await;
        let destination = into(&lib.calibration, &format!("masters/{name}"));
        let review = lib
            .catalog
            .review_adoption(
                &AdoptionSource::Asset { asset_id: source.id, expected: expected(&source) },
                &destination,
                &TestRules,
                DiskProbe,
            )
            .await
            .unwrap();
        let master = Box::pin(lib.catalog.adopt_master(review.id, review.revision, DiskProbe))
            .await
            .unwrap()
            .master
            .unwrap();
        adopted.push(master.id);
    }
    let rows = || async {
        lib.catalog
            .calibration_inputs(
                &InputQuery { form: Some(InputForm::Master), ..InputQuery::default() },
                &TestRules,
            )
            .await
            .unwrap()
            .into_iter()
            .filter(|row| adopted.contains(&row.input.id()))
            .map(|row| (row.input.id(), row.age_days, row.old))
            .collect::<std::collections::BTreeSet<_>>()
    };
    assert_eq!(
        rows().await,
        [(adopted[0], Some(100), true), (adopted[1], Some(10), false)].into(),
        "two separate masters age on their own dates"
    );
    lib.catalog.add_master_version(adopted[0], adopted[1]).await.unwrap();
    assert_eq!(
        rows().await,
        [(adopted[0], Some(10), false), (adopted[1], Some(10), false)].into(),
        "v1 alone is Old; with v2 the record is 10 days old on both rows"
    );
}

#[tokio::test]
async fn calibration_master_age_uses_local_capture_date_when_utc_is_missing() {
    let lib = library().await;
    let today = time::OffsetDateTime::now_utc().date();
    let capture = today - time::Duration::days(100);
    let mut dark = calibration_frame("MASTER DARK", None, 300.0, &capture.to_string());
    dark.stack_count = Some(20);
    let generated = frame(&lib.results_root, "dark/master_dark_local.fit", dark);
    scan_frames(&lib.catalog, &lib.results, vec![generated]).await;
    let row = lib
        .catalog
        .calibration_inputs(
            &InputQuery { form: Some(InputForm::Candidate), ..InputQuery::default() },
            &TestRules,
        )
        .await
        .unwrap()
        .into_iter()
        .find(|row| {
            row.origin.as_ref().is_some_and(|origin| {
                matches!(
                    origin,
                    platevault_model::MasterOrigin::Location { relative_path, .. }
                        if relative_path.display() == "dark/master_dark_local.fit"
                )
            })
        })
        .expect("DATE-LOC-only dark master is listed as a candidate");

    assert_eq!((row.age_days, row.old), (Some(100), true));
}

#[tokio::test]
async fn a_source_changed_after_review_fails_before_install_and_removes_the_temporary_file() {
    let lib = library().await;
    let destination = into(&lib.calibration, "masters/master_flat_Ha.fit");
    let review = lib
        .catalog
        .review_adoption(&master_source(&lib).await, &destination, &TestRules, DiskProbe)
        .await
        .unwrap();
    std::fs::write(lib.results_root.join(MASTER), b"re-stacked after review").unwrap();
    let before = sources(lib.fx.temp.path());

    let operation =
        Box::pin(lib.catalog.adopt_master(review.id, review.revision, DiskProbe)).await.unwrap();
    assert_eq!(
        (operation.state, operation.phase),
        (AdoptionState::Failed, AdoptionPhase::TempCreated)
    );
    assert_eq!(
        operation.error.as_ref().unwrap().code.as_str(),
        "identity_conflict",
        "{:?}",
        operation.error
    );
    let temporary = operation.temporary.clone().expect("the temporary file was recorded");
    assert!(!lib.calibration_root.join(temporary.relative_path.to_path_buf().unwrap()).exists());
    assert!(operation.installed.is_none() && operation.master.is_none());
    assert!(!lib.calibration_root.join("masters/master_flat_Ha.fit").exists());
    assert_eq!(sources(lib.fx.temp.path()), before, "nothing new below any location");
    assert!(adoption_rows(&lib).await["adopted_masters"].is_empty(), "nothing is registered");
    let source = asset_at(&lib.catalog, &lib.results, MASTER).await;
    assert_eq!(candidates(&lib).await, vec![CandidateRef::Candidate { asset_id: source.id }]);
    let failed = lib.catalog.list_adoptions(Some(AdoptionState::Failed), 0, 0).await.unwrap();
    assert_eq!(failed.len(), 1);
}

/// CAL-AC-08: an unrelated file that appears at the reviewed destination is never
/// overwritten. Confirmation is refused naming that file, which stays
/// byte-identical; no copy is written, nothing is registered and the generated
/// source remains a candidate. A review of a free path then adopts (CAL-AC-07).
#[tokio::test]
async fn adoption_refuses_existing_destination_file() {
    let lib = library().await;
    let source = master_source(&lib).await;
    let rules = TestRules;
    let taken = into(&lib.calibration, "masters/master_flat_Ha.fit");
    let review = lib.catalog.review_adoption(&source, &taken, &rules, DiskProbe).await.unwrap();
    let occupant = lib.calibration_root.join("masters/master_flat_Ha.fit");
    std::fs::write(&occupant, b"someone else's master").unwrap();
    let before = sources(lib.fx.temp.path());

    let error = Box::pin(lib.catalog.adopt_master(review.id, review.revision, DiskProbe))
        .await
        .unwrap_err();
    assert_eq!(kind(&error), "identity_conflict", "{error}");
    assert_eq!(
        error.response(None, None).scope,
        Some(NativePath::from_path(&occupant)),
        "the existing file is named"
    );
    assert_eq!(std::fs::read(&occupant).unwrap(), b"someone else's master");
    assert_eq!(sources(lib.fx.temp.path()), before, "no copy or temporary file is written");
    assert!(adoption_rows(&lib).await["adopted_masters"].is_empty(), "nothing is registered");
    let generated = asset_at(&lib.catalog, &lib.results, MASTER).await;
    assert_eq!(
        candidates(&lib).await,
        vec![CandidateRef::Candidate { asset_id: generated.id }],
        "the generated source remains a candidate"
    );
    let again = Box::pin(lib.catalog.adopt_master(review.id, review.revision, DiskProbe))
        .await
        .unwrap_err();
    assert_eq!(kind(&again), "identity_conflict", "the path stays refused: {again}");

    let free = into(&lib.calibration, "masters/master_flat_Ha_2.fit");
    let review = lib.catalog.review_adoption(&source, &free, &rules, DiskProbe).await.unwrap();
    let operation =
        Box::pin(lib.catalog.adopt_master(review.id, review.revision, DiskProbe)).await.unwrap();
    assert_eq!(
        (operation.state, operation.phase),
        (AdoptionState::Completed, AdoptionPhase::Registered),
        "{:?}",
        operation.error
    );
    let master = operation.master.expect("the free path registers the master");
    assert_eq!(master.relative_path, free.relative_path);
    assert_eq!(
        sha_of(&lib.calibration_root.join("masters/master_flat_Ha_2.fit")),
        sha_of(&lib.results_root.join(MASTER)),
        "the verified copy holds the reviewed bytes"
    );
    assert_eq!(std::fs::read(&occupant).unwrap(), b"someone else's master");
}

/// Overwrite `path` in place with `bytes` of its own length and give it back
/// its modification time, so its size and mtime read unchanged.
fn rewrite_in_place(path: &Path, bytes: &[u8]) {
    use std::io::Write;
    let before = std::fs::metadata(path).unwrap();
    assert_eq!(before.len(), bytes.len() as u64, "same size");
    let mut file = std::fs::File::options().write(true).open(path).unwrap();
    file.write_all(bytes).unwrap();
    file.set_modified(before.modified().unwrap()).unwrap();
    drop(file);
    let after = std::fs::metadata(path).unwrap();
    assert_eq!(
        (after.len(), after.modified().unwrap()),
        (before.len(), before.modified().unwrap())
    );
}

/// CAL-AC-10, CAL-FR-08: an adopted master's copy replaced in place with its
/// size and mtime kept reads drifted against its adoption digest. A new
/// session is neither pinned nor suggested it and custody still protects it;
/// restoring the adopted bytes pins it automatically with no new adoption.
#[tokio::test]
async fn an_adopted_master_changed_in_place_reads_drifted_until_its_bytes_return() {
    use persistence_library::SessionQuery;
    use platevault_model::{CustodyKind, InputRef, PinOrigin, PinState};

    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let rules = TestRules;
    let (results, results_root) =
        location_at(&catalog, &fx, "Work/Processing", LocationRole::Captures).await;
    let mut flat = with_train(calibration_frame("Flat", Some("Ha"), 2.0, "2026-09-20"));
    flat.stack_count = Some(30);
    scan_frames(&catalog, &results, vec![frame(&results_root, MASTER, flat.clone())]).await;
    let (calibration, calibration_root) =
        location_at(&catalog, &fx, "Astro-T7/Calibration", LocationRole::Calibration).await;
    std::fs::create_dir_all(calibration_root.join("masters")).unwrap();
    let source = asset_at(&catalog, &results, MASTER).await;
    let review = catalog
        .review_adoption(
            &AdoptionSource::Asset { asset_id: source.id, expected: expected(&source) },
            &into(&calibration, "masters/master_flat_Ha.fit"),
            &rules,
            DiskProbe,
        )
        .await
        .unwrap();
    let operation =
        Box::pin(catalog.adopt_master(review.id, review.revision, DiskProbe)).await.unwrap();
    let master = operation.master.expect("the adoption completed");
    let copy = calibration_root.join("masters/master_flat_Ha.fit");
    scan_frames(
        &catalog,
        &calibration,
        vec![frame(&calibration_root, "masters/master_flat_Ha.fit", flat)],
    )
    .await;
    let destination = asset_at(&catalog, &calibration, "masters/master_flat_Ha.fit").await;
    catalog.verify_digest(destination.id, DiskProbe).await.unwrap();

    let adopted = std::fs::read(&copy).unwrap();
    let mut other = adopted.clone();
    for byte in &mut other {
        *byte = !*byte;
    }
    rewrite_in_place(&copy, &other);

    let (captures, captures_root) =
        location_at(&catalog, &fx, "Astro-T7/Captures", LocationRole::Captures).await;
    let light = with_train(calibration_frame("LIGHT", Some("Ha"), 300.0, "2026-09-20"));
    scan_frames(&catalog, &captures, vec![frame(&captures_root, "lights/Ha_001.fits", light)])
        .await;
    let light = asset_at(&catalog, &captures, "lights/Ha_001.fits").await;
    let session = catalog
        .list_sessions(&SessionQuery::default())
        .await
        .unwrap()
        .into_iter()
        .find(|row| row.session.asset_ids.contains(&light.id))
        .unwrap()
        .session
        .id;
    catalog.match_pending_calibration(&rules, DiskProbe).await.unwrap();

    let master_row = || async {
        let query = InputQuery { form: Some(InputForm::Master), ..InputQuery::default() };
        catalog
            .calibration_inputs(&query, &rules)
            .await
            .unwrap()
            .into_iter()
            .find(|row| row.input.id() == master.id)
            .expect("the master lists")
    };
    let drifted = master_row().await;
    assert!(drifted.state.drifted, "the copy no longer holds the adoption digest");
    assert_eq!(drifted.provenance.as_ref(), Some(&master.provenance), "provenance is kept");
    let waiting = catalog.session_calibration(session, DiskProbe).await.unwrap().calibration;
    assert_eq!(waiting.flat, PinState::Unresolved, "neither pinned nor suggested");
    let custody = catalog.calibration_custody_facts(&rules).await.unwrap();
    assert!(
        custody.iter().any(|fact| fact.kind == CustodyKind::AdoptedMaster
            && fact.master_id == Some(master.id)
            && fact.relative_path == master.relative_path),
        "custody still protects the drifted master: {custody:#?}"
    );

    rewrite_in_place(&copy, &adopted);
    catalog.match_pending_calibration(&rules, DiskProbe).await.unwrap();

    assert!(!master_row().await.state.drifted, "the adopted bytes returned");
    let pinned = catalog.session_calibration(session, DiskProbe).await.unwrap().calibration;
    let PinState::Pinned { target, origin } = &pinned.flat else {
        panic!("the restored master pins automatically: {:?}", pinned.flat);
    };
    assert_eq!(target.input, InputRef::Master { master_id: master.id, revision: master.revision });
    assert_eq!(*origin, PinOrigin::Automatic);
    let operations = catalog.list_adoptions(None, 0, 0).await.unwrap();
    assert_eq!(operations.len(), 1, "no new adoption");
    assert_eq!(dump_tables(&fx.db, &["adopted_masters"]).await["adopted_masters"].len(), 1);
}

/// A master flat adopted into `masters/master_flat_Ha.fit` of a Calibration
/// location whose copy no scan indexed, and a light session of `light`.
struct Adopted {
    fx: Fixture,
    catalog: Catalog,
    calibration: Location,
    calibration_root: PathBuf,
    master: platevault_model::AdoptedMaster,
    flat: platevault_model::CaptureMetadata,
    copy: PathBuf,
}

const COPY: &str = "masters/master_flat_Ha.fit";

async fn adopted_flat() -> Adopted {
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let (results, results_root) =
        location_at(&catalog, &fx, "Work/Processing", LocationRole::Captures).await;
    let mut flat = with_train(calibration_frame("Flat", Some("Ha"), 2.0, "2026-09-20"));
    flat.stack_count = Some(30);
    scan_frames(&catalog, &results, vec![frame(&results_root, MASTER, flat.clone())]).await;
    let (calibration, calibration_root) =
        location_at(&catalog, &fx, "Astro-T7/Calibration", LocationRole::Calibration).await;
    std::fs::create_dir_all(calibration_root.join("masters")).unwrap();
    let source = asset_at(&catalog, &results, MASTER).await;
    let review = catalog
        .review_adoption(
            &AdoptionSource::Asset { asset_id: source.id, expected: expected(&source) },
            &into(&calibration, COPY),
            &TestRules,
            DiskProbe,
        )
        .await
        .unwrap();
    let operation =
        Box::pin(catalog.adopt_master(review.id, review.revision, DiskProbe)).await.unwrap();
    let master = operation.master.expect("the adoption completed");
    let copy = calibration_root.join(COPY);
    Adopted { fx, catalog, calibration, calibration_root, master, flat, copy }
}

impl Adopted {
    /// Index the copy with a scan and record its digest.
    async fn index_copy(&self) {
        scan_frames(
            &self.catalog,
            &self.calibration,
            vec![frame(&self.calibration_root, COPY, self.flat.clone())],
        )
        .await;
        let destination = asset_at(&self.catalog, &self.calibration, COPY).await;
        self.catalog.verify_digest(destination.id, DiskProbe).await.unwrap();
    }

    /// A new light session of `light`, matched.
    async fn light_session(&self, light: platevault_model::CaptureMetadata) -> uuid::Uuid {
        let session = self.ingest_light(light).await;
        self.catalog.match_pending_calibration(&TestRules, DiskProbe).await.unwrap();
        session
    }

    /// A new light session of `light`, still waiting for matching.
    async fn ingest_light(&self, light: platevault_model::CaptureMetadata) -> uuid::Uuid {
        use persistence_library::SessionQuery;
        let (captures, captures_root) =
            location_at(&self.catalog, &self.fx, "Astro-T7/Captures", LocationRole::Captures).await;
        scan_frames(
            &self.catalog,
            &captures,
            vec![frame(&captures_root, "lights/Ha_001.fits", light)],
        )
        .await;
        let light = asset_at(&self.catalog, &captures, "lights/Ha_001.fits").await;
        let session = self
            .catalog
            .list_sessions(&SessionQuery::default())
            .await
            .unwrap()
            .into_iter()
            .find(|row| row.session.asset_ids.contains(&light.id))
            .unwrap()
            .session
            .id;
        session
    }

    async fn listed(&self) -> persistence_library::CalibrationInputSummary {
        let query = InputQuery { form: Some(InputForm::Master), ..InputQuery::default() };
        self.catalog
            .calibration_inputs(&query, &TestRules)
            .await
            .unwrap()
            .into_iter()
            .find(|row| row.input.id() == self.master.id)
            .expect("the master lists")
    }

    fn input(&self) -> platevault_model::InputRef {
        platevault_model::InputRef::Master {
            master_id: self.master.id,
            revision: self.master.revision,
        }
    }

    /// Reassign the session's flats to the master at its current generation.
    async fn reassign(&self, session: uuid::Uuid) -> Result<(), platevault_model::LibraryError> {
        let generation =
            self.catalog.session_calibration(session, DiskProbe).await?.calibration.generation;
        self.catalog
            .reassign_calibration(
                session,
                InputKind::Flat,
                self.input(),
                generation,
                None,
                &TestRules,
                DiskProbe,
            )
            .await
            .map(drop)
    }

    fn change_copy(&self) -> Vec<u8> {
        let adopted = std::fs::read(&self.copy).unwrap();
        let other: Vec<u8> = adopted.iter().map(|byte| !byte).collect();
        rewrite_in_place(&self.copy, &other);
        adopted
    }
}

fn refused(result: &Result<impl std::fmt::Debug, platevault_model::LibraryError>) -> bool {
    matches!(result, Err(platevault_model::LibraryError::InvalidInput(_)))
}

/// CAL-FR-08: a verified copy deleted from a live location lists Missing,
/// before and after a scan records it, and is neither matched nor
/// reassigned.
#[tokio::test]
async fn an_adopted_master_whose_copy_is_gone_lists_missing_and_is_never_pinned() {
    use platevault_model::PinState;

    let lib = Box::pin(adopted_flat()).await;
    lib.index_copy().await;
    std::fs::remove_file(&lib.copy).unwrap();
    let session = lib
        .light_session(with_train(calibration_frame("LIGHT", Some("Ha"), 300.0, "2026-09-20")))
        .await;

    let row = lib.listed().await;
    assert_eq!(row.state.availability, Availability::Missing, "before a scan: {row:?}");
    assert!(!row.state.drifted, "missing, not drifted");
    let waiting = lib.catalog.session_calibration(session, DiskProbe).await.unwrap();
    assert_eq!(waiting.calibration.flat, PinState::Unresolved, "neither pinned nor suggested");
    let reassigned = lib.reassign(session).await;
    assert!(refused(&reassigned), "{reassigned:?}");

    scan_frames(&lib.catalog, &lib.calibration, Vec::new()).await;
    lib.catalog.match_pending_calibration(&TestRules, DiskProbe).await.unwrap();
    let row = lib.listed().await;
    assert_eq!(row.state.availability, Availability::Missing, "after a scan: {row:?}");
    assert!(!row.state.drifted, "missing, not drifted");
    let waiting = lib.catalog.session_calibration(session, DiskProbe).await.unwrap();
    assert_eq!(waiting.calibration.flat, PinState::Unresolved);
    let reassigned = lib.reassign(session).await;
    assert!(refused(&reassigned), "{reassigned:?}");
}

/// CAL-FR-08: a copy changed before any scan indexed it reads drifted from
/// its adoption record; restoring its bytes pins it automatically.
#[tokio::test]
async fn an_unindexed_adopted_copy_changed_in_place_reads_drifted() {
    use platevault_model::{PinOrigin, PinState};

    let lib = Box::pin(adopted_flat()).await;
    let adopted = lib.change_copy();
    let session = lib
        .light_session(with_train(calibration_frame("LIGHT", Some("Ha"), 300.0, "2026-09-20")))
        .await;

    assert!(lib.listed().await.state.drifted, "drifted with no asset row");
    let waiting = lib.catalog.session_calibration(session, DiskProbe).await.unwrap();
    assert_eq!(waiting.calibration.flat, PinState::Unresolved, "neither pinned nor suggested");
    let reassigned = lib.reassign(session).await;
    assert!(refused(&reassigned), "{reassigned:?}");

    rewrite_in_place(&lib.copy, &adopted);
    lib.catalog.match_pending_calibration(&TestRules, DiskProbe).await.unwrap();
    assert!(!lib.listed().await.state.drifted, "the adopted bytes returned");
    let pinned = lib.catalog.session_calibration(session, DiskProbe).await.unwrap().calibration;
    let PinState::Pinned { target, origin } = &pinned.flat else {
        panic!("the restored master pins automatically: {:?}", pinned.flat);
    };
    assert_eq!(target.input, lib.input());
    assert_eq!(*origin, PinOrigin::Automatic);
}

/// CAL-FR-08: a saved suggestion of a master whose copy then changes is
/// withdrawn when the masters are listed, and Confirm refuses it.
#[tokio::test]
async fn confirm_refuses_a_suggested_master_whose_copy_drifted() {
    use platevault_model::PinState;

    let lib = Box::pin(adopted_flat()).await;
    lib.index_copy().await;
    // No optical train in the light's headers: the flat match is a suggestion.
    let session =
        lib.light_session(calibration_frame("LIGHT", Some("Ha"), 300.0, "2026-09-20")).await;
    let seen = lib.catalog.session_calibration(session, DiskProbe).await.unwrap().calibration;
    let PinState::Suggested { target, .. } = &seen.flat else {
        panic!("the master is suggested: {:?}", seen.flat);
    };
    assert_eq!(target.input, lib.input());

    lib.change_copy();
    let confirmed =
        lib.catalog.confirm_calibration(session, InputKind::Flat, seen.generation, DiskProbe).await;
    // The rehash withdraws the suggestion first, so the generation seen is stale.
    assert!(
        matches!(
            confirmed,
            Err(platevault_model::LibraryError::Conflict { .. }
                | platevault_model::LibraryError::InvalidInput(_))
        ),
        "{confirmed:?}"
    );

    assert!(lib.listed().await.state.drifted);
    let now = lib.catalog.session_calibration(session, DiskProbe).await.unwrap().calibration;
    assert_eq!(now.flat, PinState::Unresolved, "the stale suggestion is withdrawn");
    let reassigned = lib.reassign(session).await;
    assert!(refused(&reassigned), "{reassigned:?}");
}

/// Write `bytes` to `path` as a new file with a modification time a minute
/// ahead, so no recorded observation matches it.
fn restore_with_new_mtime(path: &Path, bytes: &[u8]) {
    std::fs::write(path, bytes).unwrap();
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(60)).unwrap();
}

/// A light session of `lib` whose flat match pins automatically.
async fn trained_light(lib: &Adopted) -> uuid::Uuid {
    lib.light_session(with_train(calibration_frame("LIGHT", Some("Ha"), 300.0, "2026-09-20"))).await
}

/// The session's flat is pinned automatically to the adopted master.
async fn assert_pinned_automatically(lib: &Adopted, session: uuid::Uuid) {
    use platevault_model::{PinOrigin, PinState};
    let pinned = lib.catalog.session_calibration(session, DiskProbe).await.unwrap().calibration;
    let PinState::Pinned { target, origin } = &pinned.flat else {
        panic!("the restored master pins automatically: {:?}", pinned.flat);
    };
    assert_eq!(target.input, lib.input());
    assert_eq!(*origin, PinOrigin::Automatic);
}

/// CAL-FR-08: Confirm pins only a copy the rehash read as a regular file; a
/// directory in the copy's place is refused and the suggestion stays.
#[tokio::test]
async fn confirm_refuses_a_suggested_master_whose_copy_is_a_directory() {
    use platevault_model::PinState;

    let lib = Box::pin(adopted_flat()).await;
    lib.index_copy().await;
    let session =
        lib.light_session(calibration_frame("LIGHT", Some("Ha"), 300.0, "2026-09-20")).await;
    let seen = lib.catalog.session_calibration(session, DiskProbe).await.unwrap().calibration;
    assert!(matches!(seen.flat, PinState::Suggested { .. }), "{:?}", seen.flat);

    std::fs::remove_file(&lib.copy).unwrap();
    std::fs::create_dir(&lib.copy).unwrap();
    let confirmed =
        lib.catalog.confirm_calibration(session, InputKind::Flat, seen.generation, DiskProbe).await;
    assert!(refused(&confirmed), "{confirmed:?}");
    let now = lib.catalog.session_calibration(session, DiskProbe).await.unwrap().calibration;
    assert!(!matches!(now.flat, PinState::Pinned { .. }), "never pinned: {:?}", now.flat);
    let reassigned = lib.reassign(session).await;
    assert!(refused(&reassigned), "{reassigned:?}");
}

/// CAL-FR-08: automatic matching neither pins nor suggests a master whose
/// copy is a directory.
#[tokio::test]
async fn automatic_matching_ignores_a_master_whose_copy_is_a_directory() {
    use platevault_model::PinState;

    let lib = Box::pin(adopted_flat()).await;
    lib.index_copy().await;
    std::fs::remove_file(&lib.copy).unwrap();
    std::fs::create_dir(&lib.copy).unwrap();
    let session = trained_light(&lib).await;
    lib.catalog.match_pending_calibration(&TestRules, DiskProbe).await.unwrap();
    let now = lib.catalog.session_calibration(session, DiskProbe).await.unwrap().calibration;
    assert_eq!(now.flat, PinState::Unresolved, "{:?}", now.flat);
}

/// Test rules whose first `match_session` call waits until the test lets it
/// go, so a match can be held in its planning while the test acts.
struct GatedRules {
    gate: std::sync::Mutex<Option<Gate>>,
}

struct Gate {
    paused: std::sync::mpsc::Sender<()>,
    resume: std::sync::mpsc::Receiver<()>,
}

impl CalibrationRules for GatedRules {
    fn classify(
        &self,
        effective: &platevault_model::CaptureMetadata,
        relative_path: &NativePath,
    ) -> Option<platevault_model::Classification> {
        TestRules.classify(effective, relative_path)
    }

    fn evaluate(
        &self,
        kind: InputKind,
        light: &platevault_model::LightEvidence,
        input: &platevault_model::InputEvidence,
    ) -> platevault_model::Evaluation {
        TestRules.evaluate(kind, light, input)
    }

    fn match_session(
        &self,
        kind: InputKind,
        light: &platevault_model::SessionLight,
        inputs: &[platevault_model::SessionInput],
        settings: &WorkflowSettings,
    ) -> platevault_model::KindMatch {
        let gate = self.gate.lock().unwrap().take();
        if let Some(gate) = gate {
            gate.paused.send(()).unwrap();
            gate.resume.recv().unwrap();
        }
        TestRules.match_session(kind, light, inputs, settings)
    }
}

/// CAL-AC-10: a match planned before a master's copy is restored and
/// verified, but written after, never consumes the requeue of that
/// verification: the waiting session pins the restored master.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_match_planned_before_a_restore_does_not_clear_its_requeue() {
    let lib = std::sync::Arc::new(Box::pin(adopted_flat()).await);
    lib.index_copy().await;
    let adopted = std::fs::read(&lib.copy).unwrap();
    std::fs::remove_file(&lib.copy).unwrap();
    std::fs::create_dir(&lib.copy).unwrap();
    let session = lib
        .ingest_light(with_train(calibration_frame("LIGHT", Some("Ha"), 300.0, "2026-09-20")))
        .await;

    let (paused_tx, paused) = std::sync::mpsc::channel();
    let (resume, resume_rx) = std::sync::mpsc::channel();
    let rules = GatedRules {
        gate: std::sync::Mutex::new(Some(Gate { paused: paused_tx, resume: resume_rx })),
    };
    let old = {
        let lib = std::sync::Arc::clone(&lib);
        tokio::spawn(async move { lib.catalog.match_pending_calibration(&rules, DiskProbe).await })
    };
    tokio::task::spawn_blocking(move || paused.recv().unwrap()).await.unwrap();

    std::fs::remove_dir(&lib.copy).unwrap();
    restore_with_new_mtime(&lib.copy, &adopted);
    lib.catalog.verify_adopted_masters(DiskProbe).await.unwrap();
    resume.send(()).unwrap();
    old.await.unwrap().unwrap();

    lib.catalog.match_pending_calibration(&TestRules, DiskProbe).await.unwrap();
    assert_pinned_automatically(&lib, session).await;
}

/// CAL-FR-08: a Reassign planned while the master read verified, but written
/// after a rehash found its copy unreadable, is refused and pins nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reassign_planned_before_a_rehash_does_not_pin_an_unreadable_master() {
    use platevault_model::PinState;

    let lib = std::sync::Arc::new(Box::pin(adopted_flat()).await);
    // No optical train in the light's headers: the flat waits as a suggestion.
    let session =
        lib.light_session(calibration_frame("LIGHT", Some("Ha"), 300.0, "2026-09-20")).await;
    let seen = lib.catalog.session_calibration(session, DiskProbe).await.unwrap().calibration;
    assert!(matches!(seen.flat, PinState::Suggested { .. }), "{:?}", seen.flat);

    let (paused_tx, paused) = std::sync::mpsc::channel();
    let (resume, resume_rx) = std::sync::mpsc::channel();
    let rules = GatedRules {
        gate: std::sync::Mutex::new(Some(Gate { paused: paused_tx, resume: resume_rx })),
    };
    let reassign = {
        let lib = std::sync::Arc::clone(&lib);
        let input = lib.input();
        tokio::spawn(async move {
            lib.catalog
                .reassign_calibration(
                    session,
                    InputKind::Flat,
                    input,
                    seen.generation,
                    None,
                    &rules,
                    DiskProbe,
                )
                .await
        })
    };
    tokio::task::spawn_blocking(move || paused.recv().unwrap()).await.unwrap();

    std::fs::remove_file(&lib.copy).unwrap();
    std::fs::create_dir(&lib.copy).unwrap();
    lib.catalog.verify_adopted_masters(DiskProbe).await.unwrap();
    resume.send(()).unwrap();
    let reassigned = reassign.await.unwrap();

    assert!(refused(&reassigned), "{reassigned:?}");
    let now = lib.catalog.session_calibration(session, DiskProbe).await.unwrap().calibration;
    assert!(!matches!(now.flat, PinState::Pinned { .. }), "{:?}", now.flat);
}

/// CAL-FR-08: a Confirm that read the master checks before a rehash found
/// the suggested master's copy unreadable, and writes after it, is refused
/// and pins nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[cfg_attr(
    not(feature = "test-counters"),
    ignore = "needs the Confirm pause: run with --features test-counters"
)]
async fn a_confirm_read_before_a_rehash_does_not_pin_an_unreadable_master() {
    #[cfg(feature = "test-counters")]
    {
        use platevault_model::PinState;

        let lib = Box::pin(adopted_flat()).await;
        // No optical train in the light's headers: the flat match is a suggestion.
        let session =
            lib.light_session(calibration_frame("LIGHT", Some("Ha"), 300.0, "2026-09-20")).await;
        let seen = lib.catalog.session_calibration(session, DiskProbe).await.unwrap().calibration;
        assert!(matches!(seen.flat, PinState::Suggested { .. }), "{:?}", seen.flat);

        let (reached, resume) = Catalog::pause_confirm_write_for_test(session);
        let rehash = async {
            reached.await.expect("Confirm reaches its pause");
            std::fs::remove_file(&lib.copy).unwrap();
            std::fs::create_dir(&lib.copy).unwrap();
            lib.catalog.verify_adopted_masters(DiskProbe).await.unwrap();
            resume.send(()).unwrap();
        };
        let (confirmed, ()) = tokio::join!(
            lib.catalog.confirm_calibration(session, InputKind::Flat, seen.generation, DiskProbe),
            rehash
        );

        assert!(refused(&confirmed), "{confirmed:?}");
        let now = lib.catalog.session_calibration(session, DiskProbe).await.unwrap().calibration;
        assert!(!matches!(now.flat, PinState::Pinned { .. }), "{:?}", now.flat);
    }
}
/// Available and pins again once its adopted bytes return, with no scan.
#[tokio::test]
async fn an_indexed_copy_recorded_missing_matches_again_when_its_bytes_return() {
    let lib = Box::pin(adopted_flat()).await;
    lib.index_copy().await;
    let adopted = std::fs::read(&lib.copy).unwrap();
    std::fs::remove_file(&lib.copy).unwrap();
    let session = trained_light(&lib).await;
    assert_eq!(lib.listed().await.state.availability, Availability::Missing);

    restore_with_new_mtime(&lib.copy, &adopted);
    lib.catalog.match_pending_calibration(&TestRules, DiskProbe).await.unwrap();
    let row = lib.listed().await;
    assert_eq!(row.state.availability, Availability::Available, "{row:?}");
    assert!(!row.state.drifted, "{row:?}");
    assert_pinned_automatically(&lib, session).await;
}

/// CAL-FR-08, CAL-AC-10: an indexed copy recorded drifted reads usable and
/// pins again when its adopted bytes return with a new mtime, with no scan.
#[tokio::test]
async fn an_indexed_drifted_copy_matches_again_when_its_bytes_return_with_a_new_mtime() {
    let lib = Box::pin(adopted_flat()).await;
    lib.index_copy().await;
    let adopted = lib.change_copy();
    let session = trained_light(&lib).await;
    assert!(lib.listed().await.state.drifted, "the drift is recorded");

    restore_with_new_mtime(&lib.copy, &adopted);
    lib.catalog.match_pending_calibration(&TestRules, DiskProbe).await.unwrap();
    assert!(!lib.listed().await.state.drifted, "the adopted bytes returned");
    assert_pinned_automatically(&lib, session).await;
}

/// CAL-AC-10: a session waiting on an unindexed drifted copy pins it
/// automatically once its bytes return, also across a catalog reopen.
#[tokio::test]
async fn an_unindexed_copy_restored_across_a_reopen_pins_automatically() {
    let mut lib = Box::pin(adopted_flat()).await;
    let adopted = lib.change_copy();
    let session = trained_light(&lib).await;
    assert!(lib.listed().await.state.drifted);

    rewrite_in_place(&lib.copy, &adopted);
    lib.catalog = Catalog::open(&lib.fx.db).await.unwrap();
    lib.catalog.match_pending_calibration(&TestRules, DiskProbe).await.unwrap();
    assert!(!lib.listed().await.state.drifted, "the adopted bytes returned");
    assert_pinned_automatically(&lib, session).await;
}

/// The session's flat is suggested from the adopted master.
async fn assert_suggested(lib: &Adopted, session: uuid::Uuid) {
    use platevault_model::PinState;
    let seen = lib.catalog.session_calibration(session, DiskProbe).await.unwrap().calibration;
    let PinState::Suggested { target, .. } = &seen.flat else {
        panic!("the master is suggested: {:?}", seen.flat);
    };
    assert_eq!(target.input, lib.input());
}

/// Scan the calibration location with the copy in place, then match.
async fn rescan_copy_and_match(lib: &Adopted) {
    scan_frames(
        &lib.catalog,
        &lib.calibration,
        vec![frame(&lib.calibration_root, COPY, lib.flat.clone())],
    )
    .await;
    lib.catalog.match_pending_calibration(&TestRules, DiskProbe).await.unwrap();
}

/// CAL-FR-08, CAL-AC-10: the whole life cycle of a deleted copy. A session
/// suggested the master loses the suggestion when the copy is deleted and a
/// scan records it Missing, and is suggested it again when the same bytes
/// return and a scan reads the copy Verified.
#[tokio::test]
async fn a_deleted_copy_restored_and_rescanned_is_suggested_again() {
    use platevault_model::PinState;

    let lib = Box::pin(adopted_flat()).await;
    lib.index_copy().await;
    let session =
        lib.light_session(calibration_frame("LIGHT", Some("Ha"), 300.0, "2026-09-20")).await;
    assert_suggested(&lib, session).await;

    let adopted = std::fs::read(&lib.copy).unwrap();
    std::fs::remove_file(&lib.copy).unwrap();
    scan_frames(&lib.catalog, &lib.calibration, Vec::new()).await;
    lib.catalog.match_pending_calibration(&TestRules, DiskProbe).await.unwrap();
    assert_eq!(lib.listed().await.state.availability, Availability::Missing);
    let waiting = lib.catalog.session_calibration(session, DiskProbe).await.unwrap();
    assert_eq!(waiting.calibration.flat, PinState::Unresolved, "the suggestion is withdrawn");

    restore_with_new_mtime(&lib.copy, &adopted);
    rescan_copy_and_match(&lib).await;
    let row = lib.listed().await;
    assert_eq!(row.state.availability, Availability::Available, "{row:?}");
    assert!(!row.state.drifted, "{row:?}");
    assert_suggested(&lib, session).await;
}

/// CAL-FR-08, CAL-AC-10: the same life cycle for a copy that drifts: the
/// suggestion is withdrawn while the bytes differ and offered again once
/// they return and a scan reads the copy Verified.
#[tokio::test]
async fn a_drifted_copy_restored_and_rescanned_is_suggested_again() {
    use platevault_model::PinState;

    let lib = Box::pin(adopted_flat()).await;
    lib.index_copy().await;
    let session =
        lib.light_session(calibration_frame("LIGHT", Some("Ha"), 300.0, "2026-09-20")).await;
    assert_suggested(&lib, session).await;

    let adopted = lib.change_copy();
    rescan_copy_and_match(&lib).await;
    assert!(lib.listed().await.state.drifted, "the drift is read");
    let waiting = lib.catalog.session_calibration(session, DiskProbe).await.unwrap();
    assert_eq!(waiting.calibration.flat, PinState::Unresolved, "the suggestion is withdrawn");

    restore_with_new_mtime(&lib.copy, &adopted);
    rescan_copy_and_match(&lib).await;
    assert!(!lib.listed().await.state.drifted, "the adopted bytes returned");
    assert_suggested(&lib, session).await;
}

/// CAL-FR-08, CAL-AC-10: a session left waiting while the copy's place held
/// a directory pins the master automatically once the adopted bytes return,
/// with no reopen and no scan.
#[tokio::test]
async fn a_copy_restored_after_a_directory_pins_the_waiting_session() {
    use platevault_model::PinState;

    let lib = Box::pin(adopted_flat()).await;
    lib.index_copy().await;
    let adopted = std::fs::read(&lib.copy).unwrap();
    std::fs::remove_file(&lib.copy).unwrap();
    std::fs::create_dir(&lib.copy).unwrap();
    let session = trained_light(&lib).await;
    let now = lib.catalog.session_calibration(session, DiskProbe).await.unwrap().calibration;
    assert_eq!(now.flat, PinState::Unresolved, "{:?}", now.flat);

    std::fs::remove_dir(&lib.copy).unwrap();
    restore_with_new_mtime(&lib.copy, &adopted);
    lib.catalog.match_pending_calibration(&TestRules, DiskProbe).await.unwrap();
    assert_pinned_automatically(&lib, session).await;
}

// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Focused file-backed catalog behavior: durability, CAS, absence proof, regroup
//! lineage, digest-bound quality and all-or-nothing remap. Fixture files are real;
//! the probe reads actual no-follow file and folder metadata.
#![cfg(unix)]

#[path = "support/membership.rs"]
mod membership_support;
mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use persistence_library::{
    Catalog, LocationReferences, LocationRegistration, SessionQuery, SourceProbe,
    SuggestedAssociation, SCHEMA_VERSION,
};
use platevault_model::{
    ActivityKind, ActivityLineage, ActivityMove, ActivityOperation, ApplicableQuality, Asset,
    AssetReference, Association, AssociationKind, AssociationState, Availability, CorrectionInput,
    EvidenceItem, ExpectedSession, FileIdentity, GroupingResult, ImageFormat, LibraryError,
    Location, LocationLifecycle, LocationRole, NativePath, ObservationFingerprint, OperationStatus,
    PathSensitivity, Provenance, Quality, ReferenceKind, RemapBlockReason, RemapReview,
    RetryAction, Revision, ScanBatch, ScanFile, ScanIssue, ScanObservation, ScanOperation,
    ScanProgress, ScanState, Session, VolumeIdentity, VolumeKind,
};
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use sqlx::{Column, Connection, Row};
use support::*;
use uuid::Uuid;

async fn assessment(catalog: &Catalog, session_id: Uuid) -> Assessed {
    let assets = catalog.session(session_id).await.unwrap().assets;
    Assessed {
        observations: assets.iter().map(|a| (a.id, a.fingerprint.clone())).collect(),
        decisions: assets.iter().map(|a| (a.id, a.decision_revision)).collect(),
        sequences: assets.iter().map(|a| (a.id, a.observation_revision)).collect(),
    }
}

/// Rescan of exactly these observed files through one batch and the terminal pass.
async fn rescan_files(catalog: &Catalog, location: &Location, files: Vec<ScanFile>) {
    let operation = catalog.begin_scan(location.id, None).await.unwrap();
    let root = DiskProbe.root_identity(location).unwrap();
    let batch = ScanBatch { files: files.clone(), ..ScanBatch::default() };
    catalog.apply_scan_batch(operation.id, &root, &batch, group).await.unwrap();
    let observation = ScanObservation {
        location_id: location.id,
        root_identity: root,
        files,
        issues: Vec::new(),
        complete_scopes: vec![root_scope()],
        incomplete_scopes: Vec::new(),
        progress: ScanProgress::default(),
        state: ScanState::Completed,
    };
    let finished = catalog
        .finish_scan(
            operation.id,
            &observation,
            |location| DiskProbe.root_identity(location),
            group,
        )
        .await
        .unwrap();
    assert_eq!(finished.state, ScanState::Completed);
}

async fn saved_equipment(catalog: &Catalog) -> platevault_model::Equipment {
    let equipment = platevault_model::Equipment {
        id: Uuid::new_v4(),
        name: "ASI2600MM on RedCat".into(),
        camera: Some("ASI2600MM".into()),
        telescope: None,
        focal_length_mm: Some(250.0),
        pixel_size_um: Some(3.76),
        sensor_width_px: None,
        sensor_height_px: None,
        color_kind: None,
        decision_revision: 0,
        state: AssociationState::Unresolved,
        provenance: Provenance::User,
    };
    catalog.save_equipment(&equipment, None).await.unwrap()
}

/// Close or archive a Project the way Wrap up records it, on a closed catalog,
/// and reopen the catalog.
async fn freeze_project(fx: &Fixture, catalog: Catalog, project: Uuid, archived: bool) -> Catalog {
    catalog.close().await.unwrap();
    let mut conn = raw_connection(&fx.db).await;
    let project = project.to_string();
    sqlx::query(
        "INSERT INTO project_snapshots (project_id, applied_generation, snapshot, taken_at) \
         VALUES (?1, NULL, '{}', '2026-10-20')",
    )
    .bind(&project)
    .execute(&mut conn)
    .await
    .unwrap();
    for step in ["clean_up", "trash", "archive"] {
        let outcome = if archived && step == "archive" { "finished" } else { "skipped" };
        sqlx::query(
            "INSERT INTO project_wrap_up_steps (project_id, step, outcome, recorded_at) \
             VALUES (?1, ?2, ?3, '2026-10-20')",
        )
        .bind(&project)
        .bind(step)
        .bind(outcome)
        .execute(&mut conn)
        .await
        .unwrap();
    }
    let state = if archived { "closing" } else { "closed" };
    sqlx::query("UPDATE projects SET lifecycle = ?2, closed_at = '2026-10-20' WHERE id = ?1")
        .bind(&project)
        .bind(state)
        .execute(&mut conn)
        .await
        .unwrap();
    if archived {
        sqlx::query("UPDATE projects SET lifecycle = 'archived' WHERE id = ?1")
            .bind(&project)
            .execute(&mut conn)
            .await
            .unwrap();
    }
    conn.close().await.unwrap();
    Catalog::open(&fx.db).await.unwrap()
}

async fn held_sessions(catalog: &Catalog, project: Uuid) -> BTreeSet<Uuid> {
    let desired = catalog.project_desired(project).await.unwrap();
    desired.sessions.iter().map(|member| member.session_id).collect()
}

/// Three Ha frames in one session held by a Project (group `RedCat`), and the
/// correction that moves the third to OIII: the session splits in two.
async fn held_split() -> (Fixture, Catalog, Session, AssetReference, Asset, Vec<CorrectionInput>) {
    let fx = Fixture::new();
    let names = ["Ha_001.fits", "Ha_002.fits", "Ha_003.fits"];
    for name in names {
        fx.write(name, name.as_bytes());
    }
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &location, &names).await;
    let assets = catalog.location_assets(location.id).await.unwrap();
    let (held, _, reference) = create_project_reference(&catalog, &assets).await;
    let corrected = catalog.asset(by_name(&assets, "Ha_003.fits").id).await.unwrap();
    let correction = vec![CorrectionInput {
        asset_id: corrected.id,
        field: "filter".into(),
        value: serde_json::json!("OIII"),
    }];
    (fx, catalog, held, reference, corrected, correction)
}

/// Create a real Project in `catalog` that references its Captures assets.
async fn create_project_reference(
    catalog: &Catalog,
    assets: &[Asset],
) -> (Session, Uuid, AssetReference) {
    let session = catalog.list_sessions(&SessionQuery::default()).await.unwrap()[0].session.clone();
    let target = catalog.save_target(&target("NGC 7000", "ngc 7000"), None).await.unwrap();
    catalog.associate_target(&[expected_session(&session)], target.candidate.id).await.unwrap();
    let equipment = catalog
        .save_equipment(
            &platevault_model::Equipment {
                id: Uuid::new_v4(),
                name: "RedCat".into(),
                camera: Some("ASI2600MM".into()),
                telescope: Some("RedCat".into()),
                focal_length_mm: Some(250.0),
                pixel_size_um: Some(3.76),
                sensor_width_px: None,
                sensor_height_px: None,
                color_kind: None,
                decision_revision: 0,
                state: AssociationState::Confirmed,
                provenance: Provenance::User,
            },
            None,
        )
        .await
        .unwrap();
    let session = catalog.session(session.id).await.unwrap().summary.session;
    catalog.confirm_equipment(&[expected_session(&session)], equipment.id).await.unwrap();
    let project = catalog
        .create_project(&platevault_model::ProjectInput {
            name: "NGC 7000 Ha".into(),
            notes: None,
            subjects: vec![platevault_model::SubjectInput {
                target_id: target.candidate.id,
                name: None,
            }],
            rig_ids: vec![equipment.id],
            goals: Vec::new(),
        })
        .await
        .unwrap();
    membership_support::admit(catalog, session.id, Quality::Usable).await;
    let revision = catalog.project_desired(project.id).await.unwrap().revision;
    let adds = [persistence_library::SessionAdd {
        session_id: session.id,
        group_id: Uuid::new_v4(),
        placement: platevault_model::SessionPlacement::FramingUnknown,
        expected: None,
        decision_revision: catalog
            .session(session.id)
            .await
            .unwrap()
            .summary
            .session
            .decision_revision,
        target_id: target.candidate.id,
    }];
    let groups = [persistence_library::NewGroup {
        id: adds[0].group_id,
        rig_id: equipment.id,
        name: platevault_model::GroupName::new("RedCat").unwrap(),
        origin: platevault_model::GroupOrigin::Framing,
        optics: platevault_model::OpticsSignature::new(None, None, Some(250.0), None).unwrap(),
        framing: None,
    }];
    catalog.add_project_sessions(project.id, revision, &groups, &adds).await.unwrap();
    let project = catalog.project(project.id).await.unwrap();
    let reference = AssetReference {
        kind: ReferenceKind::Project,
        id: project.id,
        name: project.name,
        revision: project.revision,
        asset_ids: ids_of(assets).into_iter().collect(),
        entries: Vec::new(),
    };
    (session, target.candidate.id, reference)
}

fn registration_at(path: &Path) -> LocationRegistration {
    LocationRegistration {
        name: path.file_name().unwrap().to_string_lossy().into_owned(),
        path: NativePath::from_path(path),
        role: LocationRole::Captures,
        identity: folder_identity(path).unwrap(),
        volume_kind: VolumeKind::Local,
    }
}

fn coverage_sum(
    coverage: &platevault_model::TargetCoverage,
    pick: fn(&platevault_model::CoverageContribution) -> f64,
) -> f64 {
    coverage.contributions.iter().map(pick).sum()
}

/// The last verification of each asset, read now.
async fn last_verified(catalog: &Catalog, assets: &[Asset]) -> Vec<Option<String>> {
    let mut stamps = Vec::with_capacity(assets.len());
    for asset in assets {
        stamps.push(catalog.asset(asset.id).await.unwrap().last_verified_at);
    }
    stamps
}

/// Plain connection to a closed fixture catalog, for rows and schema state no
/// public catalog write produces.
async fn raw_connection(db: &Path) -> SqliteConnection {
    SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(db)).await.unwrap()
}

/// Review remapping `location`, at its current revision, onto the local
/// folder `root`.
async fn review_onto(catalog: &Catalog, location: &Location, root: &Path) -> RemapReview {
    let (path, identity) = (NativePath::from_path(root), folder_identity(root).unwrap());
    let (id, revision) = (location.id, location.decision_revision);
    let review = catalog.review_remap(id, revision, &path, &identity, VolumeKind::Local, DiskProbe);
    review.await.unwrap()
}

/// Replace a file's bytes in place with equal length and its original mtime.
fn rewrite_path_same_stat(source: &Path, bytes: &[u8]) {
    let before = file_fingerprint(source).unwrap();
    assert_eq!(before.size_bytes, bytes.len() as u64);
    let modified = std::fs::metadata(source).unwrap().modified().unwrap();
    let file = std::fs::OpenOptions::new().write(true).truncate(true).open(source).unwrap();
    std::io::Write::write_all(&mut &file, bytes).unwrap();
    file.set_modified(modified).unwrap();
    drop(file);
    assert!(before.equivalent(&file_fingerprint(source).unwrap()), "stats cannot detect it");
}

/// Scan these files below `root` to a Completed observation in one batch.
async fn scan_at(
    catalog: &Catalog,
    location: &Location,
    root: &Path,
    names: &[&str],
) -> ScanOperation {
    let operation = running_scan_of(catalog, location, root, names).await;
    let observation = ScanObservation {
        location_id: location.id,
        root_identity: DiskProbe.root_identity(location).unwrap(),
        files: names.iter().map(|name| scan_file_at(root, name)).collect(),
        issues: Vec::new(),
        complete_scopes: vec![root_scope()],
        incomplete_scopes: Vec::new(),
        progress: ScanProgress::default(),
        state: ScanState::Completed,
    };
    let finished = catalog
        .finish_scan(operation, &observation, |location| DiskProbe.root_identity(location), group)
        .await
        .unwrap();
    assert_eq!(finished.state, ScanState::Completed, "{finished:?}");
    finished
}

/// Member snapshot exactly as a consumer reads it from `SessionDetail.assets`.
#[derive(Clone)]
struct Assessed {
    observations: BTreeMap<Uuid, ObservationFingerprint>,
    decisions: BTreeMap<Uuid, Revision>,
    sequences: BTreeMap<Uuid, Revision>,
}

fn ids_of(assets: &[Asset]) -> BTreeSet<Uuid> {
    assets.iter().map(|asset| asset.id).collect()
}

/// Begin a scan of `root` and apply these files in one batch, leaving it running.
async fn running_scan_of(
    catalog: &Catalog,
    location: &Location,
    root: &Path,
    names: &[&str],
) -> Uuid {
    let operation = catalog.begin_scan(location.id, None).await.unwrap();
    let files = names.iter().map(|name| scan_file_at(root, name)).collect();
    let root_identity = DiskProbe.root_identity(location).unwrap();
    let batch = ScanBatch { files, ..ScanBatch::default() };
    catalog.apply_scan_batch(operation.id, &root_identity, &batch, group).await.unwrap();
    operation.id
}

fn scan_file_at(root: &Path, name: &str) -> ScanFile {
    ScanFile {
        relative_path: NativePath::from_path(Path::new(name)),
        fingerprint: file_fingerprint(&root.join(name)).unwrap(),
        format: ImageFormat::Fits,
        metadata: metadata_for(name),
    }
}

#[path = "catalog/lineage_projects.rs"]
mod lineage_projects;

#[path = "catalog/assessment_probe.rs"]
mod assessment_probe;

#[path = "catalog/roots_retire.rs"]
mod roots_retire;

#[path = "catalog/verification_activity.rs"]
mod verification_activity;

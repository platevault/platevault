// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The Sessions filters "Needs a Target" and "Not in any Project" with their
//! counts, Create Project prefill and Add to Project (LIB-FR-17, LIB-AC-18,
//! PRJ-FR-19, PRJ-AC-20, D-W59). The filters derive from current
//! associations and the sessions Projects hold; Add to Project adds the
//! session through the membership writer, and nothing else here joins a
//! session to a group. Fixture files are real and only read.
#![cfg(unix)]

#[path = "support/membership.rs"]
mod membership_support;
mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use membership_support::{add, add_at, admit, admit_leaving, hold, place, settle};
use persistence_library::{
    Catalog, SessionBrowseQuery, SessionFilter, SessionQuery, SourceProbe, SuggestedAssociation,
};
use platevault_model::{
    AdmissionBasis, AssociationKind, AssociationState, Equipment, EvidenceItem, InputKind,
    LibraryError, Location, Project, ProjectInput, ProjectQuery, Provenance, Quality, ScanFile,
    ScanObservation, ScanProgress, ScanState, Session, SessionFilterCounts, SessionReadiness,
    SubjectInput, TargetRecord,
};
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use sqlx::Connection;
use support::*;
use uuid::Uuid;

/// One real frame and its headers; each filter/camera pair is one session.
struct Frame {
    path: &'static str,
    filter: &'static str,
    camera: &'static str,
}

const RC_HA: &str = "redcat/Ha_001.fits";
const ES_HA: &str = "esprit/Ha_001.fits";
const RC_OIII: &str = "redcat/OIII_001.fits";
const RC_L: &str = "redcat/L_001.fits";
const RC_SII: &str = "redcat/SII_001.fits";
const RC_HB: &str = "redcat/Hb_001.fits";
const RC_R: &str = "redcat/R_001.fits";
const RC_G: &str = "redcat/G_001.fits";

const FRAMES: [Frame; 8] = [
    Frame { path: RC_HA, filter: "Ha", camera: "ASI2600MM" },
    Frame { path: ES_HA, filter: "Ha", camera: "ASI533MC" },
    Frame { path: RC_OIII, filter: "OIII", camera: "ASI2600MM" },
    Frame { path: RC_L, filter: "L", camera: "ASI2600MM" },
    Frame { path: RC_SII, filter: "SII", camera: "ASI2600MM" },
    Frame { path: RC_HB, filter: "Hb", camera: "ASI2600MM" },
    Frame { path: RC_R, filter: "R", camera: "ASI2600MM" },
    Frame { path: RC_G, filter: "G", camera: "ASI2600MM" },
];

/// Every Project table an add writes: the Project, its subjects and rigs,
/// and its membership, in creation order.
const PROJECT_TABLES: [&str; 7] = [
    "projects",
    "project_subjects",
    "project_rigs",
    "project_groups",
    "project_sessions",
    "project_captures",
    "project_capture_copies",
];

struct World {
    fx: Fixture,
    catalog: Catalog,
    location: Location,
    ngc7000: TargetRecord,
    m81: TargetRecord,
    redcat: Equipment,
    esprit: Equipment,
}

impl World {
    async fn session(&self, path: &str) -> Session {
        let assets = self.catalog.location_assets(self.location.id).await.unwrap();
        let asset = by_name(&assets, path).id;
        let summaries = self.catalog.list_sessions(&SessionQuery::default()).await.unwrap();
        summaries.into_iter().map(|s| s.session).find(|s| s.asset_ids.contains(&asset)).unwrap()
    }

    async fn id(&self, path: &str) -> Uuid {
        self.session(path).await.id
    }

    async fn listed(&self, filter: SessionFilter) -> BTreeSet<Uuid> {
        let query = SessionQuery { filter: Some(filter), ..SessionQuery::default() };
        let listed = self.catalog.list_sessions(&query).await.unwrap();
        listed.into_iter().map(|summary| summary.session.id).collect()
    }

    async fn ids(&self, paths: &[&str]) -> BTreeSet<Uuid> {
        let mut ids = BTreeSet::new();
        for path in paths {
            ids.insert(self.id(path).await);
        }
        ids
    }

    async fn confirm(&self, path: &str, target: Option<Uuid>, rig: Option<Uuid>) {
        if let Some(target) = target {
            let session = self.session(path).await;
            self.catalog.associate_target(&[expected_session(&session)], target).await.unwrap();
        }
        if let Some(rig) = rig {
            let session = self.session(path).await;
            self.catalog.confirm_equipment(&[expected_session(&session)], rig).await.unwrap();
        }
    }

    /// An automatic Target row in `state` naming no Target.
    async fn suggest(&self, path: &str, state: AssociationState) {
        let evidence = vec![EvidenceItem::Unknown { field: "object".into() }];
        self.record(path, state, None, evidence).await;
    }

    /// An automatic Target row associating `target` by agreeing evidence: its
    /// `OBJECT` alias agrees and its pointing is inside every frame (LIB-FR-05).
    async fn associate(&self, path: &str, target: &TargetRecord) {
        let alias = target.candidate.designation.to_lowercase();
        let evidence = vec![
            EvidenceItem::Alias { normalized: alias, agrees: true },
            EvidenceItem::Footprint { overlap: 1.0, qualified: true },
        ];
        self.record(path, AssociationState::Suggested, Some(target.candidate.id), evidence).await;
    }

    async fn record(
        &self,
        path: &str,
        state: AssociationState,
        subject_id: Option<Uuid>,
        evidence: Vec<EvidenceItem>,
    ) {
        let session = self.session(path).await;
        let assets = self.catalog.session(session.id).await.unwrap().assets;
        let suggestion = SuggestedAssociation {
            expected_target_generation: None,
            session_id: session.id,
            grouping_revision: session.grouping_revision,
            kind: AssociationKind::Target,
            subject_id,
            state,
            evidence,
            provenance: Provenance::Inferred { rule: "object-header".into() },
            expected_observations: assets.iter().map(|a| (a.id, a.fingerprint.clone())).collect(),
            expected_decisions: assets.iter().map(|a| (a.id, a.decision_revision)).collect(),
            expected_observation_revisions: assets
                .iter()
                .map(|a| (a.id, a.observation_revision))
                .collect(),
        };
        self.catalog.record_suggestions(&[suggestion]).await.unwrap();
    }

    async fn project(&self, name: &str, targets: &[&TargetRecord], rigs: &[Uuid]) -> Project {
        let input = ProjectInput {
            name: name.into(),
            notes: None,
            subjects: targets.iter().map(|target| subject(target)).collect(),
            rig_ids: rigs.to_vec(),
            goals: Vec::new(),
        };
        self.catalog.create_project(&input).await.unwrap()
    }

    async fn counts(&self) -> SessionFilterCounts {
        self.catalog.session_filter_counts(DiskProbe).await.unwrap()
    }
}

fn subject(target: &TargetRecord) -> SubjectInput {
    SubjectInput { target_id: target.candidate.id, name: None }
}

fn rig(name: &str, camera: &str) -> Equipment {
    Equipment {
        id: Uuid::new_v4(),
        name: name.into(),
        camera: Some(camera.into()),
        telescope: Some(name.into()),
        focal_length_mm: Some(250.0),
        pixel_size_um: Some(3.76),
        sensor_width_px: None,
        sensor_height_px: None,
        color_kind: None,
        decision_revision: 0,
        state: AssociationState::Confirmed,
        provenance: Provenance::User,
    }
}

fn scan_file(fx: &Fixture, frame: &Frame) -> ScanFile {
    let mut file = fx.scan_file(frame.path);
    file.metadata.filter = Some(frame.filter.into());
    file.metadata.camera = Some(frame.camera.into());
    file.metadata.object = None;
    // Every frame points at the fixture Targets' centre.
    (file.metadata.ra_deg, file.metadata.dec_deg) = (Some(314.75), Some(44.33));
    file
}

async fn scan_frames(catalog: &Catalog, fx: &Fixture, location: &Location) {
    let files: Vec<ScanFile> = FRAMES.iter().map(|frame| scan_file(fx, frame)).collect();
    let operation = catalog.begin_scan(location.id, None).await.unwrap();
    let root = DiskProbe.root_identity(location).unwrap();
    let count = files.len() as u64;
    let progress =
        ScanProgress { discovered: count, metadata_read: count, ..ScanProgress::default() };
    let batch = platevault_model::ScanBatch {
        files: files.clone(),
        issues: Vec::new(),
        progress: progress.clone(),
    };
    catalog.apply_scan_batch(operation.id, &root, &batch, group).await.unwrap();
    let observation = ScanObservation {
        location_id: location.id,
        root_identity: root,
        incomplete_scopes: Vec::new(),
        files,
        issues: Vec::new(),
        complete_scopes: vec![root_scope()],
        progress,
        state: ScanState::Completed,
    };
    catalog
        .finish_scan(
            operation.id,
            &observation,
            |location| DiskProbe.root_identity(location),
            group,
        )
        .await
        .unwrap();
}

/// Eight sessions:
/// - `RedCat` Ha: NGC 7000 on `RedCat`.
/// - `Esprit` Ha: NGC 7000 on `Esprit`.
/// - `RedCat` L: M 81 on `RedCat`.
/// - `RedCat` SII: NGC 7000, no rig confirmed.
/// - `RedCat` OIII: Target only suggested; `RedCat` Hb: Needs review;
///   `RedCat` R: unresolved; `RedCat` G: no Target row at all. Each on `RedCat`.
async fn world() -> World {
    let fx = Fixture::new();
    for frame in &FRAMES {
        fx.write(frame.path, frame.path.as_bytes());
    }
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan_frames(&catalog, &fx, &location).await;
    let ngc7000 = catalog.save_target(&target("NGC 7000", "ngc 7000"), None).await.unwrap();
    let m81 = catalog.save_target(&target("M 81", "m 81"), None).await.unwrap();
    let redcat = catalog.save_equipment(&rig("RedCat 51", "ASI2600MM"), None).await.unwrap();
    let esprit = catalog.save_equipment(&rig("Esprit 100", "ASI533MC"), None).await.unwrap();
    let world = World { fx, catalog, location, ngc7000, m81, redcat, esprit };
    let ngc = world.ngc7000.candidate.id;
    world.confirm(RC_HA, Some(ngc), Some(world.redcat.id)).await;
    world.confirm(ES_HA, Some(ngc), Some(world.esprit.id)).await;
    world.confirm(RC_L, Some(world.m81.candidate.id), Some(world.redcat.id)).await;
    world.confirm(RC_SII, Some(ngc), None).await;
    for path in [RC_OIII, RC_HB, RC_R, RC_G] {
        world.confirm(path, None, Some(world.redcat.id)).await;
    }
    world.suggest(RC_OIII, AssociationState::Suggested).await;
    world.suggest(RC_HB, AssociationState::NeedsReview).await;
    world.suggest(RC_R, AssociationState::Unresolved).await;
    world
}

async fn raw(db: &Path) -> SqliteConnection {
    SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(db)).await.unwrap()
}

/// Every row of `tables` in rowid order, each value quoted by SQLite.
async fn dump(db: &Path, tables: &[&str]) -> BTreeMap<String, Vec<String>> {
    let mut conn = raw(db).await;
    let mut rows = BTreeMap::new();
    for table in tables {
        let columns: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT name FROM pragma_table_info('{table}')"
        )))
        .fetch_all(&mut conn)
        .await
        .unwrap();
        let quoted =
            columns.iter().map(|column| format!("quote(\"{column}\")")).collect::<Vec<_>>();
        let values: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT {} FROM {table} ORDER BY rowid",
            quoted.join(" || '|' || ")
        )))
        .fetch_all(&mut conn)
        .await
        .unwrap();
        rows.insert((*table).to_owned(), values);
    }
    conn.close().await.unwrap();
    rows
}

/// LIB-FR-17, LIB-AC-18, PRJ-FR-19: "Needs a Target" lists every session with
/// no confirmed Target, whatever its automatic row says (Suggested without
/// agreeing evidence, Needs review, Unresolved or none), and confirming a
/// Target moves it out.
#[tokio::test]
async fn needs_target_lists_unconfirmed_incl_needs_review() {
    let world = world().await;
    let unconfirmed = world.ids(&[RC_OIII, RC_HB, RC_R, RC_G]).await;
    assert_eq!(world.listed(SessionFilter::NeedsTarget).await, unconfirmed);
    assert_eq!(world.counts().await.needs_target, 4);

    let hb = world.session(RC_HB).await;
    let state = world.catalog.session(hb.id).await.unwrap().associations;
    let target = state.iter().find(|a| a.kind == AssociationKind::Target).unwrap();
    assert_eq!(target.state, AssociationState::NeedsReview, "the fixture holds Needs review");

    world.confirm(RC_HB, Some(world.m81.candidate.id), None).await;
    let listed = world.listed(SessionFilter::NeedsTarget).await;
    assert_eq!(listed, world.ids(&[RC_OIII, RC_R, RC_G]).await, "confirming moves it out");
    assert_eq!(world.counts().await.needs_target, 3);
    world.catalog.close().await.unwrap();
}

/// D-W124, LIB-FR-05, LIB-FR-17, LIB-FR-20, LIB-AC-18: the one current
/// Target holding a session's pointing is its Target. The session leaves
/// "Needs a Target", is listed in "Not in any Project" until a Project holds
/// it, prefills Create Project with that Target, and counts toward Ready. A
/// stored row naming another Target changes none of that.
#[tokio::test]
async fn a_target_associated_by_agreeing_evidence_counts_as_confirmed() {
    let world = world().await;
    let catalog = &world.catalog;
    // Admission recomputes containment: M 81 gets a footprint that holds the
    // frames' pointing, as the scan would have assessed it.
    let mut m81 = world.m81.candidate.clone();
    if let Some(coordinates) = m81.coordinates.as_mut() {
        coordinates.frame = "icrs".into();
    }
    m81.angular_size = Some(platevault_model::AngularSize {
        major_arcmin: 30.0,
        minor_arcmin: Some(20.0),
        pa_deg: None,
    });
    catalog.save_target(&m81, Some(world.m81.decision_revision)).await.unwrap();
    world.associate(RC_OIII, &world.m81).await;
    let oiii = world.id(RC_OIII).await;
    // Every frame points inside M 81 now: pointing alone gives each session
    // its Target, whatever its stored row says (alias only, Needs review, none).
    let alias_only = vec![EvidenceItem::Alias { normalized: "ngc 7000".into(), agrees: true }];
    let ngc = Some(world.ngc7000.candidate.id);
    world.record(RC_HB, AssociationState::Suggested, ngc, alias_only).await;
    assert!(world.listed(SessionFilter::NeedsTarget).await.is_empty(), "M 81 holds every pointing");
    let outside = world.ids(&[RC_HA, ES_HA, RC_L, RC_SII, RC_OIII, RC_HB, RC_R, RC_G]).await;
    assert_eq!(world.listed(SessionFilter::NotInAnyProject).await, outside);
    let counts = world.counts().await;
    assert_eq!((counts.needs_target, counts.not_in_any_project), (0, 8));
    let hb = catalog.project_prefill(world.id(RC_HB).await).await.unwrap();
    assert_eq!(hb.subjects[0].target_id, world.m81.candidate.id, "not the stored NGC 7000");

    let prefill = catalog.project_prefill(oiii).await.unwrap();
    let subjects: Vec<Uuid> = prefill.subjects.iter().map(|s| s.target_id).collect();
    assert_eq!(subjects, vec![world.m81.candidate.id]);
    assert_eq!(prefill.rig_ids, vec![world.redcat.id]);

    admit(catalog, oiii, Quality::Usable).await;
    let intake = catalog.session_admission(oiii).await.unwrap().intake;
    assert_eq!(intake.readiness(), SessionReadiness::Ready, "{intake:?}");
    let project = world.project("M 81", &[&world.m81], &[world.redcat.id]).await;
    add(catalog, project.id, oiii, world.redcat.id).await.unwrap();
    let held = catalog.project_desired(project.id).await.unwrap().sessions;
    assert!(held.iter().any(|m| m.session_id == oiii), "the associated session joins");
    assert!(!world.listed(SessionFilter::NotInAnyProject).await.contains(&oiii));
    world.catalog.close().await.unwrap();
}

/// The "Needs review" list, its count, and the browse's rows, total and
/// Status count all hold exactly the sessions of `paths`.
async fn agrees(world: &World, paths: &[&str]) {
    let expected = world.ids(paths).await;
    let length = expected.len() as u64;
    assert_eq!(world.listed(SessionFilter::NeedsReview).await, expected, "the list");
    assert_eq!(world.counts().await.needs_review, length, "the count");
    let query = SessionBrowseQuery {
        status: Some(SessionFilter::NeedsReview),
        ..SessionBrowseQuery::default()
    };
    let browse = world.catalog.sessions_browse(&query).await.unwrap();
    let rows: BTreeSet<Uuid> = browse.rows.iter().map(|s| s.session.id).collect();
    assert_eq!(rows, expected, "the browse rows");
    assert_eq!(browse.total, length, "the browse total");
    assert_eq!(browse.facets.status.needs_review, length, "the Status count");
}

/// LIB-FR-17, LIB-FR-20, LIB-AC-21, J20 S8: "Needs review" is the review
/// queue: sessions with a confirmed Target and rig whose review is not
/// finished. The list, its count and the browse's Status option agree. Marking
/// every frame keeps a session in it until Finish review; reopening puts it
/// back, and confirming a rig brings a session in.
#[tokio::test]
async fn needs_review_is_the_review_queue_with_one_count() {
    let world = world().await;
    let catalog = &world.catalog;
    agrees(&world, &[RC_HA, ES_HA, RC_L]).await;

    let ha = world.id(RC_HA).await;
    let detail = catalog.session(ha).await.unwrap();
    let frames: Vec<_> = detail.assets.iter().map(expected).collect();
    catalog.set_quality(&frames, Quality::Usable, DiskProbe).await.unwrap();
    agrees(&world, &[RC_HA, ES_HA, RC_L]).await;

    let grouping = catalog.session(ha).await.unwrap().summary.session.grouping_revision;
    catalog.finish_session_review(ha, grouping).await.unwrap();
    agrees(&world, &[ES_HA, RC_L]).await;

    catalog.reopen_session_review(ha, grouping).await.unwrap();
    agrees(&world, &[RC_HA, ES_HA, RC_L]).await;

    world.confirm(RC_SII, None, Some(world.redcat.id)).await;
    agrees(&world, &[RC_HA, ES_HA, RC_L, RC_SII]).await;
    world.catalog.close().await.unwrap();
}

/// LIB-FR-17, LIB-AC-18, PRJ-FR-19, PRJ-AC-20, record §9: "Not in any
/// Project" lists confirmed-Target sessions that no Project holds; a
/// suggestion holds nothing. A held session stays out after its rig changes
/// and it stops being a candidate.
#[tokio::test]
async fn not_in_any_project_lists_sessions_no_project_holds() {
    let world = world().await;
    let confirmed = world.ids(&[RC_HA, ES_HA, RC_L, RC_SII]).await;
    assert_eq!(world.listed(SessionFilter::NotInAnyProject).await, confirmed);
    let needs_calibration = world.listed(SessionFilter::NeedsCalibration).await.len() as u64;
    assert_eq!(
        world.counts().await,
        SessionFilterCounts {
            needs_target: 4,
            needs_review: 3,
            not_in_any_project: 4,
            needs_calibration,
            duplicates: 0
        },
        "the counts are the filters' list lengths"
    );

    // NGC 7000 on RedCat: the RedCat Ha session is a candidate, which is no
    // holding, so it is still in no Project.
    let project = world.project("NGC 7000", &[&world.ngc7000], &[world.redcat.id]).await;
    let ha = world.id(RC_HA).await;
    let candidates = world.catalog.project_candidates(project.id).await.unwrap();
    assert_eq!(candidates.iter().map(|c| c.session_id).collect::<Vec<_>>(), vec![ha]);
    assert_eq!(world.listed(SessionFilter::NotInAnyProject).await, confirmed);

    // Held, it leaves the list; then its rig changes: no longer a candidate
    // (Esprit is not a Project rig), but held, so still out.
    hold(&world.catalog, project.id, ha, world.redcat.id).await;
    let outside = world.ids(&[ES_HA, RC_L, RC_SII]).await;
    assert_eq!(world.listed(SessionFilter::NotInAnyProject).await, outside);
    assert_eq!(world.counts().await.not_in_any_project, 3);
    world.confirm(RC_HA, None, Some(world.esprit.id)).await;
    assert!(
        world.catalog.project_candidates(project.id).await.unwrap().is_empty(),
        "the held session is no candidate on its new rig"
    );
    let held = world.catalog.project_desired(project.id).await.unwrap().sessions;
    assert_eq!(held.iter().map(|m| m.session_id).collect::<Vec<_>>(), vec![ha]);
    assert_eq!(
        world.listed(SessionFilter::NotInAnyProject).await,
        outside,
        "held sessions stay out"
    );

    // A rig-matching Project of another Target holds nothing.
    world.project("M 81 on Esprit", &[&world.m81], &[world.esprit.id]).await;
    assert_eq!(world.listed(SessionFilter::NotInAnyProject).await, outside);
    world.catalog.close().await.unwrap();
}

/// PRJ-FR-19, PRJ-FR-02, LIB-FR-17, D-W59: Add to Project adds the session
/// and, when the Project lacks them, its Target as a subject and its rig, in
/// one revision. The preview names the rig it adds before anything is
/// saved; the add checks the Project revision and the admission basis the
/// user saw.
#[tokio::test]
async fn add_to_project_adds_session_subject_and_missing_rig_with_note() {
    let world = world().await;
    let catalog = &world.catalog;
    let project = world.project("NGC 7000", &[&world.ngc7000], &[world.redcat.id]).await;

    // Esprit Ha: the Target is a subject, the rig is missing.
    let esprit_ha = world.session(ES_HA).await;
    let preview = catalog.preview_project_addition(esprit_ha.id, project.id).await.unwrap();
    assert_eq!(preview.project_revision, 1);
    assert_eq!(preview.target_id, world.ngc7000.candidate.id);
    assert!(!preview.adds_subject, "NGC 7000 is already a subject");
    let added = preview.added_rig.clone().expect("the Project lacks Esprit");
    assert_eq!((added.id, added.name.as_str()), (world.esprit.id, "Esprit 100"));
    let note = preview.note.clone().expect("adding a rig shows a note");
    assert!(note.contains("Esprit 100"), "{note}");
    assert_eq!(catalog.project(project.id).await.unwrap(), project, "a preview saves nothing");

    admit(catalog, esprit_ha.id, Quality::Usable).await;
    let stale = add_at(catalog, project.id, 0, esprit_ha.id, world.esprit.id, None).await;
    assert_eq!(kind(&stale.unwrap_err()), "conflict", "a stale Project revision is refused");
    add(catalog, project.id, esprit_ha.id, world.esprit.id).await.unwrap();
    let saved = catalog.project(project.id).await.unwrap();
    assert_eq!(saved.revision, 2, "the session, its subject and rig in one revision");
    assert_eq!(saved.rig_ids, vec![world.redcat.id, world.esprit.id]);
    let held = catalog.project_desired(project.id).await.unwrap().sessions;
    assert!(held.iter().any(|m| m.session_id == esprit_ha.id), "the session is held");
    assert!(!world.listed(SessionFilter::NotInAnyProject).await.contains(&esprit_ha.id));

    // RedCat L: the rig is on the Project, the Target is not: no note.
    let l = world.session(RC_L).await;
    let preview = catalog.preview_project_addition(l.id, project.id).await.unwrap();
    assert!(preview.adds_subject);
    assert!(preview.added_rig.is_none() && preview.note.is_none(), "{preview:?}");
    hold(catalog, project.id, l.id, world.redcat.id).await;
    let saved = catalog.project(project.id).await.unwrap();
    let targets: Vec<Uuid> = saved.subjects.iter().map(|s| s.target_id).collect();
    assert_eq!(targets, vec![world.ngc7000.candidate.id, world.m81.candidate.id]);
    assert_eq!(saved.rig_ids, vec![world.redcat.id, world.esprit.id]);

    // A Project lacking both gains both with the session in one revision.
    let other = world.project("M 81", &[&world.m81], &[world.esprit.id]).await;
    let ha = world.session(RC_HA).await;
    let preview = catalog.preview_project_addition(ha.id, other.id).await.unwrap();
    assert!(preview.adds_subject);
    assert_eq!(preview.added_rig.as_ref().map(|r| r.id), Some(world.redcat.id));
    hold(catalog, other.id, ha.id, world.redcat.id).await;
    let saved = catalog.project(other.id).await.unwrap();
    assert_eq!(saved.revision, 2);
    assert_eq!(saved.rig_ids, vec![world.esprit.id, world.redcat.id]);
    assert_eq!(saved.subjects.len(), 2);

    // A session with no confirmed rig can't join; once its rig is confirmed
    // it can, but only at the basis it now stands at.
    let sii = world.session(RC_SII).await;
    let preview = catalog.preview_project_addition(sii.id, other.id).await.unwrap();
    assert!(preview.added_rig.is_none(), "no confirmed rig, so none to add");
    admit(catalog, sii.id, Quality::Usable).await;
    let error = add_at(catalog, other.id, 2, sii.id, world.redcat.id, None).await;
    assert_eq!(kind(&error.unwrap_err()), "invalid_input", "it needs its rig");
    world.confirm(RC_SII, None, Some(world.redcat.id)).await;
    let admission = catalog.session_admission(sii.id).await.unwrap();
    let older = AdmissionBasis {
        grouping_revision: admission.intake.grouping_revision,
        calibration_generation: admission.calibration.generation - 1,
    };
    let stale = add_at(catalog, other.id, 2, sii.id, world.redcat.id, Some(older)).await;
    assert_eq!(kind(&stale.unwrap_err()), "conflict", "a basis the session left is refused");
    assert_eq!(catalog.project(other.id).await.unwrap().revision, 2, "no refusal wrote anything");

    // No confirmed Target: nothing to add.
    let oiii = world.id(RC_OIII).await;
    let error = catalog.preview_project_addition(oiii, other.id).await.unwrap_err();
    assert_eq!(kind(&error), "invalid_input", "{error}");
    world.catalog.close().await.unwrap();
}

/// LIB-FR-17, PRJ-FR-19: Create Project from a "Not in any Project" row is
/// prefilled with the session's Target as its subject and its rig.
#[tokio::test]
async fn create_project_prefills_target_and_rig() {
    let world = world().await;
    let catalog = &world.catalog;
    let esprit_ha = world.id(ES_HA).await;
    let prefill = catalog.project_prefill(esprit_ha).await.unwrap();
    assert_eq!(prefill.name, "NGC 7000");
    assert_eq!(prefill.subjects.len(), 1);
    assert_eq!(prefill.subjects[0].target_id, world.ngc7000.candidate.id);
    assert_eq!(prefill.subjects[0].name, None);
    assert_eq!(prefill.rig_ids, vec![world.esprit.id]);
    assert_eq!(prefill.goals, [] as [platevault_model::GoalInput; 0]);
    let saved = catalog.list_projects(&ProjectQuery::default()).await.unwrap();
    assert!(saved.is_empty(), "a prefill saves nothing");

    let project = catalog.create_project(&prefill).await.unwrap();
    let candidates = catalog.project_candidates(project.id).await.unwrap();
    assert_eq!(candidates.iter().map(|c| c.session_id).collect::<Vec<_>>(), vec![esprit_ha]);

    let sii = catalog.project_prefill(world.id(RC_SII).await).await.unwrap();
    assert!(sii.rig_ids.is_empty(), "no confirmed rig, so none prefilled");
    let error = catalog.project_prefill(world.id(RC_G).await).await.unwrap_err();
    assert_eq!(kind(&error), "invalid_input", "no confirmed Target: {error}");
    world.catalog.close().await.unwrap();
}

/// LIB-FR-17, LIB-AC-18: listing, counting, prefill and preview join no
/// session to a Project; only an add does.
#[tokio::test]
async fn filters_prefill_and_preview_join_no_session() {
    let world = world().await;
    let catalog = &world.catalog;
    let project = world.project("NGC 7000", &[&world.ngc7000], &[world.redcat.id]).await;
    let ha = world.id(RC_HA).await;
    hold(catalog, project.id, ha, world.redcat.id).await;
    let before = dump(&world.fx.db, &PROJECT_TABLES).await;

    for filter in [SessionFilter::NeedsTarget, SessionFilter::NotInAnyProject] {
        world.listed(filter).await;
    }
    world.counts().await;
    let esprit_ha = world.id(ES_HA).await;
    catalog.project_prefill(esprit_ha).await.unwrap();
    catalog.preview_project_addition(esprit_ha, project.id).await.unwrap();

    assert_eq!(dump(&world.fx.db, &PROJECT_TABLES).await, before, "nothing is written");
    assert!(world.listed(SessionFilter::NotInAnyProject).await.contains(&esprit_ha));
    world.catalog.close().await.unwrap();
}

/// LIB-FR-17, PRJ-FR-08, PRJ-FR-19, LIB-AC-18, D-W59: Add to Project from a
/// session row adds the session whole to a group through admission and,
/// when the Project lacks them, its Target as a subject and its rig, in one
/// Project revision; the session leaves "Not in any Project".
#[tokio::test]
async fn add_to_project_from_a_row_holds_the_session_with_its_target_and_rig() {
    let world = world().await;
    let catalog = &world.catalog;
    let project = world.project("M 81", &[&world.m81], &[world.esprit.id]).await;
    let ha = world.id(RC_HA).await;
    admit(catalog, ha, Quality::Usable).await;
    let preview = catalog.preview_project_addition(ha, project.id).await.unwrap();
    assert!(preview.adds_subject, "NGC 7000 is no subject of M 81");
    assert_eq!(preview.added_rig.as_ref().map(|rig| rig.id), Some(world.redcat.id));

    let (groups, adds) =
        place(&world.catalog, &[], ha, world.redcat.id, preview.target_id, None).await;
    let added = catalog
        .add_session_to_project(
            &preview.session,
            project.id,
            preview.project_revision,
            preview.target_id,
            preview.adds_subject,
            &groups,
            &adds,
        )
        .await
        .unwrap();

    assert_eq!(added.project.revision, preview.project_revision + 1, "one Project revision");
    let targets: Vec<Uuid> = added.project.subjects.iter().map(|s| s.target_id).collect();
    assert_eq!(targets, vec![world.m81.candidate.id, world.ngc7000.candidate.id]);
    assert_eq!(added.project.rig_ids, vec![world.esprit.id, world.redcat.id]);
    assert!(added.addition.adds_subject && added.addition.added_rig.is_some(), "{added:?}");
    let desired = catalog.project_desired(project.id).await.unwrap();
    assert_eq!(desired.revision, added.project.revision);
    let [member] = desired.sessions.as_slice() else { panic!("{desired:#?}") };
    assert_eq!(member.session_id, ha, "the session is held");
    let group = desired.groups.iter().find(|group| group.id == member.group_id).unwrap();
    assert_eq!(group.rig_id, world.redcat.id, "in a group on its own rig");
    let frames = catalog.session(ha).await.unwrap().assets.len();
    assert_eq!(desired.captures.len(), frames, "whole, with every capture");
    assert!(!world.listed(SessionFilter::NotInAnyProject).await.contains(&ha));

    let desired = catalog.project_desired(project.id).await.unwrap();
    let (groups, adds) =
        place(&world.catalog, &desired.groups, ha, world.redcat.id, preview.target_id, None).await;
    let error = catalog
        .add_session_to_project(
            &preview.session,
            project.id,
            desired.revision,
            preview.target_id,
            false,
            &groups,
            &adds,
        )
        .await
        .unwrap_err();
    assert!(error.to_string().contains("already in project"), "{error}");
    world.catalog.close().await.unwrap();
}

/// LIB-FR-17, LIB-FR-23, PRJ-FR-09: Add to Project adds only a session whose
/// calibration is settled; otherwise it names the kind to choose first and
/// writes nothing, not even the subject or rig.
#[tokio::test]
async fn add_to_project_from_a_row_refuses_unsettled_calibration_and_writes_nothing() {
    let world = world().await;
    let catalog = &world.catalog;
    let project = world.project("M 81", &[&world.m81], &[world.esprit.id]).await;
    let ha = world.id(RC_HA).await;
    admit_leaving(catalog, ha, Quality::Usable, &[InputKind::Flat]).await;
    let preview = catalog.preview_project_addition(ha, project.id).await.unwrap();
    let before = dump(&world.fx.db, &PROJECT_TABLES).await;

    let (groups, adds) =
        place(&world.catalog, &[], ha, world.redcat.id, preview.target_id, None).await;
    let other =
        place(&world.catalog, &[], world.id(RC_L).await, world.redcat.id, preview.target_id, None)
            .await
            .1;
    let error = catalog
        .add_session_to_project(
            &preview.session,
            project.id,
            1,
            preview.target_id,
            preview.adds_subject,
            &groups,
            &other,
        )
        .await
        .unwrap_err();
    assert_eq!(kind(&error), "invalid_input", "a row adds only its own session: {error}");

    let error = catalog
        .add_session_to_project(
            &preview.session,
            project.id,
            preview.project_revision,
            preview.target_id,
            preview.adds_subject,
            &groups,
            &adds,
        )
        .await
        .unwrap_err();

    assert_eq!(kind(&error), "invalid_input", "{error}");
    assert!(error.to_string().contains("choose its flat first"), "{error}");
    assert_eq!(dump(&world.fx.db, &PROJECT_TABLES).await, before, "nothing is written");
    assert!(world.listed(SessionFilter::NotInAnyProject).await.contains(&ha));
    world.catalog.close().await.unwrap();
}

/// LIB-FR-17, PRJ-FR-01, PRJ-FR-08: Create Project from a session row saves
/// the prefilled Project holding the session, at revision 1. Like Add to
/// Project it adds only a session whose calibration is settled: otherwise it
/// names the kind to choose first and saves no Project.
#[tokio::test]
async fn create_project_from_a_row_holds_the_session_only_when_settled() {
    let world = world().await;
    let catalog = &world.catalog;
    let ha = world.id(RC_HA).await;
    admit_leaving(catalog, ha, Quality::Usable, &[InputKind::Flat]).await;
    let prefill = catalog.project_prefill(ha).await.unwrap();
    let prefill_target = prefill.subjects[0].target_id;
    let session = expected_session(&world.session(RC_HA).await);
    let before = dump(&world.fx.db, &PROJECT_TABLES).await;
    let (groups, adds) =
        place(&world.catalog, &[], ha, world.redcat.id, prefill_target, None).await;

    let error = catalog
        .create_project_with_session(&prefill, prefill_target, &session, &groups, &adds)
        .await
        .unwrap_err();

    assert_eq!(kind(&error), "invalid_input", "{error}");
    assert!(error.to_string().contains("choose its flat first"), "{error}");
    assert_eq!(dump(&world.fx.db, &PROJECT_TABLES).await, before, "no Project is saved");
    assert!(created_rows(catalog).await.is_empty(), "a refused create records nothing");

    settle(catalog, ha, InputKind::Flat).await;
    let session = expected_session(&world.session(RC_HA).await);
    let project = catalog
        .create_project_with_session(&prefill, prefill_target, &session, &groups, &adds)
        .await
        .unwrap();

    assert_eq!(project.revision, 1, "created with the session in one revision");
    assert_eq!(project.name, "NGC 7000");
    let desired = catalog.project_desired(project.id).await.unwrap();
    let [member] = desired.sessions.as_slice() else { panic!("{desired:#?}") };
    assert_eq!(member.session_id, ha, "the session is held");
    let [group] = desired.groups.as_slice() else { panic!("{desired:#?}") };
    assert_eq!((group.id, group.rig_id), (member.group_id, world.redcat.id));
    assert!(!world.listed(SessionFilter::NotInAnyProject).await.contains(&ha));
    // FR-130: this create path writes the same `created` row as `create_project`.
    let created = created_rows(catalog).await;
    let [row] = created.as_slice() else { panic!("{created:#?}") };
    assert_eq!(row.action.as_deref(), Some("project_create"));
    assert_eq!(
        row.subject,
        Some(platevault_model::ActivitySubject {
            kind: "project".into(),
            id: Some(project.id),
            label: "NGC 7000".into()
        })
    );
    world.catalog.close().await.unwrap();
}

/// The Project `created` activity rows (Target and rig confirmations are
/// `created` rows too), for the create-from-a-row test.
async fn created_rows(catalog: &Catalog) -> Vec<platevault_model::ActivityOperation> {
    let rows = catalog.activity_operations(None, 0, 50).await.unwrap();
    rows.into_iter()
        .filter(|row| {
            row.kind == platevault_model::ActivityKind::Created
                && row.action.as_deref() == Some("project_create")
        })
        .collect()
}

/// `target` with a 30′×20′ ICRS footprint, which associates by pointing alone.
fn with_footprint(target: &TargetRecord) -> platevault_model::TargetCandidate {
    let mut candidate = target.candidate.clone();
    if let Some(coordinates) = candidate.coordinates.as_mut() {
        coordinates.frame = "icrs".into();
    }
    candidate.angular_size = Some(platevault_model::AngularSize {
        major_arcmin: 30.0,
        minor_arcmin: Some(20.0),
        pa_deg: None,
    });
    candidate
}

/// The `RC_OIII` session, Ready and settled, on M 81 by pointing alone.
async fn on_m81_by_pointing(world: &World) -> Uuid {
    let catalog = &world.catalog;
    catalog
        .save_target(&with_footprint(&world.m81), Some(world.m81.decision_revision))
        .await
        .unwrap();
    let oiii = world.id(RC_OIII).await;
    admit(catalog, oiii, Quality::Usable).await;
    let intake = catalog.session_admission(oiii).await.unwrap().intake;
    assert_eq!(intake.readiness(), SessionReadiness::Ready, "{intake:?}");
    oiii
}

/// Move the session's Target from M 81 to NGC 7000 by footprint edits alone:
/// NGC 7000 gains a footprint that holds the pointing and M 81 moves off it.
/// The session stays Ready and its revisions do not change.
async fn move_to_ngc7000(world: &World, oiii: Uuid) {
    let catalog = &world.catalog;
    let before = expected_session(&world.session(RC_OIII).await);
    let ngc = &world.ngc7000;
    catalog.save_target(&with_footprint(ngc), Some(ngc.decision_revision)).await.unwrap();
    let m81 = catalog.target(world.m81.candidate.id).await.unwrap();
    let mut moved = with_footprint(&m81);
    if let Some(coordinates) = moved.coordinates.as_mut() {
        coordinates.ra_deg = 148.9;
        coordinates.dec_deg = 69.07;
    }
    catalog.save_target(&moved, Some(m81.decision_revision)).await.unwrap();
    let intake = catalog.session_admission(oiii).await.unwrap().intake;
    assert_eq!(intake.readiness(), SessionReadiness::Ready, "still Ready, on NGC 7000");
    let now = expected_session(&world.session(RC_OIII).await);
    assert_eq!(
        (now.grouping_revision, now.decision_revision),
        (before.grouping_revision, before.decision_revision),
        "no session change"
    );
}

/// The refusal a write gives when the session now resolves to NGC 7000.
fn assert_stale(world: &World, error: &LibraryError, oiii: Uuid) {
    assert_eq!(kind(error), "conflict", "{error}");
    assert!(
        matches!(error, LibraryError::StalePrefill { session_id, current: Some(now) }
            if *session_id == oiii && *now == world.ngc7000.candidate.id),
        "{error:?}"
    );
}

/// D-W124, review probe: Create Project re-reads the session's current Target
/// in its write. A Ready, settled session prefilled as M 81 by pointing alone
/// moves to NGC 7000 by footprint edits. Admission still passes (NGC 7000 is
/// the one match) and `ExpectedSession` is unchanged, but the original
/// prefill is refused as stale and no Project is saved.
#[tokio::test]
async fn create_project_refuses_a_prefill_the_current_target_no_longer_matches() {
    let world = world().await;
    let catalog = &world.catalog;
    let oiii = on_m81_by_pointing(&world).await;
    let prefill = catalog.project_prefill(oiii).await.unwrap();
    let prefill_target = prefill.subjects[0].target_id;
    assert_eq!(prefill_target, world.m81.candidate.id);
    let session = expected_session(&world.session(RC_OIII).await);
    let (groups, adds) =
        place(&world.catalog, &[], oiii, world.redcat.id, prefill_target, None).await;

    move_to_ngc7000(&world, oiii).await;
    let before = dump(&world.fx.db, &PROJECT_TABLES).await;
    let error = catalog
        .create_project_with_session(&prefill, prefill_target, &session, &groups, &adds)
        .await
        .unwrap_err();

    assert_stale(&world, &error, oiii);
    assert_eq!(dump(&world.fx.db, &PROJECT_TABLES).await, before, "no Project is saved");
    world.catalog.close().await.unwrap();
}

/// D-W124, review-6 probe 2: Create Project carries the prefill's Target apart
/// from the editable subjects. An M 81 prefill edited to add NGC 7000 as a
/// second subject is still refused once the session moves to NGC 7000: the
/// Target the prefill resolved changed, though a submitted subject matches.
#[tokio::test]
async fn create_project_refuses_an_edited_prefill_whose_resolved_target_changed() {
    let world = world().await;
    let catalog = &world.catalog;
    let oiii = on_m81_by_pointing(&world).await;
    let mut prefill = catalog.project_prefill(oiii).await.unwrap();
    let prefill_target = prefill.subjects[0].target_id;
    assert_eq!(prefill_target, world.m81.candidate.id);
    prefill.subjects.push(SubjectInput { target_id: world.ngc7000.candidate.id, name: None });
    let session = expected_session(&world.session(RC_OIII).await);
    let (groups, adds) =
        place(&world.catalog, &[], oiii, world.redcat.id, prefill_target, None).await;

    move_to_ngc7000(&world, oiii).await;
    let before = dump(&world.fx.db, &PROJECT_TABLES).await;
    let error = catalog
        .create_project_with_session(&prefill, prefill_target, &session, &groups, &adds)
        .await
        .unwrap_err();

    assert_stale(&world, &error, oiii);
    assert_eq!(dump(&world.fx.db, &PROJECT_TABLES).await, before, "no Project is saved");
    world.catalog.close().await.unwrap();
}

/// D-W124, review-6 probe 1: Add to Project commits only on the Target the
/// preview resolved. The Project already holds M 81 and the preview adds no
/// subject; after footprint edits move the session to NGC 7000, the previewed
/// add is refused as stale and NGC 7000 is not added as a subject.
#[tokio::test]
async fn add_to_project_refuses_a_preview_whose_target_changed() {
    let world = world().await;
    let catalog = &world.catalog;
    let project = world.project("M 81", &[&world.m81], &[world.esprit.id]).await;
    let oiii = on_m81_by_pointing(&world).await;
    let preview = catalog.preview_project_addition(oiii, project.id).await.unwrap();
    assert_eq!(preview.target_id, world.m81.candidate.id);
    assert!(!preview.adds_subject, "M 81 is already a subject");
    let (groups, adds) =
        place(&world.catalog, &[], oiii, world.redcat.id, preview.target_id, None).await;

    move_to_ngc7000(&world, oiii).await;
    let before = dump(&world.fx.db, &PROJECT_TABLES).await;
    let error = catalog
        .add_session_to_project(
            &preview.session,
            project.id,
            preview.project_revision,
            preview.target_id,
            preview.adds_subject,
            &groups,
            &adds,
        )
        .await
        .unwrap_err();

    assert_stale(&world, &error, oiii);
    assert_eq!(dump(&world.fx.db, &PROJECT_TABLES).await, before, "nothing is written");
    world.catalog.close().await.unwrap();
}

/// D-W124, review-7 probe 1: Project → Sessions adds a suggestion only on the
/// Target it suggested. An M 81 Project suggests the session Ready; after
/// footprint edits move it to NGC 7000 a fresh read no longer suggests it, and
/// the original suggestion, its basis unchanged, is refused as stale: the
/// whole batch, and NGC 7000 is not added as a subject.
#[tokio::test]
async fn add_sessions_refuses_a_suggestion_whose_target_changed() {
    let world = world().await;
    let catalog = &world.catalog;
    let project = world.project("M 81", &[&world.m81], &[world.redcat.id]).await;
    let oiii = on_m81_by_pointing(&world).await;
    let suggestions = catalog.project_suggestions(project.id).await.unwrap();
    let suggestion = suggestions.iter().find(|s| s.session_id == oiii).expect("suggested");
    assert_eq!(suggestion.target_id, world.m81.candidate.id);
    assert!(suggestion.blockers.is_empty(), "{suggestion:?}");
    let desired = catalog.project_desired(project.id).await.unwrap();
    let (groups, adds) = place(
        &world.catalog,
        &desired.groups,
        oiii,
        world.redcat.id,
        suggestion.target_id,
        Some(suggestion.basis),
    )
    .await;

    move_to_ngc7000(&world, oiii).await;
    let fresh = catalog.project_suggestions(project.id).await.unwrap();
    assert!(fresh.iter().all(|s| s.session_id != oiii), "no longer suggested: {fresh:?}");
    let before = dump(&world.fx.db, &PROJECT_TABLES).await;
    let error = catalog
        .add_project_sessions(project.id, desired.revision, &groups, &adds)
        .await
        .unwrap_err();

    assert_stale(&world, &error, oiii);
    assert_eq!(dump(&world.fx.db, &PROJECT_TABLES).await, before, "nothing is written");
    world.catalog.close().await.unwrap();
}

/// The `RedCat` Ha, `Esprit` Ha and `RedCat` L sessions, Ready and settled,
/// picked for one add at the decision revision each had when the picker read
/// it: Ha and L share a group, the `Esprit` session gets its own.
async fn picked(
    world: &World,
) -> (Vec<persistence_library::NewGroup>, Vec<persistence_library::SessionAdd>) {
    let (ha, es_ha, l) = (world.id(RC_HA).await, world.id(ES_HA).await, world.id(RC_L).await);
    for session in [ha, es_ha, l] {
        admit(&world.catalog, session, Quality::Usable).await;
    }
    let ngc = world.ngc7000.candidate.id;
    let (mut groups, [ha_add]) = place(&world.catalog, &[], ha, world.redcat.id, ngc, None).await;
    let (mut esprit_groups, [es_add]) =
        place(&world.catalog, &[], es_ha, world.esprit.id, ngc, None).await;
    esprit_groups[0].name = platevault_model::GroupName::new("Rig 2").unwrap();
    groups.append(&mut esprit_groups);
    let (_, [mut l_add]) =
        place(&world.catalog, &[], l, world.redcat.id, world.m81.candidate.id, None).await;
    l_add.group_id = ha_add.group_id;
    let adds = vec![ha_add, es_add, l_add];
    (groups, adds)
}

/// PRJ-FR-08: every picked session still at the decision revision the picker
/// read joins, in one Project revision.
#[tokio::test]
async fn add_sessions_adds_every_picked_session_when_none_has_changed() {
    let world = world().await;
    let catalog = &world.catalog;
    let project = world.project("NGC 7000", &[&world.ngc7000], &[world.redcat.id]).await;
    let (groups, adds) = picked(&world).await;

    let desired = catalog.add_project_sessions(project.id, 1, &groups, &adds).await.unwrap();

    assert_eq!(desired.revision, 2, "all three in one revision");
    let held: BTreeSet<Uuid> = desired.sessions.iter().map(|m| m.session_id).collect();
    assert_eq!(held, adds.iter().map(|add| add.session_id).collect::<BTreeSet<_>>());
    world.catalog.close().await.unwrap();
}

/// PRJ-FR-08: a decision made after the preview (a Target confirmation here;
/// the Project revision, grouping revision and calibration basis stay as they
/// were) refuses the whole add with a conflict naming that session, and none
/// of the three joins.
#[tokio::test]
async fn add_sessions_refuses_all_when_one_decision_changed_since_the_preview() {
    let world = world().await;
    let catalog = &world.catalog;
    let project = world.project("NGC 7000", &[&world.ngc7000], &[world.redcat.id]).await;
    let (groups, adds) = picked(&world).await;
    let stale = adds[2].clone();
    let seen = stale.decision_revision;
    world.confirm(RC_L, Some(world.m81.candidate.id), None).await;
    let now = catalog.session(stale.session_id).await.unwrap().summary.session;
    assert_eq!(now.decision_revision, seen + 1, "the decision moved");
    let before = dump(&world.fx.db, &PROJECT_TABLES).await;

    let error = catalog.add_project_sessions(project.id, 1, &groups, &adds).await.unwrap_err();

    assert!(
        matches!(&error, LibraryError::Conflict { id, current, .. }
            if *id == stale.session_id && *current == now.decision_revision),
        "{error:?}"
    );
    assert_eq!(dump(&world.fx.db, &PROJECT_TABLES).await, before, "none of the three joins");
    assert_eq!(catalog.project(project.id).await.unwrap().revision, 1);
    world.catalog.close().await.unwrap();
}

/// PRJ-FR-08: the stale decision is the refusal even where a new group also
/// fails to insert (two groups with one name): every session is validated
/// before any group is written, so the typed Conflict is never masked.
#[tokio::test]
async fn add_sessions_names_the_stale_decision_before_any_group_is_written() {
    let world = world().await;
    let catalog = &world.catalog;
    let project = world.project("NGC 7000", &[&world.ngc7000], &[world.redcat.id]).await;
    let (mut groups, adds) = picked(&world).await;
    groups[1].name = groups[0].name.clone();
    let stale = adds[2].clone();
    world.confirm(RC_L, Some(world.m81.candidate.id), None).await;
    let before = dump(&world.fx.db, &PROJECT_TABLES).await;

    let error = catalog.add_project_sessions(project.id, 1, &groups, &adds).await.unwrap_err();

    assert!(
        matches!(&error, LibraryError::Conflict { id, .. } if *id == stale.session_id),
        "{error:?}"
    );
    assert_eq!(dump(&world.fx.db, &PROJECT_TABLES).await, before, "nothing is written");
    world.catalog.close().await.unwrap();
}

/// PRJ-FR-08, r4 probe 1: a picked session whose location went offline after
/// the preview refuses the whole add as unavailable; none of the three joins
/// and the Project revision stays.
#[tokio::test]
async fn add_sessions_refuses_all_when_a_picked_session_is_offline() {
    let world = world().await;
    let catalog = &world.catalog;
    let project = world.project("NGC 7000", &[&world.ngc7000], &[world.redcat.id]).await;
    let (groups, adds) = picked(&world).await;
    catalog
        .mark_location_unavailable(
            world.location.id,
            platevault_model::Availability::Offline,
            "unplugged",
        )
        .await
        .unwrap();
    for add in &adds {
        let summary = catalog.session(add.session_id).await.unwrap().summary;
        assert_eq!(summary.availability, platevault_model::Availability::Offline);
    }
    let before = dump(&world.fx.db, &PROJECT_TABLES).await;

    let error = catalog.add_project_sessions(project.id, 1, &groups, &adds).await.unwrap_err();

    assert!(matches!(&error, LibraryError::SourceUnavailable(_)), "{error:?}");
    assert_eq!(dump(&world.fx.db, &PROJECT_TABLES).await, before, "none of the three joins");
    assert_eq!(catalog.project(project.id).await.unwrap().revision, 1);
    world.catalog.close().await.unwrap();
}

/// PRJ-FR-08: a picked session that is gone by the write refuses the whole
/// add and none of the others joins.
#[tokio::test]
async fn add_sessions_refuses_all_when_a_picked_session_is_gone() {
    let world = world().await;
    let catalog = &world.catalog;
    let project = world.project("NGC 7000", &[&world.ngc7000], &[world.redcat.id]).await;
    let (groups, adds) = picked(&world).await;
    let before = dump(&world.fx.db, &PROJECT_TABLES).await;
    let mut conn = raw(&world.fx.db).await;
    sqlx::query("PRAGMA foreign_keys = OFF").execute(&mut conn).await.unwrap();
    let gone = sqlx::query("DELETE FROM sessions WHERE id = ?1")
        .bind(adds[1].session_id.to_string())
        .execute(&mut conn)
        .await
        .unwrap();
    assert_eq!(gone.rows_affected(), 1);
    conn.close().await.unwrap();

    let error = catalog.add_project_sessions(project.id, 1, &groups, &adds).await.unwrap_err();

    assert_eq!(kind(&error), "not_found", "{error:?}");
    assert_eq!(dump(&world.fx.db, &PROJECT_TABLES).await, before, "none of the three joins");
    world.catalog.close().await.unwrap();
}

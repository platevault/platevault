#[cfg(unix)]
#[path = "support/apply.rs"]
mod apply_support;
#[path = "support/membership.rs"]
mod membership_support;
#[path = "support/scan.rs"]
mod scan_support;
mod support;

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use persistence_library::{SessionFilter, SessionMember, SessionQuery};
use platevault_core::library::{InventoryProbe, Library};
use platevault_core::targets::TargetQuery;
use platevault_core::*;
use scan_support::{scan_to_end, ScanWatch, PATIENCE};
use uuid::Uuid;

/// Write `bytes` over a file in place, keeping its size and nanosecond mtime.
fn rewrite_same_stat(path: &Path, bytes: &[u8]) {
    assert_eq!(std::fs::metadata(path).unwrap().len(), bytes.len() as u64);
    let modified = std::fs::metadata(path).unwrap().modified().unwrap();
    let file = std::fs::OpenOptions::new().write(true).truncate(true).open(path).unwrap();
    std::io::Write::write_all(&mut &file, bytes).unwrap();
    file.set_modified(modified).unwrap();
    file.sync_all().unwrap();
}

fn usable_seconds(coverage: &TargetCoverage) -> f64 {
    coverage.contributions.iter().map(|contribution| contribution.usable_seconds).sum()
}

fn expected_of(asset: &Asset) -> ExpectedAsset {
    ExpectedAsset {
        asset_id: asset.id,
        decision_revision: asset.decision_revision,
        fingerprint: asset.fingerprint.clone(),
    }
}

fn summed(coverage: &TargetCoverage, pick: fn(&CoverageContribution) -> f64) -> f64 {
    coverage.contributions.iter().map(pick).sum()
}

fn m31_frame(start: &str) -> [(&'static str, String); 9] {
    [
        ("IMAGETYP", "'LIGHT'".into()),
        ("FILTER", "'Ha'".into()),
        ("EXPTIME", "300".into()),
        ("DATE-OBS", format!("'{start}'")),
        ("OBJECT", "'M31'".into()),
        ("RA", "10.684708".into()),
        ("DEC", "41.26875".into()),
        ("FOCALLEN", "1".into()),
        ("XPIXSZ", "3.76".into()),
    ]
}

fn write_frame(path: &Path, start: &str) {
    let fields = m31_frame(start);
    let fields: Vec<(&str, &str)> =
        fields.iter().map(|(key, value)| (*key, value.as_str())).collect();
    support::fits(path, &fields).unwrap();
}

fn target_of(
    detail: &persistence_library::SessionDetail,
) -> Option<(AssociationState, Option<Uuid>)> {
    detail
        .associations
        .iter()
        .find(|association| association.kind == AssociationKind::Target)
        .map(|association| (association.state.clone(), association.subject_id))
}

/// Two locations holding byte-identical copies of two frames, both indexed, with
/// the session confirmed as a user target.
async fn copied_library(temp: &tempfile::TempDir) -> (Arc<Library>, Vec<Location>, Uuid) {
    let library = Library::open(&temp.path().join("library.sqlite"), None).await.unwrap();
    keep_m31(&library).await;
    let mut locations = Vec::new();
    for name in ["T7", "NAS"] {
        let root = temp.path().join(name);
        std::fs::create_dir(&root).unwrap();
        write_frame(&root.join("light_1.fits"), "2026-09-18T22:00:00");
        write_frame(&root.join("light_2.fits"), "2026-09-18T22:05:00");
        let location = library
            .register_location(NativePath::from_path(&root), name.into(), LocationRole::Captures)
            .await
            .unwrap();
        assert_eq!(scan_to_end(&library, location.id).await.state, ScanState::Completed);
        locations.push(location);
    }
    let catalog = library.catalog();
    let session = catalog.list_sessions(&SessionQuery::default()).await.unwrap()[0].session.clone();
    let target = TargetCandidate {
        id: Uuid::new_v4(),
        designation: "NGC 7000".into(),
        aliases: Vec::new(),
        common_name: None,
        object_type: "nebula".into(),
        coordinates: None,
        provenance: Provenance::User,
        provider_id: None,
        angular_size: None,
        catalogues: Vec::new(),
    };
    let target = catalog.save_target(&target, None).await.unwrap().candidate.id;
    let expected = ExpectedSession {
        session_id: session.id,
        grouping_revision: session.grouping_revision,
        decision_revision: session.decision_revision,
    };
    catalog.associate_target(&[expected], target).await.unwrap();
    (library, locations, target)
}

async fn copy_named(library: &Library, location: &Location, name: &str) -> Asset {
    let assets = library.catalog().location_assets(location.id).await.unwrap();
    assets.into_iter().find(|asset| asset.relative_path.display() == name).unwrap()
}

/// Flip the last pixel byte of a copy in place, keeping its size and mtime.
fn replace_pixels_in_place(path: &Path) -> String {
    let mut bytes = std::fs::read(path).unwrap();
    *bytes.last_mut().unwrap() ^= 0xff;
    rewrite_same_stat(path, &bytes);
    support::digest(path)
}

fn conflicting_copies(coverage: &TargetCoverage) -> u64 {
    coverage.contributions.iter().map(|contribution| contribution.conflicting_copies).sum()
}

/// The capture of `name` in the location's session, with its copies' locations.
async fn capture_of(library: &Library, location: &Location, name: &str) -> (SessionMember, u64) {
    let copy = copy_named(library, location, name).await;
    let session =
        library.catalog().list_sessions(&SessionQuery::default()).await.unwrap()[0].clone();
    let detail = library.catalog().session(session.session.id).await.unwrap();
    let member =
        detail.members.into_iter().find(|member| member.copies.contains(&copy.id)).unwrap();
    (member, session.capture_count)
}

/// A light frame of one session; `frame` varies the header bytes, not the size.
fn write_light(path: &Path, frame: usize, start: Option<&str>) {
    let number = frame.to_string();
    let start = start.map(|start| format!("'{start}'"));
    let mut fields =
        vec![("IMAGETYP", "'LIGHT'"), ("FILTER", "'Ha'"), ("EXPTIME", "300"), ("FRAMENO", &number)];
    if let Some(start) = &start {
        fields.push(("DATE-OBS", start));
    }
    support::fits(path, &fields).unwrap();
}

/// Index `frames` lights into T7 and copy them to NAS (`differ` frames get other
/// pixels there), returning the library, both locations and every original digest.
async fn two_location_library(
    temp: &tempfile::TempDir,
    frames: usize,
    start: Option<&str>,
    differ: &[usize],
) -> (Arc<Library>, Vec<Location>, Vec<(std::path::PathBuf, String)>) {
    let library = Library::open(&temp.path().join("library.sqlite"), None).await.unwrap();
    keep_m31(&library).await;
    let mut locations = Vec::new();
    let mut originals = Vec::new();
    for name in ["T7", "NAS"] {
        let root = temp.path().join(name);
        std::fs::create_dir(&root).unwrap();
        for frame in 0..frames {
            let path = root.join(format!("light_{frame}.fits"));
            write_light(&path, frame, start);
            if name == "NAS" && differ.contains(&frame) {
                let mut bytes = std::fs::read(&path).unwrap();
                *bytes.last_mut().unwrap() ^= 0xff;
                std::fs::write(&path, &bytes).unwrap();
            }
            originals.push((path.clone(), support::digest(&path)));
        }
        let location = library
            .register_location(NativePath::from_path(&root), name.into(), LocationRole::Captures)
            .await
            .unwrap();
        assert_eq!(scan_to_end(&library, location.id).await.state, ScanState::Completed);
        locations.push(location);
    }
    (library, locations, originals)
}

async fn only_session(
    library: &Library,
) -> (persistence_library::SessionSummary, persistence_library::SessionDetail) {
    let sessions = library.catalog().list_sessions(&SessionQuery::default()).await.unwrap();
    assert_eq!(sessions.len(), 1, "one capture key across both locations");
    let detail = library.catalog().session(sessions[0].session.id).await.unwrap();
    (sessions[0].clone(), detail)
}

/// The review names the location, its root and availability, every copy, the
/// session holding them and the Project holding its copies, consults the
/// Project, Calibration and View references, and says that no file changes.
fn assert_names_every_reference(
    review: &RetireReview,
    location: &Location,
    assets: &[Uuid],
    session: Uuid,
    project: Uuid,
) {
    assert_eq!(
        (review.location_name.as_str(), &review.root, review.availability),
        ("Cold-1", &location.path, Availability::Offline)
    );
    let named: BTreeSet<Uuid> = review.assets.iter().map(|copy| copy.asset_id).collect();
    assert_eq!(named, assets.iter().copied().collect());
    let sessions: Vec<Uuid> = review.sessions.iter().map(|session| session.session_id).collect();
    assert_eq!(sessions, vec![session]);
    let referenced: Vec<(ReferenceKind, Uuid)> =
        review.references.iter().map(|reference| (reference.kind, reference.id)).collect();
    assert_eq!(referenced, [(ReferenceKind::Project, project)]);
    let held: BTreeSet<Uuid> = review.references[0].asset_ids.iter().copied().collect();
    assert_eq!(held, assets.iter().copied().collect(), "the Project's held copies");
    // Adopted masters and session pins (068) and installed Views (066) are
    // consulted too, so a location holding a pinned, master or View source copy
    // is never retired without naming it.
    assert_eq!(
        review.consulted,
        [ReferenceKind::Project, ReferenceKind::Calibration, ReferenceKind::View]
    );
    assert!(
        review.statement.contains("deletes, moves or modifies no file"),
        "{}",
        review.statement
    );
}

/// The reviewed offline `root` returns and a readable rescan makes it Available:
/// confirming `review` is refused, naming the location, and leaves it Active.
/// Offline again, a new review names the same copies, sessions and references.
async fn rereview_after_return(
    library: &Arc<Library>,
    review: &RetireReview,
    root: &Path,
) -> (Location, RetireReview) {
    let catalog = library.catalog();
    let id = review.location_id;
    let unplugged = root.with_file_name("Cold-1 unplugged");
    std::fs::rename(&unplugged, root).unwrap();
    assert_eq!(scan_to_end(library, id).await.state, ScanState::Completed);
    assert_eq!(catalog.location(id).await.unwrap().availability, Availability::Available);
    let changed = library.retire_location(review.id, id, review.expected_revision).await;
    let response = changed.unwrap_err().response(None, None);
    assert_eq!(
        (response.code.as_str(), response.identity, response.retry),
        ("conflict", Some(id), RetryAction::Review)
    );
    assert_eq!(catalog.location(id).await.unwrap().lifecycle, LocationLifecycle::Active);
    std::fs::rename(root, &unplugged).unwrap();
    assert_eq!(scan_to_end(library, id).await.state, ScanState::Failed);
    let location = catalog.location(id).await.unwrap();
    let again = library.review_retire_location(id).await.unwrap();
    assert_ne!(again.id, review.id);
    assert_eq!(
        (again.availability, &again.assets, &again.sessions, &again.references),
        (Availability::Offline, &review.assets, &review.sessions, &review.references)
    );
    (location, again)
}

/// Confirm `session` on `target` and a new saved rig: once reviewed it can
/// join a Project on that rig. Returns the rig.
async fn confirm_on_rig(
    catalog: &persistence_library::Catalog,
    session: Uuid,
    target: Uuid,
) -> Uuid {
    let rig = Equipment {
        id: Uuid::new_v4(),
        name: "Cold-1 rig".into(),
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
    let detail = catalog.session(session).await.unwrap();
    if target_of(&detail).map(|(state, _)| state) != Some(AssociationState::Confirmed) {
        let expected = expected_session_of(&detail.summary.session);
        catalog.associate_target(&[expected], target).await.unwrap();
    }
    let current = catalog.session(session).await.unwrap().summary.session;
    catalog.confirm_equipment(&[expected_session_of(&current)], rig.id).await.unwrap();
    rig.id
}

/// A real Project named `name` on `target` and `rig` that holds `session`
/// with its copies through the membership writer.
async fn project_holding(
    library: &Library,
    name: &str,
    (target, rig): (Uuid, Uuid),
    session: Uuid,
) -> Project {
    let input = ProjectInput {
        name: name.into(),
        notes: None,
        subjects: vec![SubjectInput { target_id: target, name: None }],
        rig_ids: vec![rig],
        goals: Vec::new(),
    };
    let project = library.catalog().create_project(&input).await.unwrap();
    membership_support::hold(library, project.id, session).await;
    library.catalog().project(project.id).await.unwrap()
}

/// J28 S13 after re-registration: Project `project` still holds exactly its
/// `originals`, each unresolved; the copies the second scan made in `again`
/// resolve none of them and join none.
async fn assert_held_after_reregistration(
    library: &Library,
    project: Uuid,
    originals: &[Uuid],
    again: Uuid,
    sessions: &[Uuid],
) {
    let inputs = library.project_inputs(project).await.unwrap();
    let after: BTreeSet<(Uuid, HeldFrameState)> =
        inputs.held_frames.iter().map(|frame| (frame.asset_id, frame.state)).collect();
    let unresolved: BTreeSet<(Uuid, HeldFrameState)> =
        originals.iter().map(|asset| (*asset, HeldFrameState::Unresolved)).collect();
    assert_eq!(after, unresolved, "{inputs:?}");
    let mut new_copies = BTreeSet::new();
    for session in sessions {
        let detail = library.catalog().session(*session).await.unwrap();
        new_copies
            .extend(detail.assets.iter().filter(|a| a.location_id == again).map(|asset| asset.id));
    }
    assert_eq!(new_copies.len(), 2, "the second scan made new copies");
    assert!(new_copies.iter().all(|id| !originals.contains(id)), "{new_copies:?}");
}

fn expected_session_of(session: &Session) -> ExpectedSession {
    ExpectedSession {
        session_id: session.id,
        grouping_revision: session.grouping_revision,
        decision_revision: session.decision_revision,
    }
}

/// Decide the first frame Usable, correct the second's OBJECT (outside capture
/// identity, so no regroup) and confirm `target` and new equipment for the
/// session. Returns the equipment id.
async fn decide_and_confirm(
    library: &Library,
    detail: &persistence_library::SessionDetail,
    target: Uuid,
) -> Uuid {
    let catalog = library.catalog();
    catalog
        .set_quality(&[expected_of(&detail.assets[0])], Quality::Usable, InventoryProbe::default())
        .await
        .unwrap();
    let corrected = expected_of(&catalog.asset(detail.assets[1].id).await.unwrap());
    let corrections = [CorrectionInput {
        asset_id: corrected.asset_id,
        field: "object".into(),
        value: serde_json::json!("M 31"),
    }];
    let preview =
        library.preview_correction(std::slice::from_ref(&corrected), &corrections).await.unwrap();
    let confirmed = library.confirm_correction(preview.id, &[corrected]).await.unwrap();
    assert!(confirmed.outcome.lineage.is_none(), "no regroup");
    let id = detail.summary.session.id;
    let session = catalog.session(id).await.unwrap().summary.session;
    catalog.associate_target(&[expected_session_of(&session)], target).await.unwrap();
    let equipment = Equipment {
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
    let equipment = catalog.save_equipment(&equipment, None).await.unwrap();
    let session = catalog.session(id).await.unwrap().summary.session;
    catalog.confirm_equipment(&[expected_session_of(&session)], equipment.id).await.unwrap();
    equipment.id
}

/// Keeps M 31 as a library Target, as a user who chose it once has: only the
/// library's Targets associate from pointing, never the bundled seed (J28 S13).
async fn keep_m31(library: &Library) {
    let query = TargetQuery { text: Some("M31".into()), cone: None, limit: 1 };
    let m31 = library.search_targets(&query).await.unwrap().remove(0).candidate;
    library.catalog().record_seed_target(&m31).await.unwrap();
}

/// Light frames pointed at `ra`/`dec` with no `OBJECT`; `optics` adds a focal
/// length and pixel size, without which the camera field is unknown.
fn pointed_fields(
    ra: &'static str,
    dec: &'static str,
    optics: bool,
) -> Vec<(&'static str, &'static str)> {
    let mut fields = vec![
        ("IMAGETYP", "'LIGHT'"),
        ("FILTER", "'Ha'"),
        ("EXPTIME", "300"),
        ("DATE-OBS", "'2026-09-18T22:00:00Z'"),
        ("RA", ra),
        ("DEC", dec),
    ];
    if optics {
        fields.extend([("FOCALLEN", "1"), ("XPIXSZ", "3.76")]);
    }
    fields
}

/// The stored Target association of the one session a scan of `fields` forms,
/// after `prepare` filled the library and the library was reopened, so every
/// saved Target is read back from the catalog.
async fn scanned_target_state<F, Fut>(
    fields: &[(&str, &str)],
    prepare: F,
) -> (AssociationState, Option<Uuid>)
where
    F: FnOnce(Arc<Library>) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("captures");
    std::fs::create_dir(&root).unwrap();
    support::fits(&root.join("light.fits"), fields).unwrap();
    let database = temp.path().join("library.sqlite");
    prepare(Library::open(&database, None).await.unwrap()).await;
    let library = Library::open(&database, None).await.unwrap();
    let location = library
        .register_location(NativePath::from_path(&root), "Captured".into(), LocationRole::Captures)
        .await
        .unwrap();
    assert_eq!(scan_to_end(&library, location.id).await.state, ScanState::Completed);
    let sessions = library.catalog().list_sessions(&SessionQuery::default()).await.unwrap();
    assert_eq!(sessions.len(), 1);
    let detail = library.catalog().session(sessions[0].session.id).await.unwrap();
    detail
        .associations
        .iter()
        .find(|association| association.kind == AssociationKind::Target)
        .map(|association| (association.state.clone(), association.subject_id))
        .unwrap()
}

fn user_target_at(designation: &str, ra_deg: f64, dec_deg: f64) -> TargetCandidate {
    platevault_core::targets::user_target(&platevault_core::targets::UserTargetInput {
        designation: designation.into(),
        aliases: Vec::new(),
        common_name: None,
        object_type: platevault_core::targets::ObjectType::EmissionNebula,
        coordinates: Some(SkyCoordinates { ra_deg, dec_deg, frame: "icrs".into() }),
    })
    .unwrap()
}

const fn extent(major_arcmin: f64, minor_arcmin: f64) -> AngularSize {
    AngularSize { major_arcmin, minor_arcmin: Some(minor_arcmin), pa_deg: None }
}

/// Two lights at M 32's centre in one session, scanned with M 31 kept when
/// `keep_m31` is set; the library, the session and the temp dir holding them.
async fn scanned_at_m32(keep: bool) -> (tempfile::TempDir, Arc<Library>, Uuid) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("captures");
    std::fs::create_dir(&root).unwrap();
    for (name, date) in
        [("light_1.fits", "'2026-09-18T22:00:00Z'"), ("light_2.fits", "'2026-09-18T22:05:00Z'")]
    {
        let mut fields = pointed_fields("10.67427", "40.86517", true);
        fields.retain(|(key, _)| *key != "DATE-OBS");
        fields.push(("DATE-OBS", date));
        support::fits(&root.join(name), &fields).unwrap();
    }
    let library = Library::open(&temp.path().join("library.sqlite"), None).await.unwrap();
    if keep {
        keep_m31(&library).await;
    }
    let location = library
        .register_location(NativePath::from_path(&root), "Captured".into(), LocationRole::Captures)
        .await
        .unwrap();
    assert_eq!(scan_to_end(&library, location.id).await.state, ScanState::Completed);
    let sessions = library.catalog().list_sessions(&SessionQuery::default()).await.unwrap();
    assert_eq!(sessions.len(), 1, "both lights form one session");
    let session = sessions[0].session.id;
    (temp, library, session)
}

async fn seed_target(library: &Library, text: &str) -> TargetCandidate {
    let query = TargetQuery { text: Some(text.into()), cone: None, limit: 1 };
    library.search_targets(&query).await.unwrap().remove(0).candidate
}

fn stored_target(detail: &persistence_library::SessionDetail) -> (AssociationState, Option<Uuid>) {
    detail
        .associations
        .iter()
        .find(|association| association.kind == AssociationKind::Target)
        .map(|association| (association.state.clone(), association.subject_id))
        .unwrap()
}

#[path = "library/part_01.rs"]
mod part_01;

#[path = "library/part_02.rs"]
mod part_02;

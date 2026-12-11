// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Session calibration on the composed library (spec 064 LIB-FR-17,
//! LIB-FR-23 to LIB-FR-26; 068 CAL-FR-02, CAL-FR-05, CAL-FR-08, CAL-FR-16/17,
//! CAL-FR-19 to CAL-FR-22; D-W101 to D-W106, D-W113): real files, the real
//! calibration rules and the real disk probe. Ingestion records a light
//! session's calibration with matching pending; matching after the commit
//! pins what passes every check, suggests the rest and hashes what it binds;
//! a rig confirmation and calibration arriving later match again, filling
//! only kinds still waiting; a restart finishes what was left pending; the
//! user confirms, says No or reassigns against the generation they saw; a
//! changed pinned file keeps its pin and waits in Needs calibration.

#[path = "support/apply.rs"]
mod apply_support;
mod support;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use persistence_library::{InputQuery, SessionQuery, SourceProbe};
use platevault_core::grouping::Intake;
use platevault_core::library::{InventoryProbe, Library};
use platevault_core::*;
use time::macros::date;
use uuid::Uuid;

const LIGHTS: [&str; 2] = ["2026-10-01/Ha_001.fits", "2026-10-01/Ha_002.fits"];
const FLATS: [&str; 2] = ["flats/2026-10-01/Flat_Ha_001.fits", "flats/2026-10-01/Flat_Ha_002.fits"];
const DARKS: [&str; 2] =
    ["darks/2026-09-20/Dark_300s_001.fits", "darks/2026-09-20/Dark_300s_002.fits"];
const CLOSER_DARKS: [&str; 2] =
    ["darks/2026-09-30/Dark_300s_001.fits", "darks/2026-09-30/Dark_300s_002.fits"];
const FARTHER_DARKS: [&str; 2] =
    ["darks/2026-08-01/Dark_300s_001.fits", "darks/2026-08-01/Dark_300s_002.fits"];
const TIED_DARKS: [&str; 2] =
    ["darks/2026-10-12/Dark_300s_001.fits", "darks/2026-10-12/Dark_300s_002.fits"];
const GROWN_DARK: &str = "darks/2026-09-20/Dark_300s_003.fits";
const EARLIER_FLAT: &str = "flats/2026-09-30/Flat_Ha_001.fits";
const GROWN_FLAT: &str = "flats/2026-10-01/Flat_Ha_003.fits";
const BIAS: [&str; 2] = ["bias/2026-09-20/Bias_001.fits", "bias/2026-09-20/Bias_002.fits"];

/// ASI2600MM, gain 100, offset 50, 6248 x 4176, binning 1, -10 C, on the
/// `RedCat` 51 at 250 mm and ROTATANG 10°, on the night of `night`.
fn meta(image_type: &str, filter: Option<&str>, exposure: f64, night: &str) -> CaptureMetadata {
    CaptureMetadata {
        image_type: Some(image_type.into()),
        filter: filter.map(str::to_owned),
        exposure_seconds: Some(exposure),
        camera: Some("ASI2600MM".into()),
        gain: Some(100.0),
        offset: Some(50),
        width: Some(6248),
        height: Some(4176),
        binning_x: Some(1),
        binning_y: Some(1),
        set_temperature_c: Some(-10.0),
        telescope: Some("RedCat 51".into()),
        focal_length_mm: Some(250.0),
        mechanical_rotation_deg: Some(10.0),
        date_local: Some(format!("{night}T22:00:00")),
        ..CaptureMetadata::default()
    }
}

fn lights() -> Vec<(String, CaptureMetadata)> {
    LIGHTS
        .iter()
        .map(|path| ((*path).into(), meta("LIGHT", Some("Ha"), 300.0, "2026-10-01")))
        .collect()
}

fn frames(
    paths: &[&str],
    image_type: &str,
    filter: Option<&str>,
    exposure: f64,
    night: &str,
) -> Vec<(String, CaptureMetadata)> {
    paths.iter().map(|path| ((*path).into(), meta(image_type, filter, exposure, night))).collect()
}

fn calibration() -> Vec<(String, CaptureMetadata)> {
    let mut all = frames(&FLATS, "FLAT", Some("Ha"), 2.0, "2026-10-01");
    all.extend(frames(&DARKS, "DARK", None, 300.0, "2026-09-20"));
    all.extend(frames(&BIAS, "BIAS", None, 0.001, "2026-09-20"));
    all
}

/// A `capture-v1`-shaped grouping by frame type, night, filter, exposure and
/// camera, so each night of the same settings is its own session.
fn group_by_night(assets: &[Asset]) -> GroupingResult {
    let mut sessions: std::collections::BTreeMap<String, Vec<Uuid>> =
        std::collections::BTreeMap::new();
    for asset in assets {
        let m = &asset.effective;
        let night = m.date_local.as_deref().map(|date| date.get(..10).unwrap_or(date).to_owned());
        let key = format!(
            "capture-v1|type={}|night={}@date-loc-noon|filter={}|exposure_s={}|camera={}",
            m.image_type.as_deref().unwrap_or("?").to_lowercase(),
            night.unwrap_or_default(),
            m.filter.as_deref().unwrap_or("?"),
            m.exposure_seconds.map(|v| v.to_string()).unwrap_or_default(),
            m.camera.as_deref().unwrap_or("?"),
        );
        sessions.entry(key).or_default().push(asset.id);
    }
    GroupingResult {
        sessions: sessions
            .into_iter()
            .map(|(key, mut asset_ids)| {
                asset_ids.sort_unstable();
                SessionCandidate {
                    key: CaptureKey(key),
                    asset_ids,
                    provisional: Vec::new(),
                    date_basis: Some("date-loc-noon".into()),
                    framing: None,
                }
            })
            .collect(),
    }
}

/// Scan the whole location once with the files as they are on disk. The
/// catalog's scan writes, the library's matching does not run: it is the
/// state a commit leaves before matching.
async fn index<G: persistence_library::Grouping>(
    library: &Library,
    location: &Location,
    root: &Path,
    frames: &[(String, CaptureMetadata)],
    grouping: G,
) {
    let catalog = library.catalog();
    let mut files = Vec::new();
    for (relative, metadata) in frames {
        files.push(ScanFile {
            relative_path: NativePath::from_path(Path::new(relative)),
            fingerprint: InventoryProbe::default().fingerprint(&root.join(relative)).unwrap(),
            format: ImageFormat::Fits,
            metadata: metadata.clone(),
        });
    }
    let operation = catalog.begin_scan(location.id, None).await.unwrap();
    let identity = InventoryProbe::default().root_identity(location).unwrap();
    let count = files.len() as u64;
    let progress =
        ScanProgress { discovered: count, metadata_read: count, ..ScanProgress::default() };
    let batch = ScanBatch { files: files.clone(), issues: Vec::new(), progress: progress.clone() };
    catalog.apply_scan_batch(operation.id, &identity, &batch, grouping).await.unwrap();
    let observation = ScanObservation {
        location_id: location.id,
        root_identity: identity,
        incomplete_scopes: Vec::new(),
        files,
        issues: Vec::new(),
        complete_scopes: vec![NativePath::from_path(Path::new(""))],
        progress,
        state: ScanState::Partial,
    };
    catalog
        .finish_scan(
            operation.id,
            &observation,
            |location| InventoryProbe::default().root_identity(location),
            group_by_night,
        )
        .await
        .unwrap();
}

fn rig() -> Equipment {
    Equipment {
        id: Uuid::new_v4(),
        name: "RedCat 51".into(),
        camera: Some("ASI2600MM".into()),
        telescope: Some("RedCat 51".into()),
        focal_length_mm: Some(250.0),
        pixel_size_um: Some(3.76),
        sensor_width_px: Some(6248),
        sensor_height_px: Some(4176),
        color_kind: None,
        decision_revision: 0,
        state: AssociationState::Confirmed,
        provenance: Provenance::User,
    }
}

fn expected_session(session: &Session) -> ExpectedSession {
    ExpectedSession {
        session_id: session.id,
        grouping_revision: session.grouping_revision,
        decision_revision: session.decision_revision,
    }
}

struct World {
    _temp: tempfile::TempDir,
    db: PathBuf,
    library: Arc<Library>,
    captures: (Location, PathBuf),
    calibration: (Location, PathBuf),
    rig: Equipment,
}

/// One ASI2600MM camera, the `RedCat` rig with a version from 1 Jan 2026 that
/// has a rotator, and empty Captures and Calibration locations.
async fn world(no_darks: bool) -> World {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("library.sqlite");
    let library = Library::open(&db, None).await.unwrap();
    let mut locations = Vec::new();
    for (name, role) in [
        ("Astro-T7/Captures", LocationRole::Captures),
        ("Astro-T7/Calibration", LocationRole::Calibration),
    ] {
        let root = temp.path().join(name);
        std::fs::create_dir_all(&root).unwrap();
        let root = std::fs::canonicalize(root).unwrap();
        let location = library
            .register_location(NativePath::from_path(&root), name.into(), role)
            .await
            .unwrap();
        locations.push((location, root));
    }
    let catalog = library.catalog();
    let camera = Camera {
        id: Uuid::new_v4(),
        model: "ASI2600MM".into(),
        alias: None,
        no_darks,
        no_bias: false,
        revision: 0,
    };
    let camera = catalog.save_cameras(&[camera]).await.unwrap().remove(0);
    let rig = catalog.save_equipment(&rig(), None).await.unwrap();
    catalog
        .add_rig_version(&RigVersion {
            id: Uuid::new_v4(),
            rig_id: rig.id,
            valid_from: date!(2026 - 01 - 01),
            optics: OpticsSignature::new(Some(camera.id), None, Some(250.0), None).unwrap(),
            rotator: RotatorPresence::Present,
        })
        .await
        .unwrap();
    let calibration = locations.pop().unwrap();
    let captures = locations.pop().unwrap();
    World { _temp: temp, db, library, captures, calibration, rig }
}

impl World {
    fn catalog(&self) -> &persistence_library::Catalog {
        self.library.catalog()
    }

    /// Write each file with bytes unique to its path, then index them.
    async fn ingest(&self, calibration: bool, frames: &[(String, CaptureMetadata)]) {
        self.ingest_with(calibration, frames, group_by_night).await;
    }

    /// [`Self::ingest`] grouped by `grouping`.
    async fn ingest_with<G: persistence_library::Grouping>(
        &self,
        calibration: bool,
        frames: &[(String, CaptureMetadata)],
        grouping: G,
    ) {
        let (location, root) = if calibration { &self.calibration } else { &self.captures };
        for (relative, _) in frames {
            let path = root.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, format!("{relative}{}", " ".repeat(64))).unwrap();
        }
        index(&self.library, location, root, frames, grouping).await;
    }

    async fn asset(&self, calibration: bool, path: &str) -> Asset {
        let location = if calibration { &self.calibration.0 } else { &self.captures.0 };
        self.catalog()
            .location_assets(location.id)
            .await
            .unwrap()
            .into_iter()
            .find(|asset| asset.relative_path.display() == path)
            .unwrap()
    }

    async fn light(&self) -> Session {
        let asset = self.asset(false, LIGHTS[0]).await.id;
        let summaries = self.catalog().list_sessions(&SessionQuery::default()).await.unwrap();
        summaries.into_iter().map(|s| s.session).find(|s| s.asset_ids.contains(&asset)).unwrap()
    }

    /// The raw set holding the calibration frame at `path`.
    async fn raw_set(&self, path: &str) -> InputRef {
        let asset = self.asset(true, path).await.id;
        let inputs = self.library.calibration_inputs(&InputQuery::default()).await.unwrap();
        let raw = inputs.iter().find(|input| input.member_assets.contains(&asset)).unwrap();
        raw.input.input().unwrap()
    }

    async fn status(&self) -> SessionCalibrationStatus {
        self.catalog().session_calibration(self.light().await.id).await.unwrap()
    }

    async fn confirm_rig(&self) {
        let session = self.light().await;
        self.catalog().confirm_equipment(&[expected_session(&session)], self.rig.id).await.unwrap();
    }
}

fn pinned(state: &PinState) -> Option<(InputRef, PinOrigin)> {
    match state {
        PinState::Pinned { target, origin } => Some((target.input, *origin)),
        _ => None,
    }
}

fn suggested(state: &PinState) -> Option<InputRef> {
    match state {
        PinState::Suggested { target } => Some(target.input),
        _ => None,
    }
}

#[tokio::test]
async fn ingestion_records_light_calibration_and_matching_pins_it_once_the_rig_is_known() {
    let world = world(false).await;
    world.ingest(true, &calibration()).await;
    world.ingest(false, &lights()).await;
    let before = world.status().await;
    assert!(before.calibration.matching_pending, "recorded in the ingestion transaction");
    assert!(before.calibration.generation > 0);
    assert_eq!(
        before.calibration.unsettled_kinds(),
        [InputKind::Bias, InputKind::Dark, InputKind::Flat]
    );
    let dark = world.raw_set(DARKS[0]).await;
    let raw_dark = world.catalog().session_calibration(dark.id()).await.unwrap();
    assert_eq!(raw_dark.calibration.generation, 0, "a calibration session has no record");

    let light = world.light().await.id;
    assert_eq!(world.library.match_pending_calibration().await.unwrap(), [light]);
    let matched = world.status().await;
    assert!(!matched.calibration.matching_pending);
    assert_eq!(pinned(&matched.calibration.dark), Some((dark, PinOrigin::Automatic)));
    assert_eq!(
        pinned(&matched.calibration.bias),
        Some((world.raw_set(BIAS[0]).await, PinOrigin::Automatic)),
        "a bias needs no exposure (CAL-AC-30)"
    );
    let flats = world.raw_set(FLATS[0]).await;
    assert_eq!(
        suggested(&matched.calibration.flat),
        Some(flats),
        "the lights' rig is not confirmed"
    );
    let frame = world.asset(true, DARKS[0]).await;
    assert_eq!(
        frame.fingerprint.content_sha256.as_deref(),
        Some(support::digest(&world.calibration.1.join(DARKS[0])).as_str()),
        "matching hashed and recorded what it pinned"
    );

    world.confirm_rig().await;
    assert!(world.status().await.calibration.matching_pending, "a rig confirmation matches again");
    world.library.match_pending_calibration().await.unwrap();
    let confirmed = world.status().await;
    assert_eq!(pinned(&confirmed.calibration.flat), Some((flats, PinOrigin::Automatic)));
    assert_eq!(confirmed.calibration.dark, matched.calibration.dark, "a pin is never replaced");
    assert_eq!(confirmed.needs, []);

    assert_eq!(world.library.match_pending_calibration().await.unwrap(), Vec::<Uuid>::new());
    assert_eq!(world.status().await.calibration.generation, confirmed.calibration.generation);
}

#[tokio::test]
async fn calibration_imported_later_fills_only_kinds_still_waiting() {
    let world = world(false).await;
    world.ingest(false, &lights()).await;
    world.confirm_rig().await;
    world.library.match_pending_calibration().await.unwrap();
    let waiting = world.status().await;
    assert_eq!(waiting.calibration.unsettled_kinds().len(), 3, "nothing to match yet");
    let light = world.light().await.id;
    world
        .catalog()
        .decline_calibration(&[(light, waiting.calibration.generation)], InputKind::Bias)
        .await
        .unwrap();

    world.ingest(true, &calibration()).await;
    assert!(world.status().await.calibration.matching_pending, "calibration arrived");
    world.library.match_pending_calibration().await.unwrap();
    let filled = world.status().await;
    assert_eq!(
        filled.calibration.bias,
        PinState::Declined { origin: DeclineOrigin::User },
        "a No is never replaced"
    );
    let dark = world.raw_set(DARKS[0]).await;
    assert_eq!(pinned(&filled.calibration.dark), Some((dark, PinOrigin::Automatic)));
    assert!(pinned(&filled.calibration.flat).is_some());

    let mut closer = calibration();
    closer.extend(frames(&CLOSER_DARKS, "DARK", None, 300.0, "2026-09-30"));
    world.ingest(true, &closer).await;
    world.library.match_pending_calibration().await.unwrap();
    assert_eq!(
        world.status().await.calibration.dark,
        filled.calibration.dark,
        "closer darks arriving later never replace the pin"
    );
}

/// CAL-FR-05: a No over many sessions is one transaction. A session it can't
/// take names itself as the refusal's identity, and no session takes the No.
#[tokio::test]
async fn a_no_over_many_sessions_names_the_session_it_refuses_and_declines_none() {
    let world = world(false).await;
    world.ingest(false, &lights()).await;
    world.confirm_rig().await;
    world.library.match_pending_calibration().await.unwrap();
    let before = world.status().await.calibration;
    let light = world.light().await.id;
    let unknown = Uuid::new_v4();
    let refused = world
        .catalog()
        .decline_calibration(&[(light, before.generation), (unknown, 1)], InputKind::Bias)
        .await
        .unwrap_err();
    let response = refused.response(None, None);
    assert_eq!(
        (response.code, response.identity),
        (LibraryErrorCode::NotFound, Some(unknown)),
        "{refused}"
    );
    assert_eq!(world.status().await.calibration, before, "the known session took no No");
}

#[tokio::test]
async fn opening_the_library_matches_what_a_crash_left_pending() {
    let world = world(false).await;
    world.ingest(true, &calibration()).await;
    world.ingest(false, &lights()).await;
    assert!(world.status().await.calibration.matching_pending);
    let light = world.light().await.id;
    let World { _temp, db, library, .. } = world;
    drop(library);
    let reopened = Library::open(&db, None).await.unwrap();
    let status = reopened.catalog().session_calibration(light).await.unwrap();
    assert!(!status.calibration.matching_pending, "matched on restart");
    assert!(pinned(&status.calibration.dark).is_some());
    let generation = status.calibration.generation;
    drop(reopened);
    let again = Library::open(&db, None).await.unwrap();
    let status = again.catalog().session_calibration(light).await.unwrap();
    assert_eq!(status.calibration.generation, generation, "a second start changes nothing");
}

#[tokio::test]
async fn a_cameras_dont_use_darks_settles_new_sessions_as_no_darks() {
    let world = world(true).await;
    world.ingest(false, &lights()).await;
    world.confirm_rig().await;
    let status = world.status().await;
    assert_eq!(
        status.calibration.dark,
        PinState::Declined { origin: DeclineOrigin::CameraDefault },
        "settled in the confirmation, with no warning"
    );
    assert_eq!(status.calibration.bias, PinState::Unresolved);
    world.ingest(true, &calibration()).await;
    world.library.match_pending_calibration().await.unwrap();
    let matched = world.status().await;
    assert_eq!(matched.calibration.dark, status.calibration.dark, "no dark is matched over it");
    assert!(pinned(&matched.calibration.bias).is_some());
}

#[tokio::test]
async fn a_camera_default_never_replaces_a_pin_or_a_users_choice() {
    let world = world(true).await;
    world.ingest(true, &calibration()).await;
    world.ingest(false, &lights()).await;
    world.library.match_pending_calibration().await.unwrap();
    let matched = world.status().await.calibration;
    let dark = world.raw_set(DARKS[0]).await;
    assert_eq!(pinned(&matched.dark), Some((dark, PinOrigin::Automatic)), "pinned before the rig");
    let light = world.light().await.id;
    let bias = world
        .catalog()
        .decline_calibration(&[(light, matched.generation)], InputKind::Bias)
        .await
        .unwrap()
        .remove(0)
        .bias;
    world.confirm_rig().await;
    let confirmed = world.status().await.calibration;
    assert_eq!(confirmed.dark, matched.dark, "Don't use darks applies to waiting kinds only");
    assert_eq!(confirmed.bias, bias, "the user's No stays");
}

#[tokio::test]
async fn confirm_no_and_reassign_check_the_generation_the_user_saw() {
    let world = world(false).await;
    world.ingest(true, &calibration()).await;
    world.ingest(false, &lights()).await;
    world.library.match_pending_calibration().await.unwrap();
    let light = world.light().await.id;
    let seen = world.status().await.calibration;
    assert!(suggested(&seen.flat).is_some());
    let catalog = world.catalog();
    let stale = catalog.confirm_calibration(light, InputKind::Flat, seen.generation - 1).await;
    assert!(matches!(stale, Err(LibraryError::Conflict { .. })), "{stale:?}");
    let confirmed =
        catalog.confirm_calibration(light, InputKind::Flat, seen.generation).await.unwrap();
    assert_eq!(
        pinned(&confirmed.flat),
        Some((world.raw_set(FLATS[0]).await, PinOrigin::Confirmed))
    );
    assert!(confirmed.generation > seen.generation);

    let dark = world.raw_set(DARKS[0]).await;
    let wrong_kind = world
        .library
        .reassign_calibration(light, InputKind::Flat, dark, confirmed.generation)
        .await;
    assert!(matches!(wrong_kind, Err(LibraryError::InvalidInput(_))), "{wrong_kind:?}");
    let declined = catalog
        .decline_calibration(&[(light, confirmed.generation)], InputKind::Dark)
        .await
        .unwrap()
        .remove(0);
    assert_eq!(declined.dark, PinState::Declined { origin: DeclineOrigin::User });
    let reassigned = world
        .library
        .reassign_calibration(light, InputKind::Dark, dark, declined.generation)
        .await
        .unwrap();
    assert_eq!(pinned(&reassigned.dark), Some((dark, PinOrigin::Reassigned)), "over a No too");
}

#[tokio::test]
async fn a_changed_pinned_flat_keeps_its_pin_and_waits_in_needs_calibration() {
    let world = world(false).await;
    world.ingest(true, &calibration()).await;
    world.ingest(false, &lights()).await;
    world.confirm_rig().await;
    world.library.match_pending_calibration().await.unwrap();
    let light = world.light().await.id;
    assert_eq!(world.catalog().needs_calibration().await.unwrap(), []);
    let pinned_flat = world.status().await.calibration.flat;
    assert!(pinned(&pinned_flat).is_some());

    std::fs::write(world.calibration.1.join(FLATS[0]), "other bytes of another length").unwrap();
    index(
        &world.library,
        &world.calibration.0,
        &world.calibration.1,
        &calibration(),
        group_by_night,
    )
    .await;
    let drifted = world.status().await;
    assert_eq!(drifted.calibration.flat, pinned_flat, "the pin stays");
    assert_eq!(drifted.health.flat, PinHealth::Changed);
    let queue = world.catalog().needs_calibration().await.unwrap();
    assert_eq!(
        queue,
        [SessionNeeds {
            session_id: light,
            needs: vec![CalibrationNeed::PinDrift {
                kind: InputKind::Flat,
                health: PinHealth::Changed
            }],
        }]
    );
    let counts = world.catalog().session_filter_counts().await.unwrap();
    assert_eq!(counts.needs_calibration, 1);
}

#[tokio::test]
async fn an_unused_input_releases_its_sessions_and_a_used_one_is_refused() {
    let world = world(false).await;
    world.ingest(true, &calibration()).await;
    world.ingest(false, &lights()).await;
    world.library.match_pending_calibration().await.unwrap();
    let light = world.light().await.id;
    let dark = world.raw_set(DARKS[0]).await;
    let used = world.catalog().calibration_input_use(&dark).await.unwrap();
    assert_eq!(used, CalibrationInputUse { projects: Vec::new(), sessions: vec![light] });
    assert_eq!(world.catalog().release_calibration_input(&dark).await.unwrap(), [light]);
    let released = world.status().await.calibration;
    assert_eq!(released.dark, PinState::Unresolved, "it needs calibration again");
    assert!(released.matching_pending);

    let held = apply_support::world(ViewMode::Symlinks).await;
    let dark = held.session_of(&held.calibration, apply_support::DARKS[0]).await;
    let input = InputRef::RawSet { session_id: dark.id, grouping_revision: dark.grouping_revision };
    let used = held.catalog().calibration_input_use(&input).await.unwrap();
    assert_eq!(used.projects.len(), 1);
    assert_eq!(used.projects[0].name, apply_support::PROJECT);
    let refused = held.catalog().release_calibration_input(&input).await;
    assert!(
        matches!(&refused, Err(LibraryError::InvalidInput(message)) if message.contains(apply_support::PROJECT)),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_reassignment_shows_on_the_applied_project_and_writes_nothing_into_it() {
    let world = apply_support::world(ViewMode::Symlinks).await;
    world.apply().await;
    let catalog = world.catalog();
    assert_eq!(catalog.calibration_changes(world.project).await.unwrap(), []);
    let ha = world.session_of(&world.captures, apply_support::HA[0]).await.id;
    let before = catalog.session_calibration(ha).await.unwrap().calibration;
    let revision = || async {
        let mut conn = world.conn().await;
        sqlx::query_scalar::<_, i64>("SELECT revision FROM projects WHERE id = ?1")
            .bind(world.project.to_string())
            .fetch_one(&mut conn)
            .await
            .unwrap()
    };
    let desired = revision().await;
    catalog.decline_calibration(&[(ha, before.generation)], InputKind::Dark).await.unwrap();
    let changes = catalog.calibration_changes(world.project).await.unwrap();
    assert_eq!(
        changes,
        [PendingChange::CalibrationChanged {
            session_id: ha,
            kind: InputKind::Dark,
            from: before.dark.settled().unwrap(),
            to: Some(SettledPin::Declined),
        }]
    );
    assert_eq!(changes[0].source(), ChangeSource::Library);
    assert_eq!(revision().await, desired, "nothing is written into the Project");
}

#[tokio::test]
async fn a_processing_master_offer_hidden_once_stays_a_candidate() {
    let world = apply_support::world(ViewMode::Symlinks).await;
    let catalog = world.catalog();
    let classification = Classification {
        kind: InputKind::Flat,
        master: Some(MasterEvidence {
            basis: MasterBasis::HeaderStackCount,
            stack_count: Some(20),
            detector: "test".into(),
        }),
    };
    let offer = catalog
        .offer_processing_master(
            world.project,
            &NativePath::from_path(Path::new("WBPP/master/masterFlat_Ha.xisf")),
            &"ab".repeat(32),
            &classification,
            None,
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(catalog.processing_master_candidates().await.unwrap(), std::slice::from_ref(&offer));
    let hidden = catalog.dismiss_processing_master(offer.id, &offer.sha256).await.unwrap();
    assert_eq!(hidden.state, MasterOfferState::Dismissed);
    assert!(hidden.decided_at.is_some());
    let offers = catalog.processing_master_offers(world.project).await.unwrap();
    assert_eq!(offers, std::slice::from_ref(&hidden));
    assert_eq!(
        catalog.processing_master_candidates().await.unwrap(),
        std::slice::from_ref(&hidden),
        "it stays listed in Calibration"
    );
    assert_eq!(
        catalog.dismiss_processing_master(offer.id, &offer.sha256).await.unwrap(),
        hidden,
        "once"
    );
    let restored =
        catalog.restore_processing_master(offer.id, &offer.sha256, &offer.path).await.unwrap();
    assert_eq!(restored.state, MasterOfferState::Offered);
    assert_eq!(catalog.processing_master_candidates().await.unwrap(), [restored]);
    assert!(catalog
        .restore_processing_master(offer.id, &"00".repeat(32), &offer.path)
        .await
        .is_err());
}

/// CAL-FR-25, LIB-FR-29: a calibration that ranks strictly above a session's
/// pin is a better match, however it arrived; a farther one and a tie are not.
/// Reading it never repins, and the session never waits in Needs calibration.
#[tokio::test]
async fn a_strictly_closer_dark_is_a_better_match_and_never_replaces_the_pin() {
    let world = world(false).await;
    world.ingest(true, &calibration()).await;
    world.ingest(false, &lights()).await;
    world.confirm_rig().await;
    world.library.match_pending_calibration().await.unwrap();
    let pin = world.status().await.calibration;
    assert_eq!(world.library.better_matches().await.unwrap(), [], "nothing else offered yet");

    let mut farther = calibration();
    farther.extend(frames(&FARTHER_DARKS, "DARK", None, 300.0, "2026-08-01"));
    world.ingest(true, &farther).await;
    world.library.match_pending_calibration().await.unwrap();
    assert_eq!(world.library.better_matches().await.unwrap(), [], "a farther dark is not better");

    // A distinct set the same distance from the light as the pin (11 days on
    // the other side) ranks equal: not better.
    let mut tied = farther.clone();
    tied.extend(frames(&TIED_DARKS, "DARK", None, 300.0, "2026-10-12"));
    world.ingest(true, &tied).await;
    world.library.match_pending_calibration().await.unwrap();
    assert_eq!(
        world.library.better_matches().await.unwrap(),
        [],
        "an equal-ranked set is not better"
    );

    let mut closer = tied.clone();
    closer.extend(frames(&CLOSER_DARKS, "DARK", None, 300.0, "2026-09-30"));
    // The same scan grows the pinned set by one frame, which advances its
    // revision; the pin still names the old one and is still ranked.
    closer.extend(frames(&[GROWN_DARK], "DARK", None, 300.0, "2026-09-20"));
    world.ingest(true, &closer).await;
    world.library.match_pending_calibration().await.unwrap();
    let better = world.library.better_matches().await.unwrap();
    let closer_set = world.raw_set(CLOSER_DARKS[0]).await;
    let light = world.light().await.id;
    let pinned = pin.dark.target().expect("the dark is pinned").clone();
    let grown = world.raw_set(DARKS[0]).await;
    assert_eq!(grown.id(), pinned.input.id(), "the same raw set");
    assert_ne!(grown.revision(), pinned.input.revision(), "adding a frame advanced it");
    assert_eq!(better.len(), 1, "{better:#?}");
    for offer in &better[0].better {
        offer.target.validate().expect("a hint carries a target a pin could record");
        assert!(offer.target.files.iter().all(|file| file.sha256.len() == 64), "{offer:#?}");
    }
    assert_eq!((better[0].session_id, better[0].kind), (light, InputKind::Dark));
    assert_eq!(better[0].pinned, pinned.input, "the recorded pin, at its own revision");
    assert_eq!(
        better[0].better.iter().map(|offer| offer.target.input).collect::<Vec<_>>(),
        [closer_set]
    );
    let after = world.status().await;
    assert_eq!(after.calibration.dark, pin.dark, "the pin stays");
    assert_eq!(
        after.calibration.dark.target().map(|target| (&target.input, &target.files)),
        Some((&pinned.input, &pinned.files)),
        "its revision and files stay: the new frame is not pinned"
    );
    let needs = world.catalog().needs_calibration().await.unwrap();
    assert!(
        needs.iter().all(|queued| queued
            .needs
            .iter()
            .all(|need| matches!(need, CalibrationNeed::PinDrift { .. }))),
        "a better match adds no Needs calibration entry: {needs:?}"
    );

    // Reassign takes it; then nothing is better.
    world
        .library
        .reassign_calibration(light, InputKind::Dark, closer_set, after.calibration.generation)
        .await
        .unwrap();
    assert_eq!(world.library.better_matches().await.unwrap(), []);
}

/// A frame a pinned flat set gained since it was pinned is not the pin's: its
/// rotation never makes a farther flat look better (production grouping).
#[tokio::test]
async fn a_grown_flat_set_is_ranked_by_its_recorded_files_only() {
    let margins = FramingMargins::default();
    let world = world(false).await;
    let mut scan = calibration();
    world.ingest_with(true, &scan, Intake(&margins)).await;
    world.ingest_with(false, &lights(), Intake(&margins)).await;
    world.confirm_rig().await;
    world.library.match_pending_calibration().await.unwrap();
    let pin = world.status().await.calibration;
    let pinned = pin.flat.target().expect("the flat is pinned").clone();
    assert_eq!(pinned.input, world.raw_set(FLATS[0]).await);
    assert_eq!(world.library.better_matches().await.unwrap(), [], "nothing else offered yet");

    // A flat a day farther from the light, at the same 10°: not better.
    scan.extend(frames(&[EARLIER_FLAT], "FLAT", Some("Ha"), 2.0, "2026-09-30"));
    world.ingest_with(true, &scan, Intake(&margins)).await;
    world.library.match_pending_calibration().await.unwrap();
    assert_eq!(world.library.better_matches().await.unwrap(), [], "a farther flat is not better");

    // The pinned set gains a frame at 13°. The pin never held it.
    let mut turned = frames(&[GROWN_FLAT], "FLAT", Some("Ha"), 2.0, "2026-10-01");
    turned[0].1.mechanical_rotation_deg = Some(13.0);
    scan.extend(turned);
    world.ingest_with(true, &scan, Intake(&margins)).await;
    world.library.match_pending_calibration().await.unwrap();
    let grown = world.raw_set(GROWN_FLAT).await;
    assert_eq!(grown.id(), pinned.input.id(), "the frame joined the pinned set");
    assert_ne!(grown.revision(), pinned.input.revision(), "adding a frame advanced it");
    assert_eq!(
        world.library.better_matches().await.unwrap(),
        [],
        "the new frame's angle does not count against the pin"
    );
    let after = world.status().await;
    assert_eq!(after.calibration.flat, pin.flat, "the pin stays");
}

/// A quality mark changes a raw set's listing, not its grouping revision. A
/// frame marked Unusable when the flat was pinned is not the pin's, so
/// clearing the mark never makes a farther flat look better.
#[tokio::test]
async fn clearing_a_quality_mark_never_counts_against_the_pin() {
    let margins = FramingMargins::default();
    let world = world(false).await;
    let mut scan = calibration();
    scan.extend(frames(&[EARLIER_FLAT], "FLAT", Some("Ha"), 2.0, "2026-09-30"));
    let mut turned = frames(&[GROWN_FLAT], "FLAT", Some("Ha"), 2.0, "2026-10-01");
    turned[0].1.mechanical_rotation_deg = Some(13.0);
    scan.extend(turned);
    world.ingest_with(true, &scan, Intake(&margins)).await;
    let mark = |asset: Asset| ExpectedAsset {
        asset_id: asset.id,
        decision_revision: asset.decision_revision,
        fingerprint: asset.fingerprint,
    };
    let frame = world.asset(true, GROWN_FLAT).await;
    world
        .catalog()
        .set_quality(&[mark(frame)], Quality::Unusable, InventoryProbe::default())
        .await
        .unwrap();
    world.ingest_with(false, &lights(), Intake(&margins)).await;
    world.confirm_rig().await;
    world.library.match_pending_calibration().await.unwrap();
    let pin = world.status().await.calibration;
    let pinned = pin.flat.target().expect("the flat is pinned").clone();
    assert_eq!(pinned.input, world.raw_set(FLATS[0]).await);
    assert_eq!(pinned.files.len(), 2, "the Unusable frame is not pinned");
    assert_eq!(world.library.better_matches().await.unwrap(), [], "a farther flat is not better");

    // Clear the mark without a rescan: the frame is listed again at 13°.
    let frame = world.asset(true, GROWN_FLAT).await;
    world
        .catalog()
        .set_quality(&[mark(frame)], Quality::Unreviewed, InventoryProbe::default())
        .await
        .unwrap();
    assert_eq!(
        world.raw_set(GROWN_FLAT).await,
        pinned.input,
        "the frame is back in the pinned set at the same revision"
    );
    assert_eq!(
        world.library.better_matches().await.unwrap(),
        [],
        "the unmarked frame's angle does not count against the pin"
    );
    let after = world.status().await.calibration;
    assert_eq!(after.flat, pin.flat, "the pin stays");
    assert_eq!(after.flat.target().unwrap().files.len(), 2);
}

// ── Spec 068 regression tests (bead astro_plan-9rh9k, gap G7) ──────────────

/// The light session holding the asset at `path`.
async fn session_of(world: &World, path: &str) -> Session {
    let asset = world.asset(false, path).await.id;
    let summaries = world.catalog().list_sessions(&SessionQuery::default()).await.unwrap();
    summaries.into_iter().map(|s| s.session).find(|s| s.asset_ids.contains(&asset)).unwrap()
}

/// `frames` with `change` applied to every frame's metadata.
fn changed(
    mut frames: Vec<(String, CaptureMetadata)>,
    change: impl Fn(&mut CaptureMetadata),
) -> Vec<(String, CaptureMetadata)> {
    for (_, metadata) in &mut frames {
        change(metadata);
    }
    frames
}

/// CAL-AC-03: confirming a flat whose optical-train criterion reads unknown
/// (the rig is not confirmed) on session A changes neither the input's
/// evidence nor session B, which the same flat is suggested to.
#[tokio::test]
async fn confirming_an_unknown_criterion_on_one_session_leaves_the_input_and_the_other_alone() {
    const SHORT: [&str; 2] = ["2026-10-01/Ha_120_001.fits", "2026-10-01/Ha_120_002.fits"];
    let world = world(false).await;
    world.ingest(true, &frames(&FLATS, "FLAT", Some("Ha"), 2.0, "2026-10-01")).await;
    let mut all = lights();
    all.extend(frames(&SHORT, "LIGHT", Some("Ha"), 120.0, "2026-10-01"));
    world.ingest(false, &all).await;
    world.library.match_pending_calibration().await.unwrap();
    let a = session_of(&world, LIGHTS[0]).await.id;
    let b = session_of(&world, SHORT[0]).await.id;
    assert_ne!(a, b);
    let flats = world.raw_set(FLATS[0]).await;
    let catalog = world.catalog();
    let seen = catalog.session_calibration(a).await.unwrap().calibration;
    let other = catalog.session_calibration(b).await.unwrap();
    assert_eq!(suggested(&seen.flat), Some(flats), "the optical train is unknown");
    assert_eq!(suggested(&other.calibration.flat), Some(flats));
    // The listing has no `PartialEq`; its debug form names every field.
    let listing = || async {
        format!("{:?}", world.library.calibration_inputs(&InputQuery::default()).await.unwrap())
    };
    let inputs = listing().await;

    let confirmed = catalog.confirm_calibration(a, InputKind::Flat, seen.generation).await.unwrap();
    assert_eq!(pinned(&confirmed.flat), Some((flats, PinOrigin::Confirmed)));
    assert_eq!(listing().await, inputs, "the input's evidence is unchanged");
    assert_eq!(catalog.session_calibration(b).await.unwrap(), other, "session B is unchanged");
}

/// CAL-AC-14: a flat shot on another optical train is not offered on the
/// session path; the lights' own train's flat is still found beside it.
#[tokio::test]
async fn another_optical_trains_flat_is_not_offered() {
    const OTHER: [&str; 2] =
        ["flats/2026-09-30/Other_Ha_001.fits", "flats/2026-09-30/Other_Ha_002.fits"];
    let world = world(false).await;
    world.ingest(false, &lights()).await;
    let other = changed(frames(&OTHER, "FLAT", Some("Ha"), 2.0, "2026-09-30"), |m| {
        m.telescope = Some("Other 80".into());
        m.focal_length_mm = Some(400.0);
    });
    world.ingest(true, &other).await;
    world.confirm_rig().await;
    world.library.match_pending_calibration().await.unwrap();
    assert_eq!(
        world.status().await.calibration.flat,
        PinState::Unresolved,
        "only the other train's flat exists"
    );

    let mut both = other;
    both.extend(frames(&FLATS, "FLAT", Some("Ha"), 2.0, "2026-10-01"));
    world.ingest(true, &both).await;
    world.library.match_pending_calibration().await.unwrap();
    let own = world.raw_set(FLATS[0]).await;
    assert_eq!(
        pinned(&world.status().await.calibration.flat),
        Some((own, PinOrigin::Automatic)),
        "the lights' own train is pinned, never the other"
    );
}

/// [`group_by_night`], each rotation its own session: the split a rotation
/// change makes (the production intake splits by plate-solved framing, which
/// these frames lack).
fn group_by_angle(assets: &[Asset]) -> GroupingResult {
    let mut by_angle: std::collections::BTreeMap<String, Vec<Asset>> =
        std::collections::BTreeMap::new();
    for asset in assets {
        let angle = asset.effective.mechanical_rotation_deg.unwrap_or_default().to_string();
        by_angle.entry(angle).or_default().push(asset.clone());
    }
    let mut sessions = Vec::new();
    for (angle, assets) in by_angle {
        for mut session in group_by_night(&assets).sessions {
            session.key = CaptureKey(format!("{}|rot={angle}", session.key.0));
            sessions.push(session);
        }
    }
    GroupingResult { sessions }
}

/// CAL-AC-31: one night split at 10 and 95 degrees. Flats at 10 degrees pin
/// on the first session and are not offered to the second. This checks the
/// matching after the split, not the intake's splitting.
#[tokio::test]
async fn flats_at_ten_degrees_pin_on_the_first_split_and_are_not_offered_to_the_second() {
    const AT_95: [&str; 2] = ["2026-10-01/Ha_95_001.fits", "2026-10-01/Ha_95_002.fits"];
    let world = world(false).await;
    let flats = frames(&FLATS, "FLAT", Some("Ha"), 2.0, "2026-10-01");
    world.ingest_with(true, &flats, group_by_angle).await;
    let mut all = lights();
    all.extend(changed(frames(&AT_95, "LIGHT", Some("Ha"), 300.0, "2026-10-01"), |m| {
        m.mechanical_rotation_deg = Some(95.0);
    }));
    world.ingest_with(false, &all, group_by_angle).await;
    let first = session_of(&world, LIGHTS[0]).await;
    let second = session_of(&world, AT_95[0]).await;
    assert_ne!(first.id, second.id, "the night is split by rotation");
    world
        .catalog()
        .confirm_equipment(&[expected_session(&first), expected_session(&second)], world.rig.id)
        .await
        .unwrap();
    world.library.match_pending_calibration().await.unwrap();

    let flats = world.raw_set(FLATS[0]).await;
    let catalog = world.catalog();
    let first = catalog.session_calibration(first.id).await.unwrap().calibration.flat;
    let second = catalog.session_calibration(second.id).await.unwrap().calibration.flat;
    assert_eq!(pinned(&first), Some((flats, PinOrigin::Automatic)));
    assert_eq!(second, PinState::Unresolved, "95 degrees from the flats' 10");
}

/// Flats 14.5 degrees, 4.5 from the lights, ingested and matched with the
/// rig confirmed: the flat's state.
async fn flat_at_four_and_a_half_degrees(world: &World) -> PinState {
    let flats = changed(frames(&FLATS, "FLAT", Some("Ha"), 2.0, "2026-10-01"), |m| {
        m.mechanical_rotation_deg = Some(14.5);
    });
    world.ingest(true, &flats).await;
    world.ingest(false, &lights()).await;
    world.confirm_rig().await;
    world.library.match_pending_calibration().await.unwrap();
    world.status().await.calibration.flat
}

/// CAL-AC-32: a flat rotation limit of 4 degrees, saved in the workflow
/// settings, is the one the next ingestion matches with: flats 4.5 degrees
/// from the lights are offered under the 5 degree default, not under 4.
#[tokio::test]
async fn the_next_ingestion_uses_the_saved_flat_rotation_limit() {
    let default = world(false).await;
    let flats = flat_at_four_and_a_half_degrees(&default).await;
    assert_eq!(
        flats.target().map(|target| target.input),
        Some(default.raw_set(FLATS[0]).await),
        "4.5 degrees is offered under the 5 degree default: {flats:?}"
    );

    let saved = world(false).await;
    let record = saved.library.workflow_settings().await.unwrap();
    let mut settings = record.settings;
    settings.flats.offered_within_deg = 4.0;
    saved.library.save_workflow_settings(record.revision, &settings).await.unwrap();
    assert_eq!(
        flat_at_four_and_a_half_degrees(&saved).await,
        PinState::Unresolved,
        "over the saved 4 degrees"
    );
}

/// CAL-FR-22: a reassignment replaces the No a camera's Don't use darks
/// settled, and says so with its own origin.
#[tokio::test]
async fn reassign_replaces_a_camera_default_no() {
    let world = world(true).await;
    world.ingest(true, &calibration()).await;
    world.ingest(false, &lights()).await;
    world.confirm_rig().await;
    world.library.match_pending_calibration().await.unwrap();
    let status = world.status().await.calibration;
    assert_eq!(status.dark, PinState::Declined { origin: DeclineOrigin::CameraDefault });

    let dark = world.raw_set(DARKS[0]).await;
    let reassigned = world
        .library
        .reassign_calibration(world.light().await.id, InputKind::Dark, dark, status.generation)
        .await
        .unwrap();
    assert_eq!(pinned(&reassigned.dark), Some((dark, PinOrigin::Reassigned)));
}

/// A rematch never overrides a reassigned pin, even when a closer input
/// arrives afterwards. The bias stays unresolved, so the closer darks'
/// arrival queues the light and the rematch really runs over it.
#[tokio::test]
async fn a_rematch_never_overrides_a_reassigned_pin() {
    let world = world(false).await;
    let mut all = frames(&FLATS, "FLAT", Some("Ha"), 2.0, "2026-10-01");
    all.extend(frames(&DARKS, "DARK", None, 300.0, "2026-09-20"));
    all.extend(frames(&FARTHER_DARKS, "DARK", None, 300.0, "2026-08-01"));
    world.ingest(true, &all).await;
    world.ingest(false, &lights()).await;
    world.confirm_rig().await;
    world.library.match_pending_calibration().await.unwrap();
    let light = world.light().await.id;
    let farther = world.raw_set(FARTHER_DARKS[0]).await;
    let status = world.status().await.calibration;
    assert_eq!(status.bias, PinState::Unresolved, "no bias was imported");
    let reassigned = world
        .library
        .reassign_calibration(light, InputKind::Dark, farther, status.generation)
        .await
        .unwrap();
    assert_eq!(pinned(&reassigned.dark), Some((farther, PinOrigin::Reassigned)));

    all.extend(frames(&CLOSER_DARKS, "DARK", None, 300.0, "2026-09-30"));
    world.ingest(true, &all).await;
    assert_eq!(
        world.library.match_pending_calibration().await.unwrap(),
        [light],
        "the closer darks' arrival rematched the light"
    );
    assert_eq!(
        pinned(&world.status().await.calibration.dark),
        Some((farther, PinOrigin::Reassigned)),
        "the user's choice stays"
    );
}

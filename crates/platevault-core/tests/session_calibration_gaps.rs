// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Spec 068 regression tests on the composed library (bead astro_plan-9rh9k,
//! gap G7): flats from another optical train are never offered (CAL-AC-14), a
//! night split by rotation matches each half on its own angle (CAL-AC-31), a
//! reassignment replaces a camera-default No (CAL-FR-22) and a later rematch
//! never overrides a reassigned pin.

#![allow(dead_code)]

mod support;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use persistence_library::{InputQuery, SessionQuery, SourceProbe};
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
            "capture-v1|type={}|night={}@date-loc-noon|filter={}|exposure_s={}|camera={}|rot={}",
            m.image_type.as_deref().unwrap_or("?").to_lowercase(),
            night.unwrap_or_default(),
            m.filter.as_deref().unwrap_or("?"),
            m.exposure_seconds.map(|v| v.to_string()).unwrap_or_default(),
            m.camera.as_deref().unwrap_or("?"),
            m.mechanical_rotation_deg.unwrap_or_default(),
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

/// CAL-AC-31: one night split at 10 and 95 degrees. Flats at 10 degrees pin on
/// the first session and are not offered to the second.
#[tokio::test]
async fn flats_at_ten_degrees_pin_on_the_first_split_and_are_not_offered_to_the_second() {
    const AT_95: [&str; 2] = ["2026-10-01/Ha_95_001.fits", "2026-10-01/Ha_95_002.fits"];
    let world = world(false).await;
    world.ingest(true, &frames(&FLATS, "FLAT", Some("Ha"), 2.0, "2026-10-01")).await;
    let mut all = lights();
    all.extend(changed(frames(&AT_95, "LIGHT", Some("Ha"), 300.0, "2026-10-01"), |m| {
        m.mechanical_rotation_deg = Some(95.0);
    }));
    world.ingest(false, &all).await;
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
/// arrives afterwards.
#[tokio::test]
async fn a_rematch_never_overrides_a_reassigned_pin() {
    let world = world(false).await;
    let mut all = calibration();
    all.extend(frames(&FARTHER_DARKS, "DARK", None, 300.0, "2026-08-01"));
    world.ingest(true, &all).await;
    world.ingest(false, &lights()).await;
    world.confirm_rig().await;
    world.library.match_pending_calibration().await.unwrap();
    let farther = world.raw_set(FARTHER_DARKS[0]).await;
    let generation = world.status().await.calibration.generation;
    let reassigned = world
        .library
        .reassign_calibration(world.light().await.id, InputKind::Dark, farther, generation)
        .await
        .unwrap();
    assert_eq!(pinned(&reassigned.dark), Some((farther, PinOrigin::Reassigned)));

    all.extend(frames(&CLOSER_DARKS, "DARK", None, 300.0, "2026-09-30"));
    world.ingest(true, &all).await;
    world.library.match_pending_calibration().await.unwrap();
    assert_eq!(
        pinned(&world.status().await.calibration.dark),
        Some((farther, PinOrigin::Reassigned)),
        "the user's choice stays"
    );
}

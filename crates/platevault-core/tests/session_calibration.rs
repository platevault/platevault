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
        self.catalog()
            .session_calibration(self.light().await.id, InventoryProbe::default())
            .await
            .unwrap()
    }

    /// The flat pin state of `session`.
    async fn flat_of(&self, session: Uuid) -> PinState {
        let status = self.catalog().session_calibration(session, InventoryProbe::default());
        status.await.unwrap().calibration.flat
    }

    /// The light sessions waiting in Needs calibration, and their filter count.
    async fn waiting(&self) -> (Vec<SessionNeeds>, u64) {
        let catalog = self.catalog();
        let queue = catalog.needs_calibration(InventoryProbe::default()).await.unwrap();
        let counts = catalog.session_filter_counts(InventoryProbe::default()).await.unwrap();
        (queue, counts.needs_calibration)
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
        PinState::Suggested { target, .. } => Some(target.input),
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
    let raw_dark =
        world.catalog().session_calibration(dark.id(), InventoryProbe::default()).await.unwrap();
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

/// CAL-FR-05, CAL-AC-26: a suggestion keeps the cautions it was offered with
/// after a reload, and the candidates read lists every input matching offers
/// for the kind, best first, without changing any pin.
#[tokio::test]
async fn a_suggestion_keeps_its_cautions_and_candidates_list_every_offer() {
    let world = world(false).await;
    let mut all = calibration();
    all.extend(frames(&FARTHER_DARKS, "DARK", None, 300.0, "2026-08-01"));
    world.ingest(true, &all).await;
    world.ingest(false, &lights()).await;
    world.library.match_pending_calibration().await.unwrap();
    let light = world.light().await.id;
    let before = world.status().await.calibration;
    let PinState::Suggested { target, cautions } = &before.flat else {
        panic!("the lights' rig is not confirmed: {:?}", before.flat);
    };
    assert!(!cautions.is_empty(), "a suggestion records why it is not pinned");

    let World { _temp, db, library, .. } = world;
    drop(library);
    let reopened = Library::open(&db, None).await.unwrap();
    let reloaded =
        reopened.catalog().session_calibration(light, InventoryProbe::default()).await.unwrap();
    assert_eq!(reloaded.calibration.flat, before.flat, "its cautions survive a reload");

    let flats = reopened.calibration_candidates(light, InputKind::Flat).await.unwrap();
    assert_eq!(flats.first().map(|offer| &offer.target.input), Some(&target.input));
    assert_eq!(flats[0].cautions, *cautions);
    let darks = reopened.calibration_candidates(light, InputKind::Dark).await.unwrap();
    assert_eq!(darks.len(), 2, "the pinned dark and the farther one: {darks:#?}");
    assert_eq!(Some(&darks[0].target.input), before.dark.target().map(|t| &t.input));
    for offer in &darks {
        offer.target.validate().expect("a candidate carries a target a pin could record");
    }
    let after =
        reopened.catalog().session_calibration(light, InventoryProbe::default()).await.unwrap();
    assert_eq!(after.calibration, reloaded.calibration, "reading changes no pin");
}

/// CAL-FR-05: a Choose pick is refused when the input's cautions are no
/// longer the ones the user reviewed, same input and same generation; the old
/// state stays, and the pick with the current cautions pins it.
#[tokio::test]
async fn a_pick_whose_reviewed_cautions_changed_keeps_the_old_pin() {
    let world = world(false).await;
    world.ingest(true, &calibration()).await;
    world.ingest(false, &lights()).await;
    world.library.match_pending_calibration().await.unwrap();
    let light = world.light().await.id;
    let before = world.status().await.calibration;
    let flats = world.library.calibration_candidates(light, InputKind::Flat).await.unwrap();
    let offer = flats.first().expect("a flat is offered").clone();
    assert!(!offer.cautions.is_empty(), "the offered flat is cautioned: {offer:#?}");

    // The user reviewed it with one caution fewer than it has now.
    let reviewed = &offer.cautions[1..];
    let refused = world
        .library
        .reassign_calibration(
            light,
            InputKind::Flat,
            offer.target.input,
            before.generation,
            Some(reviewed),
        )
        .await;
    assert!(matches!(refused, Err(LibraryError::Conflict { .. })), "{refused:?}");
    let kept = world.status().await.calibration;
    assert_eq!(kept, before, "the old state survives and the generation is unchanged");

    let taken = world
        .library
        .reassign_calibration(
            light,
            InputKind::Flat,
            offer.target.input,
            before.generation,
            Some(&offer.cautions),
        )
        .await
        .unwrap();
    assert_eq!(pinned(&taken.flat).map(|(input, _)| input), Some(offer.target.input));
}

/// Choose ▸ on `input` with the `reviewed` cautions is refused as stale: the
/// old state survives at its generation, and the candidates still offer the
/// input with its current cautions, `now`, for the user to review.
async fn assert_pick_refused(
    world: &World,
    kind: InputKind,
    input: InputRef,
    reviewed: &[MatchCaution],
    now: &[MatchCaution],
) {
    let light = world.light().await.id;
    let before = world.status().await.calibration;
    let refused = world
        .library
        .reassign_calibration(light, kind, input, before.generation, Some(reviewed))
        .await;
    assert!(matches!(refused, Err(LibraryError::Conflict { .. })), "{refused:?}");
    assert_eq!(world.status().await.calibration, before, "the old state survives");
    let offers = world.library.calibration_candidates(light, kind).await.unwrap();
    let shown = offers.iter().find(|offer| offer.target.input == input).expect("still offered");
    assert_eq!(shown.cautions, now, "the current warnings are shown");
}

/// CAL-FR-05: a tie that began after the user reviewed the top dark refuses
/// the pick, though the input and generation are the same.
#[tokio::test]
async fn a_pick_reviewed_before_a_ranking_tie_keeps_the_old_pin() {
    let world = world(false).await;
    world.ingest(true, &calibration()).await;
    world.ingest(false, &lights()).await;
    world.confirm_rig().await;
    world.library.match_pending_calibration().await.unwrap();
    let light = world.light().await.id;
    let reviewed = world.library.calibration_candidates(light, InputKind::Dark).await.unwrap();
    assert_eq!(reviewed.len(), 1, "one dark, no tie yet: {reviewed:#?}");

    // A distinct set the same distance from the light, on the other side.
    let mut tied = calibration();
    tied.extend(frames(&TIED_DARKS, "DARK", None, 300.0, "2026-10-12"));
    world.ingest(true, &tied).await;
    world.library.match_pending_calibration().await.unwrap();
    let darks = world.library.calibration_candidates(light, InputKind::Dark).await.unwrap();
    let top = &darks[0];
    assert!(top.cautions.contains(&MatchCaution::RankingTie), "{darks:#?}");
    let earlier = reviewed.iter().find(|offer| offer.target.input == top.target.input);
    let earlier = earlier.map_or(&[][..], |offer| &offer.cautions[..]);
    assert!(!earlier.contains(&MatchCaution::RankingTie));
    assert_pick_refused(&world, InputKind::Dark, top.target.input, earlier, &top.cautions).await;
}

/// CAL-FR-05: a tie the user reviewed that is gone refuses the pick.
#[tokio::test]
async fn a_pick_reviewed_with_a_ranking_tie_now_gone_keeps_the_old_pin() {
    let world = world(false).await;
    world.ingest(true, &calibration()).await;
    world.ingest(false, &lights()).await;
    world.library.match_pending_calibration().await.unwrap();
    let light = world.light().await.id;
    let flats = world.library.calibration_candidates(light, InputKind::Flat).await.unwrap();
    let offer = &flats[0];
    assert!(!offer.cautions.contains(&MatchCaution::RankingTie), "{offer:#?}");
    let mut reviewed = offer.cautions.clone();
    reviewed.push(MatchCaution::RankingTie);
    assert_pick_refused(&world, InputKind::Flat, offer.target.input, &reviewed, &offer.cautions)
        .await;
}

/// CAL-FR-05: one caution's value changed since the review refuses the pick;
/// the same cautions in another order are the same review and pin it.
#[tokio::test]
async fn a_pick_whose_reviewed_caution_changed_value_keeps_the_old_pin() {
    let world = world(false).await;
    world.ingest(true, &calibration()).await;
    world.ingest(false, &lights()).await;
    world.library.match_pending_calibration().await.unwrap();
    let light = world.light().await.id;
    let flats = world.library.calibration_candidates(light, InputKind::Flat).await.unwrap();
    let offer = flats[0].clone();
    let changed: Vec<MatchCaution> = offer
        .cautions
        .iter()
        .map(|caution| match caution {
            // The review settled one check that is unknown now, and left another open.
            MatchCaution::CriterionUnknown { criteria } => MatchCaution::CriterionUnknown {
                criteria: criteria
                    .iter()
                    .map(|id| {
                        if *id == CriterionId::Rotation {
                            CriterionId::RigVersion
                        } else {
                            CriterionId::Rotation
                        }
                    })
                    .collect(),
            },
            other => other.clone(),
        })
        .collect();
    assert_ne!(changed, offer.cautions, "one caution's value differs: {offer:#?}");
    assert_pick_refused(&world, InputKind::Flat, offer.target.input, &changed, &offer.cautions)
        .await;

    let before = world.status().await.calibration;
    let reordered: Vec<MatchCaution> = offer.cautions.iter().rev().cloned().collect();
    let taken = world
        .library
        .reassign_calibration(
            light,
            InputKind::Flat,
            offer.target.input,
            before.generation,
            Some(&reordered),
        )
        .await
        .unwrap();
    assert_eq!(pinned(&taken.flat).map(|(input, _)| input), Some(offer.target.input));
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
    let status =
        reopened.catalog().session_calibration(light, InventoryProbe::default()).await.unwrap();
    assert!(!status.calibration.matching_pending, "matched on restart");
    assert!(pinned(&status.calibration.dark).is_some());
    let generation = status.calibration.generation;
    drop(reopened);
    let again = Library::open(&db, None).await.unwrap();
    let status =
        again.catalog().session_calibration(light, InventoryProbe::default()).await.unwrap();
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
        .reassign_calibration(light, InputKind::Flat, dark, confirmed.generation, None)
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
        .reassign_calibration(light, InputKind::Dark, dark, declined.generation, None)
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
    assert_eq!(world.catalog().needs_calibration(InventoryProbe::default()).await.unwrap(), []);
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
    let queue = world.catalog().needs_calibration(InventoryProbe::default()).await.unwrap();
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
    let counts = world.catalog().session_filter_counts(InventoryProbe::default()).await.unwrap();
    assert_eq!(counts.needs_calibration, 1);
}

/// LIB-AC-33 (astro_plan-15mt2): a pinned flat's recorded bytes return as a
/// new file, with a new inode and mtime. Matching after the re-index hashes
/// the drifted file, so the pin reads intact and the session leaves Needs
/// calibration; other bytes in its place stay changed.
#[tokio::test]
async fn a_pinned_flat_whose_recorded_bytes_return_as_a_new_file_is_intact() {
    let world = world(false).await;
    world.ingest(true, &calibration()).await;
    world.ingest(false, &lights()).await;
    world.confirm_rig().await;
    world.library.match_pending_calibration().await.unwrap();
    let light = world.light().await.id;
    let pinned_flat = world.status().await.calibration.flat;
    assert!(pinned(&pinned_flat).is_some());
    let path = world.calibration.1.join(FLATS[0]);
    let recorded = std::fs::read(&path).unwrap();
    let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
    let reindex = || async {
        index(
            &world.library,
            &world.calibration.0,
            &world.calibration.1,
            &calibration(),
            group_by_night,
        )
        .await;
        world.library.match_pending_calibration().await.unwrap();
    };

    let other: Vec<u8> = recorded.iter().rev().copied().collect();
    assert_ne!(other, recorded, "same length, other bytes");
    std::fs::write(&path, &other).unwrap();
    let edited = modified + std::time::Duration::from_secs(30);
    std::fs::File::options().write(true).open(&path).unwrap().set_modified(edited).unwrap();
    reindex().await;
    assert_eq!(world.status().await.health.flat, PinHealth::Changed, "other bytes");

    // A new file beside the old one, so it gets its own inode, then moved in
    // with a later mtime.
    let copy = path.with_extension("copy");
    std::fs::write(&copy, &recorded).unwrap();
    let later = modified + std::time::Duration::from_secs(60);
    std::fs::File::options().write(true).open(&copy).unwrap().set_modified(later).unwrap();
    std::fs::rename(&copy, &path).unwrap();
    assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), later);
    reindex().await;
    let restored = world.status().await;
    assert_eq!(restored.calibration.flat, pinned_flat, "the same flat stays pinned");
    assert_eq!(restored.health.flat, PinHealth::Intact, "the recorded bytes are back");
    // The digest is kept on the new observation, so the next read hashes nothing.
    let PinState::Pinned { target, .. } = &restored.calibration.flat else { unreachable!() };
    let mut kept = None;
    for file in &target.files {
        let asset = world.catalog().asset(file.asset_id.unwrap()).await.unwrap();
        if asset.relative_path.relative_path().unwrap() == std::path::Path::new(FLATS[0]) {
            kept = Some(asset.fingerprint.content_sha256 == Some(file.sha256.clone()));
        }
    }
    assert_eq!(kept, Some(true), "the restored flat keeps its digest");
    let queue = world.catalog().needs_calibration(InventoryProbe::default()).await.unwrap();
    assert!(queue.iter().all(|row| row.session_id != light), "{queue:?}");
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
    let before =
        catalog.session_calibration(ha, InventoryProbe::default()).await.unwrap().calibration;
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
    let needs = world.catalog().needs_calibration(InventoryProbe::default()).await.unwrap();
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
        .reassign_calibration(
            light,
            InputKind::Dark,
            closer_set,
            after.calibration.generation,
            None,
        )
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

const MASTER_SOURCE: &str = "stacks/master_flat_Ha.fits";
const MASTER_DESTINATION: &str = "masters/MasterFlat_Ha.fits";

// Master adoption is refused off unix (`persistence_library` `require_supported`), so the
// adoption helpers and their tests exist on unix only.
#[cfg(unix)]
/// Adopt a stacked Ha master flat of 2026-10-02 from a Results location into
/// Calibration and index its copy there: a night from the lights of 1 and 3
/// Oct, two nights from the raw flats of 1 Oct. Returns the master's id.
async fn adopt_flat_master(world: &World) -> Uuid {
    let mut master_meta = meta("FLAT", Some("Ha"), 2.0, "2026-10-02");
    master_meta.stack_count = Some(30);
    Box::pin(adopt_masters(world, &[(MASTER_SOURCE, MASTER_DESTINATION, master_meta)]))
        .await
        .remove(0)
}

#[cfg(unix)]
/// Adopt each `(source, destination, metadata)` master from a Results
/// location into Calibration, in order, and index the copies there. Returns
/// the masters' ids in the same order.
async fn adopt_masters(world: &World, masters: &[(&str, &str, CaptureMetadata)]) -> Vec<Uuid> {
    let stacks = world.captures.1.parent().unwrap().join("Stacks");
    std::fs::create_dir_all(&stacks).unwrap();
    let stacks = std::fs::canonicalize(stacks).unwrap();
    let results = world
        .library
        .register_location(NativePath::from_path(&stacks), "Stacks".into(), LocationRole::Results)
        .await
        .unwrap();
    let mut source_frames = Vec::new();
    for (source, _, master_meta) in masters {
        let path = stacks.join(source);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, format!("{source}{}", " ".repeat(64))).unwrap();
        source_frames.push(((*source).to_owned(), master_meta.clone()));
    }
    index(&world.library, &results, &stacks, &source_frames, group_by_night).await;
    let assets = world.catalog().location_assets(results.id).await.unwrap();
    let mut ids = Vec::new();
    for (source, destination, _) in masters {
        let source = assets.iter().find(|asset| asset.relative_path.display() == *source).unwrap();
        let folder = world.calibration.1.join(Path::new(destination).parent().unwrap());
        std::fs::create_dir_all(folder).unwrap();
        let review = world
            .library
            .calibration_review_adoption(
                &AdoptionSource::Asset {
                    asset_id: source.id,
                    expected: ExpectedAsset {
                        asset_id: source.id,
                        decision_revision: source.decision_revision,
                        fingerprint: source.fingerprint.clone(),
                    },
                },
                &AdoptionDestination {
                    location_id: world.calibration.0.id,
                    relative_path: NativePath::from_path(Path::new(destination)),
                },
            )
            .await
            .unwrap();
        let master = world
            .library
            .calibration_adopt(review.id, review.revision)
            .await
            .unwrap()
            .master_id
            .expect("the adoption completed");
        ids.push(master);
    }
    let mut indexed = calibration();
    indexed.extend(
        masters
            .iter()
            .map(|(_, destination, master_meta)| ((*destination).to_owned(), master_meta.clone())),
    );
    index(&world.library, &world.calibration.0, &world.calibration.1, &indexed, group_by_night)
        .await;
    ids
}

/// Every library-owned issue as its kind and count, in the order listed.
fn library_counts(view: &IssueView) -> Vec<(IssueKind, u64)> {
    view.issues
        .iter()
        .filter(|issue| matches!(issue.owner, IssueOwner::Library))
        .map(|issue| (issue.kind, issue.count))
        .collect()
}

#[cfg(unix)]
/// Every issue row but Needs calibration, which a restore is allowed to change.
fn issues_but_calibration(view: &IssueView) -> Vec<&Issue> {
    view.issues.iter().filter(|issue| issue.kind != IssueKind::NeedsCalibration).collect()
}

/// LIB-AC-42, CAL-FR-16/19/25 (astro_plan-sydyp): Hide and Restore of a flat
/// master. Restore matches the session that waits for a flat at once. The
/// session pinned to the raw flats keeps its pin, gets the master as a better
/// match, and enters neither Needs calibration nor any issue count. Hiding the
/// master again takes the hint away.
#[cfg(unix)]
#[tokio::test]
#[allow(clippy::too_many_lines)] // one restore, followed end to end
async fn restoring_a_hidden_flat_master_matches_the_waiting_and_hints_the_pinned() {
    const WAITING: [&str; 2] = ["2026-10-03/Ha_001.fits", "2026-10-03/Ha_002.fits"];

    let world = world(false).await;
    world.ingest(true, &calibration()).await;
    world.ingest(false, &lights()).await;
    world.confirm_rig().await;
    world.library.match_pending_calibration().await.unwrap();
    let pinned_light = world.light().await.id;
    let raw_flats = world.raw_set(FLATS[0]).await;
    let pin = world.status().await.calibration.flat;
    assert_eq!(pinned(&pin).map(|(input, _)| input), Some(raw_flats), "P takes the raw flats");

    let master = Box::pin(adopt_flat_master(&world)).await;

    // Hide it before any session uses it; then the waiting lights arrive.
    assert!(world.library.hide_master(master).await.unwrap().is_empty(), "no session used it yet");
    let waiting_frames: Vec<_> = WAITING
        .iter()
        .map(|path| ((*path).into(), meta("LIGHT", Some("Ha"), 300.0, "2026-10-03")))
        .collect();
    let mut all_lights = lights();
    all_lights.extend(waiting_frames);
    world.ingest(false, &all_lights).await;
    let waiting_asset = world.asset(false, WAITING[0]).await.id;
    let waiting = world
        .catalog()
        .list_sessions(&SessionQuery::default())
        .await
        .unwrap()
        .into_iter()
        .map(|summary| summary.session)
        .find(|session| session.asset_ids.contains(&waiting_asset))
        .unwrap();
    world.catalog().confirm_equipment(&[expected_session(&waiting)], world.rig.id).await.unwrap();
    world.library.match_pending_calibration().await.unwrap();
    let waiting_flat = || world.flat_of(waiting.id);
    assert_eq!(
        suggested(&waiting_flat().await),
        Some(raw_flats),
        "the raw flats are two nights away: only suggested while the master is hidden"
    );
    assert_eq!(world.library.better_matches().await.unwrap(), [], "a hidden master is not offered");
    assert_eq!(world.status().await.calibration.flat, pin, "P keeps its pin");

    let hidden = world.library.issues().await.unwrap();
    assert_eq!(
        library_counts(&hidden),
        [(IssueKind::NeedsTarget, 2), (IssueKind::NeedsCalibration, 1)],
        "hidden: only the waiting session is Needs calibration, no NotInProject"
    );
    world.library.restore_master(master).await.unwrap();

    let matched = waiting_flat().await;
    assert!(
        matches!(pinned(&matched), Some((InputRef::Master { master_id, .. }, _)) if master_id == master),
        "Restore matched the waiting session to the master with no later call: {matched:?}"
    );
    assert_eq!(world.status().await.calibration.flat, pin, "F1 stays pinned to P");
    let better = world.library.better_matches().await.unwrap();
    assert_eq!(better.len(), 1, "{better:#?}");
    assert_eq!((better[0].session_id, better[0].kind), (pinned_light, InputKind::Flat));
    assert_eq!(better[0].pinned, raw_flats, "the hint names the pin it would replace");
    assert!(
        matches!(
            better[0].better.iter().map(|offer| offer.target.input).collect::<Vec<_>>()[..],
            [InputRef::Master { master_id, .. }] if master_id == master
        ),
        "F2 is the better match for P: {better:#?}"
    );
    let restored = world.library.issues().await.unwrap();
    assert_eq!(
        issues_but_calibration(&restored),
        issues_but_calibration(&hidden),
        "a restore changes no library count and no other issue row"
    );
    assert_eq!(
        library_counts(&restored),
        [(IssueKind::NeedsTarget, 2)],
        "restore clears the waiting count and adds no library count"
    );
    assert_eq!(world.waiting().await, (Vec::new(), 0), "P is not waiting");
    assert!(
        restored
            .issues
            .iter()
            .all(|issue| !matches!(issue.owner, IssueOwner::Session { id } if id == pinned_light)),
        "a better match is no issue on P: {restored:#?}"
    );

    assert_eq!(
        world.library.hide_master(master).await.unwrap(),
        [waiting.id],
        "Hide releases the session that took the master"
    );
    assert_eq!(world.library.better_matches().await.unwrap(), [], "the hint for P is gone");
    assert_eq!(world.status().await.calibration.flat, pin, "P still keeps its pin");
    assert_eq!(
        world.library.issues().await.unwrap(),
        hidden,
        "hiding again restores the issue view exactly as it was while hidden"
    );
}

#[cfg(unix)]
/// The session holding the light frame at `path`, with its rig confirmed.
async fn confirmed_session(world: &World, path: &str) -> Session {
    let asset = world.asset(false, path).await.id;
    let session = world
        .catalog()
        .list_sessions(&SessionQuery::default())
        .await
        .unwrap()
        .into_iter()
        .map(|summary| summary.session)
        .find(|session| session.asset_ids.contains(&asset))
        .unwrap();
    world.catalog().confirm_equipment(&[expected_session(&session)], world.rig.id).await.unwrap();
    session
}

#[cfg(unix)]
fn pinned_master(state: &PinState) -> Option<Uuid> {
    match pinned(state) {
        Some((InputRef::Master { master_id, .. }, _)) => Some(master_id),
        _ => None,
    }
}

/// CAL-FR-14, CAL-AC-16, CAL-FR-16 (astro-plan-1dhpb): Add version on a master
/// flat lists both dated versions with no Latest and moves no pin; a session
/// ingested later pins the version closest to it; a dark takes versions too;
/// a master of another kind, channel, optical train or temperature is
/// refused; Hide and Restore act on every version.
#[cfg(unix)]
#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn adding_a_dated_version_moves_no_pin_and_hide_takes_the_whole_master() {
    const EARLY: &str = "2026-10-03/Ha_001.fits";
    const LATE: &str = "2026-10-06/Ha_001.fits";

    let world = world(false).await;
    world.ingest(true, &calibration()).await;
    world.ingest(false, &lights()).await;
    world.confirm_rig().await;
    world.library.match_pending_calibration().await.unwrap();
    let raw_pin = world.status().await.calibration.flat;

    let mut v1_meta = meta("FLAT", Some("Ha"), 2.0, "2026-10-02");
    v1_meta.stack_count = Some(30);
    let mut v2_meta = meta("FLAT", Some("Ha"), 2.0, "2026-10-06");
    v2_meta.stack_count = Some(30);
    let mut oiii_meta = meta("FLAT", Some("OIII"), 2.0, "2026-10-06");
    oiii_meta.stack_count = Some(30);
    let mut other_train = meta("FLAT", Some("Ha"), 2.0, "2026-10-06");
    other_train.stack_count = Some(30);
    other_train.focal_length_mm = Some(500.0);
    let dark_meta = |temperature: f64, day: &str| {
        let mut dark = meta("DARK", None, 300.0, &format!("2026-{day}"));
        dark.stack_count = Some(30);
        dark.set_temperature_c = Some(temperature);
        dark
    };
    let ids = Box::pin(adopt_masters(
        &world,
        &[
            ("stacks/v1/MasterFlat_Ha.fits", "masters/v1/MasterFlat_Ha.fits", v1_meta),
            ("stacks/v2/MasterFlat_Ha.fits", "masters/v2/MasterFlat_Ha.fits", v2_meta),
            ("stacks/v3/MasterFlat_OIII.fits", "masters/v3/MasterFlat_OIII.fits", oiii_meta),
            ("stacks/v4/MasterFlat_Ha.fits", "masters/v4/MasterFlat_Ha.fits", other_train),
            ("stacks/d1/MasterDark.fits", "masters/d1/MasterDark.fits", dark_meta(-10.0, "09-20")),
            ("stacks/d2/MasterDark.fits", "masters/d2/MasterDark.fits", dark_meta(-10.0, "10-05")),
            ("stacks/d3/MasterDark.fits", "masters/d3/MasterDark.fits", dark_meta(-5.0, "10-05")),
        ],
    ))
    .await;
    let (v1, v2, oiii, train) = (ids[0], ids[1], ids[2], ids[3]);
    let (d1, d2, warm) = (ids[4], ids[5], ids[6]);

    let darks = world.library.add_master_version(d1, d2).await.unwrap();
    let darks: Vec<_> = darks.iter().map(|version| version.id).collect();
    assert_eq!(darks, [d1, d2], "a dark master takes a dated version too");
    let refused = world.library.add_master_version(d1, warm).await.unwrap_err();
    assert!(
        matches!(&refused, LibraryError::InvalidInput(message) if message.contains("temperature")),
        "a dark of another set temperature is a new master: {refused:?}"
    );

    let mut early_lights = lights();
    early_lights.push((EARLY.into(), meta("LIGHT", Some("Ha"), 300.0, "2026-10-03")));
    world.ingest(false, &early_lights).await;
    let early = confirmed_session(&world, EARLY).await;
    world.library.match_pending_calibration().await.unwrap();
    let early_flat = || world.flat_of(early.id);
    assert_eq!(pinned_master(&early_flat().await), Some(v1), "3 Oct takes the 2 Oct master");
    let early_pin = early_flat().await;

    let versions = world.library.add_master_version(v1, v2).await.unwrap();
    let v1_ref = InputRef::Master { master_id: v1, revision: versions[0].revision };
    let listed: Vec<_> = versions.iter().map(|version| (version.id, version.version_of)).collect();
    assert_eq!(listed, [(v1, None), (v2, Some(v1))], "both dated versions, in capture order");
    assert_eq!(
        world.library.master_versions(v2).await.unwrap(),
        versions,
        "a version lists the record it belongs to"
    );
    assert_eq!(early_flat().await, early_pin, "adding a version moves no pin");
    assert_eq!(world.status().await.calibration.flat, raw_pin, "nor the raw-flat pin");

    let mut late_lights = early_lights.clone();
    late_lights.push((LATE.into(), meta("LIGHT", Some("Ha"), 300.0, "2026-10-06")));
    world.ingest(false, &late_lights).await;
    let late = confirmed_session(&world, LATE).await;
    world.library.match_pending_calibration().await.unwrap();
    let late_flat = world.flat_of(late.id).await;
    assert_eq!(pinned_master(&late_flat), Some(v2), "6 Oct takes the version of 6 Oct");
    assert_eq!(early_flat().await, early_pin, "the earlier session keeps v1");

    for (master, version, reason) in [
        (v1, oiii, "filter"),
        (v1, train, "optical train"),
        (v1, warm, "kind"),
        (v1, v2, "already belongs"),
        (v2, oiii, "is a version of"),
        (v1, v1, "itself"),
    ] {
        let refused = world.library.add_master_version(master, version).await.unwrap_err();
        assert!(
            matches!(&refused, LibraryError::InvalidInput(message) if message.contains(reason)),
            "{master} + {version}: {refused:?}"
        );
    }

    let preview = world.catalog().calibration_input_use(&v1_ref).await.unwrap();
    assert_eq!(
        preview.sessions.iter().copied().collect::<std::collections::BTreeSet<_>>(),
        [early.id, late.id].into_iter().collect(),
        "the confirmation for v1 lists the pin on v2 that Hide releases"
    );
    let released = world.library.hide_master(v2).await.unwrap();
    assert_eq!(
        released.iter().copied().collect::<std::collections::BTreeSet<_>>(),
        [early.id, late.id].into_iter().collect(),
        "Hide on a version hides the whole master and releases both sessions"
    );
    let hidden: Vec<_> =
        world.library.master_versions(v1).await.unwrap().iter().map(|v| v.hidden).collect();
    assert_eq!(hidden, [true, true], "every version is hidden");
    world.library.restore_master(v1).await.unwrap();
    let hidden: Vec<_> =
        world.library.master_versions(v1).await.unwrap().iter().map(|v| v.hidden).collect();
    assert_eq!(hidden, [false, false], "Restore brings every version back");
    assert_eq!(pinned_master(&early_flat().await), Some(v1), "3 Oct matches v1 again");

    assert_eq!(pinned_master(&world.flat_of(late.id).await), Some(v2), "6 Oct takes v2 again");
    hide_names_a_project_on_another_version(&world, &v1_ref, v2).await;
}

/// A Project whose recorded snapshot names only `other`, a version of
/// `record`'s master: the confirmation for `record` names it and Hide refuses.
#[cfg(unix)]
async fn hide_names_a_project_on_another_version(world: &World, record: &InputRef, other: Uuid) {
    use sqlx::Connection as _;
    // A Project whose recorded snapshot names only `other`.
    let project = Uuid::new_v4();
    let snapshot = serde_json::json!({
        "projectId": project,
        "appliedGeneration": null,
        "sessions": [{ "flat": { "masterId": other } }],
    });
    let mut conn = sqlx::sqlite::SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new().filename(&world.db),
    )
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO projects (id, name, revision, created_at, updated_at) \
         VALUES (?1, 'Late Ha', 1, '2026-10-20', '2026-10-20')",
    )
    .bind(project.to_string())
    .execute(&mut conn)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO project_snapshots (project_id, applied_generation, snapshot, taken_at) \
         VALUES (?1, NULL, ?2, '2026-10-20')",
    )
    .bind(project.to_string())
    .bind(snapshot.to_string())
    .execute(&mut conn)
    .await
    .unwrap();
    let preview = world.catalog().calibration_input_use(record).await.unwrap();
    let names: Vec<_> = preview.projects.iter().map(|used| used.name.as_str()).collect();
    assert_eq!(names, ["Late Ha"], "the confirmation names the Project on another version");
    let refused = world.library.hide_master(record.id()).await.unwrap_err();
    assert!(
        matches!(&refused, LibraryError::InvalidInput(message) if message.contains("Late Ha")),
        "{refused:?}"
    );
}

/// CAL-FR-14, LIB-FR-26 (astro-plan-1dhpb review): Add version refuses
/// settings neither master records (gain on darks, the optical train on
/// flats) and two masters whose camera model names several cameras.
#[cfg(unix)]
#[tokio::test]
async fn a_version_needs_known_settings_and_one_camera() {
    let world = world(false).await;
    world.ingest(true, &calibration()).await;
    let stacked = |kind: &str, filter: Option<&str>, exposure: f64, night: &str| {
        let mut master = meta(kind, filter, exposure, night);
        master.stack_count = Some(30);
        master
    };
    let no_gain =
        |night: &str| CaptureMetadata { gain: None, ..stacked("DARK", None, 300.0, night) };
    let no_train = |night: &str| CaptureMetadata {
        telescope: None,
        focal_length_mm: None,
        ..stacked("FLAT", Some("Ha"), 2.0, night)
    };
    let ids = Box::pin(adopt_masters(
        &world,
        &[
            ("stacks/g1/MasterDark.fits", "masters/g1/MasterDark.fits", no_gain("2026-09-20")),
            ("stacks/g2/MasterDark.fits", "masters/g2/MasterDark.fits", no_gain("2026-10-05")),
            ("stacks/t1/MasterFlat.fits", "masters/t1/MasterFlat.fits", no_train("2026-09-20")),
            ("stacks/t2/MasterFlat.fits", "masters/t2/MasterFlat.fits", no_train("2026-10-05")),
            (
                "stacks/c1/MasterDark.fits",
                "masters/c1/MasterDark.fits",
                stacked("DARK", None, 300.0, "2026-09-20"),
            ),
            (
                "stacks/c2/MasterDark.fits",
                "masters/c2/MasterDark.fits",
                stacked("DARK", None, 300.0, "2026-10-05"),
            ),
        ],
    ))
    .await;
    for (master, version, reason) in [(ids[0], ids[1], "gain"), (ids[2], ids[3], "optical train")] {
        let refused = world.library.add_master_version(master, version).await.unwrap_err();
        assert!(
            matches!(&refused, LibraryError::InvalidInput(message) if message.contains(reason)),
            "a missing {reason} is unknown, not a match: {refused:?}"
        );
    }

    // A second rig camera of the same model: neither master names its camera.
    let twin = Camera {
        id: Uuid::new_v4(),
        model: "ASI2600MM".into(),
        alias: Some("Second rig".into()),
        no_darks: false,
        no_bias: false,
        revision: 0,
    };
    let mut first = world.catalog().cameras().await.unwrap().remove(0);
    first.alias = Some("First rig".into());
    world.catalog().save_cameras(&[first, twin]).await.unwrap();
    let refused = world.library.add_master_version(ids[4], ids[5]).await.unwrap_err();
    assert!(
        matches!(&refused, LibraryError::InvalidInput(message) if message.contains("several cameras")),
        "two cameras of one model are not one master: {refused:?}"
    );
}

/// A library master of two Ha flat versions, v1 and v2, each pinned on one
/// project-less session (`early` on v1, `late` on v2), and a third master,
/// `held`, of its own.
#[cfg(unix)]
struct Versioned {
    v1: Uuid,
    v2: Uuid,
    held: Uuid,
    early: Uuid,
    late: Uuid,
}

#[cfg(unix)]
async fn versioned_flat(world: &World) -> Versioned {
    const EARLY: &str = "2026-10-03/Ha_001.fits";
    const LATE: &str = "2026-10-06/Ha_001.fits";
    world.ingest(true, &calibration()).await;
    world.ingest(false, &lights()).await;
    world.confirm_rig().await;
    let stacked = |night: &str| {
        let mut master = meta("FLAT", Some("Ha"), 2.0, night);
        master.stack_count = Some(30);
        master
    };
    let mut oiii = meta("FLAT", Some("OIII"), 2.0, "2026-10-06");
    oiii.stack_count = Some(30);
    let ids = Box::pin(adopt_masters(
        world,
        &[
            (
                "stacks/v1/MasterFlat_Ha.fits",
                "masters/v1/MasterFlat_Ha.fits",
                stacked("2026-10-02"),
            ),
            (
                "stacks/v2/MasterFlat_Ha.fits",
                "masters/v2/MasterFlat_Ha.fits",
                stacked("2026-10-06"),
            ),
            ("stacks/b/MasterFlat_OIII.fits", "masters/b/MasterFlat_OIII.fits", oiii),
        ],
    ))
    .await;
    let (v1, v2, held) = (ids[0], ids[1], ids[2]);
    world.library.add_master_version(v1, v2).await.unwrap();
    let mut nights = lights();
    nights.push((EARLY.into(), meta("LIGHT", Some("Ha"), 300.0, "2026-10-03")));
    nights.push((LATE.into(), meta("LIGHT", Some("Ha"), 300.0, "2026-10-06")));
    world.ingest(false, &nights).await;
    let early = confirmed_session(world, EARLY).await.id;
    let late = confirmed_session(world, LATE).await.id;
    world.library.match_pending_calibration().await.unwrap();
    assert_eq!(pinned_master(&world.flat_of(early).await), Some(v1));
    assert_eq!(pinned_master(&world.flat_of(late).await), Some(v2));
    Versioned { v1, v2, held, early, late }
}

/// An OS Trash stand-in that moves each entry into `bin`, and refuses as a
/// volume without OS Trash any entry whose path contains `no_trash`.
#[cfg(unix)]
struct BinTrash {
    bin: PathBuf,
    no_trash: Option<&'static str>,
}

#[cfg(unix)]
impl platevault_core::custody::trash::OsTrash for BinTrash {
    fn support(&self, entry: &Path, _size_bytes: u64) -> TrashSupport {
        match self.no_trash {
            Some(marker) if entry.to_string_lossy().contains(marker) => TrashSupport::Unsupported {
                reason: TrashUnsupported::NoTrash,
                detail: "this volume has no Trash".into(),
            },
            _ => TrashSupport::Supported,
        }
    }

    fn move_to_trash(&self, entry: &Path) -> Result<(), String> {
        std::fs::create_dir_all(&self.bin).map_err(|error| error.to_string())?;
        let name = entry.file_name().ok_or("an entry has a name")?;
        let parent = entry.parent().and_then(Path::file_name).ok_or("an entry has a folder")?;
        let into =
            self.bin.join(format!("{}-{}", parent.to_string_lossy(), name.to_string_lossy()));
        std::fs::rename(entry, into).map_err(|error| error.to_string())
    }
}

/// CAL-FR-17, CAL-AC-20 (astro_plan-it0ch): Move to Trash acts on the whole
/// master. Its review names each version's file with its identity and
/// SHA-256 and the sessions pinned to one; a file on a volume without OS
/// Trash stays with its version and pins; once every file moved, the master
/// leaves the library and its sessions need calibration again. A master a
/// Project uses is refused, naming that Project.
#[cfg(unix)]
#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn move_to_trash_moves_every_version_file_and_refuses_a_master_a_project_uses() {
    use persistence_library::MasterTrashOutcome;
    use sha2::{Digest, Sha256};

    let world = world(false).await;
    let Versioned { v1, v2, held, early, late } = versioned_flat(&world).await;

    let review = world.library.trash_master_review(v2).await.unwrap();
    assert_eq!(review.master_id, v1, "Move to Trash acts on the whole master");
    let root = &world.calibration.1;
    let listed: Vec<_> =
        review.files.iter().map(|file| (file.master_id, file.path.clone())).collect();
    assert_eq!(
        listed,
        [
            (v1, NativePath::from_path(&root.join("masters/v1/MasterFlat_Ha.fits"))),
            (v2, NativePath::from_path(&root.join("masters/v2/MasterFlat_Ha.fits"))),
        ],
        "the review names every version's file"
    );
    for file in &review.files {
        let bytes = std::fs::read(file.path.to_path_buf().unwrap()).unwrap();
        assert_eq!(file.sha256, format!("{:x}", Sha256::digest(&bytes)), "its SHA-256");
        assert_eq!(file.fingerprint.size_bytes, bytes.len() as u64, "its identity");
    }
    assert!(review.sessions.contains(&early) && review.sessions.contains(&late));
    let mut on_v1 = Vec::new();
    for session in &review.sessions {
        let pin = pinned_master(&world.flat_of(*session).await);
        assert!(pin == Some(v1) || pin == Some(v2), "the review lists only the master's pins");
        if pin == Some(v1) {
            on_v1.push(*session);
        }
    }

    let bin = world.captures.1.parent().unwrap().join("Bin");
    let partial = Arc::new(BinTrash { bin: bin.clone(), no_trash: Some("/v2/") });
    let report = world.library.trash_master(&review, partial).await.unwrap();
    let outcomes: Vec<_> = report
        .results
        .iter()
        .map(|result| (result.master_id, matches!(result.outcome, MasterTrashOutcome::Trashed)))
        .collect();
    assert_eq!(outcomes, [(v1, true), (v2, false)]);
    assert!(
        matches!(&report.results[1].outcome, MasterTrashOutcome::Kept { reason }
            if reason.code == ReasonCode::TrashUnsupported),
        "{:?}",
        report.results[1]
    );
    assert!(!report.master_removed, "a file that stays keeps its version");
    assert_eq!(report.released, on_v1, "only the moved file's pins are released");
    assert!(root.join("masters/v2/MasterFlat_Ha.fits").exists(), "it stays in place");
    assert!(!root.join("masters/v1/MasterFlat_Ha.fits").exists(), "v1 went to the Trash");
    assert!(bin.join("v1-MasterFlat_Ha.fits").exists());
    assert_eq!(pinned_master(&world.flat_of(late).await), Some(v2), "v2's pin stays");
    let left: Vec<_> = world.library.master_versions(v2).await.unwrap();
    let left: Vec<_> = left.iter().map(|version| (version.id, version.version_of)).collect();
    assert_eq!(left, [(v2, None)], "v2 holds the master");
    assert!(matches!(world.library.master_versions(v1).await, Err(LibraryError::NotFound(_))));

    let review = world.library.trash_master_review(v2).await.unwrap();
    assert_eq!(review.files.len(), 1);
    assert!(review.sessions.contains(&late));
    let trash = Arc::new(BinTrash { bin: bin.clone(), no_trash: None });
    let report = world.library.trash_master(&review, trash).await.unwrap();
    assert!(report.master_removed, "the master leaves the library");
    assert!(report.released.contains(&late));
    assert!(bin.join("v2-MasterFlat_Ha.fits").exists());
    assert!(matches!(world.library.master_versions(v2).await, Err(LibraryError::NotFound(_))));
    for session in [early, late] {
        assert_ne!(pinned_master(&world.flat_of(session).await), Some(v2));
        assert_ne!(pinned_master(&world.flat_of(session).await), Some(v1));
    }
    let listed = world.library.calibration_inputs(&InputQuery::default()).await.unwrap();
    assert!(
        listed.iter().all(|input| input.input.input().is_none_or(|input| input.id() != v2)),
        "nothing lists the master"
    );

    trash_names_a_project_that_uses_the_master(&world, held, &bin).await;
}

/// A Project whose recorded snapshot names `master`: Move to Trash refuses,
/// naming it, and moves nothing.
#[cfg(unix)]
async fn trash_names_a_project_that_uses_the_master(world: &World, master: Uuid, bin: &Path) {
    use sqlx::Connection as _;
    let project = Uuid::new_v4();
    let snapshot = serde_json::json!({
        "projectId": project,
        "appliedGeneration": null,
        "sessions": [{ "flat": { "masterId": master } }],
    });
    let mut conn = sqlx::sqlite::SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new().filename(&world.db),
    )
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO projects (id, name, revision, created_at, updated_at) \
         VALUES (?1, 'OIII Veil', 1, '2026-10-20', '2026-10-20')",
    )
    .bind(project.to_string())
    .execute(&mut conn)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO project_snapshots (project_id, applied_generation, snapshot, taken_at) \
         VALUES (?1, NULL, ?2, '2026-10-20')",
    )
    .bind(project.to_string())
    .bind(snapshot.to_string())
    .execute(&mut conn)
    .await
    .unwrap();
    let refused = world.library.trash_master_review(master).await.unwrap_err();
    assert!(
        matches!(&refused, LibraryError::InvalidInput(message) if message.contains("OIII Veil")),
        "{refused:?}"
    );
    assert!(world.calibration.1.join("masters/b/MasterFlat_OIII.fits").exists());
    assert!(!bin.join("b-MasterFlat_OIII.fits").exists());
}

/// An OS Trash stand-in that runs `hook` before each move, moves the entry
/// into `bin`, and then reports an OS error for an entry whose path contains
/// `fail_after`, as a move that took the file and failed afterwards.
#[cfg(unix)]
struct HookTrash {
    bin: PathBuf,
    hook: Box<dyn Fn() + Send + Sync>,
    fail_after: Option<&'static str>,
}

#[cfg(unix)]
impl platevault_core::custody::trash::OsTrash for HookTrash {
    fn support(&self, _entry: &Path, _size_bytes: u64) -> TrashSupport {
        TrashSupport::Supported
    }

    fn move_to_trash(&self, entry: &Path) -> Result<(), String> {
        (self.hook)();
        BinTrash { bin: self.bin.clone(), no_trash: None }.move_to_trash(entry)?;
        match self.fail_after {
            Some(marker) if entry.to_string_lossy().contains(marker) => {
                Err("input/output error after the move".into())
            }
            _ => Ok(()),
        }
    }
}

#[cfg(unix)]
async fn raw_catalog(world: &World) -> sqlx::sqlite::SqliteConnection {
    use sqlx::Connection as _;
    sqlx::sqlite::SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new()
            .filename(&world.db)
            .busy_timeout(std::time::Duration::from_secs(10)),
    )
    .await
    .unwrap()
}

#[cfg(unix)]
async fn insert_project(conn: &mut sqlx::sqlite::SqliteConnection, name: &str) -> Uuid {
    let project = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO projects (id, name, revision, created_at, updated_at) \
         VALUES (?1, ?2, 1, '2026-10-20', '2026-10-20')",
    )
    .bind(project.to_string())
    .bind(name)
    .execute(&mut *conn)
    .await
    .unwrap();
    project
}

/// Record a snapshot of `project` that names `master`: a Project now uses it.
#[cfg(unix)]
async fn snapshot_naming(
    conn: &mut sqlx::sqlite::SqliteConnection,
    project: Uuid,
    master: Uuid,
) -> Result<(), String> {
    let snapshot = serde_json::json!({
        "projectId": project,
        "appliedGeneration": null,
        "sessions": [{ "flat": { "masterId": master } }],
    });
    sqlx::query(
        "INSERT INTO project_snapshots (project_id, applied_generation, snapshot, taken_at) \
         VALUES (?1, NULL, ?2, '2026-10-20')",
    )
    .bind(project.to_string())
    .bind(snapshot.to_string())
    .execute(&mut *conn)
    .await
    .map(|_| ())
    .map_err(|error| error.to_string())
}

/// CAL-FR-17 (astro_plan-it0ch review 1): a file changed after review
/// refuses the whole move, even when another version comes first; nothing
/// moves, no pin is released, and no reservation is left behind.
#[cfg(unix)]
#[tokio::test]
async fn move_to_trash_refuses_the_whole_master_when_a_later_file_changed() {
    let world = world(false).await;
    let Versioned { v1, v2, early, late, .. } = versioned_flat(&world).await;
    let review = world.library.trash_master_review(v1).await.unwrap();
    let root = &world.calibration.1;
    std::fs::write(root.join("masters/v2/MasterFlat_Ha.fits"), b"changed after review").unwrap();

    let bin = world.captures.1.parent().unwrap().join("Bin");
    let trash = Arc::new(BinTrash { bin: bin.clone(), no_trash: None });
    let refused = world.library.trash_master(&review, trash).await.unwrap_err();
    assert!(matches!(refused, LibraryError::Conflict { id, .. } if id == v2), "{refused:?}");
    assert!(root.join("masters/v1/MasterFlat_Ha.fits").exists(), "nothing moved");
    assert!(!bin.exists(), "nothing reached the Trash");
    assert_eq!(pinned_master(&world.flat_of(early).await), Some(v1));
    assert_eq!(pinned_master(&world.flat_of(late).await), Some(v2));
    let mut conn = raw_catalog(&world).await;
    let project = insert_project(&mut conn, "Ha Heart").await;
    snapshot_naming(&mut conn, project, v1).await.expect("the refusal holds nothing reserved");
}

/// STO-FR-05 (astro_plan-it0ch review 2): a file the OS Trash took before
/// reporting an error is uncertain, never kept, and the catalog keeps its
/// version and pin; the version the OS Trash took cleanly leaves the library.
#[cfg(unix)]
#[tokio::test]
async fn move_to_trash_reports_a_file_gone_after_an_os_error_as_uncertain() {
    use persistence_library::MasterTrashOutcome;
    let world = world(false).await;
    let Versioned { v1, v2, early, late, .. } = versioned_flat(&world).await;
    let review = world.library.trash_master_review(v1).await.unwrap();
    let bin = world.captures.1.parent().unwrap().join("Bin");
    let trash =
        Arc::new(HookTrash { bin: bin.clone(), hook: Box::new(|| ()), fail_after: Some("/v1/") });
    let report = world.library.trash_master(&review, trash).await.unwrap();
    assert!(
        matches!(&report.results[0].outcome, MasterTrashOutcome::Uncertain { reason }
            if reason.code == ReasonCode::TrashFailed),
        "{:?}",
        report.results[0]
    );
    assert_eq!(report.results[1].outcome, MasterTrashOutcome::Trashed);
    assert!(!report.master_removed, "an uncertain file keeps its version");
    assert_eq!(report.released, [late]);
    assert!(bin.join("v1-MasterFlat_Ha.fits").exists());
    assert_eq!(pinned_master(&world.flat_of(early).await), Some(v1), "v1's pin stays");
    let left: Vec<_> = world.library.master_versions(v1).await.unwrap();
    assert_eq!(left.iter().map(|version| version.id).collect::<Vec<_>>(), [v1]);
    assert!(left.iter().all(|version| version.id != v2));
}

/// CAL-FR-17 (astro_plan-it0ch review 3): while the files move, the master's
/// versions are reserved, so no Project starts to use one; a reservation that
/// lapsed during the move clears no pin and reports the moves uncertain.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn move_to_trash_reserves_the_master_against_new_project_use_while_it_moves() {
    use persistence_library::MasterTrashOutcome;
    use std::sync::Mutex;
    let world = world(false).await;
    let Versioned { v1, v2, early, late, held } = versioned_flat(&world).await;
    let project = insert_project(&mut raw_catalog(&world).await, "Ha Heart").await;
    let review = world.library.trash_master_review(v1).await.unwrap();
    let bin = world.captures.1.parent().unwrap().join("Bin");
    let attempts = Arc::new(Mutex::new(Vec::new()));
    let (seen, handle, db) =
        (Arc::clone(&attempts), tokio::runtime::Handle::current(), world.db.clone());
    let hook = move || {
        let attempt = handle.block_on(async {
            use sqlx::Connection as _;
            let mut conn = sqlx::sqlite::SqliteConnection::connect_with(
                &sqlx::sqlite::SqliteConnectOptions::new().filename(&db),
            )
            .await
            .unwrap();
            snapshot_naming(&mut conn, project, v1).await
        });
        seen.lock().unwrap().push(attempt);
    };
    let trash = Arc::new(HookTrash { bin: bin.clone(), hook: Box::new(hook), fail_after: None });
    let report = world.library.trash_master(&review, trash).await.unwrap();
    let attempts = attempts.lock().unwrap().clone();
    assert_eq!(attempts.len(), 2);
    assert!(
        attempts.iter().all(|attempt| attempt.as_ref().is_err_and(|error| error.contains("Trash"))),
        "{attempts:?}"
    );
    assert!(report.master_removed);
    let mut conn = raw_catalog(&world).await;
    let named: i64 =
        sqlx::query_scalar("SELECT count(*) FROM project_snapshots WHERE project_id = ?1")
            .bind(project.to_string())
            .fetch_one(&mut conn)
            .await
            .unwrap();
    assert_eq!(named, 0, "no Project took the master while it moved");
    for session in [early, late] {
        assert_ne!(pinned_master(&world.flat_of(session).await), Some(v1));
        assert_ne!(pinned_master(&world.flat_of(session).await), Some(v2));
    }

    // A reservation that lapsed mid-move (a restart clears them) clears no pin.
    let review = world.library.trash_master_review(held).await.unwrap();
    let db = world.db.clone();
    let handle = tokio::runtime::Handle::current();
    let lapse = move || {
        handle.block_on(async {
            use sqlx::Connection as _;
            let mut conn = sqlx::sqlite::SqliteConnection::connect_with(
                &sqlx::sqlite::SqliteConnectOptions::new().filename(&db),
            )
            .await
            .unwrap();
            sqlx::query("DELETE FROM master_trash_reservations").execute(&mut conn).await.unwrap();
        });
    };
    let trash = Arc::new(HookTrash { bin: bin.clone(), hook: Box::new(lapse), fail_after: None });
    let report = world.library.trash_master(&review, trash).await.unwrap();
    assert!(
        matches!(&report.results[0].outcome, MasterTrashOutcome::Uncertain { reason }
            if reason.code == ReasonCode::Interrupted),
        "{:?}",
        report.results[0]
    );
    assert!(!report.master_removed && report.released.is_empty());
    assert!(world.library.master_versions(held).await.is_ok(), "the catalog keeps the version");
}

/// CAL-AC-20 (astro_plan-it0ch review 4): a discarded View's entries are
/// history, not use; a live View that places a master still refuses it.
#[cfg(unix)]
#[tokio::test]
async fn move_to_trash_counts_a_live_view_not_a_discarded_one() {
    let world = world(false).await;
    let Versioned { v1, held, .. } = versioned_flat(&world).await;
    let mut conn = raw_catalog(&world).await;
    for sql in [
        "PRAGMA foreign_keys = OFF",
        "DROP TRIGGER view_manifests_built_by_apply",
        "DROP TRIGGER view_manifest_entries_built_insert",
    ] {
        sqlx::query(sql).execute(&mut conn).await.unwrap();
    }
    for (name, master, state, installed_at) in [
        ("Discarded Veil", v1, "discarded", None),
        ("Live Veil", held, "installed", Some("2026-10-20")),
    ] {
        let project = insert_project(&mut conn, name).await;
        sqlx::query(
            "INSERT INTO view_manifests (project_id, generation, state, operation_id, \
             desired_revision, mode, basis, created_at, installed_at) \
             VALUES (?1, 1, ?2, ?3, 1, 'symlinks', '{\"mode\":\"symlinks\"}', '2026-10-20', ?4)",
        )
        .bind(project.to_string())
        .bind(state)
        .bind(Uuid::new_v4().to_string())
        .bind(installed_at)
        .execute(&mut conn)
        .await
        .unwrap();
        let sha = "a".repeat(64);
        let entry = serde_json::json!({ "seq": 0, "sourceSha256": sha, "placement": { "kind": "symlink" } });
        sqlx::query(
            "INSERT INTO view_manifest_entries (project_id, generation, seq, path_key, input, \
             placement, master_id, source_sha256, entry) \
             VALUES (?1, 1, 0, CAST('Flat/MasterFlat.fits' AS BLOB), 'flat', 'symlink', ?2, ?3, ?4)",
        )
        .bind(project.to_string())
        .bind(master.to_string())
        .bind(&sha)
        .bind(entry.to_string())
        .execute(&mut conn)
        .await
        .unwrap();
    }
    let review = world.library.trash_master_review(v1).await;
    assert!(review.is_ok(), "a discarded View places nothing: {review:?}");
    let refused = world.library.trash_master_review(held).await.unwrap_err();
    assert!(
        matches!(&refused, LibraryError::InvalidInput(message) if message.contains("Live Veil")),
        "{refused:?}"
    );
}

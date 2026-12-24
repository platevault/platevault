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
//! Spec 068 regression tests (astro_plan-9rh9k): a confirmation changes no
//! evidence and no other session (CAL-AC-03), another optical train's flat is
//! never offered (CAL-AC-14), an intake split by rotation matches each half
//! on its own angle (CAL-AC-31), a reassignment replaces a camera-default No
//! (CAL-FR-22), a rematch never overrides a reassigned pin, and a saved flat
//! rotation limit is what the next ingestion matches with (CAL-AC-32).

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
        // A `/same-day/<set>/` folder splits one night into sets, as two
        // adopted versions of the same day would be.
        let path = asset.relative_path.display();
        let split = path.split("/same-day/").nth(1).and_then(|rest| rest.split('/').next());
        let mut key = format!(
            "capture-v1|type={}|night={}@date-loc-noon|filter={}|exposure_s={}|camera={}",
            m.image_type.as_deref().unwrap_or("?").to_lowercase(),
            night.unwrap_or_default(),
            m.filter.as_deref().unwrap_or("?"),
            m.exposure_seconds.map_or_default(|v| v.to_string()),
            m.camera.as_deref().unwrap_or("?"),
        );
        if let Some(set) = split {
            key = format!("{key}|set={set}");
        }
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
        color_kind: None,
        pixel_size_um: None,
        sensor_width_px: None,
        sensor_height_px: None,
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
        self.status_of(self.light().await.id).await
    }

    async fn status_of(&self, session: Uuid) -> SessionCalibrationStatus {
        self.catalog().session_calibration(session, InventoryProbe::default()).await.unwrap()
    }

    /// The flat pin state of `session`.
    #[cfg(unix)]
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

/// The (before, after) pin states recorded for `kind` of `session`, in order.
async fn history(world: &World, session: Uuid, kind: InputKind) -> Vec<(PinState, PinState)> {
    use sqlx::Connection as _;
    let mut conn = sqlx::sqlite::SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new().filename(&world.db),
    )
    .await
    .unwrap();
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT before_pin, after_pin FROM session_calibration_history \
         WHERE session_id = ?1 AND kind = ?2 ORDER BY sequence",
    )
    .bind(session.to_string())
    .bind(kind.as_str())
    .fetch_all(&mut conn)
    .await
    .unwrap();
    rows.iter()
        .map(|(before, after)| {
            (serde_json::from_str(before).unwrap(), serde_json::from_str(after).unwrap())
        })
        .collect()
}

/// Who made each recorded change to `kind` of `session`, in order.
async fn actors(world: &World, session: Uuid, kind: InputKind) -> Vec<String> {
    use sqlx::Connection as _;
    let mut conn = sqlx::sqlite::SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new().filename(&world.db),
    )
    .await
    .unwrap();
    sqlx::query_scalar(
        "SELECT actor FROM session_calibration_history \
         WHERE session_id = ?1 AND kind = ?2 ORDER BY sequence",
    )
    .bind(session.to_string())
    .bind(kind.as_str())
    .fetch_all(&mut conn)
    .await
    .unwrap()
}

#[cfg(unix)]
const MASTER_SOURCE: &str = "stacks/master_flat_Ha.fits";
#[cfg(unix)]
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
        .register_location(NativePath::from_path(&stacks), "Stacks".into(), LocationRole::Captures)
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
#[cfg(unix)]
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

/// The criteria a suggestion leaves unknown.
fn unknown(state: &PinState) -> Vec<CriterionId> {
    let target = state.target().expect("an offered target");
    target
        .evaluation
        .criteria
        .iter()
        .filter(|row| row.verdict == Verdict::Unknown)
        .map(|row| row.criterion)
        .collect()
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
        matches!(&refused, LibraryError::MasterRefused { message, .. } if message.contains("Late Ha")),
        "{refused:?}"
    );
}

// ── Move to Trash of a whole library master (CAL-FR-17, CAL-AC-20) ──────────
/// A stand-in OS Trash: it moves an entry into a private bin, except one
/// whose file name `refuse` names.
#[cfg(unix)]
struct BinTrash {
    bin: PathBuf,
    refuse: Option<&'static str>,
    moved: std::sync::Mutex<Vec<PathBuf>>,
}

#[cfg(unix)]
impl BinTrash {
    fn new(dir: &Path, refuse: Option<&'static str>) -> Arc<Self> {
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        Arc::new(Self { bin, refuse, moved: std::sync::Mutex::default() })
    }
}

#[cfg(unix)]
impl platevault_core::custody::trash::OsTrash for BinTrash {
    fn support(&self, _entry: &Path, _size_bytes: u64) -> TrashSupport {
        TrashSupport::Supported
    }

    fn move_to_trash(
        &self,
        entry: &Path,
        _reviewed: &dyn Fn(&std::path::Path) -> bool,
    ) -> Result<(), platevault_core::custody::trash::MoveRefused> {
        if self.refuse.is_some_and(|name| entry.to_string_lossy().contains(name)) {
            return Err("the Trash refused the item".into());
        }
        let mut moved = self.moved.lock().unwrap();
        moved.push(entry.to_path_buf());
        std::fs::rename(entry, self.bin.join(moved.len().to_string()))
            .map_err(|error| error.to_string().into())
    }
}

/// Two dated versions of one Ha flat master (`v1`, `v2`), each pinned on one
/// session: `early` (3 Oct) on v1, `late` (6 Oct) on v2.
#[cfg(unix)]
async fn trash_world() -> (World, Uuid, Uuid, Session, Session) {
    const EARLY: &str = "2026-10-03/Ha_001.fits";
    const LATE: &str = "2026-10-06/Ha_001.fits";
    let world = world(false).await;
    world.ingest(true, &calibration()).await;
    let mut all = lights();
    all.push((EARLY.into(), meta("LIGHT", Some("Ha"), 300.0, "2026-10-03")));
    all.push((LATE.into(), meta("LIGHT", Some("Ha"), 300.0, "2026-10-06")));
    world.ingest(false, &all).await;
    let mut v1_meta = meta("FLAT", Some("Ha"), 2.0, "2026-10-02");
    v1_meta.stack_count = Some(30);
    let mut v2_meta = meta("FLAT", Some("Ha"), 2.0, "2026-10-06");
    v2_meta.stack_count = Some(30);
    let ids = Box::pin(adopt_masters(
        &world,
        &[
            ("stacks/v1/MasterFlat_Ha.fits", "masters/v1/MasterFlat_Ha.fits", v1_meta),
            ("stacks/v2/MasterFlat_Ha.fits", "masters/v2/MasterFlat_Ha.fits", v2_meta),
        ],
    ))
    .await;
    world.library.add_master_version(ids[0], ids[1]).await.unwrap();
    let early = confirmed_session(&world, EARLY).await;
    let late = confirmed_session(&world, LATE).await;
    world.library.match_pending_calibration().await.unwrap();
    assert_eq!(pinned_master(&world.flat_of(early.id).await), Some(ids[0]));
    assert_eq!(pinned_master(&world.flat_of(late.id).await), Some(ids[1]));
    (world, ids[0], ids[1], early, late)
}

#[cfg(unix)]
fn master_file(world: &World, version: &str) -> PathBuf {
    world.calibration.1.join(format!("masters/{version}/MasterFlat_Ha.fits"))
}

/// The same frames as [`meta`] with a DATE-OBS (UTC) as well as the local date.
fn meta_at(image_type: &str, night: &str, date_obs: &str) -> CaptureMetadata {
    let filter = (image_type == "LIGHT").then_some("Ha");
    let exposure = if image_type == "LIGHT" || image_type == "DARK" { 300.0 } else { 2.0 };
    CaptureMetadata { date_obs: Some(date_obs.into()), ..meta(image_type, filter, exposure, night) }
}

#[path = "session_calibration/part_01.rs"]
mod part_01;

#[path = "session_calibration/part_02.rs"]
mod part_02;

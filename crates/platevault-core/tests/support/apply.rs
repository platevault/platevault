// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Shared world for the F4 Apply tests (spec 069; astro-plan-y1zq7): Project
//! 'NGC 7000' with one group on the `RedCat`, its Ha and OIII light sessions
//! of 12 and 13 Oct 2026 Usable, reviewed and held with their copies, each
//! pinned to its night's raw flats and the 300 s raw darks, bias No, and the
//! empty processing location `Work/Processing`. A third Ha session of
//! 14 Oct at gain 0 is catalogued but not held. Every file is real; the F4
//! desired state is written as the membership writer would.
//! Included with `#[path = "support/apply.rs"] mod apply_support;`.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use persistence_library::SourceProbe;
use platevault_core::apply::Unattended;
use platevault_core::library::{InventoryProbe, Library};
use platevault_core::*;
use sha2::{Digest, Sha256};
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use sqlx::Connection;
use uuid::Uuid;

pub const AT: &str = "2026-10-16T08:00:00Z";
pub const HA: [&str; 2] = ["2026-10-12/Light_001.fits", "2026-10-12/Light_002.fits"];
pub const OIII: [&str; 2] = ["2026-10-13/Light_001.fits", "2026-10-13/Light_002.fits"];
pub const HA_GAIN_0: &str = "2026-10-14/Ha_001.fits";
pub const DARKS: [&str; 2] = ["darks/Dark_300s_001.fits", "darks/Dark_300s_002.fits"];
pub const HA_FLATS: [&str; 2] = ["flats/Ha/Flat_Ha_001.fits", "flats/Ha/Flat_Ha_002.fits"];
pub const OIII_FLATS: [&str; 2] =
    ["flats/OIII/Flat_OIII_001.fits", "flats/OIII/Flat_OIII_002.fits"];
pub const PROJECT: &str = "NGC 7000";

pub fn meta(
    kind: &str,
    filter: Option<&str>,
    exposure: f64,
    gain: f64,
    night: &str,
) -> CaptureMetadata {
    CaptureMetadata {
        image_type: Some(kind.into()),
        filter: filter.map(str::to_owned),
        exposure_seconds: Some(exposure),
        camera: Some("ASI2600MM".into()),
        telescope: Some("RedCat 51".into()),
        focal_length_mm: Some(250.0),
        gain: Some(gain),
        offset: Some(50),
        width: Some(6248),
        height: Some(4176),
        binning_x: Some(1),
        binning_y: Some(1),
        date_local: Some(format!("{night}T22:00:00")),
        ..CaptureMetadata::default()
    }
}

pub fn lights() -> Vec<(String, CaptureMetadata)> {
    let mut frames: Vec<(String, CaptureMetadata)> = HA
        .iter()
        .map(|path| ((*path).to_owned(), meta("LIGHT", Some("Ha"), 300.0, 100.0, "2026-10-12")))
        .collect();
    frames.extend(
        OIII.iter().map(|path| {
            ((*path).to_owned(), meta("LIGHT", Some("OIII"), 300.0, 100.0, "2026-10-13"))
        }),
    );
    frames.push((HA_GAIN_0.to_owned(), meta("LIGHT", Some("Ha"), 300.0, 0.0, "2026-10-14")));
    frames
}

pub fn calibration_frames() -> Vec<(String, CaptureMetadata)> {
    let mut frames = Vec::new();
    for path in DARKS {
        frames.push((path.to_owned(), meta("DARK", None, 300.0, 100.0, "2026-10-12")));
    }
    for path in HA_FLATS {
        frames.push((path.to_owned(), meta("FLAT", Some("Ha"), 2.0, 100.0, "2026-10-12")));
    }
    for path in OIII_FLATS {
        frames.push((path.to_owned(), meta("FLAT", Some("OIII"), 2.0, 100.0, "2026-10-13")));
    }
    frames
}

/// One session per type, night, filter, exposure and gain.
pub fn group_by_night(assets: &[Asset]) -> GroupingResult {
    let mut sessions: BTreeMap<String, Vec<Uuid>> = BTreeMap::new();
    for asset in assets {
        let m = &asset.effective;
        let night = m.date_local.as_deref().map(|date| date.get(..10).unwrap_or(date).to_owned());
        let key = format!(
            "capture-v1|type={}|night={}@date-loc-noon|filter={}|exposure_s={}|gain={}",
            m.image_type.as_deref().unwrap_or("?").to_lowercase(),
            night.unwrap_or_default(),
            m.filter.as_deref().unwrap_or("?"),
            m.exposure_seconds.map_or_default(|v| v.to_string()),
            m.gain.map_or_default(|v| v.to_string()),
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

/// A primary FITS header unique to `relative`.
fn fits(relative: &str, metadata: &CaptureMetadata) -> Vec<u8> {
    let mut cards = vec![
        "SIMPLE  =                    T".to_owned(),
        "BITPIX  =                    8".to_owned(),
        "NAXIS   =                    0".to_owned(),
    ];
    if let Some(kind) = &metadata.image_type {
        cards.push(format!("IMAGETYP= '{kind:<8}'"));
    }
    if let Some(filter) = &metadata.filter {
        cards.push(format!("FILTER  = '{filter:<8}'"));
    }
    cards.push(format!("COMMENT {relative}"));
    cards.push("END".to_owned());
    let mut bytes: Vec<u8> =
        cards.iter().flat_map(|card| format!("{card:<80}").into_bytes()).collect();
    bytes.resize(2880, b' ');
    bytes
}

pub async fn scan(
    library: &Library,
    location: &Location,
    root: &Path,
    frames: &[(String, CaptureMetadata)],
) {
    let files: Vec<(String, CaptureMetadata, Vec<u8>)> = frames
        .iter()
        .map(|(relative, metadata)| (relative.clone(), metadata.clone(), fits(relative, metadata)))
        .collect();
    scan_files(library, location, root, &files).await;
}

/// Write each frame's bytes and scan them in with the metadata their header
/// is read as; a `.xisf` file is an XISF image, a `.cr2` one a format no
/// header reader takes, anything else FITS. A file that already holds its
/// bytes is left as it is, as a rescan finds it.
pub async fn scan_files(
    library: &Library,
    location: &Location,
    root: &Path,
    frames: &[(String, CaptureMetadata, Vec<u8>)],
) {
    let catalog = library.catalog();
    let mut files = Vec::new();
    for (relative, metadata, bytes) in frames {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        if fs::read(&path).ok().as_deref() != Some(bytes.as_slice()) {
            fs::write(&path, bytes).unwrap();
        }
        let format = match Path::new(relative).extension().and_then(|ext| ext.to_str()) {
            Some("xisf") => ImageFormat::Xisf,
            Some("cr2") => ImageFormat::Unsupported,
            _ => ImageFormat::Fits,
        };
        files.push(ScanFile {
            relative_path: NativePath::from_path(Path::new(relative)),
            fingerprint: InventoryProbe::default().fingerprint(&path).unwrap(),
            format,
            metadata: metadata.clone(),
        });
    }
    let operation = catalog.begin_scan(location.id, None).await.unwrap();
    let identity = InventoryProbe::default().root_identity(location).unwrap();
    let count = files.len() as u64;
    let progress =
        ScanProgress { discovered: count, metadata_read: count, ..ScanProgress::default() };
    let batch = ScanBatch { files: files.clone(), issues: Vec::new(), progress: progress.clone() };
    catalog.apply_scan_batch(operation.id, &identity, &batch, group_by_night).await.unwrap();
    let observation = ScanObservation {
        location_id: location.id,
        root_identity: identity,
        incomplete_scopes: Vec::new(),
        files,
        issues: Vec::new(),
        complete_scopes: vec![NativePath::from_path(Path::new(""))],
        progress,
        state: ScanState::Completed,
    };
    let finished = catalog
        .finish_scan(
            operation.id,
            &observation,
            |location| InventoryProbe::default().root_identity(location),
            group_by_night,
        )
        .await
        .unwrap();
    assert_eq!(finished.state, ScanState::Completed);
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

fn target() -> TargetCandidate {
    TargetCandidate {
        id: Uuid::new_v4(),
        designation: "NGC 7000".into(),
        aliases: vec![TargetAlias {
            text: "NGC 7000".into(),
            normalized: "ngc 7000".into(),
            kind: "designation".into(),
            provenance: Provenance::User,
        }],
        common_name: None,
        object_type: "nebula".into(),
        coordinates: Some(SkyCoordinates { ra_deg: 314.75, dec_deg: 44.33, frame: "ICRS".into() }),
        provenance: Provenance::User,
        provider_id: None,
        angular_size: None,
        catalogues: Vec::new(),
    }
}

fn expected_session(session: &Session) -> ExpectedSession {
    ExpectedSession {
        session_id: session.id,
        grouping_revision: session.grouping_revision,
        decision_revision: session.decision_revision,
    }
}

/// Records what the control saw.
#[derive(Default)]
pub struct Recorder {
    pub cancel: std::sync::atomic::AtomicBool,
    pub stop_at: std::sync::Mutex<Option<ApplyPhase>>,
    pub waited: std::sync::atomic::AtomicBool,
}

impl platevault_core::apply::ApplyControl for Recorder {
    fn canceled(&self) -> bool {
        self.cancel.load(std::sync::atomic::Ordering::SeqCst)
    }
    fn interrupted(&self, phase: ApplyPhase) -> bool {
        *self.stop_at.lock().unwrap() == Some(phase)
    }
    fn waiting(&self, held: Option<&Path>) {
        if held.is_some() {
            self.waited.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }
}

/// Bounds a wait for something a background Apply must reach; exceeding it
/// fails the test instead of hanging it.
pub const PATIENCE: std::time::Duration = std::time::Duration::from_secs(180);

/// Holds a background Apply once `at` is recorded, until the test lets it
/// go: [`Gate::at`] returns the gate, the receiver that hears it arrive and
/// the sender that lets it go. Needs a multi-thread runtime.
pub struct Gate {
    at: ApplyPhase,
    arrived: std::sync::mpsc::Sender<()>,
    release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
}

impl Gate {
    pub fn at(
        at: ApplyPhase,
    ) -> (Self, std::sync::mpsc::Receiver<()>, std::sync::mpsc::Sender<()>) {
        let (arrived, arrival) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel();
        (Self { at, arrived, release: std::sync::Mutex::new(released) }, arrival, release)
    }
}

impl platevault_core::apply::ApplyControl for Gate {
    fn interrupted(&self, phase: ApplyPhase) -> bool {
        if phase == self.at {
            let _ = self.arrived.send(());
            let release = self.release.lock().unwrap();
            tokio::task::block_in_place(|| release.recv_timeout(PATIENCE))
                .expect("the test lets the Apply go");
        }
        false
    }
}

pub struct World {
    pub temp: tempfile::TempDir,
    pub db: PathBuf,
    pub library: Arc<Library>,
    pub captures: Location,
    pub calibration: Location,
    /// `Work/Processing`, canonical.
    pub parent: PathBuf,
    pub project: Uuid,
    pub group: Uuid,
    pub rig: Uuid,
}

/// The world with the Ha and OIII sessions held, the View in `mode`.
pub async fn world(mode: ViewMode) -> World {
    world_at(mode, Path::new("Astro-T7/Calibration")).await
}

/// The world with the Calibration location at `calibration` under the
/// temporary folder, which may be a name that isn't valid text.
pub async fn world_at(mode: ViewMode, calibration: &Path) -> World {
    world_in(mode, calibration, Path::new("Work/Processing")).await
}

/// The world with the Calibration location at `calibration` and the
/// processing location at `processing`, both under the temporary folder and
/// either of which may be a name that isn't valid text.
pub async fn world_in(mode: ViewMode, calibration: &Path, processing: &Path) -> World {
    let world = catalogued_at(mode, calibration, processing).await;
    world.hold(HA[0]).await;
    world.hold(OIII[0]).await;
    world
}

/// The world with no session held yet.
pub async fn catalogued(mode: ViewMode) -> World {
    catalogued_at(mode, Path::new("Astro-T7/Calibration"), Path::new("Work/Processing")).await
}

/// A scratch directory under the home folder. The OS temp dir on macOS
/// (`/private/var/folders`) is a refused processing parent, so tests that
/// pass their scratch path through a folder check can't live there.
pub fn home_tempdir() -> tempfile::TempDir {
    let home = std::env::home_dir().expect("home folder");
    tempfile::Builder::new().prefix("platevault-test-").tempdir_in(home).expect("temp dir")
}

async fn catalogued_at(mode: ViewMode, calibration: &Path, processing: &Path) -> World {
    let temp = home_tempdir();
    let db = temp.path().join("library.sqlite");
    let library = Library::open(&db, None).await.unwrap();
    let mut locations = Vec::new();
    for (name, role) in [
        (Path::new("Astro-T7/Captures"), LocationRole::Captures),
        (calibration, LocationRole::Calibration),
    ] {
        let root = temp.path().join(name);
        fs::create_dir_all(&root).unwrap();
        let root = fs::canonicalize(root).unwrap();
        let location = library
            .register_location(
                NativePath::from_path(&root),
                name.to_string_lossy().into_owned(),
                role,
            )
            .await
            .unwrap();
        locations.push((location, root));
    }
    scan(&library, &locations[0].0, &locations[0].1, &lights()).await;
    scan(&library, &locations[1].0, &locations[1].1, &calibration_frames()).await;
    let parent = temp.path().join(processing);
    fs::create_dir_all(&parent).unwrap();
    let parent = fs::canonicalize(parent).unwrap();
    let catalog = library.catalog();
    let ngc = catalog.save_target(&target(), None).await.unwrap();
    let redcat = catalog.save_equipment(&rig(), None).await.unwrap();
    let project = catalog
        .create_project(&ProjectInput {
            name: PROJECT.into(),
            notes: None,
            subjects: vec![SubjectInput { target_id: ngc.candidate.id, name: None }],
            rig_ids: vec![redcat.id],
            goals: Vec::new(),
        })
        .await
        .unwrap();
    let world = World {
        temp,
        db,
        library: Arc::clone(&library),
        captures: locations[0].0.clone(),
        calibration: locations[1].0.clone(),
        parent,
        project: project.id,
        group: Uuid::new_v4(),
        rig: redcat.id,
    };
    for path in [HA[0], OIII[0], HA_GAIN_0] {
        let session = world.session_of(&world.captures, path).await;
        catalog.associate_target(&[expected_session(&session)], ngc.candidate.id).await.unwrap();
        let session = world.session_of(&world.captures, path).await;
        catalog.confirm_equipment(&[expected_session(&session)], redcat.id).await.unwrap();
    }
    let parent_json = serde_json::to_string(&NativePath::from_path(&world.parent)).unwrap();
    let mode = serde_json::to_value(mode).unwrap().as_str().unwrap().to_owned();
    world
        .sql(
            "UPDATE projects SET processing_parent = ?2, view_mode = ?3 WHERE id = ?1",
            &[&world.project.to_string(), &parent_json, &mode],
        )
        .await;
    world
        .sql(
            "INSERT INTO project_groups (id, project_id, rig_id, name, name_key, panel, origin, \
             optics, position, created_at) VALUES (?1, ?2, ?3, 'RedCat', 'redcat', 0, 'framing', \
             '{\"cameraId\":null,\"focalLengthMm\":\"250\",\"reducer\":null}', 0, ?4)",
            &[&world.group.to_string(), &world.project.to_string(), &world.rig.to_string(), AT],
        )
        .await;
    world
}

impl World {
    pub fn catalog(&self) -> &persistence_library::Catalog {
        self.library.catalog()
    }

    pub async fn conn(&self) -> SqliteConnection {
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&self.db))
            .await
            .unwrap()
    }

    /// Run `sql` with text binds against the catalog file.
    pub async fn sql(&self, sql: &'static str, binds: &[&str]) {
        let mut conn = self.conn().await;
        let mut query = sqlx::query(sql);
        for bind in binds {
            query = query.bind(*bind);
        }
        query.execute(&mut conn).await.unwrap_or_else(|error| panic!("{sql}: {error}"));
    }

    pub fn light(&self, path: &str) -> PathBuf {
        self.captures.path.to_path_buf().unwrap().join(path)
    }

    pub fn calibration_file(&self, path: &str) -> PathBuf {
        self.calibration.path.to_path_buf().unwrap().join(path)
    }

    pub fn folder(&self) -> PathBuf {
        self.parent.join(PROJECT)
    }

    pub fn view(&self) -> PathBuf {
        self.folder().join("View")
    }

    pub fn previous(&self) -> PathBuf {
        self.folder().join("View (previous)")
    }

    pub fn building(&self) -> PathBuf {
        self.folder().join("View (building)")
    }

    pub async fn asset_at(&self, location: &Location, path: &str) -> Asset {
        self.catalog()
            .location_assets(location.id)
            .await
            .unwrap()
            .into_iter()
            // Callers spell `path` with `/`; Windows displays the stored path with `\`.
            .find(|asset| asset.relative_path.display().replace('\\', "/") == path)
            .unwrap()
    }

    /// The current session holding the file at `path`, light or calibration.
    pub async fn session_of(&self, location: &Location, path: &str) -> Session {
        let asset = self.asset_at(location, path).await.id;
        let mut conn = self.conn().await;
        let id: String = sqlx::query_scalar(
            "SELECT m.session_id FROM session_members m JOIN sessions s ON s.id = m.session_id \
             WHERE m.asset_id = ?1 AND s.superseded_by IS NULL",
        )
        .bind(asset.to_string())
        .fetch_one(&mut conn)
        .await
        .unwrap();
        self.catalog().session(id.parse().unwrap()).await.unwrap().summary.session
    }

    /// Mark every frame of a session `quality`, hashing them as review does.
    pub async fn mark(&self, session: &Session, quality: Quality) {
        let assets = self.catalog().session(session.id).await.unwrap().assets;
        let expected: Vec<ExpectedAsset> = assets
            .iter()
            .map(|asset| ExpectedAsset {
                asset_id: asset.id,
                decision_revision: asset.decision_revision,
                fingerprint: asset.fingerprint.clone(),
            })
            .collect();
        self.catalog().set_quality(&expected, quality, InventoryProbe::default()).await.unwrap();
    }

    /// The raw set pin of the calibration session holding `path`.
    pub async fn raw_set(&self, path: &str, night: &str) -> PinState {
        let session = self.session_of(&self.calibration, path).await;
        let mut files = Vec::new();
        let mut assets = self.catalog().session(session.id).await.unwrap().assets;
        assets.sort_by_key(|asset| asset.id);
        for asset in assets {
            let file = self
                .calibration
                .path
                .to_path_buf()
                .unwrap()
                .join(asset.relative_path.relative_path().unwrap());
            files.push(PinnedFile {
                asset_id: Some(asset.id),
                sha256: hex::encode(Sha256::digest(fs::read(&file).unwrap())),
                fingerprint: asset.fingerprint,
            });
        }
        PinState::Pinned {
            target: PinTarget {
                input: InputRef::RawSet {
                    session_id: session.id,
                    grouping_revision: session.grouping_revision,
                },
                captured: Some(
                    time::Date::parse(
                        night,
                        time::macros::format_description!("[year]-[month]-[day]"),
                    )
                    .unwrap(),
                ),
                files,
                evaluation: Evaluation {
                    verdict: Verdict::Compatible,
                    criteria: Vec::new(),
                    evidence: Vec::new(),
                },
            },
            origin: PinOrigin::Automatic,
        }
    }

    /// Pin `kind` of `session` to `pin`.
    pub async fn pin(&self, session: Uuid, kind: &str, pin: &PinState) {
        let (input_session, revision) = match pin.target().map(|target| target.input) {
            Some(InputRef::RawSet { session_id, grouping_revision }) => {
                (Some(session_id.to_string()), Some(grouping_revision.to_string()))
            }
            Some(InputRef::Master { revision, .. }) => (None, Some(revision.to_string())),
            None => (None, None),
        };
        self.sql(
            "UPDATE session_calibration_kinds SET state = ?3, input_session_id = nullif(?4, ''), \
             input_revision = CAST(nullif(?5, '') AS INTEGER), pin = ?6, decided_at = ?7 \
             WHERE session_id = ?1 AND kind = ?2",
            &[
                &session.to_string(),
                kind,
                pin.name(),
                input_session.as_deref().unwrap_or(""),
                revision.as_deref().unwrap_or(""),
                &serde_json::to_string(pin).unwrap(),
                AT,
            ],
        )
        .await;
    }

    /// Mark the light session holding `path` Usable and reviewed, pin its
    /// night's flats and the darks and set bias No: it may join a Project.
    pub async fn admissible(&self, path: &str) -> Session {
        let session = self.session_of(&self.captures, path).await;
        self.mark(&session, Quality::Usable).await;
        let session = self.session_of(&self.captures, path).await;
        let id = session.id.to_string();
        self.sql(
            "INSERT INTO session_reviews (session_id, grouping_revision, finished_at) \
             SELECT id, grouping_revision, ?2 FROM sessions WHERE id = ?1",
            &[&id, AT],
        )
        .await;
        // Ingestion recorded the session's calibration; the test settles it
        // by hand, so no matching is left pending for it.
        self.sql(
            "INSERT INTO session_calibration (session_id, generation, matching_pending, updated_at) \
             VALUES (?1, 1, 0, ?2) ON CONFLICT (session_id) DO UPDATE SET matching_pending = 0",
            &[&id, AT],
        )
        .await;
        let (flats, night) = if path.starts_with("2026-10-13") {
            (OIII_FLATS[0], "2026-10-13")
        } else {
            (HA_FLATS[0], "2026-10-12")
        };
        self.pin(session.id, "flat", &self.raw_set(flats, night).await).await;
        self.pin(session.id, "dark", &self.raw_set(DARKS[0], "2026-10-12").await).await;
        self.pin(session.id, "bias", &PinState::Declined { origin: DeclineOrigin::User }).await;
        session
    }

    /// [`Self::admissible`], then hold the session in the group with every
    /// capture, as the membership writer does.
    pub async fn hold(&self, path: &str) -> Uuid {
        let session = self.admissible(path).await;
        let id = session.id.to_string();
        self.sql(
            "INSERT INTO project_sessions (project_id, session_id, group_id, placement, \
             target_id, grouping_revision, calibration_generation, added_at) \
             SELECT ?1, s.id, ?3, 'framing', (SELECT target_id FROM associations \
             WHERE session_id = s.id AND kind = 'target'), s.grouping_revision, c.generation, ?4 \
             FROM sessions s JOIN session_calibration c ON c.session_id = s.id WHERE s.id = ?2",
            &[&self.project.to_string(), &id, &self.group.to_string(), AT],
        )
        .await;
        let assets = self.catalog().session(session.id).await.unwrap().assets;
        for asset in assets {
            let key = asset.id.to_string();
            self.sql(
                "INSERT INTO project_captures (project_id, capture_key, session_id, inclusion, \
                 basis, quality_when_added, updated_at) VALUES (?1, ?2, ?3, 'included', \
                 'usable', '\"usable\"', ?4)",
                &[&self.project.to_string(), &key, &id, AT],
            )
            .await;
            self.sql(
                "INSERT INTO project_capture_copies (project_id, capture_key, asset_id, \
                 decision_revision, fingerprint) VALUES (?1, ?2, ?2, CAST(?3 AS INTEGER), ?4)",
                &[
                    &self.project.to_string(),
                    &key,
                    &asset.decision_revision.to_string(),
                    &serde_json::to_string(&asset.fingerprint).unwrap(),
                ],
            )
            .await;
        }
        self.bump().await;
        session.id
    }

    /// Advance the Project's desired-state revision, as every edit does.
    pub async fn bump(&self) {
        self.sql(
            "UPDATE projects SET revision = revision + 1 WHERE id = ?1",
            &[&self.project.to_string()],
        )
        .await;
    }

    /// Rescan the captures with every light and `extra`, as a scan that
    /// finds new frames does: each joins the session its metadata keys.
    pub async fn add_lights(&self, extra: &[(String, CaptureMetadata, Vec<u8>)]) {
        let root = self.captures.path.to_path_buf().unwrap();
        let mut frames: Vec<(String, CaptureMetadata, Vec<u8>)> = lights()
            .into_iter()
            .map(|(relative, metadata)| {
                let bytes = fits(&relative, &metadata);
                (relative, metadata, bytes)
            })
            .collect();
        frames.extend_from_slice(extra);
        scan_files(&self.library, &self.captures, &root, &frames).await;
    }

    /// Record `fields` as the corrected values of the light at `path`, as a
    /// session's intake does (LIB-FR-20, D-W122).
    pub async fn correct(&self, path: &str, fields: &[(&str, serde_json::Value)]) {
        let asset = self.asset_at(&self.captures, path).await;
        let expected = [ExpectedAsset {
            asset_id: asset.id,
            decision_revision: asset.decision_revision,
            fingerprint: asset.fingerprint.clone(),
        }];
        let corrections: Vec<CorrectionInput> = fields
            .iter()
            .map(|(field, value)| CorrectionInput {
                asset_id: asset.id,
                field: (*field).to_owned(),
                value: value.clone(),
            })
            .collect();
        self.catalog()
            .apply_correction_and_regroup(&expected, &corrections, group_by_night)
            .await
            .unwrap();
    }

    pub async fn preview(&self) -> ApplyPreview {
        self.library.apply_preview(self.project).await.unwrap()
    }

    pub fn request(preview: &ApplyPreview) -> ApplyRequest {
        ApplyRequest {
            project_id: preview.project_id,
            desired_revision: preview.desired_revision,
            basis_digest: preview.basis_digest.clone(),
            ticked: Vec::new(),
        }
    }

    /// Open the sheet and apply it unattended.
    pub async fn apply(&self) -> ApplyReport {
        let preview = self.preview().await;
        assert!(preview.blockers.is_empty(), "{:#?}", preview.blockers);
        self.library.apply(&Self::request(&preview), &Unattended).await.unwrap()
    }

    /// Every file and link below `root`, relative, sorted, as wire text: `/`
    /// separates its names on every platform ([`fs_pathsafe::wire_path`]).
    pub fn tree(root: &Path) -> Vec<String> {
        let mut found = Vec::new();
        let mut folders = vec![root.to_path_buf()];
        while let Some(folder) = folders.pop() {
            let Ok(entries) = fs::read_dir(&folder) else { continue };
            for entry in entries.flatten() {
                let path = entry.path();
                let metadata = fs::symlink_metadata(&path).unwrap();
                if metadata.is_dir() {
                    folders.push(path);
                } else {
                    found.push(fs_pathsafe::wire_path(path.strip_prefix(root).unwrap()));
                }
            }
        }
        found.sort();
        found
    }

    /// Re-open the library on the same catalog, as a restart does.
    pub async fn reopen(&mut self) {
        self.library = Library::open(&self.db, None).await.unwrap();
    }

    pub async fn journal(&self, operation: Uuid) -> ApplyJournal {
        self.catalog().apply_journal(operation).await.unwrap()
    }

    /// The report Apply `operation` settles with, read from its durable
    /// status as a client polls it.
    pub async fn settled(&self, operation: Uuid) -> ApplyReport {
        let deadline = std::time::Instant::now() + PATIENCE;
        loop {
            match self.library.apply_status(operation).await.unwrap() {
                ApplyStatus::Settled { report } => return report,
                ApplyStatus::Running { .. } => {}
                stopped @ ApplyStatus::Stopped { .. } => panic!("it broke off: {stopped:#?}"),
            }
            assert!(std::time::Instant::now() < deadline, "Apply {operation} never settled");
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }
}

/// The SHA-256 of a file.
pub fn digest(path: &Path) -> String {
    hex::encode(Sha256::digest(fs::read(path).unwrap()))
}

/// The native form of the relative wire text `wire`: its `/`-separated names
/// joined with the host's separator, as a walk of the folder records them.
pub fn native(wire: &str) -> NativePath {
    NativePath::from_path(&wire.split('/').collect::<PathBuf>())
}

/// The wire text of `path`, `/` separating its names on every platform.
pub fn wire(path: &NativePath) -> String {
    fs_pathsafe::wire_path(&path.to_path_buf().unwrap())
}

/// Whether the link at `link` reads an entry below `root`, compared in the
/// form that names one entry exactly: Windows reports a target in its plain
/// spelling though the roots are canonical `\\?\` paths there.
pub fn reads_below(link: &Path, root: &Path) -> bool {
    let target = fs::read_link(link).unwrap();
    fs_pathsafe::long_path(&target).starts_with(fs_pathsafe::long_path(root))
}

/// The file `path` names, following a link: its volume and file number
/// (device and inode on Unix, volume serial and file index on Windows).
pub fn file_node(path: &Path) -> (u64, u64) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let metadata = fs::metadata(path).unwrap();
        (metadata.dev(), metadata.ino())
    }
    #[cfg(windows)]
    {
        let info = windows_information(path);
        (info.volume_serial_number(), info.file_index())
    }
}

/// How many hard links name the file `path` names, following a link.
pub fn hard_links(path: &Path) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        fs::metadata(path).unwrap().nlink()
    }
    #[cfg(windows)]
    {
        windows_information(path).number_of_links()
    }
}

#[cfg(windows)]
fn windows_information(path: &Path) -> winapi_util::file::Information {
    let handle = winapi_util::Handle::from_path_any(path).unwrap();
    winapi_util::file::information(&handle).unwrap()
}

/// Make `link` a symbolic link to the folder `target`. Windows needs the
/// link's kind up front; windows-latest grants the right in Developer Mode.
pub fn link_folder(target: &Path, link: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_dir(target, link).unwrap();
}

// ── J23's corrected frames (spec 069 PREP-AC-39; J23/P6, SC7, SC8) ───────────

/// J23's 24 Sep light: no `OBJECT` card; intake records Target NGC 7000.
pub const SEP24: &str = "2026-10-12/J23_24Sep_Light_001.fits";
/// J23's 28 Sep light: no `TELESCOP` or `FOCALLEN`, Siril's `FOCAL` and
/// `FLENGTH` aliases at the wrong focal length and a HIERARCH `TELESCOPE`;
/// intake records the `RedCat`.
pub const SEP28: &str = "2026-10-13/J23_28Sep_Light_001.fits";

/// A light whose primary header holds `cards`: J23/P6's frame (`NAXIS = 2`
/// with its 4 × 4 8-bit image, blank cards after `END`, no `CHECKSUM` or
/// `DATASUM`) when `image`, else a primary HDU with `NAXIS = 0`. `relative`
/// makes each file's bytes its own.
pub fn frame(relative: &str, image: bool, cards: &[&str]) -> Vec<u8> {
    let mut header = vec!["SIMPLE  =                    T".to_owned()];
    header.push("BITPIX  =                    8".to_owned());
    if image {
        header.push("NAXIS   =                    2".to_owned());
        header.push("NAXIS1  =                    4".to_owned());
        header.push("NAXIS2  =                    4".to_owned());
    } else {
        header.push("NAXIS   =                    0".to_owned());
    }
    header.extend(cards.iter().map(|card| (*card).to_owned()));
    header.push(format!("COMMENT {relative}"));
    header.push("END".to_owned());
    let mut bytes: Vec<u8> =
        header.iter().flat_map(|card| format!("{card:<80}").into_bytes()).collect();
    bytes.resize(bytes.len().div_ceil(2880) * 2880, b' ');
    if image {
        bytes.extend([7_u8; 16]);
        bytes.resize(bytes.len().div_ceil(2880) * 2880, 0);
    }
    bytes
}

pub fn sep24_frame() -> (String, CaptureMetadata, Vec<u8>) {
    let cards = [
        "IMAGETYP= 'LIGHT   '",
        "FILTER  = 'Ha      '",
        "EXPTIME =                300.0",
        "INSTRUME= 'ASI2600MM'",
        "TELESCOP= 'RedCat 51'",
        "FOCALLEN=                250.0",
    ];
    let metadata = meta("LIGHT", Some("Ha"), 300.0, 100.0, "2026-10-12");
    (SEP24.to_owned(), metadata, frame(SEP24, true, &cards))
}

pub fn sep28_frame() -> (String, CaptureMetadata, Vec<u8>) {
    let cards = [
        "IMAGETYP= 'LIGHT   '",
        "FILTER  = 'OIII    '",
        "EXPOSURE=                300.0",
        "OBJECT  = 'NGC 7000'",
        "DETECTOR= 'ASI2600MM'",
        "FOCAL   =                135.0",
        "FLENGTH =                0.135",
        "HIERARCH TELESCOPE = 'Samyang 135'",
    ];
    let metadata = CaptureMetadata {
        object: Some("NGC 7000".into()),
        camera: None,
        telescope: None,
        focal_length_mm: None,
        ..meta("LIGHT", Some("OIII"), 300.0, 100.0, "2026-10-13")
    };
    (SEP28.to_owned(), metadata, frame(SEP28, true, &cards))
}

/// The world in `mode` with J23's corrected 24 and 28 Sep frames in its
/// held Ha and OIII sessions, corrected at intake before they were held
/// (J19/S10): 24 Sep's Target NGC 7000 and 28 Sep's `RedCat` rig.
pub async fn corrected(mode: ViewMode) -> World {
    let world = catalogued(mode).await;
    world.add_lights(&[sep24_frame(), sep28_frame()]).await;
    world.correct(SEP24, &[("object", serde_json::json!("NGC 7000"))]).await;
    world
        .correct(
            SEP28,
            &[
                ("telescope", serde_json::json!("RedCat 51")),
                ("camera", serde_json::json!("ZWO ASI2600MM Pro")),
                ("focalLengthMm", serde_json::json!(250.0)),
            ],
        )
        .await;
    world.hold(HA[0]).await;
    world.hold(OIII[0]).await;
    world
}

/// An XISF light whose image attachment `data`, then a thumbnail's when
/// given, follow its XML header, which holds `body` inside its `<Image>`
/// (`xisf-header` reads it); without a `body` the `<Image>` is self-closing.
pub fn xisf_frame(body: Option<&str>, data: &[u8], thumbnail: Option<&[u8]>) -> Vec<u8> {
    let xml = |offset: usize| {
        let thumb = thumbnail.map_or(String::new(), |thumb| {
            format!(
                "<Thumbnail geometry=\"1:1:1\" sampleFormat=\"UInt8\" colorSpace=\"Gray\" \
                 location=\"attachment:{:08}:{}\"/>",
                offset + data.len(),
                thumb.len()
            )
        });
        let image = format!(
            "<Image geometry=\"4:4:1\" sampleFormat=\"UInt8\" colorSpace=\"Gray\" \
             location=\"attachment:{offset:08}:{}\"",
            data.len()
        );
        let image = match body {
            Some(body) => format!("{image}>{body}{thumb}</Image>"),
            None => format!("{image}/>"),
        };
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><xisf version=\"1.0\" \
             xmlns=\"http://www.pixinsight.com/xisf\">{image}</xisf>"
        )
    };
    let offset = 16 + xml(0).len();
    let xml = xml(offset);
    let mut bytes = b"XISF0100".to_vec();
    bytes.extend_from_slice(&u32::try_from(xml.len()).unwrap().to_le_bytes());
    bytes.extend_from_slice(&[0_u8; 4]);
    bytes.extend_from_slice(xml.as_bytes());
    bytes.extend_from_slice(data);
    bytes.extend_from_slice(thumbnail.unwrap_or_default());
    bytes
}

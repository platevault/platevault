// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only
//! A Project's `Output/` (spec 070 RES-FR-01/02/06 to RES-FR-08/11,
//! CAL-FR-06; D-W93, D-W98) on the composed library over real files and a
//! real catalog: the watcher lists every file of every subfolder as it is
//! written and settles it, Rescan, removal and unreadable folders, Kind and
//! Channel kept, panels by folder alone, Copy to Output verified and never
//! overwriting, a tool rerun changing no Output byte, the once-only
//! Processing master offer, protection, a Closed Project read-only, and
//! restart.

mod support;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use platevault_core::layout;
use platevault_core::library::Library;
use platevault_core::project_output::{OutputWatch, OutputWatchSettings};
use platevault_core::targets::TargetQuery;
use platevault_core::*;
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use sqlx::Connection;
use support::{digest, fits};
use tempfile::TempDir;
use uuid::Uuid;

const PROJECT: &str = "NGC 7000 HOO";
const AT: &str = "2026-10-16T08:00:00Z";
const OPTICS: &str =
    r#"{"cameraId":null,"telescopeId":null,"focalLengthMm":"250","reducerId":null}"#;
const MASTER_DARK: [(&str, &str); 2] = [("IMAGETYP", "'Dark'"), ("STACKCNT", "20")];

/// Fast pacing: a 300 ms stable-size window and a sweep far beyond any test,
/// so a file found without Rescan was reported by the folder watcher.
const FAST: OutputWatchSettings = OutputWatchSettings {
    window: Duration::from_millis(300),
    tick: Duration::from_millis(50),
    sweep: Duration::from_secs(600),
    event_capacity: 1024,
    shutdown_grace: Duration::from_secs(2),
};

struct World {
    temp: TempDir,
    db: PathBuf,
    library: Arc<Library>,
    project: Uuid,
    rig: Uuid,
}

impl World {
    async fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join("catalog.sqlite");
        let library = Library::open(&db, None).await.unwrap();
        let rig = rig(&library).await;
        let query = TargetQuery { text: Some("NGC 7000".into()), cone: None, limit: 1 };
        let target = library.search_targets(&query).await.unwrap().remove(0).candidate;
        library.catalog().record_seed_target(&target).await.unwrap();
        let input = ProjectInput {
            name: PROJECT.into(),
            notes: None,
            subjects: vec![SubjectInput { target_id: target.id, name: None }],
            rig_ids: vec![rig],
            goals: Vec::new(),
        };
        let project = library.catalog().create_project(&input).await.unwrap().id;
        let world = Self { temp, db, library, project, rig };
        let parent = NativePath::from_path(&world.parent());
        world
            .sql(
                "UPDATE projects SET processing_parent = ?2 WHERE id = ?1",
                &[&world.project.to_string(), &serde_json::to_string(&parent).unwrap()],
            )
            .await
            .unwrap();
        fs::create_dir_all(world.output()).unwrap();
        fs::create_dir_all(world.processing().join("WBPP")).unwrap();
        world
    }

    fn parent(&self) -> PathBuf {
        self.temp.path().join("Astro")
    }

    fn folder(&self) -> PathBuf {
        layout::project_folder(&self.parent(), PROJECT).unwrap()
    }

    fn output(&self) -> PathBuf {
        self.folder().join(layout::OUTPUT_FOLDER)
    }

    fn processing(&self) -> PathBuf {
        self.folder().join(layout::PROCESSING_FOLDER)
    }

    fn watch(&self) -> OutputWatch {
        OutputWatch::start_with(&self.library, FAST)
    }

    async fn sql(&self, sql: &'static str, binds: &[&str]) -> Result<(), String> {
        let options = SqliteConnectOptions::new().filename(&self.db);
        let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
        let mut query = sqlx::query(sql);
        for bind in binds {
            query = query.bind(*bind);
        }
        let result = query.execute(&mut conn).await.map(|_| ()).map_err(|error| error.to_string());
        conn.close().await.unwrap();
        result
    }

    async fn count(&self, sql: &'static str) -> i64 {
        let options = SqliteConnectOptions::new().filename(&self.db);
        let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
        let count = sqlx::query_scalar(sql)
            .bind(self.project.to_string())
            .fetch_one(&mut conn)
            .await
            .unwrap();
        conn.close().await.unwrap();
        count
    }

    /// A panel group of the Project named `name`.
    async fn panel(&self, name: &str, position: u32) -> Uuid {
        let id = Uuid::new_v4();
        self.sql(
            "INSERT INTO project_groups (id, project_id, rig_id, name, name_key, panel, origin, \
             optics, framing, position, created_at) \
             VALUES (?1, ?2, ?3, ?4, lower(?4), 1, 'user', ?5, NULL, CAST(?6 AS INTEGER), ?7)",
            &[
                &id.to_string(),
                &self.project.to_string(),
                &self.rig.to_string(),
                name,
                OPTICS,
                &position.to_string(),
                AT,
            ],
        )
        .await
        .unwrap();
        id
    }

    /// Wrap up skipped throughout, the snapshot, then Closed.
    async fn close(&self) {
        let project = self.project.to_string();
        for step in ["clean_up", "trash", "archive"] {
            self.sql(
                "INSERT INTO project_wrap_up_steps (project_id, step, outcome, recorded_at) \
                 VALUES (?1, ?2, 'skipped', ?3)",
                &[&project, step, AT],
            )
            .await
            .unwrap();
        }
        self.sql(
            "INSERT INTO project_snapshots (project_id, applied_generation, snapshot, taken_at) \
             VALUES (?1, NULL, json_object('projectId', ?1, 'appliedGeneration', NULL), ?2)",
            &[&project, AT],
        )
        .await
        .unwrap();
        self.sql(
            "UPDATE projects SET lifecycle = 'closed', closed_at = ?2 WHERE id = ?1",
            &[&project, AT],
        )
        .await
        .unwrap();
    }

    /// The Project, Closed or Archived (`"closed"` or `"archived"`).
    async fn lock(&self, lifecycle: &str) {
        if lifecycle == "closed" {
            self.close().await;
            return;
        }
        let project = self.project.to_string();
        for (step, outcome) in
            [("clean_up", "skipped"), ("trash", "skipped"), ("archive", "finished")]
        {
            self.sql(
                "INSERT INTO project_wrap_up_steps (project_id, step, outcome, recorded_at) \
                 VALUES (?1, ?2, ?3, ?4)",
                &[&project, step, outcome, AT],
            )
            .await
            .unwrap();
        }
        self.sql(
            "INSERT INTO project_snapshots (project_id, applied_generation, snapshot, taken_at) \
             VALUES (?1, NULL, json_object('projectId', ?1, 'appliedGeneration', NULL), ?2)",
            &[&project, AT],
        )
        .await
        .unwrap();
        self.sql(
            "UPDATE projects SET lifecycle = 'closing', closed_at = ?2 WHERE id = ?1",
            &[&project, AT],
        )
        .await
        .unwrap();
        self.sql("UPDATE projects SET lifecycle = 'archived' WHERE id = ?1", &[&project])
            .await
            .unwrap();
    }

    async fn outputs(&self) -> Vec<OutputObservation> {
        self.library.catalog().project_outputs(self.project).await.unwrap()
    }

    async fn offers(&self) -> Vec<ProcessingMasterOffer> {
        self.library.catalog().processing_master_offers(self.project).await.unwrap()
    }

    /// The listing row of offer `id`.
    async fn listed(&self, id: Uuid) -> ProcessingMasterListing {
        let listed = self.library.project_processing_master_offers(self.project).await.unwrap();
        listed.into_iter().find(|row| row.offer.id == id).unwrap()
    }

    /// Rescan, wait out the stable-size window, Rescan again.
    async fn settled(&self, watch: &OutputWatch) -> Vec<OutputObservation> {
        watch.rescan(self.project).await.unwrap();
        tokio::time::sleep(FAST.window + FAST.tick).await;
        watch.rescan(self.project).await.unwrap()
    }

    /// Wait until the recorded Output satisfies `wanted`, without Rescan. The
    /// deadline is generous: each catalog commit and copy syncs to disk, which
    /// a loaded host slows by seconds.
    async fn until(&self, wanted: impl Fn(&[OutputObservation]) -> bool) -> Vec<OutputObservation> {
        let deadline = Instant::now() + Duration::from_secs(90);
        loop {
            let outputs = self.outputs().await;
            if wanted(&outputs) {
                return outputs;
            }
            assert!(Instant::now() < deadline, "never reached: {outputs:#?}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

async fn rig(library: &Library) -> Uuid {
    let rig = Equipment {
        id: Uuid::new_v4(),
        name: "RedCat 51 + ASI2600MM".into(),
        camera: Some("ASI2600MM".into()),
        telescope: Some("RedCat 51".into()),
        focal_length_mm: Some(250.0),
        pixel_size_um: Some(3.76),
        sensor_width_px: Some(6248),
        sensor_height_px: Some(4176),
        color_kind: Some(ColorKind::Mono),
        decision_revision: 0,
        state: AssociationState::Confirmed,
        provenance: Provenance::User,
    };
    library.catalog().save_equipment(&rig, None).await.unwrap().id
}

/// `path`, written with `/`, in the host's spelling: the watcher and Copy to
/// Output name a file below `Output/` with the platform's separator.
fn native(path: &str) -> NativePath {
    NativePath::from_path(&path.split('/').collect::<PathBuf>())
}

fn write(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

/// A FITS file with `cards`, its folders made first.
fn stack(path: &Path, cards: &[(&str, &str)]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fits(path, cards).unwrap();
}

/// A master dark at `path` whose DATE-OBS lies `days` before today (UTC).
fn dated_dark(path: &Path, days: i64) {
    let today = time::OffsetDateTime::now_utc().date();
    let stamp = format!("'{}T22:00:00'", today - time::Duration::days(days));
    stack(path, &[("IMAGETYP", "'Dark'"), ("STACKCNT", "20"), ("DATE-OBS", &stamp)]);
}

fn find<'a>(outputs: &'a [OutputObservation], path: &str) -> &'a OutputObservation {
    outputs
        .iter()
        .find(|output| output.path == native(path))
        .unwrap_or_else(|| panic!("{path} not listed in {outputs:#?}"))
}

/// Each Output's path as wire text, separated by `/` on every platform.
fn paths(outputs: &[OutputObservation]) -> Vec<String> {
    outputs
        .iter()
        .map(|output| fs_pathsafe::wire_path(&output.path.to_path_buf().unwrap()))
        .collect()
}

fn refused(error: &LibraryError, needle: &str) {
    assert_eq!(error.code(), LibraryErrorCode::InvalidInput, "{error}");
    assert!(error.to_string().contains(needle), "{error} should name {needle}");
}

/// The typed refusal Hide and Restore give for a not-open Project's master or
/// offer: its reason, the id it names and the Project's name.
fn locked(error: &LibraryError, reason: MasterRefusalReason, named: Uuid) {
    let LibraryError::MasterRefused { refusal, .. } = error else {
        panic!("{error} should be a typed master refusal");
    };
    assert_eq!(refusal.reason, reason);
    assert_eq!(refusal.master, named);
    assert_eq!(refusal.projects, [PROJECT]);
}

fn modified(path: &Path) -> SystemTime {
    fs::metadata(path).unwrap().modified().unwrap()
}

/// Every file below `root` with its SHA-256 and modification time.
fn tree(root: &Path) -> BTreeMap<PathBuf, (String, SystemTime)> {
    let mut files = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(folder) = pending.pop() {
        for entry in fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else {
                files.insert(path.clone(), (digest(&path), modified(&path)));
            }
        }
    }
    files
}

// ── Adopting a Processing offer (astro_plan-6ccwa, CAL-FR-06/07) ─────────────
/// A registered Calibration location with a `masters/` folder.
async fn calibration_location(world: &World) -> (Location, PathBuf) {
    let root = world.temp.path().join("Calibration");
    fs::create_dir_all(root.join("masters")).unwrap();
    let root = fs::canonicalize(root).unwrap();
    let location = world
        .library
        .register_location(
            NativePath::from_path(&root),
            "Calibration".into(),
            LocationRole::Calibration,
        )
        .await
        .unwrap();
    (location, root)
}

/// The Project's one offered master dark, offered by the watcher.
async fn offered_dark(world: &World) -> (ProcessingMasterOffer, PathBuf) {
    let dark = world.processing().join("WBPP/master/masterDark_300s.fit");
    stack(&dark, &MASTER_DARK);
    let watch = world.watch();
    world.settled(&watch).await;
    watch.shutdown().await;
    let offers = world.offers().await;
    assert_eq!(offers.len(), 1, "{offers:#?}");
    (offers[0].clone(), dark)
}

fn offer_source(offer: &ProcessingMasterOffer) -> AdoptionSource {
    AdoptionSource::Offer { offer_id: offer.id, expected_sha256: offer.sha256.clone() }
}

fn into_masters(location: &Location) -> AdoptionDestination {
    AdoptionDestination {
        location_id: location.id,
        relative_path: native("masters/masterDark_300s.fit"),
    }
}

/// A probe that, once adoption installs its copy, rewrites the offered file:
/// the source then differs from the review's digest, as a drift between the
/// copy and registration does.
#[cfg(unix)]
struct DriftAfterInstall {
    inner: platevault_core::library::InventoryProbe,
    installed: PathBuf,
    source: PathBuf,
    fired: std::sync::atomic::AtomicBool,
}

#[cfg(unix)]
impl persistence_library::SourceProbe for DriftAfterInstall {
    fn fingerprint(&self, path: &Path) -> Result<ObservationFingerprint, LibraryError> {
        let observed = self.inner.fingerprint(path);
        if path == self.installed && !self.fired.swap(true, std::sync::atomic::Ordering::SeqCst) {
            stack(&self.source, &[("IMAGETYP", "'Dark'"), ("STACKCNT", "21")]);
        }
        observed
    }

    fn root_identity(&self, location: &Location) -> Result<FileIdentity, LibraryError> {
        self.inner.root_identity(location)
    }
}

/// An OS Trash stand-in: it moves the entry into its bin.
#[cfg(unix)]
struct Bin {
    dir: PathBuf,
}

#[cfg(unix)]
impl platevault_core::custody::trash::OsTrash for Bin {
    fn support(&self, _entry: &Path, _size_bytes: u64) -> TrashSupport {
        TrashSupport::Supported
    }

    fn move_to_trash(
        &self,
        entry: &Path,
        _reviewed: &dyn Fn(&std::path::Path) -> bool,
    ) -> Result<(), platevault_core::custody::trash::MoveRefused> {
        fs::create_dir_all(&self.dir).unwrap();
        fs::rename(entry, self.dir.join("trashed")).map_err(|error| error.to_string().into())
    }
}

#[path = "project_output/part_01.rs"]
mod part_01;

#[path = "project_output/part_02.rs"]
mod part_02;

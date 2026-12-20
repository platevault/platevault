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

// ── The watcher ──────────────────────────────────────────────────────────────
/// Reading the recorded listing does not consult disk, preserves catalog order,
/// and remains available after Close even when the Output folder is missing.
/// The picker's start folder is the Project's own `Processing/`, resolved from its record.
#[tokio::test]
async fn the_library_resolves_the_projects_processing_folder() {
    let world = World::new().await;
    let found = world.library.project_processing_folder(world.project).await.unwrap();
    assert_eq!(found, Some(world.processing()));
    let unknown = world.library.project_processing_folder(Uuid::new_v4()).await.unwrap_err();
    assert!(matches!(unknown, LibraryError::NotFound(_)), "{unknown:?}");
}

#[tokio::test]
async fn project_output_list_reads_catalog_without_filesystem_access() {
    let world = World::new().await;
    let watch = world.watch();
    write(&world.output().join("z.fit"), b"z");
    write(&world.output().join("a.fit"), b"a");
    let recorded = world.settled(&watch).await;
    assert_eq!(paths(&recorded), ["a.fit", "z.fit"]);

    watch.shutdown().await;
    fs::remove_dir_all(world.output()).unwrap();
    let read = world.library.project_output_list(world.project).await.unwrap();
    assert_eq!(read, recorded, "the catalog preserves full observation contents and order");

    world.close().await;
    assert_eq!(world.library.project_output_list(world.project).await.unwrap(), recorded);
}

/// An empty Output reads as an empty catalog listing without walking its folder.
#[tokio::test]
async fn project_output_list_returns_an_empty_recorded_listing() {
    let world = World::new().await;
    assert_eq!(world.library.project_output_list(world.project).await.unwrap(), []);
}

/// A recorded Output listing remains available after the Project is Archived.
#[tokio::test]
async fn project_output_list_remains_available_after_archive() {
    let world = World::new().await;
    let watch = world.watch();
    write(&world.output().join("result.fit"), b"result");
    let recorded = world.settled(&watch).await;
    watch.shutdown().await;

    let project = world.project.to_string();
    for (step, outcome) in [("clean_up", "skipped"), ("trash", "skipped"), ("archive", "finished")]
    {
        world
            .sql(
                "INSERT INTO project_wrap_up_steps (project_id, step, outcome, recorded_at) \
                 VALUES (?1, ?2, ?3, ?4)",
                &[&project, step, outcome, AT],
            )
            .await
            .unwrap();
    }
    world
        .sql(
            "INSERT INTO project_snapshots (project_id, applied_generation, snapshot, taken_at) \
             VALUES (?1, NULL, json_object('projectId', ?1, 'appliedGeneration', NULL), ?2)",
            &[&project, AT],
        )
        .await
        .unwrap();
    world
        .sql(
            "UPDATE projects SET lifecycle = 'closing', closed_at = ?2 WHERE id = ?1",
            &[&project, AT],
        )
        .await
        .unwrap();
    world
        .sql("UPDATE projects SET lifecycle = 'archived' WHERE id = ?1", &[&project])
        .await
        .unwrap();

    assert_eq!(world.library.project_output_list(world.project).await.unwrap(), recorded);
}

/// RES-AC-01, RES-AC-23, RES-AC-27: a file saved into `Output/` appears
/// without a scan, reads "Still being written" while it grows and Settled
/// once it stops; files in the user's own subfolders found at start are
/// listed by their path relative to `Output/`, and no folder is made or
/// moved inside it.
#[tokio::test]
async fn the_watcher_lists_every_file_as_it_is_written_and_settles_it() {
    let world = World::new().await;
    write(&world.output().join("final/NGC7000-HOO.tif"), b"final image");
    write(&world.output().join("drafts/stretch-1.xcf"), b"draft");
    write(&world.output().join("notes.txt"), b"any file is a Result");
    let watch = world.watch();
    let listed = world
        .until(|outputs| {
            outputs.len() == 3 && outputs.iter().all(|output| output.state == OutputState::Settled)
        })
        .await;
    assert_eq!(paths(&listed), ["drafts/stretch-1.xcf", "final/NGC7000-HOO.tif", "notes.txt"]);
    assert!(listed.iter().all(|output| output.origin == OutputOrigin::Observed));
    assert!(listed.iter().all(|output| output.sha256.is_none()), "the watcher never hashes");

    let growing = world.output().join("final/NGC7000-HOO-v2.xisf");
    let name = "final/NGC7000-HOO-v2.xisf";
    write(&growing, b"part 1");
    let seen = world.until(|outputs| outputs.iter().any(|o| o.path == native(name))).await;
    let mut still_being_written = find(&seen, name).state == OutputState::Settling;
    let mut appended = b"part 1".to_vec();
    for n in 2..8 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        appended.extend_from_slice(format!(" part {n}").as_bytes());
        fs::write(&growing, &appended).unwrap();
        still_being_written |= find(&world.outputs().await, name).state == OutputState::Settling;
    }
    assert!(still_being_written, "a growing file reads Still being written");
    let settled = world
        .until(|outputs| {
            outputs.iter().any(|o| {
                o.path == native("final/NGC7000-HOO-v2.xisf")
                    && o.state == OutputState::Settled
                    && o.size_bytes == appended.len() as u64
            })
        })
        .await;
    assert_eq!(settled.len(), 4);
    let mut folders: Vec<String> = fs::read_dir(world.output())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    folders.sort();
    assert_eq!(folders, ["drafts", "final", "notes.txt"], "PlateVault makes no folder in Output/");
    watch.shutdown().await;
}

/// RES-FR-01 edge case: a file removed outside `PlateVault` leaves the table;
/// one below a folder that can't be read is unknown, never removed; a folder
/// made after the watcher started is found by the next pass.
#[tokio::test]
async fn removal_leaves_the_table_and_an_unreadable_folder_keeps_its_files() {
    let world = World::new().await;
    write(&world.output().join("drafts/a.fit"), b"a");
    write(&world.output().join("b.fit"), b"b");
    let watch = world.watch();
    let listed = world.settled(&watch).await;
    assert_eq!(paths(&listed), ["b.fit", "drafts/a.fit"]);

    // Unix only: a folder is made unreadable with chmod.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let drafts = world.output().join("drafts");
        fs::set_permissions(&drafts, fs::Permissions::from_mode(0o000)).unwrap();
        let readable = fs::read_dir(&drafts).is_ok();
        let outputs = watch.rescan(world.project).await.unwrap();
        fs::set_permissions(&drafts, fs::Permissions::from_mode(0o755)).unwrap();
        if !readable {
            assert_eq!(paths(&outputs), ["b.fit", "drafts/a.fit"], "unknown, not removed");
            assert_eq!(find(&outputs, "drafts/a.fit").state, OutputState::Unreadable);
        }
    }

    fs::remove_file(world.output().join("b.fit")).unwrap();
    write(&world.output().join("later/c.fit"), b"c");
    let outputs = world.settled(&watch).await;
    assert_eq!(paths(&outputs), ["drafts/a.fit", "later/c.fit"]);
    assert_eq!(find(&outputs, "drafts/a.fit").state, OutputState::Settled);

    // The folder made after the start is watched once a pass found it.
    write(&world.output().join("later/d.fit"), b"d");
    world.until(|outputs| outputs.iter().any(|o| o.path == native("later/d.fit"))).await;
    watch.shutdown().await;
}

/// RES-AC-24, J26 S5: the Library sets one Result's Kind and Channel and
/// changes nothing else of it; a blank Other kind is refused and the row keeps
/// what it had.
#[tokio::test]
async fn the_library_sets_a_results_kind_and_channel() {
    let world = World::new().await;
    for name in ["a.fit", "b.fit", "c.fit"] {
        write(&world.output().join(name), name.as_bytes());
    }
    let watch = world.watch();
    let before = world.settled(&watch).await;
    let set = world
        .library
        .set_output_details(
            world.project,
            &native("b.fit"),
            Some(OutputKind::Other { label: "Starless".into() }),
            Some("OIII".into()),
        )
        .await
        .unwrap();
    assert_eq!(
        (set.kind.clone(), set.channel.as_deref()),
        (Some(OutputKind::Other { label: "Starless".into() }), Some("OIII"))
    );
    let was = find(&before, "b.fit");
    assert_eq!(
        (set.state, set.size_bytes, set.origin, set.fingerprint.clone()),
        (was.state, was.size_bytes, was.origin, was.fingerprint.clone())
    );
    let blank = world
        .library
        .set_output_details(
            world.project,
            &native("b.fit"),
            Some(OutputKind::Other { label: " ".into() }),
            None,
        )
        .await
        .unwrap_err();
    refused(&blank, "kind is blank");
    let listed = world.library.project_output_list(world.project).await.unwrap();
    assert_eq!(
        (find(&listed, "b.fit").kind.clone(), find(&listed, "b.fit").channel.clone()),
        (set.kind.clone(), set.channel.clone())
    );
    assert_eq!(
        (find(&listed, "a.fit").kind.clone(), find(&listed, "a.fit").channel.clone()),
        (None, None)
    );
    watch.shutdown().await;
}

/// RES-AC-24: Kind and Channel are the user's and survive every pass; a
/// copied file the user changes is no longer the verified copy.
#[tokio::test]
async fn kind_and_channel_stay_through_every_pass() {
    let world = World::new().await;
    write(&world.output().join("ha.fit"), b"ha");
    let watch = world.watch();
    world.settled(&watch).await;
    let catalog = world.library.catalog();
    let set = catalog
        .set_output_details(
            world.project,
            &native("ha.fit"),
            Some(OutputKind::ChannelProduct),
            Some("Ha".into()),
        )
        .await
        .unwrap();
    assert_eq!(
        (set.kind.clone(), set.channel.as_deref()),
        (Some(OutputKind::ChannelProduct), Some("Ha"))
    );
    write(&world.output().join("ha.fit"), b"ha, reprocessed");
    let outputs = world.settled(&watch).await;
    let ha = find(&outputs, "ha.fit");
    assert_eq!(
        (ha.kind.clone(), ha.channel.as_deref()),
        (Some(OutputKind::ChannelProduct), Some("Ha"))
    );
    let blank = catalog
        .set_output_details(world.project, &native("ha.fit"), None, Some("  ".into()))
        .await
        .unwrap_err();
    refused(&blank, "blank");
    let missing = catalog.set_output_details(world.project, &native("nope.fit"), None, None).await;
    assert!(matches!(missing, Err(LibraryError::NotFound(_))));

    let source = world.processing().join("WBPP/master/masterLight_Ha.xisf");
    write(&source, b"integrated Ha");
    let copied = world
        .library
        .copy_to_output(world.project, &NativePath::from_path(&source), &native("copied.xisf"))
        .await
        .unwrap();
    assert_eq!(copied.origin, OutputOrigin::Copied);
    write(&world.output().join("copied.xisf"), b"edited by the user");
    let outputs = world.settled(&watch).await;
    let edited = find(&outputs, "copied.xisf");
    assert_eq!((edited.origin, edited.sha256.as_deref()), (OutputOrigin::Observed, None));
    watch.shutdown().await;
}

/// RES-AC-11, RES-FR-08: a file belongs to a panel only by lying in its
/// panel group's `Output/Panels/<folder>/`; the assembled image in
/// `Output/` and a file in an unknown panel folder belong to none.
#[tokio::test]
async fn a_panel_result_belongs_to_its_panel_folder_alone() {
    let world = World::new().await;
    let one = world.panel("Panel 1", 0).await;
    let two = world.panel("Panel 2", 1).await;
    let panels = world.output().join(OUTPUT_PANELS);
    stack(&panels.join("Panel-1/stack.fit"), &[("OBJECT", "'Panel 2'")]);
    write(&panels.join("Panel-2/stack.fit"), b"panel 2");
    write(&panels.join("Panel-3/stack.fit"), b"no such panel");
    write(&panels.join("loose.fit"), b"in Panels/ itself");
    write(&world.output().join("mosaic.fit"), b"assembled");
    let watch = world.watch();
    let outputs = world.settled(&watch).await;
    let panel = |path: &str| find(&outputs, path).panel_group_id;
    assert_eq!(panel("Panels/Panel-1/stack.fit"), Some(one), "the folder decides, not the header");
    assert_eq!(panel("Panels/Panel-2/stack.fit"), Some(two));
    assert_eq!(panel("Panels/Panel-3/stack.fit"), None);
    assert_eq!(panel("Panels/loose.fit"), None);
    assert_eq!(panel("mosaic.fit"), None);
    watch.shutdown().await;
}

// ── Copy to Output ───────────────────────────────────────────────────────────

/// RES-AC-02, RES-FR-02: Copy to Output lists a copy re-read against the
/// source's SHA-256, under the Project's operation, and leaves the source in
/// `Processing/` unchanged.
#[tokio::test]
async fn copy_to_output_lists_a_verified_copy_and_leaves_the_source() {
    let world = World::new().await;
    let source = world.processing().join("WBPP/master/masterLight_Ha.xisf");
    stack(&source, &[("IMAGETYP", "'Light'"), ("STACKCNT", "40")]);
    let (before, at) = (digest(&source), modified(&source));
    let copied = world
        .library
        .copy_to_output(world.project, &NativePath::from_path(&source), &native("final/Ha.xisf"))
        .await
        .unwrap();
    assert_eq!(copied.origin, OutputOrigin::Copied);
    assert_eq!(copied.state, OutputState::Settled);
    assert_eq!(copied.sha256.as_deref(), Some(before.as_str()));
    assert!(copied.fingerprint.is_some());
    let destination = world.output().join("final/Ha.xisf");
    assert_eq!(digest(&destination), before);
    assert_eq!((digest(&source), modified(&source)), (before, at), "the source is unchanged");
    let outputs = world.outputs().await;
    assert_eq!(outputs, vec![copied]);
    assert_eq!(world.count("SELECT count(*) FROM output_copies WHERE project_id = ?1").await, 0);
    let settled = "SELECT count(*) FROM project_operations \
                   WHERE project_id = ?1 AND kind = 'copy_to_output' AND state = 'settled'";
    assert_eq!(world.count(settled).await, 1);
    assert!(world
        .library
        .catalog()
        .active_project_operation(world.project)
        .await
        .unwrap()
        .is_none());
}

/// RES-AC-25: a name `Output/` already holds is never overwritten; the user
/// picks another. A source in `Output/`, a link and a name that leaves
/// `Output/` are refused.
#[tokio::test]
async fn copy_to_output_never_overwrites() {
    let world = World::new().await;
    let source = world.processing().join("WBPP/master/masterLight_Ha.xisf");
    write(&source, b"new master");
    let existing = world.output().join("Ha.xisf");
    write(&existing, b"the user's own result");
    let error = world
        .library
        .copy_to_output(world.project, &NativePath::from_path(&source), &native("Ha.xisf"))
        .await
        .unwrap_err();
    refused(&error, "already exists; choose another name");
    assert_eq!(fs::read(&existing).unwrap(), b"the user's own result");
    let error = world
        .library
        .copy_to_output(world.project, &NativePath::from_path(&existing), &native("Ha-2.xisf"))
        .await
        .unwrap_err();
    refused(&error, "already in Output/");
    let link = world.processing().join("WBPP/link.xisf");
    fs_pathsafe::create_symlink(&source, &link).unwrap();
    let error = world
        .library
        .copy_to_output(world.project, &NativePath::from_path(&link), &native("link.xisf"))
        .await
        .unwrap_err();
    refused(&error, "links are not followed");
    for name in ["../escape.xisf", "/abs.xisf"] {
        let as_given = NativePath::from_path(Path::new(name));
        let result = world
            .library
            .copy_to_output(world.project, &NativePath::from_path(&source), &as_given)
            .await;
        assert!(result.is_err(), "{name} leaves Output/");
    }
    let copied = world
        .library
        .copy_to_output(world.project, &NativePath::from_path(&source), &native("Ha-2.xisf"))
        .await
        .unwrap();
    assert_eq!(copied.path, native("Ha-2.xisf"));
    assert!(!world.temp.path().join("escape.xisf").exists());
}

/// RES-FR-07, PREP-FR-19: one operation per Project, and a Closed Project's
/// Output step is read-only: no copy, no Kind or Channel, no Rescan, and
/// its recorded rows refuse every write.
#[tokio::test]
async fn copy_waits_for_another_operation_and_a_closed_output_is_read_only() {
    let world = World::new().await;
    let source = world.processing().join("WBPP/master/masterLight_Ha.xisf");
    write(&source, b"master");
    write(&world.output().join("kept.fit"), b"kept");
    let watch = world.watch();
    world.settled(&watch).await;
    let apply = Uuid::new_v4().to_string();
    world
        .sql(
            "INSERT INTO project_operations (id, project_id, kind, state, reserved_at) \
             VALUES (?1, ?2, 'apply', 'active', ?3)",
            &[&apply, &world.project.to_string(), AT],
        )
        .await
        .unwrap();
    let copy = |name: &'static str| {
        let library = Arc::clone(&world.library);
        let source = NativePath::from_path(&source);
        let project = world.project;
        async move { library.copy_to_output(project, &source, &native(name)).await }
    };
    refused(&copy("busy.xisf").await.unwrap_err(), "Apply is already running");
    assert!(!world.output().join("busy.xisf").exists());
    world
        .sql(
            "UPDATE project_operations SET state = 'settled', settled_at = ?2 WHERE id = ?1",
            &[&apply, AT],
        )
        .await
        .unwrap();

    world.close().await;
    refused(&copy("closed.xisf").await.unwrap_err(), "read-only");
    assert!(!world.output().join("closed.xisf").exists());
    let catalog = world.library.catalog();
    let kept = native("kept.fit");
    let details = catalog.set_output_details(world.project, &kept, None, Some("L".into()));
    refused(&details.await.unwrap_err(), "read-only");
    refused(&watch.rescan(world.project).await.unwrap_err(), "read-only");
    let error = world
        .sql("DELETE FROM project_outputs WHERE project_id = ?1", &[&world.project.to_string()])
        .await
        .unwrap_err();
    assert!(error.contains("read-only"), "{error}");
    fs::remove_file(world.output().join("kept.fit")).unwrap();
    tokio::time::sleep(FAST.window * 2).await;
    assert_eq!(paths(&world.outputs().await), ["kept.fit"], "a Closed Project is not watched");
    watch.shutdown().await;
}

/// RES-AC-28, PV-RES-SC-04: a tool rerun that overwrites `Processing/`
/// changes zero files in `Output/`, and the Output step lists the same
/// Results.
#[tokio::test]
async fn a_tool_rerun_changes_no_output_byte() {
    let world = World::new().await;
    let master = world.processing().join("WBPP/master/masterLight_Ha.xisf");
    stack(&master, &[("IMAGETYP", "'Light'"), ("STACKCNT", "40")]);
    let watch = world.watch();
    world
        .library
        .copy_to_output(world.project, &NativePath::from_path(&master), &native("Ha.xisf"))
        .await
        .unwrap();
    write(&world.output().join("final/HOO.tif"), b"the user's final image");
    let before_listing = world.settled(&watch).await;
    let before = tree(&world.output());

    // WBPP runs again: it rewrites its master and its other files.
    stack(&master, &[("IMAGETYP", "'Light'"), ("STACKCNT", "44")]);
    write(&world.processing().join("WBPP/calibrated/light_0001_c.xisf"), b"rerun");
    write(&world.processing().join("WBPP/logs/run.log"), b"rerun log");
    let after_listing = world.settled(&watch).await;
    assert_eq!(tree(&world.output()), before, "no byte, name or time in Output/ changed");
    assert_eq!(after_listing, before_listing);
    let ha = find(&after_listing, "Ha.xisf");
    assert_eq!(ha.origin, OutputOrigin::Copied);
    assert_ne!(ha.sha256.as_deref(), Some(digest(&master).as_str()));
    watch.shutdown().await;
}

// ── The Processing master offer ──────────────────────────────────────────────

/// RES-AC-15, RES-FR-11, CAL-FR-06: a generated master found in
/// `Processing/` is offered once per digest, wherever a rerun writes it; new
/// bytes are a new offer; a raw frame and a light master are never offered;
/// a copy of an offered master is prefilled as that calibration master.
#[tokio::test]
async fn a_generated_master_is_offered_once_per_digest() {
    let world = World::new().await;
    let dark = world.processing().join("WBPP/master/masterDark_300s.fit");
    stack(&dark, &MASTER_DARK);
    stack(&world.processing().join("WBPP/darks/dark_0001.fit"), &[("IMAGETYP", "'Dark'")]);
    stack(
        &world.processing().join("WBPP/master/masterLight_Ha.fit"),
        &[("IMAGETYP", "'Light'"), ("STACKCNT", "40")],
    );
    let watch = world.watch();
    world.settled(&watch).await;
    let offers = world.offers().await;
    assert_eq!(offers.len(), 1, "{offers:#?}");
    assert_eq!(offers[0].path, native("WBPP/master/masterDark_300s.fit"));
    assert_eq!(offers[0].sha256, digest(&dark));
    assert_eq!(offers[0].classification.kind, InputKind::Dark);
    assert_eq!(offers[0].state, MasterOfferState::Offered);
    assert!(world.outputs().await.is_empty(), "a master is not a Result until copied");

    world.settled(&watch).await;
    fs::create_dir_all(world.processing().join("WBPP/master-2")).unwrap();
    fs::copy(&dark, world.processing().join("WBPP/master-2/masterDark_300s.fit")).unwrap();
    world.settled(&watch).await;
    assert_eq!(world.offers().await.len(), 1, "a digest is offered once, whatever its path");

    stack(&dark, &[("IMAGETYP", "'Dark'"), ("STACKCNT", "21")]);
    world.settled(&watch).await;
    let offers = world.offers().await;
    assert_eq!(offers.len(), 2, "new bytes are a new offer");
    assert_eq!(offers[1].sha256, digest(&dark));

    let copied = world
        .library
        .copy_to_output(world.project, &NativePath::from_path(&dark), &native("masterDark.fit"))
        .await
        .unwrap();
    assert_eq!(copied.kind, Some(OutputKind::CalibrationMaster { input: InputKind::Dark }));
    watch.shutdown().await;
}

/// astro_plan-ixjo4 (J26 S8-S9c, RES-FR-11, CAL-FR-06, CAL-FR-15): the Output
/// step lists every offer of the Project, a hidden one as hidden. A dark or
/// bias carries its age from the header's DATE-OBS (not from when it was
/// offered) and whether it is old; a flat is exempt.
#[tokio::test]
async fn processing_master_offers_list_age_from_capture_date_and_hidden() {
    let world = World::new().await;
    let today = time::OffsetDateTime::now_utc().date();
    let stamp = |days: i64| format!("'{}T22:00:00'", today - time::Duration::days(days));
    let write = |name: &str, kind: &str, days: i64| {
        stack(
            &world.processing().join("WBPP/master").join(name),
            &[("IMAGETYP", kind), ("STACKCNT", "20"), ("DATE-OBS", &stamp(days))],
        );
    };
    write("masterDark.fit", "'Dark'", 120);
    write("masterBias.fit", "'Bias'", 10);
    write("masterFlat.fit", "'Flat'", 400);
    let watch = world.watch();
    world.settled(&watch).await;

    let listed = world.library.project_processing_master_offers(world.project).await.unwrap();
    let by = |name: &str| {
        listed.iter().find(|row| row.offer.path.display().ends_with(name)).unwrap().clone()
    };
    assert_eq!(listed.len(), 3, "{listed:#?}");
    let dark = by("masterDark.fit");
    assert_eq!((dark.age_days, dark.old, dark.hidden), (Some(120), true, false));
    let bias = by("masterBias.fit");
    assert_eq!((bias.age_days, bias.old), (Some(10), false));
    let flat = by("masterFlat.fit");
    assert_eq!((flat.age_days, flat.old), (None, false), "a flat is exempt from the Old badge");

    world.library.dismiss_processing_master(dark.offer.id, &dark.offer.sha256).await.unwrap();
    let dark = world
        .library
        .project_processing_master_offers(world.project)
        .await
        .unwrap()
        .into_iter()
        .find(|row| row.offer.id == dark.offer.id)
        .unwrap();
    assert!(dark.hidden, "a hidden offer is listed as hidden");
    assert_eq!(dark.offer.state, MasterOfferState::Dismissed);

    world.library.restore_processing_master(dark.offer.id, &dark.offer.sha256).await.unwrap();
    let dark = world.listed(dark.offer.id).await;
    assert!(!dark.hidden, "a restored offer is listed as offered again");
    assert_eq!(dark.offer.state, MasterOfferState::Offered);
    watch.shutdown().await;
}

/// ixjo4 review: the age belongs to the digest the offer names. A hidden old
/// dark rewritten at its path with a fresh dark, and then replaced by a link
/// to a fresh dark outside `Processing/`, keeps the age of the bytes it
/// offered; the fresh bytes are their own offer with their own age.
#[tokio::test]
async fn a_hidden_offer_keeps_its_own_age_after_its_path_is_replaced() {
    let world = World::new().await;
    let source = world.processing().join("WBPP/master/masterDark.fit");
    dated_dark(&source, 120);
    let watch = world.watch();
    world.settled(&watch).await;
    let [old] = <[_; 1]>::try_from(world.offers().await).unwrap();
    world.library.dismiss_processing_master(old.id, &old.sha256).await.unwrap();
    assert_eq!(world.listed(old.id).await.age_days, Some(120));

    dated_dark(&source, 10);
    world.settled(&watch).await;
    watch.shutdown().await;
    let listed = world.library.project_processing_master_offers(world.project).await.unwrap();
    assert_eq!(listed.len(), 2, "{listed:#?}");
    let hidden = world.listed(old.id).await;
    assert_eq!((hidden.age_days, hidden.old, hidden.hidden), (Some(120), true, true));
    let fresh = listed.iter().find(|row| row.offer.id != old.id).unwrap();
    assert_eq!((fresh.age_days, fresh.old), (Some(10), false));

    #[cfg(unix)]
    {
        let outside = world.temp.path().join("elsewhere/masterDark.fit");
        dated_dark(&outside, 1);
        fs::remove_file(&source).unwrap();
        std::os::unix::fs::symlink(&outside, &source).unwrap();
        assert_eq!(world.listed(old.id).await.age_days, Some(120), "a link is never read");
    }
}

/// ixjo4 review: an offer recorded before dates were kept is dated from its
/// file only while that file holds the offered bytes and is reached without
/// a link; a rewrite at the same path or a link leaves it undated.
#[tokio::test]
async fn an_undated_offer_reads_a_date_only_from_its_verified_file() {
    let world = World::new().await;
    let relative = native("WBPP/master/masterDark.fit");
    let source = world.processing().join("WBPP/master/masterDark.fit");
    dated_dark(&source, 120);
    let classification = Classification {
        kind: InputKind::Dark,
        master: Some(MasterEvidence {
            basis: MasterBasis::HeaderStackCount,
            stack_count: Some(20),
            detector: "test".into(),
        }),
    };
    let offer = world
        .library
        .catalog()
        .offer_processing_master(world.project, &relative, &digest(&source), &classification, None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(offer.captured_on, None);
    assert_eq!(world.listed(offer.id).await.age_days, Some(120), "the file holds its bytes");

    dated_dark(&source, 10);
    assert_eq!(world.listed(offer.id).await.age_days, None, "other bytes give no date");

    #[cfg(unix)]
    {
        let outside = world.temp.path().join("elsewhere/masterDark.fit");
        dated_dark(&outside, 120);
        assert_eq!(digest(&outside), offer.sha256);
        fs::remove_file(&source).unwrap();
        std::os::unix::fs::symlink(&outside, &source).unwrap();
        assert_eq!(world.listed(offer.id).await.age_days, None, "a link is never read");
    }
}

/// ixjo4 review: the Output basis, the offers and the Old threshold are read
/// from one snapshot. While a location change and then an offer commit in
/// turn, every read that holds an offer also holds the location it followed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn processing_master_basis_is_one_snapshot() {
    let world = Arc::new(World::new().await);
    // Many recorded Output rows make the basis read long, so a split read
    // would see the writes land between its parts.
    write(&world.output().join("final.tif"), b"result");
    let watch = world.watch();
    world.settled(&watch).await;
    watch.shutdown().await;
    world
        .sql(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 20000) \
             INSERT INTO project_outputs SELECT o.project_id, randomblob(16), o.observation, \
             o.state, o.origin, o.panel_group_id, o.sha256, o.first_seen_at, \
             o.last_observed_at FROM project_outputs o, n WHERE o.project_id = ?1",
            &[&world.project.to_string()],
        )
        .await
        .unwrap();
    let rounds = 300;
    // A handshake, not timing: each write starts while a read is in flight,
    // and the second half waits for a second read, so the reads overlap the
    // writes on any scheduler, however slow.
    let (reading, mut read_state) = tokio::sync::watch::channel((0_u32, false));
    let classification = Classification {
        kind: InputKind::Dark,
        master: Some(MasterEvidence {
            basis: MasterBasis::HeaderStackCount,
            stack_count: Some(20),
            detector: "test".into(),
        }),
    };
    let writer = {
        let world = Arc::clone(&world);
        tokio::spawn(async move {
            let options = SqliteConnectOptions::new().filename(&world.db);
            let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
            for round in 1..=rounds {
                let started = if round > rounds / 2 { 2 } else { 1 };
                read_state
                    .wait_for(|&(reads, in_flight)| in_flight && reads >= started)
                    .await
                    .unwrap();
                let parent =
                    NativePath::from_path(&world.temp.path().join(format!("Astro{round}")));
                sqlx::query("UPDATE projects SET processing_parent = ?2 WHERE id = ?1")
                    .bind(world.project.to_string())
                    .bind(serde_json::to_string(&parent).unwrap())
                    .execute(&mut conn)
                    .await
                    .unwrap();
                let path = native(&format!("WBPP/master/masterDark_{round}.fit"));
                let sha256 = format!("{round:064x}");
                world
                    .library
                    .catalog()
                    .offer_processing_master(world.project, &path, &sha256, &classification, None)
                    .await
                    .unwrap();
            }
            conn.close().await.unwrap();
        })
    };
    let mut reads = 0;
    while !writer.is_finished() || reads == 0 {
        reading.send_modify(|(started, in_flight)| {
            *started += 1;
            *in_flight = true;
        });
        let (basis, offers, _) =
            world.library.catalog().processing_master_basis(world.project).await.unwrap();
        reading.send_modify(|(_, in_flight)| *in_flight = false);
        let parent = basis.parent.map_or(0, |parent| {
            parent.display().rsplit("Astro").next().unwrap().parse::<u32>().unwrap_or(0)
        });
        let newest = u32::try_from(offers.len()).unwrap();
        assert!(newest <= parent, "offer {newest} read with the location of round {parent}");
        reads += 1;
    }
    writer.await.unwrap();
    assert!(reads > 1, "the reads overlapped the writes");
}

/// wre19.5 review: a copy of an offered master leaves the offer on the file
/// it named, so deleting the copy leaves Restore reading a file that exists.
#[tokio::test]
async fn a_copy_of_an_offered_master_leaves_the_offer_where_it_was() {
    let world = World::new().await;
    let source = world.processing().join("WBPP/master/masterDark_300s.fit");
    stack(&source, &MASTER_DARK);
    let watch = world.watch();
    world.settled(&watch).await;
    let copy = world.processing().join("WBPP/master-2/masterDark_300s.fit");
    fs::create_dir_all(copy.parent().unwrap()).unwrap();
    fs::copy(&source, &copy).unwrap();
    world.settled(&watch).await;
    let [offer] = <[_; 1]>::try_from(world.offers().await).unwrap();
    assert_eq!(offer.path, native("WBPP/master/masterDark_300s.fit"), "the original still exists");

    fs::remove_file(&copy).unwrap();
    world.settled(&watch).await;
    watch.shutdown().await;
    world.library.dismiss_processing_master(offer.id, &offer.sha256).await.unwrap();
    let restored = world.library.restore_processing_master(offer.id, &offer.sha256).await.unwrap();
    assert_eq!(restored.state, MasterOfferState::Offered);
}

/// wre19.5 round 2: copy A to B, both settle, then delete A. The one watcher
/// declined B before; it must revisit B, so the offer (same id) follows B and
/// Restore succeeds.
#[tokio::test]
async fn deleting_the_named_original_of_a_copy_moves_the_offer_to_the_copy() {
    let world = World::new().await;
    let source = world.processing().join("WBPP/master/masterDark_300s.fit");
    stack(&source, &MASTER_DARK);
    let watch = world.watch();
    world.settled(&watch).await;
    let copy = world.processing().join("WBPP/master-2/masterDark_300s.fit");
    fs::create_dir_all(copy.parent().unwrap()).unwrap();
    fs::copy(&source, &copy).unwrap();
    world.settled(&watch).await;
    let [offer] = <[_; 1]>::try_from(world.offers().await).unwrap();
    assert_eq!(offer.path, native("WBPP/master/masterDark_300s.fit"));

    fs::remove_file(&source).unwrap();
    world.settled(&watch).await;
    world.settled(&watch).await;
    let [after] = <[_; 1]>::try_from(world.offers().await).unwrap();
    assert_eq!((after.id, &after.path), (offer.id, &native("WBPP/master-2/masterDark_300s.fit")));
    world.library.dismiss_processing_master(offer.id, &offer.sha256).await.unwrap();
    world.library.restore_processing_master(offer.id, &offer.sha256).await.unwrap();
    watch.shutdown().await;
}

/// wre19.5 round 2: replacing the named original with different bytes does not
/// leave the offer on bytes it never had; the copy still holds them.
#[tokio::test]
async fn replacing_the_named_original_of_a_copy_moves_the_offer_to_the_copy() {
    let world = World::new().await;
    let source = world.processing().join("WBPP/master/masterDark_300s.fit");
    stack(&source, &MASTER_DARK);
    let watch = world.watch();
    world.settled(&watch).await;
    let copy = world.processing().join("WBPP/master-2/masterDark_300s.fit");
    fs::create_dir_all(copy.parent().unwrap()).unwrap();
    fs::copy(&source, &copy).unwrap();
    world.settled(&watch).await;
    let [offer] = <[_; 1]>::try_from(world.offers().await).unwrap();

    stack(&source, &[("IMAGETYP", "'Dark'"), ("STACKCNT", "35")]);
    world.settled(&watch).await;
    world.settled(&watch).await;
    let offers = world.offers().await;
    let named = offers.iter().find(|candidate| candidate.id == offer.id).unwrap();
    assert_eq!(named.path, native("WBPP/master-2/masterDark_300s.fit"));
    world.library.dismiss_processing_master(offer.id, &offer.sha256).await.unwrap();
    world.library.restore_processing_master(offer.id, &offer.sha256).await.unwrap();
    watch.shutdown().await;
}

/// wre19.5 round 3: after a restart the watcher has read nothing yet. A copy
/// A that sorts before the offer's file Z is declined while Z holds the bytes;
/// once Z is deleted, the offer (same id) follows A and Restore reads A.
#[tokio::test]
async fn after_a_restart_deleting_the_named_file_moves_the_offer_to_an_earlier_copy() {
    let world = World::new().await;
    let named = world.processing().join("WBPP/zeta/masterDark_300s.fit");
    stack(&named, &MASTER_DARK);
    let watch = world.watch();
    world.settled(&watch).await;
    watch.shutdown().await;
    let [offer] = <[_; 1]>::try_from(world.offers().await).unwrap();
    assert_eq!(offer.path, native("WBPP/zeta/masterDark_300s.fit"));
    let copy = world.processing().join("WBPP/alpha/masterDark_300s.fit");
    fs::create_dir_all(copy.parent().unwrap()).unwrap();
    fs::copy(&named, &copy).unwrap();
    // As old as Z, so both settle in one pass and A is read before Z.
    let opened = fs::OpenOptions::new().write(true).open(&copy).unwrap();
    opened.set_modified(modified(&named)).unwrap();
    drop(opened);

    let watch = world.watch();
    // The tick passes settle and read both, A first; no Rescan follows, so
    // no pass runs again before Z goes.
    watch.rescan(world.project).await.unwrap();
    tokio::time::sleep(FAST.window * 3).await;
    let [kept] = <[_; 1]>::try_from(world.offers().await).unwrap();
    assert_eq!(kept.path, offer.path, "Z still holds the bytes");
    fs::remove_file(&named).unwrap();
    world.settled(&watch).await;
    world.settled(&watch).await;
    watch.shutdown().await;
    let [after] = <[_; 1]>::try_from(world.offers().await).unwrap();
    assert_eq!((after.id, &after.path), (offer.id, &native("WBPP/alpha/masterDark_300s.fit")));
    world.library.dismiss_processing_master(offer.id, &offer.sha256).await.unwrap();
    let restored = world.library.restore_processing_master(offer.id, &offer.sha256).await.unwrap();
    assert_eq!(restored.state, MasterOfferState::Offered);
}

/// wre19.5 round 3: an offer's file reached through a linked folder is one
/// Restore refuses, so a copy below `Processing/` takes the offer.
#[cfg(unix)]
#[tokio::test]
async fn a_named_file_behind_a_linked_folder_moves_the_offer_to_a_copy() {
    let world = World::new().await;
    let folder = world.processing().join("WBPP/zeta");
    let named = folder.join("masterDark_300s.fit");
    stack(&named, &MASTER_DARK);
    let watch = world.watch();
    world.settled(&watch).await;
    watch.shutdown().await;
    let [offer] = <[_; 1]>::try_from(world.offers().await).unwrap();
    let copy = world.processing().join("WBPP/alpha/masterDark_300s.fit");
    fs::create_dir_all(copy.parent().unwrap()).unwrap();
    fs::copy(&named, &copy).unwrap();
    let elsewhere = world.temp.path().join("elsewhere");
    fs::rename(&folder, &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &folder).unwrap();
    assert!(named.is_file(), "the link still reaches the bytes");

    let watch = world.watch();
    world.settled(&watch).await;
    world.settled(&watch).await;
    watch.shutdown().await;
    let [after] = <[_; 1]>::try_from(world.offers().await).unwrap();
    assert_eq!((after.id, &after.path), (offer.id, &native("WBPP/alpha/masterDark_300s.fit")));
    world.library.dismiss_processing_master(offer.id, &offer.sha256).await.unwrap();
    world.library.restore_processing_master(offer.id, &offer.sha256).await.unwrap();
}

/// wre19.5 round 3: an offer's file that cannot be read for a while is not
/// taken for gone; the copy waits, and the offer stays once it reads again.
#[cfg(unix)]
#[tokio::test]
async fn an_unreadable_named_file_keeps_its_offer() {
    use std::os::unix::fs::PermissionsExt;
    let world = World::new().await;
    let named = world.processing().join("WBPP/zeta/masterDark_300s.fit");
    stack(&named, &MASTER_DARK);
    let watch = world.watch();
    world.settled(&watch).await;
    let [offer] = <[_; 1]>::try_from(world.offers().await).unwrap();
    let copy = world.processing().join("WBPP/alpha/masterDark_300s.fit");
    fs::create_dir_all(copy.parent().unwrap()).unwrap();
    fs::copy(&named, &copy).unwrap();
    fs::set_permissions(&named, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read(&named).is_ok() {
        // Running as a user that reads any file: nothing to test.
        fs::set_permissions(&named, fs::Permissions::from_mode(0o644)).unwrap();
        watch.shutdown().await;
        return;
    }
    world.settled(&watch).await;
    world.settled(&watch).await;
    let [unread] = <[_; 1]>::try_from(world.offers().await).unwrap();
    assert_eq!(unread.path, offer.path, "an unreadable file is not a missing one");

    fs::set_permissions(&named, fs::Permissions::from_mode(0o644)).unwrap();
    world.settled(&watch).await;
    world.settled(&watch).await;
    watch.shutdown().await;
    let [after] = <[_; 1]>::try_from(world.offers().await).unwrap();
    assert_eq!((after.id, &after.path), (offer.id, &offer.path), "Z holds the bytes again");
    world.library.dismiss_processing_master(offer.id, &offer.sha256).await.unwrap();
    world.library.restore_processing_master(offer.id, &offer.sha256).await.unwrap();
}

/// wre19.5 review: a master moved (the old file gone) takes its offer along,
/// and Restore then reads the new path.
#[tokio::test]
async fn a_moved_master_takes_its_offer_and_restore_reads_the_new_path() {
    let world = World::new().await;
    let source = world.processing().join("WBPP/master/masterDark_300s.fit");
    stack(&source, &MASTER_DARK);
    let watch = world.watch();
    world.settled(&watch).await;
    let [offer] = <[_; 1]>::try_from(world.offers().await).unwrap();
    let moved = world.processing().join("WBPP/rerun/masterDark_300s.fit");
    fs::create_dir_all(moved.parent().unwrap()).unwrap();
    fs::rename(&source, &moved).unwrap();
    world.settled(&watch).await;
    watch.shutdown().await;
    let [after] = <[_; 1]>::try_from(world.offers().await).unwrap();
    assert_eq!((after.id, &after.path), (offer.id, &native("WBPP/rerun/masterDark_300s.fit")));
    world.library.dismiss_processing_master(offer.id, &offer.sha256).await.unwrap();
    world.library.restore_processing_master(offer.id, &offer.sha256).await.unwrap();
}

/// wre19.5 round 4: a folder made at the old filename right after the move is
/// not a file holding the bytes, so the offer still follows the moved file.
#[tokio::test]
async fn a_folder_at_a_moved_master_old_name_still_lets_the_offer_follow() {
    let world = World::new().await;
    let source = world.processing().join("WBPP/master/masterDark_300s.fit");
    stack(&source, &MASTER_DARK);
    let watch = world.watch();
    world.settled(&watch).await;
    let [offer] = <[_; 1]>::try_from(world.offers().await).unwrap();
    let moved = world.processing().join("WBPP/rerun/masterDark_300s.fit");
    fs::create_dir_all(moved.parent().unwrap()).unwrap();
    fs::rename(&source, &moved).unwrap();
    fs::create_dir(&source).unwrap();
    world.settled(&watch).await;
    world.settled(&watch).await;
    watch.shutdown().await;
    let [after] = <[_; 1]>::try_from(world.offers().await).unwrap();
    assert_eq!((after.id, &after.path), (offer.id, &native("WBPP/rerun/masterDark_300s.fit")));
    world.library.dismiss_processing_master(offer.id, &offer.sha256).await.unwrap();
    world.library.restore_processing_master(offer.id, &offer.sha256).await.unwrap();
}

/// RES-FR-11, CAL-FR-06: Hide on a generated master offer and its Restore
/// change only the catalog decision; the source keeps its bytes and digest.
/// A digest or id the offer does not have is refused.
#[tokio::test]
async fn a_hidden_master_offer_is_restored_while_its_source_is_unchanged() {
    let world = World::new().await;
    let source = world.processing().join("WBPP/master/masterDark_300s.fit");
    stack(&source, &MASTER_DARK);
    let watch = world.watch();
    world.settled(&watch).await;
    watch.shutdown().await;
    let [offer] = <[_; 1]>::try_from(world.offers().await).unwrap();
    let before = (fs::read(&source).unwrap(), digest(&source));

    let hidden = world.library.dismiss_processing_master(offer.id, &offer.sha256).await.unwrap();
    assert_eq!(hidden.state, MasterOfferState::Dismissed);
    let restored = world.library.restore_processing_master(offer.id, &offer.sha256).await.unwrap();
    assert_eq!(restored.state, MasterOfferState::Offered);
    assert_eq!(restored.sha256, before.1);
    assert_eq!((fs::read(&source).unwrap(), digest(&source)), before, "the source stays put");

    let stale = "0".repeat(64);
    assert_eq!(
        world.library.dismiss_processing_master(offer.id, &stale).await.unwrap_err().code(),
        LibraryErrorCode::InvalidInput
    );
    assert_eq!(
        world
            .library
            .dismiss_processing_master(Uuid::new_v4(), &offer.sha256)
            .await
            .unwrap_err()
            .code(),
        LibraryErrorCode::NotFound
    );
    world.library.dismiss_processing_master(offer.id, &offer.sha256).await.unwrap();
    assert_eq!(
        world.library.restore_processing_master(offer.id, &stale).await.unwrap_err().code(),
        LibraryErrorCode::InvalidInput
    );
    assert_eq!(world.offers().await[0].state, MasterOfferState::Dismissed);
}
/// RES-FR-07, CAL-FR-06: Hide and Restore refuse a Closed or Archived
/// Project's read-only Output step and leave its offer unchanged.
#[tokio::test]
async fn a_master_offer_cannot_be_hidden_or_restored_on_a_closed_or_archived_project() {
    for (lifecycle, reason) in [
        ("closed", MasterRefusalReason::ProjectClosed),
        ("archived", MasterRefusalReason::ProjectArchived),
    ] {
        let world = World::new().await;
        let source = world.processing().join("WBPP/master/masterDark_300s.fit");
        stack(&source, &MASTER_DARK);
        let watch = world.watch();
        world.settled(&watch).await;
        watch.shutdown().await;
        let [offer] = <[_; 1]>::try_from(world.offers().await).unwrap();
        world.library.dismiss_processing_master(offer.id, &offer.sha256).await.unwrap();

        world.lock(lifecycle).await;
        let hidden = world.library.dismiss_processing_master(offer.id, &offer.sha256).await;
        locked(&hidden.unwrap_err(), reason, offer.id);
        let restored = world.library.restore_processing_master(offer.id, &offer.sha256).await;
        locked(&restored.unwrap_err(), reason, offer.id);
        assert_eq!(world.offers().await[0].state, MasterOfferState::Dismissed);
    }
}

/// A hidden offer is not restored once its source changed or is gone: the
/// offer names those bytes; changed bytes are offered afresh by the next pass.
#[tokio::test]
async fn a_hidden_master_offer_is_not_restored_after_its_source_changed() {
    let world = World::new().await;
    let source = world.processing().join("WBPP/master/masterDark_300s.fit");
    stack(&source, &MASTER_DARK);
    let watch = world.watch();
    world.settled(&watch).await;
    watch.shutdown().await;
    let [offer] = <[_; 1]>::try_from(world.offers().await).unwrap();
    world.library.dismiss_processing_master(offer.id, &offer.sha256).await.unwrap();

    stack(&source, &[("IMAGETYP", "'Dark'"), ("STACKCNT", "21")]);
    let rewritten = world.library.restore_processing_master(offer.id, &offer.sha256).await;
    assert_eq!(rewritten.unwrap_err().code(), LibraryErrorCode::InvalidInput);

    fs::remove_file(&source).unwrap();
    let removed = world.library.restore_processing_master(offer.id, &offer.sha256).await;
    assert_eq!(removed.unwrap_err().code(), LibraryErrorCode::InvalidInput);

    fs::remove_dir_all(world.processing().join("WBPP/master")).unwrap();
    let folder_gone = world.library.restore_processing_master(offer.id, &offer.sha256).await;
    assert_eq!(folder_gone.unwrap_err().code(), LibraryErrorCode::InvalidInput);
    assert_eq!(world.offers().await[0].state, MasterOfferState::Dismissed);
}

/// RES-FR-06, CAL-FR-06: Clean up, Trash and Close never take anything in
/// `Output/` or a master `Processing/` offered; other tool files are theirs.
#[tokio::test]
async fn output_and_offered_masters_are_protected() {
    let world = World::new().await;
    let dark = world.processing().join("WBPP/master/masterDark_300s.fit");
    stack(&dark, &MASTER_DARK);
    let calibrated = world.processing().join("WBPP/calibrated/light_0001_c.xisf");
    write(&calibrated, b"calibrated");
    write(&world.output().join("final/HOO.tif"), b"final");
    let watch = world.watch();
    world.settled(&watch).await;
    let protection = world.library.output_protection(world.project).await.unwrap();
    assert!(protection.protects(&world.output().join("final/HOO.tif")));
    assert!(protection.protects(&world.output()));
    assert!(protection.protects(&dark));
    assert!(!protection.protects(&calibrated));
    assert!(!protection.protects(&world.folder().join(layout::VIEW_FOLDER).join("x.fit")));
    watch.shutdown().await;
}

// ── Restart ──────────────────────────────────────────────────────────────────

/// Startup: an interrupted Copy to Output finishes and is listed; files
/// settled before the restart stay Settled; files saved while the app was
/// closed are found; shutdown stops the watcher.
#[tokio::test]
async fn a_restart_finishes_copies_and_finds_what_arrived_while_closed() {
    let world = World::new().await;
    write(&world.output().join("settled.fit"), b"settled before");
    let watch = world.watch();
    world.settled(&watch).await;
    watch.shutdown().await;
    refused(&watch.rescan(world.project).await.unwrap_err(), "stopped");

    write(&world.output().join("while-closed.fit"), b"saved while the app was closed");
    let source = world.processing().join("WBPP/master/masterLight_Ha.xisf");
    write(&source, b"master");
    let source_path = source.clone();
    let evidence = tokio::task::spawn_blocking(move || {
        let fingerprint = inventory::probe_fingerprint(&source_path).unwrap();
        EntryEvidence {
            path: NativePath::from_path(&source_path),
            root: None,
            kind: EntryKind::File,
            fingerprint,
            sha256: Some(digest(&source_path)),
        }
    })
    .await
    .unwrap();
    let planned = OutputObservation {
        path: native("interrupted.xisf"),
        kind: None,
        channel: None,
        panel_group_id: None,
        state: OutputState::Settled,
        size_bytes: evidence.fingerprint.size_bytes,
        fingerprint: None,
        sha256: evidence.sha256.clone(),
        origin: OutputOrigin::Copied,
    };
    let destination = TransferDestination {
        root: NativePath::from_path(&world.folder()),
        relative: NativePath::from_path(&Path::new(layout::OUTPUT_FOLDER).join("interrupted.xisf")),
    };
    // The process stopped right after the copy was reserved and journaled.
    world
        .library
        .catalog()
        .begin_output_copy(world.project, &evidence, &destination, &planned)
        .await
        .unwrap();

    let slow = OutputWatchSettings { window: Duration::from_secs(60), ..FAST };
    let restarted = OutputWatch::start_with(&world.library, slow);
    let outputs = world.until(|outputs| outputs.len() == 3).await;
    assert_eq!(paths(&outputs), ["interrupted.xisf", "settled.fit", "while-closed.fit"]);
    assert_eq!(
        find(&outputs, "settled.fit").state,
        OutputState::Settled,
        "settled before the restart"
    );
    assert_eq!(find(&outputs, "while-closed.fit").state, OutputState::Settling);
    let interrupted = find(&outputs, "interrupted.xisf");
    assert_eq!(
        (interrupted.origin, interrupted.sha256.as_deref()),
        (OutputOrigin::Copied, Some(digest(&source).as_str()))
    );
    assert_eq!(digest(&world.output().join("interrupted.xisf")), digest(&source));
    assert!(world
        .library
        .catalog()
        .active_project_operation(world.project)
        .await
        .unwrap()
        .is_none());
    restarted.shutdown().await;
}

// ── The catalog contract ─────────────────────────────────────────────────────

/// A pass read before a Copy to Output started is stale and writes nothing;
/// the copy's own record settles before its operation.
#[tokio::test]
async fn a_pass_read_before_a_copy_started_is_stale() {
    let world = World::new().await;
    let catalog = world.library.catalog();
    let basis = catalog.output_basis(world.project).await.unwrap();
    assert!(!basis.copying);
    let source = world.processing().join("WBPP/master/masterLight_Ha.xisf");
    write(&source, b"master");
    let fingerprint = inventory::probe_fingerprint(&source).unwrap();
    let evidence = EntryEvidence {
        path: NativePath::from_path(&source),
        root: None,
        kind: EntryKind::File,
        fingerprint,
        sha256: Some(digest(&source)),
    };
    let planned = OutputObservation {
        path: native("copy.xisf"),
        kind: None,
        channel: None,
        panel_group_id: None,
        state: OutputState::Settled,
        size_bytes: evidence.fingerprint.size_bytes,
        fingerprint: None,
        sha256: evidence.sha256.clone(),
        origin: OutputOrigin::Copied,
    };
    let destination = TransferDestination {
        root: NativePath::from_path(&world.folder()),
        relative: native("Output/copy.xisf"),
    };
    let copy =
        catalog.begin_output_copy(world.project, &evidence, &destination, &planned).await.unwrap();
    let scan = persistence_library::OutputScan {
        project_id: world.project,
        copies: basis.copies,
        folder: persistence_library::OutputFolder::Absent,
    };
    assert!(matches!(
        catalog.record_output_scan(&scan).await.unwrap(),
        persistence_library::OutputScanRecord::Stale
    ));
    let error = world
        .sql(
            "UPDATE project_operations SET state = 'settled', settled_at = ?2 WHERE id = ?1",
            &[&copy.operation_id.to_string(), AT],
        )
        .await
        .unwrap_err();
    assert!(error.contains("settles its copy first"), "{error}");
    let again = catalog.begin_output_copy(world.project, &evidence, &destination, &planned).await;
    refused(&again.unwrap_err(), "Copy to Output is already running");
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

#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn an_offered_master_is_reviewed_as_itself_and_adopted_verified() {
    let world = World::new().await;
    let (calibration, root) = calibration_location(&world).await;
    let (offer, dark) = offered_dark(&world).await;
    let before = fs::read(&dark).unwrap();

    let review = world
        .library
        .calibration_review_adoption(&offer_source(&offer), &into_masters(&calibration))
        .await
        .unwrap();
    assert_eq!(review.source.asset_id, None, "an offer is never an asset");
    assert_eq!(review.source.location_id, None);
    let offered = review.source.offer.as_ref().expect("the review names the offer");
    assert_eq!((offered.offer_id, offered.project_id), (offer.id, world.project));
    assert_eq!(offered.folder, NativePath::from_path(&world.processing()));
    assert_eq!(review.source.relative_path, offer.path);
    assert_eq!(review.source.sha256, digest(&dark));
    assert_eq!(review.classification.kind, InputKind::Dark);
    assert!(matches!(
        &review.origin,
        MasterOrigin::Processing { offer_id, project_id, .. }
            if *offer_id == offer.id && *project_id == world.project
    ));
    assert!(!root.join("masters/masterDark_300s.fit").exists(), "review writes no file");

    let operation = world.library.calibration_adopt(review.id, review.revision).await.unwrap();
    assert_eq!(operation.state, AdoptionState::Completed, "{operation:#?}");
    let installed = root.join("masters/masterDark_300s.fit");
    assert_eq!(digest(&installed), offer.sha256, "the copy holds the offered bytes");
    assert_eq!(fs::read(&dark).unwrap(), before, "the Processing file is left in place");
    assert_eq!(world.offers().await[0].state, MasterOfferState::Adopted);
    let again = world
        .library
        .calibration_review_adoption(
            &offer_source(&offer),
            &AdoptionDestination {
                location_id: calibration.id,
                relative_path: native("masters/again.fit"),
            },
        )
        .await
        .unwrap_err();
    refused(&again, "already adopted");
}

/// RES-FR-07, CAL-FR-16: Calibration's Hide and Restore of a master a Closed or
/// Archived Project generated are refused with the typed reason and the
/// Project's name; the master keeps its state and its file is unchanged.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn a_closed_or_archived_projects_master_cannot_be_hidden_or_restored_in_calibration() {
    const HIDDEN: &str = "SELECT COUNT(*) FROM adopted_masters WHERE hidden_at IS NOT NULL \
         AND json_extract(provenance, '$.origin.projectId') = ?1";
    for (lifecycle, reason) in [
        ("closed", MasterRefusalReason::ProjectClosed),
        ("archived", MasterRefusalReason::ProjectArchived),
    ] {
        for hidden_first in [false, true] {
            let world = World::new().await;
            let (calibration, root) = calibration_location(&world).await;
            let (offer, _dark) = offered_dark(&world).await;
            let review = world
                .library
                .calibration_review_adoption(&offer_source(&offer), &into_masters(&calibration))
                .await
                .unwrap();
            let adopted =
                world.library.calibration_adopt(review.id, review.revision).await.unwrap();
            let master = adopted.master_id.expect("the adopted master");
            let installed = root.join("masters/masterDark_300s.fit");
            let bytes = fs::read(&installed).unwrap();
            if hidden_first {
                world.library.hide_master(master).await.unwrap();
            }

            world.lock(lifecycle).await;
            let refusal = if hidden_first {
                world.library.restore_master(master).await.unwrap_err()
            } else {
                world.library.hide_master(master).await.unwrap_err()
            };
            locked(&refusal, reason, master);
            assert_eq!(world.count(HIDDEN).await, i64::from(hidden_first));
            assert_eq!(fs::read(&installed).unwrap(), bytes);
        }
    }
}

#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn an_offer_whose_bytes_changed_after_review_registers_nothing() {
    let world = World::new().await;
    let (calibration, root) = calibration_location(&world).await;
    let (offer, dark) = offered_dark(&world).await;
    let review = world
        .library
        .calibration_review_adoption(&offer_source(&offer), &into_masters(&calibration))
        .await
        .unwrap();
    stack(&dark, &[("IMAGETYP", "'Dark'"), ("STACKCNT", "21")]);

    let operation = world.library.calibration_adopt(review.id, review.revision).await.unwrap();
    assert_eq!(operation.state, AdoptionState::Failed, "{operation:#?}");
    assert!(operation.master.is_none(), "nothing is registered");
    assert!(!root.join("masters/masterDark_300s.fit").exists(), "no copy is kept");
    assert_eq!(world.offers().await[0].state, MasterOfferState::Offered, "the offer stays");
}

#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn an_offer_review_refuses_stale_bytes_and_an_occupied_destination() {
    let world = World::new().await;
    let (calibration, root) = calibration_location(&world).await;
    let (offer, dark) = offered_dark(&world).await;

    let stale = AdoptionSource::Offer { offer_id: offer.id, expected_sha256: "00".repeat(32) };
    let error = world
        .library
        .calibration_review_adoption(&stale, &into_masters(&calibration))
        .await
        .unwrap_err();
    refused(&error, "refresh the offer");

    write(&root.join("masters/masterDark_300s.fit"), b"someone else's file");
    let error = world
        .library
        .calibration_review_adoption(&offer_source(&offer), &into_masters(&calibration))
        .await
        .unwrap_err();
    assert_eq!(error.code(), LibraryErrorCode::IdentityConflict, "{error}");
    assert_eq!(fs::read(root.join("masters/masterDark_300s.fit")).unwrap(), b"someone else's file");

    fs::remove_file(root.join("masters/masterDark_300s.fit")).unwrap();
    stack(&dark, &[("IMAGETYP", "'Dark'"), ("STACKCNT", "21")]);
    let error = world
        .library
        .calibration_review_adoption(&offer_source(&offer), &into_masters(&calibration))
        .await
        .unwrap_err();
    refused(&error, "no longer holds the offered master's bytes");
}

/// A probe that, once adoption installs its copy, rewrites the offered file:
/// the source then differs from the review's digest, as a drift between the
/// copy and registration does.
struct DriftAfterInstall {
    inner: platevault_core::library::InventoryProbe,
    installed: PathBuf,
    source: PathBuf,
    fired: std::sync::atomic::AtomicBool,
}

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
struct Bin {
    dir: PathBuf,
}

impl platevault_core::custody::trash::OsTrash for Bin {
    fn support(&self, _entry: &Path, _size_bytes: u64) -> TrashSupport {
        TrashSupport::Supported
    }

    fn move_to_trash(
        &self,
        entry: &Path,
        _reviewed: &dyn Fn(&platevault_core::custody::trash::HeldEntry) -> bool,
    ) -> Result<(), platevault_core::custody::trash::MoveRefused> {
        fs::create_dir_all(&self.dir).unwrap();
        fs::rename(entry, self.dir.join("trashed")).map_err(|error| error.to_string().into())
    }
}

/// CAL-AC-08, CAL-AC-09 (D-W119): an adoption that source drift blocked leaves
/// `PlateVault`'s own verified copy. Restoring the source does not revive that
/// review; a new review is refused naming the copy as `PlateVault`'s own and a
/// reviewed Move to Trash takes it to the OS Trash; adoption then copies,
/// verifies and registers at that destination.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn an_own_copy_left_by_source_drift_is_trashed_after_review_then_adoption_retries() {
    let world = World::new().await;
    let (calibration, root) = calibration_location(&world).await;
    let (offer, dark) = offered_dark(&world).await;
    let destination = into_masters(&calibration);
    let review = world
        .library
        .calibration_review_adoption(&offer_source(&offer), &destination)
        .await
        .unwrap();
    let copy = root.join("masters/masterDark_300s.fit");
    let probe = DriftAfterInstall {
        inner: platevault_core::library::InventoryProbe::default(),
        installed: copy.clone(),
        source: dark.clone(),
        fired: std::sync::atomic::AtomicBool::new(false),
    };
    let failed =
        Box::pin(world.library.catalog().adopt_master(review.id, review.revision, probe)).await;
    let failed = failed.unwrap();
    assert_eq!(failed.state, AdoptionState::Failed, "{failed:#?}");
    assert!(failed.master.is_none() && copy.exists(), "the copy stays, unregistered");
    let copied = fs::read(&copy).unwrap();

    stack(&dark, &MASTER_DARK);
    let retry = world.library.calibration_adopt(review.id, review.revision).await.unwrap_err();
    assert_eq!(retry.code(), LibraryErrorCode::Conflict, "spent: {retry}");
    assert_eq!(retry.response(None, None).scope, Some(NativePath::from_path(&copy)));
    assert_eq!(fs::read(&copy).unwrap(), copied, "the copy is never reused");

    let own = world
        .library
        .calibration_review_adoption(&offer_source(&offer), &destination)
        .await
        .unwrap_err();
    assert_eq!(own.code(), LibraryErrorCode::OwnCopy, "{own}");
    assert_eq!(own.response(None, None).identity, Some(failed.id));

    let bin = Arc::new(Bin { dir: world.temp.path().join("bin") });
    let offered =
        world.library.calibration_review_own_copy_trash(failed.id, bin.clone()).await.unwrap();
    assert_eq!(offered.path, NativePath::from_path(&copy));
    assert_eq!(offered.sha256, review.source.sha256);
    assert_eq!(offered.support, TrashSupport::Supported);
    let stale = world.library.calibration_trash_own_copy(failed.id, "00", bin.clone()).await;
    assert_eq!(stale.unwrap_err().code(), LibraryErrorCode::Conflict);
    assert!(copy.exists(), "a stale review moves nothing");

    let report = world
        .library
        .calibration_trash_own_copy(failed.id, &offered.digest, bin.clone())
        .await
        .unwrap();
    assert_eq!(report.result, OwnCopyTrashOutcome::Moved, "{report:#?}");
    assert!(!copy.exists());
    assert_eq!(fs::read(bin.dir.join("trashed")).unwrap(), copied, "the copy is in the Trash");
    let attempts = world.library.catalog().own_copy_trash_attempts(failed.id).await.unwrap();
    let outcomes: Vec<_> = attempts.iter().map(|attempt| attempt.outcome.clone()).collect();
    assert!(
        matches!(
            outcomes.as_slice(),
            [Some(OwnCopyTrashOutcome::Refused { .. }), Some(OwnCopyTrashOutcome::Moved)]
        ),
        "each attempt records its outcome: {attempts:#?}"
    );

    let fresh = world
        .library
        .calibration_review_adoption(&offer_source(&offer), &destination)
        .await
        .unwrap();
    let adopted = world.library.calibration_adopt(fresh.id, fresh.revision).await.unwrap();
    assert_eq!(adopted.state, AdoptionState::Completed, "{adopted:#?}");
    assert_eq!(digest(&copy), offer.sha256, "copied, verified and registered");
}

/// STO-FR-04: only the copy `PlateVault` left moves. A file that took its path
/// since is refused by the review and stays byte-identical.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn an_own_copy_trash_review_refuses_a_file_that_replaced_the_copy() {
    let world = World::new().await;
    let (calibration, root) = calibration_location(&world).await;
    let (offer, dark) = offered_dark(&world).await;
    let review = world
        .library
        .calibration_review_adoption(&offer_source(&offer), &into_masters(&calibration))
        .await
        .unwrap();
    let copy = root.join("masters/masterDark_300s.fit");
    let probe = DriftAfterInstall {
        inner: platevault_core::library::InventoryProbe::default(),
        installed: copy.clone(),
        source: dark,
        fired: std::sync::atomic::AtomicBool::new(false),
    };
    let failed = Box::pin(world.library.catalog().adopt_master(review.id, review.revision, probe))
        .await
        .unwrap();
    fs::remove_file(&copy).unwrap();
    write(&copy, b"someone else's file");

    let bin = Arc::new(Bin { dir: world.temp.path().join("bin") });
    let error = world.library.calibration_review_own_copy_trash(failed.id, bin).await.unwrap_err();
    assert_eq!(error.code(), LibraryErrorCode::IdentityConflict, "{error}");
    assert_eq!(fs::read(&copy).unwrap(), b"someone else's file");
}

/// Two confirmations of one offer, reviewed for different destinations, overlap:
/// exactly one master registers; the other registers nothing.
#[cfg(unix)]
// shortcut: master adoption is unsupported off unix (require_supported); enable when Windows gains a folder sync
#[tokio::test]
async fn two_overlapping_confirmations_of_one_offer_register_one_master() {
    let world = World::new().await;
    let (calibration, _root) = calibration_location(&world).await;
    let (offer, _dark) = offered_dark(&world).await;
    let review_to = |name: &str| {
        let destination = AdoptionDestination {
            location_id: calibration.id,
            relative_path: native(&format!("masters/{name}.fit")),
        };
        let source = offer_source(&offer);
        let library = &world.library;
        async move { library.calibration_review_adoption(&source, &destination).await.unwrap() }
    };
    let first = review_to("first").await;
    let second = review_to("second").await;

    let (a, b) = tokio::join!(
        world.library.calibration_adopt(first.id, first.revision),
        world.library.calibration_adopt(second.id, second.revision),
    );

    let completed = [&a, &b]
        .iter()
        .filter(|outcome| matches!(outcome, Ok(op) if op.state == AdoptionState::Completed))
        .count();
    assert_eq!(completed, 1, "exactly one confirmation registers: {a:#?} {b:#?}");
    let registered = world
        .library
        .calibration_list_adoptions(Some(AdoptionState::Completed), 0, 50)
        .await
        .unwrap();
    assert_eq!(registered.len(), 1, "{registered:#?}");
}

/// Off unix every adoption review is refused before it touches a file, so Windows
/// keeps coverage of the refusal the gated tests above cannot exercise.
#[cfg(not(unix))]
#[tokio::test]
async fn an_offer_review_is_refused_where_master_adoption_is_unsupported() {
    let world = World::new().await;
    let (calibration, root) = calibration_location(&world).await;
    let (offer, _dark) = offered_dark(&world).await;

    let error = world
        .library
        .calibration_review_adoption(&offer_source(&offer), &into_masters(&calibration))
        .await
        .unwrap_err();
    assert_eq!(error.code(), LibraryErrorCode::SourceUnavailable, "{error}");
    assert!(error.to_string().contains("folder sync"), "{error}");
    assert!(!root.join("masters/masterDark_300s.fit").exists(), "nothing is written");
    assert_eq!(world.offers().await[0].state, MasterOfferState::Offered, "the offer stays");
}

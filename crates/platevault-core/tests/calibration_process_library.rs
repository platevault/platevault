// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only
//! The calibration process on the composed library (J36 P-CAL3, PRJ-FR-17
//! §3; astro-plan-1dhpb): real files and catalog, a recording launcher and
//! the raw frames' bytes as indexed. Each raw set has a durable process; Stack
//! hands its raws over once; the watch detects, imports and registers, and
//! the raws stay in place, pending review or Kept: no path moves or trashes
//! a raw (astro-plan-1dhpb's narrowed scope); a relaunch with
//! nothing written keeps watching without a failure; Home's Open work lists
//! the process with its Project.

#[path = "support/apply.rs"]
mod apply_support;
mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use persistence_library::SourceProbe;
use platevault_core::calibration_process::ProcessHost;
use platevault_core::handoff::{ViewLaunch, ViewLauncher};
use platevault_core::library::{InventoryProbe, Library};
use platevault_core::*;
use uuid::Uuid;

#[derive(Default)]
struct Launcher(Mutex<Vec<ViewLaunch>>);

impl ViewLauncher for Launcher {
    fn launch(&self, launch: &ViewLaunch) -> Result<(), String> {
        self.0.lock().unwrap().push(launch.clone());
        Ok(())
    }
}

/// The Register hooks are process-wide: tests that set them run one at a time.
#[cfg(feature = "test-pacing")]
static REGISTER_HOOKS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Fixture {
    world: apply_support::World,
    launcher: Arc<Launcher>,
    /// Every raw calibration frame with its bytes when the fixture started.
    raws: Vec<(PathBuf, Vec<u8>)>,
    host: ProcessHost,
    profile: Uuid,
    output: PathBuf,
}

async fn fixture() -> Fixture {
    fixture_at(Path::new("Astro-T7/Calibration")).await
}

async fn fixture_at(calibration: &Path) -> Fixture {
    let world = apply_support::world_at(ViewMode::Symlinks, calibration).await;
    // The fixture's masters are 4×4; the raws' catalog evidence says so too.
    world
        .sql("UPDATE assets SET effective = json_set(effective, '$.width', 4, '$.height', 4)", &[])
        .await;
    world.library.match_pending_calibration().await.unwrap();
    let launcher = Arc::new(Launcher::default());
    let host = ProcessHost { launcher: Arc::clone(&launcher) as Arc<dyn ViewLauncher> };
    let root = world.calibration.path.to_path_buf().unwrap();
    let raws = [&apply_support::DARKS[..], &apply_support::HA_FLATS, &apply_support::OIII_FLATS]
        .concat()
        .into_iter()
        .map(|path| (root.join(path), fs::read(root.join(path)).unwrap()))
        .collect();
    let program = world.temp.path().join("siril");
    fs::write(&program, b"").unwrap();
    let profile = world
        .catalog()
        .create_profile(&ProfileInput {
            name: "Siril".into(),
            kind: ProfileKind::Siril,
            executable: Some(NativePath::from_path(&program)),
            args: vec!["-d".into(), "{view}".into()],
            capability_evidence: CapabilityEvidence {
                input_behavior: InputBehavior::ReadOnly,
                proofs: vec![CapabilityProof {
                    capability: Capability::Input,
                    evidence: "reads the raws in place".into(),
                }],
                ..CapabilityEvidence::default()
            },
        })
        .await
        .unwrap()
        .id;
    let output = world.temp.path().join("Stacking/Dark 300 s");
    Fixture { world, launcher, raws, host, profile, output }
}

/// A master dark that records the dark set's camera, gain, offset,
/// binning and exposure.
const DARK_MASTER: [(&str, &str); 8] = [
    ("IMAGETYP", "'Master Dark'"),
    ("NCOMBINE", "20"),
    ("EXPTIME", "300"),
    ("INSTRUME", "'ASI2600MM'"),
    ("GAIN", "100"),
    ("OFFSET", "50"),
    ("XBINNING", "1"),
    ("YBINNING", "1"),
];

const HA_FLAT_MASTER: [(&str, &str); 10] = [
    ("IMAGETYP", "'Master Flat'"),
    ("NCOMBINE", "2"),
    ("FILTER", "'Ha      '"),
    ("INSTRUME", "'ASI2600MM'"),
    ("GAIN", "100"),
    ("OFFSET", "50"),
    ("XBINNING", "1"),
    ("YBINNING", "1"),
    ("TELESCOP", "'RedCat 51'"),
    ("FOCALLEN", "250.0"),
];

fn settled_fits(path: &Path, keywords: &[(&str, &str)]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    support::fits(path, keywords).unwrap();
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_modified(SystemTime::now() - Duration::from_secs(60)).unwrap();
}

impl Fixture {
    fn library(&self) -> &Arc<Library> {
        &self.world.library
    }

    async fn dark_process(&self) -> CalibrationProcess {
        let darks = self.world.session_of(&self.world.calibration, apply_support::DARKS[0]).await;
        let processes = self.library().calibration_processes().await.unwrap();
        processes.into_iter().find(|process| process.session_id == darks.id).unwrap()
    }

    async fn stack(&self) -> CalibrationProcess {
        let process = self.dark_process().await;
        let output = NativePath::from_path(&self.output);
        self.library()
            .calibration_stack(process.id, self.profile, output, &self.host)
            .await
            .unwrap()
    }

    /// The application's finished master in the dark process's output
    /// folder, written long enough ago to read settled.
    async fn write_master(&self) {
        let folder = self.dark_process().await.output_folder.unwrap().to_path_buf().unwrap();
        let keywords = DARK_MASTER;
        settled_fits(&folder.join("master_dark_300s.fits"), &keywords);
    }

    async fn process_of(&self, path: &str) -> CalibrationProcess {
        let session = self.world.session_of(&self.world.calibration, path).await;
        let processes = self.library().calibration_processes().await.unwrap();
        processes.into_iter().find(|process| process.session_id == session.id).unwrap()
    }

    fn raws(&self, paths: &[&str]) -> Vec<PathBuf> {
        let root = self.world.calibration.path.to_path_buf().unwrap();
        paths.iter().map(|path| root.join(path)).collect()
    }

    fn raw_darks(&self) -> Vec<PathBuf> {
        let root = self.world.calibration.path.to_path_buf().unwrap();
        apply_support::DARKS.iter().map(|path| root.join(path)).collect()
    }

    /// Every raw frame is still a file at its original path.
    fn raws_in_place(&self) -> bool {
        self.raws.iter().all(|(path, _)| path.is_file())
    }

    /// Every raw frame is at its original path with its original bytes.
    fn raws_untouched(&self) -> bool {
        self.raws.iter().all(|(path, bytes)| fs::read(path).is_ok_and(|now| now == *bytes))
    }

    async fn keep_raws(&self) {
        let record = self.library().workflow_settings().await.unwrap();
        let mut settings = record.settings;
        settings.calibration.keep_raw_frames = true;
        self.library().save_workflow_settings(record.revision, &settings).await.unwrap();
    }
}

struct Held {
    entered: Mutex<Option<std::sync::mpsc::Sender<()>>>,
    release: Mutex<std::sync::mpsc::Receiver<()>>,
}

impl ViewLauncher for Held {
    fn launch(&self, _: &ViewLaunch) -> Result<(), String> {
        if let Some(entered) = self.entered.lock().unwrap().take() {
            entered.send(()).unwrap();
        }
        self.release.lock().unwrap().recv().unwrap();
        Err("refused".into())
    }
}

// ── Review probes (w2r2-review-2038-5) ───────────────────────────────────────
/// `DARK_MASTER` with `drop` removed and `with` added or replacing.
fn dark_master_with(
    drop: &[&str],
    with: &[(&'static str, &'static str)],
) -> Vec<(&'static str, &'static str)> {
    let mut keywords: Vec<_> = DARK_MASTER
        .into_iter()
        .filter(|(key, _)| !drop.contains(key) && !with.iter().any(|(k, _)| k == key))
        .collect();
    keywords.extend_from_slice(with);
    keywords
}

/// Stack the dark set, write `keywords` as its master named `name`, watch
/// and Detect now; true when no master was registered and no raw moved.
async fn dark_master_refused(name: &str, keywords: &[(&str, &str)]) -> bool {
    let fx = fixture().await;
    let id = fx.stack().await.id;
    let folder = fx.dark_process().await.output_folder.unwrap().to_path_buf().unwrap();
    settled_fits(&folder.join(name), keywords);
    fx.library().calibration_watch(&fx.host, false).await.unwrap();
    let _ = fx.library().calibration_detect_now(id, &fx.host).await;
    let process = fx.library().catalog().calibration_process(id).await.unwrap();
    process.master_id.is_none()
        && fx.raws_in_place()
        && fx.raw_darks().iter().all(|raw| raw.is_file())
}

/// Stop the dark process at Import's Running claim with `target` journaled.
async fn import_stopped(fx: &Fixture, id: Uuid) -> PathBuf {
    fx.library().calibration_watch(&fx.host, false).await.unwrap();
    let catalog = fx.library().catalog();
    let mut process = catalog.calibration_process(id).await.unwrap();
    let stored = process.stored.clone().unwrap().to_path_buf().unwrap();
    process.steps.import = StepRecord { state: StepState::Running, ..StepRecord::todo() };
    process.steps.register = StepRecord::todo();
    process.steps.raws = StepRecord::todo();
    process.stored = None;
    process.master_id = None;
    catalog.save_calibration_process(&mut process).await.unwrap();
    stored
}

/// Review 12, blocker 3: the process reads Failed at `step` with no reason
/// code and a diagnostic, in Open work on a fresh read.
fn assert_needs_attention(process: &CalibrationProcess, step: ProcessStep) {
    let failure = process.failure().expect("a step needs attention");
    assert_eq!(failure.step, step, "{:?}", process.steps);
    assert_eq!(failure.reason, None, "not Tool output not found: {:?}", process.steps);
    assert!(process.steps.get(step).detail.as_deref().is_some_and(|d| d.contains("attention")));
    let open = process.open_work(Vec::new()).expect("an open process");
    assert_eq!(open.status, ProcessStatus::Failed);
    assert_eq!(open.failure.map(|failure| failure.step), Some(step));
}

struct Refusing;

impl ViewLauncher for Refusing {
    fn launch(&self, _: &ViewLaunch) -> Result<(), String> {
        Err("not installed".into())
    }
}

/// Puts another file in the attempt folder, then refuses the launch.
struct ReplacingRefuser;

impl ViewLauncher for ReplacingRefuser {
    fn launch(&self, launch: &ViewLaunch) -> Result<(), String> {
        fs::write(launch.view.join("someone else's file"), b"someone else's file").unwrap();
        Err("not installed".into())
    }
}

// ── Copy installs through the catalog (review 2240-1, finding 3) ─────────────
/// Stack the dark set, write its master with `mode`, and watch with a
/// calibration volume that has neither a no-replace rename nor hard links,
/// stopped at `point` as a crash there would stop it (astro_plan-ih7r5).
/// Returns the process as the catalog saved it, the master's bytes and the
/// journaled target.
#[cfg(all(feature = "test-pacing", any(target_os = "linux", target_os = "macos")))]
async fn copy_stopped(
    fx: &Fixture,
    point: &'static str,
    mode: u32,
) -> (CalibrationProcess, Vec<u8>, PathBuf) {
    use platevault_core::calibration_process::pacing;
    use std::os::unix::fs::PermissionsExt;
    let id = fx.stack().await.id;
    fx.write_master().await;
    let folder = fx.dark_process().await.output_folder.unwrap().to_path_buf().unwrap();
    let master = folder.join("master_dark_300s.fits");
    let bytes = fs::read(&master).unwrap();
    fs::set_permissions(&master, fs::Permissions::from_mode(mode)).unwrap();
    let root = fx.world.calibration.path.to_path_buf().unwrap();
    pacing::set_volume_lacks(&root, 2);
    pacing::stop_copy_at(&root, point);
    assert!(fx.library().calibration_watch(&fx.host, false).await.is_err(), "{point}: stopped");
    let saved = fx.library().catalog().calibration_process(id).await.unwrap();
    assert_eq!(saved.steps.import.state, StepState::Running, "{point}: {:?}", saved.steps);
    assert!(saved.import_copy.is_some(), "{point}: the copy mark is saved");
    let target = saved.import_target.clone().unwrap().to_path_buf().unwrap();
    (saved, bytes, target)
}

#[cfg(all(feature = "test-pacing", any(target_os = "linux", target_os = "macos")))]
fn mode_of(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

/// Recover on a library opened again over the same catalog, as a relaunch.
#[cfg(all(feature = "test-pacing", any(target_os = "linux", target_os = "macos")))]
async fn relaunched(fx: &Fixture, id: Uuid) -> CalibrationProcess {
    let reopened = Library::open(&fx.world.db, None).await.unwrap();
    let _ = reopened.calibration_watch(&fx.host, true).await;
    reopened.catalog().calibration_process(id).await.unwrap()
}

/// The copy's Import needs attention and the catalog holds no receipt.
#[cfg(all(feature = "test-pacing", any(target_os = "linux", target_os = "macos")))]
fn copy_needs_attention(process: &CalibrationProcess) {
    let failure = process.failure().expect("Import needs attention");
    assert_eq!(failure.step, ProcessStep::Import, "{:?}", process.steps);
    let detail = process.steps.import.detail.as_deref().unwrap_or_default();
    assert!(detail.contains("attention"), "{detail}");
    assert!(process.import_installed.is_none(), "no receipt is saved");
    assert!(process.master_id.is_none(), "nothing is registered");
}

// ── Raw retirement gates (astro_plan-pq6ad) ─────────────────────────────────
/// What the retirement read of `process` reports, as (block, field,
/// confirmable) rows.
async fn blockers_of(
    fx: &Fixture,
    id: Uuid,
) -> (RawsRetirement, Vec<(RetirementBlock, Option<EvidenceField>, bool)>) {
    let read = fx.library().calibration_raws_retirement(id).await.unwrap();
    let rows = read.blockers.iter().map(|b| (b.block, b.field, b.confirmable)).collect();
    (read, rows)
}

/// Stack the dark set, write `keywords` as its master named `name` and
/// watch it through Register.
async fn registered_dark(fx: &Fixture, name: &str, keywords: &[(&str, &str)]) -> Uuid {
    let id = fx.stack().await.id;
    let folder = fx.dark_process().await.output_folder.unwrap().to_path_buf().unwrap();
    settled_fits(&folder.join(name), keywords);
    fx.library().calibration_watch(&fx.host, false).await.unwrap();
    let done = fx.dark_process().await;
    assert_eq!(done.status(), ProcessStatus::Done, "{:?}", done.steps);
    id
}

// ── Confirmed raw retirement (astro_plan-pq6ad, CAL-FR-27) ──────────────────
#[cfg(target_os = "linux")]
fn os_trash(fx: &Fixture) -> Arc<dyn platevault_core::custody::trash::OsTrash> {
    Arc::new(platevault_core::custody::trash::SystemTrash::with_data_home(
        fx.world.temp.path().join("data-home"),
    ))
}

/// A registered dark whose count and every matching value are known: nothing
/// stands in the way of its two raws.
#[cfg(target_os = "linux")]
async fn clear_dark(fx: &Fixture) -> Uuid {
    fx.world
        .sql(
            "UPDATE assets SET effective = json_set(effective, '$.setTemperatureC', -10.0) \
             WHERE json_extract(effective, '$.imageType') = 'DARK'",
            &[],
        )
        .await;
    let keywords = dark_master_with(&[], &[("NCOMBINE", "2"), ("SET-TEMP", "-10.0")]);
    registered_dark(fx, "master_dark_300s.fits", &keywords).await
}

#[cfg(target_os = "linux")]
fn dark_raws(fx: &Fixture) -> &[(PathBuf, Vec<u8>)] {
    &fx.raws[..apply_support::DARKS.len()]
}

#[path = "calibration_process_library/part_01.rs"]
mod part_01;

#[path = "calibration_process_library/part_02.rs"]
mod part_02;

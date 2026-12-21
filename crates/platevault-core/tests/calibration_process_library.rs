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

#[tokio::test]
async fn each_raw_set_awaits_stack_and_open_work_names_its_project() {
    let fx = fixture().await;
    let process = fx.dark_process().await;
    assert_eq!(process.status(), ProcessStatus::AwaitingStack);
    assert_eq!(process.kind, InputKind::Dark);
    let again = fx.dark_process().await;
    assert_eq!(again.id, process.id, "a read creates no second process");

    let open = fx.library().calibration_open_work().await.unwrap();
    let row = open.iter().find(|row| row.process_id == process.id).unwrap();
    assert_eq!(row.status, ProcessStatus::AwaitingStack);
    assert_eq!(row.project_ids, vec![fx.world.project], "the Ha lights it calibrates are held");
    assert_eq!((row.steps_done, row.steps_total), (0, 5));
}

#[tokio::test]
async fn the_watch_registers_the_master_and_leaves_every_raw_in_place() {
    let fx = fixture().await;
    let stacked = fx.stack().await;
    assert_eq!(stacked.status(), ProcessStatus::Stacking);
    let launches = fx.launcher.0.lock().unwrap().clone();
    assert_eq!(launches.len(), 1);
    assert!(
        launches[0].view.starts_with(&fx.output),
        "the application writes below the output folder"
    );

    fx.library().calibration_watch(&fx.host, false).await.unwrap();
    assert_eq!(fx.dark_process().await.status(), ProcessStatus::Stacking, "nothing written yet");
    assert!(fx.raws_in_place());

    fx.write_master().await;
    fx.library().calibration_watch(&fx.host, false).await.unwrap();
    let done = fx.dark_process().await;
    assert_eq!(done.status(), ProcessStatus::Done, "{:?}", done.failure());
    assert_eq!(done.raws, Some(RawsOutcome::PendingReview), "the raws wait for review");
    let stored = done.stored.as_ref().unwrap().to_path_buf().unwrap();
    assert!(stored.is_file(), "the master is in the Calibration location");
    let input = CandidateRef::Master { master_id: done.master_id.unwrap(), revision: 1 };
    let master = fx.library().calibration_input(&input).await.unwrap();
    assert_eq!(master.summary.kind, InputKind::Dark);
    let provenance = master.summary.provenance.unwrap();
    let root = fx.world.calibration.path.to_path_buf().unwrap();
    assert_eq!(
        root.join(provenance.source.relative_path.to_path_buf().unwrap()),
        stored,
        "it links to its stored file and records no raw inputs (D-W93)"
    );
    let output = provenance.tool_output.expect("J36 S11: the application output is recorded");
    assert_eq!(
        output.path.to_path_buf().unwrap(),
        done.output_folder.clone().unwrap().to_path_buf().unwrap().join("master_dark_300s.fits"),
        "the source is the application output, apart from the stored copy"
    );
    assert!(fx.raws_untouched(), "every raw is at its original path with its bytes");
    assert!(fx
        .library()
        .calibration_open_work()
        .await
        .unwrap()
        .iter()
        .all(|r| r.process_id != done.id));
}

#[tokio::test]
async fn keep_raw_frames_leaves_the_raws_in_place() {
    let fx = fixture().await;
    fx.keep_raws().await;
    fx.stack().await;
    fx.write_master().await;
    fx.library().calibration_watch(&fx.host, false).await.unwrap();
    let done = fx.dark_process().await;
    assert_eq!(done.status(), ProcessStatus::Done);
    assert_eq!(done.raws, Some(RawsOutcome::Kept));
    assert!(fx.raws_in_place());
    assert!(fx.raw_darks().iter().all(|path| path.is_file()));
}

#[tokio::test]
async fn a_relaunch_keeps_watching_and_detect_now_retry_does_not_restack() {
    let fx = fixture().await;
    let id = fx.stack().await.id;
    let reopened = Library::open(&fx.world.db, None).await.unwrap();
    reopened.calibration_watch(&fx.host, true).await.unwrap();
    let process = reopened.catalog().calibration_process(id).await.unwrap();
    assert_eq!(process.status(), ProcessStatus::Stacking, "J36 S3: still watching");
    assert!(process.failure().is_none(), "an interrupted watch raises no failure");

    let failed = reopened.calibration_detect_now(id, &fx.host).await.unwrap();
    assert_eq!(
        failed.failure().map(|f| (f.step, f.reason)),
        Some((ProcessStep::Detect, Some(ProcessReason::ToolOutputNotFound)))
    );
    assert!(fx.raws_in_place(), "J36 S4: no raw moved");

    fx.write_master().await;
    let done = reopened.calibration_retry(id, &fx.host).await.unwrap();
    assert_eq!(done.status(), ProcessStatus::Done, "{:?}", done.failure());
    assert_eq!(
        fx.launcher.0.lock().unwrap().len(),
        1,
        "J36 S6: the raws are not handed over again"
    );
}

#[tokio::test]
async fn a_taken_storage_name_fails_import_and_keeps_the_raws() {
    let fx = fixture().await;
    let id = fx.stack().await.id;
    fx.write_master().await;
    let root = fx.world.calibration.path.to_path_buf().unwrap();
    let taken = root.join("masters/darks/300/master_dark_300s.fits");
    fs::create_dir_all(taken.parent().unwrap()).unwrap();
    fs::write(&taken, b"another master").unwrap();
    fx.library().calibration_watch(&fx.host, false).await.unwrap();
    let failed = fx.library().catalog().calibration_process(id).await.unwrap();
    assert_eq!(
        failed.failure().map(|f| (f.step, f.reason)),
        Some((ProcessStep::Import, Some(ProcessReason::NameTaken)))
    );
    assert_eq!(fs::read(&taken).unwrap(), b"another master", "nothing replaced");
    assert!(fx.raws_in_place());
    let open = fx.library().calibration_open_work().await.unwrap();
    let row = open.iter().find(|row| row.process_id == id).unwrap();
    assert_eq!((row.status, row.steps_done), (ProcessStatus::Failed, 2));

    fs::remove_file(&taken).unwrap();
    let done = fx.library().calibration_retry(id, &fx.host).await.unwrap();
    assert_eq!(done.status(), ProcessStatus::Done, "{:?}", done.failure());
}

// ── Review probes (w2r2-review-2038-2) ───────────────────────────────────────

/// Blocker 1: Stack hands over the set's exact raw files, apart from an empty
/// output folder (J36 S3).
#[tokio::test]
async fn stack_hands_over_the_exact_raws_and_an_empty_output_folder() {
    let fx = fixture().await;
    let stacked = fx.stack().await;
    let launches = fx.launcher.0.lock().unwrap().clone();
    let launch = &launches[0];
    for raw in fx.raw_darks() {
        assert!(
            launch.args.iter().any(|arg| Path::new(arg) == raw),
            "{} is handed over: {:?}",
            raw.display(),
            launch.args
        );
    }
    let output = stacked.output_folder.unwrap().to_path_buf().unwrap();
    assert_eq!(launch.view, output);
    assert!(fs::read_dir(&output).unwrap().next().is_none(), "the output folder starts empty");
}

/// Blocker 2: two simultaneous Stacks launch the application once.
#[tokio::test]
async fn two_simultaneous_stacks_launch_once() {
    let fx = fixture().await;
    let process = fx.dark_process().await;
    let output = NativePath::from_path(&fx.output);
    let (a, b) = tokio::join!(
        fx.library().calibration_stack(process.id, fx.profile, output.clone(), &fx.host),
        fx.library().calibration_stack(process.id, fx.profile, output.clone(), &fx.host),
    );
    assert_eq!(usize::from(a.is_ok()) + usize::from(b.is_ok()), 1, "{a:?} {b:?}");
    assert_eq!(fx.launcher.0.lock().unwrap().len(), 1, "one launch");
}

/// Blocker 3: a master already in the folder before Stack is not this run's.
#[tokio::test]
async fn a_master_written_before_stack_is_not_detected() {
    let fx = fixture().await;
    let keywords = DARK_MASTER;
    settled_fits(&fx.output.join("old_master_dark.fits"), &keywords);
    fx.stack().await;
    fx.library().calibration_watch(&fx.host, false).await.unwrap();
    assert_eq!(fx.dark_process().await.status(), ProcessStatus::Stacking);
    assert!(fx.raws_in_place(), "no raw moved");
}

/// Blocker 3: two flat sets stacked into one folder each take only their own
/// master; no raw moves.
#[tokio::test]
async fn two_flat_sets_on_one_folder_each_take_only_their_own_master() {
    let fx = fixture().await;
    let output = NativePath::from_path(&fx.output);
    let ha = fx.process_of(apply_support::HA_FLATS[0]).await;
    let oiii = fx.process_of(apply_support::OIII_FLATS[0]).await;
    let ha = fx.library().calibration_stack(ha.id, fx.profile, output.clone(), &fx.host).await;
    let ha = ha.unwrap();
    fx.library().calibration_stack(oiii.id, fx.profile, output, &fx.host).await.unwrap();
    let folder = ha.output_folder.clone().unwrap().to_path_buf().unwrap();
    let keywords = HA_FLAT_MASTER;
    settled_fits(&folder.join("master_flat_ha.fits"), &keywords);
    let (x, y) = tokio::join!(
        fx.library().calibration_watch(&fx.host, false),
        fx.library().calibration_watch(&fx.host, false),
    );
    let _ = (x, y);
    fx.library().calibration_watch(&fx.host, false).await.unwrap();
    let ha = fx.library().catalog().calibration_process(ha.id).await.unwrap();
    let oiii = fx.library().catalog().calibration_process(oiii.id).await.unwrap();
    assert_eq!(ha.status(), ProcessStatus::Done, "{:?}", ha.steps);
    assert_eq!(oiii.status(), ProcessStatus::Stacking, "{:?}", oiii.steps);
    assert_eq!(ha.raws, Some(RawsOutcome::PendingReview));
    assert!(fx.raws_untouched(), "no raw moved");
}

/// Blocker 4: a relaunch between Detect Done and Import runs Import on.
#[tokio::test]
async fn a_relaunch_between_steps_runs_the_next_step() {
    let fx = fixture().await;
    let id = fx.stack().await.id;
    fx.write_master().await;
    let mut process = fx.library().catalog().calibration_process(id).await.unwrap();
    let folder = process.output_folder.clone().unwrap().to_path_buf().unwrap();
    let master = folder.join("master_dark_300s.fits");
    process.detected = Some(
        serde_json::from_value(serde_json::json!({
            "path": NativePath::from_path(&master),
            "stackCount": 20,
            "fingerprint": ObservationFingerprint {
                content_sha256: None,
                ..InventoryProbe::default().fingerprint(&master).unwrap()
            },
        }))
        .unwrap(),
    );
    process.steps.detect = StepRecord {
        state: StepState::Done,
        at: Some("2026-12-10T00:00:00Z".into()),
        ..StepRecord::todo()
    };
    fx.library().catalog().save_calibration_process(&mut process).await.unwrap();
    let reopened = Library::open(&fx.world.db, None).await.unwrap();
    reopened.calibration_watch(&fx.host, true).await.unwrap();
    let process = reopened.catalog().calibration_process(id).await.unwrap();
    assert_eq!(process.status(), ProcessStatus::Done, "{:?}", process.steps);
}

/// Blocker 5: a resumed Register given a file Import did not store fails.
#[tokio::test]
async fn register_refuses_a_file_import_did_not_store() {
    let fx = fixture().await;
    let id = fx.stack().await.id;
    let root = fx.world.calibration.path.to_path_buf().unwrap();
    let stand_in = root.join("masters/darks/not_a_master.fits");
    fs::create_dir_all(stand_in.parent().unwrap()).unwrap();
    fs::copy(&fx.raw_darks()[0], &stand_in).unwrap();
    let mut process = fx.library().catalog().calibration_process(id).await.unwrap();
    let done = StepRecord {
        state: StepState::Done,
        at: Some("2026-12-10T00:00:00Z".into()),
        ..StepRecord::todo()
    };
    process.steps.detect = done.clone();
    process.steps.import = done;
    process.steps.register = StepRecord { state: StepState::Running, ..StepRecord::todo() };
    process.stored = Some(NativePath::from_path(&stand_in));
    fx.library().catalog().save_calibration_process(&mut process).await.unwrap();
    let reopened = Library::open(&fx.world.db, None).await.unwrap();
    let _ = reopened.calibration_watch(&fx.host, true).await;
    let process = reopened.catalog().calibration_process(id).await.unwrap();
    assert_eq!(
        process.failure().map(|f| f.step),
        Some(ProcessStep::Register),
        "{:?}",
        process.steps
    );
    assert!(process.master_id.is_none());
    assert!(fx.raws_in_place(), "no raw moved");
}

/// Blocker 6: a raw changed since Stack stays in place.
#[tokio::test]
async fn a_raw_changed_since_stack_stays_in_place() {
    let fx = fixture().await;
    fx.stack().await;
    let raw = fx.raw_darks()[0].clone();
    let before = fs::metadata(&raw).unwrap();
    let mut bytes = fs::read(&raw).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0x55;
    fs::write(&raw, &bytes).unwrap();
    let file = fs::File::options().write(true).open(&raw).unwrap();
    file.set_modified(before.modified().unwrap()).unwrap();
    drop(file);
    fx.write_master().await;
    fx.library().calibration_watch(&fx.host, false).await.unwrap();
    let process = fx.dark_process().await;
    assert_eq!(process.raws, Some(RawsOutcome::PendingReview), "{:?}", process.steps);
    assert_eq!(fs::read(&raw).unwrap(), bytes, "the changed raw stays as it is");
    assert!(fx.raws_in_place());
}

// ── Review probes (w2r2-review-2038-3) ───────────────────────────────────────

/// Review 3, blocker 1: a settled header with no pixel bytes is no master.
#[tokio::test]
async fn a_master_with_no_pixels_is_never_registered() {
    let fx = fixture().await;
    let id = fx.stack().await.id;
    fx.write_master().await;
    let folder = fx.dark_process().await.output_folder.unwrap().to_path_buf().unwrap();
    let master = folder.join("master_dark_300s.fits");
    let file = fs::File::options().write(true).open(&master).unwrap();
    file.set_len(2880).unwrap();
    file.set_modified(SystemTime::now() - Duration::from_secs(60)).unwrap();
    drop(file);
    fx.library().calibration_watch(&fx.host, false).await.unwrap();
    let _ = fx.library().calibration_detect_now(id, &fx.host).await;
    let process = fx.library().catalog().calibration_process(id).await.unwrap();
    assert!(process.master_id.is_none(), "{:?}", process.steps);
    assert!(fx.raws_in_place(), "no raw moved");
    assert!(fx.raw_darks().iter().all(|path| path.is_file()));
}

/// Review 3, blocker 1: the same Ha flat in both sets' folders registers for
/// the Ha set only, and two sets never share a master.
#[tokio::test]
async fn one_flat_in_two_folders_registers_for_its_own_set_only() {
    let fx = fixture().await;
    let output = NativePath::from_path(&fx.output);
    let ha = fx.process_of(apply_support::HA_FLATS[0]).await;
    let oiii = fx.process_of(apply_support::OIII_FLATS[0]).await;
    let ha = fx.library().calibration_stack(ha.id, fx.profile, output.clone(), &fx.host).await;
    let oiii = fx.library().calibration_stack(oiii.id, fx.profile, output, &fx.host).await;
    let (ha, oiii) = (ha.unwrap(), oiii.unwrap());
    let keywords = HA_FLAT_MASTER;
    for process in [&ha, &oiii] {
        let folder = process.output_folder.clone().unwrap().to_path_buf().unwrap();
        settled_fits(&folder.join("master_flat_ha.fits"), &keywords);
    }
    fx.library().calibration_watch(&fx.host, false).await.unwrap();
    let ha = fx.library().catalog().calibration_process(ha.id).await.unwrap();
    let oiii = fx.library().catalog().calibration_process(oiii.id).await.unwrap();
    assert!(oiii.master_id.is_none(), "the Ha master is not OIII's: {:?}", oiii.steps);
    assert_ne!(ha.master_id, oiii.master_id);
    assert!(fx.raws_in_place());
    assert!(fx.raws(&apply_support::OIII_FLATS).iter().all(|raw| raw.is_file()));
}

/// Review 3, blocker 2: a refused re-Stack leaves the earlier manifest, so
/// a raw changed in between stays in place.
#[tokio::test]
async fn a_refused_restack_keeps_the_earlier_manifest() {
    let fx = fixture().await;
    let first = fx.stack().await;
    let id = first.id;
    fx.library().calibration_detect_now(id, &fx.host).await.unwrap();
    let raw = fx.raw_darks()[0].clone();
    let mut bytes = fs::read(&raw).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0x55;
    fs::write(&raw, &bytes).unwrap();
    let output = NativePath::from_path(&fx.output);
    let refused = fx.library().calibration_stack(id, Uuid::new_v4(), output, &fx.host).await;
    assert!(refused.is_err());
    let after = fx.library().catalog().calibration_process(id).await.unwrap();
    assert_eq!(after.raws_frozen, first.raws_frozen, "the manifest is the earlier one");
    assert_eq!(after.output_folder, first.output_folder);
    fx.write_master().await;
    let _ = fx.library().calibration_retry(id, &fx.host).await;
    assert!(raw.is_file(), "the changed raw stays");
    assert!(fx.raws_in_place());
}

/// Review 3, blocker 3: Stack hands over only the inventory's included
/// members, and refuses a set whose every frame is Unusable.
#[tokio::test]
async fn stack_refuses_a_set_whose_frames_are_all_unusable() {
    let fx = fixture().await;
    let process = fx.dark_process().await;
    let session = fx.world.catalog().session(process.session_id).await.unwrap();
    let mut marks = Vec::new();
    for asset in &session.assets {
        let asset = fx.world.catalog().asset(asset.id).await.unwrap();
        marks.push(ExpectedAsset {
            asset_id: asset.id,
            decision_revision: asset.decision_revision,
            fingerprint: asset.fingerprint,
        });
    }
    fx.world
        .catalog()
        .set_quality(&marks, Quality::Unusable, InventoryProbe::default())
        .await
        .unwrap();
    let output = NativePath::from_path(&fx.output);
    let refused = fx.library().calibration_stack(process.id, fx.profile, output, &fx.host).await;
    assert!(refused.is_err(), "{refused:?}");
    assert!(fx.launcher.0.lock().unwrap().is_empty(), "nothing handed over");
}

/// Review 3, blocker 4: a raw whose bytes differ from its indexed digest is
/// refused before handoff, and checked again before its move.
#[tokio::test]
async fn raws_that_differ_from_their_indexed_digest_are_refused_and_stay() {
    let fx = fixture().await;
    let process = fx.dark_process().await;
    let session = fx.world.catalog().session(process.session_id).await.unwrap();
    let asset = session.assets[0].id.to_string();
    fx.world.sql("UPDATE assets SET fingerprint = json_set(fingerprint, '$.contentSha256', ?2) WHERE id = ?1", &[&asset, &"0".repeat(64)]).await;
    let output = NativePath::from_path(&fx.output);
    let refused = fx.library().calibration_stack(process.id, fx.profile, output, &fx.host).await;
    assert!(refused.is_err(), "{refused:?}");
    assert!(fx.launcher.0.lock().unwrap().is_empty());

    fx.world.sql("UPDATE assets SET fingerprint = json_remove(fingerprint, '$.contentSha256') WHERE id = ?1", &[&asset]).await;
    let id = fx.stack().await.id;
    fx.world.sql("UPDATE assets SET fingerprint = json_set(fingerprint, '$.contentSha256', ?2) WHERE id = ?1", &[&asset, &"0".repeat(64)]).await;
    fx.write_master().await;
    fx.library().calibration_watch(&fx.host, false).await.unwrap();
    let process = fx.library().catalog().calibration_process(id).await.unwrap();
    assert_eq!(process.raws, Some(RawsOutcome::PendingReview), "{:?}", process.steps);
    assert!(fx.raws_untouched(), "no raw left its path");
}

/// Review 3, blocker 5: equal bytes already at the storage path are not
/// this process's install.
#[tokio::test]
async fn an_equal_file_at_the_storage_path_is_not_claimed() {
    let fx = fixture().await;
    let id = fx.stack().await.id;
    fx.write_master().await;
    let folder = fx.dark_process().await.output_folder.unwrap().to_path_buf().unwrap();
    let root = fx.world.calibration.path.to_path_buf().unwrap();
    let taken = root.join("masters/darks/300/master_dark_300s.fits");
    fs::create_dir_all(taken.parent().unwrap()).unwrap();
    fs::copy(folder.join("master_dark_300s.fits"), &taken).unwrap();
    fx.library().calibration_watch(&fx.host, false).await.unwrap();
    let process = fx.library().catalog().calibration_process(id).await.unwrap();
    assert_eq!(
        process.failure().map(|f| (f.step, f.reason)),
        Some((ProcessStep::Import, Some(ProcessReason::NameTaken))),
        "{:?}",
        process.steps
    );
    assert!(fx.raws_in_place());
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

/// Review 3, blocker 8: a relaunch pass never takes a live Stack claim.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_relaunch_pass_leaves_a_live_stack_claim_alone() {
    let fx = fixture().await;
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let held =
        Arc::new(Held { entered: Mutex::new(Some(entered_tx)), release: Mutex::new(release_rx) });
    let host = ProcessHost { launcher: Arc::clone(&held) as Arc<dyn ViewLauncher> };
    let process = fx.dark_process().await;
    let library = Arc::clone(fx.library());
    let (profile, output) = (fx.profile, NativePath::from_path(&fx.output));
    let stack_host = host.clone();
    let stack = tokio::spawn(async move {
        library.calibration_stack(process.id, profile, output, &stack_host).await
    });
    tokio::task::spawn_blocking(move || entered_rx.recv().unwrap()).await.unwrap();
    // Review 9, blocker 6: the busy process is reported, so the relaunch
    // stays pending, and left alone.
    let pass = fx.library().calibration_watch(&fx.host, true).await;
    release_tx.send(()).unwrap();
    assert!(pass.is_err(), "a busy process is reported, not counted as recovered");
    assert!(stack.await.unwrap().is_err());
    let after = fx.library().catalog().calibration_process(process.id).await.unwrap();
    assert_eq!(after.status(), ProcessStatus::AwaitingStack, "{:?}", after.steps);
}

// ── Review probes (w2r2-review-2038-4) ───────────────────────────────────────

/// Review 4, blocker 1: a master of another camera or exposure, or one that
/// records no exposure, is not the set's master; the raws stay.
#[tokio::test]
async fn a_master_of_another_camera_or_exposure_is_not_the_sets() {
    for keywords in [
        &[
            ("IMAGETYP", "'Master Dark'"),
            ("NCOMBINE", "20"),
            ("EXPTIME", "5"),
            ("INSTRUME", "'ASI294MM'"),
            ("GAIN", "100"),
        ][..],
        &[("IMAGETYP", "'Master Dark'"), ("NCOMBINE", "20"), ("INSTRUME", "'ASI2600MM'")][..],
    ] {
        let fx = fixture().await;
        let id = fx.stack().await.id;
        let folder = fx.dark_process().await.output_folder.unwrap().to_path_buf().unwrap();
        settled_fits(&folder.join("master_dark.fits"), keywords);
        fx.library().calibration_watch(&fx.host, false).await.unwrap();
        let _ = fx.library().calibration_detect_now(id, &fx.host).await;
        let process = fx.library().catalog().calibration_process(id).await.unwrap();
        assert!(process.master_id.is_none(), "{keywords:?}: {:?}", process.steps);
        assert!(fx.raws_in_place(), "no raw moved");
    }
}

/// Owner ruling 2026-12-18: the application the user chose, whatever its
/// recorded input behaviour, is handed the original raws where they are.
#[tokio::test]
async fn any_application_is_handed_the_original_raws() {
    let fx = fixture().await;
    let program = fx.world.temp.path().join("other");
    fs::write(&program, b"").unwrap();
    let profile = fx
        .world
        .catalog()
        .create_profile(&ProfileInput {
            name: "Other".into(),
            kind: ProfileKind::Siril,
            executable: Some(NativePath::from_path(&program)),
            args: vec!["{view}".into()],
            capability_evidence: CapabilityEvidence::default(),
        })
        .await
        .unwrap()
        .id;
    let process = fx.dark_process().await;
    let output = NativePath::from_path(&fx.output);
    fx.library().calibration_stack(process.id, profile, output, &fx.host).await.unwrap();
    let launch = fx.launcher.0.lock().unwrap()[0].clone();
    let originals = fx.raw_darks();
    let handed: Vec<PathBuf> = launch
        .args
        .iter()
        .filter(|arg| Path::new(arg).extension().is_some_and(|ext| ext == "fits"))
        .map(PathBuf::from)
        .collect();
    assert_eq!(handed.len(), originals.len(), "{:?}", launch.args);
    for path in &handed {
        assert!(originals.contains(path), "a copy was handed over: {}", path.display());
    }
    assert_eq!(fs::read_dir(&launch.view).unwrap().count(), 0, "no staging copy is made");
}

/// A raw frame under a parent folder whose name isn't valid text is still
/// handed to the application, as the exact native path.
#[cfg(unix)]
#[tokio::test]
async fn a_raw_under_a_non_utf8_parent_is_handed_over_unchanged() {
    use std::os::unix::ffi::OsStrExt;

    let parent = std::ffi::OsStr::from_bytes(b"capture-\xff");
    let fx = fixture_at(&Path::new("Astro-T7").join(parent).join("Calibration")).await;
    let originals = fx.raw_darks();
    assert!(originals.iter().all(|path| path.to_str().is_none()), "the fixture is not UTF-8");
    fx.stack().await;
    let launch = fx.launcher.0.lock().unwrap()[0].clone();
    for raw in &originals {
        assert!(
            launch.args.iter().any(|arg| Path::new(arg) == raw),
            "{} is handed over: {:?}",
            raw.display(),
            launch.args
        );
    }
    assert!(fx.raws_in_place(), "no raw moved");
}

/// An output parent whose name isn't valid text stacks with a profile that
/// never mentions `{view}`: the folder is not inspected as text.
#[cfg(unix)]
#[tokio::test]
async fn a_non_utf8_output_parent_stacks_without_a_view_placeholder() {
    use std::os::unix::ffi::OsStrExt;

    let mut fx = fixture().await;
    fx.output = fx.world.temp.path().join(std::ffi::OsStr::from_bytes(b"work-\xff")).join("Dark");
    let program = fx.world.temp.path().join("plain");
    fs::write(&program, b"").unwrap();
    fx.profile = fx
        .world
        .catalog()
        .create_profile(&ProfileInput {
            name: "Plain".into(),
            kind: ProfileKind::Siril,
            executable: Some(NativePath::from_path(&program)),
            args: vec!["--start".into()],
            capability_evidence: CapabilityEvidence::default(),
        })
        .await
        .unwrap()
        .id;
    fx.stack().await;
    let launch = fx.launcher.0.lock().unwrap()[0].clone();
    assert!(launch.view.to_str().is_none(), "the fixture is not UTF-8");
    assert!(launch.view.starts_with(&fx.output), "{}", launch.view.display());
    assert_eq!(launch.args[0], "--start");
}

/// A non-text output parent with `{view}` as a whole argument and embedded in
/// one: each stays one argument with the exact native bytes.
#[cfg(unix)]
#[tokio::test]
async fn a_non_utf8_output_parent_is_spliced_into_view_placeholders() {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};

    let mut fx = fixture().await;
    fx.output = fx.world.temp.path().join(std::ffi::OsStr::from_bytes(b"work-\xff")).join("Dark");
    let program = fx.world.temp.path().join("embedded");
    fs::write(&program, b"").unwrap();
    fx.profile = fx
        .world
        .catalog()
        .create_profile(&ProfileInput {
            name: "Embedded".into(),
            kind: ProfileKind::Siril,
            executable: Some(NativePath::from_path(&program)),
            args: vec!["-d".into(), "{view}".into(), "--out={view}/x".into()],
            capability_evidence: CapabilityEvidence::default(),
        })
        .await
        .unwrap()
        .id;
    fx.stack().await;
    let launch = fx.launcher.0.lock().unwrap()[0].clone();
    let view = launch.view.clone();
    assert!(view.to_str().is_none(), "the fixture is not UTF-8");
    let mut embedded = b"--out=".to_vec();
    embedded.extend_from_slice(view.as_os_str().as_bytes());
    embedded.extend_from_slice(b"/x");
    assert_eq!(launch.args[0], "-d");
    assert_eq!(launch.args[1], view.as_os_str());
    assert_eq!(launch.args[2], std::ffi::OsString::from_vec(embedded));
}

/// Review 4, blocker 4: Import resumed after its file reached the
/// Calibration location recognizes its own install.
#[tokio::test]
async fn a_resumed_import_recognizes_its_own_install() {
    let fx = fixture().await;
    let id = fx.stack().await.id;
    fx.write_master().await;
    fx.library().calibration_watch(&fx.host, false).await.unwrap();
    let catalog = fx.library().catalog();
    let mut process = catalog.calibration_process(id).await.unwrap();
    assert!(process.stored.as_ref().unwrap().to_path_buf().unwrap().is_file());
    // The stop between the install and Import's Done.
    process.steps.import = StepRecord { state: StepState::Running, ..StepRecord::todo() };
    process.steps.register = StepRecord::todo();
    process.steps.raws = StepRecord::todo();
    process.stored = None;
    process.master_id = None;
    catalog.save_calibration_process(&mut process).await.unwrap();
    let reopened = Library::open(&fx.world.db, None).await.unwrap();
    reopened.calibration_watch(&fx.host, true).await.unwrap();
    let done = reopened.catalog().calibration_process(id).await.unwrap();
    assert_eq!(done.status(), ProcessStatus::Done, "{:?}", done.steps);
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

/// Review 5, blocker 1: each grouping criterion on its own, a different
/// value or an omitted one, keeps the raws: offset, binning.
#[tokio::test]
async fn a_master_of_another_offset_or_binning_is_not_the_sets() {
    let cases = [
        ("offset 7", dark_master_with(&[], &[("OFFSET", "7")])),
        ("offset omitted", dark_master_with(&["OFFSET"], &[])),
        ("binning 2x2", dark_master_with(&[], &[("XBINNING", "2"), ("YBINNING", "2")])),
        ("binning omitted", dark_master_with(&["XBINNING", "YBINNING"], &[])),
    ];
    for (case, keywords) in cases {
        assert!(dark_master_refused("master_dark.fits", &keywords).await, "{case}");
    }
    // The control: the set's own master still registers.
    assert!(!dark_master_refused("master_dark.fits", &DARK_MASTER).await, "the control");
}

/// Review 5, blocker 1: a flat master of the same filter through another
/// telescope, or with no optical train, is not the Ha set's.
#[tokio::test]
async fn a_flat_master_of_another_optical_train_is_not_the_sets() {
    let other_scope: Vec<_> = HA_FLAT_MASTER
        .into_iter()
        .map(|(key, value)| if key == "TELESCOP" { (key, "'Samyang 135'") } else { (key, value) })
        .collect();
    let no_train: Vec<_> = HA_FLAT_MASTER
        .into_iter()
        .filter(|(key, _)| !["TELESCOP", "FOCALLEN"].contains(key))
        .collect();
    for (case, keywords) in [("another telescope", other_scope), ("no optical train", no_train)] {
        let fx = fixture().await;
        let ha = fx.process_of(apply_support::HA_FLATS[0]).await;
        let output = NativePath::from_path(&fx.output);
        let ha = fx.library().calibration_stack(ha.id, fx.profile, output, &fx.host).await.unwrap();
        let folder = ha.output_folder.clone().unwrap().to_path_buf().unwrap();
        settled_fits(&folder.join("master_flat_ha.fits"), &keywords);
        fx.library().calibration_watch(&fx.host, false).await.unwrap();
        let _ = fx.library().calibration_detect_now(ha.id, &fx.host).await;
        let ha = fx.library().catalog().calibration_process(ha.id).await.unwrap();
        assert!(ha.master_id.is_none(), "{case}: {:?}", ha.steps);
        assert!(fx.raws_in_place(), "{case}: no raw moved");
    }
}

/// Review 5, blocker 2: a raw renamed to a master's name (IMAGETYP Dark, no
/// stack count) never authorizes the raws' retirement.
#[tokio::test]
async fn a_raw_renamed_as_a_master_is_not_a_master() {
    let keywords = dark_master_with(&["NCOMBINE"], &[("IMAGETYP", "'Dark'")]);
    assert!(dark_master_refused("master_dark_300s.fits", &keywords).await);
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

/// Review 5, blocker 3, window 2: after the install a stop, then the
/// installed entry replaced by independent bytes; resumed Import returns
/// `NameTaken` and leaves those bytes.
#[tokio::test]
async fn a_resumed_import_leaves_a_replaced_install_alone() {
    let fx = fixture().await;
    let id = fx.stack().await.id;
    fx.write_master().await;
    let stored = import_stopped(&fx, id).await;
    fs::remove_file(&stored).unwrap();
    fs::write(&stored, b"someone else's file").unwrap();
    let reopened = Library::open(&fx.world.db, None).await.unwrap();
    reopened.calibration_watch(&fx.host, true).await.unwrap();
    let after = reopened.catalog().calibration_process(id).await.unwrap();
    let failure = after.failure().unwrap();
    assert_eq!(failure.step, ProcessStep::Import, "{:?}", after.steps);
    assert_eq!(failure.reason, Some(ProcessReason::NameTaken), "{:?}", after.steps);
    assert_eq!(fs::read(&stored).unwrap(), b"someone else's file");
    assert!(fx.raws_in_place(), "no raw moved");
}

/// Review 5, blocker 3, window 1: the target journaled, then a file of its
/// own at the target before Import writes: `NameTaken`, its bytes kept.
#[tokio::test]
async fn an_entry_that_appears_before_the_install_is_never_replaced() {
    let fx = fixture().await;
    let id = fx.stack().await.id;
    fx.write_master().await;
    let stored = import_stopped(&fx, id).await;
    // The journaled target is free again, as before Import wrote it.
    fs::remove_file(&stored).unwrap();
    let catalog = fx.library().catalog();
    let mut process = catalog.calibration_process(id).await.unwrap();
    process.stored_sha256 = None;
    process.stored_fingerprint = None;
    catalog.save_calibration_process(&mut process).await.unwrap();
    fs::write(&stored, b"appeared meanwhile").unwrap();
    let reopened = Library::open(&fx.world.db, None).await.unwrap();
    reopened.calibration_watch(&fx.host, true).await.unwrap();
    let after = reopened.catalog().calibration_process(id).await.unwrap();
    assert_eq!(after.failure().and_then(|f| f.reason), Some(ProcessReason::NameTaken));
    assert_eq!(fs::read(&stored).unwrap(), b"appeared meanwhile");
    assert!(fx.raws_in_place(), "no raw moved");
}

// ── Review probes (w2r2-review-2038-6) ───────────────────────────────────────

/// Review 6, blocker 5: the guarded step runs only while the stored process
/// is the revision the caller read; a stale caller's step never runs, and
/// the step's result is saved in the same transaction.
#[tokio::test]
async fn a_guarded_step_runs_only_on_the_revision_read() {
    let fx = fixture().await;
    let read = fx.stack().await;
    let catalog = fx.library().catalog_shared();
    let ran = Arc::new(std::sync::atomic::AtomicBool::new(false));

    let mut newer = read.clone();
    fx.library().catalog().save_calibration_process(&mut newer).await.unwrap();
    let flag = Arc::clone(&ran);
    let stale = catalog
        .calibration_process_guarded(read.clone(), move |_| {
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
            ((), None)
        })
        .await;
    assert!(stale.is_err(), "a stale revision is refused: {stale:?}");
    assert!(!ran.load(std::sync::atomic::Ordering::SeqCst), "the step never ran");

    let (out, saved) = catalog
        .calibration_process_guarded(newer.clone(), |current| {
            let mut next = current.clone();
            next.import_installed = None;
            next.profile_id = None;
            (7, Some(next))
        })
        .await
        .unwrap();
    assert_eq!(out, 7);
    assert!(saved.revision > newer.revision, "the result is saved");
    let stored = fx.library().catalog().calibration_process(read.id).await.unwrap();
    assert_eq!((stored.revision, stored.profile_id), (saved.revision, None));
}

/// The narrowed scope (astro-plan-1dhpb, review 6): the full flow, master
/// registered, with Keep raw frames off, leaves every raw calibration frame
/// at its original path with its original bytes, pending review.
#[tokio::test]
async fn the_full_flow_never_moves_a_raw() {
    let fx = fixture().await;
    let id = fx.stack().await.id;
    fx.write_master().await;
    fx.library().calibration_watch(&fx.host, false).await.unwrap();
    let reopened = Library::open(&fx.world.db, None).await.unwrap();
    reopened.calibration_watch(&fx.host, true).await.unwrap();
    let done = reopened.catalog().calibration_process(id).await.unwrap();
    assert_eq!(done.status(), ProcessStatus::Done, "{:?}", done.steps);
    assert!(done.master_id.is_some());
    assert_eq!(done.raws, Some(RawsOutcome::PendingReview));
    assert!(fx.raws_untouched(), "every raw is on disk at its original path");
    for raw in &done.raws_frozen {
        let asset = reopened.catalog().asset(raw.asset_id).await.unwrap();
        assert_eq!(asset.availability, Availability::Available, "the catalog keeps it in place");
    }
}

// ── Review 7 (w2r2-review-2038-7) ────────────────────────────────────────────

/// Blocker 1: once Stack ran, a Calibration folder that went missing, or
/// another folder at its path (an unplugged drive's mount point), gets no
/// master and no catalog entry; the folder is never recreated.
#[tokio::test]
async fn import_installs_nothing_without_the_registered_calibration_folder() {
    let fx = fixture().await;
    let id = fx.stack().await.id;
    fx.write_master().await;
    let root = fx.world.calibration.path.to_path_buf().unwrap();
    let aside = root.with_file_name("calibration-unplugged");
    for replaced in [false, true] {
        fs::rename(&root, &aside).unwrap();
        if replaced {
            fs::create_dir(&root).unwrap();
        }
        fx.library().calibration_watch(&fx.host, false).await.unwrap();
        let process = fx.library().catalog().calibration_process(id).await.unwrap();
        assert_ne!(process.status(), ProcessStatus::Done, "replaced: {replaced}");
        assert!(process.master_id.is_none(), "no catalog entry (replaced: {replaced})");
        if replaced {
            assert_eq!(fs::read_dir(&root).unwrap().count(), 0, "the replacement gets no file");
            fs::remove_dir(&root).unwrap();
        } else {
            assert!(!root.exists(), "the missing folder is not recreated");
        }
        fs::rename(&aside, &root).unwrap();
    }
    assert!(!root.join("masters").exists(), "nothing was installed in the real folder either");
    assert!(fx.raws_untouched());
    let done = fx.library().calibration_retry(id, &fx.host).await.unwrap();
    assert_eq!(done.status(), ProcessStatus::Done, "{:?}", done.failure());
}

// ── Review 8 (w2r2-review-2038-8) ────────────────────────────────────────────

/// Blocker 3: a restart after the install was published and before Import
/// recorded Done, with the naming template changed meanwhile, resumes the
/// journaled install. It never resolves the new template, never forgets
/// the published master and never publishes a second one.
#[tokio::test]
async fn a_changed_template_after_publication_keeps_the_journaled_install() {
    let fx = fixture().await;
    let id = fx.stack().await.id;
    fx.write_master().await;
    let stored = import_stopped(&fx, id).await;
    let before = fx.library().catalog().calibration_process(id).await.unwrap();
    assert!(before.import_installed.is_some(), "the install was published");
    fx.library()
        .save_naming_template(NamingFrameType::MasterDark, "masters/renamed/{exposure}/")
        .await
        .unwrap();
    let reopened = Library::open(&fx.world.db, None).await.unwrap();
    reopened.calibration_watch(&fx.host, true).await.unwrap();
    let done = reopened.catalog().calibration_process(id).await.unwrap();
    assert_eq!(done.status(), ProcessStatus::Done, "{:?}", done.steps);
    assert_eq!(done.stored.unwrap().to_path_buf().unwrap(), stored, "the journaled target");
    assert_eq!(done.import_target, before.import_target, "the journal kept its target");
    let root = fx.world.calibration.path.to_path_buf().unwrap();
    assert!(!root.join("masters/renamed").exists(), "no second master was published");
}

/// Blocker 4: a restart after the staging name was journaled and its file
/// created, before the stage's identity was journaled: the partial is not
/// provably this process's, so Import refuses. It makes no second copy and
/// leaves the journal and the partial as they are.
#[tokio::test]
async fn a_restart_before_the_first_stage_receipt_makes_no_second_copy() {
    let fx = fixture().await;
    let id = fx.stack().await.id;
    fx.write_master().await;
    let stored = import_stopped(&fx, id).await;
    let catalog = fx.library().catalog();
    let mut process = catalog.calibration_process(id).await.unwrap();
    let staging = process.import_staging.clone().unwrap().to_path_buf().unwrap();
    // As if the copy stopped: the target never published, the partial there.
    fs::rename(&stored, &staging).unwrap();
    process.import_staged = None;
    process.import_installed = None;
    process.stored_sha256 = None;
    process.stored_fingerprint = None;
    catalog.save_calibration_process(&mut process).await.unwrap();
    let folder = stored.parent().unwrap().to_path_buf();
    let entries = || fs::read_dir(&folder).unwrap().count();
    let reopened = Library::open(&fx.world.db, None).await.unwrap();
    reopened.calibration_watch(&fx.host, true).await.unwrap();
    let after = reopened.catalog().calibration_process(id).await.unwrap();
    let failure = after.failure().expect("an unrecorded partial refuses");
    assert_eq!(failure.step, ProcessStep::Import, "{:?}", after.steps);
    assert_eq!(entries(), 1, "no second copy beside the partial");
    assert!(staging.is_file() && !stored.exists());
    assert_eq!(after.import_staging, process.import_staging, "the journal is unchanged");
    assert!(after.import_staged.is_none() && after.master_id.is_none());
    assert!(fx.raws_in_place(), "no raw moved");
}

/// Blocker 2: a resumed Register reuses only this process's own receipt; a
/// master at the same path with the same bytes that this process did not
/// register (adopted another way) is refused, never returned as its own.
#[tokio::test]
async fn register_reuses_only_its_own_receipt() {
    for unrelated in [false, true] {
        let fx = fixture().await;
        let id = fx.stack().await.id;
        fx.write_master().await;
        fx.library().calibration_watch(&fx.host, false).await.unwrap();
        let catalog = fx.library().catalog();
        let mut process = catalog.calibration_process(id).await.unwrap();
        let registered = process.master_id.expect("registered");
        if unrelated {
            fx.world
                .sql(
                    "UPDATE adopted_masters SET provenance = \
                     json_remove(provenance, '$.toolOutput.processId')",
                    &[],
                )
                .await;
        }
        // The stop after the catalog committed and before Register's Done.
        process.steps.register = StepRecord { state: StepState::Running, ..StepRecord::todo() };
        process.steps.raws = StepRecord::todo();
        process.master_id = None;
        catalog.save_calibration_process(&mut process).await.unwrap();
        let reopened = Library::open(&fx.world.db, None).await.unwrap();
        reopened.calibration_watch(&fx.host, true).await.unwrap();
        let after = reopened.catalog().calibration_process(id).await.unwrap();
        if unrelated {
            let failure = after.failure().expect("an unrelated adoption is refused");
            assert_eq!(failure.step, ProcessStep::Register, "{:?}", after.steps);
            assert!(after.master_id.is_none());
        } else {
            assert_eq!(after.status(), ProcessStatus::Done, "{:?}", after.steps);
            assert_eq!(after.master_id, Some(registered), "the replay returns its own master");
        }
        assert!(fx.raws_in_place(), "no raw moved");
    }
}

/// Review 9, blocker 5: the stored master replaced after Register's last
/// check and before the catalog writer is free (a busy writer) is refused
/// inside the writer's transaction; no master is registered. Run with
/// `--features test-pacing`.
#[cfg(feature = "test-pacing")]
#[tokio::test]
async fn a_master_replaced_while_register_waits_for_the_writer_is_refused() {
    use platevault_core::calibration_process::pacing;
    let _serial = REGISTER_HOOKS.lock().await;
    let fx = fixture().await;
    let id = fx.stack().await.id;
    fx.write_master().await;
    let root = fx.world.calibration.path.to_path_buf().unwrap();
    let swapped = Arc::new(Mutex::new(false));
    let seen = swapped.clone();
    pacing::set_before_register_writer(Some(Box::new(move |path: &Path| {
        let mut done = seen.lock().unwrap();
        if path.starts_with(&root) && !*done {
            // The same bytes under a new identity: another file by that name.
            let bytes = fs::read(path).unwrap();
            let other = path.with_extension("swap");
            fs::write(&other, bytes).unwrap();
            fs::rename(&other, path).unwrap();
            *done = true;
        }
    })));
    let _ = fx.library().calibration_watch(&fx.host, false).await;
    pacing::set_before_register_writer(None);
    assert!(*swapped.lock().unwrap(), "Register reached the writer");
    let after = fx.library().catalog().calibration_process(id).await.unwrap();
    assert_eq!(after.failure().map(|f| f.step), Some(ProcessStep::Register), "{:?}", after.steps);
    assert!(after.master_id.is_none(), "nothing registered");
    assert!(fx.raws_in_place(), "no raw moved");
}

/// Review 9, blocker 6: a relaunch pass that finds a process busy (another
/// operation holds its claim) leaves it untouched, reports it, and keeps the
/// relaunch pending; the next, free pass recovers the interrupted Import.
#[cfg(feature = "test-pacing")]
#[tokio::test]
async fn a_busy_process_stays_pending_until_a_free_relaunch_pass() {
    use platevault_core::calibration_process::pacing;
    let fx = fixture().await;
    let id = fx.stack().await.id;
    fx.write_master().await;
    let catalog = fx.library().catalog();
    let mut process = catalog.calibration_process(id).await.unwrap();
    let done = StepRecord {
        state: StepState::Done,
        at: Some("2026-12-10T00:00:00Z".into()),
        ..StepRecord::todo()
    };
    process.steps.stack = done.clone();
    process.steps.detect = done;
    process.steps.import = StepRecord { state: StepState::Running, ..StepRecord::todo() };
    catalog.save_calibration_process(&mut process).await.unwrap();
    let before = catalog.calibration_process(id).await.unwrap();

    let claim = pacing::hold_claim(id).expect("free");
    let busy = fx.library().calibration_watch(&fx.host, true).await;
    assert!(busy.is_err(), "a busy process is reported, not counted as recovered");
    let untouched = catalog.calibration_process(id).await.unwrap();
    assert_eq!(untouched.revision, before.revision, "left untouched");
    assert_eq!(untouched.steps.import.state, StepState::Running);
    drop(claim);

    fx.library().calibration_watch(&fx.host, true).await.unwrap();
    let after = catalog.calibration_process(id).await.unwrap();
    assert_ne!(after.steps.import.state, StepState::Running, "the free pass examined it");
}

/// Review 10, blocker 1: a first target lookup that is denied (here the
/// Calibration folder without search permission) fails Import before any
/// receipt is written: target, staging, staged and installed stay unset.
#[cfg(unix)]
#[tokio::test]
async fn a_denied_first_lookup_writes_no_receipt() {
    use std::os::unix::fs::PermissionsExt;
    let fx = fixture().await;
    let id = fx.stack().await.id;
    fx.write_master().await;
    let root = fx.world.calibration.path.to_path_buf().unwrap();
    let mode = fs::metadata(&root).unwrap().permissions().mode();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::symlink_metadata(&fx.raws[0].0).is_ok() {
        // Running with privileges that ignore folder permissions.
        fs::set_permissions(&root, fs::Permissions::from_mode(mode)).unwrap();
        return;
    }
    let watched = fx.library().calibration_watch(&fx.host, false).await;
    fs::set_permissions(&root, fs::Permissions::from_mode(mode)).unwrap();
    watched.unwrap();
    let after = fx.library().catalog().calibration_process(id).await.unwrap();
    assert_eq!(after.failure().map(|f| f.step), Some(ProcessStep::Import), "{:?}", after.steps);
    assert_eq!(
        (
            &after.import_target,
            &after.import_staging,
            &after.import_staged,
            &after.import_installed
        ),
        (&None, &None, &None, &None),
        "a denied lookup writes no receipt"
    );
}

/// Review 10, blocker 2: Register keeps the stored master's handle open until
/// its catalog write, COMMIT included, has returned. Run with
/// `--features test-pacing`.
#[cfg(all(feature = "test-pacing", target_os = "linux"))]
#[tokio::test]
async fn register_holds_the_stored_master_open_through_its_commit() {
    use platevault_core::calibration_process::pacing;
    let _serial = REGISTER_HOOKS.lock().await;
    let fx = fixture().await;
    let id = fx.stack().await.id;
    fx.write_master().await;
    let root = fx.world.calibration.path.to_path_buf().unwrap();
    let open_at_commit = Arc::new(Mutex::new(None));
    let seen = open_at_commit.clone();
    pacing::set_after_register_commit(Some(Box::new(move |path: &Path| {
        if !path.starts_with(&root) {
            return;
        }
        let real = fs::canonicalize(path).unwrap();
        let open = fs::read_dir("/proc/self/fd")
            .unwrap()
            .filter_map(|entry| fs::read_link(entry.ok()?.path()).ok())
            .any(|target| target == real);
        *seen.lock().unwrap() = Some(open);
    })));
    let watched = fx.library().calibration_watch(&fx.host, false).await;
    pacing::set_after_register_commit(None);
    watched.unwrap();
    assert_eq!(*open_at_commit.lock().unwrap(), Some(true), "the handle outlives the commit");
    let after = fx.library().catalog().calibration_process(id).await.unwrap();
    assert!(after.master_id.is_some(), "{:?}", after.steps);
}

/// Review 10, blocker 3: once the application started, a failed final save
/// keeps its output folder; nothing is removed by name. Run with
/// `--features test-pacing`.
#[cfg(feature = "test-pacing")]
#[tokio::test]
async fn a_failed_save_after_the_launch_keeps_the_folder() {
    use platevault_core::calibration_process::pacing;
    let fx = fixture().await;
    let id = fx.dark_process().await.id;
    pacing::set_refuse_save(
        id,
        Some(Box::new(|process: &CalibrationProcess| process.steps.stack.state == StepState::Done)),
    );
    let output = NativePath::from_path(&fx.output);
    let stacked = fx.library().calibration_stack(id, fx.profile, output, &fx.host).await;
    pacing::set_refuse_save(id, None);
    let error = stacked.expect_err("the final save failed");
    assert!(error.to_string().contains("needs attention"), "{error}");
    assert_eq!(fx.launcher.0.lock().unwrap().len(), 1, "the application started");
    let folders = fs::read_dir(&fx.output).unwrap().count();
    assert_eq!(folders, 1, "the launched folder stays");
}

/// Review 10, blocker 4: a store error on an ordinary watch pass, after
/// Detect saved Done and before Import saved Running, is reported, and the
/// next ordinary pass runs the process on, without an app restart. Run with
/// `--features test-pacing`.
#[cfg(feature = "test-pacing")]
#[tokio::test]
async fn a_watch_store_error_is_reported_and_the_next_pass_runs_on() {
    use platevault_core::calibration_process::pacing;
    let fx = fixture().await;
    let id = fx.stack().await.id;
    fx.write_master().await;
    pacing::set_refuse_save(
        id,
        Some(Box::new(|process: &CalibrationProcess| {
            process.steps.import.state == StepState::Running
        })),
    );
    let failed = fx.library().calibration_watch(&fx.host, false).await;
    pacing::set_refuse_save(id, None);
    assert!(failed.is_err(), "the store error is reported");
    let stranded = fx.library().catalog().calibration_process(id).await.unwrap();
    assert_eq!(stranded.steps.detect.state, StepState::Done);
    assert_eq!(stranded.steps.import.state, StepState::Todo);
    fx.library().calibration_watch(&fx.host, false).await.unwrap();
    let after = fx.library().catalog().calibration_process(id).await.unwrap();
    assert_eq!(after.status(), ProcessStatus::Done, "{:?}", after.failure());
}

/// Review 11, blocker 1: Detect now that saves Detect Done and then fails to
/// save Import Running leaves the process for the next ordinary watch pass,
/// which runs it on without a restart. Run with `--features test-pacing`.
#[cfg(feature = "test-pacing")]
#[tokio::test]
async fn detect_now_with_a_failed_save_is_repaired_by_the_next_pass() {
    use platevault_core::calibration_process::pacing;
    let fx = fixture().await;
    let id = fx.stack().await.id;
    fx.write_master().await;
    pacing::set_refuse_save(
        id,
        Some(Box::new(|process: &CalibrationProcess| {
            process.steps.import.state == StepState::Running
        })),
    );
    let detected = fx.library().calibration_detect_now(id, &fx.host).await;
    pacing::set_refuse_save(id, None);
    assert!(detected.is_err(), "the store error is returned");
    let stranded = fx.library().catalog().calibration_process(id).await.unwrap();
    assert_eq!(stranded.steps.detect.state, StepState::Done);
    assert_eq!(stranded.steps.import.state, StepState::Todo);
    fx.library().calibration_watch(&fx.host, false).await.unwrap();
    let after = fx.library().catalog().calibration_process(id).await.unwrap();
    assert_eq!(after.status(), ProcessStatus::Done, "{:?}", after.steps);
}

/// Review 11, blocker 1: the same for Retry. Run with `--features test-pacing`.
#[cfg(feature = "test-pacing")]
#[tokio::test]
async fn retry_with_a_failed_save_is_repaired_by_the_next_pass() {
    use platevault_core::calibration_process::pacing;
    let fx = fixture().await;
    let id = fx.stack().await.id;
    let failed = fx.library().calibration_detect_now(id, &fx.host).await.unwrap();
    assert_eq!(failed.failure().map(|f| f.step), Some(ProcessStep::Detect));
    fx.write_master().await;
    pacing::set_refuse_save(
        id,
        Some(Box::new(|process: &CalibrationProcess| {
            process.steps.import.state == StepState::Running
        })),
    );
    let retried = fx.library().calibration_retry(id, &fx.host).await;
    pacing::set_refuse_save(id, None);
    assert!(retried.is_err(), "the store error is returned");
    let stranded = fx.library().catalog().calibration_process(id).await.unwrap();
    assert_eq!(stranded.steps.detect.state, StepState::Done);
    assert_eq!(stranded.steps.import.state, StepState::Todo);
    fx.library().calibration_watch(&fx.host, false).await.unwrap();
    let after = fx.library().catalog().calibration_process(id).await.unwrap();
    assert_eq!(after.status(), ProcessStatus::Done, "{:?}", after.steps);
}

/// Review 11, blocker 2: a one-shot store failure saving the staged
/// fingerprint fails the watch pass; Import is not recorded as failed, and
/// the saved state is the last committed one. Run with `--features test-pacing`.
#[cfg(feature = "test-pacing")]
#[tokio::test]
async fn a_failed_receipt_save_is_an_error_not_an_import_failure() {
    use platevault_core::calibration_process::pacing;
    use std::sync::atomic::{AtomicBool, Ordering};
    let fx = fixture().await;
    let id = fx.stack().await.id;
    fx.write_master().await;
    let once = Arc::new(AtomicBool::new(false));
    let fired = once.clone();
    pacing::set_refuse_save(
        id,
        Some(Box::new(move |process: &CalibrationProcess| {
            process.import_staged.is_some()
                && process.steps.import.state == StepState::Running
                && !fired.swap(true, Ordering::SeqCst)
        })),
    );
    let watched = fx.library().calibration_watch(&fx.host, false).await;
    pacing::set_refuse_save(id, None);
    assert!(once.load(Ordering::SeqCst), "the staged save was reached");
    assert!(watched.is_err(), "the store error fails the pass");
    let after = fx.library().catalog().calibration_process(id).await.unwrap();
    assert!(after.failure().is_none(), "no step reads Failed: {:?}", after.steps);
    assert!(after.import_staged.is_none(), "the unsaved receipt is not on record");
}

/// Review 11, blocker 4: a Register whose caller is cancelled once its last
/// check passed still holds the stored master open through its COMMIT. Run
/// with `--features test-pacing`.
#[cfg(all(feature = "test-pacing", target_os = "linux"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancelled_register_holds_the_master_open_through_its_commit() {
    use platevault_core::calibration_process::pacing;
    let _serial = REGISTER_HOOKS.lock().await;
    let fx = fixture().await;
    let id = fx.stack().await.id;
    fx.write_master().await;
    let root = fx.world.calibration.path.to_path_buf().unwrap();
    let abort: Arc<Mutex<Option<tokio::task::AbortHandle>>> = Arc::default();
    let (aborter, check_root) = (abort.clone(), root.clone());
    pacing::set_before_register_writer(Some(Box::new(move |path: &Path| {
        if !path.starts_with(&check_root) {
            return;
        }
        for _ in 0..500 {
            if let Some(handle) = aborter.lock().unwrap().take() {
                handle.abort();
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    })));
    let open_at_commit = Arc::new(Mutex::new(None));
    let seen = open_at_commit.clone();
    pacing::set_after_register_commit(Some(Box::new(move |path: &Path| {
        if !path.starts_with(&root) {
            return;
        }
        let real = fs::canonicalize(path).unwrap();
        let open = fs::read_dir("/proc/self/fd")
            .unwrap()
            .filter_map(|entry| fs::read_link(entry.ok()?.path()).ok())
            .any(|target| target == real);
        *seen.lock().unwrap() = Some(open);
    })));
    let (library, host) = (Arc::clone(fx.library()), fx.host.clone());
    let caller = tokio::spawn(async move { library.calibration_watch(&host, false).await });
    *abort.lock().unwrap() = Some(caller.abort_handle());
    assert!(caller.await.unwrap_err().is_cancelled(), "the caller was cancelled");
    for _ in 0..500 {
        if open_at_commit.lock().unwrap().is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    pacing::set_before_register_writer(None);
    pacing::set_after_register_commit(None);
    assert_eq!(*open_at_commit.lock().unwrap(), Some(true), "the COMMIT ran with the handle open");
    let _ = id;
}

/// Review 11, blocker 5: an output folder Detect cannot read is an error,
/// never Tool output not found.
#[cfg(unix)]
#[tokio::test]
async fn a_denied_output_folder_needs_attention_not_not_found() {
    use std::os::unix::fs::PermissionsExt;
    let fx = fixture().await;
    let process = fx.stack().await;
    let folder = process.output_folder.unwrap().to_path_buf().unwrap();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read_dir(&folder).is_ok() {
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
        return;
    }
    let detected = fx.library().calibration_detect_now(process.id, &fx.host).await;
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
    let error = detected.expect_err("an unreadable folder is an error");
    assert!(error.to_string().contains("needs attention"), "{error}");
    let after = fx.library().catalog().calibration_process(process.id).await.unwrap();
    assert_needs_attention(&after, ProcessStep::Detect);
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

/// Review 11, blocker 5: a readable master beside an unreadable candidate is
/// not taken as the only master.
#[cfg(unix)]
#[tokio::test]
async fn an_unreadable_candidate_beside_a_master_needs_attention() {
    use std::os::unix::fs::PermissionsExt;
    let fx = fixture().await;
    let process = fx.stack().await;
    fx.write_master().await;
    let folder = process.output_folder.unwrap().to_path_buf().unwrap();
    let other = folder.join("master_dark_300s_b.fits");
    settled_fits(&other, &DARK_MASTER);
    fs::set_permissions(&other, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::File::open(&other).is_ok() {
        return;
    }
    let watched = fx.library().calibration_watch(&fx.host, false).await;
    let after = fx.library().catalog().calibration_process(process.id).await.unwrap();
    fs::set_permissions(&other, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(watched.is_err(), "the unreadable candidate is reported");
    assert!(after.master_id.is_none(), "nothing registered: {:?}", after.steps);
    assert_needs_attention(&after, ProcessStep::Detect);
}

/// Review 12, blocker 2: a settled candidate whose header cannot be read
/// beside a valid master stops selection; the process needs attention.
#[tokio::test]
async fn an_unreadable_header_beside_a_master_needs_attention() {
    let fx = fixture().await;
    let process = fx.stack().await;
    fx.write_master().await;
    let folder = process.output_folder.unwrap().to_path_buf().unwrap();
    let other = folder.join("master_dark_300s_b.fits");
    fs::write(&other, b"not a FITS header").unwrap();
    let file = fs::File::options().write(true).open(&other).unwrap();
    file.set_modified(SystemTime::now() - Duration::from_secs(60)).unwrap();
    let watched = fx.library().calibration_watch(&fx.host, false).await;
    assert!(watched.is_err(), "the unreadable header is reported");
    let after = fx.library().catalog().calibration_process(process.id).await.unwrap();
    assert!(after.master_id.is_none(), "nothing registered: {:?}", after.steps);
    assert_needs_attention(&after, ProcessStep::Detect);
}

/// Review 12, blocker 3: two matching masters are saved as needing
/// attention on an ordinary pass; an empty readable folder keeps waiting.
#[tokio::test]
async fn two_masters_need_attention_in_open_work() {
    let fx = fixture().await;
    let process = fx.stack().await;
    fx.library().calibration_watch(&fx.host, false).await.unwrap();
    let waiting = fx.library().catalog().calibration_process(process.id).await.unwrap();
    assert_eq!(waiting.steps.detect.state, StepState::Running, "an empty folder waits");
    fx.write_master().await;
    let folder = process.output_folder.unwrap().to_path_buf().unwrap();
    settled_fits(&folder.join("master_dark_300s_b.fits"), &DARK_MASTER);
    let watched = fx.library().calibration_watch(&fx.host, false).await;
    assert!(watched.is_err(), "two masters are reported");
    let after = fx.library().catalog().calibration_process(process.id).await.unwrap();
    assert!(after.master_id.is_none(), "nothing registered: {:?}", after.steps);
    assert_needs_attention(&after, ProcessStep::Detect);
}

/// Review 12, blocker 1: a failed catalog read in Import or Register is an
/// error up the call chain, never a Failed step; the next pass finishes.
/// Run with `--features test-pacing`.
#[cfg(feature = "test-pacing")]
#[tokio::test]
async fn a_failed_catalog_read_is_an_error_not_a_failed_step() {
    use platevault_core::calibration_process::pacing;
    for read in ["import locations", "naming overrides", "register locations"] {
        let fx = fixture().await;
        let id = fx.stack().await.id;
        fx.write_master().await;
        pacing::refuse_next_read(id, read);
        let watched = fx.library().calibration_watch(&fx.host, false).await;
        assert!(watched.is_err(), "{read}: the read error fails the pass");
        let after = fx.library().catalog().calibration_process(id).await.unwrap();
        assert!(after.failure().is_none(), "{read}: no step reads Failed: {:?}", after.steps);
        fx.library().calibration_watch(&fx.host, false).await.unwrap();
        let after = fx.library().catalog().calibration_process(id).await.unwrap();
        assert_eq!(after.status(), ProcessStatus::Done, "{read}: {:?}", after.steps);
    }
}

struct Refusing;

impl ViewLauncher for Refusing {
    fn launch(&self, _: &ViewLaunch) -> Result<(), String> {
        Err("not installed".into())
    }
}

/// Review 11, blocker 6: a refused launch removes the attempt folder it
/// made, on each attempt.
#[tokio::test]
async fn a_refused_launch_removes_its_attempt_folder() {
    let fx = fixture().await;
    let program = fx.world.temp.path().join("other");
    fs::write(&program, b"").unwrap();
    let profile = fx
        .world
        .catalog()
        .create_profile(&ProfileInput {
            name: "Other".into(),
            kind: ProfileKind::Siril,
            executable: Some(NativePath::from_path(&program)),
            args: vec!["{view}".into()],
            capability_evidence: CapabilityEvidence::default(),
        })
        .await
        .unwrap()
        .id;
    let host = ProcessHost { launcher: Arc::new(Refusing) as Arc<dyn ViewLauncher> };
    let id = fx.dark_process().await.id;
    for _ in 0..2 {
        let output = NativePath::from_path(&fx.output);
        let refused = fx.library().calibration_stack(id, profile, output, &host).await;
        let error = refused.expect_err("the launch was refused");
        assert!(!error.to_string().contains("needs attention"), "{error}");
    }
    let left: Vec<_> = fs::read_dir(&fx.output).unwrap().collect();
    assert!(left.is_empty(), "no attempt folder is left: {left:?}");
    assert!(fx.raws_untouched(), "the raws are unchanged");
}

/// Review r12, blocker 1: a relative executable already in the catalog
/// never reaches the launcher, and no attempt folder is made for it.
#[tokio::test]
async fn a_stored_relative_executable_makes_no_launch() {
    let fx = fixture().await;
    let relative = serde_json::to_string(&NativePath::from_path(Path::new("siril"))).unwrap();
    let id = fx.profile.to_string();
    fx.world.sql("UPDATE profiles SET executable = ?1 WHERE id = ?2", &[&relative, &id]).await;
    let process = fx.dark_process().await;
    let output = NativePath::from_path(&fx.output);
    let error = fx
        .library()
        .calibration_stack(process.id, fx.profile, output, &fx.host)
        .await
        .expect_err("a relative executable is refused");
    assert!(error.to_string().contains("tool.path_not_absolute"), "{error}");
    assert!(fx.launcher.0.lock().unwrap().is_empty(), "the launcher was never called");
    let left: Vec<_> = fs::read_dir(&fx.output).map(Iterator::collect).unwrap_or_default();
    assert!(left.is_empty(), "no attempt folder is made: {left:?}");
}

/// Puts another file in the attempt folder, then refuses the launch.
struct ReplacingRefuser;

impl ViewLauncher for ReplacingRefuser {
    fn launch(&self, launch: &ViewLaunch) -> Result<(), String> {
        fs::write(launch.view.join("someone else's file"), b"someone else's file").unwrap();
        Err("not installed".into())
    }
}

/// Review 12, blocker 5: a refused launch whose attempt folder holds
/// something else could not remove it, so the folder is named on the process
/// as needing attention. Stack and Retry do not forget it while it is there.
#[tokio::test]
async fn a_refused_launch_that_cannot_clean_up_names_its_folder() {
    let fx = fixture().await;
    let program = fx.world.temp.path().join("other");
    fs::write(&program, b"").unwrap();
    let profile = fx
        .world
        .catalog()
        .create_profile(&ProfileInput {
            name: "Other".into(),
            kind: ProfileKind::Siril,
            executable: Some(NativePath::from_path(&program)),
            args: vec!["{view}".into()],
            capability_evidence: CapabilityEvidence::default(),
        })
        .await
        .unwrap()
        .id;
    let host = ProcessHost { launcher: Arc::new(ReplacingRefuser) as Arc<dyn ViewLauncher> };
    let id = fx.dark_process().await.id;
    let output = NativePath::from_path(&fx.output);
    let refused = fx.library().calibration_stack(id, profile, output.clone(), &host).await;
    let error = refused.expect_err("the launch was refused");
    assert!(error.to_string().contains("needs attention"), "{error}");
    let after = fx.library().catalog().calibration_process(id).await.unwrap();
    assert_needs_attention(&after, ProcessStep::Stack);
    let folder = after.output_folder.clone().unwrap().to_path_buf().unwrap();
    assert!(folder.starts_with(&fx.output) && folder.is_dir(), "{}", folder.display());
    let kept: Vec<_> = fs::read_dir(&folder)
        .unwrap()
        .map(|entry| fs::read(entry.unwrap().path()).unwrap())
        .collect();
    assert_eq!(kept, vec![b"someone else's file".to_vec()], "only the other file stays");
    let again = fx.library().calibration_stack(id, profile, output, &host).await;
    assert!(again.is_err(), "a new Stack does not forget the folder");
    assert!(fx.library().calibration_retry(id, &host).await.is_err(), "nor does Retry");
    let still = fx.library().catalog().calibration_process(id).await.unwrap();
    assert_eq!(still.output_folder, after.output_folder);
    assert!(fx.raws_untouched(), "the raws are unchanged");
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

/// A copy stopped before its claim, after its bytes or before its receipt
/// recovers on a reopened catalog: one install, the master's bytes and
/// permission bits, the receipt naming the journaled claim.
#[cfg(all(feature = "test-pacing", target_os = "linux"))]
#[tokio::test]
async fn a_copy_install_resumes_from_each_stop_on_a_reopened_catalog() {
    for point in ["marked", "written", "filled"] {
        let fx = fixture().await;
        let (saved, bytes, target) = copy_stopped(&fx, point, 0o640).await;
        let copy = saved.import_copy.clone().unwrap();
        assert_eq!(copy.mode, 0o640, "{point}");
        match point {
            "marked" => assert!(copy.claimed.is_none() && !target.exists(), "{point}: no claim"),
            "written" => assert_eq!(mode_of(&target), 0o600, "{point}: private until set"),
            _ => assert_eq!(mode_of(&target), 0o640, "{point}: set before the receipt"),
        }
        assert!(saved.import_installed.is_none(), "{point}: no receipt yet");
        let done = relaunched(&fx, saved.id).await;
        assert_eq!(done.status(), ProcessStatus::Done, "{point}: {:?}", done.steps);
        let stored = done.stored.clone().unwrap().to_path_buf().unwrap();
        assert_eq!(stored, target, "{point}: the journaled target");
        assert_eq!(fs::read(&stored).unwrap(), bytes, "{point}: the master's bytes");
        assert_eq!(mode_of(&stored), 0o640, "{point}: the master's mode");
        let claimed = done.import_copy.as_ref().and_then(|copy| copy.claimed.clone());
        let installed = done.import_installed.as_ref().map(|installed| installed.identity.clone());
        assert!(claimed.is_some() && claimed == installed, "{point}: the receipt is the claim");
        platevault_core::calibration_process::pacing::set_volume_lacks(
            &fx.world.calibration.path.to_path_buf().unwrap(),
            0,
        );
    }
}

/// An empty claim of a read-only master, its stop between the claim's commit
/// and the first byte, is never filled by a recovery: it needs attention,
/// and the claim, the stage and the master all stay.
#[cfg(all(feature = "test-pacing", any(target_os = "linux", target_os = "macos")))]
#[tokio::test]
async fn an_empty_claim_of_a_read_only_master_needs_attention() {
    let fx = fixture().await;
    let (saved, bytes, target) = copy_stopped(&fx, "claimed", 0o444).await;
    assert!(saved.import_copy.as_ref().unwrap().claimed.is_some(), "the claim is journaled");
    assert_eq!(fs::read(&target).unwrap(), b"", "the claim is empty");
    let stage = saved.import_staging.clone().unwrap().to_path_buf().unwrap();
    let after = relaunched(&fx, saved.id).await;
    copy_needs_attention(&after);
    assert_eq!(after.import_copy, saved.import_copy, "the journaled claim stays");
    assert_eq!(fs::read(&target).unwrap(), b"", "the claim stays empty");
    assert_eq!(mode_of(&target), 0o600, "the claim keeps its own bits");
    assert_eq!(fs::read(&stage).unwrap(), bytes, "the stage stays");
    platevault_core::calibration_process::pacing::set_volume_lacks(
        &fx.world.calibration.path.to_path_buf().unwrap(),
        0,
    );
}

/// A claim journaled on another volume with the same local file ID is not
/// the claim on this one: recovery needs attention before it sets any
/// permission bit, and the file stays as the stop left it.
#[cfg(all(feature = "test-pacing", any(target_os = "linux", target_os = "macos")))]
#[tokio::test]
async fn a_claim_journaled_on_another_volume_needs_attention() {
    let fx = fixture().await;
    let (mut saved, bytes, target) = copy_stopped(&fx, "written", 0o644).await;
    let claimed = saved.import_copy.as_mut().unwrap().claimed.as_mut().unwrap();
    claimed.volume.stable_id = Some("another-volume".into());
    let journaled = saved.import_copy.clone();
    fx.library().catalog().save_calibration_process(&mut saved).await.unwrap();
    let after = relaunched(&fx, saved.id).await;
    copy_needs_attention(&after);
    assert_eq!(after.import_copy, journaled, "the journal stays");
    assert_eq!(fs::read(&target).unwrap(), bytes, "the file's bytes stay");
    assert_eq!(mode_of(&target), 0o600, "no permission bit was set");
    platevault_core::calibration_process::pacing::set_volume_lacks(
        &fx.world.calibration.path.to_path_buf().unwrap(),
        0,
    );
}

/// Review 2240-1, finding 1: a recovery whose caller is dropped while its
/// worker is about to set the claim's permission bits keeps the process
/// fenced, so a second recovery stays busy until that worker has returned.
#[cfg(all(feature = "test-pacing", target_os = "linux"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dropped_recovery_keeps_its_worker_fenced() {
    use platevault_core::calibration_process::pacing;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;
    let _serial = REGISTER_HOOKS.lock().await;
    let fx = fixture().await;
    let (saved, bytes, target) = copy_stopped(&fx, "written", 0o644).await;
    let (reached_tx, reached) = mpsc::channel::<()>();
    let (release, release_rx) = mpsc::channel::<()>();
    let (reached_tx, release_rx) = (Mutex::new(reached_tx), Mutex::new(release_rx));
    let first = AtomicBool::new(true);
    let hook_target = target.clone();
    pacing::set_before_copy_chmod(Some(Arc::new(move |path: &Path| {
        if path != hook_target || !first.swap(false, Ordering::SeqCst) {
            return;
        }
        reached_tx.lock().unwrap().send(()).unwrap();
        let _ = release_rx.lock().unwrap().recv_timeout(Duration::from_secs(30));
    })));
    let reopened = Arc::new(Library::open(&fx.world.db, None).await.unwrap());
    let (library, host) = (Arc::clone(&reopened), fx.host.clone());
    let caller = tokio::spawn(async move { library.calibration_watch(&host, true).await });
    tokio::task::spawn_blocking(move || reached.recv_timeout(Duration::from_secs(30)))
        .await
        .unwrap()
        .expect("the first recovery reached the chmod");
    caller.abort();
    assert!(caller.await.unwrap_err().is_cancelled(), "the caller was dropped");
    // The worker still waits before its chmod: a second recovery is busy.
    let _ = reopened.calibration_watch(&fx.host, true).await;
    let busy = reopened.catalog().calibration_process(saved.id).await.unwrap();
    let retried = reopened.calibration_retry(saved.id, &fx.host).await;
    release.send(()).unwrap();
    pacing::set_before_copy_chmod(None);
    assert!(busy.import_installed.is_none(), "no second recovery committed: {:?}", busy.steps);
    assert!(retried.is_err(), "a retry is refused while the worker runs");
    assert_eq!(busy.steps.import.state, StepState::Running, "{:?}", busy.steps);
    // Once it has returned, the next recovery finishes the install.
    let mut done = busy;
    for _ in 0..100 {
        let _ = reopened.calibration_watch(&fx.host, true).await;
        done = reopened.catalog().calibration_process(saved.id).await.unwrap();
        if done.status() == ProcessStatus::Done {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(done.status(), ProcessStatus::Done, "{:?}", done.steps);
    assert_eq!(fs::read(&target).unwrap(), bytes);
    assert_eq!(mode_of(&target), 0o644);
    pacing::set_volume_lacks(&fx.world.calibration.path.to_path_buf().unwrap(), 0);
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

/// Finding 1 and 4: NCOMBINE 20 for 2 handed darks and no set temperature
/// on either side are both reported, each for the user to confirm; the read
/// moves nothing.
#[tokio::test]
async fn a_count_off_the_hand_off_and_an_unknown_value_need_confirmation() {
    let fx = fixture().await;
    let id = registered_dark(&fx, "master_dark_300s.fits", &DARK_MASTER).await;
    let (read, rows) = blockers_of(&fx, id).await;
    assert_eq!((read.handed, read.stack_count), (2, Some(20)));
    assert_eq!(
        rows,
        vec![
            (RetirementBlock::CountDiffers, None, true),
            (RetirementBlock::ValueUnknown, Some(EvidenceField::SetTemperature), true),
        ]
    );
    assert!(fx.raws_untouched(), "the read moves no raw");
}

/// The control: a master whose count is the hand-off and whose every
/// matching value is recorded leaves nothing in the way.
#[tokio::test]
async fn a_matching_count_and_known_values_leave_nothing_in_the_way() {
    let fx = fixture().await;
    fx.world
        .sql(
            "UPDATE assets SET effective = json_set(effective, '$.setTemperatureC', -10.0) \
             WHERE json_extract(effective, '$.imageType') = 'DARK'",
            &[],
        )
        .await;
    let keywords = dark_master_with(&[], &[("NCOMBINE", "2"), ("SET-TEMP", "-10.0")]);
    let id = registered_dark(&fx, "master_dark_300s.fits", &keywords).await;
    let (read, rows) = blockers_of(&fx, id).await;
    assert_eq!((read.handed, read.stack_count), (2, Some(2)));
    assert_eq!(rows, vec![]);
}

/// Finding 2: a master with no IMAGETYP, named as a dark master, is a
/// master by its count, but its kind came from the name: it blocks
/// retirement outright, and no count stands in for a missing one.
#[tokio::test]
async fn a_kind_read_from_the_name_blocks_retirement() {
    let fx = fixture().await;
    let keywords = dark_master_with(&["IMAGETYP"], &[("NCOMBINE", "2")]);
    let id = registered_dark(&fx, "masterDark_300s.fits", &keywords).await;
    let (_, rows) = blockers_of(&fx, id).await;
    assert!(rows.contains(&(RetirementBlock::KindNotInHeader, None, false)), "{rows:?}");
    assert!(!rows.iter().any(|row| row.0 == RetirementBlock::CountDiffers), "{rows:?}");
}

/// Review r1, finding 1: a set read before Stack has handed nothing over,
/// so retirement is held outright: the hard blocker is reported beside
/// the unregistered one, whatever else is unknown.
#[tokio::test]
async fn an_empty_hand_off_holds_retirement() {
    let fx = fixture().await;
    let process = fx.dark_process().await;
    assert!(process.raws_frozen.is_empty(), "the process is read before Stack");
    let (read, rows) = blockers_of(&fx, process.id).await;
    assert_eq!(read.handed, 0);
    assert!(rows.contains(&(RetirementBlock::NoHandedRaws, None, false)), "{rows:?}");
    assert!(rows.contains(&(RetirementBlock::NotRegistered, None, false)), "{rows:?}");
}

/// Review r1, finding 1: a registered master whose hand-off is empty is held
/// by the hard blocker even when its count is recorded and confirmable.
#[tokio::test]
async fn a_registered_master_with_an_empty_hand_off_stays_held() {
    let fx = fixture().await;
    let id = registered_dark(&fx, "master_dark_300s.fits", &DARK_MASTER).await;
    let mut process = fx.library().catalog().calibration_process(id).await.unwrap();
    process.raws_frozen.clear();
    fx.library().catalog().save_calibration_process(&mut process).await.unwrap();
    let (read, rows) = blockers_of(&fx, id).await;
    assert_eq!((read.handed, read.stack_count), (0, Some(20)));
    assert!(rows.contains(&(RetirementBlock::NoHandedRaws, None, false)), "{rows:?}");
    assert!(!rows.iter().any(|row| row.0 == RetirementBlock::NotRegistered), "{rows:?}");
}

/// Review r1, finding 1: a registered master with every matching value
/// known but neither NCOMBINE nor STACKCNT is held on the count alone, for
/// the user to confirm.
#[tokio::test]
async fn a_missing_count_alone_needs_confirmation() {
    let fx = fixture().await;
    fx.world
        .sql(
            "UPDATE assets SET effective = json_set(effective, '$.setTemperatureC', -10.0) \
             WHERE json_extract(effective, '$.imageType') = 'DARK'",
            &[],
        )
        .await;
    let keywords = dark_master_with(&["NCOMBINE"], &[("SET-TEMP", "-10.0")]);
    let id = registered_dark(&fx, "master_dark_300s.fits", &keywords).await;
    let (read, rows) = blockers_of(&fx, id).await;
    assert_eq!((read.handed, read.stack_count), (2, None));
    assert_eq!(rows, vec![(RetirementBlock::CountUnknown, None, true)]);
}

/// Review r1, finding 2: a process registered before Detect recorded the
/// header kind has no `headerKind` in its journal. It reads as a hard
/// blocker, never a kind taken from the file name, and a new Stack on it is
/// refused: the raws stay and the blocker names no remedy on this process.
#[tokio::test]
async fn a_process_registered_without_a_header_kind_is_held_for_good() {
    let fx = fixture().await;
    let id = registered_dark(&fx, "master_dark_300s.fits", &DARK_MASTER).await;
    fx.world
        .sql(
            "UPDATE calibration_processes \
             SET process = json_remove(process, '$.detected.headerKind') WHERE id = ?1",
            &[&id.to_string()],
        )
        .await;
    let stored = fx.library().catalog().calibration_process(id).await.unwrap();
    assert_eq!(stored.detected.as_ref().unwrap().header_kind, None, "the field is omitted");
    let (_, rows) = blockers_of(&fx, id).await;
    assert!(rows.contains(&(RetirementBlock::KindNotInHeader, None, false)), "{rows:?}");
    let output = NativePath::from_path(&fx.output);
    let again = fx.library().calibration_stack(id, fx.profile, output, &fx.host).await;
    assert!(again.is_err(), "a registered process refuses a new Stack");
    assert!(fx.raws_untouched(), "the read and the refused Stack move no raw");
}

/// Review r2 and r4: the blockers read before Stack and Register clear as
/// one process steps through its states. `NoHandedRaws` clears at Stack;
/// `NotRegistered` clears only once the master is registered and Raws is
/// Done (CAL-FR-27). One fixture and one process id throughout.
#[tokio::test]
async fn pre_registration_blockers_clear_on_registration() {
    let fx = fixture().await;
    let has = |rows: &[(RetirementBlock, Option<EvidenceField>, bool)], block| {
        rows.iter().any(|row| row.0 == block)
    };
    // Not registered: both blockers hold.
    let id = fx.dark_process().await.id;
    let (_, rows) = blockers_of(&fx, id).await;
    assert!(has(&rows, RetirementBlock::NotRegistered), "{rows:?}");
    assert!(has(&rows, RetirementBlock::NoHandedRaws), "{rows:?}");
    // Stacked: the hand-off is known, no master yet.
    assert_eq!(fx.stack().await.id, id, "the same process goes on to Stack");
    let (read, rows) = blockers_of(&fx, id).await;
    assert_eq!(read.handed, 2);
    assert!(!has(&rows, RetirementBlock::NoHandedRaws), "{rows:?}");
    assert!(has(&rows, RetirementBlock::NotRegistered), "{rows:?}");
    // Registered, Raws not Done (the runner saves Register Done, then Raws
    // Running, then Raws Done): still blocked.
    fx.write_master().await;
    fx.library().calibration_watch(&fx.host, false).await.unwrap();
    let catalog = fx.library().catalog();
    let mut process = catalog.calibration_process(id).await.unwrap();
    assert_eq!(process.steps.register.state, StepState::Done, "{:?}", process.steps);
    assert_eq!(process.steps.raws.state, StepState::Done, "{:?}", process.steps);
    assert!(process.master_id.is_some());
    // Registered, Raws To do (the first state the runner saves after Register
    // Done): still blocked. Outcome unset, as before Raws completes.
    process.raws = None;
    process.steps.raws = StepRecord::todo();
    catalog.save_calibration_process(&mut process).await.unwrap();
    let (_, rows) = blockers_of(&fx, id).await;
    assert_eq!(process.id, id, "the same process id throughout");
    assert!(has(&rows, RetirementBlock::NotRegistered), "{rows:?}");
    assert!(!has(&rows, RetirementBlock::NoHandedRaws), "{rows:?}");
    // Raws Running: still blocked.
    process.steps.raws = StepRecord { state: StepState::Running, ..StepRecord::todo() };
    catalog.save_calibration_process(&mut process).await.unwrap();
    let (_, rows) = blockers_of(&fx, id).await;
    assert!(has(&rows, RetirementBlock::NotRegistered), "{rows:?}");
    assert!(!has(&rows, RetirementBlock::NoHandedRaws), "{rows:?}");
    // The watch finishes Raws on the same process: both blockers clear.
    fx.library().calibration_watch(&fx.host, true).await.unwrap();
    let done = catalog.calibration_process(id).await.unwrap();
    assert_eq!(done.steps.raws.state, StepState::Done, "{:?}", done.steps);
    let (_, rows) = blockers_of(&fx, id).await;
    assert!(!has(&rows, RetirementBlock::NotRegistered), "{rows:?}");
    assert!(!has(&rows, RetirementBlock::NoHandedRaws), "{rows:?}");
}

/// A process still stacking has no registered master, no header kind and
/// no stack count.
#[tokio::test]
async fn an_unregistered_process_is_not_retirable() {
    let fx = fixture().await;
    let id = fx.stack().await.id;
    let (read, rows) = blockers_of(&fx, id).await;
    assert_eq!((read.handed, read.stack_count), (2, None));
    assert!(rows.contains(&(RetirementBlock::NotRegistered, None, false)), "{rows:?}");
    assert!(rows.contains(&(RetirementBlock::KindNotInHeader, None, false)), "{rows:?}");
    assert!(rows.contains(&(RetirementBlock::CountUnknown, None, true)), "{rows:?}");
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

fn dark_raws(fx: &Fixture) -> &[(PathBuf, Vec<u8>)] {
    &fx.raws[..apply_support::DARKS.len()]
}

/// With nothing in the way, Trash raws moves exactly the handed frames, and
/// the process reads Trashed. A second call is refused.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn trash_raws_moves_the_handed_frames_and_reads_trashed() {
    let fx = fixture().await;
    let id = clear_dark(&fx).await;
    let read = fx.library().calibration_raws_retirement(id).await.unwrap();
    assert!(read.blockers.is_empty(), "{:?}", read.blockers);
    let report =
        fx.library().calibration_trash_raws(id, read.revision, false, os_trash(&fx)).await.unwrap();
    assert_eq!(
        (report.outcome, report.moved, report.remaining.len()),
        (RawsOutcome::Trashed, 2, 0)
    );
    assert!(dark_raws(&fx).iter().all(|(path, _)| !path.exists()), "the darks left their place");
    let others = &fx.raws[apply_support::DARKS.len()..];
    assert!(others.iter().all(|(path, _)| path.exists()), "no other raw moved");
    let stored = fx.library().catalog().calibration_process(id).await.unwrap();
    assert_eq!(stored.raws, Some(RawsOutcome::Trashed));
    let again =
        fx.library().calibration_trash_raws(id, stored.revision, false, os_trash(&fx)).await;
    assert!(matches!(again, Err(LibraryError::InvalidInput(_))), "{again:?}");
}

/// A confirmable blocker needs the user's confirmation, and a read from an
/// older revision is a conflict: nothing moves either way.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn trash_raws_needs_confirmation_and_the_revision_the_user_read() {
    let fx = fixture().await;
    let id = registered_dark(&fx, "master_dark_300s.fits", &DARK_MASTER).await;
    let read = fx.library().calibration_raws_retirement(id).await.unwrap();
    assert_ne!(read.blockers.len(), 0, "a dark master with raws has a confirmable blocker");
    let refused =
        fx.library().calibration_trash_raws(id, read.revision, false, os_trash(&fx)).await;
    assert!(matches!(refused, Err(LibraryError::InvalidInput(_))), "{refused:?}");
    let stale =
        fx.library().calibration_trash_raws(id, read.revision + 1, true, os_trash(&fx)).await;
    assert!(matches!(stale, Err(LibraryError::Conflict { .. })), "{stale:?}");
    assert!(fx.raws_untouched(), "a refused Trash moves no raw");
    let report =
        fx.library().calibration_trash_raws(id, read.revision, true, os_trash(&fx)).await.unwrap();
    assert_eq!(report.outcome, RawsOutcome::Trashed);
}

/// Keep raw calibration frames turned on refuses the Trash, and a hard
/// blocker is never cleared by the confirmation.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn trash_raws_refuses_kept_raws_and_hard_blockers() {
    let fx = fixture().await;
    let id = clear_dark(&fx).await;
    let revision = fx.library().calibration_raws_retirement(id).await.unwrap().revision;
    fx.keep_raws().await;
    let kept = fx.library().calibration_trash_raws(id, revision, true, os_trash(&fx)).await;
    assert!(matches!(kept, Err(LibraryError::InvalidInput(_))), "{kept:?}");
    assert!(fx.raws_untouched());
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn confirmation_does_not_clear_a_hard_blocker() {
    let fx = fixture().await;
    let keywords = dark_master_with(&["IMAGETYP"], &[("NCOMBINE", "2")]);
    let id = registered_dark(&fx, "masterDark_300s.fits", &keywords).await;
    let revision = fx.library().calibration_raws_retirement(id).await.unwrap().revision;
    let refused = fx.library().calibration_trash_raws(id, revision, true, os_trash(&fx)).await;
    assert!(matches!(refused, Err(LibraryError::InvalidInput(_))), "{refused:?}");
    assert!(fx.raws_untouched());
}

/// A frame changed since Stack stays, the other moves, and the process reads
/// Partial. Once the frame is whole again, a second call moves the rest.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_changed_frame_stays_and_a_retry_moves_the_rest() {
    let fx = fixture().await;
    let id = clear_dark(&fx).await;
    let revision = fx.library().calibration_raws_retirement(id).await.unwrap().revision;
    let (changed, bytes) = &dark_raws(&fx)[0];
    fs::write(changed, b"edited since Stack").unwrap();
    let first =
        fx.library().calibration_trash_raws(id, revision, false, os_trash(&fx)).await.unwrap();
    assert_eq!((first.outcome, first.moved, first.remaining.len()), (RawsOutcome::Partial, 1, 1));
    assert_eq!(first.remaining[0].reason.code, ReasonCode::SourceDrift);
    assert!(changed.exists(), "the changed frame stays");
    fs::write(changed, bytes).unwrap();
    let second = fx
        .library()
        .calibration_trash_raws(id, first.revision, false, os_trash(&fx))
        .await
        .unwrap();
    assert_eq!(
        (second.outcome, second.moved, second.remaining.len()),
        (RawsOutcome::Trashed, 2, 0)
    );
}

/// A journaled intent no outcome followed reads Uncertain after the next
/// watch pass, and the process stays Partial.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_unrecorded_move_reads_uncertain_after_a_watch_pass() {
    let fx = fixture().await;
    let id = clear_dark(&fx).await;
    let mut process = fx.library().catalog().calibration_process(id).await.unwrap();
    process.raws = Some(RawsOutcome::Partial);
    process.raws_journal = process
        .raws_frozen
        .iter()
        .map(|raw| RawMove { asset_id: raw.asset_id, state: RawMoveState::Intent, reason: None })
        .collect();
    fx.library().catalog().save_calibration_process(&mut process).await.unwrap();
    fx.library().calibration_watch(&fx.host, true).await.unwrap();
    let after = fx.library().catalog().calibration_process(id).await.unwrap();
    assert!(after.raws_journal.iter().all(|e| e.state == RawMoveState::Uncertain));
    assert_eq!(after.raws, Some(RawsOutcome::Partial));
    let retry = fx
        .library()
        .calibration_trash_raws(id, after.revision, false, os_trash(&fx))
        .await
        .unwrap();
    assert_eq!(retry.outcome, RawsOutcome::Trashed, "the frames are still in place");
}

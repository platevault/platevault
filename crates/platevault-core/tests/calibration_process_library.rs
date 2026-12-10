// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The calibration process on the composed library (J36 P-CAL3, PRJ-FR-17
//! §3; astro-plan-1dhpb): real files and catalog, a recording launcher and
//! a stand-in OS Trash. Each raw set has a durable process; Stack hands its
//! raws over once; the watch detects, imports, registers and only then
//! trashes the raws, or keeps them with Keep raw frames; a relaunch with
//! nothing written keeps watching without a failure; Home's Open work lists
//! the process with its Project.

#[path = "support/apply.rs"]
mod apply_support;
mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use platevault_core::calibration_process::ProcessHost;
use platevault_core::custody::trash::OsTrash;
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

/// Moves each entry into `bin`, recording it.
struct Bin {
    folder: PathBuf,
    moved: Mutex<Vec<PathBuf>>,
    /// Refuse every move, moving nothing.
    refuse: AtomicBool,
    /// Move the next entry, then report a failure: a stop between the move
    /// and its record.
    lose_next: AtomicBool,
}

impl OsTrash for Bin {
    fn support(&self, _: &Path, _: u64) -> TrashSupport {
        TrashSupport::Supported
    }

    fn move_to_trash(&self, entry: &Path) -> Result<(), String> {
        if self.refuse.load(Ordering::SeqCst) {
            return Err("the Trash is full".into());
        }
        let count = {
            let mut moved = self.moved.lock().unwrap();
            moved.push(entry.to_path_buf());
            moved.len()
        };
        fs::rename(entry, self.folder.join(count.to_string())).map_err(|e| e.to_string())?;
        if self.lose_next.swap(false, Ordering::SeqCst) {
            return Err("the app stopped".into());
        }
        Ok(())
    }
}

struct Fixture {
    world: apply_support::World,
    launcher: Arc<Launcher>,
    trash: Arc<Bin>,
    host: ProcessHost,
    profile: Uuid,
    output: PathBuf,
}

async fn fixture() -> Fixture {
    let world = apply_support::world(ViewMode::Symlinks).await;
    world.library.match_pending_calibration().await.unwrap();
    let bin = world.temp.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let launcher = Arc::new(Launcher::default());
    let trash = Arc::new(Bin {
        folder: bin,
        moved: Mutex::default(),
        refuse: AtomicBool::new(false),
        lose_next: AtomicBool::new(false),
    });
    let host = ProcessHost {
        launcher: Arc::clone(&launcher) as Arc<dyn ViewLauncher>,
        trash: Arc::clone(&trash) as Arc<dyn OsTrash>,
    };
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
            },
        })
        .await
        .unwrap()
        .id;
    let output = world.temp.path().join("Stacking/Dark 300 s");
    Fixture { world, launcher, trash, host, profile, output }
}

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
        let keywords = [("IMAGETYP", "'Master Dark'"), ("NCOMBINE", "20"), ("EXPTIME", "300")];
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
async fn the_watch_registers_the_master_before_the_raws_go_to_the_trash() {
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
    assert!(fx.trash.moved.lock().unwrap().is_empty());

    fx.write_master().await;
    fx.library().calibration_watch(&fx.host, false).await.unwrap();
    let done = fx.dark_process().await;
    assert_eq!(done.status(), ProcessStatus::Done, "{:?}", done.failure());
    assert_eq!(done.raws, Some(RawsOutcome::Trashed));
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
        "it links to its source file and records no raw inputs (D-W93)"
    );
    let mut moved = fx.trash.moved.lock().unwrap().clone();
    moved.sort();
    assert_eq!(moved, fx.raw_darks(), "J36 S5: the raws went to the OS Trash");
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
    assert!(fx.trash.moved.lock().unwrap().is_empty());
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
    assert!(fx.trash.moved.lock().unwrap().is_empty(), "J36 S4: no raw moved");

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
    assert!(fx.trash.moved.lock().unwrap().is_empty());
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
    let keywords = [("IMAGETYP", "'Master Dark'"), ("NCOMBINE", "20"), ("EXPTIME", "300")];
    settled_fits(&fx.output.join("old_master_dark.fits"), &keywords);
    fx.stack().await;
    fx.library().calibration_watch(&fx.host, false).await.unwrap();
    assert_eq!(fx.dark_process().await.status(), ProcessStatus::Stacking);
    assert!(fx.trash.moved.lock().unwrap().is_empty(), "no raw moved");
}

/// Blocker 3: two flat sets stacked into one folder each take only their own
/// master; one master trashes only its own two raws.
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
    let keywords = [("IMAGETYP", "'Master Flat'"), ("NCOMBINE", "2"), ("FILTER", "'Ha      '")];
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
    let mut moved = fx.trash.moved.lock().unwrap().clone();
    moved.sort();
    assert_eq!(moved, fx.raws(&apply_support::HA_FLATS), "only the Ha raws moved");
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
    assert!(fx.trash.moved.lock().unwrap().is_empty(), "no raw moved");
}

/// Blocker 6: a raw changed since Stack stays in place.
#[tokio::test]
async fn a_raw_changed_since_stack_is_never_trashed() {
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
    assert_eq!(process.failure().map(|f| f.step), Some(ProcessStep::Raws), "{:?}", process.steps);
    assert!(raw.is_file(), "the changed raw stays");
    assert!(!fx.trash.moved.lock().unwrap().contains(&raw));
}

/// Blocker 6: with its registered master gone, Raws moves nothing.
#[tokio::test]
async fn raws_keep_when_the_registered_master_is_gone() {
    let fx = fixture().await;
    let id = fx.stack().await.id;
    fx.write_master().await;
    fx.trash.refuse.store(true, Ordering::SeqCst);
    fx.library().calibration_watch(&fx.host, false).await.unwrap();
    let process = fx.library().catalog().calibration_process(id).await.unwrap();
    assert_eq!(process.failure().map(|f| f.step), Some(ProcessStep::Raws));
    fs::remove_file(process.stored.unwrap().to_path_buf().unwrap()).unwrap();
    fx.trash.refuse.store(false, Ordering::SeqCst);
    let retried = fx.library().calibration_retry(id, &fx.host).await.unwrap();
    assert_eq!(retried.failure().map(|f| f.step), Some(ProcessStep::Raws));
    assert!(fx.raw_darks().iter().all(|path| path.is_file()), "both raws stay");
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
    assert!(fx.trash.moved.lock().unwrap().is_empty(), "no raw moved");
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
    let keywords = [("IMAGETYP", "'Master Flat'"), ("NCOMBINE", "2"), ("FILTER", "'Ha      '")];
    for process in [&ha, &oiii] {
        let folder = process.output_folder.clone().unwrap().to_path_buf().unwrap();
        settled_fits(&folder.join("master_flat_ha.fits"), &keywords);
    }
    fx.library().calibration_watch(&fx.host, false).await.unwrap();
    let ha = fx.library().catalog().calibration_process(ha.id).await.unwrap();
    let oiii = fx.library().catalog().calibration_process(oiii.id).await.unwrap();
    assert!(oiii.master_id.is_none(), "the Ha master is not OIII's: {:?}", oiii.steps);
    assert_ne!(ha.master_id, oiii.master_id);
    let moved = fx.trash.moved.lock().unwrap().clone();
    assert!(fx.raws(&apply_support::OIII_FLATS).iter().all(|raw| !moved.contains(raw)));
    assert!(fx.raws(&apply_support::OIII_FLATS).iter().all(|raw| raw.is_file()));
}

/// Review 3, blocker 2: a refused re-Stack leaves the earlier manifest, so
/// a raw changed in between is never trashed by the earlier run.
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
    assert!(!fx.trash.moved.lock().unwrap().contains(&raw));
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
async fn raws_that_differ_from_their_indexed_digest_never_move() {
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
    assert_eq!(process.failure().map(|f| f.step), Some(ProcessStep::Raws), "{:?}", process.steps);
    assert!(fx.raw_darks().iter().all(|path| path.is_file()), "no raw left its path");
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
    assert!(fx.trash.moved.lock().unwrap().is_empty());
}

/// Review 3, blockers 6 and 7: an uncertain move stays pending through a
/// relaunch, a Retry and Keep raw frames; only a per-frame confirmation
/// settles it.
#[tokio::test]
async fn an_uncertain_move_waits_for_its_confirmation() {
    let fx = fixture().await;
    let id = fx.stack().await.id;
    fx.write_master().await;
    fx.trash.lose_next.store(true, Ordering::SeqCst);
    fx.library().calibration_watch(&fx.host, false).await.unwrap();
    let reopened = Library::open(&fx.world.db, None).await.unwrap();
    reopened.calibration_watch(&fx.host, true).await.unwrap();
    let after = reopened.catalog().calibration_process(id).await.unwrap();
    assert_eq!(after.failure().map(|f| f.step), Some(ProcessStep::Raws), "{:?}", after.steps);
    let retried = reopened.calibration_retry(id, &fx.host).await.unwrap();
    assert_eq!(retried.failure().map(|f| f.step), Some(ProcessStep::Raws), "{:?}", retried.steps);
    fx.keep_raws().await;
    let kept = reopened.calibration_retry(id, &fx.host).await.unwrap();
    assert_ne!(kept.raws, Some(RawsOutcome::Kept), "a moved frame is never reported kept");
    assert_eq!(kept.failure().map(|f| f.step), Some(ProcessStep::Raws), "{:?}", kept.steps);
    assert_eq!(fx.trash.moved.lock().unwrap().len(), 1, "nothing else moved");

    let uncertain = kept.raws_journal[0].asset_id;
    reopened.calibration_confirm_trashed(id, uncertain).await.unwrap();
    let done = reopened.calibration_retry(id, &fx.host).await.unwrap();
    assert_eq!(done.status(), ProcessStatus::Done, "{:?}", done.steps);
    assert_eq!(fx.trash.moved.lock().unwrap().len(), 1, "Keep leaves the other raw");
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
    let host = ProcessHost {
        launcher: Arc::clone(&held) as Arc<dyn ViewLauncher>,
        trash: Arc::clone(&fx.host.trash),
    };
    let process = fx.dark_process().await;
    let library = Arc::clone(fx.library());
    let (profile, output) = (fx.profile, NativePath::from_path(&fx.output));
    let stack_host = host.clone();
    let stack = tokio::spawn(async move {
        library.calibration_stack(process.id, profile, output, &stack_host).await
    });
    tokio::task::spawn_blocking(move || entered_rx.recv().unwrap()).await.unwrap();
    fx.library().calibration_watch(&fx.host, true).await.unwrap();
    release_tx.send(()).unwrap();
    assert!(stack.await.unwrap().is_err());
    let after = fx.library().catalog().calibration_process(process.id).await.unwrap();
    assert_eq!(after.status(), ProcessStatus::AwaitingStack, "{:?}", after.steps);
}

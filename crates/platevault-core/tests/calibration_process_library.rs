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
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use platevault_core::calibration_process::ProcessHost;
use platevault_core::custody::trash::OsTrash;
use platevault_core::handoff::{ViewLaunch, ViewLauncher};
use platevault_core::library::Library;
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
    bin: PathBuf,
    moved: Mutex<Vec<PathBuf>>,
}

impl OsTrash for Bin {
    fn support(&self, _: &Path, _: u64) -> TrashSupport {
        TrashSupport::Supported
    }

    fn move_to_trash(&self, entry: &Path) -> Result<(), String> {
        let mut moved = self.moved.lock().unwrap();
        moved.push(entry.to_path_buf());
        fs::rename(entry, self.bin.join(moved.len().to_string())).map_err(|e| e.to_string())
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
    let trash = Arc::new(Bin { bin, moved: Mutex::default() });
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

    /// The application's finished master, written long enough ago to read
    /// settled.
    fn write_master(&self) {
        let path = self.output.join("master_dark_300s.fits");
        let keywords = [("IMAGETYP", "'Master Dark'"), ("NCOMBINE", "20"), ("EXPTIME", "300")];
        support::fits(&path, &keywords).unwrap();
        let file = fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(60)).unwrap();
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
    assert_eq!(launches[0].view, fx.output, "the application runs on the output folder");

    fx.library().calibration_watch(&fx.host, false).await.unwrap();
    assert_eq!(fx.dark_process().await.status(), ProcessStatus::Stacking, "nothing written yet");
    assert!(fx.trash.moved.lock().unwrap().is_empty());

    fx.write_master();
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
    fx.write_master();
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

    fx.write_master();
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
    fx.write_master();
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

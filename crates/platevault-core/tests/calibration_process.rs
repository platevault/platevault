// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The calibration process state machine (spec 068 CAL-FR-01, CAL-FR-07;
//! J36 S2 to S8; astro-plan-1dhpb): step progression, Detect now, Cancel,
//! Retry, relaunch recovery and raw retention until Register, against fake
//! effects that record what was asked of them.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

use platevault_core::calibration_process::{
    advance, cancel, detect, recover, retry, stack, LaunchRefusal, ProcessEffects, ProcessStore,
    StepError, StepFailure,
};
use platevault_core::{
    CalibrationProcess, DetectedMaster, InputKind, LibraryError, NativePath, ProcessReason,
    ProcessStatus, ProcessStep, RawsOutcome, StepState,
};
use uuid::Uuid;

#[derive(Default)]
struct Fake {
    /// The master is in the output folder.
    written: Cell<bool>,
    /// Import finds its storage path taken.
    name_taken: Cell<bool>,
    /// Import's own catalog save fails.
    store_fails: Cell<bool>,
    refuse_launch: Cell<bool>,
    launches: Cell<u32>,
    /// The revision of the process each launch was handed.
    launched_at: RefCell<Vec<u64>>,
    /// Every effect call in order, with whether Register had read Done.
    calls: RefCell<Vec<String>>,
}

#[allow(clippy::unused_async_trait_impl)] // the fakes answer at once
impl ProcessEffects for Fake {
    async fn launch(&self, process: &CalibrationProcess) -> Result<(), LaunchRefusal> {
        self.launched_at.borrow_mut().push(process.revision);
        if self.refuse_launch.get() {
            return Err(LibraryError::SourceUnavailable("Siril not set up".into()).into());
        }
        self.launches.set(self.launches.get() + 1);
        self.calls.borrow_mut().push("launch".into());
        Ok(())
    }
    async fn find_master(
        &self,
        _: &CalibrationProcess,
    ) -> Result<Option<DetectedMaster>, LibraryError> {
        Ok(self.written.get().then(|| DetectedMaster {
            path: NativePath::from_path("/out/masterDark.xisf".as_ref()),
            stack_count: Some(20),
            sha256: None,
            fingerprint: None,
            header_kind: Some(InputKind::Dark),
        }))
    }
    async fn import(&self, _: &mut CalibrationProcess) -> Result<NativePath, StepFailure> {
        self.calls.borrow_mut().push("import".into());
        if self.name_taken.get() {
            return Err(StepError::new(ProcessReason::NameTaken, "taken").into());
        }
        if self.store_fails.get() {
            return Err(StepFailure::Store(LibraryError::PersistenceFailure("busy".into())));
        }
        Ok(NativePath::from_path("/cal/MasterDark_2026-09-20.xisf".as_ref()))
    }
    async fn register(&self, _: &CalibrationProcess) -> Result<Uuid, StepFailure> {
        self.calls.borrow_mut().push("register".into());
        Ok(Uuid::nil())
    }
}

#[derive(Default)]
struct Store {
    saves: Cell<u32>,
}

#[allow(clippy::unused_async_trait_impl)]
impl ProcessStore for Store {
    async fn save(&self, process: &mut CalibrationProcess) -> Result<(), LibraryError> {
        process.revision += 1;
        self.saves.set(self.saves.get() + 1);
        Ok(())
    }
}

const T1: &str = "2026-09-21T10:00:00Z";
const T2: &str = "2026-09-21T11:00:00Z";

fn process() -> CalibrationProcess {
    CalibrationProcess::awaiting_stack(Uuid::new_v4(), InputKind::Dark, T1)
}

fn out() -> NativePath {
    NativePath::from_path("/cal/Stacking/Dark 300 s 20 Sep".as_ref())
}

fn states(process: &CalibrationProcess) -> Vec<StepState> {
    ProcessStep::ALL.into_iter().map(|step| process.steps.get(step).state).collect()
}

#[tokio::test]
async fn a_new_process_awaits_stack_with_every_step_to_do() {
    let p = process();
    assert_eq!(p.status(), ProcessStatus::AwaitingStack);
    assert_eq!(p.current(), Some(ProcessStep::Stack));
    assert_eq!(states(&p), vec![StepState::Todo; 5]);
    assert_eq!(p.open_work(vec![]).expect("open").steps_done, 0);
}

/// Review 11, blocker 2: a store failure inside Import is returned, never
/// recorded as Import failing; the last saved state (Import Running) stands
/// and the next pass repairs it.
#[tokio::test]
async fn a_store_failure_in_import_is_an_error_not_a_failed_step() {
    let (fx, store, mut p) = (Fake::default(), Store::default(), process());
    stack(&mut p, &fx, &store, Uuid::new_v4(), out(), Vec::new(), BTreeMap::new(), T1)
        .await
        .expect("stack");
    fx.written.set(true);
    fx.store_fails.set(true);
    let saves = store.saves.get();
    assert!(detect(&mut p, &fx, &store, false, false, T2).await.is_err(), "the error returns");
    assert!(p.failure().is_none(), "no step reads Failed: {:?}", p.steps);
    assert_eq!(p.steps.import.state, StepState::Running);
    assert_eq!(store.saves.get(), saves + 2, "Detect Done, Import Running; nothing after");
    fx.store_fails.set(false);
    assert!(recover(&mut p), "the next pass takes the abandoned Import");
    advance(&mut p, &fx, &store, false, T2).await.expect("advance");
    assert_eq!(p.status(), ProcessStatus::Done, "{:?}", p.steps);
}

#[tokio::test]
async fn a_refused_launch_starts_nothing() {
    let (fx, store, mut p) = (Fake::default(), Store::default(), process());
    fx.refuse_launch.set(true);
    let before = p.clone();
    assert!(stack(&mut p, &fx, &store, Uuid::new_v4(), out(), Vec::new(), BTreeMap::new(), T1)
        .await
        .is_err());
    let mut back = before.clone();
    back.revision = p.revision;
    assert_eq!(p, back, "J36 S2: the row still reads To stack");
    assert_eq!(store.saves.get(), 2, "the claim, then the process as it was");
}

#[tokio::test]
async fn the_watch_runs_through_a_relaunch_then_registers_and_leaves_the_raws_pending() {
    let (fx, store, mut p) = (Fake::default(), Store::default(), process());
    stack(&mut p, &fx, &store, Uuid::new_v4(), out(), Vec::new(), BTreeMap::new(), T1)
        .await
        .expect("stack");
    assert_eq!(p.status(), ProcessStatus::Stacking);
    assert_eq!(p.steps.detect.state, StepState::Running);

    detect(&mut p, &fx, &store, false, false, T1).await.expect("tick");
    assert_eq!(p.steps.detect.state, StepState::Running, "nothing written: the watch waits");

    assert!(!recover(&mut p), "J36 S3: a relaunch keeps the watch and raises nothing");
    assert_eq!(p.steps.detect.state, StepState::Running);
    assert!(p.failure().is_none());

    fx.written.set(true);
    detect(&mut p, &fx, &store, false, false, T2).await.expect("tick");
    assert_eq!(states(&p), vec![StepState::Done; 5]);
    assert_eq!(p.status(), ProcessStatus::Done);
    assert_eq!(p.raws, Some(RawsOutcome::PendingReview), "the raws stay, pending review");
    assert_eq!(p.detected.as_ref().and_then(|d| d.stack_count), Some(20));
    assert_eq!(
        *fx.calls.borrow(),
        vec!["launch", "import", "register"],
        "the effects never touch a raw: Raws only records the outcome"
    );
    assert!(p.open_work(vec![]).is_none(), "a Done process is not open work");
}

#[tokio::test]
async fn name_taken_fails_import_and_retry_resumes_without_restacking() {
    let (fx, store, mut p) = (Fake::default(), Store::default(), process());
    stack(&mut p, &fx, &store, Uuid::new_v4(), out(), Vec::new(), BTreeMap::new(), T1)
        .await
        .expect("stack");
    fx.written.set(true);
    fx.name_taken.set(true);
    detect(&mut p, &fx, &store, false, false, T1).await.expect("tick");
    assert_eq!(p.status(), ProcessStatus::Failed);
    let failure = p.failure().expect("failure");
    assert_eq!(
        (failure.step, failure.reason),
        (ProcessStep::Import, Some(ProcessReason::NameTaken))
    );
    assert_eq!(p.steps.register.state, StepState::Todo);
    assert_eq!(p.steps.raws.state, StepState::Todo);
    assert!(p.raws.is_none(), "J36 S4: Raws records nothing before Register");

    fx.name_taken.set(false);
    retry(&mut p).expect("retry");
    advance(&mut p, &fx, &store, false, T2).await.expect("advance");
    assert_eq!(p.status(), ProcessStatus::Done);
    assert_eq!(fx.launches.get(), 1, "Retry does not hand the raws to the tool again");
    assert_eq!(p.steps.stack.at.as_deref(), Some(T1), "Stack keeps its first Done time");
}

#[tokio::test]
async fn detect_now_before_output_fails_and_retry_watches_again() {
    let (fx, store, mut p) = (Fake::default(), Store::default(), process());
    stack(&mut p, &fx, &store, Uuid::new_v4(), out(), Vec::new(), BTreeMap::new(), T1)
        .await
        .expect("stack");
    detect(&mut p, &fx, &store, false, true, T1).await.expect("detect now");
    let failure = p.failure().expect("failure");
    assert_eq!(
        (failure.step, failure.reason),
        (ProcessStep::Detect, Some(ProcessReason::ToolOutputNotFound))
    );
    assert_eq!(p.steps.import.state, StepState::Todo);

    retry(&mut p).expect("retry");
    assert_eq!(p.steps.detect.state, StepState::Running);
    fx.written.set(true);
    detect(&mut p, &fx, &store, false, false, T2).await.expect("tick");
    assert_eq!(p.status(), ProcessStatus::Done);
    assert_eq!(fx.launches.get(), 1, "J36 S6: Retry does not re-hand the raws");
    assert_eq!(p.steps.stack.at.as_deref(), Some(T1));
}

#[tokio::test]
async fn cancel_puts_stack_back_to_do_and_moves_nothing() {
    let (fx, store, mut p) = (Fake::default(), Store::default(), process());
    stack(&mut p, &fx, &store, Uuid::new_v4(), out(), Vec::new(), BTreeMap::new(), T1)
        .await
        .expect("stack");
    cancel(&mut p).expect("cancel");
    assert_eq!(p.status(), ProcessStatus::AwaitingStack);
    assert_eq!(p.steps.stack.reason, Some(ProcessReason::Canceled));
    assert_eq!(p.steps.detect.state, StepState::Todo);
    assert!(detect(&mut p, &fx, &store, false, false, T1).await.is_err(), "the watch stopped");
    stack(&mut p, &fx, &store, Uuid::new_v4(), out(), Vec::new(), BTreeMap::new(), T2)
        .await
        .expect("stack again");
    assert_eq!(p.steps.stack.reason, None);
    assert_eq!(fx.launches.get(), 2);
}

#[tokio::test]
async fn keep_raw_frames_registers_and_keeps_the_raws() {
    let (fx, store, mut p) = (Fake::default(), Store::default(), process());
    stack(&mut p, &fx, &store, Uuid::new_v4(), out(), Vec::new(), BTreeMap::new(), T1)
        .await
        .expect("stack");
    fx.written.set(true);
    detect(&mut p, &fx, &store, true, false, T1).await.expect("tick");
    assert_eq!(p.status(), ProcessStatus::Done);
    assert_eq!(p.raws, Some(RawsOutcome::Kept), "J36 S8");
}

#[tokio::test]
async fn a_relaunch_mid_import_resumes_import() {
    let (fx, store, mut p) = (Fake::default(), Store::default(), process());
    stack(&mut p, &fx, &store, Uuid::new_v4(), out(), Vec::new(), BTreeMap::new(), T1)
        .await
        .expect("stack");
    p.steps.detect.state = StepState::Done;
    p.steps.import.state = StepState::Running;
    assert!(recover(&mut p));
    assert_eq!(p.steps.import.state, StepState::Todo);
    advance(&mut p, &fx, &store, false, T2).await.expect("advance");
    assert_eq!(p.status(), ProcessStatus::Done);
}

#[tokio::test]
async fn stack_is_refused_while_stacking_and_once_registered() {
    let (fx, store, mut p) = (Fake::default(), Store::default(), process());
    stack(&mut p, &fx, &store, Uuid::new_v4(), out(), Vec::new(), BTreeMap::new(), T1)
        .await
        .expect("stack");
    assert!(stack(&mut p, &fx, &store, Uuid::new_v4(), out(), Vec::new(), BTreeMap::new(), T1)
        .await
        .is_err());
    fx.written.set(true);
    detect(&mut p, &fx, &store, false, false, T1).await.expect("tick");
    assert!(stack(&mut p, &fx, &store, Uuid::new_v4(), out(), Vec::new(), BTreeMap::new(), T2)
        .await
        .is_err());
    assert_eq!(fx.launches.get(), 1);
}

#[tokio::test]
async fn open_work_counts_steps_and_names_the_failure() {
    let (fx, store, mut p) = (Fake::default(), Store::default(), process());
    stack(&mut p, &fx, &store, Uuid::new_v4(), out(), Vec::new(), BTreeMap::new(), T1)
        .await
        .expect("stack");
    detect(&mut p, &fx, &store, false, true, T1).await.expect("detect now");
    let project = Uuid::new_v4();
    let row = p.open_work(vec![project]).expect("open");
    assert_eq!(row.status, ProcessStatus::Failed);
    assert_eq!(row.steps_done, 1);
    assert_eq!(row.steps_total, 5);
    assert_eq!(row.project_ids, vec![project]);
    assert_eq!(row.failure.map(|f| f.step), Some(ProcessStep::Detect));
}

// ── Review probes (w2r2-review-2038-2, blocker 2) ────────────────────────────

#[tokio::test]
async fn stack_saves_its_claim_before_the_launch() {
    let (fx, store, mut p) = (Fake::default(), Store::default(), process());
    let before = p.revision;
    stack(&mut p, &fx, &store, Uuid::new_v4(), out(), Vec::new(), BTreeMap::new(), T1)
        .await
        .expect("stack");
    assert_eq!(*fx.launched_at.borrow(), vec![before + 1], "the claim is saved first");
    assert_eq!(p.status(), ProcessStatus::Stacking);
}

#[tokio::test]
async fn a_refused_launch_saves_the_process_back_to_awaiting_stack() {
    let (fx, store, mut p) = (Fake::default(), Store::default(), process());
    fx.refuse_launch.set(true);
    stack(&mut p, &fx, &store, Uuid::new_v4(), out(), Vec::new(), BTreeMap::new(), T1)
        .await
        .expect_err("refused");
    assert_eq!(p.status(), ProcessStatus::AwaitingStack);
    assert_eq!(p.steps.stack.state, StepState::Todo);
}

#[tokio::test]
async fn a_stop_after_the_launch_watches_without_launching_again() {
    let (fx, store, mut p) = (Fake::default(), Store::default(), process());
    p.steps.stack.state = StepState::Running;
    p.output_folder = Some(out());
    assert!(recover(&mut p));
    assert_eq!(p.steps.stack.state, StepState::Done);
    assert_eq!(p.steps.detect.state, StepState::Running, "the watch takes over");
    assert_eq!(fx.launches.get(), 0);
    let _ = store;
}

#[tokio::test]
async fn stack_is_refused_while_a_step_is_in_flight() {
    let (fx, store, mut p) = (Fake::default(), Store::default(), process());
    p.steps.stack.state = StepState::Done;
    p.steps.detect.state = StepState::Done;
    p.steps.import.state = StepState::Running;
    stack(&mut p, &fx, &store, Uuid::new_v4(), out(), Vec::new(), BTreeMap::new(), T1)
        .await
        .expect_err("in flight");
    assert_eq!(fx.launches.get(), 0);
}

// ── Review probes (w2r2-review-2038-9, blocker 4) ────────────────────────────

/// A process whose Import or Register failed with its file receipts kept.
fn failed_with_receipts(failed: ProcessStep) -> CalibrationProcess {
    let mut p = process();
    p.output_folder = Some(out());
    p.steps.stack.state = StepState::Done;
    p.steps.detect.state = StepState::Done;
    p.steps.import.state =
        if failed == ProcessStep::Import { StepState::Failed } else { StepState::Done };
    if failed == ProcessStep::Register {
        p.steps.register.state = StepState::Failed;
        p.stored = Some(NativePath::from_path("/cal/Darks/master.xisf".as_ref()));
    }
    p.import_target = Some(NativePath::from_path("/cal/Darks/master.xisf".as_ref()));
    p.import_staging =
        Some(NativePath::from_path("/cal/Darks/.platevault-import-1.partial".as_ref()));
    p
}

#[tokio::test]
async fn stack_keeps_a_failed_import_or_register_journal() {
    for failed in [ProcessStep::Import, ProcessStep::Register] {
        let (fx, store) = (Fake::default(), Store::default());
        let mut p = failed_with_receipts(failed);
        let before = p.clone();
        stack(&mut p, &fx, &store, Uuid::new_v4(), out(), Vec::new(), BTreeMap::new(), T2)
            .await
            .expect_err("receipts outstanding");
        assert_eq!(p.import_target, before.import_target, "{failed:?}: target kept");
        assert_eq!(p.import_staging, before.import_staging, "{failed:?}: stage kept");
        assert_eq!(p.stored, before.stored, "{failed:?}: stored kept");
        assert_eq!(p.revision, before.revision, "{failed:?}: nothing saved");
        assert_eq!(fx.launches.get(), 0);
    }
}

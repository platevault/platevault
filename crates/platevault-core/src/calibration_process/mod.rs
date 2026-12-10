// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The calibration process (spec 068 CAL-FR-01, CAL-FR-07; J36 P-CAL3;
//! astro-plan-1dhpb): Stack hands a raw session to a stacking application
//! with an output folder, Detect watches that folder for the master, Import
//! stores it, Register records it, and Raws moves the raw frames to the OS
//! Trash unless the user keeps them.
//!
//! The transitions here are pure; the file and catalog work arrives through
//! [`ProcessEffects`] and every step outcome is saved through
//! [`ProcessStore`] before the next step starts, so a process resumes at its
//! first step that is not done. Raws never runs before Register reads Done
//! (J36 S5), a Retry never hands the raws to the application again (J36 S6),
//! and a relaunch keeps a running watch running without raising a failure
//! (J36 S3).

use uuid::Uuid;

mod library;
pub use library::ProcessHost;

use crate::{
    CalibrationProcess, DetectedMaster, LibraryError, NativePath, ProcessReason, ProcessStep,
    RawMoveState, RawsOutcome, StepRecord, StepState,
};

/// A step's failure: the reason code and an English diagnostic.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StepError {
    pub reason: ProcessReason,
    pub detail: String,
}

impl StepError {
    #[must_use]
    pub fn new(reason: ProcessReason, detail: impl Into<String>) -> Self {
        Self { reason, detail: detail.into() }
    }
}

/// The file and catalog work of each step.
#[allow(async_fn_in_trait)]
pub trait ProcessEffects {
    /// Hand the raw frames to the stacking application with the output folder.
    ///
    /// # Errors
    /// The refusal, with nothing started.
    async fn launch(&self, process: &CalibrationProcess) -> Result<(), LibraryError>;
    /// The finished master of the process's kind in its output folder, if any.
    ///
    /// # Errors
    /// An unreadable folder.
    async fn find_master(
        &self,
        process: &CalibrationProcess,
    ) -> Result<Option<DetectedMaster>, LibraryError>;
    /// Store the detected master; returns where it is stored, and records
    /// the stored bytes and identity on the process.
    async fn import(&self, process: &mut CalibrationProcess) -> Result<NativePath, StepError>;
    /// Register the stored master; returns the master's id.
    async fn register(&self, process: &CalibrationProcess) -> Result<Uuid, StepError>;
    /// Move the raw frames Stack froze to the OS Trash, journaling each
    /// frame's intent and outcome on the process before and after its move.
    async fn trash_raws(&self, process: &mut CalibrationProcess) -> Result<(), StepError>;
}

/// Durable saves: each call commits the process and bumps its revision.
#[allow(async_fn_in_trait)]
pub trait ProcessStore {
    /// # Errors
    /// `Conflict` for a stale revision; a persistence failure.
    async fn save(&self, process: &mut CalibrationProcess) -> Result<(), LibraryError>;
}

fn done(at: &str) -> StepRecord {
    StepRecord { state: StepState::Done, at: Some(at.to_owned()), reason: None, detail: None }
}

fn failed(error: StepError) -> StepRecord {
    StepRecord {
        state: StepState::Failed,
        at: None,
        reason: Some(error.reason),
        detail: Some(error.detail),
    }
}

fn refuse(why: &str) -> LibraryError {
    LibraryError::InvalidInput(why.to_owned())
}

/// Claim Stack: refused while a launch, a watch or any later step is in
/// flight, or once a master is registered. Stack reads Running (the claim
/// a launch is made under) and the later steps are reset; the frozen raws
/// on the process are kept.
///
/// # Errors
/// `InvalidInput` naming why Stack cannot start.
pub fn begin_stack(
    process: &mut CalibrationProcess,
    profile_id: Uuid,
    output_folder: NativePath,
) -> Result<(), LibraryError> {
    if process.steps.stack.state == StepState::Running {
        return Err(refuse("the process is already launching its application"));
    }
    if process.steps.detect.state == StepState::Running {
        return Err(refuse("the process is already stacking"));
    }
    if [ProcessStep::Import, ProcessStep::Register, ProcessStep::Raws]
        .into_iter()
        .any(|step| process.steps.get(step).state == StepState::Running)
    {
        return Err(refuse("a step of the process is in flight"));
    }
    if process.steps.register.state == StepState::Done {
        return Err(refuse("the process already registered its master"));
    }
    process.profile_id = Some(profile_id);
    process.output_folder = Some(output_folder);
    process.detected = None;
    process.stored = None;
    process.stored_sha256 = None;
    process.stored_fingerprint = None;
    process.import_target = None;
    process.import_staging = None;
    process.import_staged = None;
    process.raws = None;
    process.raws_operation = None;
    process.raws_journal.clear();
    process.steps.stack = StepRecord { state: StepState::Running, ..StepRecord::todo() };
    for step in [ProcessStep::Detect, ProcessStep::Import, ProcessStep::Register, ProcessStep::Raws]
    {
        *process.steps.get_mut(step) = StepRecord::todo();
    }
    Ok(())
}

/// The launch under a saved claim returned: Stack reads Done and Detect
/// starts watching.
fn launched(process: &mut CalibrationProcess, at: Option<String>) {
    process.steps.stack = StepRecord { state: StepState::Done, at, reason: None, detail: None };
    process.steps.detect = StepRecord { state: StepState::Running, ..StepRecord::todo() };
}

/// Cancel a running stack: Stack reads To do with the reason Canceled and
/// the watch stops. No file moves.
///
/// # Errors
/// `InvalidInput` when no watch runs.
pub fn cancel(process: &mut CalibrationProcess) -> Result<(), LibraryError> {
    if process.steps.detect.state != StepState::Running {
        return Err(refuse("the process is not stacking"));
    }
    process.steps.stack =
        StepRecord { reason: Some(ProcessReason::Canceled), ..StepRecord::todo() };
    process.steps.detect = StepRecord::todo();
    Ok(())
}

/// Retry the failed step: Detect watches again, any other step is To do
/// again and runs on [`advance`]. Earlier Done steps keep their times, so
/// Stack is never handed to the application again.
///
/// # Errors
/// `InvalidInput` when no step failed.
pub fn retry(process: &mut CalibrationProcess) -> Result<(), LibraryError> {
    let Some(failure) = process.failure() else {
        return Err(refuse("no step of the process failed"));
    };
    let state =
        if failure.step == ProcessStep::Detect { StepState::Running } else { StepState::Todo };
    *process.steps.get_mut(failure.step) = StepRecord { state, ..StepRecord::todo() };
    Ok(())
}

/// After a relaunch, when no caller owns any step: a running watch stays
/// running and raises nothing; a Stack claim whose launch may have started
/// the application is watched, never launched again; any other step that
/// was in flight is To do again and resumes on [`advance`]. Returns whether
/// anything changed.
pub fn recover(process: &mut CalibrationProcess) -> bool {
    let mut changed = false;
    if process.steps.stack.state == StepState::Running {
        launched(process, None);
        changed = true;
    }
    for step in [ProcessStep::Import, ProcessStep::Register] {
        let record = process.steps.get_mut(step);
        if record.state == StepState::Running {
            *record = StepRecord::todo();
            changed = true;
        }
    }
    if process.steps.raws.state == StepState::Running {
        // A move whose outcome no record holds waits for the user's
        // per-frame confirmation; recovery never settles it.
        process.steps.raws = if unsettled(process) > 0 {
            failed(StepError::new(
                ProcessReason::TrashFailed,
                "a move to the OS Trash stopped before it reported its outcome; confirm \
                 each uncertain frame",
            ))
        } else {
            StepRecord::todo()
        };
        changed = true;
    }
    changed
}

/// Frames whose move to the OS Trash started and was never recorded.
pub(crate) fn unsettled(process: &CalibrationProcess) -> usize {
    process
        .raws_journal
        .iter()
        .filter(|entry| matches!(entry.state, RawMoveState::Intent | RawMoveState::Uncertain))
        .count()
}

/// Look for the master. While the watch runs and nothing is there, Detect
/// keeps running, unless `explicit` (Detect now), which fails it with
/// Tool output not found. A found master reads Done and the process advances.
///
/// # Errors
/// A store failure, or an unreadable output folder.
pub async fn detect<E: ProcessEffects, S: ProcessStore>(
    process: &mut CalibrationProcess,
    effects: &E,
    store: &S,
    keep_raws: bool,
    explicit: bool,
    now: &str,
) -> Result<(), LibraryError> {
    if process.steps.detect.state != StepState::Running {
        return Err(refuse("the process is not stacking"));
    }
    match effects.find_master(process).await? {
        Some(master) => {
            process.detected = Some(master);
            process.steps.detect = done(now);
            store.save(process).await?;
            advance(process, effects, store, keep_raws, now).await
        }
        None if explicit => {
            process.steps.detect = failed(StepError::new(
                ProcessReason::ToolOutputNotFound,
                "the output folder holds no finished master",
            ));
            store.save(process).await
        }
        None => Ok(()),
    }
}

/// Keep raw frames: never once a frame's move is unsettled. The outcome
/// counts the frozen frames an earlier attempt moved: none is Kept, all is
/// Trashed, some is Partial (review 4, blocker 7).
fn kept(process: &mut CalibrationProcess) -> Result<(), StepError> {
    let pending = unsettled(process);
    if pending > 0 {
        return Err(StepError::new(
            ProcessReason::TrashFailed,
            format!(
                "{pending} frame moves to the OS Trash did not report their outcome; confirm \
                 each before the rest are kept"
            ),
        ));
    }
    process.raws = Some(outcome(process));
    Ok(())
}

/// The Raws outcome the journal records for the frozen frames: every one
/// moved is Trashed, none moved or settled elsewhere is Kept, and anything
/// between, a frame settled elsewhere included, is Partial (review 5,
/// blocker 8).
fn outcome(process: &CalibrationProcess) -> RawsOutcome {
    let count = |state: RawMoveState| {
        process
            .raws_frozen
            .iter()
            .filter(|raw| {
                process
                    .raws_journal
                    .iter()
                    .any(|entry| entry.asset_id == raw.asset_id && entry.state == state)
            })
            .count()
    };
    let (moved, elsewhere) = (count(RawMoveState::Moved), count(RawMoveState::Elsewhere));
    if moved > 0 && moved == process.raws_frozen.len() {
        RawsOutcome::Trashed
    } else if moved + elsewhere == 0 {
        RawsOutcome::Kept
    } else {
        RawsOutcome::Partial
    }
}

/// Run Import, Register and Raws in order from the first that is To do,
/// saving each outcome before the next starts. Stops at a failure, and never
/// starts while Detect is not Done.
///
/// # Errors
/// A store failure.
pub async fn advance<E: ProcessEffects, S: ProcessStore>(
    process: &mut CalibrationProcess,
    effects: &E,
    store: &S,
    keep_raws: bool,
    now: &str,
) -> Result<(), LibraryError> {
    if process.steps.detect.state != StepState::Done {
        return Ok(());
    }
    for step in [ProcessStep::Import, ProcessStep::Register, ProcessStep::Raws] {
        if process.steps.get(step).state != StepState::Todo {
            if process.steps.get(step).state == StepState::Done {
                continue;
            }
            return Ok(());
        }
        process.steps.get_mut(step).state = StepState::Running;
        store.save(process).await?;
        let outcome = match step {
            ProcessStep::Import => {
                let stored = effects.import(process).await;
                stored.map(|stored| process.stored = Some(stored))
            }
            ProcessStep::Register => effects.register(process).await.map(|master| {
                process.master_id = Some(master);
            }),
            _ if keep_raws => kept(process),
            _ => {
                let trashed = effects.trash_raws(process).await;
                // A finished Raws journals every frozen frame; with none
                // frozen, nothing was kept.
                trashed.map(|()| {
                    process.raws = Some(if process.raws_frozen.is_empty() {
                        RawsOutcome::Trashed
                    } else {
                        outcome(process)
                    });
                })
            }
        };
        let ok = outcome.is_ok();
        *process.steps.get_mut(step) = match outcome {
            Ok(()) => done(now),
            Err(error) => failed(error),
        };
        store.save(process).await?;
        if !ok {
            return Ok(());
        }
    }
    Ok(())
}

/// Stack: save the claim, hand the raws to the application, then watch. A
/// second Stack loses the claim's revision and launches nothing; a refused
/// launch saves the process back as it was (J36 S2).
///
/// # Errors
/// The claim's `Conflict`, the launch refusal or a store failure.
pub async fn stack<E: ProcessEffects, S: ProcessStore>(
    process: &mut CalibrationProcess,
    effects: &E,
    store: &S,
    profile_id: Uuid,
    output_folder: NativePath,
    raws_frozen: Vec<crate::FrozenRaw>,
    set_evidence: std::collections::BTreeMap<String, String>,
    now: &str,
) -> Result<(), LibraryError> {
    let mut next = process.clone();
    begin_stack(&mut next, profile_id, output_folder)?;
    next.raws_frozen = raws_frozen;
    next.set_evidence = set_evidence;
    store.save(&mut next).await?;
    if let Err(refusal) = effects.launch(&next).await {
        let mut back = process.clone();
        back.revision = next.revision;
        store.save(&mut back).await?;
        *process = back;
        return Err(refusal);
    }
    launched(&mut next, Some(now.to_owned()));
    *process = next;
    store.save(process).await
}

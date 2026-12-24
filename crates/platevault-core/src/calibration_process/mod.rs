// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The calibration process (spec 068 CAL-FR-01, CAL-FR-07; J36 P-CAL3;
//! astro-plan-1dhpb): Stack hands a raw session to a stacking application
//! with an output folder, Detect watches that folder for the master, Import
//! stores it, Register records it, and Raws records what happens to the raw
//! frames: they stay in place, Kept or pending the user's review. Nothing
//! here moves or trashes a raw frame; confirmed retirement is the follow-up
//! bead "1dhpb P2: confirmed raw retirement".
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
    RawsOutcome, StepRecord, StepState,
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

/// Why Import or Register stopped: the step failed on its files or checks,
/// or the catalog store failed. A store failure is never recorded as the
/// step's failure: it returns up the call chain, the last saved state stands,
/// and the next watch pass repairs it (review 11, blocker 2).
#[derive(Debug)]
pub enum StepFailure {
    Step(StepError),
    Store(LibraryError),
}

impl From<StepError> for StepFailure {
    fn from(error: StepError) -> Self {
        Self::Step(error)
    }
}

/// A refused launch: no application started. `leftover` names the attempt
/// folder the attempt made and could not remove; Stack records it on the
/// process as needing attention before it returns (review 12, blocker 5).
#[derive(Debug)]
pub struct LaunchRefusal {
    pub error: LibraryError,
    pub leftover: Option<NativePath>,
}

impl From<LibraryError> for LaunchRefusal {
    fn from(error: LibraryError) -> Self {
        Self { error, leftover: None }
    }
}

/// The file and catalog work of each step.
#[allow(async_fn_in_trait)]
pub trait ProcessEffects {
    /// Hand the raw frames to the stacking application with the output folder.
    ///
    /// # Errors
    /// The refusal, with nothing started, and any attempt folder it left.
    async fn launch(&self, process: &CalibrationProcess) -> Result<(), LaunchRefusal>;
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
    ///
    /// # Errors
    /// The step's failure, or a store failure.
    async fn import(&self, process: &mut CalibrationProcess) -> Result<NativePath, StepFailure>;
    /// Register the stored master; returns the master's id.
    ///
    /// # Errors
    /// The step's failure, or a store failure.
    async fn register(&self, process: &CalibrationProcess) -> Result<Uuid, StepFailure>;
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

/// A step stopped on something the user must resolve: it reads Failed with
/// no reason code and `detail` saying what (review 12, blockers 3 and 5).
fn needs_attention(detail: String) -> StepRecord {
    StepRecord { state: StepState::Failed, at: None, reason: None, detail: Some(detail) }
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
    // A refused launch that could not remove its attempt folder recorded it
    // here; a new Stack would forget it (review 12, blocker 5).
    if process.steps.stack.state == StepState::Failed {
        return Err(refuse("the last Stack left its attempt folder behind; remove it, then retry"));
    }
    // A failed Import or Register still holds file receipts: a journaled
    // target, a partial or staged copy, or an installed master. A new Stack
    // would forget them and strand those files, so it refuses until Retry
    // finishes or the attempt is resolved (review 9, blocker 4).
    if process.import_target.is_some()
        || process.import_staging.is_some()
        || process.import_staged.is_some()
        || process.import_installed.is_some()
        || process.import_linking
        || process.import_copy.is_some()
    {
        return Err(refuse(
            "the last attempt still holds Import files; retry it or resolve it first",
        ));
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
    process.import_installed = None;
    process.import_linking = false;
    process.import_copy = None;
    process.raws = None;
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
        process.steps.raws = StepRecord::todo();
        changed = true;
    }
    changed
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
    // A folder or candidate Detect cannot read, or two masters, is saved as
    // needing attention before the error returns, so Open work shows it on
    // a fresh read (review 12, blocker 3). An empty folder keeps waiting.
    let found = match effects.find_master(process).await {
        Ok(found) => found,
        Err(error) => {
            process.steps.detect = needs_attention(error.to_string());
            store.save(process).await?;
            return Err(error);
        }
    };
    match found {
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
            // The raws stay where they are either way; nothing moves them.
            _ => {
                process.raws =
                    Some(if keep_raws { RawsOutcome::Kept } else { RawsOutcome::PendingReview });
                Ok(())
            }
        };
        let ok = outcome.is_ok();
        *process.steps.get_mut(step) = match outcome {
            Ok(()) => done(now),
            Err(StepFailure::Step(error)) => failed(error),
            // Nothing more is saved: the store's last committed state stands.
            Err(StepFailure::Store(error)) => return Err(error),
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
        if let Some(folder) = refusal.leftover {
            back.output_folder = Some(folder);
            back.steps.stack = needs_attention(refusal.error.to_string());
        }
        store.save(&mut back).await?;
        *process = back;
        return Err(refusal.error);
    }
    launched(&mut next, Some(now.to_owned()));
    *process = next;
    store.save(process).await
}

/// Lets a test act in Register's gap between its last file check and the
/// catalog writer (review 9, blocker 5). Behind the `test-pacing` feature,
/// which only `[dev-dependencies]` edges enable.
#[cfg(feature = "test-pacing")]
pub mod pacing {
    use std::path::Path;
    use std::sync::{Mutex, PoisonError};

    /// Hold `id`'s claim, as an operation in flight does, until the guard
    /// drops (a test makes a relaunch pass meet a busy process).
    #[must_use]
    pub fn hold_claim(id: uuid::Uuid) -> Option<impl Drop> {
        super::library::hold_claim_for_test(id)
    }

    type Hook = Box<dyn Fn(&Path) + Send>;
    static BEFORE_REGISTER_WRITER: Mutex<Option<Hook>> = Mutex::new(None);

    /// Run `hook` with the stored master's path each time Register has
    /// checked it and is about to wait for the catalog writer; `None` clears.
    pub fn set_before_register_writer(hook: Option<Hook>) {
        *BEFORE_REGISTER_WRITER.lock().unwrap_or_else(PoisonError::into_inner) = hook;
    }

    pub(crate) fn before_register_writer(path: &Path) {
        if let Some(hook) = &*BEFORE_REGISTER_WRITER.lock().unwrap_or_else(PoisonError::into_inner)
        {
            hook(path);
        }
    }

    static AFTER_REGISTER_COMMIT: Mutex<Option<Hook>> = Mutex::new(None);

    /// Run `hook` with the stored master's path once Register's catalog
    /// write, COMMIT included, has returned (review 10, blocker 2).
    pub fn set_after_register_commit(hook: Option<Hook>) {
        *AFTER_REGISTER_COMMIT.lock().unwrap_or_else(PoisonError::into_inner) = hook;
    }

    pub(crate) fn after_register_commit(path: &Path) {
        if let Some(hook) = &*AFTER_REGISTER_COMMIT.lock().unwrap_or_else(PoisonError::into_inner) {
            hook(path);
        }
    }

    static REFUSE_READ: Mutex<Vec<(uuid::Uuid, &'static str)>> = Mutex::new(Vec::new());

    static VOLUME_LACKS: Mutex<Vec<(std::path::PathBuf, u8)>> = Mutex::new(Vec::new());

    /// Make every install folder below `root` lack what `level` names: 1 a
    /// no-replace rename, 2 hard links too, so Import installs by a copy
    /// (astro_plan-ih7r5); 0 clears. Keyed by folder, so parallel tests do
    /// not meet each other's volumes.
    pub fn set_volume_lacks(root: &Path, level: u8) {
        let mut held = VOLUME_LACKS.lock().unwrap_or_else(PoisonError::into_inner);
        held.retain(|(at, _)| at != root);
        if level > 0 {
            held.push((root.to_path_buf(), level));
        }
    }

    #[cfg_attr(test, allow(dead_code))] // the unit tests use their own switch
    pub(crate) fn volume_lacks(folder: &Path) -> u8 {
        let held = VOLUME_LACKS.lock().unwrap_or_else(PoisonError::into_inner);
        held.iter().find(|(root, _)| folder.starts_with(root)).map_or(0, |(_, level)| *level)
    }

    static COPY_STOPS: Mutex<Vec<(std::path::PathBuf, &'static str)>> = Mutex::new(Vec::new());
    // The copy install (Linux and macOS) reads the stops and the chmod hook.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    static STOPPED: Mutex<Vec<std::path::PathBuf>> = Mutex::new(Vec::new());

    /// Stop the next copy install below `root` at `point`, once, as a crash
    /// there would: the journal keeps its last commit and Import stays
    /// Running. `"marked"` is before the claim, `"claimed"` after the claim's
    /// commit, `"written"` after the bytes but before the permission bits,
    /// `"filled"` before the receipt (astro_plan-ih7r5).
    pub fn stop_copy_at(root: &Path, point: &'static str) {
        COPY_STOPS.lock().unwrap_or_else(PoisonError::into_inner).push((root.to_path_buf(), point));
    }

    /// Whether the copy installing `target` stops at `point` now.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(crate) fn copy_stop(target: &Path, point: &str) -> bool {
        let mut held = COPY_STOPS.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(at) = held.iter().position(|(root, at)| target.starts_with(root) && *at == point)
        else {
            return false;
        };
        held.remove(at);
        true
    }

    /// Record that a stop fired inside a worker, for its caller to see.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(crate) fn record_stop(target: &Path) {
        STOPPED.lock().unwrap_or_else(PoisonError::into_inner).push(target.to_path_buf());
    }

    /// Whether a stop fired for `target` since the last call.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(crate) fn take_stopped(target: &Path) -> bool {
        let mut held = STOPPED.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(at) = held.iter().position(|stopped| stopped == target) else {
            return false;
        };
        held.remove(at);
        drop(held);
        true
    }

    type SharedHook = std::sync::Arc<dyn Fn(&Path) + Send + Sync>;
    static BEFORE_COPY_CHMOD: Mutex<Option<SharedHook>> = Mutex::new(None);

    /// Run `hook` with the target each time a copy recovery is about to set
    /// the claim's permission bits; `None` clears. The hook runs outside the
    /// lock, so one that blocks never blocks another caller.
    pub fn set_before_copy_chmod(hook: Option<SharedHook>) {
        *BEFORE_COPY_CHMOD.lock().unwrap_or_else(PoisonError::into_inner) = hook;
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(crate) fn before_copy_chmod(target: &Path) {
        let hook = BEFORE_COPY_CHMOD.lock().unwrap_or_else(PoisonError::into_inner).clone();
        if let Some(hook) = hook {
            hook(target);
        }
    }

    /// Fail the next catalog read named `what` (`"import locations"`,
    /// `"naming overrides"` or `"register locations"`) that a step of
    /// process `id` makes, once, as a
    /// store error would (review 12, blocker 1).
    pub fn refuse_next_read(id: uuid::Uuid, what: &'static str) {
        REFUSE_READ.lock().unwrap_or_else(PoisonError::into_inner).push((id, what));
    }

    pub(crate) fn refuse_read(id: uuid::Uuid, what: &str) -> Result<(), crate::LibraryError> {
        let mut held = REFUSE_READ.lock().unwrap_or_else(PoisonError::into_inner);
        let refused = held.iter().position(|entry| *entry == (id, what)).map(|at| held.remove(at));
        drop(held);
        if refused.is_some() {
            return Err(crate::LibraryError::PersistenceFailure(format!(
                "a test refused the {what} read"
            )));
        }
        Ok(())
    }

    type SaveHook = Box<dyn Fn(&crate::CalibrationProcess) -> bool + Send>;
    static REFUSE_SAVE: Mutex<Vec<(uuid::Uuid, SaveHook)>> = Mutex::new(Vec::new());

    /// Fail each library save of process `id` for which `hook` answers true,
    /// as a store error would (review 10, blockers 3 and 4); `None` clears.
    /// Keyed by process, so parallel tests do not meet each other's hooks.
    pub fn set_refuse_save(id: uuid::Uuid, hook: Option<SaveHook>) {
        let mut hooks = REFUSE_SAVE.lock().unwrap_or_else(PoisonError::into_inner);
        hooks.retain(|(held, _)| *held != id);
        if let Some(hook) = hook {
            hooks.push((id, hook));
        }
    }

    pub(crate) fn refuse_save(
        process: &crate::CalibrationProcess,
    ) -> Result<(), crate::LibraryError> {
        let refused = REFUSE_SAVE
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|(id, hook)| *id == process.id && hook(process));
        if refused {
            return Err(crate::LibraryError::PersistenceFailure("a test refused the save".into()));
        }
        Ok(())
    }
}

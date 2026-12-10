// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The calibration process (spec 068 CAL-FR-01, CAL-FR-07; J36 P-CAL3;
//! astro-plan-1dhpb): one durable process per raw calibration session that
//! turns it into a registered master through the steps Stack, Detect,
//! Import, Register and Raws. Every step keeps its state, the time it was
//! last done and its failure reason, so a process resumes at its first step
//! that is not done after a Retry or a relaunch. The transitions live in
//! `platevault_core::calibration_process`; this module is the stored and wire
//! shape only.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{InputKind, NativePath, ObservationFingerprint, Revision};

/// The five steps, in order.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ProcessStep {
    Stack,
    Detect,
    Import,
    Register,
    Raws,
}

impl ProcessStep {
    pub const ALL: [Self; 5] =
        [Self::Stack, Self::Detect, Self::Import, Self::Register, Self::Raws];
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum StepState {
    Todo,
    /// Detect: the watch on the output folder; any other step: work in
    /// flight when the app stopped, resumed on relaunch.
    Running,
    Done,
    Failed,
    Skipped,
}

/// Why a step is To do again or Failed. A code, worded by the client.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ProcessReason {
    /// Stack: the user canceled the stack (J36 S7).
    Canceled,
    /// Detect: Detect now found no master in the output folder (J36 S6).
    ToolOutputNotFound,
    /// Import: the master's storage path holds another file (J36 S4).
    NameTaken,
    /// Import: the copy into storage failed; `detail` names why.
    ImportFailed,
    /// Register: the master could not be registered; `detail` names why.
    RegisterFailed,
    /// Raws: a raw frame could not be moved to the OS Trash.
    TrashFailed,
}

/// One step's state, when it last read Done, and why it is not Done.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct StepRecord {
    pub state: StepState,
    pub at: Option<String>,
    pub reason: Option<ProcessReason>,
    /// An English diagnostic for a failure, never product copy.
    #[serde(default)]
    pub detail: Option<String>,
}

impl StepRecord {
    #[must_use]
    pub const fn todo() -> Self {
        Self { state: StepState::Todo, at: None, reason: None, detail: None }
    }
}

/// The five step records of a process.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ProcessSteps {
    pub stack: StepRecord,
    pub detect: StepRecord,
    pub import: StepRecord,
    pub register: StepRecord,
    pub raws: StepRecord,
}

impl Default for ProcessSteps {
    fn default() -> Self {
        Self {
            stack: StepRecord::todo(),
            detect: StepRecord::todo(),
            import: StepRecord::todo(),
            register: StepRecord::todo(),
            raws: StepRecord::todo(),
        }
    }
}

impl ProcessSteps {
    #[must_use]
    pub const fn get(&self, step: ProcessStep) -> &StepRecord {
        match step {
            ProcessStep::Stack => &self.stack,
            ProcessStep::Detect => &self.detect,
            ProcessStep::Import => &self.import,
            ProcessStep::Register => &self.register,
            ProcessStep::Raws => &self.raws,
        }
    }

    pub const fn get_mut(&mut self, step: ProcessStep) -> &mut StepRecord {
        match step {
            ProcessStep::Stack => &mut self.stack,
            ProcessStep::Detect => &mut self.detect,
            ProcessStep::Import => &mut self.import,
            ProcessStep::Register => &mut self.register,
            ProcessStep::Raws => &mut self.raws,
        }
    }
}

/// The master Detect found in the output folder.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct DetectedMaster {
    /// Absolute path of the master file.
    pub path: NativePath,
    /// NCOMBINE: the number of frames the tool stacked.
    pub stack_count: Option<u32>,
    /// The master's SHA-256 when Detect read it; Import copies only these
    /// bytes.
    #[serde(default)]
    #[cfg_attr(feature = "wire", specta(skip), schemars(skip))]
    pub sha256: Option<String>,
    /// The output file's identity when Detect read it; Register re-reads the
    /// application's output against it and records it as the source.
    #[serde(default)]
    #[cfg_attr(feature = "wire", specta(skip), schemars(skip))]
    pub fingerprint: Option<ObservationFingerprint>,
}

/// One raw frame Stack handed over, with the bytes it had then: Raws moves
/// only these frames, and only while they still hold these bytes. Process
/// evidence only, never the master's provenance (D-W93).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrozenRaw {
    pub asset_id: Uuid,
    /// The registered location root the frame lies below, absolute.
    pub root: NativePath,
    pub relative_path: NativePath,
    pub fingerprint: ObservationFingerprint,
    pub sha256: String,
}

/// Where one raw frame's move to the OS Trash stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RawMoveState {
    /// The move was about to start; a stop leaves its outcome unknown.
    Intent,
    /// The move's outcome is unknown and the frame is gone from its path;
    /// the user's Retry confirms it is in the OS Trash.
    Uncertain,
    /// Moved and recorded in the catalog.
    Moved,
    /// The user reported the frame is neither at its path nor in the OS
    /// Trash: it is settled, never moved by this process and not kept.
    Elsewhere,
}

/// One raw frame whose move to the OS Trash did not report its outcome,
/// with what the user needs to answer for it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct PendingFrame {
    pub asset_id: Uuid,
    /// Absolute path the frame had at Stack.
    pub path: NativePath,
    /// The path still holds the bytes Stack handed over.
    pub present: bool,
    /// Something else is at the path.
    pub replaced: bool,
}

/// The user's answer for one frame whose move did not report its outcome
/// (review 4, blocker 6).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum FrameReconcile {
    /// The frame is still at its path with the bytes Stack froze; the app
    /// verifies that before it settles the frame as not moved.
    StillPresent,
    /// The frame is in the OS Trash.
    Trashed,
    /// The frame is neither at its path nor in the OS Trash.
    NotTrashed,
}

/// One frame's entry in the Raws journal.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawMove {
    pub asset_id: Uuid,
    pub state: RawMoveState,
}

/// What the Raws step did with the raw frames.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum RawsOutcome {
    /// Moved to the OS Trash after Register read Done.
    Trashed,
    /// Left in place: Keep raw calibration frames was on (J36 S8).
    Kept,
    /// Some frames moved to the OS Trash before Keep raw calibration frames
    /// was turned on; the rest were left in place.
    Partial,
}

/// One raw calibration session's process.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct CalibrationProcess {
    pub id: Uuid,
    pub revision: Revision,
    pub session_id: Uuid,
    pub kind: InputKind,
    /// The stacking application Stack handed the raws to.
    pub profile_id: Option<Uuid>,
    /// The absolute folder the application writes the master into.
    pub output_folder: Option<NativePath>,
    pub detected: Option<DetectedMaster>,
    /// Where Import stored the master, absolute.
    pub stored: Option<NativePath>,
    pub master_id: Option<Uuid>,
    pub raws: Option<RawsOutcome>,
    pub steps: ProcessSteps,
    /// The stored master's SHA-256 and identity as Import installed it;
    /// Register and Raws re-read the file against them. This and the raw
    /// evidence below are stored, never sent over IPC.
    #[serde(default)]
    #[cfg_attr(feature = "wire", specta(skip), schemars(skip))]
    pub stored_sha256: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "wire", specta(skip), schemars(skip))]
    pub stored_fingerprint: Option<ObservationFingerprint>,
    /// The raw frames Stack handed over, frozen at Stack.
    #[serde(default)]
    #[cfg_attr(feature = "wire", specta(skip), schemars(skip))]
    pub raws_frozen: Vec<FrozenRaw>,
    /// The storage operation every Raws move of this attempt records under.
    #[serde(default)]
    #[cfg_attr(feature = "wire", specta(skip), schemars(skip))]
    pub raws_operation: Option<Uuid>,
    #[serde(default)]
    #[cfg_attr(feature = "wire", specta(skip), schemars(skip))]
    pub raws_journal: Vec<RawMove>,
    /// The set's catalog evidence Stack froze (canonical field name to
    /// value): Detect takes only a master that records every one of them.
    #[serde(default)]
    #[cfg_attr(feature = "wire", specta(skip), schemars(skip))]
    pub set_evidence: std::collections::BTreeMap<String, String>,
    /// Where this attempt's Import installs the master, journaled before the
    /// file is written, so a resumed Import recognizes its own file.
    #[serde(default)]
    #[cfg_attr(feature = "wire", specta(skip), schemars(skip))]
    pub import_target: Option<NativePath>,
    /// The process-owned staging file Import writes the master into before
    /// its no-replace install at `import_target`, and that file's identity
    /// and digest, journaled before the install (review 5, blocker 3). A
    /// resumed Import touches the target or the staging file only while it
    /// is this object.
    #[serde(default)]
    #[cfg_attr(feature = "wire", specta(skip), schemars(skip))]
    pub import_staging: Option<NativePath>,
    #[serde(default)]
    #[cfg_attr(feature = "wire", specta(skip), schemars(skip))]
    pub import_staged: Option<ObservationFingerprint>,
    pub created_at: String,
    pub updated_at: String,
}

/// A process as the list and Home's Open work read it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ProcessStatus {
    /// Stack is the current step: waiting for the user.
    AwaitingStack,
    /// Detect is watching the output folder.
    Stacking,
    /// Import or Register is the current step.
    Importing,
    /// Raws is the current step.
    TrashingRaws,
    Failed,
    Done,
}

/// A step that failed and why.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ProcessFailure {
    pub step: ProcessStep,
    pub reason: Option<ProcessReason>,
}

/// One running, waiting or failed process for Home's Open work (PRJ-FR-17
/// §3), with the Projects whose sessions are pinned to its raw session.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct OpenCalibrationProcess {
    pub process_id: Uuid,
    pub session_id: Uuid,
    pub kind: InputKind,
    pub status: ProcessStatus,
    /// The first step that is neither Done nor Skipped.
    pub current: Option<ProcessStep>,
    pub failure: Option<ProcessFailure>,
    /// Steps Done or Skipped, of 5.
    pub steps_done: u8,
    pub steps_total: u8,
    pub project_ids: Vec<Uuid>,
}

impl CalibrationProcess {
    /// A raw session's process, awaiting Stack.
    #[must_use]
    pub fn awaiting_stack(session_id: Uuid, kind: InputKind, now: &str) -> Self {
        Self {
            id: Uuid::new_v4(),
            revision: 1,
            session_id,
            kind,
            profile_id: None,
            output_folder: None,
            detected: None,
            stored: None,
            master_id: None,
            raws: None,
            steps: ProcessSteps::default(),
            stored_sha256: None,
            stored_fingerprint: None,
            raws_frozen: Vec::new(),
            raws_operation: None,
            raws_journal: Vec::new(),
            set_evidence: std::collections::BTreeMap::new(),
            import_target: None,
            import_staging: None,
            import_staged: None,
            created_at: now.to_owned(),
            updated_at: now.to_owned(),
        }
    }

    /// The first step that is neither Done nor Skipped; `None` once finished.
    #[must_use]
    pub fn current(&self) -> Option<ProcessStep> {
        ProcessStep::ALL.into_iter().find(|step| {
            !matches!(self.steps.get(*step).state, StepState::Done | StepState::Skipped)
        })
    }

    #[must_use]
    pub fn failure(&self) -> Option<ProcessFailure> {
        ProcessStep::ALL
            .into_iter()
            .find(|step| self.steps.get(*step).state == StepState::Failed)
            .map(|step| ProcessFailure { step, reason: self.steps.get(step).reason })
    }

    #[must_use]
    pub fn status(&self) -> ProcessStatus {
        if self.failure().is_some() {
            return ProcessStatus::Failed;
        }
        match self.current() {
            None => ProcessStatus::Done,
            Some(ProcessStep::Stack) => ProcessStatus::AwaitingStack,
            Some(ProcessStep::Detect) => ProcessStatus::Stacking,
            Some(ProcessStep::Raws) => ProcessStatus::TrashingRaws,
            Some(ProcessStep::Import | ProcessStep::Register) => ProcessStatus::Importing,
        }
    }

    /// Steps Done or Skipped.
    #[must_use]
    pub fn steps_done(&self) -> u8 {
        let done = ProcessStep::ALL
            .into_iter()
            .filter(|step| {
                matches!(self.steps.get(*step).state, StepState::Done | StepState::Skipped)
            })
            .count();
        u8::try_from(done).unwrap_or(u8::MAX)
    }

    /// The Open-work row; `None` once the process is Done.
    #[must_use]
    pub fn open_work(&self, project_ids: Vec<Uuid>) -> Option<OpenCalibrationProcess> {
        let status = self.status();
        (status != ProcessStatus::Done).then(|| OpenCalibrationProcess {
            process_id: self.id,
            session_id: self.session_id,
            kind: self.kind,
            status,
            current: self.current(),
            failure: self.failure(),
            steps_done: self.steps_done(),
            steps_total: 5,
            project_ids,
        })
    }
}

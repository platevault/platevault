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

use crate::{FileIdentity, InputKind, NativePath, ObservationFingerprint, Revision};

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

/// The master Detect found in the output folder, as stored. The digest and
/// identity never leave storage: IPC sends [`DetectedMasterView`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectedMaster {
    /// Absolute path of the master file.
    pub path: NativePath,
    /// NCOMBINE: the number of frames the tool stacked: evidence the user
    /// reviews, never proof of which raws went in.
    pub stack_count: Option<u32>,
    /// The master's SHA-256 when Detect read it; Import copies only these
    /// bytes.
    #[serde(default)]
    pub sha256: Option<String>,
    /// The output file's identity when Detect read it; Register re-reads the
    /// application's output against it and records it as the source.
    #[serde(default)]
    pub fingerprint: Option<ObservationFingerprint>,
    /// The kind the master's IMAGETYP names, read when Detect read it; never
    /// the file name. `None` when IMAGETYP is absent or names no
    /// calibration kind (astro_plan-pq6ad, finding 2).
    #[serde(default)]
    pub header_kind: Option<InputKind>,
}

// IPC sends this as `DetectedMaster` ([`DetectedMaster`] without its digest
// and identity).
/// The master Detect found in the output folder.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename = "DetectedMaster", rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct DetectedMasterView {
    /// Absolute path of the master file.
    pub path: NativePath,
    /// NCOMBINE: the number of frames the tool stacked.
    pub stack_count: Option<u32>,
}

/// One raw frame Stack handed over, with the bytes it had then. Process
/// evidence only, never the master's provenance (D-W93). Only a confirmed
/// Trash raws moves one (astro_plan-pq6ad), after re-verifying it against
/// these bytes.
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

/// What the Raws step did with the raw frames. `Kept` and `PendingReview`
/// leave every raw frame in place; `Trashed` and `Partial` follow a
/// confirmed Trash raws.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum RawsOutcome {
    /// Left in place: Keep raw calibration frames was on (J36 S8).
    Kept,
    /// Left in place, pending the user's review: the detection evidence
    /// (stack count, kind, criteria) is shown, and nothing moves them.
    PendingReview,
    /// Every raw frame Stack handed over went to the OS Trash, after the
    /// user confirmed (CAL-FR-27; astro_plan-pq6ad).
    Trashed,
    /// A confirmed Trash moved some raw frames and left the rest in place or
    /// unproven; a later Trash raws retries the rest.
    Partial,
}

/// How far one raw frame's move to the OS Trash got, journaled per frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RawMoveState {
    /// Saved before the move starts. Found on a read, the process ended
    /// before the outcome was recorded, so where the frame is is unproven.
    Intent,
    /// The OS Trash took it.
    Moved,
    /// Left in place: a check failed or the OS refused.
    Stayed,
    /// The move ran and the result is unproven (see `reason`).
    Uncertain,
}

/// One raw frame's journaled move to the OS Trash. Storage only.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawMove {
    pub asset_id: Uuid,
    pub state: RawMoveState,
    #[serde(default)]
    pub reason: Option<crate::ItemReason>,
}

/// A raw frame a confirmed Trash did not move, and why.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct RawsTrashRemaining {
    pub asset_id: Uuid,
    pub path: NativePath,
    pub reason: crate::ItemReason,
}

/// How a confirmed Trash of a process's raw frames ended.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct RawsTrashReport {
    pub process_id: Uuid,
    /// The process's revision after the Trash.
    pub revision: Revision,
    /// `Trashed` when none remains, else `Partial`.
    pub outcome: RawsOutcome,
    /// Frames the OS Trash holds now, over every attempt.
    pub moved: u32,
    pub remaining: Vec<RawsTrashRemaining>,
}

/// Why a process's raw frames cannot go to the OS Trash as they stand
/// (CAL-FR-27; astro_plan-pq6ad). A code, worded by the client.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum RetirementBlock {
    /// Raws has not run: no master is registered for the set.
    NotRegistered,
    /// Stack froze no raw frames, so none is known to be in the master.
    NoHandedRaws,
    /// The master's IMAGETYP does not name the set's kind; a file name is
    /// never evidence.
    KindNotInHeader,
    /// The master records no stack count (NCOMBINE or STACKCNT).
    CountUnknown,
    /// The master's stack count differs from the raw frames handed over.
    CountDiffers,
    /// A matching value the set and its master both leave unrecorded:
    /// unknown, never a match.
    ValueUnknown,
}

/// One reason the raws cannot go to the OS Trash as they stand.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct RetirementBlocker {
    pub block: RetirementBlock,
    /// The value, for `ValueUnknown`.
    pub field: Option<crate::EvidenceField>,
    /// Whether the user's explicit confirmation clears it. `false` means
    /// confirmation cannot clear it, not that nothing can. The two
    /// pre-registration blockers clear on different conditions:
    /// `NoHandedRaws` clears once Stack has frozen at least one raw frame;
    /// `NotRegistered` clears only when the process has a registered master
    /// (Register Done) and its Raws step is Done. Raws runs only after
    /// Register is done (CAL-FR-27, `specs/068-calibration-inputs/spec.md:106`;
    /// the steps are CAL-FR-26, `spec.md:105`), so a read between Register
    /// finishing and Raws finishing still reports `NotRegistered`.
    /// Only on an already registered process is there no re-Stack, since a
    /// registered process refuses a new Stack and its raw frames stay where
    /// they are. One registered before Detect recorded `headerKind` reads
    /// `KindNotInHeader` the same way; the kind is never taken from the
    /// file name.
    pub confirmable: bool,
}

/// Whether a process's raw frames may go to the OS Trash: the frames Stack
/// handed over, the master's stack count, and what stands in the way.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct RawsRetirement {
    pub process_id: Uuid,
    pub revision: Revision,
    /// The raw frames Stack handed over.
    pub handed: u32,
    pub stack_count: Option<u32>,
    /// Empty when nothing stands in the way.
    pub blockers: Vec<RetirementBlocker>,
}

/// The journal of an Import installed by a copy (astro_plan-ih7r5).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportCopy {
    /// The final permission bits (`st_mode & 0o7777`), read through the
    /// proven stage handle when the copy is marked.
    pub mode: u32,
    /// The claim file's identity, read through the handle that created it
    /// and saved in the transaction that created it, before any byte is
    /// written. `None` until then.
    pub claimed: Option<FileIdentity>,
}

/// One raw calibration session's process, as stored. IPC sends
/// [`CalibrationProcessView`], so the journal fields below never leave
/// storage.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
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
    /// Register re-reads the file against them.
    #[serde(default)]
    pub stored_sha256: Option<String>,
    #[serde(default)]
    pub stored_fingerprint: Option<ObservationFingerprint>,
    /// The raw frames Stack handed over, frozen at Stack.
    #[serde(default)]
    pub raws_frozen: Vec<FrozenRaw>,
    /// The set's catalog evidence Stack froze (canonical field name to
    /// value): Detect takes only a master that records every one of them.
    #[serde(default)]
    pub set_evidence: std::collections::BTreeMap<String, String>,
    /// Where this attempt's Import installs the master, journaled before the
    /// file is written, so a resumed Import recognizes its own file.
    #[serde(default)]
    pub import_target: Option<NativePath>,
    /// The process-owned staging file Import writes the master into before
    /// its no-replace install at `import_target`. Its name is journaled
    /// before the file is created (review 8, blocker 4); its identity and
    /// digest (`import_staged`) are journaled once it is copied and synced,
    /// before the install. A resumed Import touches the target or the staging
    /// file only while it is this object; a file at a journaled name with no
    /// journaled identity is refused, never copied over or beside. Once a
    /// staging name is journaled, `import_target` is fixed: a resumed Import
    /// never resolves the naming template again (review 8, blocker 3).
    #[serde(default)]
    pub import_staging: Option<NativePath>,
    #[serde(default)]
    pub import_staged: Option<ObservationFingerprint>,
    /// The object the install put at `import_target`, journaled in the
    /// transaction that ran the rename: the staged identity, which the rename
    /// keeps. A resumed Import takes that object as its own, never another
    /// one with the same bytes.
    #[serde(default)]
    pub import_installed: Option<ObservationFingerprint>,
    /// Set, and saved, before Import publishes the stage by a hard link on a
    /// volume without a no-replace rename (astro_plan-z7hm8). A resumed
    /// Import decides from this mark, never from the names it finds: a
    /// linked attempt is recovered only with file IDs that tell a reused
    /// number apart and both names intact, else it needs review (review
    /// 2113-3).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub import_linking: bool,
    /// Set, and saved, before Import installs the stage by a copy, on a
    /// volume with neither a no-replace rename nor hard links
    /// (astro_plan-ih7r5). A resumed Import decides from this, and from the
    /// claim it journals, never from the names it finds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub import_copy: Option<ImportCopy>,
    /// Each raw frame's move to the OS Trash, saved before the move starts
    /// (astro_plan-pq6ad). Empty until a confirmed Trash raws.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub raws_journal: Vec<RawMove>,
    pub created_at: String,
    pub updated_at: String,
}

// IPC sends this as `CalibrationProcess`: the stored process without its
// journal (staging path, digests, identities, frozen raws and set evidence;
// review 6).
/// One raw calibration session's process.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename = "CalibrationProcess", rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct CalibrationProcessView {
    pub id: Uuid,
    pub revision: Revision,
    pub session_id: Uuid,
    pub kind: InputKind,
    /// The stacking application Stack handed the raws to.
    pub profile_id: Option<Uuid>,
    /// The absolute folder the application writes the master into.
    pub output_folder: Option<NativePath>,
    pub detected: Option<DetectedMasterView>,
    /// Where Import stored the master, absolute.
    pub stored: Option<NativePath>,
    pub master_id: Option<Uuid>,
    pub raws: Option<RawsOutcome>,
    pub steps: ProcessSteps,
    pub created_at: String,
    pub updated_at: String,
}

impl From<&CalibrationProcess> for CalibrationProcessView {
    fn from(process: &CalibrationProcess) -> Self {
        Self {
            id: process.id,
            revision: process.revision,
            session_id: process.session_id,
            kind: process.kind,
            profile_id: process.profile_id,
            output_folder: process.output_folder.clone(),
            detected: process.detected.as_ref().map(|detected| DetectedMasterView {
                path: detected.path.clone(),
                stack_count: detected.stack_count,
            }),
            stored: process.stored.clone(),
            master_id: process.master_id,
            raws: process.raws,
            steps: process.steps.clone(),
            created_at: process.created_at.clone(),
            updated_at: process.updated_at.clone(),
        }
    }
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
    /// Raws is the current step: the outcome for the raws is being recorded.
    RecordingRaws,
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
            set_evidence: std::collections::BTreeMap::new(),
            import_target: None,
            import_staging: None,
            import_staged: None,
            import_installed: None,
            import_linking: false,
            import_copy: None,
            raws_journal: Vec::new(),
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
            Some(ProcessStep::Raws) => ProcessStatus::RecordingRaws,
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

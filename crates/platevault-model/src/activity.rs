//! One status vocabulary for Activity across operation kinds (astro-plan-4l7du).
//!
//! A source maps into it only when the source records the fact. Nothing here
//! invents an item result: scans record their unreadable scopes, Project
//! operations record no outcome once settled, so a settled Project operation
//! has no unified status.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    ArchiveRefused, NativePath, ProjectOperation, ProjectOperationKind, ProjectOperationState,
    ReasonCode, RunState, ScanOperation, ScanProgress, ScanState,
};

/// What one recorded scan issue is. The catalog stores it beside the issue
/// where the issue is written, so the mapper never guesses from position or text.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanIssueKind {
    /// A file or folder inside the scope that could not be read.
    Item,
    /// Why the operation stopped or was limited: a cancel or failure reason, a
    /// lost root, an unverified identity. Not an item.
    Note,
    /// The note a restart writes on a scan it found still running.
    Interrupted,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum OperationStatus {
    Running,
    Paused,
    Succeeded,
    Partial,
    Failed,
    Canceled,
    Interrupted,
}

impl OperationStatus {
    /// Whether the operation has settled.
    #[must_use]
    pub const fn is_terminal(self) -> bool {
        !matches!(self, Self::Running | Self::Paused)
    }
}

/// The status of a scan, total over its state and whether a restart
/// interrupted it. Restart recovery settles a scan as Partial, so only a Partial
/// scan can read as Interrupted.
#[must_use]
pub const fn scan_status(state: ScanState, interrupted: bool) -> OperationStatus {
    match (state, interrupted) {
        (ScanState::Running, _) => OperationStatus::Running,
        (ScanState::Completed, _) => OperationStatus::Succeeded,
        (ScanState::Partial, true) => OperationStatus::Interrupted,
        (ScanState::Partial, false) => OperationStatus::Partial,
        (ScanState::Failed, _) => OperationStatus::Failed,
        (ScanState::Canceled, _) => OperationStatus::Canceled,
    }
}

// What an operation records about one item it touched.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ActivityItemOutcomeKind {
    Succeeded,
    Failed,
    Skipped,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ActivityItemOutcome {
    // Display text only; never parse it back into a path.
    pub item: String,
    // The lossless path, relative to the scan location's root.
    pub path: NativePath,
    // The location the path belongs to, as a retry needs both.
    pub location_id: Uuid,
    pub outcome: ActivityItemOutcomeKind,
    pub reason: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ActivityKind {
    Scan,
    ProjectApply,
    ProjectCopyToOutput,
    ProjectCleanUp,
    ProjectTrash,
    ProjectArchive,
    MeasurementRun,
    Import,
    Transfer,
    /// A master adoption.
    Adoption,
    /// An operation the app refused before any effect.
    Refusal,
    /// A save that did not commit.
    FailedSave,
    /// A confirmed metadata correction that regrouped sessions (LIB-FR-12).
    Regroup,
    /// The kept-View links of one Closed or Archived Project that an archive
    /// repointed to its verified copies (STO-FR-06).
    ViewRepoint,
    /// A settings save that committed a changed value.
    SettingsEdit,
    /// A record the user made: a Project created, a Target or rig confirmed
    /// for sessions (FR-130). It has no before and after value.
    Created,
    /// The library-wide duplicate scan after an index or an Import (LIB-AC-43).
    DuplicateScan,
}

impl From<ProjectOperationKind> for ActivityKind {
    fn from(kind: ProjectOperationKind) -> Self {
        match kind {
            ProjectOperationKind::Apply => Self::ProjectApply,
            ProjectOperationKind::CopyToOutput => Self::ProjectCopyToOutput,
            ProjectOperationKind::CleanUp => Self::ProjectCleanUp,
            ProjectOperationKind::Trash => Self::ProjectTrash,
            ProjectOperationKind::Archive => Self::ProjectArchive,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ActivityOperation {
    pub id: Uuid,
    pub kind: ActivityKind,
    pub status: OperationStatus,
    pub started_at: String,
    // Set exactly when the status is terminal.
    pub settled_at: Option<String>,
    // Only outcomes the source recorded; empty when it records none.
    pub item_outcomes: Vec<ActivityItemOutcome>,
    // Counters the source recorded; `None` when it records none.
    pub progress: Option<ScanProgress>,
    // Operation-level reasons the source recorded, oldest first. Never items.
    pub reasons: Vec<String>,
    // The action a refusal or failed save belongs to; `None` for operations.
    pub action: Option<String>,
    // What a refusal or failed save affected; `None` for operations.
    pub subject: Option<ActivitySubject>,
    // How to try a refusal or failed save again; `None` when it has no retry.
    pub retry: Option<ActivityRetry>,
    // Where a regroup moved frames from and to; `None` for every other kind.
    pub lineage: Option<ActivityLineage>,
    // The value a settings edit replaced and the one it committed; `None` for
    // every other row.
    pub change: Option<ActivityChange>,
    // Who performed an Activity store row (FR-133); `None` for operations,
    // whose source tables record no actor.
    pub actor: Option<ActivityActor>,
    // What a settled duplicate scan found; `None` for every other row.
    #[serde(default)]
    pub duplicates: Option<DuplicateScanOutcome>,
}

/// The sessions a confirmed regroup replaced, the sessions that stand in for
/// them, and the frames whose capture key or framing moved them (LIB-FR-12).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ActivityLineage {
    pub predecessors: Vec<Uuid>,
    pub successors: Vec<Uuid>,
    pub moved_assets: Vec<Uuid>,
    /// The moved frames grouped by the session they left and the one they joined.
    #[serde(default)]
    pub moves: Vec<ActivityMove>,
}

/// Frames that one regroup moved from one session to another.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ActivityMove {
    pub from: Uuid,
    pub to: Uuid,
    pub assets: Vec<Uuid>,
}

/// Who performed a recorded action: the user, or the app on its own.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ActivityActor {
    User,
    System,
}

impl ActivityActor {
    /// The value `activity_records.actor` stores.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::System => "system",
        }
    }
}

/// A committed settings edit's value before and after, each as JSON text.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ActivityChange {
    pub before: String,
    pub after: String,
}

/// What a duplicate scan found over registered library locations (LIB-AC-43):
/// the extra copies of contents held more than once, and their size.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct DuplicateScanOutcome {
    pub copies: u64,
    pub bytes: u64,
}

/// What started a duplicate scan.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DuplicateScanTrigger {
    Index,
    Import,
}

/// Where a duplicate scan stands, as the catalog records it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DuplicateScanState {
    Running,
    Completed,
    /// Some candidate could not be read, so its digest stays unknown.
    Partial,
    Failed,
    Interrupted,
}

/// Where an Import or transfer stands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CountedState {
    Running,
    Interrupted,
    Settled,
}

/// How many items of an Import or transfer landed, could not be verified, did
/// not land, or landed but whose source then failed to leave or may not have
/// left. Each item counts in exactly one.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct LandCounts {
    pub landed: u64,
    /// A copy whose source was kept because the copy or the source failed its
    /// verification: not proven landed, not proven lost.
    pub unverified: u64,
    pub not_landed: u64,
    /// A Move whose copy verified but whose source the OS Trash refused or a
    /// check kept in place: the copy landed, the source step failed.
    pub source_failed: u64,
    /// A Move whose copy verified but whose source removal has no proven
    /// outcome: the copy landed, the source step is unknown.
    pub source_uncertain: u64,
    /// An archive that keeps originals whose copy verified but whose catalog
    /// record stayed on the original: the archive did not take the file.
    pub archive_blocked: u64,
    /// An archive that keeps originals whose record moved to the copy but a
    /// kept-View link could not be repaired to read it.
    pub links_unrepaired: u64,
    /// An archive that keeps originals whose record moved to the copy but
    /// which then stopped at the copy or the archive folder, not a link.
    pub archive_unfinished: u64,
}

/// Why an archive stopped short of a file: its reason code and what it
/// refused the file at. `refused` is `None` for a move recorded before the
/// subject was.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ArchiveStop {
    pub code: ReasonCode,
    pub refused: Option<ArchiveRefused>,
}

/// The identity a refusal or failed save affected.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ActivitySubject {
    /// What the identity names, such as `project` or `target`.
    pub kind: String,
    pub id: Option<Uuid>,
    /// Display text only.
    pub label: String,
}

/// The command that repeats a refused or failed action, with its arguments as
/// the JSON text the caller sent.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ActivityRetry {
    pub command: String,
    pub payload: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ActivityRecordKind {
    Refusal,
    FailedSave,
}

/// A refusal or failed save to record. `operation` names what was attempted.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ActivityRecordInput {
    pub kind: ActivityRecordKind,
    pub operation: String,
    pub subject: ActivitySubject,
    pub reason: String,
    pub retry: Option<ActivityRetry>,
}

impl ActivityOperation {
    /// A scan row. `kinds[i]` is what `scan.issues[i]` is; an issue without a
    /// kind is read as a note, so a missing kind never invents a failed item.
    #[must_use]
    pub fn from_scan(scan: &ScanOperation, kinds: &[ScanIssueKind]) -> Self {
        let kind_of = |index: usize| kinds.get(index).copied().unwrap_or(ScanIssueKind::Note);
        let interrupted =
            (0..scan.issues.len()).any(|index| kind_of(index) == ScanIssueKind::Interrupted);
        let mut item_outcomes = Vec::new();
        let mut reasons = Vec::new();
        for (index, issue) in scan.issues.iter().enumerate() {
            match kind_of(index) {
                // A scan records its failures, not a result per readable file.
                ScanIssueKind::Item => item_outcomes.push(ActivityItemOutcome {
                    item: issue.relative_path.display(),
                    path: issue.relative_path.clone(),
                    location_id: scan.location_id,
                    outcome: ActivityItemOutcomeKind::Failed,
                    reason: Some(issue.reason.clone()),
                }),
                ScanIssueKind::Note | ScanIssueKind::Interrupted => {
                    reasons.push(issue.reason.clone());
                }
            }
        }
        Self {
            id: scan.id,
            kind: ActivityKind::Scan,
            status: scan_status(scan.state, interrupted),
            started_at: scan.started_at.clone(),
            settled_at: scan.finished_at.clone(),
            item_outcomes,
            progress: Some(scan.progress.clone()),
            reasons,
            action: None,
            subject: None,
            retry: None,
            lineage: None,
            change: None,
            actor: None,
            duplicates: None,
        }
    }

    /// A measurement run, from the fields the run records. A Completed run
    /// with failed or unavailable frames is Partial, so a clean Succeeded
    /// never hides a frame that was not measured.
    #[must_use]
    pub fn from_measurement_run(
        id: Uuid,
        state: RunState,
        failed: u64,
        unavailable: u64,
        started_at: String,
        finished_at: Option<String>,
    ) -> Self {
        let status = match state {
            RunState::Running => OperationStatus::Running,
            RunState::Completed if failed + unavailable > 0 => OperationStatus::Partial,
            RunState::Completed => OperationStatus::Succeeded,
            RunState::Canceled => OperationStatus::Canceled,
            RunState::Interrupted => OperationStatus::Interrupted,
            RunState::Failed => OperationStatus::Failed,
        };
        let reasons = if status == OperationStatus::Partial {
            vec![format!("{failed} failed, {unavailable} unavailable")]
        } else {
            Vec::new()
        };
        Self::settled_row(
            id,
            ActivityKind::MeasurementRun,
            status,
            started_at,
            finished_at,
            reasons,
        )
    }

    /// An Import or transfer, from its state and how its items ended (see
    /// [`LandCounts`]). Only a settled operation is
    /// judged by its items; the counts leave out items that never reached a
    /// transfer. `archive_reasons` are why an archive stopped short of a
    /// file, whatever its copy reached, each named once.
    #[must_use]
    pub fn from_counted(
        id: Uuid,
        kind: ActivityKind,
        state: CountedState,
        counts: LandCounts,
        archive_reasons: &[ArchiveStop],
        started_at: String,
        finished_at: Option<String>,
    ) -> Self {
        let LandCounts {
            landed,
            unverified,
            not_landed,
            source_failed,
            source_uncertain,
            archive_blocked,
            links_unrepaired,
            archive_unfinished,
        } = counts;
        let source_step = source_failed + source_uncertain + links_unrepaired + archive_unfinished;
        let failed = not_landed + archive_blocked;
        let status = match state {
            CountedState::Running => OperationStatus::Running,
            CountedState::Interrupted => OperationStatus::Interrupted,
            CountedState::Settled if unverified + failed + source_step == 0 => {
                OperationStatus::Succeeded
            }
            CountedState::Settled if landed + unverified + source_step == 0 => {
                OperationStatus::Failed
            }
            CountedState::Settled => OperationStatus::Partial,
        };
        let total = landed + unverified + failed + source_step;
        let mut reasons = Vec::new();
        if state == CountedState::Settled {
            if not_landed > 0 {
                reasons.push(format!("{not_landed} of {total} items did not land"));
            }
            if source_failed > 0 {
                reasons.push(format!(
                    "{source_failed} of {total} items were copied and verified, but their \
                     source could not be moved to the Trash"
                ));
            }
            if source_uncertain > 0 {
                reasons.push(format!(
                    "{source_uncertain} of {total} items were copied and verified, but whether \
                     their source was moved to the Trash is unknown"
                ));
            }
            if unverified > 0 {
                reasons.push(format!("{unverified} of {total} items could not be verified"));
            }
            if archive_blocked > 0 {
                reasons.push(format!(
                    "{archive_blocked} of {total} items were copied and verified, but the \
                     archive did not take them: their record stays on the original"
                ));
            }
            if links_unrepaired > 0 {
                reasons.push(format!(
                    "{links_unrepaired} of {total} items were archived, but a kept View \
                     link to them could not be repaired"
                ));
            }
            if archive_unfinished > 0 {
                reasons.push(format!(
                    "{archive_unfinished} of {total} items were moved to the archive copy, but \
                     the archive stopped before it finished with them"
                ));
            }
            if status != OperationStatus::Succeeded {
                reasons.extend(archive_reasons.iter().map(|stop| archive_reason(*stop)));
            }
        }
        Self::settled_row(id, kind, status, started_at, finished_at, reasons)
    }

    /// A master adoption, from its state and the error a failed one recorded.
    #[must_use]
    pub fn from_adoption(
        id: Uuid,
        state: &str,
        error: Option<String>,
        started_at: String,
        finished_at: Option<String>,
    ) -> Self {
        let status = match state {
            "completed" => OperationStatus::Succeeded,
            "failed" => OperationStatus::Failed,
            "interrupted" => OperationStatus::Interrupted,
            _ => OperationStatus::Running,
        };
        let reasons = error.filter(|_| status == OperationStatus::Failed).into_iter().collect();
        Self::settled_row(id, ActivityKind::Adoption, status, started_at, finished_at, reasons)
    }

    /// The kept-View links of one Project one archive repointed (STO-FR-06):
    /// `links` names each, and the row runs while the archive still moves
    /// files, so a later link joins it.
    #[must_use]
    pub fn from_view_repoint(
        id: Uuid,
        project: ActivitySubject,
        links: Vec<ActivityItemOutcome>,
        running: bool,
        started_at: String,
        settled_at: String,
    ) -> Self {
        let status = if running { OperationStatus::Running } else { OperationStatus::Succeeded };
        Self {
            item_outcomes: links,
            subject: Some(project),
            ..Self::settled_row(
                id,
                ActivityKind::ViewRepoint,
                status,
                started_at,
                Some(settled_at),
                Vec::new(),
            )
        }
    }

    /// A duplicate scan: its counters while it runs, what it found once settled.
    #[must_use]
    pub fn from_duplicate_scan(
        id: Uuid,
        state: DuplicateScanState,
        candidates: u64,
        verified: u64,
        found: Option<DuplicateScanOutcome>,
        started_at: String,
        settled_at: Option<String>,
    ) -> Self {
        let status = match state {
            DuplicateScanState::Running => OperationStatus::Running,
            DuplicateScanState::Completed => OperationStatus::Succeeded,
            DuplicateScanState::Partial => OperationStatus::Partial,
            DuplicateScanState::Failed => OperationStatus::Failed,
            DuplicateScanState::Interrupted => OperationStatus::Interrupted,
        };
        let mut row = Self::settled_row(
            id,
            ActivityKind::DuplicateScan,
            status,
            started_at,
            settled_at,
            Vec::new(),
        );
        row.progress = Some(ScanProgress {
            duplicate_candidates: candidates,
            duplicates_verified: verified,
            ..ScanProgress::default()
        });
        row.duplicates = found.filter(|_| status.is_terminal());
        row
    }

    /// A refusal or failed save: it ended where it began, Failed.
    #[must_use]
    pub fn from_record(
        id: Uuid,
        input: &ActivityRecordInput,
        actor: ActivityActor,
        recorded_at: String,
    ) -> Self {
        Self {
            id,
            kind: match input.kind {
                ActivityRecordKind::Refusal => ActivityKind::Refusal,
                ActivityRecordKind::FailedSave => ActivityKind::FailedSave,
            },
            status: OperationStatus::Failed,
            started_at: recorded_at.clone(),
            settled_at: Some(recorded_at),
            item_outcomes: Vec::new(),
            progress: None,
            reasons: vec![input.reason.clone()],
            action: Some(input.operation.clone()),
            subject: Some(input.subject.clone()),
            retry: input.retry.clone(),
            lineage: None,
            change: None,
            actor: Some(actor),
            duplicates: None,
        }
    }

    /// A user decision that made a record, recorded in its own transaction: it
    /// ended where it began, Succeeded.
    #[must_use]
    pub fn from_created(
        id: Uuid,
        action: String,
        subject: ActivitySubject,
        actor: ActivityActor,
        recorded_at: String,
    ) -> Self {
        Self {
            action: Some(action),
            subject: Some(subject),
            actor: Some(actor),
            ..Self::settled_row(
                id,
                ActivityKind::Created,
                OperationStatus::Succeeded,
                recorded_at.clone(),
                Some(recorded_at),
                Vec::new(),
            )
        }
    }

    /// A confirmed regroup: recorded when it committed, so it settled where it
    /// began.
    #[must_use]
    pub fn from_regroup(id: Uuid, lineage: ActivityLineage, recorded_at: String) -> Self {
        Self {
            lineage: Some(lineage),
            ..Self::settled_row(
                id,
                ActivityKind::Regroup,
                OperationStatus::Succeeded,
                recorded_at.clone(),
                Some(recorded_at),
                Vec::new(),
            )
        }
    }

    /// A committed settings edit: it ended where it began, Succeeded.
    #[must_use]
    pub fn from_settings_edit(
        id: Uuid,
        action: String,
        subject: ActivitySubject,
        change: ActivityChange,
        actor: ActivityActor,
        recorded_at: String,
    ) -> Self {
        Self {
            id,
            kind: ActivityKind::SettingsEdit,
            status: OperationStatus::Succeeded,
            started_at: recorded_at.clone(),
            settled_at: Some(recorded_at),
            item_outcomes: Vec::new(),
            progress: None,
            reasons: Vec::new(),
            action: Some(action),
            subject: Some(subject),
            retry: None,
            lineage: None,
            change: Some(change),
            actor: Some(actor),
            duplicates: None,
        }
    }

    // A row with no items, counters, subject or retry; `settled_at` is kept only
    // when the status is terminal.
    fn settled_row(
        id: Uuid,
        kind: ActivityKind,
        status: OperationStatus,
        started_at: String,
        finished_at: Option<String>,
        reasons: Vec<String>,
    ) -> Self {
        Self {
            id,
            kind,
            status,
            started_at,
            settled_at: finished_at.filter(|_| status.is_terminal()),
            item_outcomes: Vec::new(),
            progress: None,
            reasons,
            action: None,
            subject: None,
            retry: None,
            lineage: None,
            change: None,
            actor: None,
            duplicates: None,
        }
    }

    /// A Project operation that holds its Project. `None` once settled: the
    /// record keeps no outcome, so no status is claimed.
    #[must_use]
    pub fn from_project(operation: &ProjectOperation) -> Option<Self> {
        (operation.state == ProjectOperationState::Active).then(|| Self {
            id: operation.id,
            kind: operation.kind.into(),
            status: OperationStatus::Running,
            started_at: operation.reserved_at.clone(),
            settled_at: None,
            item_outcomes: Vec::new(),
            progress: None,
            reasons: Vec::new(),
            action: None,
            subject: None,
            retry: None,
            lineage: None,
            change: None,
            actor: None,
            duplicates: None,
        })
    }
}

// Why an archive stopped short of a file, worded once per reason code and
// what it refused the file at, so a changed View link never reads as a
// changed archive folder.
fn archive_reason(stop: ArchiveStop) -> String {
    use ArchiveRefused::{ArchiveFolder, File, UnverifiedCopy, ViewLink};
    let ArchiveStop { code, refused } = stop;
    let why = match (code, refused) {
        (ReasonCode::DestinationChanged, Some(ArchiveFolder)) => "it changed or is not connected",
        (ReasonCode::DestinationChanged, Some(File)) => {
            "its archive copy changed after it was verified"
        }
        (ReasonCode::DestinationChanged, Some(UnverifiedCopy)) => "it changed while it was written",
        (ReasonCode::DestinationChanged, Some(ViewLink)) => "it changed outside PlateVault",
        (ReasonCode::DestinationChanged, None) => {
            "the archive folder, an archive copy or a kept View link changed"
        }
        (ReasonCode::DestinationMismatch | ReasonCode::KeptCopyUnproven, _) => {
            "the archive copy no longer matches the original"
        }
        (ReasonCode::DestinationOccupied, _) => "another entry already holds the archive name",
        (ReasonCode::WriteFailed, Some(ViewLink)) => "a write to the link failed",
        (ReasonCode::WriteFailed, Some(File | UnverifiedCopy)) => "a write to the archive failed",
        // A root offline or not checkable fails a check, not a write.
        (ReasonCode::WriteFailed, Some(ArchiveFolder)) => {
            "it is not connected or could not be written"
        }
        (ReasonCode::WriteFailed, None) => "a write to the archive or a link failed",
        (ReasonCode::SourceUnavailable, Some(ViewLink)) => "its folder or target is not on record",
        (ReasonCode::SourceDrift, _) => "the original changed since its review",
        (ReasonCode::SourceUnavailable, _) => "the original could not be read",
        (ReasonCode::Interrupted, _) => "an interruption left the step unproven",
        (ReasonCode::CameraMismatch, _) => "its calibration set is held for another camera",
        (
            ReasonCode::TrashUnsupported
            | ReasonCode::TrashFailed
            | ReasonCode::Protected
            | ReasonCode::PinnedByCalibration
            | ReasonCode::InProjectView
            | ReasonCode::PutBackFailed
            | ReasonCode::Stopped,
            _,
        ) => "the file could not be moved",
    };
    match refused {
        Some(File) => format!("The archive stopped at a file: {why}"),
        Some(UnverifiedCopy) => {
            format!("The archive stopped at an archive copy before it verified: {why}")
        }
        Some(ViewLink) => format!("The archive stopped at a kept View link: {why}"),
        Some(ArchiveFolder) => format!("The archive stopped at the archive folder: {why}"),
        None => format!("The archive stopped because {why}"),
    }
}

#[cfg(test)]
mod tests;

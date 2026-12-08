//! One status vocabulary for Activity across operation kinds (astro-plan-4l7du).
//!
//! A source maps into it only when the source records the fact. Nothing here
//! invents an item result: scans record their unreadable scopes, Project
//! operations record no outcome once settled, so a settled Project operation
//! has no unified status.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    NativePath, ProjectOperation, ProjectOperationKind, ProjectOperationState, ScanOperation,
    ScanProgress, ScanState,
};

/// Reason a restart records on a scan it found still running. The catalog
/// writes it and the mapper reads it, so both name one string.
pub const INTERRUPTED_SCOPE_NOTE: &str =
    "interrupted before completion; rescan before absence reconciliation";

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

impl From<ScanState> for OperationStatus {
    fn from(state: ScanState) -> Self {
        match state {
            ScanState::Running => Self::Running,
            ScanState::Completed => Self::Succeeded,
            ScanState::Partial => Self::Partial,
            ScanState::Failed => Self::Failed,
            ScanState::Canceled => Self::Canceled,
        }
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
}

impl From<&ScanOperation> for ActivityOperation {
    fn from(scan: &ScanOperation) -> Self {
        Self {
            id: scan.id,
            kind: ActivityKind::Scan,
            status: scan.state.into(),
            started_at: scan.started_at.clone(),
            settled_at: scan.finished_at.clone(),
            // A scan records its failures, not a result per readable file.
            // Cancellation and restart recovery also leave a note on the scan
            // scope; that note is not a failed item.
            item_outcomes: scan
                .issues
                .iter()
                .enumerate()
                .filter(|(index, issue)| !is_scope_note(scan, *index, issue.reason.as_str()))
                .map(|(_, issue)| ActivityItemOutcome {
                    item: issue.relative_path.display(),
                    path: issue.relative_path.clone(),
                    location_id: scan.location_id,
                    outcome: ActivityItemOutcomeKind::Failed,
                    reason: Some(issue.reason.clone()),
                })
                .collect(),
            progress: Some(scan.progress.clone()),
        }
    }
}

// The catalog appends the cancellation note last, so earlier issues are real
// failures. Recovery's note has a fixed reason.
fn is_scope_note(scan: &ScanOperation, index: usize, reason: &str) -> bool {
    match scan.state {
        ScanState::Canceled => index + 1 == scan.issues.len(),
        ScanState::Partial => reason == INTERRUPTED_SCOPE_NOTE,
        _ => false,
    }
}

impl ActivityOperation {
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
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_states_map_to_distinct_statuses() {
        let all = [
            (ScanState::Running, OperationStatus::Running),
            (ScanState::Completed, OperationStatus::Succeeded),
            (ScanState::Partial, OperationStatus::Partial),
            (ScanState::Failed, OperationStatus::Failed),
            (ScanState::Canceled, OperationStatus::Canceled),
        ];
        for (state, status) in all {
            assert_eq!(OperationStatus::from(state), status);
            assert_eq!(status.is_terminal(), state != ScanState::Running);
        }
    }

    #[test]
    fn wire_names_round_trip() {
        let json = serde_json::to_string(&OperationStatus::Interrupted).unwrap();
        assert_eq!(json, "\"interrupted\"");
        let back: OperationStatus = serde_json::from_str(&json).unwrap();
        assert_eq!(back, OperationStatus::Interrupted);
        let item = ActivityItemOutcome {
            item: "a".into(),
            path: NativePath::from_path(std::path::Path::new("a")),
            location_id: Uuid::nil(),
            outcome: ActivityItemOutcomeKind::Skipped,
            reason: None,
        };
        let back: ActivityItemOutcome =
            serde_json::from_str(&serde_json::to_string(&item).unwrap()).unwrap();
        assert_eq!(back, item);
    }

    #[test]
    fn settled_project_operation_claims_no_status() {
        let mut op = ProjectOperation {
            id: Uuid::nil(),
            project_id: Uuid::nil(),
            kind: ProjectOperationKind::Trash,
            state: ProjectOperationState::Active,
            reserved_at: "t0".into(),
            settled_at: None,
        };
        let running = ActivityOperation::from_project(&op).unwrap();
        assert_eq!(running.status, OperationStatus::Running);
        assert_eq!(running.kind, ActivityKind::ProjectTrash);
        assert_eq!(running.item_outcomes.len(), 0);
        op.state = ProjectOperationState::Settled;
        op.settled_at = Some("t1".into());
        assert!(ActivityOperation::from_project(&op).is_none());
    }

    fn issue(path: &str, reason: &str) -> crate::ScanIssue {
        crate::ScanIssue {
            relative_path: NativePath::from_path(std::path::Path::new(path)),
            reason: reason.into(),
            availability: crate::Availability::Unreadable,
        }
    }

    fn scan(state: ScanState, issues: Vec<crate::ScanIssue>) -> ScanOperation {
        ScanOperation {
            id: Uuid::from_u128(1),
            revision: crate::Revision::default(),
            location_id: Uuid::from_u128(7),
            state,
            progress: ScanProgress {
                discovered: 9,
                metadata_read: 5,
                unreadable: 2,
                ..ScanProgress::default()
            },
            issues,
            complete_scopes: Vec::new(),
            incomplete_scopes: Vec::new(),
            started_at: "t0".into(),
            finished_at: (state != ScanState::Running).then(|| "t1".into()),
        }
    }

    #[test]
    fn partial_scan_keeps_failures_identity_and_progress_through_a_full_row() {
        let op = scan(ScanState::Partial, vec![issue("a/b", "denied"), issue("c", "gone")]);
        let row = ActivityOperation::from(&op);
        assert_eq!(row.status, OperationStatus::Partial);
        assert_eq!(row.settled_at.as_deref(), Some("t1"));
        assert_eq!(row.progress, Some(op.progress));
        let got: Vec<_> = row
            .item_outcomes
            .iter()
            .map(|o| (o.path.clone(), o.location_id, o.outcome, o.reason.clone().unwrap()))
            .collect();
        let want = vec![
            (
                issue("a/b", "").relative_path,
                Uuid::from_u128(7),
                ActivityItemOutcomeKind::Failed,
                "denied".to_string(),
            ),
            (
                issue("c", "").relative_path,
                Uuid::from_u128(7),
                ActivityItemOutcomeKind::Failed,
                "gone".to_string(),
            ),
        ];
        assert_eq!(got, want);
        let back: ActivityOperation =
            serde_json::from_str(&serde_json::to_string(&row).unwrap()).unwrap();
        assert_eq!(back, row);
    }

    #[test]
    fn cancellation_note_is_not_a_failure_but_earlier_failures_stay() {
        let op =
            scan(ScanState::Canceled, vec![issue("a", "denied"), issue("", "canceled by user")]);
        let row = ActivityOperation::from(&op);
        assert_eq!(row.status, OperationStatus::Canceled);
        assert_eq!(row.item_outcomes.len(), 1);
        assert_eq!(row.item_outcomes[0].reason.as_deref(), Some("denied"));
        let bare = ActivityOperation::from(&scan(
            ScanState::Canceled,
            vec![issue("", "canceled by user")],
        ));
        assert_eq!(bare.item_outcomes.len(), 0);
    }

    #[test]
    fn recovery_note_is_not_a_failure_but_real_failures_stay() {
        let op =
            scan(ScanState::Partial, vec![issue("a", "denied"), issue("", INTERRUPTED_SCOPE_NOTE)]);
        let row = ActivityOperation::from(&op);
        assert_eq!(row.status, OperationStatus::Partial);
        assert_eq!(row.item_outcomes.len(), 1);
        assert_eq!(row.item_outcomes[0].reason.as_deref(), Some("denied"));
    }

    #[test]
    fn failed_scan_reason_stays_a_failure() {
        let row = ActivityOperation::from(&scan(ScanState::Failed, vec![issue("", "volume gone")]));
        assert_eq!(row.status, OperationStatus::Failed);
        assert_eq!(row.item_outcomes.len(), 1);
    }

    #[test]
    fn paused_and_interrupted_are_the_only_open_or_terminal_edges() {
        assert!(!OperationStatus::Paused.is_terminal());
        assert!(OperationStatus::Interrupted.is_terminal());
        assert!(!OperationStatus::Running.is_terminal());
    }

    #[test]
    fn project_row_has_no_progress_and_no_outcomes() {
        let op = ProjectOperation {
            id: Uuid::nil(),
            project_id: Uuid::nil(),
            kind: ProjectOperationKind::Apply,
            state: ProjectOperationState::Active,
            reserved_at: "t0".into(),
            settled_at: None,
        };
        let row = ActivityOperation::from_project(&op).unwrap();
        assert_eq!(row.progress, None);
        let back: ActivityOperation =
            serde_json::from_str(&serde_json::to_string(&row).unwrap()).unwrap();
        assert_eq!(back, row);
    }
}

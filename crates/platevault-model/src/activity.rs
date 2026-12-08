//! One status vocabulary for Activity across operation kinds (astro-plan-4l7du).
//!
//! A source maps into it only when the source records the fact. Nothing here
//! invents an item result: scans record their unreadable scopes, Project
//! operations record no outcome once settled, so a settled Project operation
//! has no unified status.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    ProjectOperation, ProjectOperationKind, ProjectOperationState, ScanOperation, ScanState,
};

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
    // The item as the source names it (a scan's scope path).
    pub item: String,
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
            item_outcomes: scan
                .issues
                .iter()
                .map(|issue| ActivityItemOutcome {
                    item: issue.relative_path.display(),
                    outcome: ActivityItemOutcomeKind::Failed,
                    reason: Some(issue.reason.clone()),
                })
                .collect(),
        }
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
}

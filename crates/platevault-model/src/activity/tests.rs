// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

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
        interrupted_scope: None,
        started_at: "t0".into(),
        finished_at: (state != ScanState::Running).then(|| "t1".into()),
    }
}

// The scan outcome matrix (astro-plan-4l7du). Each row is one way a scan
// settles, with the issues its source records, and the Activity row it
// must read as. I = item failure, N = operation note, X = restart note.
use ScanIssueKind::{Interrupted as X, Item as I, Note as N};

const ROOT_LOST: &str = "location root became unavailable during the scan";

fn check(
    state: ScanState,
    issues: &[(&str, &str, ScanIssueKind)],
    status: OperationStatus,
    items: &[(&str, &str)],
    reasons: &[&str],
) {
    let op = scan(state, issues.iter().map(|(path, reason, _)| issue(path, reason)).collect());
    let kinds: Vec<_> = issues.iter().map(|(_, _, kind)| *kind).collect();
    let row = ActivityOperation::from_scan(&op, &kinds);
    assert_eq!(row.status, status, "status");
    assert_eq!(row.settled_at.is_some(), status.is_terminal(), "settled exactly when terminal");
    assert_eq!(row.progress.as_ref(), Some(&op.progress), "recorded progress");
    let got: Vec<_> = row
        .item_outcomes
        .iter()
        .map(|o| {
            assert_eq!(o.location_id, op.location_id, "item keeps its location");
            assert_eq!(o.outcome, ActivityItemOutcomeKind::Failed, "scans record failures only");
            assert_eq!(o.item, o.path.display(), "display text follows the path");
            (o.path.clone(), o.reason.clone())
        })
        .collect();
    let want: Vec<_> = items
        .iter()
        .map(|(path, reason)| (issue(path, "").relative_path, Some((*reason).to_string())))
        .collect();
    assert_eq!(got, want, "item rows");
    assert_eq!(row.reasons, reasons.to_vec(), "operation reasons");
}

#[test]
fn r01_running_clean() {
    check(ScanState::Running, &[], OperationStatus::Running, &[], &[]);
}

#[test]
fn r02_running_with_a_failed_item_and_an_offline_note() {
    check(
        ScanState::Running,
        &[("a", "denied", I), ("", "offline", N)],
        OperationStatus::Running,
        &[("a", "denied")],
        &["offline"],
    );
}

#[test]
fn r03_completed_clean() {
    check(ScanState::Completed, &[], OperationStatus::Succeeded, &[], &[]);
}

#[test]
fn r04_partial_with_failed_items() {
    check(
        ScanState::Partial,
        &[("a/b", "denied", I), ("c", "gone", I)],
        OperationStatus::Partial,
        &[("a/b", "denied"), ("c", "gone")],
        &[],
    );
}

#[test]
fn r05_partial_unverified_identity_with_a_failed_item() {
    check(
        ScanState::Partial,
        &[("a", "denied", I), ("", "identity changed", N)],
        OperationStatus::Partial,
        &[("a", "denied")],
        &["identity changed"],
    );
}

#[test]
fn r06_recovered_without_failures_reads_interrupted() {
    check(
        ScanState::Partial,
        &[("", "restarted", X)],
        OperationStatus::Interrupted,
        &[],
        &["restarted"],
    );
}

#[test]
fn r07_recovered_after_a_failure_reads_interrupted_and_keeps_it() {
    check(
        ScanState::Partial,
        &[("a", "denied", I), ("", "restarted", X)],
        OperationStatus::Interrupted,
        &[("a", "denied")],
        &["restarted"],
    );
}

#[test]
fn r08_canceled_by_the_walker_clean() {
    check(ScanState::Canceled, &[], OperationStatus::Canceled, &[], &[]);
}

#[test]
fn r09_canceled_by_the_walker_keeps_its_last_failure() {
    check(
        ScanState::Canceled,
        &[("a", "denied", I)],
        OperationStatus::Canceled,
        &[("a", "denied")],
        &[],
    );
}

#[test]
fn r10_canceled_by_abort_keeps_the_reason_not_an_item() {
    check(
        ScanState::Canceled,
        &[("", "canceled by user", N)],
        OperationStatus::Canceled,
        &[],
        &["canceled by user"],
    );
}

#[test]
fn r11_canceled_by_abort_after_a_failure() {
    check(
        ScanState::Canceled,
        &[("a", "denied", I), ("", "canceled by user", N)],
        OperationStatus::Canceled,
        &[("a", "denied")],
        &["canceled by user"],
    );
}

#[test]
fn r12_failed_by_abort_invents_no_item() {
    check(
        ScanState::Failed,
        &[("", "volume gone", N)],
        OperationStatus::Failed,
        &[],
        &["volume gone"],
    );
}

#[test]
fn r13_failed_by_abort_after_a_failure() {
    check(
        ScanState::Failed,
        &[("a", "denied", I), ("", "volume gone", N)],
        OperationStatus::Failed,
        &[("a", "denied")],
        &["volume gone"],
    );
}

#[test]
fn r14_failed_by_a_lost_root_after_a_failure() {
    check(
        ScanState::Failed,
        &[("a", "denied", I), ("", ROOT_LOST, N)],
        OperationStatus::Failed,
        &[("a", "denied")],
        &[ROOT_LOST],
    );
}

#[test]
fn r15_a_restart_note_outside_partial_keeps_the_state() {
    check(ScanState::Failed, &[("", "restarted", X)], OperationStatus::Failed, &[], &["restarted"]);
}

#[test]
fn r16_an_issue_without_a_kind_is_never_an_item() {
    let op = scan(ScanState::Partial, vec![issue("a", "denied")]);
    let row = ActivityOperation::from_scan(&op, &[]);
    assert_eq!(row.item_outcomes.len(), 0);
    assert_eq!(row.reasons, vec!["denied".to_string()]);
}

#[test]
fn scan_status_is_total_and_only_partial_reads_interrupted() {
    let states = [
        ScanState::Running,
        ScanState::Completed,
        ScanState::Partial,
        ScanState::Failed,
        ScanState::Canceled,
    ];
    for state in states {
        for interrupted in [false, true] {
            let got = scan_status(state, interrupted);
            assert_eq!(got.is_terminal(), state != ScanState::Running);
            assert_eq!(
                got == OperationStatus::Interrupted,
                state == ScanState::Partial && interrupted
            );
        }
    }
    assert_ne!(OperationStatus::Paused, scan_status(ScanState::Running, false));
}

#[test]
fn a_full_scan_row_round_trips() {
    let op = scan(ScanState::Partial, vec![issue("a/b", "denied"), issue("", "restarted")]);
    let row = ActivityOperation::from_scan(&op, &[I, X]);
    let json = serde_json::to_value(&row).unwrap();
    assert_eq!(json["status"], "interrupted");
    assert_eq!(json["reasons"], serde_json::json!(["restarted"]));
    assert_eq!(json["itemOutcomes"][0]["locationId"], Uuid::from_u128(7).to_string());
    let back: ActivityOperation = serde_json::from_value(json).unwrap();
    assert_eq!(back, row);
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

// D-W174: a Keep archive file whose link could not be repaired is a
// partial archive, and one the archive refused fails; both name why.
#[test]
fn an_archive_shortfall_is_never_a_success() {
    let row = |counts: LandCounts| {
        ActivityOperation::from_counted(
            Uuid::nil(),
            ActivityKind::Transfer,
            CountedState::Settled,
            counts,
            &[ArchiveStop { code: ReasonCode::WriteFailed, refused: None }],
            "t0".into(),
            Some("t1".into()),
        )
    };
    let unrepaired = row(LandCounts { landed: 1, links_unrepaired: 1, ..LandCounts::default() });
    assert_eq!(unrepaired.status, OperationStatus::Partial);
    assert_eq!(
        unrepaired.reasons,
        [
            "1 of 2 items were archived, but a kept View link to them could not be repaired",
            "The archive stopped because a write to the archive or a link failed",
        ]
    );
    let blocked = row(LandCounts { archive_blocked: 2, ..LandCounts::default() });
    assert_eq!(blocked.status, OperationStatus::Failed);
    let copied = row(LandCounts { landed: 2, ..LandCounts::default() });
    assert_eq!(copied.status, OperationStatus::Succeeded);
    assert!(copied.reasons.is_empty(), "no shortfall, no archive reason");
}

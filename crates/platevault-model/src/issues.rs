// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Issues on the rows they affect (spec 063 FR-032, 064 LIB-FR-17/22, 065
//! PRJ-FR-17, D-W92, D-W144, D-W150, D-W158). There is no Issues hub: each
//! issue names the row it is on (its [`IssueOwner`]) and the page its one
//! action opens ([`IssuePage`]), and the status bar counts the issues not
//! dismissed by severity and by page.
//!
//! A dismissal hides one issue until it changes (D-W158): it records the
//! issue's [`Issue::fingerprint`], which is its kind, its subject, its count
//! and its bytes. Any change to one of them is a different fingerprint, so
//! the issue counts again. A location's offline, unreadable or identity-conflict issue, and an
//! import's interrupted one, have the same fingerprint each time, so the
//! catalog forgets the dismissal in the write that ends the issue
//! ([`Issue::fingerprint_prefix`]): going offline again, or an import
//! interrupted again, brings it back. Dismissing leaves the state behind
//! the issue as it was. A Project's own waiting work (`View (previous)/` to
//! review) is never dismissable: the issue is how the user finds it.

use std::collections::BTreeSet;
use std::fmt;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{Availability, ImportState};

/// What an issue is about; the client words it by kind.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum IssueKind {
    /// Sessions with no confirmed Target (a Library count).
    NeedsTarget,
    /// Confirmed sessions no Project holds (a Library count).
    NotInProject,
    /// Sessions in the Needs calibration queue (a Library count).
    NeedsCalibration,
    /// A session's pinned calibration file changed or went missing.
    PinDrift,
    /// A location the app lacks permission to read (remedy: Grant access).
    LocationUnreadable,
    /// A different volume or folder sits at a location's root, or its identity can't be verified (remedy: Re-point).
    LocationIdentityConflict,
    /// A location that is offline or whose root is missing.
    LocationOffline,
    /// A scan, measurement run or Apply that failed, or an import that
    /// settled failed or partial (its Home row only; see [`Self::of_import`]).
    WorkFailed,
    /// An import or measurement run left unfinished.
    WorkInterrupted,
    /// A Project's `View (previous)/` holds files the user hasn't reviewed.
    PreviousReview,
    /// A Project's `Processing/` holds generated masters offered to the calibration library.
    MasterOffer,
    /// Reviewed frames of a session whose bytes changed on disk.
    Drift,
    /// Live copies that share their content with another live copy (a Library count).
    Duplicates,
}

impl IssueKind {
    /// The wire name, as serialized.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NeedsTarget => "needs-target",
            Self::NotInProject => "not-in-project",
            Self::NeedsCalibration => "needs-calibration",
            Self::PinDrift => "pin-drift",
            Self::LocationUnreadable => "location-unreadable",
            Self::LocationIdentityConflict => "location-identity-conflict",
            Self::LocationOffline => "location-offline",
            Self::WorkFailed => "work-failed",
            Self::WorkInterrupted => "work-interrupted",
            Self::PreviousReview => "previous-review",
            Self::MasterOffer => "master-offer",
            Self::Drift => "drift",
            Self::Duplicates => "duplicates",
        }
    }

    /// The status-bar counter the issue counts under (J38 S1/S2).
    #[must_use]
    pub const fn severity(self) -> IssueSeverity {
        match self {
            Self::PinDrift
            | Self::LocationUnreadable
            | Self::LocationIdentityConflict
            | Self::WorkFailed => IssueSeverity::Danger,
            Self::NeedsTarget
            | Self::NeedsCalibration
            | Self::LocationOffline
            | Self::WorkInterrupted
            | Self::PreviousReview
            | Self::Drift
            | Self::Duplicates => IssueSeverity::Warning,
            Self::NotInProject | Self::MasterOffer => IssueSeverity::Info,
        }
    }

    /// False for a Project's own waiting work (P-ISS1).
    #[must_use]
    pub const fn dismissable(self) -> bool {
        !matches!(self, Self::PreviousReview)
    }

    /// The issue an active location raises while its availability is
    /// `availability`: offline for an absent volume or root, unreadable for an
    /// unreadable one, identity-conflict for another folder at its root, none otherwise.
    #[must_use]
    pub const fn of_location(availability: Availability) -> Option<Self> {
        match availability {
            Availability::Offline | Availability::Missing => Some(Self::LocationOffline),
            Availability::Unreadable => Some(Self::LocationUnreadable),
            Availability::IdentityConflict => Some(Self::LocationIdentityConflict),
            Availability::Available | Availability::Retired | Availability::Trashed => None,
        }
    }

    /// The issue a started import in `state` raises on its rows when it has
    /// one: interrupted while it waits for Retry, failed work once it settled
    /// short of what the user approved (Home's Pending ingestions, which a
    /// Dismiss of that issue leaves); none while it runs or for a preview.
    #[must_use]
    pub const fn of_import(state: ImportState) -> Option<Self> {
        match state {
            ImportState::Interrupted => Some(Self::WorkInterrupted),
            ImportState::Settled => Some(Self::WorkFailed),
            ImportState::Previewed | ImportState::Running => None,
        }
    }
}

impl fmt::Display for IssueKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A status-bar counter.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum IssueSeverity {
    Danger,
    Warning,
    Info,
}

/// The row an issue is on, or the Library for a count with no row.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum IssueOwner {
    Library,
    Session {
        id: Uuid,
    },
    Project {
        id: Uuid,
    },
    Location {
        id: Uuid,
    },
    /// Work no Project ran: a scan, an import or a measurement run.
    Operation {
        id: Uuid,
    },
}

/// The page an issue's action opens, filtered to the affected rows; the
/// status bar's counter menu names these pages with their counts (D-W144).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum IssuePage {
    Sessions,
    /// Settings > Locations.
    Locations,
    Activity,
    Project {
        id: Uuid,
    },
}

/// One issue as a row, a menu and a counter show it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct Issue {
    /// The kind and subject. It stays the same while the subject does; a
    /// Duplicates issue's subject is a digest of the duplicated contents, so its
    /// id changes whenever that set changes. Key client rows on `kind` and
    /// `owner`, not on `id`, where a row must survive that change.
    pub id: String,
    /// What a dismissal records: the kind, subject, count and bytes (D-W158).
    pub fingerprint: String,
    pub kind: IssueKind,
    pub severity: IssueSeverity,
    /// How many things the issue covers: sessions, files, pins, offers or
    /// extra duplicate copies; 1 for a location or one operation.
    pub count: u64,
    /// The bytes of the extra duplicate copies; `None` for every other kind.
    pub bytes: Option<u64>,
    /// The location or Project the issue is about, for the client's wording.
    pub name: Option<String>,
    pub owner: IssueOwner,
    pub page: IssuePage,
    pub dismissable: bool,
    /// The sessions a Library count covers, so a page can count each session
    /// once; empty for every other issue. Not sent to the client.
    #[serde(skip)]
    #[cfg_attr(feature = "wire", schemars(skip))]
    pub sessions: Vec<Uuid>,
}

impl Issue {
    /// An issue of `kind` on `owner` about the record `about`: a session,
    /// a location, a Project, the operation that failed, so that a new
    /// failure is a new subject (D-W158), or the digest of the duplicated
    /// contents, so that another duplicate is one; `None` for a Library count,
    /// whose kind is its subject. Its severity, dismissability, page, id and
    /// fingerprint follow from these; the page of work a Project ran is that
    /// Project.
    ///
    /// The fingerprint is `kind|subject|count|bytes`, the subject `library`
    /// for a Library count and `bytes` empty when `None`: equal fingerprints
    /// are the same issue unchanged.
    #[must_use]
    pub fn new(
        kind: IssueKind,
        owner: IssueOwner,
        about: Option<Uuid>,
        count: u64,
        bytes: Option<u64>,
        name: Option<String>,
    ) -> Self {
        let id = issue_id(kind, about);
        let fingerprint = format!("{id}|{count}|{}", bytes_text(bytes));
        let page = match (kind, owner) {
            (_, IssueOwner::Project { id }) => IssuePage::Project { id },
            (
                IssueKind::LocationUnreadable
                | IssueKind::LocationIdentityConflict
                | IssueKind::LocationOffline,
                _,
            ) => IssuePage::Locations,
            (IssueKind::WorkFailed | IssueKind::WorkInterrupted, _) => IssuePage::Activity,
            _ => IssuePage::Sessions,
        };
        Self {
            id,
            fingerprint,
            kind,
            severity: kind.severity(),
            count,
            bytes,
            name,
            owner,
            page,
            dismissable: kind.dismissable(),
            sessions: Vec::new(),
        }
    }

    /// This issue, covering `sessions`.
    #[must_use]
    pub fn covering(mut self, sessions: Vec<Uuid>) -> Self {
        self.sessions = sessions;
        self
    }

    /// The start every fingerprint of the issue of `kind` about `about`
    /// shares, whatever its count and bytes: what forgets the dismissal of
    /// that issue in SQL without knowing its count.
    #[must_use]
    pub fn fingerprint_prefix(kind: IssueKind, about: Option<Uuid>) -> String {
        format!("{}|", issue_id(kind, about))
    }
}

fn issue_id(kind: IssueKind, about: Option<Uuid>) -> String {
    match about {
        Some(record) => format!("{kind}|{record}"),
        None => format!("{kind}|library"),
    }
}

fn bytes_text(bytes: Option<u64>) -> String {
    bytes.map_or_default(|bytes| bytes.to_string())
}

/// The issues of one severity whose action opens one page.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct IssuePageCount {
    pub severity: IssueSeverity,
    pub page: IssuePage,
    pub count: u64,
    /// The rows those issues are on: on Sessions each session once, even with
    /// several issues; on any other page, `count`.
    pub rows: u64,
}

/// How many rows of one page hold an issue not dismissed, whatever the
/// severity: what the source list's badge reads. A session with issues of two
/// severities is one row here and one in each severity's counter.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct IssuePageRows {
    pub page: IssuePage,
    pub rows: u64,
}

/// The status-bar counters: the rows holding issues not dismissed, by
/// severity (a session with two issues is one row).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct IssueCounts {
    pub danger: u64,
    pub warning: u64,
    pub info: u64,
}

/// Every current issue, split into those that count and those dismissed.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct IssueView {
    /// Issues not dismissed: every counter and page count reads these.
    pub issues: Vec<Issue>,
    /// Dismissed issues, unchanged since their dismissal; each row offers Restore.
    pub dismissed: Vec<Issue>,
    pub counts: IssueCounts,
    /// Per severity, each page with how many of its issues count, in the
    /// order the issues first name it.
    pub pages: Vec<IssuePageCount>,
    /// Per page, the rows holding any issue not dismissed, in the order the
    /// issues first name the page. The one count the source list's badges
    /// read, so they agree with the counters (J38 S1).
    pub page_rows: Vec<IssuePageRows>,
}

/// The rows `count` issues on `page` hold: on Sessions each of `seen` once,
/// even with several issues; on any other page, or while no issue names its
/// sessions, one row per issue.
fn rows_on(page: IssuePage, seen: &BTreeSet<Uuid>, count: u64) -> u64 {
    if page == IssuePage::Sessions && !seen.is_empty() {
        u64::try_from(seen.len()).unwrap_or(u64::MAX)
    } else {
        count
    }
}

impl IssueView {
    /// Split `issues` by the fingerprints a dismissal recorded. A
    /// fingerprint hides only a dismissable issue it equals.
    #[must_use]
    pub fn split(issues: Vec<Issue>, dismissed: &BTreeSet<String>) -> Self {
        let mut view = Self::default();
        let mut sessions: Vec<BTreeSet<Uuid>> = Vec::new();
        // Every severity of a page together: its sessions, and its issue count.
        let mut page_sessions: Vec<(IssuePage, BTreeSet<Uuid>, u64)> = Vec::new();
        for issue in issues {
            if issue.dismissable && dismissed.contains(&issue.fingerprint) {
                view.dismissed.push(issue);
                continue;
            }
            let at = view
                .pages
                .iter()
                .position(|page| page.severity == issue.severity && page.page == issue.page)
                .unwrap_or_else(|| {
                    view.pages.push(IssuePageCount {
                        severity: issue.severity,
                        page: issue.page,
                        count: 0,
                        rows: 0,
                    });
                    sessions.push(BTreeSet::new());
                    view.pages.len() - 1
                });
            view.pages[at].count += 1;
            sessions[at].extend(issue.sessions.iter().copied());
            if let IssueOwner::Session { id } = issue.owner {
                sessions[at].insert(id);
            }
            let whole = page_sessions
                .iter()
                .position(|(page, ..)| *page == issue.page)
                .unwrap_or_else(|| {
                    page_sessions.push((issue.page, BTreeSet::new(), 0));
                    page_sessions.len() - 1
                });
            page_sessions[whole].2 += 1;
            page_sessions[whole].1.extend(issue.sessions.iter().copied());
            if let IssueOwner::Session { id } = issue.owner {
                page_sessions[whole].1.insert(id);
            }
            view.issues.push(issue);
        }
        for (page, seen) in view.pages.iter_mut().zip(&sessions) {
            page.rows = rows_on(page.page, seen, page.count);
        }
        view.page_rows = page_sessions
            .into_iter()
            .map(|(page, seen, count)| IssuePageRows { page, rows: rows_on(page, &seen, count) })
            .collect();
        // A counter reads the rows its menu opens (J38 S2), so a session with
        // two issues counts once, as the Sessions entry does.
        view.counts = IssueCounts::default();
        for page in &view.pages {
            match page.severity {
                IssueSeverity::Danger => view.counts.danger += page.rows,
                IssueSeverity::Warning => view.counts.warning += page.rows,
                IssueSeverity::Info => view.counts.info += page.rows,
            }
        }
        view
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library(kind: IssueKind, count: u64, bytes: Option<u64>) -> Issue {
        Issue::new(kind, IssueOwner::Library, None, count, bytes, None)
    }

    #[test]
    fn fingerprint_is_kind_subject_count_and_bytes() {
        let issue = library(IssueKind::Duplicates, 2, Some(104));
        assert_eq!(issue.id, "duplicates|library");
        assert_eq!(issue.fingerprint, "duplicates|library|2|104");
        let id = Uuid::nil();
        let owner = IssueOwner::Location { id };
        let offline = Issue::new(IssueKind::LocationOffline, owner, Some(id), 1, None, None);
        assert_eq!(offline.fingerprint, format!("location-offline|{id}|1|"));
        assert_eq!(offline.page, IssuePage::Locations);
        let prefix = Issue::fingerprint_prefix(IssueKind::LocationOffline, Some(id));
        assert!(offline.fingerprint.starts_with(&prefix), "{prefix}");
        let denied = Issue::fingerprint_prefix(IssueKind::LocationUnreadable, Some(id));
        assert!(!offline.fingerprint.starts_with(&denied));
        assert_eq!(Issue::fingerprint_prefix(IssueKind::Duplicates, None), "duplicates|library|");
    }

    #[test]
    fn any_change_is_another_fingerprint() {
        let base = library(IssueKind::Duplicates, 2, Some(104)).fingerprint;
        assert_ne!(base, library(IssueKind::Duplicates, 3, Some(104)).fingerprint);
        assert_ne!(base, library(IssueKind::Duplicates, 2, Some(105)).fingerprint);
        assert_ne!(base, library(IssueKind::NeedsTarget, 2, Some(104)).fingerprint);
        let first = Issue::new(
            IssueKind::WorkFailed,
            IssueOwner::Project { id: Uuid::nil() },
            Some(Uuid::from_u128(1)),
            1,
            None,
            None,
        );
        let second = Issue::new(
            IssueKind::WorkFailed,
            IssueOwner::Project { id: Uuid::nil() },
            Some(Uuid::from_u128(2)),
            1,
            None,
            None,
        );
        assert_ne!(first.fingerprint, second.fingerprint, "a new failure is a new subject");
        assert_eq!(first.page, IssuePage::Project { id: Uuid::nil() });
    }

    #[test]
    fn split_counts_only_issues_not_dismissed() {
        let needs = library(IssueKind::NeedsTarget, 2, None);
        let offer = library(IssueKind::NotInProject, 1, None);
        let dismissed = BTreeSet::from([offer.fingerprint.clone()]);
        let view = IssueView::split(vec![needs.clone(), offer.clone()], &dismissed);
        assert_eq!(view.issues, [needs]);
        assert_eq!(view.dismissed, [offer]);
        assert_eq!(view.counts, IssueCounts { danger: 0, warning: 1, info: 0 });
        assert_eq!(
            view.pages,
            [IssuePageCount {
                severity: IssueSeverity::Warning,
                page: IssuePage::Sessions,
                count: 1,
                rows: 1
            }]
        );
    }

    #[test]
    fn a_session_with_two_issues_is_one_row() {
        let one = Uuid::from_u128(1);
        let two = Uuid::from_u128(2);
        let on = |kind, id| Issue::new(kind, IssueOwner::Session { id }, Some(id), 1, None, None);
        let view = IssueView::split(
            vec![
                library(IssueKind::NeedsTarget, 2, None).covering(vec![one, two]),
                library(IssueKind::NeedsCalibration, 1, None).covering(vec![one]),
                on(IssueKind::Drift, one),
            ],
            &BTreeSet::new(),
        );
        let sessions = view.pages.iter().find(|page| page.page == IssuePage::Sessions).unwrap();
        assert_eq!((sessions.count, sessions.rows), (3, 2), "{view:#?}");
        assert_eq!(
            view.counts.warning, 2,
            "the counter counts rows, as the Sessions entry does: {view:#?}"
        );
    }

    /// One rule for every count (F-35): a page's badge, its severities' counters
    /// and the issues themselves name the same rows.
    #[test]
    fn the_badge_and_the_counters_count_the_same_rows() {
        let (one, two) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let view = IssueView::split(
            vec![
                library(IssueKind::NeedsTarget, 2, None).covering(vec![one, two]),
                library(IssueKind::NotInProject, 2, None).covering(vec![one, two]),
                Issue::new(
                    IssueKind::PinDrift,
                    IssueOwner::Session { id: one },
                    Some(one),
                    1,
                    None,
                    None,
                ),
            ],
            &BTreeSet::new(),
        );
        // Session one holds a danger, a warning and an info issue: one row each time;
        // session two a warning and an info.
        assert_eq!(view.counts, IssueCounts { danger: 1, warning: 2, info: 2 }, "{view:#?}");
        assert_eq!(
            view.page_rows,
            [IssuePageRows { page: IssuePage::Sessions, rows: 2 }],
            "3 issues, 2 sessions"
        );
        let badge = view.page_rows[0].rows;
        let largest = view.pages.iter().map(|page| page.rows).max().unwrap();
        let sum: u64 = view.pages.iter().map(|page| page.rows).sum();
        assert!(largest <= badge && badge <= sum, "{view:#?}");
    }

    #[test]
    fn waiting_work_is_never_hidden() {
        let id = Uuid::nil();
        let previous = Issue::new(
            IssueKind::PreviousReview,
            IssueOwner::Project { id },
            Some(id),
            3,
            None,
            Some("M 31".into()),
        );
        assert!(!previous.dismissable);
        let dismissed = BTreeSet::from([previous.fingerprint.clone()]);
        let view = IssueView::split(vec![previous], &dismissed);
        assert_eq!(view.issues.len(), 1);
        assert!(view.dismissed.is_empty(), "{view:#?}");
    }
}

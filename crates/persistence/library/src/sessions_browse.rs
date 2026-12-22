// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The Sessions browse read (spec 073 EQB-FR-03..07, -10, -11, -16): one
//! page of sessions with the matched-set total, group totals and every facet
//! count, all from one read transaction. A session's rig is its confirmed
//! equipment association only (EQB-FR-05, -20); nothing here is stored.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use platevault_model::{
    CalibrationNeed, CaptureKey, Issue, IssueKind, IssueOwner, IssueSeverity, Quality,
    SessionFraming,
};
use serde::{Deserialize, Serialize};
use sqlx::sqlite::SqliteConnection;
use sqlx::{Connection, Row};
use uuid::Uuid;

use super::{
    admission, calibration, from_json, issues, listed_sessions, load_session_row, parse_uuid,
    session_filters, session_quality_states, summarize_rows, Catalog, Members, ReplyBudget, Result,
    SessionFilter, SessionSummary, SourceProbe, MAX_PAGE,
};

mod narrowing;
pub use narrowing::*;

/// Member ids a browse row carries in `session.assetIds`, the first by id; its
/// `assetCount` is the full count. A session's full member list is its detail
/// read, and a Trashed session's frames page through `trashed_assets`.
const MEMBER_PREVIEW: usize = 8;

/// A session's confirmed rig, named as it is now (EQB-FR-11).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct SessionRig {
    pub equipment_id: Uuid,
    pub name: String,
}

/// The Rig facet: any of these rigs, or No rig; an unknown id is ignored.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct RigFacet {
    #[serde(default)]
    pub equipment_ids: Vec<Uuid>,
    #[serde(default)]
    pub include_no_rig: bool,
}

impl RigFacet {
    fn narrows(&self) -> bool {
        self.include_no_rig || !self.equipment_ids.is_empty()
    }

    fn holds(&self, rig: Option<&SessionRig>) -> bool {
        match rig {
            None => self.include_no_rig,
            Some(rig) => self.equipment_ids.contains(&rig.equipment_id),
        }
    }
}

/// A Sessions sort column; `rig` puts No rig last in both directions.
/// `duplicates` orders by the extra copies a session holds (LIB-FR-22), none as 0.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum SessionSortColumn {
    Session,
    #[default]
    Night,
    Filter,
    Exposure,
    Frames,
    Duplicates,
    Availability,
    Provisional,
    Rig,
}

/// A Sessions sort: column and direction.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct SessionSort {
    pub column: SessionSortColumn,
    pub descending: bool,
}

impl Default for SessionSort {
    fn default() -> Self {
        Self { column: SessionSortColumn::Night, descending: true }
    }
}

/// How Sessions groups its rows.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum SessionGroup {
    #[default]
    None,
    Night,
    Rig,
}

/// One Sessions browse read. `status` `None` is All; `search` is trimmed,
/// case-insensitive and blank means none; `limit` 0 reads a full page.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
#[allow(clippy::struct_excessive_bools)] // independent query flags, mirrored by the IPC DTO
pub struct SessionBrowseQuery {
    #[serde(default)]
    pub location_id: Option<Uuid>,
    #[serde(default)]
    pub include_superseded: bool,
    #[serde(default)]
    pub status: Option<SessionFilter>,
    #[serde(default)]
    pub rig: Option<RigFacet>,
    #[serde(default)]
    pub with_issues: bool,
    /// Keep only sessions with an issue of this severity that is not
    /// dismissed; replaces `with_issues`. Session-owned issues count; with
    /// `library_issues`, so do the Library counts the session is a member of
    /// (Needs a Target, Not in any Project, Needs calibration).
    #[serde(default)]
    pub severity: Option<IssueSeverity>,
    #[serde(default)]
    pub library_issues: bool,
    /// Show dismissed: keep only sessions holding a dismissed issue, own or a
    /// Library count they are a member of; replaces `with_issues`.
    #[serde(default)]
    pub dismissed_issues: bool,
    /// Keep only these sessions (a link's own set, such as Pending work).
    #[serde(default)]
    pub session_ids: Option<Vec<Uuid>>,
    /// Sessions holding a capture in this quality state (VSEL-FR-05).
    #[serde(default)]
    pub quality: Option<Quality>,
    #[serde(default)]
    pub search: Option<String>,
    #[serde(default)]
    pub sort: SessionSort,
    #[serde(default)]
    pub group: SessionGroup,
    /// Keyset paging: the `next` cursor of the page before, `None` for the
    /// first page. The page holds the matches strictly after the cursor in the
    /// browse's total order (the group, the sort, the default order, then the
    /// session id), at most `limit`. A cursor belongs to the query that
    /// returned it. There is no offset: a session that leaves the set after it
    /// was read never shifts the ones not yet read, so a session matched for
    /// the whole walk is read exactly once; one that joins the set ahead of the
    /// cursor shows on the next walk, one that joins behind it on this one. A
    /// session whose own sort value changes mid-walk may move across the
    /// cursor.
    #[serde(default)]
    pub after: Option<String>,
    pub limit: u32,
}

/// One group's size over the whole matched set.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct GroupTotal {
    pub key: Option<String>,
    pub count: u64,
}

/// The Status facet's options' counts.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct StatusCounts {
    pub all: u64,
    pub needs_target: u64,
    pub needs_review: u64,
    pub not_in_any_project: u64,
    pub needs_calibration: u64,
    pub trashed: u64,
    /// LIB-FR-22.
    pub duplicates: u64,
}

/// One Rig facet option's count; `None` id is No rig.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct RigCount {
    pub equipment_id: Option<Uuid>,
    pub name: Option<String>,
    pub count: u64,
}

/// The quality-state facet's counts: sessions holding a capture in each state.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct QualityFacet {
    pub unreviewed: u64,
    pub usable: u64,
    pub unusable: u64,
}

/// Every facet count; each leaves out only its own narrowing (EQB-FR-04).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct SessionFacets {
    pub status: StatusCounts,
    pub rig: Vec<RigCount>,
    pub with_issues: u64,
    pub quality: QualityFacet,
}

/// A Sessions browse page. `rows` stops at `limit` or at the reply's byte
/// budget, whichever comes first; each row's `session.assetIds` holds at most
/// 8 ids, the first by id, and its `assetCount` the full count.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct SessionBrowse {
    pub rows: Vec<SessionSummary>,
    pub total: u64,
    pub groups: Vec<GroupTotal>,
    pub facets: SessionFacets,
    /// The cursor of the page after this one; `None` on the last page.
    pub next: Option<String>,
}

impl Catalog {
    /// One Sessions browse page with its total, group totals and facet
    /// counts, from one catalog snapshot. Read-only.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog, or the issue set, cannot be read.
    pub async fn sessions_browse(&self, query: &SessionBrowseQuery) -> Result<SessionBrowse> {
        let mut conn = self.reader().await?;
        read_browse(&mut conn, query, || async {}).await
    }

    /// [`Self::sessions_browse`] for the Sessions page. The drifted pins of
    /// the Needs calibration sessions in `query`'s scope, and in the default
    /// scope its issues read, are hashed first, as for the queue and its
    /// count, so the browse agrees with them whichever loads first
    /// (LIB-AC-33). `probe` revalidates the live root around each read.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog, or the issue set, cannot be read.
    pub async fn sessions_browse_hashed<P: SourceProbe + Clone>(
        &self,
        query: &SessionBrowseQuery,
        probe: P,
    ) -> Result<SessionBrowse> {
        self.hash_listed_drift(query.include_superseded, query.location_id, probe.clone()).await?;
        if query.include_superseded || query.location_id.is_some() {
            self.hash_queued_drift(probe).await?;
        }
        self.sessions_browse(query).await
    }
}

/// The browse read on `conn` in one transaction. `between` runs after the
/// first listing; production passes a no-op.
pub async fn read_browse<F, Fut>(
    conn: &mut SqliteConnection,
    query: &SessionBrowseQuery,
    between: F,
) -> Result<SessionBrowse>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut tx = conn.begin().await?;
    let live = listed_sessions(&mut tx, query.include_superseded, query.location_id, Members::Live)
        .await?;
    between().await;
    let trashed =
        listed_sessions(&mut tx, query.include_superseded, query.location_id, Members::Trashed)
            .await?;
    // Core derives session issues over the default scope only.
    let issue_scope = if !query.include_superseded && query.location_id.is_none() {
        live.clone()
    } else {
        listed_sessions(&mut tx, false, None, Members::Live).await?
    };
    let facts = Facts::read(&mut tx, &live, &trashed, &issue_scope).await?;
    // An unknown rig id is ignored (EQB-FR-07); a facet of only unknown ids
    // does not narrow.
    let rig = query.rig.clone().map(|mut rig| {
        rig.equipment_ids.retain(|id| facts.rigs.iter().any(|(known, _)| known == id));
        rig
    });
    let rig = rig.filter(RigFacet::narrows);
    let search = query.search.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let search = search.map(str::to_lowercase);
    let ids: Option<HashSet<Uuid>> =
        query.session_ids.as_ref().map(|ids| ids.iter().copied().collect());
    let narrow = Narrowing {
        rig: rig.as_ref(),
        ids: ids.as_ref(),
        with_issues: query.with_issues,
        severity: query.severity.map(|severity| (severity, query.library_issues)),
        dismissed: query.dismissed_issues,
        quality: query.quality,
        trashed: query.status == Some(SessionFilter::Trashed),
        search,
    };

    let status = status_counts(&mut tx, &facts, &live, &trashed, &narrow).await?;
    let selected = match query.status {
        Some(SessionFilter::Trashed) => &trashed,
        _ => &live,
    };
    let members = status_members(&mut tx, &facts, query.status, selected.clone()).await?;
    let unrigged = Narrowing { rig: None, ..narrow.clone() };
    let rig_counts = rig_counts(&facts, &members, &unrigged);
    // The With issues count keeps every other narrowing, a severity included.
    let issued = Narrowing { with_issues: true, dismissed: false, ..narrow.clone() };
    let with_issues = count(&members, |s| issued.holds(&facts, s));
    let of_quality = |quality| {
        let only = Narrowing { quality: Some(quality), ..narrow.clone() };
        count(&members, |s| only.holds(&facts, s))
    };
    let quality = QualityFacet {
        unreviewed: of_quality(Quality::Unreviewed),
        usable: of_quality(Quality::Usable),
        unusable: of_quality(Quality::Unusable),
    };

    let matched: Vec<Uuid> = members.into_iter().filter(|s| narrow.holds(&facts, *s)).collect();
    let summary_member = Members::of(query.status);
    let sort_by_summary = matches!(
        query.sort.column,
        SessionSortColumn::Frames
            | SessionSortColumn::Duplicates
            | SessionSortColumn::Availability
            | SessionSortColumn::Provisional
    );
    let mut summaries: HashMap<Uuid, SessionSummary> = HashMap::new();
    if sort_by_summary {
        summaries = summarize(&mut tx, &matched, summary_member).await?;
    }
    let keys = SortKeys { facts: &facts, summaries: &summaries };
    // The directions of the query's key; every row's key has this shape.
    let shape: Vec<bool> =
        keys.key(query.group, query.sort, Uuid::nil()).iter().map(|(_, d)| *d).collect();
    let mut keyed: Vec<(SortKey, Uuid)> =
        matched.iter().map(|id| (keys.key(query.group, query.sort, *id), *id)).collect();
    keyed.sort_by(compare_keys);
    let matched: Vec<Uuid> = keyed.iter().map(|(_, id)| *id).collect();
    let groups = group_totals(&facts, query.group, &matched);
    let total = u64::try_from(matched.len()).unwrap_or(u64::MAX);
    let (start, end) = page_range(&keyed, query.after.as_deref(), &shape, query.limit)?;
    let page: Vec<Uuid> = keyed[start..end].iter().map(|(_, id)| *id).collect();
    if !sort_by_summary {
        summaries = summarize(&mut tx, &page, summary_member).await?;
    }
    tx.rollback().await?;
    let envelope = SessionBrowse {
        rows: Vec::new(),
        total,
        groups,
        facets: SessionFacets { status, rig: rig_counts, with_issues, quality },
        next: None,
    };
    fill_page(envelope, &keyed, start, &page, summaries)
}

/// `browse` with the rows of `page`, the matches of `keyed` from `start`, in
/// order, as far as the reply's byte budget allows, and the cursor after the
/// last one it passed. Each row carries a preview of its member ids.
fn fill_page(
    mut browse: SessionBrowse,
    keyed: &[(SortKey, Uuid)],
    start: usize,
    page: &[Uuid],
    mut summaries: HashMap<Uuid, SessionSummary>,
) -> Result<SessionBrowse> {
    let mut budget = ReplyBudget::new(&browse)?;
    // `read` counts the matches the page has passed, sent or not summarized;
    // `last_sent` is the index in `keyed` of the last row sent.
    let mut read = start;
    let mut last_sent = None;
    for id in page {
        if let Some(mut row) = summaries.remove(id) {
            row.session.asset_ids.truncate(MEMBER_PREVIEW);
            let cursor = (read + 1 < keyed.len()).then(|| encode_cursor(&keyed[read]));
            if !budget.take(&row, cursor.as_deref())? {
                break;
            }
            browse.rows.push(row);
            last_sent = Some(read);
        }
        read += 1;
    }
    if read < keyed.len() {
        // After the last row sent, so the cursor is the one the budget counted;
        // with none sent, after the last match passed.
        let last = last_sent.or_else(|| read.checked_sub(1));
        browse.next = last.map(|last| encode_cursor(&keyed[last]));
    }
    Ok(browse)
}

/// The range of `keyed` (sorted by [`compare_keys`]) strictly after the
/// cursor `after`, at most `limit` (0 or past the cap reads [`MAX_PAGE`]). A
/// pure seek on the cursor's tuple: whether its row is still listed, or still
/// has that key, changes nothing. `shape` is the query key's directions.
fn page_range(
    keyed: &[(SortKey, Uuid)],
    after: Option<&str>,
    shape: &[bool],
    limit: u32,
) -> Result<(usize, usize)> {
    let limit = usize::try_from(if limit == 0 { MAX_PAGE } else { limit.min(MAX_PAGE) })
        .unwrap_or(usize::MAX);
    let start = match after {
        None => 0,
        Some(cursor) => {
            let at = decode_cursor(cursor, shape)?;
            keyed.partition_point(|row| compare_keys(row, &at) != std::cmp::Ordering::Greater)
        }
    };
    Ok((start, keyed.len().min(start.saturating_add(limit))))
}

/// The Rig facet: each saved rig, then No rig, over `members` with every
/// narrowing but the rig's (`unrigged`).
fn rig_counts(facts: &Facts, members: &[Uuid], unrigged: &Narrowing<'_>) -> Vec<RigCount> {
    let mut counts: Vec<RigCount> = facts
        .rigs
        .iter()
        .map(|(id, name)| RigCount {
            equipment_id: Some(*id),
            name: Some(name.clone()),
            count: count(members, |s| {
                unrigged.holds(facts, s) && facts.rig(s).is_some_and(|r| r.equipment_id == *id)
            }),
        })
        .collect();
    counts.push(RigCount {
        equipment_id: None,
        name: None,
        count: count(members, |s| unrigged.holds(facts, s) && facts.rig(s).is_none()),
    });
    counts
}

fn count(ids: &[Uuid], keep: impl Fn(Uuid) -> bool) -> u64 {
    u64::try_from(ids.iter().filter(|id| keep(**id)).count()).unwrap_or(u64::MAX)
}

/// Each Status option over its own members with every other narrowing.
async fn status_counts(
    conn: &mut SqliteConnection,
    facts: &Facts,
    live: &[Uuid],
    trashed: &[Uuid],
    narrow: &Narrowing<'_>,
) -> Result<StatusCounts> {
    // Live buckets read the live copies' states whichever status is selected.
    let live_only = Narrowing { trashed: false, ..narrow.clone() };
    let counted = |ids: Vec<Uuid>| count(&ids, |s| live_only.holds(facts, s));
    let apart = Narrowing { trashed: true, ..narrow.clone() };
    let all = counted(live.to_vec());
    let trashed = count(trashed, |s| apart.holds(facts, s));
    let needs_target =
        status_members(conn, facts, Some(SessionFilter::NeedsTarget), live.to_vec()).await?;
    let needs_review =
        status_members(conn, facts, Some(SessionFilter::NeedsReview), live.to_vec()).await?;
    let not_in_any_project =
        status_members(conn, facts, Some(SessionFilter::NotInAnyProject), live.to_vec()).await?;
    let needs_calibration =
        status_members(conn, facts, Some(SessionFilter::NeedsCalibration), live.to_vec()).await?;
    let duplicates =
        status_members(conn, facts, Some(SessionFilter::Duplicates), live.to_vec()).await?;
    Ok(StatusCounts {
        all,
        needs_target: counted(needs_target),
        needs_review: counted(needs_review),
        not_in_any_project: counted(not_in_any_project),
        needs_calibration: counted(needs_calibration),
        trashed,
        duplicates: counted(duplicates),
    })
}

/// `members` narrowed by the Status option, in order.
async fn status_members(
    conn: &mut SqliteConnection,
    facts: &Facts,
    status: Option<SessionFilter>,
    members: Vec<Uuid>,
) -> Result<Vec<Uuid>> {
    match status {
        Some(SessionFilter::NeedsCalibration) => {
            Ok(members.into_iter().filter(|id| facts.needs_calibration.contains(id)).collect())
        }
        Some(SessionFilter::NeedsReview) => {
            Ok(members.into_iter().filter(|id| facts.needs_review.contains(id)).collect())
        }
        Some(filter @ (SessionFilter::NeedsTarget | SessionFilter::NotInAnyProject)) => {
            Ok(members.into_iter().filter(|id| facts.standing.holds(filter, *id)).collect())
        }
        other => session_filters::retain(conn, other, members).await,
    }
}

/// Summaries of `ids`, keyed by session id.
async fn summarize(
    conn: &mut SqliteConnection,
    ids: &[Uuid],
    members: Members,
) -> Result<HashMap<Uuid, SessionSummary>> {
    let mut rows = Vec::with_capacity(ids.len());
    for id in ids {
        rows.push(load_session_row(conn, *id).await?);
    }
    let summaries = summarize_rows(conn, rows, members).await?;
    Ok(summaries.into_iter().map(|summary| (summary.session.id, summary)).collect())
}

#[cfg(test)]
mod tests;

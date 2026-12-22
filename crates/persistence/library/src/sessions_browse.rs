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

/// The narrowings besides Status.
#[derive(Clone)]
struct Narrowing<'a> {
    rig: Option<&'a RigFacet>,
    ids: Option<&'a HashSet<Uuid>>,
    with_issues: bool,
    /// Severity and whether Library counts a session is a member of count.
    severity: Option<(IssueSeverity, bool)>,
    dismissed: bool,
    quality: Option<Quality>,
    /// Read the Trashed copies' quality states, not the live ones'.
    trashed: bool,
    search: Option<String>,
}

impl Narrowing<'_> {
    fn holds(&self, facts: &Facts, id: Uuid) -> bool {
        if self.ids.is_some_and(|ids| !ids.contains(&id)) {
            return false;
        }
        if let Some(rig) = self.rig {
            if !rig.holds(facts.rig(id)) {
                return false;
            }
        }
        if self.dismissed {
            if !facts.dismissed.contains(&id) {
                return false;
            }
        } else if let Some((severity, library)) = self.severity {
            if !facts.has_severity(id, severity, library) {
                return false;
            }
        } else if self.with_issues && !facts.issued.contains(&id) {
            return false;
        }
        if let Some(quality) = self.quality {
            let held = if self.trashed { &facts.quality_trashed } else { &facts.quality_live };
            if !held.get(&id).is_some_and(|states| states.contains(&quality)) {
                return false;
            }
        }
        match &self.search {
            Some(text) => facts
                .text
                .get(&id)
                .is_some_and(|fields| fields.iter().any(|field| field.contains(text.as_str()))),
            None => true,
        }
    }
}

/// What the narrowing, grouping and sorting read of each listed session.
struct Facts {
    /// Every saved rig, by name then id.
    rigs: Vec<(Uuid, String)>,
    rig_of: HashMap<Uuid, SessionRig>,
    key_of: HashMap<Uuid, KeyParts>,
    /// Lower-cased capture-key values, framing label and rig name.
    /// Each searchable field, lowercased, kept apart.
    text: HashMap<Uuid, Vec<String>>,
    needs_calibration: HashSet<Uuid>,
    /// Live sessions in the review queue ([`session_filters::review_set`]),
    /// read once for the Status count and the selected rows.
    needs_review: HashSet<Uuid>,
    /// Which live sessions have a Target or are in a Project, read once for
    /// every Status count and the selected rows.
    standing: session_filters::Standing,
    /// Sessions with a session-owned issue that is not dismissed.
    issued: HashSet<Uuid>,
    /// Severities of each session's own issues that are not dismissed.
    own_severity: HashMap<Uuid, BTreeSet<IssueSeverity>>,
    /// Severities of the Library counts each session is a member of, not dismissed.
    member_severity: HashMap<Uuid, BTreeSet<IssueSeverity>>,
    /// Sessions holding a dismissed issue, own or a Library count's.
    dismissed: HashSet<Uuid>,
    /// Each session's quality states over its live copies, and over its Trashed ones.
    quality_live: HashMap<Uuid, HashSet<Quality>>,
    quality_trashed: HashMap<Uuid, HashSet<Quality>>,
}

impl Facts {
    /// `issue_scope` is the default Sessions listing core derives session
    /// issues over (`Catalog::session_issue_sources`).
    async fn read(
        conn: &mut SqliteConnection,
        live: &[Uuid],
        trashed: &[Uuid],
        issue_scope: &[Uuid],
    ) -> Result<Self> {
        let rigs: Vec<(Uuid, String)> = {
            let rows = sqlx::query("SELECT id, name FROM equipment ORDER BY name, id")
                .fetch_all(&mut *conn)
                .await?;
            let mut rigs = Vec::with_capacity(rows.len());
            for row in &rows {
                rigs.push((parse_uuid(&row.try_get::<String, _>("id")?)?, row.try_get("name")?));
            }
            rigs
        };
        let rig_of = confirmed_rigs(conn).await?;
        let listed: BTreeSet<Uuid> = live.iter().chain(trashed).copied().collect();
        let mut key_of = HashMap::with_capacity(listed.len());
        let mut text = HashMap::with_capacity(listed.len());
        let rows = sqlx::query("SELECT id, capture_key, framing, date_basis FROM sessions")
            .fetch_all(&mut *conn)
            .await?;
        for row in &rows {
            let id = parse_uuid(&row.try_get::<String, _>("id")?)?;
            if !listed.contains(&id) {
                continue;
            }
            let key = CaptureKey(row.try_get("capture_key")?);
            let framing: Option<String> = row.try_get("framing")?;
            let framing: Option<SessionFraming> = framing.as_deref().map(from_json).transpose()?;
            let mut parts = KeyParts::of(&key, framing.as_ref());
            parts.date_basis = row.try_get("date_basis")?;
            // Fields apart, so a search never matches across two of them.
            let mut fields = vec![key.0];
            fields.extend(parts.values.iter().cloned());
            fields.extend(framing_label(framing.as_ref()));
            fields.extend(rig_of.get(&id).map(|rig| rig.name.clone()));
            text.insert(id, fields.iter().map(|field| field.to_lowercase()).collect());
            key_of.insert(id, parts);
        }
        let scoped: BTreeSet<Uuid> = live.iter().chain(issue_scope).copied().collect();
        let scoped: Vec<Uuid> = scoped.into_iter().collect();
        let needs_of = calibration::sessions_needs(conn, &scoped).await?;
        let needs_calibration: HashSet<Uuid> =
            live.iter().copied().filter(|id| !needs_of[id].is_empty()).collect();
        let standing = session_filters::Standing::read(conn, &scoped).await?;
        let needs_review = session_filters::review_set(conn, &standing, live).await?;
        let changed_of = admission::changed_frames(conn, issue_scope).await?;
        let IssueFacts { issued, own_severity, member_severity, dismissed } = IssueFacts::read(
            issue_scope,
            &needs_of,
            &changed_of,
            &standing,
            &issues::dismissals(conn).await?,
        );
        let (quality_live, quality_trashed) = session_quality_states(conn).await?;
        Ok(Self {
            rigs,
            rig_of,
            key_of,
            text,
            needs_calibration,
            needs_review,
            standing,
            issued,
            own_severity,
            member_severity,
            dismissed,
            quality_live,
            quality_trashed,
        })
    }

    /// Whether `id` has an issue of `severity` that counts: its own, or with
    /// `library` a Library count it is a member of.
    fn has_severity(&self, id: Uuid, severity: IssueSeverity, library: bool) -> bool {
        let has = |map: &HashMap<Uuid, BTreeSet<IssueSeverity>>| {
            map.get(&id).is_some_and(|set| set.contains(&severity))
        };
        has(&self.own_severity) || (library && has(&self.member_severity))
    }

    fn rig(&self, id: Uuid) -> Option<&SessionRig> {
        self.rig_of.get(&id)
    }
}

/// The session issue core's issue list raises (`Library::issues`).
fn session_issue(kind: IssueKind, id: Uuid, count: u64) -> Issue {
    Issue::new(kind, IssueOwner::Session { id }, Some(id), count, None, None)
}

/// What the issue narrowings read of each session in the issue scope.
struct IssueFacts {
    issued: HashSet<Uuid>,
    own_severity: HashMap<Uuid, BTreeSet<IssueSeverity>>,
    member_severity: HashMap<Uuid, BTreeSet<IssueSeverity>>,
    dismissed: HashSet<Uuid>,
}

impl IssueFacts {
    /// The session-owned issues and the Library counts each session is a
    /// member of, split by `dismissals` (the rule of `Library::issues`).
    fn read(
        issue_scope: &[Uuid],
        needs_of: &HashMap<Uuid, Vec<CalibrationNeed>>,
        changed_of: &HashMap<Uuid, u64>,
        standing: &session_filters::Standing,
        dismissals: &BTreeSet<String>,
    ) -> Self {
        let mut facts = Self {
            issued: HashSet::new(),
            own_severity: HashMap::new(),
            member_severity: HashMap::new(),
            dismissed: HashSet::new(),
        };
        for &id in issue_scope {
            let pins = needs_of[&id]
                .iter()
                .filter(|need| matches!(need, CalibrationNeed::PinDrift { .. }))
                .count();
            for (kind, count) in [
                (IssueKind::PinDrift, u64::try_from(pins).unwrap_or(u64::MAX)),
                (IssueKind::Drift, changed_of.get(&id).copied().unwrap_or(0)),
            ] {
                if count == 0 {
                    continue;
                }
                let issue = session_issue(kind, id, count);
                if dismissals.contains(&issue.fingerprint) {
                    facts.dismissed.insert(id);
                } else {
                    facts.issued.insert(id);
                    facts.own_severity.entry(id).or_default().insert(issue.severity);
                }
            }
        }
        // Each Library count covers its members; a dismissed count is a
        // dismissed issue on every one of them.
        let in_scope = |filter| -> Vec<Uuid> {
            issue_scope.iter().copied().filter(|id| standing.holds(filter, *id)).collect()
        };
        let calibrating: Vec<Uuid> =
            issue_scope.iter().copied().filter(|id| !needs_of[id].is_empty()).collect();
        for (kind, members) in [
            (IssueKind::NeedsTarget, in_scope(SessionFilter::NeedsTarget)),
            (IssueKind::NotInProject, in_scope(SessionFilter::NotInAnyProject)),
            (IssueKind::NeedsCalibration, calibrating),
        ] {
            if members.is_empty() {
                continue;
            }
            let count = u64::try_from(members.len()).unwrap_or(u64::MAX);
            let issue = Issue::new(kind, IssueOwner::Library, None, count, None, None);
            for id in members {
                if dismissals.contains(&issue.fingerprint) {
                    facts.dismissed.insert(id);
                } else {
                    facts.member_severity.entry(id).or_default().insert(issue.severity);
                }
            }
        }
        facts
    }
}

/// The label a framing shows: the user's label, or "framing N" past the first.
fn framing_label(framing: Option<&SessionFraming>) -> Option<String> {
    let framing = framing?;
    match &framing.label {
        Some(label) => Some(label.clone()),
        None if framing.ordinal > 1 => Some(format!("framing {}", framing.ordinal)),
        None => None,
    }
}

/// Every session's confirmed rig, named as it is now.
async fn confirmed_rigs(conn: &mut SqliteConnection) -> Result<HashMap<Uuid, SessionRig>> {
    let rows = sqlx::query(
        "SELECT a.session_id, e.id, e.name FROM associations a \
         JOIN equipment e ON e.id = a.equipment_id \
         WHERE a.kind = 'equipment' AND a.state = 'confirmed'",
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut rigs = HashMap::with_capacity(rows.len());
    for row in &rows {
        rigs.insert(
            parse_uuid(&row.try_get::<String, _>("session_id")?)?,
            SessionRig {
                equipment_id: parse_uuid(&row.try_get::<String, _>("id")?)?,
                name: row.try_get("name")?,
            },
        );
    }
    Ok(rigs)
}

/// One session's confirmed rig (EQB-FR-05).
pub async fn session_rig(
    conn: &mut SqliteConnection,
    session_id: Uuid,
) -> Result<Option<SessionRig>> {
    let row = sqlx::query(
        "SELECT e.id, e.name FROM associations a JOIN equipment e ON e.id = a.equipment_id \
         WHERE a.session_id = ?1 AND a.kind = 'equipment' AND a.state = 'confirmed'",
    )
    .bind(session_id.to_string())
    .fetch_optional(&mut *conn)
    .await?;
    row.map(|row| {
        Ok(SessionRig {
            equipment_id: parse_uuid(&row.try_get::<String, _>("id")?)?,
            name: row.try_get("name")?,
        })
    })
    .transpose()
}

/// The capture-key parts sorting and grouping read.
struct KeyParts {
    night: Option<String>,
    filter: Option<String>,
    exposure: Option<f64>,
    ordinal: u32,
    /// The listing order's own keys (`date_basis` newest first, then the key).
    date_basis: Option<String>,
    key: String,
    /// Every decoded key value, for search.
    values: Vec<String>,
}

impl KeyParts {
    fn of(key: &CaptureKey, framing: Option<&SessionFraming>) -> Self {
        let mut fields: BTreeMap<&str, String> = BTreeMap::new();
        let mut values = Vec::new();
        for field in key.0.split('|').skip(1) {
            if let Some((name, value)) = field.split_once('=') {
                let value = value.replace("%7C", "|").replace("%25", "%");
                values.push(value.clone());
                fields.insert(name, value);
            }
        }
        let night = fields
            .get("night")
            .map(|night| night.split_once('@').map_or(night.as_str(), |(date, _)| date).to_owned());
        Self {
            night,
            filter: fields.get("filter").cloned(),
            exposure: fields.get("exposure_s").and_then(|value| value.parse().ok()),
            ordinal: framing.map_or(1, |framing| framing.ordinal),
            date_basis: None,
            key: key.0.clone(),
            values,
        }
    }
}

/// One value of a row's place in the browse order: text, or a number kept
/// as its `f64` bits so a cursor carries it exactly (`total_cmp` order).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Part {
    Text(String),
    Number(u64),
}

impl Part {
    fn number(value: f64) -> Self {
        Self::Number(value.to_bits())
    }
}

impl Ord for Part {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        match (self, other) {
            (Self::Text(a), Self::Text(b)) => a.cmp(b),
            (Self::Number(a), Self::Number(b)) => f64::from_bits(*a).total_cmp(&f64::from_bits(*b)),
            (Self::Text(_), Self::Number(_)) => std::cmp::Ordering::Less,
            (Self::Number(_), Self::Text(_)) => std::cmp::Ordering::Greater,
        }
    }
}

impl PartialOrd for Part {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// A row's place in the browse order, its session id aside: each value with
/// whether it sorts descending; an unknown (`None`) comes last either way.
type SortKey = Vec<(Option<Part>, bool)>;

/// The browse's total order: the key's values in turn, then the session id.
fn compare_keys(a: &(SortKey, Uuid), b: &(SortKey, Uuid)) -> std::cmp::Ordering {
    key_order(&a.0, &b.0).then_with(|| a.1.cmp(&b.1))
}

/// The order of two keys, their session ids aside.
fn key_order(a: &SortKey, b: &SortKey) -> std::cmp::Ordering {
    a.iter()
        .zip(b)
        .map(|((x, descending), (y, _))| last_none(x.as_ref(), y.as_ref(), *descending))
        .find(|ordering| ordering.is_ne())
        .unwrap_or_else(|| a.len().cmp(&b.len()))
}

/// A Sessions cursor: the last row's place in the total order, exact. `key`
/// is its whole sort key (each text value whole, each number as its bits, each
/// with its direction) and `id` its session id. A page resumes at the rows
/// strictly after this tuple; the row itself is never looked up, so a removed
/// or edited row moves nothing. Nothing is cut: a cut text can tie values the
/// full text orders, and a seek on a tie cannot be exact. A cursor is as long
/// as the row's key texts, and the reply's byte budget counts it.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    #[serde(rename = "k")]
    key: SortKey,
    #[serde(rename = "i")]
    id: Uuid,
}

fn encode_cursor(row: &(SortKey, Uuid)) -> String {
    let cursor = Cursor { key: row.0.clone(), id: row.1 };
    serde_json::to_string(&cursor).unwrap_or_default()
}

/// The cursor's tuple. `shape` is the direction of each value of the query's
/// key; a cursor of another shape (another sort or group, or the r7 cut form)
/// is refused. shortcut: only the shape is checked, not the query that made
/// the cursor, so one reused under another query of the same shape seeks to
/// an arbitrary place; add a query tag if a client ever reuses cursors.
fn decode_cursor(cursor: &str, shape: &[bool]) -> Result<(SortKey, Uuid)> {
    serde_json::from_str::<Cursor>(cursor)
        .ok()
        .filter(|c| c.key.iter().map(|(_, descending)| *descending).eq(shape.iter().copied()))
        .map(|c| (c.key, c.id))
        .ok_or_else(|| {
            platevault_model::LibraryError::InvalidInput(format!(
                "unknown Sessions cursor {:?}",
                cursor.chars().take(64).collect::<String>()
            ))
        })
}

struct SortKeys<'a> {
    facts: &'a Facts,
    summaries: &'a HashMap<Uuid, SessionSummary>,
}

impl SortKeys<'_> {
    /// The group, then the sort column, then the default order.
    fn key(&self, group: SessionGroup, sort: SessionSort, id: Uuid) -> SortKey {
        let mut key = SortKey::new();
        let night = || self.night(id).map(|n| Part::Text(n.to_owned()));
        let rig = |key: &mut SortKey, descending: bool| {
            let rig = self.facts.rig(id);
            key.push((rig.map(|r| Part::Text(r.name.clone())), descending));
            key.push((rig.map(|r| Part::Text(r.equipment_id.to_string())), descending));
        };
        // Group order: newest night first, or rig name then id with No rig last.
        match group {
            SessionGroup::None => {}
            SessionGroup::Night => key.push((night(), true)),
            SessionGroup::Rig => rig(&mut key, false),
        }
        let d = sort.descending;
        let parts = self.parts(id);
        let filter = || parts.and_then(|p| p.filter.clone()).map(Part::Text);
        let exposure = || parts.and_then(|p| p.exposure).map(Part::number);
        let summary = self.summaries.get(&id);
        match sort.column {
            SessionSortColumn::Night => key.push((night(), d)),
            SessionSortColumn::Filter => key.push((filter(), d)),
            SessionSortColumn::Exposure => key.push((exposure(), d)),
            // Each field on its own, so an unknown comes last in both directions.
            SessionSortColumn::Session => key.extend([
                (night(), d),
                (filter(), d),
                (exposure(), d),
                (parts.map(|p| Part::number(f64::from(p.ordinal))), d),
            ]),
            SessionSortColumn::Frames => {
                #[allow(clippy::cast_precision_loss)] // a frame count is far below 2^53
                let frames = summary.map(|s| Part::number(s.capture_count as f64));
                key.push((frames, d));
            }
            SessionSortColumn::Duplicates => {
                // A session with no extra copy holds none: 0, never unknown.
                #[allow(clippy::cast_precision_loss)] // a copy count is far below 2^53
                let copies =
                    summary.map(|s| Part::number(s.duplicates.map_or(0, |d| d.copies) as f64));
                key.push((copies, d));
            }
            SessionSortColumn::Availability => {
                key.push((summary.map(|s| Part::Text(format!("{:?}", s.availability))), d));
            }
            SessionSortColumn::Provisional => {
                key.push((summary.map(|s| Part::number(if s.provisional { 1.0 } else { 0.0 })), d));
            }
            SessionSortColumn::Rig => rig(&mut key, d),
        }
        // Default order: newest night first, then the listing order
        // (`date_basis` newest first, then the capture key); the id ends it.
        key.push((night(), true));
        key.push((parts.and_then(|p| p.date_basis.clone()).map(Part::Text), true));
        key.push((parts.map(|p| Part::Text(p.key.clone())), false));
        key
    }

    fn parts(&self, id: Uuid) -> Option<&KeyParts> {
        self.facts.key_of.get(&id)
    }

    fn night(&self, id: Uuid) -> Option<&str> {
        self.parts(id).and_then(|p| p.night.as_deref())
    }
}

/// `a` against `b`, `descending` reversing the order of known values; a
/// `None` comes last in both directions.
fn last_none<T: Ord>(a: Option<T>, b: Option<T>, descending: bool) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (a, b) {
        (Some(a), Some(b)) if descending => b.cmp(&a),
        (Some(a), Some(b)) => a.cmp(&b),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

/// Each group's size over `matched`, which is in group order.
fn group_totals(facts: &Facts, group: SessionGroup, matched: &[Uuid]) -> Vec<GroupTotal> {
    let key = |id: &Uuid| -> Option<String> {
        match group {
            SessionGroup::None => None,
            SessionGroup::Night => facts.key_of.get(id).and_then(|p| p.night.clone()),
            SessionGroup::Rig => facts.rig(*id).map(|rig| rig.equipment_id.to_string()),
        }
    };
    if group == SessionGroup::None {
        return Vec::new();
    }
    let mut groups: Vec<GroupTotal> = Vec::new();
    for id in matched {
        let key = key(id);
        match groups.last_mut() {
            Some(last) if last.key == key => last.count += 1,
            _ => groups.push(GroupTotal { key, count: 1 }),
        }
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::indexed_catalog;
    use crate::SessionQuery;
    use platevault_model::{FileIdentity, Location, ObservationFingerprint};
    use std::path::Path;

    /// No pinned source drifted, so no source is read.
    struct UnusedProbe;
    impl crate::SourceProbe for UnusedProbe {
        fn fingerprint(&self, _: &Path) -> crate::Result<ObservationFingerprint> {
            unreachable!("no pinned source is read")
        }
        fn root_identity(&self, _: &Location) -> crate::Result<FileIdentity> {
            unreachable!("no pinned source is read")
        }
    }

    /// S has changed content (one issue); S2 holds only Trashed copies. The
    /// writer lists S2 again and, in the same transaction, ends S's issue by
    /// `resolve` or dismisses it. A browse sees one side whole: `(1, 1)` or
    /// `(2, 0)`, never a mix (EQB-FR-16).
    async fn one_snapshot_across(end_issue: &str) {
        let dir = tempfile::tempdir().unwrap();
        let catalog = indexed_catalog(dir.path(), 2).await;
        let listed = catalog.list_sessions(&SessionQuery::default()).await.unwrap();
        let (s, s2) = (listed[0].session.id, listed[1].session.id);
        let fingerprint = session_issue(IssueKind::Drift, s, 2).fingerprint;
        {
            let mut writer = catalog.writer().await.unwrap();
            sqlx::query(
                "UPDATE assets SET quality = 'usable', quality_basis = NULL WHERE session_id = ?1",
            )
            .bind(s.to_string())
            .execute(&mut *writer)
            .await
            .unwrap();
            sqlx::query("UPDATE assets SET availability = 'trashed' WHERE session_id = ?1")
                .bind(s2.to_string())
                .execute(&mut *writer)
                .await
                .unwrap();
            drop(writer);
        }
        let before = catalog.sessions_browse(&SessionBrowseQuery::default()).await.unwrap();
        assert_eq!((before.total, before.facets.with_issues), (1, 1));

        let mut conn = catalog.reader().await.unwrap();
        let browse = read_browse(&mut conn, &SessionBrowseQuery::default(), || async {
            let mut writer = catalog.writer().await.unwrap();
            let mut txn = writer.begin().await.unwrap();
            sqlx::query("UPDATE assets SET availability = 'available' WHERE session_id = ?1")
                .bind(s2.to_string())
                .execute(&mut *txn)
                .await
                .unwrap();
            sqlx::query(sqlx::AssertSqlSafe(end_issue.to_owned()))
                .bind(s.to_string())
                .bind(&fingerprint)
                .execute(&mut *txn)
                .await
                .unwrap();
            txn.commit().await.unwrap();
            drop(writer);
        })
        .await
        .unwrap();
        drop(conn);
        assert_eq!((browse.total, browse.facets.with_issues), (1, 1));
        assert_eq!(browse.rows.len(), 1);

        let after = catalog.sessions_browse(&SessionBrowseQuery::default()).await.unwrap();
        assert_eq!((after.total, after.facets.with_issues), (2, 0));
    }

    #[tokio::test]
    async fn a_browse_reads_one_snapshot_across_a_resolving_write() {
        one_snapshot_across(
            "UPDATE assets SET quality = 'unreviewed' WHERE session_id = ?1 AND ?2 IS NOT NULL",
        )
        .await;
    }

    async fn set_trashed(catalog: &Catalog, session: Uuid, trashed: bool) {
        let mut writer = catalog.writer().await.unwrap();
        sqlx::query("UPDATE assets SET availability = ?1 WHERE session_id = ?2")
            .bind(if trashed { "trashed" } else { "available" })
            .bind(session.to_string())
            .execute(&mut *writer)
            .await
            .unwrap();
    }

    /// A cursor walk reads past the page cap: 1,001 sessions in pages of at
    /// most 1,000 (fewer when the byte budget ends one early), the cursor
    /// ending the walk. A session read on page 1 and trashed before page 2
    /// shifts nothing (r1-r3 shape: a write between pages).
    #[tokio::test]
    async fn a_cursor_walk_reads_past_the_page_cap_and_a_removal_shifts_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = indexed_catalog(dir.path(), 1001).await;
        let ids = |rows: &[SessionSummary]| rows.iter().map(|s| s.session.id).collect::<Vec<_>>();
        let first = SessionBrowseQuery { limit: 1000, ..Default::default() };
        let page1 = catalog.sessions_browse(&first).await.unwrap();
        assert_eq!(page1.total, 1001);
        assert!(!page1.rows.is_empty() && page1.rows.len() <= 1000);
        let mut read: Vec<Uuid> = ids(&page1.rows);
        set_trashed(&catalog, read[0], true).await;
        let mut after = page1.next.clone();
        while after.is_some() {
            let page = SessionBrowseQuery { after: after.clone(), ..first.clone() };
            let page = catalog.sessions_browse(&page).await.unwrap();
            assert_eq!(page.total, 1000);
            read.extend(ids(&page.rows));
            after = page.next;
        }
        let unique: BTreeSet<Uuid> = read.iter().copied().collect();
        assert_eq!((read.len(), unique.len()), (1001, 1001), "each session read once");
        let bad = SessionBrowseQuery { after: Some("nope".into()), ..first };
        assert!(catalog.sessions_browse(&bad).await.is_err(), "an unknown cursor is refused");
    }

    /// The byte budget ends a page early: 300 sessions with 4 KiB notes, read
    /// with limit 1,000. Each reply stays within the budget; between pages a
    /// read session and an unread one are trashed. The walk reads every
    /// session listed throughout exactly once, in the order of one walk in
    /// pages of 10, short of the budget.
    #[tokio::test]
    async fn a_walk_of_long_rows_stays_within_the_budget_and_loses_no_session() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = indexed_catalog(dir.path(), 300).await;
        {
            let mut writer = catalog.writer().await.unwrap();
            sqlx::query("UPDATE sessions SET notes = printf('%s %s', id, ?1)")
                .bind("n".repeat(4096))
                .execute(&mut *writer)
                .await
                .unwrap();
            drop(writer);
        }
        let (mut order, mut after) = (Vec::new(), None);
        loop {
            let query = SessionBrowseQuery { after, limit: 10, ..Default::default() };
            let page = catalog.sessions_browse(&query).await.unwrap();
            assert_eq!(page.rows.len(), 10, "pages of 10 fit the budget");
            order.extend(page.rows.iter().map(|s| s.session.id));
            after = page.next;
            if after.is_none() {
                break;
            }
        }
        assert_eq!(order.len(), 300);

        let (mut read, mut after, mut pages, mut removed) = (Vec::new(), None, 0, BTreeSet::new());
        loop {
            let query = SessionBrowseQuery { after, limit: 1000, ..Default::default() };
            let page = catalog.sessions_browse(&query).await.unwrap();
            let bytes = serde_json::to_vec(&page).unwrap().len();
            assert!(bytes <= crate::MAX_REPLY_BYTES, "page {pages}: {bytes} bytes");
            assert!(page.rows.iter().all(|s| s.session.notes.is_some()));
            pages += 1;
            read.extend(page.rows.iter().map(|s| s.session.id));
            after = page.next;
            if after.is_none() {
                break;
            }
            let unread = *order.iter().rev().find(|id| !read.contains(id)).unwrap();
            for gone in [read[0], unread] {
                if removed.insert(gone) {
                    set_trashed(&catalog, gone, true).await;
                }
            }
        }
        assert!(pages > 1, "the budget ends a page of 300 long rows early");
        let unique: BTreeSet<Uuid> = read.iter().copied().collect();
        assert_eq!(unique.len(), read.len(), "a session read twice");
        let kept = |ids: &[Uuid]| -> Vec<Uuid> {
            ids.iter().copied().filter(|id| !removed.contains(id)).collect()
        };
        assert_eq!(kept(&read), kept(&order), "each session listed throughout, once, in order");
    }

    // The walk uses `crate::test_support`, which is built on unix only
    // (`lib.rs`), so the walk and its test are unix-only too.
    /// How a browse walk reads its next page.
    #[cfg(unix)]
    #[derive(Clone, Copy, Debug)]
    enum Pager {
        Keyset,
        /// The control: a fresh read skipped by the count read so far.
        Offset,
    }

    /// Read the next page of `query` the way `pager` does, into `read_ids`.
    /// Returns whether another page follows.
    #[cfg(unix)]
    async fn read_page(
        catalog: &Catalog,
        pager: Pager,
        query: &SessionBrowseQuery,
        after: &mut Option<String>,
        read_ids: &mut Vec<Uuid>,
    ) -> bool {
        match pager {
            Pager::Keyset => {
                let page = SessionBrowseQuery { after: after.clone(), ..query.clone() };
                let page = catalog.sessions_browse(&page).await.unwrap();
                read_ids.extend(page.rows.iter().map(|s| s.session.id));
                *after = page.next;
                after.is_some()
            }
            Pager::Offset => {
                let fresh = SessionBrowseQuery {
                    limit: u32::try_from(read_ids.len()).unwrap() + query.limit,
                    ..query.clone()
                };
                let read = catalog.sessions_browse(&fresh).await.unwrap();
                let page: Vec<Uuid> =
                    read.rows.iter().skip(read_ids.len()).map(|s| s.session.id).collect();
                let more = page.len() == usize::try_from(query.limit).unwrap();
                read_ids.extend(page);
                more
            }
        }
    }

    /// One seeded walk under `sort`: sessions trashed (removed) and put back
    /// (inserted, ahead of or behind the cursor) between pages. Returns why it
    /// broke the contract, or `None`: each session listed for the whole walk
    /// read exactly once, none read twice.
    #[cfg(unix)]
    async fn walk(pager: Pager, seed: u64, sort: SessionSort) -> Option<String> {
        let mut rng = crate::test_support::Rng(seed);
        let dir = tempfile::tempdir().unwrap();
        let size = 20 + rng.below(25);
        let catalog = indexed_catalog(dir.path(), size).await;
        let all: Vec<Uuid> = catalog
            .sessions_browse(&SessionBrowseQuery::default())
            .await
            .unwrap()
            .rows
            .iter()
            .map(|s| s.session.id)
            .collect();
        let (mut shown, mut hidden) = (Vec::new(), Vec::new());
        for id in all {
            if rng.below(3) == 0 {
                set_trashed(&catalog, id, true).await;
                hidden.push(id);
            } else {
                shown.push(id);
            }
        }
        let stable: BTreeSet<Uuid> = shown.iter().copied().collect();
        let mut removed = BTreeSet::new();
        let limit = 1 + u32::try_from(rng.below(6)).unwrap();
        let query = SessionBrowseQuery { sort, limit, ..Default::default() };
        let mut read_ids: Vec<Uuid> = Vec::new();
        let mut after = None;
        loop {
            let more = read_page(&catalog, pager, &query, &mut after, &mut read_ids).await;
            if !more {
                break;
            }
            for _ in 0..rng.below(4) {
                if rng.below(2) == 0 && !hidden.is_empty() {
                    let back = hidden.swap_remove(rng.below(hidden.len()));
                    set_trashed(&catalog, back, false).await;
                    shown.push(back);
                } else if !shown.is_empty() {
                    let gone = shown.swap_remove(rng.below(shown.len()));
                    set_trashed(&catalog, gone, true).await;
                    removed.insert(gone);
                    hidden.push(gone);
                }
            }
        }
        let unique: BTreeSet<Uuid> = read_ids.iter().copied().collect();
        if unique.len() != read_ids.len() {
            return Some(format!("seed {seed} {sort:?}: a session read twice"));
        }
        let missed = stable.difference(&removed).find(|id| !unique.contains(id));
        missed.map(|id| format!("seed {seed} {sort:?}: {id} listed throughout, never read"))
    }

    /// The keyset contract under random interleavings, over the default order
    /// and a descending column; the offset control breaks it on the same seeds.
    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "PR-justified: the seeded campaign, 80 catalogs; nightly (heavy.yml), the queue runs the witness of a removal and a put-back before the cursor"]
    async fn a_browse_walk_reads_each_session_listed_throughout_exactly_once() {
        let sorts = [
            SessionSort::default(),
            SessionSort { column: SessionSortColumn::Filter, descending: true },
        ];
        let (mut keyset, mut offset) = (Vec::new(), Vec::new());
        for seed in 1..=20 {
            for sort in sorts {
                keyset.extend(walk(Pager::Keyset, seed, sort).await);
                offset.extend(walk(Pager::Offset, seed, sort).await);
            }
        }
        assert!(keyset.is_empty(), "{keyset:?}");
        assert!(!offset.is_empty(), "the offset control keeps the contract on every seed");
    }

    /// Four sessions in pages of one. After page 1 its row is trashed (removed
    /// before the cursor); after page 2 it is put back (inserted before the
    /// cursor). Returns the ids read and the whole order.
    #[cfg(unix)]
    async fn witness_walk(pager: Pager, sort: SessionSort) -> (Vec<Uuid>, Vec<Uuid>) {
        let dir = tempfile::tempdir().unwrap();
        let catalog = indexed_catalog(dir.path(), 4).await;
        let query = SessionBrowseQuery { sort, limit: 1, ..Default::default() };
        let whole = SessionBrowseQuery { limit: 100, ..query.clone() };
        let order: Vec<Uuid> = catalog
            .sessions_browse(&whole)
            .await
            .unwrap()
            .rows
            .iter()
            .map(|s| s.session.id)
            .collect();
        assert_eq!(order.len(), 4);
        let (mut read, mut after) = (Vec::new(), None);
        // Bounded, so a cursor that never advances fails the test, not hangs it.
        for page in 0..order.len() + 2 {
            let more = read_page(&catalog, pager, &query, &mut after, &mut read).await;
            match page {
                0 => set_trashed(&catalog, order[0], true).await,
                1 => set_trashed(&catalog, order[0], false).await,
                _ => {}
            }
            if !more {
                break;
            }
        }
        (read, order)
    }

    /// The keyset cursor reads each session listed throughout exactly once when
    /// the row it just read is removed and later put back; the offset control
    /// skips a row, under both the default order and a descending column.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_browse_walk_reads_each_session_listed_throughout_once_across_a_removal_and_put_back() {
        let sorts = [
            SessionSort::default(),
            SessionSort { column: SessionSortColumn::Filter, descending: true },
        ];
        for sort in sorts {
            let (keyset, order) = witness_walk(Pager::Keyset, sort).await;
            assert_eq!(keyset, order, "{sort:?}: the keyset walk");
            let (offset, order) = witness_walk(Pager::Offset, sort).await;
            assert_ne!(offset, order, "{sort:?}: the offset control keeps the contract");
        }
    }

    #[tokio::test]
    async fn a_browse_reads_one_snapshot_across_a_dismissing_write() {
        one_snapshot_across(
            "INSERT INTO issue_dismissals (fingerprint, dismissed_at) \
             SELECT ?2, '2026-12-10T00:00:00Z' WHERE ?1 IS NOT NULL",
        )
        .await;
    }

    fn facts_of(keys: &[(Uuid, &str)]) -> Facts {
        Facts {
            rigs: Vec::new(),
            rig_of: HashMap::new(),
            key_of: keys
                .iter()
                .map(|(id, key)| (*id, KeyParts::of(&CaptureKey((*key).into()), None)))
                .collect(),
            text: HashMap::new(),
            needs_calibration: HashSet::new(),
            needs_review: HashSet::new(),
            standing: session_filters::Standing::default(),
            issued: HashSet::new(),
            own_severity: HashMap::new(),
            member_severity: HashMap::new(),
            dismissed: HashSet::new(),
            quality_live: HashMap::new(),
            quality_trashed: HashMap::new(),
        }
    }

    #[test]
    fn an_unknown_night_filter_or_exposure_sorts_last_both_ways() {
        let (known, unknown) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let facts = facts_of(&[
            (known, "light|filter=Ha|exposure_s=300|night=2026-09-01"),
            (unknown, "light"),
        ]);
        let summaries = HashMap::new();
        let keys = SortKeys { facts: &facts, summaries: &summaries };
        for column in
            [SessionSortColumn::Night, SessionSortColumn::Filter, SessionSortColumn::Exposure]
        {
            for descending in [false, true] {
                let sort = SessionSort { column, descending };
                let mut ids: Vec<(SortKey, Uuid)> = [unknown, known]
                    .into_iter()
                    .map(|id| (keys.key(SessionGroup::None, sort, id), id))
                    .collect();
                ids.sort_by(compare_keys);
                let ids: Vec<Uuid> = ids.into_iter().map(|(_, id)| id).collect();
                assert_eq!(ids, [known, unknown], "{column:?} descending {descending}");
            }
        }
    }

    /// Core derives session issues over the default scope only
    /// (`session_issue_sources`), so a superseded session the browse lists
    /// carries no issue.
    #[tokio::test]
    async fn a_superseded_session_carries_no_issue() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = indexed_catalog(dir.path(), 2).await;
        let listed = catalog.list_sessions(&SessionQuery::default()).await.unwrap();
        let s = listed[0].session.id;
        {
            let mut writer = catalog.writer().await.unwrap();
            sqlx::query(
                "UPDATE assets SET quality = 'usable', quality_basis = NULL WHERE session_id = ?1",
            )
            .bind(s.to_string())
            .execute(&mut *writer)
            .await
            .unwrap();
            drop(writer);
        }
        let issued = catalog.sessions_browse(&SessionBrowseQuery::default()).await.unwrap();
        assert_eq!(issued.facets.with_issues, 1);
        {
            let mut writer = catalog.writer().await.unwrap();
            let lineage: i64 = sqlx::query_scalar(
                "INSERT INTO session_lineage (correction_id, cause, grouping_revision, \
                 predecessors, successors, moved_assets, created_at) VALUES \
                 ('c', 'correction', 1, '[]', '[]', '[]', '2026-12-10T00:00:00Z') RETURNING id",
            )
            .fetch_one(&mut *writer)
            .await
            .unwrap();
            sqlx::query("UPDATE sessions SET superseded_by = ?1 WHERE id = ?2")
                .bind(lineage)
                .bind(s.to_string())
                .execute(&mut *writer)
                .await
                .unwrap();
            drop(writer);
        }
        let sources = catalog.session_issue_sources(UnusedProbe).await.unwrap();
        assert!(sources.changed_frames.is_empty(), "core raises no issue for it");
        let query = SessionBrowseQuery { include_superseded: true, ..Default::default() };
        let all = catalog.sessions_browse(&query).await.unwrap();
        assert_eq!(all.total, 2, "the superseded session is listed");
        assert_eq!(all.facets.with_issues, 0);
        let issued = SessionBrowseQuery { with_issues: true, ..query };
        assert_eq!(catalog.sessions_browse(&issued).await.unwrap().total, 0);
    }

    /// EQB-SC-01: 5 000 light sessions over 6 rigs, each with a confirmed
    /// Target, so every session is in the review queue; one read with a rig
    /// facet, a search and Group by Rig returns one page in under 500 ms.
    /// The budget is for a release build; a debug build takes about 0.7 s.
    #[tokio::test]
    #[cfg_attr(
        debug_assertions,
        ignore = "EQB-SC-01 times a release build: cargo test --release -p persistence_library five_thousand"
    )]
    async fn five_thousand_sessions_browse_within_500_ms() {
        use platevault_model::{AssociationState, Equipment, Provenance, TargetCandidate};
        let dir = tempfile::tempdir().unwrap();
        let catalog = indexed_catalog(dir.path(), 5000).await;
        let mut listed = Vec::new();
        for offset in (0..5000).step_by(1000) {
            let page = SessionQuery { offset, limit: 1000, ..Default::default() };
            listed.extend(catalog.list_sessions(&page).await.unwrap());
        }
        assert_eq!(listed.len(), 5000);
        let mut rigs = Vec::new();
        for index in 0..6 {
            let rig = Equipment {
                id: Uuid::new_v4(),
                name: format!("Rig {index}"),
                camera: None,
                telescope: None,
                focal_length_mm: None,
                pixel_size_um: None,
                sensor_width_px: None,
                sensor_height_px: None,
                color_kind: None,
                decision_revision: 0,
                state: AssociationState::Confirmed,
                provenance: Provenance::User,
            };
            rigs.push(catalog.save_equipment(&rig, None).await.unwrap().id);
        }
        for (index, chunk) in listed.chunks(5000 / 6 + 1).enumerate() {
            let expected: Vec<crate::ExpectedSession> = chunk
                .iter()
                .map(|s| crate::ExpectedSession {
                    session_id: s.session.id,
                    grouping_revision: s.session.grouping_revision,
                    decision_revision: s.session.decision_revision,
                })
                .collect();
            catalog.confirm_equipment(&expected, rigs[index]).await.unwrap();
        }
        let target = TargetCandidate {
            id: Uuid::new_v4(),
            designation: "NGC 7000".into(),
            aliases: Vec::new(),
            common_name: None,
            object_type: "nebula".into(),
            coordinates: None,
            provenance: Provenance::User,
            provider_id: None,
            angular_size: None,
            catalogues: Vec::new(),
        };
        let target = catalog.save_target(&target, None).await.unwrap().candidate.id;
        // Confirming the rig moved each session's decision revision on by one.
        let expected: Vec<crate::ExpectedSession> = listed
            .iter()
            .map(|s| crate::ExpectedSession {
                session_id: s.session.id,
                grouping_revision: s.session.grouping_revision,
                decision_revision: s.session.decision_revision + 1,
            })
            .collect();
        catalog.associate_target(&expected, target).await.unwrap();
        let query = SessionBrowseQuery {
            rig: Some(RigFacet { equipment_ids: rigs[..3].to_vec(), include_no_rig: true }),
            search: Some("f1".into()),
            group: SessionGroup::Rig,
            limit: 100,
            ..Default::default()
        };
        catalog.sessions_browse(&query).await.unwrap();
        let reviewed =
            SessionBrowseQuery { status: Some(SessionFilter::NeedsReview), ..query.clone() };
        // The default night sort, then Frames and Availability, which
        // summarize every match before the page is cut; then the Needs review
        // status, whose rows and count share one queue.
        let mut reads: Vec<(SessionSortColumn, SessionBrowseQuery)> =
            [SessionSortColumn::Night, SessionSortColumn::Frames, SessionSortColumn::Availability]
                .into_iter()
                .map(|column| {
                    let sort = SessionSort { column, descending: false };
                    (column, SessionBrowseQuery { sort, ..query.clone() })
                })
                .collect();
        reads.push((SessionSortColumn::Night, reviewed));
        for (column, query) in reads {
            let started = std::time::Instant::now();
            let browse = catalog.sessions_browse(&query).await.unwrap();
            let elapsed = started.elapsed();
            let status = query.status;
            assert_eq!(browse.rows.len(), 100, "{column:?} {status:?}");
            assert!(browse.total > 100, "{column:?} {status:?}");
            assert_eq!(browse.facets.status.needs_review, browse.facets.status.all);
            assert!(elapsed.as_millis() < 500, "{column:?} {status:?} browse took {elapsed:?}");
        }
    }

    /// Gives each session a note of `notes[i % len]` bytes and a capture key
    /// whose filter is `keys[i % len]` characters of a shared prefix (at
    /// least 30, the length at which r7's cut cursor tied them) and the index. Returns the sessions
    /// in Filter-ascending order.
    async fn shape(catalog: &Catalog, notes: &[usize], keys: &[usize]) -> Vec<Uuid> {
        let mut reader = catalog.reader().await.unwrap();
        let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM sessions ORDER BY id")
            .fetch_all(&mut *reader)
            .await
            .unwrap();
        drop(reader);
        let mut filters = Vec::new();
        let mut writer = catalog.writer().await.unwrap();
        for (n, id) in ids.iter().enumerate() {
            let filter = format!("{}{n:04}", "f".repeat(keys[n % keys.len()].max(30)));
            let key = format!("k|night=2026-09-18|filter={filter}|exposure_s=60");
            sqlx::query("UPDATE sessions SET notes = ?1, capture_key = ?2 WHERE id = ?3")
                .bind("n".repeat(notes[n % notes.len()]))
                .bind(key)
                .bind(id)
                .execute(&mut *writer)
                .await
                .unwrap();
            filters.push((filter, parse_uuid(id).unwrap()));
        }
        drop(writer);
        filters.sort();
        filters.into_iter().map(|(_, id)| id).collect()
    }

    /// A whole walk under `query`, from its own `after`: each session read,
    /// and each page's rows, reply bytes and cursor bytes.
    async fn walk_pages(
        catalog: &Catalog,
        query: &SessionBrowseQuery,
    ) -> (Vec<Uuid>, Vec<(usize, usize, usize)>) {
        let (mut read, mut pages, mut after) = (Vec::new(), Vec::new(), query.after.clone());
        loop {
            let page = SessionBrowseQuery { after, ..query.clone() };
            let page = catalog.sessions_browse(&page).await.unwrap();
            let bytes = serde_json::to_vec(&page).unwrap().len();
            pages.push((page.rows.len(), bytes, page.next.as_ref().map_or(0, String::len)));
            read.extend(page.rows.iter().map(|s| s.session.id));
            after = page.next;
            assert!(pages.len() < 10_000, "the walk does not end");
            if after.is_none() {
                return (read, pages);
            }
        }
    }

    fn filter_sort() -> SessionSort {
        SessionSort { column: SessionSortColumn::Filter, descending: false }
    }

    /// r6 review: 75 sessions whose filter and capture key are 4.5 KB each
    /// give a 9 KB cursor. Whatever the row size, so wherever the byte budget
    /// cuts the page, the reply with its cursor stays within the cap and the
    /// walk reads every session once in order.
    #[tokio::test]
    async fn a_page_with_a_nine_kb_cursor_stays_within_the_cap() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = indexed_catalog(dir.path(), 75).await;
        for step in 0..14 {
            let note = 2500 + step * 331;
            let order = shape(&catalog, &[note], &[4500]).await;
            let query =
                SessionBrowseQuery { sort: filter_sort(), limit: 1000, ..Default::default() };
            let (read, pages) = walk_pages(&catalog, &query).await;
            assert_eq!(read, order, "note {note}: each session once, in order");
            assert!(pages.len() > 1, "note {note}: the budget ends a page early");
            for (rows, bytes, cursor) in pages {
                assert!(bytes <= crate::MAX_REPLY_BYTES, "note {note}: {rows} rows, {bytes} bytes");
                assert!(cursor < 20_000, "note {note}: a {cursor} byte cursor");
            }
        }
    }

    /// A row larger than the whole budget goes alone on its own page, and the
    /// walk moves on past it.
    #[tokio::test]
    async fn a_row_over_the_budget_goes_alone_and_the_walk_moves_on() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = indexed_catalog(dir.path(), 6).await;
        let order = shape(&catalog, &[100, 100, 600_000], &[40]).await;
        let query = SessionBrowseQuery { sort: filter_sort(), limit: 1000, ..Default::default() };
        let (read, pages) = walk_pages(&catalog, &query).await;
        assert_eq!(read, order);
        let huge: Vec<_> = pages.iter().filter(|p| p.1 > crate::MAX_REPLY_BYTES).collect();
        assert_eq!(huge.len(), 2, "two rows are over the budget");
        assert!(huge.iter().all(|p| p.0 == 1), "each goes alone");
    }

    /// The shared 24-character prefix of the r7 probe filters: 23 ASCII
    /// characters and a 4-byte one, so a 24-character cut ties them all.
    const PREFIX: &str = "abcdefghijklmnopqrstuvw\u{1F52D}";

    /// One session's sort values in the paging fixtures.
    #[derive(Clone, Debug)]
    struct Row {
        id: Uuid,
        filter: String,
        night: String,
    }

    impl Row {
        fn capture_key(&self) -> String {
            format!("k|night={}|filter={}|exposure_s=60", self.night, self.filter)
        }
    }

    /// The spec's total order for `sort` (group None) over fixture rows, whose
    /// `date_basis` is one value: the column, then newest night, then the
    /// capture key, then the id. Written apart from the browse, as the oracle.
    fn model_cmp(a: &Row, b: &Row, sort: SessionSort) -> std::cmp::Ordering {
        let column = match sort.column {
            SessionSortColumn::Filter => a.filter.cmp(&b.filter),
            SessionSortColumn::Night => a.night.cmp(&b.night),
            other => unreachable!("no model for {other:?}"),
        };
        let column = if sort.descending { column.reverse() } else { column };
        column
            .then_with(|| b.night.cmp(&a.night))
            .then_with(|| a.capture_key().cmp(&b.capture_key()))
            .then_with(|| a.id.cmp(&b.id))
    }

    fn model_order(rows: &[Row], sort: SessionSort) -> Vec<Row> {
        let mut rows = rows.to_vec();
        rows.sort_by(|a, b| model_cmp(a, b, sort));
        rows
    }

    /// Writes `row`'s sort values and the shared `date_basis`.
    async fn put_row(catalog: &Catalog, row: &Row) {
        let mut writer = catalog.writer().await.unwrap();
        sqlx::query("UPDATE sessions SET capture_key = ?1, date_basis = ?2 WHERE id = ?3")
            .bind(row.capture_key())
            .bind("2026-09-18T22:00:00")
            .bind(row.id.to_string())
            .execute(&mut *writer)
            .await
            .unwrap();
        drop(writer);
    }

    /// The catalog's sessions, by id, given `values` (filter suffix, night).
    async fn rows_of(catalog: &Catalog, values: &[(&str, &str)]) -> Vec<Row> {
        let mut reader = catalog.reader().await.unwrap();
        let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM sessions ORDER BY id")
            .fetch_all(&mut *reader)
            .await
            .unwrap();
        drop(reader);
        assert_eq!(ids.len(), values.len());
        ids.iter()
            .zip(values)
            .map(|(id, (suffix, night))| Row {
                id: parse_uuid(id).unwrap(),
                filter: format!("{PREFIX}{suffix}"),
                night: (*night).to_owned(),
            })
            .collect()
    }

    /// A write between the first two pages of a walk.
    #[derive(Clone, Copy, Debug)]
    enum Change {
        /// Trash the listed row at this index of the fixture.
        Remove(usize),
        /// Put the hidden row back.
        PutBack(usize),
        /// Move the row's filter and night to the low (`false`) or high end.
        Edit(usize, bool),
    }

    /// One walk: the fixture `rows` with `hidden` trashed, a first page of
    /// `limit` under `sort`, then `change`, then the rest of the walk from the
    /// first page's cursor. The walk must hold the first page's rows, then
    /// exactly the rows listed after the write whose key is strictly after the
    /// first page's last row as it was read (the anchor's key), in order. So a
    /// row listed and unchanged throughout is read once; a removed row, the
    /// anchor included, moves nothing; a row put back or edited is read on
    /// this walk only if its new key is after the anchor's. Returns why the
    /// walk broke that, or `None`.
    async fn walk_with_change(
        catalog: &Catalog,
        rows: &[Row],
        hidden: Option<usize>,
        sort: SessionSort,
        limit: u32,
        change: Change,
    ) -> Option<String> {
        let case = format!("{sort:?} limit {limit} hidden {hidden:?} {change:?}");
        for (index, row) in rows.iter().enumerate() {
            put_row(catalog, row).await;
            set_trashed(catalog, row.id, hidden == Some(index)).await;
        }
        let mut listed: Vec<Row> = (0..rows.len())
            .filter(|index| hidden != Some(*index))
            .map(|index| rows[index].clone())
            .collect();
        let query = SessionBrowseQuery { sort, limit, ..Default::default() };
        let first = catalog.sessions_browse(&query).await.unwrap();
        let page: Vec<Uuid> = first.rows.iter().map(|s| s.session.id).collect();
        let expected: Vec<Uuid> =
            model_order(&listed, sort).iter().take(page.len()).map(|r| r.id).collect();
        if page != expected || page.len() != usize::try_from(limit).unwrap() {
            return Some(format!("{case}: first page {page:?}, expected {expected:?}"));
        }
        let anchor = listed.iter().find(|r| r.id == *page.last().unwrap()).unwrap().clone();
        let Some(cursor) = first.next else {
            return Some(format!("{case}: no cursor after a short first page"));
        };
        let changed = match change {
            Change::Remove(index) => {
                set_trashed(catalog, rows[index].id, true).await;
                listed.retain(|r| r.id != rows[index].id);
                rows[index].id
            }
            Change::PutBack(index) => {
                set_trashed(catalog, rows[index].id, false).await;
                listed.push(rows[index].clone());
                rows[index].id
            }
            Change::Edit(index, high) => {
                let row = listed.iter_mut().find(|r| r.id == rows[index].id).unwrap();
                let (suffix, night) = if high { ("z", "2026-09-30") } else { ("0", "2026-08-01") };
                row.filter = format!("{PREFIX}{suffix}");
                row.night = night.to_owned();
                put_row(catalog, row).await;
                row.id
            }
        };
        let resume = SessionBrowseQuery { after: Some(cursor), ..query };
        let (rest, _) = walk_pages(catalog, &resume).await;
        let expected: Vec<Uuid> = model_order(&listed, sort)
            .into_iter()
            .filter(|r| model_cmp(r, &anchor, sort) == std::cmp::Ordering::Greater)
            .map(|r| r.id)
            .collect();
        if rest != expected {
            return Some(format!("{case}: rest {rest:?}, expected {expected:?}"));
        }
        // The contract on its own terms: each row listed and unchanged for
        // the whole walk is read exactly once.
        let read: Vec<Uuid> = page.iter().chain(&rest).copied().collect();
        let unchanged =
            rows.iter().enumerate().filter(|(index, r)| hidden != Some(*index) && changed != r.id);
        for (_, row) in unchanged {
            let times = read.iter().filter(|id| **id == row.id).count();
            if times != 1 {
                return Some(format!("{case}: {} read {times} times", row.id));
            }
        }
        None
    }

    /// The fixture: filters share [`PREFIX`] and tie in pairs, nights tie in
    /// pairs, so every sort has ties broken by later keys.
    const FIXTURE: [(&str, &str); 6] = [
        ("a", "2026-09-01"),
        ("b", "2026-09-02"),
        ("c", "2026-09-03"),
        ("b", "2026-09-01"),
        ("a", "2026-09-03"),
        ("c", "2026-09-02"),
    ];

    /// Every write of [`Change`] between the first two pages, for each sort,
    /// first-page size and hidden row given. Returns each broken case.
    async fn mutation_matrix(hidden: &[Option<usize>], limits: &[u32]) -> Vec<String> {
        let dir = tempfile::tempdir().unwrap();
        let catalog = indexed_catalog(dir.path(), FIXTURE.len()).await;
        let rows = rows_of(&catalog, &FIXTURE).await;
        let sorts = [SessionSortColumn::Filter, SessionSortColumn::Night]
            .into_iter()
            .flat_map(|column| [false, true].map(|descending| SessionSort { column, descending }));
        let mut broken = Vec::new();
        for sort in sorts {
            for &hide in hidden {
                for &limit in limits {
                    let mut changes = Vec::new();
                    for index in 0..rows.len() {
                        if hide == Some(index) {
                            changes.push(Change::PutBack(index));
                        } else {
                            changes.extend([
                                Change::Remove(index),
                                Change::Edit(index, false),
                                Change::Edit(index, true),
                            ]);
                        }
                    }
                    for change in changes {
                        let walk = walk_with_change(&catalog, &rows, hide, sort, limit, change);
                        broken.extend(walk.await);
                    }
                }
            }
        }
        broken
    }

    /// Removing, putting back or editing any row between two pages, the
    /// anchor included, before or after it, skips no row listed and unchanged
    /// throughout and reads none twice. The default run: no row or one hidden,
    /// first pages of 1 and 3.
    #[tokio::test]
    async fn a_write_between_pages_skips_and_repeats_nothing() {
        let broken = mutation_matrix(&[None, Some(2)], &[1, 3]).await;
        assert!(broken.is_empty(), "{} broken: {broken:#?}", broken.len());
    }

    /// [`a_write_between_pages_skips_and_repeats_nothing`] over every hidden
    /// row and every first-page size.
    #[tokio::test]
    #[ignore = "the full matrix: cargo test -p persistence_library -- --ignored every_write"]
    async fn every_write_between_pages_skips_and_repeats_nothing() {
        let hidden: Vec<Option<usize>> =
            std::iter::once(None).chain((0..FIXTURE.len()).map(Some)).collect();
        let broken = mutation_matrix(&hidden, &[1, 2, 3, 4]).await;
        assert!(broken.is_empty(), "{} broken: {broken:#?}", broken.len());
    }

    /// The r7 probes, resumed from the saved cursor. Skip: nights Sep 1, 2 and
    /// 3 on filters a, b and c; the first row read is trashed. Repeat: one
    /// night; the second row of a page of two is trashed. In both directions
    /// the rest of the walk is exactly the rows after the trashed one.
    #[tokio::test]
    async fn a_trashed_anchor_resumes_exactly_after_its_key() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = indexed_catalog(dir.path(), 3).await;
        let probes: [(&[(&str, &str)], u32); 2] = [
            (&[("a", "2026-09-01"), ("b", "2026-09-02"), ("c", "2026-09-03")], 1),
            (&[("a", "2026-09-18"), ("b", "2026-09-18"), ("c", "2026-09-18")], 2),
        ];
        for (values, limit) in probes {
            let rows = rows_of(&catalog, values).await;
            for descending in [false, true] {
                let sort = SessionSort { column: SessionSortColumn::Filter, descending };
                for row in &rows {
                    put_row(&catalog, row).await;
                    set_trashed(&catalog, row.id, false).await;
                }
                let order: Vec<Uuid> = model_order(&rows, sort).iter().map(|r| r.id).collect();
                let query = SessionBrowseQuery { sort, limit, ..Default::default() };
                let first = catalog.sessions_browse(&query).await.unwrap();
                let page: Vec<Uuid> = first.rows.iter().map(|s| s.session.id).collect();
                let cut = usize::try_from(limit).unwrap();
                assert_eq!(page, order[..cut], "{values:?} {descending}");
                set_trashed(&catalog, order[cut - 1], true).await;
                let resume = SessionBrowseQuery { after: first.next, ..query };
                let (rest, _) = walk_pages(&catalog, &resume).await;
                assert_eq!(rest, order[cut..], "{values:?} descending {descending}");
            }
        }
    }

    /// A cursor of another key shape, or the r7 cut form, is refused.
    #[tokio::test]
    async fn a_cursor_of_another_shape_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = indexed_catalog(dir.path(), 3).await;
        let query = SessionBrowseQuery { sort: filter_sort(), limit: 1, ..Default::default() };
        let cursor = catalog.sessions_browse(&query).await.unwrap().next.unwrap();
        let descending = SessionSort { descending: true, ..filter_sort() };
        let other =
            SessionBrowseQuery { sort: descending, after: Some(cursor.clone()), ..query.clone() };
        assert!(catalog.sessions_browse(&other).await.is_err(), "another sort's cursor");
        let cut = format!("{}{}", cursor.trim_end_matches('}'), ",\"h\":\"00\"}");
        let cut = SessionBrowseQuery { after: Some(cut), ..query };
        assert!(catalog.sessions_browse(&cut).await.is_err(), "the r7 cut form");
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig {
            cases: 12,
            failure_persistence: None,
            ..proptest::prelude::ProptestConfig::default()
        })]

        /// Random row sizes and key lengths, a random page limit, sort and
        /// group: no reply of more than one row passes the cap, no cursor
        /// passes its bound, and the walk reads every session once, in the
        /// order of a walk in pages of one.
        #[test]
        fn a_walk_stays_within_the_cap_and_loses_nothing(
            notes in proptest::collection::vec(0usize..40_000, 1..8),
            keys in proptest::collection::vec(0usize..6_000, 1..8),
            sessions in 3usize..30,
            limit in 1u32..1000,
            column in proptest::sample::select(vec![
                SessionSortColumn::Filter,
                SessionSortColumn::Session,
                SessionSortColumn::Night,
            ]),
            descending in proptest::bool::ANY,
            group in proptest::sample::select(vec![SessionGroup::None, SessionGroup::Night]),
        ) {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            runtime.block_on(async {
                let dir = tempfile::tempdir().unwrap();
                let catalog = indexed_catalog(dir.path(), sessions).await;
                let order = shape(&catalog, &notes, &keys).await;
                let sort = SessionSort { column, descending };
                let query = SessionBrowseQuery { sort, group, limit, ..Default::default() };
                let (read, pages) = walk_pages(&catalog, &query).await;
                for (rows, bytes, _) in pages {
                    assert!(rows == 1 || bytes <= crate::MAX_REPLY_BYTES, "{rows} rows, {bytes} bytes");
                }
                let singly = SessionBrowseQuery { limit: 1, ..query };
                let (control, _) = walk_pages(&catalog, &singly).await;
                assert_eq!(read, control, "the walk matches a walk in pages of one");
                let unique: BTreeSet<Uuid> = read.iter().copied().collect();
                assert_eq!(unique, order.iter().copied().collect::<BTreeSet<_>>());
                assert_eq!(read.len(), unique.len());
                if column == SessionSortColumn::Filter && group == SessionGroup::None {
                    let expected: Vec<Uuid> = if descending {
                        order.iter().rev().copied().collect()
                    } else {
                        order.clone()
                    };
                    assert_eq!(read, expected, "in Filter order");
                }
            });
        }
    }
}

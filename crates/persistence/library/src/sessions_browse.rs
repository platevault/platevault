// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The Sessions browse read (spec 073 EQB-FR-03..07, -10, -11, -16): one
//! page of sessions with the matched-set total, group totals and every facet
//! count, all from one read transaction. A session's rig is its confirmed
//! equipment association only (EQB-FR-05, -20); nothing here is stored.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use platevault_model::{CalibrationNeed, CaptureKey, Issue, IssueKind, IssueOwner, SessionFraming};
use serde::{Deserialize, Serialize};
use sqlx::sqlite::SqliteConnection;
use sqlx::{Connection, Row};
use uuid::Uuid;

use super::{
    admission, calibration, from_json, issues, listed_sessions, load_session_row, parse_uuid,
    session_filters, summarize_rows, Catalog, Members, Result, SessionFilter, SessionSummary,
    MAX_PAGE,
};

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
    #[serde(default)]
    pub search: Option<String>,
    #[serde(default)]
    pub sort: SessionSort,
    #[serde(default)]
    pub group: SessionGroup,
    pub offset: u32,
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

/// The Status facet's five options' counts.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct StatusCounts {
    pub all: u64,
    pub needs_target: u64,
    pub not_in_any_project: u64,
    pub needs_calibration: u64,
    pub trashed: u64,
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

/// Every facet count; each leaves out only its own narrowing (EQB-FR-04).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct SessionFacets {
    pub status: StatusCounts,
    pub rig: Vec<RigCount>,
    pub with_issues: u64,
}

/// A Sessions browse page.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct SessionBrowse {
    pub rows: Vec<SessionSummary>,
    pub total: u64,
    pub groups: Vec<GroupTotal>,
    pub facets: SessionFacets,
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
    let facts = Facts::read(&mut tx, &live, &trashed).await?;
    let rig = query.rig.clone().filter(RigFacet::narrows);
    let search = query.search.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let search = search.map(str::to_lowercase);
    let narrow = Narrowing { rig: rig.as_ref(), with_issues: query.with_issues, search };

    let status = status_counts(&mut tx, &facts, &live, &trashed, &narrow).await?;
    let selected = match query.status {
        Some(SessionFilter::Trashed) => &trashed,
        _ => &live,
    };
    let members = status_members(&mut tx, &facts, query.status, selected.clone()).await?;
    let unrigged = Narrowing { rig: None, ..narrow.clone() };
    let mut rig_counts: Vec<RigCount> = facts
        .rigs
        .iter()
        .map(|(id, name)| RigCount {
            equipment_id: Some(*id),
            name: Some(name.clone()),
            count: count(&members, |s| {
                unrigged.holds(&facts, s) && facts.rig(s).is_some_and(|r| r.equipment_id == *id)
            }),
        })
        .collect();
    rig_counts.push(RigCount {
        equipment_id: None,
        name: None,
        count: count(&members, |s| unrigged.holds(&facts, s) && facts.rig(s).is_none()),
    });
    let issued = Narrowing { with_issues: true, ..narrow.clone() };
    let with_issues = count(&members, |s| issued.holds(&facts, s));

    let order: HashMap<Uuid, usize> =
        selected.iter().enumerate().map(|(index, id)| (*id, index)).collect();
    let mut matched: Vec<Uuid> = members.into_iter().filter(|s| narrow.holds(&facts, *s)).collect();
    let summary_member = Members::of(query.status);
    let sort_by_summary = matches!(
        query.sort.column,
        SessionSortColumn::Frames
            | SessionSortColumn::Availability
            | SessionSortColumn::Provisional
    );
    let mut summaries: HashMap<Uuid, SessionSummary> = HashMap::new();
    if sort_by_summary {
        summaries = summarize(&mut tx, &matched, summary_member).await?;
    }
    let keys = SortKeys { facts: &facts, order: &order, summaries: &summaries };
    matched.sort_by(|a, b| keys.compare(query.group, query.sort, *a, *b));
    let groups = group_totals(&facts, query.group, &matched);
    let total = u64::try_from(matched.len()).unwrap_or(u64::MAX);
    let limit = if query.limit == 0 { MAX_PAGE } else { query.limit.min(MAX_PAGE) };
    let page: Vec<Uuid> = matched
        .into_iter()
        .skip(usize::try_from(query.offset).unwrap_or(usize::MAX))
        .take(usize::try_from(limit).unwrap_or(usize::MAX))
        .collect();
    let rows = if sort_by_summary {
        page.iter().filter_map(|id| summaries.remove(id)).collect()
    } else {
        let mut by_id = summarize(&mut tx, &page, summary_member).await?;
        page.iter().filter_map(|id| by_id.remove(id)).collect()
    };
    tx.rollback().await?;
    Ok(SessionBrowse {
        rows,
        total,
        groups,
        facets: SessionFacets { status, rig: rig_counts, with_issues },
    })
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
    let counted = |ids: Vec<Uuid>| count(&ids, |s| narrow.holds(facts, s));
    let all = counted(live.to_vec());
    let trashed = counted(trashed.to_vec());
    let needs_target =
        status_members(conn, facts, Some(SessionFilter::NeedsTarget), live.to_vec()).await?;
    let not_in_any_project =
        status_members(conn, facts, Some(SessionFilter::NotInAnyProject), live.to_vec()).await?;
    let needs_calibration =
        status_members(conn, facts, Some(SessionFilter::NeedsCalibration), live.to_vec()).await?;
    Ok(StatusCounts {
        all,
        needs_target: counted(needs_target),
        not_in_any_project: counted(not_in_any_project),
        needs_calibration: counted(needs_calibration),
        trashed,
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
    with_issues: bool,
    search: Option<String>,
}

impl Narrowing<'_> {
    fn holds(&self, facts: &Facts, id: Uuid) -> bool {
        if let Some(rig) = self.rig {
            if !rig.holds(facts.rig(id)) {
                return false;
            }
        }
        if self.with_issues && !facts.issued.contains(&id) {
            return false;
        }
        match &self.search {
            Some(text) => facts.text.get(&id).is_some_and(|haystack| haystack.contains(text)),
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
    text: HashMap<Uuid, String>,
    needs_calibration: HashSet<Uuid>,
    /// Sessions with a session issue that is not dismissed.
    issued: HashSet<Uuid>,
}

impl Facts {
    async fn read(conn: &mut SqliteConnection, live: &[Uuid], trashed: &[Uuid]) -> Result<Self> {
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
        let rows = sqlx::query("SELECT id, capture_key, framing FROM sessions")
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
            let parts = KeyParts::of(&key, framing.as_ref());
            let mut haystack = parts.values.join(" ");
            if let Some(label) = framing_label(framing.as_ref()) {
                haystack.push(' ');
                haystack.push_str(&label);
            }
            if let Some(rig) = rig_of.get(&id) {
                haystack.push(' ');
                haystack.push_str(&rig.name);
            }
            text.insert(id, haystack.to_lowercase());
            key_of.insert(id, parts);
        }
        let dismissed = issues::dismissals(conn).await?;
        let mut needs_calibration = HashSet::new();
        let mut issued = HashSet::new();
        for &id in live {
            let needs = calibration::session_needs(conn, id).await?;
            if !needs.is_empty() {
                needs_calibration.insert(id);
            }
            let pins = needs
                .iter()
                .filter(|need| matches!(need, CalibrationNeed::PinDrift { .. }))
                .count();
            let changed = admission::read_intake(conn, id).await?.changed_frames;
            let open = |kind, count: u64| {
                count > 0 && !dismissed.contains(&session_issue(kind, id, count).fingerprint)
            };
            if open(IssueKind::PinDrift, u64::try_from(pins).unwrap_or(u64::MAX))
                || open(IssueKind::Drift, changed)
            {
                issued.insert(id);
            }
        }
        Ok(Self { rigs, rig_of, key_of, text, needs_calibration, issued })
    }

    fn rig(&self, id: Uuid) -> Option<&SessionRig> {
        self.rig_of.get(&id)
    }
}

/// The session issue core's issue list raises (`Library::issues`).
fn session_issue(kind: IssueKind, id: Uuid, count: u64) -> Issue {
    Issue::new(kind, IssueOwner::Session { id }, Some(id), count, None, None)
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
            values,
        }
    }
}

struct SortKeys<'a> {
    facts: &'a Facts,
    order: &'a HashMap<Uuid, usize>,
    summaries: &'a HashMap<Uuid, SessionSummary>,
}

impl SortKeys<'_> {
    fn compare(
        &self,
        group: SessionGroup,
        sort: SessionSort,
        a: Uuid,
        b: Uuid,
    ) -> std::cmp::Ordering {
        self.group(group, a, b)
            .then_with(|| self.column(sort, a, b))
            .then_with(|| self.default_order(a, b))
            .then_with(|| a.cmp(&b))
    }

    fn parts(&self, id: Uuid) -> Option<&KeyParts> {
        self.facts.key_of.get(&id)
    }

    fn night(&self, id: Uuid) -> Option<&str> {
        self.parts(id).and_then(|p| p.night.as_deref())
    }

    /// Newest night first, an unknown night last; ties by listing order.
    fn default_order(&self, a: Uuid, b: Uuid) -> std::cmp::Ordering {
        last_none(self.night(a), self.night(b), true).then_with(|| {
            self.order.get(&a).unwrap_or(&usize::MAX).cmp(self.order.get(&b).unwrap_or(&usize::MAX))
        })
    }

    /// Group order: newest night first, or rig name then id with No rig last.
    fn group(&self, group: SessionGroup, a: Uuid, b: Uuid) -> std::cmp::Ordering {
        match group {
            SessionGroup::None => std::cmp::Ordering::Equal,
            SessionGroup::Night => last_none(self.night(a), self.night(b), true),
            SessionGroup::Rig => self.rig_order(a, b, false),
        }
    }

    fn rig_order(&self, a: Uuid, b: Uuid, descending: bool) -> std::cmp::Ordering {
        let key = |id| self.facts.rig(id).map(|rig| (rig.name.as_str(), rig.equipment_id));
        last_none(key(a), key(b), descending)
    }

    fn column(&self, sort: SessionSort, a: Uuid, b: Uuid) -> std::cmp::Ordering {
        let flip = |ordering: std::cmp::Ordering| {
            if sort.descending {
                ordering.reverse()
            } else {
                ordering
            }
        };
        let (pa, pb) = (self.parts(a), self.parts(b));
        let filter = |p: Option<&KeyParts>| p.and_then(|p| p.filter.clone());
        let exposure = |p: Option<&KeyParts>| p.and_then(|p| p.exposure);
        let summary = |id| self.summaries.get(&id);
        match sort.column {
            SessionSortColumn::Night => flip(self.night(a).cmp(&self.night(b))),
            SessionSortColumn::Filter => flip(filter(pa).cmp(&filter(pb))),
            SessionSortColumn::Exposure => flip(exposure(pa).total_cmp_opt(exposure(pb))),
            SessionSortColumn::Session => flip(
                self.night(a)
                    .cmp(&self.night(b))
                    .then_with(|| filter(pa).cmp(&filter(pb)))
                    .then_with(|| exposure(pa).total_cmp_opt(exposure(pb)))
                    .then_with(|| pa.map(|p| p.ordinal).cmp(&pb.map(|p| p.ordinal))),
            ),
            SessionSortColumn::Frames => {
                flip(summary(a).map(|s| s.capture_count).cmp(&summary(b).map(|s| s.capture_count)))
            }
            SessionSortColumn::Availability => flip(
                summary(a)
                    .map(|s| format!("{:?}", s.availability))
                    .cmp(&summary(b).map(|s| format!("{:?}", s.availability))),
            ),
            SessionSortColumn::Provisional => {
                flip(summary(a).map(|s| s.provisional).cmp(&summary(b).map(|s| s.provisional)))
            }
            SessionSortColumn::Rig => self.rig_order(a, b, sort.descending),
        }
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

trait TotalCmpOpt {
    fn total_cmp_opt(self, other: Self) -> std::cmp::Ordering;
}

impl TotalCmpOpt for Option<f64> {
    fn total_cmp_opt(self, other: Self) -> std::cmp::Ordering {
        match (self, other) {
            (Some(a), Some(b)) => a.total_cmp(&b),
            (a, b) => a.is_some().cmp(&b.is_some()),
        }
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

    #[tokio::test]
    async fn a_browse_reads_one_snapshot_across_a_dismissing_write() {
        one_snapshot_across(
            "INSERT INTO issue_dismissals (fingerprint, dismissed_at) \
             SELECT ?2, '2026-12-10T00:00:00Z' WHERE ?1 IS NOT NULL",
        )
        .await;
    }
}

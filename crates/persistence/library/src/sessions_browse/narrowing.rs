// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

/// The narrowings besides Status.
#[derive(Clone)]
pub(super) struct Narrowing<'a> {
    pub(super) rig: Option<&'a RigFacet>,
    pub(super) ids: Option<&'a HashSet<Uuid>>,
    pub(super) with_issues: bool,
    /// Severity and whether Library counts a session is a member of count.
    pub(super) severity: Option<(IssueSeverity, bool)>,
    pub(super) dismissed: bool,
    pub(super) quality: Option<Quality>,
    /// Read the Trashed copies' quality states, not the live ones'.
    pub(super) trashed: bool,
    pub(super) search: Option<String>,
}

impl Narrowing<'_> {
    pub(super) fn holds(&self, facts: &Facts, id: Uuid) -> bool {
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
pub(super) struct Facts {
    /// Every saved rig, by name then id.
    pub(super) rigs: Vec<(Uuid, String)>,
    pub(super) rig_of: HashMap<Uuid, SessionRig>,
    pub(super) key_of: HashMap<Uuid, KeyParts>,
    /// Lower-cased capture-key values, framing label and rig name.
    /// Each searchable field, lowercased, kept apart.
    pub(super) text: HashMap<Uuid, Vec<String>>,
    pub(super) needs_calibration: HashSet<Uuid>,
    /// Live sessions in the review queue ([`session_filters::review_set`]),
    /// read once for the Status count and the selected rows.
    pub(super) needs_review: HashSet<Uuid>,
    /// Which live sessions have a Target or are in a Project, read once for
    /// every Status count and the selected rows.
    pub(super) standing: session_filters::Standing,
    /// Sessions with a session-owned issue that is not dismissed.
    pub(super) issued: HashSet<Uuid>,
    /// Severities of each session's own issues that are not dismissed.
    pub(super) own_severity: HashMap<Uuid, BTreeSet<IssueSeverity>>,
    /// Severities of the Library counts each session is a member of, not dismissed.
    pub(super) member_severity: HashMap<Uuid, BTreeSet<IssueSeverity>>,
    /// Sessions holding a dismissed issue, own or a Library count's.
    pub(super) dismissed: HashSet<Uuid>,
    /// Each session's quality states over its live copies, and over its Trashed ones.
    pub(super) quality_live: HashMap<Uuid, HashSet<Quality>>,
    pub(super) quality_trashed: HashMap<Uuid, HashSet<Quality>>,
}

impl Facts {
    /// `issue_scope` is the default Sessions listing core derives session
    /// issues over (`Catalog::session_issue_sources`).
    pub(super) async fn read(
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
    pub(super) fn has_severity(&self, id: Uuid, severity: IssueSeverity, library: bool) -> bool {
        let has = |map: &HashMap<Uuid, BTreeSet<IssueSeverity>>| {
            map.get(&id).is_some_and(|set| set.contains(&severity))
        };
        has(&self.own_severity) || (library && has(&self.member_severity))
    }

    pub(super) fn rig(&self, id: Uuid) -> Option<&SessionRig> {
        self.rig_of.get(&id)
    }
}

/// The session issue core's issue list raises (`Library::issues`).
pub(super) fn session_issue(kind: IssueKind, id: Uuid, count: u64) -> Issue {
    Issue::new(kind, IssueOwner::Session { id }, Some(id), count, None, None)
}

/// What the issue narrowings read of each session in the issue scope.
pub(super) struct IssueFacts {
    pub(super) issued: HashSet<Uuid>,
    pub(super) own_severity: HashMap<Uuid, BTreeSet<IssueSeverity>>,
    pub(super) member_severity: HashMap<Uuid, BTreeSet<IssueSeverity>>,
    pub(super) dismissed: HashSet<Uuid>,
}

impl IssueFacts {
    /// The session-owned issues and the Library counts each session is a
    /// member of, split by `dismissals` (the rule of `Library::issues`).
    pub(super) fn read(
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
pub(super) fn framing_label(framing: Option<&SessionFraming>) -> Option<String> {
    let framing = framing?;
    match &framing.label {
        Some(label) => Some(label.clone()),
        None if framing.ordinal > 1 => Some(format!("framing {}", framing.ordinal)),
        None => None,
    }
}

/// Every session's confirmed rig, named as it is now.
pub(super) async fn confirmed_rigs(
    conn: &mut SqliteConnection,
) -> Result<HashMap<Uuid, SessionRig>> {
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

/// [`session_rig`] for each of `session_ids` in one query; a session with no
/// confirmed rig is absent.
pub async fn session_rigs(
    conn: &mut SqliteConnection,
    session_ids: &[Uuid],
) -> Result<HashMap<Uuid, SessionRig>> {
    let rows = sqlx::query(
        "SELECT a.session_id, e.id, e.name FROM associations a \
         JOIN equipment e ON e.id = a.equipment_id \
         WHERE a.session_id IN (SELECT value FROM json_each(?1)) \
         AND a.kind = 'equipment' AND a.state = 'confirmed'",
    )
    .bind(crate::to_json(&session_ids.iter().map(ToString::to_string).collect::<Vec<_>>())?)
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

/// The capture-key parts sorting and grouping read.
pub(super) struct KeyParts {
    pub(super) night: Option<String>,
    pub(super) filter: Option<String>,
    pub(super) exposure: Option<f64>,
    pub(super) ordinal: u32,
    /// The listing order's own keys (`date_basis` newest first, then the key).
    pub(super) date_basis: Option<String>,
    pub(super) key: String,
    /// Every decoded key value, for search.
    pub(super) values: Vec<String>,
}

impl KeyParts {
    pub(super) fn of(key: &CaptureKey, framing: Option<&SessionFraming>) -> Self {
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
pub(super) enum Part {
    Text(String),
    Number(u64),
}

impl Part {
    pub(super) fn number(value: f64) -> Self {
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
pub(super) type SortKey = Vec<(Option<Part>, bool)>;

/// The browse's total order: the key's values in turn, then the session id.
pub(super) fn compare_keys(a: &(SortKey, Uuid), b: &(SortKey, Uuid)) -> std::cmp::Ordering {
    key_order(&a.0, &b.0).then_with(|| a.1.cmp(&b.1))
}

/// The order of two keys, their session ids aside.
pub(super) fn key_order(a: &SortKey, b: &SortKey) -> std::cmp::Ordering {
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
pub(super) struct Cursor {
    #[serde(rename = "k")]
    pub(super) key: SortKey,
    #[serde(rename = "i")]
    pub(super) id: Uuid,
}

pub(super) fn encode_cursor(row: &(SortKey, Uuid)) -> String {
    let cursor = Cursor { key: row.0.clone(), id: row.1 };
    serde_json::to_string(&cursor).unwrap_or_default()
}

/// The cursor's tuple. `shape` is the direction of each value of the query's
/// key; a cursor of another shape (another sort or group, or the r7 cut form)
/// is refused. shortcut: only the shape is checked, not the query that made
/// the cursor, so one reused under another query of the same shape seeks to
/// an arbitrary place; add a query tag if a client ever reuses cursors.
pub(super) fn decode_cursor(cursor: &str, shape: &[bool]) -> Result<(SortKey, Uuid)> {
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

pub(super) struct SortKeys<'a> {
    pub(super) facts: &'a Facts,
    pub(super) summaries: &'a HashMap<Uuid, SessionSummary>,
}

impl SortKeys<'_> {
    /// The group, then the sort column, then the default order.
    pub(super) fn key(&self, group: SessionGroup, sort: SessionSort, id: Uuid) -> SortKey {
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

    pub(super) fn parts(&self, id: Uuid) -> Option<&KeyParts> {
        self.facts.key_of.get(&id)
    }

    pub(super) fn night(&self, id: Uuid) -> Option<&str> {
        self.parts(id).and_then(|p| p.night.as_deref())
    }
}

/// `a` against `b`, `descending` reversing the order of known values; a
/// `None` comes last in both directions.
pub(super) fn last_none<T: Ord>(
    a: Option<T>,
    b: Option<T>,
    descending: bool,
) -> std::cmp::Ordering {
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
pub(super) fn group_totals(
    facts: &Facts,
    group: SessionGroup,
    matched: &[Uuid],
) -> Vec<GroupTotal> {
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

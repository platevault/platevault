// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Grouping: the supplied pure callback a regroup runs inside its transaction.

#[allow(clippy::wildcard_imports)]
use super::*;

/// The capture grouping a regroup runs inside its transaction. It must be
/// pure and deterministic over its inputs: every asset belongs to exactly
/// one returned candidate.
///
/// A plain `FnMut(&[Asset]) -> GroupingResult` is a grouping that reads the
/// assets alone and ignores the standing sessions; intake's grouping keeps
/// each standing session's members in it (D-W107).
pub trait Grouping {
    /// Group `assets`. `standing` are the current sessions among them, each
    /// with its members whose evidence this regroup did not change.
    fn group(&mut self, assets: &[Asset], standing: &[StandingSession]) -> GroupingResult;

    /// Indices of `assets` in capture order, the order `group` assigns frames
    /// in. A session's name and notes follow its first frame in this order
    /// (LIB-FR-28). The default, for a grouping with no capture order, is
    /// ascending asset id.
    fn capture_order(&self, assets: &[&Asset]) -> Vec<usize> {
        let mut order: Vec<usize> = (0..assets.len()).collect();
        order.sort_by_key(|&index| assets[index].id);
        order
    }
}

impl<F> Grouping for F
where
    F: FnMut(&[Asset]) -> GroupingResult,
{
    fn group(&mut self, assets: &[Asset], _standing: &[StandingSession]) -> GroupingResult {
        self(assets)
    }
}

/// `before` holds the changed assets as they were before this change, so a
/// session's first frame is the one it had when its name and notes were set.
pub async fn regroup<G>(
    conn: &mut SqliteConnection,
    changed: &BTreeSet<Uuid>,
    before: &BTreeMap<Uuid, Asset>,
    grouping: &mut G,
    cause: Cause,
) -> Result<Option<Regrouped>>
where
    G: Grouping,
{
    if changed.is_empty() {
        return Ok(None);
    }
    let changed_assets = load_assets(conn, changed).await?;
    let first = checked_grouping(grouping.group(&changed_assets, &[]), changed)?;
    let mut affected: BTreeSet<Uuid> =
        current_session_of(conn, changed).await?.into_values().collect();
    for candidate in &first.sessions {
        affected.extend(current_sessions_with_key(conn, &candidate.key).await?);
    }
    regroup_sessions(conn, &affected, changed, before, grouping, cause).await
}

/// Regroup the `affected` sessions with the `changed` assets: each keeps, as
/// standing, its members this change did not touch.
pub async fn regroup_sessions<G>(
    conn: &mut SqliteConnection,
    affected: &BTreeSet<Uuid>,
    changed: &BTreeSet<Uuid>,
    before: &BTreeMap<Uuid, Asset>,
    grouping: &mut G,
    cause: Cause,
) -> Result<Option<Regrouped>>
where
    G: Grouping,
{
    let mut prior = BTreeMap::new();
    let mut standing = Vec::new();
    let mut closure = changed.clone();
    for id in affected {
        let row = load_session_row(conn, *id).await?;
        let members = current_members(conn, *id).await?;
        closure.extend(members.iter().copied());
        let unchanged: Vec<Uuid> = members.difference(changed).copied().collect();
        if !unchanged.is_empty() {
            standing.push(StandingSession {
                key: row.session.key.clone(),
                asset_ids: unchanged,
                framing: row.session.framing.clone(),
            });
        }
        prior.insert(
            *id,
            PriorSession {
                name: row.session.name,
                notes: row.session.notes,
                key: row.session.key,
                members,
                framing: row.session.framing,
                first_frame: None,
            },
        );
    }
    let closure_assets = load_assets(conn, &closure).await?;
    rank_first_frames(&mut prior, before, &closure_assets, grouping);
    let result = checked_grouping(grouping.group(&closure_assets, &standing), &closure)?;
    let old_session_of = current_session_of(conn, &closure).await?;
    let plan = plan_grouping(&prior, &old_session_of, result);
    let context =
        GroupContext { prior: &prior, old_session_of: &old_session_of, assets: &closure_assets };
    commit_plan(conn, plan, &context, cause).await
}

/// A regroup's lineage with what it did to the Projects holding the sessions
/// it replaced.
pub struct Regrouped {
    pub lineage: SessionLineage,
    pub consequences: Vec<ProjectConsequence>,
}

/// Every input asset must belong to exactly one candidate and nothing else,
/// and a candidate's framing is anchored at one of its own assets.
fn checked_grouping(result: GroupingResult, expected: &BTreeSet<Uuid>) -> Result<GroupingResult> {
    let mut seen = BTreeSet::new();
    for candidate in &result.sessions {
        if candidate.key.0.is_empty() || candidate.asset_ids.is_empty() {
            return Err(LibraryError::InvalidInput("grouping returned an empty session".into()));
        }
        if let Some(framing) = &candidate.framing {
            framing.validate()?;
            if !candidate.asset_ids.contains(&framing.anchor_asset_id) {
                return Err(LibraryError::InvalidInput(format!(
                    "grouping anchored a framing at asset {} outside its session",
                    framing.anchor_asset_id
                )));
            }
        }
        for id in &candidate.asset_ids {
            if !expected.contains(id) || !seen.insert(*id) {
                return Err(LibraryError::InvalidInput(format!(
                    "grouping returned asset {id} outside its input or twice"
                )));
            }
        }
    }
    if seen.len() != expected.len() {
        return Err(LibraryError::InvalidInput("grouping omitted input assets".into()));
    }
    Ok(result)
}

/// Keep a session id only when identical capture evidence adds previously
/// ungrouped assets; every other membership change creates successor records.
/// Sessions of one key are told apart by their framing, so a kept session is
/// the one whose members the candidate holds.
fn plan_grouping(
    prior: &BTreeMap<Uuid, PriorSession>,
    old_session_of: &HashMap<Uuid, Uuid>,
    result: GroupingResult,
) -> GroupPlan {
    let mut plan = GroupPlan::default();
    let mut kept = BTreeSet::new();
    for candidate in result.sessions {
        let members: BTreeSet<Uuid> = candidate.asset_ids.iter().copied().collect();
        let keeper = prior.iter().find(|(id, session)| {
            !kept.contains(*id)
                && session.key == candidate.key
                && !session.members.is_empty()
                && session.members.is_subset(&members)
                && members
                    .difference(&session.members)
                    .all(|asset| !old_session_of.contains_key(asset))
        });
        match keeper {
            Some((id, session)) => {
                let added = members.difference(&session.members).copied().collect();
                kept.insert(*id);
                plan.kept.push((*id, candidate, added));
            }
            None => plan.created.push(candidate),
        }
    }
    plan.superseded = prior.keys().filter(|id| !kept.contains(*id)).copied().collect();
    plan
}

/// Record each prior session's first frame, read from its members as they were
/// before the change, and rank those frames in capture order.
fn rank_first_frames<G: Grouping>(
    prior: &mut BTreeMap<Uuid, PriorSession>,
    before: &BTreeMap<Uuid, Asset>,
    current: &[Asset],
    grouping: &G,
) {
    let current: HashMap<Uuid, &Asset> = current.iter().map(|asset| (asset.id, asset)).collect();
    let firsts: Vec<(Uuid, &Asset)> = prior
        .iter()
        .filter_map(|(id, session)| {
            let members: Vec<&Asset> = session
                .members
                .iter()
                .filter_map(|member| before.get(member).or_else(|| current.get(member).copied()))
                .collect();
            let first = *grouping.capture_order(&members).first()?;
            Some((*id, members[first]))
        })
        .collect();
    let frames: Vec<&Asset> = firsts.iter().map(|(_, frame)| *frame).collect();
    for (rank, index) in grouping.capture_order(&frames).into_iter().enumerate() {
        let (id, frame) = firsts[index];
        if let Some(session) = prior.get_mut(&id) {
            session.first_frame = Some((rank, frame.id));
        }
    }
}

pub struct GroupContext<'a> {
    pub prior: &'a BTreeMap<Uuid, PriorSession>,
    pub old_session_of: &'a HashMap<Uuid, Uuid>,
    pub assets: &'a [Asset],
}

/// Calibration frames a kept session gained: calibration arrived, so the
/// sessions still waiting are matched again (LIB-FR-25).
fn calibration_frames_added<'a>(
    added: impl IntoIterator<Item = &'a BTreeSet<Uuid>>,
    assets: &[Asset],
) -> bool {
    let added: BTreeSet<&Uuid> = added.into_iter().flatten().collect();
    assets
        .iter()
        .any(|asset| added.contains(&asset.id) && asset.effective.is_light() == Some(false))
}

/// What a new session keeps and records beside its members: its frames'
/// recorded rig version and camera, and, for a light session, its
/// calibration record, matched after the commit (LIB-FR-23).
async fn record_new_session(
    conn: &mut SqliteConnection,
    id: Uuid,
    members: &BTreeSet<Uuid>,
    context: &GroupContext<'_>,
) -> Result<()> {
    let frame_sessions: Vec<Option<Uuid>> =
        members.iter().map(|asset| context.old_session_of.get(asset).copied()).collect();
    rigs::versions::inherit_successor(conn, id, &frame_sessions).await?;
    calibration::session_ingested(conn, id, members, context.assets).await
}

/// Attach the frames each kept session gained at `grouping_revision`.
/// Calibration frames among them are calibration arriving: the sessions
/// still waiting are matched again (LIB-FR-25).
async fn grow_kept_sessions(
    conn: &mut SqliteConnection,
    kept: &[(Uuid, SessionCandidate, BTreeSet<Uuid>)],
    grouping_revision: Revision,
    assets: &[Asset],
) -> Result<()> {
    for (id, _, added) in kept {
        if !added.is_empty() {
            attach_members(conn, *id, added).await?;
            sqlx::query("UPDATE sessions SET grouping_revision = ?1 WHERE id = ?2")
                .bind(db_revision(grouping_revision)?)
                .bind(id.to_string())
                .execute(&mut *conn)
                .await?;
        }
    }
    if calibration_frames_added(kept.iter().map(|(_, _, added)| added), assets) {
        calibration::calibration_arrived(conn).await?;
    }
    Ok(())
}

async fn commit_plan(
    conn: &mut SqliteConnection,
    plan: GroupPlan,
    context: &GroupContext<'_>,
    cause: Cause,
) -> Result<Option<Regrouped>> {
    for (id, candidate, _) in &plan.kept {
        // The framing's ordinal follows its anchor's capture order, which an
        // earlier framing arriving later moves on.
        sqlx::query(
            "UPDATE sessions SET provisional = ?1, date_basis = ?2, framing = ?3 WHERE id = ?4",
        )
        .bind(to_json(&candidate.provisional)?)
        .bind(candidate.date_basis.as_deref())
        .bind(candidate.framing.as_ref().map(to_json).transpose()?)
        .bind(id.to_string())
        .execute(&mut *conn)
        .await?;
    }
    let grew = plan.kept.iter().any(|(_, _, added)| !added.is_empty());
    if plan.created.is_empty() && plan.superseded.is_empty() && !grew {
        return Ok(None);
    }
    let created_at = now()?;
    let grouping_revision = next_counter(conn, "grouping_revision").await?;
    let prior_associations = associations_of(conn, &plan.superseded).await?;
    let mut successors = Vec::new();
    let mut moved = BTreeSet::new();
    for candidate in &plan.created {
        let id = Uuid::new_v4();
        let members: BTreeSet<Uuid> = candidate.asset_ids.iter().copied().collect();
        insert_session(conn, id, candidate, grouping_revision, &created_at).await?;
        attach_members(conn, id, &members).await?;
        session_edit::carry_text(conn, id, &members, &plan.superseded, context).await?;
        let mut successor = false;
        for asset in &members {
            if let Some(old) = context.old_session_of.get(asset) {
                successor |= plan.superseded.contains(old);
                if context.prior.get(old).is_some_and(|prior| moved_by(prior, candidate)) {
                    moved.insert(*asset);
                }
            }
        }
        if successor {
            successors.push(id);
        }
        let inherit = Inheritance { session_id: id, members: &members, prior: &prior_associations };
        for association in inherit.associations(context) {
            upsert_association(conn, &association, &created_at).await?;
        }
        record_new_session(conn, id, &members, context).await?;
    }
    grow_kept_sessions(conn, &plan.kept, grouping_revision, context.assets).await?;
    if plan.superseded.is_empty() {
        return Ok(None);
    }
    let lineage = SessionLineage {
        correction_id: cause.id(),
        predecessors: plan.superseded.iter().copied().collect(),
        successors,
        moved_assets: moved.into_iter().collect(),
        grouping_revision,
    };
    insert_lineage(conn, &lineage, cause, &created_at).await?;
    let consequences = project_inputs::carry_regrouped(conn, &lineage).await?;
    Ok(Some(Regrouped { lineage, consequences }))
}

/// An asset moved when its capture key or its framing's anchor changed.
fn moved_by(prior: &PriorSession, candidate: &SessionCandidate) -> bool {
    let anchor = |framing: Option<&SessionFraming>| framing.map(|framing| framing.anchor_asset_id);
    prior.key != candidate.key
        || anchor(prior.framing.as_ref()) != anchor(candidate.framing.as_ref())
}

struct Inheritance<'a> {
    session_id: Uuid,
    members: &'a BTreeSet<Uuid>,
    prior: &'a AssociationIndex,
}

impl Inheritance<'_> {
    /// A successor inherits a confirmation only when every asset shared it.
    fn associations(&self, context: &GroupContext<'_>) -> Vec<Association> {
        let basis: BTreeMap<Uuid, ObservationFingerprint> = context
            .assets
            .iter()
            .filter(|asset| self.members.contains(&asset.id))
            .map(|asset| (asset.id, asset.fingerprint.clone()))
            .collect();
        [AssociationKind::Target, AssociationKind::Equipment]
            .into_iter()
            .filter_map(|kind| self.inherited(kind, context.old_session_of, basis.clone()))
            .collect()
    }

    fn inherited(
        &self,
        kind: AssociationKind,
        old_session_of: &HashMap<Uuid, Uuid>,
        observation_basis: BTreeMap<Uuid, ObservationFingerprint>,
    ) -> Option<Association> {
        let mut first: Option<&Association> = None;
        let mut shared = true;
        let mut recorded_agrees = true;
        let mut user_decided = false;
        let mut values = BTreeSet::new();
        for asset in self.members {
            let prior = old_session_of
                .get(asset)
                .and_then(|session| self.prior.get(&(*session, kind_text(kind))));
            match prior {
                Some(association) if association.state == AssociationState::Confirmed => {
                    user_decided = true;
                    values.insert(
                        association
                            .subject_id
                            .map_or_else(|| "none".to_owned(), |id| id.to_string()),
                    );
                    let first = *first.get_or_insert(association);
                    shared &= association.subject_id == first.subject_id;
                    recorded_agrees &= association.recorded == first.recorded;
                }
                // A conflict still waiting for the user's review is carried
                // forward with its values; it never dissolves into a fresh guess.
                Some(association) if pending_inheritance(association) => {
                    user_decided = true;
                    shared = false;
                    for item in &association.evidence {
                        if let EvidenceItem::Conflict { values: pending, .. } = item {
                            values.extend(pending.iter().cloned());
                        }
                    }
                }
                _ => {
                    shared = false;
                    values.insert("unconfirmed".to_owned());
                }
            }
        }
        if !user_decided {
            return None;
        }
        if shared {
            let first = first?;
            return Some(Association {
                session_id: self.session_id,
                observation_basis,
                decision_revision: 0,
                // Predecessors that recorded different histories leave the
                // merged session's history unknown.
                recorded: if recorded_agrees { first.recorded.clone() } else { None },
                ..first.clone()
            });
        }
        Some(Association {
            session_id: self.session_id,
            kind,
            subject_id: None,
            state: AssociationState::NeedsReview,
            evidence: vec![EvidenceItem::Conflict {
                field: kind_text(kind).to_owned(),
                values: values.into_iter().collect(),
            }],
            provenance: Provenance::Inferred { rule: INHERITANCE_RULE.into() },
            observation_basis,
            decision_revision: 0,
            recorded: None,
        })
    }
}

const INHERITANCE_RULE: &str = "regroup-confirmation-inheritance";
pub const ASSESSMENT_CONFLICT_RULE: &str = "assessment-conflict";

/// A regroup conflict between user confirmations, waiting for the user's review.
fn pending_inheritance(association: &Association) -> bool {
    association.state == AssociationState::NeedsReview
        && matches!(&association.provenance, Provenance::Inferred { rule } if rule == INHERITANCE_RULE)
}

/// Rows only an explicit confirmation may replace: user confirmations and the
/// review conflicts they produced. Automatic assessments replace only automatic rows.
pub fn user_owned(association: &Association) -> bool {
    association.state == AssociationState::Confirmed || pending_inheritance(association)
}

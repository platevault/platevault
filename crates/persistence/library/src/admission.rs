// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The F4 admission contract (spec 064 LIB-FR-20/23, 065 PRJ-FR-08/09; D-W78,
//! D-W105, D-W107): a session's readiness and calibration as one catalog
//! snapshot reads them, and the rule every membership-add transaction applies
//! before it writes. Only a current, Ready session with every calibration
//! kind pinned or declined joins a group on its own rig of an open Project,
//! at the basis it was reviewed on. The rule itself is
//! [`platevault_model::admit_session`]; `project_inputs.sql` refuses the same
//! rows. "Needs calibration" is a separate queue that holds any session whose
//! calibration is unsettled, Ready or not: this contract only gates joining.

use std::collections::BTreeMap;

use platevault_model::{
    admit_session, session_blockers, AdmissionBasis, AngularSize, ApplicableQuality, Asset,
    AssociationKind, AssociationState, Availability, CaptureMetadata, InputKind, LibraryError,
    PinState, ProjectLifecycle, SessionAdmission, SessionCalibration, SessionIntake,
};
use sqlx::sqlite::{SqliteConnection, SqliteRow};
use sqlx::{Connection, Row};
use target_match::skymath::Equatorial;
use uuid::Uuid;

use std::collections::{BTreeSet, HashMap, HashSet};

use super::{
    calibration, footprint, from_json, from_text, load_assets, load_associations, load_session_row,
    logical_captures, parse_uuid, revision, scoped_members, successors_of, CaptureView, Catalog,
    Members, Result,
};

impl Catalog {
    /// One session's readiness and calibration for every Project, with the
    /// blockers that keep it out of all of them: superseded, not Ready, or
    /// calibration not settled. Suggestions show these blockers. Reads one
    /// snapshot and writes nothing.
    ///
    /// # Errors
    /// `NotFound` for an unknown session; `PersistenceFailure` for a corrupt
    /// record.
    pub async fn session_admission(&self, session_id: Uuid) -> Result<SessionAdmission> {
        let mut conn = self.reader().await?;
        admission_snapshot(&mut conn, session_id, || async {}).await
    }

    /// The full admission rule for adding `session_id` to `group_id` of
    /// `project_id`, read-only: the basis a later add must still match.
    ///
    /// # Errors
    /// `NotFound` for an unknown Project, group of that Project, or session;
    /// `Conflict` with the successors for a superseded session, and for a
    /// current basis other than `expected`; `InvalidInput` naming every other
    /// blocker.
    pub async fn check_admission(
        &self,
        project_id: Uuid,
        group_id: Uuid,
        session_id: Uuid,
        expected: Option<&AdmissionBasis>,
    ) -> Result<AdmissionBasis> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let basis =
            require_admission(&mut snapshot, project_id, group_id, session_id, expected).await?;
        snapshot.rollback().await?;
        Ok(basis)
    }
}

/// [`read_admission`] in one read transaction of its own, so the Target set,
/// rig, review and calibration it combines are one commit's. `between` runs
/// after the intake is read; production passes a no-op.
pub async fn admission_snapshot<F, Fut>(
    conn: &mut SqliteConnection,
    session_id: Uuid,
    between: F,
) -> Result<SessionAdmission>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut snapshot = conn.begin().await?;
    let intake = read_intake(&mut snapshot, session_id).await?;
    between().await;
    let admission = admission_from(&mut snapshot, intake).await?;
    snapshot.rollback().await?;
    Ok(admission)
}

/// A session's readiness, calibration, pin health and blockers in the
/// caller's snapshot.
///
/// # Errors
/// `NotFound` for an unknown session; `PersistenceFailure` for a corrupt
/// record.
pub async fn read_admission(
    conn: &mut SqliteConnection,
    session_id: Uuid,
) -> Result<SessionAdmission> {
    let intake = read_intake(conn, session_id).await?;
    admission_from(conn, intake).await
}

async fn admission_from(
    conn: &mut SqliteConnection,
    intake: SessionIntake,
) -> Result<SessionAdmission> {
    let calibration = shown_calibration(conn, intake.session_id).await?;
    let (health, offline) = calibration::read_observations(conn, &calibration).await?;
    let blockers = session_blockers(&intake, &calibration);
    Ok(SessionAdmission { intake, calibration, health, offline, blockers })
}

/// The admission rule inside the caller's transaction. A membership writer
/// calls it before inserting into `project_sessions`, with the basis the user
/// reviewed, and records the basis it returns.
///
/// # Errors
/// `NotFound` for an unknown Project, group of that Project, or session;
/// `Conflict` with the successors for a superseded session, and for a current
/// basis other than `expected`; `InvalidInput` naming every other blocker.
pub async fn require_admission(
    conn: &mut SqliteConnection,
    project_id: Uuid,
    group_id: Uuid,
    session_id: Uuid,
    expected: Option<&AdmissionBasis>,
) -> Result<AdmissionBasis> {
    let lifecycle: Option<String> =
        sqlx::query_scalar("SELECT lifecycle FROM projects WHERE id = ?1")
            .bind(project_id.to_string())
            .fetch_optional(&mut *conn)
            .await?;
    let lifecycle: ProjectLifecycle = from_text(
        &lifecycle.ok_or_else(|| LibraryError::NotFound(format!("project {project_id}")))?,
    )?;
    let group_rig: Option<String> =
        sqlx::query_scalar("SELECT rig_id FROM project_groups WHERE id = ?1 AND project_id = ?2")
            .bind(group_id.to_string())
            .bind(project_id.to_string())
            .fetch_optional(&mut *conn)
            .await?;
    let group_rig = parse_uuid(&group_rig.ok_or_else(|| {
        LibraryError::NotFound(format!("group {group_id} of project {project_id}"))
    })?)?;
    let intake = read_intake(conn, session_id).await?;
    let calibration = read_calibration(conn, session_id).await?;
    if intake.superseded {
        let row = load_session_row(conn, session_id).await?;
        return Err(LibraryError::Conflict {
            id: session_id,
            current: intake.grouping_revision,
            successors: successors_of(conn, &row).await?,
        });
    }
    let basis = admit_session(lifecycle, group_rig, &intake, &calibration)?;
    if let Some(expected) = expected.filter(|expected| **expected != basis) {
        let current = if expected.grouping_revision == basis.grouping_revision {
            basis.calibration_generation
        } else {
            basis.grouping_revision
        };
        return Err(LibraryError::Conflict { id: session_id, current, successors: Vec::new() });
    }
    Ok(basis)
}

/// The session's intake facts in the caller's snapshot.
pub async fn read_intake(conn: &mut SqliteConnection, session_id: Uuid) -> Result<SessionIntake> {
    let mut row = load_session_row(conn, session_id).await?;
    let grouping_revision = row.session.grouping_revision;
    let decision_revision = row.session.decision_revision;
    let superseded = row.superseded_by.is_some();
    let assets: Vec<Asset> = scoped_members(conn, &mut row, Members::Live).await?;
    let targets = CurrentTargets::read(conn).await?;
    let target_confirmed =
        lights_target(conn, session_id, &assets, &targets).await?.target().is_some();
    let rig_id = calibration::confirmed_equipment(conn, session_id).await?;
    let reviewed: Option<i64> =
        sqlx::query_scalar("SELECT grouping_revision FROM session_reviews WHERE session_id = ?1")
            .bind(session_id.to_string())
            .fetch_optional(&mut *conn)
            .await?;
    let review_finished = reviewed.map(revision).transpose()? == Some(grouping_revision);
    let view = CaptureView::read(conn, &[session_id], &assets).await?;
    let (mut unreviewed, mut changed) = (0_usize, 0_usize);
    for member in view.members(&assets) {
        match member.applicable_quality {
            ApplicableQuality::Unreviewed => unreviewed += 1,
            ApplicableQuality::ChangedContent { .. } => changed += 1,
            _ => {}
        }
    }
    Ok(SessionIntake {
        session_id,
        grouping_revision,
        decision_revision,
        superseded,
        target_confirmed,
        rig_id,
        review_finished,
        unreviewed_frames: u64::try_from(unreviewed).unwrap_or(u64::MAX),
        changed_frames: u64::try_from(changed).unwrap_or(u64::MAX),
    })
}

/// The Target a session's lights resolve to against the current library
/// Targets (D-W124).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TargetMatch {
    /// The user confirmed this Target; it stands whatever the geometry says.
    Confirmed(Uuid),
    /// The one current Target whose footprint holds every light's pointing.
    One(Uuid),
    /// Several current Targets hold every pointing; none is chosen.
    Ambiguous(Vec<Uuid>),
    /// No light, a light without a pointing, or no Target holding them all.
    None,
}

impl TargetMatch {
    /// The Target the session joins and prefills with: a confirmed one or the
    /// one match. Ambiguous and none need a Target.
    #[must_use]
    pub fn target(&self) -> Option<Uuid> {
        match self {
            Self::Confirmed(id) | Self::One(id) => Some(*id),
            Self::Ambiguous(_) | Self::None => None,
        }
    }
}

/// Every saved Target with a position and a footprint, read once: its stored
/// extent, else the bundled seed's, as the scan reads it
/// ([`footprint::effective_size`]).
pub struct CurrentTargets(Vec<(Uuid, Equatorial, AngularSize)>);

impl CurrentTargets {
    /// The `targets` rows in the caller's snapshot.
    ///
    /// # Errors
    /// `PersistenceFailure` for a corrupt row.
    pub async fn read(conn: &mut SqliteConnection) -> Result<Self> {
        let rows = sqlx::query(
            "SELECT id, ra_deg, dec_deg, size_major_arcmin, size_minor_arcmin, size_pa_deg \
             FROM targets WHERE frame = ?1",
        )
        .bind(footprint::ICRS_FRAME)
        .fetch_all(&mut *conn)
        .await?;
        let mut targets = Vec::with_capacity(rows.len());
        for row in rows {
            let id = parse_uuid(&row.try_get::<String, _>("id")?)?;
            let (Some(ra), Some(dec)) = (
                row.try_get::<Option<f64>, _>("ra_deg")?,
                row.try_get::<Option<f64>, _>("dec_deg")?,
            ) else {
                continue;
            };
            let Some(centre) = footprint::position(ra, dec) else { continue };
            let stored = row.try_get::<Option<f64>, _>("size_major_arcmin")?.map(|major_arcmin| {
                Ok::<_, sqlx::Error>(AngularSize {
                    major_arcmin,
                    minor_arcmin: row.try_get("size_minor_arcmin")?,
                    pa_deg: row.try_get("size_pa_deg")?,
                })
            });
            if let Some(size) = footprint::effective_size(id, stored.transpose()?) {
                targets.push((id, centre, size));
            }
        }
        Ok(Self(targets))
    }
}

/// The one rule for which Target a session's lights belong to (D-W124):
/// a user confirmation stands; otherwise the current Targets whose footprint
/// holds every light's pointing decide. Only frames whose IMAGETYP is LIGHT
/// take part: a calibration frame or one of unknown type never points a
/// session at a Target, and a session without lights has none. A stored inferred association never
/// gates or vetoes this. Admission, "Needs a Target" and Create Project's
/// prefill read only this.
#[must_use]
pub fn current_target_association(
    confirmed: Option<Uuid>,
    lights: &[CaptureMetadata],
    targets: &CurrentTargets,
) -> TargetMatch {
    if let Some(id) = confirmed {
        return TargetMatch::Confirmed(id);
    }
    let pointings: Option<Vec<Equatorial>> = lights
        .iter()
        .filter(|frame| frame.is_light() == Some(true))
        .map(|light| footprint::frame_pointing(light).map(|(_, _, pointing)| pointing))
        .collect();
    let Some(pointings) = pointings.filter(|pointings| !pointings.is_empty()) else {
        return TargetMatch::None;
    };
    let mut holding: Vec<Uuid> = targets
        .0
        .iter()
        .filter(|(_, centre, size)| {
            pointings
                .iter()
                .all(|pointing| footprint::footprint_holds(*centre, size, *pointing) == Some(true))
        })
        .map(|(id, _, _)| *id)
        .collect();
    match holding.len() {
        0 => TargetMatch::None,
        1 => TargetMatch::One(holding.remove(0)),
        _ => {
            holding.sort_unstable();
            TargetMatch::Ambiguous(holding)
        }
    }
}

/// [`current_target_association`] for a stored session: its user-confirmed
/// Target and its live lights, in the caller's snapshot.
///
/// # Errors
/// `NotFound` for an unknown session; `PersistenceFailure` for a corrupt
/// record.
pub async fn session_target(
    conn: &mut SqliteConnection,
    session_id: Uuid,
    targets: &CurrentTargets,
) -> Result<TargetMatch> {
    let mut row = load_session_row(conn, session_id).await?;
    let assets: Vec<Asset> = scoped_members(conn, &mut row, Members::Live).await?;
    lights_target(conn, session_id, &assets, targets).await
}

/// [`session_target`] for many sessions at once, in the caller's snapshot:
/// one query for the confirmed Targets and, for the sessions without one, one
/// for their members and one for those members' records, instead of three
/// reads per session. Every id of `ids` has an entry.
///
/// # Errors
/// `PersistenceFailure` for a corrupt record; `NotFound` when a member has no
/// record.
pub async fn session_targets(
    conn: &mut SqliteConnection,
    ids: &[Uuid],
    targets: &CurrentTargets,
) -> Result<HashMap<Uuid, TargetMatch>> {
    let wanted: HashSet<Uuid> = ids.iter().copied().collect();
    let rows = sqlx::query(
        "SELECT session_id, target_id FROM associations \
         WHERE kind = 'target' AND state = 'confirmed' AND target_id IS NOT NULL",
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut confirmed: HashMap<Uuid, Uuid> = HashMap::new();
    for row in &rows {
        let session = parse_uuid(&row.try_get::<String, _>("session_id")?)?;
        if wanted.contains(&session) {
            confirmed.insert(session, parse_uuid(&row.try_get::<String, _>("target_id")?)?);
        }
    }
    let mut resolved: HashMap<Uuid, TargetMatch> = HashMap::with_capacity(wanted.len());
    let mut open: HashSet<Uuid> = HashSet::new();
    for &id in &wanted {
        match confirmed.get(&id) {
            Some(&target) => {
                resolved.insert(id, TargetMatch::Confirmed(target));
            }
            None => {
                open.insert(id);
            }
        }
    }
    if open.is_empty() {
        return Ok(resolved);
    }
    let rows = sqlx::query("SELECT session_id, asset_id FROM session_members")
        .fetch_all(&mut *conn)
        .await?;
    let mut members_of: HashMap<Uuid, BTreeSet<Uuid>> = HashMap::new();
    for row in &rows {
        let session = parse_uuid(&row.try_get::<String, _>("session_id")?)?;
        if open.contains(&session) {
            let asset = parse_uuid(&row.try_get::<String, _>("asset_id")?)?;
            members_of.entry(session).or_default().insert(asset);
        }
    }
    let asset_ids: BTreeSet<Uuid> = members_of.values().flatten().copied().collect();
    let assets: HashMap<Uuid, Asset> = load_assets(conn, &asset_ids)
        .await?
        .into_iter()
        .filter(|asset| Members::Live.holds(asset))
        .map(|asset| (asset.id, asset))
        .collect();
    for id in open {
        let lights: Vec<CaptureMetadata> = members_of
            .get(&id)
            .into_iter()
            .flatten()
            .filter_map(|asset| assets.get(asset).map(|asset| asset.effective.clone()))
            .collect();
        resolved.insert(id, current_target_association(None, &lights, targets));
    }
    Ok(resolved)
}

/// The current Target of every current session that has one
/// ([`current_target_association`]), in the caller's snapshot. Coverage,
/// Target activity and marks read sessions by Target through this, never
/// through a stored inferred association.
///
/// shortcut: one association per current session on every call, O(sessions x
/// Targets); index it when libraries grow past hobby size.
///
/// # Errors
/// `PersistenceFailure` for a corrupt record.
pub async fn current_session_targets(
    conn: &mut SqliteConnection,
    targets: &CurrentTargets,
) -> Result<BTreeMap<Uuid, Uuid>> {
    let ids: Vec<String> =
        sqlx::query_scalar("SELECT id FROM sessions WHERE superseded_by IS NULL ORDER BY id")
            .fetch_all(&mut *conn)
            .await?;
    let ids: Vec<Uuid> = ids.iter().map(|id| parse_uuid(id)).collect::<Result<_>>()?;
    let matches = session_targets(conn, &ids, targets).await?;
    Ok(matches
        .into_iter()
        .filter_map(|(id, found)| found.target().map(|target| (id, target)))
        .collect())
}

async fn lights_target(
    conn: &mut SqliteConnection,
    session_id: Uuid,
    assets: &[Asset],
    targets: &CurrentTargets,
) -> Result<TargetMatch> {
    let confirmed = load_associations(conn, session_id)
        .await?
        .into_iter()
        .find(|association| {
            association.kind == AssociationKind::Target
                && association.state == AssociationState::Confirmed
        })
        .and_then(|association| association.subject_id);
    let lights: Vec<CaptureMetadata> = assets.iter().map(|asset| asset.effective.clone()).collect();
    Ok(current_target_association(confirmed, &lights, targets))
}

/// Each listed session's calibration record, read in two queries; a session
/// without one reads every kind unresolved at generation 0, as
/// [`read_calibration`] does.
pub async fn read_calibrations(
    conn: &mut SqliteConnection,
    session_ids: &[Uuid],
) -> Result<HashMap<Uuid, SessionCalibration>> {
    let mut calibrations: HashMap<Uuid, SessionCalibration> =
        session_ids.iter().map(|id| (*id, SessionCalibration::unresolved(*id))).collect();
    let rows =
        sqlx::query("SELECT session_id, generation, matching_pending FROM session_calibration")
            .fetch_all(&mut *conn)
            .await?;
    for row in &rows {
        let id = parse_uuid(&row.try_get::<String, _>("session_id")?)?;
        let Some(calibration) = calibrations.get_mut(&id) else { continue };
        calibration.generation = revision(row.try_get("generation")?)?;
        calibration.matching_pending = row.try_get::<i64, _>("matching_pending")? == 1;
    }
    let kinds = sqlx::query("SELECT session_id, kind, pin FROM session_calibration_kinds")
        .fetch_all(&mut *conn)
        .await?;
    for kind in &kinds {
        let id = parse_uuid(&kind.try_get::<String, _>("session_id")?)?;
        let Some(calibration) = calibrations.get_mut(&id) else { continue };
        set_pin(calibration, kind)?;
    }
    Ok(calibrations)
}

fn set_pin(calibration: &mut SessionCalibration, kind: &SqliteRow) -> Result<()> {
    let pin: PinState = from_json(&kind.try_get::<String, _>("pin")?)?;
    let slot = match from_text::<InputKind>(&kind.try_get::<String, _>("kind")?)? {
        InputKind::Bias => &mut calibration.bias,
        InputKind::Dark => &mut calibration.dark,
        InputKind::Flat => &mut calibration.flat,
    };
    *slot = pin;
    Ok(())
}

/// Each listed session's Changed content frames over its Live members, as
/// [`read_intake`] counts them, with one capture view for all of them.
pub async fn changed_frames(
    conn: &mut SqliteConnection,
    session_ids: &[Uuid],
) -> Result<HashMap<Uuid, u64>> {
    let wanted: HashSet<Uuid> = session_ids.iter().copied().collect();
    let wanted = candidates_for_changes(conn, wanted).await?;
    let mut changed: HashMap<Uuid, u64> = session_ids.iter().map(|id| (*id, 0)).collect();
    if wanted.is_empty() {
        return Ok(changed);
    }
    let rows = sqlx::query("SELECT session_id, asset_id FROM session_members")
        .fetch_all(&mut *conn)
        .await?;
    let mut members_of: HashMap<Uuid, BTreeSet<Uuid>> = HashMap::new();
    for row in &rows {
        let session = parse_uuid(&row.try_get::<String, _>("session_id")?)?;
        if wanted.contains(&session) {
            let asset = parse_uuid(&row.try_get::<String, _>("asset_id")?)?;
            members_of.entry(session).or_default().insert(asset);
        }
    }
    let ids: BTreeSet<Uuid> = members_of.values().flatten().copied().collect();
    let assets: HashMap<Uuid, Asset> = load_assets(conn, &ids)
        .await?
        .into_iter()
        .filter(|asset| Members::Live.holds(asset))
        .map(|asset| (asset.id, asset))
        .collect();
    let all: Vec<Asset> = assets.values().cloned().collect();
    let sessions: Vec<Uuid> = wanted.iter().copied().collect();
    let view = CaptureView::read(conn, &sessions, &all).await?;
    for &session in &sessions {
        let own: Vec<Asset> = members_of
            .get(&session)
            .into_iter()
            .flatten()
            .filter_map(|id| assets.get(id).cloned())
            .collect();
        let count = view
            .members(&own)
            .iter()
            .filter(|m| matches!(m.applicable_quality, ApplicableQuality::ChangedContent { .. }))
            .count();
        changed.insert(session, u64::try_from(count).unwrap_or(u64::MAX));
    }
    Ok(changed)
}

/// The listed sessions that can hold a Changed content capture: one of the
/// capture's copies carries a decision, so each decided copy's logical
/// capture marks its sessions. A decided copy that is Trashed or Retired is
/// followed as if live, which can only add sessions.
async fn candidates_for_changes(
    conn: &mut SqliteConnection,
    wanted: HashSet<Uuid>,
) -> Result<HashSet<Uuid>> {
    let decided: Vec<String> =
        sqlx::query_scalar("SELECT id FROM assets WHERE quality != 'unreviewed'")
            .fetch_all(&mut *conn)
            .await?;
    if decided.is_empty() {
        return Ok(HashSet::new());
    }
    let ids = decided.iter().map(|id| parse_uuid(id)).collect::<Result<BTreeSet<_>>>()?;
    let decided: Vec<Asset> = load_assets(conn, &ids)
        .await?
        .into_iter()
        .map(|mut asset| {
            asset.availability = Availability::Available;
            asset
        })
        .collect();
    let (_, copies) = logical_captures(conn, &decided).await?;
    let copies: HashSet<Uuid> = copies.values().flatten().map(|copy| copy.id).collect();
    let rows = sqlx::query("SELECT session_id, asset_id FROM session_members")
        .fetch_all(&mut *conn)
        .await?;
    let mut candidates = HashSet::new();
    for row in &rows {
        let session = parse_uuid(&row.try_get::<String, _>("session_id")?)?;
        if wanted.contains(&session)
            && copies.contains(&parse_uuid(&row.try_get::<String, _>("asset_id")?)?)
        {
            candidates.insert(session);
        }
    }
    Ok(candidates)
}

/// The session's calibration record; a session without one reads every kind
/// unresolved at generation 0.
pub async fn read_calibration(
    conn: &mut SqliteConnection,
    session_id: Uuid,
) -> Result<SessionCalibration> {
    let mut calibration = SessionCalibration::unresolved(session_id);
    let Some(row) = sqlx::query(
        "SELECT generation, matching_pending FROM session_calibration WHERE session_id = ?1",
    )
    .bind(session_id.to_string())
    .fetch_optional(&mut *conn)
    .await?
    else {
        return Ok(calibration);
    };
    calibration.generation = revision(row.try_get("generation")?)?;
    calibration.matching_pending = row.try_get::<i64, _>("matching_pending")? == 1;
    let kinds =
        sqlx::query("SELECT kind, pin FROM session_calibration_kinds WHERE session_id = ?1")
            .bind(session_id.to_string())
            .fetch_all(&mut *conn)
            .await?;
    for kind in kinds {
        set_pin(&mut calibration, &kind)?;
    }
    Ok(calibration)
}

/// The session's calibration as a read shows it: a suggestion of a master
/// whose bytes' records chose different cameras reads unresolved, so no view
/// offers its Confirm. The stored suggestion stays, and a Confirm of it is
/// refused (`CameraConflict`, astro_plan-00yon).
pub async fn shown_calibration(
    conn: &mut SqliteConnection,
    session_id: Uuid,
) -> Result<SessionCalibration> {
    let mut calibration = read_calibration(conn, session_id).await?;
    for slot in [&mut calibration.dark, &mut calibration.flat, &mut calibration.bias] {
        if let PinState::Suggested { target, .. } = slot {
            if let platevault_model::InputRef::Master { master_id, .. } = target.input {
                if calibration::camera_conflict(conn, master_id).await? {
                    *slot = PinState::Unresolved;
                }
            }
        }
    }
    Ok(calibration)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(image_type: Option<&str>, pointing: Option<(f64, f64)>) -> CaptureMetadata {
        CaptureMetadata {
            image_type: image_type.map(Into::into),
            ra_deg: pointing.map(|(ra, _)| ra),
            dec_deg: pointing.map(|(_, dec)| dec),
            ..CaptureMetadata::default()
        }
    }

    fn one_target(id: Uuid) -> CurrentTargets {
        let size = AngularSize { major_arcmin: 30.0, minor_arcmin: Some(30.0), pa_deg: None };
        CurrentTargets(vec![(id, footprint::position(314.75, 44.33).unwrap(), size)])
    }

    /// D-W124: only LIGHT frames point a session at a Target. A dark or flat
    /// with a pointing never associates, a session with no light has none,
    /// and a non-light frame without a pointing never blocks the lights.
    #[test]
    fn only_lights_take_part_in_pointing_association() {
        let id = Uuid::new_v4();
        let targets = one_target(id);
        let inside = Some((314.75, 44.33));
        let darks = [frame(Some("DARK"), inside), frame(Some("FLAT"), inside)];
        assert_eq!(current_target_association(None, &darks, &targets), TargetMatch::None);
        let unknown = [frame(None, inside)];
        assert_eq!(current_target_association(None, &unknown, &targets), TargetMatch::None);
        let mixed = [frame(Some("LIGHT"), inside), frame(Some("DARK"), None), frame(None, None)];
        assert_eq!(current_target_association(None, &mixed, &targets), TargetMatch::One(id));
        let confirmed = Uuid::new_v4();
        assert_eq!(
            current_target_association(Some(confirmed), &darks, &targets),
            TargetMatch::Confirmed(confirmed),
            "a user confirmation stands"
        );
    }
}

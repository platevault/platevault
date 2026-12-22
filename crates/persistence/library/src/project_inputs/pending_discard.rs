// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

// ── Pending changes ──────────────────────────────────────────────────────────

/// Frames of one session whose placement differs from the applied basis,
/// by the change they make.
#[derive(Default)]
pub(super) struct FrameChanges {
    included: Vec<Uuid>,
    excluded: Vec<Uuid>,
    rejected: Vec<Uuid>,
    restored: Vec<Uuid>,
}

impl FrameChanges {
    /// The capture's placement moved from the basis: the Project's own edit
    /// when its choice differs from the one the build saw, else the
    /// Library's (D-W109).
    pub(super) fn record(&mut self, key: Uuid, now: bool, own_edit: bool) {
        let list = match (own_edit, now) {
            (true, true) => &mut self.included,
            (true, false) => &mut self.excluded,
            (false, true) => &mut self.restored,
            (false, false) => &mut self.rejected,
        };
        list.push(key);
    }

    /// The held frames of `session` whose placement moved from `basis`. The
    /// Library's side of a frame awaiting a decision, set back to Unreviewed
    /// in a reopened review or changed after review, moves nothing: its
    /// session reads Needs review, and Apply waits until it is decided
    /// (D-W100, D-W140).
    pub(super) fn of(
        session: Uuid,
        held: &[ProjectCapture],
        basis: &[BasisCapture],
        live: &BTreeMap<Uuid, Asset>,
    ) -> Self {
        let mut frames = Self::default();
        for capture in held.iter().filter(|capture| capture.session_id == session) {
            let Some(was) = basis.iter().find(|was| was.capture_key == capture.capture_key) else {
                continue;
            };
            let quality = live_quality(&live_of(capture, live));
            let own_edit = capture.inclusion != was.inclusion;
            let undecided = matches!(
                quality,
                Some(ApplicableQuality::Unreviewed | ApplicableQuality::ChangedContent { .. })
            );
            if undecided && !own_edit {
                continue;
            }
            let now = capture.inclusion.admits(quality);
            if now != was.included {
                frames.record(capture.capture_key, now, own_edit);
            }
        }
        frames
    }

    /// Each non-empty list as the change it makes, by source.
    pub(super) fn push_into(
        self,
        session_id: Uuid,
        own: &mut Vec<PendingChange>,
        library: &mut Vec<PendingChange>,
    ) {
        if !self.included.is_empty() {
            own.push(PendingChange::FramesIncluded { session_id, capture_keys: self.included });
        }
        if !self.excluded.is_empty() {
            own.push(PendingChange::FramesExcluded { session_id, capture_keys: self.excluded });
        }
        if !self.rejected.is_empty() {
            library
                .push(PendingChange::LibraryRejected { session_id, capture_keys: self.rejected });
        }
        if !self.restored.is_empty() {
            library
                .push(PendingChange::LibraryRestored { session_id, capture_keys: self.restored });
        }
    }
}

pub async fn pending_changes(conn: &mut SqliteConnection, id: Uuid) -> Result<Vec<PendingChange>> {
    let desired = read_desired(conn, id).await?;
    if !desired.lifecycle.is_open() {
        return Ok(Vec::new());
    }
    let Some(applied) = installed_basis(conn, id).await? else { return Ok(Vec::new()) };
    let mut changes = changes_against(conn, &desired, &applied).await?;
    changes.extend(corrected_since_build(conn, &desired).await?);
    Ok(changes)
}

/// Each correction recorded on a held copy after the installed View's
/// build read the catalog, the latest per held frame and field, one per distinct value in a session
/// (PREP-FR-03): the Library's change, which the View carries only after
/// the next Apply. The build reads the catalog in the transaction that
/// records its manifest, so a correction recorded after `created_at` is one
/// the View doesn't carry.
/// shortcut: compares RFC 3339 wall-clock stamps; a clock set back between
/// the build and a correction hides that correction until the next Apply.
pub(super) async fn corrected_since_build(
    conn: &mut SqliteConnection,
    desired: &ProjectDesired,
) -> Result<Vec<PendingChange>> {
    let built: Option<String> = sqlx::query_scalar(
        "SELECT created_at FROM view_manifests WHERE project_id = ?1 AND state = 'installed'",
    )
    .bind(desired.project_id.to_string())
    .fetch_optional(&mut *conn)
    .await?;
    let Some(built) = built else { return Ok(Vec::new()) };
    let built = stamp(&built)?;
    let session_of: BTreeMap<Uuid, Uuid> = desired
        .captures
        .iter()
        .flat_map(|capture| capture.copies.iter().map(|copy| (copy.asset_id, capture.session_id)))
        .collect();
    let ids: Vec<String> = session_of.keys().map(Uuid::to_string).collect();
    let rows: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT asset_id, field, value, created_at FROM corrections \
         WHERE asset_id IN (SELECT value FROM json_each(?1)) ORDER BY id",
    )
    .bind(to_json(&ids)?)
    .fetch_all(&mut *conn)
    .await?;
    let mut latest: BTreeMap<(Uuid, String), Option<String>> = BTreeMap::new();
    let mut session_for: BTreeMap<Uuid, Uuid> = BTreeMap::new();
    for (asset, field, value, created_at) in rows {
        if stamp(&created_at)? <= built {
            continue;
        }
        let Some(session) = session_of.get(&parse_uuid(&asset)?) else { continue };
        let value = match from_json::<serde_json::Value>(&value)? {
            serde_json::Value::Null => None,
            serde_json::Value::String(text) => Some(text),
            other => Some(other.to_string()),
        };
        let asset = parse_uuid(&asset)?;
        session_for.insert(asset, *session);
        latest.insert((asset, field), value);
    }
    // One change per distinct corrected value in a session and field, so
    // two frames corrected to different values both show.
    let distinct: std::collections::BTreeSet<(Uuid, String, Option<String>)> = latest
        .into_iter()
        .map(|((asset, field), value)| (session_for[&asset], field, value))
        .collect();
    Ok(distinct
        .into_iter()
        .map(|(session_id, field, value)| PendingChange::ValueCorrected {
            session_id,
            field,
            value,
        })
        .collect())
}

pub(super) fn stamp(text: &str) -> Result<time::OffsetDateTime> {
    time::OffsetDateTime::parse(text, &time::format_description::well_known::Rfc3339)
        .map_err(|error| LibraryError::PersistenceFailure(format!("stamp {text}: {error}")))
}

/// The basis of the Project's installed View; `None` before its first Apply.
pub(super) async fn installed_basis(
    conn: &mut SqliteConnection,
    id: Uuid,
) -> Result<Option<ProjectBasis>> {
    let basis: Option<String> = sqlx::query_scalar(
        "SELECT basis FROM view_manifests WHERE project_id = ?1 AND state = 'installed'",
    )
    .bind(id.to_string())
    .fetch_optional(&mut *conn)
    .await?;
    basis.as_deref().map(from_json).transpose()
}

/// What a regroup carried in place of the basis sessions the Project no
/// longer holds (D-W100): by basis session, the held sessions the basis
/// lacks that now hold its captures.
pub(super) struct Carried(BTreeMap<Uuid, BTreeSet<Uuid>>);

impl Carried {
    pub(super) fn of(desired: &ProjectDesired, applied: &ProjectBasis) -> Self {
        let basis: Vec<&BasisSession> =
            applied.groups.iter().flat_map(|group| &group.sessions).collect();
        let mut carried = BTreeMap::new();
        for session in &basis {
            if desired.sessions.iter().any(|member| member.session_id == session.session_id) {
                continue;
            }
            let successors: BTreeSet<Uuid> = desired
                .captures
                .iter()
                .filter(|capture| {
                    basis.iter().all(|was| was.session_id != capture.session_id)
                        && session.captures.iter().any(|was| was.capture_key == capture.capture_key)
                })
                .map(|capture| capture.session_id)
                .collect();
            if !successors.is_empty() {
                carried.insert(session.session_id, successors);
            }
        }
        Self(carried)
    }

    /// The basis session a held session stands in for: the one a regroup
    /// carried it from, else itself.
    pub(super) fn basis_of(&self, session: Uuid) -> Uuid {
        self.0
            .iter()
            .find(|(_, successors)| successors.contains(&session))
            .map_or(session, |(basis, _)| *basis)
    }

    pub(super) fn successors(&self, basis: Uuid) -> Option<&BTreeSet<Uuid>> {
        self.0.get(&basis)
    }
}

/// `desired` with the live Library against `applied`: the Project's own
/// edits first, then the Library's. A held session a regroup carried in
/// place of a basis session is compared with that session's basis, and the
/// regroup itself is the Library's change (D-W100).
pub(super) async fn changes_against(
    conn: &mut SqliteConnection,
    desired: &ProjectDesired,
    applied: &ProjectBasis,
) -> Result<Vec<PendingChange>> {
    let keywords = match &desired.settings.keywords {
        Some(keywords) => keywords.clone(),
        None => read_workflow_settings(conn).await?.0.keywords,
    };
    let mut own = Vec::new();
    if desired.settings.mode != applied.mode {
        own.push(PendingChange::ModeSwitched { from: applied.mode, to: desired.settings.mode });
    }
    if keywords != applied.keywords {
        own.push(PendingChange::KeywordsChanged { from: applied.keywords.clone(), to: keywords });
    }
    own.extend(group_changes(desired, applied));
    let applied_sessions: BTreeMap<Uuid, (Uuid, &[BasisCapture])> = applied
        .groups
        .iter()
        .flat_map(|group| {
            group
                .sessions
                .iter()
                .map(|session| (session.session_id, (group.id, session.captures.as_slice())))
        })
        .collect();
    let carried = Carried::of(desired, applied);
    let live = live_copies(conn, desired.captures.iter()).await?;
    let mut library = Vec::new();
    for member in &desired.sessions {
        let Some((group, captures)) = applied_sessions.get(&carried.basis_of(member.session_id))
        else {
            own.push(PendingChange::SessionAdded {
                session_id: member.session_id,
                group_id: member.group_id,
            });
            continue;
        };
        if *group != member.group_id {
            own.push(PendingChange::SessionMoved {
                session_id: member.session_id,
                from_group: *group,
                to_group: member.group_id,
            });
        }
        FrameChanges::of(member.session_id, &desired.captures, captures, &live).push_into(
            member.session_id,
            &mut own,
            &mut library,
        );
    }
    for (session_id, (group, _)) in &applied_sessions {
        if let Some(successors) = carried.successors(*session_id) {
            library.push(PendingChange::SessionRegrouped {
                session_id: *session_id,
                successors: successors.iter().copied().collect(),
            });
        } else if desired.sessions.iter().all(|member| member.session_id != *session_id) {
            own.push(PendingChange::SessionRemoved { session_id: *session_id, group_id: *group });
        }
    }
    for session in applied.groups.iter().flat_map(|group| &group.sessions) {
        let held = desired.sessions.iter().any(|member| member.session_id == session.session_id);
        let standing_in: Vec<Uuid> = match carried.successors(session.session_id) {
            Some(successors) => successors.iter().copied().collect(),
            None if held => vec![session.session_id],
            None => Vec::new(),
        };
        for session_id in standing_in {
            let current = admission::read_calibration(conn, session_id).await?;
            library.extend(current.changes_since(&session.calibration));
        }
    }
    for member in &desired.sessions {
        library.extend(session_change(conn, member.session_id).await?);
    }
    own.extend(library);
    Ok(own)
}

/// The groups the Project added, renamed, marked or unmarked, and removed.
pub(super) fn group_changes(
    desired: &ProjectDesired,
    applied: &ProjectBasis,
) -> Vec<PendingChange> {
    let mut own = Vec::new();
    for group in &desired.groups {
        let Some(was) = applied.groups.iter().find(|was| was.id == group.id) else {
            own.push(PendingChange::GroupAdded { group_id: group.id, name: group.name.clone() });
            continue;
        };
        if was.name != group.name {
            own.push(PendingChange::GroupRenamed {
                group_id: group.id,
                from: was.name.clone(),
                to: group.name.clone(),
            });
        }
        if was.panel != group.panel {
            own.push(PendingChange::GroupPanelChanged { group_id: group.id, panel: group.panel });
        }
    }
    for group in &applied.groups {
        if desired.groups.iter().all(|held| held.id != group.id) {
            own.push(PendingChange::GroupRemoved { group_id: group.id, name: group.name.clone() });
        }
    }
    own
}

/// A held session the Library no longer has Ready. A frame whose bytes
/// changed after review holds the session back without being a pending
/// change (LIB-FR-09, D-W140), so only the other causes count here. A
/// session a regroup replaced is never held: its successors are, and the
/// regroup reads against the basis (D-W100).
pub(super) async fn session_change(
    conn: &mut SqliteConnection,
    session_id: Uuid,
) -> Result<Option<PendingChange>> {
    let intake = admission::read_intake(conn, session_id).await?;
    let readiness = SessionIntake { changed_frames: 0, ..intake }.readiness();
    Ok((readiness != SessionReadiness::Ready)
        .then_some(PendingChange::SessionNotReady { session_id, readiness }))
}

// ── Discard ──────────────────────────────────────────────────────────────────

/// The installed basis's sessions, each with its group.
pub(super) type BasisSessions<'a> = BTreeMap<Uuid, (Uuid, &'a BasisSession)>;

/// Put the Project's own choices back to `applied` in the order the
/// triggers allow: added sessions go, removed groups come back, moved
/// sessions go back, created groups go, every group's name, mark and
/// position return, removed sessions rejoin through admission, held frames'
/// choices return, then the input mode and keywords. Library state is only
/// read, so its changes stay pending: the successors a regroup carried in
/// place of a basis session stay, back in its group with its frames'
/// choices (D-W100).
pub(super) async fn restore_basis(
    conn: &mut SqliteConnection,
    desired: &ProjectDesired,
    applied: &ProjectBasis,
) -> Result<()> {
    let project = desired.project_id;
    let sessions: BasisSessions<'_> = applied
        .groups
        .iter()
        .flat_map(|group| {
            group.sessions.iter().map(move |session| (session.session_id, (group.id, session)))
        })
        .collect();
    let carried = Carried::of(desired, applied);
    for member in &desired.sessions {
        if !sessions.contains_key(&carried.basis_of(member.session_id)) {
            delete_member(conn, project, member.session_id).await?;
        }
    }
    for group in &applied.groups {
        if desired.groups.iter().all(|held| held.id != group.id) {
            restore_group(conn, project, group).await?;
        }
    }
    move_back(conn, desired, &sessions, &carried).await?;
    drop_created_groups(conn, desired, applied).await?;
    restore_group_names(conn, desired, applied).await?;
    for (session_id, (group, session)) in &sessions {
        if let Some(successors) = carried.successors(*session_id) {
            for successor in successors {
                let current: Vec<&ProjectCapture> = desired
                    .captures
                    .iter()
                    .filter(|capture| capture.session_id == *successor)
                    .collect();
                restore_choices(conn, project, session, &current).await?;
            }
        } else if desired.sessions.iter().any(|member| member.session_id == *session_id) {
            restore_frames(conn, project, session, &desired.captures).await?;
        } else {
            rejoin(conn, project, *group, session).await?;
        }
    }
    restore_settings(conn, desired, applied).await
}

/// A placeholder name key no group name has (names carry no control
/// character), so restored names can swap within one transaction.
pub(super) fn placeholder_key(group: Uuid) -> String {
    format!("\u{1}{group}")
}

/// A group the Project removed, back with its basis identity, rig, optics,
/// framing and position, under a placeholder name key.
pub(super) async fn restore_group(
    conn: &mut SqliteConnection,
    project: Uuid,
    group: &BasisGroup,
) -> Result<()> {
    group.optics.validate()?;
    if let Some(framing) = &group.framing {
        framing.validate()?;
    }
    require_optics_records(conn, &group.optics).await?;
    sqlx::query(
        "INSERT INTO project_groups (id, project_id, rig_id, name, name_key, panel, origin, \
         optics, framing, position, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, \
         ?10, ?11)",
    )
    .bind(group.id.to_string())
    .bind(project.to_string())
    .bind(group.rig_id.to_string())
    .bind(group.name.as_str())
    .bind(placeholder_key(group.id))
    .bind(i64::from(group.panel))
    .bind(to_text(&group.origin)?)
    .bind(to_json(&group.optics)?)
    .bind(group.framing.as_ref().map(to_json).transpose()?)
    .bind(i64::from(group.position))
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Held sessions the Project moved go back to their basis group and
/// placement, a successor a regroup carried to its predecessor's; a session
/// stays on its rig, so the move is always allowed.
pub(super) async fn move_back(
    conn: &mut SqliteConnection,
    desired: &ProjectDesired,
    sessions: &BasisSessions<'_>,
    carried: &Carried,
) -> Result<()> {
    for member in &desired.sessions {
        let Some((group, session)) = sessions.get(&carried.basis_of(member.session_id)) else {
            continue;
        };
        if member.group_id != *group || member.placement != session.placement {
            sqlx::query(
                "UPDATE project_sessions SET group_id = ?3, placement = ?4 \
                 WHERE project_id = ?1 AND session_id = ?2",
            )
            .bind(desired.project_id.to_string())
            .bind(member.session_id.to_string())
            .bind(group.to_string())
            .bind(to_text(&session.placement)?)
            .execute(&mut *conn)
            .await?;
        }
    }
    Ok(())
}

/// Groups the Project created since the View go; by now they hold no
/// session. A group with goals stays until the user removes them.
pub(super) async fn drop_created_groups(
    conn: &mut SqliteConnection,
    desired: &ProjectDesired,
    applied: &ProjectBasis,
) -> Result<()> {
    for group in &desired.groups {
        if applied.groups.iter().any(|was| was.id == group.id) {
            continue;
        }
        if has_goals(conn, group.id).await? {
            return Err(LibraryError::InvalidInput(format!(
                "group {} is new since the View and has goals; remove them before discarding",
                group.name.as_str()
            )));
        }
        sqlx::query("DELETE FROM project_groups WHERE id = ?1")
            .bind(group.id.to_string())
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

/// Every basis group's name, mosaic mark and position, in two passes so
/// two groups can swap names. A panel group with goals stays a panel.
pub(super) async fn restore_group_names(
    conn: &mut SqliteConnection,
    desired: &ProjectDesired,
    applied: &ProjectBasis,
) -> Result<()> {
    for group in &applied.groups {
        sqlx::query("UPDATE project_groups SET name_key = ?2 WHERE id = ?1")
            .bind(group.id.to_string())
            .bind(placeholder_key(group.id))
            .execute(&mut *conn)
            .await?;
    }
    for group in &applied.groups {
        let marked = desired.groups.iter().any(|held| held.id == group.id && held.panel);
        if marked && !group.panel && has_goals(conn, group.id).await? {
            return Err(LibraryError::InvalidInput(format!(
                "group {} has panel goals and stays a panel; remove them before discarding",
                group.name.as_str()
            )));
        }
        sqlx::query(
            "UPDATE project_groups SET name = ?2, name_key = ?3, panel = ?4, position = ?5 \
             WHERE id = ?1",
        )
        .bind(group.id.to_string())
        .bind(group.name.as_str())
        .bind(group.name.key())
        .bind(i64::from(group.panel))
        .bind(i64::from(group.position))
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// A session the Project removed joins again through the admission rule,
/// at the current basis, with the frames and choices the View was built
/// from. A Library change since (a regroup, a review reopened, an
/// association or calibration that no longer admits it) refuses it: that
/// is fixed at its source.
pub(super) async fn rejoin(
    conn: &mut SqliteConnection,
    project: Uuid,
    group: Uuid,
    session: &BasisSession,
) -> Result<()> {
    let basis =
        admission::require_admission(conn, project, group, session.session_id, None).await?;
    insert_member(
        conn,
        project,
        session.session_id,
        group,
        session.placement,
        session.target_id,
        &basis,
    )
    .await?;
    insert_basis_captures(conn, project, session).await
}

pub(super) async fn insert_basis_captures(
    conn: &mut SqliteConnection,
    project: Uuid,
    session: &BasisSession,
) -> Result<()> {
    for capture in &session.captures {
        insert_capture(
            conn,
            project,
            session.session_id,
            capture.capture_key,
            &capture.copies,
            capture.inclusion,
            capture.quality_when_added,
        )
        .await?;
    }
    Ok(())
}

/// A held session's frames as the basis held them: each choice back, or,
/// when the session was removed and added again since, its basis captures
/// in place of the ones it was added again with.
pub(super) async fn restore_frames(
    conn: &mut SqliteConnection,
    project: Uuid,
    session: &BasisSession,
    held: &[ProjectCapture],
) -> Result<()> {
    let current: Vec<&ProjectCapture> =
        held.iter().filter(|capture| capture.session_id == session.session_id).collect();
    let same = current.len() == session.captures.len()
        && session.captures.iter().all(|was| {
            current.iter().any(|capture| {
                capture.capture_key == was.capture_key
                    && capture.copies == was.copies
                    && capture.quality_when_added == was.quality_when_added
            })
        });
    if !same {
        sqlx::query("DELETE FROM project_captures WHERE project_id = ?1 AND session_id = ?2")
            .bind(project.to_string())
            .bind(session.session_id.to_string())
            .execute(&mut *conn)
            .await?;
        return insert_basis_captures(conn, project, session).await;
    }
    restore_choices(conn, project, session, &current).await
}

/// Each of the `current` captures back to the choice the basis `session`
/// held it with.
pub(super) async fn restore_choices(
    conn: &mut SqliteConnection,
    project: Uuid,
    session: &BasisSession,
    current: &[&ProjectCapture],
) -> Result<()> {
    for was in &session.captures {
        if current
            .iter()
            .any(|now| now.capture_key == was.capture_key && now.inclusion != was.inclusion)
        {
            write_inclusion(conn, project, was.capture_key, was.inclusion).await?;
        }
    }
    Ok(())
}

/// The input mode and keyword names the View was built with. Keywords the
/// Project resolves to the basis's stay as they are; otherwise the Project
/// follows Settings again when Settings give the basis's names, and keeps
/// the basis's names as its own when they don't.
pub(super) async fn restore_settings(
    conn: &mut SqliteConnection,
    desired: &ProjectDesired,
    applied: &ProjectBasis,
) -> Result<()> {
    restore_mode(conn, desired, applied).await?;
    restore_keywords(conn, desired, applied).await
}

pub(super) async fn restore_mode(
    conn: &mut SqliteConnection,
    desired: &ProjectDesired,
    applied: &ProjectBasis,
) -> Result<()> {
    sqlx::query("UPDATE projects SET view_mode = ?2 WHERE id = ?1")
        .bind(desired.project_id.to_string())
        .bind(to_text(&applied.mode)?)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

pub(super) async fn restore_keywords(
    conn: &mut SqliteConnection,
    desired: &ProjectDesired,
    applied: &ProjectBasis,
) -> Result<()> {
    let project = desired.project_id.to_string();
    let follow = read_workflow_settings(conn).await?.0.keywords;
    if *desired.settings.keywords.as_ref().unwrap_or(&follow) == applied.keywords {
        return Ok(());
    }
    let own = (follow != applied.keywords).then_some(&applied.keywords);
    sqlx::query("UPDATE projects SET group_keyword = ?2, panel_keyword = ?3 WHERE id = ?1")
        .bind(&project)
        .bind(own.map(|keywords| keywords.group().as_str()))
        .bind(own.map(|keywords| keywords.panel().as_str()))
        .execute(&mut *conn)
        .await?;
    Ok(())
}

// ── Discard one change ──────────────────────────────────────────────────────────

/// One Project-sourced `change` of [`Catalog::discard_project_change`] put
/// back to `applied`; the caller checked it is pending and discardable.
pub(super) async fn discard_one(
    conn: &mut SqliteConnection,
    desired: &ProjectDesired,
    applied: &ProjectBasis,
    change: &PendingChange,
) -> Result<()> {
    let project = desired.project_id;
    let carried = Carried::of(desired, applied);
    match change {
        PendingChange::SessionAdded { session_id, .. } => {
            let left = held_group(desired, *session_id)?;
            delete_member(conn, project, *session_id).await?;
            drop_group_it_created(conn, applied, left).await
        }
        PendingChange::SessionRemoved { session_id, .. } => {
            let (group, session) = basis_session(applied, *session_id)?;
            bring_back_group(conn, desired, group).await?;
            rejoin(conn, project, group.id, session).await
        }
        PendingChange::SessionMoved { session_id, .. } => {
            let (group, session) = basis_session(applied, carried.basis_of(*session_id))?;
            let left = held_group(desired, *session_id)?;
            bring_back_group(conn, desired, group).await?;
            sqlx::query(
                "UPDATE project_sessions SET group_id = ?3, placement = ?4 \
                 WHERE project_id = ?1 AND session_id = ?2",
            )
            .bind(project.to_string())
            .bind(session_id.to_string())
            .bind(group.id.to_string())
            .bind(to_text(&session.placement)?)
            .execute(&mut *conn)
            .await?;
            drop_group_it_created(conn, applied, left).await
        }
        PendingChange::FramesIncluded { session_id, capture_keys }
        | PendingChange::FramesExcluded { session_id, capture_keys } => {
            let (_, session) = basis_session(applied, carried.basis_of(*session_id))?;
            for was in session.captures.iter().filter(|was| capture_keys.contains(&was.capture_key))
            {
                write_inclusion(conn, project, was.capture_key, was.inclusion).await?;
            }
            Ok(())
        }
        PendingChange::GroupAdded { group_id, name } => {
            let held: i64 =
                sqlx::query_scalar("SELECT count(*) FROM project_sessions WHERE group_id = ?1")
                    .bind(group_id.to_string())
                    .fetch_one(&mut *conn)
                    .await?;
            if held > 0 {
                return Err(LibraryError::InvalidInput(format!(
                    "group {} still holds {held} sessions; discard their changes first",
                    name.as_str()
                )));
            }
            if has_goals(conn, *group_id).await? {
                return Err(LibraryError::InvalidInput(format!(
                    "group {} is new since the View and has goals; remove them before discarding",
                    name.as_str()
                )));
            }
            sqlx::query("DELETE FROM project_groups WHERE id = ?1")
                .bind(group_id.to_string())
                .execute(&mut *conn)
                .await?;
            Ok(())
        }
        PendingChange::GroupRemoved { group_id, .. } => {
            bring_back_group(conn, desired, basis_group(applied, *group_id)?).await
        }
        PendingChange::GroupRenamed { group_id, .. } => {
            let group = basis_group(applied, *group_id)?;
            rename(conn, project, group.id, &group.name).await
        }
        PendingChange::GroupPanelChanged { group_id, .. } => {
            let group = basis_group(applied, *group_id)?;
            if !group.panel && has_goals(conn, group.id).await? {
                return Err(LibraryError::InvalidInput(format!(
                    "group {} has panel goals and stays a panel; remove them before discarding",
                    group.name.as_str()
                )));
            }
            sqlx::query("UPDATE project_groups SET panel = ?2 WHERE id = ?1")
                .bind(group.id.to_string())
                .bind(i64::from(group.panel))
                .execute(&mut *conn)
                .await?;
            Ok(())
        }
        PendingChange::ModeSwitched { .. } => restore_mode(conn, desired, applied).await,
        PendingChange::KeywordsChanged { .. } => restore_keywords(conn, desired, applied).await,
        PendingChange::LibraryRejected { .. }
        | PendingChange::LibraryRestored { .. }
        | PendingChange::CalibrationChanged { .. }
        | PendingChange::SessionNotReady { .. }
        | PendingChange::SessionRegrouped { .. }
        | PendingChange::ValueCorrected { .. } => Err(LibraryError::InvalidInput(
            "a Library or calibration change is fixed at its source, not discarded on the Project"
                .into(),
        )),
    }
}

/// The group `session` sits in now.
pub(super) fn held_group(desired: &ProjectDesired, session: Uuid) -> Result<Uuid> {
    desired
        .sessions
        .iter()
        .find(|member| member.session_id == session)
        .map(|member| member.group_id)
        .ok_or_else(|| LibraryError::PersistenceFailure(format!("session {session} is not held")))
}

/// The framing group a discarded change put a session in goes once that
/// session has left it, unless the View's basis has it or it holds
/// sessions or goals. Only this group is looked at: another empty framing
/// group, such as one a previous discard brought back, stays.
pub(super) async fn drop_group_it_created(
    conn: &mut SqliteConnection,
    applied: &ProjectBasis,
    group: Uuid,
) -> Result<()> {
    if applied.groups.iter().any(|was| was.id == group) {
        return Ok(());
    }
    sqlx::query(
        "DELETE FROM project_groups WHERE id = ?1 AND origin = 'framing' \
         AND NOT EXISTS (SELECT 1 FROM project_sessions WHERE group_id = ?1) \
         AND NOT EXISTS (SELECT 1 FROM project_goals WHERE group_id = ?1)",
    )
    .bind(group.to_string())
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub(super) fn basis_group(applied: &ProjectBasis, group: Uuid) -> Result<&BasisGroup> {
    applied.groups.iter().find(|was| was.id == group).ok_or_else(|| {
        LibraryError::PersistenceFailure(format!("group {group} is not in the View's basis"))
    })
}

pub(super) fn basis_session(
    applied: &ProjectBasis,
    session: Uuid,
) -> Result<(&BasisGroup, &BasisSession)> {
    applied
        .groups
        .iter()
        .find_map(|group| {
            group.sessions.iter().find(|was| was.session_id == session).map(|was| (group, was))
        })
        .ok_or_else(|| {
            LibraryError::PersistenceFailure(format!(
                "session {session} is not in the View's basis"
            ))
        })
}

/// A basis group the Project removed comes back under its basis name;
/// a group the Project still has is left as it is.
pub(super) async fn bring_back_group(
    conn: &mut SqliteConnection,
    desired: &ProjectDesired,
    group: &BasisGroup,
) -> Result<()> {
    if desired.groups.iter().any(|held| held.id == group.id) {
        return Ok(());
    }
    require_free_name(conn, desired.project_id, &group.name, None).await?;
    restore_group(conn, desired.project_id, group).await?;
    sqlx::query("UPDATE project_groups SET name_key = ?2 WHERE id = ?1")
        .bind(group.id.to_string())
        .bind(group.name.key())
        .execute(&mut *conn)
        .await?;
    Ok(())
}

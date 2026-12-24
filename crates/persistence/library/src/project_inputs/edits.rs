// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

// ── Shared rules ─────────────────────────────────────────────────────────────

/// The stored `(inclusion, basis)` columns of a capture's inclusion.
pub(super) const fn inclusion_columns(inclusion: CaptureInclusion) -> (&'static str, &'static str) {
    match inclusion {
        CaptureInclusion::Included { basis: InclusionBasis::Usable } => ("included", "usable"),
        CaptureInclusion::Included { basis: InclusionBasis::Explicit } => ("included", "explicit"),
        CaptureInclusion::Excluded { basis: ExclusionBasis::Unusable } => ("excluded", "unusable"),
        CaptureInclusion::Excluded { basis: ExclusionBasis::User } => ("excluded", "user"),
    }
}

/// A capture's inclusion from its stored `(inclusion, basis)` columns.
///
/// # Errors
/// `PersistenceFailure` for columns `project_inputs.sql` refuses.
pub fn capture_inclusion(inclusion: &str, basis: &str) -> Result<CaptureInclusion> {
    match (inclusion, basis) {
        ("included", "usable") => Ok(CaptureInclusion::Included { basis: InclusionBasis::Usable }),
        ("included", "explicit") => {
            Ok(CaptureInclusion::Included { basis: InclusionBasis::Explicit })
        }
        ("excluded", "unusable") => {
            Ok(CaptureInclusion::Excluded { basis: ExclusionBasis::Unusable })
        }
        ("excluded", "user") => Ok(CaptureInclusion::Excluded { basis: ExclusionBasis::User }),
        _ => Err(LibraryError::PersistenceFailure(format!(
            "corrupt capture inclusion {inclusion}/{basis}"
        ))),
    }
}

/// A copy the Library still holds: neither Trashed nor retired.
pub(super) const fn is_live(asset: &Asset) -> bool {
    !matches!(asset.availability, Availability::Trashed | Availability::Retired)
}

/// The logical quality of a capture's live copies; `None` with none live.
#[must_use]
pub fn live_quality(live: &[&Asset]) -> Option<ApplicableQuality> {
    (!live.is_empty()).then(|| logical_quality(live))
}

/// Each of `ids` once; a repeat is refused at its position in `field`.
pub fn require_distinct(ids: impl Iterator<Item = Uuid>, what: &str, field: &str) -> Result<()> {
    let mut seen = BTreeSet::new();
    for (index, id) in ids.enumerate() {
        if !seen.insert(id) {
            return Err(LibraryError::invalid_field(
                &format!("{field}.{index}"),
                format!("{what} {id} is listed twice"),
            ));
        }
    }
    Ok(())
}

/// An edit of Project `id` at `expected`: the revision it commits. A Closing,
/// Closed or Archived Project takes no edit (PRJ-FR-25).
pub async fn begin_edit(
    conn: &mut SqliteConnection,
    id: Uuid,
    expected: Revision,
) -> Result<Revision> {
    let next = next_project_revision(conn, id, expected).await?;
    let lifecycle = read_lifecycle(conn, id).await?;
    if !lifecycle.is_open() {
        return Err(LibraryError::InvalidInput(format!(
            "project {id} is {lifecycle} and takes no edit; duplicate it to continue"
        )));
    }
    Ok(next)
}

pub(super) async fn read_lifecycle(
    conn: &mut SqliteConnection,
    id: Uuid,
) -> Result<ProjectLifecycle> {
    let lifecycle: Option<String> =
        sqlx::query_scalar("SELECT lifecycle FROM projects WHERE id = ?1")
            .bind(id.to_string())
            .fetch_optional(&mut *conn)
            .await?;
    from_text(&lifecycle.ok_or_else(|| LibraryError::NotFound(format!("project {id}")))?)
}

pub(super) async fn require_group(
    conn: &mut SqliteConnection,
    project: Uuid,
    group: Uuid,
) -> Result<Uuid> {
    let rig: Option<String> =
        sqlx::query_scalar("SELECT rig_id FROM project_groups WHERE id = ?1 AND project_id = ?2")
            .bind(group.to_string())
            .bind(project.to_string())
            .fetch_optional(&mut *conn)
            .await?;
    parse_uuid(
        &rig.ok_or_else(|| LibraryError::NotFound(format!("group {group} of project {project}")))?,
    )
}

/// The group a held session sits in.
pub(super) async fn require_held(
    conn: &mut SqliteConnection,
    project: Uuid,
    session: Uuid,
) -> Result<Uuid> {
    let group: Option<String> = sqlx::query_scalar(
        "SELECT group_id FROM project_sessions WHERE project_id = ?1 AND session_id = ?2",
    )
    .bind(project.to_string())
    .bind(session.to_string())
    .fetch_optional(&mut *conn)
    .await?;
    parse_uuid(&group.ok_or_else(|| {
        LibraryError::NotFound(format!("session {session} is not in project {project}"))
    })?)
}

/// Two groups of a Project never share a name (`project_inputs.sql`).
pub(super) async fn require_free_name(
    conn: &mut SqliteConnection,
    project: Uuid,
    name: &GroupName,
    except: Option<Uuid>,
) -> Result<()> {
    let taken: Option<String> = sqlx::query_scalar(
        "SELECT id FROM project_groups WHERE project_id = ?1 AND name_key = ?2 \
         AND id IS NOT ?3",
    )
    .bind(project.to_string())
    .bind(name.key())
    .bind(except.map(|id| id.to_string()))
    .fetch_optional(&mut *conn)
    .await?;
    match taken {
        Some(_) => Err(LibraryError::InvalidInput(format!(
            "another group of the Project is already named {}",
            name.as_str()
        ))),
        None => Ok(()),
    }
}

pub async fn insert_group(
    conn: &mut SqliteConnection,
    project: Uuid,
    group: &NewGroup,
) -> Result<()> {
    group.optics.validate()?;
    if let Some(framing) = &group.framing {
        framing.validate()?;
    }
    require_optics_records(conn, &group.optics).await?;
    require_free_name(conn, project, &group.name, None).await?;
    sqlx::query(
        "INSERT INTO project_groups (id, project_id, rig_id, name, name_key, panel, origin, \
         optics, framing, position, created_at) VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, ?7, ?8, \
         (SELECT coalesce(max(position) + 1, 0) FROM project_groups WHERE project_id = ?2), ?9)",
    )
    .bind(group.id.to_string())
    .bind(project.to_string())
    .bind(group.rig_id.to_string())
    .bind(group.name.as_str())
    .bind(group.name.key())
    .bind(to_text(&group.origin)?)
    .bind(to_json(&group.optics)?)
    .bind(group.framing.as_ref().map(to_json).transpose()?)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub(super) async fn rename(
    conn: &mut SqliteConnection,
    project: Uuid,
    group: Uuid,
    name: &GroupName,
) -> Result<()> {
    require_free_name(conn, project, name, Some(group)).await?;
    sqlx::query("UPDATE project_groups SET name = ?2, name_key = ?3 WHERE id = ?1")
        .bind(group.to_string())
        .bind(name.as_str())
        .bind(name.key())
        .execute(&mut *conn)
        .await?;
    Ok(())
}

pub(super) async fn move_sessions(
    conn: &mut SqliteConnection,
    project: Uuid,
    sessions: &[Uuid],
    group: Uuid,
) -> Result<()> {
    let rig = require_group(conn, project, group).await?;
    for session in sessions {
        let from = require_held(conn, project, *session).await?;
        let from_rig = require_group(conn, project, from).await?;
        if from_rig != rig {
            return Err(LibraryError::InvalidInput(format!(
                "session {session} is on rig {from_rig}; group {group} holds rig {rig} only"
            )));
        }
        sqlx::query(
            "UPDATE project_sessions SET group_id = ?3, placement = 'user' \
             WHERE project_id = ?1 AND session_id = ?2",
        )
        .bind(project.to_string())
        .bind(session.to_string())
        .bind(group.to_string())
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// A framing group exists for its sessions: once none is left it goes,
/// unless it carries goals. A user's group stays until removed.
pub(super) async fn drop_empty_framing_groups(
    conn: &mut SqliteConnection,
    project: Uuid,
) -> Result<()> {
    sqlx::query(
        "DELETE FROM project_groups WHERE project_id = ?1 AND origin = 'framing' \
         AND id NOT IN (SELECT group_id FROM project_sessions WHERE project_id = ?1) \
         AND id NOT IN (SELECT group_id FROM project_goals \
             WHERE project_id = ?1 AND group_id IS NOT NULL)",
    )
    .bind(project.to_string())
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Whether a group carries goals; a panel group with goals stays a panel.
pub(super) async fn has_goals(conn: &mut SqliteConnection, group: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM project_goals WHERE group_id = ?1)")
        .bind(group.to_string())
        .fetch_one(&mut *conn)
        .await?)
}

/// The Project's choice for one held capture.
pub(super) async fn write_inclusion(
    conn: &mut SqliteConnection,
    project: Uuid,
    capture_key: Uuid,
    inclusion: CaptureInclusion,
) -> Result<()> {
    let (inclusion, basis) = inclusion_columns(inclusion);
    sqlx::query(
        "UPDATE project_captures SET inclusion = ?3, basis = ?4, updated_at = ?5 \
         WHERE project_id = ?1 AND capture_key = ?2",
    )
    .bind(project.to_string())
    .bind(capture_key.to_string())
    .bind(inclusion)
    .bind(basis)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Remove a held session; its captures and copies go with it.
pub(super) async fn delete_member(
    conn: &mut SqliteConnection,
    project: Uuid,
    session: Uuid,
) -> Result<()> {
    sqlx::query("DELETE FROM project_sessions WHERE project_id = ?1 AND session_id = ?2")
        .bind(project.to_string())
        .bind(session.to_string())
        .execute(&mut *conn)
        .await?;
    Ok(())
}

// ── Membership add ───────────────────────────────────────────────────────────

/// The membership add of [`Catalog::add_project_sessions`] in the caller's
/// transaction, all or none: the new framing groups, then each whole session
/// through admission with its Target and rig. The caller checks the Project
/// revision and commits the next one.
///
/// # Errors
/// As [`Catalog::add_project_sessions`], less the Project revision.
pub async fn add_members(
    conn: &mut SqliteConnection,
    project: Uuid,
    groups: &[NewGroup],
    adds: &[SessionAdd],
) -> Result<()> {
    if adds.is_empty() {
        return Err(LibraryError::invalid_field("sessions", "no session to add"));
    }
    // Placement may reorder the adds, so the list is named, not a position.
    require_distinct(adds.iter().map(|add| add.session_id), "session", "sessions").map_err(
        |error| match error {
            LibraryError::InvalidField { message, .. } => {
                LibraryError::invalid_field("sessions", message)
            }
            error => error,
        },
    )?;
    if let Some(group) = groups.iter().find(|group| adds.iter().all(|add| add.group_id != group.id))
    {
        return Err(LibraryError::InvalidInput(format!(
            "new group {} gets no session",
            group.name.as_str()
        )));
    }
    // Every add is validated before any write: a decision that moved since
    // the preview and a session now on another Target are typed errors here,
    // never masked by an insert error or left to roll back.
    session_filters::require_current_decisions(conn, adds).await?;
    for add in adds {
        session_filters::require_current_target(conn, add.session_id, add.target_id).await?;
    }
    // An offline (or missing, unreadable) session cannot join: one leaves the
    // whole batch and the Project revision unchanged.
    for add in adds {
        crate::require_available_session(conn, add.session_id).await?;
    }
    for group in groups {
        insert_group(conn, project, group).await?;
    }
    for add in adds {
        add_session(conn, project, add).await?;
    }
    Ok(())
}

/// Add one whole session in the caller's transaction, in the order
/// `project_inputs.sql` expects: admission, the session row with the basis
/// it returned, captures, copies.
pub(super) async fn add_session(
    conn: &mut SqliteConnection,
    project: Uuid,
    add: &SessionAdd,
) -> Result<()> {
    let held: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM project_sessions WHERE project_id = ?1 AND session_id = ?2)",
    )
    .bind(project.to_string())
    .bind(add.session_id.to_string())
    .fetch_one(&mut *conn)
    .await?;
    if held {
        return Err(LibraryError::InvalidInput(format!(
            "session {} is already in project {project}",
            add.session_id
        )));
    }
    session_filters::require_current_target(conn, add.session_id, add.target_id).await?;
    let basis = admission::require_admission(
        conn,
        project,
        add.group_id,
        add.session_id,
        add.expected.as_ref(),
    )
    .await?;
    let joined = session_filters::append_target_and_rig(conn, project, add.session_id).await?;
    insert_member(
        conn,
        project,
        add.session_id,
        add.group_id,
        add.placement,
        joined.target_id,
        &basis,
    )
    .await?;
    for capture in session_captures(conn, add.session_id).await? {
        insert_capture(
            conn,
            project,
            capture.session_id,
            capture.capture_key,
            &capture.copies,
            capture.inclusion,
            capture.quality_when_added,
        )
        .await?;
    }
    Ok(())
}

/// The session row with the admission basis `require_admission` returned
/// in the caller's transaction, in its group with its placement and the
/// Target it joins on.
pub async fn insert_member(
    conn: &mut SqliteConnection,
    project: Uuid,
    session: Uuid,
    group: Uuid,
    placement: SessionPlacement,
    target: Uuid,
    basis: &AdmissionBasis,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO project_sessions (project_id, session_id, group_id, placement, target_id, \
         grouping_revision, calibration_generation, added_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )
    .bind(project.to_string())
    .bind(session.to_string())
    .bind(group.to_string())
    .bind(to_text(&placement)?)
    .bind(target.to_string())
    .bind(super::super::db_revision(basis.grouping_revision)?)
    .bind(super::super::db_revision(basis.calibration_generation)?)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// The session's live logical captures (D16) as they stand, each with every
/// copy's decision revision and observation.
pub async fn session_captures(
    conn: &mut SqliteConnection,
    session_id: Uuid,
) -> Result<Vec<ProjectCapture>> {
    let mut row = load_session_row(conn, session_id).await?;
    let assets: Vec<Asset> = scoped_members(conn, &mut row, Members::Live).await?;
    let view = CaptureView::read(conn, &[session_id], &assets).await?;
    let mut captures = Vec::new();
    for key in view.group(&assets).into_keys() {
        let copies = view.copies_of(&key);
        let live: Vec<&Asset> = copies.iter().copied().filter(|copy| is_live(copy)).collect();
        let quality = live_quality(&live).unwrap_or(ApplicableQuality::Unreviewed);
        let bases = copies
            .iter()
            .map(|copy| CopyBasis {
                asset_id: copy.id,
                decision_revision: copy.decision_revision,
                fingerprint: copy.fingerprint.clone(),
            })
            .collect();
        captures.push(ProjectCapture::new(
            session_id,
            bases,
            CaptureInclusion::on_add(quality),
            quality,
        )?);
    }
    Ok(captures)
}

/// One capture of `session_id` and its copies, with the Project's choice
/// and its quality when added; each is held once per Project.
pub async fn insert_capture(
    conn: &mut SqliteConnection,
    project: Uuid,
    session_id: Uuid,
    capture_key: Uuid,
    copies: &[CopyBasis],
    inclusion: CaptureInclusion,
    quality_when_added: ApplicableQuality,
) -> Result<()> {
    let ids: Vec<String> = copies.iter().map(|copy| copy.asset_id.to_string()).collect();
    let holder: Option<String> = sqlx::query_scalar(
        "SELECT c.session_id FROM project_capture_copies cc JOIN project_captures c \
         ON c.project_id = cc.project_id AND c.capture_key = cc.capture_key \
         WHERE cc.project_id = ?1 AND (cc.asset_id IN (SELECT value FROM json_each(?2)) \
         OR cc.capture_key = ?3) LIMIT 1",
    )
    .bind(project.to_string())
    .bind(to_json(&ids)?)
    .bind(capture_key.to_string())
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(holder) = holder {
        return Err(LibraryError::InvalidInput(format!(
            "capture {capture_key} is already held through session {holder}; a frame enters a \
             Project once"
        )));
    }
    let (inclusion, basis) = inclusion_columns(inclusion);
    sqlx::query(
        "INSERT INTO project_captures (project_id, capture_key, session_id, inclusion, basis, \
         quality_when_added, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )
    .bind(project.to_string())
    .bind(capture_key.to_string())
    .bind(session_id.to_string())
    .bind(inclusion)
    .bind(basis)
    .bind(to_json(&quality_when_added)?)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    for copy in copies {
        sqlx::query(
            "INSERT INTO project_capture_copies (project_id, capture_key, asset_id, \
             decision_revision, fingerprint) VALUES (?1, ?2, ?3, ?4, ?5)",
        )
        .bind(project.to_string())
        .bind(capture_key.to_string())
        .bind(copy.asset_id.to_string())
        .bind(super::super::db_revision(copy.decision_revision)?)
        .bind(to_json(&copy.fingerprint)?)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

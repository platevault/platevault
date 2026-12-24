// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

// ── Projects ─────────────────────────────────────────────────────────────────

pub(super) async fn project_calibration_changes(
    conn: &mut SqliteConnection,
    project_id: Uuid,
) -> Result<Vec<PendingChange>> {
    let lifecycle: Option<String> =
        sqlx::query_scalar("SELECT lifecycle FROM projects WHERE id = ?1")
            .bind(project_id.to_string())
            .fetch_optional(&mut *conn)
            .await?;
    let lifecycle: ProjectLifecycle = from_text(
        &lifecycle.ok_or_else(|| LibraryError::NotFound(format!("project {project_id}")))?,
    )?;
    if !lifecycle.is_open() {
        return Ok(Vec::new());
    }
    let basis: Option<String> = sqlx::query_scalar(
        "SELECT basis FROM view_manifests WHERE project_id = ?1 AND state = 'installed'",
    )
    .bind(project_id.to_string())
    .fetch_optional(&mut *conn)
    .await?;
    let Some(basis) = basis else { return Ok(Vec::new()) };
    let basis: ProjectBasis = from_json(&basis)?;
    let mut changes = Vec::new();
    for session in basis.groups.iter().flat_map(|group| &group.sessions) {
        let current = read_calibration(conn, session.session_id).await?;
        changes.extend(current.changes_since(&session.calibration));
    }
    Ok(changes)
}

/// "raw set <id>" or "master <id>".
pub(super) fn input_label(input: &InputRef) -> String {
    match input {
        InputRef::RawSet { session_id, .. } => format!("raw set {session_id}"),
        InputRef::Master { master_id, .. } => format!("master {master_id}"),
    }
}

/// The id column of the pin index an input uses.
pub(super) const fn input_column(input: &InputRef) -> &'static str {
    match input {
        InputRef::RawSet { .. } => "input_session_id",
        InputRef::Master { .. } => "input_master_id",
    }
}

pub(super) async fn input_use(
    conn: &mut SqliteConnection,
    input: &InputRef,
) -> Result<CalibrationInputUse> {
    let column = input_column(input);
    let sessions: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT DISTINCT session_id FROM session_calibration_kinds \
         WHERE {column} = ?1 AND state = 'pinned' ORDER BY session_id"
    )))
    .bind(input.id().to_string())
    .fetch_all(&mut *conn)
    .await?;
    let id_key = match input {
        InputRef::RawSet { .. } => "sessionId",
        InputRef::Master { .. } => "masterId",
    };
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT p.id, p.name, p.lifecycle FROM projects p WHERE p.id IN ( \
             SELECT ps.project_id FROM project_sessions ps \
             JOIN session_calibration_kinds k ON k.session_id = ps.session_id \
             WHERE k.{column} = ?1 AND k.state = 'pinned' \
             UNION SELECT s.project_id FROM project_snapshots s, json_tree(s.snapshot) t \
             WHERE t.key = '{id_key}' AND t.value = ?1) \
         ORDER BY p.name, p.id"
    )))
    .bind(input.id().to_string())
    .fetch_all(&mut *conn)
    .await?;
    let projects = rows
        .iter()
        .map(|row| {
            Ok(CalibrationInputProject {
                project_id: parse_uuid(&row.try_get::<String, _>("id")?)?,
                name: row.try_get("name")?,
                lifecycle: from_text(&row.try_get::<String, _>("lifecycle")?)?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(CalibrationInputUse {
        projects,
        sessions: sessions.iter().map(|id| parse_uuid(id)).collect::<Result<_>>()?,
    })
}

/// Who uses `input`; for a master, every version of its library master
/// (CAL-FR-16), so Hide's confirmation lists each Project it refuses on and
/// each pin it releases. An unknown master reads as unused.
pub(in super::super) async fn record_input_use(
    conn: &mut SqliteConnection,
    input: &InputRef,
) -> Result<CalibrationInputUse> {
    let InputRef::Master { master_id, .. } = input else {
        return input_use(conn, input).await;
    };
    let record: Option<String> =
        sqlx::query_scalar("SELECT master_id FROM adopted_master_versions WHERE version_id = ?1")
            .bind(master_id.to_string())
            .fetch_optional(&mut *conn)
            .await?;
    let record = record.map(|id| parse_uuid(&id)).transpose()?.unwrap_or(*master_id);
    let versions = record_versions(conn, record).await?;
    if versions.is_empty() {
        return input_use(conn, input).await;
    }
    let mut projects = BTreeMap::new();
    let mut sessions = BTreeSet::new();
    for version in versions {
        let input = InputRef::Master { master_id: version.id, revision: version.revision };
        let used = input_use(conn, &input).await?;
        for project in used.projects {
            projects.entry(project.project_id).or_insert(project);
        }
        sessions.extend(used.sessions);
    }
    let mut projects: Vec<_> = projects.into_values().collect();
    projects.sort_by(|a, b| (&a.name, a.project_id).cmp(&(&b.name, b.project_id)));
    Ok(CalibrationInputUse { projects, sessions: sessions.into_iter().collect() })
}

/// The camera a master names (LIB-FR-26), resolved as matching resolves it:
/// by `adoption::camera::camera_for` the master's digest, whatever its row
/// stores (astro_plan-00yon). A chosen camera is its camera; a conflict
/// leaves it out until the user names the camera; only with no choice does
/// it match by its header model.
pub(in super::super) async fn master_camera(
    conn: &mut SqliteConnection,
    master_id: Uuid,
    cameras: &[Camera],
) -> Result<MatchCamera> {
    use super::super::adoption::camera::{camera_for, CameraFor};

    let master = load_master(conn, master_id).await?;
    let sha256: String =
        sqlx::query_scalar("SELECT content_sha256 FROM adopted_masters WHERE id = ?1")
            .bind(master_id.to_string())
            .fetch_one(&mut *conn)
            .await?;
    Ok(match camera_for(conn, &sha256).await? {
        CameraFor::Chosen(camera_id) => match_camera(
            cameras,
            Some(CameraLink { camera_id, basis: CameraBasis::Confirmed }),
            None,
        ),
        CameraFor::Conflict => MatchCamera::Ambiguous,
        CameraFor::None => match_camera(cameras, None, master.observed.camera.as_deref()),
    })
}

/// Refuse `master_id` while any Project, open, Closed or Archived, uses it or
/// one of its versions (CAL-FR-16, CAL-FR-17), naming the Projects. Returns
/// who uses it otherwise: the sessions its pins hold.
pub(in super::super) async fn refuse_project_use(
    conn: &mut SqliteConnection,
    master_id: Uuid,
    input: &InputRef,
) -> Result<CalibrationInputUse> {
    let used = record_input_use(conn, input).await?;
    if used.projects.is_empty() {
        return Ok(used);
    }
    let names: Vec<&str> = used.projects.iter().map(|project| project.name.as_str()).collect();
    let message = format!("master {master_id} is used by the Project(s) {}", names.join(", "));
    Err(LibraryError::MasterRefused {
        refusal: MasterRefusal {
            reason: MasterRefusalReason::UsedByProject,
            master: master_id,
            projects: names.iter().map(|name| (*name).to_owned()).collect(),
        },
        message,
    })
}

pub(super) async fn release_input(
    conn: &mut SqliteConnection,
    input: &InputRef,
) -> Result<Vec<Uuid>> {
    let used = input_use(conn, input).await?;
    if !used.projects.is_empty() {
        let names: Vec<&str> = used.projects.iter().map(|project| project.name.as_str()).collect();
        return Err(LibraryError::InvalidInput(format!(
            "{} is used by the Project(s) {}",
            input_label(input),
            names.join(", ")
        )));
    }
    release_pins(conn, input).await
}

/// Clear every pin and suggestion on `input` and queue its sessions for
/// matching again. Refuses nothing on a Project's use: the caller decided.
pub(in super::super) async fn release_pins(
    conn: &mut SqliteConnection,
    input: &InputRef,
) -> Result<Vec<Uuid>> {
    let column = input_column(input);
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT session_id, kind FROM session_calibration_kinds \
         WHERE {column} = ?1 AND state IN ('pinned', 'suggested') ORDER BY session_id, kind"
    )))
    .bind(input.id().to_string())
    .fetch_all(&mut *conn)
    .await?;
    let at = now()?;
    let mut released = BTreeSet::new();
    for row in rows {
        let session_id = parse_uuid(&row.try_get::<String, _>("session_id")?)?;
        let kind: InputKind = from_text(&row.try_get::<String, _>("kind")?)?;
        // Hide and Move to Trash are the user's: a session an import job
        // holds keeps its decisions until the job ends.
        crate::import::guard_session_write(conn, session_id, SessionWrite::User).await?;
        write_kind(conn, session_id, kind, &PinState::Unresolved, &at).await?;
        released.insert(session_id);
    }
    for session_id in &released {
        sqlx::query(
            "UPDATE session_calibration SET matching_pending = 1, updated_at = ?2 \
             WHERE session_id = ?1 AND matching_pending = 0",
        )
        .bind(session_id.to_string())
        .bind(&at)
        .execute(&mut *conn)
        .await?;
    }
    Ok(released.into_iter().collect())
}

// ── Processing master offers ─────────────────────────────────────────────────

pub(super) async fn load_offer(
    conn: &mut SqliteConnection,
    offer_id: Uuid,
) -> Result<ProcessingMasterOffer> {
    let offer: Option<String> =
        sqlx::query_scalar("SELECT offer FROM processing_master_offers WHERE id = ?1")
            .bind(offer_id.to_string())
            .fetch_optional(&mut *conn)
            .await?;
    from_json(&offer.ok_or_else(|| LibraryError::NotFound(format!("master offer {offer_id}")))?)
}

pub(super) async fn write_offer(
    conn: &mut SqliteConnection,
    offer: &ProcessingMasterOffer,
) -> Result<()> {
    offer.validate()?;
    sqlx::query(
        "UPDATE processing_master_offers SET offer = ?2, state = ?3, decided_at = ?4 WHERE id = ?1",
    )
    .bind(offer.id.to_string())
    .bind(to_json(offer)?)
    .bind(to_text(&offer.state)?)
    .bind(offer.decided_at.as_deref())
    .execute(&mut *conn)
    .await?;
    Ok(())
}

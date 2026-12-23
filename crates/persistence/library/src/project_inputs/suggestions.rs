// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

// ── Suggestions and held frames, for progress too ────────────────────────────

pub(super) async fn suggestions(
    conn: &mut SqliteConnection,
    id: Uuid,
) -> Result<Vec<ProjectSuggestion>> {
    Ok(suggested(conn, id).await?.iter().map(suggestion_of).collect())
}

/// A [`suggested`] session as the Project offers it: its subject and rig,
/// the admission basis it was read at and what keeps it out for now.
pub fn suggestion_of(
    (candidate, admission): &(ProjectCandidate, SessionAdmission),
) -> ProjectSuggestion {
    ProjectSuggestion {
        session_id: candidate.session_id,
        subject_id: candidate.subject_id,
        target_id: candidate.target_id,
        rig_id: candidate.rig_id,
        basis: AdmissionBasis {
            grouping_revision: admission.intake.grouping_revision,
            calibration_generation: admission.calibration.generation,
        },
        decision_revision: admission.intake.decision_revision,
        blockers: admission.blockers.clone(),
    }
}

/// The Project's suggestions with their admission (PRJ-FR-09): current
/// Ready sessions it doesn't hold whose confirmed Target is a subject and
/// whose confirmed rig is on its rig list, with their live frames. An open
/// Project only; settled or not.
pub async fn suggested(
    conn: &mut SqliteConnection,
    id: Uuid,
) -> Result<Vec<(ProjectCandidate, SessionAdmission)>> {
    if !read_lifecycle(conn, id).await?.is_open() {
        return Ok(Vec::new());
    }
    let held: Vec<String> =
        sqlx::query_scalar("SELECT session_id FROM project_sessions WHERE project_id = ?1")
            .bind(id.to_string())
            .fetch_all(&mut *conn)
            .await?;
    let held: BTreeSet<Uuid> = held.iter().map(|id| parse_uuid(id)).collect::<Result<_>>()?;
    let mut suggested = Vec::new();
    for candidate in candidates(conn, id).await? {
        if held.contains(&candidate.session_id) {
            continue;
        }
        let admission = admission::read_admission(conn, candidate.session_id).await?;
        if admission.intake.superseded || admission.intake.readiness() != SessionReadiness::Ready {
            continue;
        }
        suggested.push((candidate, admission));
    }
    Ok(suggested)
}

/// A held capture with where the Project holds it.
pub struct HeldCapture {
    pub capture: ProjectCapture,
    pub group_id: Uuid,
    /// The Project subject of the session's current Target (a user
    /// confirmation or the one current Target holding its lights,
    /// [`crate::admission::current_target_association`]), else the Target it
    /// joined on, so a Library association to a Target the
    /// Project lacks keeps it counting (PRJ-AC-26); `None` once neither is a subject.
    pub subject_id: Option<Uuid>,
}

/// Every capture the Project holds, with its group and subject.
pub async fn held_captures(conn: &mut SqliteConnection, id: Uuid) -> Result<Vec<HeldCapture>> {
    let project = id.to_string();
    let mut subjects: BTreeMap<Uuid, Uuid> = BTreeMap::new();
    for row in sqlx::query("SELECT id, target_id FROM project_subjects WHERE project_id = ?1")
        .bind(&project)
        .fetch_all(&mut *conn)
        .await?
    {
        subjects.insert(
            parse_uuid(&row.try_get::<String, _>("target_id")?)?,
            parse_uuid(&row.try_get::<String, _>("id")?)?,
        );
    }
    let targets = crate::admission::CurrentTargets::read(conn).await?;
    let mut places: BTreeMap<Uuid, (Uuid, Option<Uuid>)> = BTreeMap::new();
    for row in sqlx::query(
        "SELECT ps.session_id, ps.group_id, joined_subject.id AS joined_subject_id \
         FROM project_sessions ps \
         LEFT JOIN project_subjects joined_subject \
         ON joined_subject.project_id = ps.project_id AND joined_subject.target_id = ps.target_id \
         WHERE ps.project_id = ?1",
    )
    .bind(&project)
    .fetch_all(&mut *conn)
    .await?
    {
        let session = parse_uuid(&row.try_get::<String, _>("session_id")?)?;
        let joined_subject = row
            .try_get::<Option<String>, _>("joined_subject_id")?
            .as_deref()
            .map(parse_uuid)
            .transpose()?;
        let associated_subject = crate::admission::session_target(conn, session, &targets)
            .await?
            .target()
            .and_then(|target| subjects.get(&target).copied());
        places.insert(
            session,
            (
                parse_uuid(&row.try_get::<String, _>("group_id")?)?,
                associated_subject.or(joined_subject),
            ),
        );
    }
    let mut held = Vec::new();
    for (session, captures) in read_captures(conn, id).await? {
        let Some(&(group_id, subject_id)) = places.get(&session) else { continue };
        held.extend(captures.into_iter().map(|capture| HeldCapture {
            capture,
            group_id,
            subject_id,
        }));
    }
    Ok(held)
}

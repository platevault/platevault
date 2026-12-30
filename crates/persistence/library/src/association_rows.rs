// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Association rows: revisions, confirmation, suggestion and load helpers.

#[allow(clippy::wildcard_imports)]
use super::*;

pub fn next_revision(
    id: Uuid,
    current: Option<i64>,
    expected: Option<Revision>,
    what: &str,
) -> Result<Revision> {
    match (current.map(revision).transpose()?, expected) {
        (None, None) => Ok(1),
        (None, Some(_)) => Err(LibraryError::NotFound(format!("{what} {id}"))),
        (Some(current), Some(expected)) if current == expected => Ok(current + 1),
        (Some(current), _) => Err(conflict(id, current)),
    }
}

pub const fn kind_text(kind: AssociationKind) -> &'static str {
    match kind {
        AssociationKind::Target => "target",
        AssociationKind::Equipment => "equipment",
    }
}

pub async fn require_subject(
    conn: &mut SqliteConnection,
    kind: AssociationKind,
    subject: Uuid,
) -> Result<()> {
    match kind {
        AssociationKind::Target => load_target(conn, subject).await.map(drop),
        AssociationKind::Equipment => load_equipment(conn, subject).await.map(drop),
    }
}

pub async fn check_expected_sessions(
    conn: &mut SqliteConnection,
    expected: &[ExpectedSession],
) -> Result<Vec<Session>> {
    let mut seen = BTreeSet::new();
    if expected.is_empty() || !expected.iter().all(|item| seen.insert(item.session_id)) {
        return Err(LibraryError::InvalidInput(
            "expected sessions must be unique and non-empty".into(),
        ));
    }
    let mut sessions = Vec::with_capacity(expected.len());
    for item in expected {
        let row = load_session_row(conn, item.session_id).await?;
        if let Some(lineage) = row.superseded_by {
            return Err(LibraryError::Conflict {
                id: item.session_id,
                current: row.session.grouping_revision,
                successors: lineage_successors(conn, lineage).await?,
            });
        }
        if row.session.grouping_revision != item.grouping_revision
            || row.session.decision_revision != item.decision_revision
        {
            return Err(conflict(item.session_id, row.session.decision_revision));
        }
        sessions.push(row.session);
    }
    Ok(sessions)
}

pub async fn member_basis(
    conn: &mut SqliteConnection,
    session_id: Uuid,
) -> Result<BTreeMap<Uuid, ObservationFingerprint>> {
    Ok(current_member_assets(conn, session_id)
        .await?
        .into_iter()
        .map(|asset| (asset.id, asset.fingerprint))
        .collect())
}

/// Who confirms an association: a person, or a rule that found every
/// condition met and keeps its evidence. A later person's choice replaces the
/// rule's row; a rescan never does ([`crate::regroup::user_owned`]).
pub enum Confirmer<'a> {
    User,
    Rule { rule: &'a str, evidence: &'a [EvidenceItem] },
}

pub async fn confirm_one(
    conn: &mut SqliteConnection,
    session: &Session,
    kind: AssociationKind,
    subject: Uuid,
    updated_at: &str,
    by: &Confirmer<'_>,
) -> Result<Association> {
    let decision_revision = session.decision_revision + 1;
    let prior = load_association(conn, session.id, kind).await?;
    // The first confirmation keeps what was recorded before it; a later one
    // keeps that snapshot rather than the user's own earlier choice.
    let recorded = match &prior {
        Some(prior) if prior.state == AssociationState::Confirmed => prior.recorded.clone(),
        Some(prior) => Some(RecordedAssociation {
            subject_id: prior.subject_id,
            state: prior.state.clone(),
            evidence: prior.evidence.clone(),
            provenance: prior.provenance.clone(),
        }),
        None => Some(RecordedAssociation {
            subject_id: None,
            state: AssociationState::Unresolved,
            evidence: Vec::new(),
            provenance: Provenance::Inferred { rule: "none-recorded".into() },
        }),
    };
    let (evidence, provenance) = match by {
        Confirmer::User => (
            prior
                .filter(|prior| prior.subject_id == Some(subject))
                .map_or_default(|prior| prior.evidence),
            Provenance::User,
        ),
        Confirmer::Rule { rule, evidence } => {
            (evidence.to_vec(), Provenance::Inferred { rule: (*rule).into() })
        }
    };
    let association = Association {
        session_id: session.id,
        kind,
        subject_id: Some(subject),
        state: AssociationState::Confirmed,
        evidence,
        provenance,
        observation_basis: member_basis(conn, session.id).await?,
        decision_revision,
        recorded,
    };
    upsert_association(conn, &association, updated_at).await?;
    if kind == AssociationKind::Equipment {
        // Confirming a rig records the version the session was captured with.
        rigs::versions::record_session_rig_version(conn, session.id, subject).await?;
        // Its camera's defaults apply, and its calibration is matched again
        // for the rig version and camera it now has.
        calibration::rig_recorded(conn, session.id).await?;
    }
    sqlx::query("UPDATE sessions SET decision_revision = ?1 WHERE id = ?2")
        .bind(db_revision(decision_revision)?)
        .bind(session.id.to_string())
        .execute(&mut *conn)
        .await?;
    Ok(association)
}

/// The suggestion names exactly the current members with their current
/// observation, observation sequence and decision revision.
pub fn assessed_current(item: &SuggestedAssociation, members: &[Asset]) -> bool {
    let count = members.len();
    count == item.expected_observations.len()
        && count == item.expected_decisions.len()
        && count == item.expected_observation_revisions.len()
        && members.iter().all(|asset| {
            item.expected_observations
                .get(&asset.id)
                .is_some_and(|expected| fingerprint_matches(&asset.fingerprint, expected))
                && item.expected_decisions.get(&asset.id) == Some(&asset.decision_revision)
                && item.expected_observation_revisions.get(&asset.id)
                    == Some(&asset.observation_revision)
        })
}

pub async fn record_suggestion(
    conn: &mut SqliteConnection,
    item: &SuggestedAssociation,
    updated_at: &str,
) -> Result<Association> {
    let row = load_session_row(conn, item.session_id).await?;
    if let Some(lineage) = row.superseded_by {
        return Err(LibraryError::Conflict {
            id: item.session_id,
            current: row.session.grouping_revision,
            successors: lineage_successors(conn, lineage).await?,
        });
    }
    if row.session.grouping_revision != item.grouping_revision {
        return Err(conflict(item.session_id, row.session.grouping_revision));
    }
    let members = current_member_assets(conn, item.session_id).await?;
    if !assessed_current(item, &members) {
        return Err(conflict(item.session_id, row.session.grouping_revision));
    }
    let basis: BTreeMap<Uuid, ObservationFingerprint> =
        members.into_iter().map(|asset| (asset.id, asset.fingerprint)).collect();
    if let Some(subject) = item.subject_id {
        require_subject(conn, item.kind, subject).await?;
    }
    if let Some(existing) = load_association(conn, item.session_id, item.kind).await? {
        if user_owned(&existing) {
            return Ok(existing);
        }
    }
    let mut state = item.state.clone();
    if item.kind == AssociationKind::Target && state == AssociationState::Suggested {
        if let Some(expected) = item.expected_target_generation {
            let generation: i64 = sqlx::query_scalar(
                "SELECT value FROM catalog_meta WHERE key = 'target_generation'",
            )
            .fetch_one(&mut *conn)
            .await?;
            if revision(generation)? != expected {
                state = AssociationState::NeedsReview;
            }
        }
    }
    let association = Association {
        session_id: item.session_id,
        kind: item.kind,
        subject_id: item.subject_id,
        state,
        evidence: item.evidence.clone(),
        provenance: item.provenance.clone(),
        observation_basis: basis,
        decision_revision: row.session.decision_revision,
        recorded: None,
    };
    upsert_association(conn, &association, updated_at).await?;
    Ok(association)
}

pub async fn upsert_association(
    conn: &mut SqliteConnection,
    association: &Association,
    updated_at: &str,
) -> Result<()> {
    let subject = association.subject_id.map(|id| id.to_string());
    let (target, equipment) = match association.kind {
        AssociationKind::Target => (subject, None),
        AssociationKind::Equipment => (None, subject),
    };
    sqlx::query(
        "INSERT INTO associations (session_id, kind, target_id, equipment_id, state, evidence, \
         provenance, observation_basis, decision_revision, updated_at, recorded) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11) ON CONFLICT (session_id, kind) DO UPDATE \
         SET target_id = excluded.target_id, equipment_id = excluded.equipment_id, \
         state = excluded.state, evidence = excluded.evidence, provenance = excluded.provenance, \
         observation_basis = excluded.observation_basis, \
         decision_revision = excluded.decision_revision, updated_at = excluded.updated_at, \
         recorded = excluded.recorded",
    )
    .bind(association.session_id.to_string())
    .bind(kind_text(association.kind))
    .bind(target)
    .bind(equipment)
    .bind(to_text(&association.state)?)
    .bind(to_json(&association.evidence)?)
    .bind(to_json(&association.provenance)?)
    .bind(to_json(&association.observation_basis)?)
    .bind(db_revision(association.decision_revision)?)
    .bind(updated_at)
    .bind(association.recorded.as_ref().map(to_json).transpose()?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub async fn load_association(
    conn: &mut SqliteConnection,
    session_id: Uuid,
    kind: AssociationKind,
) -> Result<Option<Association>> {
    sqlx::query("SELECT * FROM associations WHERE session_id = ?1 AND kind = ?2")
        .bind(session_id.to_string())
        .bind(kind_text(kind))
        .fetch_optional(&mut *conn)
        .await?
        .as_ref()
        .map(association_from_row)
        .transpose()
}

pub async fn load_associations(
    conn: &mut SqliteConnection,
    session_id: Uuid,
) -> Result<Vec<Association>> {
    let rows = sqlx::query("SELECT * FROM associations WHERE session_id = ?1 ORDER BY kind")
        .bind(session_id.to_string())
        .fetch_all(&mut *conn)
        .await?;
    rows.iter().map(association_from_row).collect()
}

pub async fn associations_of(
    conn: &mut SqliteConnection,
    sessions: &BTreeSet<Uuid>,
) -> Result<AssociationIndex> {
    let mut index = HashMap::new();
    for session in sessions {
        for association in load_associations(conn, *session).await? {
            index.insert((*session, kind_text(association.kind)), association);
        }
    }
    Ok(index)
}

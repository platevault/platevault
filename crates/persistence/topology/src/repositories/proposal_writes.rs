// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only
#![allow(clippy::missing_errors_doc)]

//! Writes for `relation_proposal.manual.create`: the evidence envelope, the
//! proposal's inputs and outputs, its target scope and its manual review.
//!
//! Every function runs on the caller's connection, inside the caller's
//! `BEGIN IMMEDIATE` transaction. Values are in stored units (ppm, micro
//! degrees, micro units).

use persistence_core::DbResult;
use sqlx::SqliteConnection;

/// The accepted matching-settings head.
#[derive(Clone, Debug, sqlx::FromRow)]
pub struct SettingsHead {
    pub row_id: i64,
    pub revision_number: i64,
    pub canonical_digest: String,
}

pub async fn settings_head(conn: &mut SqliteConnection) -> DbResult<Option<SettingsHead>> {
    Ok(sqlx::query_as(
        "SELECT r.row_id, r.revision_number, r.canonical_digest
         FROM matching_settings_head h
         JOIN matching_settings_revision r ON r.row_id = h.head_revision_row_id",
    )
    .fetch_optional(&mut *conn)
    .await?)
}

/// The `spec062_config_revision` row that mirrors a settings revision: the
/// same number and digest. Created on first use.
pub async fn ensure_config_revision(
    conn: &mut SqliteConnection,
    public_id: &str,
    revision_number: i64,
    canonical_digest: &str,
    at: &str,
) -> DbResult<i64> {
    sqlx::query(
        "INSERT OR IGNORE INTO spec062_config_revision
             (public_id, revision_number, canonical_digest, created_at)
         VALUES (?, ?, ?, ?)",
    )
    .bind(public_id)
    .bind(revision_number)
    .bind(canonical_digest)
    .bind(at)
    .execute(&mut *conn)
    .await?;
    Ok(sqlx::query_scalar("SELECT row_id FROM spec062_config_revision WHERE revision_number = ?")
        .bind(revision_number)
        .fetch_one(&mut *conn)
        .await?)
}

pub struct NewMeasurement<'a> {
    pub key: &'a str,
    pub measured_value_micro: i64,
    pub unit: &'a str,
    pub comparison: &'a str,
    pub threshold_value_micro: i64,
    pub outcome: &'a str,
}

/// An allowed residual rotation range in micro degrees with its endpoint
/// flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RotationRange {
    pub lower_udeg: i64,
    pub upper_udeg: i64,
    pub lower_inclusive: bool,
    pub upper_inclusive: bool,
}

pub struct NewEvidence<'a> {
    pub public_id: &'a str,
    pub target_compatibility: &'a str,
    pub parity: &'a str,
    pub acquisition_geometry: &'a str,
    pub equipment: &'a str,
    pub footprint_coverage_ppm: Option<i64>,
    pub centre_separation_ppm: Option<i64>,
    pub residual_sky_rotation_udeg: Option<i64>,
    pub settings_revision_row_id: i64,
    pub input_digest: &'a str,
    pub allowed_rotation_udeg: Vec<RotationRange>,
    pub missing_codes: Vec<&'a str>,
    pub measurements: Vec<NewMeasurement<'a>>,
    pub created_sequence: i64,
    pub created_at: &'a str,
}

/// Insert an envelope and its children; returns its row ID.
pub async fn insert_evidence(conn: &mut SqliteConnection, e: &NewEvidence<'_>) -> DbResult<i64> {
    let row: i64 = sqlx::query_scalar(
        "INSERT INTO relation_evidence
             (public_id, target_compatibility, parity, acquisition_geometry, equipment,
              footprint_coverage_ppm, centre_separation_ppm, residual_sky_rotation_udeg,
              settings_revision_row_id, input_digest, created_sequence, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING row_id",
    )
    .bind(e.public_id)
    .bind(e.target_compatibility)
    .bind(e.parity)
    .bind(e.acquisition_geometry)
    .bind(e.equipment)
    .bind(e.footprint_coverage_ppm)
    .bind(e.centre_separation_ppm)
    .bind(e.residual_sky_rotation_udeg)
    .bind(e.settings_revision_row_id)
    .bind(e.input_digest)
    .bind(e.created_sequence)
    .bind(e.created_at)
    .fetch_one(&mut *conn)
    .await?;
    for (ordinal, range) in e.allowed_rotation_udeg.iter().enumerate() {
        let ordinal = i64::try_from(ordinal).unwrap_or(i64::MAX);
        sqlx::query("INSERT INTO relation_evidence_allowed_rotation VALUES (?, ?, ?, ?, ?)")
            .bind(row)
            .bind(ordinal)
            .bind(range.lower_udeg)
            .bind(range.upper_udeg)
            .bind(e.created_sequence)
            .execute(&mut *conn)
            .await?;
        sqlx::query("INSERT INTO relation_evidence_allowed_rotation_bound VALUES (?, ?, ?, ?)")
            .bind(row)
            .bind(ordinal)
            .bind(range.lower_inclusive)
            .bind(range.upper_inclusive)
            .execute(&mut *conn)
            .await?;
    }
    for (ordinal, code) in e.missing_codes.iter().enumerate() {
        sqlx::query("INSERT INTO relation_evidence_missing_code VALUES (?, ?, ?, ?)")
            .bind(row)
            .bind(i64::try_from(ordinal).unwrap_or(i64::MAX))
            .bind(code)
            .bind(e.created_sequence)
            .execute(&mut *conn)
            .await?;
    }
    for (ordinal, m) in e.measurements.iter().enumerate() {
        sqlx::query(
            "INSERT INTO relation_evidence_measurement VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(row)
        .bind(i64::try_from(ordinal).unwrap_or(i64::MAX))
        .bind(m.key)
        .bind(m.measured_value_micro)
        .bind(m.unit)
        .bind(m.comparison)
        .bind(m.threshold_value_micro)
        .bind(m.outcome)
        .bind(e.input_digest)
        .bind(e.created_sequence)
        .execute(&mut *conn)
        .await?;
    }
    Ok(row)
}

/// A panel revision with the group it belongs to and the group's scope.
#[derive(Clone, Debug, sqlx::FromRow)]
pub struct PanelRevisionRef {
    pub row_id: i64,
    pub group_row_id: i64,
    pub group_public_id: String,
    pub revision_number: i64,
    pub group_target_row_id: Option<i64>,
    pub group_association_row_id: Option<i64>,
}

pub async fn panel_revision_by_public_id(
    conn: &mut SqliteConnection,
    public_id: &str,
) -> DbResult<Option<PanelRevisionRef>> {
    Ok(sqlx::query_as(
        "SELECT r.row_id, g.row_id AS group_row_id, g.public_id AS group_public_id,
                r.revision_number, g.canonical_target_row_id AS group_target_row_id,
                g.cross_target_association_row_id AS group_association_row_id
         FROM panel_group_revision r JOIN panel_group g ON g.row_id = r.panel_group_row_id
         WHERE r.public_id = ?",
    )
    .bind(public_id)
    .fetch_optional(&mut *conn)
    .await?)
}

/// A panel group's `(row_id, canonical target row, association row)`.
pub async fn panel_group_row(
    conn: &mut SqliteConnection,
    public_id: &str,
) -> DbResult<Option<(i64, Option<i64>, Option<i64>)>> {
    Ok(sqlx::query_as(
        "SELECT row_id, canonical_target_row_id, cross_target_association_row_id
         FROM panel_group WHERE public_id = ?",
    )
    .bind(public_id)
    .fetch_optional(&mut *conn)
    .await?)
}

pub async fn session_row(conn: &mut SqliteConnection, public_id: &str) -> DbResult<Option<i64>> {
    Ok(sqlx::query_scalar("SELECT row_id FROM session WHERE public_id = ?")
        .bind(public_id)
        .fetch_optional(&mut *conn)
        .await?)
}

/// `spec062_target` row of a public ID.
pub async fn target_row(conn: &mut SqliteConnection, public_id: &str) -> DbResult<Option<i64>> {
    Ok(sqlx::query_scalar("SELECT row_id FROM spec062_target WHERE public_id = ?")
        .bind(public_id)
        .fetch_optional(&mut *conn)
        .await?)
}

/// `(association row, target rows in ordinal order)` of an association.
pub async fn association_targets(
    conn: &mut SqliteConnection,
    public_id: &str,
) -> DbResult<Option<(i64, Vec<i64>)>> {
    let row: Option<i64> =
        sqlx::query_scalar("SELECT row_id FROM cross_target_association WHERE public_id = ?")
            .bind(public_id)
            .fetch_optional(&mut *conn)
            .await?;
    let Some(row) = row else { return Ok(None) };
    let targets = sqlx::query_scalar(
        "SELECT canonical_target_row_id FROM cross_target_association_target
         WHERE association_row_id = ? ORDER BY ordinal",
    )
    .bind(row)
    .fetch_all(&mut *conn)
    .await?;
    Ok(Some((row, targets)))
}

fn ord(i: usize) -> i64 {
    i64::try_from(i).unwrap_or(i64::MAX)
}

pub async fn insert_panel_revision_inputs(
    conn: &mut SqliteConnection,
    proposal_row_id: i64,
    revision_rows: &[i64],
) -> DbResult<()> {
    for (i, row) in revision_rows.iter().enumerate() {
        sqlx::query("INSERT INTO proposal_panel_revision_input VALUES (?, ?, 'source', ?)")
            .bind(proposal_row_id)
            .bind(row)
            .bind(ord(i))
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

pub async fn insert_session_inputs(
    conn: &mut SqliteConnection,
    proposal_row_id: i64,
    session_rows: &[i64],
) -> DbResult<()> {
    for (i, row) in session_rows.iter().enumerate() {
        sqlx::query("INSERT INTO proposal_session_input VALUES (?, ?, 'subject', ?)")
            .bind(proposal_row_id)
            .bind(row)
            .bind(ord(i))
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

/// Proposed session memberships; `destination_group_row_id` is the group the
/// sessions join, or `None` when the proposal names it by lineage.
pub async fn insert_panel_memberships(
    conn: &mut SqliteConnection,
    proposal_row_id: i64,
    destination_group_row_id: Option<i64>,
    session_rows: &[i64],
) -> DbResult<()> {
    for (i, row) in session_rows.iter().enumerate() {
        sqlx::query("INSERT INTO proposal_panel_membership VALUES (?, ?, ?, ?)")
            .bind(proposal_row_id)
            .bind(destination_group_row_id)
            .bind(row)
            .bind(ord(i))
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

/// Proposed lineage `(predecessor group row, successor group row)`.
pub async fn insert_panel_lineage(
    conn: &mut SqliteConnection,
    proposal_row_id: i64,
    kind: &str,
    pairs: &[(i64, i64)],
) -> DbResult<()> {
    for (i, (predecessor, successor)) in pairs.iter().enumerate() {
        sqlx::query("INSERT INTO proposal_panel_lineage VALUES (?, ?, ?, ?, ?)")
            .bind(proposal_row_id)
            .bind(predecessor)
            .bind(successor)
            .bind(kind)
            .bind(ord(i))
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

pub async fn insert_target_scope(
    conn: &mut SqliteConnection,
    proposal_row_id: i64,
    target_rows: &[i64],
) -> DbResult<()> {
    for (i, row) in target_rows.iter().enumerate() {
        sqlx::query("INSERT INTO proposal_target_scope VALUES (?, ?, ?)")
            .bind(proposal_row_id)
            .bind(row)
            .bind(ord(i))
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

pub struct NewManualReview<'a> {
    pub proposal_row_id: i64,
    pub relation_kind: &'a str,
    pub review_reason: &'a str,
    pub scope_kind: &'a str,
    pub cross_target_association_row_id: Option<i64>,
    pub purpose: Option<&'a str>,
    pub created_sequence: i64,
}

pub async fn insert_manual_review(
    conn: &mut SqliteConnection,
    r: &NewManualReview<'_>,
) -> DbResult<()> {
    sqlx::query(
        "INSERT INTO relation_proposal_manual_review
             (proposal_row_id, relation_kind, review_reason, scope_kind,
              cross_target_association_row_id, purpose, created_sequence)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(r.proposal_row_id)
    .bind(r.relation_kind)
    .bind(r.review_reason)
    .bind(r.scope_kind)
    .bind(r.cross_target_association_row_id)
    .bind(r.purpose)
    .bind(r.created_sequence)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

// ── Acceptance inputs and results ───────────────────────────────────────────

/// Whether an envelope with this public ID exists.
pub async fn evidence_exists(conn: &mut SqliteConnection, public_id: &str) -> DbResult<bool> {
    let row: Option<i64> =
        sqlx::query_scalar("SELECT row_id FROM relation_evidence WHERE public_id = ?")
            .bind(public_id)
            .fetch_optional(&mut *conn)
            .await?;
    Ok(row.is_some())
}

/// `(public_id, revision_number)` of a metadata resolution.
pub async fn resolution_revision(
    conn: &mut SqliteConnection,
    resolution_row_id: i64,
) -> DbResult<Option<(String, i64)>> {
    Ok(sqlx::query_as(
        "SELECT public_id, revision_number FROM session_metadata_resolution WHERE row_id = ?",
    )
    .bind(resolution_row_id)
    .fetch_optional(&mut *conn)
    .await?)
}

/// A session's public ID.
pub async fn session_public_id(
    conn: &mut SqliteConnection,
    session_row_id: i64,
) -> DbResult<String> {
    Ok(sqlx::query_scalar("SELECT public_id FROM session WHERE row_id = ?")
        .bind(session_row_id)
        .fetch_one(&mut *conn)
        .await?)
}

/// A session's accepted metadata-resolution head row, when it has one.
pub async fn session_resolution_head(
    conn: &mut SqliteConnection,
    session_row_id: i64,
) -> DbResult<Option<i64>> {
    Ok(sqlx::query_scalar(
        "SELECT head_resolution_row_id FROM session_metadata_resolution_head
         WHERE session_row_id = ?",
    )
    .bind(session_row_id)
    .fetch_optional(&mut *conn)
    .await?)
}

/// A session's accepted equipment-resolution head row, when it has one.
pub async fn session_equipment_head(
    conn: &mut SqliteConnection,
    session_row_id: i64,
) -> DbResult<Option<i64>> {
    Ok(sqlx::query_scalar(
        "SELECT head_resolution_row_id FROM session_equipment_resolution_head
         WHERE session_row_id = ?",
    )
    .bind(session_row_id)
    .fetch_optional(&mut *conn)
    .await?)
}

/// `(public_id, revision_number)` of an equipment resolution.
pub async fn equipment_resolution_revision(
    conn: &mut SqliteConnection,
    resolution_row_id: i64,
) -> DbResult<Option<(String, i64)>> {
    Ok(sqlx::query_as(
        "SELECT public_id, revision_number FROM session_equipment_resolution WHERE row_id = ?",
    )
    .bind(resolution_row_id)
    .fetch_optional(&mut *conn)
    .await?)
}

/// Why a session is in a proposal's equipment basis, as stored in
/// `proposal_session_evidence.basis_role`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BasisRole {
    KeptRepresentative,
    Member,
    Subject,
    SourceMember,
    DonorMember,
}

impl BasisRole {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::KeptRepresentative => "kept_representative",
            Self::Member => "member",
            Self::Subject => "subject",
            Self::SourceMember => "source_member",
            Self::DonorMember => "donor_member",
        }
    }
}

/// Stamp the metadata- and equipment-resolution heads each basis session
/// has now. A session listed twice keeps its first role, so callers pass the
/// kept representative first.
pub async fn insert_session_evidence(
    conn: &mut SqliteConnection,
    proposal_row_id: i64,
    sessions: &[(i64, BasisRole)],
) -> DbResult<()> {
    for (row, role) in sessions {
        sqlx::query(
            "INSERT OR IGNORE INTO proposal_session_evidence
                 (proposal_row_id, session_row_id, resolution_row_id, equipment_resolution_row_id,
                  basis_role)
             SELECT ?, ?,
                    (SELECT head_resolution_row_id FROM session_metadata_resolution_head
                     WHERE session_row_id = ?),
                    (SELECT head_resolution_row_id FROM session_equipment_resolution_head
                     WHERE session_row_id = ?),
                    ?",
        )
        .bind(proposal_row_id)
        .bind(row)
        .bind(row)
        .bind(row)
        .bind(role.as_str())
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// Stamp each donor group's accepted head revision.
pub async fn insert_donor_revisions(
    conn: &mut SqliteConnection,
    proposal_row_id: i64,
    donors: &[(i64, i64)],
) -> DbResult<()> {
    for (group, revision) in donors {
        sqlx::query("INSERT OR IGNORE INTO proposal_donor_revision VALUES (?, ?, ?)")
            .bind(proposal_row_id)
            .bind(group)
            .bind(revision)
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

/// The equipment a session's accepted equipment-resolution head resolves.
#[derive(Clone, Debug, Eq, PartialEq, sqlx::FromRow)]
pub struct EquipmentFacts {
    pub camera_row_id: Option<i64>,
    pub optical_profile_row_id: Option<i64>,
    /// Reported focal length, else the calculated one.
    pub focal_length_um: Option<i64>,
    pub comparison_severity: String,
}

/// [`EquipmentFacts`] of a session's equipment head; `None` without a head.
pub async fn session_equipment_facts(
    conn: &mut SqliteConnection,
    session_row_id: i64,
) -> DbResult<Option<EquipmentFacts>> {
    Ok(sqlx::query_as(
        "SELECT r.camera_row_id, r.optical_profile_row_id,
                COALESCE(r.focal_length_reported_um, r.focal_length_calculated_um)
                    AS focal_length_um,
                r.comparison_severity
         FROM session_equipment_resolution_head h
         JOIN session_equipment_resolution r ON r.row_id = h.head_resolution_row_id
         WHERE h.session_row_id = ?",
    )
    .bind(session_row_id)
    .fetch_optional(&mut *conn)
    .await?)
}

/// `(predecessor, replacement)` supersession pairs with both sessions in
/// `session_rows`.
pub async fn superseded_pairs(
    conn: &mut SqliteConnection,
    session_rows: &[i64],
) -> DbResult<Vec<(i64, i64)>> {
    let mut pairs = Vec::new();
    for row in session_rows {
        let replacements: Vec<i64> = sqlx::query_scalar(
            "SELECT replacement_session_row_id FROM session_supersession
             WHERE predecessor_session_row_id = ?",
        )
        .bind(row)
        .fetch_all(&mut *conn)
        .await?;
        pairs.extend(
            replacements.into_iter().filter(|r| session_rows.contains(r)).map(|r| (*row, r)),
        );
    }
    Ok(pairs)
}

/// One stamped basis session of a proposal.
#[derive(Clone, Debug, sqlx::FromRow)]
pub struct SessionStamp {
    pub session_row_id: i64,
    pub session_public_id: String,
    pub basis_role: String,
    pub resolution_row_id: Option<i64>,
    pub equipment_resolution_row_id: Option<i64>,
}

/// What `relation_proposal.accept` reads of a pending proposal.
#[derive(Clone, Debug)]
pub struct ProposalInputs {
    pub row_id: i64,
    pub kind: String,
    pub state: String,
    pub revision: i64,
    pub config_revision_row_id: i64,
    pub evidence_row_id: Option<i64>,
    /// Source panel revision `(row_id, public_id)` in ordinal order.
    pub source_panel_revisions: Vec<(i64, String)>,
    /// Subject sessions `(row_id, public_id)` in ordinal order.
    pub subject_sessions: Vec<(i64, String)>,
    /// Proposed member sessions `(row_id, public_id)` in ordinal order.
    pub member_sessions: Vec<(i64, String)>,
    /// The resolution heads stamped per basis session.
    pub session_evidence: Vec<SessionStamp>,
    /// `(donor group row, stamped head revision row)` per donor group.
    pub donor_revisions: Vec<(i64, i64)>,
    /// Canonical target rows of the target scope in ordinal order.
    pub scope_targets: Vec<i64>,
    /// Proposed lineage `(predecessor group row, successor group row)`.
    pub lineage: Vec<(i64, i64)>,
    /// `(relation_kind, scope_kind)` of the manual review, when there is one.
    pub manual: Option<(String, String)>,
}

pub async fn proposal_inputs(
    conn: &mut SqliteConnection,
    public_id: &str,
) -> DbResult<Option<ProposalInputs>> {
    let head: Option<(i64, String, String, i64, i64, Option<i64>)> = sqlx::query_as(
        "SELECT row_id, kind, state, proposal_revision, config_revision_row_id, evidence_row_id
         FROM relation_proposal WHERE public_id = ?",
    )
    .bind(public_id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((row_id, kind, state, revision, config_revision_row_id, evidence_row_id)) = head
    else {
        return Ok(None);
    };
    let source_panel_revisions = sqlx::query_as(
        "SELECT r.row_id, r.public_id FROM proposal_panel_revision_input i
         JOIN panel_group_revision r ON r.row_id = i.panel_revision_row_id
         WHERE i.proposal_row_id = ? AND i.role = 'source' ORDER BY i.ordinal",
    )
    .bind(row_id)
    .fetch_all(&mut *conn)
    .await?;
    let subject_sessions = sqlx::query_as(
        "SELECT s.row_id, s.public_id FROM proposal_session_input i
         JOIN session s ON s.row_id = i.session_row_id
         WHERE i.proposal_row_id = ? AND i.role = 'subject' ORDER BY i.ordinal",
    )
    .bind(row_id)
    .fetch_all(&mut *conn)
    .await?;
    let session_evidence = sqlx::query_as(
        "SELECT e.session_row_id, s.public_id AS session_public_id, e.basis_role,
                e.resolution_row_id, e.equipment_resolution_row_id
         FROM proposal_session_evidence e JOIN session s ON s.row_id = e.session_row_id
         WHERE e.proposal_row_id = ? ORDER BY e.session_row_id",
    )
    .bind(row_id)
    .fetch_all(&mut *conn)
    .await?;
    let donor_revisions = sqlx::query_as(
        "SELECT panel_group_row_id, panel_revision_row_id FROM proposal_donor_revision
         WHERE proposal_row_id = ?",
    )
    .bind(row_id)
    .fetch_all(&mut *conn)
    .await?;
    let scope_targets = sqlx::query_scalar(
        "SELECT canonical_target_row_id FROM proposal_target_scope
         WHERE proposal_row_id = ? ORDER BY ordinal",
    )
    .bind(row_id)
    .fetch_all(&mut *conn)
    .await?;
    let member_sessions = sqlx::query_as(
        "SELECT s.row_id, s.public_id FROM proposal_panel_membership m
         JOIN session s ON s.row_id = m.session_row_id
         WHERE m.proposal_row_id = ? ORDER BY m.ordinal",
    )
    .bind(row_id)
    .fetch_all(&mut *conn)
    .await?;
    let lineage = sqlx::query_as(
        "SELECT predecessor_group_row_id, successor_group_row_id FROM proposal_panel_lineage
         WHERE proposal_row_id = ? ORDER BY ordinal",
    )
    .bind(row_id)
    .fetch_all(&mut *conn)
    .await?;
    let manual =
        sqlx::query_as("SELECT relation_kind, scope_kind FROM relation_proposal_manual_review WHERE proposal_row_id = ?")
            .bind(row_id)
            .fetch_optional(&mut *conn)
            .await?;
    Ok(Some(ProposalInputs {
        row_id,
        kind,
        state,
        revision,
        config_revision_row_id,
        evidence_row_id,
        source_panel_revisions,
        subject_sessions,
        member_sessions,
        session_evidence,
        donor_revisions,
        scope_targets,
        lineage,
        manual,
    }))
}

/// The session rows of a panel revision in ordinal order.
pub async fn revision_session_rows(
    conn: &mut SqliteConnection,
    panel_revision_row_id: i64,
) -> DbResult<Vec<i64>> {
    Ok(sqlx::query_scalar(
        "SELECT session_row_id FROM panel_revision_session
         WHERE panel_revision_row_id = ? ORDER BY ordinal",
    )
    .bind(panel_revision_row_id)
    .fetch_all(&mut *conn)
    .await?)
}

/// The canonical target row of a session, when it has one.
pub async fn session_target_row(
    conn: &mut SqliteConnection,
    session_row_id: i64,
) -> DbResult<Option<i64>> {
    Ok(sqlx::query_scalar("SELECT canonical_target_row_id FROM session WHERE row_id = ?")
        .bind(session_row_id)
        .fetch_optional(&mut *conn)
        .await?
        .flatten())
}

/// The decision snapshot's reference rows for an accepted panel proposal.
pub async fn insert_panel_decision_rows(
    conn: &mut SqliteConnection,
    snapshot_row_id: i64,
    accepted_panel_revisions: &[i64],
    retired_groups: &[i64],
    lineage: &[(i64, i64)],
) -> DbResult<()> {
    for (i, row) in accepted_panel_revisions.iter().enumerate() {
        sqlx::query("INSERT INTO relation_decision_panel_revision VALUES (?, ?, ?)")
            .bind(snapshot_row_id)
            .bind(row)
            .bind(ord(i))
            .execute(&mut *conn)
            .await?;
    }
    for (i, row) in retired_groups.iter().enumerate() {
        sqlx::query("INSERT INTO relation_decision_retired_panel_group VALUES (?, ?, ?)")
            .bind(snapshot_row_id)
            .bind(row)
            .bind(ord(i))
            .execute(&mut *conn)
            .await?;
    }
    for (i, (predecessor, successor)) in lineage.iter().enumerate() {
        sqlx::query("INSERT INTO relation_decision_panel_lineage VALUES (?, ?, ?, ?)")
            .bind(snapshot_row_id)
            .bind(predecessor)
            .bind(successor)
            .bind(ord(i))
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

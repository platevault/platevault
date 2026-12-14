// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only
#![allow(clippy::missing_errors_doc, clippy::too_many_lines, clippy::type_complexity)]

//! Spec 062 relation proposal commands: the reads behind
//! `relation_proposal.list` and `.query`, and the writes behind
//! `.manual.create`, `.accept` and `.reject` that the older proposal
//! repository ([`super::proposals`]) does not cover (bead astro_plan-sgupp).
//!
//! Every function runs on the caller's connection, inside the caller's
//! transaction. Values are in stored units: ppm, micro degrees, micro values.

use persistence_core::DbResult;
use sqlx::SqliteConnection;

// ── Evidence ────────────────────────────────────────────────────────────────

/// One measurement of an evidence envelope, in stored units.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MeasurementRow {
    pub key: String,
    pub measured_value_micro: i64,
    pub unit: String,
    pub comparison: String,
    pub threshold_value_micro: i64,
    pub outcome: String,
    pub source_evidence_digest: String,
}

/// A `relation_evidence` envelope with its three child lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EvidenceRow {
    pub public_id: String,
    pub target_compatibility: String,
    pub parity: String,
    pub acquisition_geometry: String,
    pub equipment: String,
    pub footprint_coverage_ppm: Option<i64>,
    pub centre_separation_ppm: Option<i64>,
    pub residual_sky_rotation_udeg: Option<i64>,
    pub settings_revision_row_id: i64,
    pub input_digest: String,
    pub missing_codes: Vec<String>,
    /// `(lower_udeg, upper_udeg)` closed intervals.
    pub allowed_rotations: Vec<(i64, i64)>,
    pub measurements: Vec<MeasurementRow>,
}

/// Whether an envelope with this public ID exists.
pub async fn evidence_public_id_exists(
    conn: &mut SqliteConnection,
    public_id: &str,
) -> DbResult<bool> {
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM relation_evidence WHERE public_id = ?")
        .bind(public_id)
        .fetch_one(&mut *conn)
        .await?;
    Ok(n > 0)
}

/// Insert an envelope and its children; returns its row ID.
pub async fn insert_evidence(
    conn: &mut SqliteConnection,
    e: &EvidenceRow,
    created_sequence: i64,
    created_at: &str,
) -> DbResult<i64> {
    let row_id: i64 = sqlx::query_scalar(
        "INSERT INTO relation_evidence
             (public_id, target_compatibility, parity, acquisition_geometry, equipment,
              footprint_coverage_ppm, centre_separation_ppm, residual_sky_rotation_udeg,
              settings_revision_row_id, input_digest, created_sequence, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING row_id",
    )
    .bind(&e.public_id)
    .bind(&e.target_compatibility)
    .bind(&e.parity)
    .bind(&e.acquisition_geometry)
    .bind(&e.equipment)
    .bind(e.footprint_coverage_ppm)
    .bind(e.centre_separation_ppm)
    .bind(e.residual_sky_rotation_udeg)
    .bind(e.settings_revision_row_id)
    .bind(&e.input_digest)
    .bind(created_sequence)
    .bind(created_at)
    .fetch_one(&mut *conn)
    .await?;
    for (ordinal, code) in (0_i64..).zip(&e.missing_codes) {
        sqlx::query(
            "INSERT INTO relation_evidence_missing_code
                 (evidence_row_id, ordinal, code, created_sequence) VALUES (?, ?, ?, ?)",
        )
        .bind(row_id)
        .bind(ordinal)
        .bind(code)
        .bind(created_sequence)
        .execute(&mut *conn)
        .await?;
    }
    for (ordinal, (lower, upper)) in (0_i64..).zip(&e.allowed_rotations) {
        sqlx::query(
            "INSERT INTO relation_evidence_allowed_rotation
                 (evidence_row_id, ordinal, lower_udeg, upper_udeg, created_sequence)
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(row_id)
        .bind(ordinal)
        .bind(lower)
        .bind(upper)
        .bind(created_sequence)
        .execute(&mut *conn)
        .await?;
    }
    for (ordinal, m) in (0_i64..).zip(&e.measurements) {
        sqlx::query(
            "INSERT INTO relation_evidence_measurement
                 (evidence_row_id, ordinal, measurement_key, measured_value_micro, unit,
                  comparison, threshold_value_micro, outcome, source_evidence_digest,
                  created_sequence)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(row_id)
        .bind(ordinal)
        .bind(&m.key)
        .bind(m.measured_value_micro)
        .bind(&m.unit)
        .bind(&m.comparison)
        .bind(m.threshold_value_micro)
        .bind(&m.outcome)
        .bind(&m.source_evidence_digest)
        .bind(created_sequence)
        .execute(&mut *conn)
        .await?;
    }
    Ok(row_id)
}

/// Read an envelope by row ID.
pub async fn fetch_evidence(conn: &mut SqliteConnection, row_id: i64) -> DbResult<EvidenceRow> {
    let (
        public_id,
        target_compatibility,
        parity,
        acquisition_geometry,
        equipment,
        footprint_coverage_ppm,
        centre_separation_ppm,
        residual_sky_rotation_udeg,
        settings_revision_row_id,
        input_digest,
    ): (
        String,
        String,
        String,
        String,
        String,
        Option<i64>,
        Option<i64>,
        Option<i64>,
        i64,
        String,
    ) = sqlx::query_as(
        "SELECT public_id, target_compatibility, parity, acquisition_geometry, equipment,
                    footprint_coverage_ppm, centre_separation_ppm, residual_sky_rotation_udeg,
                    settings_revision_row_id, input_digest
             FROM relation_evidence WHERE row_id = ?",
    )
    .bind(row_id)
    .fetch_one(&mut *conn)
    .await?;
    let missing_codes = sqlx::query_scalar(
        "SELECT code FROM relation_evidence_missing_code WHERE evidence_row_id = ? ORDER BY ordinal",
    )
    .bind(row_id)
    .fetch_all(&mut *conn)
    .await?;
    let allowed_rotations = sqlx::query_as(
        "SELECT lower_udeg, upper_udeg FROM relation_evidence_allowed_rotation
         WHERE evidence_row_id = ? ORDER BY ordinal",
    )
    .bind(row_id)
    .fetch_all(&mut *conn)
    .await?;
    let rows: Vec<(String, i64, String, String, i64, String, String)> = sqlx::query_as(
        "SELECT measurement_key, measured_value_micro, unit, comparison, threshold_value_micro,
                outcome, source_evidence_digest
         FROM relation_evidence_measurement WHERE evidence_row_id = ? ORDER BY ordinal",
    )
    .bind(row_id)
    .fetch_all(&mut *conn)
    .await?;
    let measurements = rows
        .into_iter()
        .map(|(key, measured, unit, comparison, threshold, outcome, digest)| MeasurementRow {
            key,
            measured_value_micro: measured,
            unit,
            comparison,
            threshold_value_micro: threshold,
            outcome,
            source_evidence_digest: digest,
        })
        .collect();
    Ok(EvidenceRow {
        public_id,
        target_compatibility,
        parity,
        acquisition_geometry,
        equipment,
        footprint_coverage_ppm,
        centre_separation_ppm,
        residual_sky_rotation_udeg,
        settings_revision_row_id,
        input_digest,
        missing_codes,
        allowed_rotations,
        measurements,
    })
}

/// Copy an envelope under a new public ID. A panel or mosaic revision records
/// an envelope of its own, and a link column is unique, so each output
/// revision of an accepted proposal gets a copy (data-model.md).
pub async fn copy_evidence(
    conn: &mut SqliteConnection,
    source_row_id: i64,
    new_public_id: &str,
    created_sequence: i64,
    created_at: &str,
) -> DbResult<i64> {
    let mut copy = fetch_evidence(conn, source_row_id).await?;
    new_public_id.clone_into(&mut copy.public_id);
    insert_evidence(conn, &copy, created_sequence, created_at).await
}

// ── Proposal inputs and outputs ────────────────────────────────────────────

/// The manual review a `manual_relation` proposal carries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManualReviewRow {
    pub relation_kind: String,
    pub review_reason: String,
    pub target_scope_kind: String,
    pub association_row_id: Option<i64>,
    pub purpose: Option<String>,
}

/// Everything a proposal stores besides its row: inputs, outputs and scope.
/// Every list is stored in order; the position is the ordinal.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProposalParts {
    /// `(panel revision row, role)`; roles are `source` and `subject`.
    pub panel_revision_inputs: Vec<(i64, &'static str)>,
    /// `(mosaic revision row, role)`.
    pub mosaic_revision_inputs: Vec<(i64, &'static str)>,
    /// `(session row, role)`.
    pub session_inputs: Vec<(i64, &'static str)>,
    /// `(destination panel group row or None, session row)`.
    pub panel_memberships: Vec<(Option<i64>, i64)>,
    /// `(destination mosaic row or None, panel revision row)`.
    pub mosaic_memberships: Vec<(Option<i64>, i64)>,
    /// Edge evidence rows.
    pub edges: Vec<i64>,
    /// `(predecessor group row, successor group row, kind)`.
    pub panel_lineage: Vec<(i64, i64, &'static str)>,
    /// `(predecessor mosaic row, successor mosaic row, kind)`.
    pub mosaic_lineage: Vec<(i64, i64, &'static str)>,
    /// The public ID a merge proposal gives its new group or mosaic. Its
    /// predecessors are the proposal's source revisions; the successor does not
    /// exist until acceptance, so no lineage row can name it.
    pub merge_successor: Option<String>,
    /// Canonical target rows of the proposal's scope.
    pub target_rows: Vec<i64>,
}

/// A new pending `manual_relation` proposal.
#[derive(Clone, Debug)]
pub struct NewManualProposal<'a> {
    pub public_id: &'a str,
    pub basis_digest: &'a str,
    pub evidence_digest: &'a str,
    pub config_revision_row_id: i64,
    pub evidence_row_id: i64,
    pub created_by_actor_row_id: i64,
    pub created_sequence: i64,
    pub created_at: &'a str,
    pub review: ManualReviewRow,
    pub parts: ProposalParts,
}

/// Insert a pending manual proposal with its review, inputs and outputs, and
/// its first visibility-history row; returns its row ID.
pub async fn insert_manual_proposal(
    conn: &mut SqliteConnection,
    p: &NewManualProposal<'_>,
) -> DbResult<i64> {
    let row_id: i64 = sqlx::query_scalar(
        "INSERT INTO relation_proposal
             (public_id, proposal_revision, kind, basis_digest, evidence_digest,
              config_revision_row_id, state, created_sequence, created_at,
              evidence_row_id, created_by_actor_row_id)
         VALUES (?, 1, 'manual_relation', ?, ?, ?, 'pending', ?, ?, ?, ?) RETURNING row_id",
    )
    .bind(p.public_id)
    .bind(p.basis_digest)
    .bind(p.evidence_digest)
    .bind(p.config_revision_row_id)
    .bind(p.created_sequence)
    .bind(p.created_at)
    .bind(p.evidence_row_id)
    .bind(p.created_by_actor_row_id)
    .fetch_one(&mut *conn)
    .await?;
    sqlx::query(
        "INSERT INTO relation_proposal_visibility_history
             (proposal_row_id, proposal_revision, state, visible_sequence)
         VALUES (?, 1, 'pending', ?)",
    )
    .bind(row_id)
    .bind(p.created_sequence)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "INSERT INTO relation_proposal_manual_review
             (proposal_row_id, relation_kind, review_reason, target_scope_kind,
              cross_target_association_row_id, purpose, created_sequence)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(row_id)
    .bind(&p.review.relation_kind)
    .bind(&p.review.review_reason)
    .bind(&p.review.target_scope_kind)
    .bind(p.review.association_row_id)
    .bind(&p.review.purpose)
    .bind(p.created_sequence)
    .execute(&mut *conn)
    .await?;
    insert_parts(conn, row_id, &p.parts).await?;
    Ok(row_id)
}

/// Record the identity a merge proposal names for its new group or mosaic.
async fn insert_merge_successor(
    conn: &mut SqliteConnection,
    proposal_row_id: i64,
    successor: Option<&str>,
) -> DbResult<()> {
    if let Some(successor) = successor {
        sqlx::query(
            "INSERT INTO proposal_merge_successor (proposal_row_id, successor_public_id)
             VALUES (?, ?)",
        )
        .bind(proposal_row_id)
        .bind(successor)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

async fn insert_parts(
    conn: &mut SqliteConnection,
    proposal_row_id: i64,
    parts: &ProposalParts,
) -> DbResult<()> {
    for (ordinal, (row, role)) in (0_i64..).zip(&parts.panel_revision_inputs) {
        sqlx::query(
            "INSERT INTO proposal_panel_revision_input
                 (proposal_row_id, panel_revision_row_id, role, ordinal) VALUES (?, ?, ?, ?)",
        )
        .bind(proposal_row_id)
        .bind(row)
        .bind(role)
        .bind(ordinal)
        .execute(&mut *conn)
        .await?;
    }
    for (ordinal, (row, role)) in (0_i64..).zip(&parts.mosaic_revision_inputs) {
        sqlx::query(
            "INSERT INTO proposal_mosaic_revision_input
                 (proposal_row_id, mosaic_revision_row_id, role, ordinal) VALUES (?, ?, ?, ?)",
        )
        .bind(proposal_row_id)
        .bind(row)
        .bind(role)
        .bind(ordinal)
        .execute(&mut *conn)
        .await?;
    }
    for (ordinal, (row, role)) in (0_i64..).zip(&parts.session_inputs) {
        sqlx::query(
            "INSERT INTO proposal_session_input
                 (proposal_row_id, session_row_id, role, ordinal) VALUES (?, ?, ?, ?)",
        )
        .bind(proposal_row_id)
        .bind(row)
        .bind(role)
        .bind(ordinal)
        .execute(&mut *conn)
        .await?;
    }
    for (ordinal, (destination, session)) in (0_i64..).zip(&parts.panel_memberships) {
        sqlx::query(
            "INSERT INTO proposal_panel_membership
                 (proposal_row_id, destination_group_row_id, session_row_id, ordinal)
             VALUES (?, ?, ?, ?)",
        )
        .bind(proposal_row_id)
        .bind(destination)
        .bind(session)
        .bind(ordinal)
        .execute(&mut *conn)
        .await?;
    }
    for (ordinal, (destination, panel_revision)) in (0_i64..).zip(&parts.mosaic_memberships) {
        sqlx::query(
            "INSERT INTO proposal_mosaic_membership
                 (proposal_row_id, destination_mosaic_row_id, panel_revision_row_id, ordinal)
             VALUES (?, ?, ?, ?)",
        )
        .bind(proposal_row_id)
        .bind(destination)
        .bind(panel_revision)
        .bind(ordinal)
        .execute(&mut *conn)
        .await?;
    }
    for (ordinal, edge) in (0_i64..).zip(&parts.edges) {
        sqlx::query(
            "INSERT INTO proposal_mosaic_edge
                 (proposal_row_id, edge_evidence_row_id, ordinal) VALUES (?, ?, ?)",
        )
        .bind(proposal_row_id)
        .bind(edge)
        .bind(ordinal)
        .execute(&mut *conn)
        .await?;
    }
    for (ordinal, (pred, succ, kind)) in (0_i64..).zip(&parts.panel_lineage) {
        sqlx::query(
            "INSERT INTO proposal_panel_lineage
                 (proposal_row_id, predecessor_group_row_id, successor_group_row_id, kind, ordinal)
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(proposal_row_id)
        .bind(pred)
        .bind(succ)
        .bind(kind)
        .bind(ordinal)
        .execute(&mut *conn)
        .await?;
    }
    for (ordinal, (pred, succ, kind)) in (0_i64..).zip(&parts.mosaic_lineage) {
        sqlx::query(
            "INSERT INTO proposal_mosaic_lineage
                 (proposal_row_id, predecessor_mosaic_row_id, successor_mosaic_row_id, kind,
                  ordinal)
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(proposal_row_id)
        .bind(pred)
        .bind(succ)
        .bind(kind)
        .bind(ordinal)
        .execute(&mut *conn)
        .await?;
    }
    insert_merge_successor(conn, proposal_row_id, parts.merge_successor.as_deref()).await?;
    for (ordinal, target) in (0_i64..).zip(&parts.target_rows) {
        sqlx::query(
            "INSERT INTO proposal_target_scope
                 (proposal_row_id, canonical_target_row_id, ordinal) VALUES (?, ?, ?)",
        )
        .bind(proposal_row_id)
        .bind(target)
        .bind(ordinal)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// A stored proposal's inputs and outputs, as [`ProposalParts`] holds them.
pub async fn fetch_parts(
    conn: &mut SqliteConnection,
    proposal_row_id: i64,
) -> DbResult<ProposalParts> {
    let mut parts = ProposalParts::default();
    for (row, role) in sqlx::query_as::<_, (i64, String)>(
        "SELECT panel_revision_row_id, role FROM proposal_panel_revision_input
         WHERE proposal_row_id = ? ORDER BY ordinal",
    )
    .bind(proposal_row_id)
    .fetch_all(&mut *conn)
    .await?
    {
        parts.panel_revision_inputs.push((row, static_role(&role)));
    }
    for (row, role) in sqlx::query_as::<_, (i64, String)>(
        "SELECT mosaic_revision_row_id, role FROM proposal_mosaic_revision_input
         WHERE proposal_row_id = ? ORDER BY ordinal",
    )
    .bind(proposal_row_id)
    .fetch_all(&mut *conn)
    .await?
    {
        parts.mosaic_revision_inputs.push((row, static_role(&role)));
    }
    for (row, role) in sqlx::query_as::<_, (i64, String)>(
        "SELECT session_row_id, role FROM proposal_session_input
         WHERE proposal_row_id = ? ORDER BY ordinal",
    )
    .bind(proposal_row_id)
    .fetch_all(&mut *conn)
    .await?
    {
        parts.session_inputs.push((row, static_role(&role)));
    }
    parts.panel_memberships = sqlx::query_as(
        "SELECT destination_group_row_id, session_row_id FROM proposal_panel_membership
         WHERE proposal_row_id = ? ORDER BY ordinal",
    )
    .bind(proposal_row_id)
    .fetch_all(&mut *conn)
    .await?;
    parts.mosaic_memberships = sqlx::query_as(
        "SELECT destination_mosaic_row_id, panel_revision_row_id FROM proposal_mosaic_membership
         WHERE proposal_row_id = ? ORDER BY ordinal",
    )
    .bind(proposal_row_id)
    .fetch_all(&mut *conn)
    .await?;
    parts.edges = sqlx::query_scalar(
        "SELECT edge_evidence_row_id FROM proposal_mosaic_edge
         WHERE proposal_row_id = ? ORDER BY ordinal",
    )
    .bind(proposal_row_id)
    .fetch_all(&mut *conn)
    .await?;
    for (pred, succ, kind) in sqlx::query_as::<_, (i64, i64, String)>(
        "SELECT predecessor_group_row_id, successor_group_row_id, kind FROM proposal_panel_lineage
         WHERE proposal_row_id = ? ORDER BY ordinal",
    )
    .bind(proposal_row_id)
    .fetch_all(&mut *conn)
    .await?
    {
        parts.panel_lineage.push((pred, succ, static_kind(&kind)));
    }
    for (pred, succ, kind) in sqlx::query_as::<_, (i64, i64, String)>(
        "SELECT predecessor_mosaic_row_id, successor_mosaic_row_id, kind
         FROM proposal_mosaic_lineage WHERE proposal_row_id = ? ORDER BY ordinal",
    )
    .bind(proposal_row_id)
    .fetch_all(&mut *conn)
    .await?
    {
        parts.mosaic_lineage.push((pred, succ, static_kind(&kind)));
    }
    parts.merge_successor = sqlx::query_scalar(
        "SELECT successor_public_id FROM proposal_merge_successor WHERE proposal_row_id = ?",
    )
    .bind(proposal_row_id)
    .fetch_optional(&mut *conn)
    .await?;
    parts.target_rows = sqlx::query_scalar(
        "SELECT canonical_target_row_id FROM proposal_target_scope
         WHERE proposal_row_id = ? ORDER BY ordinal",
    )
    .bind(proposal_row_id)
    .fetch_all(&mut *conn)
    .await?;
    Ok(parts)
}

fn static_role(role: &str) -> &'static str {
    if role == "source" {
        "source"
    } else {
        "subject"
    }
}

fn static_kind(kind: &str) -> &'static str {
    match kind {
        "split" => "split",
        "merge" => "merge",
        _ => "identity_change",
    }
}

// ── Proposal reads ──────────────────────────────────────────────────────────

/// The manual review of a stored proposal, with scope IDs resolved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManualReviewView {
    pub relation_kind: String,
    pub review_reason: String,
    pub target_scope_kind: String,
    pub association_public_id: Option<String>,
    pub purpose: Option<String>,
    pub target_public_ids: Vec<String>,
}

/// A decision as the proposal shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecisionView {
    /// `accepted`, `rejected` or `corrected`.
    pub decision_kind: String,
    pub decision_snapshot_public_id: String,
    pub decided_at: String,
    pub reason: String,
    pub audit_public_id: String,
}

/// A proposal row with everything `RelationProposal` needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProposalView {
    pub row_id: i64,
    pub public_id: String,
    pub proposal_revision: i64,
    pub kind: String,
    pub state: String,
    pub basis_digest: String,
    pub created_at: String,
    pub created_sequence: i64,
    /// `None` for a proposal stored before migration 3.
    pub created_by_public_id: Option<String>,
    pub evidence_row_id: Option<i64>,
    /// The matching-settings revision number of the envelope.
    pub settings_revision_number: Option<i64>,
    pub source_revision_count: i64,
    pub subject_count: i64,
    pub proposed_membership_count: i64,
    pub proposed_edge_count: i64,
    pub proposed_lineage_count: i64,
    pub manual: Option<ManualReviewView>,
    pub decision: Option<DecisionView>,
    pub superseded_by_public_id: Option<String>,
}

#[derive(sqlx::FromRow)]
struct ProposalRow {
    row_id: i64,
    public_id: String,
    kind: String,
    basis_digest: String,
    created_sequence: i64,
    created_at: String,
    state: String,
    proposal_revision: i64,
    created_by_public_id: Option<String>,
    evidence_row_id: Option<i64>,
    settings_revision_number: Option<i64>,
    source_revision_count: i64,
    subject_count: i64,
    proposed_membership_count: i64,
    proposed_edge_count: i64,
    proposed_lineage_count: i64,
    superseded_by_public_id: Option<String>,
}

/// Columns of [`ProposalRow`]. `?1` is the read watermark, or NULL for the
/// current state: at a watermark the state and revision come from the
/// visibility history, and a proposal created after it does not exist.
macro_rules! proposal_select {
    () => {
        "
    SELECT p.row_id, p.public_id, p.kind, p.basis_digest, p.created_sequence, p.created_at,
           CASE WHEN ?1 IS NULL THEN p.state ELSE COALESCE(h.state, 'pending') END AS state,
           CASE WHEN ?1 IS NULL THEN p.proposal_revision ELSE COALESCE(h.proposal_revision, 1) END AS proposal_revision,
           a.public_id AS created_by_public_id, p.evidence_row_id,
           s.revision_number AS settings_revision_number,
           (SELECT COUNT(*) FROM proposal_panel_revision_input i
             WHERE i.proposal_row_id = p.row_id AND i.role = 'source')
           + (SELECT COUNT(*) FROM proposal_mosaic_revision_input i
             WHERE i.proposal_row_id = p.row_id AND i.role = 'source') AS source_revision_count,
           (SELECT COUNT(*) FROM proposal_session_input i
             WHERE i.proposal_row_id = p.row_id AND i.role = 'subject')
           + (SELECT COUNT(*) FROM proposal_panel_revision_input i
             WHERE i.proposal_row_id = p.row_id AND i.role = 'subject')
           + (SELECT COUNT(*) FROM proposal_mosaic_revision_input i
             WHERE i.proposal_row_id = p.row_id AND i.role = 'subject') AS subject_count,
           (SELECT COUNT(*) FROM proposal_panel_membership m WHERE m.proposal_row_id = p.row_id)
           + (SELECT COUNT(*) FROM proposal_mosaic_membership m WHERE m.proposal_row_id = p.row_id) AS proposed_membership_count,
           (SELECT COUNT(*) FROM proposal_mosaic_edge e WHERE e.proposal_row_id = p.row_id)
               AS proposed_edge_count,
           (SELECT COUNT(*) FROM proposal_panel_lineage l WHERE l.proposal_row_id = p.row_id)
            + (SELECT COUNT(*) FROM proposal_mosaic_lineage l WHERE l.proposal_row_id = p.row_id)
            + CASE WHEN EXISTS (SELECT 1 FROM proposal_merge_successor s WHERE s.proposal_row_id = p.row_id)
                   THEN (SELECT COUNT(*) FROM proposal_panel_revision_input i
                         WHERE i.proposal_row_id = p.row_id AND i.role = 'source')
                      + (SELECT COUNT(*) FROM proposal_mosaic_revision_input i
                         WHERE i.proposal_row_id = p.row_id AND i.role = 'source')
                   ELSE 0 END AS proposed_lineage_count,
           CASE WHEN ?1 IS NULL OR COALESCE(h.state, 'pending') = 'superseded'
                THEN sup.public_id END AS superseded_by_public_id
    FROM relation_proposal p
    LEFT JOIN relation_proposal_visibility_history h
           ON h.proposal_row_id = p.row_id AND ?1 IS NOT NULL
          AND h.visible_sequence <= ?1 AND (h.hidden_sequence IS NULL OR h.hidden_sequence > ?1)
    LEFT JOIN spec062_actor a ON a.row_id = p.created_by_actor_row_id
    LEFT JOIN relation_evidence ev ON ev.row_id = p.evidence_row_id
    LEFT JOIN matching_settings_revision s ON s.row_id = ev.settings_revision_row_id
    LEFT JOIN relation_proposal sup ON sup.row_id = p.superseded_by_proposal_row_id"
    };
}

async fn finish_view(conn: &mut SqliteConnection, row: ProposalRow) -> DbResult<ProposalView> {
    let ProposalRow {
        row_id,
        public_id,
        kind,
        basis_digest,
        created_sequence,
        created_at,
        state,
        proposal_revision,
        created_by_public_id,
        evidence_row_id,
        settings_revision_number,
        source_revision_count,
        subject_count,
        proposed_membership_count,
        proposed_edge_count,
        proposed_lineage_count,
        superseded_by_public_id,
    } = row;
    let manual = fetch_manual_review(conn, row_id).await?;
    let decision = if state == "pending" { None } else { fetch_decision(conn, row_id).await? };
    Ok(ProposalView {
        row_id,
        public_id,
        proposal_revision,
        kind,
        state,
        basis_digest,
        created_at,
        created_sequence,
        created_by_public_id,
        evidence_row_id,
        settings_revision_number,
        source_revision_count,
        subject_count,
        proposed_membership_count,
        proposed_edge_count,
        proposed_lineage_count,
        manual,
        decision,
        superseded_by_public_id,
    })
}

async fn fetch_manual_review(
    conn: &mut SqliteConnection,
    proposal_row_id: i64,
) -> DbResult<Option<ManualReviewView>> {
    let row: Option<(String, String, String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT m.relation_kind, m.review_reason, m.target_scope_kind, c.public_id, m.purpose
         FROM relation_proposal_manual_review m
         LEFT JOIN cross_target_association c ON c.row_id = m.cross_target_association_row_id
         WHERE m.proposal_row_id = ?",
    )
    .bind(proposal_row_id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((relation_kind, review_reason, target_scope_kind, association_public_id, purpose)) =
        row
    else {
        return Ok(None);
    };
    let target_public_ids = sqlx::query_scalar(
        "SELECT t.public_id FROM proposal_target_scope s
         JOIN spec062_target t ON t.row_id = s.canonical_target_row_id
         WHERE s.proposal_row_id = ? ORDER BY s.ordinal",
    )
    .bind(proposal_row_id)
    .fetch_all(&mut *conn)
    .await?;
    Ok(Some(ManualReviewView {
        relation_kind,
        review_reason,
        target_scope_kind,
        association_public_id,
        purpose,
        target_public_ids,
    }))
}

async fn fetch_decision(
    conn: &mut SqliteConnection,
    proposal_row_id: i64,
) -> DbResult<Option<DecisionView>> {
    let row: Option<(String, String, String, String, String)> = sqlx::query_as(
        "SELECT d.decision_kind, d.public_id, d.created_at, d.reason_code, a.public_id
         FROM relation_decision_snapshot d
         JOIN audit_event a ON a.row_id = d.audit_row_id
         WHERE d.proposal_row_id = ? ORDER BY d.proposal_revision DESC LIMIT 1",
    )
    .bind(proposal_row_id)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(row.map(
        |(decision_kind, decision_snapshot_public_id, decided_at, reason, audit_public_id)| {
            DecisionView {
                decision_kind,
                decision_snapshot_public_id,
                decided_at,
                reason,
                audit_public_id,
            }
        },
    ))
}

/// One proposal by public ID, at `watermark` or as it is now. `None` when it
/// does not exist (at the watermark).
pub async fn fetch_proposal_view(
    conn: &mut SqliteConnection,
    public_id: &str,
    watermark: Option<i64>,
) -> DbResult<Option<ProposalView>> {
    let row: Option<ProposalRow> = sqlx::query_as(concat!(
        proposal_select!(),
        " WHERE p.public_id = ?2 AND (?1 IS NULL OR p.created_sequence <= ?1)"
    ))
    .bind(watermark)
    .bind(public_id)
    .fetch_optional(&mut *conn)
    .await?;
    match row {
        Some(row) => Ok(Some(finish_view(conn, row).await?)),
        None => Ok(None),
    }
}

/// Filters of a proposal page; every one is optional.
#[derive(Clone, Debug, Default)]
pub struct ProposalFilter<'a> {
    pub state: Option<&'a str>,
    pub kind: Option<&'a str>,
    /// A canonical target the proposal's scope includes.
    pub target_public_id: Option<&'a str>,
    /// A session the proposal names as input, subject or member.
    pub session_row_id: Option<i64>,
    /// A panel revision's group the proposal names.
    pub panel_group_row_id: Option<i64>,
    /// A mosaic the proposal names as a member's destination or revision input.
    pub mosaic_row_id: Option<i64>,
}

/// A page of proposals at `watermark`, ordered `created_at DESC, public_id ASC`
/// after the `(created_at, public_id)` key.
pub async fn list_proposal_views(
    conn: &mut SqliteConnection,
    watermark: i64,
    filter: &ProposalFilter<'_>,
    after: Option<(&str, &str)>,
    limit: u32,
) -> DbResult<Vec<ProposalView>> {
    let rows: Vec<ProposalRow> = sqlx::query_as(concat!(
        proposal_select!(),
        "
         WHERE p.created_sequence <= ?1
           AND (?2 IS NULL OR COALESCE(h.state, 'pending') = ?2)
           AND (?3 IS NULL OR p.kind = ?3)
           AND (?4 IS NULL OR EXISTS (
                SELECT 1 FROM proposal_target_scope s
                JOIN spec062_target t ON t.row_id = s.canonical_target_row_id
                WHERE s.proposal_row_id = p.row_id AND t.public_id = ?4))
           AND (?5 IS NULL OR EXISTS (
                SELECT 1 FROM proposal_session_input i
                WHERE i.proposal_row_id = p.row_id AND i.session_row_id = ?5
                  AND i.role = 'subject'))
           AND (?6 IS NULL OR EXISTS (
                SELECT 1 FROM proposal_panel_revision_input i
                JOIN panel_group_revision r ON r.row_id = i.panel_revision_row_id
                WHERE i.proposal_row_id = p.row_id AND r.panel_group_row_id = ?6
                  AND i.role = 'subject'))
           AND (?7 IS NULL OR EXISTS (
                SELECT 1 FROM proposal_mosaic_revision_input i
                JOIN mosaic_revision r ON r.row_id = i.mosaic_revision_row_id
                WHERE i.proposal_row_id = p.row_id AND r.mosaic_row_id = ?7
                  AND i.role = 'subject'))
           AND (?8 IS NULL OR p.created_at < ?8 OR (p.created_at = ?8 AND p.public_id > ?9))
         ORDER BY p.created_at DESC, p.public_id ASC
         LIMIT ?10"
    ))
    .bind(watermark)
    .bind(filter.state)
    .bind(filter.kind)
    .bind(filter.target_public_id)
    .bind(filter.session_row_id)
    .bind(filter.panel_group_row_id)
    .bind(filter.mosaic_row_id)
    .bind(after.map(|(at, _)| at))
    .bind(after.map(|(_, id)| id))
    .bind(i64::from(limit))
    .fetch_all(&mut *conn)
    .await?;
    let mut views = Vec::with_capacity(rows.len());
    for row in rows {
        views.push(finish_view(conn, row).await?);
    }
    Ok(views)
}

// ── Decision writes ─────────────────────────────────────────────────────────

/// One `audit_event` row about a proposal.
#[derive(Clone, Debug)]
pub struct ProposalAudit<'a> {
    pub public_id: &'a str,
    pub command_row_id: i64,
    pub proposal_row_id: i64,
    pub actor_row_id: i64,
    pub action: &'a str,
    /// `applied` or `refused`.
    pub outcome: &'a str,
    pub reason_code: &'a str,
    pub payload_json: &'a str,
    pub created_sequence: i64,
    pub occurred_at: &'a str,
}

/// Insert an audit row; returns its row ID.
pub async fn insert_proposal_audit(
    conn: &mut SqliteConnection,
    a: &ProposalAudit<'_>,
) -> DbResult<i64> {
    Ok(sqlx::query_scalar(
        "INSERT INTO audit_event
             (public_id, command_row_id, proposal_row_id, actor_row_id, action, outcome,
              reason_code, payload_json, created_sequence, occurred_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING row_id",
    )
    .bind(a.public_id)
    .bind(a.command_row_id)
    .bind(a.proposal_row_id)
    .bind(a.actor_row_id)
    .bind(a.action)
    .bind(a.outcome)
    .bind(a.reason_code)
    .bind(a.payload_json)
    .bind(a.created_sequence)
    .bind(a.occurred_at)
    .fetch_one(&mut *conn)
    .await?)
}

/// The result rows of an accepted proposal, by kind; the decision snapshot
/// lists them for the paginated `decision_*` reads.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DecisionResults {
    pub panel_revisions: Vec<i64>,
    pub mosaic_revisions: Vec<i64>,
    pub retired_panel_groups: Vec<i64>,
    pub retired_mosaics: Vec<i64>,
    pub panel_lineage: Vec<(i64, i64)>,
    pub mosaic_lineage: Vec<(i64, i64)>,
}

/// Record an accepted proposal's results under its decision snapshot.
pub async fn insert_decision_results(
    conn: &mut SqliteConnection,
    snapshot_row_id: i64,
    r: &DecisionResults,
) -> DbResult<()> {
    for (ordinal, row) in (0_i64..).zip(&r.panel_revisions) {
        sqlx::query(
            "INSERT INTO relation_decision_panel_revision
                 (decision_snapshot_row_id, panel_revision_row_id, ordinal) VALUES (?, ?, ?)",
        )
        .bind(snapshot_row_id)
        .bind(row)
        .bind(ordinal)
        .execute(&mut *conn)
        .await?;
    }
    for (ordinal, row) in (0_i64..).zip(&r.mosaic_revisions) {
        sqlx::query(
            "INSERT INTO relation_decision_mosaic_revision
                 (decision_snapshot_row_id, mosaic_revision_row_id, ordinal) VALUES (?, ?, ?)",
        )
        .bind(snapshot_row_id)
        .bind(row)
        .bind(ordinal)
        .execute(&mut *conn)
        .await?;
    }
    for (ordinal, row) in (0_i64..).zip(&r.retired_panel_groups) {
        sqlx::query(
            "INSERT INTO relation_decision_retired_panel_group
                 (decision_snapshot_row_id, panel_group_row_id, ordinal) VALUES (?, ?, ?)",
        )
        .bind(snapshot_row_id)
        .bind(row)
        .bind(ordinal)
        .execute(&mut *conn)
        .await?;
    }
    for (ordinal, row) in (0_i64..).zip(&r.retired_mosaics) {
        sqlx::query(
            "INSERT INTO relation_decision_retired_mosaic
                 (decision_snapshot_row_id, mosaic_row_id, ordinal) VALUES (?, ?, ?)",
        )
        .bind(snapshot_row_id)
        .bind(row)
        .bind(ordinal)
        .execute(&mut *conn)
        .await?;
    }
    for (ordinal, (pred, succ)) in (0_i64..).zip(&r.panel_lineage) {
        sqlx::query(
            "INSERT INTO relation_decision_panel_lineage
                 (decision_snapshot_row_id, predecessor_group_row_id, successor_group_row_id,
                  ordinal) VALUES (?, ?, ?, ?)",
        )
        .bind(snapshot_row_id)
        .bind(pred)
        .bind(succ)
        .bind(ordinal)
        .execute(&mut *conn)
        .await?;
    }
    for (ordinal, (pred, succ)) in (0_i64..).zip(&r.mosaic_lineage) {
        sqlx::query(
            "INSERT INTO relation_decision_mosaic_lineage
                 (decision_snapshot_row_id, predecessor_mosaic_row_id, successor_mosaic_row_id,
                  ordinal) VALUES (?, ?, ?, ?)",
        )
        .bind(snapshot_row_id)
        .bind(pred)
        .bind(succ)
        .bind(ordinal)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

// ── Target and entity lookups ───────────────────────────────────────────────

/// A panel revision's place in its group, for the accept guards.
#[derive(Clone, Debug, PartialEq, Eq, sqlx::FromRow)]
pub struct PanelRevisionRef {
    pub revision_row_id: i64,
    pub revision_public_id: String,
    pub revision_number: i64,
    pub group_row_id: i64,
    pub group_public_id: String,
    pub group_status: String,
    pub head_generation: i64,
    pub is_head: bool,
    pub target_row_id: Option<i64>,
    pub association_row_id: Option<i64>,
    pub config_revision_row_id: i64,
}

/// The panel revision `revision_public_id` of group `group_public_id`.
pub async fn panel_revision_ref(
    conn: &mut SqliteConnection,
    group_public_id: &str,
    revision_public_id: &str,
) -> DbResult<Option<PanelRevisionRef>> {
    Ok(sqlx::query_as(
        "SELECT r.row_id AS revision_row_id, r.public_id AS revision_public_id,
                r.revision_number, g.row_id AS group_row_id, g.public_id AS group_public_id,
                g.status AS group_status, g.head_generation,
                (g.head_revision_row_id = r.row_id) AS is_head,
                g.canonical_target_row_id AS target_row_id,
                g.cross_target_association_row_id AS association_row_id,
                r.config_revision_row_id
         FROM panel_group_revision r JOIN panel_group g ON g.row_id = r.panel_group_row_id
         WHERE g.public_id = ? AND r.public_id = ?",
    )
    .bind(group_public_id)
    .bind(revision_public_id)
    .fetch_optional(&mut *conn)
    .await?)
}

/// A panel revision by row ID.
pub async fn panel_revision_ref_by_row(
    conn: &mut SqliteConnection,
    revision_row_id: i64,
) -> DbResult<Option<PanelRevisionRef>> {
    let public: Option<String> =
        sqlx::query_scalar("SELECT public_id FROM panel_group_revision WHERE row_id = ?")
            .bind(revision_row_id)
            .fetch_optional(&mut *conn)
            .await?;
    match public {
        Some(public) => panel_revision_by_public_id(conn, &public).await,
        None => Ok(None),
    }
}

/// The config revision row a proposal was written under.
pub async fn proposal_config_revision(
    conn: &mut SqliteConnection,
    proposal_row_id: i64,
) -> DbResult<i64> {
    Ok(sqlx::query_scalar("SELECT config_revision_row_id FROM relation_proposal WHERE row_id = ?")
        .bind(proposal_row_id)
        .fetch_one(&mut *conn)
        .await?)
}

/// A panel revision by its public ID alone.
pub async fn panel_revision_by_public_id(
    conn: &mut SqliteConnection,
    revision_public_id: &str,
) -> DbResult<Option<PanelRevisionRef>> {
    let group: Option<String> = sqlx::query_scalar(
        "SELECT g.public_id FROM panel_group_revision r
         JOIN panel_group g ON g.row_id = r.panel_group_row_id WHERE r.public_id = ?",
    )
    .bind(revision_public_id)
    .fetch_optional(&mut *conn)
    .await?;
    match group {
        Some(group) => panel_revision_ref(conn, &group, revision_public_id).await,
        None => Ok(None),
    }
}

/// The representative session row of a panel revision.
pub async fn panel_revision_representative(
    conn: &mut SqliteConnection,
    revision_row_id: i64,
) -> DbResult<i64> {
    Ok(sqlx::query_scalar(
        "SELECT representative_session_row_id FROM panel_group_revision WHERE row_id = ?",
    )
    .bind(revision_row_id)
    .fetch_one(&mut *conn)
    .await?)
}

/// The stored edge evidence of this pair and measurement, if any.
pub async fn find_edge_evidence(
    conn: &mut SqliteConnection,
    left_revision_row_id: i64,
    right_revision_row_id: i64,
    evidence_digest: &str,
) -> DbResult<Option<i64>> {
    Ok(sqlx::query_scalar(
        "SELECT row_id FROM mosaic_edge_evidence
         WHERE left_panel_revision_row_id = ? AND right_panel_revision_row_id = ?
           AND evidence_digest = ?",
    )
    .bind(left_revision_row_id)
    .bind(right_revision_row_id)
    .bind(evidence_digest)
    .fetch_optional(&mut *conn)
    .await?)
}

/// Whether a mosaic edge evidence row has this public ID.
pub async fn edge_public_id_exists(conn: &mut SqliteConnection, public_id: &str) -> DbResult<bool> {
    let n: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM mosaic_edge_evidence WHERE public_id = ?")
            .bind(public_id)
            .fetch_one(&mut *conn)
            .await?;
    Ok(n > 0)
}

/// The panel revision at the head of group `group_public_id`.
pub async fn panel_head_ref(
    conn: &mut SqliteConnection,
    group_public_id: &str,
) -> DbResult<Option<PanelRevisionRef>> {
    Ok(sqlx::query_as(
        "SELECT r.row_id AS revision_row_id, r.public_id AS revision_public_id,
                r.revision_number, g.row_id AS group_row_id, g.public_id AS group_public_id,
                g.status AS group_status, g.head_generation, 1 AS is_head,
                g.canonical_target_row_id AS target_row_id,
                g.cross_target_association_row_id AS association_row_id,
                r.config_revision_row_id
         FROM panel_group g JOIN panel_group_revision r ON r.row_id = g.head_revision_row_id
         WHERE g.public_id = ?",
    )
    .bind(group_public_id)
    .fetch_optional(&mut *conn)
    .await?)
}

/// A panel group by row ID, at its head.
pub async fn panel_head_ref_by_row(
    conn: &mut SqliteConnection,
    group_row_id: i64,
) -> DbResult<Option<PanelRevisionRef>> {
    let public: Option<String> =
        sqlx::query_scalar("SELECT public_id FROM panel_group WHERE row_id = ?")
            .bind(group_row_id)
            .fetch_optional(&mut *conn)
            .await?;
    match public {
        Some(public) => panel_head_ref(conn, &public).await,
        None => Ok(None),
    }
}

/// A mosaic revision's place in its mosaic.
#[derive(Clone, Debug, PartialEq, Eq, sqlx::FromRow)]
pub struct MosaicRevisionRef {
    pub revision_row_id: i64,
    pub revision_public_id: String,
    pub revision_number: i64,
    pub mosaic_row_id: i64,
    pub mosaic_public_id: String,
    pub mosaic_status: String,
    pub head_generation: i64,
    pub is_head: bool,
    pub target_row_id: Option<i64>,
    pub association_row_id: Option<i64>,
}

/// The mosaic revision `revision_public_id` of mosaic `mosaic_public_id`.
pub async fn mosaic_revision_ref(
    conn: &mut SqliteConnection,
    mosaic_public_id: &str,
    revision_public_id: &str,
) -> DbResult<Option<MosaicRevisionRef>> {
    Ok(sqlx::query_as(
        "SELECT r.row_id AS revision_row_id, r.public_id AS revision_public_id,
                r.revision_number, m.row_id AS mosaic_row_id, m.public_id AS mosaic_public_id,
                m.status AS mosaic_status, m.head_generation,
                (m.head_revision_row_id = r.row_id) AS is_head,
                m.canonical_target_row_id AS target_row_id,
                m.cross_target_association_row_id AS association_row_id
         FROM mosaic_revision r JOIN mosaic m ON m.row_id = r.mosaic_row_id
         WHERE m.public_id = ? AND r.public_id = ?",
    )
    .bind(mosaic_public_id)
    .bind(revision_public_id)
    .fetch_optional(&mut *conn)
    .await?)
}

/// Active mosaics whose head pins a panel of any of these panel groups.
pub async fn active_mosaics_with_panel_groups(
    conn: &mut SqliteConnection,
    group_row_ids: &[i64],
) -> DbResult<Vec<MosaicRevisionRef>> {
    let mut found: Vec<MosaicRevisionRef> = Vec::new();
    for group in group_row_ids {
        let rows: Vec<MosaicRevisionRef> = sqlx::query_as(
            "SELECT r.row_id AS revision_row_id, r.public_id AS revision_public_id,
                    r.revision_number, m.row_id AS mosaic_row_id, m.public_id AS mosaic_public_id,
                    m.status AS mosaic_status, m.head_generation, 1 AS is_head,
                    m.canonical_target_row_id AS target_row_id,
                    m.cross_target_association_row_id AS association_row_id
             FROM mosaic m
             JOIN mosaic_revision r ON r.row_id = m.head_revision_row_id
             JOIN mosaic_revision_panel p ON p.mosaic_revision_row_id = r.row_id
             WHERE m.status = 'active' AND p.panel_group_row_id = ?",
        )
        .bind(group)
        .fetch_all(&mut *conn)
        .await?;
        for row in rows {
            if !found.iter().any(|f| f.mosaic_row_id == row.mosaic_row_id) {
                found.push(row);
            }
        }
    }
    Ok(found)
}

/// The `(panel_revision_row_id, panel_group_row_id)` pins of a mosaic revision.
pub async fn mosaic_revision_pins(
    conn: &mut SqliteConnection,
    mosaic_revision_row_id: i64,
) -> DbResult<Vec<(i64, i64)>> {
    Ok(sqlx::query_as(
        "SELECT panel_revision_row_id, panel_group_row_id FROM mosaic_revision_panel
         WHERE mosaic_revision_row_id = ? ORDER BY ordinal",
    )
    .bind(mosaic_revision_row_id)
    .fetch_all(&mut *conn)
    .await?)
}

/// The edge evidence rows of a mosaic revision.
pub async fn mosaic_revision_edge_rows(
    conn: &mut SqliteConnection,
    mosaic_revision_row_id: i64,
) -> DbResult<Vec<i64>> {
    Ok(sqlx::query_scalar(
        "SELECT edge_evidence_row_id FROM mosaic_revision_edge
         WHERE mosaic_revision_row_id = ? ORDER BY ordinal",
    )
    .bind(mosaic_revision_row_id)
    .fetch_all(&mut *conn)
    .await?)
}

/// A session's row, kind and canonical target, by public ID.
pub async fn session_ref(
    conn: &mut SqliteConnection,
    public_id: &str,
) -> DbResult<Option<(i64, String, Option<i64>)>> {
    Ok(sqlx::query_as(
        "SELECT row_id, kind, canonical_target_row_id FROM session WHERE public_id = ?",
    )
    .bind(public_id)
    .fetch_optional(&mut *conn)
    .await?)
}

/// The row of the canonical target with this public ID.
pub async fn target_row(conn: &mut SqliteConnection, public_id: &str) -> DbResult<Option<i64>> {
    Ok(sqlx::query_scalar("SELECT row_id FROM spec062_target WHERE public_id = ?")
        .bind(public_id)
        .fetch_optional(&mut *conn)
        .await?)
}

/// The row of the cross-target association with this public ID.
pub async fn association_row(
    conn: &mut SqliteConnection,
    public_id: &str,
) -> DbResult<Option<i64>> {
    Ok(sqlx::query_scalar("SELECT row_id FROM cross_target_association WHERE public_id = ?")
        .bind(public_id)
        .fetch_optional(&mut *conn)
        .await?)
}

/// The panel group of a lineage endpoint, by public ID, with its row.
pub async fn panel_group_row(
    conn: &mut SqliteConnection,
    public_id: &str,
) -> DbResult<Option<i64>> {
    Ok(sqlx::query_scalar("SELECT row_id FROM panel_group WHERE public_id = ?")
        .bind(public_id)
        .fetch_optional(&mut *conn)
        .await?)
}

/// The mosaic of a lineage endpoint, by public ID, with its row.
pub async fn mosaic_row(conn: &mut SqliteConnection, public_id: &str) -> DbResult<Option<i64>> {
    Ok(sqlx::query_scalar("SELECT row_id FROM mosaic WHERE public_id = ?")
        .bind(public_id)
        .fetch_optional(&mut *conn)
        .await?)
}

/// The session rows of a panel revision, in member order.
pub async fn panel_revision_session_rows(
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

/// The active panel group whose head holds this session, other than
/// `except_group_row_id`; membership is unique across active heads.
pub async fn other_active_group_holding_session(
    conn: &mut SqliteConnection,
    session_row_id: i64,
    except_group_row_ids: &[i64],
) -> DbResult<Option<i64>> {
    let holders: Vec<i64> = sqlx::query_scalar(
        "SELECT g.row_id FROM panel_group g
         JOIN panel_revision_session s ON s.panel_revision_row_id = g.head_revision_row_id
         WHERE g.status = 'active' AND s.session_row_id = ?",
    )
    .bind(session_row_id)
    .fetch_all(&mut *conn)
    .await?;
    Ok(holders.into_iter().find(|g| !except_group_row_ids.contains(g)))
}

/// The public ID of a session by row.
pub async fn session_public_id(conn: &mut SqliteConnection, row_id: i64) -> DbResult<String> {
    Ok(sqlx::query_scalar("SELECT public_id FROM session WHERE row_id = ?")
        .bind(row_id)
        .fetch_one(&mut *conn)
        .await?)
}

/// A target's public ID by row.
pub async fn target_public_id(conn: &mut SqliteConnection, row_id: i64) -> DbResult<String> {
    Ok(sqlx::query_scalar("SELECT public_id FROM spec062_target WHERE row_id = ?")
        .bind(row_id)
        .fetch_one(&mut *conn)
        .await?)
}

/// The accepted matching-settings head's revision row and number, if any.
pub async fn settings_head(conn: &mut SqliteConnection) -> DbResult<Option<(i64, i64)>> {
    Ok(sqlx::query_as(
        "SELECT r.row_id, r.revision_number FROM matching_settings_head h
         JOIN matching_settings_revision r ON r.row_id = h.head_revision_row_id
         WHERE h.singleton = 1",
    )
    .fetch_optional(&mut *conn)
    .await?)
}

/// Whether the proposal's source set is still the head of every source: the
/// revisions that have since been superseded, as `(entity type, public ID)`.
pub async fn stale_source_revisions(
    conn: &mut SqliteConnection,
    proposal_row_id: i64,
) -> DbResult<Vec<(String, String, String, i64)>> {
    let mut stale: Vec<(String, String, String, i64)> = sqlx::query_as(
        "SELECT 'panel_group', g.public_id, r.public_id, r.revision_number
         FROM proposal_panel_revision_input i
         JOIN panel_group_revision r ON r.row_id = i.panel_revision_row_id
         JOIN panel_group g ON g.row_id = r.panel_group_row_id
         WHERE i.proposal_row_id = ? AND i.role = 'source'
           AND (g.head_revision_row_id IS NOT r.row_id OR g.status <> 'active')
         ORDER BY i.ordinal",
    )
    .bind(proposal_row_id)
    .fetch_all(&mut *conn)
    .await?;
    let mosaics: Vec<(String, String, String, i64)> = sqlx::query_as(
        "SELECT 'mosaic', m.public_id, r.public_id, r.revision_number
         FROM proposal_mosaic_revision_input i
         JOIN mosaic_revision r ON r.row_id = i.mosaic_revision_row_id
         JOIN mosaic m ON m.row_id = r.mosaic_row_id
         WHERE i.proposal_row_id = ? AND i.role = 'source'
           AND (m.head_revision_row_id IS NOT r.row_id OR m.status <> 'active')
         ORDER BY i.ordinal",
    )
    .bind(proposal_row_id)
    .fetch_all(&mut *conn)
    .await?;
    stale.extend(mosaics);
    Ok(stale)
}

/// The source revisions of a proposal as `(entity type, revision public ID)`,
/// sorted, for the source-set digest.
pub async fn source_revision_ids(
    conn: &mut SqliteConnection,
    proposal_row_id: i64,
) -> DbResult<Vec<(String, String)>> {
    let mut ids: Vec<(String, String)> = sqlx::query_as(
        "SELECT 'panel_group', r.public_id FROM proposal_panel_revision_input i
         JOIN panel_group_revision r ON r.row_id = i.panel_revision_row_id
         WHERE i.proposal_row_id = ? AND i.role = 'source'",
    )
    .bind(proposal_row_id)
    .fetch_all(&mut *conn)
    .await?;
    let mosaics: Vec<(String, String)> = sqlx::query_as(
        "SELECT 'mosaic', r.public_id FROM proposal_mosaic_revision_input i
         JOIN mosaic_revision r ON r.row_id = i.mosaic_revision_row_id
         WHERE i.proposal_row_id = ? AND i.role = 'source'",
    )
    .bind(proposal_row_id)
    .fetch_all(&mut *conn)
    .await?;
    ids.extend(mosaics);
    ids.sort();
    Ok(ids)
}

/// A mosaic revision by row ID.
pub async fn mosaic_revision_ref_by_row(
    conn: &mut SqliteConnection,
    revision_row_id: i64,
) -> DbResult<Option<MosaicRevisionRef>> {
    let ids: Option<(String, String)> = sqlx::query_as(
        "SELECT m.public_id, r.public_id FROM mosaic_revision r
         JOIN mosaic m ON m.row_id = r.mosaic_row_id WHERE r.row_id = ?",
    )
    .bind(revision_row_id)
    .fetch_optional(&mut *conn)
    .await?;
    match ids {
        Some((mosaic, revision)) => mosaic_revision_ref(conn, &mosaic, &revision).await,
        None => Ok(None),
    }
}

/// The newest config revision row.
pub async fn latest_config_revision(conn: &mut SqliteConnection) -> DbResult<Option<i64>> {
    Ok(sqlx::query_scalar(
        "SELECT row_id FROM spec062_config_revision ORDER BY revision_number DESC LIMIT 1",
    )
    .fetch_optional(&mut *conn)
    .await?)
}

/// The canonical target rows of a cross-target association, in order.
pub async fn association_target_rows(
    conn: &mut SqliteConnection,
    association_row_id: i64,
) -> DbResult<Vec<i64>> {
    Ok(sqlx::query_scalar(
        "SELECT canonical_target_row_id FROM cross_target_association_target
         WHERE association_row_id = ? ORDER BY ordinal",
    )
    .bind(association_row_id)
    .fetch_all(&mut *conn)
    .await?)
}

/// The canonical target row of a session.
pub async fn session_target_row(
    conn: &mut SqliteConnection,
    session_row_id: i64,
) -> DbResult<Option<i64>> {
    Ok(sqlx::query_scalar("SELECT canonical_target_row_id FROM session WHERE row_id = ?")
        .bind(session_row_id)
        .fetch_one(&mut *conn)
        .await?)
}

/// A mosaic's row, target and association by public ID.
pub async fn mosaic_scope(
    conn: &mut SqliteConnection,
    public_id: &str,
) -> DbResult<Option<(i64, Option<i64>, Option<i64>)>> {
    Ok(sqlx::query_as(
        "SELECT row_id, canonical_target_row_id, cross_target_association_row_id
         FROM mosaic WHERE public_id = ?",
    )
    .bind(public_id)
    .fetch_optional(&mut *conn)
    .await?)
}

/// The accepted head of a mosaic by row ID.
pub async fn mosaic_head_ref_by_row(
    conn: &mut SqliteConnection,
    mosaic_row_id: i64,
) -> DbResult<Option<MosaicRevisionRef>> {
    Ok(sqlx::query_as(
        "SELECT r.row_id AS revision_row_id, r.public_id AS revision_public_id,
                r.revision_number, m.row_id AS mosaic_row_id, m.public_id AS mosaic_public_id,
                m.status AS mosaic_status, m.head_generation, 1 AS is_head,
                m.canonical_target_row_id AS target_row_id,
                m.cross_target_association_row_id AS association_row_id
         FROM mosaic m JOIN mosaic_revision r ON r.row_id = m.head_revision_row_id
         WHERE m.row_id = ?",
    )
    .bind(mosaic_row_id)
    .fetch_optional(&mut *conn)
    .await?)
}

/// Whether any of these sessions was superseded by a reclassification after
/// `since_sequence`, so the evidence a proposal used has changed.
pub async fn sessions_superseded_since(
    conn: &mut SqliteConnection,
    sessions: &[i64],
    since_sequence: i64,
) -> DbResult<bool> {
    for session in sessions {
        let n: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM session_supersession
             WHERE predecessor_session_row_id = ?1 AND created_sequence > ?2",
        )
        .bind(session)
        .bind(since_sequence)
        .fetch_one(&mut *conn)
        .await?;
        if n > 0 {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether the accepted metadata evidence of any of these sessions moved after
/// `since_sequence`: its resolution head was created after the proposal, so the
/// proposal reviewed outdated evidence. A session without a resolution has no
/// evidence to move.
pub async fn session_evidence_changed_since(
    conn: &mut SqliteConnection,
    sessions: &[i64],
    since_sequence: i64,
) -> DbResult<bool> {
    for session in sessions {
        let n: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM session_metadata_resolution_head h
             JOIN session_metadata_resolution r ON r.row_id = h.head_resolution_row_id
             WHERE h.session_row_id = ?1 AND r.created_sequence > ?2",
        )
        .bind(session)
        .bind(since_sequence)
        .fetch_one(&mut *conn)
        .await?;
        if n > 0 {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether the set holds a superseded session together with its replacement,
/// or a session in `added` that a reclassification already replaced. A revision
/// never holds both sides of a supersession.
pub async fn supersession_conflict(
    conn: &mut SqliteConnection,
    sessions: &[i64],
    added: &[i64],
) -> DbResult<bool> {
    for session in sessions {
        let replacements: Vec<i64> = sqlx::query_scalar(
            "SELECT replacement_session_row_id FROM session_supersession
             WHERE predecessor_session_row_id = ?",
        )
        .bind(session)
        .fetch_all(&mut *conn)
        .await?;
        if replacements.iter().any(|r| sessions.contains(r))
            || (!replacements.is_empty() && added.contains(session))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Pin an existing mosaic edge's endpoints: `(left, right)` panel revision rows.
pub async fn edge_endpoints(conn: &mut SqliteConnection, edge_row_id: i64) -> DbResult<(i64, i64)> {
    Ok(sqlx::query_as(
        "SELECT left_panel_revision_row_id, right_panel_revision_row_id
         FROM mosaic_edge_evidence WHERE row_id = ?",
    )
    .bind(edge_row_id)
    .fetch_one(&mut *conn)
    .await?)
}

// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only
#![allow(clippy::missing_errors_doc, clippy::type_complexity)]

//! Relation proposal reads for `relation_proposal.list` and `.query`.
//!
//! A first page fixes a watermark (`repository_change.sequence`); every
//! mutable field is read as it stood there. A proposal's state and revision
//! come from `relation_proposal_visibility_history`, the decision from the
//! snapshot of that revision, and a row written after the watermark is not
//! listed. A proposal without a stored envelope has no `RelationEvidence` to
//! return, so it is neither listed nor queryable. Values stay in stored units (ppm, micro degrees, micro units); the
//! use case converts them.

use persistence_core::{DbError, DbResult};
use sqlx::SqliteConnection;

pub use super::proposal_writes::RotationRange;

/// An envelope's allowed residual rotation ranges in ordinal order, as they
/// stood at `watermark`. A range with no bound row is closed at both ends.
pub async fn rotation_ranges(
    conn: &mut SqliteConnection,
    evidence_row_id: i64,
    watermark: i64,
) -> DbResult<Vec<RotationRange>> {
    let rows: Vec<(i64, i64, Option<i64>, Option<i64>)> = sqlx::query_as(
        "SELECT r.lower_udeg, r.upper_udeg, b.lower_inclusive, b.upper_inclusive
         FROM relation_evidence_allowed_rotation r
         LEFT JOIN relation_evidence_allowed_rotation_bound b
           ON b.evidence_row_id = r.evidence_row_id AND b.ordinal = r.ordinal
         WHERE r.evidence_row_id = ? AND r.created_sequence <= ? ORDER BY r.ordinal",
    )
    .bind(evidence_row_id)
    .bind(watermark)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(lower, upper, lower_inclusive, upper_inclusive)| RotationRange {
            lower_udeg: lower,
            upper_udeg: upper,
            lower_inclusive: lower_inclusive.is_none_or(|v| v != 0),
            upper_inclusive: upper_inclusive.is_none_or(|v| v != 0),
        })
        .collect())
}

/// A `relation_evidence` envelope in stored units.
#[derive(Clone, Debug)]
pub struct EvidenceView {
    pub public_id: String,
    pub target_compatibility: String,
    pub parity: String,
    pub acquisition_geometry: String,
    pub equipment: String,
    pub footprint_coverage_ppm: Option<i64>,
    pub centre_separation_ppm: Option<i64>,
    pub residual_sky_rotation_udeg: Option<i64>,
    pub settings_revision_number: i64,
    pub allowed_rotation_udeg: Vec<RotationRange>,
    pub missing_codes: Vec<String>,
    pub measurements: Vec<MeasurementView>,
}

#[derive(Clone, Debug)]
pub struct MeasurementView {
    pub key: String,
    pub measured_value_micro: i64,
    pub unit: String,
    pub comparison: String,
    pub threshold_value_micro: i64,
    pub outcome: String,
}

/// The manual review stored for a `manual_relation` proposal.
#[derive(Clone, Debug)]
pub struct ManualReviewView {
    pub relation_kind: String,
    pub review_reason: String,
    pub scope_kind: String,
    pub cross_target_association_id: Option<String>,
    pub purpose: Option<String>,
    /// Public IDs of the proposal's target scope, in ordinal order.
    pub target_ids: Vec<String>,
}

/// The decision snapshot of the proposal's current revision.
#[derive(Clone, Debug)]
pub struct DecisionView {
    pub snapshot_id: String,
    pub decision_kind: String,
    pub reason_code: String,
    pub decided_at: String,
    pub audit_id: String,
}

#[derive(Clone, Debug)]
pub struct ProposalCounts {
    pub source_revisions: i64,
    pub subjects: i64,
    pub memberships: i64,
    pub edges: i64,
    pub lineage: i64,
}

/// One proposal as it stood at a watermark.
#[derive(Clone, Debug)]
pub struct ProposalView {
    pub row_id: i64,
    pub public_id: String,
    pub revision: i64,
    pub kind: String,
    pub state: String,
    pub basis_digest: String,
    pub created_at: String,
    pub created_by: Option<String>,
    pub superseded_by: Option<String>,
    pub config_revision_number: i64,
    pub counts: ProposalCounts,
    /// `None` for a proposal that never stored an envelope.
    pub evidence: Option<EvidenceView>,
    pub manual_review: Option<ManualReviewView>,
    pub decision: Option<DecisionView>,
}

/// Row filter of `relation_proposal.list`.
#[derive(Clone, Debug, Default)]
pub struct ProposalFilter<'a> {
    pub state: Option<&'a str>,
    pub kind: Option<&'a str>,
    pub target_row_id: Option<i64>,
    /// `(entity_type, public_id)` of a session or panel/mosaic revision input.
    pub subject: Option<(&'a str, &'a str)>,
}

type HeaderRow = (
    i64,
    String,
    i64,
    String,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    i64,
    Option<i64>,
);

macro_rules! header_sql {
    ($tail:literal) => {
        concat!(
            "SELECT p.row_id, p.public_id, v.proposal_revision, p.kind, v.state,
        p.basis_digest, p.created_at, a.public_id, sp.public_id,
        cr.revision_number, p.evidence_row_id
     FROM relation_proposal p
     JOIN relation_proposal_visibility_history v
       ON v.proposal_row_id = p.row_id
      AND v.visible_sequence <= ?1
      AND (v.hidden_sequence IS NULL OR v.hidden_sequence > ?1)
     JOIN spec062_config_revision cr ON cr.row_id = p.config_revision_row_id
     LEFT JOIN spec062_actor a ON a.row_id = p.created_by_actor_row_id
     LEFT JOIN relation_proposal sp
       ON sp.row_id = p.superseded_by_proposal_row_id AND v.state = 'superseded'",
            $tail
        )
    };
}

/// One proposal at `watermark`.
///
/// # Errors
///
/// `DbError::NotFound` when the proposal is unknown or was written after the
/// watermark.
pub async fn fetch_proposal_view(
    conn: &mut SqliteConnection,
    public_id: &str,
    watermark: i64,
) -> DbResult<ProposalView> {
    let row: Option<HeaderRow> = sqlx::query_as(header_sql!(
        " WHERE p.public_id = ?2 AND p.created_sequence <= ?1 AND p.evidence_row_id IS NOT NULL"
    ))
    .bind(watermark)
    .bind(public_id)
    .fetch_optional(&mut *conn)
    .await?;
    let row = row.ok_or_else(|| DbError::NotFound(format!("relation_proposal {public_id}")))?;
    complete(conn, row, watermark).await
}

/// Proposals at `watermark`, newest first (`created_at DESC, public_id ASC`),
/// after the exclusive `after` key `(created_at, public_id)`.
pub async fn list_proposal_views(
    conn: &mut SqliteConnection,
    watermark: i64,
    filter: &ProposalFilter<'_>,
    after: Option<(&str, &str)>,
    limit: u32,
) -> DbResult<Vec<ProposalView>> {
    let rows: Vec<HeaderRow> = sqlx::query_as(header_sql!(
        "
         WHERE p.created_sequence <= ?1 AND p.evidence_row_id IS NOT NULL
           AND (?2 IS NULL OR v.state = ?2)
           AND (?3 IS NULL OR p.kind = ?3)
           AND (?4 IS NULL OR EXISTS (SELECT 1 FROM proposal_target_scope ts
                WHERE ts.proposal_row_id = p.row_id AND ts.canonical_target_row_id = ?4))
           AND (?5 IS NULL OR (?5 = 'session' AND EXISTS (SELECT 1 FROM proposal_session_input si
                JOIN session s ON s.row_id = si.session_row_id
                WHERE si.proposal_row_id = p.row_id AND si.role = 'subject' AND s.public_id = ?6))
               OR (?5 = 'panel_group_revision' AND EXISTS (SELECT 1 FROM proposal_panel_revision_input pi
                JOIN panel_group_revision r ON r.row_id = pi.panel_revision_row_id
                WHERE pi.proposal_row_id = p.row_id AND pi.role = 'subject' AND r.public_id = ?6))
               OR (?5 = 'mosaic_revision' AND EXISTS (SELECT 1 FROM proposal_mosaic_revision_input mi
                JOIN mosaic_revision r ON r.row_id = mi.mosaic_revision_row_id
                WHERE mi.proposal_row_id = p.row_id AND mi.role = 'subject' AND r.public_id = ?6)))
           AND (?7 IS NULL OR p.created_at < ?7 OR (p.created_at = ?7 AND p.public_id > ?8))
         ORDER BY p.created_at DESC, p.public_id ASC
         LIMIT ?9"
    ))
    .bind(watermark)
    .bind(filter.state)
    .bind(filter.kind)
    .bind(filter.target_row_id)
    .bind(filter.subject.map(|s| s.0))
    .bind(filter.subject.map(|s| s.1))
    .bind(after.map(|a| a.0))
    .bind(after.map(|a| a.1))
    .bind(i64::from(limit))
    .fetch_all(&mut *conn)
    .await?;
    let mut views = Vec::with_capacity(rows.len());
    for row in rows {
        views.push(complete(conn, row, watermark).await?);
    }
    Ok(views)
}

/// Whether a `spec062_target` row exists; its row ID.
pub async fn target_row_id(conn: &mut SqliteConnection, public_id: &str) -> DbResult<i64> {
    let row: Option<(i64,)> =
        sqlx::query_as("SELECT row_id FROM spec062_target WHERE public_id = ?")
            .bind(public_id)
            .fetch_optional(&mut *conn)
            .await?;
    row.map(|r| r.0).ok_or_else(|| DbError::NotFound(format!("target public_id={public_id}")))
}

async fn count(conn: &mut SqliteConnection, sql: &'static str, row_id: i64) -> DbResult<i64> {
    Ok(sqlx::query_scalar(sql).bind(row_id).fetch_one(&mut *conn).await?)
}

async fn complete(
    conn: &mut SqliteConnection,
    row: HeaderRow,
    watermark: i64,
) -> DbResult<ProposalView> {
    let (
        row_id,
        public_id,
        revision,
        kind,
        state,
        basis_digest,
        created_at,
        created_by,
        superseded_by,
        config_revision_number,
        evidence_row_id,
    ) = row;
    let counts = ProposalCounts {
        source_revisions: count(
            conn,
            "SELECT (SELECT COUNT(*) FROM proposal_panel_revision_input WHERE proposal_row_id = ?1)
                  + (SELECT COUNT(*) FROM proposal_mosaic_revision_input WHERE proposal_row_id = ?1)",
            row_id,
        )
        .await?,
        subjects: count(
            conn,
            "SELECT COUNT(*) FROM proposal_session_input WHERE proposal_row_id = ?1",
            row_id,
        )
        .await?,
        memberships: count(
            conn,
            "SELECT (SELECT COUNT(*) FROM proposal_panel_membership WHERE proposal_row_id = ?1)
                  + (SELECT COUNT(*) FROM proposal_mosaic_membership WHERE proposal_row_id = ?1)",
            row_id,
        )
        .await?,
        edges: count(
            conn,
            "SELECT COUNT(*) FROM proposal_mosaic_edge WHERE proposal_row_id = ?1",
            row_id,
        )
        .await?,
        lineage: count(
            conn,
            "SELECT (SELECT COUNT(*) FROM proposal_panel_lineage WHERE proposal_row_id = ?1)
                  + (SELECT COUNT(*) FROM proposal_mosaic_lineage WHERE proposal_row_id = ?1)",
            row_id,
        )
        .await?,
    };
    let evidence = match evidence_row_id {
        Some(e) => Some(fetch_evidence(conn, e, watermark).await?),
        None => None,
    };
    let manual_review = fetch_manual_review(conn, row_id).await?;
    let decision = fetch_decision(conn, row_id, revision).await?;
    Ok(ProposalView {
        row_id,
        public_id,
        revision,
        kind,
        state,
        basis_digest,
        created_at,
        created_by,
        superseded_by,
        config_revision_number,
        counts,
        evidence,
        manual_review,
        decision,
    })
}

/// An envelope with its children, as stored at `watermark`.
pub async fn fetch_evidence(
    conn: &mut SqliteConnection,
    evidence_row_id: i64,
    watermark: i64,
) -> DbResult<EvidenceView> {
    let head: Option<(
        String,
        String,
        String,
        String,
        String,
        Option<i64>,
        Option<i64>,
        Option<i64>,
        i64,
    )> = sqlx::query_as(
        "SELECT e.public_id, e.target_compatibility, e.parity, e.acquisition_geometry,
                e.equipment, e.footprint_coverage_ppm, e.centre_separation_ppm,
                e.residual_sky_rotation_udeg, s.revision_number
         FROM relation_evidence e
         JOIN matching_settings_revision s ON s.row_id = e.settings_revision_row_id
         WHERE e.row_id = ?",
    )
    .bind(evidence_row_id)
    .fetch_optional(&mut *conn)
    .await?;
    let head =
        head.ok_or_else(|| DbError::NotFound(format!("relation_evidence {evidence_row_id}")))?;
    let allowed_rotation_udeg = rotation_ranges(conn, evidence_row_id, watermark).await?;
    let missing_codes = sqlx::query_scalar(
        "SELECT code FROM relation_evidence_missing_code
         WHERE evidence_row_id = ? AND created_sequence <= ? ORDER BY ordinal",
    )
    .bind(evidence_row_id)
    .bind(watermark)
    .fetch_all(&mut *conn)
    .await?;
    let measurements: Vec<(String, i64, String, String, i64, String)> = sqlx::query_as(
        "SELECT measurement_key, measured_value_micro, unit, comparison,
                threshold_value_micro, outcome
         FROM relation_evidence_measurement
         WHERE evidence_row_id = ? AND created_sequence <= ? ORDER BY ordinal",
    )
    .bind(evidence_row_id)
    .bind(watermark)
    .fetch_all(&mut *conn)
    .await?;
    Ok(EvidenceView {
        public_id: head.0,
        target_compatibility: head.1,
        parity: head.2,
        acquisition_geometry: head.3,
        equipment: head.4,
        footprint_coverage_ppm: head.5,
        centre_separation_ppm: head.6,
        residual_sky_rotation_udeg: head.7,
        settings_revision_number: head.8,
        allowed_rotation_udeg,
        missing_codes,
        measurements: measurements
            .into_iter()
            .map(|m| MeasurementView {
                key: m.0,
                measured_value_micro: m.1,
                unit: m.2,
                comparison: m.3,
                threshold_value_micro: m.4,
                outcome: m.5,
            })
            .collect(),
    })
}

async fn fetch_manual_review(
    conn: &mut SqliteConnection,
    proposal_row_id: i64,
) -> DbResult<Option<ManualReviewView>> {
    let row: Option<(String, String, String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT m.relation_kind, m.review_reason, m.scope_kind, a.public_id, m.purpose
         FROM relation_proposal_manual_review m
         LEFT JOIN cross_target_association a ON a.row_id = m.cross_target_association_row_id
         WHERE m.proposal_row_id = ?",
    )
    .bind(proposal_row_id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((relation_kind, review_reason, scope_kind, association, purpose)) = row else {
        return Ok(None);
    };
    let target_ids = sqlx::query_scalar(
        "SELECT t.public_id FROM proposal_target_scope ts
         JOIN spec062_target t ON t.row_id = ts.canonical_target_row_id
         WHERE ts.proposal_row_id = ? ORDER BY ts.ordinal",
    )
    .bind(proposal_row_id)
    .fetch_all(&mut *conn)
    .await?;
    Ok(Some(ManualReviewView {
        relation_kind,
        review_reason,
        scope_kind,
        cross_target_association_id: association,
        purpose,
        target_ids,
    }))
}

async fn fetch_decision(
    conn: &mut SqliteConnection,
    proposal_row_id: i64,
    revision: i64,
) -> DbResult<Option<DecisionView>> {
    let row: Option<(String, String, String, String, String)> = sqlx::query_as(
        "SELECT s.public_id, s.decision_kind, s.reason_code, s.created_at, a.public_id
         FROM relation_decision_snapshot s
         JOIN audit_event a ON a.row_id = s.audit_row_id
         WHERE s.proposal_row_id = ? AND s.proposal_revision = ?",
    )
    .bind(proposal_row_id)
    .bind(revision)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(row.map(|r| DecisionView {
        snapshot_id: r.0,
        decision_kind: r.1,
        reason_code: r.2,
        decided_at: r.3,
        audit_id: r.4,
    }))
}

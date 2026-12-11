// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only
#![allow(clippy::missing_errors_doc, clippy::type_complexity, clippy::too_many_lines)]

//! Read projections for the spec 062 group queries
//! (`panel_group.*` and `mosaic.*` in
//! `specs/062-session-heterogeneity/contracts/sessions-groups-proposals.md`).
//!
//! These joins resolve every row ID to the public IDs the contract DTOs carry,
//! so the application layer maps rows to DTOs without further lookups.
//!
//! Every read takes the page's read watermark `w` (a `repository_change`
//! sequence) and rebuilds each mutable field as it stood at `w`: the accepted
//! head from `*_head_history.accepted_sequence`, retirement and lineage counts
//! from `*_lineage.created_sequence` (retirement and its lineage edge commit
//! together), and edge invalidations and object evidence from their
//! `created_sequence`. Rows created after `w` are invisible. Callers run all
//! reads of one request inside one read transaction.

use sqlx::SqliteConnection;

use persistence_core::{DbError, DbResult};

/// The highest `repository_change` sequence: the read watermark a first page
/// fixes. `0` when the repository holds no change yet.
pub async fn current_watermark(conn: &mut SqliteConnection) -> DbResult<i64> {
    let (seq,): (i64,) = sqlx::query_as("SELECT COALESCE(MAX(sequence), 0) FROM repository_change")
        .fetch_one(&mut *conn)
        .await?;
    Ok(seq)
}

/// Resolve a `spec062_target` public ID to its row ID.
pub async fn target_row_id(conn: &mut SqliteConnection, public_id: &str) -> DbResult<i64> {
    let row: Option<(i64,)> =
        sqlx::query_as("SELECT row_id FROM spec062_target WHERE public_id = ?")
            .bind(public_id)
            .fetch_optional(&mut *conn)
            .await?;
    row.map(|r| r.0).ok_or_else(|| DbError::NotFound(format!("target public_id={public_id}")))
}

/// Resolve a `session` public ID to its row ID.
pub async fn session_row_id(conn: &mut SqliteConnection, public_id: &str) -> DbResult<i64> {
    let row: Option<(i64,)> = sqlx::query_as("SELECT row_id FROM session WHERE public_id = ?")
        .bind(public_id)
        .fetch_optional(&mut *conn)
        .await?;
    row.map(|r| r.0).ok_or_else(|| DbError::NotFound(format!("session public_id={public_id}")))
}

/// One panel-group revision with every public ID the contract DTO needs.
#[derive(Clone, Debug)]
pub struct PanelRevisionView {
    pub panel_group_id: String,
    pub revision_id: String,
    pub revision_number: i64,
    pub parent_revision_id: Option<String>,
    pub accepted_head: bool,
    pub retired: bool,
    pub canonical_target_id: Option<String>,
    pub cross_target_association_id: Option<String>,
    pub session_count: i64,
    pub representative_session_id: String,
    /// Public ID of the `relation_evidence` envelope the revision was accepted on.
    pub representative_evidence_id: Option<String>,
    /// `matching_settings_revision.revision_number` the revision was accepted under.
    pub matching_settings_revision: Option<i64>,
    pub config_revision_number: i64,
    pub accepted_at: String,
    pub accepted_by: String,
    pub reason_code: String,
    pub predecessor_group_count: i64,
    pub successor_group_count: i64,
}

/// Fetch a panel revision view by revision public ID, scoped to its group, as
/// it stood at `watermark`.
///
/// `revision_public_id = None` returns the group's accepted head at `watermark`.
/// `retired` is true once a lineage edge naming the group as predecessor exists
/// at `watermark`; a retired group with no lineage edge at all has no recorded
/// retirement sequence and reads as retired at every watermark.
/// Returns `DbError::NotFound` when the group or the revision is unknown.
pub async fn fetch_panel_revision_view(
    conn: &mut SqliteConnection,
    group_public_id: &str,
    revision_public_id: Option<&str>,
    watermark: i64,
) -> DbResult<PanelRevisionView> {
    let row: Option<(
        String,
        String,
        i64,
        Option<String>,
        bool,
        String,
        Option<String>,
        Option<String>,
        i64,
        String,
        i64,
        String,
        String,
        String,
        i64,
        i64,
    )> = sqlx::query_as(
        "WITH head AS (
             SELECT h.head_revision_row_id AS row_id FROM panel_group_head_history h
             JOIN panel_group g ON g.row_id = h.panel_group_row_id
             WHERE g.public_id = ?1 AND h.accepted_sequence <= ?3
             ORDER BY h.generation DESC LIMIT 1)
         SELECT pg.public_id, pgr.public_id, pgr.revision_number, parent.public_id,
                pgr.row_id IS (SELECT row_id FROM head),
                CASE WHEN EXISTS (SELECT 1 FROM panel_group_lineage l
                                  WHERE l.predecessor_group_row_id = pg.row_id
                                    AND l.created_sequence <= ?3)
                       OR (pg.status = 'retired' AND NOT EXISTS (
                           SELECT 1 FROM panel_group_lineage l
                           WHERE l.predecessor_group_row_id = pg.row_id))
                     THEN 'retired' ELSE 'active' END,
                t.public_id, cta.public_id,
                (SELECT COUNT(*) FROM panel_revision_session prs
                  WHERE prs.panel_revision_row_id = pgr.row_id),
                s.public_id, cr.revision_number, pgr.created_at, a.public_id, pgr.reason_code,
                (SELECT COUNT(*) FROM panel_group_lineage l
                  WHERE l.successor_group_row_id = pg.row_id AND l.created_sequence <= ?3),
                (SELECT COUNT(*) FROM panel_group_lineage l
                  WHERE l.predecessor_group_row_id = pg.row_id AND l.created_sequence <= ?3)
         FROM panel_group pg
         JOIN panel_group_revision pgr ON pgr.panel_group_row_id = pg.row_id
         LEFT JOIN panel_group_revision parent ON parent.row_id = pgr.parent_revision_row_id
         LEFT JOIN spec062_target t ON t.row_id = pg.canonical_target_row_id
         LEFT JOIN cross_target_association cta ON cta.row_id = pg.cross_target_association_row_id
         JOIN session s ON s.row_id = pgr.representative_session_row_id
         JOIN spec062_config_revision cr ON cr.row_id = pgr.config_revision_row_id
         JOIN spec062_actor a ON a.row_id = pgr.actor_row_id
         WHERE pg.public_id = ?1 AND pg.created_sequence <= ?3
           AND pgr.created_sequence <= ?3
           AND ((?2 IS NULL AND pgr.row_id = (SELECT row_id FROM head)) OR pgr.public_id = ?2)",
    )
    .bind(group_public_id)
    .bind(revision_public_id)
    .bind(watermark)
    .fetch_optional(&mut *conn)
    .await?;

    let r = row.ok_or_else(|| {
        DbError::NotFound(format!(
            "panel revision group={group_public_id} revision={revision_public_id:?}"
        ))
    })?;
    let links = panel_revision_links(conn, &r.1).await?;
    Ok(PanelRevisionView {
        panel_group_id: r.0,
        revision_id: r.1,
        revision_number: r.2,
        parent_revision_id: r.3,
        accepted_head: r.4,
        retired: r.5 == "retired",
        canonical_target_id: r.6,
        cross_target_association_id: r.7,
        session_count: r.8,
        representative_session_id: r.9,
        representative_evidence_id: links.0,
        matching_settings_revision: links.1,
        config_revision_number: r.10,
        accepted_at: r.11,
        accepted_by: r.12,
        reason_code: r.13,
        predecessor_group_count: r.14,
        successor_group_count: r.15,
    })
}

/// The envelope public ID and matching-settings revision number a panel
/// revision stores; either is `None` when the revision stores no link.
async fn panel_revision_links(
    conn: &mut SqliteConnection,
    revision_public_id: &str,
) -> DbResult<(Option<String>, Option<i64>)> {
    let links = sqlx::query_as(
        "SELECT re.public_id, msr.revision_number
         FROM panel_group_revision pgr
         LEFT JOIN relation_evidence re ON re.row_id = pgr.representative_evidence_row_id
         LEFT JOIN matching_settings_revision msr
                ON msr.row_id = pgr.matching_settings_revision_row_id
         WHERE pgr.public_id = ?",
    )
    .bind(revision_public_id)
    .fetch_one(&mut *conn)
    .await?;
    Ok(links)
}

/// Whether a panel group created at or before `watermark`, in the scope of
/// `filter` (its target, and its session when its head at `watermark` holds
/// that session), is retired with no lineage edge. Such a row has no recorded
/// retirement sequence, so its retirement state at `watermark` cannot be
/// rebuilt, even when no later sequence was written. `filter.active_only` is
/// not read: the guard covers both list modes.
pub async fn untracked_panel_retirement_exists(
    conn: &mut SqliteConnection,
    watermark: i64,
    filter: &PanelHeadFilter,
) -> DbResult<bool> {
    let (exists,): (bool,) = sqlx::query_as(
        "SELECT EXISTS (
             SELECT 1 FROM panel_group pg
             WHERE pg.status = 'retired' AND pg.created_sequence <= ?1
               AND (?2 IS NULL OR pg.canonical_target_row_id = ?2)
               AND (?3 IS NULL OR EXISTS (
                   SELECT 1 FROM panel_group_head_history h
                   JOIN panel_revision_session prs
                     ON prs.panel_revision_row_id = h.head_revision_row_id
                   WHERE h.panel_group_row_id = pg.row_id
                     AND h.accepted_sequence <= ?1
                     AND h.generation = (
                         SELECT MAX(h2.generation) FROM panel_group_head_history h2
                         WHERE h2.panel_group_row_id = pg.row_id
                           AND h2.accepted_sequence <= ?1)
                     AND prs.session_row_id = ?3))
               AND NOT EXISTS (SELECT 1 FROM panel_group_lineage l
                               WHERE l.predecessor_group_row_id = pg.row_id))",
    )
    .bind(watermark)
    .bind(filter.canonical_target_row_id)
    .bind(filter.session_row_id)
    .fetch_one(&mut *conn)
    .await?;
    Ok(exists)
}

/// Whether a panel group with this public ID exists at `watermark`.
pub async fn panel_group_exists(
    conn: &mut SqliteConnection,
    public_id: &str,
    watermark: i64,
) -> DbResult<bool> {
    let row: Option<(i64,)> =
        sqlx::query_as("SELECT 1 FROM panel_group WHERE public_id = ? AND created_sequence <= ?")
            .bind(public_id)
            .bind(watermark)
            .fetch_optional(&mut *conn)
            .await?;
    Ok(row.is_some())
}

/// Filters for [`list_panel_group_heads_at`].
#[derive(Clone, Debug, Default)]
pub struct PanelHeadFilter {
    pub canonical_target_row_id: Option<i64>,
    pub session_row_id: Option<i64>,
    pub active_only: bool,
}

/// List `(panel_group_public_id, head_revision_public_id, accepted_at)` for the
/// head each panel group had at `watermark`, ordered
/// `acceptedAt DESC, panelGroupId ASC`.
///
/// The head at a watermark is the head-history row with the highest
/// generation accepted at or before it. `after` is the exclusive keyset cursor
/// `(acceptedAt, panelGroupId)`. `active_only` keeps groups not retired at
/// `watermark` (see [`fetch_panel_revision_view`] for the retirement rule).
pub async fn list_panel_group_heads_at(
    conn: &mut SqliteConnection,
    watermark: i64,
    filter: &PanelHeadFilter,
    after: Option<(&str, &str)>,
    limit: u32,
) -> DbResult<Vec<(String, String, String)>> {
    let (after_at, after_id) = after.unzip();
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT pg.public_id, pgr.public_id, pgr.created_at
         FROM panel_group_head_history h
         JOIN panel_group pg ON pg.row_id = h.panel_group_row_id
         JOIN panel_group_revision pgr ON pgr.row_id = h.head_revision_row_id
         WHERE h.accepted_sequence <= ?1
           AND h.generation = (
               SELECT MAX(h2.generation) FROM panel_group_head_history h2
               WHERE h2.panel_group_row_id = h.panel_group_row_id
                 AND h2.accepted_sequence <= ?1)
           AND (?2 IS NULL OR pg.canonical_target_row_id = ?2)
           AND (?3 IS NULL OR EXISTS (
               SELECT 1 FROM panel_revision_session prs
               WHERE prs.panel_revision_row_id = pgr.row_id AND prs.session_row_id = ?3))
           AND (?4 = 0 OR NOT (
               EXISTS (SELECT 1 FROM panel_group_lineage l
                       WHERE l.predecessor_group_row_id = pg.row_id
                         AND l.created_sequence <= ?1)
               OR (pg.status = 'retired' AND NOT EXISTS (
                   SELECT 1 FROM panel_group_lineage l
                   WHERE l.predecessor_group_row_id = pg.row_id))))
           AND (?5 IS NULL OR pgr.created_at < ?5
                OR (pgr.created_at = ?5 AND pg.public_id > ?6))
         ORDER BY pgr.created_at DESC, pg.public_id ASC
         LIMIT ?7",
    )
    .bind(watermark)
    .bind(filter.canonical_target_row_id)
    .bind(filter.session_row_id)
    .bind(filter.active_only)
    .bind(after_at)
    .bind(after_id)
    .bind(i64::from(limit))
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows)
}

/// List `(session_public_id, ordinal)` members of a panel revision after the
/// exclusive `after_ordinal`. Ordinals are unique per revision.
pub async fn list_panel_members(
    conn: &mut SqliteConnection,
    revision_public_id: &str,
    after_ordinal: Option<i64>,
    limit: u32,
) -> DbResult<Vec<(String, i64)>> {
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT s.public_id, prs.ordinal
         FROM panel_group_revision pgr
         JOIN panel_revision_session prs ON prs.panel_revision_row_id = pgr.row_id
         JOIN session s ON s.row_id = prs.session_row_id
         WHERE pgr.public_id = ?1 AND (?2 IS NULL OR prs.ordinal > ?2)
         ORDER BY prs.ordinal ASC, s.public_id ASC
         LIMIT ?3",
    )
    .bind(revision_public_id)
    .bind(after_ordinal)
    .bind(i64::from(limit))
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows)
}

/// One mosaic revision with every public ID the contract DTO needs.
#[derive(Clone, Debug)]
pub struct MosaicRevisionView {
    pub mosaic_id: String,
    pub revision_id: String,
    pub revision_number: i64,
    pub parent_revision_id: Option<String>,
    pub accepted_head: bool,
    pub retired: bool,
    pub intended_target_id: Option<String>,
    pub cross_target_association_id: Option<String>,
    pub panel_count: i64,
    pub edge_count: i64,
    /// Public ID of the captured-union `relation_evidence` envelope.
    pub captured_union_evidence_id: Option<String>,
    /// `matching_settings_revision.revision_number` the revision was accepted under.
    pub matching_settings_revision: Option<i64>,
    pub config_revision_number: i64,
    pub accepted_at: String,
    pub accepted_by: String,
    pub reason_code: String,
    pub predecessor_mosaic_count: i64,
    pub successor_mosaic_count: i64,
}

/// Fetch a mosaic revision view as it stood at `watermark`;
/// `revision_public_id = None` reads the head at `watermark`. Retirement
/// follows the rule of [`fetch_panel_revision_view`].
pub async fn fetch_mosaic_revision_view(
    conn: &mut SqliteConnection,
    mosaic_public_id: &str,
    revision_public_id: Option<&str>,
    watermark: i64,
) -> DbResult<MosaicRevisionView> {
    let row: Option<(
        String,
        String,
        i64,
        Option<String>,
        bool,
        String,
        Option<String>,
        Option<String>,
        i64,
        i64,
        i64,
        String,
        String,
        String,
        i64,
        i64,
    )> = sqlx::query_as(
        "WITH head AS (
             SELECT h.head_revision_row_id AS row_id FROM mosaic_head_history h
             JOIN mosaic g ON g.row_id = h.mosaic_row_id
             WHERE g.public_id = ?1 AND h.accepted_sequence <= ?3
             ORDER BY h.generation DESC LIMIT 1)
         SELECT m.public_id, mr.public_id, mr.revision_number, parent.public_id,
                mr.row_id IS (SELECT row_id FROM head),
                CASE WHEN EXISTS (SELECT 1 FROM mosaic_lineage l
                                  WHERE l.predecessor_mosaic_row_id = m.row_id
                                    AND l.created_sequence <= ?3)
                       OR (m.status = 'retired' AND NOT EXISTS (
                           SELECT 1 FROM mosaic_lineage l
                           WHERE l.predecessor_mosaic_row_id = m.row_id))
                     THEN 'retired' ELSE 'active' END,
                t.public_id, cta.public_id,
                (SELECT COUNT(*) FROM mosaic_revision_panel p
                  WHERE p.mosaic_revision_row_id = mr.row_id),
                (SELECT COUNT(*) FROM mosaic_revision_edge e
                  WHERE e.mosaic_revision_row_id = mr.row_id),
                cr.revision_number, mr.created_at, a.public_id, mr.reason_code,
                (SELECT COUNT(*) FROM mosaic_lineage l
                  WHERE l.successor_mosaic_row_id = m.row_id AND l.created_sequence <= ?3),
                (SELECT COUNT(*) FROM mosaic_lineage l
                  WHERE l.predecessor_mosaic_row_id = m.row_id AND l.created_sequence <= ?3)
         FROM mosaic m
         JOIN mosaic_revision mr ON mr.mosaic_row_id = m.row_id
         LEFT JOIN mosaic_revision parent ON parent.row_id = mr.parent_revision_row_id
         LEFT JOIN spec062_target t ON t.row_id = m.canonical_target_row_id
         LEFT JOIN cross_target_association cta ON cta.row_id = m.cross_target_association_row_id
         JOIN spec062_config_revision cr ON cr.row_id = mr.config_revision_row_id
         JOIN spec062_actor a ON a.row_id = mr.actor_row_id
         WHERE m.public_id = ?1 AND m.created_sequence <= ?3
           AND mr.created_sequence <= ?3
           AND ((?2 IS NULL AND mr.row_id = (SELECT row_id FROM head)) OR mr.public_id = ?2)",
    )
    .bind(mosaic_public_id)
    .bind(revision_public_id)
    .bind(watermark)
    .fetch_optional(&mut *conn)
    .await?;

    let r = row.ok_or_else(|| {
        DbError::NotFound(format!(
            "mosaic revision mosaic={mosaic_public_id} revision={revision_public_id:?}"
        ))
    })?;
    let links = mosaic_revision_links(conn, &r.1).await?;
    Ok(MosaicRevisionView {
        mosaic_id: r.0,
        revision_id: r.1,
        revision_number: r.2,
        parent_revision_id: r.3,
        accepted_head: r.4,
        retired: r.5 == "retired",
        intended_target_id: r.6,
        cross_target_association_id: r.7,
        panel_count: r.8,
        edge_count: r.9,
        captured_union_evidence_id: links.0,
        matching_settings_revision: links.1,
        config_revision_number: r.10,
        accepted_at: r.11,
        accepted_by: r.12,
        reason_code: r.13,
        predecessor_mosaic_count: r.14,
        successor_mosaic_count: r.15,
    })
}

/// The links a mosaic revision stores; see [`panel_revision_links`].
async fn mosaic_revision_links(
    conn: &mut SqliteConnection,
    revision_public_id: &str,
) -> DbResult<(Option<String>, Option<i64>)> {
    let links = sqlx::query_as(
        "SELECT re.public_id, msr.revision_number
         FROM mosaic_revision mr
         LEFT JOIN relation_evidence re ON re.row_id = mr.captured_union_evidence_row_id
         LEFT JOIN matching_settings_revision msr
                ON msr.row_id = mr.matching_settings_revision_row_id
         WHERE mr.public_id = ?",
    )
    .bind(revision_public_id)
    .fetch_one(&mut *conn)
    .await?;
    Ok(links)
}

/// Whether a mosaic with this public ID exists at `watermark`.
pub async fn mosaic_exists(
    conn: &mut SqliteConnection,
    public_id: &str,
    watermark: i64,
) -> DbResult<bool> {
    let row: Option<(i64,)> =
        sqlx::query_as("SELECT 1 FROM mosaic WHERE public_id = ? AND created_sequence <= ?")
            .bind(public_id)
            .bind(watermark)
            .fetch_optional(&mut *conn)
            .await?;
    Ok(row.is_some())
}

/// Row ID of a mosaic revision, scoped to its mosaic and visible at `watermark`.
pub async fn mosaic_revision_row_id(
    conn: &mut SqliteConnection,
    mosaic_public_id: &str,
    revision_public_id: &str,
    watermark: i64,
) -> DbResult<i64> {
    let row: Option<(i64,)> = sqlx::query_as(
        "SELECT mr.row_id FROM mosaic_revision mr JOIN mosaic m ON m.row_id = mr.mosaic_row_id
         WHERE m.public_id = ? AND mr.public_id = ? AND mr.created_sequence <= ?",
    )
    .bind(mosaic_public_id)
    .bind(revision_public_id)
    .bind(watermark)
    .fetch_optional(&mut *conn)
    .await?;
    row.map(|r| r.0).ok_or_else(|| {
        DbError::NotFound(format!(
            "mosaic revision mosaic={mosaic_public_id} revision={revision_public_id}"
        ))
    })
}

/// List `(panel_group_public_id, panel_revision_public_id, ordinal)` of a
/// mosaic revision after the exclusive `after_ordinal`.
pub async fn list_mosaic_panels(
    conn: &mut SqliteConnection,
    mosaic_revision_row_id: i64,
    after_ordinal: Option<i64>,
    limit: u32,
) -> DbResult<Vec<(String, String, i64)>> {
    let rows: Vec<(String, String, i64)> = sqlx::query_as(
        "SELECT pg.public_id, pgr.public_id, mrp.ordinal
         FROM mosaic_revision_panel mrp
         JOIN panel_group_revision pgr ON pgr.row_id = mrp.panel_revision_row_id
         JOIN panel_group pg ON pg.row_id = mrp.panel_group_row_id
         WHERE mrp.mosaic_revision_row_id = ?1 AND (?2 IS NULL OR mrp.ordinal > ?2)
         ORDER BY mrp.ordinal ASC, pgr.public_id ASC, pg.public_id ASC
         LIMIT ?3",
    )
    .bind(mosaic_revision_row_id)
    .bind(after_ordinal)
    .bind(i64::from(limit))
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows)
}

/// One mosaic edge of a revision, with public IDs resolved.
#[derive(Clone, Debug)]
pub struct MosaicEdgeView {
    pub edge_id: String,
    pub left_panel_revision_id: String,
    pub right_panel_revision_id: String,
    pub overlap_ppm: i64,
    pub residual_orientation_udeg: i64,
    pub parity_match: bool,
    pub invalidation_reason_code: Option<String>,
    pub applied_plan_revision_id: Option<String>,
    pub ordinal: i64,
    /// Public ID of the edge's `relation_evidence` envelope.
    pub evidence_id: Option<String>,
    /// The envelope's `acquisition_geometry`: `compatible`, `incompatible` or
    /// `unknown`. `None` without an envelope.
    pub acquisition_geometry: Option<String>,
    /// The envelope's allowed residual rotation ranges, `(lower, upper)` in
    /// microdegrees, in ordinal order. `None` without an envelope.
    pub allowed_rotation_udeg: Option<Vec<(i64, i64)>>,
}

/// List the edges of a mosaic revision after the exclusive `after_ordinal`.
///
/// An edge is stale at `watermark` when a `mosaic_edge_invalidation` row
/// created at or before it names the edge. The newest such row (highest
/// `created_sequence`, then the declared key `applied_plan_revision_row_id`)
/// supplies the reason and the applied plan revision.
pub async fn list_mosaic_edges(
    conn: &mut SqliteConnection,
    mosaic_revision_row_id: i64,
    after_ordinal: Option<i64>,
    limit: u32,
    watermark: i64,
) -> DbResult<Vec<MosaicEdgeView>> {
    type EdgeRow = (
        String,
        String,
        String,
        i64,
        i64,
        bool,
        Option<String>,
        Option<String>,
        i64,
        Option<i64>,
        Option<String>,
        Option<String>,
    );
    let rows: Vec<EdgeRow> = sqlx::query_as(
        "SELECT mee.public_id, l.public_id, r.public_id, mee.overlap_ppm,
                    mee.residual_orientation_udeg, mee.parity_match,
                    inv.reason_code, rpr.public_id, mre.ordinal,
                    re.row_id, re.public_id, re.acquisition_geometry
             FROM mosaic_revision_edge mre
             JOIN mosaic_edge_evidence mee ON mee.row_id = mre.edge_evidence_row_id
             LEFT JOIN relation_evidence re ON re.row_id = mee.evidence_row_id
             JOIN panel_group_revision l ON l.row_id = mee.left_panel_revision_row_id
             JOIN panel_group_revision r ON r.row_id = mee.right_panel_revision_row_id
             LEFT JOIN mosaic_edge_invalidation inv
                    ON inv.edge_evidence_row_id = mee.row_id
                   AND inv.applied_plan_revision_row_id = (
                       SELECT i2.applied_plan_revision_row_id
                       FROM mosaic_edge_invalidation i2
                       WHERE i2.edge_evidence_row_id = mee.row_id
                         AND i2.created_sequence <= ?4
                       ORDER BY i2.created_sequence DESC,
                                i2.applied_plan_revision_row_id DESC
                       LIMIT 1)
             LEFT JOIN reclassification_plan_revision rpr
                    ON rpr.row_id = inv.applied_plan_revision_row_id
             WHERE mre.mosaic_revision_row_id = ?1 AND (?2 IS NULL OR mre.ordinal > ?2)
             ORDER BY mre.ordinal ASC, mee.public_id ASC
             LIMIT ?3",
    )
    .bind(mosaic_revision_row_id)
    .bind(after_ordinal)
    .bind(i64::from(limit))
    .bind(watermark)
    .fetch_all(&mut *conn)
    .await?;
    let mut edges = Vec::with_capacity(rows.len());
    for r in rows {
        let allowed_rotation_udeg = match r.9 {
            Some(evidence_row_id) => {
                Some(allowed_rotation_ranges(conn, evidence_row_id, watermark).await?)
            }
            None => None,
        };
        edges.push(MosaicEdgeView {
            edge_id: r.0,
            left_panel_revision_id: r.1,
            right_panel_revision_id: r.2,
            overlap_ppm: r.3,
            residual_orientation_udeg: r.4,
            parity_match: r.5,
            invalidation_reason_code: r.6,
            applied_plan_revision_id: r.7,
            ordinal: r.8,
            evidence_id: r.10,
            acquisition_geometry: r.11,
            allowed_rotation_udeg,
        });
    }
    Ok(edges)
}

/// An envelope's allowed residual rotation ranges in ordinal order, as they
/// stood at `watermark`: a range written after the page's watermark is not
/// part of that page.
async fn allowed_rotation_ranges(
    conn: &mut SqliteConnection,
    evidence_row_id: i64,
    watermark: i64,
) -> DbResult<Vec<(i64, i64)>> {
    Ok(sqlx::query_as(
        "SELECT lower_udeg, upper_udeg FROM relation_evidence_allowed_rotation
         WHERE evidence_row_id = ? AND created_sequence <= ? ORDER BY ordinal",
    )
    .bind(evidence_row_id)
    .bind(watermark)
    .fetch_all(&mut *conn)
    .await?)
}

/// One canonical object intersecting a mosaic revision's captured union.
#[derive(Clone, Debug)]
pub struct MosaicObjectView {
    pub canonical_object_id: String,
    pub intersection_state: String,
    /// Distinct panel revision public IDs, at most 100, in containment order.
    pub panel_revision_ids: Vec<String>,
    /// Distinct session public IDs, at most 100, in containment order.
    pub session_ids: Vec<String>,
}

/// List object evidence of a mosaic revision ordered by canonical object ID,
/// after the exclusive `after_object_id`, keeping evidence created at or
/// before `watermark`.
///
/// Only objects that intersect the captured union are returned: a row stored
/// as `partial` with `covered_fraction_ppm = 0` (an extended object with zero
/// intersection, or a point object outside the union) is excluded in SQL,
/// before ordering and the limit, so it never shortens or ends a page.
///
/// shortcut: zero ppm is read as "no intersection"; a future writer of
/// `mosaic_object_evidence` must round any positive coverage up to at least
/// 1 ppm (none exists yet).
pub async fn list_mosaic_objects(
    conn: &mut SqliteConnection,
    mosaic_revision_row_id: i64,
    after_object_id: Option<&str>,
    limit: u32,
    watermark: i64,
) -> DbResult<Vec<MosaicObjectView>> {
    let rows: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT o.row_id, o.public_id, moe.intersection_state
         FROM mosaic_object_evidence moe
         JOIN spec062_canonical_object o ON o.row_id = moe.canonical_object_row_id
         WHERE moe.mosaic_revision_row_id = ?1 AND (?2 IS NULL OR o.public_id > ?2)
           AND moe.created_sequence <= ?4
           AND NOT (moe.intersection_state = 'partial' AND moe.covered_fraction_ppm = 0)
         ORDER BY o.public_id ASC
         LIMIT ?3",
    )
    .bind(mosaic_revision_row_id)
    .bind(after_object_id)
    .bind(i64::from(limit))
    .bind(watermark)
    .fetch_all(&mut *conn)
    .await?;

    let mut out = Vec::with_capacity(rows.len());
    for (object_row_id, public_id, state) in rows {
        let panels: Vec<(String,)> = sqlx::query_as(
            "SELECT pgr.public_id FROM mosaic_object_panel_evidence e
             JOIN panel_group_revision pgr ON pgr.row_id = e.panel_revision_row_id
             WHERE e.mosaic_revision_row_id = ? AND e.canonical_object_row_id = ?
             GROUP BY pgr.public_id ORDER BY MIN(e.ordinal) LIMIT 100",
        )
        .bind(mosaic_revision_row_id)
        .bind(object_row_id)
        .fetch_all(&mut *conn)
        .await?;
        let sessions: Vec<(String,)> = sqlx::query_as(
            "SELECT s.public_id FROM mosaic_object_panel_evidence e
             JOIN session s ON s.row_id = e.session_row_id
             WHERE e.mosaic_revision_row_id = ? AND e.canonical_object_row_id = ?
             GROUP BY s.public_id ORDER BY MIN(e.ordinal) LIMIT 100",
        )
        .bind(mosaic_revision_row_id)
        .bind(object_row_id)
        .fetch_all(&mut *conn)
        .await?;
        out.push(MosaicObjectView {
            canonical_object_id: public_id,
            intersection_state: state,
            panel_revision_ids: panels.into_iter().map(|p| p.0).collect(),
            session_ids: sessions.into_iter().map(|s| s.0).collect(),
        });
    }
    Ok(out)
}

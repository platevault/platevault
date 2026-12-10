// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Spec 062 US2 group queries: `panel_group.*` and `mosaic.*` reads
//! (`specs/062-session-heterogeneity/contracts/sessions-groups-proposals.md`).
//!
//! Every first page fixes the read watermark (`MAX(repository_change.sequence)`).
//! A cursor is hex-encoded JSON binding the query name, a digest of the
//! normalized filters, the watermark, and the last unique sort key; a cursor
//! from another query or filter set fails with `pagination.cursor_invalid`.
//! Ordinal and object lists read immutable revision children, so their
//! watermark records the read point without changing the rows.

use contracts_core::error_code::ErrorCode;
use contracts_core::sessions::heterogeneity::relations::{
    CoverageState, MosaicEdge, MosaicEdgeItem, MosaicObjectEvidenceItem, MosaicPanelItem,
    MosaicQueryRequest, MosaicQueryResponse, MosaicRevision, MosaicRevisionPageRequest,
    PanelGroupQueryRequest, PanelGroupQueryResponse, PanelGroupRevision,
    PanelGroupRevisionPageRequest, PanelListRequest, PanelMembershipItem,
};
use contracts_core::sessions::heterogeneity::shared::EntityRef;
use contracts_core::sessions::heterogeneity::{
    BoundedList, CanonicalId, Cursor, FiniteDecimal, Page, PageBasis, PageRequest,
    Rfc3339Timestamp, SafeText,
};
use contracts_core::{ContractError, ErrorSeverity};
use persistence_core::DbError;
use persistence_topology::repositories::group_reads as reads;
use sha2::{Digest as _, Sha256};
use sqlx::SqlitePool;

fn blocking(code: ErrorCode, msg: impl Into<String>) -> ContractError {
    ContractError::new(code, msg, ErrorSeverity::Blocking, false)
}

fn not_found(code: ErrorCode) -> impl Fn(DbError) -> ContractError {
    move |e| match e {
        DbError::NotFound(msg) => blocking(code, msg),
        other => app_core_errors::db_err(other),
    }
}

fn cursor_invalid() -> ContractError {
    blocking(ErrorCode::PaginationCursorInvalid, "cursor does not match the query")
}

fn bad_value(field: &str) -> ContractError {
    ContractError::internal(format!("stored value out of contract range: {field}"))
}

fn filters_digest(filters: &str) -> String {
    hex::encode(Sha256::digest(filters.as_bytes()))
}

fn encode_cursor(
    query: &str,
    filters: &str,
    watermark: i64,
    key: &[String],
) -> Result<Cursor, ContractError> {
    let wire =
        serde_json::json!({ "q": query, "f": filters_digest(filters), "w": watermark, "k": key });
    let json = serde_json::to_vec(&wire).map_err(|e| ContractError::internal(e.to_string()))?;
    Cursor::try_new(hex::encode(json)).map_err(|e| ContractError::internal(e.reason_code))
}

/// Decode `page.cursor` for `query`/`filters`: `(watermark, last key)`.
fn decode_cursor(
    page: &PageRequest,
    query: &str,
    filters: &str,
    key_len: usize,
) -> Result<Option<(i64, Vec<String>)>, ContractError> {
    let Some(cursor) = &page.cursor else { return Ok(None) };
    let bytes = hex::decode(cursor.as_str()).map_err(|_| cursor_invalid())?;
    let wire: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| cursor_invalid())?;
    let watermark = wire["w"].as_i64().ok_or_else(cursor_invalid)?;
    let key: Vec<String> = wire["k"]
        .as_array()
        .ok_or_else(cursor_invalid)?
        .iter()
        .map(|v| v.as_str().map(str::to_owned).ok_or_else(cursor_invalid))
        .collect::<Result<_, _>>()?;
    let digest = filters_digest(filters);
    if wire["q"].as_str() != Some(query)
        || wire["f"].as_str() != Some(digest.as_str())
        || key.len() != key_len
    {
        return Err(cursor_invalid());
    }
    Ok(Some((watermark, key)))
}

fn make_page<T>(
    items: Vec<T>,
    watermark: i64,
    next_cursor: Option<Cursor>,
) -> Result<Page<T>, ContractError> {
    let items = BoundedList::try_new(items).map_err(|e| ContractError::internal(e.reason_code))?;
    let watermark = SafeText::try_new(watermark.to_string())
        .map_err(|e| ContractError::internal(e.reason_code))?;
    Page::try_new(items, PageBasis::Watermark { watermark }, next_cursor)
        .map_err(|e| ContractError::internal(e.reason_code))
}

fn id(value: String, field: &str) -> Result<CanonicalId, ContractError> {
    CanonicalId::try_new(value).map_err(|_| bad_value(field))
}

fn opt_id(value: Option<String>, field: &str) -> Result<Option<CanonicalId>, ContractError> {
    value.map(|v| id(v, field)).transpose()
}

fn u64_of(value: i64, field: &str) -> Result<u64, ContractError> {
    u64::try_from(value).map_err(|_| bad_value(field))
}

fn u32_of(value: i64, field: &str) -> Result<u32, ContractError> {
    u32::try_from(value).map_err(|_| bad_value(field))
}

fn decimal(value: f64, field: &str) -> Result<FiniteDecimal, ContractError> {
    FiniteDecimal::try_new(value).map_err(|_| bad_value(field))
}

fn timestamp(value: String) -> Result<Rfc3339Timestamp, ContractError> {
    Rfc3339Timestamp::try_new(value).map_err(|_| bad_value("acceptedAt"))
}

fn safe_text(value: String, field: &str) -> Result<SafeText, ContractError> {
    SafeText::try_new(value).map_err(|_| bad_value(field))
}

fn panel_dto(v: reads::PanelRevisionView) -> Result<PanelGroupRevision, ContractError> {
    Ok(PanelGroupRevision {
        panel_group_id: id(v.panel_group_id, "panelGroupId")?,
        revision_id: id(v.revision_id, "revisionId")?,
        revision_number: u64_of(v.revision_number, "revisionNumber")?,
        parent_revision_id: opt_id(v.parent_revision_id, "parentRevisionId")?,
        accepted_head: v.accepted_head,
        retired: v.retired,
        canonical_target_id: opt_id(v.canonical_target_id, "canonicalTargetId")?,
        cross_target_association_id: opt_id(
            v.cross_target_association_id,
            "crossTargetAssociationId",
        )?,
        session_count: u32_of(v.session_count, "sessionCount")?,
        representative_session_id: id(v.representative_session_id, "representativeSessionId")?,
        representative_evidence_id: None,
        matching_settings_revision: u64_of(v.config_revision_number, "matchingSettingsRevision")?,
        accepted_at: timestamp(v.accepted_at)?,
        accepted_by: id(v.accepted_by, "acceptedBy")?,
        decision_reason: Some(safe_text(v.reason_code, "decisionReason")?),
        predecessor_group_count: u64_of(v.predecessor_group_count, "predecessorGroupCount")?,
        successor_group_count: u64_of(v.successor_group_count, "successorGroupCount")?,
    })
}

fn mosaic_dto(v: reads::MosaicRevisionView) -> Result<MosaicRevision, ContractError> {
    Ok(MosaicRevision {
        mosaic_id: id(v.mosaic_id, "mosaicId")?,
        revision_id: id(v.revision_id, "revisionId")?,
        revision_number: u64_of(v.revision_number, "revisionNumber")?,
        parent_revision_id: opt_id(v.parent_revision_id, "parentRevisionId")?,
        accepted_head: v.accepted_head,
        retired: v.retired,
        intended_target_id: opt_id(v.intended_target_id, "intendedTargetId")?,
        cross_target_association_id: opt_id(
            v.cross_target_association_id,
            "crossTargetAssociationId",
        )?,
        panel_count: u32_of(v.panel_count, "panelCount")?,
        edge_count: u32_of(v.edge_count, "edgeCount")?,
        captured_union_evidence_id: None,
        matching_settings_revision: u64_of(v.config_revision_number, "matchingSettingsRevision")?,
        accepted_at: timestamp(v.accepted_at)?,
        accepted_by: id(v.accepted_by, "acceptedBy")?,
        decision_reason: Some(safe_text(v.reason_code, "decisionReason")?),
        predecessor_mosaic_count: u64_of(v.predecessor_mosaic_count, "predecessorMosaicCount")?,
        successor_mosaic_count: u64_of(v.successor_mosaic_count, "successorMosaicCount")?,
    })
}

/// Split a fetched `limit + 1` page into items and the next-page flag.
fn take_page<T>(mut rows: Vec<T>, limit: u32) -> (Vec<T>, bool) {
    let limit = limit as usize;
    let more = rows.len() > limit;
    rows.truncate(limit);
    (rows, more)
}

fn parse_ordinal(key: &[String]) -> Result<i64, ContractError> {
    key[0].parse().map_err(|_| cursor_invalid())
}

// ── panel_group ──────────────────────────────────────────────────────────────

/// `panel_group.query`.
///
/// # Errors
///
/// `panel_group.not_found` for an unknown group, `panel_group.revision_not_found`
/// for a revision unknown to that group, `internal.*` for storage failures.
pub async fn panel_group_query(
    pool: &SqlitePool,
    request: &PanelGroupQueryRequest,
) -> Result<PanelGroupQueryResponse, ContractError> {
    let mut conn = pool.acquire().await.map_err(|e| app_core_errors::db_err(e.into()))?;
    let group = request.panel_group_id.as_str();
    let head = reads::fetch_panel_revision_view(&mut conn, group, None)
        .await
        .map_err(not_found(ErrorCode::PanelGroupNotFound))?;
    let requested = match &request.revision_id {
        None => None,
        Some(rev) => Some(panel_dto(
            reads::fetch_panel_revision_view(&mut conn, group, Some(rev.as_str()))
                .await
                .map_err(not_found(ErrorCode::PanelGroupRevisionNotFound))?,
        )?),
    };
    Ok(PanelGroupQueryResponse { accepted_head: panel_dto(head)?, requested_revision: requested })
}

/// `panel_group.list`: accepted panel heads at the read watermark, ordered
/// `acceptedAt DESC, panelGroupId ASC`.
///
/// # Errors
///
/// `target.not_found` / `session.not_found` for unknown filter IDs,
/// `pagination.cursor_invalid` for a foreign cursor, `internal.*` otherwise.
pub async fn panel_group_list(
    pool: &SqlitePool,
    request: &PanelListRequest,
) -> Result<Page<PanelGroupRevision>, ContractError> {
    const QUERY: &str = "panel_group.list";
    let filters = format!(
        "{:?}|{:?}|{}",
        request.target_id.as_deref(),
        request.session_id.as_deref(),
        request.active_only
    );
    let mut conn = pool.acquire().await.map_err(|e| app_core_errors::db_err(e.into()))?;
    let after = decode_cursor(&request.page, QUERY, &filters, 2)?;
    let watermark = match &after {
        Some((w, _)) => *w,
        None => reads::current_watermark(&mut conn).await.map_err(app_core_errors::db_err)?,
    };
    let filter = reads::PanelHeadFilter {
        canonical_target_row_id: match &request.target_id {
            Some(t) => Some(
                reads::target_row_id(&mut conn, t)
                    .await
                    .map_err(not_found(ErrorCode::CanonicalTargetNotFound))?,
            ),
            None => None,
        },
        session_row_id: match &request.session_id {
            Some(s) => Some(
                reads::session_row_id(&mut conn, s)
                    .await
                    .map_err(not_found(ErrorCode::SessionNotFound))?,
            ),
            None => None,
        },
        active_only: request.active_only,
    };
    let limit = request.page.limit;
    let after_key = after.as_ref().map(|(_, k)| (k[0].as_str(), k[1].as_str()));
    let rows =
        reads::list_panel_group_heads_at(&mut conn, watermark, &filter, after_key, limit + 1)
            .await
            .map_err(app_core_errors::db_err)?;
    let (rows, more) = take_page(rows, limit);
    let next = match rows.last() {
        Some((group, _, at)) if more => {
            Some(encode_cursor(QUERY, &filters, watermark, &[at.clone(), group.clone()])?)
        }
        _ => None,
    };
    let mut items = Vec::with_capacity(rows.len());
    for (group, revision, _) in rows {
        let view = reads::fetch_panel_revision_view(&mut conn, &group, Some(&revision))
            .await
            .map_err(app_core_errors::db_err)?;
        items.push(panel_dto(view)?);
    }
    make_page(items, watermark, next)
}

/// `panel_group.membership.list`, ordered `ordinal ASC, sessionId ASC`.
///
/// # Errors
///
/// `panel_group.not_found`, `panel_group.revision_not_found`,
/// `pagination.cursor_invalid`, `internal.*`.
pub async fn panel_group_membership_list(
    pool: &SqlitePool,
    request: &PanelGroupRevisionPageRequest,
) -> Result<Page<PanelMembershipItem>, ContractError> {
    const QUERY: &str = "panel_group.membership.list";
    let filters = format!("{}|{}", request.panel_group_id.as_str(), request.revision_id.as_str());
    let mut conn = pool.acquire().await.map_err(|e| app_core_errors::db_err(e.into()))?;
    let group = request.panel_group_id.as_str();
    if !reads::panel_group_exists(&mut conn, group).await.map_err(app_core_errors::db_err)? {
        return Err(blocking(ErrorCode::PanelGroupNotFound, format!("panel_group {group}")));
    }
    reads::fetch_panel_revision_view(&mut conn, group, Some(request.revision_id.as_str()))
        .await
        .map_err(not_found(ErrorCode::PanelGroupRevisionNotFound))?;
    let after = decode_cursor(&request.page, QUERY, &filters, 1)?;
    let (watermark, after_ordinal) = match &after {
        Some((w, k)) => (*w, Some(parse_ordinal(k)?)),
        None => (reads::current_watermark(&mut conn).await.map_err(app_core_errors::db_err)?, None),
    };
    let limit = request.page.limit;
    let rows = reads::list_panel_members(
        &mut conn,
        request.revision_id.as_str(),
        after_ordinal,
        limit + 1,
    )
    .await
    .map_err(app_core_errors::db_err)?;
    let (rows, more) = take_page(rows, limit);
    let next = match rows.last() {
        Some((_, ordinal)) if more => {
            Some(encode_cursor(QUERY, &filters, watermark, &[ordinal.to_string()])?)
        }
        _ => None,
    };
    let items = rows
        .into_iter()
        .map(|(session, ordinal)| {
            Ok(PanelMembershipItem {
                session_id: id(session, "sessionId")?,
                ordinal: u32_of(ordinal, "ordinal")?,
            })
        })
        .collect::<Result<Vec<_>, ContractError>>()?;
    make_page(items, watermark, next)
}

// ── mosaic ───────────────────────────────────────────────────────────────────

/// `mosaic.query`.
///
/// # Errors
///
/// `mosaic.not_found`, `mosaic.revision_not_found`, `internal.*`.
pub async fn mosaic_query(
    pool: &SqlitePool,
    request: &MosaicQueryRequest,
) -> Result<MosaicQueryResponse, ContractError> {
    let mut conn = pool.acquire().await.map_err(|e| app_core_errors::db_err(e.into()))?;
    let mosaic = request.mosaic_id.as_str();
    let head = reads::fetch_mosaic_revision_view(&mut conn, mosaic, None)
        .await
        .map_err(not_found(ErrorCode::MosaicNotFound))?;
    let requested = match &request.revision_id {
        None => None,
        Some(rev) => Some(mosaic_dto(
            reads::fetch_mosaic_revision_view(&mut conn, mosaic, Some(rev.as_str()))
                .await
                .map_err(not_found(ErrorCode::MosaicRevisionNotFound))?,
        )?),
    };
    Ok(MosaicQueryResponse { accepted_head: mosaic_dto(head)?, requested_revision: requested })
}

/// Resolve a mosaic revision for a child list: `(watermark, revision row ID, last key)`.
async fn open_mosaic_list(
    conn: &mut sqlx::SqliteConnection,
    request: &MosaicRevisionPageRequest,
    query: &str,
    filters: &str,
) -> Result<(i64, i64, Option<Vec<String>>), ContractError> {
    let mosaic = request.mosaic_id.as_str();
    if !reads::mosaic_exists(conn, mosaic).await.map_err(app_core_errors::db_err)? {
        return Err(blocking(ErrorCode::MosaicNotFound, format!("mosaic {mosaic}")));
    }
    let revision_row = reads::mosaic_revision_row_id(conn, mosaic, request.revision_id.as_str())
        .await
        .map_err(not_found(ErrorCode::MosaicRevisionNotFound))?;
    match decode_cursor(&request.page, query, filters, 1)? {
        Some((w, k)) => Ok((w, revision_row, Some(k))),
        None => Ok((
            reads::current_watermark(conn).await.map_err(app_core_errors::db_err)?,
            revision_row,
            None,
        )),
    }
}

fn revision_filters(request: &MosaicRevisionPageRequest) -> String {
    format!("{}|{}", request.mosaic_id.as_str(), request.revision_id.as_str())
}

/// `mosaic.panel.list`, ordered `ordinal ASC, panelRevisionId ASC, panelGroupId ASC`.
///
/// # Errors
///
/// `mosaic.not_found`, `mosaic.revision_not_found`, `pagination.cursor_invalid`, `internal.*`.
pub async fn mosaic_panel_list(
    pool: &SqlitePool,
    request: &MosaicRevisionPageRequest,
) -> Result<Page<MosaicPanelItem>, ContractError> {
    const QUERY: &str = "mosaic.panel.list";
    let filters = revision_filters(request);
    let mut conn = pool.acquire().await.map_err(|e| app_core_errors::db_err(e.into()))?;
    let (watermark, revision_row, key) =
        open_mosaic_list(&mut conn, request, QUERY, &filters).await?;
    let after = key.map(|k| parse_ordinal(&k)).transpose()?;
    let limit = request.page.limit;
    let rows = reads::list_mosaic_panels(&mut conn, revision_row, after, limit + 1)
        .await
        .map_err(app_core_errors::db_err)?;
    let (rows, more) = take_page(rows, limit);
    let next = match rows.last() {
        Some((_, _, ordinal)) if more => {
            Some(encode_cursor(QUERY, &filters, watermark, &[ordinal.to_string()])?)
        }
        _ => None,
    };
    let items = rows
        .into_iter()
        .map(|(group, revision, ordinal)| {
            Ok(MosaicPanelItem {
                panel_group_id: id(group, "panelGroupId")?,
                panel_revision_id: id(revision, "panelRevisionId")?,
                ordinal: u32_of(ordinal, "ordinal")?,
            })
        })
        .collect::<Result<Vec<_>, ContractError>>()?;
    make_page(items, watermark, next)
}

#[allow(clippy::cast_precision_loss)]
fn edge_dto(v: reads::MosaicEdgeView) -> Result<MosaicEdgeItem, ContractError> {
    let stale = v.invalidation_reason_code.is_some();
    // No `relation_evidence` envelope is stored yet (data-model.md), so the
    // edge's own `mosaic_edge_evidence` ID is its evidence identity.
    let evidence_id = id(v.edge_id.clone(), "evidenceId")?;
    let edge = MosaicEdge {
        edge_id: id(v.edge_id, "edgeId")?,
        left_panel_revision_id: id(v.left_panel_revision_id, "leftPanelRevisionId")?,
        right_panel_revision_id: id(v.right_panel_revision_id, "rightPanelRevisionId")?,
        overlap_percent: decimal(v.overlap_ppm as f64 / 10_000.0, "overlapPercent")?,
        residual_sky_rotation_deg: decimal(
            v.residual_orientation_udeg as f64 / 1_000_000.0,
            "residualSkyRotationDeg",
        )?,
        allowed_residual_rotation_ranges_deg: BoundedList::default(),
        parity_match: v.parity_match,
        acquisition_geometry_compatible: true,
        evidence_id,
        stale,
        invalidation_reason_code: v
            .invalidation_reason_code
            .map(|c| safe_text(c, "invalidationReasonCode"))
            .transpose()?,
        applied_reclassification_plan_revision_id: opt_id(
            v.applied_plan_revision_id,
            "appliedReclassificationPlanRevisionId",
        )?,
    };
    Ok(MosaicEdgeItem { edge, ordinal: u32_of(v.ordinal, "ordinal")? })
}

/// `mosaic.edge.list`, ordered `ordinal ASC, edgeId ASC`.
///
/// # Errors
///
/// `mosaic.not_found`, `mosaic.revision_not_found`, `pagination.cursor_invalid`, `internal.*`.
pub async fn mosaic_edge_list(
    pool: &SqlitePool,
    request: &MosaicRevisionPageRequest,
) -> Result<Page<MosaicEdgeItem>, ContractError> {
    const QUERY: &str = "mosaic.edge.list";
    let filters = revision_filters(request);
    let mut conn = pool.acquire().await.map_err(|e| app_core_errors::db_err(e.into()))?;
    let (watermark, revision_row, key) =
        open_mosaic_list(&mut conn, request, QUERY, &filters).await?;
    let after = key.map(|k| parse_ordinal(&k)).transpose()?;
    let limit = request.page.limit;
    let rows = reads::list_mosaic_edges(&mut conn, revision_row, after, limit + 1)
        .await
        .map_err(app_core_errors::db_err)?;
    let (rows, more) = take_page(rows, limit);
    let next = match rows.last() {
        Some(last) if more => {
            Some(encode_cursor(QUERY, &filters, watermark, &[last.ordinal.to_string()])?)
        }
        _ => None,
    };
    let items = rows.into_iter().map(edge_dto).collect::<Result<Vec<_>, _>>()?;
    make_page(items, watermark, next)
}

fn entity_refs(
    ids: Vec<String>,
    entity_type: &str,
) -> Result<BoundedList<EntityRef, 100>, ContractError> {
    let entity_type = safe_text(entity_type.to_owned(), "entityType")?;
    let refs = ids
        .into_iter()
        .map(|i| Ok(EntityRef { entity_type: entity_type.clone(), entity_id: id(i, "entityId")? }))
        .collect::<Result<Vec<_>, ContractError>>()?;
    BoundedList::try_new(refs).map_err(|_| bad_value("containmentRefs"))
}

/// `mosaic.object_evidence.list`, ordered `canonicalObjectId ASC`.
///
/// # Errors
///
/// `mosaic.not_found`, `mosaic.revision_not_found`, `pagination.cursor_invalid`, `internal.*`.
pub async fn mosaic_object_evidence_list(
    pool: &SqlitePool,
    request: &MosaicRevisionPageRequest,
) -> Result<Page<MosaicObjectEvidenceItem>, ContractError> {
    const QUERY: &str = "mosaic.object_evidence.list";
    let filters = revision_filters(request);
    let mut conn = pool.acquire().await.map_err(|e| app_core_errors::db_err(e.into()))?;
    let (watermark, revision_row, key) =
        open_mosaic_list(&mut conn, request, QUERY, &filters).await?;
    let after = key.map(|mut k| k.remove(0));
    let limit = request.page.limit;
    let rows = reads::list_mosaic_objects(&mut conn, revision_row, after.as_deref(), limit + 1)
        .await
        .map_err(app_core_errors::db_err)?;
    let (rows, more) = take_page(rows, limit);
    let next = match rows.last() {
        Some(last) if more => Some(encode_cursor(
            QUERY,
            &filters,
            watermark,
            std::slice::from_ref(&last.canonical_object_id),
        )?),
        _ => None,
    };
    let items = rows
        .into_iter()
        .map(|o| {
            Ok(MosaicObjectEvidenceItem {
                canonical_object_id: id(o.canonical_object_id, "canonicalObjectId")?,
                panel_containment_refs: entity_refs(o.panel_revision_ids, "panel_group_revision")?,
                session_containment_refs: entity_refs(o.session_ids, "session")?,
                coverage_state: if o.intersection_state == "full" {
                    CoverageState::Full
                } else {
                    CoverageState::Partial
                },
            })
        })
        .collect::<Result<Vec<_>, ContractError>>()?;
    make_page(items, watermark, next)
}

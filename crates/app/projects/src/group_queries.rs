// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Spec 062 US2 group queries: `panel_group.*` and `mosaic.*` reads
//! (`specs/062-session-heterogeneity/contracts/sessions-groups-proposals.md`).
//!
//! Each request runs in one read transaction. A first page fixes the read
//! watermark (`MAX(repository_change.sequence)` inside that transaction) and
//! later pages reuse it; every mutable field is rebuilt as it stood at that
//! watermark (`persistence_topology::repositories::group_reads`). A cursor is
//! hex-encoded JSON binding the query name, a digest of the normalized filters,
//! the watermark, and the last unique sort key, checked against the typed sort
//! tuple; a cursor from another query or filter set, a malformed key, or a
//! watermark this repository never reached fails with
//! `pagination.cursor_invalid`. A page also stops before the 4 MiB response
//! budget and resumes after its last item.
//!
//! shortcut: no principal or authorization scope exists in the desktop core
//! yet, so the cursor binds no principal and reads apply no resource
//! predicate (contracts/README.md "trusted call boundary"); add both when the
//! adapter passes a trusted principal.

use contracts_core::error_code::ErrorCode;
use contracts_core::sessions::heterogeneity::relations::{
    ContainmentRef, CoverageState, MosaicEdgeItem, MosaicEdgeRecord, MosaicObjectEvidenceItem,
    MosaicPanelItem, MosaicQueryRequest, MosaicQueryResponse, MosaicRevision,
    MosaicRevisionPageRequest, PanelGroupQueryRequest, PanelGroupQueryResponse, PanelGroupRevision,
    PanelGroupRevisionPageRequest, PanelListRequest, PanelMembershipItem,
};
use contracts_core::sessions::heterogeneity::shared::{ContractRange, MAX_RESPONSE_BYTES};
use contracts_core::sessions::heterogeneity::{
    BoundedList, CanonicalId, Cursor, FiniteDecimal, LegacyCanonicalId, Page, PageBasis,
    PageRequest, Rfc3339Timestamp, SafeText,
};
use contracts_core::{ContractError, ErrorSeverity};
use persistence_core::DbError;
use persistence_topology::repositories::group_reads as reads;
use serde::Serialize;
use sha2::{Digest as _, Sha256};
use sqlx::{Sqlite, SqlitePool, Transaction};

/// Bytes kept free of items for the page envelope (watermark, cursor, keys).
const ENVELOPE_RESERVE_BYTES: usize = 16 * 1024;

pub(crate) fn blocking(code: ErrorCode, msg: impl Into<String>) -> ContractError {
    ContractError::new(code, msg, ErrorSeverity::Blocking, false)
}

/// Storage failures reach IPC as a bounded `internal.database` error; the raw
/// database text stays in the log, never in the response.
pub(crate) fn storage(e: DbError) -> ContractError {
    tracing::warn!(error = %e, "spec 062 group read failed");
    let mut err = app_core_errors::db_err(e);
    "storage read failed".clone_into(&mut err.message);
    err
}

pub(crate) fn not_found(code: ErrorCode) -> impl Fn(DbError) -> ContractError {
    move |e| match e {
        DbError::NotFound(_) => blocking(code, "not found"),
        other => storage(other),
    }
}

pub(crate) fn cursor_invalid() -> ContractError {
    blocking(ErrorCode::PaginationCursorInvalid, "cursor does not match the query")
}

pub(crate) fn bad_value(field: &str) -> ContractError {
    ContractError::internal(format!("stored value out of contract range: {field}"))
}

pub(crate) async fn begin_read(
    pool: &SqlitePool,
) -> Result<Transaction<'static, Sqlite>, ContractError> {
    pool.begin().await.map_err(|e| storage(e.into()))
}

fn filters_digest(filters: &str) -> String {
    hex::encode(Sha256::digest(filters.as_bytes()))
}

/// One component of a cursor's sort key.
#[derive(Clone, Copy)]
pub(crate) enum KeyPart {
    Timestamp,
    /// A strict UUIDv7: edge and canonical object IDs.
    Id,
    /// A v4 or v7 ID the Inbox may have written: panel group, panel revision
    /// and session IDs.
    LegacyId,
    Ordinal,
}

impl KeyPart {
    fn valid(self, value: &str) -> bool {
        match self {
            Self::Timestamp => Rfc3339Timestamp::try_new(value.to_owned()).is_ok(),
            Self::Id => CanonicalId::try_new(value.to_owned()).is_ok(),
            Self::LegacyId => LegacyCanonicalId::try_new(value.to_owned()).is_ok(),
            Self::Ordinal => value.parse::<u32>().is_ok(),
        }
    }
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
///
/// The key must match `parts` in length and type.
pub(crate) fn decode_cursor(
    page: &PageRequest,
    query: &str,
    filters: &str,
    parts: &[KeyPart],
) -> Result<Option<(i64, Vec<String>)>, ContractError> {
    let Some(cursor) = &page.cursor else { return Ok(None) };
    let bytes = hex::decode(cursor.as_str()).map_err(|_| cursor_invalid())?;
    let wire: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| cursor_invalid())?;
    let watermark = wire["w"].as_i64().filter(|w| *w >= 0).ok_or_else(cursor_invalid)?;
    let key: Vec<String> = wire["k"]
        .as_array()
        .ok_or_else(cursor_invalid)?
        .iter()
        .map(|v| v.as_str().map(str::to_owned).ok_or_else(cursor_invalid))
        .collect::<Result<_, _>>()?;
    let digest = filters_digest(filters);
    if wire["q"].as_str() != Some(query)
        || wire["f"].as_str() != Some(digest.as_str())
        || key.len() != parts.len()
        || !key.iter().zip(parts).all(|(k, p)| p.valid(k))
    {
        return Err(cursor_invalid());
    }
    Ok(Some((watermark, key)))
}

/// The request's read watermark: the cursor's, or the current one for a first
/// page. A cursor watermark beyond the current one names a snapshot this
/// repository never committed and is rejected.
pub(crate) async fn read_watermark(
    conn: &mut sqlx::SqliteConnection,
    cursor_watermark: Option<i64>,
) -> Result<i64, ContractError> {
    let current = reads::current_watermark(conn).await.map_err(storage)?;
    match cursor_watermark {
        None => Ok(current),
        Some(w) if w <= current => Ok(w),
        Some(_) => Err(cursor_invalid()),
    }
}

/// Assemble a page from `limit + 1` candidate `(item, key)` rows: keep items in
/// order until `limit` or the response budget is reached, then point the next
/// cursor after the last kept item.
///
/// # Errors
///
/// `validation.payload_too_large` when the first item alone cannot fit.
pub(crate) fn build_page<T: Serialize>(
    rows: Vec<(T, Vec<String>)>,
    limit: u32,
    query: &str,
    filters: &str,
    watermark: i64,
) -> Result<Page<T>, ContractError> {
    let budget = usize::try_from(MAX_RESPONSE_BYTES).unwrap_or(usize::MAX) - ENVELOPE_RESERVE_BYTES;
    let limit = limit as usize;
    let total = rows.len();
    let mut used = 0usize;
    let mut items = Vec::with_capacity(total.min(limit));
    let mut last_key = None;
    for (item, key) in rows.into_iter().take(limit) {
        let size =
            serde_json::to_vec(&item).map_err(|e| ContractError::internal(e.to_string()))?.len()
                + 1;
        if used + size > budget {
            if items.is_empty() {
                return Err(blocking(
                    ErrorCode::ValidationPayloadTooLarge,
                    "a single item exceeds the response budget",
                ));
            }
            break;
        }
        used += size;
        items.push(item);
        last_key = Some(key);
    }
    let next = match last_key {
        Some(key) if items.len() < total => Some(encode_cursor(query, filters, watermark, &key)?),
        _ => None,
    };
    make_page(items, watermark, next)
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

pub(crate) fn id(value: String, field: &str) -> Result<CanonicalId, ContractError> {
    CanonicalId::try_new(value).map_err(|_| bad_value(field))
}

pub(crate) fn opt_id(
    value: Option<String>,
    field: &str,
) -> Result<Option<CanonicalId>, ContractError> {
    value.map(|v| id(v, field)).transpose()
}

/// A session, panel-group or panel-revision ID, which the Inbox writer may
/// have stored as `UUIDv4` (see [`LegacyCanonicalId`]).
fn legacy_id(value: String, field: &str) -> Result<LegacyCanonicalId, ContractError> {
    LegacyCanonicalId::try_new(value).map_err(|_| bad_value(field))
}

fn opt_legacy_id(
    value: Option<String>,
    field: &str,
) -> Result<Option<LegacyCanonicalId>, ContractError> {
    value.map(|v| legacy_id(v, field)).transpose()
}

pub(crate) fn u64_of(value: i64, field: &str) -> Result<u64, ContractError> {
    u64::try_from(value).map_err(|_| bad_value(field))
}

fn u32_of(value: i64, field: &str) -> Result<u32, ContractError> {
    u32::try_from(value).map_err(|_| bad_value(field))
}

pub(crate) fn decimal(value: f64, field: &str) -> Result<FiniteDecimal, ContractError> {
    FiniteDecimal::try_new(value).map_err(|_| bad_value(field))
}

pub(crate) fn timestamp(value: String) -> Result<Rfc3339Timestamp, ContractError> {
    Rfc3339Timestamp::try_new(value).map_err(|_| bad_value("acceptedAt"))
}

pub(crate) fn safe_text(value: String, field: &str) -> Result<SafeText, ContractError> {
    SafeText::try_new(value).map_err(|_| bad_value(field))
}

fn panel_dto(v: reads::PanelRevisionView) -> Result<PanelGroupRevision, ContractError> {
    Ok(PanelGroupRevision {
        panel_group_id: legacy_id(v.panel_group_id, "panelGroupId")?,
        revision_id: legacy_id(v.revision_id, "revisionId")?,
        revision_number: u64_of(v.revision_number, "revisionNumber")?,
        parent_revision_id: opt_legacy_id(v.parent_revision_id, "parentRevisionId")?,
        accepted_head: v.accepted_head,
        retired: v.retired,
        canonical_target_id: opt_id(v.canonical_target_id, "canonicalTargetId")?,
        cross_target_association_id: opt_id(
            v.cross_target_association_id,
            "crossTargetAssociationId",
        )?,
        session_count: u32_of(v.session_count, "sessionCount")?,
        representative_session_id: legacy_id(
            v.representative_session_id,
            "representativeSessionId",
        )?,
        representative_evidence_id: opt_id(
            v.representative_evidence_id,
            "representativeEvidenceId",
        )?,
        // The stored matching-settings link, never the configuration version
        // (data-model.md); absent on a revision written before migration 2 or
        // without a settings head.
        matching_settings_revision: v
            .matching_settings_revision
            .map(|n| u64_of(n, "matchingSettingsRevision"))
            .transpose()?,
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
        captured_union_evidence_id: opt_id(
            v.captured_union_evidence_id,
            "capturedUnionEvidenceId",
        )?,
        // See `panel_dto`.
        matching_settings_revision: v
            .matching_settings_revision
            .map(|n| u64_of(n, "matchingSettingsRevision"))
            .transpose()?,
        accepted_at: timestamp(v.accepted_at)?,
        accepted_by: id(v.accepted_by, "acceptedBy")?,
        decision_reason: Some(safe_text(v.reason_code, "decisionReason")?),
        predecessor_mosaic_count: u64_of(v.predecessor_mosaic_count, "predecessorMosaicCount")?,
        successor_mosaic_count: u64_of(v.successor_mosaic_count, "successorMosaicCount")?,
    })
}

fn parse_ordinal(key: &[String]) -> Result<i64, ContractError> {
    key[0].parse().map_err(|_| cursor_invalid())
}

// ── panel_group ──────────────────────────────────────────────────────────────

/// `panel_group.query`: the accepted head and an optional requested revision,
/// both read at one watermark in one transaction.
///
/// # Errors
///
/// `panel_group.not_found` for an unknown group, `panel_group.revision_not_found`
/// for a revision unknown to that group, `internal.*` for storage failures.
pub async fn panel_group_query(
    pool: &SqlitePool,
    request: &PanelGroupQueryRequest,
) -> Result<PanelGroupQueryResponse, ContractError> {
    let mut tx = begin_read(pool).await?;
    let watermark = read_watermark(&mut tx, None).await?;
    let group = request.panel_group_id.as_str();
    let head = reads::fetch_panel_revision_view(&mut tx, group, None, watermark)
        .await
        .map_err(not_found(ErrorCode::PanelGroupNotFound))?;
    let requested = match &request.revision_id {
        None => None,
        Some(rev) => Some(panel_dto(
            reads::fetch_panel_revision_view(&mut tx, group, Some(rev.as_str()), watermark)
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
/// `pagination.cursor_invalid` for a foreign cursor,
/// `pagination.snapshot_unavailable` when a continuation's watermark cannot be
/// rebuilt, `validation.payload_too_large`, `internal.*` otherwise.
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
    let after =
        decode_cursor(&request.page, QUERY, &filters, &[KeyPart::Timestamp, KeyPart::LegacyId])?;
    let mut tx = begin_read(pool).await?;
    let watermark = read_watermark(&mut tx, after.as_ref().map(|(w, _)| *w)).await?;
    let filter = reads::PanelHeadFilter {
        canonical_target_row_id: match &request.target_id {
            Some(t) => Some(
                reads::target_row_id(&mut tx, t)
                    .await
                    .map_err(not_found(ErrorCode::CanonicalTargetNotFound))?,
            ),
            None => None,
        },
        session_row_id: match &request.session_id {
            Some(s) => Some(
                reads::session_row_id(&mut tx, s)
                    .await
                    .map_err(not_found(ErrorCode::SessionNotFound))?,
            ),
            None => None,
        },
        active_only: request.active_only,
    };
    // A retirement with no lineage edge has no sequence, so a continuation
    // cannot tell whether that group was retired when its first page was read,
    // even at the same watermark. Fail closed for any such group in scope.
    if after.is_some()
        && reads::untracked_panel_retirement_exists(&mut tx, watermark, &filter)
            .await
            .map_err(storage)?
    {
        return Err(blocking(
            ErrorCode::PaginationSnapshotUnavailable,
            "the page snapshot is no longer available",
        ));
    }
    let limit = request.page.limit;
    let after_key = after.as_ref().map(|(_, k)| (k[0].as_str(), k[1].as_str()));
    let heads = reads::list_panel_group_heads_at(&mut tx, watermark, &filter, after_key, limit + 1)
        .await
        .map_err(storage)?;
    let mut rows = Vec::with_capacity(heads.len());
    for (group, revision, at) in heads {
        let view = reads::fetch_panel_revision_view(&mut tx, &group, Some(&revision), watermark)
            .await
            .map_err(storage)?;
        rows.push((panel_dto(view)?, vec![at, group]));
    }
    build_page(rows, limit, QUERY, &filters, watermark)
}

/// `panel_group.membership.list`, ordered `ordinal ASC, sessionId ASC`.
///
/// # Errors
///
/// `panel_group.not_found`, `panel_group.revision_not_found`,
/// `pagination.cursor_invalid`, `validation.payload_too_large`, `internal.*`.
pub async fn panel_group_membership_list(
    pool: &SqlitePool,
    request: &PanelGroupRevisionPageRequest,
) -> Result<Page<PanelMembershipItem>, ContractError> {
    const QUERY: &str = "panel_group.membership.list";
    let filters = format!("{}|{}", request.panel_group_id.as_str(), request.revision_id.as_str());
    let after =
        decode_cursor(&request.page, QUERY, &filters, &[KeyPart::Ordinal, KeyPart::LegacyId])?;
    let mut tx = begin_read(pool).await?;
    let watermark = read_watermark(&mut tx, after.as_ref().map(|(w, _)| *w)).await?;
    let group = request.panel_group_id.as_str();
    if !reads::panel_group_exists(&mut tx, group, watermark).await.map_err(storage)? {
        return Err(blocking(ErrorCode::PanelGroupNotFound, "not found"));
    }
    reads::fetch_panel_revision_view(&mut tx, group, Some(request.revision_id.as_str()), watermark)
        .await
        .map_err(not_found(ErrorCode::PanelGroupRevisionNotFound))?;
    let after_ordinal = after.as_ref().map(|(_, k)| parse_ordinal(k)).transpose()?;
    let limit = request.page.limit;
    let members =
        reads::list_panel_members(&mut tx, request.revision_id.as_str(), after_ordinal, limit + 1)
            .await
            .map_err(storage)?;
    let rows = members
        .into_iter()
        .map(|(session, ordinal)| {
            let key = vec![ordinal.to_string(), session.clone()];
            Ok((
                PanelMembershipItem {
                    session_id: legacy_id(session, "sessionId")?,
                    ordinal: u32_of(ordinal, "ordinal")?,
                },
                key,
            ))
        })
        .collect::<Result<Vec<_>, ContractError>>()?;
    build_page(rows, limit, QUERY, &filters, watermark)
}

// ── mosaic ───────────────────────────────────────────────────────────────────

/// `mosaic.query`: the accepted head and an optional requested revision, both
/// read at one watermark in one transaction.
///
/// # Errors
///
/// `mosaic.not_found`, `mosaic.revision_not_found`, `internal.*`.
pub async fn mosaic_query(
    pool: &SqlitePool,
    request: &MosaicQueryRequest,
) -> Result<MosaicQueryResponse, ContractError> {
    let mut tx = begin_read(pool).await?;
    let watermark = read_watermark(&mut tx, None).await?;
    let mosaic = request.mosaic_id.as_str();
    let head = reads::fetch_mosaic_revision_view(&mut tx, mosaic, None, watermark)
        .await
        .map_err(not_found(ErrorCode::MosaicNotFound))?;
    let requested = match &request.revision_id {
        None => None,
        Some(rev) => Some(mosaic_dto(
            reads::fetch_mosaic_revision_view(&mut tx, mosaic, Some(rev.as_str()), watermark)
                .await
                .map_err(not_found(ErrorCode::MosaicRevisionNotFound))?,
        )?),
    };
    Ok(MosaicQueryResponse { accepted_head: mosaic_dto(head)?, requested_revision: requested })
}

/// Open a mosaic child list inside `tx`: `(watermark, revision row ID, last key)`.
async fn open_mosaic_list(
    tx: &mut Transaction<'static, Sqlite>,
    request: &MosaicRevisionPageRequest,
    query: &str,
    filters: &str,
    key: &[KeyPart],
) -> Result<(i64, i64, Option<Vec<String>>), ContractError> {
    let after = decode_cursor(&request.page, query, filters, key)?;
    let watermark = read_watermark(tx, after.as_ref().map(|(w, _)| *w)).await?;
    let mosaic = request.mosaic_id.as_str();
    if !reads::mosaic_exists(tx, mosaic, watermark).await.map_err(storage)? {
        return Err(blocking(ErrorCode::MosaicNotFound, "not found"));
    }
    let revision_row =
        reads::mosaic_revision_row_id(tx, mosaic, request.revision_id.as_str(), watermark)
            .await
            .map_err(not_found(ErrorCode::MosaicRevisionNotFound))?;
    Ok((watermark, revision_row, after.map(|(_, k)| k)))
}

fn revision_filters(request: &MosaicRevisionPageRequest) -> String {
    format!("{}|{}", request.mosaic_id.as_str(), request.revision_id.as_str())
}

/// `mosaic.panel.list`, ordered `ordinal ASC, panelRevisionId ASC, panelGroupId ASC`.
///
/// # Errors
///
/// `mosaic.not_found`, `mosaic.revision_not_found`, `pagination.cursor_invalid`,
/// `validation.payload_too_large`, `internal.*`.
pub async fn mosaic_panel_list(
    pool: &SqlitePool,
    request: &MosaicRevisionPageRequest,
) -> Result<Page<MosaicPanelItem>, ContractError> {
    const QUERY: &str = "mosaic.panel.list";
    let filters = revision_filters(request);
    let mut tx = begin_read(pool).await?;
    let (watermark, revision_row, key) = open_mosaic_list(
        &mut tx,
        request,
        QUERY,
        &filters,
        &[KeyPart::Ordinal, KeyPart::LegacyId, KeyPart::LegacyId],
    )
    .await?;
    let after = key.map(|k| parse_ordinal(&k)).transpose()?;
    let limit = request.page.limit;
    let panels = reads::list_mosaic_panels(&mut tx, revision_row, after, limit + 1)
        .await
        .map_err(storage)?;
    let rows = panels
        .into_iter()
        .map(|(group, revision, ordinal)| {
            let key = vec![ordinal.to_string(), revision.clone(), group.clone()];
            Ok((
                MosaicPanelItem {
                    panel_group_id: legacy_id(group, "panelGroupId")?,
                    panel_revision_id: legacy_id(revision, "panelRevisionId")?,
                    ordinal: u32_of(ordinal, "ordinal")?,
                },
                key,
            ))
        })
        .collect::<Result<Vec<_>, ContractError>>()?;
    build_page(rows, limit, QUERY, &filters, watermark)
}

/// Rotation intervals in microdegrees as contract degree ranges.
#[allow(clippy::cast_precision_loss)]
fn rotation_ranges(
    ranges: &[reads::RotationRange],
) -> Result<BoundedList<ContractRange<FiniteDecimal>, 16>, ContractError> {
    let field = "allowedResidualRotationRangesDeg";
    let items = ranges
        .iter()
        .map(|r| {
            Ok(ContractRange {
                min: decimal(r.lower_udeg as f64 / 1_000_000.0, field)?,
                max: decimal(r.upper_udeg as f64 / 1_000_000.0, field)?,
                min_inclusive: r.lower_inclusive,
                max_inclusive: r.upper_inclusive,
            })
        })
        .collect::<Result<Vec<_>, ContractError>>()?;
    BoundedList::try_new(items).map_err(|_| bad_value(field))
}

#[allow(clippy::cast_precision_loss)]
fn edge_dto(v: reads::MosaicEdgeView) -> Result<MosaicEdgeItem, ContractError> {
    let stale = v.invalidation_reason_code.is_some();
    let edge = MosaicEdgeRecord {
        edge_id: id(v.edge_id, "edgeId")?,
        left_panel_revision_id: legacy_id(v.left_panel_revision_id, "leftPanelRevisionId")?,
        right_panel_revision_id: legacy_id(v.right_panel_revision_id, "rightPanelRevisionId")?,
        overlap_percent: decimal(v.overlap_ppm as f64 / 10_000.0, "overlapPercent")?,
        residual_sky_rotation_deg: decimal(
            v.residual_orientation_udeg as f64 / 1_000_000.0,
            "residualSkyRotationDeg",
        )?,
        // These three come from the edge's `relation_evidence` envelope and
        // stay absent on an edge without one. An `unknown` geometry result
        // is not a yes or no, so it stays absent too.
        allowed_residual_rotation_ranges_deg: v
            .allowed_rotation_udeg
            .map(|ranges| rotation_ranges(&ranges))
            .transpose()?,
        parity_match: v.parity_match,
        acquisition_geometry_compatible: match v.acquisition_geometry.as_deref() {
            Some("compatible") => Some(true),
            Some("incompatible") => Some(false),
            _ => None,
        },
        evidence_id: opt_id(v.evidence_id, "evidenceId")?,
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

/// `mosaic.edge.list`, ordered `ordinal ASC, edgeId ASC`. Staleness is read at
/// the page watermark.
///
/// # Errors
///
/// `mosaic.not_found`, `mosaic.revision_not_found`, `pagination.cursor_invalid`,
/// `validation.payload_too_large`, `internal.*`.
pub async fn mosaic_edge_list(
    pool: &SqlitePool,
    request: &MosaicRevisionPageRequest,
) -> Result<Page<MosaicEdgeItem>, ContractError> {
    const QUERY: &str = "mosaic.edge.list";
    let filters = revision_filters(request);
    let mut tx = begin_read(pool).await?;
    let (watermark, revision_row, key) =
        open_mosaic_list(&mut tx, request, QUERY, &filters, &[KeyPart::Ordinal, KeyPart::Id])
            .await?;
    let after = key.map(|k| parse_ordinal(&k)).transpose()?;
    let limit = request.page.limit;
    let edges = reads::list_mosaic_edges(&mut tx, revision_row, after, limit + 1, watermark)
        .await
        .map_err(storage)?;
    let rows = edges
        .into_iter()
        .map(|e| {
            let key = vec![e.ordinal.to_string(), e.edge_id.clone()];
            Ok((edge_dto(e)?, key))
        })
        .collect::<Result<Vec<_>, ContractError>>()?;
    build_page(rows, limit, QUERY, &filters, watermark)
}

fn containment_refs(
    ids: Vec<String>,
    entity_type: &str,
) -> Result<BoundedList<ContainmentRef, 100>, ContractError> {
    let entity_type = safe_text(entity_type.to_owned(), "entityType")?;
    let refs = ids
        .into_iter()
        .map(|i| {
            Ok(ContainmentRef {
                entity_type: entity_type.clone(),
                entity_id: legacy_id(i, "entityId")?,
            })
        })
        .collect::<Result<Vec<_>, ContractError>>()?;
    BoundedList::try_new(refs).map_err(|_| bad_value("containmentRefs"))
}

/// `mosaic.object_evidence.list`, ordered `canonicalObjectId ASC`.
///
/// # Errors
///
/// `mosaic.not_found`, `mosaic.revision_not_found`, `pagination.cursor_invalid`,
/// `validation.payload_too_large`, `internal.*`.
pub async fn mosaic_object_evidence_list(
    pool: &SqlitePool,
    request: &MosaicRevisionPageRequest,
) -> Result<Page<MosaicObjectEvidenceItem>, ContractError> {
    const QUERY: &str = "mosaic.object_evidence.list";
    let filters = revision_filters(request);
    let mut tx = begin_read(pool).await?;
    let (watermark, revision_row, key) =
        open_mosaic_list(&mut tx, request, QUERY, &filters, &[KeyPart::Id]).await?;
    let after = key.map(|mut k| k.remove(0));
    let limit = request.page.limit;
    let objects =
        reads::list_mosaic_objects(&mut tx, revision_row, after.as_deref(), limit + 1, watermark)
            .await
            .map_err(storage)?;
    let rows = objects
        .into_iter()
        .map(|o| {
            let key = vec![o.canonical_object_id.clone()];
            Ok((
                MosaicObjectEvidenceItem {
                    canonical_object_id: id(o.canonical_object_id, "canonicalObjectId")?,
                    panel_containment_refs: containment_refs(
                        o.panel_revision_ids,
                        "panel_group_revision",
                    )?,
                    session_containment_refs: containment_refs(o.session_ids, "session")?,
                    coverage_state: if o.intersection_state == "full" {
                        CoverageState::Full
                    } else {
                        CoverageState::Partial
                    },
                },
                key,
            ))
        })
        .collect::<Result<Vec<_>, ContractError>>()?;
    build_page(rows, limit, QUERY, &filters, watermark)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn build_page_stops_before_the_response_budget_and_resumes_after_the_last_item() {
        // Each item is about 1.1 MB of JSON, so only three fit in 4 MiB less the
        // envelope reserve.
        let big = "x".repeat(1_100_000);
        let rows: Vec<(String, Vec<String>)> =
            (0..6).map(|i| (big.clone(), vec![i.to_string()])).collect();
        let page = build_page(rows, 5, "q", "f", 7).unwrap();
        assert_eq!(page.items.len(), 3);
        let cursor = page.next_cursor.expect("more items remain");
        let req = PageRequest::try_new(Some(cursor), 5).unwrap();
        let (watermark, key) = decode_cursor(&req, "q", "f", &[KeyPart::Ordinal]).unwrap().unwrap();
        assert_eq!((watermark, key), (7, vec!["2".to_owned()]));
    }

    #[test]
    fn build_page_rejects_a_single_item_over_the_budget() {
        let huge = "x".repeat(5_000_000);
        let err = build_page(vec![(huge, vec!["0".to_owned()])], 1, "q", "f", 1).unwrap_err();
        assert_eq!(err.code, ErrorCode::ValidationPayloadTooLarge);
    }

    #[test]
    fn decode_cursor_checks_the_typed_sort_key() {
        let cursor = encode_cursor("q", "f", 1, &["not-a-number".to_owned()]).unwrap();
        let req = PageRequest::try_new(Some(cursor), 1).unwrap();
        let err = decode_cursor(&req, "q", "f", &[KeyPart::Ordinal]).unwrap_err();
        assert_eq!(err.code, ErrorCode::PaginationCursorInvalid);
    }
}

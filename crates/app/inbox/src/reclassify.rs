// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! `inbox.reclassify` use case (spec 005, T-ReclassifyImpl).
//!
//! Writes `manual_override` to `InboxClassificationEvidence` rows, re-runs
//! aggregation, and returns the updated classification type plus count of
//! remaining unclassified files.
//!
//! Spec 041 T068 adds `reclassify_v2`: field-agnostic + bulk reclassify
//! operating at source-group scope with re-split via `materialize_sub_items`.
//!
//! Reclassification is NOT permitted while a plan is open (Ref: E1 variant).
#![allow(clippy::doc_markdown)]

use std::collections::HashMap;

use metadata_core;
use persistence_inbox::repositories::inbox::{self as inbox_repo};
use persistence_inbox::repositories::q_inbox;
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::{classify, property_registry};
use app_core_errors::db_internal_ctx;
use contracts_core::error_code::ErrorCode;
use contracts_core::{ContractError, ErrorSeverity};

// ── Request / Response ────────────────────────────────────────────────────────

#[derive(Clone, Debug, Default)]
pub struct ReclassifyOverride {
    pub file_path: String,
    /// Frame-type override.  Empty string means "no type override" and maps to
    /// `None` on the evidence row (leave existing `manual_override` unchanged).
    pub frame_type: String,
    /// Non-type overrides (spec 041 US3 / R-4).  All default to `None`.
    pub filter: Option<String>,
    pub exposure_s: Option<f64>,
    pub binning: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ReclassifyRequest {
    pub inbox_item_id: String,
    pub overrides: Vec<ReclassifyOverride>,
}

#[derive(Clone, Debug)]
pub struct ReclassifyResponse {
    pub inbox_item_id: String,
    pub updated_type: String,
    pub frame_type: Option<String>,
    pub remaining_unclassified: usize,
    pub applied_count: usize,
}

// ── reclassify ────────────────────────────────────────────────────────────────

/// Apply manual frame-type overrides and re-aggregate the classification.
///
/// # Errors
///
/// - `inbox.item.not_found` — item does not exist.
/// - `inbox.has.open.plan` — reclassification blocked by an open plan.
/// - `file.not_found` — one or more file paths don't match evidence rows.
#[allow(clippy::too_many_lines)] // sequential reclassify pipeline reads clearer inline
pub async fn reclassify(
    pool: &SqlitePool,
    req: ReclassifyRequest,
) -> Result<ReclassifyResponse, ContractError> {
    // 1. Verify item exists
    let item = inbox_repo::get_inbox_item(pool, &req.inbox_item_id).await.map_err(|_| {
        ContractError::new(
            ErrorCode::InboxItemNotFound,
            format!("InboxItem not found: {}", req.inbox_item_id),
            ErrorSeverity::Blocking,
            false,
        )
    })?;

    // 2. Block if open plan exists (Ref: E1)
    if inbox_repo::get_plan_link(pool, &req.inbox_item_id).await.unwrap_or(None).is_some() {
        return Err(ContractError::new(
            ErrorCode::InboxHasOpenPlan,
            "Reclassification is not permitted while a plan is open.",
            ErrorSeverity::Blocking,
            false,
        ));
    }

    // 3. Validate file paths exist in evidence
    let evidence = inbox_repo::list_evidence(pool, &req.inbox_item_id)
        .await
        .map_err(|e| db_internal_ctx(e, "list inbox evidence"))?;

    let known_paths: std::collections::HashSet<&str> =
        evidence.iter().map(|ev| ev.relative_file_path.as_str()).collect();

    let missing: Vec<&str> = req
        .overrides
        .iter()
        .map(|o| o.file_path.as_str())
        .filter(|p| !known_paths.contains(p))
        .collect();

    if !missing.is_empty() {
        return Err(ContractError::new(
            ErrorCode::FileNotFound,
            format!("File paths not found in evidence: {missing:?}"),
            ErrorSeverity::Blocking,
            false,
        ));
    }

    // 4. Apply overrides
    let mut applied_count = 0usize;
    for o in &req.overrides {
        // Empty frame_type string = "no type override" → pass None so the
        // existing manual_override column is left unchanged (COALESCE).
        let frame_type_opt =
            if o.frame_type.is_empty() { None } else { Some(o.frame_type.as_str()) };
        let updated = inbox_repo::set_overrides(
            pool,
            &req.inbox_item_id,
            &o.file_path,
            frame_type_opt,
            o.filter.as_deref(),
            o.exposure_s,
            o.binning.as_deref(),
        )
        .await
        .map_err(|e| db_internal_ctx(e, "set evidence overrides"))?;
        if updated {
            applied_count += 1;
        }
    }

    // spec 041 US2/T016: per-file `inbox_file_metadata` rows are NOT rewritten
    // here. Reclassify carries no root path and cannot re-read file headers, so
    // the extracted header values persisted at classify time remain authoritative
    // for the (unchanged) files. Override values (frame type / filter / exposure /
    // binning) live on the evidence row and are assembled into the metadata DTO
    // by `get_inbox_item_metadata`; `override_stale` (size/mtime drift, R-4) is
    // computed there. Clearing the table without re-extraction would destroy
    // valid header data, so we deliberately leave it intact.

    // 5. Re-aggregate: re-load all evidence (overrides now set)
    let updated_evidence = inbox_repo::list_evidence(pool, &req.inbox_item_id)
        .await
        .map_err(|e| db_internal_ctx(e, "list inbox evidence"))?;

    let (frame_types, remaining_unclassified) = aggregate_frame_types(&updated_evidence);

    // DB values (migration 0049 CHECK): 'classified' / 'unclassified'.
    // API values (stable frontend vocabulary): 'single_type' / 'unclassified'.
    //
    // Spec 058 T035 retires 'mixed' here as well as in `classify`. This arm was
    // missed by the first pass, and it is why a needs-review item resolved into
    // two frame types still reported `mixed` after the classify-side change:
    // the label survived on the reclassify path alone.
    let (mut db_result, mut updated_type, mut single_frame_type) = match frame_types.len() {
        1 => ("classified".to_owned(), "single_type".to_owned(), frame_types.into_iter().next()),
        // Zero resolved types and two-or-more are the same answer: not one
        // thing, therefore not confirmable.
        _ => ("unclassified".to_owned(), "unclassified".to_owned(), None),
    };

    // issue #711 Instance B: an item still flagged `needs_review` must not be
    // reported classified from frame-type agreement alone. `inbox_confirm`
    // gates on `inbox_items.needs_review` directly, and the frame-type
    // aggregation above
    // only tracks whether overrides agree on ONE type — not whether every
    // mandatory attribute (filter/exposureS/gain/target) is now actually
    // present. Left unchecked, the cached classification (and hence
    // `inbox.classify`/the detail panel) can flip to "single_type" while the
    // list row and `inbox_confirm` still correctly see needs-review,
    // producing the exact list/detail disagreement #711 reports. Re-check
    // against the same mandatory-attribute gate `materialize_sub_items` uses
    // before promoting a row, and downgrade the result when it fails.
    // Scoped to items already flagged needs-review — an unflagged item's
    // reclassify aggregation is unaffected (issue #724 precedent).
    let mut needs_review_resolved_ft: Option<metadata_core::FrameType> = None;
    if item.needs_review != 0 {
        match single_frame_type.as_deref().and_then(metadata_core::FrameType::from_str_ci) {
            Some(ft)
                if mandatory_attrs_present(pool, &req.inbox_item_id, ft, &updated_evidence)
                    .await =>
            {
                needs_review_resolved_ft = Some(ft);
            }
            _ => {
                "unclassified".clone_into(&mut db_result);
                "unclassified".clone_into(&mut updated_type);
                single_frame_type = None;
            }
        }
    }

    // 6. Update persisted classification
    inbox_repo::upsert_classification(
        pool,
        &persistence_inbox::repositories::inbox::UpsertClassification {
            inbox_item_id: &req.inbox_item_id,
            result: &db_result,
            frame_type: single_frame_type.as_deref(),
            content_signature: item.content_signature.as_deref().unwrap_or(""),
            unclassified_file_count: i64::try_from(remaining_unclassified).unwrap_or(i64::MAX),
        },
    )
    .await
    .map_err(|e| db_internal_ctx(e, "upsert inbox classification"))?;

    // 6b. Resolve the item out of needs-review now that the check above
    // (issue #724) confirmed every mandatory attribute is supplied.
    //
    // Spec 058 T006: this goes through the same materialisation upsert every
    // other write path uses, so `frame_type`, `needs_review` and
    // `state = 'classified'` land in ONE statement (FR-029 — no observable
    // moment where the row reports classified without a frame type). The
    // synthetic `type=<ft>·resolved=<id>` key that the old in-place UPDATE
    // wrote is gone rather than replaced: the item keeps its classification
    // identity, and `ON CONFLICT(root_id, relative_path, group_key)` converges
    // it onto any sibling already holding that identity, because two rows
    // sharing a classification identity in one folder ARE the same item.
    //
    // The write PROPAGATES rather than `.ok()`s: #1376 established that
    // discarding it lets a SQLITE_BUSY or full disk return a success response
    // describing state that was never saved. That fix landed on main against
    // `clear_needs_review_sentinel`, which 058 replaced with this upsert —
    // the reasoning carries over unchanged.
    if let Some(ft) = needs_review_resolved_ft {
        if let Some(source_group_id) = item.source_group_id.as_deref() {
            inbox_repo::upsert_inbox_sub_item(
                pool,
                &persistence_inbox::repositories::inbox::UpsertInboxSubItem {
                    id: &item.id,
                    root_id: &item.root_id,
                    relative_path: &item.relative_path,
                    source_group_id,
                    group_key: &item.group_key,
                    group_label: item.group_label.as_deref().unwrap_or_default(),
                    frame_type: Some(ft.as_str()),
                    content_signature: item.content_signature.as_deref().unwrap_or_default(),
                    file_count: item.file_count,
                    lane: &item.lane,
                    needs_review: false,
                },
            )
            .await
            .map_err(|e| db_internal_ctx(e, "resolve inbox item out of needs-review"))?;
        }
    }

    // 7. Rebuild breakdown rows so the next classify cache hit returns fresh
    //    counts and samples (fixes stale/empty breakdown after override apply).
    rebuild_breakdown_rows(pool, &req.inbox_item_id, &updated_evidence).await?;

    Ok(ReclassifyResponse {
        inbox_item_id: req.inbox_item_id,
        updated_type,
        frame_type: single_frame_type,
        remaining_unclassified,
        applied_count,
    })
}

// ── reclassify helpers ────────────────────────────────────────────────────────

/// Aggregate effective frame types and unclassified count from evidence rows.
///
/// Returns `(frame_types, remaining_unclassified)`.
fn aggregate_frame_types(
    evidence: &[persistence_inbox::repositories::inbox::InboxEvidenceRow],
) -> (std::collections::HashSet<String>, usize) {
    let mut frame_types: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut remaining_unclassified = 0usize;
    for ev in evidence {
        let effective = ev.manual_override.as_deref().or(ev.frame_type.as_deref());
        if let Some(ft) = effective {
            frame_types.insert(ft.to_owned());
        } else if ev.unclassified != 0 {
            remaining_unclassified += 1;
        }
    }
    (frame_types, remaining_unclassified)
}

/// Rebuild `inbox_classification_breakdown` rows from effective frame types in
/// evidence. Groups evidence by effective frame type and upserts one row per
/// type; destination_preview is left `None` (computed on the next
/// force-classify).
async fn rebuild_breakdown_rows(
    pool: &SqlitePool,
    inbox_item_id: &str,
    evidence: &[persistence_inbox::repositories::inbox::InboxEvidenceRow],
) -> Result<(), ContractError> {
    let mut groups: HashMap<String, Vec<String>> = HashMap::new();
    for ev in evidence {
        let effective = ev.manual_override.as_deref().or(ev.frame_type.as_deref());
        if let Some(ft) = effective {
            groups.entry(ft.to_owned()).or_default().push(ev.relative_file_path.clone());
        }
    }
    for (kind, paths) in &groups {
        let count = i64::try_from(paths.len()).unwrap_or(i64::MAX);
        let samples: Vec<&str> = paths.iter().take(10).map(String::as_str).collect();
        let sample_json = serde_json::to_string(&samples).unwrap_or_else(|_| "[]".to_owned());
        let row_id = Uuid::new_v4().to_string();
        inbox_repo::upsert_breakdown_row(
            pool,
            &row_id,
            inbox_item_id,
            kind,
            count,
            None,
            &sample_json,
        )
        .await
        .map_err(|e| db_internal_ctx(e, "upsert inbox breakdown row"))?;
    }
    Ok(())
}

// ── reclassify_v2 (T068 — field-agnostic + bulk + re-split) ──────────────────

/// Apply field-agnostic reclassify at source-group scope (spec 041 T068 / R-13).
///
/// # Overview
///
/// 1. Resolves the source group from `source_group_id` or `inbox_item_id`.
/// 2. Validates all property keys against the registry — rejects unknown or
///    non-overridable keys.
/// 3. Expands bulk entries (omitted `file_paths` = all files in the group).
/// 4. Applies per-file overrides: for each property,
///    - If the property is `frameType` (the one explicit-correction exception):
///      writes `manual_override` on the evidence row (always accepted, R-13).
///    - Otherwise (fill-missing-only): writes to `inbox_file_overrides` via
///      `set_file_override`. Header-present values in `inbox_file_metadata` are
///      NOT overwritten — index-only, never writes to files.
/// 5. Re-runs classification + grouping by calling `materialize_sub_items`
///    (the T066 stable API) to re-partition files and upsert sub-items.
/// 6. Returns the re-materialized sub-item list + `needs_review_count`.
///
/// # Errors
///
/// - `inbox.item.not_found` — neither source group nor item found.
/// - `inbox.has.open.plan` — one or more sub-items in the group have an open
///   plan (block all reclassify on the group, same as the v1 item-scope block).
/// - `file.not_found` — a path in `overrides` or `bulk.file_paths` is not
///   present in the group's evidence.
/// - `inbox.reclassify.unknown_property` — a property key is not in the registry.
/// - `inbox.reclassify.non_overridable_property` — a property key exists in the
///   registry but `overridable = false`.
#[allow(clippy::too_many_lines)] // sequential reclassify-v2 pipeline; splitting degrades clarity
pub async fn reclassify_v2(
    pool: &SqlitePool,
    req: contracts_core::inbox::InboxReclassifyV2Request,
) -> Result<contracts_core::inbox::InboxReclassifyV2Response, ContractError> {
    // ── 1. Resolve source group ───────────────────────────────────────────────

    let source_group_id =
        resolve_source_group_id(pool, req.source_group_id, req.inbox_item_id).await?;

    // ── 2. Block if any sub-item in the group has an open plan ────────────────

    let sub_item_ids = guard_no_open_plans(pool, &source_group_id).await?;

    // The group's revision before any record is read: the re-split's write
    // transaction checks it, so a classify that wrote the group meanwhile
    // makes this call `ClassificationStale` instead of deleting its child.
    let revision_before = super::classify::group_revision(pool, &source_group_id).await?;

    // Evidence now lives on whichever items are CURRENTLY authoritative for
    // this group's files. Once classify has split the group, each
    // materialized single-type sub-item (`group_key != ''`) carries its own
    // evidence/metadata (issue #755 CI fix — `materialize_sub_items` seeds it
    // so a later `inbox.classify(sub_id)` is a cache hit instead of silently
    // re-deriving from the raw header); the placeholder row (`group_key ==
    // ''`) is superseded at that point and its evidence duplicates the same
    // files, which would double-count `file_records` below. Falling back to
    // the full `sub_item_ids` set only matters pre-split (a legacy item, or
    // one that has never been classified yet).
    let materialized_sub_items = inbox_repo::list_inbox_sub_items(pool, &source_group_id)
        .await
        .map_err(|e| db_internal_ctx(e, "list materialized sub-items for source group"))?;
    let evidence_item_ids: Vec<String> = if materialized_sub_items.is_empty() {
        sub_item_ids.clone()
    } else {
        materialized_sub_items.into_iter().map(|row| row.id).collect()
    };

    // ── 3. Validate all property keys against the registry ───────────────────

    validate_registry_keys(&req.overrides, &req.bulk)?;

    // ── 4. Gather all evidence paths for the group ────────────────────────────

    let (path_to_item, file_identity) = gather_evidence_paths(pool, &evidence_item_ids).await?;
    let all_paths: std::collections::HashSet<&str> =
        path_to_item.keys().map(String::as_str).collect();

    // ── 5. Validate that all requested file paths exist in the group ──────────

    validate_v2_file_paths(&source_group_id, &all_paths, &req.overrides, &req.bulk)?;

    // ── 6. Expand bulk entries into per-file overrides ────────────────────────
    //
    // Bulk entries are appended AFTER per-file overrides; later entries
    // overwrite earlier ones for the same (file, key) pair. We collect into a
    // Vec<(file_path, property_key, json_value)> and process in order.

    let effective_overrides = expand_effective_overrides(&req.overrides, &req.bulk, &path_to_item);

    // ── 7. Stage overrides ────────────────────────────────────────────────────
    //
    // For `frameType`: `manual_override` on the evidence row (the one
    // explicit-correction exception, R-13) plus the durable override.
    //
    // For all other overridable properties: `inbox_file_overrides`.
    // Fill-missing-only semantics: the UI enforces this by not sending
    // overrides for header-present values; we do NOT re-read headers here
    // (no root path available). The contract states: "fills only
    // MISSING/unreadable properties — values present in the header are
    // read-only" (R-13 editing semantics). Index-only — never writes to user
    // files.
    //
    // The edits stay in memory until the re-split's write transaction has
    // checked the group revision and plan links, so a refused call
    // (`ClassificationStale`, `InboxHasOpenPlan`) leaves every saved
    // override as it was.

    let staged = stage_overrides(&effective_overrides, &path_to_item, &file_identity)?;

    // ── 8. Re-run classification + grouping via materialize_sub_items ─────────
    //
    // We call the T066 pub(crate) API directly. This re-partitions all files in
    // the source group into single-type sub-items (some flagged needs-review)
    // based on their current effective metadata (header + overrides). It upserts
    // inbox_items rows and updates child_count on the source group.
    //
    // We need: source group metadata (root_id, relative_path, lane) + the
    // file_records Vec that materialize_sub_items expects.

    // Fetch source group row for root_id / relative_path / lane.
    let (root_id, relative_path, lane) =
        fetch_source_group_for_resplit(pool, &source_group_id).await?;

    // Build file_records from persisted metadata (inbox_file_metadata), then
    // reconstruct the matching absolute paths from the request's root so
    // materialize_sub_items can hash each group's real files.
    //
    // materialize_sub_items uses file_paths only for per-sub-group content
    // signature computation (per-file sha2 hashes), positionally aligned with
    // file_records. Passing no paths does NOT yield an "empty" signature: it
    // yields folder_signature(vec![]) — sha256 of empty input, the fixed
    // constant e3b0c442…b855. Every re-split item in every library would then
    // carry that same value, so confirm.rs's TOCTOU guard would compare equal
    // unconditionally and never fire (spec 058 Q-5).

    // Load ALL generic overrides for the group once and index them by
    // (relative_file_path, property_key) → value. This covers every property
    // written via set_file_override (frameType, exposureS, gain, filter,
    // binning, temperatureC, offset, etc.) so they reach the grouping engine
    // even when no inbox_file_metadata row exists for a file.
    let all_overrides = inbox_repo::list_file_overrides_for_group(pool, &source_group_id)
        .await
        .map_err(|e| db_internal_ctx(e, "list file overrides for re-split"))?;

    // Index: (relative_file_path, property_key) → value string.
    // Values are stored as bare strings (numbers unquoted, strings unquoted)
    // because set_file_override / the reclassify_v2 pipeline strips JSON
    // quoting before writing: serde_json::Value::String(s) → s.clone(),
    // other → other.to_string() (so numbers like 300.0 and 100 are bare).
    // The staged edits are layered on top: they are what the write
    // transaction will store, in request order (last write wins).
    let mut overrides_index: HashMap<(&str, &str), &str> = all_overrides
        .iter()
        .map(|o| ((o.relative_file_path.as_str(), o.property_key.as_str()), o.value.as_str()))
        .collect();
    let mut staged_frame_types: HashMap<&str, &str> = HashMap::new();
    for o in &staged {
        overrides_index.insert((o.file_path.as_str(), o.key.as_str()), o.value.as_str());
        if o.key == "frameType" {
            staged_frame_types.insert(o.file_path.as_str(), o.value.as_str());
        }
    }

    // Collect all evidence (with overrides) across the group's CURRENT
    // authoritative items (`evidence_item_ids`) — see the doc comment above,
    // avoids re-counting the same file via both a superseded placeholder and
    // its materialized sub-item.
    // We need: (relative_file_path, effective_frame_type, raw_meta_opt)
    let mut file_records: Vec<(
        String,
        Option<metadata_core::FrameType>,
        Option<std::sync::Arc<metadata_core::RawFileMetadata>>,
    )> = Vec::new();

    for item_id in &evidence_item_ids {
        collect_file_records_for_item(
            pool,
            item_id,
            &overrides_index,
            &staged_frame_types,
            &mut file_records,
        )
        .await?;
    }

    // Absolute paths positionally aligned with `file_records`, so each group's
    // content_signature hashes its real files. `relative_file_path` is stored
    // root-relative (classify.rs strips the root prefix), so joining the root
    // reconstructs the original absolute path. Files that have moved or been
    // deleted since classify are skipped by `file_signature`, which changes the
    // group signature — exactly the staleness confirm must refuse to plan from.
    let root_abs = std::path::PathBuf::from(&req.root_absolute_path);
    let file_paths: Vec<std::path::PathBuf> =
        file_records.iter().map(|(rel, _, _)| root_abs.join(rel)).collect();

    super::classify::materialize_sub_items(
        pool,
        &revision_before,
        &source_group_id,
        &root_id,
        &relative_path,
        &lane,
        &file_paths,
        &file_records,
        &staged,
    )
    .await?;

    // ── 9. Read back the re-materialized sub-items and build response ──────────

    let sub_item_rows = inbox_repo::list_inbox_sub_items(pool, &source_group_id)
        .await
        .map_err(|e| db_internal_ctx(e, "list re-materialized sub-items"))?;

    let response = build_v2_response(source_group_id, &sub_item_rows, &file_records);
    Ok(response)
}

// ── Helpers ───────────────────────────────────────────────────────────────────

/// Parse the X component from a binning string like "2x2".
fn parse_binning_x(s: &str) -> Option<i64> {
    s.split('x').next().and_then(|p| p.trim().parse::<i64>().ok())
}

/// Parse the Y component from a binning string like "2x2".
fn parse_binning_y(s: &str) -> Option<i64> {
    s.split('x').nth(1).and_then(|p| p.trim().parse::<i64>().ok())
}

/// Resolve a `source_group_id` from either the direct field or an
/// `inbox_item_id` (spec 041 T068 / R-13, section 1).
async fn resolve_source_group_id(
    pool: &SqlitePool,
    source_group_id: Option<String>,
    inbox_item_id: Option<String>,
) -> Result<String, ContractError> {
    match (source_group_id, inbox_item_id) {
        (Some(sg), _) => {
            let exists = q_inbox::get_source_group_by_id(pool, &sg)
                .await
                .map_err(|e| db_internal_ctx(e, "look up source group"))?;
            if exists.is_none() {
                return Err(ContractError::new(
                    ErrorCode::InboxItemNotFound,
                    format!("Source group not found: {sg}"),
                    ErrorSeverity::Blocking,
                    false,
                ));
            }
            Ok(sg)
        }
        (None, Some(item_id)) => inbox_repo::get_source_group_id_for_item(pool, &item_id)
            .await
            .map_err(|e| db_internal_ctx(e, "look up source_group_id for item"))?
            .ok_or_else(|| {
                ContractError::new(
                    ErrorCode::InboxItemNotFound,
                    format!("InboxItem not found or has no source group: {item_id}"),
                    ErrorSeverity::Blocking,
                    false,
                )
            }),
        (None, None) => Err(ContractError::new(
            ErrorCode::InboxItemNotFound,
            "Either sourceGroupId or inboxItemId must be provided",
            ErrorSeverity::Blocking,
            false,
        )),
    }
}

/// List sub-item ids for a source group and return `InboxHasOpenPlan` if any
/// has an open plan (spec 041 T068 / R-13, section 2).
async fn guard_no_open_plans(
    pool: &SqlitePool,
    source_group_id: &str,
) -> Result<Vec<String>, ContractError> {
    let sub_item_ids = inbox_repo::list_item_ids_for_source_group(pool, source_group_id)
        .await
        .map_err(|e| db_internal_ctx(e, "list sub-items for source group"))?;

    for item_id in &sub_item_ids {
        if inbox_repo::get_plan_link(pool, item_id).await.unwrap_or(None).is_some() {
            return Err(ContractError::new(
                ErrorCode::InboxHasOpenPlan,
                "Reclassification is not permitted while a plan is open for any sub-item in this group.",
                ErrorSeverity::Blocking,
                false,
            ));
        }
    }
    Ok(sub_item_ids)
}

/// One override `reclassify_v2` saves, held in memory until the re-split's
/// write transaction has passed its checks.
#[derive(Debug)]
pub(crate) struct StagedOverride {
    item_id: String,
    file_path: String,
    key: String,
    value: String,
    size: Option<i64>,
    mtime: Option<String>,
}

/// Turn a flat list of `(file_path, property_key, json_value)` overrides
/// for a source group into writes (spec 041 T068, section 7). Writes
/// nothing: [`write_staged_overrides`] does, inside the re-split's write
/// transaction.
fn stage_overrides(
    effective_overrides: &[(String, String, serde_json::Value)],
    path_to_item: &HashMap<String, String>,
    file_identity: &HashMap<String, (Option<i64>, Option<String>)>,
) -> Result<Vec<StagedOverride>, ContractError> {
    let mut staged = Vec::with_capacity(effective_overrides.len());
    for (file_path, property_key, json_val) in effective_overrides {
        let item_id = path_to_item.get(file_path.as_str()).ok_or_else(|| {
            ContractError::new(
                ErrorCode::FileNotFound,
                format!("File path '{file_path}' not found in group during write phase"),
                ErrorSeverity::Blocking,
                false,
            )
        })?;
        let value = match (property_key.as_str(), json_val) {
            ("frameType", serde_json::Value::String(s)) if !s.is_empty() => s.clone(),
            // An empty or non-text frame type is no correction.
            ("frameType", _) => continue,
            (_, serde_json::Value::String(s)) => s.clone(),
            (_, other) => other.to_string(),
        };
        let (size, mtime) = file_identity.get(file_path.as_str()).cloned().unwrap_or((None, None));
        staged.push(StagedOverride {
            item_id: item_id.clone(),
            file_path: file_path.clone(),
            key: property_key.clone(),
            value,
            size,
            mtime,
        });
    }
    Ok(staged)
}

/// Save `staged` in the caller's transaction, in order.
///
/// `frameType` writes through the evidence row (`set_manual_override_reset_stale_conn`)
/// AND the durable group-keyed table (`set_file_override`) so it survives
/// evidence rebuilds (#854).  All other keys write only to `inbox_file_overrides`
/// (index-only, fill-missing semantics, R-13).
pub(crate) async fn write_staged_overrides(
    conn: &mut sqlx::SqliteConnection,
    source_group_id: &str,
    staged: &[StagedOverride],
) -> Result<(), ContractError> {
    for o in staged {
        if o.key == "frameType" {
            q_inbox::set_manual_override_reset_stale_conn(conn, &o.item_id, &o.file_path, &o.value)
                .await
                .map_err(|e| db_internal_ctx(e, "write frameType manual_override"))?;
        }
        inbox_repo::set_file_override_conn(
            conn,
            source_group_id,
            &o.file_path,
            &o.key,
            &o.value,
            o.size,
            o.mtime.as_deref(),
        )
        .await
        .map_err(|e| db_internal_ctx(e, "write file override"))?;
    }
    Ok(())
}

mod v2_helpers;
#[allow(clippy::wildcard_imports)]
use v2_helpers::*;

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests;

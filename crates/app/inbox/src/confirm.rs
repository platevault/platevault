// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! `inbox.confirm` use case — the single confirm path (spec 005, T027/T028).
//!
//! Spec 041 FR-050/T071: the legacy "split" action and its mixed per-type
//! confirm branch are removed. `inbox.classify`'s T066 materialization already
//! splits a folder into single-type sub-items before confirm ever sees them,
//! so every confirmable item carries exactly one classification result
//! ("classified") and one chosen destination `rootId`.
//!
//! Creates a reviewable Plan in `ready_for_review` via
//! `persistence_plans::repositories::plans`. File list comes from
//! `InboxClassificationEvidence` rows (not `InboxItem.fileCount` — Ref: A9).
//!
//! TOCTOU guard: verifies `content_signature` before creating the plan (Ref: A8).
//!
//! Destination resolution (spec 041 destination model): each file selects a
//! per-frame-type pattern via `settings::effective_pattern_for(frame_type,
//! is_master)` and resolves it with `patterns::resolve_pattern_str` over a
//! metadata bundle built from extracted `RawFileMetadata` (FITS/XISF headers).
//! A pattern's token set defines that type's path-load-bearing attributes
//! (FR-033); any token that falls back to its default (`missing_tokens`) blocks
//! plan generation with `inbox.missing_path_attributes` (US9). Inbox sources
//! move into a chosen library root (`select_destination_root`, US8); non-inbox
//! sources stay under their own root. A structural failure returns
//! `pattern.unset`.
//!
//! Equipment resolution (#1342): the `camera` token resolves its raw
//! `INSTRUME` string against the registered camera aliases, so one physical
//! camera spelled several ways by different capture programs resolves to one
//! destination directory. Resolution is read-only. Ingest deliberately does
//! **not** call `find_or_create_camera_by_alias`: that function registers one
//! camera per distinct spelling (`name = alias`, `aliases = [alias]`), so
//! running it over a batch would mint sibling cameras for the very spellings
//! the alias array exists to collapse. Growing the registry belongs to an
//! explicit user action over the unclaimed strings, not to a batch write
//! inferred during confirm.
#![allow(clippy::doc_markdown)]

use std::collections::BTreeMap;
use std::path::PathBuf;

use app_core_targets::metadata_cache::cached_extract;
use audit::bus::EventBus;
use audit::event_bus::{InventoryConfirmed, Source, TOPIC_INVENTORY_CONFIRMED};
use contracts_core::first_run::{OrganizationState, SourceKind};
use contracts_core::framing::{
    AttributionAppliedDto, ChosenAttributionDto, IngestionAttributionCandidateDto,
};
use contracts_core::lifecycle::PlanState;
use contracts_core::plans::ProvenanceEntry;
use contracts_core::settings::PatternPart as ContractPatternPart;
use metadata_core::v1_normalization_table;
use patterns::{classify_frame, resolve_pattern_str, FrameTypeClass, MetadataBundle, PatternPart};
use persistence_core::DbError;
use persistence_inbox::repositories::inbox::{self as inbox_repo};
use persistence_lifecycle::repositories::first_run as first_run_repo;
use persistence_lifecycle::repositories::settings as settings_repo;
use persistence_plans::repositories::plans as plans_repo;
use serde_json::json;
use sqlx::SqlitePool;
use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;

use app_core_errors::db_internal_ctx;
use contracts_core::error_code::ErrorCode;
use contracts_core::{ContractError, ErrorSeverity};

use crate::attribution;

// ── Request / Response ────────────────────────────────────────────────────────

#[derive(Clone, Debug)]
pub struct ConfirmRequest {
    pub inbox_item_id: String,
    /// Folder content_signature from the most recent classify response (Ref: A8).
    pub content_signature: String,
    /// Required when plan includes destructive items.
    pub destructive_destination: Option<String>,
    /// Absolute path to the inbox root on disk (needed to resolve file paths
    /// to read FITS/XISF headers for the metadata bundle).
    pub root_absolute_path: PathBuf,
    /// Caller-selected destination library root (spec 041 US8/FR-029). Only
    /// consulted for inbox sources whose frame-type category has >1 candidate
    /// root; ignored otherwise.
    pub root_id: Option<String>,
    /// Attribution apply-path (spec 008 Q27, F-Framing-10, FR-022) — additive.
    /// The user's pick from a prior `attribution_candidates` list. Only
    /// meaningful for light-frame items (`attribution.not_light_frame`
    /// otherwise); omitting it leaves the confirmed session's framing
    /// membership unset.
    pub chosen_attribution: Option<ChosenAttributionDto>,
}

#[derive(Clone, Debug)]
pub struct ConfirmResponse {
    pub plan_id: String,
    pub plan_state: String,
    pub items_total: usize,
    /// Always `false` since spec 041 (US4): masters no longer register at
    /// confirm time. Registration is relocated to plan-apply completion
    /// (`plan_listener`), so confirming a master now produces a reviewable plan
    /// like any other item. The field is retained for DTO compatibility.
    pub registered_as_master: bool,
    /// Organization state of the source owning this inbox item (spec 041 R-7).
    pub organization_state: OrganizationState,
    /// Number of `move` plan items produced (unorganized provenance).
    pub move_count: usize,
    /// Number of `catalogue` plan items produced (organized provenance).
    pub catalogue_count: usize,
    /// Per-action absolute destination previews (spec 041 US8/FR-031).
    pub destinations: Vec<ResolvedDestination>,
    /// Inbox-confirm attribution pass (spec 008 Q27, F-Framing-5, FR-019).
    /// Ranked suggestions for where this item's light session belongs — a
    /// suggestion surface only, never auto-applied. Empty for non-light items
    /// or when no candidate matched.
    pub attribution_candidates: Vec<IngestionAttributionCandidateDto>,
    /// Present when the request carried a `chosen_attribution` that was
    /// successfully applied (F-Framing-10/6).
    pub attribution_applied: Option<AttributionAppliedDto>,
}

/// One resolved per-file destination (spec 041 US8/FR-031). The absolute path
/// is `root_path + "/" + to_relative_path`, computed for display only — the
/// plan_items table stores `to_root_id` + `to_relative_path`, not the absolute.
#[derive(Clone, Debug)]
pub struct ResolvedDestination {
    pub from_path: String,
    pub to_relative_path: String,
    pub to_absolute_path: String,
    pub to_root_id: String,
    pub action: &'static str,
}

// ── confirm ───────────────────────────────────────────────────────────────────

/// Generate a reviewable plan for an inbox item.
///
/// # Errors
///
/// - `inbox.item.not_found` — item does not exist or has no classification,
///   is a master row an earlier scan stored under an old path that names a
///   different frame (the row is removed), or is gone by the time its plan is
///   opened. No plan is left in the last two cases.
/// - `inbox.has.open.plan` — an open plan already exists.
/// - `classification.ambiguous` — action/classification mismatch or no classified files.
/// - `classification.stale` — signature drift detected.
/// - `pattern.unset` — naming pattern is unset or fails to resolve required tokens.
/// - `inbox.destination_collision` — two files resolve onto one destination path.
/// - `attribution.not_light_frame` — `chosen_attribution` was supplied for a
///   non-light item (spec 008 Q27 F-Framing-10).
/// - `attribution.geometry_unavailable` — `chosen_attribution` requires
///   creating a new framing, but this item has no staged pointing/rotation.
/// - `plan.invalid_state` — the draft plan left `draft` (the user discarded
///   it) before confirm opened it for review; it stays as it is and the item
///   stays unconfirmed.
///
/// A refused or failed confirm leaves nothing of `chosen_attribution`: the
/// pick is written in the transaction that opens the plan.
#[allow(clippy::too_many_lines)]
pub async fn confirm(
    pool: &SqlitePool,
    bus: &EventBus,
    req: ConfirmRequest,
) -> Result<ConfirmResponse, ContractError> {
    // 1. Load item
    let item = inbox_repo::get_inbox_item(pool, &req.inbox_item_id).await.map_err(|_| {
        ContractError::new(
            ErrorCode::InboxItemNotFound,
            format!("InboxItem not found: {}", req.inbox_item_id),
            ErrorSeverity::Blocking,
            false,
        )
    })?;

    // bd astro-plan-3pvvc: a master row an earlier scan stored under the old
    // backslash text, whose path names a frame that is not a master, would
    // plan that other frame. The scan retires such a row unless a plan links
    // it, and the link can go away later (cancel, discard, a failed apply), so
    // check again here, at the step that plans. A scan can still make the row
    // stale after this check, so `open_plan_for_review` checks once more in
    // the transaction that links the plan; checking here as well spares the
    // work below for a row already stale.
    if item.is_master_item != 0
        && crate::legacy_rows::retire_stale_master(pool, &item.id)
            .await
            .map_err(|e| db_internal_ctx(e, "retire stale old-text master"))?
    {
        return Err(stale_master_removed(&item.id));
    }

    // Master metadata carry-to-apply (spec 041 US4/T031): the calibration
    // master fields (`is_master_item`, `master_frame_type`, `master_exposure_s`,
    // `master_filter`) already live on the `inbox_items` row. We deliberately do
    // NOT stamp them onto the plan or plan items here. At apply completion the
    // plan listener reloads the inbox item via the `inbox_plan_links` row and
    // reads these fields directly to register the master (calibration_session +
    // calibration_fingerprint). This is the lowest-risk mechanism — no new
    // columns, no plan-item provenance encoding — and keeps masters on the exact
    // same move/catalogue plan path as every other item (Constitution §II).

    // 2–7. Pre-flight guards: no open plan, not needs-review, classification
    //      exists and is "classified", content signature fresh.
    let classification =
        check_confirm_preflight(pool, &req.inbox_item_id, &req.content_signature, &item).await?;

    // 9. Enumerate files from evidence (Ref: A9) — NOT from file_count
    let evidence_rows = inbox_repo::list_evidence(pool, &req.inbox_item_id)
        .await
        .map_err(|e| db_internal_ctx(e, "list inbox evidence"))?;

    // Only include files that have a frame type (classified or manually overridden)
    let plan_files: Vec<&persistence_inbox::repositories::inbox::InboxEvidenceRow> =
        evidence_rows.iter().filter(|ev| effective_frame_type(ev).is_some()).collect();

    if plan_files.is_empty() {
        return Err(ContractError::new(
            ErrorCode::ClassificationAmbiguous,
            "No classified files found. Re-classify or reclassify unclassified files.",
            ErrorSeverity::Blocking,
            false,
        ));
    }

    // 9b. Attribution pass (spec 008 Q27, F-Framing-5, FR-019) — the first
    // pre-ingest pass at the confirm gate.
    let is_light_item = evidence_is_light(&evidence_rows);

    if req.chosen_attribution.is_some() && !is_light_item {
        return Err(ContractError::new(
            ErrorCode::AttributionNotLightFrame,
            "chosen_attribution only applies to light-frame items.",
            ErrorSeverity::Blocking,
            false,
        ));
    }

    // `item_geometry` settles the attribution pick once the gates below pass (8f).
    let (item_geometry, attribution_candidates) =
        compute_attribution_candidates(pool, &req.inbox_item_id, is_light_item).await;

    // Spec 041 FR-050/T071: per-type action grouping is retired along with the
    // "split" action — a confirmable item is single-type (classification.result
    // == "classified"), so no frame-type sort is needed. `list_evidence` already
    // orders rows by `relative_file_path`, which is deterministic order enough.

    // 8a. Look up the owning source's organization state (spec 041 US4, R-7).
    //
    // `Organized`   → catalogue-in-place (record where the file already is; no
    //                 filesystem move; from_path == to_path == current path).
    // `Unorganized` → move to the pattern-resolved destination.
    //
    // An inbox item shares one root, so this is uniform in practice; the loop
    // below still decides per file so it composes with future mixed-provenance
    // cases (R-8) without special-casing.
    let org_state = persistence_lifecycle::repositories::first_run::get_source_organization_state(
        pool,
        &item.root_id,
    )
    .await
    .map_err(|e| db_internal_ctx(e, "get source organization state"))?
    .unwrap_or(OrganizationState::Unorganized);

    // 8b. Destination-root resolution (spec 041 US8/FR-027–FR-031).
    //
    // Load the full source list once; both the inbox-source check and the
    // root-path map for FR-031 absolute previews draw from it.
    let sources = first_run_repo::list_sources(pool).await.map_err(|e| {
        ContractError::new(ErrorCode::InternalDatabase, e.to_string(), ErrorSeverity::Fatal, true)
    })?;
    let source_kind = sources.iter().find(|s| s.source_id == item.root_id).map(|s| s.kind);
    let item_is_inbox_source = source_kind == Some(SourceKind::Inbox);

    // 8c. Resolve destination paths for each file via its per-type pattern
    // (spec 041 T052/FR-026a). Collect per-file resolution rows. `action` is
    // "catalogue" for organized provenance, "move" otherwise.
    //
    // `resolve_pattern_str` returns `Ok(ResolveResult)` whose `missing_tokens`
    // lists every token that fell back to a registry default. Because a per-type
    // pattern's token set defines that type's path-load-bearing attributes
    // (FR-033), a non-empty `missing_tokens` IS the missing-attribute set — the
    // US9 gate (T056) is derived from it rather than a separate matrix. A hard
    // `Err(ResolveError)` signals a structural failure (traversal, length cap).
    let norm_table = v1_normalization_table();
    // Loaded once per confirm, not per file: the whole registry is small and
    // the resolve below runs for every plan file. Equipment being unreadable
    // degrades to raw header strings rather than failing the confirm.
    let cameras = app_core_calibration::equipment::list_cameras(pool).await.unwrap_or_default();

    let ctx = ResolveFilesCtx {
        root_absolute_path: &req.root_absolute_path,
        norm_table: &norm_table,
        cameras: &cameras,
        org_state,
        item_root_id: &item.root_id,
        item_is_inbox_source,
        selected_root_id: req.root_id.as_deref(),
    };
    let (resolved_items, missing_by_file) =
        resolve_per_file_plan_items(pool, &plan_files, &ctx).await?;

    // 8d. US9 gate: reject if any file is missing a path-load-bearing attribute.
    reject_if_missing_path_attrs(&missing_by_file)?;

    // 8e. Self-collision gate: refuse before any plan row exists.
    reject_if_destinations_collide(&resolved_items)?;

    // 8f. Attribution pick (spec 008 Q27, F-Framing-10/6, FR-022): check it
    // against the database and settle the framing/project it creates before
    // any plan row exists, so a pick naming a missing framing or project, or
    // needing geometry the item lacks, leaves no plan behind. Its writes wait
    // for the transaction that opens the plan (steps 12 to 14).
    let attribution = match (&item_geometry, &req.chosen_attribution) {
        (Some(geometry), Some(chosen)) => {
            attribution::resolve_chosen_attribution(pool, geometry, chosen).await?
        }
        _ => None,
    };

    // 10. Build the plan.
    // A move-only split is non-destructive from the user perspective but the
    // plans table CHECK constraint only accepts the canonical 'archive' | 'trash'
    // vocabulary (spec 033, migration 0040). Anything else (incl. the legacy
    // 'os_trash' / 'none') falls back to 'archive' so confirm can never schedule
    // a permanent delete without a recoverable step.
    let destructive_dest = req
        .destructive_destination
        .as_deref()
        .filter(|s| matches!(*s, "archive" | "trash"))
        .unwrap_or("archive");

    let plan_id = Uuid::new_v4().to_string();
    let title = format!("Inbox confirm: {} ({})", item.relative_path, classification.result);

    let insert_plan = plans_repo::InsertPlan {
        id: &plan_id,
        title: &title,
        origin: "inbox",
        origin_path: Some(&item.relative_path),
        // "split" is the stable `plans.plan_type` CHECK-constrained category for
        // every inbox-confirm-origin plan (see `crates/app/core/src/plans.rs`
        // `parse_plan_type` and `plan_listener.rs`); it predates and is
        // unrelated to the removed per-request "split" action, so FR-050/T071
        // does not touch it.
        plan_type: "split",
        destructive_destination: destructive_dest,
        parent_plan_id: None,
        total_bytes_required: 0,
    };

    plans_repo::insert_plan(pool, &insert_plan)
        .await
        .map_err(|e| db_internal_ctx(e, "insert plan"))?;

    // Map destination root id → absolute path for the FR-031 absolute preview.
    // (Catalogue actions and non-inbox moves keep their own root; inbox moves
    // use the chosen library root resolved above.)
    let root_paths: std::collections::HashMap<String, String> =
        sources.into_iter().map(|s| (s.source_id, s.path)).collect();

    // 11. Insert plan items — one per classified file, with resolved
    // destinations and per-item destination root (spec 041 US8/FR-027–FR-031).
    let items_total = resolved_items.len();
    let (move_count, catalogue_count, destinations) =
        insert_plan_items_batch(pool, &plan_id, &item.root_id, &resolved_items, &root_paths)
            .await?;

    // 12-14. Move the plan to ready_for_review, write the attribution pick,
    // link the plan and mark the item `plan_open`, in the transaction that
    // checks the item can still be planned.
    //
    // The pick is written in that transaction, not before or after it.
    // Frame-to-framing attribution is a Tier-1 record (Constitution V) that
    // the filesystem cannot re-derive, so a plan opens only with the pick
    // recorded, or the frames could move with the user's decision missing.
    // And a confirm refused there must leave none of the pick's framing,
    // project, reopen or audit row behind (bd astro-plan-ri2e2).
    let written = open_plan_for_review(pool, &item, &plan_id, attribution).await?;

    // 15. Publish the pick's events, then `inventory.confirmed` (best-effort:
    //     the durable writes above already succeeded, and a bus failure must
    //     not surface as Fatal).
    let attribution_applied = match written {
        Some(written) => Some(written.publish(bus).await),
        None => None,
    };
    publish_inventory_confirmed(bus, &req.inbox_item_id, &plan_id).await;

    Ok(ConfirmResponse {
        plan_id,
        plan_state: PlanState::ReadyForReview.as_str().to_owned(),
        items_total,
        // spec 041 US4: masters no longer register at confirm; registration is
        // relocated to plan-apply completion. Always false now.
        registered_as_master: false,
        organization_state: org_state,
        move_count,
        catalogue_count,
        destinations,
        attribution_candidates,
        attribution_applied,
    })
}

// ── Helpers ───────────────────────────────────────────────────────────────────

/// The refusal for a master row an earlier scan stored under the old
/// backslash text, whose path names a frame that is not a master: the row
/// has just been removed (bd astro-plan-3pvvc).
fn stale_master_removed(inbox_item_id: &str) -> ContractError {
    ContractError::new(
        ErrorCode::InboxItemNotFound,
        format!(
            "InboxItem {inbox_item_id} was stored under an old path that names a different \
             frame; it has been removed"
        ),
        ErrorSeverity::Blocking,
        false,
    )
}

/// Steps 12-14: move the draft plan `plan_id` to `ready_for_review`, write
/// the attribution `pick` on it, link `item` to it and mark the item
/// `plan_open`, in one write transaction, so an item is never left off
/// `plan_open` while its plan and link stand (#1101).
///
/// bd astro-plan-br8hr: the stale-master check at the top of [`confirm`]
/// commits on its own, and a scan can commit between it and this step. The
/// scan stores the master row under the file's own backslash text, which
/// makes the old-text row stale, and when it reads the frame at the old path
/// it deletes that row itself. So this transaction runs the check again, and
/// needs the item's row to still be there, before it opens the plan. When
/// either fails it deletes the draft plan with its items, and confirm is
/// refused: no plan is left for a row that is stale or gone. Once the link
/// commits, neither the scan nor the check deletes the row.
///
/// The plan itself may have left `draft` meanwhile: the user can discard the
/// draft from the plan list. It moves to `ready_for_review` only from
/// `draft`; otherwise the transaction rolls back, so the item stays
/// unconfirmed and the discarded plan stays discarded, and confirm is refused.
///
/// bd astro-plan-ri2e2: the pick is written after those checks, in this
/// transaction, so a refusal comes before any of its writes, and a failure
/// after them (the link, the commit) rolls them back with the plan's opening.
/// Either way no framing or project of the pick is left without frames, no
/// completed project stays reopened, and no audit row names a plan that is
/// gone or discarded. The returned [`attribution::WrittenAttribution`]
/// carries the pick's events, for the caller to publish now that the plan
/// is committed.
///
/// `BEGIN IMMEDIATE` takes the write lock before the first statement, so a
/// scan or the plan listener holding it makes this wait for `busy_timeout`
/// instead of failing on a read snapshot it cannot upgrade. Every statement
/// runs on the transaction's own connection, so it never waits on the lock
/// it holds.
async fn open_plan_for_review(
    pool: &SqlitePool,
    item: &inbox_repo::InboxItemRow,
    plan_id: &str,
    pick: Option<attribution::PendingAttribution>,
) -> Result<Option<attribution::WrittenAttribution>, ContractError> {
    let mut tx = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|e| db_internal_ctx(e, "begin opening the plan"))?;
    let refusal = if item.is_master_item != 0
        && crate::legacy_rows::retire_stale_master_conn(&mut tx, &item.id)
            .await
            .map_err(|e| db_internal_ctx(e, "retire stale old-text master"))?
    {
        Some(stale_master_removed(&item.id))
    } else {
        match inbox_repo::update_inbox_item_state_conn(&mut tx, &item.id, "plan_open").await {
            Ok(()) => None,
            Err(DbError::NotFound(_)) => Some(ContractError::new(
                ErrorCode::InboxItemNotFound,
                format!("InboxItem {} was removed while it was being confirmed", item.id),
                ErrorSeverity::Blocking,
                false,
            )),
            Err(e) => return Err(db_internal_ctx(e, "mark inbox item plan_open")),
        }
    };
    if let Some(err) = refusal {
        plans_repo::delete_draft_plan_conn(&mut tx, plan_id)
            .await
            .map_err(|e| db_internal_ctx(e, "delete the refused draft plan"))?;
        tx.commit().await.map_err(|e| db_internal_ctx(e, "commit the refused plan"))?;
        return Err(err);
    }
    if !plans_repo::set_ready_for_review_conn(&mut tx, plan_id)
        .await
        .map_err(|e| db_internal_ctx(e, "transition plan to ready_for_review"))?
    {
        tx.rollback().await.map_err(|e| db_internal_ctx(e, "roll back opening the plan"))?;
        return Err(ContractError::new(
            ErrorCode::PlanInvalidState,
            format!(
                "Plan {plan_id} left draft while InboxItem {} was being confirmed; \
                 it was not opened for review",
                item.id
            ),
            ErrorSeverity::Blocking,
            false,
        ));
    }
    let written = match pick {
        Some(pick) => Some(pick.write(&mut tx, plan_id).await?),
        None => None,
    };
    inbox_repo::insert_plan_link_conn(&mut tx, &item.id, plan_id)
        .await
        .map_err(|e| db_internal_ctx(e, "insert plan link"))?;
    tx.commit().await.map_err(|e| db_internal_ctx(e, "commit the opened plan"))?;
    Ok(written)
}

#[allow(clippy::redundant_pub_crate)]
mod resolve;
#[allow(clippy::wildcard_imports)]
use resolve::*;
#[allow(clippy::redundant_pub_crate)]
mod destination;
#[allow(clippy::wildcard_imports)]
use destination::*;
#[allow(clippy::redundant_pub_crate)]
mod bundle;
#[allow(clippy::wildcard_imports)]
pub(crate) use bundle::*;

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests;

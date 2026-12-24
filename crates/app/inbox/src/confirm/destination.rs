// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Confirm preflight and destination root selection.

#[allow(clippy::wildcard_imports)]
use super::*;

/// Run all pre-flight guard checks (steps 2–7 of `confirm`) and return the
/// classification row. Fails fast on the first violated guard.
pub(super) async fn check_confirm_preflight(
    pool: &SqlitePool,
    inbox_item_id: &str,
    content_signature: &str,
    item: &persistence_inbox::repositories::inbox::InboxItemRow,
) -> Result<persistence_inbox::repositories::inbox::InboxClassificationRow, ContractError> {
    // 2. Dedupe open plan (Ref: E1)
    if let Some(link) = inbox_repo::get_plan_link(pool, inbox_item_id).await.unwrap_or(None) {
        return Err(ContractError::new(
            ErrorCode::InboxHasOpenPlan,
            format!("Inbox item already has an open plan: {}", link.plan_id),
            ErrorSeverity::Blocking,
            false,
        ));
    }

    // 3. Reject needs-review items (T070/FR-049/SC-015/spec 058 FR-028).
    if item.needs_review != 0 {
        return Err(ContractError::new(
            ErrorCode::InboxMissingPathAttributes,
            "This item is in the needs-review bucket: one or more files are missing mandatory \
             attributes. Supply the missing values via inbox.reclassify before confirming.",
            ErrorSeverity::Blocking,
            false,
        ));
    }

    // 4. Load classification.
    let classification = inbox_repo::get_classification(pool, inbox_item_id)
        .await
        .unwrap_or(None)
        .ok_or_else(|| {
            ContractError::new(
                ErrorCode::InboxItemNotFound,
                "Classification not found — run inbox.classify first",
                ErrorSeverity::Blocking,
                false,
            )
        })?;

    // 5. TOCTOU content_signature guard (Ref: A8).
    if item.content_signature.as_deref() != Some(content_signature) {
        return Err(ContractError::new(
            ErrorCode::ClassificationStale,
            "Folder has changed since classification. Re-classify before confirming.",
            ErrorSeverity::Blocking,
            false,
        ));
    }

    // 7. Spec 041 FR-050/T071/T072: only "classified" result is confirmable.
    if classification.result != "classified" {
        return Err(ContractError::new(
            ErrorCode::ClassificationAmbiguous,
            format!("Classification result '{}' is not confirmable", classification.result),
            ErrorSeverity::Blocking,
            false,
        ));
    }

    Ok(classification)
}

/// Fail with `InboxMissingPathAttributes` if any file is missing path-load-
/// bearing attributes (US9 gate, FR-032/FR-033).
pub(super) fn reject_if_missing_path_attrs(
    missing_by_file: &[(String, Vec<String>)],
) -> Result<(), ContractError> {
    if missing_by_file.is_empty() {
        return Ok(());
    }
    let files: Vec<serde_json::Value> = missing_by_file
        .iter()
        .map(|(path, attrs)| json!({ "filePath": path, "missingPathAttributes": attrs }))
        .collect();
    let summary = missing_by_file
        .iter()
        .map(|(p, a)| format!("{p}: {}", a.join(", ")))
        .collect::<Vec<_>>()
        .join("; ");
    Err(ContractError::new(
        ErrorCode::InboxMissingPathAttributes,
        format!("Files are missing attributes their destination pattern requires: {summary}"),
        ErrorSeverity::Blocking,
        false,
    )
    .with_details(json!({ "files": files })))
}

/// Case-folded, NFC-normalized destination path, used as the collision key.
///
/// APFS and NTFS resolve two paths differing only in case to one file, and APFS
/// also compares NFC and NFD spellings as equal, so a byte comparison would pass
/// rows that name one file on the volumes this app targets.
pub(super) fn destination_key(dest_rel: &str) -> String {
    dest_rel.nfc().collect::<String>().to_lowercase()
}

/// Fail with `InboxDestinationCollision` if two resolved rows claim one
/// destination root and [`destination_key`].
///
/// A per-item overwrite check at apply time cannot catch a same-plan collision:
/// nothing pre-existing is in the way when the first item runs. The executor
/// then refuses the second item (`fs_executor::ops::move_op`,
/// `conflict.destination_exists`), which leaves the item's frames half-moved
/// with the plan failed partway. Constitution II puts that decision in the
/// reviewable plan instead, so confirm refuses to build one.
pub(super) fn reject_if_destinations_collide(
    resolved: &[ResolvedRow],
) -> Result<(), ContractError> {
    let mut by_dest: BTreeMap<(&str, String), Vec<&ResolvedRow>> = BTreeMap::new();
    for row in resolved {
        by_dest
            .entry((row.to_root_id.as_str(), destination_key(&row.dest_rel)))
            .or_default()
            .push(row);
    }
    let collisions: Vec<((&str, String), Vec<&ResolvedRow>)> =
        by_dest.into_iter().filter(|(_, rows)| rows.len() > 1).collect();
    if collisions.is_empty() {
        return Ok(());
    }

    let details: Vec<serde_json::Value> = collisions
        .iter()
        .map(|((root_id, _), rows)| {
            let items: Vec<serde_json::Value> = rows
                .iter()
                .map(|r| json!({ "sourcePath": r.source_rel, "toRelativePath": r.dest_rel }))
                .collect();
            json!({ "toRootId": root_id, "items": items })
        })
        .collect();
    let summary = collisions
        .iter()
        .map(|(_, rows)| {
            rows.iter()
                .map(|r| format!("{} -> {}", r.source_rel, r.dest_rel))
                .collect::<Vec<_>>()
                .join(", ")
        })
        .collect::<Vec<_>>()
        .join("; ");
    Err(ContractError::new(
        ErrorCode::InboxDestinationCollision,
        format!("These files claim one destination path, so the plan cannot be applied: {summary}"),
        ErrorSeverity::Blocking,
        false,
    )
    .with_details(json!({ "collisions": details })))
}

/// Publish `inventory.confirmed` to the event bus (spec 056).
///
/// Best-effort: the plan is already durably committed before this call, so a
/// transient bus failure must not surface as a Fatal error for a confirm that
/// already landed.
pub(super) async fn publish_inventory_confirmed(
    bus: &EventBus,
    inbox_item_id: &str,
    plan_id: &str,
) {
    let confirmed_at = time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_owned());
    if let Err(e) = bus
        .publish(
            TOPIC_INVENTORY_CONFIRMED,
            Source::User,
            InventoryConfirmed {
                inbox_item_id: inbox_item_id.to_owned(),
                plan_id: plan_id.to_owned(),
                at: confirmed_at,
            },
        )
        .await
    {
        tracing::warn!(
            inbox_item_id = %inbox_item_id,
            plan_id = %plan_id,
            error = %e,
            "audit bus publish failed for inventory.confirmed"
        );
    }
}

/// Compute item geometry and attribution candidates for a light-frame confirm.
///
/// Returns `(item_geometry, attribution_candidates)`.  For non-light items both
/// are empty/None.  Attribution is a suggestion surface (FR-019/FR-020): any
/// transient failure degrades to "no candidates" rather than aborting confirm.
pub(super) async fn compute_attribution_candidates(
    pool: &SqlitePool,
    inbox_item_id: &str,
    is_light_item: bool,
) -> (Option<attribution::ItemGeometry>, Vec<IngestionAttributionCandidateDto>) {
    if !is_light_item {
        return (None, Vec::new());
    }
    let item_geometry = match attribution::compute_item_geometry(pool, inbox_item_id).await {
        Ok(geometry) => Some(geometry),
        Err(e) => {
            tracing::warn!(
                inbox_item_id = %inbox_item_id,
                "confirm: attribution geometry computation failed, degrading to no \
                 candidates: {e:?}"
            );
            Some(attribution::ItemGeometry::default())
        }
    };
    let candidates = match &item_geometry {
        Some(geometry) => {
            attribution::compute_candidates(pool, geometry).await.unwrap_or_else(|e| {
                tracing::warn!(
                    inbox_item_id = %inbox_item_id,
                    "confirm: attribution candidate ranking failed, degrading to no candidates: \
                     {e:?}"
                );
                Vec::new()
            })
        }
        None => Vec::new(),
    };
    (item_geometry, candidates)
}

/// Map a frame-type class to the source kind that can host it (spec 041 FR-027).
/// Lights live under `LightFrames`; every calibration class (raw or master)
/// lives under `Calibration`.
pub(super) fn destination_kind_for(class: FrameTypeClass) -> SourceKind {
    match class {
        FrameTypeClass::Light => SourceKind::LightFrames,
        FrameTypeClass::Flat
        | FrameTypeClass::Dark
        | FrameTypeClass::Bias
        | FrameTypeClass::MasterFlat
        | FrameTypeClass::MasterDark
        | FrameTypeClass::MasterBias => SourceKind::Calibration,
    }
}

/// Select the destination library root for an inbox item's frame-type category
/// (spec 041 US8/FR-027–FR-030).
///
/// Candidates are registered, non-inbox sources whose kind matches the
/// category. Resolution:
/// - 0 candidates → `inbox.no_destination_root`.
/// - 1 candidate → auto-select (caller `root_id` ignored).
/// - 2+ candidates → require `selected`; it MUST be one of the candidates, else
///   `inbox.destination_root_required` (absent) / `inbox.invalid_destination_root`.
pub(super) async fn select_destination_root(
    pool: &SqlitePool,
    class: FrameTypeClass,
    selected: Option<&str>,
) -> Result<DestinationRoot, ContractError> {
    let want_kind = destination_kind_for(class);
    let candidates: Vec<DestinationRoot> = first_run_repo::list_sources(pool)
        .await
        .map_err(|e| {
            ContractError::new(
                ErrorCode::InternalDatabase,
                e.to_string(),
                ErrorSeverity::Fatal,
                true,
            )
        })?
        .into_iter()
        .filter(|s| s.kind != SourceKind::Inbox && s.kind == want_kind)
        .map(|s| DestinationRoot { root_id: s.source_id, path: s.path })
        .collect();

    match candidates.len() {
        0 => Err(ContractError::new(
            ErrorCode::InboxNoDestinationRoot,
            format!("No registered library root for frame-type category '{}'", class.as_str()),
            ErrorSeverity::Blocking,
            false,
        )),
        1 => Ok(candidates.into_iter().next().expect("len == 1")),
        _ => match selected {
            None => {
                let roots: Vec<serde_json::Value> = candidates
                    .iter()
                    .map(|c| json!({ "rootId": c.root_id, "path": c.path, "kind": want_kind }))
                    .collect();
                Err(ContractError::new(
                    ErrorCode::InboxDestinationRootRequired,
                    format!(
                        "Multiple library roots can host '{}'; a destination root must be selected",
                        class.as_str()
                    ),
                    ErrorSeverity::Blocking,
                    false,
                )
                .with_details(json!({ "category": class.as_str(), "candidates": roots })))
            }
            Some(id) => candidates.into_iter().find(|c| c.root_id == id).ok_or_else(|| {
                ContractError::new(
                    ErrorCode::InboxInvalidDestinationRoot,
                    format!(
                        "Selected root '{id}' is not a valid destination for '{}'",
                        class.as_str()
                    ),
                    ErrorSeverity::Blocking,
                    false,
                )
            }),
        },
    }
}

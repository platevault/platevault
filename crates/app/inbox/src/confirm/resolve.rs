// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Per-file plan item resolution and insertion.

#[allow(clippy::wildcard_imports)]
use super::*;

/// Context threaded through [`resolve_per_file_plan_items`] to avoid a
/// >7-argument signature.
pub(super) struct ResolveFilesCtx<'a> {
    pub(super) root_absolute_path: &'a PathBuf,
    pub(super) norm_table: &'a metadata_core::ImageTypNormalizationTable,
    pub(super) cameras: &'a [contracts_core::equipment::Camera],
    pub(super) org_state: contracts_core::first_run::OrganizationState,
    pub(super) item_root_id: &'a str,
    pub(super) item_is_inbox_source: bool,
    pub(super) selected_root_id: Option<&'a str>,
}

/// Resolve per-file destination rows from evidence, returning
/// `(resolved_items, missing_by_file)`.
///
/// For organized sources: catalogue-in-place (dest == source). For
/// unorganized: pattern-resolve the destination; collect files whose tokens
/// are missing into `missing_by_file` for the US9 gate.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub(super) async fn resolve_per_file_plan_items(
    pool: &SqlitePool,
    plan_files: &[&persistence_inbox::repositories::inbox::InboxEvidenceRow],
    ctx: &ResolveFilesCtx<'_>,
) -> Result<(Vec<ResolvedRow>, Vec<(String, Vec<String>)>), ContractError> {
    use contracts_core::first_run::OrganizationState;

    let mut resolved_items: Vec<ResolvedRow> = Vec::with_capacity(plan_files.len());
    let mut missing_by_file: Vec<(String, Vec<String>)> = Vec::new();
    // Cache the chosen destination root per category.
    let mut chosen_root_cache: std::collections::HashMap<&'static str, DestinationRoot> =
        std::collections::HashMap::new();
    // Cache the resolved per-type destination pattern by (frame_type, is_master).
    let mut pattern_cache: std::collections::HashMap<(String, bool), Option<String>> =
        std::collections::HashMap::new();

    for ev in plan_files {
        let ft = effective_frame_type(ev).unwrap_or("unknown");
        let is_master = ev.is_master != 0;
        let abs_path = ctx.root_absolute_path.join(&ev.relative_file_path);
        let filename = abs_path.file_name().and_then(|n| n.to_str()).unwrap_or("unknown.fits");
        let basename = ev.relative_file_path.rsplit('/').next().unwrap_or(&ev.relative_file_path);
        let item_name = format!("[{}] {basename}", ft.to_uppercase());

        // Built once per file for both branches so a catalogued item carries the
        // same frozen context as a moved one.
        let bundle = build_metadata_bundle(&abs_path, ft, ctx.norm_table, ctx.cameras);

        match ctx.org_state {
            OrganizationState::Organized => {
                // Catalogue-in-place: dest == source; stays under its own root.
                resolved_items.push(ResolvedRow {
                    source_rel: ev.relative_file_path.clone(),
                    dest_rel: ev.relative_file_path.clone(),
                    item_name,
                    action: "catalogue",
                    to_root_id: ctx.item_root_id.to_owned(),
                    provenance: freeze_confirm_provenance(&bundle, is_master, None),
                    frame_type: Some(ft.to_owned()),
                });
            }
            OrganizationState::Unorganized => {
                // Select the per-type pattern. `None` → image type is missing.
                let cache_key = (ft.to_owned(), is_master);
                let pattern = if let Some(cached) = pattern_cache.get(&cache_key) {
                    cached.clone()
                } else {
                    let fetched = settings_repo::effective_pattern_for(pool, ft, is_master)
                        .await
                        .map_err(|e| {
                        ContractError::new(
                            ErrorCode::InternalDatabase,
                            e.to_string(),
                            ErrorSeverity::Fatal,
                            true,
                        )
                    })?;
                    pattern_cache.insert(cache_key, fetched.clone());
                    fetched
                };
                let Some(pattern) = pattern else {
                    // Unclassified frame: image type is the missing attribute.
                    missing_by_file
                        .push((ev.relative_file_path.clone(), vec!["image type".to_owned()]));
                    continue;
                };

                let result = match resolve_pattern_str(&pattern, &bundle) {
                    Ok(r) => r,
                    Err(e) => {
                        return Err(ContractError::new(
                            ErrorCode::PatternUnset,
                            format!(
                                "Pattern resolution failed for '{}': {e:?}",
                                ev.relative_file_path
                            ),
                            ErrorSeverity::Blocking,
                            false,
                        ));
                    }
                };

                // US9 gate (FR-032/FR-033): missing tokens = missing attributes.
                if !result.missing_tokens.is_empty() {
                    missing_by_file
                        .push((ev.relative_file_path.clone(), result.missing_tokens.clone()));
                    continue;
                }

                // Destination root: inbox sources move into a chosen library
                // root; non-inbox sources move within their own root.
                let dest_root = if ctx.item_is_inbox_source {
                    let class = classify_frame(ft, is_master).ok_or_else(|| {
                        ContractError::new(
                            ErrorCode::InboxNoDestinationRoot,
                            format!("Cannot route '{ft}': unknown frame-type category"),
                            ErrorSeverity::Blocking,
                            false,
                        )
                    })?;
                    if let Some(cached) = chosen_root_cache.get(class.as_str()) {
                        cached.clone()
                    } else {
                        let chosen =
                            select_destination_root(pool, class, ctx.selected_root_id).await?;
                        chosen_root_cache.insert(class.as_str(), chosen.clone());
                        chosen
                    }
                } else {
                    DestinationRoot { root_id: ctx.item_root_id.to_owned(), path: String::new() }
                };

                let dest_with_file = format!("{}/{filename}", result.relative_path);
                resolved_items.push(ResolvedRow {
                    source_rel: ev.relative_file_path.clone(),
                    dest_rel: dest_with_file,
                    item_name,
                    action: "move",
                    to_root_id: dest_root.root_id,
                    provenance: freeze_confirm_provenance(&bundle, is_master, Some(&pattern)),
                    frame_type: Some(ft.to_owned()),
                });
            }
        }
    }
    Ok((resolved_items, missing_by_file))
}

/// Insert one plan item per resolved row; return `(move_count, catalogue_count,
/// destinations)` (spec 041 US8/FR-027–FR-031, step 11).
pub(super) async fn insert_plan_items_batch(
    pool: &SqlitePool,
    plan_id: &str,
    from_root_id: &str,
    resolved_items: &[ResolvedRow],
    root_paths: &std::collections::HashMap<String, String>,
) -> Result<(usize, usize, Vec<ResolvedDestination>), ContractError> {
    let mut move_count = 0usize;
    let mut catalogue_count = 0usize;
    let mut destinations: Vec<ResolvedDestination> = Vec::with_capacity(resolved_items.len());

    for (idx, row) in resolved_items.iter().enumerate() {
        let item_id = Uuid::new_v4().to_string();

        match row.action {
            "catalogue" => catalogue_count += 1,
            _ => move_count += 1,
        }

        let plan_item = plans_repo::InsertPlanItem {
            id: &item_id,
            plan_id,
            item_index: i64::try_from(idx).unwrap_or(i64::MAX),
            name: &row.item_name,
            action: row.action,
            from_root_id: Some(from_root_id),
            from_relative_path: &row.source_rel,
            to_root_id: Some(&row.to_root_id),
            to_relative_path: &row.dest_rel,
            reason: "inbox_confirm",
            protection: "normal",
            linked_entity: None,
            provenance_json: row.provenance.as_deref(),
            archive_path: None,
            source_id: None,
            // Store frame type in category so InboxPlanAction::frame_type is populated.
            category: row.frame_type.as_deref(),
        };

        plans_repo::insert_plan_item(pool, &plan_item)
            .await
            .map_err(|e| db_internal_ctx(e, "insert plan item"))?;

        // FR-031: absolute destination = root path + "/" + relative path.
        let to_absolute_path = root_paths.get(&row.to_root_id).map_or_else(
            || row.dest_rel.clone(),
            |root| format!("{}/{}", root.trim_end_matches('/'), row.dest_rel),
        );
        destinations.push(ResolvedDestination {
            from_path: row.source_rel.clone(),
            to_relative_path: row.dest_rel.clone(),
            to_absolute_path,
            to_root_id: row.to_root_id.clone(),
            action: row.action,
        });
    }
    Ok((move_count, catalogue_count, destinations))
}

/// One resolved per-file plan row before insertion. Carries the per-item
/// destination root (spec 041 US8) so inbox moves can target a chosen library
/// root while non-inbox files stay under their own root.
pub(super) struct ResolvedRow {
    pub(super) source_rel: String,
    pub(super) dest_rel: String,
    pub(super) item_name: String,
    pub(super) action: &'static str,
    pub(super) to_root_id: String,
    /// Frozen inferred context at approval time (`freeze_confirm_provenance`).
    pub(super) provenance: Option<String>,
    /// Frame-type class string (e.g. `"light"`, `"dark_flat"`) stored in the
    /// `category` column so `InboxPlanAction::frame_type` can be populated
    /// without a new column.
    pub(super) frame_type: Option<String>,
}

/// A chosen destination library root (id + absolute path) for inbox moves.
#[derive(Clone)]
pub(super) struct DestinationRoot {
    pub(super) root_id: String,
    /// Absolute path of the root; empty when the root is the item's own root
    /// (non-inbox), in which case the absolute preview is filled from the
    /// `root_paths` map at insert time.
    #[allow(dead_code)]
    pub(super) path: String,
}

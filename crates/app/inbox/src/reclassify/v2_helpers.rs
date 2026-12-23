// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Reclassify v2 validation, evidence gathering and response building.

#[allow(clippy::wildcard_imports)]
use super::*;

/// Validate all property keys in `overrides` and `bulk` against the registry
/// (spec 041 T068, section 3). Rejects unknown or non-overridable keys.
pub(super) fn validate_registry_keys(
    overrides: &[contracts_core::inbox::InboxReclassifyFileOverride],
    bulk: &[contracts_core::inbox::InboxReclassifyBulk],
) -> Result<(), ContractError> {
    let registry = super::property_registry::property_registry();
    let registry_map: HashMap<&str, bool> =
        registry.iter().map(|e| (e.key.as_str(), e.overridable)).collect();

    let validate_key = |key: &str| -> Result<(), ContractError> {
        match registry_map.get(key) {
            None => Err(ContractError::new(
                ErrorCode::ValidationRequestEnvelopeInvalid,
                format!("Unknown property key: '{key}' — not in property registry"),
                ErrorSeverity::Blocking,
                false,
            )),
            Some(false) => Err(ContractError::new(
                ErrorCode::ValidationRequestEnvelopeInvalid,
                format!(
                    "Property '{key}' is informational/derived and cannot be overridden \
                     (overridable=false)"
                ),
                ErrorSeverity::Blocking,
                false,
            )),
            Some(true) => Ok(()),
        }
    };

    for file_override in overrides {
        for key in file_override.properties.keys() {
            validate_key(key)?;
        }
    }
    for b in bulk {
        validate_key(&b.property)?;
    }
    Ok(())
}

/// Build flat maps `(path → item_id, path → (size, mtime))` across all
/// current authoritative items for the group (spec 041 T068, section 4).
pub(super) async fn gather_evidence_paths(
    pool: &SqlitePool,
    evidence_item_ids: &[String],
) -> Result<(HashMap<String, String>, HashMap<String, (Option<i64>, Option<String>)>), ContractError>
{
    let mut path_to_item: HashMap<String, String> = HashMap::new();
    let mut file_identity: HashMap<String, (Option<i64>, Option<String>)> = HashMap::new();
    for item_id in evidence_item_ids {
        let evidence = inbox_repo::list_evidence(pool, item_id)
            .await
            .map_err(|e| db_internal_ctx(e, "list evidence for sub-item"))?;
        for ev in evidence {
            path_to_item.insert(ev.relative_file_path, item_id.clone());
        }
        let metadata_rows = inbox_repo::list_inbox_file_metadata(pool, item_id)
            .await
            .map_err(|e| db_internal_ctx(e, "list file metadata for sub-item"))?;
        for m in metadata_rows {
            file_identity.insert(m.relative_file_path, (m.file_size_bytes, m.file_mtime));
        }
    }
    Ok((path_to_item, file_identity))
}

/// Load the source group row and derive `(root_id, relative_path, item_lane)`
/// for the re-split call (spec 041 T068, section 8).
///
/// `inbox_source_groups.lane` is the move-vs-catalogue lane, NOT the
/// fits/video lane `inbox_items` requires. The item lane is derived from the
/// group's format instead (issue #854).
pub(super) async fn fetch_source_group_for_resplit(
    pool: &SqlitePool,
    source_group_id: &str,
) -> Result<(String, String, String), ContractError> {
    let sg_row = q_inbox::get_source_group_by_id(pool, source_group_id)
        .await
        .map_err(|e| db_internal_ctx(e, "fetch source group for re-split"))?
        .ok_or_else(|| {
            ContractError::new(
                ErrorCode::InboxItemNotFound,
                format!("Source group row missing during re-split: {source_group_id}"),
                ErrorSeverity::Blocking,
                false,
            )
        })?;
    let lane = match sg_row.format.as_deref() {
        Some("video") => "video",
        _ => "fits",
    }
    .to_owned();
    Ok((sg_row.root_id, sg_row.relative_path, lane))
}

/// Assemble the `InboxReclassifyV2Response` from re-materialized sub-item rows
/// and the file_records that drove the re-split (spec 041 T068, section 9).
pub(super) fn build_v2_response(
    source_group_id: String,
    sub_item_rows: &[persistence_inbox::repositories::inbox::InboxItemRow],
    file_records: &[(
        String,
        Option<metadata_core::FrameType>,
        Option<std::sync::Arc<metadata_core::RawFileMetadata>>,
    )],
) -> contracts_core::inbox::InboxReclassifyV2Response {
    use contracts_core::inbox::{InboxReclassifyV2Response, InboxSubItemSummary};

    // Union of mandatory attributes still absent across needs-review files (#1114).
    let needs_review_missing: Vec<String> = file_records
        .iter()
        .flat_map(|(_, ft, raw)| super::classify::missing_mandatory_for_file(*ft, raw.as_deref()))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();

    let mut needs_review_count = 0u32;
    let mut sub_items: Vec<InboxSubItemSummary> = Vec::new();

    for row in sub_item_rows {
        let is_needs_review = row.needs_review != 0;
        if is_needs_review {
            needs_review_count = needs_review_count
                .saturating_add(u32::try_from(row.file_count).unwrap_or(u32::MAX));
        }
        sub_items.push(InboxSubItemSummary {
            inbox_item_id: row.id.clone(),
            group_key: row.group_key.clone(),
            group_label: row.group_label.clone().unwrap_or_default(),
            frame_type: row.frame_type.clone(),
            file_count: u32::try_from(row.file_count).unwrap_or(u32::MAX),
            // Real missing set (#1126), not a hardcoded `["frameType"]`.
            missing_mandatory: if is_needs_review { needs_review_missing.clone() } else { vec![] },
        });
    }

    InboxReclassifyV2Response { source_group_id, sub_items, needs_review_count }
}

/// Validate that every file path in `overrides` and `bulk.file_paths` is
/// present in `all_paths` (spec 041 T068, section 5).
pub(super) fn validate_v2_file_paths(
    source_group_id: &str,
    all_paths: &std::collections::HashSet<&str>,
    overrides: &[contracts_core::inbox::InboxReclassifyFileOverride],
    bulk: &[contracts_core::inbox::InboxReclassifyBulk],
) -> Result<(), ContractError> {
    for file_override in overrides {
        if !all_paths.contains(file_override.file_path.as_str()) {
            return Err(ContractError::new(
                ErrorCode::FileNotFound,
                format!(
                    "File path '{}' not found in evidence for source group '{source_group_id}'",
                    file_override.file_path
                ),
                ErrorSeverity::Blocking,
                false,
            ));
        }
    }
    for b in bulk {
        if let Some(paths) = &b.file_paths {
            for p in paths {
                if !all_paths.contains(p.as_str()) {
                    return Err(ContractError::new(
                        ErrorCode::FileNotFound,
                        format!(
                            "Bulk file path '{p}' not found in evidence for source group \
                             '{source_group_id}'"
                        ),
                        ErrorSeverity::Blocking,
                        false,
                    ));
                }
            }
        }
    }
    Ok(())
}

/// Expand per-file and bulk override entries into a flat
/// `(file_path, property_key, json_value)` list (spec 041 T068, section 6).
///
/// Per-file entries come first; bulk entries follow and overwrite per-file
/// values for the same `(file, key)` pair (last-write wins within one call).
pub(super) fn expand_effective_overrides(
    overrides: &[contracts_core::inbox::InboxReclassifyFileOverride],
    bulk: &[contracts_core::inbox::InboxReclassifyBulk],
    path_to_item: &HashMap<String, String>,
) -> Vec<(String, String, serde_json::Value)> {
    let mut effective: Vec<(String, String, serde_json::Value)> = Vec::new();
    // Per-file overrides first.
    for file_override in overrides {
        for (key, val) in &file_override.properties {
            effective.push((file_override.file_path.clone(), key.clone(), val.clone().into()));
        }
    }
    // Bulk entries second (may overwrite per-file values for the same key).
    for b in bulk {
        let target_paths: Vec<String> = match &b.file_paths {
            None => path_to_item.keys().cloned().collect(),
            Some(fps) => fps.clone(),
        };
        for p in target_paths {
            effective.push((p, b.property.clone(), b.value.clone().into()));
        }
    }
    effective
}

/// Collect `(rel_path, eff_frame_type, raw_meta)` file-record triples for one
/// sub-item, appending them to `out` (spec 041 T068, step 8 build phase).
///
/// Layers persisted overrides on top of extracted metadata so the grouping
/// engine and T070 mandatory gate see the user's override values.
pub(super) async fn collect_file_records_for_item(
    pool: &SqlitePool,
    item_id: &str,
    overrides_index: &HashMap<(&str, &str), &str>,
    staged_frame_types: &HashMap<&str, &str>,
    out: &mut Vec<(
        String,
        Option<metadata_core::FrameType>,
        Option<std::sync::Arc<metadata_core::RawFileMetadata>>,
    )>,
) -> Result<(), ContractError> {
    let evidence = inbox_repo::list_evidence(pool, item_id)
        .await
        .map_err(|e| db_internal_ctx(e, "list evidence for re-split"))?;

    let metadata_rows = inbox_repo::list_inbox_file_metadata(pool, item_id)
        .await
        .map_err(|e| db_internal_ctx(e, "list metadata for re-split"))?;

    let meta_map: HashMap<&str, &persistence_inbox::repositories::inbox::InboxFileMetadataRow> =
        metadata_rows.iter().map(|m| (m.relative_file_path.as_str(), m)).collect();

    for ev in &evidence {
        let fp = ev.relative_file_path.as_str();
        // A frame type this call will save replaces the stored correction.
        let staged_ev;
        let ev = match staged_frame_types.get(fp) {
            Some(ft) => {
                staged_ev = persistence_inbox::repositories::inbox::InboxEvidenceRow {
                    manual_override: Some((*ft).to_owned()),
                    ..ev.clone()
                };
                &staged_ev
            }
            None => ev,
        };
        // Effective frame type: manual_override > 'frameType' override > header.
        let eff_ft_str = ev
            .manual_override
            .as_deref()
            .or_else(|| overrides_index.get(&(fp, "frameType")).copied())
            .or(ev.frame_type.as_deref());
        let eff_ft = eff_ft_str.and_then(metadata_core::FrameType::from_str_ci);

        let raw_meta = build_raw_file_metadata(ev, fp, overrides_index, meta_map.get(fp).copied());
        out.push((ev.relative_file_path.clone(), eff_ft, Some(std::sync::Arc::new(raw_meta))));
    }
    Ok(())
}

/// Build a [`metadata_core::RawFileMetadata`] for one evidence row by layering
/// persisted overrides on top of the extracted `inbox_file_metadata` values.
///
/// Precedence per field: generic override table > evidence-JOIN override
/// columns > metadata row (header-extracted). All fields fall through to
/// `Default` when no source supplies a value.
#[allow(clippy::too_many_arguments)]
pub(super) fn build_raw_file_metadata(
    ev: &persistence_inbox::repositories::inbox::InboxEvidenceRow,
    fp: &str,
    overrides_index: &HashMap<(&str, &str), &str>,
    base_meta: Option<&persistence_inbox::repositories::inbox::InboxFileMetadataRow>,
) -> metadata_core::RawFileMetadata {
    let base_filter = base_meta.and_then(|m| m.filter.clone());
    let base_exposure = base_meta.and_then(|m| m.exposure_s.map(|v| v.to_string()));
    let base_gain = base_meta.and_then(|m| m.gain.clone());
    let base_binning_x = base_meta.and_then(|m| m.binning_x);
    let base_binning_y = base_meta.and_then(|m| m.binning_y);
    let base_object = base_meta.and_then(|m| m.object.clone());
    let base_date_obs = base_meta.and_then(|m| m.date_obs.clone());
    let base_instrume = base_meta.and_then(|m| m.instrume.clone());
    let base_telescop = base_meta.and_then(|m| m.telescop.clone());
    let base_naxis1 = base_meta.and_then(|m| m.naxis1.map(|v| v.to_string()));
    let base_naxis2 = base_meta.and_then(|m| m.naxis2.map(|v| v.to_string()));
    let base_stack_count =
        base_meta.and_then(|m| m.stack_count.and_then(|v| u32::try_from(v).ok()));
    // SET-TEMP is the only temperature persisted to inbox_file_metadata (R-18).
    let base_set_temp_c = base_meta.and_then(|m| m.temperature_c);

    // image_typ: the raw header value the scan recorded, never the effective
    // type. The frame type the grouping uses travels beside it, so an edit
    // never rewrites a file's recorded header (astro_plan-sew65).
    let scanned_image_typ = ev.raw_value.clone();
    let effective_filter =
        overrides_index.get(&(fp, "filter")).copied().map(str::to_owned).or(base_filter);
    let effective_exposure =
        overrides_index.get(&(fp, "exposureS")).copied().map(str::to_owned).or(base_exposure);
    let effective_gain =
        overrides_index.get(&(fp, "gain")).copied().map(str::to_owned).or(base_gain);
    let effective_binning_x =
        overrides_index.get(&(fp, "binning")).copied().and_then(parse_binning_x).or(base_binning_x);
    let effective_binning_y =
        overrides_index.get(&(fp, "binning")).copied().and_then(parse_binning_y).or(base_binning_y);
    let effective_object =
        overrides_index.get(&(fp, "target")).copied().map(str::to_owned).or(base_object);
    // offset: no base column in inbox_file_metadata; override is the only source.
    let effective_offset =
        overrides_index.get(&(fp, "offset")).and_then(|v| v.trim().parse::<i64>().ok());
    // temperatureC: override > metadata SET-TEMP (R-18 dark-grouping source).
    let effective_set_temp_c = overrides_index
        .get(&(fp, "temperatureC"))
        .and_then(|v| v.trim().parse::<f64>().ok())
        .or(base_set_temp_c);

    metadata_core::RawFileMetadata {
        image_typ: scanned_image_typ,
        filter: effective_filter,
        exposure: effective_exposure,
        gain: effective_gain,
        x_binning: effective_binning_x.map(|v| v.to_string()),
        y_binning: effective_binning_y.map(|v| v.to_string()),
        object: effective_object,
        date_obs: base_date_obs,
        instrume: base_instrume,
        telescop: base_telescop,
        naxis1: base_naxis1,
        naxis2: base_naxis2,
        stack_count: base_stack_count,
        offset: effective_offset,
        set_temp_c: effective_set_temp_c,
        ..Default::default()
    }
}

/// `true` when every evidence row's effective filter/exposure/gain/object
/// (override, else the extracted `inbox_file_metadata` value) satisfies the
/// mandatory-attribute gate (T070/FR-047/FR-048) for `ft`. Shared by the
/// needs-review resolve decision (issue #724) and the classification
/// aggregation's own downgrade (issue #711 Instance B) — both need
/// the identical per-file check.
pub(super) async fn mandatory_attrs_present(
    pool: &SqlitePool,
    inbox_item_id: &str,
    ft: metadata_core::FrameType,
    evidence: &[persistence_inbox::repositories::inbox::InboxEvidenceRow],
) -> bool {
    // R-17/FR-052: a light's `target` is satisfiable by coordinate
    // auto-resolution, not only by an OBJECT header. Resolved once per
    // sub-group (its files share one pointing) rather than per file, and only
    // for lights — `target` is mandatory for no other frame type. A resolution
    // error degrades to the OBJECT proxy rather than blocking the gate.
    let target_resolved = ft == metadata_core::FrameType::Light
        && crate::target_recommendations::auto_resolve_target(
            pool,
            inbox_item_id,
            crate::target_recommendations::DEFAULT_FIXED_RADIUS_DEG,
        )
        .await
        .ok()
        .flatten()
        .is_some_and(|r| r.satisfies_mandatory_target());

    let metadata_rows =
        inbox_repo::list_inbox_file_metadata(pool, inbox_item_id).await.unwrap_or_default();
    let meta_map: HashMap<&str, &persistence_inbox::repositories::inbox::InboxFileMetadataRow> =
        metadata_rows.iter().map(|m| (m.relative_file_path.as_str(), m)).collect();

    evidence.iter().all(|ev| {
        let meta = meta_map.get(ev.relative_file_path.as_str());
        let raw = metadata_core::RawFileMetadata {
            filter: ev.override_filter.clone().or_else(|| meta.and_then(|m| m.filter.clone())),
            exposure: ev
                .override_exposure_s
                .map(|v| v.to_string())
                .or_else(|| meta.and_then(|m| m.exposure_s.map(|v| v.to_string()))),
            gain: meta.and_then(|m| m.gain.clone()),
            object: meta.and_then(|m| m.object.clone()),
            ..Default::default()
        };
        super::classify::check_mandatory_missing(ft, Some(&raw), target_resolved).is_empty()
    })
}

// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Frame-type helpers, active pattern and metadata bundle building.

#[allow(clippy::wildcard_imports)]
use super::*;

/// Return the effective frame type for a file: `manual_override` if set, else
/// the durable group-keyed `frameType` override, else the extracted
/// `frame_type` (same priority chain as classify's split and the metadata
/// DTO — the durable middle layer survives evidence rebuilds, #854).
pub(crate) fn effective_frame_type(
    ev: &persistence_inbox::repositories::inbox::InboxEvidenceRow,
) -> Option<&str> {
    ev.manual_override.as_deref().or(ev.override_frame_type.as_deref()).or(ev.frame_type.as_deref())
}

/// Whether an item's classified evidence makes it a light-frame item — the
/// gate for the whole attribution surface (FR-019).
///
/// A confirmable item is single-type (FR-050), so the first classified file's
/// effective frame type determines the whole item's class. Shared by
/// [`confirm`] and [`crate::attribution::suggest_candidates`] so the
/// suggest-time and apply-time gates can never disagree.
pub(crate) fn evidence_is_light(
    evidence_rows: &[persistence_inbox::repositories::inbox::InboxEvidenceRow],
) -> bool {
    evidence_rows
        .iter()
        .find_map(|ev| effective_frame_type(ev).map(|ft| (ft, ev.is_master != 0)))
        .and_then(|(ft, is_master)| classify_frame(ft, is_master))
        == Some(FrameTypeClass::Light)
}

/// Load the active `pattern` from the settings table, or fall back to the
/// built-in default if no pattern has been configured yet.
///
/// # Errors
/// Returns `pattern.unset` when the stored pattern fails to deserialize.
pub(crate) async fn load_active_pattern(
    pool: &SqlitePool,
) -> Result<Vec<PatternPart>, ContractError> {
    // Try to read the stored pattern JSON.
    let raw_opt = settings_repo::get_raw(pool, "pattern").await.unwrap_or(None);

    if let Some(raw) = raw_opt {
        // The stored value is a JSON array of PatternPart objects.
        match serde_json::from_value::<Vec<ContractPatternPart>>(raw) {
            Ok(parts) => {
                return Ok(parts
                    .into_iter()
                    .map(|p| PatternPart { id: p.id, kind: p.kind, value: p.value })
                    .collect());
            }
            Err(e) => {
                return Err(ContractError::new(
                    ErrorCode::PatternUnset,
                    format!("Stored pattern is invalid: {e}"),
                    ErrorSeverity::Blocking,
                    false,
                ));
            }
        }
    }

    // Fall back to the default pattern defined in contracts_core::settings.
    let defaults = contracts_core::settings::SettingsState::default();
    Ok(defaults
        .pattern
        .into_iter()
        .map(|p| PatternPart { id: p.id, kind: p.kind, value: p.value })
        .collect())
}

/// Freeze the inferred context that produced this plan item's destination, as
/// the free-form `[{label,value}]` JSON the `plan_items.provenance` column
/// already carries (spec 002 FR-005, applied at the spec 041 Inbox confirm
/// gate).
///
/// The snapshot is self-contained by construction: a later rescan re-extracts
/// headers and overwrites the live metadata, so anything that referenced a
/// metadata row instead of copying it would silently answer with today's values
/// rather than the ones the approver saw.
///
/// `destination_pattern` is stored next to the metadata because the destination
/// is a function of both. Without it, a path that no longer matches cannot be
/// attributed to metadata drift as opposed to a changed pattern setting. It is
/// `None` for catalogue-in-place items, which resolve no pattern.
///
/// `BTreeMap` fixes entry order so two snapshots of the same context compare
/// equal byte-for-byte.
pub(super) fn freeze_confirm_provenance(
    bundle: &MetadataBundle,
    is_master: bool,
    destination_pattern: Option<&str>,
) -> Option<String> {
    let mut frozen: BTreeMap<&str, String> =
        bundle.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
    frozen.insert("is_master", is_master.to_string());
    if let Some(pattern) = destination_pattern {
        frozen.insert("destination_pattern", pattern.to_owned());
    }
    let entries: Vec<ProvenanceEntry> = frozen
        .into_iter()
        .map(|(label, value)| ProvenanceEntry { label: label.to_owned(), value })
        .collect();
    serde_json::to_string(&entries).ok()
}

/// Build a `MetadataBundle` for pattern resolution from extracted FITS/XISF
/// headers + the known `frame_type` from classification evidence.
///
/// Source fields follow the v1 registry in `crates/patterns/src/registry.rs`:
/// `target`, `filter`, `date`, `frame_type`, `camera`, `exposure`, `gain`,
/// `binning`, `set_temp`.
pub(crate) fn build_metadata_bundle(
    abs_path: &std::path::Path,
    frame_type: &str,
    norm_table: &metadata_core::ImageTypNormalizationTable,
    cameras: &[contracts_core::equipment::Camera],
) -> MetadataBundle {
    // Extract raw metadata (F0 cached-extract: memoized by path/mtime/size;
    // dispatches by extension internally).
    let raw_meta = cached_extract(abs_path).ok();
    let _ = norm_table; // used in classify path; not needed here directly
    build_metadata_bundle_from_meta(raw_meta.as_deref(), frame_type, cameras)
}

/// [`build_metadata_bundle`] over metadata the caller already read, with no
/// file I/O. Classify uses it to preview a destination from its own scan.
pub(crate) fn build_metadata_bundle_from_meta(
    raw_meta: Option<&metadata_core::RawFileMetadata>,
    frame_type: &str,
    cameras: &[contracts_core::equipment::Camera],
) -> MetadataBundle {
    let mut bundle = MetadataBundle::new();

    // frame_type (authoritative from classification)
    bundle.insert("frame_type".to_owned(), frame_type.to_owned());

    if let Some(meta) = raw_meta {
        // target / object
        if let Some(obj) = &meta.object {
            let cleaned = obj.trim();
            if !cleaned.is_empty() {
                bundle.insert("target".to_owned(), cleaned.to_owned());
            }
        }
        // filter
        if let Some(filter) = &meta.filter {
            let cleaned = filter.trim();
            if !cleaned.is_empty() {
                bundle.insert("filter".to_owned(), cleaned.to_owned());
            }
        }
        // date — use the DATE-OBS field; strip time component for the directory token
        if let Some(date_obs) = &meta.date_obs {
            let date_part = date_obs.split('T').next().unwrap_or(date_obs.as_str());
            if !date_part.is_empty() {
                bundle.insert("date".to_owned(), date_part.to_owned());
            }
        }
        // camera — a registered camera claims the raw INSTRUME string under
        // case/whitespace-insensitive alias matching, so every spelling one
        // capture program or another wrote for the same physical camera
        // resolves to a single destination directory. An unregistered string
        // stays raw; nothing is created here (see the module note on why
        // ingest resolves but never registers equipment).
        if let Some(instrume) = &meta.instrume {
            let cleaned = instrume.trim();
            if !cleaned.is_empty() {
                let resolved =
                    app_core_calibration::equipment::resolve_camera_display_name(cameras, cleaned)
                        .unwrap_or_else(|| cleaned.to_owned());
                bundle.insert("camera".to_owned(), resolved);
            }
        }
        // exposure
        if let Some(exp) = &meta.exposure {
            bundle.insert("exposure".to_owned(), exp.trim().to_owned());
        }
        // gain
        if let Some(gain) = &meta.gain {
            bundle.insert("gain".to_owned(), gain.trim().to_owned());
        }
        // binning — use xbinning x ybinning format
        if let (Some(xb), Some(yb)) = (&meta.x_binning, &meta.y_binning) {
            bundle.insert("binning".to_owned(), format!("{}x{}", xb.trim(), yb.trim()));
        }
        // telescope (not a standard token but included for completeness)
        if let Some(scope) = &meta.telescop {
            let cleaned = scope.trim();
            if !cleaned.is_empty() {
                bundle.insert("telescope".to_owned(), cleaned.to_owned());
            }
        }
    }

    // All required v1 tokens have per-token fallbacks in the registry.
    bundle
}

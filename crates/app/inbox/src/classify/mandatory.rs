// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Mandatory-metadata rules and frame metadata building.

#[allow(clippy::wildcard_imports)]
use super::*;

/// Classification identity for a file whose frame type could not be determined
/// at all (spec 058 FR-028, T007).
///
/// This is an identity *value* ("type undetermined"), not a needs-review flag:
/// the review verdict lives in `inbox_items.needs_review`. No code branches on
/// this string. `FrameType::as_str` never yields `"unknown"`, so it cannot
/// collide with a real classification key.
pub const GROUP_KEY_TYPE_UNKNOWN: &str = "type=unknown";

// ── Mandatory-attribute gate (T070 / FR-047 / R-14) ──────────────────────────

/// Derive the **mandatory attribute set** for a frame type (R-14).
///
/// Returns the registry key names (camelCase, matching `property_registry()`)
/// that **must** be present for a file of this type to form a valid single-type
/// destination.  The set is derived from the `GroupingConfig` default dimensions
/// (enabled grouping dims whose absence is meaningful) plus hard per-type keys
/// that are always mandatory regardless of pattern tokens:
///
/// | frame_type | Hard mandatory keys                   |
/// |------------|---------------------------------------|
/// | light      | `frameType`, `target`, `filter`, `exposureS` |
/// | dark       | `frameType`, `exposureS`, `gain`      |
/// | bias       | `frameType`, `gain`                   |
/// | flat       | `frameType`, `filter`                 |
///
/// `target` for lights is a special hard key: it is satisfied by coordinate
/// auto-resolution (R-17) **or** an explicit user pick, but if neither has
/// produced a value the file routes to needs-review (FR-047 note).
///
/// The returned list is deduplicated and stable.
#[must_use]
pub fn mandatory_set_for(ft: FrameType) -> Vec<&'static str> {
    // Hard mandatory keys per R-14 table.
    let hard: &[&str] = match ft {
        FrameType::Light => &["frameType", "target", "filter", "exposureS"],
        FrameType::Dark | FrameType::DarkFlat => &["frameType", "exposureS", "gain"],
        FrameType::Bias => &["frameType", "gain"],
        FrameType::Flat => &["frameType", "filter"],
    };
    // Deduplicate (preserving order) — grouping dims may overlap with hard keys.
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for &k in hard {
        if seen.insert(k) {
            out.push(k);
        }
    }
    out
}

/// Whether the `target` hard-mandatory key (R-14) counts as absent.
///
/// Single shared formula for the `target` arm of both mandatory-attribute
/// gates — [`check_mandatory_missing`] here and
/// `crate::metadata::compute_missing_mandatory` — so the two consumers
/// agree on "target missing" **by construction**, not because every caller
/// happens to pass the same `target_resolved` constant (issue #1132).
///
/// Satisfied by an explicit target resolution (`target_resolved`: coordinate
/// auto-resolution or a user pick, R-17) **or** a non-empty (trimmed) `OBJECT`
/// header/override. Every current call site pins `target_resolved` to
/// `false` — R-17's coordinate resolver (`target_recommendations`,
/// `cone_search`) is implemented and reachable from the UI, but nothing yet
/// threads a resolved-target signal back into this gate; that wiring is the
/// open product decision tracked in #1132.
#[must_use]
pub fn target_missing(object: Option<&str>, target_resolved: bool) -> bool {
    !target_resolved && object.map_or("", str::trim).is_empty()
}

/// Check which mandatory attributes are absent for a classified file.
///
/// `raw_meta` is `None` when FITS extraction failed entirely (→ all mandatory
/// attributes except `frameType` are considered missing).  `target_resolved`
/// indicates whether a target has been resolved by coordinate lookup or user
/// pick for light frames.
///
/// Returns the sorted list of registry key names that are missing.
#[must_use]
pub fn check_mandatory_missing(
    ft: FrameType,
    raw_meta: Option<&metadata_core::RawFileMetadata>,
    target_resolved: bool,
) -> Vec<String> {
    let mandatory = mandatory_set_for(ft);
    let mut missing = Vec::new();

    for key in mandatory {
        let absent = match key {
            "target" => target_missing(raw_meta.and_then(|m| m.object.as_deref()), target_resolved),
            "filter" => raw_meta.and_then(|m| m.filter.as_deref()).map_or("", str::trim).is_empty(),
            "exposureS" => !raw_meta
                .and_then(|m| m.exposure.as_deref())
                .is_some_and(|s| s.trim().parse::<f64>().is_ok_and(|v| v > 0.0)),
            "gain" => raw_meta.and_then(|m| m.gain.as_deref()).map_or("", str::trim).is_empty(),
            // "frameType" is always present when ft is known; unknown keys never absent.
            _ => false,
        };
        if absent {
            missing.push(key.to_owned());
        }
    }
    missing
}

/// Mandatory attributes absent for one file record, as the needs-review bucket
/// judges it (T070 / FR-047 / R-14).
///
/// An unresolved frame type reports `["frameType"]`: the frame type is itself
/// the first mandatory attribute, and until it is known no per-type set can be
/// derived. Empty means the file can leave the needs-review bucket.
///
/// `target_resolved` is pinned to `false` here because coordinate resolution
/// (FR-052) needs the sub-group's persisted pointing rows, which this pass is
/// still producing — so at classify time the OBJECT header remains the proxy.
/// A light with pointing but no OBJECT therefore starts in needs-review and
/// leaves it on the next reclassify, where
/// [`crate::target_recommendations::auto_resolve_target`] can run against the
/// stored pointing.
#[must_use]
pub(crate) fn missing_mandatory_for_file(
    frame_type: Option<FrameType>,
    raw_meta: Option<&metadata_core::RawFileMetadata>,
) -> Vec<String> {
    match frame_type {
        Some(ft) => check_mandatory_missing(ft, raw_meta, false),
        None => vec!["frameType".to_owned()],
    }
}

/// Build a [`FrameMetadata`] from a [`metadata_core::RawFileMetadata`] for use
/// with the grouping engine (T066). All extended fields (set_temp, pointing,
/// rotation, optic-train, observing-night) are sourced from the core
/// extractor's T062 extraction (spec 041 T081); a field is `None` only when
/// the source FITS header was absent, in which case that grouping dimension
/// gracefully falls back to the [`crate::grouping::SENTINEL_MISSING`] bucket
/// (R-9 best-effort).
pub(crate) fn build_frame_metadata(
    frame_type: FrameType,
    raw: &metadata_core::RawFileMetadata,
) -> FrameMetadata {
    FrameMetadata {
        frame_type,
        filter: raw.filter.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned),
        exposure_s: parse_f64(raw.exposure.as_ref()),
        gain: raw.gain.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned),
        offset: raw.offset,
        binning_x: parse_i32(raw.x_binning.as_ref()),
        binning_y: parse_i32(raw.y_binning.as_ref()),
        set_temp_c: raw.set_temp_c,
        ccd_temp_c: raw.ccd_temp_c,
        ra_deg: raw.ra_deg,
        dec_deg: raw.dec_deg,
        rotator_angle_deg: raw.rotator_angle_deg,
        readout_mode: raw
            .readout_mode
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        telescop: raw
            .telescop
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        instrume: raw
            .instrume
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        focal_length_mm: raw.focal_length_mm,
        date_loc: raw
            .date_loc
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        date_obs: raw
            .date_obs
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
    }
}

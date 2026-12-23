// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! `target.cone_search.suggest` / `target.cone_search.confirm` use case
//! (spec 052 P3, US3; see
//! `specs/052-simbad-caching-dual-lookup-cone-search/{spec,data-model,contracts/operations}.md`).
//!
//! Suggests a target for a light-frameset (a single-type light inbox item —
//! the same "sub-group" unit `target_recommendations` (spec 041 R-17) already
//! resolves a pointing for) from its derived coordinates, ranked and
//! confidence-scored per OQ-1 (catalogue prominence)/OQ-2 (default otype
//! exclusion). Advisory only: [`suggest`] writes nothing; [`confirm`] is the
//! sole path that creates the durable link, delegating to
//! `app_core_targets::target_resolve::promote_by_id` (spec 052 P1's existing
//! in-use promotion — no duplicate write path, constitution §V).
#![allow(clippy::doc_markdown)] // RA/Dec/FOV/WCS are domain terms

use std::collections::HashMap;

use sqlx::SqlitePool;

use contracts_core::cone_search::{
    ConeSearchCandidateTarget, ConeSearchConfidence, ConeSearchConfirmRequest,
    ConeSearchConfirmResponse, ConeSearchPointing, ConeSearchReason, ConeSearchSuggestResponse,
    ConeSearchSuggestion, PointingSource,
};
use contracts_core::error_code::ErrorCode;
use contracts_core::targets::TargetObjectType;
use contracts_core::{ContractError, ErrorSeverity};
use persistence_inbox::repositories::inbox::{self as repo, InboxPointingRow};
use target_match::skymath as tm_skymath;
use target_match::{rank, Constraint, SkyObject};
use targeting::coords;
use targeting_resolver::cone_search::{
    dedup_candidates, is_default_excluded, prominence_tier, select_for_display, separation_order,
    ConeCandidate,
};
use targeting_resolver::simbad::SimbadResolver;

/// Default cone-search radius (degrees) when optics are unknown (FR-013).
pub const DEFAULT_RADIUS_DEG: f64 = 1.0;

/// Candidates fetched from SIMBAD before local dedup/ranking — wider than the
/// response top-N so ranking/exclusion have real choices to work with.
///
/// Deliberately modest, not "wide enough to never lose the target" (issue
/// #698): live SIMBAD data around a dense field like M 51 returns 1000+
/// catalogued objects within 0.02 deg, so no fetch width short of thousands
/// could *guarantee* a niche-crowded target survives this stage — and each
/// unit of `FETCH_LIMIT` costs one extra `enrich_position_match` TAP
/// round-trip (`suggest`'s per-candidate alias/common-name lookup), so
/// raising it much further trades interactive latency for a guarantee it
/// still can't deliver. The real fix for #698 is
/// `targeting_resolver::cone_search::select_for_display`, which stops
/// default-excluded/niche-tier clutter from crowding a prominent survivor out
/// of the *response* window once fetched; this bump (20 → 40) only shrinks
/// the residual "fell off the raw fetch entirely" window documented there.
/// Excluding niche/excluded otypes at the TAP query itself (the more
/// complete fix) would need a query-shape change in the external
/// `simbad-resolver` crate — out of this crate's scope, left as a follow-up.
const FETCH_LIMIT: usize = 40;

/// How many ranked suggestions [`suggest`] actually returns.
const RESPONSE_LIMIT: usize = 8;

/// Pointing tolerance (degrees) for the "subs disagree" edge case (FR-012) —
/// generous enough for normal dithering/mount jitter within one session,
/// tight enough to catch a genuinely mis-grouped frameset. Documented default,
/// like `target_recommendations::DEFAULT_FIXED_RADIUS_DEG`.
pub const POINTING_TOLERANCE_DEG: f64 = 1.0;

fn not_found(msg: String) -> ContractError {
    ContractError::new(ErrorCode::FramesetNotFound, msg, ErrorSeverity::Blocking, false)
}

/// Cone-search's own non-blocking degraded state (FR-018): offline/disabled
/// or any TAP failure — the caller (Inbox ingest) proceeds without a
/// suggestion rather than treating this as a hard error.
fn offline(msg: impl Into<String>) -> ContractError {
    ContractError::new(ErrorCode::ResolveOffline, msg.into(), ErrorSeverity::Info, true)
}

// Import canonical mapper so `.map_err(db_err)` calls correctly route
// NotFound to Blocking instead of Fatal (bd astro-plan-kyo7.88).
use app_core_errors::db_err;

/// Map a `targeting_resolver::cache::CacheError` to a `ContractError`.
///
/// Delegates the `Persistence(DbError)` variant through the canonical
/// `db_err` so `NotFound` stays `Blocking`; wraps every other variant as
/// `Fatal`/`retryable=true` (infrastructure errors, not domain 404s).
#[allow(clippy::needless_pass_by_value)]
fn cache_err(e: targeting_resolver::cache::CacheError) -> ContractError {
    use targeting_resolver::cache::CacheError;
    match e {
        CacheError::Persistence(db) => db_err(db),
        other => ContractError::new(
            ErrorCode::InternalDatabase,
            format!("{other}"),
            ErrorSeverity::Fatal,
            true,
        ),
    }
}

/// Map a `simbad_resolver::CacheError` to a `ContractError`.
///
/// All variants are non-domain infrastructure failures; map as Fatal/retryable.
#[allow(clippy::needless_pass_by_value)]
fn simbad_cache_err(e: simbad_resolver::CacheError) -> ContractError {
    ContractError::new(ErrorCode::InternalDatabase, format!("{e}"), ErrorSeverity::Fatal, true)
}

// ── Pointing derivation (FR-012) ─────────────────────────────────────────────

struct DerivedPointing {
    ra_deg: f64,
    dec_deg: f64,
    source: PointingSource,
    /// Rotation for the rotated frame footprint: WCS rotation (this tier)
    /// preferred, else the existing `sky_rotation_deg`/`rotator_angle_deg`
    /// fallback chain (same precedence `target_recommendations` uses).
    rotation_deg: Option<f64>,
    focal_length_mm: Option<f64>,
    pixel_size_um: Option<f64>,
    naxis1: Option<i64>,
    naxis2: Option<i64>,
}

/// Derive the frameset's pointing: WCS `CRVAL1/2` (high confidence) → mount
/// `RA`/`DEC`/`OBJCTRA`/`OBJCTDEC` (medium) → none (FR-012). Never the
/// filename. A tier whose rows disagree beyond [`POINTING_TOLERANCE_DEG`]
/// resolves to no reliable pointing for that tier (falls through to the next
/// tier, or to `none` if mount also disagrees).
fn derive_pointing(rows: &[InboxPointingRow]) -> Option<DerivedPointing> {
    pick_tier(rows, |r| r.wcs_ra_deg.zip(r.wcs_dec_deg), PointingSource::Wcs)
        .or_else(|| pick_tier(rows, |r| r.ra_deg.zip(r.dec_deg), PointingSource::Mount))
}

fn pick_tier(
    rows: &[InboxPointingRow],
    coords_of: impl Fn(&InboxPointingRow) -> Option<(f64, f64)>,
    source: PointingSource,
) -> Option<DerivedPointing> {
    let points: Vec<(&InboxPointingRow, f64, f64)> = rows
        .iter()
        .filter_map(|r| coords_of(r).map(|(ra, dec)| (r, ra, dec)))
        .filter(|(_, ra, dec)| ra.is_finite() && dec.is_finite())
        .collect();
    let (first, ra0, dec0) = *points.first()?;

    for (_, ra, dec) in &points[1..] {
        let sep = coords::angular_separation_deg(
            coords::Pointing::new(ra0, dec0),
            coords::Pointing::new(*ra, *dec),
        );
        let within_tolerance = matches!(
            sep.partial_cmp(&POINTING_TOLERANCE_DEG),
            Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)
        );
        if !within_tolerance {
            return None; // subs disagree beyond tolerance (FR-012 edge case), or NaN
        }
    }

    let rotation_deg =
        if matches!(source, PointingSource::Wcs) { first.wcs_rotation_deg } else { None }
            .or(first.sky_rotation_deg)
            .or(first.rotator_angle_deg);

    Some(DerivedPointing {
        ra_deg: ra0,
        dec_deg: dec0,
        source,
        rotation_deg,
        focal_length_mm: first.focal_length_mm,
        pixel_size_um: first.pixel_size_um,
        naxis1: first.naxis1,
        naxis2: first.naxis2,
    })
}

// ── Candidate assembly ───────────────────────────────────────────────────────

/// Wraps a [`ConeCandidate`]'s position for `target_match::rank`'s rotated
/// footprint test; correlates back via `index` into the candidate vec.
///
/// Stores `target_match::skymath::Equatorial` (0.6.x) because `target_match`
/// 0.5.x re-exports that version and `SkyObject::position` must return it.
/// The workspace-wide `skymath` 0.7.x lives alongside as a transitive dep;
/// we bridge by constructing the 0.6.x type directly from raw degrees.
struct ConeSkyObject {
    index: usize,
    position: tm_skymath::Equatorial,
}

impl SkyObject for ConeSkyObject {
    fn position(&self) -> tm_skymath::Equatorial {
        self.position
    }
}

fn map_object_type(o: simbad_resolver::ObjectType) -> TargetObjectType {
    match o {
        simbad_resolver::ObjectType::Galaxy => TargetObjectType::Galaxy,
        simbad_resolver::ObjectType::PlanetaryNebula => TargetObjectType::PlanetaryNebula,
        simbad_resolver::ObjectType::EmissionNebula => TargetObjectType::EmissionNebula,
        simbad_resolver::ObjectType::ReflectionNebula => TargetObjectType::ReflectionNebula,
        simbad_resolver::ObjectType::DarkNebula => TargetObjectType::DarkNebula,
        simbad_resolver::ObjectType::OpenCluster => TargetObjectType::OpenCluster,
        simbad_resolver::ObjectType::GlobularCluster => TargetObjectType::GlobularCluster,
        simbad_resolver::ObjectType::SupernovaRemnant => TargetObjectType::SupernovaRemnant,
        simbad_resolver::ObjectType::GalaxyCluster => TargetObjectType::GalaxyCluster,
        simbad_resolver::ObjectType::DoubleStar => TargetObjectType::DoubleStar,
        simbad_resolver::ObjectType::Asterism => TargetObjectType::Asterism,
        simbad_resolver::ObjectType::Other => TargetObjectType::Other,
    }
}

/// Live IAU constellation for display only (never persisted here — adoption
/// re-derives and persists it via P1's existing enrichment at confirm time).
/// `None` on an out-of-range coordinate rather than fabricated.
fn live_constellation(ra_deg: f64, dec_deg: f64) -> Option<String> {
    if !ra_deg.is_finite() || !dec_deg.is_finite() {
        return None;
    }
    let eq = skymath::Equatorial::j2000_lenient(ra_deg, dec_deg).ok()?;
    Some(skymath::constellation(eq).abbreviation().to_owned())
}

/// Confidence assignment (FR-014): coordinate-source quality gates the
/// ceiling — only the nearest non-excluded in-field candidate under a
/// plate-solved (WCS) centre reaches `High` (⇒ `preselected`); mount pointing
/// has enough slack (unsolved) to never silently reach `High` (constitution
/// II — never silently auto-apply).
fn confidence_for(
    source: PointingSource,
    is_primary: bool,
    excluded: bool,
) -> ConeSearchConfidence {
    if excluded {
        return ConeSearchConfidence::Low;
    }
    match (source, is_primary) {
        (PointingSource::Wcs, true) => ConeSearchConfidence::High,
        (PointingSource::Wcs, false) | (PointingSource::Mount, true) => {
            ConeSearchConfidence::Medium
        }
        // `PointingSource::None` is unreachable here: `suggest` returns no
        // candidates at all when the pointing source is `None`.
        (PointingSource::Mount, false) | (PointingSource::None, _) => ConeSearchConfidence::Low,
    }
}

// ── suggest ───────────────────────────────────────────────────────────────────

/// `target.cone_search.suggest` (FR-012–FR-015, FR-017). Read-only — never
/// writes `canonical_target`.
///
/// # Errors
///
/// - [`ErrorCode::FramesetNotFound`] — unknown `frameset_id`.
/// - [`ErrorCode::ResolveOffline`] — online resolution disabled or the TAP
///   cone-search failed; non-blocking (FR-018), the caller proceeds without
///   a suggestion.
/// - [`ErrorCode::InternalDatabase`] — a local query failed.
pub async fn suggest(
    pool: &SqlitePool,
    resolver: &SimbadResolver,
    frameset_id: &str,
    reason: ConeSearchReason,
) -> Result<ConeSearchSuggestResponse, ContractError> {
    // #702: annotate every suggest run with its trigger (FR-017) so ingest
    // vs. on-demand ("Re-check") runs are distinguishable in logs — the
    // field carried no other observable effect before this (dead contract
    // field).
    tracing::debug!(frameset_id, reason = ?reason, "cone_search.suggest");

    repo::get_inbox_item(pool, frameset_id)
        .await
        .map_err(|_| not_found(format!("frameset not found: {frameset_id}")))?;

    let rows = repo::list_inbox_pointing(pool, frameset_id).await.map_err(db_err)?;
    let Some(pointing) = derive_pointing(&rows) else {
        return Ok(no_pointing_response());
    };

    let field = coords::field_from_optics(
        pointing.focal_length_mm,
        pointing.pixel_size_um,
        pointing.naxis1,
        pointing.naxis2,
    );
    let optics_known = field.is_some();
    let radius_deg = field.map_or(DEFAULT_RADIUS_DEG, |f| {
        f.radius(target_match::RadiusPolicy::Circumscribed).degrees()
    });

    let raw = resolver
        .resolve_position(pointing.ra_deg, pointing.dec_deg, radius_deg, FETCH_LIMIT)
        .await
        .map_err(|e| offline(format!("cone-search unavailable: {e}")))?;

    let mut enriched = Vec::with_capacity(raw.len());
    for m in raw {
        let separation_deg = m.separation_deg;
        let identity = resolver.enrich_position_match(m).await;
        enriched.push(ConeCandidate { identity, separation_deg });
    }
    let candidates = dedup_candidates(enriched);
    let in_field = in_field_indices(&candidates, field, &pointing);
    let primary = primary_index(&candidates, &in_field);

    // #698: pick which candidates make the response window BEFORE assembling
    // them — `select_for_display` keeps default-excluded/niche-tier clutter
    // from crowding a prominent survivor out of the fixed-size response, and
    // guarantees `primary` isn't silently dropped. Also avoids wasted
    // cache-warm/DB lookups (`assemble_suggestion`) for candidates that would
    // only be truncated away afterwards.
    let display = select_for_display(&candidates, &in_field, primary, RESPONSE_LIMIT);

    let mut suggestions = Vec::with_capacity(display.len());
    for i in display {
        suggestions.push(
            assemble_suggestion(
                pool,
                resolver,
                &candidates[i],
                pointing.source,
                primary == Some(i),
            )
            .await,
        );
    }
    // Display order stays nearest-first (FR-013) — `select_for_display` only
    // decided which candidates survive, not their order.
    suggestions.sort_by(|a, b| separation_order(a.separation_deg, b.separation_deg));

    Ok(ConeSearchSuggestResponse {
        pointing: ConeSearchPointing {
            source: pointing.source,
            center_ra_deg: Some(pointing.ra_deg),
            center_dec_deg: Some(pointing.dec_deg),
            radius_deg,
            optics_known,
        },
        suggestions,
    })
}

/// Rotation-aware in-field membership (FR-013): a circular TAP fetch is a
/// conservative superset; refine to the true (optionally rotated) rectangle
/// when optics are known. Unknown optics ⇒ the circular radius itself is the
/// footprint, every dedup'd candidate already qualifies.
fn in_field_indices(
    candidates: &[ConeCandidate],
    field: Option<target_match::Field>,
    pointing: &DerivedPointing,
) -> Vec<usize> {
    let Some(field) = field else {
        return (0..candidates.len()).collect();
    };
    let center = tm_skymath::Equatorial::j2000_lenient(pointing.ra_deg, pointing.dec_deg)
        .expect("derive_pointing only returns finite coords");
    let constraint = pointing.rotation_deg.map_or_else(
        || Constraint::frame(&field),
        |pa| Constraint::frame_rotated(&field, tm_skymath::Angle::from_degrees(pa)),
    );
    let objects: Vec<ConeSkyObject> = candidates
        .iter()
        .enumerate()
        .map(|(index, c)| ConeSkyObject {
            index,
            position: tm_skymath::Equatorial::j2000_lenient(c.identity.ra_deg, c.identity.dec_deg)
                .expect("SIMBAD-resolved candidates have finite coordinates"),
        })
        .collect();
    rank(center, &objects, constraint).into_iter().map(|m| m.object.index).collect()
}

/// Primary object (FR-015): nearest-to-centre among non-excluded in-field
/// candidates, tie-broken by catalogue prominence (OQ-1).
fn primary_index(candidates: &[ConeCandidate], in_field: &[usize]) -> Option<usize> {
    in_field.iter().copied().filter(|&i| !is_default_excluded(&candidates[i].identity)).min_by(
        |&a, &b| {
            separation_order(candidates[a].separation_deg, candidates[b].separation_deg).then_with(
                || {
                    prominence_tier(&candidates[b].identity)
                        .cmp(&prominence_tier(&candidates[a].identity))
                },
            )
        },
    )
}

/// Build one [`ConeSearchSuggestion`], looking up whether the candidate is
/// already an adopted `canonical_target` (informational only — `suggest`
/// itself never writes it) and warming the shared resolve cache with the
/// candidate's identity.
///
/// The cache warm is necessary, not cosmetic: `resolve_position`/
/// `enrich_position_match` bypass the facade's own cache-first `resolve`
/// entirely, so a cone-search candidate the user has never separately
/// searched/typed stays cache-cold; `target.cone_search.confirm`'s
/// `promote_by_id` requires the id to already be cache- or SQLite-resident,
/// so without this, confirming a genuinely fresh suggestion would always
/// fail (see `targeting_resolver::simbad::SimbadResolver::warm_cache`).
async fn assemble_suggestion(
    pool: &SqlitePool,
    resolver: &SimbadResolver,
    candidate: &ConeCandidate,
    source: PointingSource,
    is_primary: bool,
) -> ConeSearchSuggestion {
    resolver.warm_cache(&candidate.identity).await;
    let excluded = is_default_excluded(&candidate.identity);
    let confidence = confidence_for(source, is_primary, excluded);
    let canonical_target_id = match candidate.identity.simbad_oid {
        Some(oid) => targeting_resolver::cache::get_by_simbad_oid(pool, oid)
            .await
            .ok()
            .flatten()
            .map(|t| t.id.to_string()),
        None => None,
    };
    ConeSearchSuggestion {
        candidate: ConeSearchCandidateTarget {
            canonical_target_id,
            primary_designation: candidate.identity.primary_designation.clone(),
            common_name: candidate.identity.common_name.clone(),
            object_type: map_object_type(candidate.identity.object_type),
            ra_deg: candidate.identity.ra_deg,
            dec_deg: candidate.identity.dec_deg,
            magnitude: candidate.identity.v_mag,
            constellation: live_constellation(
                candidate.identity.ra_deg,
                candidate.identity.dec_deg,
            ),
        },
        separation_deg: candidate.separation_deg,
        confidence,
        preselected: confidence == ConeSearchConfidence::High,
        excluded,
    }
}

fn no_pointing_response() -> ConeSearchSuggestResponse {
    ConeSearchSuggestResponse {
        pointing: ConeSearchPointing {
            source: PointingSource::None,
            center_ra_deg: None,
            center_dec_deg: None,
            radius_deg: DEFAULT_RADIUS_DEG,
            optics_known: false,
        },
        suggestions: Vec::new(),
    }
}

// ── confirm ───────────────────────────────────────────────────────────────────

/// `target.cone_search.confirm` (FR-016, SC-006) — the single point at which
/// a cone-search suggestion becomes durable. Adopts the candidate (dedup on
/// `simbad_oid` → normalized designation, FR-007) via the existing in-use
/// promotion path (P1's `promote_by_id`, constitution §V — no duplicate
/// write path), then links it to the frameset by setting the `target`
/// property override (the same field-agnostic mechanism `inbox.reclassify`
/// T068 already uses to bind a light group's effective `OBJECT` value) to
/// the confirmed designation for every file in the frameset.
///
/// # Errors
///
/// - [`ErrorCode::FramesetNotFound`] — unknown `frameset_id`.
/// - [`ErrorCode::CandidateInvalid`] — neither an existing `canonicalTargetId`
///   nor a resolvable `primaryDesignation` was supplied.
/// - [`ErrorCode::InternalDatabase`] — a local query failed.
pub async fn confirm(
    pool: &SqlitePool,
    redb_cache: &dyn simbad_resolver::Cache,
    req: &ConeSearchConfirmRequest,
) -> Result<ConeSearchConfirmResponse, ContractError> {
    let item = repo::get_inbox_item(pool, &req.frameset_id)
        .await
        .map_err(|_| not_found(format!("frameset not found: {}", req.frameset_id)))?;

    let id = if let Some(existing) = &req.candidate.canonical_target_id {
        uuid::Uuid::parse_str(existing).map_err(|e| {
            ContractError::new(
                ErrorCode::CandidateInvalid,
                format!("canonicalTargetId '{existing}' is not a valid UUID: {e}"),
                ErrorSeverity::Blocking,
                false,
            )
        })?
    } else {
        // OQ-1/FR-007: prefer the cache's own oid-keyed identity over a
        // designation-derived guess. The redb cache dedups by `simbad_oid`
        // first (spec 052 P1) — if this physical object was already cached
        // under a DIFFERENT alias/primary_designation (e.g. the frame's
        // cone-search hit returned "M 31" but the user had previously
        // searched "NGC 224"), the cache kept the FIRST id assigned; a bare
        // `target_id_from_designation("M 31")` guess would miss it and
        // `promote_by_id` would then treat it as unknown. Falls back to the
        // designation-derived id (existing FR-007 behaviour) when no oid is
        // given or nothing is cached under it yet.
        let by_oid = match req.candidate.simbad_oid {
            Some(oid) => redb_cache.get_by_simbad_oid(oid).await.map_err(simbad_cache_err)?,
            None => None,
        };
        by_oid.map_or_else(
            || targeting::identity::target_id_from_designation(&req.candidate.primary_designation),
            |t| t.id,
        )
    };
    let was_durable_before =
        targeting_resolver::cache::get_by_id(pool, id).await.map_err(cache_err)?.is_some();

    let promoted =
        app_core_targets::target_resolve::promote_by_id(pool, redb_cache, id, &req.frameset_id)
            .await?;
    if !promoted {
        return Err(ContractError::new(
            ErrorCode::CandidateInvalid,
            format!(
                "candidate '{}' no longer resolves — resolve it before confirming",
                req.candidate.primary_designation
            ),
            ErrorSeverity::Blocking,
            false,
        ));
    }

    // Best-effort link: write the `target` override for every file in the
    // frameset so the confirmed designation becomes the effective OBJECT for
    // downstream apply/session propagation. Never fails the confirm itself —
    // the durable canonical_target write above already succeeded.
    if let Some(source_group_id) = &item.source_group_id {
        // File identity (size/mtime) recorded by the last classify (spec 041
        // FR-046) — threaded through so the durable override has a baseline
        // to compare against for staleness, same as `reclassify_v2`.
        let file_identity: HashMap<String, (Option<i64>, Option<String>)> =
            repo::list_inbox_file_metadata(pool, &req.frameset_id)
                .await
                .unwrap_or_default()
                .into_iter()
                .map(|m| (m.relative_file_path, (m.file_size_bytes, m.file_mtime)))
                .collect();

        if let Ok(rows) = repo::list_inbox_pointing(pool, &req.frameset_id).await {
            for row in rows {
                let (id_size, id_mtime) = file_identity
                    .get(row.relative_file_path.as_str())
                    .cloned()
                    .unwrap_or((None, None));
                let _ = repo::set_file_override(
                    pool,
                    source_group_id,
                    &row.relative_file_path,
                    "target",
                    &req.candidate.primary_designation,
                    id_size,
                    id_mtime.as_deref(),
                )
                .await;
            }
        }
    }

    Ok(ConeSearchConfirmResponse {
        canonical_target_id: id.to_string(),
        created: !was_durable_before,
        linked: true,
    })
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests;

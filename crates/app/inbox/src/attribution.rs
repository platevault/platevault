// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Inbox-confirm attribution pass (spec 008 Q27, F-Framing-5/6/10,
//! FR-019/FR-020/FR-022).
//!
//! Matches an incoming light-frame Inbox item against existing framings/
//! projects by target + optic-train + pointing/rotation (tolerance) and
//! returns **ranked suggestions** — a suggestion surface only, never an
//! auto-merge (FR-020). The user's pick ([`ChosenAttributionDto`]) is settled
//! by [`resolve_chosen_attribution`] and written by
//! [`PendingAttribution::write`] in the transaction where
//! [`crate::confirm::confirm`] opens the plan for review (FR-022).
//!
//! ## Composition point (Q22)
//!
//! This is the **first** pre-ingest pass at the confirm gate. The Q22
//! duplicate-detection sweep has no spec/code yet; when its iterate lands it
//! joins this same pass (calling [`compute_item_geometry`]'s per-file rows
//! before [`compute_candidates`] runs) rather than adding a second pass —
//! documented here as the composition point per F-Framing-5's task note.
//!
//! ## Geometry source
//!
//! Matching uses the item's **staged** (non-durable) `inbox_file_metadata`
//! rows — the only geometry available at confirm time, before any plan is
//! applied. Real `acquisition_session` rows (and their durable
//! `pointing_ra_deg`/`rotation_deg`/`optic_train_key` columns, migration
//! 0064) do not exist until the plan's light frames are folded into sessions
//! at apply completion (`app_core_targets::ingest_sessions`), which is also
//! where this pass's geometry-population counterpart populates them (F-Framing-5).
//!
//! ## Apply-path session binding
//!
//! A chosen attribution's target framing is recorded on the plan
//! (`plans.chosen_framing_id`, migration 0068) rather than applied to a
//! session immediately — no session exists yet. `ingest_sessions` reads it
//! back once the real session is created and adds the membership then
//! (F-Framing-10).

use std::collections::BTreeMap;

use app_core_lifecycle::lifecycle_use_case::StagedTransition;
use audit::bus::EventBus;
use audit::event_bus::Source;
use audit::{AuditLogEntry, Outcome, Severity};
use contracts_core::error_code::ErrorCode;
use contracts_core::framing::{
    AttributionAppliedDto, ChosenAttributionDto, ChosenAttributionKind,
    IngestionAttributionCandidateDto, IngestionAttributionKind,
};
use contracts_core::lifecycle::{ProjectState, ProjectTransitionRequest, TransitionActor};
use contracts_core::{ContractError, ErrorSeverity};
use domain_core::ids::{new_id, EntityId};
use domain_core::lifecycle::data_asset::EntityType;
use domain_core::lifecycle::ProjectState as DomainProjectState;
use domain_core::project::framing::Pointing;
use persistence_core::repositories::audit_writes;
use persistence_inbox::repositories::inbox as inbox_repo;
use persistence_plans::repositories::plans as plans_repo;
use persistence_plans::repositories::projects as projects_repo;
use persistence_targets::repositories::framing as framing_repo;
use persistence_targets::repositories::q_resolver;
use sessions::{
    angular_separation_deg, optic_train_key as compute_optic_train_key,
    rotation_axial_distance_deg, ToleranceParams,
};
use sqlx::{SqliteConnection, SqlitePool};

// Import canonical mapper so `.map_err(db_err)` works identically to the
// previous local definition but now correctly routes NotFound to Blocking
// instead of Fatal (bd astro-plan-kyo7.88).
use app_core_errors::db_err;

/// Load the clustering tolerance tunables from Settings (F-Framing-11, R11a).
/// `SettingsState::default()` reproduces `ToleranceParams::defaults()`
/// bit-for-bit, so an empty settings table behaves exactly as before this
/// wiring landed.
#[allow(clippy::cast_possible_truncation)]
async fn tolerance_params(pool: &SqlitePool) -> Result<ToleranceParams, ContractError> {
    let settings =
        persistence_lifecycle::repositories::settings::load_settings(pool).await.map_err(db_err)?;
    Ok(ToleranceParams {
        pointing_fraction_of_fov: settings.framing_pointing_fraction_of_fov,
        pointing_fallback_deg: settings.framing_pointing_fallback_deg,
        rotation_tolerance_deg: settings.framing_rotation_tolerance_deg as f32,
        mosaic_envelope_fraction_of_fov: settings.framing_mosaic_envelope_fraction_of_fov,
    })
}

// ── Item geometry (staged, non-durable) ─────────────────────────────────────

/// Representative geometry for an Inbox item, computed from its staged
/// `inbox_file_metadata` rows (F-Framing-5).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ItemGeometry {
    pub optic_train_key: Option<String>,
    pub pointing: Option<Pointing>,
    pub rotation_deg: Option<f32>,
    pub fov_diagonal_deg: Option<f64>,
    /// Resolved via a cache-only normalized-alias lookup against the raw
    /// `OBJECT` header value (never a live resolver call — attribution is a
    /// suggestion surface; the user reviews every pick, so a cache-only best
    /// effort is honest and cheap). `None` when no file carries a resolvable
    /// `OBJECT`.
    pub resolved_target_id: Option<String>,
}

impl ItemGeometry {
    /// NULL-geometry exclusion (Q16/R11 precedent): a framing cannot be
    /// created without a representative pointing/rotation/optic-train.
    #[must_use]
    pub const fn has_framing_geometry(&self) -> bool {
        self.optic_train_key.is_some() && self.pointing.is_some() && self.rotation_deg.is_some()
    }
}

/// Compute an item's representative geometry from its staged per-file
/// metadata (F-Framing-5). Never errors on missing/partial data — an item
/// with no geometry simply yields an [`ItemGeometry::default`] (excluded from
/// matching, mirroring the NULL-geometry-sessions precedent).
///
/// # Errors
/// Returns [`ContractError`] (`internal.database`) on a query failure.
pub async fn compute_item_geometry(
    pool: &SqlitePool,
    inbox_item_id: &str,
) -> Result<ItemGeometry, ContractError> {
    let rows =
        inbox_repo::list_inbox_attribution_geometry(pool, inbox_item_id).await.map_err(db_err)?;

    let mut optic_train_key = None;
    let mut fov_diagonal_deg = None;
    let mut object_raw: Option<String> = None;
    let (mut dec_sum, mut pointing_n) = (0.0_f64, 0_u32);
    let mut ra_mean = skymath::CircularMean::new();
    // Axial, not circular: the consumer compares rotation with
    // `rotation_axial_distance_deg` (a frame turned 180 deg by a meridian flip
    // is the same framing), and the circular mean of 10 and 190 deg is
    // undefined. Same accumulator as `sessions::clustering`.
    let mut rotation_mean = skymath::AxialMean::new();

    for row in &rows {
        if optic_train_key.is_none() {
            optic_train_key = compute_optic_train_key(
                row.telescop.as_deref(),
                row.instrume.as_deref(),
                row.focal_length_mm,
            );
        }
        if fov_diagonal_deg.is_none() {
            if let (Some(focal), Some(px), Some(x), Some(y)) =
                (row.focal_length_mm, row.pixel_size_um, row.naxis1, row.naxis2)
            {
                fov_diagonal_deg = sessions::fov_diagonal_deg(focal, px, x, y);
            }
        }
        if let (Some(ra), Some(dec)) = (row.ra_deg, row.dec_deg) {
            ra_mean.push(skymath::Angle::from_degrees(ra));
            dec_sum += dec;
            pointing_n += 1;
        }
        if let Some(rot) = row.rotator_angle_deg {
            rotation_mean.push(skymath::Angle::from_degrees(rot));
        }
        if object_raw.is_none() {
            if let Some(o) = row.object.as_deref().map(str::trim).filter(|o| !o.is_empty()) {
                object_raw = Some(o.to_owned());
            }
        }
    }

    let pointing = ra_mean
        .mean()
        .map(|ra| Pointing { ra_deg: ra.degrees(), dec_deg: dec_sum / f64::from(pointing_n) });
    // Axial mean lives in [0, 180); an f64 -> f32 narrows precision, not range.
    #[allow(clippy::cast_possible_truncation)]
    let rotation_deg = rotation_mean.mean().map(|a| a.degrees() as f32);

    let resolved_target_id = match object_raw {
        Some(raw) => {
            let normalized = targeting::normalize::normalize(&raw);
            q_resolver::select_target_id_by_normalized_alias(pool, &normalized)
                .await
                .map_err(db_err)?
        }
        None => None,
    };

    Ok(ItemGeometry {
        optic_train_key,
        pointing,
        rotation_deg,
        fov_diagonal_deg,
        resolved_target_id,
    })
}

// ── Candidate ranking (F-Framing-5) ─────────────────────────────────────────

/// Compute ranked attribution candidates for an item's geometry (FR-019).
///
/// Prefilter: framings sharing the item's exact `optic_train_key` (a cheap,
/// coarse SQL cut per F-Framing-5's task note — tolerance math runs only over
/// this already-narrow candidate set, itself further partitioned per project
/// below, which is the "coarse sky bin" this prefilter provides in practice).
///
/// Always returns at least one candidate: a trailing zero-score `new_project`
/// candidate with no `projectId`, so the UI always has a pick even when
/// nothing matched.
///
/// # Errors
/// Returns [`ContractError`] (`internal.database`) on a query failure.
pub async fn compute_candidates(
    pool: &SqlitePool,
    geometry: &ItemGeometry,
) -> Result<Vec<IngestionAttributionCandidateDto>, ContractError> {
    let mut candidates = Vec::new();
    let mut matched_project_ids: std::collections::BTreeSet<String> =
        std::collections::BTreeSet::new();

    if let (Some(optic_train_key), Some(item_pointing), Some(item_rotation)) =
        (&geometry.optic_train_key, geometry.pointing, geometry.rotation_deg)
    {
        same_optic_train_candidates(
            pool,
            optic_train_key,
            item_pointing,
            item_rotation,
            geometry.resolved_target_id.as_deref(),
            geometry.fov_diagonal_deg,
            &mut candidates,
            &mut matched_project_ids,
        )
        .await?;
    }

    if let Some(target_id) = &geometry.resolved_target_id {
        flag_optic_difference_candidates(pool, target_id, &matched_project_ids, &mut candidates)
            .await?;
    }

    candidates.sort_by(|a, b| {
        b.match_score.partial_cmp(&a.match_score).unwrap_or(std::cmp::Ordering::Equal)
    });

    // Trailing fallback: always at least one candidate.
    candidates.push(IngestionAttributionCandidateDto {
        kind: IngestionAttributionKind::NewProject,
        project_id: None,
        framing_id: None,
        target_id: geometry.resolved_target_id.clone(),
        match_score: 0.0,
        reopen: None,
        optic_mismatch: None,
    });

    Ok(candidates)
}

/// The `add_to_framing` / `new_framing` half of [`compute_candidates`]:
/// projects reachable via the optic-train prefilter (FR-019). Populates
/// `matched_project_ids` so the `flag_optic_difference` pass can skip
/// projects already covered here.
#[allow(clippy::too_many_arguments)]
async fn same_optic_train_candidates(
    pool: &SqlitePool,
    optic_train_key: &str,
    item_pointing: Pointing,
    item_rotation: f32,
    resolved_target_id: Option<&str>,
    fov_diagonal_deg: Option<f64>,
    candidates: &mut Vec<IngestionAttributionCandidateDto>,
    matched_project_ids: &mut std::collections::BTreeSet<String>,
) -> Result<(), ContractError> {
    let same_optic = framing_repo::list_framings_by_optic_train_key(pool, optic_train_key)
        .await
        .map_err(db_err)?;

    let mut by_project: BTreeMap<String, Vec<framing_repo::FramingRow>> = BTreeMap::new();
    for f in same_optic {
        by_project.entry(f.project_id.clone()).or_default().push(f);
    }

    let params = tolerance_params(pool).await?;
    for (project_id, framings) in &by_project {
        let Ok(project) = projects_repo::get_project(pool, project_id).await else {
            continue; // dangling reference — skip rather than fail the whole pass
        };
        let project_target_id = projects_repo::get_project_canonical_target_id(pool, project_id)
            .await
            .map_err(db_err)?;

        // Non-mosaic projects require target equality (FR-016); mosaic
        // projects replace it with the optic-train match already applied by
        // the prefilter above (FR-019 relaxation).
        if !project.is_mosaic {
            let target_matches =
                resolved_target_id.zip(project_target_id.as_deref()).is_some_and(|(a, b)| a == b);
            if !target_matches {
                continue;
            }
        }

        // No FOV fallback is defined for the mosaic envelope specifically
        // (R11a); both cases fall back to the same fixed absolute default.
        let pointing_tolerance_deg = fov_diagonal_deg.map_or(params.pointing_fallback_deg, |fov| {
            if project.is_mosaic {
                params.mosaic_envelope_fraction_of_fov * fov
            } else {
                params.pointing_fraction_of_fov * fov
            }
        });

        let best = best_matching_framing(
            framings,
            item_pointing,
            item_rotation,
            pointing_tolerance_deg,
            params.rotation_tolerance_deg,
        );

        matched_project_ids.insert(project_id.clone());
        candidates.push(match best {
            Some((f, dist)) => IngestionAttributionCandidateDto {
                kind: IngestionAttributionKind::AddToFraming,
                project_id: Some(project_id.clone()),
                framing_id: Some(f.id.clone()),
                target_id: f.target_id.clone(),
                match_score: match_score_from_distance(dist, pointing_tolerance_deg),
                reopen: Some(
                    DomainProjectState::parse_str(&project.lifecycle)
                        .is_some_and(DomainProjectState::reopens_on_new_data),
                ),
                optic_mismatch: None,
            },
            // US6 AS3: a mosaic project's first NEW panel (pointing matches
            // no existing framing) still suggests this project, via
            // add-as-new-framing.
            None => IngestionAttributionCandidateDto {
                kind: IngestionAttributionKind::NewFraming,
                project_id: Some(project_id.clone()),
                framing_id: None,
                target_id: project_target_id,
                match_score: 0.5,
                reopen: Some(
                    DomainProjectState::parse_str(&project.lifecycle)
                        .is_some_and(DomainProjectState::reopens_on_new_data),
                ),
                optic_mismatch: None,
            },
        });
    }
    Ok(())
}

/// The closest framing (by pointing distance, then rotation tolerance) among
/// `framings`, or `None` when nothing is within tolerance of either axis.
fn best_matching_framing(
    framings: &[framing_repo::FramingRow],
    item_pointing: Pointing,
    item_rotation: f32,
    pointing_tolerance_deg: f64,
    rotation_tolerance_deg: f32,
) -> Option<(&framing_repo::FramingRow, f64)> {
    let mut best: Option<(&framing_repo::FramingRow, f64)> = None;
    for f in framings {
        let f_pointing = Pointing { ra_deg: f.pointing_ra_deg, dec_deg: f.pointing_dec_deg };
        let dist = angular_separation_deg(item_pointing, f_pointing);
        if dist > pointing_tolerance_deg {
            continue;
        }
        #[allow(clippy::cast_possible_truncation)]
        let f_rotation = f.rotation_deg as f32;
        let rot_dist = rotation_axial_distance_deg(item_rotation, f_rotation);
        if rot_dist > f64::from(rotation_tolerance_deg) {
            continue;
        }
        if best.is_none_or(|(_, best_dist)| dist < best_dist) {
            best = Some((f, dist));
        }
    }
    best
}

/// The `flag_optic_difference` half of [`compute_candidates`]: projects
/// matched by target whose framings' optic-train did NOT already produce a
/// same-optic-train candidate (mosaic projects are excluded — the mosaic
/// relaxation already covers them via the optic-train prefilter).
async fn flag_optic_difference_candidates(
    pool: &SqlitePool,
    target_id: &str,
    matched_project_ids: &std::collections::BTreeSet<String>,
    candidates: &mut Vec<IngestionAttributionCandidateDto>,
) -> Result<(), ContractError> {
    let target_projects = projects_repo::list_projects_by_canonical_target_id(pool, target_id)
        .await
        .map_err(db_err)?;
    for project in target_projects {
        if project.is_mosaic || matched_project_ids.contains(&project.id) {
            continue;
        }
        candidates.push(IngestionAttributionCandidateDto {
            kind: IngestionAttributionKind::FlagOpticDifference,
            project_id: Some(project.id),
            framing_id: None,
            target_id: Some(target_id.to_owned()),
            match_score: 0.3,
            reopen: Some(
                DomainProjectState::parse_str(&project.lifecycle)
                    .is_some_and(DomainProjectState::reopens_on_new_data),
            ),
            optic_mismatch: Some(true),
        });
    }
    Ok(())
}

/// Ranking key: 1.0 at zero distance, linearly decaying to 0.0 at the
/// tolerance boundary. Clamped so a caller-side float edge case never yields
/// a negative score.
#[allow(clippy::cast_possible_truncation)]
fn match_score_from_distance(distance_deg: f64, tolerance_deg: f64) -> f32 {
    if tolerance_deg <= 0.0 {
        return 1.0;
    }
    (1.0 - (distance_deg / tolerance_deg).clamp(0.0, 1.0)) as f32
}

// ── Read-only suggest surface (F-Framing-5/10) ──────────────────────────────

/// Ranked attribution candidates for an Inbox item, read-only (FR-019).
///
/// This is the **suggest** half of FR-022: the UI calls it *before*
/// `inbox.confirm` so the user can pick, then sends the pick as the confirm
/// request's `chosenAttribution`. Reading candidates out of the confirm
/// response instead is unusable — that confirm has already created the plan
/// that [`crate::confirm::confirm`]'s open-plan guard then refuses to confirm
/// over, so the pick could never be sent (issue #943).
///
/// Returns an empty list for non-light items, mirroring
/// [`crate::confirm::confirm`]'s light-frame gate: attribution applies to
/// light frames only, so there is nothing to suggest.
///
/// # Errors
/// Returns [`ContractError`] (`internal.database`) on a query failure. Unlike
/// the confirm-time pass — which degrades to "no candidates" rather than lose
/// a user's confirm — a failure here is surfaced: nothing is at stake but the
/// suggestion itself, and a silent empty list would be indistinguishable from
/// an honest no-match.
pub async fn suggest_candidates(
    pool: &SqlitePool,
    inbox_item_id: &str,
) -> Result<Vec<IngestionAttributionCandidateDto>, ContractError> {
    let evidence_rows = inbox_repo::list_evidence(pool, inbox_item_id).await.map_err(db_err)?;
    if !crate::confirm::evidence_is_light(&evidence_rows) {
        return Ok(Vec::new());
    }
    let geometry = compute_item_geometry(pool, inbox_item_id).await?;
    compute_candidates(pool, &geometry).await
}

// ── Apply-path (F-Framing-10, F-Framing-6) ──────────────────────────────────

/// Result of applying a [`ChosenAttributionDto`] — see [`AttributionAppliedDto`].
pub type AppliedAttribution = AttributionAppliedDto;

/// The user's attribution pick (FR-022), checked against the database and
/// settled: [`resolve_chosen_attribution`] reads, [`Self::write`] writes in
/// the transaction that opens the plan for review, and
/// [`WrittenAttribution::publish`] announces it once that commits.
///
/// bd astro-plan-ri2e2: the writes ride the plan-opening transaction, so a
/// confirm refused there (a stale or removed master, a discarded draft) or
/// failing on a later write leaves none of them: no framing or project that
/// no plan will give frames, no completed project reopened for frames that
/// will not arrive, and no audit row naming a plan that does not exist.
#[derive(Debug)]
pub struct PendingAttribution {
    kind: ChosenAttributionKind,
    /// The request's `framingId`, recorded on the audit row as `chosenFramingId`.
    chosen_framing_id: Option<String>,
    project: ProjectPick,
    framing: FramingPick,
}

#[derive(Debug)]
enum ProjectPick {
    Existing(String),
    /// `new_project`: the minimal project to create (F-Framing-10).
    New {
        id: String,
        canonical_target_id: Option<String>,
    },
}

#[derive(Debug)]
enum FramingPick {
    Existing(String),
    New(NewFraming),
}

/// A framing to create from the item's geometry snapshot.
#[derive(Debug)]
struct NewFraming {
    id: String,
    target_id: Option<String>,
    optic_train_key: String,
    pointing: Pointing,
    rotation_deg: f32,
    tolerance_pointing: f64,
    tolerance_rotation_deg: f32,
}

/// Check the user's attribution pick against the database and settle what
/// it writes (FR-022): the framing/project the kind requires, from
/// `geometry`'s snapshot. Reads only; `None` for `unassigned`.
///
/// # Errors
/// - `attribution.geometry_unavailable` — `new_framing` / `flag_optic_difference`
///   / `new_project` requires creating a framing, but `geometry` has no
///   pointing/rotation/optic-train (Q16 NULL-geometry precedent — no
///   fabricated snapshot).
/// - `framing.not_found` / `project.not_found` — a referenced id doesn't exist.
/// - `ContractError` on internal database failure.
pub async fn resolve_chosen_attribution(
    pool: &SqlitePool,
    geometry: &ItemGeometry,
    chosen: &ChosenAttributionDto,
) -> Result<Option<PendingAttribution>, ContractError> {
    let (project, framing) = match chosen.kind {
        ChosenAttributionKind::Unassigned => return Ok(None),
        ChosenAttributionKind::AddToFraming => {
            let framing_id = chosen.framing_id.as_deref().ok_or_else(|| {
                validation_err("chosenAttribution.framingId is required for add_to_framing")
            })?;
            let framing =
                framing_repo::get_framing(pool, framing_id).await.map_err(map_db_not_found)?;
            (ProjectPick::Existing(framing.project_id), FramingPick::Existing(framing.id))
        }
        ChosenAttributionKind::NewFraming | ChosenAttributionKind::FlagOpticDifference => {
            let project_id = chosen.project_id.as_deref().ok_or_else(|| {
                validation_err(
                    "chosenAttribution.projectId is required for new_framing / flag_optic_difference",
                )
            })?;
            let project =
                projects_repo::get_project(pool, project_id).await.map_err(map_db_not_found)?;
            let framing = new_framing(pool, geometry, Some(&project)).await?;
            (ProjectPick::Existing(project.id), FramingPick::New(framing))
        }
        ChosenAttributionKind::NewProject => {
            let framing = new_framing(pool, geometry, None).await?;
            let project = ProjectPick::New {
                id: new_id(),
                canonical_target_id: geometry.resolved_target_id.clone(),
            };
            (project, FramingPick::New(framing))
        }
    };
    Ok(Some(PendingAttribution {
        kind: chosen.kind,
        chosen_framing_id: chosen.framing_id.clone(),
        project,
        framing,
    }))
}

impl PendingAttribution {
    /// Write the pick on `conn`, inside the transaction that opens `plan_id`
    /// for review: create the framing/project it settled, persist the pick
    /// on the plan (`plans.chosen_framing_id`) for `ingest_sessions` to bind
    /// once the real session exists, record the attribution audit row, and
    /// honor the F-Framing-6 completed-project reopen. Nothing is published
    /// until [`WrittenAttribution::publish`].
    ///
    /// # Errors
    /// `ContractError` on an internal database or audit failure, or when the
    /// reopen transition is refused. The caller rolls the transaction back,
    /// so none of the writes stay.
    pub async fn write(
        self,
        conn: &mut SqliteConnection,
        plan_id: &str,
    ) -> Result<WrittenAttribution, ContractError> {
        let project_id = match self.project {
            ProjectPick::Existing(id) => id,
            ProjectPick::New { id, canonical_target_id } => {
                insert_project_for_attribution(conn, &id, canonical_target_id.as_deref()).await?;
                id
            }
        };
        let framing_id = match self.framing {
            FramingPick::Existing(id) => id,
            FramingPick::New(framing) => {
                framing.insert(conn, &project_id).await?;
                framing.id
            }
        };

        plans_repo::set_chosen_framing_id(&mut *conn, plan_id, &framing_id)
            .await
            .map_err(db_err)?;

        let mut event_payload = serde_json::json!({
            "planId": plan_id,
            "kind": chosen_kind_str(self.kind),
            "projectId": project_id,
            "framingId": framing_id,
        });
        if let (Some(obj), Some(source_framing)) =
            (event_payload.as_object_mut(), self.chosen_framing_id)
        {
            obj.insert("chosenFramingId".to_owned(), serde_json::Value::String(source_framing));
        }
        write_attribution_audit(conn, &project_id, &event_payload).await?;

        // F-Framing-6: completed-project match -> add + reopen (Q25 revoke/warn).
        let project = projects_repo::get_project(&mut *conn, &project_id).await.map_err(db_err)?;
        let (reopen, raw_subs_archived_warning) =
            if DomainProjectState::parse_str(&project.lifecycle)
                .is_some_and(DomainProjectState::reopens_on_new_data)
            {
                reopen_completed_project(conn, &project_id).await?
            } else {
                (None, false)
            };

        Ok(WrittenAttribution {
            applied: AttributionAppliedDto {
                project_id,
                framing_id: Some(framing_id),
                reopened: reopen.is_some(),
                raw_subs_archived_warning,
            },
            event_payload,
            reopen,
        })
    }
}

/// A pick [`PendingAttribution::write`] wrote inside a transaction that has
/// not committed yet. Its events wait for [`Self::publish`].
#[derive(Debug)]
#[must_use = "publish the attribution once its transaction commits"]
pub struct WrittenAttribution {
    applied: AttributionAppliedDto,
    event_payload: serde_json::Value,
    reopen: Option<StagedTransition>,
}

impl WrittenAttribution {
    /// Announce the committed pick: `attribution.applied` for the live UI,
    /// then the reopen's `lifecycle.transition.applied`. Best-effort, like
    /// the emit in [`EventBus::write_audit`]: the audit row that committed
    /// with the plan is the authoritative record, so a failed emit is logged
    /// rather than returned.
    pub async fn publish(self, bus: &EventBus) -> AttributionAppliedDto {
        if let Err(err) = bus.publish(ATTRIBUTION_APPLIED, Source::User, self.event_payload).await {
            tracing::warn!(
                topic = ATTRIBUTION_APPLIED,
                error = %err,
                "attribution emit failed after the plan committed; audit_log_entry row is authoritative"
            );
        }
        if let Some(reopen) = self.reopen {
            reopen.publish(bus).await;
        }
        self.applied
    }
}

/// Trigger of the attribution audit row and topic of its event.
const ATTRIBUTION_APPLIED: &str = "attribution.applied";

fn validation_err(msg: &str) -> ContractError {
    ContractError::new(
        ErrorCode::AttributionGeometryUnavailable,
        msg,
        ErrorSeverity::Blocking,
        false,
    )
}

fn map_db_not_found(e: persistence_core::DbError) -> ContractError {
    match e {
        persistence_core::DbError::NotFound(msg) => {
            let code = if msg.contains("framing") {
                ErrorCode::FramingNotFound
            } else {
                ErrorCode::ProjectNotFound
            };
            ContractError::new(code, msg, ErrorSeverity::Blocking, false)
        }
        other => db_err(other),
    }
}

fn chosen_kind_str(kind: ChosenAttributionKind) -> &'static str {
    match kind {
        ChosenAttributionKind::AddToFraming => "add_to_framing",
        ChosenAttributionKind::NewFraming => "new_framing",
        ChosenAttributionKind::FlagOpticDifference => "flag_optic_difference",
        ChosenAttributionKind::NewProject => "new_project",
        ChosenAttributionKind::Unassigned => "unassigned",
    }
}

/// Settle the framing to create from `geometry`'s snapshot (`new_framing` /
/// `flag_optic_difference` / `new_project` kinds). Mosaic projects' framings
/// inherit the project's declared target (FR-017); other projects' use the
/// resolved target (may be `None`). `project` is `None` for the project
/// `new_project` creates, which is never a mosaic.
async fn new_framing(
    pool: &SqlitePool,
    geometry: &ItemGeometry,
    project: Option<&projects_repo::ProjectRow>,
) -> Result<NewFraming, ContractError> {
    let (Some(optic_train_key), Some(pointing), Some(rotation_deg)) =
        (&geometry.optic_train_key, geometry.pointing, geometry.rotation_deg)
    else {
        return Err(ContractError::new(
            ErrorCode::AttributionGeometryUnavailable,
            "This item has no pointing/rotation/optic-train data staged from its FITS/XISF \
             headers, so a new framing cannot be created for it.",
            ErrorSeverity::Blocking,
            false,
        ));
    };

    let target_id = match project {
        Some(project) if project.is_mosaic => {
            projects_repo::get_project_canonical_target_id(pool, &project.id)
                .await
                .map_err(db_err)?
        }
        _ => geometry.resolved_target_id.clone(),
    };

    let params = tolerance_params(pool).await?;
    let (tolerance_pointing, _is_fallback) =
        geometry.fov_diagonal_deg.map_or((params.pointing_fallback_deg, true), |fov| {
            (params.pointing_fraction_of_fov * fov, false)
        });

    Ok(NewFraming {
        id: new_id(),
        target_id,
        optic_train_key: optic_train_key.clone(),
        pointing,
        rotation_deg,
        tolerance_pointing,
        tolerance_rotation_deg: params.rotation_tolerance_deg,
    })
}

impl NewFraming {
    async fn insert(
        &self,
        conn: &mut SqliteConnection,
        project_id: &str,
    ) -> Result<(), ContractError> {
        framing_repo::insert_framing(
            &mut *conn,
            &framing_repo::InsertFraming {
                id: &self.id,
                project_id,
                target_id: self.target_id.as_deref(),
                optic_train_key: &self.optic_train_key,
                pointing_ra_deg: self.pointing.ra_deg,
                pointing_dec_deg: self.pointing.dec_deg,
                rotation_deg: f64::from(self.rotation_deg),
                tolerance_pointing: self.tolerance_pointing,
                tolerance_rotation_deg: f64::from(self.tolerance_rotation_deg),
                clustering: "suggested",
            },
        )
        .await
        .map_err(db_err)?;
        Ok(())
    }
}

/// Create a minimal project for `new_project` attribution (F-Framing-10).
///
/// A deliberately minimal DB-metadata-only insert — no folder-structure
/// filesystem plan (unlike `project.create`, spec 008's full use case).
/// Framing membership is DB metadata (Q27 precedent: "no §II plan is
/// generated for it"), and this extends that precedent to the project row
/// itself when it is auto-created purely to receive an attribution pick: the
/// project starts `setup_incomplete` with a placeholder name/path, same as
/// any other freshly created project, and the user completes its name/path/
/// sources via the normal project edit flow.
async fn insert_project_for_attribution(
    conn: &mut SqliteConnection,
    project_id: &str,
    canonical_target_id: Option<&str>,
) -> Result<(), ContractError> {
    let short = project_id.chars().take(8).collect::<String>();
    projects_repo::insert_project(
        &mut *conn,
        &projects_repo::InsertProject {
            id: project_id,
            name: &format!("Untitled Project {short}"),
            tool: "PixInsight",
            lifecycle: "setup_incomplete",
            path: &format!("projects/{project_id}"),
            notes: None,
            canonical_target_id,
            is_mosaic: false,
        },
    )
    .await
    .map_err(db_err)?;
    Ok(())
}

/// F-Framing-6: `completed -> processing` reopen via the existing spec-009
/// edge, with the Q25 raw-subs-archived warning, written on `conn`. Returns
/// the staged transition (`None` only for a same-state noop) and the warning.
async fn reopen_completed_project(
    conn: &mut SqliteConnection,
    project_id: &str,
) -> Result<(Option<StagedTransition>, bool), ContractError> {
    let entity_id = uuid::Uuid::parse_str(project_id).map_err(|_| {
        ContractError::new(
            ErrorCode::ProjectNotFound,
            format!("project id {project_id} is not a valid uuid"),
            ErrorSeverity::Blocking,
            false,
        )
    })?;

    let warning = projects_repo::has_archived_raw_frames_for_project(&mut *conn, project_id)
        .await
        .map_err(db_err)?;

    let reopen = app_core_lifecycle::transition_use_case::apply_transition_conn(
        conn,
        contracts_core::lifecycle::TransitionRequest::Project(ProjectTransitionRequest {
            contract_version: "2.0.0".to_owned(),
            request_id: uuid::Uuid::new_v4(),
            entity_id,
            current_state: ProjectState::Completed,
            next_state: ProjectState::Processing,
            action_label: Some("Inbox-confirm attribution: add + reopen".to_owned()),
            actor: TransitionActor::User,
        }),
    )
    .await
    .map_err(|err| {
        ContractError::new(
            ErrorCode::ProjectReadOnly,
            format!("reopen of completed project {project_id} was refused: {}", err.message),
            ErrorSeverity::Blocking,
            false,
        )
    })?;

    Ok((reopen, warning))
}

/// Deterministic `entity_id` for the attribution audit row: parses the
/// project id as a real UUID (every persisted project id is one), falling
/// back to a stable UUIDv5 derivation only if that ever fails — mirrors
/// `app_core::framing::framing_entity_id`.
fn attribution_entity_id(id: &str) -> EntityId {
    uuid::Uuid::parse_str(id).map_or_else(
        |_| {
            let ns =
                uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_DNS, b"astro-plan.audit.attribution");
            EntityId::from_uuid(uuid::Uuid::new_v5(&ns, id.as_bytes()))
        },
        EntityId::from_uuid,
    )
}

/// The durable half of `EventBus::write_audit`, on `conn`: the attribution's
/// `audit_log_entry` row commits with the plan. Its event goes out in
/// [`WrittenAttribution::publish`].
async fn write_attribution_audit(
    conn: &mut SqliteConnection,
    project_id: &str,
    payload: &serde_json::Value,
) -> Result<(), ContractError> {
    let entry = AuditLogEntry::new(
        EntityType::Project,
        attribution_entity_id(project_id),
        ATTRIBUTION_APPLIED,
        "user",
        Outcome::Applied,
        Severity::Workflow,
        EntityId::new(),
    )
    .with_payload(payload.clone());
    audit_writes::insert_audit_entry_conn(conn, &entry).await.map_err(|e| {
        ContractError::new(ErrorCode::InternalAudit, e.to_string(), ErrorSeverity::Warning, false)
    })
}

#[cfg(test)]
mod tests;

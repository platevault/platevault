// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

#[test]
fn match_score_is_one_at_zero_distance() {
    assert!((match_score_from_distance(0.0, 0.2) - 1.0).abs() < f32::EPSILON);
}

#[test]
fn match_score_decays_to_zero_at_tolerance_boundary() {
    assert!((match_score_from_distance(0.2, 0.2) - 0.0).abs() < f32::EPSILON);
}

#[test]
fn match_score_clamps_beyond_tolerance() {
    assert!((match_score_from_distance(0.5, 0.2) - 0.0).abs() < f32::EPSILON);
}

#[test]
fn has_framing_geometry_requires_all_three_fields() {
    let complete = ItemGeometry {
        optic_train_key: Some("a|b|400".to_owned()),
        pointing: Some(Pointing { ra_deg: 10.0, dec_deg: 20.0 }),
        rotation_deg: Some(0.0),
        ..ItemGeometry::default()
    };
    assert!(complete.has_framing_geometry());

    let missing_rotation = ItemGeometry { rotation_deg: None, ..complete };
    assert!(!missing_rotation.has_framing_geometry());

    assert!(!ItemGeometry::default().has_framing_geometry());
}

// ── DB-backed integration tests ────────────────────────────────────────

use persistence_core::Database;
use persistence_inbox::repositories::inbox::UpsertFileMetadata;

async fn test_db() -> persistence_core::Database {
    persistence_core::test_support::setup_db().await
}

async fn seed_inbox_item(pool: &SqlitePool, item_id: &str) {
    sqlx::query(
        "INSERT INTO inbox_items \
         (id, root_id, relative_path, group_key, discovered_at, last_scanned_at, state, lane) \
         VALUES (?, 'root-1', '2026-01-01/lights', '', \
                 '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', 'pending_classification', 'fits')",
    )
    .bind(item_id)
    .execute(pool)
    .await
    .unwrap();
}

#[allow(clippy::too_many_arguments)]
async fn seed_geometry_row(
    pool: &SqlitePool,
    item_id: &str,
    path: &str,
    ra_deg: f64,
    dec_deg: f64,
    rotator_angle_deg: f64,
    object: Option<&str>,
) {
    persistence_inbox::repositories::inbox::upsert_inbox_file_metadata(
        pool,
        &UpsertFileMetadata {
            inbox_item_id: item_id,
            relative_file_path: path,
            telescop: Some("RASA 8"),
            instrume: Some("ASI2600MM"),
            focal_length_mm: Some(400.0),
            pixel_size_um: Some(3.76),
            naxis1: Some(6248),
            naxis2: Some(4176),
            ra_deg: Some(ra_deg),
            dec_deg: Some(dec_deg),
            rotator_angle_deg: Some(rotator_angle_deg),
            object,
            ..Default::default()
        },
    )
    .await
    .unwrap();
}

async fn seed_canonical_target(pool: &SqlitePool, id: &str, alias: &str) {
    sqlx::query(
        "INSERT INTO canonical_target \
            (id, simbad_oid, primary_designation, object_type, ra_deg, dec_deg, source, resolved_at) \
         VALUES (?, NULL, ?, 'nebula', 83.633, 22.0145, 'resolved', '2026-01-01T00:00:00Z')",
    )
    .bind(id)
    .bind(alias)
    .execute(pool)
    .await
    .unwrap();
    let normalized = targeting::normalize::normalize(alias);
    sqlx::query(
        "INSERT INTO target_alias (id, target_id, alias, normalized, kind) \
         VALUES (?, ?, ?, ?, 'designation')",
    )
    .bind(format!("alias-{id}"))
    .bind(id)
    .bind(alias)
    .bind(normalized)
    .execute(pool)
    .await
    .unwrap();
}

async fn seed_project(pool: &SqlitePool, id: &str, lifecycle: &str, is_mosaic: bool) {
    projects_repo::insert_project(
        pool,
        &projects_repo::InsertProject {
            id,
            name: &format!("Project {id}"),
            tool: "PixInsight",
            lifecycle,
            path: &format!("projects/{id}"),
            notes: None,
            canonical_target_id: None,
            is_mosaic,
        },
    )
    .await
    .unwrap();
}

#[allow(clippy::too_many_arguments)]
async fn seed_framing(
    pool: &SqlitePool,
    id: &str,
    project_id: &str,
    target_id: Option<&str>,
    ra_deg: f64,
    dec_deg: f64,
    rotation_deg: f64,
) {
    framing_repo::insert_framing(
        pool,
        &framing_repo::InsertFraming {
            id,
            project_id,
            target_id,
            optic_train_key: "rasa 8|asi2600mm|400",
            pointing_ra_deg: ra_deg,
            pointing_dec_deg: dec_deg,
            rotation_deg,
            tolerance_pointing: 0.1,
            tolerance_rotation_deg: 3.0,
            clustering: "suggested",
        },
    )
    .await
    .unwrap();
}

// ── compute_item_geometry ────────────────────────────────────────────────

#[tokio::test]
async fn compute_item_geometry_derives_optic_train_pointing_rotation_and_target() {
    let db = test_db().await;
    seed_inbox_item(db.pool(), "item-1").await;
    seed_canonical_target(db.pool(), "target-1", "M 42").await;
    seed_geometry_row(db.pool(), "item-1", "l1.fits", 83.63, 22.01, 1.0, Some("M 42")).await;
    seed_geometry_row(db.pool(), "item-1", "l2.fits", 83.64, 22.02, 1.5, Some("M 42")).await;

    let geo = compute_item_geometry(db.pool(), "item-1").await.unwrap();
    assert_eq!(geo.optic_train_key.as_deref(), Some("rasa 8|asi2600mm|400"));
    assert!(geo.pointing.is_some());
    assert!(geo.rotation_deg.is_some());
    assert!(geo.fov_diagonal_deg.is_some());
    assert_eq!(geo.resolved_target_id.as_deref(), Some("target-1"));
}

/// A meridian flip turns the frame 180 deg: 10 and 190 deg are the same
/// framing and must average to 10, and RA 359/1 must average to 0, not 180.
#[tokio::test]
async fn compute_item_geometry_averages_rotation_axially_and_ra_circularly() {
    let db = test_db().await;
    seed_inbox_item(db.pool(), "item-flip").await;
    seed_geometry_row(db.pool(), "item-flip", "a.fits", 359.0, 10.0, 10.0, None).await;
    seed_geometry_row(db.pool(), "item-flip", "b.fits", 1.0, 12.0, 190.0, None).await;

    let geo = compute_item_geometry(db.pool(), "item-flip").await.unwrap();
    let rot = f64::from(geo.rotation_deg.unwrap());
    assert!((rot - 10.0).abs() < 1e-4, "axial mean of 10 and 190 is 10, got {rot}");
    let p = geo.pointing.unwrap();
    assert!(p.ra_deg < 1e-9 || (360.0 - p.ra_deg) < 1e-9, "RA {}", p.ra_deg);
    assert!((p.dec_deg - 11.0).abs() < 1e-9);
}

#[tokio::test]
async fn compute_item_geometry_is_empty_for_an_item_with_no_staged_metadata() {
    let db = test_db().await;
    seed_inbox_item(db.pool(), "item-empty").await;
    let geo = compute_item_geometry(db.pool(), "item-empty").await.unwrap();
    assert!(!geo.has_framing_geometry());
    assert_eq!(geo.resolved_target_id, None);
}

// ── compute_candidates ────────────────────────────────────────────────────

#[tokio::test]
async fn compute_candidates_ranks_add_to_framing_top_when_within_tolerance() {
    let db = test_db().await;
    seed_project(db.pool(), "proj-1", "ready", false).await;
    seed_canonical_target(db.pool(), "target-1", "M 42").await;
    projects_repo::set_project_canonical_target_id(db.pool(), "proj-1", "target-1").await.unwrap();
    seed_framing(db.pool(), "framing-1", "proj-1", Some("target-1"), 83.633, 22.0145, 1.0).await;

    let geometry = ItemGeometry {
        optic_train_key: Some("rasa 8|asi2600mm|400".to_owned()),
        pointing: Some(Pointing { ra_deg: 83.634, dec_deg: 22.015 }),
        rotation_deg: Some(1.2),
        fov_diagonal_deg: Some(2.0),
        resolved_target_id: Some("target-1".to_owned()),
    };

    let candidates = compute_candidates(db.pool(), &geometry).await.unwrap();
    assert_eq!(candidates[0].kind, IngestionAttributionKind::AddToFraming);
    assert_eq!(candidates[0].framing_id.as_deref(), Some("framing-1"));
    assert!(candidates[0].match_score > 0.5);
    // Trailing new_project fallback is always present, lowest ranked.
    assert_eq!(candidates.last().unwrap().kind, IngestionAttributionKind::NewProject);
}

#[tokio::test]
async fn compute_candidates_suggests_new_framing_when_pointing_is_out_of_tolerance() {
    let db = test_db().await;
    seed_project(db.pool(), "proj-2", "ready", false).await;
    seed_canonical_target(db.pool(), "target-2", "M 31").await;
    projects_repo::set_project_canonical_target_id(db.pool(), "proj-2", "target-2").await.unwrap();
    // Existing framing far away (well beyond a 2deg-FOV*10% tolerance).
    seed_framing(db.pool(), "framing-2", "proj-2", Some("target-2"), 10.0, 20.0, 0.0).await;

    let geometry = ItemGeometry {
        optic_train_key: Some("rasa 8|asi2600mm|400".to_owned()),
        pointing: Some(Pointing { ra_deg: 83.633, dec_deg: 22.0145 }),
        rotation_deg: Some(0.0),
        fov_diagonal_deg: Some(2.0),
        resolved_target_id: Some("target-2".to_owned()),
    };

    let candidates = compute_candidates(db.pool(), &geometry).await.unwrap();
    let top = candidates.iter().find(|c| c.project_id.as_deref() == Some("proj-2")).unwrap();
    assert_eq!(top.kind, IngestionAttributionKind::NewFraming);
}

// ── tolerance_params (F-Framing-11: settings wiring, R11a) ─────────────────

#[tokio::test]
async fn tolerance_params_reads_r11a_defaults_when_unset() {
    let db = test_db().await;
    let params = tolerance_params(db.pool()).await.unwrap();
    assert_eq!(params, ToleranceParams::defaults());
}

#[tokio::test]
async fn tolerance_params_honours_stored_settings_overrides() {
    let db = test_db().await;
    persistence_lifecycle::repositories::settings::set_raw(
        db.pool(),
        "framingPointingFractionOfFov",
        &serde_json::json!(0.25),
    )
    .await
    .unwrap();
    persistence_lifecycle::repositories::settings::set_raw(
        db.pool(),
        "framingRotationToleranceDeg",
        &serde_json::json!(7.5),
    )
    .await
    .unwrap();

    let params = tolerance_params(db.pool()).await.unwrap();
    assert!((params.pointing_fraction_of_fov - 0.25).abs() < f64::EPSILON);
    assert!((params.rotation_tolerance_deg - 7.5).abs() < f32::EPSILON);
    // Untouched keys keep the R11a defaults.
    let defaults = ToleranceParams::defaults();
    assert!((params.pointing_fallback_deg - defaults.pointing_fallback_deg).abs() < f64::EPSILON);
    assert!(
        (params.mosaic_envelope_fraction_of_fov - defaults.mosaic_envelope_fraction_of_fov).abs()
            < f64::EPSILON
    );
}

/// End-to-end proof that a stored `framingPointingFractionOfFov` override
/// actually changes `compute_candidates`' ranking outcome, not just the
/// parameter struct (F-Framing-11).
#[tokio::test]
async fn compute_candidates_honours_widened_pointing_tolerance_setting() {
    let db = test_db().await;
    seed_project(db.pool(), "proj-tol", "ready", false).await;
    seed_canonical_target(db.pool(), "target-tol", "M 99").await;
    projects_repo::set_project_canonical_target_id(db.pool(), "proj-tol", "target-tol")
        .await
        .unwrap();
    seed_framing(db.pool(), "framing-tol", "proj-tol", Some("target-tol"), 83.633, 22.0145, 0.0)
        .await;

    let geometry = ItemGeometry {
        optic_train_key: Some("rasa 8|asi2600mm|400".to_owned()),
        // ~0.5deg north of the framing's representative — outside the
        // R11a default 10%-of-FOV (0.2deg @ 2.0deg FOV) tolerance.
        pointing: Some(Pointing { ra_deg: 83.633, dec_deg: 22.5145 }),
        rotation_deg: Some(0.0),
        fov_diagonal_deg: Some(2.0),
        resolved_target_id: Some("target-tol".to_owned()),
    };

    // Default tolerance: too far, suggests a new framing instead.
    let candidates = compute_candidates(db.pool(), &geometry).await.unwrap();
    let top = candidates.iter().find(|c| c.project_id.as_deref() == Some("proj-tol")).unwrap();
    assert_eq!(top.kind, IngestionAttributionKind::NewFraming);

    // Widen the pointing tolerance via Settings — 0.5 * 2.0deg FOV =
    // 1.0deg envelope, now comfortably covers the 0.5deg offset.
    persistence_lifecycle::repositories::settings::set_raw(
        db.pool(),
        "framingPointingFractionOfFov",
        &serde_json::json!(0.5),
    )
    .await
    .unwrap();

    let candidates = compute_candidates(db.pool(), &geometry).await.unwrap();
    let top = candidates.iter().find(|c| c.project_id.as_deref() == Some("proj-tol")).unwrap();
    assert_eq!(top.kind, IngestionAttributionKind::AddToFraming);
    assert_eq!(top.framing_id.as_deref(), Some("framing-tol"));
}

#[tokio::test]
async fn compute_candidates_flags_optic_difference_for_same_target_different_optic_train() {
    let db = test_db().await;
    seed_project(db.pool(), "proj-3", "ready", false).await;
    seed_canonical_target(db.pool(), "target-3", "M 33").await;
    projects_repo::set_project_canonical_target_id(db.pool(), "proj-3", "target-3").await.unwrap();
    // A framing with a DIFFERENT optic-train key, same target/project.
    framing_repo::insert_framing(
        db.pool(),
        &framing_repo::InsertFraming {
            id: "framing-3",
            project_id: "proj-3",
            target_id: Some("target-3"),
            optic_train_key: "other-scope|other-cam|800",
            pointing_ra_deg: 83.633,
            pointing_dec_deg: 22.0145,
            rotation_deg: 0.0,
            tolerance_pointing: 0.1,
            tolerance_rotation_deg: 3.0,
            clustering: "suggested",
        },
    )
    .await
    .unwrap();

    let geometry = ItemGeometry {
        optic_train_key: Some("rasa 8|asi2600mm|400".to_owned()),
        pointing: Some(Pointing { ra_deg: 83.633, dec_deg: 22.0145 }),
        rotation_deg: Some(0.0),
        fov_diagonal_deg: Some(2.0),
        resolved_target_id: Some("target-3".to_owned()),
    };

    let candidates = compute_candidates(db.pool(), &geometry).await.unwrap();
    let flagged = candidates.iter().find(|c| c.project_id.as_deref() == Some("proj-3")).unwrap();
    assert_eq!(flagged.kind, IngestionAttributionKind::FlagOpticDifference);
    assert_eq!(flagged.optic_mismatch, Some(true));
}

/// US6 AS3: a mosaic project with an existing framing (a prior panel)
/// still suggests add-as-new-framing for a pointing that matches no
/// existing framing, via the FR-019 mosaic relaxation (optic-train match
/// + envelope, not target equality — the mosaic's per-frame target
/// resolution is suppressed so the new panel's `resolved_target_id` is
/// `None`).
#[tokio::test]
async fn compute_candidates_mosaic_first_new_panel_suggests_new_framing() {
    let db = test_db().await;
    seed_project(db.pool(), "proj-mosaic", "ready", true).await;
    seed_canonical_target(db.pool(), "target-mosaic", "NGC 7000").await;
    projects_repo::set_project_canonical_target_id(db.pool(), "proj-mosaic", "target-mosaic")
        .await
        .unwrap();
    // Panel 1 at one pointing.
    seed_framing(db.pool(), "panel-1", "proj-mosaic", Some("target-mosaic"), 300.0, 40.0, 0.0)
        .await;

    // Panel 2's pointing is well outside a 2deg-FOV*1.0x envelope of
    // panel 1, and per-frame target resolution is suppressed (None).
    let geometry = ItemGeometry {
        optic_train_key: Some("rasa 8|asi2600mm|400".to_owned()),
        pointing: Some(Pointing { ra_deg: 305.0, dec_deg: 42.0 }),
        rotation_deg: Some(0.0),
        fov_diagonal_deg: Some(2.0),
        resolved_target_id: None,
    };

    let candidates = compute_candidates(db.pool(), &geometry).await.unwrap();
    let top = candidates.iter().find(|c| c.project_id.as_deref() == Some("proj-mosaic")).unwrap();
    assert_eq!(top.kind, IngestionAttributionKind::NewFraming);
}

#[tokio::test]
async fn compute_candidates_returns_only_new_project_when_nothing_matches() {
    let db = test_db().await;
    let geometry = ItemGeometry {
        optic_train_key: Some("lonely|scope|400".to_owned()),
        pointing: Some(Pointing { ra_deg: 1.0, dec_deg: 1.0 }),
        rotation_deg: Some(0.0),
        fov_diagonal_deg: None,
        resolved_target_id: None,
    };
    let candidates = compute_candidates(db.pool(), &geometry).await.unwrap();
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].kind, IngestionAttributionKind::NewProject);
    assert_eq!(candidates[0].project_id, None);
}

// ── suggest_candidates (read-only suggest surface, issue #943) ───────────

async fn seed_evidence(pool: &SqlitePool, item_id: &str, frame_type: &str) {
    persistence_inbox::repositories::inbox::insert_evidence(
        pool,
        &persistence_inbox::repositories::inbox::InsertEvidence {
            id: &format!("ev-{item_id}"),
            inbox_item_id: item_id,
            relative_file_path: "sub_0001.fits",
            frame_type: Some(frame_type),
            evidence_source: "imagetyp_header",
            raw_value: Some(frame_type),
            unclassified: false,
            manual_override: None,
            is_master: false,
            master_detector: None,
        },
    )
    .await
    .unwrap();
}

/// SC-008 read half: the candidates a user must pick from are readable
/// *without* confirming, so the pick can ride a single confirm.
#[tokio::test]
async fn suggest_candidates_ranks_matching_framing_first() {
    let db = test_db().await;
    seed_project(db.pool(), "proj-s1", "ready", false).await;
    seed_canonical_target(db.pool(), "target-s1", "M 42").await;
    projects_repo::set_project_canonical_target_id(db.pool(), "proj-s1", "target-s1")
        .await
        .unwrap();
    seed_framing(db.pool(), "framing-s1", "proj-s1", Some("target-s1"), 83.633, 22.0145, 1.0).await;

    seed_inbox_item(db.pool(), "item-s1").await;
    seed_evidence(db.pool(), "item-s1", "light").await;
    seed_geometry_row(db.pool(), "item-s1", "sub_0001.fits", 83.634, 22.015, 1.2, Some("M 42"))
        .await;

    let candidates = suggest_candidates(db.pool(), "item-s1").await.unwrap();

    assert_eq!(candidates[0].kind, IngestionAttributionKind::AddToFraming);
    assert_eq!(candidates[0].framing_id.as_deref(), Some("framing-s1"));
    assert!(candidates[0].match_score > 0.5);
    // Suggest-never-auto-merge (FR-020): the fallback is always offered, so
    // the user can always decline the top match.
    assert_eq!(candidates.last().unwrap().kind, IngestionAttributionKind::NewProject);
}

#[tokio::test]
async fn suggest_candidates_returns_empty_for_non_light_item() {
    let db = test_db().await;
    seed_inbox_item(db.pool(), "item-s2").await;
    seed_evidence(db.pool(), "item-s2", "flat").await;
    seed_geometry_row(db.pool(), "item-s2", "flat_0001.fits", 83.634, 22.015, 1.2, None).await;

    assert_eq!(
        suggest_candidates(db.pool(), "item-s2").await.unwrap(),
        [] as [contracts_core::framing::IngestionAttributionCandidateDto; 0]
    );
}

// ── resolve_chosen_attribution → write → publish ────────────────────────

/// Settle `chosen` and write it on `plan_id` in a transaction that
/// commits, then publish it, as confirm does around opening the plan.
async fn apply(
    db: &Database,
    plan_id: &str,
    geometry: &ItemGeometry,
    chosen: &ChosenAttributionDto,
) -> Result<Option<AttributionAppliedDto>, ContractError> {
    let Some(pending) = resolve_chosen_attribution(db.pool(), geometry, chosen).await? else {
        return Ok(None);
    };
    let mut tx = db.pool().begin().await.unwrap();
    let written = pending.write(&mut tx, plan_id).await?;
    tx.commit().await.unwrap();
    Ok(Some(written.publish(&EventBus::with_pool(db.pool().clone())).await))
}

async fn seed_plan(pool: &SqlitePool, plan_id: &str) {
    plans_repo::insert_plan(
        pool,
        &plans_repo::InsertPlan {
            id: plan_id,
            title: "test plan",
            origin: "inbox",
            origin_path: None,
            plan_type: "split",
            destructive_destination: "archive",
            parent_plan_id: None,
            total_bytes_required: 0,
        },
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn apply_new_project_creates_project_framing_and_persists_plan_pick() {
    let db = test_db().await;
    seed_plan(db.pool(), "plan-1").await;

    let geometry = ItemGeometry {
        optic_train_key: Some("rasa 8|asi2600mm|400".to_owned()),
        pointing: Some(Pointing { ra_deg: 10.0, dec_deg: 20.0 }),
        rotation_deg: Some(0.0),
        fov_diagonal_deg: Some(2.0),
        resolved_target_id: None,
    };
    let chosen = ChosenAttributionDto {
        kind: ChosenAttributionKind::NewProject,
        project_id: None,
        framing_id: None,
    };

    let applied = apply(&db, "plan-1", &geometry, &chosen).await.unwrap();
    let applied = applied.expect("new_project must apply");
    assert!(!applied.reopened);
    assert!(!applied.raw_subs_archived_warning);

    let project = projects_repo::get_project(db.pool(), &applied.project_id).await.unwrap();
    assert_eq!(project.lifecycle, "setup_incomplete");

    let framing_id = applied.framing_id.expect("new_project creates a framing");
    let framing = framing_repo::get_framing(db.pool(), &framing_id).await.unwrap();
    assert_eq!(framing.project_id, applied.project_id);

    assert_eq!(
        plans_repo::get_chosen_framing_id(db.pool(), "plan-1").await.unwrap().as_deref(),
        Some(framing_id.as_str())
    );
}

#[tokio::test]
async fn apply_add_to_framing_links_existing_framing_without_creating_a_new_one() {
    let db = test_db().await;
    seed_plan(db.pool(), "plan-2").await;
    seed_project(db.pool(), "proj-existing", "ready", false).await;
    seed_framing(db.pool(), "framing-existing", "proj-existing", None, 10.0, 20.0, 0.0).await;

    let geometry = ItemGeometry::default();
    let chosen = ChosenAttributionDto {
        kind: ChosenAttributionKind::AddToFraming,
        project_id: None,
        framing_id: Some("framing-existing".to_owned()),
    };

    let applied = apply(&db, "plan-2", &geometry, &chosen).await.unwrap();
    let applied = applied.unwrap();
    assert_eq!(applied.project_id, "proj-existing");
    assert_eq!(applied.framing_id.as_deref(), Some("framing-existing"));
    assert_eq!(
        plans_repo::get_chosen_framing_id(db.pool(), "plan-2").await.unwrap().as_deref(),
        Some("framing-existing")
    );
}

/// F-Framing-4/F-Framing-8: a mosaic project's new framing inherits the
/// project's *declared* canonical target (FR-017) — it never adopts the
/// item's OBJECT-resolved target, even when one was staged (no per-frame
/// OBJECT/coordinate resolution for mosaic projects).
#[tokio::test]
async fn apply_new_framing_for_mosaic_project_inherits_declared_target_ignoring_resolved_object() {
    let db = test_db().await;
    seed_plan(db.pool(), "plan-mosaic").await;
    seed_canonical_target(db.pool(), "target-declared", "NGC 7000").await;
    seed_canonical_target(db.pool(), "target-object-decoy", "M 45").await;
    seed_project(db.pool(), "proj-mosaic", "ready", true).await;
    projects_repo::set_project_canonical_target_id(db.pool(), "proj-mosaic", "target-declared")
        .await
        .unwrap();

    let geometry = ItemGeometry {
        optic_train_key: Some("rasa 8|asi2600mm|400".to_owned()),
        pointing: Some(Pointing { ra_deg: 10.0, dec_deg: 20.0 }),
        rotation_deg: Some(0.0),
        fov_diagonal_deg: Some(2.0),
        // A misleading per-frame OBJECT resolution — must be ignored.
        resolved_target_id: Some("target-object-decoy".to_owned()),
    };
    let chosen = ChosenAttributionDto {
        kind: ChosenAttributionKind::NewFraming,
        project_id: Some("proj-mosaic".to_owned()),
        framing_id: None,
    };

    let applied = apply(&db, "plan-mosaic", &geometry, &chosen)
        .await
        .unwrap()
        .expect("new_framing must apply");

    let framing_id = applied.framing_id.expect("new_framing creates a framing");
    let framing = framing_repo::get_framing(db.pool(), &framing_id).await.unwrap();
    assert_eq!(framing.target_id.as_deref(), Some("target-declared"));
}

#[tokio::test]
async fn apply_unassigned_is_a_noop() {
    let db = test_db().await;
    seed_plan(db.pool(), "plan-3").await;

    let geometry = ItemGeometry::default();
    let chosen = ChosenAttributionDto {
        kind: ChosenAttributionKind::Unassigned,
        project_id: None,
        framing_id: None,
    };

    let applied = apply(&db, "plan-3", &geometry, &chosen).await.unwrap();
    assert!(applied.is_none());
    assert_eq!(plans_repo::get_chosen_framing_id(db.pool(), "plan-3").await.unwrap(), None);
}

#[tokio::test]
async fn apply_new_framing_without_geometry_is_rejected() {
    let db = test_db().await;
    seed_plan(db.pool(), "plan-4").await;
    seed_project(db.pool(), "proj-nogeo", "ready", false).await;

    let geometry = ItemGeometry::default(); // no pointing/rotation/optic-train
    let chosen = ChosenAttributionDto {
        kind: ChosenAttributionKind::NewFraming,
        project_id: Some("proj-nogeo".to_owned()),
        framing_id: None,
    };

    let err = apply(&db, "plan-4", &geometry, &chosen).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::AttributionGeometryUnavailable);
}

/// F-Framing-6: matching a `completed` project reopens it via the
/// existing `completed -> processing` edge, honoring the Q25
/// raw-subs-archived warning when the project's raw subs were already
/// cleaned up.
#[tokio::test]
async fn apply_to_completed_project_reopens_and_surfaces_raw_subs_warning() {
    let db = test_db().await;
    seed_plan(db.pool(), "plan-5").await;
    // `reopen_completed_project` parses the project id as a `Uuid` (the
    // `TransitionRequest::Project.entity_id` contract field, matching
    // every real project id produced by `domain_core::ids::new_id`).
    let project_id = new_id();
    seed_project(db.pool(), &project_id, "completed", false).await;
    seed_framing(db.pool(), "framing-completed", &project_id, None, 10.0, 20.0, 0.0).await;

    // Raw-subs-archived history: an applied cleanup plan that archived a
    // raw frame belonging to a session linked to this project.
    projects_repo::insert_project_source(
        db.pool(),
        &projects_repo::InsertProjectSource {
            id: "src-1",
            project_id: &project_id,
            inventory_session_id: "sess-1",
            name_snapshot: "Ha",
            frames_snapshot: 10,
            filter_snapshot: "Ha",
            exposure_snapshot: "60s",
            linked_at: "2026-01-01T00:00:00Z",
        },
    )
    .await
    .unwrap();
    plans_repo::insert_plan(
        db.pool(),
        &plans_repo::InsertPlan {
            id: "cleanup-plan",
            title: "Raw sub-frame cleanup",
            origin: "cleanup",
            origin_path: None,
            plan_type: "cleanup",
            destructive_destination: "archive",
            parent_plan_id: None,
            total_bytes_required: 0,
        },
    )
    .await
    .unwrap();
    plans_repo::insert_plan_item(
        db.pool(),
        &plans_repo::InsertPlanItem {
            id: "cleanup-item-0",
            plan_id: "cleanup-plan",
            item_index: 0,
            name: "light_001.fits",
            action: "archive",
            from_root_id: Some("root-1"),
            from_relative_path: "lights/light_001.fits",
            to_root_id: None,
            to_relative_path: "",
            reason: "raw_frame_cleanup",
            protection: "normal",
            linked_entity: None,
            provenance_json: None,
            archive_path: None,
            source_id: Some("sess-1"),
            category: Some("raw_frames"),
        },
    )
    .await
    .unwrap();
    sqlx::query("UPDATE plans SET state = 'applied' WHERE id = 'cleanup-plan'")
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::query("UPDATE plan_items SET item_state = 'succeeded' WHERE id = 'cleanup-item-0'")
        .execute(db.pool())
        .await
        .unwrap();

    let geometry = ItemGeometry::default();
    let chosen = ChosenAttributionDto {
        kind: ChosenAttributionKind::AddToFraming,
        project_id: None,
        framing_id: Some("framing-completed".to_owned()),
    };

    let applied = apply(&db, "plan-5", &geometry, &chosen).await.unwrap().unwrap();
    assert!(applied.reopened);
    assert!(applied.raw_subs_archived_warning);

    let project = projects_repo::get_project(db.pool(), &project_id).await.unwrap();
    assert_eq!(project.lifecycle, "processing");
}

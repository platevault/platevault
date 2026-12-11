// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Spec 062 matching settings: `matching_settings.get`, `.validate` and
//! `.update` (`specs/062-session-heterogeneity/contracts/matching-settings.md`).
//!
//! Settings revisions are append-only. An update writes one revision and its
//! camera overrides, then moves the singleton head by compare-and-set on
//! `head_generation`, all in one `BEGIN IMMEDIATE` transaction with its
//! command row and audit entry.
//!
//! Before the first update no revision exists. `get` then returns the shipped
//! defaults as revision 0, and an update with `expectedRevision = 0` writes
//! revision 1.
//!
//! shortcut: the desktop core has no principal yet, so every update is made by
//! [`LOCAL_ACTOR_ID`]; take the actor from the adapter when it passes one.
//! shortcut: `audit_event` has no settings subject, so the update audit goes to
//! `audit_log_entry` (entity `matching_settings`).

use contracts_core::error_code::ErrorCode;
use contracts_core::sessions::heterogeneity::settings::{
    CalibrationAgeKind, CalibrationAgePolicy, DarkThermalThresholds, FixedMatchingRules,
    FlatAgeThresholds, FlatOrientationThresholds, GeometryThresholds, MatchingSettings,
    MatchingSettingsGetRequest, MatchingSettingsUpdateRequest, MatchingSettingsUpdateResponse,
    MatchingSettingsValidateRequest, MosaicThresholds, SettingsIssue, SettingsSeverity,
    SettingsValidation,
};
use contracts_core::sessions::heterogeneity::{
    BoundedList, CanonicalId, FiniteDecimal, Rfc3339Timestamp,
};
use contracts_core::{ContractError, ErrorSeverity};
use persistence_core::DbError;
use persistence_sessions::repositories::actors::ensure_spec062_actor;
use persistence_sessions::repositories::change_sequence::insert_repository_change;
use persistence_sessions::repositories::tx;
use persistence_topology::repositories::matching_settings::{
    fetch_settings_revision, SettingsRevisionView,
};
use serde_json::json;
use sha2::{Digest as _, Sha256};
use sqlx::{SqliteConnection, SqlitePool};

/// The single local actor every desktop update is attributed to.
pub const LOCAL_ACTOR_ID: &str = "00000000-0000-7000-8000-000000000001";

const OPERATION: &str = "matching_settings.update";

/// Codes of red issues that break a hard bound rather than a cross-field rule.
const BOUND_CODES: &[&str] = &["settings.out_of_bounds", "settings.fixed_rule_changed"];

fn blocking(code: ErrorCode, msg: impl Into<String>) -> ContractError {
    ContractError::new(code, msg, ErrorSeverity::Blocking, false)
}

fn storage(e: DbError) -> ContractError {
    tracing::warn!(error = %e, "spec 062 matching settings failed");
    let mut err = app_core_errors::db_err(e);
    "storage failed".clone_into(&mut err.message);
    err
}

fn bad_value(field: &str) -> ContractError {
    ContractError::internal(format!("stored value out of contract range: {field}"))
}

fn revision_not_found(revision: Option<u64>) -> ContractError {
    blocking(ErrorCode::MatchingSettingsRevisionNotFound, "settings revision not found")
        .with_details(json!({ "revision": revision }))
}

fn decimal(value: f64, field: &str) -> Result<FiniteDecimal, ContractError> {
    FiniteDecimal::try_new(value).map_err(|_| bad_value(field))
}

#[allow(clippy::cast_precision_loss)]
fn scaled(value: i64, scale: f64, field: &str) -> Result<FiniteDecimal, ContractError> {
    decimal(value as f64 / scale, field)
}

#[allow(clippy::cast_possible_truncation)]
fn unscaled(value: FiniteDecimal, scale: f64) -> i64 {
    (value.get() * scale).round() as i64
}

fn u32_of(value: i64, field: &str) -> Result<u32, ContractError> {
    u32::try_from(value).map_err(|_| bad_value(field))
}

fn geometry(
    coverage_ppm: i64,
    centre_ppm: i64,
    rotation_udeg: i64,
    prefix: &str,
) -> Result<GeometryThresholds, ContractError> {
    Ok(GeometryThresholds {
        coverage_min_percent: scaled(coverage_ppm, 10_000.0, prefix)?,
        center_separation_max_percent: scaled(centre_ppm, 10_000.0, prefix)?,
        rotation_max_deg: scaled(rotation_udeg, 1e6, prefix)?,
    })
}

fn rotation_cap() -> Result<FiniteDecimal, ContractError> {
    decimal(10.0, "mosaic.residualSkyRotationCapDeg")
}

/// The shipped defaults (matching-settings.md), as revision 0.
///
/// # Errors
///
/// `internal.error` only if a constant is not a finite decimal.
pub fn default_settings() -> Result<MatchingSettings, ContractError> {
    let d = |v: f64| decimal(v, "defaults");
    Ok(MatchingSettings {
        revision: 0,
        same_session: GeometryThresholds {
            coverage_min_percent: d(95.0)?,
            center_separation_max_percent: d(2.0)?,
            rotation_max_deg: d(1.0)?,
        },
        sibling: GeometryThresholds {
            coverage_min_percent: d(90.0)?,
            center_separation_max_percent: d(5.0)?,
            rotation_max_deg: d(5.0)?,
        },
        mosaic: MosaicThresholds {
            overlap_min_percent: d(5.0)?,
            overlap_max_percent: d(40.0)?,
            residual_sky_rotation_cap_deg: rotation_cap()?,
        },
        dark_thermal: DarkThermalThresholds { moderate_deg: d(0.5)?, severe_deg: d(2.0)? },
        calibration_age: BoundedList::default(),
        flat_orientation: FlatOrientationThresholds {
            normal_through_deg: d(2.0)?,
            red_above_deg: d(5.0)?,
        },
        flat_age: FlatAgeThresholds { red_after_nights: 7 },
        fixed_rules: FixedMatchingRules::default(),
        updated_at: Rfc3339Timestamp::try_new("1970-01-01T00:00:00Z")
            .map_err(|e| ContractError::internal(e.reason_code))?,
        updated_by: CanonicalId::try_new(LOCAL_ACTOR_ID)
            .map_err(|e| ContractError::internal(e.reason_code))?,
    })
}

fn settings_dto(v: SettingsRevisionView) -> Result<MatchingSettings, ContractError> {
    let calibration_age = v
        .camera_policies
        .into_iter()
        .map(|p| {
            Ok(CalibrationAgePolicy {
                camera_id: CanonicalId::try_new(p.camera_public_id)
                    .map_err(|_| bad_value("calibrationAge.cameraId"))?,
                kind: if p.kind == "dark" {
                    CalibrationAgeKind::Dark
                } else {
                    CalibrationAgeKind::Bias
                },
                fresh_through_days: u32_of(p.fresh_age_days, "calibrationAge")?,
                red_after_days: u32_of(p.red_age_days, "calibrationAge")?,
            })
        })
        .collect::<Result<Vec<_>, ContractError>>()?;
    Ok(MatchingSettings {
        revision: u64::try_from(v.revision_number).map_err(|_| bad_value("revision"))?,
        same_session: geometry(
            v.same_session_coverage_min_ppm,
            v.same_session_centre_max_ppm,
            v.same_session_rotation_max_udeg,
            "sameSession",
        )?,
        sibling: geometry(
            v.sibling_coverage_min_ppm,
            v.sibling_centre_max_ppm,
            v.sibling_rotation_max_udeg,
            "sibling",
        )?,
        mosaic: MosaicThresholds {
            overlap_min_percent: scaled(v.mosaic_overlap_min_ppm, 10_000.0, "mosaic")?,
            overlap_max_percent: scaled(v.mosaic_overlap_max_ppm, 10_000.0, "mosaic")?,
            residual_sky_rotation_cap_deg: rotation_cap()?,
        },
        dark_thermal: DarkThermalThresholds {
            moderate_deg: scaled(v.dark_thermal_moderate_millic, 1_000.0, "darkThermal")?,
            severe_deg: scaled(v.dark_thermal_severe_millic, 1_000.0, "darkThermal")?,
        },
        calibration_age: BoundedList::try_new(calibration_age)
            .map_err(|_| bad_value("calibrationAge"))?,
        flat_orientation: FlatOrientationThresholds {
            normal_through_deg: scaled(v.flat_orientation_normal_udeg, 1e6, "flatOrientation")?,
            red_above_deg: scaled(v.flat_orientation_red_udeg, 1e6, "flatOrientation")?,
        },
        flat_age: FlatAgeThresholds { red_after_nights: u32_of(v.flat_red_age_days, "flatAge")? },
        fixed_rules: FixedMatchingRules::default(),
        updated_at: Rfc3339Timestamp::try_new(v.created_at).map_err(|_| bad_value("updatedAt"))?,
        updated_by: CanonicalId::try_new(v.actor_public_id).map_err(|_| bad_value("updatedBy"))?,
    })
}

/// The settings at `revision` (`Some(0)` is the defaults before any update),
/// or the accepted head (or the defaults when none exists yet).
async fn load(
    conn: &mut SqliteConnection,
    revision: Option<u64>,
) -> Result<MatchingSettings, ContractError> {
    if revision == Some(0) {
        return if head_exists(conn).await? {
            Err(revision_not_found(revision))
        } else {
            default_settings()
        };
    }
    let number =
        revision.map(|r| i64::try_from(r).map_err(|_| revision_not_found(Some(r)))).transpose()?;
    match fetch_settings_revision(conn, number).await {
        Ok(view) => settings_dto(view),
        Err(DbError::NotFound(_)) if revision.is_none() => default_settings(),
        Err(DbError::NotFound(_)) => Err(revision_not_found(revision)),
        Err(e) => Err(storage(e)),
    }
}

async fn head_exists(conn: &mut SqliteConnection) -> Result<bool, ContractError> {
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM matching_settings_head")
        .fetch_one(&mut *conn)
        .await
        .map_err(|e| storage(e.into()))?;
    Ok(n > 0)
}

/// `matching_settings.get`.
///
/// # Errors
///
/// `matching_settings.revision_not_found` for an unknown revision.
pub async fn matching_settings_get(
    pool: &SqlitePool,
    request: &MatchingSettingsGetRequest,
) -> Result<MatchingSettings, ContractError> {
    let mut conn = pool.acquire().await.map_err(|e| storage(e.into()))?;
    load(&mut conn, request.revision).await
}

/// `matching_settings.validate`: the base revision with the patch applied,
/// and every red and yellow issue in field-path order.
///
/// # Errors
///
/// `matching_settings.revision_not_found` for an unknown base revision.
pub async fn matching_settings_validate(
    pool: &SqlitePool,
    request: &MatchingSettingsValidateRequest,
) -> Result<SettingsValidation, ContractError> {
    let mut conn = pool.acquire().await.map_err(|e| storage(e.into()))?;
    let base = load(&mut conn, Some(request.base_revision)).await?;
    Ok(validation(&base, request))
}

fn validation(
    base: &MatchingSettings,
    request: &MatchingSettingsValidateRequest,
) -> SettingsValidation {
    let mut result = base.apply_patch(&request.patch).validate();
    let mut issues = result.issues.clone().into_inner();
    issues.sort_by(|a, b| first_path(a).cmp(first_path(b)));
    if let Ok(sorted) = BoundedList::try_new(issues) {
        result.issues = sorted;
    }
    result
}

fn first_path(issue: &SettingsIssue) -> &str {
    issue.field_paths.first().map_or("", |p| p.as_str())
}

/// Field paths whose value differs between two settings.
fn changed_paths(old: &MatchingSettings, new: &MatchingSettings) -> Vec<&'static str> {
    let pairs: [(&str, bool); 13] = [
        (
            "sameSession.coverageMinPercent",
            old.same_session.coverage_min_percent != new.same_session.coverage_min_percent,
        ),
        (
            "sameSession.centerSeparationMaxPercent",
            old.same_session.center_separation_max_percent
                != new.same_session.center_separation_max_percent,
        ),
        (
            "sameSession.rotationMaxDeg",
            old.same_session.rotation_max_deg != new.same_session.rotation_max_deg,
        ),
        (
            "sibling.coverageMinPercent",
            old.sibling.coverage_min_percent != new.sibling.coverage_min_percent,
        ),
        (
            "sibling.centerSeparationMaxPercent",
            old.sibling.center_separation_max_percent != new.sibling.center_separation_max_percent,
        ),
        ("sibling.rotationMaxDeg", old.sibling.rotation_max_deg != new.sibling.rotation_max_deg),
        (
            "mosaic.overlapMinPercent",
            old.mosaic.overlap_min_percent != new.mosaic.overlap_min_percent,
        ),
        (
            "mosaic.overlapMaxPercent",
            old.mosaic.overlap_max_percent != new.mosaic.overlap_max_percent,
        ),
        ("darkThermal.moderateDeg", old.dark_thermal.moderate_deg != new.dark_thermal.moderate_deg),
        ("darkThermal.severeDeg", old.dark_thermal.severe_deg != new.dark_thermal.severe_deg),
        ("calibrationAge", old.calibration_age != new.calibration_age),
        ("flatOrientation", old.flat_orientation != new.flat_orientation),
        ("flatAge.redAfterNights", old.flat_age != new.flat_age),
    ];
    pairs.into_iter().filter(|(_, changed)| *changed).map(|(path, _)| path).collect()
}

/// A random UUID with the version 7 and RFC 4122 variant bits that
/// `CanonicalId` requires (the workspace `uuid` has no `v7` feature).
fn uuid_v7() -> String {
    let mut b = *uuid::Uuid::new_v4().as_bytes();
    b[6] = (b[6] & 0x0f) | 0x70;
    b[8] = (b[8] & 0x3f) | 0x80;
    uuid::Uuid::from_bytes(b).hyphenated().to_string()
}

fn now() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_owned())
}

fn digest(value: &serde_json::Value) -> String {
    format!("sha256:{:x}", Sha256::digest(value.to_string().as_bytes()))
}

/// `matching_settings.update`.
///
/// # Errors
///
/// - `concurrency.stale_revision` when `expectedRevision` is not the head.
/// - `matching_settings.out_of_bounds` / `.cross_constraint` with the red issues.
/// - `matching_settings.warning_unacknowledged` with the unacknowledged codes.
/// - `validation.request_invalid` when `commandId` was used for other input.
pub async fn matching_settings_update(
    pool: &SqlitePool,
    request: &MatchingSettingsUpdateRequest,
) -> Result<MatchingSettingsUpdateResponse, ContractError> {
    let mut conn = pool.acquire().await.map_err(|e| storage(e.into()))?;
    tx::enable_foreign_keys(&mut conn).await.map_err(storage)?;
    tx::begin_immediate(&mut conn).await.map_err(storage)?;
    let result = update_inner(&mut conn, request).await;
    match result {
        Ok(response) => {
            tx::commit(&mut conn).await.map_err(storage)?;
            Ok(response)
        }
        Err(e) => {
            tx::rollback(&mut conn).await;
            Err(e)
        }
    }
}

/// The validated settings, or the refusal for red or unacknowledged issues.
fn guard(
    base: &MatchingSettings,
    request: &MatchingSettingsUpdateRequest,
) -> Result<SettingsValidation, ContractError> {
    let checked = validation(
        base,
        &MatchingSettingsValidateRequest {
            base_revision: base.revision,
            patch: request.patch.clone(),
        },
    );
    let reds: Vec<&SettingsIssue> =
        checked.issues.iter().filter(|i| i.severity == SettingsSeverity::Red).collect();
    if !reds.is_empty() {
        let code = if reds.iter().any(|i| BOUND_CODES.contains(&i.code.as_str())) {
            ErrorCode::MatchingSettingsOutOfBounds
        } else {
            ErrorCode::MatchingSettingsCrossConstraint
        };
        return Err(
            blocking(code, "settings have red issues").with_details(json!({ "issues": reds }))
        );
    }
    let unacknowledged: Vec<&str> = checked
        .issues
        .iter()
        .filter(|i| i.severity == SettingsSeverity::Yellow)
        .map(|i| i.code.as_str())
        .filter(|code| !request.acknowledged_warning_codes.iter().any(|a| a.as_str() == *code))
        .collect();
    if !unacknowledged.is_empty() {
        return Err(blocking(
            ErrorCode::MatchingSettingsWarningUnacknowledged,
            "settings warnings are not acknowledged",
        )
        .with_details(json!({ "warningCodes": unacknowledged })));
    }

    Ok(checked)
}

#[derive(Clone, Copy)]
struct Ids<'a> {
    revision_number: i64,
    revision_public_id: &'a str,
    actor: i64,
    command_row: i64,
    sequence: i64,
    at: &'a str,
}

/// Insert one settings revision and its camera overrides; returns its row.
async fn insert_revision(
    conn: &mut SqliteConnection,
    effective: &MatchingSettings,
    ids: &Ids<'_>,
) -> Result<i64, ContractError> {
    let Ids { revision_number, revision_public_id, actor, command_row, sequence, at } = *ids;
    let canonical = serde_json::to_value(MatchingSettings { revision: 0, ..effective.clone() })
        .map_err(|e| ContractError::internal(e.to_string()))?;
    let revision_row: i64 = sqlx::query_scalar(
        "INSERT INTO matching_settings_revision (
             public_id, revision_number, predecessor_revision_row_id,
             same_session_coverage_min_ppm, same_session_centre_max_ppm,
             same_session_rotation_max_udeg, sibling_coverage_min_ppm, sibling_centre_max_ppm,
             sibling_rotation_max_udeg, mosaic_overlap_min_ppm, mosaic_overlap_max_ppm,
             dark_thermal_moderate_millic, dark_thermal_severe_millic,
             flat_orientation_normal_udeg, flat_orientation_red_udeg, flat_red_age_days,
             canonical_digest, actor_row_id, command_row_id, created_sequence, created_at)
         VALUES (?, ?, (SELECT head_revision_row_id FROM matching_settings_head WHERE singleton = 1),
                 ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         RETURNING row_id",
    )
    .bind(revision_public_id)
    .bind(revision_number)
    .bind(unscaled(effective.same_session.coverage_min_percent, 10_000.0))
    .bind(unscaled(effective.same_session.center_separation_max_percent, 10_000.0))
    .bind(unscaled(effective.same_session.rotation_max_deg, 1e6))
    .bind(unscaled(effective.sibling.coverage_min_percent, 10_000.0))
    .bind(unscaled(effective.sibling.center_separation_max_percent, 10_000.0))
    .bind(unscaled(effective.sibling.rotation_max_deg, 1e6))
    .bind(unscaled(effective.mosaic.overlap_min_percent, 10_000.0))
    .bind(unscaled(effective.mosaic.overlap_max_percent, 10_000.0))
    .bind(unscaled(effective.dark_thermal.moderate_deg, 1_000.0))
    .bind(unscaled(effective.dark_thermal.severe_deg, 1_000.0))
    .bind(unscaled(effective.flat_orientation.normal_through_deg, 1e6))
    .bind(unscaled(effective.flat_orientation.red_above_deg, 1e6))
    .bind(i64::from(effective.flat_age.red_after_nights))
    .bind(format!("{}:{revision_number}", digest(&canonical)))
    .bind(actor)
    .bind(command_row)
    .bind(sequence)
    .bind(at)
    .fetch_one(&mut *conn)
    .await
    .map_err(|e| storage(e.into()))?;
    for policy in &effective.calibration_age {
        let camera: Option<i64> =
            sqlx::query_scalar("SELECT row_id FROM camera WHERE public_id = ?")
                .bind(policy.camera_id.as_str())
                .fetch_optional(&mut *conn)
                .await
                .map_err(|e| storage(e.into()))?;
        let camera = camera.ok_or_else(|| {
            blocking(ErrorCode::ValidationRequestInvalid, "unknown camera")
                .with_details(json!({ "cameraId": policy.camera_id }))
        })?;
        sqlx::query(
            "INSERT INTO matching_settings_camera_policy
                 (settings_revision_row_id, camera_row_id, kind, fresh_age_days, red_age_days)
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(revision_row)
        .bind(camera)
        .bind(match policy.kind {
            CalibrationAgeKind::Dark => "dark",
            CalibrationAgeKind::Bias => "bias",
        })
        .bind(i64::from(policy.fresh_through_days))
        .bind(i64::from(policy.red_after_days))
        .execute(&mut *conn)
        .await
        .map_err(|e| storage(e.into()))?;
    }
    Ok(revision_row)
}

/// Point the head at `revision_row`, by compare-and-set on the base revision.
async fn move_head(
    conn: &mut SqliteConnection,
    base_revision: u64,
    revision_row: i64,
) -> Result<(), ContractError> {
    let moved = if base_revision == 0 {
        sqlx::query(
            "INSERT INTO matching_settings_head (singleton, head_revision_row_id, head_generation)
             VALUES (1, ?, 0)",
        )
        .bind(revision_row)
        .execute(&mut *conn)
        .await
    } else {
        sqlx::query(
            "UPDATE matching_settings_head
             SET head_revision_row_id = ?, head_generation = head_generation + 1
             WHERE singleton = 1 AND head_revision_row_id =
                 (SELECT row_id FROM matching_settings_revision WHERE revision_number = ?)",
        )
        .bind(revision_row)
        .bind(i64::try_from(base_revision).map_err(|_| bad_value("revision"))?)
        .execute(&mut *conn)
        .await
    }
    .map_err(|e| storage(e.into()))?;
    if moved.rows_affected() != 1 {
        return Err(blocking(ErrorCode::ConcurrencyStaleRevision, "settings revision changed"));
    }

    Ok(())
}

/// Record the applied update in the audit log; returns the audit ID.
async fn write_audit(
    conn: &mut SqliteConnection,
    base: &MatchingSettings,
    settings: &MatchingSettings,
    warnings: &[SettingsIssue],
    command_id: &str,
    revision_public_id: &str,
    at: &str,
) -> Result<String, ContractError> {
    let audit_id = uuid_v7();
    let warning_codes: Vec<&str> = warnings.iter().map(|w| w.code.as_str()).collect();
    sqlx::query(
        "INSERT INTO audit_log_entry (audit_id, entity_type, entity_id, from_state, to_state,
             trigger, actor, outcome, severity, request_id, at, payload, reason_code)
         VALUES (?, 'matching_settings', ?, ?, ?, ?, 'user', 'applied', 'workflow', ?, ?, ?,
                 'settings_updated')",
    )
    .bind(&audit_id)
    .bind(revision_public_id)
    .bind(base.revision.to_string())
    .bind(settings.revision.to_string())
    .bind(OPERATION)
    .bind(command_id)
    .bind(at)
    .bind(
        json!({
            "previousRevision": base.revision,
            "revision": settings.revision,
            "changedFieldPaths": changed_paths(base, settings),
            "warningCodes": warning_codes,
        })
        .to_string(),
    )
    .execute(&mut *conn)
    .await
    .map_err(|e| storage(e.into()))?;

    Ok(audit_id)
}

async fn update_inner(
    conn: &mut SqliteConnection,
    request: &MatchingSettingsUpdateRequest,
) -> Result<MatchingSettingsUpdateResponse, ContractError> {
    let payload =
        serde_json::to_value(request).map_err(|e| ContractError::internal(e.to_string()))?;
    let payload_digest = digest(&json!({ "operation": OPERATION, "request": payload }));
    let command_id = request.mutation_context.command_id.as_str();

    // Idempotent retry: the same command ID returns its stored response.
    let prior: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT canonical_payload_digest, response_json FROM command_execution WHERE public_id = ?",
    )
    .bind(command_id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(|e| storage(e.into()))?;
    if let Some((prior_digest, response)) = prior {
        if prior_digest != payload_digest {
            return Err(blocking(ErrorCode::ValidationRequestInvalid, "commandId reused"));
        }
        let response =
            response.ok_or_else(|| ContractError::internal("command has no response"))?;
        return serde_json::from_str(&response).map_err(|e| ContractError::internal(e.to_string()));
    }

    let base = load(conn, None).await?;
    if base.revision != request.expected_revision {
        return Err(blocking(ErrorCode::ConcurrencyStaleRevision, "settings revision changed")
            .with_details(json!({
                "entityType": "matching_settings",
                "entityId": "matching_settings",
                "expectedRevision": request.expected_revision,
                "actualRevision": base.revision,
            })));
    }
    let checked = guard(&base, request)?;

    let at = now();
    let actor = ensure_spec062_actor(conn, LOCAL_ACTOR_ID, &at).await.map_err(storage)?;
    let command_row: i64 = sqlx::query_scalar(
        "INSERT INTO command_execution
             (public_id, actor_row_id, operation, canonical_payload_digest, state,
              created_at, started_at, finished_at)
         VALUES (?, ?, ?, ?, 'executing', ?, ?, NULL) RETURNING row_id",
    )
    .bind(command_id)
    .bind(actor)
    .bind(OPERATION)
    .bind(&payload_digest)
    .bind(&at)
    .bind(&at)
    .fetch_one(&mut *conn)
    .await
    .map_err(|e| storage(e.into()))?;
    let sequence = insert_repository_change(conn, Some(command_row), &at).await.map_err(storage)?;

    let effective = checked.effective.clone();
    let revision_number = i64::try_from(base.revision + 1).map_err(|_| bad_value("revision"))?;
    let revision_public_id = uuid_v7();
    let revision_row = insert_revision(
        conn,
        &effective,
        &Ids {
            revision_number,
            revision_public_id: &revision_public_id,
            actor,
            command_row,
            sequence,
            at: &at,
        },
    )
    .await?;
    move_head(conn, base.revision, revision_row).await?;

    let settings = load(conn, None).await?;
    let warnings: Vec<SettingsIssue> =
        checked.issues.iter().filter(|i| i.severity == SettingsSeverity::Yellow).cloned().collect();
    let audit_id =
        write_audit(conn, &base, &settings, &warnings, command_id, &revision_public_id, &at)
            .await?;

    let response = MatchingSettingsUpdateResponse {
        settings,
        warnings: BoundedList::try_new(warnings)
            .map_err(|e| ContractError::internal(e.reason_code))?,
        audit_id: CanonicalId::try_new(audit_id)
            .map_err(|e| ContractError::internal(e.reason_code))?,
    };
    let response_json =
        serde_json::to_string(&response).map_err(|e| ContractError::internal(e.to_string()))?;
    sqlx::query(
        "UPDATE command_execution SET state = 'applied', finished_at = ?, response_json = ?
         WHERE row_id = ?",
    )
    .bind(&at)
    .bind(response_json)
    .bind(command_row)
    .execute(&mut *conn)
    .await
    .map_err(|e| storage(e.into()))?;
    Ok(response)
}

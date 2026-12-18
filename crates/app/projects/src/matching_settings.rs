// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Spec 062 matching settings: `matching_settings.get`, `.validate` and
//! `.update` (`specs/062-session-heterogeneity/contracts/matching-settings.md`).
//!
//! Settings revisions are append-only. An update writes one revision and its
//! camera overrides, then moves the singleton head by compare-and-set on
//! `head_generation`, all in one tracked `BEGIN IMMEDIATE` transaction with
//! its command row, audit entry and `matching_settings.updated` event. The
//! transaction rolls back when it is dropped uncommitted. A refused update
//! commits in the same transaction: the command row as `refused` and one
//! audit entry; the head is untouched.
//!
//! Validation and update share [`evaluate`]: it checks every override camera,
//! applies the patch, rounds every value to the stored unit and validates
//! what would be stored.
//!
//! Before the first update no revision exists. `get` then returns the shipped
//! defaults as revision 0, and an update with `expectedRevision = 0` writes
//! revision 1.
//!
//! The adapter passes the trusted actor; the desktop has one local principal,
//! [`LOCAL_ACTOR_ID`].
//! shortcut: `audit_event` has no settings subject, so the update audit goes to
//! `audit_log_entry` (entity `matching_settings`).

use contracts_core::error_code::ErrorCode;
use contracts_core::sessions::heterogeneity::settings::{
    CalibrationAgeKind, CalibrationAgePolicy, DarkThermalThresholds, FixedMatchingRules,
    FlatAgeThresholds, FlatOrientationThresholds, GeometryThresholds, MatchingSettings,
    MatchingSettingsGetRequest, MatchingSettingsPatch, MatchingSettingsUpdateRequest,
    MatchingSettingsUpdateResponse, MatchingSettingsValidateRequest, MosaicThresholds,
    SettingsIssue, SettingsSeverity, SettingsValidation,
};
use contracts_core::sessions::heterogeneity::shared::{FieldError, SafeErrorDetails};
use contracts_core::sessions::heterogeneity::{
    BoundedList, CanonicalId, FiniteDecimal, Rfc3339Timestamp, SafeText,
};
use contracts_core::{ContractError, ErrorSeverity};
use persistence_core::DbError;
use persistence_lifecycle::repositories::events::insert_event_conn;
use persistence_sessions::repositories::actors::ensure_spec062_actor;
use persistence_sessions::repositories::change_sequence::insert_repository_change;
use persistence_sessions::repositories::matching_settings_writes as repo;
use persistence_topology::repositories::matching_settings::{
    fetch_settings_revision, SettingsRevisionView,
};
use serde_json::json;
use sha2::{Digest as _, Sha256};
use sqlx::{Connection as _, SqliteConnection, SqlitePool};

/// The desktop's single local principal; the adapter passes it as the actor.
pub const LOCAL_ACTOR_ID: &str = "00000000-0000-7000-8000-000000000001";

/// The entity ID of the settings singleton in refusal details and audits.
pub const SETTINGS_ENTITY_ID: &str = "00000000-0000-7000-8000-000000000062";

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
    repo::settings_head_exists(conn).await.map_err(storage)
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
    evaluate(&mut conn, &base, &request.patch)
        .await
        .map(|(checked, _)| checked)
        .map_err(|f| *f.error)
}

/// The check `validate` and `update` share: every override camera must
/// exist (else `validation.request_invalid`), then the settings issues.
/// Returns the issues and the override rows to store.
async fn evaluate(
    conn: &mut SqliteConnection,
    base: &MatchingSettings,
    patch: &MatchingSettingsPatch,
) -> Result<(SettingsValidation, Vec<CameraPolicyRow>), Failure> {
    let checked = check(base, patch)?;
    let cameras = camera_rows(conn, &checked.effective).await?;
    Ok((checked, cameras))
}

fn round_to(value: FiniteDecimal, scale: f64, field: &str) -> Result<FiniteDecimal, ContractError> {
    scaled(unscaled(value, scale), scale, field)
}

/// The settings exactly as storage would keep them: every decimal rounded
/// to its stored unit (ppm, micro degrees, milli degrees Celsius).
fn as_stored(s: &MatchingSettings) -> Result<MatchingSettings, ContractError> {
    let geometry = |g: &GeometryThresholds, f: &str| -> Result<GeometryThresholds, ContractError> {
        Ok(GeometryThresholds {
            coverage_min_percent: round_to(g.coverage_min_percent, 10_000.0, f)?,
            center_separation_max_percent: round_to(g.center_separation_max_percent, 10_000.0, f)?,
            rotation_max_deg: round_to(g.rotation_max_deg, 1e6, f)?,
        })
    };
    Ok(MatchingSettings {
        same_session: geometry(&s.same_session, "sameSession")?,
        sibling: geometry(&s.sibling, "sibling")?,
        mosaic: MosaicThresholds {
            overlap_min_percent: round_to(s.mosaic.overlap_min_percent, 10_000.0, "mosaic")?,
            overlap_max_percent: round_to(s.mosaic.overlap_max_percent, 10_000.0, "mosaic")?,
            residual_sky_rotation_cap_deg: s.mosaic.residual_sky_rotation_cap_deg,
        },
        dark_thermal: DarkThermalThresholds {
            moderate_deg: round_to(s.dark_thermal.moderate_deg, 1_000.0, "darkThermal")?,
            severe_deg: round_to(s.dark_thermal.severe_deg, 1_000.0, "darkThermal")?,
        },
        flat_orientation: FlatOrientationThresholds {
            normal_through_deg: round_to(s.flat_orientation.normal_through_deg, 1e6, "flat")?,
            red_above_deg: round_to(s.flat_orientation.red_above_deg, 1e6, "flat")?,
        },
        ..s.clone()
    })
}

/// The one check `validate` and `update` share: the base with the patch
/// applied, with every issue in field-path order. Hard bounds and warning
/// thresholds are checked on the decoded decimals, so rounding can never
/// pull an invalid value into range or hide a warning; the cross-field
/// checks run on the stored integer units. Only a valid result is rounded
/// to storage units, and that rounded form is the `effective` settings.
fn check(
    base: &MatchingSettings,
    patch: &MatchingSettingsPatch,
) -> Result<SettingsValidation, ContractError> {
    let raw = base.apply_patch(patch);
    let mut result = raw.validate();
    if result.valid {
        result.effective = as_stored(&raw)?;
    }
    let mut issues = result.issues.clone().into_inner();
    issues.sort_by(|a, b| first_path(a).cmp(first_path(b)));
    if let Ok(sorted) = BoundedList::try_new(issues) {
        result.issues = sorted;
    }
    Ok(result)
}

fn first_path(issue: &SettingsIssue) -> &str {
    issue.field_paths.first().map_or("", |p| p.as_str())
}

/// Field paths whose value differs between two settings.
fn changed_paths(old: &MatchingSettings, new: &MatchingSettings) -> Vec<&'static str> {
    let (o, n) = (old, new);
    let pairs: [(&str, bool); 14] = [
        (
            "sameSession.coverageMinPercent",
            o.same_session.coverage_min_percent != n.same_session.coverage_min_percent,
        ),
        (
            "sameSession.centerSeparationMaxPercent",
            o.same_session.center_separation_max_percent
                != n.same_session.center_separation_max_percent,
        ),
        (
            "sameSession.rotationMaxDeg",
            o.same_session.rotation_max_deg != n.same_session.rotation_max_deg,
        ),
        (
            "sibling.coverageMinPercent",
            o.sibling.coverage_min_percent != n.sibling.coverage_min_percent,
        ),
        (
            "sibling.centerSeparationMaxPercent",
            o.sibling.center_separation_max_percent != n.sibling.center_separation_max_percent,
        ),
        ("sibling.rotationMaxDeg", o.sibling.rotation_max_deg != n.sibling.rotation_max_deg),
        ("mosaic.overlapMinPercent", o.mosaic.overlap_min_percent != n.mosaic.overlap_min_percent),
        ("mosaic.overlapMaxPercent", o.mosaic.overlap_max_percent != n.mosaic.overlap_max_percent),
        ("darkThermal.moderateDeg", o.dark_thermal.moderate_deg != n.dark_thermal.moderate_deg),
        ("darkThermal.severeDeg", o.dark_thermal.severe_deg != n.dark_thermal.severe_deg),
        ("calibrationAge", o.calibration_age != n.calibration_age),
        (
            "flatOrientation.normalThroughDeg",
            o.flat_orientation.normal_through_deg != n.flat_orientation.normal_through_deg,
        ),
        (
            "flatOrientation.redAboveDeg",
            o.flat_orientation.red_above_deg != n.flat_orientation.red_above_deg,
        ),
        ("flatAge.redAfterNights", o.flat_age != n.flat_age),
    ];
    pairs.into_iter().filter(|(_, changed)| *changed).map(|(path, _)| path).collect()
}

/// An RFC 9562 `UUIDv7`: 48-bit Unix milliseconds, then random bits (the
/// workspace `uuid` has no `v7` feature).
pub(crate) fn uuid_v7() -> String {
    let millis = time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000;
    let millis = u64::try_from(millis).unwrap_or(0).to_be_bytes();
    let mut b = *uuid::Uuid::new_v4().as_bytes();
    b[..6].copy_from_slice(&millis[2..]);
    b[6] = (b[6] & 0x0f) | 0x70;
    b[8] = (b[8] & 0x3f) | 0x80;
    uuid::Uuid::from_bytes(b).hyphenated().to_string()
}

pub(crate) fn now() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_owned())
}

/// A spec `Digest`: `sha256:` and 64 lowercase hex characters (71 bytes).
pub(crate) fn digest(value: &serde_json::Value) -> String {
    format!("sha256:{:x}", Sha256::digest(value.to_string().as_bytes()))
}

fn safe(value: &str) -> Result<SafeText, ContractError> {
    SafeText::try_new(value).map_err(|e| ContractError::internal(e.reason_code))
}

fn details(value: &SafeErrorDetails) -> Result<serde_json::Value, ContractError> {
    serde_json::to_value(value).map_err(|e| ContractError::internal(e.to_string()))
}

/// A failed update: the error to return and, for a refusal, the codes to
/// audit in the same transaction before it commits.
struct Failure {
    /// Boxed: `ContractError` is large and `Failure` rides in many `Result`s.
    error: Box<ContractError>,
    audit: Option<Vec<String>>,
}

impl From<ContractError> for Failure {
    fn from(error: ContractError) -> Self {
        Self { error: Box::new(error), audit: None }
    }
}

fn refused(error: ContractError, codes: Vec<String>) -> Failure {
    Failure { error: Box::new(error), audit: Some(codes) }
}

/// The wire name of an error code, such as `concurrency.stale_revision`.
pub(crate) fn code_name(code: ErrorCode) -> String {
    serde_json::to_value(code).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default()
}

/// A refusal whose only audit code is its error code.
fn refused_as_code(error: ContractError) -> Failure {
    let code = code_name(error.code);
    refused(error, vec![code])
}

/// `matching_settings.update`, made by the trusted `actor`.
///
/// One `BEGIN IMMEDIATE` transaction holds the write lock from start to
/// finish: it records the command, runs the guards against the head read
/// in that transaction, writes either the revision or the refusal (command
/// state and one audit row), and commits. A replay of the same command and
/// payload returns its recorded response or refusal; a changed payload is
/// refused with `idempotency.payload_mismatch`.
///
/// # Errors
///
/// - `concurrency.stale_revision` when `expectedRevision` is not the head.
/// - `matching_settings.out_of_bounds` / `.cross_constraint` with the red issues.
/// - `matching_settings.warning_unacknowledged` with the unacknowledged codes.
/// - `idempotency.payload_mismatch` when `commandId` was used for other input.
/// - `validation.request_invalid` for an unknown override camera.
/// - a storage error when the refusal audit cannot be written.
pub async fn matching_settings_update(
    pool: &SqlitePool,
    actor: &CanonicalId,
    request: &MatchingSettingsUpdateRequest,
) -> Result<MatchingSettingsUpdateResponse, ContractError> {
    let mut conn = pool.acquire().await.map_err(|e| storage(e.into()))?;
    repo::enable_foreign_keys(&mut conn).await.map_err(storage)?;
    // Rolls back on drop, so a cancelled or failed update never returns an
    // open transaction to the pool.
    let mut txn = conn.begin_with("BEGIN IMMEDIATE").await.map_err(|e| storage(e.into()))?;
    let outcome = update_inner(&mut txn, actor, request).await;
    match outcome {
        Ok(Outcome::Applied(response)) => {
            txn.commit().await.map_err(|e| storage(e.into()))?;
            Ok(response)
        }
        Ok(Outcome::Refused(error)) => {
            txn.commit().await.map_err(|e| storage(e.into()))?;
            Err(error)
        }
        Err(error) => {
            let _ = txn.rollback().await;
            Err(error)
        }
    }
}

/// What an update transaction commits: a new revision or a refusal.
enum Outcome {
    Applied(MatchingSettingsUpdateResponse),
    Refused(ContractError),
}

/// The audit row of a refused update, against the head `actual` read in
/// the same transaction; the head is untouched.
async fn record_refusal(
    conn: &mut SqliteConnection,
    actor: &CanonicalId,
    request: &MatchingSettingsUpdateRequest,
    actual: u64,
    error: &ContractError,
    codes: &[String],
) -> Result<(), ContractError> {
    let audit_id = uuid_v7();
    let payload = json!({
        "actorId": actor.as_str(),
        "expectedRevision": request.expected_revision,
        "actualRevision": actual,
        "issueCodes": codes,
    })
    .to_string();
    let from = actual.to_string();
    repo::insert_settings_audit(
        conn,
        &repo::SettingsAudit {
            audit_id: &audit_id,
            entity_id: SETTINGS_ENTITY_ID,
            from_state: &from,
            to_state: None,
            trigger: OPERATION,
            outcome: "refused",
            command_id: request.mutation_context.command_id.as_str(),
            at: &now(),
            payload: &payload,
            reason_code: &code_name(error.code),
        },
    )
    .await
    .map_err(storage)
}

/// The red issues, or the unacknowledged warnings, as a refusal.
fn guard(
    checked: &SettingsValidation,
    request: &MatchingSettingsUpdateRequest,
) -> Result<(), Failure> {
    let reds: Vec<&SettingsIssue> =
        checked.issues.iter().filter(|i| i.severity == SettingsSeverity::Red).collect();
    if !reds.is_empty() {
        let code = if reds.iter().any(|i| BOUND_CODES.contains(&i.code.as_str())) {
            ErrorCode::MatchingSettingsOutOfBounds
        } else {
            ErrorCode::MatchingSettingsCrossConstraint
        };
        let codes = reds.iter().map(|i| i.code.as_str().to_owned()).collect();
        let error =
            blocking(code, "settings have red issues").with_details(json!({ "issues": reds }));
        return Err(refused(error, codes));
    }
    let unacknowledged: Vec<String> = checked
        .issues
        .iter()
        .filter(|i| i.severity == SettingsSeverity::Yellow)
        .map(|i| i.code.as_str())
        .filter(|code| !request.acknowledged_warning_codes.iter().any(|a| a.as_str() == *code))
        .map(str::to_owned)
        .collect();
    if !unacknowledged.is_empty() {
        let error = blocking(
            ErrorCode::MatchingSettingsWarningUnacknowledged,
            "settings warnings are not acknowledged",
        )
        .with_details(json!({ "warningCodes": unacknowledged }));
        return Err(refused(error, unacknowledged));
    }
    Ok(())
}

/// The camera row of every override, or `validation.request_invalid` with
/// one field error per unknown camera.
async fn camera_rows(
    conn: &mut SqliteConnection,
    effective: &MatchingSettings,
) -> Result<Vec<CameraPolicyRow>, Failure> {
    let mut rows = Vec::new();
    let mut unknown = Vec::new();
    for (index, policy) in effective.calibration_age.as_slice().iter().enumerate() {
        match repo::camera_row_id(conn, policy.camera_id.as_str()).await.map_err(storage)? {
            Some(row) => rows.push((
                row,
                match policy.kind {
                    CalibrationAgeKind::Dark => "dark",
                    CalibrationAgeKind::Bias => "bias",
                },
                i64::from(policy.fresh_through_days),
                i64::from(policy.red_after_days),
            )),
            None if unknown.len() < 100 => unknown.push(FieldError {
                field: safe(&format!("patch.calibrationAge[{index}].cameraId"))?,
                reason_code: safe("unknown_camera")?,
            }),
            None => {}
        }
    }
    if unknown.is_empty() {
        return Ok(rows);
    }
    let fields =
        BoundedList::try_new(unknown).map_err(|e| ContractError::internal(e.reason_code))?;
    Err(refused_as_code(
        blocking(ErrorCode::ValidationRequestInvalid, "unknown camera")
            .with_details(details(&SafeErrorDetails::FieldErrors { fields })?),
    ))
}

/// `(camera_row_id, kind, fresh_age_days, red_age_days)` of one override.
type CameraPolicyRow = (i64, &'static str, i64, i64);

fn stored_values(s: &MatchingSettings) -> [i64; 13] {
    [
        unscaled(s.same_session.coverage_min_percent, 10_000.0),
        unscaled(s.same_session.center_separation_max_percent, 10_000.0),
        unscaled(s.same_session.rotation_max_deg, 1e6),
        unscaled(s.sibling.coverage_min_percent, 10_000.0),
        unscaled(s.sibling.center_separation_max_percent, 10_000.0),
        unscaled(s.sibling.rotation_max_deg, 1e6),
        unscaled(s.mosaic.overlap_min_percent, 10_000.0),
        unscaled(s.mosaic.overlap_max_percent, 10_000.0),
        unscaled(s.dark_thermal.moderate_deg, 1_000.0),
        unscaled(s.dark_thermal.severe_deg, 1_000.0),
        unscaled(s.flat_orientation.normal_through_deg, 1e6),
        unscaled(s.flat_orientation.red_above_deg, 1e6),
        i64::from(s.flat_age.red_after_nights),
    ]
}

/// `concurrency.stale_revision` for the matching settings, with
/// [`SETTINGS_ENTITY_ID`].
pub(crate) fn stale(expected: u64, actual: u64) -> Result<ContractError, ContractError> {
    let entity_id = CanonicalId::try_new(SETTINGS_ENTITY_ID)
        .map_err(|e| ContractError::internal(e.reason_code))?;
    Ok(blocking(ErrorCode::ConcurrencyStaleRevision, "settings revision changed").with_details(
        details(&SafeErrorDetails::StaleEntity {
            entity_type: safe("matching_settings")?,
            entity_id,
            expected_revision: expected,
            actual_revision: actual,
        })?,
    ))
}

/// The update transaction body. A refusal is recorded (command state and
/// audit row) here, so the caller only commits; any `Err` rolls back.
async fn update_inner(
    conn: &mut SqliteConnection,
    actor: &CanonicalId,
    request: &MatchingSettingsUpdateRequest,
) -> Result<Outcome, ContractError> {
    let payload =
        serde_json::to_value(request).map_err(|e| ContractError::internal(e.to_string()))?;
    let payload_digest = digest(&json!({
        "operation": OPERATION,
        "actorId": actor.as_str(),
        "request": payload,
    }));
    let command_id = request.mutation_context.command_id.as_str();
    let base = load(conn, None).await?;

    // A retry: the same command and payload replay the recorded outcome.
    if let Some(prior) = repo::find_command(conn, command_id).await.map_err(storage)? {
        if prior.digest != payload_digest {
            let error = blocking(ErrorCode::IdempotencyPayloadMismatch, "commandId reused")
                .with_details(details(&SafeErrorDetails::Idempotency {
                    command_id: request.mutation_context.command_id.clone(),
                })?);
            let codes = vec![code_name(error.code)];
            record_refusal(conn, actor, request, base.revision, &error, &codes).await?;
            return Ok(Outcome::Refused(error));
        }
        let recorded =
            prior.response.ok_or_else(|| ContractError::internal("command has no response"))?;
        let parse = |e: serde_json::Error| ContractError::internal(e.to_string());
        return match prior.state.as_str() {
            "applied" => Ok(Outcome::Applied(serde_json::from_str(&recorded).map_err(parse)?)),
            "refused" => Err(serde_json::from_str(&recorded).map_err(parse)?),
            other => Err(ContractError::internal(format!("command state {other}"))),
        };
    }

    let at = now();
    let actor_row = ensure_spec062_actor(conn, actor.as_str(), &at).await.map_err(storage)?;
    let command_row = repo::insert_executing_command(
        conn,
        command_id,
        actor_row,
        OPERATION,
        &payload_digest,
        &at,
    )
    .await
    .map_err(storage)?;

    match apply(conn, actor, request, &base, actor_row, command_row, &at).await {
        Ok(response) => Ok(Outcome::Applied(response)),
        Err(Failure { error, audit: Some(codes) }) => {
            let error_json = serde_json::to_string(&error)
                .map_err(|e| ContractError::internal(e.to_string()))?;
            repo::finish_command_refused(
                conn,
                command_row,
                &now(),
                &code_name(error.code),
                &error_json,
            )
            .await
            .map_err(storage)?;
            record_refusal(conn, actor, request, base.revision, &error, &codes).await?;
            Ok(Outcome::Refused(*error))
        }
        Err(Failure { error, audit: None }) => Err(*error),
    }
}

/// Guard the command against `base` and write the new revision.
#[allow(clippy::too_many_lines, clippy::too_many_arguments)]
async fn apply(
    conn: &mut SqliteConnection,
    actor: &CanonicalId,
    request: &MatchingSettingsUpdateRequest,
    base: &MatchingSettings,
    actor_row: i64,
    command_row: i64,
    at: &str,
) -> Result<MatchingSettingsUpdateResponse, Failure> {
    let command_id = request.mutation_context.command_id.as_str();
    if base.revision != request.expected_revision {
        return Err(refused_as_code(stale(request.expected_revision, base.revision)?));
    }
    let (checked, camera_policies) = evaluate(conn, base, &request.patch).await?;
    guard(&checked, request)?;
    let effective = checked.effective.clone();

    let sequence = insert_repository_change(conn, Some(command_row), at).await.map_err(storage)?;

    let revision = base.revision + 1;
    let revision_number = i64::try_from(revision).map_err(|_| bad_value("revision"))?;
    let revision_public_id = uuid_v7();
    let values = stored_values(&effective);
    // The revision number keeps two revisions with equal values distinct.
    let canonical_digest = digest(&json!({
        "revision": revision,
        "values": values,
        "calibrationAge": effective.calibration_age,
    }));
    let revision_row = repo::insert_settings_revision(
        conn,
        &repo::NewSettingsRevision {
            public_id: &revision_public_id,
            revision_number,
            values,
            canonical_digest: &canonical_digest,
            actor_row_id: actor_row,
            command_row_id: command_row,
            created_sequence: sequence,
            created_at: at,
            camera_policies,
        },
    )
    .await
    .map_err(storage)?;
    let base_number = i64::try_from(base.revision).map_err(|_| bad_value("revision"))?;
    if !repo::move_settings_head(conn, base_number, revision_row).await.map_err(storage)? {
        return Err(refused_as_code(stale(request.expected_revision, base.revision + 1)?));
    }

    let settings = load(conn, None).await?;
    let warnings: Vec<SettingsIssue> =
        checked.issues.iter().filter(|i| i.severity == SettingsSeverity::Yellow).cloned().collect();
    let warning_codes: Vec<&str> = warnings.iter().map(|w| w.code.as_str()).collect();
    let changed = changed_paths(base, &settings);
    let audit_id = uuid_v7();
    let from = base.revision.to_string();
    let to = settings.revision.to_string();
    let audit_payload = json!({
        "actorId": actor.as_str(),
        "previousRevision": base.revision,
        "revision": settings.revision,
        "changedFieldPaths": changed,
        "warningCodes": warning_codes,
    });
    repo::insert_settings_audit(
        conn,
        &repo::SettingsAudit {
            audit_id: &audit_id,
            entity_id: &revision_public_id,
            from_state: &from,
            to_state: Some(&to),
            trigger: OPERATION,
            outcome: "applied",
            command_id,
            at,
            payload: &audit_payload.to_string(),
            reason_code: "settings_updated",
        },
    )
    .await
    .map_err(storage)?;
    let event = json!({
        "event": "matching_settings.updated",
        "eventId": uuid_v7(),
        "occurredAt": at,
        "actorId": actor.as_str(),
        "commandId": command_id,
        "entityRefs": [],
        "previousRevision": base.revision,
        "revision": settings.revision,
        "changedFieldPaths": changed,
        "warningCodes": warning_codes,
    });
    insert_event_conn(conn, "matching_settings.updated", "user", at, &event.to_string())
        .await
        .map_err(storage)?;

    let response = MatchingSettingsUpdateResponse {
        settings,
        warnings: BoundedList::try_new(warnings)
            .map_err(|e| ContractError::internal(e.reason_code))?,
        audit_id: CanonicalId::try_new(audit_id)
            .map_err(|e| ContractError::internal(e.reason_code))?,
    };
    let response_json =
        serde_json::to_string(&response).map_err(|e| ContractError::internal(e.to_string()))?;
    repo::finish_command_applied(conn, command_row, at, &response_json).await.map_err(storage)?;
    Ok(response)
}

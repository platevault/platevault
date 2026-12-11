//! Spec 062 `matching_settings.*` use cases (astro_plan-sgupp).

use app_core_projects::matching_settings::{
    matching_settings_get, matching_settings_update, matching_settings_validate,
};
use contracts_core::error_code::ErrorCode;
use contracts_core::sessions::heterogeneity::settings::{
    CalibrationAgeKind, CalibrationAgePolicy, GeometryThresholdPatch, MatchingSettingsGetRequest,
    MatchingSettingsPatch, MatchingSettingsUpdateRequest, MatchingSettingsValidateRequest,
};
use contracts_core::sessions::heterogeneity::shared::CanonicalUuid;
use contracts_core::sessions::heterogeneity::{
    BoundedList, CanonicalId, FiniteDecimal, MutationContext, SafeText,
};
use persistence_topology::test_support as support;

fn uid7() -> String {
    let mut b = *uuid::Uuid::new_v4().as_bytes();
    b[6] = (b[6] & 0x0f) | 0x70;
    b[8] = (b[8] & 0x3f) | 0x80;
    uuid::Uuid::from_bytes(b).hyphenated().to_string()
}

fn dec(v: f64) -> FiniteDecimal {
    FiniteDecimal::try_new(v).unwrap()
}

fn coverage(v: f64) -> MatchingSettingsPatch {
    MatchingSettingsPatch {
        same_session: Some(GeometryThresholdPatch {
            coverage_min_percent: Some(dec(v)),
            ..GeometryThresholdPatch::default()
        }),
        ..MatchingSettingsPatch::default()
    }
}

fn update(
    expected: u64,
    patch: MatchingSettingsPatch,
    acks: &[&str],
) -> MatchingSettingsUpdateRequest {
    MatchingSettingsUpdateRequest {
        expected_revision: expected,
        patch,
        acknowledged_warning_codes: BoundedList::try_new(
            acks.iter().map(|a| SafeText::try_new(*a).unwrap()).collect(),
        )
        .unwrap(),
        mutation_context: MutationContext {
            command_id: CanonicalUuid::try_new(uid7()).unwrap(),
            reason: None,
            approval_digest: None,
        },
    }
}

#[tokio::test]
async fn get_before_any_update_returns_the_defaults_as_revision_zero() {
    let db = support::setup_db().await;
    let s = matching_settings_get(db.pool(), &MatchingSettingsGetRequest { revision: None })
        .await
        .unwrap();
    assert_eq!(s.revision, 0);
    assert!((s.same_session.coverage_min_percent.get() - 95.0).abs() < 1e-9);
    assert!((s.mosaic.residual_sky_rotation_cap_deg.get() - 10.0).abs() < 1e-9);
    let err = matching_settings_get(db.pool(), &MatchingSettingsGetRequest { revision: Some(3) })
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::MatchingSettingsRevisionNotFound);
}

#[tokio::test]
async fn update_writes_a_revision_and_get_reads_it_back() {
    let db = support::setup_db().await;
    let res = matching_settings_update(db.pool(), &update(0, coverage(96.5), &[])).await.unwrap();
    assert_eq!(res.settings.revision, 1);
    assert!((res.settings.same_session.coverage_min_percent.get() - 96.5).abs() < 1e-9);
    assert!(res.warnings.is_empty());
    let res2 = matching_settings_update(db.pool(), &update(1, coverage(97.0), &[])).await.unwrap();
    assert_eq!(res2.settings.revision, 2);
    let old = matching_settings_get(db.pool(), &MatchingSettingsGetRequest { revision: Some(1) })
        .await
        .unwrap();
    assert!((old.same_session.coverage_min_percent.get() - 96.5).abs() < 1e-9);
    let head = matching_settings_get(db.pool(), &MatchingSettingsGetRequest { revision: None })
        .await
        .unwrap();
    assert_eq!(head.revision, 2);
    // Revision 0 no longer exists once a head does.
    let err = matching_settings_get(db.pool(), &MatchingSettingsGetRequest { revision: Some(0) })
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::MatchingSettingsRevisionNotFound);
}

#[tokio::test]
async fn a_stale_expected_revision_is_refused() {
    let db = support::setup_db().await;
    matching_settings_update(db.pool(), &update(0, coverage(96.0), &[])).await.unwrap();
    let err =
        matching_settings_update(db.pool(), &update(0, coverage(97.0), &[])).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::ConcurrencyStaleRevision);
}

#[tokio::test]
async fn red_issues_and_unacknowledged_warnings_are_refused() {
    let db = support::setup_db().await;
    let err =
        matching_settings_update(db.pool(), &update(0, coverage(80.0), &[])).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::MatchingSettingsOutOfBounds);
    // Sibling coverage above same-session coverage breaks a cross-field rule.
    let cross = MatchingSettingsPatch {
        sibling: Some(GeometryThresholdPatch {
            coverage_min_percent: Some(dec(95.0)),
            ..GeometryThresholdPatch::default()
        }),
        same_session: Some(GeometryThresholdPatch {
            coverage_min_percent: Some(dec(94.0)),
            ..GeometryThresholdPatch::default()
        }),
        ..MatchingSettingsPatch::default()
    };
    let err = matching_settings_update(db.pool(), &update(0, cross, &[])).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::MatchingSettingsCrossConstraint);
    // 92 is in bounds but below the yellow boundary of 93.
    let err =
        matching_settings_update(db.pool(), &update(0, coverage(92.0), &[])).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::MatchingSettingsWarningUnacknowledged);
    let ok = matching_settings_update(
        db.pool(),
        &update(0, coverage(92.0), &["settings.warning.risky_value"]),
    )
    .await
    .unwrap();
    assert_eq!(ok.warnings.len(), 1);
}

#[tokio::test]
async fn a_retried_command_returns_the_first_response() {
    let db = support::setup_db().await;
    let req = update(0, coverage(96.0), &[]);
    let first = matching_settings_update(db.pool(), &req).await.unwrap();
    let again = matching_settings_update(db.pool(), &req).await.unwrap();
    assert_eq!(first, again);
    let head = matching_settings_get(db.pool(), &MatchingSettingsGetRequest { revision: None })
        .await
        .unwrap();
    assert_eq!(head.revision, 1);
}

#[tokio::test]
async fn camera_overrides_are_stored_with_the_revision() {
    let db = support::setup_db().await;
    let seq: i64 = sqlx::query_scalar(
        "INSERT INTO repository_change (command_row_id, created_at)
         VALUES (NULL, '2026-07-21T00:00:00Z') RETURNING sequence",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    let camera = uid7();
    sqlx::query(
        "INSERT INTO camera (public_id, display_name, head_generation, created_sequence, created_at)
         VALUES (?, 'cam', 0, ?, '2026-07-21T00:00:00Z')",
    )
    .bind(&camera)
    .bind(seq)
    .execute(db.pool())
    .await
    .unwrap();
    let patch = MatchingSettingsPatch {
        calibration_age: Some(
            BoundedList::try_new(vec![CalibrationAgePolicy {
                camera_id: CanonicalId::try_new(camera.clone()).unwrap(),
                kind: CalibrationAgeKind::Dark,
                fresh_through_days: 200,
                red_after_days: 400,
            }])
            .unwrap(),
        ),
        ..MatchingSettingsPatch::default()
    };
    let res = matching_settings_update(db.pool(), &update(0, patch, &[])).await.unwrap();
    let policy = &res.settings.calibration_age.as_slice()[0];
    assert_eq!(policy.camera_id.as_str(), camera);
    assert_eq!((policy.fresh_through_days, policy.red_after_days), (200, 400));
}

#[tokio::test]
async fn validate_applies_the_patch_to_the_base_revision() {
    let db = support::setup_db().await;
    let v = matching_settings_validate(
        db.pool(),
        &MatchingSettingsValidateRequest { base_revision: 0, patch: coverage(92.0) },
    )
    .await
    .unwrap();
    assert!(v.valid);
    assert_eq!(v.issues.len(), 1);
    assert!((v.effective.same_session.coverage_min_percent.get() - 92.0).abs() < 1e-9);
    let err = matching_settings_validate(
        db.pool(),
        &MatchingSettingsValidateRequest { base_revision: 9, patch: coverage(92.0) },
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::MatchingSettingsRevisionNotFound);
}

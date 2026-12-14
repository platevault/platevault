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

fn actor() -> CanonicalId {
    CanonicalId::try_new(app_core_projects::matching_settings::LOCAL_ACTOR_ID).unwrap()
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
    let res = matching_settings_update(db.pool(), &actor(), &update(0, coverage(96.5), &[]))
        .await
        .unwrap();
    assert_eq!(res.settings.revision, 1);
    assert!((res.settings.same_session.coverage_min_percent.get() - 96.5).abs() < 1e-9);
    assert!(res.warnings.is_empty());
    let res2 = matching_settings_update(db.pool(), &actor(), &update(1, coverage(97.0), &[]))
        .await
        .unwrap();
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
    matching_settings_update(db.pool(), &actor(), &update(0, coverage(96.0), &[])).await.unwrap();
    let err = matching_settings_update(db.pool(), &actor(), &update(0, coverage(97.0), &[]))
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::ConcurrencyStaleRevision);
}

#[tokio::test]
async fn red_issues_and_unacknowledged_warnings_are_refused() {
    let db = support::setup_db().await;
    let err = matching_settings_update(db.pool(), &actor(), &update(0, coverage(80.0), &[]))
        .await
        .unwrap_err();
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
    let err =
        matching_settings_update(db.pool(), &actor(), &update(0, cross, &[])).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::MatchingSettingsCrossConstraint);
    // 92 is in bounds but below the yellow boundary of 93.
    let err = matching_settings_update(db.pool(), &actor(), &update(0, coverage(92.0), &[]))
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::MatchingSettingsWarningUnacknowledged);
    let ok = matching_settings_update(
        db.pool(),
        &actor(),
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
    let first = matching_settings_update(db.pool(), &actor(), &req).await.unwrap();
    let again = matching_settings_update(db.pool(), &actor(), &req).await.unwrap();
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
    let res = matching_settings_update(db.pool(), &actor(), &update(0, patch, &[])).await.unwrap();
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

// ---- Round-2 review blockers (PR #2203) ----

async fn insert_camera(pool: &sqlx::SqlitePool) -> String {
    let seq: i64 = sqlx::query_scalar(
        "INSERT INTO repository_change (command_row_id, created_at)
         VALUES (NULL, '2026-07-21T00:00:00Z') RETURNING sequence",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    let camera = uid7();
    sqlx::query(
        "INSERT INTO camera (public_id, display_name, head_generation, created_sequence, created_at)
         VALUES (?, 'cam', 0, ?, '2026-07-21T00:00:00Z')",
    )
    .bind(&camera)
    .bind(seq)
    .execute(pool)
    .await
    .unwrap();
    camera
}

fn policy(camera: &str, kind: CalibrationAgeKind, fresh: u32, red: u32) -> CalibrationAgePolicy {
    CalibrationAgePolicy {
        camera_id: CanonicalId::try_new(camera).unwrap(),
        kind,
        fresh_through_days: fresh,
        red_after_days: red,
    }
}

fn ages(policies: Vec<CalibrationAgePolicy>) -> MatchingSettingsPatch {
    MatchingSettingsPatch {
        calibration_age: Some(BoundedList::try_new(policies).unwrap()),
        ..MatchingSettingsPatch::default()
    }
}

fn codes(v: &contracts_core::sessions::heterogeneity::settings::SettingsValidation) -> Vec<String> {
    v.issues.iter().map(|i| i.code.as_str().to_owned()).collect()
}

async fn head_revision(pool: &sqlx::SqlitePool) -> u64 {
    matching_settings_get(pool, &MatchingSettingsGetRequest { revision: None })
        .await
        .unwrap()
        .revision
}

/// Blocker 2: the maximum list of failing overrides returns issues, never panics.
#[tokio::test]
async fn validate_with_500_failing_overrides_returns_bounded_issues() {
    let db = support::setup_db().await;
    let cam = insert_camera(db.pool()).await;
    let policies: Vec<_> =
        (0..500).map(|_| policy(&cam, CalibrationAgeKind::Dark, 1_800, 1_826)).collect();
    let v = matching_settings_validate(
        db.pool(),
        &MatchingSettingsValidateRequest { base_revision: 0, patch: ages(policies) },
    )
    .await
    .unwrap();
    assert!(!v.valid);
    assert!(!v.issues.is_empty() && v.issues.len() <= 500);
    assert!(codes(&v).contains(&"settings.out_of_bounds".to_owned()));
}

/// Blocker 3: validate enforces the stored limits, keys and rounding.
#[tokio::test]
async fn validate_enforces_the_stored_limits_keys_and_rounding() {
    let db = support::setup_db().await;
    let cam = insert_camera(db.pool()).await;
    for (fresh, red) in [(0, 30), (0, 400), (1, 30)] {
        let v = matching_settings_validate(
            db.pool(),
            &MatchingSettingsValidateRequest {
                base_revision: 0,
                patch: ages(vec![policy(&cam, CalibrationAgeKind::Dark, fresh, red)]),
            },
        )
        .await
        .unwrap();
        assert!(!v.valid, "fresh {fresh} red {red} must be refused");
    }
    let dup = ages(vec![
        policy(&cam, CalibrationAgeKind::Bias, 10, 100),
        policy(&cam, CalibrationAgeKind::Bias, 20, 200),
    ]);
    let v = matching_settings_validate(
        db.pool(),
        &MatchingSettingsValidateRequest { base_revision: 0, patch: dup },
    )
    .await
    .unwrap();
    assert!(!v.valid);
    assert!(codes(&v).contains(&"settings.calibration_age_duplicate".to_owned()));
    let flat: MatchingSettingsPatch = serde_json::from_value(serde_json::json!({
        "flatOrientation": { "normalThroughDeg": 1.0, "redAboveDeg": 1.000_000_1 }
    }))
    .unwrap();
    let v = matching_settings_validate(
        db.pool(),
        &MatchingSettingsValidateRequest { base_revision: 0, patch: flat.clone() },
    )
    .await
    .unwrap();
    assert!(!v.valid);
    assert!(codes(&v).contains(&"settings.flat_orientation_order".to_owned()));
}

/// Blocker 3: input outcomes are refusals, never internal database faults.
#[tokio::test]
async fn update_refuses_duplicates_and_rounding_collisions_as_input_errors() {
    let db = support::setup_db().await;
    let cam = insert_camera(db.pool()).await;
    let dup = ages(vec![
        policy(&cam, CalibrationAgeKind::Dark, 10, 100),
        policy(&cam, CalibrationAgeKind::Dark, 20, 200),
    ]);
    let err =
        matching_settings_update(db.pool(), &actor(), &update(0, dup, &[])).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::MatchingSettingsCrossConstraint);
    let flat: MatchingSettingsPatch = serde_json::from_value(serde_json::json!({
        "flatOrientation": { "normalThroughDeg": 1.0, "redAboveDeg": 1.000_000_1 }
    }))
    .unwrap();
    let err =
        matching_settings_update(db.pool(), &actor(), &update(0, flat, &[])).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::MatchingSettingsCrossConstraint);
    let err = matching_settings_update(
        db.pool(),
        &actor(),
        &update(0, ages(vec![policy(&cam, CalibrationAgeKind::Dark, 0, 30)]), &[]),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::MatchingSettingsOutOfBounds);
}

/// Blocker 4: a refused update is audited with its issue codes; the head stays.
#[tokio::test]
async fn a_refused_update_is_audited_and_leaves_the_head() {
    let db = support::setup_db().await;
    matching_settings_update(db.pool(), &actor(), &update(0, coverage(96.0), &[])).await.unwrap();
    let stale = update(0, coverage(97.0), &[]);
    matching_settings_update(db.pool(), &actor(), &stale).await.unwrap_err();
    let red = update(1, coverage(80.0), &[]);
    matching_settings_update(db.pool(), &actor(), &red).await.unwrap_err();
    assert_eq!(head_revision(db.pool()).await, 1);
    let rows: Vec<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT request_id, reason_code, payload FROM audit_log_entry
         WHERE entity_type = 'matching_settings' AND outcome = 'refused' ORDER BY at, audit_id",
    )
    .fetch_all(db.pool())
    .await
    .unwrap();
    let find = |id: &str| rows.iter().find(|r| r.0 == id).cloned().expect("refusal audited");
    let s = find(stale.mutation_context.command_id.as_str());
    assert_eq!(s.1, "concurrency.stale_revision");
    let r = find(red.mutation_context.command_id.as_str());
    assert_eq!(r.1, "matching_settings.out_of_bounds");
    assert!(r.2.unwrap().contains("settings.out_of_bounds"));
}

/// Blocker 5: shared contract codes and details.
#[tokio::test]
async fn refusals_carry_the_shared_contract_details() {
    let db = support::setup_db().await;
    let req = update(0, coverage(96.0), &[]);
    matching_settings_update(db.pool(), &actor(), &req).await.unwrap();
    let mut changed = req.clone();
    changed.patch = coverage(97.0);
    let err = matching_settings_update(db.pool(), &actor(), &changed).await.unwrap_err();
    let wire = serde_json::to_value(&err).unwrap();
    assert_eq!(wire["code"], "idempotency.payload_mismatch");
    assert_eq!(wire["details"]["kind"], "idempotency");
    assert_eq!(wire["details"]["commandId"], req.mutation_context.command_id.as_str());

    let err = matching_settings_update(db.pool(), &actor(), &update(0, coverage(97.0), &[]))
        .await
        .unwrap_err();
    let wire = serde_json::to_value(&err).unwrap();
    assert_eq!(wire["code"], "concurrency.stale_revision");
    assert_eq!(wire["details"]["kind"], "stale_entity");
    assert_eq!(wire["details"]["expectedRevision"], 0);
    assert_eq!(wire["details"]["actualRevision"], 1);

    let err = matching_settings_update(
        db.pool(),
        &actor(),
        &update(1, ages(vec![policy(&uid7(), CalibrationAgeKind::Dark, 10, 100)]), &[]),
    )
    .await
    .unwrap_err();
    let wire = serde_json::to_value(&err).unwrap();
    assert_eq!(wire["code"], "validation.request_invalid");
    assert_eq!(wire["details"]["kind"], "field_errors");
    assert_eq!(wire["details"]["fields"][0]["field"], "patch.calibrationAge[0].cameraId");
}

/// Blocker 6: one `matching_settings.updated` event per committed revision.
#[tokio::test]
async fn an_update_records_one_event_and_replay_adds_none() {
    let db = support::setup_db().await;
    let flat: MatchingSettingsPatch = serde_json::from_value(serde_json::json!({
        "flatOrientation": { "normalThroughDeg": 2.5, "redAboveDeg": 5.0 }
    }))
    .unwrap();
    let req = update(0, flat, &[]);
    matching_settings_update(db.pool(), &actor(), &req).await.unwrap();
    matching_settings_update(db.pool(), &actor(), &req).await.unwrap();
    let rows: Vec<String> =
        sqlx::query_scalar("SELECT payload FROM events WHERE topic = 'matching_settings.updated'")
            .fetch_all(db.pool())
            .await
            .unwrap();
    assert_eq!(rows.len(), 1);
    let payload: serde_json::Value = serde_json::from_str(&rows[0]).unwrap();
    assert_eq!(payload["revision"], 1);
    assert_eq!(payload["previousRevision"], 0);
    assert_eq!(
        payload["changedFieldPaths"],
        serde_json::json!(["flatOrientation.normalThroughDeg"])
    );
}

/// Blocker 7: omitted request fields decode as absent.
#[tokio::test]
async fn sparse_requests_decode_and_keep_omitted_fields() {
    let db = support::setup_db().await;
    let get: MatchingSettingsGetRequest = serde_json::from_value(serde_json::json!({})).unwrap();
    assert_eq!(get.revision, None);
    let patch: MatchingSettingsPatch =
        serde_json::from_value(serde_json::json!({ "mosaic": { "overlapMinPercent": 6.0 } }))
            .unwrap();
    let v = matching_settings_validate(
        db.pool(),
        &MatchingSettingsValidateRequest { base_revision: 0, patch },
    )
    .await
    .unwrap();
    assert!((v.effective.mosaic.overlap_min_percent.get() - 6.0).abs() < 1e-9);
    assert!((v.effective.mosaic.overlap_max_percent.get() - 40.0).abs() < 1e-9);
}

/// Blockers 8 and 9: stored digest and real `UUIDv7` timestamps.
#[tokio::test]
async fn revisions_store_a_71_byte_digest_and_uuid_v7_ids() {
    let db = support::setup_db().await;
    let before =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis();
    let res = matching_settings_update(db.pool(), &actor(), &update(0, coverage(96.0), &[]))
        .await
        .unwrap();
    let (digest, public_id): (String, String) = sqlx::query_as(
        "SELECT canonical_digest, public_id FROM matching_settings_revision WHERE revision_number = 1",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(digest.len(), 71);
    assert!(digest.starts_with("sha256:"));
    for id in [public_id, res.audit_id.as_str().to_owned()] {
        let u = uuid::Uuid::parse_str(&id).unwrap();
        let b = u.as_bytes();
        let ms = b[..6].iter().fold(0u128, |acc, x| (acc << 8) | u128::from(*x));
        assert!(ms >= before && ms <= before + 60_000, "{id} has timestamp {ms}");
    }
}

/// Blocker 8: the trusted actor is stored and bound to replay.
#[tokio::test]
async fn the_trusted_actor_is_stored_and_bound_to_the_command() {
    let db = support::setup_db().await;
    let other = CanonicalId::try_new(uid7()).unwrap();
    let req = update(0, coverage(96.0), &[]);
    let res = matching_settings_update(db.pool(), &other, &req).await.unwrap();
    assert_eq!(res.settings.updated_by, other);
    let err = matching_settings_update(db.pool(), &actor(), &req).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::IdempotencyPayloadMismatch);
}

/// The refused audit rows for one command ID: `(reason_code, payload)`.
async fn refusal_audits(pool: &sqlx::SqlitePool, command_id: &str) -> Vec<(String, String)> {
    sqlx::query_as(
        "SELECT reason_code, payload FROM audit_log_entry
         WHERE entity_type = 'matching_settings' AND outcome = 'refused' AND request_id = ?",
    )
    .bind(command_id)
    .fetch_all(pool)
    .await
    .unwrap()
}

fn with_command(mut req: MatchingSettingsUpdateRequest, id: &str) -> MatchingSettingsUpdateRequest {
    req.mutation_context.command_id = CanonicalUuid::try_new(id).unwrap();
    req
}

/// Round 3, blocker 1: a refused command ID stays refused. A changed
/// payload is a payload mismatch; the same payload replays the refusal.
#[tokio::test]
async fn a_refused_command_id_cannot_later_change_settings() {
    let db = support::setup_db().await;
    let refused = update(0, coverage(80.0), &[]);
    let id = refused.mutation_context.command_id.as_str().to_owned();
    let err = matching_settings_update(db.pool(), &actor(), &refused).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::MatchingSettingsOutOfBounds);

    let changed = with_command(update(0, coverage(96.0), &[]), &id);
    let err = matching_settings_update(db.pool(), &actor(), &changed).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::IdempotencyPayloadMismatch);
    assert_eq!(head_revision(db.pool()).await, 0);

    let replay = matching_settings_update(db.pool(), &actor(), &refused).await.unwrap_err();
    assert_eq!(replay, err_of(db.pool(), &refused).await);
    assert_eq!(replay.code, ErrorCode::MatchingSettingsOutOfBounds);
    assert_eq!(head_revision(db.pool()).await, 0);
}

async fn err_of(
    pool: &sqlx::SqlitePool,
    req: &MatchingSettingsUpdateRequest,
) -> contracts_core::ContractError {
    matching_settings_update(pool, &actor(), req).await.unwrap_err()
}

/// Round 3, blocker 2: a `UUIDv4` command ID gets a typed payload mismatch
/// whose details carry that same ID.
#[tokio::test]
async fn a_uuid_v4_retry_with_a_changed_payload_is_a_payload_mismatch() {
    let db = support::setup_db().await;
    let v4 = uuid::Uuid::new_v4().hyphenated().to_string();
    let first = with_command(update(0, coverage(96.0), &[]), &v4);
    matching_settings_update(db.pool(), &actor(), &first).await.unwrap();
    let changed = with_command(update(0, coverage(97.0), &[]), &v4);
    let err = matching_settings_update(db.pool(), &actor(), &changed).await.unwrap_err();
    let wire = serde_json::to_value(&err).unwrap();
    assert_eq!(wire["code"], "idempotency.payload_mismatch");
    assert_eq!(wire["details"]["kind"], "idempotency");
    assert_eq!(wire["details"]["commandId"], v4);
}

/// Round 3, blocker 3: every refusal writes exactly one audit row, with the
/// actor and the head revision the refusal was decided against.
#[tokio::test]
async fn every_refusal_writes_one_audit_row_with_the_actor() {
    let db = support::setup_db().await;
    let applied = update(0, coverage(96.0), &[]);
    matching_settings_update(db.pool(), &actor(), &applied).await.unwrap();

    let unknown_camera =
        update(1, ages(vec![policy(&uid7(), CalibrationAgeKind::Dark, 10, 100)]), &[]);
    let stale = update(0, coverage(97.0), &[]);
    let mismatch =
        with_command(update(1, coverage(95.0), &[]), applied.mutation_context.command_id.as_str());
    let cases =
        [(&unknown_camera, "validation.request_invalid"), (&stale, "concurrency.stale_revision")];
    for (req, code) in cases {
        matching_settings_update(db.pool(), &actor(), req).await.unwrap_err();
        let rows = refusal_audits(db.pool(), req.mutation_context.command_id.as_str()).await;
        assert_eq!(rows.len(), 1, "{code}: one audit row");
        assert_eq!(rows[0].0, code);
        let payload: serde_json::Value = serde_json::from_str(&rows[0].1).unwrap();
        assert_eq!(payload["actorId"], app_core_projects::matching_settings::LOCAL_ACTOR_ID);
        assert_eq!(payload["actualRevision"], 1);
    }
    let err = matching_settings_update(db.pool(), &actor(), &mismatch).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::IdempotencyPayloadMismatch);
    let rows = refusal_audits(db.pool(), mismatch.mutation_context.command_id.as_str()).await;
    assert_eq!(rows.len(), 1, "payload mismatch: one audit row");
    assert_eq!(rows[0].0, "idempotency.payload_mismatch");
    let payload: serde_json::Value = serde_json::from_str(&rows[0].1).unwrap();
    assert_eq!(payload["actorId"], app_core_projects::matching_settings::LOCAL_ACTOR_ID);
    assert_eq!(head_revision(db.pool()).await, 1);
}

async fn validate_base0(
    pool: &sqlx::SqlitePool,
    patch: MatchingSettingsPatch,
) -> contracts_core::sessions::heterogeneity::settings::SettingsValidation {
    matching_settings_validate(pool, &MatchingSettingsValidateRequest { base_revision: 0, patch })
        .await
        .unwrap()
}

/// Round 3, blocker 4: the thermal gap is compared in stored millidegrees,
/// exactly as the SQL check `severe >= moderate + 500`.
#[tokio::test]
async fn the_thermal_gap_boundary_matches_the_stored_check() {
    let db = support::setup_db().await;
    let thermal = |moderate: f64, severe: f64| -> MatchingSettingsPatch {
        serde_json::from_value(serde_json::json!({
            "darkThermal": { "moderateDeg": moderate, "severeDeg": severe }
        }))
        .unwrap()
    };
    let v = validate_base0(db.pool(), thermal(0.189, 0.689)).await;
    assert!(v.valid, "{:?}", codes(&v));
    let v = validate_base0(db.pool(), thermal(0.189, 0.688)).await;
    assert!(codes(&v).contains(&"settings.dark_thermal_gap".to_owned()));
    let res =
        matching_settings_update(db.pool(), &actor(), &update(0, thermal(0.189, 0.689), &[])).await;
    assert_eq!(res.unwrap().settings.revision, 1);
}

/// Round 3, blocker 5: an unknown camera fails preview exactly as it fails save.
#[tokio::test]
async fn validate_refuses_an_unknown_camera_like_update() {
    let db = support::setup_db().await;
    let patch = ages(vec![policy(&uid7(), CalibrationAgeKind::Dark, 10, 100)]);
    let preview = matching_settings_validate(
        db.pool(),
        &MatchingSettingsValidateRequest { base_revision: 0, patch: patch.clone() },
    )
    .await
    .unwrap_err();
    let save =
        matching_settings_update(db.pool(), &actor(), &update(0, patch, &[])).await.unwrap_err();
    assert_eq!(preview.code, ErrorCode::ValidationRequestInvalid);
    assert_eq!(preview.code, save.code);
    assert_eq!(preview.details, save.details);
}

/// Round 3, blocker 6: a mutation context with only `commandId` decodes.
#[test]
fn a_mutation_context_with_only_a_command_id_decodes() {
    let ctx: MutationContext =
        serde_json::from_value(serde_json::json!({ "commandId": uid7() })).unwrap();
    assert_eq!((ctx.reason, ctx.approval_digest), (None, None));
}

fn moderate(v: f64) -> MatchingSettingsPatch {
    serde_json::from_value(serde_json::json!({
        "darkThermal": { "moderateDeg": v, "severeDeg": 2.0 }
    }))
    .unwrap()
}

/// Round 4, blocker 1: the raw request value is checked against the bounds
/// before rounding. 0.0999 rounds to 0.1 but is out of bounds.
#[tokio::test]
async fn a_value_below_the_bound_is_refused_before_rounding() {
    let db = support::setup_db().await;
    let v = validate_base0(db.pool(), moderate(0.0999)).await;
    assert!(!v.valid);
    assert_eq!(codes(&v), vec!["settings.out_of_bounds".to_owned()]);
    let req = update(0, moderate(0.0999), &[]);
    let err = matching_settings_update(db.pool(), &actor(), &req).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::MatchingSettingsOutOfBounds);
    let rows = refusal_audits(db.pool(), req.mutation_context.command_id.as_str()).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].0, "matching_settings.out_of_bounds");
    assert_eq!(head_revision(db.pool()).await, 0);
}

/// Round 4, blocker 1: the bound itself is accepted.
#[tokio::test]
async fn a_value_on_the_bound_is_accepted() {
    let db = support::setup_db().await;
    let v = validate_base0(db.pool(), moderate(0.1)).await;
    assert!(v.valid && v.issues.is_empty(), "{:?}", codes(&v));
    let res = matching_settings_update(db.pool(), &actor(), &update(0, moderate(0.1), &[]))
        .await
        .unwrap();
    assert_eq!(res.settings.revision, 1);
    assert!((res.settings.dark_thermal.moderate_deg.get() - 0.1).abs() < 1e-9);
}

/// Round 4, blocker 1: 1.0001 rounds to 1 but is above the warning boundary.
#[tokio::test]
async fn a_value_past_the_warning_boundary_warns_before_rounding() {
    let db = support::setup_db().await;
    let v = validate_base0(db.pool(), moderate(1.0001)).await;
    assert!(v.valid);
    assert_eq!(codes(&v), vec!["settings.warning.risky_value".to_owned()]);
    let req = update(0, moderate(1.0001), &[]);
    let err = matching_settings_update(db.pool(), &actor(), &req).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::MatchingSettingsWarningUnacknowledged);
    let rows = refusal_audits(db.pool(), req.mutation_context.command_id.as_str()).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].0, "matching_settings.warning_unacknowledged");
    assert_eq!(head_revision(db.pool()).await, 0);
    let ok = matching_settings_update(
        db.pool(),
        &actor(),
        &update(0, moderate(1.0001), &["settings.warning.risky_value"]),
    )
    .await
    .unwrap();
    assert_eq!(ok.settings.revision, 1);
    assert_eq!(ok.warnings.len(), 1);
    assert!((ok.settings.dark_thermal.moderate_deg.get() - 1.0).abs() < 1e-9);
}

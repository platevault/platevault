// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

#[tokio::test]
async fn confirm_publishes_inventory_confirmed_on_success() {
    let tmp = tempfile::tempdir().unwrap();
    write_fits(
        tmp.path(),
        "light_001.fits",
        "Light Frame",
        Some("M42"),
        Some("Ha"),
        Some("2025-10-10T22:00:00"),
    );

    let db = test_db().await;
    let bus = make_bus(&db);
    let mut rx = bus.subscribe();

    setup_classified_item(
        &db,
        "item-evt1",
        "classified",
        Some("light"),
        "sig-evt1",
        &["light_001.fits"],
    )
    .await;

    let resp = confirm(
        db.pool(),
        &bus,
        ConfirmRequest {
            inbox_item_id: "item-evt1".to_owned(),
            content_signature: "sig-evt1".to_owned(),
            destructive_destination: None,
            root_absolute_path: tmp.path().to_owned(),
            root_id: None,
            chosen_attribution: None,
        },
    )
    .await
    .unwrap();

    let envelope =
        rx.try_recv().expect("inventory.confirmed must be published on a successful confirm");
    assert_eq!(envelope.topic, TOPIC_INVENTORY_CONFIRMED);
    assert_eq!(envelope.payload["inboxItemId"], "item-evt1");
    assert_eq!(envelope.payload["planId"], resp.plan_id);
}

#[tokio::test]
async fn confirm_succeeds_even_when_publish_fails() {
    let tmp = tempfile::tempdir().unwrap();
    write_fits(
        tmp.path(),
        "light_001.fits",
        "Light Frame",
        Some("M42"),
        Some("Ha"),
        Some("2025-10-10T22:00:00"),
    );

    let db = test_db().await;
    setup_classified_item(
        &db,
        "item-evt2",
        "classified",
        Some("light"),
        "sig-evt2",
        &["light_001.fits"],
    )
    .await;

    // A bus backed by a pool with no `events` table: `bus.publish` fails
    // durably (BusError::Database). confirm()'s own writes still go
    // through the properly-migrated `db.pool()`, isolating the publish
    // failure from confirm's transactional work.
    let bad_pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
    let bad_bus = EventBus::with_pool(bad_pool);

    let resp = confirm(
        db.pool(),
        &bad_bus,
        ConfirmRequest {
            inbox_item_id: "item-evt2".to_owned(),
            content_signature: "sig-evt2".to_owned(),
            destructive_destination: None,
            root_absolute_path: tmp.path().to_owned(),
            root_id: None,
            chosen_attribution: None,
        },
    )
    .await
    .expect("confirm must succeed even when the audit bus publish fails");

    assert!(!resp.plan_id.is_empty(), "plan must still be created");

    // The transactional work landed despite the publish failure.
    let link = inbox_repo::get_plan_link(db.pool(), "item-evt2").await.unwrap();
    assert!(link.is_some(), "plan link must be created despite publish failure");
}

// ── Attribution wiring (spec 008 Q27, F-Framing-5/10) ────────────────────

#[tokio::test]
async fn confirm_returns_new_project_fallback_candidate_for_a_light_item_with_no_geometry() {
    let tmp = tempfile::tempdir().unwrap();
    write_fits(
        tmp.path(),
        "light_001.fits",
        "Light Frame",
        Some("M42"),
        Some("Ha"),
        Some("2025-10-10T22:00:00"),
    );
    let db = test_db().await;
    setup_classified_item(
        &db,
        "item-attr1",
        "classified",
        Some("light"),
        "sig-attr1",
        &["light_001.fits"],
    )
    .await;

    let resp = confirm(
        db.pool(),
        &make_bus(&db),
        ConfirmRequest {
            inbox_item_id: "item-attr1".to_owned(),
            content_signature: "sig-attr1".to_owned(),
            destructive_destination: None,
            root_absolute_path: tmp.path().to_owned(),
            root_id: None,
            chosen_attribution: None,
        },
    )
    .await
    .unwrap();

    // `write_fits` in this test module does not carry TELESCOP/INSTRUME/
    // FOCALLEN/RA/DEC — the item has no staged geometry, so the pass
    // yields only the trailing new_project fallback (never an error: an
    // ungeometried light item still confirms normally).
    assert_eq!(resp.attribution_candidates.len(), 1);
    assert_eq!(
        resp.attribution_candidates[0].kind,
        contracts_core::framing::IngestionAttributionKind::NewProject
    );
    assert!(resp.attribution_applied.is_none());
}

#[tokio::test]
async fn confirm_rejects_chosen_attribution_for_a_non_light_item() {
    let tmp = tempfile::tempdir().unwrap();
    write_fits(tmp.path(), "dark_001.fits", "Dark Frame", None, None, None);
    let db = test_db().await;
    setup_classified_item(
        &db,
        "item-attr-dark",
        "classified",
        Some("dark"),
        "sig-attr-dark",
        &["dark_001.fits"],
    )
    .await;

    let err = confirm(
        db.pool(),
        &make_bus(&db),
        ConfirmRequest {
            inbox_item_id: "item-attr-dark".to_owned(),
            content_signature: "sig-attr-dark".to_owned(),
            destructive_destination: None,
            root_absolute_path: tmp.path().to_owned(),
            root_id: None,
            chosen_attribution: Some(contracts_core::framing::ChosenAttributionDto {
                kind: contracts_core::framing::ChosenAttributionKind::Unassigned,
                project_id: None,
                framing_id: None,
            }),
        },
    )
    .await
    .unwrap_err();

    assert_eq!(err.code, ErrorCode::AttributionNotLightFrame);
}

/// F-Framing-10 (FR-022): a `chosen_attribution` picking an existing
/// framing is applied and persisted on the plan `confirm` itself created —
/// the apply-path's whole point (the response's `attribution_applied` and
/// the durable `plans.chosen_framing_id` must agree).
#[tokio::test]
async fn confirm_applies_add_to_framing_and_persists_the_pick_on_its_own_plan() {
    let tmp = tempfile::tempdir().unwrap();
    write_fits(
        tmp.path(),
        "light_001.fits",
        "Light Frame",
        Some("M42"),
        Some("Ha"),
        Some("2025-10-10T22:00:00"),
    );
    let db = test_db().await;
    setup_classified_item(
        &db,
        "item-attr2",
        "classified",
        Some("light"),
        "sig-attr2",
        &["light_001.fits"],
    )
    .await;

    persistence_plans::repositories::projects::insert_project(
        db.pool(),
        &persistence_plans::repositories::projects::InsertProject {
            id: "proj-attr2",
            name: "M42 project",
            tool: "PixInsight",
            lifecycle: "ready",
            path: "projects/proj-attr2",
            notes: None,
            canonical_target_id: None,
            is_mosaic: false,
        },
    )
    .await
    .unwrap();
    persistence_targets::repositories::framing::insert_framing(
        db.pool(),
        &persistence_targets::repositories::framing::InsertFraming {
            id: "framing-attr2",
            project_id: "proj-attr2",
            target_id: None,
            optic_train_key: "scope|cam|400",
            pointing_ra_deg: 10.0,
            pointing_dec_deg: 20.0,
            rotation_deg: 0.0,
            tolerance_pointing: 0.1,
            tolerance_rotation_deg: 3.0,
            clustering: "suggested",
        },
    )
    .await
    .unwrap();

    let resp = confirm(
        db.pool(),
        &make_bus(&db),
        ConfirmRequest {
            inbox_item_id: "item-attr2".to_owned(),
            content_signature: "sig-attr2".to_owned(),
            destructive_destination: None,
            root_absolute_path: tmp.path().to_owned(),
            root_id: None,
            chosen_attribution: Some(contracts_core::framing::ChosenAttributionDto {
                kind: contracts_core::framing::ChosenAttributionKind::AddToFraming,
                project_id: None,
                framing_id: Some("framing-attr2".to_owned()),
            }),
        },
    )
    .await
    .unwrap();

    let applied = resp.attribution_applied.expect("chosen_attribution must apply");
    assert_eq!(applied.project_id, "proj-attr2");
    assert_eq!(applied.framing_id.as_deref(), Some("framing-attr2"));
    assert!(!applied.reopened);

    assert_eq!(
        plans_repo::get_chosen_framing_id(db.pool(), &resp.plan_id).await.unwrap().as_deref(),
        Some("framing-attr2"),
        "the apply-path must persist the pick on the plan confirm() itself created"
    );
}

/// Frame-to-framing attribution is a Tier-1 record (Constitution V): it
/// cannot be re-derived from the filesystem. A confirm whose attribution
/// fails must therefore leave no plan ready to apply, or the frames move
/// with the user's decision missing.
#[tokio::test]
async fn failed_attribution_leaves_no_plan_ready_to_apply() {
    let tmp = tempfile::tempdir().unwrap();
    write_fits(
        tmp.path(),
        "light_001.fits",
        "Light Frame",
        Some("M42"),
        Some("Ha"),
        Some("2025-10-10T22:00:00"),
    );
    let db = test_db().await;
    setup_classified_item(
        &db,
        "item-attr-fail",
        "classified",
        Some("light"),
        "sig-attr-fail",
        &["light_001.fits"],
    )
    .await;

    let err = confirm(
        db.pool(),
        &make_bus(&db),
        ConfirmRequest {
            inbox_item_id: "item-attr-fail".to_owned(),
            content_signature: "sig-attr-fail".to_owned(),
            destructive_destination: None,
            root_absolute_path: tmp.path().to_owned(),
            root_id: None,
            chosen_attribution: Some(contracts_core::framing::ChosenAttributionDto {
                kind: contracts_core::framing::ChosenAttributionKind::AddToFraming,
                project_id: None,
                framing_id: Some("framing-does-not-exist".to_owned()),
            }),
        },
    )
    .await
    .expect_err("a failed Tier-1 attribution must fail the confirm");

    assert_eq!(err.code, ErrorCode::FramingNotFound);
    assert_eq!(
        count_plans_in_state(db.pool(), "ready_for_review").await,
        0,
        "a failed attribution must leave no plan ready to apply"
    );
    assert!(inbox_repo::get_plan_link(db.pool(), "item-attr-fail").await.unwrap().is_none());
    let item = inbox_repo::get_inbox_item(db.pool(), "item-attr-fail").await.unwrap();
    assert_ne!(item.state, "plan_open");
}

// ── #1342: equipment resolution on the ingest path ────────────────────

/// Confirm a one-light item whose header names `instrume`, under a
/// `{camera}/light/` destination pattern, and return the destination
/// directory the plan recorded.
async fn confirm_camera_dest_dir(db: &Database, instrume: &str, item: &str) -> String {
    let tmp = tempfile::tempdir().unwrap();
    write_fits_cards(
        tmp.path(),
        "frame_000.fits",
        "Light Frame",
        Some("M42"),
        Some("Ha"),
        Some("2025-10-10T22:00:00"),
        None,
        Some(instrume),
    );
    settings_repo::set_raw(
        db.pool(),
        settings_repo::PATTERNS_BY_TYPE_KEY,
        &serde_json::json!({"light": "{camera}/light/"}),
    )
    .await
    .unwrap();

    let bus = make_bus(db);
    let sig = format!("sig-{item}");
    setup_classified_item(db, item, "classified", Some("light"), &sig, &["frame_000.fits"]).await;

    let resp = confirm(
        db.pool(),
        &bus,
        ConfirmRequest {
            inbox_item_id: item.to_owned(),
            content_signature: sig,
            destructive_destination: None,
            root_absolute_path: tmp.path().to_owned(),
            root_id: None,
            chosen_attribution: None,
        },
    )
    .await
    .unwrap();

    let items = persistence_plans::repositories::plans::list_plan_items(db.pool(), &resp.plan_id)
        .await
        .unwrap();
    dest_dir(items.first().expect("confirm must record a plan item"))
}

/// #1342: a header string claimed by a registered camera's alias resolves
/// to that camera's name, so the destination directory carries the name
/// the user chose rather than whatever the capture program wrote. Case and
/// padding differ here to pin the normalized match.
#[tokio::test]
async fn confirm_resolves_a_registered_camera_alias_to_its_name() {
    let db = test_db().await;
    equipment_repo::create_camera(
        db.pool(),
        &contracts_core::equipment::CreateCamera {
            name: "Main Imaging Rig".to_owned(),
            aliases: vec!["ASI2600MM".to_owned()],
            sensor_type: None,
            passband: None,
            pixel_size_um: None,
            sensor_width_px: None,
            sensor_height_px: None,
        },
    )
    .await
    .unwrap();

    let dir = confirm_camera_dest_dir(&db, " asi2600mm ", "item-cam-hit").await;
    assert_eq!(
        dir, "Main Imaging Rig/light",
        "a registered alias must resolve to the camera's name in the destination path"
    );
}

/// #1342: an unregistered header string keeps its raw spelling AND does
/// not register a camera. Ingest resolves equipment; it never creates it
/// (`find_or_create_camera_by_alias` stays uncalled here) — auto-creating
/// one camera per distinct spelling would defeat the alias model the
/// registry exists to provide.
#[tokio::test]
async fn confirm_leaves_an_unregistered_camera_raw_and_registers_nothing() {
    let db = test_db().await;
    equipment_repo::create_camera(
        db.pool(),
        &contracts_core::equipment::CreateCamera {
            name: "Main Imaging Rig".to_owned(),
            aliases: vec!["ASI2600MM".to_owned()],
            sensor_type: None,
            passband: None,
            pixel_size_um: None,
            sensor_width_px: None,
            sensor_height_px: None,
        },
    )
    .await
    .unwrap();

    let dir = confirm_camera_dest_dir(&db, "ASI6200MM Pro", "item-cam-miss").await;
    assert_eq!(
        dir, "ASI6200MM Pro/light",
        "an unclaimed header string must stay raw rather than resolve to another camera"
    );

    let cameras = equipment_repo::list_cameras(db.pool()).await.unwrap();
    assert_eq!(
        cameras.len(),
        1,
        "confirm must not register a camera for an unclaimed header string"
    );
    assert!(
        !cameras.iter().any(|c| c.auto_detected),
        "confirm must not write auto-detected equipment rows"
    );
}

/// Read the single plan item's frozen provenance for `plan_id`.
async fn read_item_provenance(db: &Database, plan_id: &str) -> Vec<ProvenanceEntry> {
    let raw = sqlx::query_as::<_, (Option<String>,)>(
        "SELECT provenance FROM plan_items WHERE plan_id = ?",
    )
    .bind(plan_id)
    .fetch_one(db.pool())
    .await
    .unwrap();
    let json = raw.0.expect("confirm must write plan_items.provenance");
    serde_json::from_str(&json).unwrap()
}

fn prov(entries: &[ProvenanceEntry], label: &str) -> Option<String> {
    entries.iter().find(|e| e.label == label).map(|e| e.value.clone())
}

async fn confirm_defaults(
    db: &Database,
    bus: &EventBus,
    item_id: &str,
    sig: &str,
    root_absolute_path: &std::path::Path,
) -> ConfirmResponse {
    confirm(
        db.pool(),
        bus,
        ConfirmRequest {
            inbox_item_id: item_id.to_owned(),
            content_signature: sig.to_owned(),
            destructive_destination: None,
            root_absolute_path: root_absolute_path.to_owned(),
            root_id: None,
            chosen_attribution: None,
        },
    )
    .await
    .unwrap()
}

/// Spec 002 FR-005 at the spec 041 Inbox confirm gate: the inferred context
/// behind an approved destination is frozen on the plan item, so a later
/// rescan that reads different headers cannot rewrite the record of what
/// was known at approval time — while still producing a new snapshot of
/// its own.
#[tokio::test]
async fn confirm_provenance_survives_later_metadata_change() {
    let tmp = tempfile::tempdir().unwrap();
    let file_path = tmp.path().join("light_001.fits");
    write_fits(
        tmp.path(),
        "light_001.fits",
        "Light Frame",
        Some("M42"),
        Some("Ha"),
        Some("2025-10-10T22:00:00"),
    );

    let db = test_db().await;
    let bus = make_bus(&db);
    register_source_org_state(&db, "root-1", "light_frames", "unorganized").await;
    setup_classified_item(
        &db,
        "item-prov",
        "classified",
        Some("light"),
        "sig-prov",
        &["light_001.fits"],
    )
    .await;

    let first = confirm_defaults(&db, &bus, "item-prov", "sig-prov", tmp.path()).await;

    let approved = read_item_provenance(&db, &first.plan_id).await;
    assert_eq!(prov(&approved, "target").as_deref(), Some("M42"));
    assert_eq!(prov(&approved, "filter").as_deref(), Some("Ha"));
    assert_eq!(prov(&approved, "date").as_deref(), Some("2025-10-10"));
    assert_eq!(prov(&approved, "frame_type").as_deref(), Some("light"));
    assert_eq!(prov(&approved, "is_master").as_deref(), Some("false"));
    assert!(
        prov(&approved, "destination_pattern").is_some_and(|p| !p.is_empty()),
        "a moved item records the pattern its destination was resolved from"
    );

    // Rescan simulation: the same file now reports different headers.
    // The metadata cache is keyed by (path, mtime, size), so this rewrite
    // also changes the byte length — a same-second rewrite of identical
    // length would be a cache hit and would make the "the live value really
    // did change" leg below vacuous rather than failing loudly.
    write_fits(
        tmp.path(),
        "light_001.fits",
        "Light Frame",
        Some("NGC7000"),
        Some("Oiii"),
        Some("2025-12-31T21:00:00"),
    );
    std::fs::OpenOptions::new()
        .append(true)
        .open(&file_path)
        .unwrap()
        .write_all(&[b' '; 2880])
        .unwrap();
    assert_eq!(
        cached_extract(&file_path).unwrap().object.as_deref(),
        Some("NGC7000"),
        "precondition: the live metadata must actually have changed"
    );

    let after_rescan = read_item_provenance(&db, &first.plan_id).await;
    assert_eq!(
        prov(&after_rescan, "target").as_deref(),
        Some("M42"),
        "the approved snapshot must still report what was known at approval time"
    );
    assert_eq!(prov(&after_rescan, "filter").as_deref(), Some("Ha"));
    assert_eq!(prov(&after_rescan, "date").as_deref(), Some("2025-10-10"));

    // FR-005 also requires later rescans to produce their own snapshots.
    // A second root: `inbox_items` is unique on (root_id, relative_path,
    // group_key), so the rescanned item cannot reuse root-1.
    // `registered_sources` is unique on (kind, path), so root-2 needs its
    // own path rather than `register_source_org_state`'s fixed one.
    sqlx::query(
        "INSERT INTO registered_sources
            (id, kind, path, kind_subtype, scan_depth, created_at, created_via, organization_state)
         VALUES ('root-2', 'light_frames', '/tmp/src-2', NULL, 'recursive',
                 '2026-01-01T00:00:00Z', 'first_run', 'unorganized')",
    )
    .execute(db.pool())
    .await
    .unwrap();
    setup_classified_item_rooted(
        &db,
        "item-prov-2",
        "root-2",
        Some("light"),
        "sig-prov-2",
        &["light_001.fits"],
    )
    .await;
    let second = confirm_defaults(&db, &bus, "item-prov-2", "sig-prov-2", tmp.path()).await;
    let rescanned = read_item_provenance(&db, &second.plan_id).await;
    assert_eq!(prov(&rescanned, "target").as_deref(), Some("NGC7000"));
    assert_eq!(prov(&rescanned, "filter").as_deref(), Some("Oiii"));
}

// ── bd astro-plan-br8hr: a scan between the stale-master check and the plan ──

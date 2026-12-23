// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

// ── spec 041 US4: per-source organization-state (move vs catalogue) ──────

#[tokio::test]
async fn organized_source_emits_catalogue_actions() {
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
    register_source_org_state(&db, "root-1", "light_frames", "organized").await;
    setup_classified_item(
        &db,
        "item-org",
        "classified",
        Some("light"),
        "sig-org",
        &["light_001.fits"],
    )
    .await;

    let resp = confirm(
        db.pool(),
        &bus,
        ConfirmRequest {
            inbox_item_id: "item-org".to_owned(),
            content_signature: "sig-org".to_owned(),
            destructive_destination: None,
            root_absolute_path: tmp.path().to_owned(),
            root_id: None,
            chosen_attribution: None,
        },
    )
    .await
    .unwrap();

    assert_eq!(resp.catalogue_count, 1, "organized source → catalogue");
    assert_eq!(resp.move_count, 0);
    assert!(matches!(resp.organization_state, OrganizationState::Organized));

    // Catalogue plan item: action == 'catalogue', from == to (no move).
    let rows = sqlx::query_as::<_, (String, String, String)>(
        "SELECT action, from_relative_path, to_relative_path FROM plan_items WHERE plan_id = ?",
    )
    .bind(&resp.plan_id)
    .fetch_all(db.pool())
    .await
    .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].0, "catalogue");
    assert_eq!(rows[0].1, rows[0].2, "catalogue dest == source (in place)");
    assert_eq!(rows[0].1, "light_001.fits");
}

#[tokio::test]
async fn unorganized_source_emits_move_actions() {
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
    // Non-inbox unorganized source → in-place move under its own root (no
    // destination-root selection). Inbox-source routing is covered by the
    // dedicated US8 tests below.
    register_source_org_state(&db, "root-1", "light_frames", "unorganized").await;
    setup_classified_item(
        &db,
        "item-unorg",
        "classified",
        Some("light"),
        "sig-unorg",
        &["light_001.fits"],
    )
    .await;

    let resp = confirm(
        db.pool(),
        &bus,
        ConfirmRequest {
            inbox_item_id: "item-unorg".to_owned(),
            content_signature: "sig-unorg".to_owned(),
            destructive_destination: None,
            root_absolute_path: tmp.path().to_owned(),
            root_id: None,
            chosen_attribution: None,
        },
    )
    .await
    .unwrap();

    assert_eq!(resp.move_count, 1, "unorganized source → move");
    assert_eq!(resp.catalogue_count, 0);
    assert!(matches!(resp.organization_state, OrganizationState::Unorganized));

    let rows = sqlx::query_as::<_, (String, String, String)>(
        "SELECT action, from_relative_path, to_relative_path FROM plan_items WHERE plan_id = ?",
    )
    .bind(&resp.plan_id)
    .fetch_all(db.pool())
    .await
    .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].0, "move");
    assert_ne!(rows[0].1, rows[0].2, "move dest != source (pattern-resolved)");
}

/// Absent source row → default Unorganized (conservative: never catalogue
/// in place by accident). Mixed provenance composes because the per-file
/// branch keys on the resolved org-state; an inbox item shares one root so
/// the result is uniform per confirm today.
#[tokio::test]
async fn absent_source_defaults_to_move() {
    let tmp = tempfile::tempdir().unwrap();
    write_fits(
        tmp.path(),
        "frame_000.fits",
        "Light Frame",
        Some("M42"),
        Some("Ha"),
        Some("2025-10-10T22:00:00"),
    );

    let db = test_db().await;

    let bus = make_bus(&db);
    // No registered_sources row inserted for root-1.
    setup_classified_item(
        &db,
        "item-absent",
        "classified",
        Some("light"),
        "sig-absent",
        &["frame_000.fits"],
    )
    .await;

    let resp = confirm(
        db.pool(),
        &bus,
        ConfirmRequest {
            inbox_item_id: "item-absent".to_owned(),
            content_signature: "sig-absent".to_owned(),
            destructive_destination: None,
            root_absolute_path: tmp.path().to_owned(),
            root_id: None,
            chosen_attribution: None,
        },
    )
    .await
    .unwrap();

    assert_eq!(resp.move_count, 1);
    assert_eq!(resp.catalogue_count, 0);
    assert!(matches!(resp.organization_state, OrganizationState::Unorganized));
}

// ── spec 041 US8/US9: destination-root resolution + missing-attribute gate ──

/// Register a source with an explicit id/kind/path/organization_state.
async fn register_source_full(
    db: &Database,
    root_id: &str,
    kind: &str,
    path: &str,
    org_state: &str,
) {
    sqlx::query(
        "INSERT INTO registered_sources
            (id, kind, path, kind_subtype, scan_depth, created_at, created_via, organization_state)
         VALUES (?, ?, ?, NULL, 'recursive', '2026-01-01T00:00:00Z', 'first_run', ?)",
    )
    .bind(root_id)
    .bind(kind)
    .bind(path)
    .bind(org_state)
    .execute(db.pool())
    .await
    .unwrap();
}

/// US8/FR-027: a non-inbox source defaults to an in-place move under its own
/// root — no destination-root selection, `to_root_id == from_root_id`.
#[tokio::test]
async fn non_inbox_source_moves_in_place() {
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
    register_source_full(&db, "root-1", "light_frames", "/lib/lights", "unorganized").await;
    setup_classified_item(
        &db,
        "item-np",
        "classified",
        Some("light"),
        "sig-np",
        &["light_001.fits"],
    )
    .await;

    let resp = confirm(
        db.pool(),
        &bus,
        ConfirmRequest {
            inbox_item_id: "item-np".to_owned(),
            content_signature: "sig-np".to_owned(),
            destructive_destination: None,
            root_absolute_path: tmp.path().to_owned(),
            root_id: None,
            chosen_attribution: None,
        },
    )
    .await
    .unwrap();

    assert_eq!(resp.move_count, 1);
    let (to_root,): (String,) =
        sqlx::query_as("SELECT to_root_id FROM plan_items WHERE plan_id = ?")
            .bind(&resp.plan_id)
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(to_root, "root-1", "non-inbox source stays under its own root");
}

/// US8/FR-028: an inbox source with exactly one matching destination root
/// auto-selects it (no caller `root_id` needed); the plan lands under that
/// root and the absolute preview uses the root's path.
#[tokio::test]
async fn inbox_single_candidate_auto_selects() {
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
    register_source_full(&db, "root-inbox", "inbox", "/inbox", "unorganized").await;
    register_source_full(&db, "root-lights", "light_frames", "/lib/lights", "unorganized").await;
    // The item lives on the inbox root.
    setup_classified_item_rooted(
        &db,
        "item-1cand",
        "root-inbox",
        Some("light"),
        "sig-1c",
        &["light_001.fits"],
    )
    .await;

    let resp = confirm(
        db.pool(),
        &bus,
        ConfirmRequest {
            inbox_item_id: "item-1cand".to_owned(),
            content_signature: "sig-1c".to_owned(),
            destructive_destination: None,
            root_absolute_path: tmp.path().to_owned(),
            root_id: None,
            chosen_attribution: None,
        },
    )
    .await
    .unwrap();

    assert_eq!(resp.move_count, 1);
    assert_eq!(resp.destinations.len(), 1);
    let d = &resp.destinations[0];
    assert_eq!(d.to_root_id, "root-lights");
    assert!(
        d.to_absolute_path.starts_with("/lib/lights/"),
        "absolute preview uses the chosen root's path, got {}",
        d.to_absolute_path
    );
}

/// US8/FR-029/FR-030: an inbox source with >1 matching destination root
/// requires the caller's `root_id`. Absent → `inbox.destination_root_required`
/// listing the candidates; supplied & valid → succeeds under that root;
/// supplied & invalid → `inbox.invalid_destination_root`.
#[tokio::test]
async fn inbox_multi_candidate_requires_selection() {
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
    register_source_full(&db, "root-inbox", "inbox", "/inbox", "unorganized").await;
    register_source_full(&db, "root-lib-a", "light_frames", "/a", "unorganized").await;
    register_source_full(&db, "root-lib-b", "light_frames", "/b", "unorganized").await;
    setup_classified_item_rooted(
        &db,
        "item-2cand",
        "root-inbox",
        Some("light"),
        "sig-2c",
        &["light_001.fits"],
    )
    .await;

    let mk = |root_id: Option<String>| ConfirmRequest {
        inbox_item_id: "item-2cand".to_owned(),
        content_signature: "sig-2c".to_owned(),
        destructive_destination: None,
        root_absolute_path: tmp.path().to_owned(),
        root_id,
        chosen_attribution: None,
    };

    // Absent selection → blocking error listing both candidates.
    let err = confirm(db.pool(), &bus, mk(None)).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::InboxDestinationRootRequired);
    let candidates = err.details.0.get("candidates").and_then(|c| c.as_array()).unwrap();
    assert_eq!(candidates.len(), 2, "both library roots offered as candidates");

    // Invalid selection (an id that is not a candidate) → rejected.
    let err = confirm(db.pool(), &bus, mk(Some("root-inbox".to_owned()))).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::InboxInvalidDestinationRoot);

    // Valid selection → plan lands under the chosen root.
    let resp = confirm(db.pool(), &bus, mk(Some("root-lib-b".to_owned()))).await.unwrap();
    assert_eq!(resp.destinations.len(), 1);
    assert_eq!(resp.destinations[0].to_root_id, "root-lib-b");
}

/// US8/FR-027: an inbox source whose frame-type category has no registered
/// library root → `inbox.no_destination_root`.
#[tokio::test]
async fn inbox_no_candidate_blocks() {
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
    register_source_full(&db, "root-inbox", "inbox", "/inbox", "unorganized").await;
    // Only a calibration root exists; a light has no light_frames destination.
    register_source_full(&db, "root-cal", "calibration", "/cal", "unorganized").await;
    setup_classified_item_rooted(
        &db,
        "item-0cand",
        "root-inbox",
        Some("light"),
        "sig-0c",
        &["light_001.fits"],
    )
    .await;

    let err = confirm(
        db.pool(),
        &bus,
        ConfirmRequest {
            inbox_item_id: "item-0cand".to_owned(),
            content_signature: "sig-0c".to_owned(),
            destructive_destination: None,
            root_absolute_path: tmp.path().to_owned(),
            root_id: None,
            chosen_attribution: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::InboxNoDestinationRoot);
}

/// FR-026a: a raw dark lands under `darks/{exposure}/` with NO target/date
/// segment.
///
/// Spec 041 FR-050/T071: previously this and the master-flat case below
/// were exercised in one multi-type "split" confirm over a single mixed
/// item; that path is retired, so each frame type is now its own
/// single-type "classified" item confirmed independently — matching what
/// T066 materialization actually produces upstream of confirm.
#[tokio::test]
async fn calibration_dark_destination_omits_target() {
    let tmp = tempfile::tempdir().unwrap();
    write_fits_exp(tmp.path(), "dark.fits", "Dark Frame", None, None, None, 300.0);

    let db = test_db().await;

    let bus = make_bus(&db);
    register_source_full(&db, "root-1", "calibration", "/cal", "unorganized").await;
    setup_classified_item(
        &db,
        "item-cal-dark",
        "classified",
        Some("dark"),
        "sig-cal-dark",
        &["dark.fits"],
    )
    .await;

    let resp = confirm(
        db.pool(),
        &bus,
        ConfirmRequest {
            inbox_item_id: "item-cal-dark".to_owned(),
            content_signature: "sig-cal-dark".to_owned(),
            destructive_destination: None,
            root_absolute_path: tmp.path().to_owned(),
            root_id: None,
            chosen_attribution: None,
        },
    )
    .await
    .unwrap();

    let dests: std::collections::HashMap<String, String> = resp
        .destinations
        .iter()
        .map(|d| (d.from_path.clone(), d.to_relative_path.clone()))
        .collect();
    assert_eq!(dests["dark.fits"], "darks/300/dark.fits");
}

/// FR-026a: a calibration master lands under its `masters/...` pattern with
/// NO target/date segment. See `calibration_dark_destination_omits_target`
/// for why this is now its own single-type confirm.
#[tokio::test]
async fn calibration_master_destination_omits_target() {
    let tmp = tempfile::tempdir().unwrap();
    write_fits_exp(tmp.path(), "master_flat.fits", "Flat Frame", None, Some("Ha"), None, 5.0);

    let db = test_db().await;

    let bus = make_bus(&db);
    register_source_full(&db, "root-2", "calibration", "/cal", "unorganized").await;
    inbox_repo::insert_inbox_item(
        db.pool(),
        &InsertInboxItem {
            id: "item-cal-master",
            root_id: "root-2",
            relative_path: "",
            file_count: 1,
            content_signature: Some("sig-cal-master"),
            lane: "fits",
        },
    )
    .await
    .unwrap();
    inbox_repo::upsert_classification(
        db.pool(),
        &UpsertClassification {
            inbox_item_id: "item-cal-master",
            result: "classified",
            frame_type: Some("flat"),
            content_signature: "sig-cal-master",
            unclassified_file_count: 0,
        },
    )
    .await
    .unwrap();
    inbox_repo::insert_evidence(
        db.pool(),
        &InsertEvidence {
            id: "ev-cal-master-flat",
            inbox_item_id: "item-cal-master",
            relative_file_path: "master_flat.fits",
            frame_type: Some("flat"),
            evidence_source: "imagetyp_header",
            raw_value: None,
            unclassified: false,
            manual_override: None,
            is_master: true,
            master_detector: None,
        },
    )
    .await
    .unwrap();

    let resp = confirm(
        db.pool(),
        &bus,
        ConfirmRequest {
            inbox_item_id: "item-cal-master".to_owned(),
            content_signature: "sig-cal-master".to_owned(),
            destructive_destination: None,
            root_absolute_path: tmp.path().to_owned(),
            root_id: None,
            chosen_attribution: None,
        },
    )
    .await
    .unwrap();

    let dests: std::collections::HashMap<String, String> = resp
        .destinations
        .iter()
        .map(|d| (d.from_path.clone(), d.to_relative_path.clone()))
        .collect();
    assert_eq!(dests["master_flat.fits"], "masters/flats/Ha/master_flat.fits");
}

/// US9/FR-032/FR-033: a light missing its date blocks plan generation with
/// `inbox.missing_path_attributes`, reporting the missing attribute.
#[tokio::test]
async fn missing_path_attribute_blocks_with_report() {
    let tmp = tempfile::tempdir().unwrap();
    // Light with target + filter but NO DATE-OBS → date is path-load-bearing.
    write_fits(tmp.path(), "light_001.fits", "Light Frame", Some("M42"), Some("Ha"), None);

    let db = test_db().await;

    let bus = make_bus(&db);
    register_source_full(&db, "root-1", "light_frames", "/lib", "unorganized").await;
    setup_classified_item(
        &db,
        "item-gate",
        "classified",
        Some("light"),
        "sig-gate",
        &["light_001.fits"],
    )
    .await;

    let err = confirm(
        db.pool(),
        &bus,
        ConfirmRequest {
            inbox_item_id: "item-gate".to_owned(),
            content_signature: "sig-gate".to_owned(),
            destructive_destination: None,
            root_absolute_path: tmp.path().to_owned(),
            root_id: None,
            chosen_attribution: None,
        },
    )
    .await
    .unwrap_err();

    assert_eq!(err.code, ErrorCode::InboxMissingPathAttributes);
    let files = err.details.0.get("files").and_then(|f| f.as_array()).unwrap();
    let attrs = files[0].get("missingPathAttributes").and_then(|a| a.as_array()).unwrap();
    assert!(
        attrs.iter().any(|a| a.as_str() == Some("date")),
        "missing 'date' must be reported, got {attrs:?}"
    );
}

// ── T070 tests — needs-review sentinel gate at confirm ───────────────────

/// T070/FR-049/SC-015: confirm of an item whose group_key is the sentinel
/// flagged `needs_review` must be rejected with InboxMissingPathAttributes.
#[tokio::test]
async fn t070_confirm_of_needs_review_item_is_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    // Write a light without mandatory attrs — doesn't matter here since
    // the gate fires on group_key before reaching file resolution.
    write_fits(tmp.path(), "light_001.fits", "Light Frame", Some("M42"), Some("Ha"), None);

    let db = test_db().await;

    let bus = make_bus(&db);
    register_source_full(&db, "root-1", "light_frames", "/lib", "unorganized").await;

    // Insert the inbox item flagged needs_review directly. The gate reads
    // `item.needs_review` (spec 058 FR-028), so we bypass
    // setup_classified_item and set the column explicitly via raw SQL.
    let item_id = "item-t070-sentinel";
    let sig = "sig-t070-sentinel";
    inbox_repo::insert_inbox_item(
        db.pool(),
        &InsertInboxItem {
            id: item_id,
            root_id: "root-1",
            relative_path: "",
            file_count: 1,
            content_signature: Some(sig),
            lane: "fits",
        },
    )
    .await
    .unwrap();
    sqlx::query("UPDATE inbox_items SET needs_review = 1 WHERE id = ?")
        .bind(item_id)
        .execute(db.pool())
        .await
        .unwrap();
    // Add a classification so the item doesn't fail on "no classification".
    inbox_repo::upsert_classification(
        db.pool(),
        &UpsertClassification {
            inbox_item_id: item_id,
            result: "classified",
            frame_type: None,
            content_signature: sig,
            unclassified_file_count: 1,
        },
    )
    .await
    .unwrap();

    let err = confirm(
        db.pool(),
        &bus,
        ConfirmRequest {
            inbox_item_id: item_id.to_owned(),
            content_signature: sig.to_owned(),
            destructive_destination: None,
            root_absolute_path: tmp.path().to_owned(),
            root_id: None,
            chosen_attribution: None,
        },
    )
    .await
    .unwrap_err();

    assert_eq!(
        err.code,
        ErrorCode::InboxMissingPathAttributes,
        "needs-review item must be rejected with InboxMissingPathAttributes"
    );
    assert!(
        err.message.contains("needs-review"),
        "error message must mention needs-review, got: {}",
        err.message
    );
}

/// T070: a fully-resolved item (with all mandatory attributes satisfied via
/// the active pattern) confirms successfully and produces a plan.
#[tokio::test]
async fn t070_fully_resolved_item_confirms_successfully() {
    let tmp = tempfile::tempdir().unwrap();
    // Light with object + filter + date (no EXPTIME needed for the gate here;
    // the pattern gate fires on date/target in the existing test).
    write_fits(
        tmp.path(),
        "light_001.fits",
        "Light Frame",
        Some("M42"),
        Some("Ha"),
        Some("2024-11-01"),
    );

    let db = test_db().await;

    let bus = make_bus(&db);
    register_source_full(&db, "root-1", "light_frames", "/lib", "unorganized").await;
    setup_classified_item(
        &db,
        "item-t070-ok",
        "classified",
        Some("light"),
        "sig-t070-ok",
        &["light_001.fits"],
    )
    .await;

    // A fully-resolved item (needs_review defaults to 0 in the helper) must
    // pass the needs-review gate.
    // Same registered-source / classified-item shape as
    // `non_inbox_source_moves_in_place`, which deterministically succeeds —
    // a fully-resolved item must confirm cleanly, not merely "not fail on
    // the sentinel gate".
    let resp = confirm(
        db.pool(),
        &bus,
        ConfirmRequest {
            inbox_item_id: "item-t070-ok".to_owned(),
            content_signature: "sig-t070-ok".to_owned(),
            destructive_destination: None,
            root_absolute_path: tmp.path().to_owned(),
            root_id: None,
            chosen_attribution: None,
        },
    )
    .await
    .expect("fully-resolved item must confirm successfully and produce a plan");

    assert!(!resp.plan_id.is_empty(), "confirm must produce a plan id");
    assert_eq!(resp.items_total, 1, "one classified file must produce one plan item");
    assert_eq!(resp.move_count, 1, "unorganized source must produce a move item");
    assert_eq!(resp.catalogue_count, 0, "unorganized source must not catalogue in place");
}

// ── inventory.confirmed publish (review fix: swallow-on-failure) ─────────

// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

#[tokio::test]
async fn confirm_single_type_creates_plan() {
    let tmp = tempfile::tempdir().unwrap();
    write_fits(
        tmp.path(),
        "light_001.fits",
        "Light Frame",
        Some("M42"),
        Some("Ha"),
        Some("2025-10-10T22:00:00"),
    );
    write_fits(
        tmp.path(),
        "light_002.fits",
        "Light Frame",
        Some("M42"),
        Some("Ha"),
        Some("2025-10-10T22:05:00"),
    );
    write_fits(
        tmp.path(),
        "light_003.fits",
        "Light Frame",
        Some("M42"),
        Some("Ha"),
        Some("2025-10-10T22:10:00"),
    );

    let db = test_db().await;

    let bus = make_bus(&db);
    setup_classified_item(
        &db,
        "item-c1",
        "classified",
        Some("light"),
        "sig-abc",
        &["light_001.fits", "light_002.fits", "light_003.fits"],
    )
    .await;

    let resp = confirm(
        db.pool(),
        &bus,
        ConfirmRequest {
            inbox_item_id: "item-c1".to_owned(),
            content_signature: "sig-abc".to_owned(),
            destructive_destination: None,
            root_absolute_path: tmp.path().to_owned(),
            root_id: None,
            chosen_attribution: None,
        },
    )
    .await
    .unwrap();

    assert_eq!(resp.plan_state, "ready_for_review");
    assert_eq!(resp.items_total, 3);
}

/// Confirm one inbox item holding two light frames, one per session folder,
/// under identical pattern tokens. Returns the confirm error and asserts
/// that no plan was left ready to apply.
async fn confirm_two_session_frames(item_id: &str, names: (&str, &str)) -> ContractError {
    let tmp = tempfile::tempdir().unwrap();
    for (session, name) in [("session-a", names.0), ("session-b", names.1)] {
        let dir = tmp.path().join(session);
        std::fs::create_dir_all(&dir).unwrap();
        write_fits(&dir, name, "Light Frame", Some("M42"), Some("Ha"), Some("2026-01-12T22:00:00"));
    }

    let db = test_db().await;
    let files = [format!("session-a/{}", names.0), format!("session-b/{}", names.1)];
    setup_classified_item(
        &db,
        item_id,
        "classified",
        Some("light"),
        "sig-collide",
        &[files[0].as_str(), files[1].as_str()],
    )
    .await;

    let err = confirm(
        db.pool(),
        &make_bus(&db),
        ConfirmRequest {
            inbox_item_id: item_id.to_owned(),
            content_signature: "sig-collide".to_owned(),
            destructive_destination: None,
            root_absolute_path: tmp.path().to_owned(),
            root_id: None,
            chosen_attribution: None,
        },
    )
    .await
    .expect_err("two files on one destination must not produce a plan");

    assert_eq!(
        count_plans_in_state(db.pool(), "ready_for_review").await,
        0,
        "the collision must not reach apply through a reviewable plan"
    );
    assert!(inbox_repo::get_plan_link(db.pool(), item_id).await.unwrap().is_none());
    err
}

/// Two frames captured in different session folders share a basename and
/// carry identical pattern tokens, so the rendered destination is the same
/// path for both. Applying that plan fails partway: `move_op` refuses the
/// second item with `conflict.destination_exists`, leaving the item's frames
/// half-moved. Constitution II puts that decision in the reviewable plan, so
/// confirm must refuse to build one.
#[tokio::test]
async fn confirm_refuses_two_files_that_resolve_onto_one_destination() {
    let err =
        confirm_two_session_frames("item-collide", ("light_001.fits", "light_001.fits")).await;
    assert_eq!(err.code, ErrorCode::InboxDestinationCollision);
}

/// The byte comparison this replaces treats each pair below as two paths.
/// APFS resolves both pairs to one file, NTFS the first. Only the case pair
/// is reachable end to end: the filesystem normalizes the Unicode pair
/// before `file_name()` sees it.
#[test]
fn destination_key_folds_case_and_normalizes_unicode() {
    assert_ne!("m42/Light_001.fits", "m42/light_001.fits");
    assert_eq!(destination_key("m42/Light_001.fits"), destination_key("m42/light_001.fits"));
    assert_ne!("m42/cafe\u{301}.fits", "m42/caf\u{e9}.fits");
    assert_eq!(destination_key("m42/cafe\u{301}.fits"), destination_key("m42/caf\u{e9}.fits"));
}

/// APFS and NTFS resolve two destinations differing only in case to one
/// file, so the gate compares case-folded keys rather than bytes.
#[tokio::test]
async fn confirm_refuses_two_files_whose_destinations_differ_only_in_case() {
    let err =
        confirm_two_session_frames("item-collide-case", ("light_001.fits", "LIGHT_001.fits")).await;
    assert_eq!(err.code, ErrorCode::InboxDestinationCollision);
}

/// Build one classified sibling sub-item under `sg_id`.
///
/// Deliberately not [`setup_classified_item`]: that writes a legacy row via
/// `insert_inbox_item` with no `source_group_id` and an empty `group_key`,
/// so two of them are not siblings in the sense SC-006 is about. Sibling
/// identity is `(root_id, relative_path, group_key)` — same folder, same
/// group, different classification identity.
async fn setup_sibling_sub_item(
    db: &Database,
    item_id: &str,
    sg_id: &str,
    group_key: &str,
    frame_type: &str,
    sig: &str,
    file_names: &[&str],
) {
    inbox_repo::upsert_inbox_sub_item(
        db.pool(),
        &UpsertInboxSubItem {
            id: item_id,
            root_id: "root-1",
            relative_path: "",
            source_group_id: sg_id,
            group_key,
            group_label: group_key,
            frame_type: Some(frame_type),
            content_signature: sig,
            file_count: i64::try_from(file_names.len()).unwrap_or(i64::MAX),
            lane: "fits",
            needs_review: false,
        },
    )
    .await
    .unwrap();

    inbox_repo::upsert_classification(
        db.pool(),
        &UpsertClassification {
            inbox_item_id: item_id,
            result: "classified",
            frame_type: Some(frame_type),
            content_signature: sig,
            unclassified_file_count: 0,
        },
    )
    .await
    .unwrap();

    for (i, fname) in file_names.iter().enumerate() {
        inbox_repo::insert_evidence(
            db.pool(),
            &InsertEvidence {
                id: &format!("ev-{item_id}-{i}"),
                inbox_item_id: item_id,
                relative_file_path: fname,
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
}

/// Spec 058 T026 / FR-010 / SC-006: `inbox.confirm` operates on exactly one
/// `inbox_item_id` and alters no sibling.
///
/// Contracts say this needs no code change — the point of the test is that
/// dropping the parent row (FR-001) makes the N siblings of a split folder
/// the *only* rows, so sibling isolation stops being incidental and becomes
/// the whole correctness story. Asserted in both directions: the confirmed
/// item must move to `plan_open` and gain a plan link, the sibling must be
/// byte-identical to its pre-confirm snapshot and have no link.
#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn confirm_alters_exactly_one_item_and_leaves_its_sibling_untouched_sc006() {
    let tmp = tempfile::tempdir().unwrap();
    for (i, name) in ["light_001.fits", "light_002.fits"].iter().enumerate() {
        write_fits(
            tmp.path(),
            name,
            "Light Frame",
            Some("M42"),
            Some("Ha"),
            Some(&format!("2025-10-10T22:0{i}:00")),
        );
    }
    for (i, name) in ["flat_001.fits", "flat_002.fits"].iter().enumerate() {
        write_fits_exp(
            tmp.path(),
            name,
            "Flat Field",
            None,
            Some("Ha"),
            Some(&format!("2025-10-10T18:0{i}:00")),
            3.0,
        );
    }

    let db = test_db().await;
    let bus = make_bus(&db);

    inbox_repo::upsert_inbox_source_group(
        db.pool(),
        &UpsertSourceGroup {
            id: "sg-sc006",
            root_id: "root-1",
            relative_path: "",
            content_signature: Some("sig-folder"),
            format: Some("fits"),
            lane: Some("move"),
            file_count: 4,
        },
    )
    .await
    .unwrap();

    setup_sibling_sub_item(
        &db,
        "item-lights",
        "sg-sc006",
        "type=light",
        "light",
        "sig-lights",
        &["light_001.fits", "light_002.fits"],
    )
    .await;
    setup_sibling_sub_item(
        &db,
        "item-flats",
        "sg-sc006",
        "type=flat",
        "flat",
        "sig-flats",
        &["flat_001.fits", "flat_002.fits"],
    )
    .await;

    let sibling_before = inbox_repo::get_inbox_item(db.pool(), "item-flats").await.unwrap();

    confirm(
        db.pool(),
        &bus,
        ConfirmRequest {
            inbox_item_id: "item-lights".to_owned(),
            content_signature: "sig-lights".to_owned(),
            destructive_destination: None,
            root_absolute_path: tmp.path().to_owned(),
            root_id: None,
            chosen_attribution: None,
        },
    )
    .await
    .unwrap();

    // Positive direction — without this the assertions below pass on a
    // confirm that did nothing at all.
    let confirmed = inbox_repo::get_inbox_item(db.pool(), "item-lights").await.unwrap();
    assert_eq!(
        confirmed.state, "plan_open",
        "the confirmed item must have moved to `plan_open` — otherwise this test proves nothing"
    );
    assert!(
        inbox_repo::get_plan_link(db.pool(), "item-lights").await.unwrap().is_some(),
        "the confirmed item must own the new plan link"
    );

    let sibling_after = inbox_repo::get_inbox_item(db.pool(), "item-flats").await.unwrap();
    assert_eq!(
        (
            sibling_after.state.as_str(),
            sibling_after.frame_type.as_deref(),
            sibling_after.needs_review,
            sibling_after.content_signature.as_deref(),
            sibling_after.group_key.as_str(),
            sibling_after.file_count,
        ),
        (
            sibling_before.state.as_str(),
            sibling_before.frame_type.as_deref(),
            sibling_before.needs_review,
            sibling_before.content_signature.as_deref(),
            sibling_before.group_key.as_str(),
            sibling_before.file_count,
        ),
        "SC-006: confirming one item must not alter its sibling"
    );
    assert!(
        inbox_repo::get_plan_link(db.pool(), "item-flats").await.unwrap().is_none(),
        "SC-006: the sibling must not be bound to the confirmed item's plan"
    );

    let sibling_classification =
        inbox_repo::get_classification(db.pool(), "item-flats").await.unwrap().unwrap();
    assert_eq!(
        (sibling_classification.result.as_str(), sibling_classification.frame_type.as_deref()),
        ("classified", Some("flat")),
        "SC-006: the sibling's own classification must survive the confirm untouched"
    );
}

/// US7 / T042-T043: the chosen destructive destination must be persisted on
/// the plan (the durable audit record), default to `archive` when unset, and
/// coerce any non-recoverable value to `archive` so confirm can never schedule
/// a permanent delete without a recoverable step.
#[tokio::test]
async fn confirm_persists_destructive_destination() {
    let tmp = tempfile::tempdir().unwrap();
    write_fits(
        tmp.path(),
        "light_001.fits",
        "Light Frame",
        Some("M42"),
        Some("Ha"),
        Some("2025-10-10T22:00:00"),
    );

    // (input destructive_destination, expected persisted value).
    // Canonical vocabulary is `archive | trash` (spec 033, migration 0040).
    let cases = [
        (None, "archive"),
        (Some("archive"), "archive"),
        (Some("trash"), "trash"),
        // Legacy `os_trash` is no longer canonical → coerced to safe archive.
        (Some("os_trash"), "archive"),
        // Anything outside the recoverable set must fall back to archive —
        // never a permanent delete.
        (Some("delete"), "archive"),
        (Some(""), "archive"),
    ];

    for (dest, expected) in &cases {
        // Fresh DB per case: setup_classified_item hardcodes the
        // (root_id, relative_path) key, so it supports one item per DB.
        let db = test_db().await;
        let bus = make_bus(&db);
        setup_classified_item(
            &db,
            "item-dd",
            "classified",
            Some("light"),
            "sig-dd",
            &["light_001.fits"],
        )
        .await;

        let resp = confirm(
            db.pool(),
            &bus,
            ConfirmRequest {
                inbox_item_id: "item-dd".to_owned(),
                content_signature: "sig-dd".to_owned(),
                destructive_destination: dest.map(str::to_owned),
                root_absolute_path: tmp.path().to_owned(),
                root_id: None,
                chosen_attribution: None,
            },
        )
        .await
        .unwrap();

        let (persisted,): (String,) =
            sqlx::query_as("SELECT destructive_destination FROM plans WHERE id = ?")
                .bind(&resp.plan_id)
                .fetch_one(db.pool())
                .await
                .unwrap();

        assert_eq!(
            &persisted, expected,
            "input {dest:?} must persist as {expected}, never a permanent delete"
        );
    }
}

/// Spec 041 FR-050/T071: the "split" action is removed and a genuinely
/// mixed folder (classification.result == "unclassified" because it still
/// has 2+ distinct frame types) is no longer confirmable at all — not via
/// "split" (gone) and not via "confirm" (requires "classified"). It must
/// be re-split into single-type sub-items (T066 materialization) before
/// any of its pieces can be confirmed.
#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn confirm_of_mixed_result_is_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    write_fits(
        tmp.path(),
        "light_001.fits",
        "Light Frame",
        Some("NGC7000"),
        Some("Ha"),
        Some("2025-10-10T22:00:00"),
    );
    write_fits(
        tmp.path(),
        "light_002.fits",
        "Light Frame",
        Some("NGC7000"),
        Some("Ha"),
        Some("2025-10-10T22:05:00"),
    );
    write_fits_exp(
        tmp.path(),
        "dark_001.fits",
        "Dark Frame",
        None,
        None,
        Some("2025-10-10T20:00:00"),
        300.0,
    );
    write_fits_exp(
        tmp.path(),
        "dark_002.fits",
        "Dark Frame",
        None,
        None,
        Some("2025-10-10T20:05:00"),
        300.0,
    );

    let db = test_db().await;

    let bus = make_bus(&db);
    let item_id = "item-mixed-split";
    let sig = "sig-mixed";

    inbox_repo::insert_inbox_item(
        db.pool(),
        &InsertInboxItem {
            id: item_id,
            root_id: "root-1",
            relative_path: "",
            file_count: 4,
            content_signature: Some(sig),
            lane: "fits",
        },
    )
    .await
    .unwrap();

    inbox_repo::upsert_classification(
        db.pool(),
        &UpsertClassification {
            inbox_item_id: item_id,
            result: "unclassified",
            frame_type: None,
            content_signature: sig,
            unclassified_file_count: 0,
        },
    )
    .await
    .unwrap();

    for (ft, fname) in [
        ("light", "light_001.fits"),
        ("light", "light_002.fits"),
        ("dark", "dark_001.fits"),
        ("dark", "dark_002.fits"),
    ] {
        let ev_id = format!("ev-m-{fname}");
        inbox_repo::insert_evidence(
            db.pool(),
            &InsertEvidence {
                id: &ev_id,
                inbox_item_id: item_id,
                relative_file_path: fname,
                frame_type: Some(ft),
                evidence_source: "imagetyp_header",
                raw_value: Some(if ft == "light" { "Light Frame" } else { "Dark Frame" }),
                unclassified: false,
                manual_override: None,
                is_master: false,
                master_detector: None,
            },
        )
        .await
        .unwrap();
    }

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

    assert_eq!(err.code, ErrorCode::ClassificationAmbiguous);
}

/// Helper: insert a classified inbox item with explicit per-file frame-type
/// evidence, returning nothing (panics on error). `files` is (frame_type,
/// filename, imagetyp_raw).
async fn setup_typed_item(
    db: &Database,
    item_id: &str,
    sig: &str,
    result: &str,
    files: &[(&str, &str, &str)],
) {
    inbox_repo::insert_inbox_item(
        db.pool(),
        &InsertInboxItem {
            id: item_id,
            root_id: "root-1",
            relative_path: "",
            file_count: i64::try_from(files.len()).unwrap(),
            content_signature: Some(sig),
            lane: "fits",
        },
    )
    .await
    .unwrap();

    inbox_repo::upsert_classification(
        db.pool(),
        &UpsertClassification {
            inbox_item_id: item_id,
            result,
            frame_type: None,
            content_signature: sig,
            unclassified_file_count: 0,
        },
    )
    .await
    .unwrap();

    for (ft, fname, raw) in files {
        let ev_id = format!("ev-{item_id}-{fname}");
        inbox_repo::insert_evidence(
            db.pool(),
            &InsertEvidence {
                id: &ev_id,
                inbox_item_id: item_id,
                relative_file_path: fname,
                frame_type: Some(ft),
                evidence_source: "imagetyp_header",
                raw_value: Some(raw),
                unclassified: false,
                manual_override: None,
                is_master: false,
                master_detector: None,
            },
        )
        .await
        .unwrap();
    }
}

/// US5 (T037): a single-type folder produces exactly one action group.
#[tokio::test]
async fn confirm_single_type_emits_one_action_group() {
    let tmp = tempfile::tempdir().unwrap();
    write_fits(
        tmp.path(),
        "light_001.fits",
        "Light Frame",
        Some("NGC7000"),
        Some("Ha"),
        Some("2025-10-10T22:00:00"),
    );
    write_fits(
        tmp.path(),
        "light_002.fits",
        "Light Frame",
        Some("NGC7000"),
        Some("Ha"),
        Some("2025-10-10T22:05:00"),
    );

    let db = test_db().await;

    let bus = make_bus(&db);
    setup_typed_item(
        &db,
        "item-single",
        "sig-single",
        "classified",
        &[("light", "light_001.fits", "Light Frame"), ("light", "light_002.fits", "Light Frame")],
    )
    .await;

    let resp = confirm(
        db.pool(),
        &bus,
        ConfirmRequest {
            inbox_item_id: "item-single".to_owned(),
            content_signature: "sig-single".to_owned(),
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
    let dirs: std::collections::BTreeSet<String> = items.iter().map(dest_dir).collect();
    assert_eq!(dirs.len(), 1, "single-type folder must yield exactly one action group");
}

#[tokio::test]
async fn stale_signature_returns_error() {
    let tmp = tempfile::tempdir().unwrap();
    write_fits(tmp.path(), "frame_000.fits", "Light Frame", None, None, None);

    let db = test_db().await;

    let bus = make_bus(&db);
    setup_classified_item(
        &db,
        "item-stale",
        "classified",
        Some("light"),
        "sig-current",
        &["frame_000.fits"],
    )
    .await;

    let err = confirm(
        db.pool(),
        &bus,
        ConfirmRequest {
            inbox_item_id: "item-stale".to_owned(),
            content_signature: "sig-OLD".to_owned(),
            destructive_destination: None,
            root_absolute_path: tmp.path().to_owned(),
            root_id: None,
            chosen_attribution: None,
        },
    )
    .await
    .unwrap_err();

    assert_eq!(err.code, ErrorCode::ClassificationStale);
}

/// Spec 041 FR-050/T071/T072: `ConfirmRequest` no longer carries an
/// `action` field at all — the only gate is `classification.result ==
/// "classified"`. An item whose classification is still `"unclassified"`
/// (e.g. a folder with multiple distinct frame types that has not yet
/// been re-split into single-type sub-items) is rejected with the same
/// ambiguous-classification error a legacy "split" action request used
/// to hit.
#[tokio::test]
async fn unclassified_result_returns_ambiguous() {
    let tmp = tempfile::tempdir().unwrap();
    write_fits(tmp.path(), "frame_000.fits", "Light Frame", None, None, None);

    let db = test_db().await;

    let bus = make_bus(&db);
    setup_classified_item(&db, "item-ambig", "unclassified", None, "sig-x", &["frame_000.fits"])
        .await;

    let err = confirm(
        db.pool(),
        &bus,
        ConfirmRequest {
            inbox_item_id: "item-ambig".to_owned(),
            content_signature: "sig-x".to_owned(),
            destructive_destination: None,
            root_absolute_path: tmp.path().to_owned(),
            root_id: None,
            chosen_attribution: None,
        },
    )
    .await
    .unwrap_err();

    assert_eq!(err.code, ErrorCode::ClassificationAmbiguous);
}

#[tokio::test]
async fn duplicate_confirm_returns_has_open_plan() {
    let tmp = tempfile::tempdir().unwrap();
    write_fits(
        tmp.path(),
        "frame_000.fits",
        "Light Frame",
        Some("M42"),
        Some("Ha"),
        Some("2025-10-10T22:00:00"),
    );
    write_fits(
        tmp.path(),
        "frame_001.fits",
        "Light Frame",
        Some("M42"),
        Some("Ha"),
        Some("2025-10-10T22:05:00"),
    );

    let db = test_db().await;

    let bus = make_bus(&db);
    setup_classified_item(
        &db,
        "item-dup",
        "classified",
        Some("light"),
        "sig-dup",
        &["frame_000.fits", "frame_001.fits"],
    )
    .await;

    // First confirm
    confirm(
        db.pool(),
        &bus,
        ConfirmRequest {
            inbox_item_id: "item-dup".to_owned(),
            content_signature: "sig-dup".to_owned(),
            destructive_destination: None,
            root_absolute_path: tmp.path().to_owned(),
            root_id: None,
            chosen_attribution: None,
        },
    )
    .await
    .unwrap();

    // Second confirm should fail
    let err = confirm(
        db.pool(),
        &bus,
        ConfirmRequest {
            inbox_item_id: "item-dup".to_owned(),
            content_signature: "sig-dup".to_owned(),
            destructive_destination: None,
            root_absolute_path: tmp.path().to_owned(),
            root_id: None,
            chosen_attribution: None,
        },
    )
    .await
    .unwrap_err();

    assert_eq!(err.code, ErrorCode::InboxHasOpenPlan);
}

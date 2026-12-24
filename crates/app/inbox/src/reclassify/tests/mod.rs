// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;
use persistence_core::Database;
use persistence_inbox::repositories::inbox::{
    InsertEvidence, InsertInboxItem, UpsertClassification,
};

async fn test_db() -> persistence_core::Database {
    persistence_core::test_support::setup_db().await
}

/// Attach `item_id` to a real source group and flag it needs-review.
///
/// Spec 058 FR-028: needs-review is `inbox_items.needs_review`, not a
/// `group_key` value — `group_key` keeps the item's classification
/// identity throughout. A source group is required because the resolve
/// path writes through `upsert_inbox_sub_item` (T006).
async fn flag_needs_review(db: &Database, item_id: &str, group_key: &str) {
    let sg_id = format!("sg-{item_id}");
    inbox_repo::upsert_inbox_source_group(
        db.pool(),
        &persistence_inbox::repositories::inbox::UpsertSourceGroup {
            id: &sg_id,
            root_id: "root-1",
            relative_path: "inbox_folder",
            content_signature: Some("sig"),
            format: Some("fits"),
            lane: Some("move"),
            file_count: 1,
        },
    )
    .await
    .unwrap();
    sqlx::query(
        "UPDATE inbox_items
            SET needs_review = 1, source_group_id = ?, group_key = ?
          WHERE id = ?",
    )
    .bind(&sg_id)
    .bind(group_key)
    .bind(item_id)
    .execute(db.pool())
    .await
    .unwrap();
}

async fn setup_unclassified_item(db: &Database, item_id: &str) {
    inbox_repo::insert_inbox_item(
        db.pool(),
        &InsertInboxItem {
            id: item_id,
            root_id: "root-1",
            relative_path: "inbox_folder",
            file_count: 2,
            content_signature: Some("sig"),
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
            content_signature: "sig",
            unclassified_file_count: 2,
        },
    )
    .await
    .unwrap();

    inbox_repo::insert_evidence(
        db.pool(),
        &InsertEvidence {
            id: &format!("{item_id}-ev-1"),
            inbox_item_id: item_id,
            relative_file_path: "inbox_folder/mystery_001.fits",
            frame_type: None,
            evidence_source: "none",
            raw_value: None,
            unclassified: true,
            manual_override: None,
            is_master: false,
            master_detector: None,
        },
    )
    .await
    .unwrap();

    inbox_repo::insert_evidence(
        db.pool(),
        &InsertEvidence {
            id: &format!("{item_id}-ev-2"),
            inbox_item_id: item_id,
            relative_file_path: "inbox_folder/mystery_002.fits",
            frame_type: None,
            evidence_source: "none",
            raw_value: None,
            unclassified: true,
            manual_override: None,
            is_master: false,
            master_detector: None,
        },
    )
    .await
    .unwrap();
}

/// Minimal FITS header with an unmapped IMAGETYP, so classify yields
/// `unclassified` and the bulk reclassify below drives the re-split.
/// `pad` varies the file's byte length to give it distinct content.
fn write_ambiguous_fits(path: &std::path::Path, object: &str, pad: usize) {
    write_fits_cards(
        path,
        &[
            "IMAGETYP= 'Frame Unknown'".to_owned(),
            format!("OBJECT  = '{object}'"),
            "FILTER  = 'Ha'".to_owned(),
        ],
        pad,
    );
}

/// Write a minimal single-block FITS file carrying `cards` in its header.
/// `pad` varies the file's byte length to give it distinct content.
fn write_fits_cards(path: &std::path::Path, cards: &[String], pad: usize) {
    let mut data = vec![b' '; 2880 + pad];
    for (i, c) in cards.iter().enumerate() {
        let card = format!("{c:<80}");
        data[i * 80..i * 80 + 80].copy_from_slice(card.as_bytes());
    }
    data[cards.len() * 80..cards.len() * 80 + 3].copy_from_slice(b"END");
    std::fs::write(path, &data).unwrap();
}

mod resplit;
use contracts_core::inbox::{
    InboxReclassifyBulk, InboxReclassifyFileOverride, InboxReclassifyV2Request,
};
use persistence_inbox::repositories::inbox::{upsert_inbox_source_group, UpsertSourceGroup};

mod v1;
mod v2;

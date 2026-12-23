// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;
use audit::bus::EventBus;
use persistence_calibration::repositories::equipment as equipment_repo;
use persistence_core::Database;
use persistence_inbox::repositories::inbox::{
    InsertEvidence, InsertInboxItem, UpsertClassification, UpsertFileMetadata, UpsertInboxSubItem,
    UpsertSourceGroup,
};
use std::io::Write;

fn make_bus(db: &Database) -> EventBus {
    EventBus::with_pool(db.pool().clone())
}

async fn test_db() -> persistence_core::Database {
    persistence_core::test_support::setup_db().await
}

/// Count plans sitting in one lifecycle state. `ready_for_review` is the
/// only state `plans.approve` accepts, so it is the appliability probe.
async fn count_plans_in_state(pool: &SqlitePool, state: &str) -> i64 {
    sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM plans WHERE state = ?")
        .bind(state)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Write a minimal single-block FITS file from the optional cards the
/// destination-pattern tests care about. The `write_fits*` helpers below
/// are thin presets over this.
fn write_fits_cards(
    dir: &std::path::Path,
    name: &str,
    imagetyp: &str,
    object: Option<&str>,
    filter: Option<&str>,
    date_obs: Option<&str>,
    exptime: Option<f64>,
    instrume: Option<&str>,
) {
    let path = dir.join(name);
    let mut block = vec![b' '; 2880];
    let mut idx = 0usize;
    let write_card = |block: &mut Vec<u8>, idx: &mut usize, card: &str| {
        let bytes = card.as_bytes();
        let len = bytes.len().min(80);
        block[*idx * 80..*idx * 80 + len].copy_from_slice(&bytes[..len]);
        *idx += 1;
    };
    let imagetyp_card = format!("IMAGETYP= '{imagetyp:<8}'");
    write_card(&mut block, &mut idx, &format!("{imagetyp_card:<80}"));
    if let Some(obj) = object {
        write_card(&mut block, &mut idx, &format!("{:<80}", format!("OBJECT  = '{obj}'")));
    }
    if let Some(f) = filter {
        write_card(&mut block, &mut idx, &format!("{:<80}", format!("FILTER  = '{f}'")));
    }
    if let Some(d) = date_obs {
        write_card(&mut block, &mut idx, &format!("{:<80}", format!("DATE-OBS= '{d}'")));
    }
    if let Some(e) = exptime {
        write_card(&mut block, &mut idx, &format!("{:<80}", format!("EXPTIME = {e}")));
    }
    if let Some(i) = instrume {
        write_card(&mut block, &mut idx, &format!("{:<80}", format!("INSTRUME= '{i}'")));
    }
    block[idx * 80..idx * 80 + 3].copy_from_slice(b"END");
    let mut f = std::fs::File::create(path).unwrap();
    f.write_all(&block).unwrap();
}

/// Write a minimal FITS file with a given IMAGETYP and optional OBJECT/FILTER/DATE-OBS.
fn write_fits(
    dir: &std::path::Path,
    name: &str,
    imagetyp: &str,
    object: Option<&str>,
    filter: Option<&str>,
    date_obs: Option<&str>,
) {
    write_fits_cards(dir, name, imagetyp, object, filter, date_obs, None, None);
}

/// Like [`write_fits`] but also writes an `EXPTIME` card. Used by calibration
/// (dark/flat) tests so their files carry the exposure their per-type
/// destination pattern requires (spec 041 US9 gate).
#[allow(clippy::too_many_arguments)]
fn write_fits_exp(
    dir: &std::path::Path,
    name: &str,
    imagetyp: &str,
    object: Option<&str>,
    filter: Option<&str>,
    date_obs: Option<&str>,
    exptime: f64,
) {
    write_fits_cards(dir, name, imagetyp, object, filter, date_obs, Some(exptime), None);
}

async fn setup_classified_item(
    db: &Database,
    item_id: &str,
    result: &str,
    frame_type: Option<&str>,
    sig: &str,
    file_names: &[&str],
) {
    inbox_repo::insert_inbox_item(
        db.pool(),
        &InsertInboxItem {
            id: item_id,
            root_id: "root-1",
            relative_path: "",
            file_count: i64::try_from(file_names.len()).unwrap_or(i64::MAX),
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
            frame_type,
            content_signature: sig,
            unclassified_file_count: 0,
        },
    )
    .await
    .unwrap();

    for (i, fname) in file_names.iter().enumerate() {
        let ev_id = format!("ev-{item_id}-{i}");
        inbox_repo::insert_evidence(
            db.pool(),
            &InsertEvidence {
                id: &ev_id,
                inbox_item_id: item_id,
                relative_file_path: fname,
                frame_type,
                evidence_source: "imagetyp_header",
                raw_value: Some("Light Frame"),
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

/// Like [`setup_classified_item`] but the item is owned by an explicit
/// `root_id` (for the US8 inbox-source routing tests).
async fn setup_classified_item_rooted(
    db: &Database,
    item_id: &str,
    root_id: &str,
    frame_type: Option<&str>,
    sig: &str,
    file_names: &[&str],
) {
    inbox_repo::insert_inbox_item(
        db.pool(),
        &InsertInboxItem {
            id: item_id,
            root_id,
            relative_path: "",
            file_count: i64::try_from(file_names.len()).unwrap_or(i64::MAX),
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
            result: "classified",
            frame_type,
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
                frame_type,
                evidence_source: "imagetyp_header",
                raw_value: Some("Light Frame"),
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

/// Register a `registered_sources` row with an explicit organization state
/// so `get_source_organization_state` returns it for the inbox item's root.
async fn register_source_org_state(db: &Database, root_id: &str, kind: &str, org_state: &str) {
    sqlx::query(
        "INSERT INTO registered_sources
            (id, kind, path, kind_subtype, scan_depth, created_at, created_via, organization_state)
         VALUES (?, ?, '/tmp/src', NULL, 'recursive', '2026-01-01T00:00:00Z', 'first_run', ?)",
    )
    .bind(root_id)
    .bind(kind)
    .bind(org_state)
    .execute(db.pool())
    .await
    .unwrap();
}

fn dest_dir(it: &persistence_plans::repositories::plans::PlanItemRow) -> String {
    std::path::Path::new(&it.to_relative_path)
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

mod attribution_and_publish;
mod destinations;
mod mid_confirm;
mod plans;

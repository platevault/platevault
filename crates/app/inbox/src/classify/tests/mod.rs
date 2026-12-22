// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;
use persistence_core::Database;
use persistence_inbox::repositories::inbox as inbox_repo;
use persistence_inbox::repositories::inbox::InsertInboxItem;
use std::io::Write;

async fn test_db() -> persistence_core::Database {
    persistence_core::test_support::setup_db().await
}

fn write_fits_with_imagetyp(dir: &Path, name: &str, imagetyp: &str) {
    let path = dir.join(name);
    // Write minimal valid FITS-like content with an IMAGETYP card
    // (not a real FITS file but sufficient for the header extractor to try)
    let mut data = vec![b' '; 2880];
    let card = format!("IMAGETYP= '{imagetyp:<8}'");
    let bytes = card.as_bytes();
    let len = bytes.len().min(80);
    data[0..len].copy_from_slice(&bytes[..len]);
    // END card
    data[80..83].copy_from_slice(b"END");
    let mut f = std::fs::File::create(path).unwrap();
    f.write_all(&data).unwrap();
}

/// Run the real scan over `root` and store a master item for every master
/// it extracts, as the scan's persist does; returns their paths. A file
/// the scan could not read gets no row.
async fn store_scanned_masters(db: &Database, root_id: &str, root: &Path) -> Vec<String> {
    sqlx::query(
        "INSERT INTO registered_sources \
         (id, path, kind, scan_depth, created_at, created_via) \
         VALUES (?, ?, 'inbox', 'recursive', '2026-01-01T00:00:00Z', 'first_run') \
         ON CONFLICT DO NOTHING",
    )
    .bind(root_id)
    .bind(format!("/test/masters/{root_id}"))
    .execute(db.pool())
    .await
    .unwrap();
    let items = crate::scan::scan_root(root, &crate::scan::ScanOptions::default()).unwrap();
    let mut paths = Vec::new();
    for m in items.items.iter().flat_map(|i| &i.masters) {
        persistence_targets::repositories::q_desktop::insert_inbox_master_item(
            db.pool(),
            &format!("master-{root_id}-{}", m.relative_path),
            root_id,
            &m.relative_path,
            "fits",
            "fits",
            m.detection.frame_type.as_str(),
            m.filter.as_deref(),
            m.exposure_s,
        )
        .await
        .unwrap();
        paths.push(m.relative_path.clone());
    }
    let stored: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM inbox_items WHERE root_id = ? AND is_master_item = 1",
    )
    .bind(root_id)
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(usize::try_from(stored).unwrap(), paths.len(), "every master row stored");
    paths
}

/// Insert a source group + inbox item with source_group_id set.
/// Returns (source_group_id, inbox_item_id).
async fn insert_source_group_with_item(
    db: &Database,
    sg_id: &str,
    item_id: &str,
    root_id: &str,
    relative_path: &str,
) {
    let pool = db.pool();
    // Insert registered_sources row (FK required by inbox_source_groups).
    //
    // This INSERT must succeed: any query under test that JOINs
    // `registered_sources` measures an empty table otherwise, and
    // assertions of *absence* ("no rows", "item hidden") then pass
    // vacuously — for the wrong reason, and they would keep passing if the
    // production query broke (#1252).
    //
    // The old statement violated the 0006 schema four ways at once
    // (missing NOT NULL `created_at` and `created_via`, `scan_depth` given
    // `1` against `CHECK (IN ('recursive','single'))`, and a non-existent
    // `organization_state` column), so it had never once inserted a row.
    //
    // What HID that was `INSERT OR IGNORE`, not the `.ok()` it was paired
    // with: `OR IGNORE` makes SQLite swallow the constraint violation
    // itself, so no error ever reaches sqlx and an `.expect()` here would
    // have been equally silent. Verified both ways — `OR IGNORE` with
    // `.expect()` still passes; the form below panics with
    // `NOT NULL constraint failed: registered_sources.created_at`.
    //
    // So idempotency is expressed as a bare `ON CONFLICT DO NOTHING`,
    // which suppresses only genuine uniqueness conflicts (the PK and
    // `UNIQUE(kind, path)`, both expected when this helper runs more than
    // once per test) while letting NOT NULL and CHECK violations surface.
    // That, not the `.expect()`, is what keeps this from drifting again.
    sqlx::query(
        "INSERT INTO registered_sources \
         (id, path, kind, scan_depth, created_at, created_via) \
         VALUES (?, '/test/root', 'inbox', 'recursive', \
         '2026-01-01T00:00:00Z', 'first_run') \
         ON CONFLICT DO NOTHING",
    )
    .bind(root_id)
    .execute(pool)
    .await
    .expect("test fixture: registered_sources INSERT must succeed");

    // Insert source group.
    sqlx::query(
        "INSERT INTO inbox_source_groups \
         (id, root_id, relative_path, discovered_at, last_scanned_at, child_count) \
         VALUES (?, ?, ?, '2025-10-10T20:00:00Z', '2025-10-10T20:00:00Z', 0)",
    )
    .bind(sg_id)
    .bind(root_id)
    .bind(relative_path)
    .execute(pool)
    .await
    .unwrap();

    // Insert inbox_item with source_group_id.
    sqlx::query(
        "INSERT INTO inbox_items \
         (id, root_id, relative_path, source_group_id, group_key, \
          discovered_at, last_scanned_at, state, lane) \
         VALUES (?, ?, ?, ?, '', \
                 '2025-10-10T20:00:00Z', '2025-10-10T20:00:00Z', \
                 'pending_classification', 'fits')",
    )
    .bind(item_id)
    .bind(root_id)
    .bind(relative_path)
    .bind(sg_id)
    .execute(pool)
    .await
    .unwrap();
}

/// Build the standard one-light-frame fixture used by the #1101 regression
/// tests: a temp dir holding one classifiable FITS file plus its inbox row.
async fn single_light_fixture(db: &Database, item_id: &str) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    write_fits_with_imagetyp(tmp.path(), "light_001.fits", "Light Frame");
    repo::insert_inbox_item(
        db.pool(),
        &InsertInboxItem {
            id: item_id,
            root_id: "root-1",
            relative_path: "",
            file_count: 0,
            content_signature: None,
            lane: "fits",
        },
    )
    .await
    .unwrap();
    tmp
}

/// Run a database future from a synchronous test hook. Needs the
/// multi-threaded runtime.
fn block_on_db<F: std::future::Future>(f: F) -> F::Output {
    tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(f))
}

/// Every row a classify of `item_id` in `sg_id` reads or replaces, as text,
/// so a test can compare the whole state before and after a run.
async fn classify_state(db: &Database, sg_id: &str) -> Vec<String> {
    let pool = db.pool();
    let mut out = Vec::new();
    let items: Vec<(String, String, Option<String>, String, i64)> = sqlx::query_as(
        "SELECT id, group_key, content_signature, state, file_count FROM inbox_items \
         WHERE source_group_id = ? ORDER BY id",
    )
    .bind(sg_id)
    .fetch_all(pool)
    .await
    .unwrap();
    out.extend(items.iter().map(|r| format!("item {r:?}")));
    let evidence: Vec<(String, String, Option<String>, Option<String>, i64)> = sqlx::query_as(
        "SELECT e.inbox_item_id, e.relative_file_path, e.frame_type, e.manual_override, \
                    e.override_stale \
             FROM inbox_classification_evidence e JOIN inbox_items i ON i.id = e.inbox_item_id \
             WHERE i.source_group_id = ? ORDER BY 1, 2",
    )
    .bind(sg_id)
    .fetch_all(pool)
    .await
    .unwrap();
    out.extend(evidence.iter().map(|r| format!("evidence {r:?}")));
    let meta: Vec<(String, String, Option<String>, Option<i64>)> = sqlx::query_as(
        "SELECT m.inbox_item_id, m.relative_file_path, m.object, m.file_size_bytes \
         FROM inbox_file_metadata m JOIN inbox_items i ON i.id = m.inbox_item_id \
         WHERE i.source_group_id = ? ORDER BY 1, 2",
    )
    .bind(sg_id)
    .fetch_all(pool)
    .await
    .unwrap();
    out.extend(meta.iter().map(|r| format!("metadata {r:?}")));
    let classifications: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT c.inbox_item_id, c.result, c.content_signature \
         FROM inbox_classifications c JOIN inbox_items i ON i.id = c.inbox_item_id \
         WHERE i.source_group_id = ? ORDER BY 1",
    )
    .bind(sg_id)
    .fetch_all(pool)
    .await
    .unwrap();
    out.extend(classifications.iter().map(|r| format!("classification {r:?}")));
    let breakdown: Vec<(String, String, i64, Option<String>)> = sqlx::query_as(
        "SELECT b.inbox_item_id, b.kind, b.count, b.destination_preview \
         FROM inbox_classification_breakdown b JOIN inbox_items i ON i.id = b.inbox_item_id \
         WHERE i.source_group_id = ? ORDER BY 1, 2",
    )
    .bind(sg_id)
    .fetch_all(pool)
    .await
    .unwrap();
    out.extend(breakdown.iter().map(|r| format!("breakdown {r:?}")));
    let overrides: Vec<(String, String, String, i64)> = sqlx::query_as(
        "SELECT relative_file_path, property_key, value, override_stale \
         FROM inbox_file_overrides WHERE source_group_id = ? ORDER BY 1, 2",
    )
    .bind(sg_id)
    .fetch_all(pool)
    .await
    .unwrap();
    out.extend(overrides.iter().map(|r| format!("override {r:?}")));
    let child_count: i64 =
        sqlx::query_scalar("SELECT child_count FROM inbox_source_groups WHERE id = ?")
            .bind(sg_id)
            .fetch_one(pool)
            .await
            .unwrap();
    out.push(format!("child_count {child_count}"));
    out
}

/// Write a FITS file with optional header cards (imagetyp, object, filter,
/// exptime, gain).  Used for the T070 mandatory-attribute gate tests.
fn write_fits_full(
    dir: &Path,
    name: &str,
    imagetyp: &str,
    object: Option<&str>,
    filter: Option<&str>,
    exptime: Option<f64>,
    gain: Option<&str>,
) {
    use std::io::Write as _;

    let path = dir.join(name);
    let mut block = vec![b' '; 2880];
    let mut idx = 0usize;
    let mut write_card = |card: String| {
        let bytes = card.as_bytes();
        let len = bytes.len().min(80);
        block[idx * 80..idx * 80 + len].copy_from_slice(&bytes[..len]);
        idx += 1;
    };
    write_card(format!("{:<80}", format!("IMAGETYP= '{imagetyp:<8}'")));
    if let Some(v) = object {
        write_card(format!("{:<80}", format!("OBJECT  = '{v}'")));
    }
    if let Some(v) = filter {
        write_card(format!("{:<80}", format!("FILTER  = '{v}'")));
    }
    if let Some(v) = exptime {
        write_card(format!("{:<80}", format!("EXPTIME = {v}")));
    }
    if let Some(v) = gain {
        write_card(format!("{:<80}", format!("GAIN    = {v}")));
    }
    block[idx * 80..idx * 80 + 3].copy_from_slice(b"END");
    let mut f = std::fs::File::create(path).unwrap();
    f.write_all(&block).unwrap();
}

/// Write a minimal FITS file whose IMAGETYP + FILTER headers are embedded,
/// allowing the grouping engine to distinguish the filter dimension.
///
/// Unlike `write_fits_with_imagetyp`, this also embeds a FILTER card so that
/// two files written with different filter values end up in different sub-groups.
fn write_fits_with_filter(dir: &std::path::Path, name: &str, imagetyp: &str, filter: &str) {
    use std::io::Write as _;

    let path = dir.join(name);
    let mut data = vec![b' '; 2880];
    let mut idx = 0usize;

    let mut write_card = |card: &str| {
        let bytes = card.as_bytes();
        let len = bytes.len().min(80);
        data[idx * 80..idx * 80 + len].copy_from_slice(&bytes[..len]);
        idx += 1;
    };

    write_card(&format!("{:<80}", format!("IMAGETYP= '{imagetyp:<8}'")));
    write_card(&format!("{:<80}", format!("FILTER  = '{filter:<8}'")));
    data[idx * 80..idx * 80 + 3].copy_from_slice(b"END");

    let mut f = std::fs::File::create(path).unwrap();
    f.write_all(&data).unwrap();
}

mod inbox6;
mod legacy_text;
mod lifecycle;
mod plan_and_rescan;
mod review5;
mod sub_items;

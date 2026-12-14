// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The composed library's content-verify scan (walker, catalog and supervisor):
//! a rewrite that keeps size, mtime and file id is found by it and by no other scan.
#![cfg(unix)]

#[path = "support/scan.rs"]
mod scan_support;
mod support;

use std::path::Path;

use platevault_core::library::{InventoryProbe, Library};
use platevault_core::*;
use scan_support::{ScanWatch, PATIENCE};

/// Flip the last byte and restore the modification time, so only a hash can tell.
fn rewrite_keeping_size_and_mtime(path: &Path) {
    let modified = std::fs::metadata(path).unwrap().modified().unwrap();
    let mut bytes = std::fs::read(path).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0x5a;
    std::fs::write(path, &bytes).unwrap();
    let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_times(std::fs::FileTimes::new().set_modified(modified)).unwrap();
    assert_eq!(std::fs::metadata(path).unwrap().modified().unwrap(), modified);
}

async fn scan(library: &std::sync::Arc<Library>, location: uuid::Uuid, verify: bool) {
    let watch = ScanWatch::new(library);
    let started = if verify {
        library.start_content_verify_scan(location, None).await.unwrap()
    } else {
        library.start_scan(location, None).await.unwrap()
    };
    let finished = watch.terminal(started.id, PATIENCE).await;
    assert_eq!(finished.state, ScanState::Completed);
}

async fn the_asset(library: &Library, location: uuid::Uuid) -> platevault_core::Asset {
    let mut assets = library.catalog().location_assets(location).await.unwrap();
    assert_eq!(assets.len(), 1);
    assets.remove(0)
}

fn expected(asset: &platevault_core::Asset) -> ExpectedAsset {
    ExpectedAsset {
        asset_id: asset.id,
        decision_revision: asset.decision_revision,
        fingerprint: asset.fingerprint.clone(),
    }
}

#[tokio::test]
async fn a_content_verify_scan_finds_the_stat_preserving_rewrite_no_other_scan_finds() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("captures");
    std::fs::create_dir(&root).unwrap();
    let fits = root.join("light.fits");
    support::fits(
        &fits,
        &[
            ("IMAGETYP", "'LIGHT'"),
            ("FILTER", "'Ha'"),
            ("EXPTIME", "300"),
            ("DATE-OBS", "'2026-09-18T22:00:00Z'"),
        ],
    )
    .unwrap();
    let library = Library::open(&temp.path().join("library.sqlite"), None).await.unwrap();
    let location = library
        .register_location(NativePath::from_path(&root), "Captured".into(), LocationRole::Captures)
        .await
        .unwrap();
    scan(&library, location.id, false).await;
    // Review binds the digest; withdrawing the decision leaves it on an Unreviewed frame.
    let catalog = library.catalog();
    let asset = the_asset(&library, location.id).await;
    catalog
        .set_quality(&[expected(&asset)], Quality::Usable, InventoryProbe::default())
        .await
        .unwrap();
    let decided = the_asset(&library, location.id).await;
    catalog
        .set_quality(&[expected(&decided)], Quality::Unreviewed, InventoryProbe::default())
        .await
        .unwrap();
    let original = support::digest(&fits);
    assert_eq!(the_asset(&library, location.id).await.fingerprint.content_sha256, Some(original));

    rewrite_keeping_size_and_mtime(&fits);
    let rewritten = support::digest(&fits);
    scan(&library, location.id, false).await;
    let missed = the_asset(&library, location.id).await;
    assert_ne!(missed.fingerprint.content_sha256.as_deref(), Some(rewritten.as_str()));

    scan(&library, location.id, true).await;
    let found = the_asset(&library, location.id).await;
    assert_eq!(found.fingerprint.content_sha256.as_deref(), Some(rewritten.as_str()));
}

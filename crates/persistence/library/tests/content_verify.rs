// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! A content-verify scan rehashes assets whose recorded digest stats alone would
//! keep: a rewrite that restores size, mtime and file id is otherwise invisible
//! to an Unreviewed frame, which a normal scan never hashes.
#![cfg(unix)]

mod support;

use std::path::Path;

use persistence_library::{Catalog, SourceProbe};
use platevault_model::{
    Asset, Location, Quality, ScanBatch, ScanObservation, ScanProgress, ScanState,
};
use support::*;

/// Replace a file's bytes in place with equal length and its original mtime.
fn rewrite_same_stat(path: &Path, bytes: &[u8]) {
    let before = file_fingerprint(path).unwrap();
    assert_eq!(before.size_bytes, bytes.len() as u64);
    let modified = std::fs::metadata(path).unwrap().modified().unwrap();
    let file = std::fs::OpenOptions::new().write(true).truncate(true).open(path).unwrap();
    std::io::Write::write_all(&mut &file, bytes).unwrap();
    file.set_modified(modified).unwrap();
    drop(file);
    assert!(before.equivalent(&file_fingerprint(path).unwrap()), "stats cannot detect it");
}

/// A completed whole-location scan of these files, one batch then the terminal pass.
async fn scan_whole(
    catalog: &Catalog,
    fx: &Fixture,
    location: &Location,
    names: &[&str],
    verify_content: bool,
) {
    let operation = if verify_content {
        catalog.begin_content_verify_scan(location.id, None).await.unwrap()
    } else {
        catalog.begin_scan(location.id, None).await.unwrap()
    };
    let files: Vec<_> = names.iter().map(|name| fx.scan_file(name)).collect();
    let root = DiskProbe.root_identity(location).unwrap();
    let batch = ScanBatch { files: files.clone(), ..ScanBatch::default() };
    catalog.apply_scan_batch(operation.id, &root, &batch, group).await.unwrap();
    let observation = ScanObservation {
        location_id: location.id,
        root_identity: root,
        files,
        issues: Vec::new(),
        complete_scopes: vec![root_scope()],
        incomplete_scopes: Vec::new(),
        progress: ScanProgress::default(),
        state: ScanState::Completed,
    };
    let finished = catalog
        .finish_scan(
            operation.id,
            &observation,
            |location| DiskProbe.root_identity(location),
            group,
        )
        .await
        .unwrap();
    assert_eq!(finished.state, ScanState::Completed, "{finished:?}");
}

async fn asset_named(catalog: &Catalog, location: &Location, name: &str) -> Asset {
    let assets = catalog.location_assets(location.id).await.unwrap();
    by_name(&assets, name).clone()
}

fn digest(asset: &Asset) -> Option<&str> {
    asset.fingerprint.content_sha256.as_deref()
}

/// Review binds a digest; withdrawing the decision leaves an Unreviewed frame that
/// keeps it, which no normal scan hashes again.
async fn unreviewed_with_bound_digest(catalog: &Catalog, location: &Location, name: &str) {
    let reviewed = asset_named(catalog, location, name).await;
    catalog.set_quality(&[expected(&reviewed)], Quality::Usable, DiskProbe).await.unwrap();
    let decided = asset_named(catalog, location, name).await;
    catalog.set_quality(&[expected(&decided)], Quality::Unreviewed, DiskProbe).await.unwrap();
    let withdrawn = asset_named(catalog, location, name).await;
    assert_eq!(withdrawn.quality, Quality::Unreviewed);
    assert!(digest(&withdrawn).is_some(), "the withdrawn decision keeps its bound digest");
}

#[tokio::test]
async fn a_content_verify_scan_replaces_the_digest_of_a_stat_preserving_rewrite() {
    let fx = Fixture::new();
    let names = ["Ha_001.fits", "Ha_002.fits", "Ha_003.fits"];
    fx.write("Ha_001.fits", b"original bytes A");
    fx.write("Ha_002.fits", b"original bytes B");
    fx.write("Ha_003.fits", b"original bytes C");
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan_whole(&catalog, &fx, &location, &names, false).await;
    unreviewed_with_bound_digest(&catalog, &location, "Ha_001.fits").await;
    unreviewed_with_bound_digest(&catalog, &location, "Ha_003.fits").await;
    let before = asset_named(&catalog, &location, "Ha_001.fits").await;
    let original_digest = sha_of(&fx.root.join("Ha_001.fits"));
    assert_eq!(digest(&before), Some(original_digest.as_str()));

    rewrite_same_stat(&fx.root.join("Ha_001.fits"), b"rewritten bytesA");
    rewrite_same_stat(&fx.root.join("Ha_002.fits"), b"rewritten bytesB");
    let rewritten_digest = sha_of(&fx.root.join("Ha_001.fits"));
    assert_ne!(original_digest, rewritten_digest);

    // Positive control: stats alone keep the stale digest, so a normal scan misses it.
    scan_whole(&catalog, &fx, &location, &names, false).await;
    let missed = asset_named(&catalog, &location, "Ha_001.fits").await;
    assert_eq!(digest(&missed), Some(original_digest.as_str()), "a normal scan never hashes it");
    assert_eq!(missed.observation_revision, before.observation_revision);

    scan_whole(&catalog, &fx, &location, &names, true).await;
    let verified = asset_named(&catalog, &location, "Ha_001.fits").await;
    assert_eq!(digest(&verified), Some(rewritten_digest.as_str()), "the rewrite is detected");
    assert_eq!(verified.observation_revision, before.observation_revision + 1);
    assert!(verified.last_verified_at.is_some());

    // Unchanged bytes keep their digest and observation; a frame without a bound
    // digest has no digest-bound fact to drop and is not hashed.
    let untouched = asset_named(&catalog, &location, "Ha_003.fits").await;
    assert_eq!(digest(&untouched), Some(sha_of(&fx.root.join("Ha_003.fits")).as_str()));
    assert_eq!(untouched.observation_revision, 1);
    let unbound = asset_named(&catalog, &location, "Ha_002.fits").await;
    assert_eq!(digest(&unbound), None);
}

#[tokio::test]
async fn a_content_verify_scan_is_opt_in_per_operation() {
    let fx = Fixture::new();
    fx.write("Ha_001.fits", b"original bytes A");
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan_whole(&catalog, &fx, &location, &["Ha_001.fits"], false).await;
    unreviewed_with_bound_digest(&catalog, &location, "Ha_001.fits").await;
    let original = asset_named(&catalog, &location, "Ha_001.fits").await;
    rewrite_same_stat(&fx.root.join("Ha_001.fits"), b"rewritten bytesA");

    scan_whole(&catalog, &fx, &location, &["Ha_001.fits"], true).await;
    let verified = asset_named(&catalog, &location, "Ha_001.fits").await;
    assert_ne!(digest(&verified), digest(&original));

    // The next ordinary scan hashes nothing for it: the mark ended with its scan.
    rewrite_same_stat(&fx.root.join("Ha_001.fits"), b"rewritten again!");
    scan_whole(&catalog, &fx, &location, &["Ha_001.fits"], false).await;
    let ordinary = asset_named(&catalog, &location, "Ha_001.fits").await;
    assert_eq!(digest(&ordinary), digest(&verified));
}

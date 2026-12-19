// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The library-wide duplicate scan (spec 064 LIB-AC-43, LIB-FR-22, D-W164;
//! J38 S9, S11; astro_plan-0ero2): an index that finishes starts a duplicate
//! scan over registered locations, two copies in one location included, and
//! Activity records its outcome. It moves no file and never reads a folder
//! outside registered locations.

#[path = "support/scan.rs"]
mod scan_support;
mod support;

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use platevault_core::library::Library;
use platevault_core::*;
use scan_support::{scan_to_end, PATIENCE};

const FIELDS: [(&str, &str); 4] = [
    ("IMAGETYP", "'LIGHT'"),
    ("FILTER", "'Ha'"),
    ("EXPTIME", "300"),
    ("DATE-OBS", "'2026-08-02T23:10:00'"),
];

async fn register(library: &Arc<Library>, root: &Path, name: &str) -> Location {
    fs::create_dir_all(root).unwrap();
    library
        .register_location(NativePath::from_path(root), name.into(), LocationRole::Captures)
        .await
        .unwrap()
}

/// The settled duplicate-scan rows of Activity, waiting for `count` of them.
async fn settled_scans(library: &Library, count: usize) -> Vec<ActivityOperation> {
    tokio::time::timeout(PATIENCE, async {
        loop {
            let rows: Vec<ActivityOperation> = library
                .catalog()
                .activity_operations(None, 0, 100)
                .await
                .unwrap()
                .into_iter()
                .filter(|row| row.kind == ActivityKind::DuplicateScan && row.status.is_terminal())
                .collect();
            if rows.len() >= count {
                return rows;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("a duplicate scan settles after the index")
}

/// LIB-AC-43: two byte-identical frames in one registered location, which
/// the in-scan pass never pairs, are hashed by the duplicate scan the index
/// starts. Activity records it with what it found, the Duplicates issue
/// counts the extra copy, no file moves, and a copy outside registered
/// locations is not counted.
#[tokio::test]
async fn an_index_starts_a_duplicate_scan_that_finds_copies_in_one_location() {
    let temp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    let library = Library::open(&root.join("library.sqlite"), None).await.unwrap();
    let first = root.join("Disk A/M31/light_001.fits");
    let second = root.join("Disk A/M31/light_002.fits");
    fs::create_dir_all(first.parent().unwrap()).unwrap();
    support::fits(&first, &FIELDS).unwrap();
    fs::copy(&first, &second).unwrap();
    // A capture card that is not registered holds a third copy.
    let card = root.join("Card-2/light_001.fits");
    fs::create_dir_all(card.parent().unwrap()).unwrap();
    fs::copy(&first, &card).unwrap();
    let size = fs::metadata(&first).unwrap().len();

    let location = register(&library, &root.join("Disk A"), "Disk A").await;
    assert_eq!(scan_to_end(&library, location.id).await.state, ScanState::Completed);

    let scans = settled_scans(&library, 1).await;
    assert_eq!(scans.len(), 1, "one duplicate scan per index: {scans:?}");
    let scan = &scans[0];
    assert_eq!(scan.status, OperationStatus::Succeeded, "{scan:?}");
    assert_eq!(scan.duplicates, Some(DuplicateScanOutcome { copies: 1, bytes: size }));
    assert!(scan.settled_at.is_some());

    let assets = library.catalog().location_assets(location.id).await.unwrap();
    let digest = support::digest(&first);
    assert_eq!(assets.len(), 2);
    for asset in &assets {
        assert_eq!(asset.fingerprint.content_sha256.as_deref(), Some(digest.as_str()));
    }
    let view = library.issues().await.unwrap();
    let issue = view.issues.iter().find(|issue| issue.kind == IssueKind::Duplicates);
    assert_eq!(issue.map(|issue| (issue.count, issue.bytes)), Some((1, Some(size))));
    for path in [&first, &second, &card] {
        assert_eq!(support::digest(path), digest, "{} is unchanged", path.display());
    }
}

/// J38 S9: a scan with nothing held twice records "no duplicates" (zero
/// copies) and raises no Duplicates issue.
#[tokio::test]
async fn a_duplicate_scan_with_no_copies_records_none() {
    let temp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    let library = Library::open(&root.join("library.sqlite"), None).await.unwrap();
    let frame = root.join("Disk A/M31/light_001.fits");
    fs::create_dir_all(frame.parent().unwrap()).unwrap();
    support::fits(&frame, &FIELDS).unwrap();
    let location = register(&library, &root.join("Disk A"), "Disk A").await;
    scan_to_end(&library, location.id).await;

    let scans = settled_scans(&library, 1).await;
    assert_eq!(scans[0].status, OperationStatus::Succeeded);
    assert_eq!(scans[0].duplicates, Some(DuplicateScanOutcome { copies: 0, bytes: 0 }));
    let view = library.issues().await.unwrap();
    assert!(!view.issues.iter().any(|issue| issue.kind == IssueKind::Duplicates));
}

/// J38 S9: a scan too short for any poll still announces itself. The start
/// and the settlement are each published once their row is saved, so a
/// listener that reads Activity on the event sees the settled row.
#[tokio::test]
async fn a_duplicate_scan_announces_its_saved_start_and_settlement() {
    let temp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(temp.path()).unwrap();
    let library = Library::open(&root.join("library.sqlite"), None).await.unwrap();
    let first = root.join("Disk A/M31/light_001.fits");
    fs::create_dir_all(first.parent().unwrap()).unwrap();
    support::fits(&first, &FIELDS).unwrap();
    let mut changes = library.subscribe_activity_changes();

    let location = register(&library, &root.join("Disk A"), "Disk A").await;
    assert_eq!(scan_to_end(&library, location.id).await.state, ScanState::Completed);

    let settled = tokio::time::timeout(PATIENCE, async {
        loop {
            let id = changes.recv().await.expect("the scan publishes its changes");
            let rows = library.catalog().activity_operations(None, 0, 100).await.unwrap();
            let row = rows.iter().find(|row| row.id == id);
            if row.is_some_and(|row| row.status.is_terminal()) {
                return id;
            }
        }
    })
    .await
    .expect("the settlement is published after the row is saved");
    let rows = library.catalog().activity_operations(None, 0, 100).await.unwrap();
    assert!(rows.iter().any(|row| row.id == settled));
}

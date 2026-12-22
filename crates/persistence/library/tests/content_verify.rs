// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! A content-verify scan rehashes assets whose recorded digest stats alone would
//! keep: a rewrite that restores size, mtime and file id is otherwise invisible
//! to an Unreviewed frame, which a normal scan never hashes.
#![cfg(unix)]

mod support;

use std::path::Path;

use persistence_library::{Catalog, SourceProbe, TrashedFrame};
use platevault_model::{
    Asset, Availability, Location, NativePath, Quality, ScanBatch, ScanIssue, ScanObservation,
    ScanOperation, ScanProgress, ScanState,
};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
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
) -> ScanOperation {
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
    finished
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

const NAMES: [&str; 3] = ["Ha_001.fits", "Ha_002.fits", "Ha_003.fits"];

/// Three frames, each Unreviewed and holding a digest bound to its first bytes.
async fn three_bound_frames(fx: &Fixture) -> (Catalog, Location) {
    for (name, bytes) in
        NAMES.iter().zip([b"original bytes A", b"original bytes B", b"original bytes C"])
    {
        fx.write(name, bytes);
    }
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan_whole(&catalog, fx, &location, &NAMES, false).await;
    for name in NAMES {
        unreviewed_with_bound_digest(&catalog, &location, name).await;
    }
    (catalog, location)
}

/// Apply only these files of a verification and cancel it, as an interruption does.
async fn interrupted_verify(
    catalog: &Catalog,
    fx: &Fixture,
    location: &Location,
    names: &[&str],
) -> ScanOperation {
    let operation = catalog.begin_content_verify_scan(location.id, None).await.unwrap();
    let files: Vec<_> = names.iter().map(|name| fx.scan_file(name)).collect();
    let root = DiskProbe.root_identity(location).unwrap();
    let batch = ScanBatch { files, ..ScanBatch::default() };
    catalog.apply_scan_batch(operation.id, &root, &batch, group).await.unwrap();
    catalog.abort_scan(operation.id, ScanState::Canceled, "canceled").await.unwrap()
}

#[tokio::test]
async fn a_content_verify_scan_counts_every_frame_it_reads() {
    let fx = Fixture::new();
    let (catalog, location) = three_bound_frames(&fx).await;
    let finished = scan_whole(&catalog, &fx, &location, &NAMES, true).await;
    let progress = finished.progress;
    assert_eq!((progress.rehash_total, progress.rehashed, progress.rehash_kept), (3, 3, 0));
    for name in NAMES {
        let asset = asset_named(&catalog, &location, name).await;
        assert!(!asset.verification_pending, "{name}");
    }
}

#[tokio::test]
async fn an_interrupted_content_verify_resumes_the_unread_frames_and_a_later_one_starts_afresh() {
    let fx = Fixture::new();
    let (catalog, location) = three_bound_frames(&fx).await;
    let rewrites: [(&str, &[u8; 16]); 3] = [
        ("Ha_001.fits", b"rewritten bytesA"),
        ("Ha_002.fits", b"rewritten bytesB"),
        ("Ha_003.fits", b"rewritten bytesC"),
    ];
    for (name, bytes) in rewrites {
        rewrite_same_stat(&fx.root.join(name), bytes);
    }
    let rewritten = |name: &str| sha_of(&fx.root.join(name));

    let interrupted = interrupted_verify(&catalog, &fx, &location, &NAMES[..2]).await;
    assert_eq!(
        (interrupted.progress.rehash_total, interrupted.progress.rehashed),
        (3, 2),
        "the interrupted scan reports the frames it read"
    );
    let first = asset_named(&catalog, &location, "Ha_001.fits").await;
    assert_eq!(digest(&first), Some(rewritten("Ha_001.fits").as_str()));
    let unread = asset_named(&catalog, &location, "Ha_003.fits").await;
    assert!(unread.verification_pending, "the unread frame stays owed");

    // The first frame changes again after the interrupted scan read it. Resuming
    // reads only the frame the run still owes and keeps the two it verified.
    let first_read = rewritten("Ha_001.fits");
    rewrite_same_stat(&fx.root.join("Ha_001.fits"), b"rewritten again!");
    let resumed = scan_whole(&catalog, &fx, &location, &NAMES, true).await;
    assert_eq!(
        (resumed.progress.rehash_total, resumed.progress.rehashed, resumed.progress.rehash_kept),
        (1, 1, 2)
    );
    let kept = asset_named(&catalog, &location, "Ha_001.fits").await;
    assert_eq!(digest(&kept), Some(first_read.as_str()), "a kept frame is not read");
}

#[tokio::test]
async fn a_content_verify_after_a_finished_one_reads_every_frame_afresh() {
    let fx = Fixture::new();
    let (catalog, location) = three_bound_frames(&fx).await;
    scan_whole(&catalog, &fx, &location, &NAMES, true).await;
    rewrite_same_stat(&fx.root.join("Ha_001.fits"), b"rewritten bytesA");
    let fresh = scan_whole(&catalog, &fx, &location, &NAMES, true).await;
    assert_eq!(
        (fresh.progress.rehash_total, fresh.progress.rehashed, fresh.progress.rehash_kept),
        (3, 3, 0)
    );
    let first = asset_named(&catalog, &location, "Ha_001.fits").await;
    assert_eq!(digest(&first), Some(sha_of(&fx.root.join("Ha_001.fits")).as_str()));
}

#[tokio::test]
async fn an_ordinary_scan_reads_the_frames_an_interrupted_verify_left_owed() {
    let fx = Fixture::new();
    let (catalog, location) = three_bound_frames(&fx).await;
    rewrite_same_stat(&fx.root.join("Ha_003.fits"), b"rewritten bytesC");
    interrupted_verify(&catalog, &fx, &location, &NAMES[..2]).await;
    let stale = asset_named(&catalog, &location, "Ha_003.fits").await;
    assert!(stale.verification_pending);

    let ordinary = scan_whole(&catalog, &fx, &location, &NAMES, false).await;
    assert_eq!((ordinary.progress.rehash_total, ordinary.progress.rehashed), (1, 1));
    let settled = asset_named(&catalog, &location, "Ha_003.fits").await;
    assert_eq!(digest(&settled), Some(sha_of(&fx.root.join("Ha_003.fits")).as_str()));
    assert!(!settled.verification_pending);
}

#[tokio::test]
async fn a_canceled_content_verify_reads_no_further_file() {
    let fx = Fixture::new();
    let (catalog, location) = three_bound_frames(&fx).await;
    rewrite_same_stat(&fx.root.join("Ha_001.fits"), b"rewritten bytesA");
    let operation = catalog.begin_content_verify_scan(location.id, None).await.unwrap();
    catalog.watch_cancel(operation.id, Arc::new(AtomicBool::new(true)));
    let files: Vec<_> = NAMES.iter().map(|name| fx.scan_file(name)).collect();
    let root = DiskProbe.root_identity(&location).unwrap();
    let batch = ScanBatch { files, ..ScanBatch::default() };
    catalog.apply_scan_batch(operation.id, &root, &batch, group).await.unwrap();
    let first = asset_named(&catalog, &location, "Ha_001.fits").await;
    assert_ne!(digest(&first), Some(sha_of(&fx.root.join("Ha_001.fits")).as_str()), "unread");
}

#[tokio::test]
async fn a_verification_lost_before_its_first_batch_leaves_its_frames_owed_after_a_reopen() {
    let fx = Fixture::new();
    let (catalog, location) = three_bound_frames(&fx).await;
    rewrite_same_stat(&fx.root.join("Ha_001.fits"), b"rewritten bytesA");
    let operation = catalog.begin_content_verify_scan(location.id, None).await.unwrap();
    // The share goes away before the first batch commits.
    let failed =
        catalog.abort_scan(operation.id, ScanState::Failed, "share went away").await.unwrap();
    assert_eq!((failed.progress.rehash_total, failed.progress.rehashed), (3, 0));
    catalog.close().await.unwrap();

    let catalog = Catalog::open(&fx.db).await.unwrap();
    let owed = asset_named(&catalog, &location, "Ha_001.fits").await;
    assert!(owed.verification_pending);
    let ordinary = scan_whole(&catalog, &fx, &location, &NAMES, false).await;
    assert_eq!(
        (ordinary.progress.rehash_total, ordinary.progress.rehashed, ordinary.progress.rehash_kept),
        (3, 3, 0)
    );
    let first = asset_named(&catalog, &location, "Ha_001.fits").await;
    assert_eq!(digest(&first), Some(sha_of(&fx.root.join("Ha_001.fits")).as_str()));
}

/// Move a frame out of the location and scan the others, so the catalog records it
/// Missing with its bound digest.
async fn go_missing(catalog: &Catalog, fx: &Fixture, location: &Location, name: &str) {
    let aside = fx.temp.path().join("aside");
    std::fs::create_dir_all(&aside).unwrap();
    std::fs::rename(fx.root.join(name), aside.join(name)).unwrap();
    let present: Vec<&str> =
        NAMES.iter().copied().filter(|other| fx.root.join(other).exists()).collect();
    scan_whole(catalog, fx, location, &present, false).await;
    let missing = asset_named(catalog, location, name).await;
    assert_eq!(missing.availability, Availability::Missing, "{name}");
    assert!(digest(&missing).is_some(), "{name} keeps its bound digest");
}

/// The frame comes back, with other bytes of the same length and the same mtime.
fn come_back_rewritten(fx: &Fixture, name: &str, bytes: &[u8]) {
    std::fs::rename(fx.temp.path().join("aside").join(name), fx.root.join(name)).unwrap();
    rewrite_same_stat(&fx.root.join(name), bytes);
}

#[tokio::test]
async fn a_canceled_verify_does_not_leave_a_returning_frame_with_a_stale_digest() {
    let fx = Fixture::new();
    let (catalog, location) = three_bound_frames(&fx).await;
    go_missing(&catalog, &fx, &location, "Ha_002.fits").await;
    come_back_rewritten(&fx, "Ha_002.fits", b"rewritten bytesB");

    // The verify reads Ha_001 and is canceled before it reaches the returning frame.
    interrupted_verify(&catalog, &fx, &location, &NAMES[..1]).await;
    catalog.close().await.unwrap();
    let catalog = Catalog::open(&fx.db).await.unwrap();

    scan_whole(&catalog, &fx, &location, &NAMES, false).await;
    for name in NAMES {
        let asset = asset_named(&catalog, &location, name).await;
        assert_eq!(asset.availability, Availability::Available, "{name}");
        assert_eq!(digest(&asset), Some(sha_of(&fx.root.join(name)).as_str()), "{name}");
        assert!(!asset.verification_pending, "{name}");
    }
}

#[tokio::test]
async fn an_ordinary_resume_hashes_every_returning_missing_frame() {
    let fx = Fixture::new();
    let (catalog, location) = three_bound_frames(&fx).await;
    go_missing(&catalog, &fx, &location, "Ha_002.fits").await;
    go_missing(&catalog, &fx, &location, "Ha_003.fits").await;
    come_back_rewritten(&fx, "Ha_002.fits", b"rewritten bytesB");
    come_back_rewritten(&fx, "Ha_003.fits", b"rewritten bytesC");

    // An interrupted verify leaves a run owed; the ordinary scan resumes it.
    interrupted_verify(&catalog, &fx, &location, &NAMES[..1]).await;
    scan_whole(&catalog, &fx, &location, &NAMES, false).await;
    for name in &NAMES[1..] {
        let asset = asset_named(&catalog, &location, name).await;
        assert_eq!(asset.availability, Availability::Available, "{name}");
        assert_eq!(digest(&asset), Some(sha_of(&fx.root.join(name)).as_str()), "{name}");
    }
}

#[tokio::test]
async fn a_verify_counts_the_returning_frames_it_hashes() {
    // 0 returning is covered by a_content_verify_scan_counts_every_frame_it_reads.
    let rewrites: [&[u8; 16]; 3] = [b"rewritten bytesA", b"rewritten bytesB", b"rewritten bytesC"];
    for returning in 1..=3_usize {
        let fx = Fixture::new();
        let (catalog, location) = three_bound_frames(&fx).await;
        let returning_frames = &NAMES[..returning];
        for name in returning_frames {
            go_missing(&catalog, &fx, &location, name).await;
        }
        for (name, bytes) in returning_frames.iter().zip(rewrites) {
            come_back_rewritten(&fx, name, bytes);
        }
        let finished = scan_whole(&catalog, &fx, &location, &NAMES, true).await;
        let progress = finished.progress;
        assert_eq!(
            (progress.rehash_total, progress.rehashed, progress.rehash_kept),
            (3, 3, 0),
            "{returning} returning"
        );
        for name in NAMES {
            let asset = asset_named(&catalog, &location, name).await;
            assert_eq!(asset.availability, Availability::Available, "{name}");
            assert_eq!(digest(&asset), Some(sha_of(&fx.root.join(name)).as_str()), "{name}");
        }
    }
}

#[tokio::test]
async fn a_returning_frame_whose_read_was_canceled_stays_missing() {
    let fx = Fixture::new();
    let (catalog, location) = three_bound_frames(&fx).await;
    go_missing(&catalog, &fx, &location, "Ha_002.fits").await;
    come_back_rewritten(&fx, "Ha_002.fits", b"rewritten bytesB");
    let before = asset_named(&catalog, &location, "Ha_002.fits").await;

    let operation = catalog.begin_scan(location.id, None).await.unwrap();
    catalog.watch_cancel(operation.id, Arc::new(AtomicBool::new(true)));
    let files: Vec<_> = NAMES.iter().map(|name| fx.scan_file(name)).collect();
    let root = DiskProbe.root_identity(&location).unwrap();
    let batch = ScanBatch { files, ..ScanBatch::default() };
    catalog.apply_scan_batch(operation.id, &root, &batch, group).await.unwrap();
    let after = asset_named(&catalog, &location, "Ha_002.fits").await;
    assert_eq!(after.availability, Availability::Missing, "an unread frame is not restored");
    assert_eq!(digest(&after), digest(&before));
}

#[tokio::test]
async fn a_returning_frame_with_unchanged_bytes_keeps_its_digest_and_is_restored() {
    let fx = Fixture::new();
    let (catalog, location) = three_bound_frames(&fx).await;
    let before = asset_named(&catalog, &location, "Ha_002.fits").await;
    go_missing(&catalog, &fx, &location, "Ha_002.fits").await;
    std::fs::rename(fx.temp.path().join("aside").join("Ha_002.fits"), fx.root.join("Ha_002.fits"))
        .unwrap();
    scan_whole(&catalog, &fx, &location, &NAMES, false).await;
    let after = asset_named(&catalog, &location, "Ha_002.fits").await;
    assert_eq!(after.availability, Availability::Available);
    assert_eq!(digest(&after), digest(&before));
}

/// An ordinary scan whose walker was denied this frame: the catalog records it
/// Unreadable and keeps its bound digest.
async fn go_unreadable(catalog: &Catalog, fx: &Fixture, location: &Location, name: &str) {
    let others: Vec<&str> = NAMES.iter().copied().filter(|other| *other != name).collect();
    let denied = ScanIssue {
        relative_path: NativePath::from_path(Path::new(name)),
        reason: "access denied".into(),
        availability: Availability::Unreadable,
    };
    scan_with(catalog, fx, location, &others, vec![denied], ScanState::Partial).await;
    let unreadable = asset_named(catalog, location, name).await;
    assert_eq!(unreadable.availability, Availability::Unreadable, "{name}");
    assert!(digest(&unreadable).is_some(), "{name} keeps its bound digest");
}

/// Every frame is Available and holds the digest of the bytes on disk.
async fn assert_all_match_disk(catalog: &Catalog, fx: &Fixture, location: &Location) {
    for name in NAMES {
        let asset = asset_named(catalog, location, name).await;
        assert_eq!(asset.availability, Availability::Available, "{name}");
        assert_eq!(digest(&asset), Some(sha_of(&fx.root.join(name)).as_str()), "{name}");
        assert!(!asset.verification_pending, "{name}");
    }
}

#[tokio::test]
async fn an_ordinary_retry_after_unreadable_hashes_a_rewritten_frame() {
    let fx = Fixture::new();
    let (catalog, location) = three_bound_frames(&fx).await;
    go_unreadable(&catalog, &fx, &location, "Ha_002.fits").await;
    rewrite_same_stat(&fx.root.join("Ha_002.fits"), b"rewritten bytesB");

    scan_whole(&catalog, &fx, &location, &NAMES, false).await;
    assert_all_match_disk(&catalog, &fx, &location).await;
}

#[tokio::test]
async fn a_retry_after_missing_then_unreadable_hashes_a_rewritten_frame() {
    let fx = Fixture::new();
    let (catalog, location) = three_bound_frames(&fx).await;
    go_missing(&catalog, &fx, &location, "Ha_002.fits").await;
    come_back_rewritten(&fx, "Ha_002.fits", b"rewritten bytesB");
    go_unreadable(&catalog, &fx, &location, "Ha_002.fits").await;

    scan_whole(&catalog, &fx, &location, &NAMES, false).await;
    assert_all_match_disk(&catalog, &fx, &location).await;
}

#[tokio::test]
async fn a_frame_unreadable_then_missing_then_back_is_hashed() {
    let fx = Fixture::new();
    let (catalog, location) = three_bound_frames(&fx).await;
    go_unreadable(&catalog, &fx, &location, "Ha_002.fits").await;
    go_missing(&catalog, &fx, &location, "Ha_002.fits").await;
    come_back_rewritten(&fx, "Ha_002.fits", b"rewritten bytesB");

    scan_whole(&catalog, &fx, &location, &NAMES, false).await;
    assert_all_match_disk(&catalog, &fx, &location).await;
}

#[tokio::test]
async fn repeated_unreadable_scans_still_hash_the_frame_on_the_first_read() {
    let fx = Fixture::new();
    let (catalog, location) = three_bound_frames(&fx).await;
    go_unreadable(&catalog, &fx, &location, "Ha_002.fits").await;
    go_unreadable(&catalog, &fx, &location, "Ha_002.fits").await;
    rewrite_same_stat(&fx.root.join("Ha_002.fits"), b"rewritten bytesB");

    scan_whole(&catalog, &fx, &location, &NAMES, false).await;
    assert_all_match_disk(&catalog, &fx, &location).await;
}

#[tokio::test]
async fn an_unreadable_frame_with_unchanged_bytes_keeps_its_digest_and_is_restored() {
    let fx = Fixture::new();
    let (catalog, location) = three_bound_frames(&fx).await;
    let before = asset_named(&catalog, &location, "Ha_002.fits").await;
    go_unreadable(&catalog, &fx, &location, "Ha_002.fits").await;

    scan_whole(&catalog, &fx, &location, &NAMES, false).await;
    let after = asset_named(&catalog, &location, "Ha_002.fits").await;
    assert_eq!(after.availability, Availability::Available);
    assert_eq!(digest(&after), digest(&before));
    assert_eq!(after.observation_revision, before.observation_revision);
}

#[tokio::test]
async fn an_unreadable_frame_whose_read_was_canceled_stays_unreadable() {
    let fx = Fixture::new();
    let (catalog, location) = three_bound_frames(&fx).await;
    go_unreadable(&catalog, &fx, &location, "Ha_002.fits").await;
    rewrite_same_stat(&fx.root.join("Ha_002.fits"), b"rewritten bytesB");
    let before = asset_named(&catalog, &location, "Ha_002.fits").await;

    let operation = catalog.begin_scan(location.id, None).await.unwrap();
    catalog.watch_cancel(operation.id, Arc::new(AtomicBool::new(true)));
    let files: Vec<_> = NAMES.iter().map(|name| fx.scan_file(name)).collect();
    let root = DiskProbe.root_identity(&location).unwrap();
    let batch = ScanBatch { files, ..ScanBatch::default() };
    catalog.apply_scan_batch(operation.id, &root, &batch, group).await.unwrap();
    let after = asset_named(&catalog, &location, "Ha_002.fits").await;
    assert_eq!(after.availability, Availability::Unreadable, "an unread frame is not restored");
    assert_eq!(digest(&after), digest(&before));
}

#[tokio::test]
async fn a_verify_counts_an_unreadable_frame_it_hashes_once() {
    let fx = Fixture::new();
    let (catalog, location) = three_bound_frames(&fx).await;
    go_unreadable(&catalog, &fx, &location, "Ha_002.fits").await;
    rewrite_same_stat(&fx.root.join("Ha_002.fits"), b"rewritten bytesB");

    let finished = scan_whole(&catalog, &fx, &location, &NAMES, true).await;
    let progress = finished.progress;
    assert_eq!(
        (progress.rehash_total, progress.rehashed, progress.rehash_kept),
        (3, 3, 0),
        "counted once"
    );
    assert_all_match_disk(&catalog, &fx, &location).await;
}

// ---------------------------------------------------------------------------
// The restore invariant over every prior state, event, on-disk change and mount.
//
// A frame that holds a bound digest and whose stored item state is Missing,
// Unreadable or IdentityConflict becomes Available only with a digest the scan
// read from its current bytes; otherwise it keeps its state. The location going
// Offline between the finding and the return neither sets nor clears that hold.
// Each scan's rehash counts are also checked against what happened to each frame.
// The rounds before this table each found one more path around it.
// ---------------------------------------------------------------------------

const TARGET: &str = "Ha_001.fits";

#[derive(Clone, Copy, Debug)]
enum Prior {
    /// Available, holding its bound digest.
    Available,
    /// Owed by an interrupted verify that never reached it.
    Unverified,
    /// Read by an interrupted verify, which left the other frames owed: the run's
    /// keep stands only for these bytes (review round 5).
    ReadByRun,
    Missing,
    /// Denied to an ordinary scan's walker.
    Unreadable,
    /// Read by an interrupted verify, then denied to a scan that was canceled: the
    /// run's verification predates the read error (review round 3).
    UnreadableAfterRead,
    /// An ordinary scan recorded an identity conflict at its path.
    IdentityConflict,
}

#[derive(Clone, Copy, Debug)]
enum Event {
    /// A verify canceled before any read, then an ordinary scan.
    Cancel,
    /// A verify interrupted before it reached the frame, then a verify that finishes.
    Resume,
    /// A retry of the frame's own scope.
    Retry,
    /// An ordinary scan of the whole location.
    FullRescan,
    /// One verify that finishes.
    Verify,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum DiskChange {
    None,
    /// Other bytes of the same length, with the original mtime.
    SameLength,
    /// Longer bytes.
    Grew,
    /// Shorter bytes.
    Shrank,
    Deleted,
    /// Rewritten with the same stats, and denied to every walk of the event.
    Unreadable,
}

/// How the location went away between the prior state and the event. The event's
/// first batch remounts it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Mount {
    Mounted,
    /// Marked Offline, as the volume monitor does on an unmount.
    MarkedOffline,
    /// A scan lost the root (an Offline root issue over every frame) and failed,
    /// then the location was marked Offline.
    LostRoot,
}

#[derive(Clone, Copy)]
enum StepKind {
    Ordinary,
    Verify,
    RetryTarget,
}

struct Step {
    kind: StepKind,
    names: &'static [&'static str],
    /// Cancel before the first file is read.
    precancel: bool,
    finish: bool,
}

const OTHERS: [&str; 2] = ["Ha_002.fits", "Ha_003.fits"];

/// The target's bytes after a change of length: 30 and 7 bytes against 16.
const GREW: &[u8] = b"rewritten, and longer: bytes A";
const SHRANK: &[u8] = b"short A";

// shortcut: 8 matrix cases at a time keeps each test's open catalogs (and their
// file handles) bounded while other test binaries run; raise it if hosts allow.
const AT_ONCE: usize = 8;

fn denied(name: &str) -> ScanIssue {
    issue_at(name, Availability::Unreadable)
}

fn issue_at(name: &str, availability: Availability) -> ScanIssue {
    ScanIssue {
        relative_path: NativePath::from_path(Path::new(name)),
        reason: "access denied".into(),
        availability,
    }
}

/// One scan: the walk observes `names`, minus a deleted target and with a denied
/// target reported as an issue.
async fn run_step(
    catalog: &Catalog,
    fx: &Fixture,
    location: &Location,
    step: &Step,
    target_denied: bool,
) -> ScanOperation {
    let operation = match step.kind {
        StepKind::Ordinary => catalog.begin_scan(location.id, None).await.unwrap(),
        StepKind::Verify => catalog.begin_content_verify_scan(location.id, None).await.unwrap(),
        StepKind::RetryTarget => catalog
            .retry_scope(location.id, NativePath::from_path(Path::new(TARGET)))
            .await
            .unwrap(),
    };
    if step.precancel {
        catalog.watch_cancel(operation.id, Arc::new(AtomicBool::new(true)));
    }
    let mut files = Vec::new();
    let mut issues = Vec::new();
    for name in step.names {
        if *name == TARGET && target_denied {
            issues.push(denied(name));
        } else if fx.root.join(name).exists() {
            files.push(fx.scan_file(name));
        }
    }
    let root = DiskProbe.root_identity(location).unwrap();
    let batch = ScanBatch { files: files.clone(), issues: issues.clone(), ..ScanBatch::default() };
    catalog.apply_scan_batch(operation.id, &root, &batch, group).await.unwrap();
    if !step.finish {
        return catalog.abort_scan(operation.id, ScanState::Canceled, "canceled").await.unwrap();
    }
    let scope = match step.kind {
        StepKind::RetryTarget => NativePath::from_path(Path::new(TARGET)),
        _ => root_scope(),
    };
    let observation = ScanObservation {
        location_id: location.id,
        root_identity: root,
        incomplete_scopes: issues.iter().map(|issue| issue.relative_path.clone()).collect(),
        state: if issues.is_empty() { ScanState::Completed } else { ScanState::Partial },
        files,
        issues,
        complete_scopes: vec![scope],
        progress: ScanProgress::default(),
    };
    catalog
        .finish_scan(
            operation.id,
            &observation,
            |location| DiskProbe.root_identity(location),
            group,
        )
        .await
        .unwrap()
}

async fn set_prior(catalog: &Catalog, fx: &Fixture, location: &Location, prior: Prior) {
    match prior {
        Prior::Available => {}
        Prior::Unverified => {
            interrupted_verify(catalog, fx, location, &OTHERS).await;
        }
        Prior::ReadByRun => {
            interrupted_verify(catalog, fx, location, &[TARGET]).await;
        }
        Prior::Missing => {
            go_missing(catalog, fx, location, TARGET).await;
            std::fs::rename(fx.temp.path().join("aside").join(TARGET), fx.root.join(TARGET))
                .unwrap();
        }
        Prior::Unreadable => go_unreadable(catalog, fx, location, TARGET).await,
        Prior::UnreadableAfterRead => {
            interrupted_verify(catalog, fx, location, &[TARGET]).await;
            let step = Step {
                kind: StepKind::Ordinary,
                names: &[TARGET],
                precancel: false,
                finish: false,
            };
            run_step(catalog, fx, location, &step, true).await;
        }
        Prior::IdentityConflict => {
            let conflict = issue_at(TARGET, Availability::IdentityConflict);
            scan_with(catalog, fx, location, &OTHERS, vec![conflict], ScanState::Partial).await;
        }
    }
    let set = asset_named(catalog, location, TARGET).await;
    let expected = match prior {
        Prior::Available | Prior::Unverified | Prior::ReadByRun => Availability::Available,
        Prior::Missing => Availability::Missing,
        Prior::Unreadable | Prior::UnreadableAfterRead => Availability::Unreadable,
        Prior::IdentityConflict => Availability::IdentityConflict,
    };
    assert_eq!(set.availability, expected, "{prior:?}");
    assert!(digest(&set).is_some(), "{prior:?} keeps its bound digest");
    assert_eq!(set.verification_pending, matches!(prior, Prior::Unverified), "{prior:?}");
}

fn apply_change(fx: &Fixture, change: DiskChange) {
    let path = fx.root.join(TARGET);
    match change {
        DiskChange::None => {}
        DiskChange::SameLength | DiskChange::Unreadable => {
            rewrite_same_stat(&path, b"rewritten bytesA");
        }
        DiskChange::Grew => fx.write(TARGET, GREW),
        DiskChange::Shrank => fx.write(TARGET, SHRANK),
        DiskChange::Deleted => {
            let gone = fx.temp.path().join("gone");
            std::fs::create_dir_all(&gone).unwrap();
            std::fs::rename(&path, gone.join(TARGET)).unwrap();
        }
    }
}

/// After the event the file is readable again; a deleted one comes back with
/// other bytes of its length and its mtime.
fn recover(fx: &Fixture, change: DiskChange) {
    if change == DiskChange::Deleted {
        std::fs::rename(fx.temp.path().join("gone").join(TARGET), fx.root.join(TARGET)).unwrap();
        rewrite_same_stat(&fx.root.join(TARGET), b"returned bytes A");
    }
}

fn event_steps(event: Event) -> Vec<Step> {
    let all: &'static [&'static str] = &NAMES;
    let target: &'static [&'static str] = &[TARGET];
    match event {
        Event::Cancel => vec![
            Step { kind: StepKind::Verify, names: all, precancel: true, finish: false },
            Step { kind: StepKind::Ordinary, names: all, precancel: false, finish: true },
        ],
        Event::Resume => vec![
            Step { kind: StepKind::Verify, names: &OTHERS, precancel: false, finish: false },
            Step { kind: StepKind::Verify, names: all, precancel: false, finish: true },
        ],
        Event::Retry => {
            vec![Step {
                kind: StepKind::RetryTarget,
                names: target,
                precancel: false,
                finish: true,
            }]
        }
        Event::FullRescan => {
            vec![Step { kind: StepKind::Ordinary, names: all, precancel: false, finish: true }]
        }
        Event::Verify => {
            vec![Step { kind: StepKind::Verify, names: all, precancel: false, finish: true }]
        }
    }
}

/// The catalog's stored item state of a frame, which reads do not report while
/// its location is Offline.
async fn stored_state(fx: &Fixture, asset: &Asset) -> Availability {
    use sqlx::Connection;
    let options = sqlx::sqlite::SqliteConnectOptions::new().filename(&fx.db);
    let mut conn = sqlx::sqlite::SqliteConnection::connect_with(&options).await.unwrap();
    let text: String = sqlx::query_scalar("SELECT availability FROM assets WHERE id = ?1")
        .bind(asset.id.to_string())
        .fetch_one(&mut conn)
        .await
        .unwrap();
    conn.close().await.unwrap();
    serde_json::from_value(serde_json::Value::String(text)).unwrap()
}

fn holds(state: Availability) -> bool {
    matches!(
        state,
        Availability::Missing | Availability::Unreadable | Availability::IdentityConflict
    )
}

/// The test's own record of the restore hold: a finding sets it, a return to
/// Available clears it, and Offline (a location's absence) leaves it as it was.
/// It never trusts the catalog to keep the hold.
fn next_hold(held: bool, stored: Availability) -> bool {
    match stored {
        Availability::Available => false,
        state if holds(state) => true,
        _ => held,
    }
}

/// The invariant for one scan of the target: a held frame returns to Available
/// only with the digest of its bytes on disk.
fn invariant_breach(
    held: bool,
    after: &Asset,
    stored: Availability,
    disk: Option<&str>,
) -> Option<String> {
    let restored = held && stored == Availability::Available;
    if restored && (disk.is_none() || digest(after) != disk) {
        return Some(format!("held -> Available with digest {:?}; disk {disk:?}", digest(after)));
    }
    None
}

/// What one scan did with one frame of its scope, from the catalog before and
/// after it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Outcome {
    /// Its bytes were hashed: its verification time moved.
    Read,
    /// Still owed a rehash.
    Owed,
    /// Neither: in a verify that left nothing owed, a rehash the run kept.
    Settled,
}

fn outcome(before: &Asset, after: &Asset) -> Outcome {
    if after.last_verified_at != before.last_verified_at {
        Outcome::Read
    } else if after.verification_pending {
        Outcome::Owed
    } else {
        Outcome::Settled
    }
}

/// `(rehash_total, rehashed, rehash_kept)` as a pure function of the frames'
/// outcomes: each frame counts once, as owed-and-read, owed or kept.
fn expected_counts(outcomes: &[Outcome]) -> (u64, u64, u64) {
    let n = |wanted: Outcome| outcomes.iter().filter(|got| **got == wanted).count() as u64;
    (n(Outcome::Read) + n(Outcome::Owed), n(Outcome::Read), n(Outcome::Settled))
}

/// The counts one scan reported against its frames' outcomes. Every read counts
/// once and no read frame counts as kept. A verify that finished with every
/// frame on disk and readable leaves nothing unaccounted, so its counts are
/// exactly `expected_counts`.
fn count_breach(
    step: &Step,
    status: &ScanOperation,
    outcomes: &[Outcome],
    exact: bool,
) -> Option<String> {
    let progress = &status.progress;
    let got = (progress.rehash_total, progress.rehashed, progress.rehash_kept);
    let expected = expected_counts(outcomes);
    let in_scope = outcomes.len() as u64;
    if progress.rehashed != expected.1 || progress.rehash_kept + progress.rehashed > in_scope {
        return Some(format!("counts {got:?} for outcomes {outcomes:?}"));
    }
    let finished_verify = matches!(step.kind, StepKind::Verify) && step.finish;
    if finished_verify && exact && got != expected {
        return Some(format!("counts {got:?}, expected {expected:?} for outcomes {outcomes:?}"));
    }
    None
}

async fn unmount(catalog: &Catalog, location: &Location, mount: Mount) {
    if mount == Mount::LostRoot {
        let operation = catalog.begin_scan(location.id, None).await.unwrap();
        let root = DiskProbe.root_identity(location).unwrap();
        let lost = ScanIssue {
            relative_path: root_scope(),
            reason: "location root became unavailable during the scan".into(),
            availability: Availability::Offline,
        };
        let batch = ScanBatch { issues: vec![lost], ..ScanBatch::default() };
        catalog.apply_scan_batch(operation.id, &root, &batch, group).await.unwrap();
        catalog.abort_scan(operation.id, ScanState::Failed, "root lost").await.unwrap();
    }
    if mount != Mount::Mounted {
        let offline = catalog
            .mark_location_unavailable(location.id, Availability::Offline, "unmounted")
            .await
            .unwrap();
        assert_eq!(offline.availability, Availability::Offline);
    }
}

async fn frames_named(catalog: &Catalog, location: &Location, names: &[&str]) -> Vec<Asset> {
    let assets = catalog.location_assets(location.id).await.unwrap();
    names.iter().map(|name| by_name(&assets, name).clone()).collect()
}

async fn one_case(mount: Mount, prior: Prior, event: Event, change: DiskChange) -> Vec<String> {
    let fx = Fixture::new();
    let (catalog, location) = three_bound_frames(&fx).await;
    set_prior(&catalog, &fx, &location, prior).await;
    apply_change(&fx, change);
    let target = asset_named(&catalog, &location, TARGET).await;
    let mut held = holds(stored_state(&fx, &target).await);
    unmount(&catalog, &location, mount).await;
    let mut breaches = Vec::new();
    let case = format!("{mount:?}/{prior:?}/{event:?}/{change:?}");
    let steps = event_steps(event);
    let recovery = Step { kind: StepKind::Ordinary, names: &NAMES, precancel: false, finish: true };
    for (index, step) in steps.iter().chain(std::iter::once(&recovery)).enumerate() {
        let recovering = index == steps.len();
        if recovering {
            recover(&fx, change);
        }
        let denied_now = change == DiskChange::Unreadable && !recovering;
        let scope: &[&str] = match step.kind {
            StepKind::RetryTarget => &[TARGET],
            _ => &NAMES,
        };
        let before = frames_named(&catalog, &location, scope).await;
        let status = run_step(&catalog, &fx, &location, step, denied_now).await;
        let after_all = frames_named(&catalog, &location, scope).await;
        let after = asset_named(&catalog, &location, TARGET).await;
        let stored = stored_state(&fx, &after).await;
        let path = fx.root.join(TARGET);
        let disk = (path.exists() && !denied_now).then(|| sha_of(&path));
        let covered = step.names.contains(&TARGET);
        if let Some(breach) = invariant_breach(held, &after, stored, disk.as_deref()) {
            breaches.push(format!("{case} step {index}: {breach}"));
        }
        held = next_hold(held, stored);
        if step.finish && covered && disk.is_none() && stored == Availability::Available {
            breaches.push(format!("{case} step {index}: an unobserved file stays Available"));
        }
        let outcomes: Vec<Outcome> =
            before.iter().zip(&after_all).map(|(before, after)| outcome(before, after)).collect();
        if let Some(breach) = count_breach(step, &status, &outcomes, disk.is_some()) {
            breaches.push(format!("{case} step {index}: {breach}"));
        }
    }
    breaches
}

#[tokio::test]
async fn a_frame_read_by_the_run_then_denied_to_a_canceled_scan_is_read_again_on_return() {
    let fx = Fixture::new();
    let (catalog, location) = three_bound_frames(&fx).await;
    set_prior(&catalog, &fx, &location, Prior::UnreadableAfterRead).await;
    fx.write(TARGET, b"rewritten, and longer: bytes A");

    scan_whole(&catalog, &fx, &location, &NAMES, false).await;
    assert_all_match_disk(&catalog, &fx, &location).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "PR-justified: the full 210-case matrix, about 25 s each; nightly (heavy.yml), the queue runs representative_cases_keep_the_restore_invariant_in_every_mount"]
async fn no_scan_restores_a_digest_bound_frame_without_reading_its_current_bytes() {
    matrix(Mount::Mounted).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "PR-justified: the full 210-case matrix, about 25 s each; nightly (heavy.yml), the queue runs representative_cases_keep_the_restore_invariant_in_every_mount"]
async fn no_scan_restores_a_held_frame_of_a_location_marked_offline_without_a_read() {
    matrix(Mount::MarkedOffline).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "PR-justified: the full 210-case matrix, about 25 s each; nightly (heavy.yml), the queue runs representative_cases_keep_the_restore_invariant_in_every_mount"]
async fn no_scan_restores_a_held_frame_of_a_location_that_lost_its_root_without_a_read() {
    matrix(Mount::LostRoot).await;
}

/// Ten cases of the matrix per mount. Every prior state, event and on-disk
/// change appears at least once, with an unchanged file, same-length edits
/// (stats kept, bytes changed), a retry, a deleted file and a denied one.
const REPRESENTATIVE_CASES: [(Prior, Event, DiskChange); 10] = [
    (Prior::Available, Event::Verify, DiskChange::SameLength),
    (Prior::Unverified, Event::Resume, DiskChange::Grew),
    (Prior::ReadByRun, Event::Retry, DiskChange::Shrank),
    (Prior::Missing, Event::FullRescan, DiskChange::Deleted),
    (Prior::Unreadable, Event::Cancel, DiskChange::Unreadable),
    (Prior::Unreadable, Event::FullRescan, DiskChange::SameLength),
    (Prior::Unreadable, Event::Verify, DiskChange::None),
    (Prior::UnreadableAfterRead, Event::Resume, DiskChange::None),
    (Prior::IdentityConflict, Event::FullRescan, DiskChange::SameLength),
    (Prior::Available, Event::Retry, DiskChange::None),
];

/// The matrix's invariant and counts, over [`REPRESENTATIVE_CASES`] in each of
/// the three mounts. The cases have their own catalogs and folders, so they run
/// concurrently, at most [`AT_ONCE`] at a time.
// PR-justified: 30 real catalogs, each migrated, scanned and verified several
// times (about 3.7 s, eight at a time); a smaller set missed the `Unreadable` hold in a forced fault.
#[tokio::test(flavor = "multi_thread")]
async fn representative_cases_keep_the_restore_invariant_in_every_mount() {
    let mut running = tokio::task::JoinSet::new();
    let mut breaches = Vec::new();
    for mount in [Mount::Mounted, Mount::MarkedOffline, Mount::LostRoot] {
        for (prior, event, change) in REPRESENTATIVE_CASES {
            if running.len() == AT_ONCE {
                breaches.extend(running.join_next().await.unwrap().unwrap());
            }
            running.spawn(one_case(mount, prior, event, change));
        }
    }
    while let Some(case) = running.join_next().await {
        breaches.extend(case.unwrap());
    }
    breaches.sort();
    assert!(breaches.is_empty(), "{} breaches:\n{}", breaches.len(), breaches.join("\n"));
}

/// 7 prior states x 5 events x 6 on-disk changes for one mount: 210 cases, with
/// the invariant and the counts checked after every scan of every case. Each
/// case has its own catalog and folder, so they run concurrently.
async fn matrix(mount: Mount) {
    let priors = [
        Prior::Available,
        Prior::Unverified,
        Prior::ReadByRun,
        Prior::Missing,
        Prior::Unreadable,
        Prior::UnreadableAfterRead,
        Prior::IdentityConflict,
    ];
    let events = [Event::Cancel, Event::Resume, Event::Retry, Event::FullRescan, Event::Verify];
    let changes = [
        DiskChange::None,
        DiskChange::SameLength,
        DiskChange::Grew,
        DiskChange::Shrank,
        DiskChange::Deleted,
        DiskChange::Unreadable,
    ];
    let mut running = tokio::task::JoinSet::new();
    let mut cases = 0;
    let mut breaches = Vec::new();
    for prior in priors {
        for event in events {
            for change in changes {
                if running.len() == AT_ONCE {
                    breaches.extend(running.join_next().await.unwrap().unwrap());
                }
                running.spawn(one_case(mount, prior, event, change));
                cases += 1;
            }
        }
    }
    while let Some(case) = running.join_next().await {
        breaches.extend(case.unwrap());
    }
    assert_eq!(cases, 210);
    breaches.sort();
    assert!(breaches.is_empty(), "{} breaches:\n{}", breaches.len(), breaches.join("\n"));
}

/// Review round 4, probe 1: a read error on a digest-bound frame, then the
/// location goes Offline and the file is rewritten without changing its stats.
#[tokio::test]
async fn an_unreadable_frame_of_a_remounted_location_is_read_before_it_returns() {
    let fx = Fixture::new();
    let (catalog, location) = three_bound_frames(&fx).await;
    go_unreadable(&catalog, &fx, &location, TARGET).await;
    unmount(&catalog, &location, Mount::MarkedOffline).await;
    rewrite_same_stat(&fx.root.join(TARGET), b"rewritten bytesA");

    scan_whole(&catalog, &fx, &location, &NAMES, false).await;
    assert_all_match_disk(&catalog, &fx, &location).await;
}

/// Review round 4, probe 2: the round-3 sequence, then the location goes Offline
/// and the file changes length.
#[tokio::test]
async fn a_frame_read_by_the_run_then_denied_is_read_again_after_a_remount() {
    let fx = Fixture::new();
    let (catalog, location) = three_bound_frames(&fx).await;
    set_prior(&catalog, &fx, &location, Prior::UnreadableAfterRead).await;
    unmount(&catalog, &location, Mount::MarkedOffline).await;
    fx.write(TARGET, b"rewritten, and longer: bytes A");

    scan_whole(&catalog, &fx, &location, &NAMES, false).await;
    assert_all_match_disk(&catalog, &fx, &location).await;
}

/// Review round 4, probe 3: a frame the run verified, then found unreadable, is
/// read by the resumed verify and so is not also counted as kept.
#[tokio::test]
async fn a_resumed_verify_never_counts_a_frame_it_reads_as_kept() {
    let fx = Fixture::new();
    let (catalog, location) = three_bound_frames(&fx).await;
    set_prior(&catalog, &fx, &location, Prior::UnreadableAfterRead).await;
    rewrite_same_stat(&fx.root.join(TARGET), b"rewritten bytesA");

    let finished = scan_whole(&catalog, &fx, &location, &NAMES, true).await;
    let progress = finished.progress;
    assert_eq!((progress.rehash_total, progress.rehashed, progress.rehash_kept), (3, 3, 0));
    assert_all_match_disk(&catalog, &fx, &location).await;
}

/// Review round 5: an interrupted verify read the target, the location went
/// Offline and the target grew. The resumed verify reads it again, so the run
/// keeps no hash of it: `(3, 3, 0)`, not `(2, 2, 1)`.
#[tokio::test]
async fn a_resumed_verify_reads_a_kept_frame_whose_length_grew_while_offline() {
    let counts = resumed_verify_counts(Prior::ReadByRun, Mount::MarkedOffline, Some(GREW)).await;
    assert_eq!(counts, (3, 3, 0));
}

/// One interrupted verify (`prior`), the location unmounted as `mount`, the
/// target rewritten while away (`None` leaves it alone), then a verify that
/// finishes. Returns its `(rehash_total, rehashed, rehash_kept)`.
async fn resumed_verify_counts(
    prior: Prior,
    mount: Mount,
    bytes: Option<&[u8]>,
) -> (u64, u64, u64) {
    let fx = Fixture::new();
    let (catalog, location) = three_bound_frames(&fx).await;
    set_prior(&catalog, &fx, &location, prior).await;
    unmount(&catalog, &location, mount).await;
    if let Some(bytes) = bytes {
        fx.write(TARGET, bytes);
    }
    let finished = scan_whole(&catalog, &fx, &location, &NAMES, true).await;
    assert_all_match_disk(&catalog, &fx, &location).await;
    let target = asset_named(&catalog, &location, TARGET).await;
    assert_eq!(target.availability, Availability::Available);
    assert!(!target.verification_pending);
    let progress = finished.progress;
    (progress.rehash_total, progress.rehashed, progress.rehash_kept)
}

/// The resumed verify's counts for every cell of what the run held for the
/// target x how its length changed while away x how the location went away.
/// A hash the run completed is kept only for unchanged bytes; a frame whose
/// length changed is one of the remaining files, owed and read once (LIB-FR-19,
/// LIB-AC-20). Unchanged bytes keep their hash across the remount (LIB-FR-19).
#[tokio::test(flavor = "multi_thread")]
async fn a_resumed_verify_counts_every_length_change_while_away() {
    let lengths: [(&str, Option<&[u8]>); 3] =
        [("Same", None), ("Grew", Some(GREW)), ("Shrank", Some(SHRANK))];
    let mounts = [Mount::Mounted, Mount::MarkedOffline, Mount::LostRoot];
    let mut cells = 0;
    let mut wrong = Vec::new();
    for prior in [Prior::ReadByRun, Prior::Unverified] {
        for (length, bytes) in lengths {
            for mount in mounts {
                let expected = match (prior, bytes) {
                    // The target's completed hash stands; the two others are read.
                    (Prior::ReadByRun, None) => (2, 2, 1),
                    // Its bytes changed: all three are owed and read.
                    (Prior::ReadByRun, Some(_)) => (3, 3, 0),
                    // The target was never read: it is owed, the others kept.
                    (_, _) => (1, 1, 2),
                };
                let got = resumed_verify_counts(prior, mount, bytes).await;
                if got != expected {
                    wrong.push(format!("{prior:?}/{length}/{mount:?}: {got:?} != {expected:?}"));
                }
                cells += 1;
            }
        }
    }
    assert_eq!(cells, 18);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

// ---------------------------------------------------------------------------
// Cross-frame keeps (review round 6): an interrupted verify read A (the target)
// and B, then A changed while the location was away. Whatever happened to A, the
// resumed verify keeps B's completed hash and counts it kept: a keep is revoked
// only for the frame whose own observation changed.
// ---------------------------------------------------------------------------

/// The unchanged frame the interrupted verify also read.
const B: &str = "Ha_002.fits";

#[derive(Clone, Copy, Debug, PartialEq)]
enum AChange {
    None,
    Grew,
    Shrank,
    /// Other bytes with the original stats.
    Rewritten,
    Deleted,
    /// Moved to the Trash, then put back unchanged.
    TrashedBack,
    /// Moved to the Trash, then put back with longer bytes (review round 6).
    TrashedBackGrew,
}

/// The fixture's stand-in for the OS Trash: same volume, outside the location.
fn trash_bin(fx: &Fixture) -> std::path::PathBuf {
    let bin = fx.temp.path().join("Trash");
    std::fs::create_dir_all(&bin).unwrap();
    bin
}

/// Move the target to the Trash and record it Trashed, as the storage custody does.
async fn trash_target(catalog: &Catalog, fx: &Fixture, target: &Asset) {
    let source = fx.root.join(TARGET);
    let sha256 = sha_of(&source);
    std::fs::rename(&source, trash_bin(fx).join(TARGET)).unwrap();
    let frame = TrashedFrame { asset_id: target.id, sha256 };
    catalog.record_trashed(uuid::Uuid::new_v4(), &[frame]).await.unwrap();
    assert_eq!(catalog.asset(target.id).await.unwrap().availability, Availability::Trashed);
}

/// The resumed verify's counts after `change` to A while the location was away
/// as `mount`. Asserts B kept its completed hash and A's own outcome.
async fn cross_frame_counts(mount: Mount, change: AChange) -> (u64, u64, u64) {
    let fx = Fixture::new();
    let (catalog, location) = three_bound_frames(&fx).await;
    interrupted_verify(&catalog, &fx, &location, &[TARGET, B]).await;
    let target = asset_named(&catalog, &location, TARGET).await;
    let b_before = asset_named(&catalog, &location, B).await;
    assert!(!target.verification_pending && !b_before.verification_pending);
    if matches!(change, AChange::TrashedBack | AChange::TrashedBackGrew) {
        trash_target(&catalog, &fx, &target).await;
    }
    unmount(&catalog, &location, mount).await;
    change_a(&fx, change);
    let names: &[&str] = if change == AChange::Deleted { &OTHERS } else { &NAMES };
    let finished = scan_whole(&catalog, &fx, &location, names, true).await;
    let case = format!("{mount:?}/{change:?}");
    let b_after = asset_named(&catalog, &location, B).await;
    assert_eq!(b_after.last_verified_at, b_before.last_verified_at, "{case}: B was read");
    assert!(!b_after.verification_pending, "{case}: B left owed");
    assert_eq!(digest(&b_after), Some(sha_of(&fx.root.join(B)).as_str()), "{case}");
    let a_after = catalog.asset(target.id).await.unwrap();
    assert_a_outcome(&fx, &case, change, &target, &a_after);
    let progress = finished.progress;
    (progress.rehash_total, progress.rehashed, progress.rehash_kept)
}

fn change_a(fx: &Fixture, change: AChange) {
    let path = fx.root.join(TARGET);
    match change {
        AChange::None => {}
        AChange::Grew => fx.write(TARGET, GREW),
        AChange::Shrank => fx.write(TARGET, SHRANK),
        AChange::Rewritten => rewrite_same_stat(&path, b"rewritten bytesA"),
        AChange::Deleted => std::fs::remove_file(&path).unwrap(),
        AChange::TrashedBack => std::fs::rename(trash_bin(fx).join(TARGET), &path).unwrap(),
        AChange::TrashedBackGrew => {
            std::fs::rename(trash_bin(fx).join(TARGET), &path).unwrap();
            fx.write(TARGET, GREW);
        }
    }
}

/// A is read exactly when its own observation changed or it came back from the
/// Trash, and then holds the digest of its bytes on disk.
fn assert_a_outcome(fx: &Fixture, case: &str, change: AChange, before: &Asset, after: &Asset) {
    let read = after.last_verified_at != before.last_verified_at;
    let reads_a = matches!(
        change,
        AChange::Grew | AChange::Shrank | AChange::TrashedBack | AChange::TrashedBackGrew
    );
    assert_eq!(read, reads_a, "{case}: A read");
    if reads_a {
        assert_eq!(after.availability, Availability::Available, "{case}");
        assert_eq!(digest(after), Some(sha_of(&fx.root.join(TARGET)).as_str()), "{case}");
        assert!(!after.verification_pending, "{case}");
    }
}

/// Review round 6: A put back from the Trash with longer bytes while the location
/// was Offline is read on its return; B's keep stands: `(2, 2, 1)`, not `(2, 2, 0)`.
#[tokio::test]
async fn a_frame_put_back_from_the_trash_never_takes_another_frames_keep() {
    let counts = cross_frame_counts(Mount::MarkedOffline, AChange::TrashedBackGrew).await;
    assert_eq!(counts, (2, 2, 1));
}

/// Every change kind on A x every way the location went away: B's keep and its
/// count are preserved, and A counts once, as read or as kept.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_to_one_frame_never_moves_another_frames_keep() {
    let changes = [
        AChange::None,
        AChange::Grew,
        AChange::Shrank,
        AChange::Rewritten,
        AChange::Deleted,
        AChange::TrashedBack,
        AChange::TrashedBackGrew,
    ];
    let mut cells = tokio::task::JoinSet::new();
    for change in changes {
        for mount in [Mount::Mounted, Mount::MarkedOffline, Mount::LostRoot] {
            cells.spawn(async move { (mount, change, cross_frame_counts(mount, change).await) });
        }
    }
    let mut wrong = Vec::new();
    let mut count = 0;
    while let Some(cell) = cells.join_next().await {
        let (mount, change, got) = cell.unwrap();
        let expected = match change {
            // C is read; A and B keep the run's hashes. A rewrite that keeps its
            // stats is not observed (as for any keep).
            AChange::None | AChange::Rewritten => (1, 1, 2),
            // A deleted after the arm counted it kept ends the scan Missing, so
            // it leaves the counts (S1 in `content_verify_model.rs`): C read, B
            // kept.
            AChange::Deleted => (1, 1, 1),
            // A and C are read; B keeps its hash.
            _ => (2, 2, 1),
        };
        if got != expected {
            wrong.push(format!("{mount:?}/{change:?}: {got:?} != {expected:?}"));
        }
        count += 1;
    }
    assert_eq!(count, 21);
    wrong.sort();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

// ---------------------------------------------------------------------------
// Review round 7: A is trashed and put back after the resumed verify armed, so
// the arm had already counted it. Its read counts it once, as owed, whether the
// arm counted it kept or owed. `content_verify_model.rs` checks every sequence
// of up to five operations; these are the reviewer's cases as named probes.
// ---------------------------------------------------------------------------

/// An interrupted verify reads `read_first`; the resumed verify arms, then A is
/// trashed and put back with `bytes` (`None` leaves them) before its one batch.
/// Returns the resumed verify's counts, after checking A was read and B kept.
async fn trashed_after_the_arm(read_first: &[&str], bytes: Option<&[u8]>) -> (u64, u64, u64) {
    let fx = Fixture::new();
    let (catalog, location) = three_bound_frames(&fx).await;
    interrupted_verify(&catalog, &fx, &location, read_first).await;
    let b_before = asset_named(&catalog, &location, B).await;
    let operation = catalog.begin_content_verify_scan(location.id, None).await.unwrap();
    let target = asset_named(&catalog, &location, TARGET).await;
    trash_target(&catalog, &fx, &target).await;
    std::fs::rename(trash_bin(&fx).join(TARGET), fx.root.join(TARGET)).unwrap();
    if let Some(bytes) = bytes {
        fx.write(TARGET, bytes);
    }
    let files: Vec<_> = NAMES.iter().map(|name| fx.scan_file(name)).collect();
    let root = DiskProbe.root_identity(&location).unwrap();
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
    let check = |location: &Location| DiskProbe.root_identity(location);
    let finished = catalog.finish_scan(operation.id, &observation, check, group).await.unwrap();
    assert_all_match_disk(&catalog, &fx, &location).await;
    let a_after = catalog.asset(target.id).await.unwrap();
    assert_ne!(a_after.last_verified_at, target.last_verified_at, "A is read");
    if read_first.contains(&B) {
        let b_after = asset_named(&catalog, &location, B).await;
        assert_eq!(b_after.last_verified_at, b_before.last_verified_at, "B keeps its hash");
    }
    let progress = finished.progress;
    (progress.rehash_total, progress.rehashed, progress.rehash_kept)
}

/// Review round 7: the arm kept A and B, then A was trashed and put back longer.
/// A's revoked keep and its read are one owed frame: `(2, 2, 1)`, not `(3, 2, 1)`.
#[tokio::test]
async fn a_kept_frame_trashed_after_the_arm_and_put_back_longer_counts_once() {
    assert_eq!(trashed_after_the_arm(&[TARGET, B], Some(GREW)).await, (2, 2, 1));
}

/// The same with A put back unchanged: it is read, so it is not also kept.
#[tokio::test]
async fn a_kept_frame_trashed_after_the_arm_and_put_back_unchanged_is_not_also_kept() {
    assert_eq!(trashed_after_the_arm(&[TARGET, B], None).await, (2, 2, 1));
}

/// The other side of the arm: it counted A owed, the Trash cleared A's pending
/// mark, and A came back longer. Its read settles that owed frame once.
#[tokio::test]
async fn an_owed_frame_trashed_after_the_arm_counts_once() {
    assert_eq!(trashed_after_the_arm(&[B], Some(GREW)).await, (2, 2, 1));
}

// ---------------------------------------------------------------------------
// Review round 8: an interrupted verify left only C to hash, C was trashed, the
// location went away, and a verify resumed and finished. Trashing the remaining
// file does not finish the run: no scan reached its end, so the resume keeps
// every completed hash and has nothing left to read (LIB-FR-19, LIB-AC-20).
// ---------------------------------------------------------------------------

/// The frame left to hash, then trashed.
const C: &str = "Ha_003.fits";

/// Every way the location went away: A and B keep their completed hashes, are
/// not read again, and the resume counts `(0, 0, 2)`.
#[tokio::test]
async fn trashing_the_last_remaining_frame_does_not_restart_the_run() {
    let mut wrong = Vec::new();
    for mount in [Mount::Mounted, Mount::MarkedOffline, Mount::LostRoot] {
        let fx = Fixture::new();
        let (catalog, location) = three_bound_frames(&fx).await;
        interrupted_verify(&catalog, &fx, &location, &[TARGET, B]).await;
        let before = frames_named(&catalog, &location, &[TARGET, B]).await;
        let c = asset_named(&catalog, &location, C).await;
        assert!(c.verification_pending, "C is the remaining file");
        let sha256 = sha_of(&fx.root.join(C));
        std::fs::rename(fx.root.join(C), trash_bin(&fx).join(C)).unwrap();
        let frame = TrashedFrame { asset_id: c.id, sha256 };
        catalog.record_trashed(uuid::Uuid::new_v4(), &[frame]).await.unwrap();
        unmount(&catalog, &location, mount).await;
        let finished = scan_whole(&catalog, &fx, &location, &[TARGET, B], true).await;
        let progress = finished.progress;
        let counts = (progress.rehash_total, progress.rehashed, progress.rehash_kept);
        if counts != (0, 0, 2) {
            wrong.push(format!("{mount:?}: {counts:?} != (0, 0, 2)"));
        }
        let after = frames_named(&catalog, &location, &[TARGET, B]).await;
        for (before, after) in before.iter().zip(&after) {
            if after.last_verified_at != before.last_verified_at {
                wrong.push(format!("{mount:?}: {} was read again", before.id));
            }
        }
        let c = catalog.asset(c.id).await.unwrap();
        assert_eq!(c.availability, Availability::Trashed, "{mount:?}");
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// An interrupted verify that read every frame before it was canceled leaves no
/// remaining file: the resume reads nothing and keeps all three, `(0, 0, 3)`.
#[tokio::test]
async fn a_resume_after_every_frame_was_read_keeps_every_hash() {
    let fx = Fixture::new();
    let (catalog, location) = three_bound_frames(&fx).await;
    interrupted_verify(&catalog, &fx, &location, &NAMES).await;
    let before = frames_named(&catalog, &location, &NAMES).await;
    let finished = scan_whole(&catalog, &fx, &location, &NAMES, true).await;
    let progress = finished.progress;
    assert_eq!((progress.rehash_total, progress.rehashed, progress.rehash_kept), (0, 0, 3));
    let after = frames_named(&catalog, &location, &NAMES).await;
    for (before, after) in before.iter().zip(&after) {
        assert_eq!(after.last_verified_at, before.last_verified_at, "{}", before.id);
    }
}

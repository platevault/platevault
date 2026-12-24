// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

/// Replace a fixture's bytes in place with equal length and its original mtime.
fn rewrite_same_stat(fx: &Fixture, name: &str, bytes: &[u8]) {
    rewrite_path_same_stat(&fx.root.join(name), bytes);
}

#[tokio::test]
async fn terminal_pass_reuses_batch_proof_and_reads_each_decided_frame_once_per_scan() {
    let fx = Fixture::new();
    fx.write("Ha_001.fits", b"reviewed bytes A");
    fx.write("Ha_002.fits", b"second frame");
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    let names = ["Ha_001.fits", "Ha_002.fits"];
    scan(&catalog, &fx, &location, &names).await;
    let assets = catalog.location_assets(location.id).await.unwrap();
    let reviewed = by_name(&assets, "Ha_001.fits").clone();
    catalog.set_quality(&[expected(&reviewed)], Quality::Usable, DiskProbe).await.unwrap();

    let operation = catalog.begin_scan(location.id, None).await.unwrap();
    let root = DiskProbe.root_identity(&location).unwrap();
    let files: Vec<ScanFile> = names.iter().map(|name| fx.scan_file(name)).collect();
    let denied = ScanIssue {
        relative_path: NativePath::from_path(Path::new("night9")),
        reason: "listing interrupted".into(),
        availability: Availability::Unreadable,
    };
    let batch = ScanBatch {
        files: files.clone(),
        issues: vec![denied.clone()],
        progress: ScanProgress::default(),
    };
    catalog.apply_scan_batch(operation.id, &root, &batch, group).await.unwrap();
    let proven = catalog.asset(reviewed.id).await.unwrap();
    assert_eq!(proven.applicable_quality(), ApplicableQuality::Usable, "batch rehash matched");

    // The bytes change after the batch proved them. A terminal pass that read
    // the reviewed frame a second time would see the replacement now.
    rewrite_same_stat(&fx, "Ha_001.fits", b"replaced bytes B");
    let observation = ScanObservation {
        location_id: location.id,
        root_identity: root,
        files,
        issues: vec![denied.clone()],
        complete_scopes: vec![root_scope()],
        incomplete_scopes: vec![denied.relative_path.clone()],
        progress: ScanProgress::default(),
        state: ScanState::Partial,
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
    assert_eq!(finished.state, ScanState::Partial);
    let recorded =
        finished.issues.iter().filter(|issue| issue.relative_path == denied.relative_path);
    assert_eq!(recorded.count(), 1, "a batch issue is recorded once: {finished:?}");
    let kept = catalog.asset(reviewed.id).await.unwrap();
    assert_eq!(kept.fingerprint, proven.fingerprint, "the terminal pass did not re-read it");
    assert_eq!(kept.observation_revision, proven.observation_revision);
    assert_eq!(kept.applicable_quality(), ApplicableQuality::Usable);

    // The next scan reads the frame once again and sees the replacement.
    scan(&catalog, &fx, &location, &names).await;
    let rescanned = catalog.asset(reviewed.id).await.unwrap();
    assert_eq!(
        rescanned.applicable_quality(),
        ApplicableQuality::ChangedContent { previous: Quality::Usable }
    );
}

#[tokio::test]
async fn decided_frames_stay_verification_pending_until_their_rehash_finishes() {
    let fx = Fixture::new();
    fx.write("Ha_001.fits", b"reviewed frame");
    fx.write("Ha_002.fits", b"other frame");
    let before = tree(&fx.root);
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    let names = ["Ha_001.fits", "Ha_002.fits"];
    scan(&catalog, &fx, &location, &names).await;
    let assets = catalog.location_assets(location.id).await.unwrap();
    let reviewed = by_name(&assets, "Ha_001.fits").clone();
    catalog.set_quality(&[expected(&reviewed)], Quality::Usable, DiskProbe).await.unwrap();
    let session = catalog.list_sessions(&SessionQuery::default()).await.unwrap()[0].session.clone();
    let saved = catalog.save_target(&target("NGC 7000", "ngc 7000"), None).await.unwrap();
    catalog.associate_target(&[expected_session(&session)], saved.candidate.id).await.unwrap();
    let usable =
        |coverage: &platevault_model::TargetCoverage| coverage_sum(coverage, |c| c.usable_seconds);
    let settled = catalog.target_coverage(saved.candidate.id).await.unwrap();
    assert!((usable(&settled) - 300.0).abs() < 1e-9 && !settled.provisional, "{settled:?}");

    // A readable rescan has begun but has not rehashed the reviewed frame yet.
    let operation = catalog.begin_scan(location.id, None).await.unwrap();
    let root = DiskProbe.root_identity(&location).unwrap();
    let first = ScanBatch { files: vec![fx.scan_file("Ha_002.fits")], ..ScanBatch::default() };
    catalog.apply_scan_batch(operation.id, &root, &first, group).await.unwrap();
    let pending = |asset: &Asset| {
        asset.applicable_quality()
            == ApplicableQuality::VerificationPending { previous: Quality::Usable }
            && asset.quality == Quality::Usable
    };
    let counted = |coverage: &platevault_model::TargetCoverage| {
        coverage.contributions.iter().map(|c| c.verification_pending).sum::<u64>()
    };
    assert!(pending(&catalog.asset(reviewed.id).await.unwrap()));
    let coverage = catalog.target_coverage(saved.candidate.id).await.unwrap();
    assert!(usable(&coverage).abs() < 1e-9 && coverage.provisional, "{coverage:?}");
    assert_eq!(counted(&coverage), 1, "coverage reports the pending frame");

    // Canceling before the rehash leaves it pending, across a restart too.
    catalog.abort_scan(operation.id, ScanState::Canceled, "canceled by user").await.unwrap();
    catalog.close().await.unwrap();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    assert!(pending(&catalog.asset(reviewed.id).await.unwrap()));
    assert!(catalog.target_coverage(saved.candidate.id).await.unwrap().provisional);

    // A failed rehash (the bytes no longer match the observed stats) stays pending.
    let operation = catalog.begin_scan(location.id, None).await.unwrap();
    let mut stale = fx.scan_file("Ha_001.fits");
    stale.fingerprint.modified_ns += 1;
    let files = vec![stale, fx.scan_file("Ha_002.fits")];
    let batch = ScanBatch { files: files.clone(), ..ScanBatch::default() };
    catalog.apply_scan_batch(operation.id, &root, &batch, group).await.unwrap();
    let observation = ScanObservation {
        location_id: location.id,
        root_identity: root.clone(),
        files,
        issues: Vec::new(),
        complete_scopes: vec![root_scope()],
        incomplete_scopes: Vec::new(),
        progress: ScanProgress::default(),
        state: ScanState::Completed,
    };
    let failed = catalog
        .finish_scan(
            operation.id,
            &observation,
            |location| DiskProbe.root_identity(location),
            group,
        )
        .await
        .unwrap();
    assert_eq!(failed.state, ScanState::Partial);
    assert!(pending(&catalog.asset(reviewed.id).await.unwrap()));
    let coverage = catalog.target_coverage(saved.candidate.id).await.unwrap();
    assert!(usable(&coverage).abs() < 1e-9 && coverage.provisional, "{coverage:?}");
    assert_eq!(counted(&coverage), 1);

    // A rescan whose rehash finishes makes the decision applicable again.
    scan(&catalog, &fx, &location, &names).await;
    let verified = catalog.asset(reviewed.id).await.unwrap();
    assert_eq!(verified.applicable_quality(), ApplicableQuality::Usable);
    let coverage = catalog.target_coverage(saved.candidate.id).await.unwrap();
    assert!((usable(&coverage) - 300.0).abs() < 1e-9 && !coverage.provisional, "{coverage:?}");
    assert_eq!(tree(&fx.root), before, "sources unchanged");
}

/// D19, FR-017: a total counts each decision as of its last completed
/// verification, at review or a readable rescan, and labels the oldest such time
/// it relies on. Reading the total starts no rehash; drifted and pending items
/// stay outside it and outside its label.
#[tokio::test]
async fn coverage_counts_decisions_as_of_their_last_verification_and_reading_rehashes_nothing() {
    let fx = Fixture::new();
    let names = ["Ha_001.fits", "Ha_002.fits"];
    fx.write(names[0], b"reviewed frame A");
    fx.write(names[1], b"reviewed frame B");
    let before = tree(&fx.root);
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &location, &names).await;
    let assets = catalog.location_assets(location.id).await.unwrap();
    assert!(assets.iter().all(|asset| asset.last_verified_at.is_none()), "indexing hashes nothing");
    let session = catalog.list_sessions(&SessionQuery::default()).await.unwrap()[0].session.clone();
    let saved = catalog.save_target(&target("NGC 7000", "ngc 7000"), None).await.unwrap();
    catalog.associate_target(&[expected_session(&session)], saved.candidate.id).await.unwrap();
    let mut decided: Vec<Asset> = Vec::new();
    for name in names {
        let asset = expected(by_name(&assets, name));
        decided.extend(catalog.set_quality(&[asset], Quality::Usable, DiskProbe).await.unwrap());
    }
    let reviewed_at: Vec<String> = decided
        .iter()
        .map(|asset| asset.last_verified_at.clone().expect("review verifies the bytes"))
        .collect();
    assert_ne!(reviewed_at[0], reviewed_at[1]);
    let usable =
        |coverage: &platevault_model::TargetCoverage| coverage_sum(coverage, |c| c.usable_seconds);
    let labels = |coverage: &platevault_model::TargetCoverage| {
        let each: Vec<Option<String>> =
            coverage.contributions.iter().map(|c| c.last_verified_at.clone()).collect();
        (coverage.last_verified_at.clone(), each)
    };
    let settled = catalog.target_coverage(saved.candidate.id).await.unwrap();
    assert!((usable(&settled) - 600.0).abs() < 1e-9, "{settled:?}");
    let oldest = Some(reviewed_at[0].clone());
    assert_eq!(labels(&settled), (oldest.clone(), vec![oldest]), "oldest verification relied on");

    // The reviewed bytes change in place with size and mtime kept. Reading the
    // total rehashes nothing: it still counts the frame as of its review and
    // records no state or operation.
    let reviewed_bytes = std::fs::read(fx.root.join(names[0])).unwrap();
    rewrite_same_stat(&fx, names[0], b"replaced frame A");
    let operations = catalog.list_operations(Some(location.id), 0, 10).await.unwrap().len();
    let read = catalog.target_coverage(saved.candidate.id).await.unwrap();
    assert!((usable(&read) - 600.0).abs() < 1e-9, "{read:?}");
    assert_eq!(labels(&read), labels(&settled));
    assert_eq!(catalog.asset(decided[0].id).await.unwrap(), decided[0], "nothing recorded");
    assert_eq!(catalog.list_operations(Some(location.id), 0, 10).await.unwrap().len(), operations);

    // A readable rescan verifies both: the drifted frame leaves the total and its
    // label, which moves to the rescan's verification of the frame still counted.
    scan(&catalog, &fx, &location, &names).await;
    let drifted = catalog.asset(decided[0].id).await.unwrap();
    assert_eq!(
        drifted.applicable_quality(),
        ApplicableQuality::ChangedContent { previous: Quality::Usable }
    );
    let rescanned = catalog.asset(decided[1].id).await.unwrap().last_verified_at;
    assert!(rescanned.is_some() && rescanned != Some(reviewed_at[1].clone()), "{rescanned:?}");
    let coverage = catalog.target_coverage(saved.candidate.id).await.unwrap();
    assert!((usable(&coverage) - 300.0).abs() < 1e-9, "{coverage:?}");
    assert_eq!(coverage.contributions.iter().map(|c| c.drifted_decisions).sum::<u64>(), 1);
    assert_eq!(labels(&coverage), (rescanned.clone(), vec![rescanned]));

    // The reviewed bytes return: the next readable rescan counts them again.
    rewrite_same_stat(&fx, names[0], &reviewed_bytes);
    scan(&catalog, &fx, &location, &names).await;
    let restored = catalog.asset(decided[0].id).await.unwrap();
    assert_eq!(restored.applicable_quality(), ApplicableQuality::Usable);
    let verified = restored.last_verified_at.clone();
    assert_eq!(catalog.asset(decided[1].id).await.unwrap().last_verified_at, verified);
    let coverage = catalog.target_coverage(saved.candidate.id).await.unwrap();
    assert!((usable(&coverage) - 600.0).abs() < 1e-9, "{coverage:?}");
    assert_eq!(labels(&coverage), (verified.clone(), vec![verified.clone()]));

    // While a started rehash runs, both read verification pending: outside the
    // total and its label.
    let reviewed_stamps = last_verified(&catalog, &decided).await;
    let operation = catalog.begin_scan(location.id, None).await.unwrap();
    let root = DiskProbe.root_identity(&location).unwrap();
    catalog.apply_scan_batch(operation.id, &root, &ScanBatch::default(), group).await.unwrap();
    let pending = catalog.target_coverage(saved.candidate.id).await.unwrap();
    assert!(usable(&pending).abs() < 1e-9, "{pending:?}");
    assert_eq!(pending.contributions.iter().map(|c| c.verification_pending).sum::<u64>(), 2);
    assert_eq!(labels(&pending), (None, vec![None]));
    // Canceling verifies nothing: each keeps its last verification, stays pending
    // and stays outside the total and its label.
    catalog.abort_scan(operation.id, ScanState::Canceled, "canceled by user").await.unwrap();
    assert_eq!(last_verified(&catalog, &decided).await, reviewed_stamps, "a cancel stamps nothing");
    let canceled = catalog.target_coverage(saved.candidate.id).await.unwrap();
    assert!(usable(&canceled).abs() < 1e-9, "{canceled:?}");
    assert_eq!(canceled.contributions.iter().map(|c| c.verification_pending).sum::<u64>(), 2);
    assert_eq!(labels(&canceled), (None, vec![None]));
    scan(&catalog, &fx, &location, &names).await;
    let verified = catalog.asset(decided[0].id).await.unwrap().last_verified_at;

    // Offline, the total keeps its last-observed count and verification time.
    let unplugged = fx.root.with_extension("unplugged");
    std::fs::rename(&fx.root, &unplugged).unwrap();
    catalog
        .mark_location_unavailable(location.id, Availability::Offline, "unplugged")
        .await
        .unwrap();
    let offline = catalog.target_coverage(saved.candidate.id).await.unwrap();
    assert!((usable(&offline) - 600.0).abs() < 1e-9, "{offline:?}");
    assert!(offline.contributions.iter().all(|c| c.availability == Availability::Offline));
    assert_eq!(labels(&offline), (verified.clone(), vec![verified]));
    std::fs::rename(&unplugged, &fx.root).unwrap();
    assert_eq!(tree(&fx.root), before, "originals unchanged");
}

/// D19: a capture is labelled with the oldest last verification among the copies
/// whose decision makes it Usable. An Unreviewed copy's earlier hash never labels
/// it, and the copy it is counted on does not pick the time shown.
#[tokio::test]
async fn a_capture_is_labelled_with_the_oldest_verification_of_its_usable_copies() {
    let fx = Fixture::new();
    let name = "Ha_001.fits";
    fx.write(name, b"one capture, two copies");
    let nas = fx.temp.path().join("NAS");
    std::fs::create_dir_all(&nas).unwrap();
    std::fs::copy(fx.root.join(name), nas.join(name)).unwrap();
    let before = (tree(&fx.root), tree(&nas));
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let t7 = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &t7, &[name]).await;
    let nas_location = catalog.register_location(&registration_at(&nas)).await.unwrap();
    scan_at(&catalog, &nas_location, &nas, &[name]).await;
    let session = catalog.list_sessions(&SessionQuery::default()).await.unwrap()[0].session.clone();
    let saved = catalog.save_target(&target("NGC 7000", "ngc 7000"), None).await.unwrap();
    catalog.associate_target(&[expected_session(&session)], saved.candidate.id).await.unwrap();
    // Coverage counts a capture on its available copy in the smallest location id.
    let mut copies = Vec::new();
    for location in [&t7, &nas_location] {
        copies.extend(catalog.location_assets(location.id).await.unwrap());
    }
    copies.sort_by_key(|copy| copy.location_id);
    let (counted, other) = (copies[0].id, copies[1].id);
    let decide = |id: Uuid| {
        let catalog = &catalog;
        async move {
            let asset = expected(&catalog.asset(id).await.unwrap());
            let decided = catalog.set_quality(&[asset], Quality::Usable, DiskProbe).await;
            decided.unwrap()[0].last_verified_at.clone().expect("review verifies")
        }
    };
    let labels = |coverage: &platevault_model::TargetCoverage| {
        let each: Vec<Option<String>> =
            coverage.contributions.iter().map(|c| c.last_verified_at.clone()).collect();
        (coverage.last_verified_at.clone(), each)
    };

    // The counted copy is inspected first, then only the other copy is reviewed:
    // the decision speaks for the capture, labelled with its review only.
    catalog.verify_digest(counted, DiskProbe).await.unwrap();
    let inspected = catalog.asset(counted).await.unwrap().last_verified_at.unwrap();
    let first = decide(other).await;
    assert_ne!(inspected, first);
    let coverage = catalog.target_coverage(saved.candidate.id).await.unwrap();
    assert!((coverage_sum(&coverage, |c| c.usable_seconds) - 300.0).abs() < 1e-9, "{coverage:?}");
    let label = Some(first.clone());
    assert_eq!(labels(&coverage), (label.clone(), vec![label.clone()]), "not {inspected}");

    // Reviewing the counted copy later keeps the oldest Usable verification.
    let second = decide(counted).await;
    assert_ne!(second, first);
    let coverage = catalog.target_coverage(saved.candidate.id).await.unwrap();
    assert!((coverage_sum(&coverage, |c| c.usable_seconds) - 300.0).abs() < 1e-9, "{coverage:?}");
    assert_eq!(labels(&coverage), (label.clone(), vec![label]), "not {second}");
    assert_eq!((tree(&fx.root), tree(&nas)), before, "originals unchanged");
}

/// Light integration reads IMAGETYP as grouping does: OBJECT and SCIENCE count
/// exactly like Light Frame, a calibration frame counts toward no light total,
/// and IMAGETYP text that names no recognised frame type stays unknown exposure
/// instead of light.
#[tokio::test]
async fn coverage_counts_every_imagetyp_recognised_as_a_light_frame() {
    let fx = Fixture::new();
    let frames = [
        ("light.fits", "Light Frame"),
        ("object.fits", "OBJECT"),
        ("science.fits", "Science"),
        ("dark.fits", "DARK"),
        ("unclassified.fits", "Lights"),
    ];
    for (name, image_type) in frames {
        fx.write(name, image_type.as_bytes());
    }
    let before = tree(&fx.root);
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    let files = frames
        .iter()
        .map(|(name, image_type)| {
            let mut file = fx.scan_file(name);
            file.metadata.image_type = Some((*image_type).into());
            file
        })
        .collect();
    rescan_files(&catalog, &location, files).await;
    let sessions: Vec<ExpectedSession> = catalog
        .list_sessions(&SessionQuery::default())
        .await
        .unwrap()
        .iter()
        .map(|summary| expected_session(&summary.session))
        .collect();
    // The dark session is in no Sessions list (LIB-FR-16) and counts nowhere.
    assert_eq!(sessions.len(), frames.len() - 1);
    let saved = catalog.save_target(&target("NGC 7000", "ngc 7000"), None).await.unwrap();
    catalog.associate_target(&sessions, saved.candidate.id).await.unwrap();

    let coverage = catalog.target_coverage(saved.candidate.id).await.unwrap();
    let counted = (
        coverage_sum(&coverage, |c| c.captured_seconds),
        coverage_sum(&coverage, |c| c.unreviewed_seconds),
        coverage.contributions.iter().map(|c| c.unknown_exposure_count).sum::<u64>(),
    );
    assert_eq!(counted, (900.0, 900.0, 1), "{coverage:?}");
    assert_eq!(tree(&fx.root), before, "originals unchanged");
}

/// Real probe that requests cancellation as soon as the first file is probed.
struct CancelingProbe(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl SourceProbe for CancelingProbe {
    fn fingerprint(&self, path: &Path) -> Result<ObservationFingerprint, LibraryError> {
        self.0.store(true, std::sync::atomic::Ordering::Release);
        file_fingerprint(path)
    }
    fn root_identity(&self, location: &Location) -> Result<FileIdentity, LibraryError> {
        folder_identity(&location.path.to_path_buf()?)
    }
}

async fn hashed_assets(catalog: &Catalog, locations: &[&Location]) -> usize {
    let mut hashed = 0;
    for location in locations {
        for asset in catalog.location_assets(location.id).await.unwrap() {
            hashed += usize::from(asset.fingerprint.content_sha256.is_some());
        }
    }
    hashed
}

/// Every copy carries a last verification exactly when its digest is bound.
async fn assert_stamped_when_hashed(catalog: &Catalog, locations: &[&Location]) {
    for location in locations {
        for asset in catalog.location_assets(location.id).await.unwrap() {
            assert_eq!(
                asset.last_verified_at.is_some(),
                asset.fingerprint.content_sha256.is_some(),
                "{asset:?}"
            );
        }
    }
}

#[tokio::test]
async fn duplicate_verification_stops_at_cancel_and_keeps_each_bound_digest() {
    let fx = Fixture::new();
    let names = ["Ha_001.fits", "Ha_002.fits"];
    let nas = fx.temp.path().join("NAS");
    std::fs::create_dir_all(&nas).unwrap();
    for name in names {
        fx.write(name, name.as_bytes());
        std::fs::copy(fx.root.join(name), nas.join(name)).unwrap();
    }
    let before = (tree(&fx.root), tree(&nas));
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let t7 = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &t7, &names).await;
    let nas_location = catalog.register_location(&registration_at(&nas)).await.unwrap();
    let operation = running_scan_of(&catalog, &nas_location, &nas, &names).await;

    let work = catalog.duplicate_verification_work(operation).await.unwrap();
    assert_eq!(work.len(), 4, "every unhashed copy on both sides");
    let recorded = catalog.scan_status(operation).await.unwrap().progress;
    assert_eq!((recorded.duplicate_candidates, recorded.duplicates_verified), (4, 0));
    let canceled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let probe = CancelingProbe(std::sync::Arc::clone(&canceled));
    let status = catalog
        .verify_duplicate_candidates(operation, &work, probe, std::sync::Arc::clone(&canceled))
        .await
        .unwrap();
    assert_eq!(status.progress.duplicates_verified, 1, "stops before the next file");
    assert_eq!(hashed_assets(&catalog, &[&t7, &nas_location]).await, 1);
    assert_stamped_when_hashed(&catalog, &[&t7, &nas_location]).await;

    // The bound digest survives a restart; the next readable scan does the rest.
    catalog.close().await.unwrap();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    assert_eq!(hashed_assets(&catalog, &[&t7, &nas_location]).await, 1, "persisted per chunk");
    let operation = running_scan_of(&catalog, &nas_location, &nas, &names).await;
    let work = catalog.duplicate_verification_work(operation).await.unwrap();
    assert_eq!(work.len(), 3);
    let clear = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let status =
        catalog.verify_duplicate_candidates(operation, &work, DiskProbe, clear).await.unwrap();
    assert_eq!((status.progress.duplicate_candidates, status.progress.duplicates_verified), (3, 3));
    assert_eq!(hashed_assets(&catalog, &[&t7, &nas_location]).await, 4);
    assert_stamped_when_hashed(&catalog, &[&t7, &nas_location]).await;
    assert_eq!(
        catalog.duplicate_verification_work(operation).await.unwrap(),
        [] as [uuid::Uuid; 0]
    );
    assert_eq!((tree(&fx.root), tree(&nas)), before, "sources unchanged");
}

async fn recorded_version(conn: &mut SqliteConnection) -> i64 {
    sqlx::query_scalar("SELECT value FROM catalog_meta WHERE key = 'schema_version'")
        .fetch_one(conn)
        .await
        .unwrap()
}

async fn schema_objects(conn: &mut SqliteConnection) -> Vec<(String, String, String)> {
    sqlx::query_as("SELECT type, name, coalesce(sql, '') FROM sqlite_master ORDER BY type, name")
        .fetch_all(conn)
        .await
        .unwrap()
}

/// One `SCHEMA_VERSION` covers every schema module. A catalog recording a
/// version other than `SCHEMA_VERSION` (an old dev catalog, or a newer one) is refused with the delete-it error before
/// any module's DDL touches it, and the file is left as it was. Recorded back at
/// `SCHEMA_VERSION`, the same file opens and the schema is applied again.
#[tokio::test]
async fn schema_version_mismatch_is_refused() {
    let fx = Fixture::new();
    Catalog::open(&fx.db).await.unwrap().close().await.unwrap();
    let mut conn = raw_connection(&fx.db).await;
    assert_eq!(recorded_version(&mut conn).await, SCHEMA_VERSION, "a new catalog records it");
    // Without this index and these tables, any re-applied schema DDL (including
    // a module's `CREATE TABLE IF NOT EXISTS`) would show.
    sqlx::raw_sql(
        "DROP INDEX assets_pending; DROP TABLE adoption_operations; \
         DROP TABLE adopted_master_versions; DROP TABLE adopted_masters; \
         DROP TABLE adoption_reviews;",
    )
    .execute(&mut conn)
    .await
    .unwrap();
    for version in [SCHEMA_VERSION + 1, 43] {
        sqlx::query("UPDATE catalog_meta SET value = ?1 WHERE key = 'schema_version'")
            .bind(version)
            .execute(&mut conn)
            .await
            .unwrap();
        let before = schema_objects(&mut conn).await;
        let error = Catalog::open(&fx.db).await.err().expect("a mismatched catalog is refused");
        assert_eq!(kind(&error), "invalid_input", "{error}");
        assert!(
            error.to_string().starts_with(&format!(
                "invalid input: unsupported catalog schema version {version}: "
            )) && error.to_string().contains("delete this catalog file"),
            "{error}"
        );
        assert_eq!(schema_objects(&mut conn).await, before, "no schema DDL ran");
        assert_eq!(recorded_version(&mut conn).await, version, "the version is left as it was");
    }
    sqlx::query("UPDATE catalog_meta SET value = ?1 WHERE key = 'schema_version'")
        .bind(SCHEMA_VERSION)
        .execute(&mut conn)
        .await
        .unwrap();
    Catalog::open(&fx.db).await.unwrap().close().await.unwrap();
    let objects = schema_objects(&mut conn).await;
    assert!(objects.iter().any(|(_, name, _)| name == "assets_pending"), "schema applied again");
    assert!(objects.iter().any(|(_, name, _)| name == "adopted_masters"), "adoption applied again");
    conn.close().await.unwrap();
}

/// A nonempty catalog with no recorded schema version is damaged, not current:
/// it is refused before any DDL of this version touches it.
#[tokio::test]
async fn a_catalog_without_a_schema_version_is_refused() {
    let fx = Fixture::new();
    Catalog::open(&fx.db).await.unwrap().close().await.unwrap();
    let mut conn = raw_connection(&fx.db).await;
    sqlx::query("ALTER TABLE adopted_masters DROP COLUMN hidden_at")
        .execute(&mut conn)
        .await
        .unwrap();
    sqlx::query("DELETE FROM catalog_meta WHERE key = 'schema_version'")
        .execute(&mut conn)
        .await
        .unwrap();
    let before = schema_objects(&mut conn).await;
    let error = Catalog::open(&fx.db).await.err().expect("an unversioned catalog is refused");
    assert_eq!(error.to_string(), "invalid input: catalog has no schema version");
    assert_eq!(schema_objects(&mut conn).await, before, "no schema DDL ran");
    let version: Option<i64> =
        sqlx::query_scalar("SELECT value FROM catalog_meta WHERE key = 'schema_version'")
            .fetch_optional(&mut conn)
            .await
            .unwrap();
    assert_eq!(version, None, "no version was stamped");
    conn.close().await.unwrap();
}

/// `live_assets` is the one predicate that keeps Trashed frames out of queries
/// and totals (LIB-FR-18): every `assets` row and column except rows whose
/// stored availability is the model's `Trashed` encoding. A Trashed row still
/// reads back as its catalog record.
#[tokio::test]
async fn live_assets_excludes_trashed_rows() {
    let fx = Fixture::new();
    let names = ["night1/Ha_001.fits", "night1/Ha_002.fits", "night1/Ha_003.fits"];
    for name in names {
        fx.write(name, name.as_bytes());
    }
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &location, &names).await;
    let assets = catalog.location_assets(location.id).await.unwrap();
    let trashed = by_name(&assets, "Ha_002.fits").id;
    catalog.close().await.unwrap();

    // No catalog write trashes a frame yet, so store the model's encoding directly.
    let encoding = serde_json::to_value(Availability::Trashed).unwrap();
    let mut conn = raw_connection(&fx.db).await;
    sqlx::query("UPDATE assets SET availability = ?1 WHERE id = ?2")
        .bind(encoding.as_str().unwrap())
        .bind(trashed.to_string())
        .execute(&mut conn)
        .await
        .unwrap();
    let all: BTreeSet<String> = sqlx::query_scalar("SELECT id FROM assets")
        .fetch_all(&mut conn)
        .await
        .unwrap()
        .into_iter()
        .collect();
    let live: BTreeSet<String> = sqlx::query_scalar("SELECT id FROM live_assets")
        .fetch_all(&mut conn)
        .await
        .unwrap()
        .into_iter()
        .collect();
    assert_eq!(all.len(), names.len());
    let mut expected = all.clone();
    expected.remove(&trashed.to_string());
    assert_eq!(live, expected, "every row but the Trashed one");
    let columns = |row: &sqlx::sqlite::SqliteRow| {
        row.columns().iter().map(|column| column.name().to_owned()).collect::<Vec<_>>()
    };
    let table = sqlx::query("SELECT * FROM assets LIMIT 1").fetch_one(&mut conn).await.unwrap();
    let view = sqlx::query("SELECT * FROM live_assets LIMIT 1").fetch_one(&mut conn).await.unwrap();
    assert_eq!(columns(&view), columns(&table), "the view keeps every assets column");
    conn.close().await.unwrap();

    let catalog = Catalog::open(&fx.db).await.unwrap();
    assert_eq!(catalog.asset(trashed).await.unwrap().availability, Availability::Trashed);
    catalog.close().await.unwrap();
}

/// The user moved a Trashed frame to the OS Trash, so its stored state wins over
/// whatever its location reads: in an Offline location and in a Retired one it
/// still reads Trashed, while its untrashed siblings read Offline and Retired.
#[tokio::test]
async fn a_trashed_asset_reads_trashed_in_an_offline_or_retired_location() {
    let fx = Fixture::new();
    let names = ["Ha_001.fits", "Ha_002.fits"];
    let nas = fx.temp.path().join("NAS");
    std::fs::create_dir_all(&nas).unwrap();
    for name in names {
        fx.write(name, format!("T7 {name}").as_bytes());
        std::fs::write(nas.join(name), format!("NAS {name}")).unwrap();
    }
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let offline = catalog.register_location(&fx.registration()).await.unwrap();
    let retired = catalog.register_location(&registration_at(&nas)).await.unwrap();
    scan(&catalog, &fx, &offline, &names).await;
    scan_at(&catalog, &retired, &nas, &names).await;
    let in_offline = catalog.location_assets(offline.id).await.unwrap();
    let in_retired = catalog.location_assets(retired.id).await.unwrap();
    let trashed = [by_name(&in_offline, "Ha_001.fits").id, by_name(&in_retired, "Ha_001.fits").id];
    let siblings = [by_name(&in_offline, "Ha_002.fits").id, by_name(&in_retired, "Ha_002.fits").id];
    catalog.close().await.unwrap();

    // No catalog write trashes a frame yet, so store the model's encoding directly.
    let encoding = serde_json::to_value(Availability::Trashed).unwrap();
    let mut conn = raw_connection(&fx.db).await;
    for id in trashed {
        sqlx::query("UPDATE assets SET availability = ?1 WHERE id = ?2")
            .bind(encoding.as_str().unwrap())
            .bind(id.to_string())
            .execute(&mut conn)
            .await
            .unwrap();
    }
    sqlx::query("UPDATE locations SET availability = 'offline' WHERE id = ?1")
        .bind(offline.id.to_string())
        .execute(&mut conn)
        .await
        .unwrap();
    sqlx::query("UPDATE locations SET lifecycle = 'retired' WHERE id = ?1")
        .bind(retired.id.to_string())
        .execute(&mut conn)
        .await
        .unwrap();
    conn.close().await.unwrap();

    let catalog = Catalog::open(&fx.db).await.unwrap();
    for id in trashed {
        assert_eq!(catalog.asset(id).await.unwrap().availability, Availability::Trashed);
    }
    assert_eq!(catalog.asset(siblings[0]).await.unwrap().availability, Availability::Offline);
    assert_eq!(catalog.asset(siblings[1]).await.unwrap().availability, Availability::Retired);
    catalog.close().await.unwrap();
}

// The scan outcome matrix through the catalog's real settle paths: what each
// path records, and the Activity row it reads as (astro-plan-4l7du).

fn denied_folder() -> ScanIssue {
    ScanIssue {
        relative_path: NativePath::from_path(Path::new("night1")),
        reason: "access denied".into(),
        availability: Availability::Unreadable,
    }
}

async fn activity_row(catalog: &Catalog, operation: &ScanOperation) -> ActivityOperation {
    let rows = catalog.activity_operations(Some(operation.location_id), 0, 50).await.unwrap();
    rows.into_iter().find(|row| row.id == operation.id).unwrap()
}

// A running scan that has recorded one unreadable folder.
async fn running_with_a_failure(catalog: &Catalog, location: &Location) -> ScanOperation {
    let operation = catalog.begin_scan(location.id, None).await.unwrap();
    let root = DiskProbe.root_identity(location).unwrap();
    let batch = ScanBatch { issues: vec![denied_folder()], ..ScanBatch::default() };
    catalog.apply_scan_batch(operation.id, &root, &batch, group).await.unwrap()
}

fn item_reasons(row: &ActivityOperation) -> Vec<(NativePath, Uuid, Option<String>)> {
    row.item_outcomes
        .iter()
        .map(|item| (item.path.clone(), item.location_id, item.reason.clone()))
        .collect()
}

fn one_denied(location: &Location) -> Vec<(NativePath, Uuid, Option<String>)> {
    vec![(denied_folder().relative_path, location.id, Some("access denied".into()))]
}

async fn matrix_fixture() -> (Fixture, Catalog, Location) {
    let fx = Fixture::new();
    fx.write("night1/Ha_001.fits", b"a");
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    (fx, catalog, location)
}

#[tokio::test]
async fn activity_completed_scan_reads_succeeded_with_no_items() {
    let (fx, catalog, location) = matrix_fixture().await;
    let done = scan(&catalog, &fx, &location, &["night1/Ha_001.fits"]).await;
    let row = activity_row(&catalog, &done).await;
    assert_eq!(row.status, OperationStatus::Succeeded);
    assert_eq!((row.item_outcomes.len(), row.reasons.len()), (0, 0));
    assert_eq!(row.progress, Some(done.progress.clone()));
}

#[tokio::test]
async fn activity_partial_scan_reads_partial_with_its_failure() {
    let (fx, catalog, location) = matrix_fixture().await;
    let partial =
        scan_with(&catalog, &fx, &location, &[], vec![denied_folder()], ScanState::Partial).await;
    let row = activity_row(&catalog, &partial).await;
    assert_eq!(row.status, OperationStatus::Partial);
    assert_eq!(item_reasons(&row), one_denied(&location));
    assert_eq!(row.reasons.len(), 0);
}

#[tokio::test]
async fn activity_walker_cancel_after_a_failure_keeps_the_failure() {
    let (fx, catalog, location) = matrix_fixture().await;
    let canceled =
        scan_with(&catalog, &fx, &location, &[], vec![denied_folder()], ScanState::Canceled).await;
    assert_eq!(canceled.state, ScanState::Canceled);
    let row = activity_row(&catalog, &canceled).await;
    assert_eq!(row.status, OperationStatus::Canceled);
    assert_eq!(item_reasons(&row), one_denied(&location));
    assert_eq!(row.reasons.len(), 0);
}

#[tokio::test]
async fn activity_abort_cancel_records_a_reason_and_keeps_earlier_failures() {
    let (_fx, catalog, location) = matrix_fixture().await;
    let bare = catalog.begin_scan(location.id, None).await.unwrap();
    let bare = catalog.abort_scan(bare.id, ScanState::Canceled, "canceled by user").await.unwrap();
    let row = activity_row(&catalog, &bare).await;
    assert_eq!(row.status, OperationStatus::Canceled);
    assert_eq!(row.item_outcomes.len(), 0);
    assert_eq!(row.reasons, vec!["canceled by user".to_string()]);

    let running = running_with_a_failure(&catalog, &location).await;
    let canceled =
        catalog.abort_scan(running.id, ScanState::Canceled, "canceled by user").await.unwrap();
    let row = activity_row(&catalog, &canceled).await;
    assert_eq!(item_reasons(&row), one_denied(&location));
    assert_eq!(row.reasons, vec!["canceled by user".to_string()]);
}

#[tokio::test]
async fn activity_abort_failure_invents_no_item() {
    let (_fx, catalog, location) = matrix_fixture().await;
    let operation = catalog.begin_scan(location.id, None).await.unwrap();
    let failed = catalog.abort_scan(operation.id, ScanState::Failed, "volume gone").await.unwrap();
    let row = activity_row(&catalog, &failed).await;
    assert_eq!(row.status, OperationStatus::Failed);
    assert_eq!(row.item_outcomes.len(), 0, "the reason is not a failed item");
    assert_eq!(row.reasons, vec!["volume gone".to_string()]);

    let running = running_with_a_failure(&catalog, &location).await;
    let failed = catalog.abort_scan(running.id, ScanState::Failed, "volume gone").await.unwrap();
    let row = activity_row(&catalog, &failed).await;
    assert_eq!(item_reasons(&row), one_denied(&location));
    assert_eq!(row.reasons, vec!["volume gone".to_string()]);
}

#[tokio::test]
async fn activity_lost_root_is_a_reason_not_an_item() {
    let (fx, catalog, location) = matrix_fixture().await;
    let lost = ScanIssue {
        relative_path: root_scope(),
        reason: "location root became unavailable during the scan".into(),
        availability: Availability::Offline,
    };
    let failed =
        scan_with(&catalog, &fx, &location, &[], vec![denied_folder(), lost], ScanState::Failed)
            .await;
    let row = activity_row(&catalog, &failed).await;
    assert_eq!(row.status, OperationStatus::Failed);
    assert_eq!(item_reasons(&row), one_denied(&location));
    assert_eq!(row.reasons, vec!["location root became unavailable during the scan".to_string()]);
}

#[tokio::test]
async fn activity_recovered_scan_reads_interrupted_and_keeps_its_failure() {
    let (fx, catalog, location) = matrix_fixture().await;
    let clean = catalog.begin_scan(location.id, None).await.unwrap();
    catalog.close().await.unwrap();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let row = activity_row(&catalog, &clean).await;
    assert_eq!(catalog.scan_status(clean.id).await.unwrap().state, ScanState::Partial);
    assert_eq!(
        catalog.scan_status(clean.id).await.unwrap().interrupted_scope,
        Some(root_scope()),
        "the wire scan names the scope a restart stopped"
    );
    assert_eq!(row.status, OperationStatus::Interrupted);
    assert_eq!(row.item_outcomes.len(), 0);
    assert_eq!(row.reasons.len(), 1);

    let running = running_with_a_failure(&catalog, &location).await;
    catalog.close().await.unwrap();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let row = activity_row(&catalog, &running).await;
    assert_eq!(row.status, OperationStatus::Interrupted);
    assert_eq!(item_reasons(&row), one_denied(&location));
    assert_eq!(row.reasons.len(), 1);
    // Two incomplete scopes, one stopped scope: the failed folder lies inside it.
    let recovered = catalog.scan_status(running.id).await.unwrap();
    assert_eq!(
        recovered.incomplete_scopes,
        vec![denied_folder().relative_path, root_scope()],
        "the failed folder and the stopped root are both incomplete"
    );
    assert_eq!(recovered.interrupted_scope, Some(root_scope()), "only the root was stopped");
    catalog.close().await.unwrap();
}

// A full scan that saved one batch, then stopped at a restart, retries its root
// (review of PR 2274): the retry finishes the rest and keeps the saved batch.
#[tokio::test]
async fn interrupted_full_scan_retries_its_root_and_keeps_the_saved_batch() {
    let fx = Fixture::new();
    fx.write("night1/Ha_001.fits", b"a");
    fx.write("night2/Ha_002.fits", b"b");
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    let stopped = catalog.begin_scan(location.id, None).await.unwrap();
    let root = DiskProbe.root_identity(&location).unwrap();
    let saved =
        ScanBatch { files: vec![fx.scan_file("night1/Ha_001.fits")], ..ScanBatch::default() };
    catalog.apply_scan_batch(stopped.id, &root, &saved, group).await.unwrap();
    let saved_id = catalog.location_assets(location.id).await.unwrap()[0].id;
    catalog.close().await.unwrap();

    let catalog = Catalog::open(&fx.db).await.unwrap();
    let kept = catalog.location_assets(location.id).await.unwrap();
    assert_eq!(kept.iter().map(|asset| asset.id).collect::<Vec<_>>(), vec![saved_id]);
    let recovered = catalog.scan_status(stopped.id).await.unwrap();
    assert_eq!(recovered.incomplete_scopes, vec![root_scope()]);
    let stopped_scope = recovered.interrupted_scope.expect("a restart stopped the full scan");
    assert_eq!(stopped_scope, root_scope());
    let retry = catalog.retry_scope(location.id, stopped_scope).await.unwrap();
    let files = vec![fx.scan_file("night1/Ha_001.fits"), fx.scan_file("night2/Ha_002.fits")];
    let rest = ScanBatch { files: vec![files[1].clone()], ..ScanBatch::default() };
    catalog.apply_scan_batch(retry.id, &root, &rest, group).await.unwrap();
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
    let done = catalog
        .finish_scan(retry.id, &observation, |location| DiskProbe.root_identity(location), group)
        .await
        .unwrap();
    assert_eq!(done.state, ScanState::Completed);
    assert!(done.incomplete_scopes.is_empty(), "the retry finished the remaining work");
    let mut names: Vec<String> = catalog
        .location_assets(location.id)
        .await
        .unwrap()
        .iter()
        .map(|asset| asset.relative_path.display())
        .collect();
    names.sort();
    assert_eq!(names, vec!["night1/Ha_001.fits".to_string(), "night2/Ha_002.fits".to_string()]);
    let after = catalog.location_assets(location.id).await.unwrap();
    assert!(after.iter().any(|asset| asset.id == saved_id), "the saved asset kept its record");
    catalog.close().await.unwrap();
}

// A subtree scan a restart stopped, after the location went offline mid-scan,
// has the root incomplete too: its retry scope widens to the root so one
// Retry covers every incomplete scope (review of PR 2274).
#[tokio::test]
async fn interrupted_subtree_scan_with_an_incomplete_root_retries_the_root() {
    let fx = Fixture::new();
    fx.write("night1/Ha_001.fits", b"a");
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    let night1 = NativePath::from_path(Path::new("night1"));
    let stopped = catalog.begin_scan(location.id, Some(night1.clone())).await.unwrap();
    catalog
        .mark_location_unavailable(location.id, Availability::Offline, "unplugged")
        .await
        .unwrap();
    catalog.close().await.unwrap();

    let catalog = Catalog::open(&fx.db).await.unwrap();
    let recovered = catalog.scan_status(stopped.id).await.unwrap();
    assert!(recovered.incomplete_scopes.contains(&root_scope()), "{recovered:?}");
    assert!(recovered.incomplete_scopes.contains(&night1), "{recovered:?}");
    assert_eq!(recovered.interrupted_scope, Some(root_scope()), "the retry covers the root");
    catalog.close().await.unwrap();
}

#[tokio::test]
async fn activity_running_scan_reads_running_with_its_failure() {
    let (_fx, catalog, location) = matrix_fixture().await;
    let running = running_with_a_failure(&catalog, &location).await;
    let row = activity_row(&catalog, &running).await;
    assert_eq!(row.status, OperationStatus::Running);
    assert_eq!(row.settled_at, None);
    assert_eq!(item_reasons(&row), one_denied(&location));
}

/// J19 S10 / LIB-FR-20: a confirmation keeps the association the library had
/// recorded before it, apart from the current one: unresolved → confirmed,
/// same detected rig → confirmed, and changed rig → confirmed.
#[tokio::test]
async fn confirmation_keeps_the_recorded_association_apart_from_the_current_one() {
    let fx = Fixture::new();
    fx.write("Ha_001.fits", b"OBJECT = 'NGC 7000'");
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &location, &["Ha_001.fits"]).await;
    let mut seed = target("NGC 7000", "ngc 7000");
    seed.provenance = Provenance::Seed { dataset: "bundled-seed".into() };
    catalog.record_seed_target(&seed).await.unwrap();
    let detected = saved_equipment(&catalog).await;
    let other = {
        let mut rig = detected.clone();
        rig.id = Uuid::new_v4();
        rig.name = "ASI2600MM on EdgeHD".into();
        catalog.save_equipment(&rig, None).await.unwrap()
    };
    let session = catalog.list_sessions(&SessionQuery::default()).await.unwrap()[0].session.clone();
    let assessed = assessment(&catalog, session.id).await;
    let qualified = vec![
        EvidenceItem::Alias { normalized: "ngc 7000".into(), agrees: true },
        EvidenceItem::Coordinates { ra_deg: 314.75, dec_deg: 44.33, qualified: true },
    ];
    catalog
        .record_suggestions(&[SuggestedAssociation {
            session_id: session.id,
            grouping_revision: session.grouping_revision,
            kind: AssociationKind::Equipment,
            subject_id: Some(detected.id),
            state: AssociationState::Suggested,
            evidence: qualified.clone(),
            provenance: Provenance::Inferred { rule: "alias-and-coordinates".into() },
            expected_observations: assessed.observations.clone(),
            expected_decisions: assessed.decisions.clone(),
            expected_observation_revisions: assessed.sequences.clone(),
            expected_target_generation: None,
        }])
        .await
        .unwrap();
    let current = |kind| {
        let catalog = &catalog;
        async move {
            catalog
                .session(session.id)
                .await
                .unwrap()
                .associations
                .into_iter()
                .find(|a| a.kind == kind)
        }
    };
    let live = || async { catalog.session(session.id).await.unwrap().summary.session };

    // Detected, not yet confirmed: the record is the association itself.
    let before = current(AssociationKind::Equipment).await.unwrap();
    assert!(before.recorded.is_none());

    // Unresolved → confirmed.
    catalog.associate_target(&[expected_session(&live().await)], seed.id).await.unwrap();
    let target_row = current(AssociationKind::Target).await.unwrap();
    assert_eq!(target_row.state, AssociationState::Confirmed);
    assert_eq!(target_row.subject_id, Some(seed.id));
    let recorded = target_row.recorded.expect("recorded kept");
    assert_eq!((recorded.state, recorded.subject_id), (AssociationState::Unresolved, None));

    // Same detected rig → confirmed: recorded and current subject agree.
    catalog.confirm_equipment(&[expected_session(&live().await)], detected.id).await.unwrap();
    let same = current(AssociationKind::Equipment).await.unwrap();
    let recorded = same.recorded.expect("recorded kept");
    assert_eq!(recorded.subject_id, same.subject_id);
    assert_eq!(recorded.state, AssociationState::Suggested);
    assert_eq!(recorded.evidence, qualified);

    // Changed rig → confirmed; the first record survives the second confirmation.
    catalog.confirm_equipment(&[expected_session(&live().await)], other.id).await.unwrap();
    let changed = current(AssociationKind::Equipment).await.unwrap();
    assert_eq!(changed.subject_id, Some(other.id));
    let recorded = changed.recorded.expect("recorded kept");
    assert_eq!(recorded.subject_id, Some(detected.id));
    assert_eq!(recorded.state, AssociationState::Suggested);
}

/// The corrections of `asset`, oldest first: source and confidence.
async fn provenance_of(db: &Path, asset: Uuid) -> Vec<(String, Option<f64>)> {
    let mut conn = raw_connection(db).await;
    sqlx::query_as("SELECT source, confidence FROM corrections WHERE asset_id = ?1 ORDER BY id")
        .bind(asset.to_string())
        .fetch_all(&mut conn)
        .await
        .unwrap()
}

/// Spec 053 FR-007, FR-010: an accepted suggestion is recorded with source
/// `heuristic_suggestion` and its own confidence, an ordinary correction
/// stays `manual_override`, and a batch missing a frame's confidence is
/// refused whole.
#[tokio::test]
async fn accepted_suggestions_record_their_source_and_confidence() {
    let fx = Fixture::new();
    let names = ["Ha_001.fits", "Ha_002.fits"];
    for name in names {
        fx.write(name, name.as_bytes());
    }
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &location, &names).await;
    let assets = catalog.location_assets(location.id).await.unwrap();
    let (first, second) = (by_name(&assets, "Ha_001.fits"), by_name(&assets, "Ha_002.fits"));
    let correct = |asset: &Asset, value: &str| CorrectionInput {
        asset_id: asset.id,
        field: "filter".into(),
        value: serde_json::json!(value),
    };
    let session = catalog.list_sessions(&SessionQuery::default()).await.unwrap()[0].session.id;

    let missing = catalog
        .apply_suggested_corrections(
            session,
            &[expected(first), expected(second)],
            &[correct(first, "L"), correct(second, "L")],
            &BTreeMap::from([(first.id, 0.9)]),
            group,
        )
        .await
        .unwrap_err();
    assert_eq!(kind(&missing), "invalid_input");
    assert_eq!(
        provenance_of(&fx.db, first.id).await,
        Vec::<(String, Option<f64>)>::new(),
        "a refused batch writes nothing"
    );

    catalog
        .apply_suggested_corrections(
            session,
            &[expected(first), expected(second)],
            &[correct(first, "L"), correct(second, "L")],
            &BTreeMap::from([(first.id, 0.9), (second.id, 0.3)]),
            group,
        )
        .await
        .unwrap();
    let first = catalog.asset(first.id).await.unwrap();
    catalog
        .apply_correction_and_regroup(&[expected(&first)], &[correct(&first, "R")], group)
        .await
        .unwrap();
    assert_eq!(
        provenance_of(&fx.db, first.id).await,
        [("heuristic_suggestion".to_owned(), Some(0.9)), ("manual_override".to_owned(), None)]
    );
    assert_eq!(
        provenance_of(&fx.db, second.id).await,
        [("heuristic_suggestion".to_owned(), Some(0.3))]
    );
    assert_eq!(catalog.asset(first.id).await.unwrap().effective.filter.as_deref(), Some("R"));

    // The table refuses a source without its confidence, whatever the caller.
    let mut conn = raw_connection(&fx.db).await;
    for (source, confidence) in [
        ("heuristic_suggestion", None),
        ("manual_override", Some(0.5)),
        ("heuristic_suggestion", Some(1.5)),
        ("imagetyp_header", None),
    ] {
        let refused = sqlx::query(
            "INSERT INTO corrections (correction_id, asset_id, field, value, decision_revision, \
             observation_basis, created_at, source, confidence) \
             VALUES ('c', ?1, 'filter', '\"L\"', 1, '{}', 'x', ?2, ?3)",
        )
        .bind(second.id.to_string())
        .bind(source)
        .bind(confidence)
        .execute(&mut conn)
        .await;
        assert!(refused.is_err(), "{source} {confidence:?}");
    }
}

/// An accept whose regroup would replace a session an open Project holds is
/// refused and writes nothing: that consequence is reviewed in the preview.
#[tokio::test]
async fn an_accept_that_splits_a_held_session_is_refused() {
    let (fx, catalog, held, reference, corrected, correction) = held_split().await;
    let revision = catalog.project_desired(reference.id).await.unwrap().revision;

    let error = catalog
        .apply_suggested_corrections(
            held.id,
            &[expected(&corrected)],
            &correction,
            &BTreeMap::from([(corrected.id, 0.9)]),
            group,
        )
        .await
        .unwrap_err();
    assert_eq!(kind(&error), "invalid_input");
    assert_eq!(provenance_of(&fx.db, corrected.id).await, Vec::<(String, Option<f64>)>::new());
    assert_eq!(catalog.asset(corrected.id).await.unwrap().effective.filter.as_deref(), Some("Ha"));
    assert_eq!(held_sessions(&catalog, reference.id).await, BTreeSet::from([held.id]));
    assert_eq!(catalog.project_desired(reference.id).await.unwrap().revision, revision);
}

/// The write checks the named session still holds the frames: a session a
/// regroup replaced, or a current one without the frame, is a conflict and
/// writes nothing.
#[tokio::test]
async fn an_accept_through_a_superseded_or_foreign_session_is_a_conflict() {
    let (fx, catalog, held, _reference, corrected, correction) = held_split().await;
    let split = catalog
        .apply_correction_and_regroup(&[expected(&corrected)], &correction, group)
        .await
        .unwrap();
    let moved = split.sessions[0].id;
    let stayed = catalog
        .asset(*held.asset_ids.iter().find(|id| **id != corrected.id).unwrap())
        .await
        .unwrap();
    let relabel = vec![CorrectionInput {
        asset_id: stayed.id,
        field: "filter".into(),
        value: serde_json::json!("L"),
    }];
    for session in [held.id, moved] {
        let error = catalog
            .apply_suggested_corrections(
                session,
                &[expected(&stayed)],
                &relabel,
                &BTreeMap::from([(stayed.id, 0.9)]),
                group,
            )
            .await
            .unwrap_err();
        assert_eq!(kind(&error), "conflict", "{session}");
        assert_eq!(provenance_of(&fx.db, stayed.id).await, Vec::<(String, Option<f64>)>::new());
    }
    let error = catalog
        .apply_suggested_corrections(
            held.id,
            &[expected(&stayed)],
            &relabel,
            &BTreeMap::from([(stayed.id, 0.9)]),
            group,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(error, LibraryError::Conflict { ref successors, .. } if successors.len() == 2),
        "{error:?}"
    );
}

/// A closed Project keeps the session it held, so it does not block an accept
/// the way an open Project's carry does.
#[tokio::test]
async fn an_accept_is_not_blocked_by_a_project_that_only_keeps_the_session() {
    let (fx, catalog, held, reference, corrected, correction) = held_split().await;
    let catalog = freeze_project(&fx, catalog, reference.id, false).await;

    let outcome = catalog
        .apply_suggested_corrections(
            held.id,
            &[expected(&corrected)],
            &correction,
            &BTreeMap::from([(corrected.id, 0.9)]),
            group,
        )
        .await
        .unwrap();
    assert!(outcome
        .project_consequences
        .iter()
        .all(|item| item.outcome == persistence_library::ProjectOutcome::Kept));
    assert_eq!(
        provenance_of(&fx.db, corrected.id).await,
        [("heuristic_suggestion".to_owned(), Some(0.9))]
    );
}

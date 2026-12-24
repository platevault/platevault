// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;

#[tokio::test]
async fn overlap_follows_canonical_ancestry_through_aliases_and_fails_closed() {
    let fx = Fixture::new();
    let volume_root = fx.root.parent().unwrap().to_path_buf();
    std::fs::create_dir_all(fx.root.join("night1")).unwrap();
    // A linked home folder pointing into the capture volume.
    let link = fx.temp.path().join("linked-T7");
    std::os::unix::fs::symlink(&volume_root, &link).unwrap();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let linked = catalog.register_location(&registration_at(&link.join("Captures"))).await.unwrap();
    assert_eq!(linked.path, NativePath::from_path(&link.join("Captures")), "stored as given");
    for path in [volume_root.clone(), fx.root.clone(), fx.root.join("night1")] {
        let error = catalog.register_location(&registration_at(&path)).await.unwrap_err();
        assert_eq!(kind(&error), "identity_conflict", "{}", path.display());
    }
    // macOS temporary folders live below /var, a link to /private/var.
    #[cfg(target_os = "macos")]
    {
        let canonical = std::fs::canonicalize(&fx.root).unwrap();
        assert!(fx.root.starts_with("/var") && canonical.starts_with("/private/var"));
        let error = catalog
            .register_location(&registration_at(&canonical.join("night1")))
            .await
            .unwrap_err();
        assert_eq!(kind(&error), "identity_conflict");
    }
    assert_eq!(catalog.list_locations().await.unwrap().len(), 1);

    // A path that does not resolve is refused. While a registered root on the
    // volume no longer resolves, the folder that now holds it is refused, naming the
    // root and where it was found, and an unrelated folder registers.
    let elsewhere = fx.temp.path().join("Elsewhere");
    std::fs::create_dir_all(elsewhere.join("Flats")).unwrap();
    std::fs::rename(&link, fx.temp.path().join("renamed-link")).unwrap();
    let mut unresolved = registration_at(&elsewhere.join("Flats"));
    unresolved.path = NativePath::from_path(&elsewhere.join("Darks"));
    catalog.register_location(&unresolved).await.unwrap_err();
    let error = catalog.register_location(&registration_at(&volume_root)).await.unwrap_err();
    assert_eq!(kind(&error), "identity_conflict");
    let found = std::fs::canonicalize(&fx.root).unwrap().display().to_string();
    let message = error.to_string();
    assert!(
        message.contains("\"Captures\"")
            && message.contains(&found)
            && message.contains("reselect"),
        "{message}"
    );
    assert_eq!(catalog.list_locations().await.unwrap().len(), 1, "refusals write nothing");
    catalog.register_location(&registration_at(&elsewhere)).await.unwrap();
}

#[tokio::test]
async fn sibling_roots_that_no_longer_resolve_never_block_their_recovery() {
    let fx = Fixture::new();
    let volume = fx.temp.path().join("T7");
    let astro = volume.join("Astro");
    for name in ["Lights", "Calibration"] {
        std::fs::create_dir_all(astro.join(name).join("night1")).unwrap();
    }
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let lights = catalog.register_location(&registration_at(&astro.join("Lights"))).await.unwrap();
    let calibration =
        catalog.register_location(&registration_at(&astro.join("Calibration"))).await.unwrap();

    // The folder above both roots is renamed, as when the volume remounts under
    // another name: neither stored root resolves any more.
    let moved = volume.join("Astro 1");
    std::fs::rename(&astro, &moved).unwrap();
    // A stale root refuses its recorded folder, a folder below it, a new folder at
    // its stored path and the renamed ancestor that now holds it, naming the root.
    std::fs::create_dir_all(astro.join("Lights")).unwrap();
    for path in [
        moved.clone(),
        moved.join("Calibration"),
        moved.join("Calibration/night1"),
        astro.join("Lights"),
    ] {
        let error = catalog.register_location(&registration_at(&path)).await.unwrap_err();
        assert_eq!(kind(&error), "identity_conflict", "{}", path.display());
    }
    let error = catalog.register_location(&registration_at(&moved)).await.unwrap_err();
    assert!(error.to_string().contains("no longer resolves"), "{error}");
    std::fs::remove_dir_all(&astro).unwrap();
    assert_eq!(catalog.list_locations().await.unwrap().len(), 2, "refusals write nothing");

    // Each root is chosen again at its new path while its sibling is still stale.
    let path = moved.join("Lights");
    let reselected = catalog
        .reselect_location(
            lights.id,
            lights.decision_revision,
            &NativePath::from_path(&path),
            &folder_identity(&path).unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(reselected.path, NativePath::from_path(&path));
    // While its sibling is still stale, a folder inside that sibling is refused and an
    // unrelated folder registers.
    let inside = moved.join("Calibration/night1");
    let error = catalog.register_location(&registration_at(&inside)).await;
    assert!(error.unwrap_err().to_string().contains("\"Calibration\""));
    std::fs::create_dir_all(volume.join("Flats")).unwrap();
    catalog.register_location(&registration_at(&volume.join("Flats"))).await.unwrap();
    let path = moved.join("Calibration");
    catalog
        .reselect_location(
            calibration.id,
            calibration.decision_revision,
            &NativePath::from_path(&path),
            &folder_identity(&path).unwrap(),
        )
        .await
        .unwrap();
    // Once both resolve, the ancestor holding them overlaps.
    let error = catalog.register_location(&registration_at(&moved)).await.unwrap_err();
    assert!(error.to_string().contains("folder overlaps"), "{error}");
    assert_eq!(catalog.list_locations().await.unwrap().len(), 3);
}

#[tokio::test]
async fn a_deleted_or_moved_root_blocks_only_the_folders_that_hold_it() {
    use std::os::unix::fs::PermissionsExt;
    struct Restore(PathBuf);
    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
        }
    }

    let fx = Fixture::new();
    fx.write("Ha_001.fits", b"frame one bytes");
    fx.write("Ha_002.fits", b"frame two bytes");
    let volume = fx.root.parent().unwrap().to_path_buf();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let captures = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &captures, &["Ha_001.fits", "Ha_002.fits"]).await;
    let (test, darks) = (volume.join("Test"), volume.join("Darks"));
    std::fs::create_dir_all(&test).unwrap();
    std::fs::create_dir_all(darks.join("night1")).unwrap();
    std::fs::write(darks.join("night1/Dark_001.fits"), b"dark frame bytes").unwrap();
    catalog.register_location(&registration_at(&test)).await.unwrap();
    let dark_root = catalog.register_location(&registration_at(&darks)).await.unwrap();
    let originals = tree(&fx.root);
    let dark_frames = tree(&darks);

    // One root is deleted and the other moves into an archive folder: neither stored
    // root resolves, and the deleted one can never be reselected.
    // The deleted folder stays open so ext4/XFS cannot hand its inode to a folder
    // made later; that reuse is a documented residual this test does not cover.
    let _held = std::fs::File::open(&test).unwrap();
    std::fs::remove_dir_all(&test).unwrap();
    let archive = volume.join("Archive");
    let moved = archive.join("Darks");
    std::fs::create_dir_all(&archive).unwrap();
    std::fs::rename(&darks, &moved).unwrap();

    // An unrelated sibling registers.
    let flats = volume.join("Flats");
    std::fs::create_dir_all(flats.join("night1")).unwrap();
    catalog.register_location(&registration_at(&flats)).await.unwrap();

    // The folder now holding the moved root is refused, naming the root and where
    // it is.
    let error = catalog.register_location(&registration_at(&archive)).await.unwrap_err();
    assert_eq!(kind(&error), "identity_conflict");
    let found = std::fs::canonicalize(&moved).unwrap().display().to_string();
    let message = error.to_string();
    assert!(
        message.contains("\"Darks\"") && message.contains(&found) && message.contains("reselect"),
        "{message}"
    );

    // A folder that cannot be searched completely is refused, naming the way out.
    let lights = volume.join("Lights");
    std::fs::create_dir_all(lights.join("private")).unwrap();
    std::fs::set_permissions(lights.join("private"), std::fs::Permissions::from_mode(0o000))
        .unwrap();
    let restore = Restore(lights.join("private"));
    if std::fs::read_dir(lights.join("private")).is_ok() {
        eprintln!("permission denial is not enforceable for this user; unsearchable case skipped");
    } else {
        let error = catalog.register_location(&registration_at(&lights)).await.unwrap_err();
        assert_eq!(kind(&error), "identity_conflict");
        let message = error.to_string();
        assert!(
            message.contains("cannot be searched") && message.contains("reselect"),
            "{message}"
        );
    }
    drop(restore);
    catalog.register_location(&registration_at(&lights)).await.unwrap();

    // The scanned location is remapped onto a verified copy on the same volume.
    let copy = volume.join("Captures copy");
    std::fs::create_dir_all(&copy).unwrap();
    for name in ["Ha_001.fits", "Ha_002.fits"] {
        std::fs::copy(fx.root.join(name), copy.join(name)).unwrap();
    }
    let captures = catalog.location(captures.id).await.unwrap();
    let review = review_onto(&catalog, &captures, &copy).await;
    assert!(review.blocked.is_empty(), "{:?}", review.blocked);
    let remapped =
        catalog.apply_remap(review.id, captures.decision_revision, DiskProbe).await.unwrap();
    assert_eq!(remapped.path, NativePath::from_path(&copy));

    // The moved root is chosen again where it now is.
    let reselected = catalog
        .reselect_location(
            dark_root.id,
            dark_root.decision_revision,
            &NativePath::from_path(&moved),
            &folder_identity(&moved).unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(reselected.path, NativePath::from_path(&moved));
    assert_eq!(catalog.list_locations().await.unwrap().len(), 5);
    assert_eq!(tree(&fx.root), originals, "originals unchanged");
    assert_eq!(tree(&moved), dark_frames, "moved originals unchanged");
}

#[tokio::test]
async fn without_folder_identity_a_stale_root_refuses_and_names_the_way_out() {
    let fx = Fixture::new();
    let volume = fx.root.parent().unwrap().to_path_buf();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    // A volume that records file ids but does not keep them stable.
    let unstable = |path: &Path| {
        let mut registration = registration_at(path);
        registration.identity.volume.file_ids_stable = false;
        registration
    };
    let test = volume.join("Test");
    std::fs::create_dir_all(&test).unwrap();
    std::fs::write(test.join("Ha_001.fits"), b"frame one bytes").unwrap();
    let test_root = catalog.register_location(&unstable(&test)).await.unwrap();
    // The root is renamed; nothing on this volume can prove where it went.
    let renamed = volume.join("Test 1");
    std::fs::rename(&test, &renamed).unwrap();
    let frame = sha_of(&renamed.join("Ha_001.fits"));

    let flats = volume.join("Flats");
    std::fs::create_dir_all(&flats).unwrap();
    let error = catalog.register_location(&unstable(&flats)).await.unwrap_err();
    assert_eq!(kind(&error), "identity_conflict");
    let message = error.to_string();
    assert!(message.contains("\"Test\"") && message.contains("reselect"), "{message}");
    // A folder made at the stored path would let the renamed root register twice.
    assert!(!message.contains("restore"), "{message}");
    // The renamed folder itself is the registered root.
    let error = catalog.register_location(&unstable(&renamed)).await.unwrap_err();
    assert!(error.to_string().contains("\"Test\""), "{error}");
    assert_eq!(catalog.list_locations().await.unwrap().len(), 1, "refusals write nothing");

    // The named way out: reselect the root at its current folder.
    catalog
        .reselect_location(
            test_root.id,
            test_root.decision_revision,
            &NativePath::from_path(&renamed),
            &unstable(&renamed).identity,
        )
        .await
        .unwrap();
    catalog.register_location(&unstable(&flats)).await.unwrap();
    let error = catalog.register_location(&unstable(&renamed)).await.unwrap_err();
    assert!(error.to_string().contains("folder overlaps"), "{error}");
    assert_eq!(sha_of(&renamed.join("Ha_001.fits")), frame, "originals unchanged");
}

/// References read outside the catalog for `assets`: every kind consulted.
fn read_references(assets: &[Asset], references: Vec<AssetReference>) -> LocationReferences {
    LocationReferences {
        assets: assets.iter().map(|asset| asset.id).collect(),
        references,
        consulted: vec![ReferenceKind::Project, ReferenceKind::Calibration],
    }
}

#[tokio::test]
async fn a_reviewed_retire_names_every_reference_and_changes_no_file() {
    let fx = Fixture::new();
    fx.write("Ha_001.fits", b"frame one bytes");
    fx.write("Ha_002.fits", b"frame two bytes");
    let before = tree(&fx.root);
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &location, &["Ha_001.fits", "Ha_002.fits"]).await;
    let assets = catalog.location_assets(location.id).await.unwrap();
    let (session, target, reference) = create_project_reference(&catalog, &assets).await;
    let references = read_references(&assets, vec![reference.clone()]);
    let unplugged = fx.root.with_extension("unplugged");
    std::fs::rename(&fx.root, &unplugged).unwrap();
    let location = catalog
        .mark_location_unavailable(location.id, Availability::Offline, "unplugged")
        .await
        .unwrap();
    let review = catalog.review_retire_location(location.id, &references).await.unwrap();
    assert_eq!(
        (review.location_id, review.location_name.as_str(), &review.root),
        (location.id, "Astro-T7/Captures", &location.path)
    );
    assert_eq!(
        (review.availability, review.expected_revision),
        (Availability::Offline, location.decision_revision)
    );
    let named: BTreeSet<Uuid> = review.assets.iter().map(|copy| copy.asset_id).collect();
    assert_eq!(named, ids_of(&assets));
    assert_eq!(review.sessions.len(), 1, "{:?}", review.sessions);
    assert_eq!(review.sessions[0].session_id, session.id);
    assert_eq!(review.sessions[0].grouping_revision, session.grouping_revision);
    assert_eq!(review.references, vec![reference.clone()]);
    assert_eq!(review.projects.len(), 1);
    assert_eq!(review.projects[0].project_id, reference.id);
    assert_eq!(review.projects[0].lifecycle, platevault_model::ProjectLifecycle::Open);
    assert_eq!(review.consulted, references.consulted);
    assert!(
        review.statement.contains("deletes, moves or modifies no file"),
        "{}",
        review.statement
    );
    let stored = catalog.retire_review(review.id).await.unwrap();
    assert_eq!((stored.references, stored.assets.len()), (review.references.clone(), 2), "durable");
    let stale = location.decision_revision + 1;
    let error = catalog.retire_location(review.id, location.id, stale, &references).await;
    assert_eq!(kind(&error.unwrap_err()), "conflict");
    // A stale revision, or a Project that changed since the review, is refused.
    let changed = AssetReference { revision: reference.revision + 1, ..reference.clone() };
    let refreshed = read_references(&assets, vec![changed]);
    let error =
        catalog.retire_location(review.id, location.id, review.expected_revision, &refreshed);
    assert_eq!(kind(&error.await.unwrap_err()), "conflict");
    let unchanged = catalog.location(location.id).await.unwrap();
    assert_eq!(
        (unchanged.lifecycle, unchanged.decision_revision),
        (LocationLifecycle::Active, location.decision_revision),
        "refusals change nothing"
    );
    let offline_assets = catalog.location_assets(location.id).await.unwrap();
    assert!(offline_assets.iter().all(|asset| asset.availability == Availability::Offline));

    let retired = catalog
        .retire_location(review.id, location.id, review.expected_revision, &references)
        .await
        .unwrap();
    assert_eq!(retired.lifecycle, LocationLifecycle::Retired);
    assert_eq!(retired.decision_revision, location.decision_revision + 1);
    assert_eq!(retired.availability, Availability::Offline, "last-observed state kept");
    let history = catalog.location_assets(location.id).await.unwrap();
    assert_eq!(ids_of(&history), ids_of(&assets));
    assert!(history.iter().all(|asset| asset.availability == Availability::Retired));
    assert_eq!(catalog.asset(assets[0].id).await.unwrap().quality, Quality::Usable);
    let coverage = catalog.target_coverage(target).await.unwrap();
    assert!(
        coverage.contributions.is_empty()
            && coverage.covered_location_ids.is_empty()
            && !coverage.provisional,
        "{coverage:?}"
    );
    // They leave every integration total; the session keeps its exact membership.
    let detail = catalog.session(session.id).await.unwrap();
    assert_eq!(detail.summary.session.asset_ids, session.asset_ids, "membership unchanged");
    assert_eq!(
        (detail.summary.capture_count, detail.summary.availability, detail.summary.provisional),
        (0, Availability::Retired, false)
    );
    let again =
        catalog.retire_location(review.id, location.id, retired.decision_revision, &references);
    assert_eq!(kind(&again.await.unwrap_err()), "invalid_input");
    // The review is single-use, and a retired location is never reselected,
    // rescanned, remapped or decided on, even where its folder returns.
    std::fs::rename(&unplugged, &fx.root).unwrap();
    refuses_reuse_of_retired(&catalog, &fx, &retired, &history[1]).await;
    assert_eq!(tree(&fx.root), before, "originals unchanged");
}

#[tokio::test]
async fn a_missing_project_reference_makes_retire_review_conflict() {
    let fx = Fixture::new();
    fx.write("Ha_001.fits", b"frame one bytes");
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &location, &["Ha_001.fits"]).await;
    let assets = catalog.location_assets(location.id).await.unwrap();
    let (_, _, reference) = create_project_reference(&catalog, &assets).await;

    let mut conn = raw_connection(&fx.db).await;
    sqlx::query("PRAGMA foreign_keys = OFF").execute(&mut conn).await.unwrap();
    sqlx::query("DELETE FROM projects WHERE id = ?1")
        .bind(reference.id.to_string())
        .execute(&mut conn)
        .await
        .unwrap();
    conn.close().await.unwrap();

    let references = read_references(&assets, vec![reference]);
    let error = catalog.review_retire_location(location.id, &references).await.unwrap_err();
    assert_eq!(kind(&error), "conflict", "{error:?}");
    assert_eq!(
        catalog.location(location.id).await.unwrap().lifecycle,
        LocationLifecycle::Active,
        "a stale Project reference does not retire its location"
    );
}

/// A retired location is never reselected, rescanned, remapped or decided on,
/// even where its folder returns, and the refusals change nothing.
async fn refuses_reuse_of_retired(
    catalog: &Catalog,
    fx: &Fixture,
    retired: &Location,
    copy: &Asset,
) {
    let before = tree(&fx.root);
    let root = NativePath::from_path(&fx.root);
    let identity = folder_identity(&fx.root).unwrap();
    let revision = retired.decision_revision;
    let error =
        catalog.reselect_location(retired.id, revision, &root, &identity).await.unwrap_err();
    assert_eq!(kind(&error), "invalid_input");
    assert!(error.to_string().contains("retired"), "{error}");
    assert_eq!(kind(&catalog.begin_scan(retired.id, None).await.unwrap_err()), "invalid_input");
    let night = NativePath::from_path(Path::new("night1"));
    assert_eq!(kind(&catalog.retry_scope(retired.id, night).await.unwrap_err()), "invalid_input");
    let remap = catalog
        .review_remap(retired.id, revision, &root, &identity, VolumeKind::Local, DiskProbe)
        .await;
    assert_eq!(kind(&remap.unwrap_err()), "invalid_input");
    let decided = catalog.set_quality(&[expected(copy)], Quality::Usable, DiskProbe).await;
    assert_eq!(kind(&decided.unwrap_err()), "invalid_input");
    assert_eq!(catalog.location(retired.id).await.unwrap().decision_revision, revision);
    assert_eq!(tree(&fx.root), before, "originals unchanged");
}

#[tokio::test]
async fn a_retire_review_whose_availability_changed_is_refused() {
    let fx = Fixture::new();
    let names = ["Ha_001.fits", "Ha_002.fits"];
    fx.write(names[0], b"frame one bytes");
    fx.write(names[1], b"frame two bytes");
    let before = tree(&fx.root);
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &location, &names).await;
    let assets = catalog.location_assets(location.id).await.unwrap();

    // The review is taken while the drive reads Offline.
    let unplugged = fx.root.with_extension("unplugged");
    std::fs::rename(&fx.root, &unplugged).unwrap();
    let location = catalog
        .mark_location_unavailable(location.id, Availability::Offline, "unplugged")
        .await
        .unwrap();
    let references = read_references(&assets, Vec::new());
    let review = catalog.review_retire_location(location.id, &references).await.unwrap();
    assert_eq!(review.availability, Availability::Offline);

    // The drive returns and a readable rescan of the same files completes; it
    // changes no copy, session or revision, only the availability.
    std::fs::rename(&unplugged, &fx.root).unwrap();
    scan(&catalog, &fx, &location, &names).await;
    let returned = catalog.location(location.id).await.unwrap();
    assert_eq!(
        (returned.availability, returned.decision_revision),
        (Availability::Available, review.expected_revision)
    );

    // The review no longer holds: a Conflict naming the location sends the user
    // back to review, and nothing changes.
    let error = catalog
        .retire_location(review.id, location.id, review.expected_revision, &references)
        .await
        .unwrap_err();
    let response = error.response(None, None);
    assert_eq!(
        (response.code.as_str(), response.identity, response.retry),
        ("conflict", Some(location.id), RetryAction::Review)
    );
    let unchanged = catalog.location(location.id).await.unwrap();
    assert_eq!(
        (unchanged.lifecycle, unchanged.availability, unchanged.decision_revision),
        (LocationLifecycle::Active, Availability::Available, review.expected_revision),
        "refusal changes nothing"
    );

    // A fresh review names the current availability and confirms.
    let fresh = catalog.review_retire_location(location.id, &references).await.unwrap();
    assert_eq!(fresh.availability, Availability::Available);
    let retired = catalog
        .retire_location(fresh.id, location.id, fresh.expected_revision, &references)
        .await
        .unwrap();
    assert_eq!(retired.lifecycle, LocationLifecycle::Retired);
    assert_eq!(tree(&fx.root), before, "originals unchanged");
}

/// Real probe that records whether any source was probed.
struct RecordingProbe(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl SourceProbe for RecordingProbe {
    fn fingerprint(&self, path: &Path) -> Result<ObservationFingerprint, LibraryError> {
        self.0.store(true, std::sync::atomic::Ordering::Release);
        file_fingerprint(path)
    }
    fn root_identity(&self, location: &Location) -> Result<FileIdentity, LibraryError> {
        self.0.store(true, std::sync::atomic::Ordering::Release);
        folder_identity(&location.path.to_path_buf()?)
    }
}

#[tokio::test]
async fn a_decision_on_a_retired_copy_is_refused_before_its_root_is_read() {
    let fx = Fixture::new();
    let names = ["Ha_001.fits", "Ha_002.fits"];
    fx.write(names[0], b"frame one bytes");
    fx.write(names[1], b"frame two bytes");
    let before = tree(&fx.root);
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &location, &names).await;
    let assets = catalog.location_assets(location.id).await.unwrap();
    let unplugged = fx.root.with_extension("unplugged");
    std::fs::rename(&fx.root, &unplugged).unwrap();
    let location = catalog
        .mark_location_unavailable(location.id, Availability::Offline, "unplugged")
        .await
        .unwrap();
    let references = read_references(&assets, Vec::new());
    let review = catalog.review_retire_location(location.id, &references).await.unwrap();
    catalog
        .retire_location(review.id, location.id, review.expected_revision, &references)
        .await
        .unwrap();
    let copy = catalog.asset(assets[0].id).await.unwrap();
    assert_eq!(copy.availability, Availability::Retired);

    let probed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let refuse = |stage: &str| {
        let catalog = &catalog;
        let copy = &copy;
        let probed = &probed;
        let stage = stage.to_owned();
        async move {
            for quality in [Quality::Usable, Quality::Unusable] {
                let probe = RecordingProbe(probed.clone());
                let error =
                    catalog.set_quality(&[expected(copy)], quality, probe).await.unwrap_err();
                let response = error.response(None, None);
                assert_eq!(
                    (response.code.as_str(), response.identity, response.retry),
                    ("invalid_input", Some(copy.id), RetryAction::Review),
                    "{stage}: {error}"
                );
                assert!(error.to_string().contains("retired location"), "{stage}: {error}");
            }
        }
    };
    // Offline, the normal state after a retire, the refusal names the
    // retirement rather than asking to reconnect the drive.
    refuse("offline").await;
    // Where its folder returns, its root is still never probed nor its files hashed.
    std::fs::rename(&unplugged, &fx.root).unwrap();
    refuse("returned").await;
    assert!(!probed.load(std::sync::atomic::Ordering::Acquire), "no retired source is read");
    let kept = catalog.asset(copy.id).await.unwrap();
    assert_eq!((kept.quality, kept.decision_revision), (copy.quality, copy.decision_revision));
    assert_eq!(tree(&fx.root), before, "originals unchanged");
}

#[tokio::test]
async fn a_retired_folder_registers_again_and_counts_each_capture_once() {
    let fx = Fixture::new();
    let names = ["Ha_001.fits", "Ha_002.fits"];
    fx.write(names[0], b"frame one bytes");
    fx.write(names[1], b"frame two bytes");
    let before = tree(&fx.root);
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &location, &names).await;
    let retired_assets = catalog.location_assets(location.id).await.unwrap();
    let reviewed = by_name(&retired_assets, names[0]).clone();
    catalog.set_quality(&[expected(&reviewed)], Quality::Usable, DiskProbe).await.unwrap();
    let session = catalog.list_sessions(&SessionQuery::default()).await.unwrap()[0].session.clone();
    let saved = catalog.save_target(&target("NGC 7000", "ngc 7000"), None).await.unwrap();
    catalog.associate_target(&[expected_session(&session)], saved.candidate.id).await.unwrap();
    let totals = |coverage: &platevault_model::TargetCoverage| {
        (
            coverage_sum(coverage, |c| c.captured_seconds),
            coverage_sum(coverage, |c| c.usable_seconds),
            coverage_sum(coverage, |c| c.unreviewed_seconds),
        )
    };
    assert_eq!(
        totals(&catalog.target_coverage(saved.candidate.id).await.unwrap()),
        (600.0, 300.0, 300.0)
    );

    // The root is lost while a scan runs; that scan settles as Failed.
    let unplugged = fx.root.with_extension("unplugged");
    std::fs::rename(&fx.root, &unplugged).unwrap();
    let operation = catalog.begin_scan(location.id, None).await.unwrap();
    let location = catalog
        .mark_location_unavailable(location.id, Availability::Offline, "unplugged")
        .await
        .unwrap();
    let references = read_references(&retired_assets, Vec::new());
    let review = catalog.review_retire_location(location.id, &references).await.unwrap();
    // Retirement waits for the Running scan of the location, naming it.
    let error = catalog
        .retire_location(review.id, location.id, review.expected_revision, &references)
        .await
        .unwrap_err();
    let response = error.response(None, None);
    assert_eq!((response.code.as_str(), response.identity), ("conflict", Some(operation.id)));
    catalog.abort_scan(operation.id, ScanState::Failed, "volume gone").await.unwrap();
    catalog
        .retire_location(review.id, location.id, review.expected_revision, &references)
        .await
        .unwrap();

    // The same folder returns and registers again as a new location.
    std::fs::rename(&unplugged, &fx.root).unwrap();
    let again = catalog.register_location(&fx.registration()).await.unwrap();
    assert_ne!(again.id, location.id);
    assert_eq!(again.lifecycle, LocationLifecycle::Active);
    scan(&catalog, &fx, &again, &names).await;
    let fresh = catalog.location_assets(again.id).await.unwrap();
    assert!(ids_of(&fresh).is_disjoint(&ids_of(&retired_assets)), "new asset identities");
    assert!(
        fresh.iter().all(|asset| asset.quality == Quality::Unreviewed
            && asset.availability == Availability::Available),
        "no retired decision transfers"
    );

    // The copies form their own session, which counts toward the Target only once
    // associated, each capture once: retired copies are neither totals nor candidates.
    let summaries = catalog.list_sessions(&SessionQuery::default()).await.unwrap();
    let renewed_session = session_holding(&summaries, &fresh);
    assert_ne!(renewed_session.id, session.id, "the retired session absorbs nothing");
    let coverage = catalog.target_coverage(saved.candidate.id).await.unwrap();
    assert!(coverage.contributions.is_empty(), "no association transfers: {coverage:?}");
    catalog
        .associate_target(&[expected_session(&renewed_session)], saved.candidate.id)
        .await
        .unwrap();
    let coverage = catalog.target_coverage(saved.candidate.id).await.unwrap();
    assert_eq!(totals(&coverage), (600.0, 0.0, 600.0), "{coverage:?}");
    assert_eq!(coverage.covered_location_ids, vec![again.id]);
    assert!(!coverage.provisional, "{coverage:?}");
    let counted: u64 = summaries.iter().map(|summary| summary.capture_count).sum();
    assert_eq!(counted, 2, "{summaries:?}");
    assert!(summaries.iter().all(|summary| !summary.provisional), "{summaries:?}");

    // A reviewed copy is never joined to its byte-identical retired twin.
    let renewed = by_name(&fresh, names[0]).clone();
    let decided = catalog.set_quality(&[expected(&renewed)], Quality::Usable, DiskProbe).await;
    let digest = decided.unwrap()[0].fingerprint.content_sha256.clone();
    let twin = catalog.asset(reviewed.id).await.unwrap();
    assert_eq!(digest, twin.fingerprint.content_sha256, "byte-identical");
    let holder = renewed_session.id;
    let members = catalog.session(holder).await.unwrap().members;
    let member = members.iter().find(|member| member.copies.contains(&renewed.id)).unwrap();
    assert_eq!(member.copies, vec![renewed.id], "{members:?}");
    let coverage = catalog.target_coverage(saved.candidate.id).await.unwrap();
    assert_eq!(totals(&coverage), (600.0, 300.0, 300.0), "{coverage:?}");
    assert_eq!(tree(&fx.root), before, "originals unchanged");
}

/// The current session holding every one of these assets.
fn session_holding(summaries: &[persistence_library::SessionSummary], assets: &[Asset]) -> Session {
    let ids = ids_of(assets);
    let holders: Vec<&Session> = summaries
        .iter()
        .map(|summary| &summary.session)
        .filter(|session| session.asset_ids.iter().any(|id| ids.contains(id)))
        .collect();
    assert_eq!(holders.len(), 1, "{summaries:?}");
    assert_eq!(holders[0].asset_ids.iter().copied().collect::<BTreeSet<_>>(), ids);
    holders[0].clone()
}

/// LIB-FR-15, D11: a session whose assets all belong to Retired locations never
/// absorbs new assets. Copies of its re-registered folder form a new session from
/// their own evidence; no quality decision, Target or equipment association or
/// catalog correction of the retired copies transfers to them.
#[tokio::test]
async fn a_re_registered_folder_forms_new_sessions_that_inherit_nothing_retired() {
    let fx = Fixture::new();
    let names = ["Ha_001.fits", "Ha_002.fits"];
    fx.write(names[0], b"frame one bytes");
    fx.write(names[1], b"frame two bytes");
    let before = tree(&fx.root);
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &location, &names).await;
    let assets = catalog.location_assets(location.id).await.unwrap();
    catalog
        .set_quality(&[expected(by_name(&assets, names[0]))], Quality::Usable, DiskProbe)
        .await
        .unwrap();
    // A catalog correction outside capture identity keeps the session.
    let corrected = by_name(&assets, names[1]).clone();
    let correction =
        CorrectionInput { asset_id: corrected.id, field: "object".into(), value: "M 31".into() };
    catalog
        .apply_correction_and_regroup(&[expected(&corrected)], &[correction], group)
        .await
        .unwrap();
    let session = catalog.list_sessions(&SessionQuery::default()).await.unwrap()[0].session.clone();
    assert_eq!(session.asset_ids.iter().copied().collect::<BTreeSet<_>>(), ids_of(&assets));
    let saved = catalog.save_target(&target("NGC 7000", "ngc 7000"), None).await.unwrap();
    catalog.associate_target(&[expected_session(&session)], saved.candidate.id).await.unwrap();
    let session = catalog.session(session.id).await.unwrap().summary.session;
    let equipment = saved_equipment(&catalog).await;
    catalog.confirm_equipment(&[expected_session(&session)], equipment.id).await.unwrap();
    let decisions = |associations: Vec<Association>| {
        associations
            .into_iter()
            .map(|a| (a.kind, a.state, a.subject_id, a.decision_revision))
            .collect::<Vec<_>>()
    };
    let confirmed = decisions(catalog.associations(session.id).await.unwrap());
    assert_eq!(confirmed.len(), 2);
    assert!(confirmed.iter().all(|(_, state, _, _)| *state == AssociationState::Confirmed));

    let unplugged = fx.root.with_extension("unplugged");
    std::fs::rename(&fx.root, &unplugged).unwrap();
    let location = catalog
        .mark_location_unavailable(location.id, Availability::Offline, "unplugged")
        .await
        .unwrap();
    let references = read_references(&assets, Vec::new());
    let review = catalog.review_retire_location(location.id, &references).await.unwrap();
    catalog
        .retire_location(review.id, location.id, review.expected_revision, &references)
        .await
        .unwrap();

    std::fs::rename(&unplugged, &fx.root).unwrap();
    let again = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &again, &names).await;
    let fresh = catalog.location_assets(again.id).await.unwrap();
    assert!(
        fresh.iter().all(|asset| asset.quality == Quality::Unreviewed
            && asset.quality_basis.is_none()
            && asset.effective == asset.observed),
        "no retired quality decision or correction transfers: {fresh:?}"
    );

    // The retired session keeps exactly its retired copies and confirmations as
    // history; the new copies form a new session that inherits none of them.
    let summaries = catalog.list_sessions(&SessionQuery::default()).await.unwrap();
    let renewed = session_holding(&summaries, &fresh);
    assert_ne!(renewed.id, session.id, "the retired session absorbs no new asset");
    let history = catalog.session(session.id).await.unwrap();
    assert_eq!(history.summary.session.asset_ids, session.asset_ids);
    assert!(history.summary.successors.is_empty(), "{history:?}");
    assert_eq!(decisions(catalog.associations(session.id).await.unwrap()), confirmed);
    let inherited = catalog.associations(renewed.id).await.unwrap();
    assert!(inherited.is_empty(), "it starts from its own evidence: {inherited:?}");
    let coverage = catalog.target_coverage(saved.candidate.id).await.unwrap();
    assert!(coverage.contributions.is_empty(), "{coverage:?}");
    assert_eq!(tree(&fx.root), before, "originals unchanged");
}

/// A session holding copies in an Active and a Retired location still absorbs
/// new assets: when the retired folder registers again, its new copy joins that
/// session, which keeps its id and gains no successor. The retired copy stays
/// outside every total.
#[tokio::test]
async fn a_session_with_an_active_copy_absorbs_its_re_registered_retired_folder() {
    let fx = Fixture::new();
    fx.write("Ha_001.fits", b"frame on the T7");
    let cold = fx.temp.path().join("Cold-1");
    std::fs::create_dir_all(&cold).unwrap();
    std::fs::write(cold.join("Ha_002.fits"), b"frame on the cold drive").unwrap();
    let before = (tree(&fx.root), tree(&cold));
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let active = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &active, &["Ha_001.fits"]).await;
    let retiring = catalog.register_location(&registration_at(&cold)).await.unwrap();
    scan_at(&catalog, &retiring, &cold, &["Ha_002.fits"]).await;
    let retired_copies = catalog.location_assets(retiring.id).await.unwrap();
    let mut held = catalog.location_assets(active.id).await.unwrap();
    held.extend(retired_copies.iter().cloned());
    for asset in &held {
        catalog.set_quality(&[expected(asset)], Quality::Usable, DiskProbe).await.unwrap();
    }
    let sessions = catalog.list_sessions(&SessionQuery::default()).await.unwrap();
    assert_eq!(sessions.len(), 1, "one capture key across both locations: {sessions:?}");
    let session = sessions[0].session.clone();
    assert_eq!(session.asset_ids.iter().copied().collect::<BTreeSet<_>>(), ids_of(&held));
    let saved = catalog.save_target(&target("NGC 7000", "ngc 7000"), None).await.unwrap();
    catalog.associate_target(&[expected_session(&session)], saved.candidate.id).await.unwrap();
    let totals = |coverage: &platevault_model::TargetCoverage| {
        (
            coverage_sum(coverage, |c| c.captured_seconds),
            coverage_sum(coverage, |c| c.usable_seconds),
            coverage_sum(coverage, |c| c.unreviewed_seconds),
        )
    };
    let coverage = catalog.target_coverage(saved.candidate.id).await.unwrap();
    assert_eq!(totals(&coverage), (600.0, 600.0, 0.0), "{coverage:?}");

    // Cold-1 is retired: its copy leaves every total.
    let unplugged = cold.with_extension("unplugged");
    std::fs::rename(&cold, &unplugged).unwrap();
    let retiring = catalog
        .mark_location_unavailable(retiring.id, Availability::Offline, "unplugged")
        .await
        .unwrap();
    let references = read_references(&retired_copies, Vec::new());
    let review = catalog.review_retire_location(retiring.id, &references).await.unwrap();
    catalog
        .retire_location(review.id, retiring.id, review.expected_revision, &references)
        .await
        .unwrap();
    let coverage = catalog.target_coverage(saved.candidate.id).await.unwrap();
    assert_eq!(totals(&coverage), (300.0, 300.0, 0.0), "{coverage:?}");

    // Its folder registers again. The session still holds an Active copy, so it
    // absorbs the new copy: same id, no successor, every copy a member.
    std::fs::rename(&unplugged, &cold).unwrap();
    let again = catalog.register_location(&registration_at(&cold)).await.unwrap();
    scan_at(&catalog, &again, &cold, &["Ha_002.fits"]).await;
    let fresh = catalog.location_assets(again.id).await.unwrap();
    let sessions = catalog.list_sessions(&SessionQuery::default()).await.unwrap();
    assert_eq!(sessions.len(), 1, "no new session: {sessions:?}");
    let kept = catalog.session(session.id).await.unwrap().summary;
    assert!(kept.successors.is_empty(), "{kept:?}");
    held.extend(fresh.iter().cloned());
    assert_eq!(kept.session.asset_ids.iter().copied().collect::<BTreeSet<_>>(), ids_of(&held));
    assert_eq!(kept.capture_count, 2, "the retired copy is not counted: {kept:?}");

    // The retired copy stays out of totals; the new copy counts Unreviewed.
    let coverage = catalog.target_coverage(saved.candidate.id).await.unwrap();
    assert_eq!(totals(&coverage), (600.0, 300.0, 300.0), "{coverage:?}");
    let covered: Vec<Uuid> =
        [active.id, again.id].into_iter().collect::<BTreeSet<_>>().into_iter().collect();
    assert_eq!(coverage.covered_location_ids, covered);
    assert!(!coverage.provisional, "{coverage:?}");
    assert_eq!((tree(&fx.root), tree(&cold)), before, "originals unchanged");
}

#[tokio::test]
async fn a_deleted_root_without_folder_identity_is_freed_by_a_reviewed_retire() {
    let fx = Fixture::new();
    let volume = fx.root.parent().unwrap().to_path_buf();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    // No stable folder identity, as on Windows NTFS or exFAT, msdos and SMB volumes.
    let unstable = |path: &Path| {
        let mut registration = registration_at(path);
        registration.identity.volume.file_ids_stable = false;
        registration
    };
    let test = volume.join("Test");
    std::fs::create_dir_all(&test).unwrap();
    let test_root = catalog.register_location(&unstable(&test)).await.unwrap();
    // The root is deleted: no folder can ever be reselected for it.
    std::fs::remove_dir_all(&test).unwrap();
    let flats = volume.join("Flats");
    std::fs::create_dir_all(&flats).unwrap();
    std::fs::write(flats.join("Flat_001.fits"), b"flat frame bytes").unwrap();
    let flat = sha_of(&flats.join("Flat_001.fits"));

    // The refusal names both ways out.
    // Unstable ids get reused by unrelated folders; the new folder carrying the
    // deleted root's id must prove nothing.
    let mut reused = unstable(&flats);
    reused.identity.file_id.clone_from(&test_root.identity.file_id);
    let error = catalog.register_location(&reused).await.unwrap_err();
    assert_eq!(kind(&error), "identity_conflict");
    let message = error.to_string();
    assert!(
        message.contains("\"Test\"")
            && message.contains("reselect")
            && message.contains("Retire location"),
        "{message}"
    );
    assert!(!message.contains("restore"), "{message}");

    // Recovery: review and confirm Retire location for the deleted root.
    let references = read_references(&[], Vec::new());
    let review = catalog.review_retire_location(test_root.id, &references).await.unwrap();
    assert_eq!((&review.root, review.assets.len()), (&test_root.path, 0));
    catalog
        .retire_location(review.id, test_root.id, test_root.decision_revision, &references)
        .await
        .unwrap();
    let flats_root = catalog.register_location(&unstable(&flats)).await.unwrap();
    // The deleted folder, made again, is a new location.
    std::fs::create_dir_all(&test).unwrap();
    let again = catalog.register_location(&unstable(&test)).await.unwrap();
    assert_ne!(again.id, test_root.id);
    assert_eq!(catalog.list_locations().await.unwrap().len(), 3);
    assert_eq!(flats_root.lifecycle, LocationLifecycle::Active);
    assert_eq!(sha_of(&flats.join("Flat_001.fits")), flat, "originals unchanged");
}

#[tokio::test]
async fn root_loss_during_a_subtree_retry_changes_availability_only_inside_its_scope() {
    let fx = Fixture::new();
    fx.write("night1/Ha_001.fits", b"frame one");
    fx.write("night2/Ha_002.fits", b"frame two");
    let before = tree(&fx.root);
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    scan(&catalog, &fx, &location, &["night1/Ha_001.fits", "night2/Ha_002.fits"]).await;
    let night1 = NativePath::from_path(Path::new("night1"));

    let operation = catalog.retry_scope(location.id, night1.clone()).await.unwrap();
    let root = DiskProbe.root_identity(&location).unwrap();
    // The walker reports root continuity loss at the location root path.
    let lost = ScanIssue {
        relative_path: root_scope(),
        reason: "location root became unavailable during the scan".into(),
        availability: Availability::Offline,
    };
    let observation = ScanObservation {
        location_id: location.id,
        root_identity: root,
        files: Vec::new(),
        issues: vec![lost],
        complete_scopes: Vec::new(),
        incomplete_scopes: vec![night1.clone()],
        progress: ScanProgress::default(),
        state: ScanState::Failed,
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
    assert_eq!(failed.state, ScanState::Failed);
    assert!(failed.issues.iter().any(|issue| issue.relative_path == root_scope()), "reported");
    assert_eq!(failed.incomplete_scopes, vec![night1], "{failed:?}");
    let assets = catalog.location_assets(location.id).await.unwrap();
    assert_eq!(by_name(&assets, "Ha_001.fits").availability, Availability::Offline);
    assert_eq!(
        by_name(&assets, "Ha_002.fits").availability,
        Availability::Available,
        "siblings outside the retried scope keep their state"
    );

    // An issue for a path the operation never covered is refused, not applied.
    let operation =
        catalog.retry_scope(location.id, NativePath::from_path(Path::new("night1"))).await.unwrap();
    let outside = ScanBatch {
        issues: vec![ScanIssue {
            relative_path: NativePath::from_path(Path::new("night2")),
            reason: "listing interrupted".into(),
            availability: Availability::Unreadable,
        }],
        ..ScanBatch::default()
    };
    let root = DiskProbe.root_identity(&location).unwrap();
    let error = catalog.apply_scan_batch(operation.id, &root, &outside, group).await.unwrap_err();
    assert_eq!(kind(&error), "invalid_input");
    let assets = catalog.location_assets(location.id).await.unwrap();
    assert_eq!(by_name(&assets, "Ha_002.fits").availability, Availability::Available);
    assert_eq!(tree(&fx.root), before);
}

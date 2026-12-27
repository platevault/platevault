use super::*;

/// Without folder identity (non-Unix hosts) roots compare by canonical path only.
#[test]
fn roots_without_folder_identity_overlap_only_by_canonical_path() {
    let volume = plan_volume("vol");
    let root =
        |path: &str| CanonicalRoot { path: NativePath::from_path(Path::new(path)), ancestry: None };
    assert!(!root("/D/Backup/2024").overlaps(&root("/D/Astro/2024"), &volume));
    assert!(root("/D/Astro").overlaps(&root("/D/Astro/2024"), &volume));
    assert!(root("/D/Astro/2024").overlaps(&root("/D/Astro"), &volume));
    let unix = CanonicalRoot {
        path: NativePath::from_path(Path::new("/D/x")),
        ancestry: Some(vec![(1, 2)]),
    };
    assert!(!unix.overlaps(&root("/D/y"), &volume), "identity needs it on both sides");
    let recorded = FileIdentity {
        volume: VolumeIdentity { file_ids_stable: true, ..volume },
        file_id: Some("2".into()),
    };
    assert!(!root("/D/x").descends_from(&recorded), "no ancestry, no identity claim");
    assert!(unix.descends_from(&recorded));
    let with_handle = FileIdentity { file_id: Some("2:1-0a0b".into()), ..recorded };
    assert!(unix.descends_from(&with_handle), "the inode number of a Linux file id");
}

/// A real folder registered on a volume with remount-stable folder ids.
#[cfg(unix)]
fn stable_registration(path: &Path) -> LocationRegistration {
    use std::os::unix::fs::MetadataExt;
    let inode = std::fs::symlink_metadata(path).unwrap().ino();
    let handle = fs_file_handle_linux::of_path(path).unwrap();
    LocationRegistration {
        name: path.file_name().unwrap().to_string_lossy().into_owned(),
        path: NativePath::from_path(path),
        role: LocationRole::Captures,
        identity: FileIdentity {
            volume: VolumeIdentity { file_ids_stable: true, ..plan_volume("search-vol") },
            file_id: Some(FileIdentity::unix_file_id(inode, handle.as_deref())),
        },
        volume_kind: VolumeKind::Local,
    }
}

#[cfg(unix)]
fn digest_of(path: &Path) -> String {
    hex::encode(Sha256::digest(std::fs::read(path).unwrap()))
}

/// The stale-root search runs off the writer lock: while it is held, a target save
/// commits, and the registration commits once the search finishes.
#[cfg(unix)]
#[tokio::test]
async fn a_slow_stale_root_search_never_blocks_catalog_writes() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = Arc::new(Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap());
    let (test, flats) = (dir.path().join("Test"), dir.path().join("Flats"));
    std::fs::create_dir_all(&test).unwrap();
    std::fs::create_dir_all(&flats).unwrap();
    std::fs::write(flats.join("Flat_001.fits"), b"flat frame bytes").unwrap();
    let original = digest_of(&flats.join("Flat_001.fits"));
    catalog.register_location(&stable_registration(&test)).await.unwrap();
    std::fs::remove_dir_all(&test).unwrap();

    // The search signals that it started, then waits until it is released.
    let (started, searching) = tokio::sync::oneshot::channel::<()>();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let mut started = Some(started);
    catalog
        .set_stale_search_hook(move || {
            if let Some(started) = started.take() {
                let _ = started.send(());
            }
            let _ = released.recv();
        })
        .await;
    let registering = tokio::spawn({
        let catalog = Arc::clone(&catalog);
        let registration = stable_registration(&flats);
        async move { catalog.register_location(&registration).await }
    });
    tokio::time::timeout(Duration::from_secs(20), searching).await.unwrap().unwrap();

    let target = TargetCandidate { aliases: Vec::new(), ..large_target() };
    let saved =
        tokio::time::timeout(Duration::from_secs(5), catalog.save_target(&target, None)).await;
    assert!(saved.is_ok(), "a target save waited for the stale-root search");
    saved.unwrap().unwrap();
    release.send(()).unwrap();
    let registered =
        tokio::time::timeout(Duration::from_secs(20), registering).await.unwrap().unwrap().unwrap();
    assert_eq!(registered.path, NativePath::from_path(&flats));
    assert_eq!(catalog.list_locations().await.unwrap().len(), 2);
    assert_eq!(digest_of(&flats.join("Flat_001.fits")), original, "originals unchanged");
}

/// Install a hook that runs `change` on the `n`th stale-root search (from 0) and
/// counts the searches.
#[cfg(unix)]
async fn change_during_searches(
    catalog: &Catalog,
    mut change: impl FnMut(usize) + Send + 'static,
) -> Arc<std::sync::atomic::AtomicUsize> {
    let searches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = Arc::clone(&searches);
    catalog.set_stale_search_hook(move || change(counted.fetch_add(1, Ordering::SeqCst))).await;
    searches
}

/// Roots that change while the candidate is searched are searched again before the
/// change commits: a root moved into the candidate during the first search is found
/// by the second, and stale roots that keep changing end in a retryable conflict.
#[cfg(unix)]
#[tokio::test]
async fn roots_that_change_during_the_search_are_searched_again_before_commit() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
    let folder = |name: &str| {
        let path = dir.path().join(name);
        std::fs::create_dir_all(&path).unwrap();
        path
    };
    let (test, darks, archive) = (folder("Test"), folder("Darks"), folder("Archive"));
    std::fs::write(darks.join("Dark_001.fits"), b"dark frame bytes").unwrap();
    let original = digest_of(&darks.join("Dark_001.fits"));
    catalog.register_location(&stable_registration(&test)).await.unwrap();
    catalog.register_location(&stable_registration(&darks)).await.unwrap();
    // The deleted folder stays open so ext4/XFS cannot hand its inode to a folder
    // made later (R1 below); that reuse is a documented residual not covered here.
    let _held = std::fs::File::open(&test).unwrap();
    std::fs::remove_dir_all(&test).unwrap();

    // Darks moves into the candidate while the first search runs.
    let moved = archive.join("Darks");
    let searches = change_during_searches(&catalog, {
        let (darks, moved) = (darks.clone(), moved.clone());
        move |search| {
            if search == 0 {
                std::fs::rename(&darks, &moved).unwrap();
            }
        }
    })
    .await;
    let error = catalog.register_location(&stable_registration(&archive)).await.unwrap_err();
    assert_eq!(searches.load(Ordering::SeqCst), 2, "searched again for the moved root");
    assert_eq!(error.code().as_str(), "identity_conflict");
    let found = std::fs::canonicalize(&moved).unwrap().display().to_string();
    let message = error.to_string();
    assert!(message.contains("\"Darks\"") && message.contains(&found), "{message}");
    assert_eq!(catalog.list_locations().await.unwrap().len(), 2, "refusals write nothing");

    // Each search, one more registered root stops resolving: after the bounded
    // searches the change is refused as a conflict on the last of them.
    let mut others = Vec::new();
    for name in ["R1", "R2", "R3"] {
        others.push(catalog.register_location(&stable_registration(&folder(name))).await.unwrap());
    }
    let gone: Vec<PathBuf> = others.iter().map(|other| other.path.to_path_buf().unwrap()).collect();
    let searches = change_during_searches(&catalog, move |search| {
        if let Some(path) = gone.get(search) {
            std::fs::remove_dir(path).unwrap();
        }
    })
    .await;
    let flats = folder("Flats");
    let error = catalog.register_location(&stable_registration(&flats)).await.unwrap_err();
    assert_eq!(searches.load(Ordering::SeqCst), STALE_ROOT_SEARCH_ATTEMPTS);
    let response = error.response(None, None);
    assert_eq!((response.code.as_str(), response.identity), ("conflict", Some(others[2].id)));
    assert_eq!(catalog.list_locations().await.unwrap().len(), 5, "refusals write nothing");
    assert_eq!(digest_of(&moved.join("Dark_001.fits")), original, "originals unchanged");
}

/// A search stops at its folder or time bound and is then incomplete, never
/// absent. A search stopped by the time bound says it can be retried.
#[cfg(unix)]
#[test]
fn the_stale_root_search_is_bounded_by_folders_and_time() {
    let dir = tempfile::tempdir().unwrap();
    for folder in ["a/b", "c"] {
        std::fs::create_dir_all(dir.path().join(folder)).unwrap();
    }
    let wanted = [(0, 0)];
    let bounds = |folders, seconds| SearchBounds { folders, time: Duration::from_secs(seconds) };
    let search = |bounds| search_folders(dir.path(), &wanted, bounds);
    assert!(matches!(search(STALE_ROOT_SEARCH), FolderSearch::Absent));
    let FolderSearch::Incomplete(reason) = search(bounds(2, 10)) else {
        panic!("the folder bound was not applied");
    };
    assert!(reason.contains("more than 2 folders"), "{reason}");
    let FolderSearch::Incomplete(reason) = search(bounds(100, 0)) else {
        panic!("the time bound was not applied");
    };
    assert!(reason.contains("longer than 0 s") && reason.contains("can be retried"), "{reason}");
}

use super::*;

/// Constitution §I regression: a symlinked subdirectory reachable from the
/// scan root must not be traversed unless `follow_symlinks` is enabled.
#[cfg(unix)]
#[test]
fn symlinked_subdir_not_traversed_by_default() {
    use std::os::unix::fs::symlink;

    let tmp = tmpdir();
    let real_target = tmp.path().join("real_target");
    fs::create_dir_all(&real_target).unwrap();
    write_file(&real_target, "hidden.fits", b"hidden");

    let scan_root_dir = tmp.path().join("scan_root");
    fs::create_dir_all(&scan_root_dir).unwrap();
    symlink(&real_target, scan_root_dir.join("linked")).unwrap();

    let items = scan_root(&scan_root_dir, &ScanOptions::default()).unwrap().items;
    assert!(items.is_empty(), "must not see files behind an un-enabled symlink");
}

#[cfg(unix)]
#[test]
fn symlinked_subdir_traversed_when_follow_symlinks_enabled() {
    use std::os::unix::fs::symlink;

    let tmp = tmpdir();
    let real_target = tmp.path().join("real_target");
    fs::create_dir_all(&real_target).unwrap();
    write_file(&real_target, "visible.fits", b"visible");

    let scan_root_dir = tmp.path().join("scan_root");
    fs::create_dir_all(&scan_root_dir).unwrap();
    symlink(&real_target, scan_root_dir.join("linked")).unwrap();

    let options = ScanOptions { follow_symlinks: true, workers: None };
    let items = scan_root(&scan_root_dir, &options).unwrap().items;
    assert_eq!(items.len(), 1, "symlinked subdir is traversed when explicitly enabled");
}

/// Create a directory junction, the reparse-point kind `is_symlink()` does
/// **not** report. Uses the `mklink /J` shell builtin (junctions need no
/// admin privilege, unlike symlinks) rather than adding a dependency for
/// two tests — the same approach as `fs_pathsafe`'s junction test.
#[cfg(windows)]
fn make_junction(link: &std::path::Path, target: &std::path::Path) {
    let status = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J", link.to_str().unwrap(), target.to_str().unwrap()])
        .status()
        .expect("mklink invocation failed");
    assert!(status.success(), "mklink /J failed to create the test junction");
}

/// Windows-only counterpart to the two `cfg(unix)` symlink tests above.
///
/// The Unix tests give no evidence about Windows: a followed junction can
/// walk the scan into a loop or onto an unrelated drive and produce inbox
/// items the user never pointed at (constitution product constraints).
#[cfg(windows)]
#[test]
fn junction_subdir_not_traversed_by_default() {
    let tmp = tmpdir();
    let real_target = tmp.path().join("real_target");
    fs::create_dir_all(&real_target).unwrap();
    write_file(&real_target, "hidden.fits", b"hidden");

    let scan_root_dir = tmp.path().join("scan_root");
    fs::create_dir_all(&scan_root_dir).unwrap();
    make_junction(&scan_root_dir.join("junction_to_target"), &real_target);

    let items = scan_root(&scan_root_dir, &ScanOptions::default()).unwrap().items;
    assert!(items.is_empty(), "must not see files behind an un-enabled junction");
}

/// The opt-in direction, mirroring
/// `symlinked_subdir_traversed_when_follow_symlinks_enabled`.
#[cfg(windows)]
#[test]
fn junction_subdir_traversed_when_follow_symlinks_enabled() {
    let tmp = tmpdir();
    let real_target = tmp.path().join("real_target");
    fs::create_dir_all(&real_target).unwrap();
    write_file(&real_target, "visible.fits", b"visible");

    let scan_root_dir = tmp.path().join("scan_root");
    fs::create_dir_all(&scan_root_dir).unwrap();
    make_junction(&scan_root_dir.join("junction_to_target"), &real_target);

    let options = ScanOptions { follow_symlinks: true, workers: None };
    let items = scan_root(&scan_root_dir, &options).unwrap().items;
    assert_eq!(items.len(), 1, "junction is traversed when explicitly enabled");
}

/// Directory link usable on both lanes: a symlink on Unix, a junction on
/// Windows, where `is_symlink()` does not report the reparse point.
fn link_dir(link: &Path, target: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    make_junction(link, target);
}

/// A link back to an ancestor is re-entered without a visited set, so the
/// one real directory is inventoried once per re-entry — 16 items where one
/// is expected. The walk still ends, because each re-entry adds a link
/// component and the OS caps symlink resolution (`ELOOP`), so the bound
/// comes from the platform rather than from the walker.
#[test]
fn opt_in_traversal_terminates_on_a_directory_cycle() {
    let tmp = tmpdir();
    let root = tmp.path().join("library");
    let frames = root.join("frames");
    fs::create_dir_all(&frames).unwrap();
    write_file(&frames, "light_001.fits", b"light");
    link_dir(&frames.join("back_to_root"), &root);

    let options = ScanOptions { follow_symlinks: true, workers: None };
    let items = scan_root(&root, &options).unwrap().items;
    assert_eq!(items.len(), 1, "the one real frame is inventoried exactly once");
}

/// Constitution §I: the root itself is a link, and `is_dir()` follows it, so
/// the default scan walked into it. The gate applies to the root on the same
/// terms as to any entry below it.
#[test]
fn symlinked_scan_root_rejected_by_default() {
    let tmp = tmpdir();
    let real_root = tmp.path().join("real_root");
    fs::create_dir_all(&real_root).unwrap();
    write_file(&real_root, "hidden.fits", b"hidden");

    let linked_root = tmp.path().join("linked_root");
    link_dir(&linked_root, &real_root);

    let error = scan_root(&linked_root, &ScanOptions::default())
        .expect_err("a symlinked root must be refused while following is disabled");
    assert!(
        error.contains("scan root is unusable"),
        "error must name the root as unusable, got: {error}"
    );
}

#[test]
fn symlinked_scan_root_accepted_when_follow_symlinks_enabled() {
    let tmp = tmpdir();
    let real_root = tmp.path().join("real_root");
    fs::create_dir_all(&real_root).unwrap();
    write_file(&real_root, "visible.fits", b"visible");

    let linked_root = tmp.path().join("linked_root");
    link_dir(&linked_root, &real_root);

    let options = ScanOptions { follow_symlinks: true, workers: None };
    let items = scan_root(&linked_root, &options).unwrap().items;
    assert_eq!(items.len(), 1, "a symlinked root is walkable when explicitly enabled");
}

/// Multi-leaf sort-order is deterministic regardless of OS readdir ordering
/// and regardless of whether the sequential or parallel code path is used.
///
/// Three sibling leaf directories are compared: the expected order is
/// ascending by relative path, which is what the sort at the end of
/// `scan_root` guarantees.
#[test]
fn multi_leaf_relative_path_sort_order() {
    let tmp = tmpdir();
    for name in &["zz_folder", "aa_folder", "mm_folder"] {
        let dir = tmp.path().join(name);
        fs::create_dir_all(&dir).unwrap();
        write_file(&dir, "frame.fits", b"dummy");
    }

    let expected = ["aa_folder", "mm_folder", "zz_folder"];

    // Sequential path (production default).
    let items_seq = scan_root(tmp.path(), &ScanOptions::default()).unwrap().items;
    assert_eq!(items_seq.len(), 3);
    for (item, exp) in items_seq.iter().zip(expected.iter()) {
        assert!(
            item.folder_path.ends_with(exp),
            "sequential: expected suffix {exp}, got {:?}",
            item.folder_path
        );
    }

    // Parallel path (workers=2 exercises the thread-scope branch).
    let opts_par = ScanOptions { follow_symlinks: false, workers: Some(2) };
    let items_par = scan_root(tmp.path(), &opts_par).unwrap().items;
    assert_eq!(items_par.len(), 3);
    for (item, exp) in items_par.iter().zip(expected.iter()) {
        assert!(
            item.folder_path.ends_with(exp),
            "parallel: expected suffix {exp}, got {:?}",
            item.folder_path
        );
    }
}

/// An unreadable / corrupt file in one leaf must not abort the scan;
/// the other leaves must still be returned. Exercises the PARALLEL path
/// (sequential coverage lives in `no_masters_for_dummy_fits_content`).
#[test]
fn bad_file_does_not_abort_parallel_scan() {
    let tmp = tmpdir();

    // Leaf A: good files.
    let good = tmp.path().join("good");
    fs::create_dir_all(&good).unwrap();
    write_file(&good, "frame_001.fits", b"dummy fits");
    write_file(&good, "frame_002.fits", b"dummy fits");

    // Leaf B: a file whose content is not valid FITS/XISF (unreadable
    // header) — must not propagate an error that kills the scan.
    let bad = tmp.path().join("bad");
    fs::create_dir_all(&bad).unwrap();
    write_file(&bad, "corrupt.fits", b"this is not a fits header at all");

    let opts = ScanOptions { follow_symlinks: false, workers: Some(2) };
    let items = scan_root(tmp.path(), &opts).unwrap().items;

    // Both leaves must appear (bad content is tolerated, not fatal).
    assert_eq!(items.len(), 2, "corrupt file in one leaf must not drop the other leaf");

    // The corrupt leaf still produces an item (the file is listed), but
    // master detection silently returns nothing for unreadable headers.
    let bad_item = items.iter().find(|i| i.folder_path.ends_with("bad")).unwrap();
    assert_eq!(bad_item.fits_files.len(), 1);
    assert!(bad_item.masters.is_empty(), "corrupt file must not be reported as a master");
}

/// An unreadable subdir (chmod 000) must not abort the scan.
///
/// The readable sibling must still be returned as an item, and the
/// unreadable dir must appear exactly once in `warnings`. The root itself
/// remains readable, so `scan_root` returns `Ok`.
///
/// Permission changes are Unix-only; the test is gated on `cfg(unix)` and
/// skipped automatically when chmod had no effect (e.g. running as root).
#[cfg(unix)]
#[test]
fn unreadable_subdir_produces_warning_not_error() {
    use std::os::unix::fs::PermissionsExt;

    // Defined before any statements so `clippy::items_after_statements` is satisfied.
    struct RestorePerms(std::path::PathBuf);
    impl Drop for RestorePerms {
        fn drop(&mut self) {
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
        }
    }

    let tmp = tmpdir();

    // Readable leaf with real files.
    let good = tmp.path().join("good");
    fs::create_dir_all(&good).unwrap();
    write_file(&good, "frame.fits", b"dummy fits");

    // Subdir made unreadable.
    let locked = tmp.path().join("locked");
    fs::create_dir_all(&locked).unwrap();
    write_file(&locked, "hidden.fits", b"hidden");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();

    // Restore permissions on drop so tempdir cleanup succeeds.
    let _restore = RestorePerms(locked.clone());

    // Skip when chmod had no effect (running as root bypasses permission bits).
    if fs::read_dir(&locked).is_ok() {
        return;
    }

    let out = scan_root(tmp.path(), &ScanOptions::default()).unwrap();

    assert_eq!(out.items.len(), 1, "readable leaf must still be found");
    assert!(out.items[0].folder_path.ends_with("good"), "only the good folder is an item");

    assert_eq!(out.warnings.len(), 1, "exactly one warning for the locked dir");
    assert_eq!(out.warnings[0].path, locked, "warning path must match the locked dir");
    assert!(!out.warnings[0].reason.is_empty(), "warning must carry a non-empty reason");
}

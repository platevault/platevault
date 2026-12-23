use super::*;

/// The reparse bit alone marks a link, with or without the directory or
/// file bit: the case `is_symlink` misses for a non-name-surrogate tag.
#[test]
fn the_reparse_attribute_marks_any_tag_as_a_link() {
    const DIRECTORY: u32 = 0x0010;
    const ARCHIVE: u32 = 0x0020;
    const REPARSE_POINT: u32 = 0x0400;
    assert!(has_reparse_attribute(REPARSE_POINT));
    assert!(has_reparse_attribute(DIRECTORY | REPARSE_POINT));
    assert!(has_reparse_attribute(ARCHIVE | REPARSE_POINT));
    assert!(!has_reparse_attribute(DIRECTORY));
    assert!(!has_reparse_attribute(ARCHIVE));
}

#[test]
fn plain_directory_is_not_a_link() {
    let dir = tempfile::tempdir().unwrap();
    assert!(!is_link_or_junction(dir.path()));
}

#[test]
fn real_dirs_under_includes_nested_real_directories() {
    let dir = tempfile::tempdir().unwrap();
    let nested = dir.path().join("a").join("b");
    std::fs::create_dir_all(&nested).unwrap();

    let dirs = real_dirs_under(dir.path(), false);
    assert!(dirs.contains(&dir.path().to_path_buf()));
    assert!(dirs.contains(&dir.path().join("a")));
    assert!(dirs.contains(&nested));
}

/// A user renames a folder the walk has queued but not yet listed: the
/// old name is no longer in the tree and is not returned.
#[test]
fn real_dirs_leaves_out_a_queued_folder_renamed_before_it_is_listed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    fs::create_dir_all(root.join("a/inner")).unwrap();
    fs::create_dir(root.join("c")).unwrap();
    let mut offered = 0;

    let dirs = real_dirs(&root, |_| {
        offered += 1;
        if offered == 2 {
            fs::rename(root.join("a"), root.join("renamed")).unwrap();
        }
        true
    });

    assert_eq!(offered, 2, "both children were queued before the rename");
    assert_eq!(dirs, [root.clone(), root.join("c")]);
}

/// A user moves a folder out of the tree while the walk lists its
/// contents: the listing succeeds, but the folder is no longer there, so
/// neither it nor anything found in it is returned.
#[test]
fn real_dirs_leaves_out_a_folder_renamed_while_it_is_listed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    fs::create_dir_all(root.join("a/b")).unwrap();
    let mut offered = 0;

    let dirs = real_dirs(&root, |_| {
        offered += 1;
        if offered == 2 {
            fs::rename(root.join("a"), dir.path().join("moved")).unwrap();
        }
        true
    });

    assert_eq!(offered, 2, "`a` and then `b` were offered");
    assert_eq!(dirs, [root]);
}

#[test]
fn real_dirs_on_volume_lists_the_tree_of_one_volume() {
    let dir = tempfile::tempdir().unwrap();
    let nested = dir.path().join("a").join("b");
    std::fs::create_dir_all(&nested).unwrap();

    let mut on_volume = real_dirs_on_volume(dir.path());
    let mut every = real_dirs_under(dir.path(), false);
    on_volume.sort();
    every.sort();
    assert_eq!(on_volume, every);
    assert_eq!(real_dirs_on_volume(&dir.path().join("missing")), [] as [PathBuf; 0]);
}

/// `mount` is a real folder below `root` that another volume is mounted
/// on: [`real_dirs_on_volume`] leaves it out, with all below it.
#[cfg(unix)]
fn assert_stops_at_mount(root: &Path, mount: &Path) {
    use std::os::unix::fs::MetadataExt;
    let device = |path: &Path| fs::symlink_metadata(path).unwrap().dev();
    assert_ne!(device(mount), device(root), "{} is a mount", mount.display());
    assert!(real_dirs_under(root, false).iter().any(|dir| dir == mount));

    let on_volume = real_dirs_on_volume(root);
    assert!(on_volume.iter().any(|dir| dir == root));
    let entered: Vec<&PathBuf> = on_volume.iter().filter(|dir| dir.starts_with(mount)).collect();
    assert_eq!(entered, [] as [&PathBuf; 0]);
}

/// devpts is a file system of its own, mounted at `/dev/pts`.
#[cfg(target_os = "linux")]
#[test]
fn real_dirs_on_volume_stops_at_a_mount_below_the_root() {
    assert_stops_at_mount(Path::new("/dev"), Path::new("/dev/pts"));
}

/// A disk image attached inside the root.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "attaches a disk image with hdiutil"]
fn real_dirs_on_volume_stops_at_a_disk_image_below_the_root() {
    use std::process::Command;

    struct Detach<'a>(&'a Path);
    impl Drop for Detach<'_> {
        fn drop(&mut self) {
            let _ =
                Command::new("/usr/bin/hdiutil").arg("detach").arg("-force").arg(self.0).status();
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap().join("Captures");
    let mount = root.join("card");
    fs::create_dir_all(&mount).unwrap();
    let image = dir.path().join("card.dmg");
    let created = Command::new("/usr/bin/hdiutil")
        .args(["create", "-quiet", "-size", "8m", "-fs", "HFS+", "-volname", "PVCARD"])
        .arg(&image)
        .status()
        .unwrap();
    assert!(created.success(), "hdiutil create");
    let attached = Command::new("/usr/bin/hdiutil")
        .args(["attach", "-quiet", "-nobrowse", "-mountpoint"])
        .arg(&mount)
        .arg(&image)
        .status()
        .unwrap();
    assert!(attached.success(), "hdiutil attach");
    let _detach = Detach(&mount);
    fs::create_dir(mount.join("night")).unwrap();

    assert_stops_at_mount(&root, &mount);
}

#[test]
fn probe_root_classifies_unwalkable_roots() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(probe_root(dir.path(), false), Ok(()));

    let file = dir.path().join("frame.fits");
    std::fs::write(&file, b"data").unwrap();
    assert_eq!(probe_root(&file, false), Err(RootUnavailable::NotADirectory));

    assert_eq!(probe_root(&dir.path().join("absent"), false), Err(RootUnavailable::Missing));
}

#[cfg(unix)]
#[test]
fn probe_root_gates_a_symlinked_root_unless_following_is_enabled() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real");
    std::fs::create_dir_all(&real).unwrap();
    let link = dir.path().join("link");
    symlink(&real, &link).unwrap();

    assert_eq!(probe_root(&link, false), Err(RootUnavailable::GatedLink));
    assert_eq!(probe_root(&link, true), Ok(()));

    // A link whose target is gone is Missing, not GatedLink, when following.
    std::fs::remove_dir_all(&real).unwrap();
    assert_eq!(probe_root(&link, true), Err(RootUnavailable::Missing));
}

#[cfg(unix)]
#[test]
fn real_files_under_reporting_names_the_unreadable_directory() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tempfile::tempdir().unwrap();
    let locked = dir.path().join("locked");
    std::fs::create_dir_all(&locked).unwrap();
    std::fs::write(locked.join("hidden.fits"), b"data").unwrap();
    std::fs::write(dir.path().join("top.fits"), b"data").unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();

    let readable = std::fs::read_dir(&locked).is_ok();
    let (files, unreadable) = real_files_under_reporting(dir.path(), false);
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();

    if readable {
        eprintln!("skipping: this environment can read a mode-000 directory (root?)");
        return;
    }
    assert_eq!(files, vec![dir.path().join("top.fits")]);
    assert_eq!(unreadable, vec![locked]);
}

/// Regression (astro-plan-5r71): a directory with read but no search
/// permission lists its names while every entry's stat fails. The walk
/// skipped such entries silently, so they read as absent.
#[cfg(unix)]
#[test]
fn real_files_under_reporting_names_entries_it_cannot_stat() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tempfile::tempdir().unwrap();
    let listable = dir.path().join("listable");
    std::fs::create_dir_all(&listable).unwrap();
    std::fs::write(listable.join("hidden.fits"), b"data").unwrap();
    std::fs::write(dir.path().join("top.fits"), b"data").unwrap();
    std::fs::set_permissions(&listable, std::fs::Permissions::from_mode(0o644)).unwrap();

    let enforced = std::fs::symlink_metadata(listable.join("hidden.fits")).is_err();
    let (files, unreadable) = real_files_under_reporting(dir.path(), false);
    std::fs::set_permissions(&listable, std::fs::Permissions::from_mode(0o755)).unwrap();

    if !enforced {
        eprintln!("skipping: this environment can stat below a mode-644 directory (root?)");
        return;
    }
    assert_eq!(files, vec![dir.path().join("top.fits")]);
    assert_eq!(unreadable, vec![listable.join("hidden.fits")]);
}

/// A root that cannot be stat'd (here: its parent has no search
/// permission) was answered as a gated link, so the walk returned nothing
/// and every frame below it read as absent. It must be reported instead.
#[cfg(unix)]
#[test]
fn real_files_under_reporting_names_a_root_it_cannot_stat() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tempfile::tempdir().unwrap();
    let parent = dir.path().join("share");
    let root = parent.join("root");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("frame.fits"), b"data").unwrap();
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o644)).unwrap();

    let enforced = std::fs::symlink_metadata(&root).is_err();
    let walked = real_files_under_reporting(&root, false);
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o755)).unwrap();

    if !enforced {
        eprintln!("skipping: this environment can stat below a mode-644 directory (root?)");
        return;
    }
    assert_eq!(walked, (Vec::new(), vec![root]));
}

/// A listing that fails part-way may have hidden any entry of that
/// directory, so the directory itself is unknown; what it did list and
/// its readable siblings still count.
#[test]
fn listing_error_part_way_reports_the_directory() {
    let dir = tempfile::tempdir().unwrap();
    let partial = dir.path().join("partial");
    std::fs::create_dir_all(&partial).unwrap();
    std::fs::write(partial.join("seen.fits"), b"data").unwrap();
    std::fs::write(dir.path().join("top.fits"), b"data").unwrap();

    let (mut files, unreadable) = walk_files(dir.path(), false, |listed: &Path| {
        let mut entries: Vec<io::Result<PathBuf>> =
            fs::read_dir(listed)?.map(|entry| entry.map(|entry| entry.path())).collect();
        if listed == partial {
            entries.push(Err(io::Error::other("readdir failed")));
            entries.push(Ok(partial.join("never-reached.fits")));
        }
        Ok(entries.into_iter())
    });
    files.sort();

    assert_eq!(files, vec![partial.join("seen.fits"), dir.path().join("top.fits")]);
    assert_eq!(unreadable, vec![partial]);
}

/// A listed entry whose metadata cannot be read is unknown, never
/// absent; here it vanished between the listing and the stat.
#[test]
fn entry_whose_stat_fails_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("top.fits"), b"data").unwrap();
    let vanished = dir.path().join("vanished.fits");

    let (files, unreadable) = walk_files(dir.path(), false, |listed: &Path| {
        let mut entries: Vec<io::Result<PathBuf>> =
            fs::read_dir(listed)?.map(|entry| entry.map(|entry| entry.path())).collect();
        entries.push(Ok(vanished.clone()));
        Ok(entries.into_iter())
    });

    assert_eq!(files, vec![dir.path().join("top.fits")]);
    assert_eq!(unreadable, vec![vanished]);
}

#[test]
fn real_files_under_reporting_finds_nested_files() {
    let dir = tempfile::tempdir().unwrap();
    let nested = dir.path().join("sub");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(nested.join("frame.fits"), b"data").unwrap();
    std::fs::write(dir.path().join("top.fits"), b"data").unwrap();

    let (mut files, unreadable) = real_files_under_reporting(dir.path(), false);
    assert_eq!(unreadable, Vec::<PathBuf>::new(), "the whole tree is readable");
    files.sort();
    assert_eq!(files.len(), 2);
    assert!(files.contains(&nested.join("frame.fits")));
    assert!(files.contains(&dir.path().join("top.fits")));
}

#[test]
fn create_symlink_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("target.fits");
    let link = dir.path().join("link.fits");
    std::fs::write(&target, b"data").unwrap();

    create_symlink(&target, &link).unwrap();

    assert!(is_link_or_junction(&link));
    assert_eq!(std::fs::read(&link).unwrap(), b"data");
}

/// astro-plan-fmz44: a link made to its target's canonical spelling,
/// which is `\\?\C:\…` on Windows, reads back as naming that target,
/// though Windows reports it in its plain spelling.
#[test]
fn a_link_reads_the_target_it_was_made_with() {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let (target, other) = (root.join("target.fits"), root.join("other.fits"));
    let link = root.join("link.fits");
    fs::write(&target, b"data").unwrap();
    create_symlink(&target, &link).unwrap();
    let reads = fs::read_link(&link).unwrap();
    assert!(link_reads(&reads, &target), "{} reads {}", link.display(), reads.display());
    assert!(!link_reads(&reads, &other));
}

#[cfg(windows)]
#[test]
fn absolute_paths_take_their_long_form_and_others_stay_as_given() {
    let long = |path: &str| long_path(Path::new(path)).into_owned();
    assert_eq!(long(r"C:\Work\View"), PathBuf::from(r"\\?\C:\Work\View"));
    assert_eq!(long("C:/Work/View"), PathBuf::from(r"\\?\C:\Work\View"));
    assert_eq!(long(r"\\nas\astro\View"), PathBuf::from(r"\\?\UNC\nas\astro\View"));
    assert_eq!(long(r"C:\"), PathBuf::from(r"\\?\C:\"));
    for given in [r"\\?\C:\Work", r"Work\View", r"C:Work", r"C:\Work\..\View", r"\\.\COM1"] {
        assert_eq!(long(given), PathBuf::from(given), "{given}");
    }
    assert!(link_reads(Path::new(r"C:\Work\View"), Path::new(r"\\?\C:\Work\View")));
    assert!(!link_reads(Path::new(r"C:\Work\View"), Path::new(r"\\?\C:\Work\Other")));
}

#[cfg(unix)]
#[test]
fn unix_paths_stay_as_given() {
    for given in ["/Work/View", "Work/View", r"C:\Work"] {
        assert_eq!(long_path(Path::new(given)), Path::new(given));
    }
}

#[cfg(unix)]
#[test]
fn unix_link_targets_compare_byte_for_byte() {
    let path = Path::new("/a/b");
    assert!(link_reads(path, path));
    for other in ["/a/./b", "/a//b", "/a/b/"] {
        assert!(!link_reads(Path::new(other), path), "{other}");
        assert!(!link_reads(path, Path::new(other)), "{other}");
    }
}

#[cfg(unix)]
#[test]
fn symlinked_directory_is_detected_and_skipped() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let real_target = dir.path().join("real_target");
    std::fs::create_dir_all(&real_target).unwrap();
    std::fs::write(real_target.join("hidden.fits"), b"data").unwrap();

    let scan_root = dir.path().join("scan_root");
    std::fs::create_dir_all(&scan_root).unwrap();
    let link_path = scan_root.join("link_to_target");
    symlink(&real_target, &link_path).unwrap();

    assert!(is_link_or_junction(&link_path));

    // The linked subdirectory must not be descended into.
    let dirs = real_dirs_under(&scan_root, false);
    assert!(!dirs.contains(&link_path));

    let (files, unreadable) = real_files_under_reporting(&scan_root, false);
    assert!(files.is_empty(), "must not see files behind an un-enabled symlink");
    assert_eq!(unreadable, Vec::<PathBuf>::new(), "a gated link is skipped, not unknown");
}

#[cfg(unix)]
#[test]
fn follow_symlinks_true_traverses_link() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let real_target = dir.path().join("real_target");
    std::fs::create_dir_all(&real_target).unwrap();
    std::fs::write(real_target.join("visible.fits"), b"data").unwrap();

    let scan_root = dir.path().join("scan_root");
    std::fs::create_dir_all(&scan_root).unwrap();
    symlink(&real_target, scan_root.join("link_to_target")).unwrap();

    // With follow_symlinks true, real_dirs_under intentionally just
    // returns the root (caller does a recursive OS-level watch/walk that
    // will itself follow links) — verify that contract explicitly.
    let dirs = real_dirs_under(&scan_root, true);
    assert_eq!(dirs, vec![scan_root]);
}

/// Windows-only: a directory junction (`mklink /J`) is a reparse point
/// that is NOT reported by `is_symlink()` on some toolchains — this is
/// exactly the gap the explicit `FILE_ATTRIBUTE_REPARSE_POINT` check in
/// [`is_link_or_junction_metadata`] closes. Creates the junction via the
/// `mklink` shell builtin (no admin privilege required for junctions,
/// unlike symlinks) rather than adding a dependency for one test.
#[cfg(windows)]
#[test]
fn junction_directory_is_detected_and_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let real_target = dir.path().join("real_target");
    std::fs::create_dir_all(&real_target).unwrap();
    std::fs::write(real_target.join("hidden.fits"), b"data").unwrap();

    let scan_root = dir.path().join("scan_root");
    std::fs::create_dir_all(&scan_root).unwrap();
    let junction_path = scan_root.join("junction_to_target");

    let status = std::process::Command::new("cmd")
        .args([
            "/C",
            "mklink",
            "/J",
            junction_path.to_str().unwrap(),
            real_target.to_str().unwrap(),
        ])
        .status()
        .expect("mklink invocation failed");
    assert!(status.success(), "mklink /J failed to create the test junction");

    assert!(is_link_or_junction(&junction_path));

    let dirs = real_dirs_under(&scan_root, false);
    assert!(!dirs.contains(&junction_path));

    let (files, unreadable) = real_files_under_reporting(&scan_root, false);
    assert!(files.is_empty(), "must not see files behind an un-enabled junction");
    assert_eq!(unreadable, Vec::<PathBuf>::new(), "a gated junction is skipped, not unknown");
}

#[test]
fn wire_path_separates_nested_components_with_a_slash() {
    let nested = Path::new("a").join("b").join("c.fits");
    assert_eq!(wire_path(&nested), "a/b/c.fits");

    let root = Path::new("inbox");
    assert_eq!(relative_wire_path(root, &root.join(&nested)), "a/b/c.fits");
}

/// On macOS and Linux `\` is an ordinary name character: a file named
/// `a\b.fits` and the nested `a/b.fits` are different files, so they must
/// get different wire text, and joining the wire text back onto the root
/// must name the file or folder it came from (bd `astro-plan-3pvvc`).
#[cfg(unix)]
#[test]
fn wire_path_keeps_a_unix_backslash_name_apart_from_a_nested_path() {
    let root = Path::new("/inbox");
    let cases = [
        (root.join("a\\b.fits"), "a\\b.fits"),
        (root.join("a").join("b.fits"), "a/b.fits"),
        (root.join("c\\d").join("x.fits"), "c\\d/x.fits"),
        (root.join("c").join("d").join("x.fits"), "c/d/x.fits"),
    ];

    for (path, expected) in &cases {
        let wire = relative_wire_path(root, path);
        assert_eq!(wire, *expected);
        assert_eq!(&root.join(&wire), path, "{wire} must join back onto its own path");
        assert_eq!(wire_path(Path::new(&wire)), wire, "{wire} must survive a round trip");
    }
}

/// Windows refuses `\` in a name, so there it is only ever a separator and
/// becomes `/` on the wire.
#[cfg(windows)]
#[test]
fn wire_path_turns_windows_separators_into_slashes() {
    assert_eq!(wire_path(Path::new(r"a\b.fits")), "a/b.fits");
    assert_eq!(wire_path(Path::new(r"a\b/c.fits")), "a/b/c.fits");
    assert_eq!(
        relative_wire_path(Path::new(r"C:\inbox"), Path::new(r"C:\inbox\a\b.fits")),
        "a/b.fits"
    );
}

#[test]
fn wire_file_name_is_the_text_after_the_last_slash() {
    assert_eq!(wire_file_name("masters/darks/300/master.xisf"), "master.xisf");
    assert_eq!(wire_file_name("master.xisf"), "master.xisf");
    assert_eq!(wire_file_name(""), "");
}

/// On macOS and Linux a `\` in wire text is part of a name.
#[cfg(unix)]
#[test]
fn wire_file_name_keeps_a_unix_backslash_in_the_name() {
    assert_eq!(wire_file_name("folder/a\\b.fits"), "a\\b.fits");
    assert_eq!(wire_file_name("a\\b.fits"), "a\\b.fits");
    assert_eq!(wire_file_name("c\\d/x.fits"), "x.fits");
}

/// On Windows a `\` only ever separates.
#[cfg(windows)]
#[test]
fn wire_file_name_splits_on_a_windows_backslash() {
    assert_eq!(wire_file_name(r"folder\a\b.fits"), "b.fits");
    assert_eq!(wire_file_name(r"c\d/x.fits"), "x.fits");
}

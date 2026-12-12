// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Platform qualification gates for the OS Trash adapter (spec 071,
//! STO-FR-04, STO-FR-05, STO-AC-03, STO-AC-08; astro-plan-g33dq).
//!
//! Each gate runs only on the host it qualifies. A host this suite does not
//! run on stays an acceptance gap; nothing here stands in for it.

#[cfg(target_os = "linux")]
mod linux {
    use std::fs;
    use std::os::unix::fs::MetadataExt;
    use std::path::{Path, PathBuf};

    use platevault_core::custody::trash::{OsTrash, SystemTrash};
    use platevault_core::TrashSupport;

    /// A tmpfs on another device than the test's temporary folder, where a
    /// top-directory Trash lives. CI's ubuntu runner and this fleet both
    /// mount `/dev/shm` as tmpfs; a host without it fails the gate loudly.
    const OTHER_DEVICE: &str = "/dev/shm";

    fn identity(path: &Path) -> (u64, u64) {
        let metadata = fs::symlink_metadata(path).unwrap();
        (metadata.dev(), metadata.ino())
    }

    fn uid() -> u32 {
        fs::metadata("/proc/self").unwrap().uid()
    }

    fn real_temp() -> (tempfile::TempDir, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(temp.path()).unwrap();
        (temp, root)
    }

    fn other_device_temp(root: &Path) -> (tempfile::TempDir, PathBuf) {
        let temp = tempfile::tempdir_in(OTHER_DEVICE)
            .unwrap_or_else(|error| panic!("{OTHER_DEVICE} is needed for this gate: {error}"));
        let path = fs::canonicalize(temp.path()).unwrap();
        assert_ne!(
            identity(&path).0,
            identity(root).0,
            "{OTHER_DEVICE} must be on another device than the temporary folder"
        );
        (temp, path)
    }

    /// Move a file and a link to the Trash, then check each kept its
    /// identity and the link still names its own target.
    fn move_and_check(trash: &SystemTrash, folder: &Path, files: &Path, tag: &str) {
        let frame = folder.join(format!("{tag}_light_001.fits"));
        fs::write(&frame, b"frame bytes").unwrap();
        let target = folder.join(format!("{tag}_target.fits"));
        fs::write(&target, b"target bytes").unwrap();
        let link = folder.join(format!("{tag}_link.fits"));
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let before = [identity(&frame), identity(&link)];

        for entry in [&frame, &link] {
            assert_eq!(trash.support(entry, 11), TrashSupport::Supported, "{}", entry.display());
            trash.move_to_trash(entry, &|_| true).unwrap();
            assert!(fs::symlink_metadata(entry).is_err(), "{} left its folder", entry.display());
        }

        let trashed_frame = files.join(frame.file_name().unwrap());
        let trashed_link = files.join(link.file_name().unwrap());
        assert_eq!(
            [identity(&trashed_frame), identity(&trashed_link)],
            before,
            "a Trash move is a rename: device and inode are unchanged"
        );
        assert_eq!(fs::read(&trashed_frame).unwrap(), b"frame bytes");
        assert!(fs::symlink_metadata(&trashed_link).unwrap().file_type().is_symlink());
        assert_eq!(fs::read_link(&trashed_link).unwrap(), target, "the link itself is trashed");
        assert_eq!(fs::read(&target).unwrap(), b"target bytes", "the link target stays");
    }

    #[test]
    fn home_trash_moves_keep_identity_and_trash_links_as_links() {
        let (_temp, root) = real_temp();
        let data_home = root.join("home/.local/share");
        let folder = root.join("Runs/M31");
        fs::create_dir_all(&folder).unwrap();
        let trash = SystemTrash::with_data_home(data_home.clone());

        move_and_check(&trash, &folder, &data_home.join("Trash/files"), "home");
    }

    #[test]
    fn topdir_trash_moves_keep_identity_and_trash_links_as_links() {
        let (_temp, root) = real_temp();
        // The home Trash sits on the real disk, so an entry on the tmpfs
        // goes to that volume's own top-directory Trash.
        let trash = SystemTrash::with_data_home(root.join("data"));
        let (_other, folder) = other_device_temp(&root);
        let top = PathBuf::from(OTHER_DEVICE);
        let shared = top.join(".Trash");
        let trash_dir = if fs::symlink_metadata(&shared)
            .is_ok_and(|meta| meta.is_dir() && meta.mode() & 0o1000 != 0)
        {
            shared.join(uid().to_string())
        } else {
            top.join(format!(".Trash-{}", uid()))
        };
        let tag = folder.file_name().unwrap().to_string_lossy().into_owned();

        move_and_check(&trash, &folder, &trash_dir.join("files"), &tag);

        assert!(!root.join("data/Trash").exists(), "the home Trash on another device is unused");
        // Remove only this test's uniquely named entries; the Trash folders
        // are shared with other runs and stay.
        for name in ["light_001.fits", "link.fits"] {
            let name = format!("{tag}_{name}");
            fs::remove_file(trash_dir.join("files").join(&name)).unwrap();
            fs::remove_file(trash_dir.join("info").join(format!("{name}.trashinfo"))).unwrap();
        }
    }

    #[test]
    fn cross_device_trash_folder_is_refused_and_removes_nothing() {
        let (_temp, root) = real_temp();
        let data_home = root.join("data");
        let (_other, elsewhere) = other_device_temp(&root);
        // The home Trash is on the entry's device, but its `files` folder
        // leads to another device: a move there could only copy and delete.
        fs::create_dir_all(data_home.join("Trash/info")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, data_home.join("Trash/files")).unwrap();
        let folder = root.join("Runs/M31");
        fs::create_dir_all(&folder).unwrap();
        let frame = folder.join("light_001.fits");
        fs::write(&frame, b"frame bytes").unwrap();
        let before = identity(&frame);
        let trash = SystemTrash::with_data_home(data_home.clone());

        // Refused either by the Trash folder check or by the kernel's EXDEV;
        // never by copying and deleting.
        assert!(trash.move_to_trash(&frame, &|_| true).is_err(), "a cross-device move is refused");
        assert_eq!(identity(&frame), before, "the entry stays in place, the same file");
        assert_eq!(fs::read(&frame).unwrap(), b"frame bytes");
        assert_eq!(
            fs::read_dir(&elsewhere).unwrap().count(),
            0,
            "nothing reached the other device"
        );
        assert_eq!(
            fs::read_dir(data_home.join("Trash/info")).unwrap().count(),
            0,
            "no Trash record is left behind"
        );
    }
}

#[cfg(windows)]
mod windows {
    use std::fs;

    use platevault_core::custody::trash::{OsTrash, SystemTrash};
    use platevault_core::{TrashSupport, TrashUnsupported};

    /// No implementation yet proves that the Shell recycled an item rather
    /// than deleted it, so the Recycle Bin stays unqualified and refuses.
    #[test]
    fn recycle_bin_stays_unqualified_and_deletes_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let frame = temp.path().join("light_001.fits");
        fs::write(&frame, b"frame bytes").unwrap();
        let trash = SystemTrash::default();

        match trash.support(&frame, 11) {
            TrashSupport::Unsupported { reason, .. } => {
                assert_eq!(reason, TrashUnsupported::Unqualified);
            }
            TrashSupport::Supported => panic!("the Recycle Bin is not qualified"),
        }
        assert!(
            trash.move_to_trash(&frame, &|_| true).is_err(),
            "an unqualified Recycle Bin refuses"
        );
        assert_eq!(fs::read(&frame).unwrap(), b"frame bytes", "nothing is deleted");
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use platevault_core::custody::trash::{OsTrash, SystemTrash};
    use platevault_core::{TrashSupport, TrashUnsupported};

    /// `statfs(2)`'s read-only mount flag on macOS.
    const MNT_RDONLY: u32 = 0x0000_0001;

    /// Run `hdiutil` and fail loudly when it is missing or refuses: the gate
    /// needs a real read-only volume and never skips.
    fn hdiutil(args: &[&std::ffi::OsStr]) {
        let output = Command::new("hdiutil")
            .args(args)
            .output()
            .unwrap_or_else(|error| panic!("hdiutil is needed for this gate: {error}"));
        assert!(
            output.status.success(),
            "hdiutil {args:?} failed: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// Detaches the disk image even when an assertion fails.
    struct Mounted(PathBuf);

    impl Drop for Mounted {
        fn drop(&mut self) {
            let _ = Command::new("hdiutil").arg("detach").arg(&self.0).arg("-force").status();
        }
    }

    fn mount_read_only(root: &Path, source: &Path) -> Mounted {
        let image = root.join("readonly.dmg");
        let mountpoint = root.join("mnt");
        fs::create_dir(&mountpoint).unwrap();
        hdiutil(&[
            "create".as_ref(),
            "-fs".as_ref(),
            "HFS+".as_ref(),
            "-volname".as_ref(),
            "PVReadOnly".as_ref(),
            "-srcfolder".as_ref(),
            source.as_os_str(),
            image.as_os_str(),
        ]);
        hdiutil(&[
            "attach".as_ref(),
            "-readonly".as_ref(),
            "-nobrowse".as_ref(),
            "-mountpoint".as_ref(),
            mountpoint.as_os_str(),
            image.as_os_str(),
        ]);
        Mounted(mountpoint)
    }

    /// A read-only volume refuses every item before any move and removes
    /// nothing: a `Supported` answer there fails the gate.
    #[test]
    fn read_only_volume_refuses_every_item_and_removes_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(temp.path()).unwrap();
        let source = root.join("source");
        fs::create_dir(&source).unwrap();
        let names: Vec<_> = (1..=3).map(|n| format!("light_00{n}.fits")).collect();
        for (n, name) in names.iter().enumerate() {
            fs::write(source.join(name), format!("frame {}", n + 1)).unwrap();
        }
        let mounted = mount_read_only(&root, &source);
        let flags = rustix::fs::statfs(mounted.0.as_path()).unwrap().f_flags;
        assert_ne!(flags & MNT_RDONLY, 0, "the disk image is mounted read-only: {flags:#x}");
        let entries: Vec<_> = names.iter().map(|name| mounted.0.join(name)).collect();
        let trash = SystemTrash::default();

        for entry in &entries {
            match trash.support(entry, 7) {
                TrashSupport::Unsupported { reason, .. } => {
                    assert_eq!(reason, TrashUnsupported::ReadOnly, "{}", entry.display());
                }
                TrashSupport::Supported => {
                    panic!("a read-only volume is not Supported: {}", entry.display())
                }
            }
        }
        for (n, entry) in entries.iter().enumerate() {
            assert_eq!(fs::read(entry).unwrap(), format!("frame {}", n + 1).as_bytes());
        }
    }
}

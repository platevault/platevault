// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

use std::io;

use super::*;

#[cfg(unix)]
const SWAPS: &[bool] = &[true, false];
#[cfg(not(unix))]
const SWAPS: &[bool] = &[false];

fn create_symlink(source: &Path, destination: &Path) {
    assert!(create_test_symlink(source, destination));
}

fn developer_mode_off(error: &io::Error) -> bool {
    cfg!(windows) && error.raw_os_error() == Some(1314)
}

fn create_test_symlink(source: &Path, destination: &Path) -> bool {
    match fs_pathsafe::create_symlink(source, destination) {
        Ok(()) => true,
        Err(error) if developer_mode_off(&error) && std::env::var_os("CI").is_some() => {
            panic!("Windows CI must run the repoint contract tests, but Developer Mode is off and file-symlink creation requires elevation: {error}");
        }
        Err(error) if developer_mode_off(&error) => {
            eprintln!("skipping repoint contract test: Windows Developer Mode is off, so creating file symlinks requires elevation");
            false
        }
        Err(error) => {
            panic!("failed to create test symlink {destination:?} -> {source:?}: {error}")
        }
    }
}

/// A captures original, its archive copy and a View link reading the
/// original, all on one volume.
struct View {
    _temp: tempfile::TempDir,
    from: PathBuf,
    to: PathBuf,
    link: PathBuf,
    staged: PathBuf,
}

impl View {
    fn new() -> Option<Self> {
        let temp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(temp.path()).unwrap();
        for folder in ["captures", "archive", "View"] {
            fs::create_dir(root.join(folder)).unwrap();
        }
        let from = root.join("captures/Light_001.fits");
        let to = root.join("archive/Light_001.fits");
        fs::write(&from, b"frame").unwrap();
        fs::write(&to, b"frame").unwrap();
        let link = root.join("View/Light_001.fits");
        if !create_test_symlink(&from, &link) {
            return None;
        }
        let staged = root.join("View/.pv-repoint-op-0");
        Some(Self { _temp: temp, from, to, link, staged })
    }

    fn identity(&self) -> FileIdentity {
        observe_entry(&self.link).unwrap().fingerprint.identity
    }

    fn aside(&self) -> PathBuf {
        Repoint::new(&self.link, &self.identity(), &self.from, &self.to, &self.staged).aside
    }

    fn repoint(&self, identity: &FileIdentity, exchange: bool) -> Result<FileIdentity, ItemReason> {
        let repoint = Repoint::new(&self.link, identity, &self.from, &self.to, &self.staged);
        #[cfg(unix)]
        if exchange {
            return repoint.run(Repoint::exchange);
        }
        #[cfg(not(unix))]
        let _ = exchange;
        repoint.run(Repoint::move_aside)
    }

    /// Nothing is left beside the link and both files are untouched.
    fn tidy(&self, aside: &Path) {
        assert!(vacant(&self.staged) && vacant(aside), "a staged or old link is left");
        assert_eq!(fs::read(&self.from).unwrap(), b"frame");
        assert_eq!(fs::read(&self.to).unwrap(), b"frame");
    }

    /// The link reads `target`, in whichever spelling the platform
    /// reports it ([`fs_pathsafe::link_reads`]).
    fn assert_reads(&self, target: &Path, exchange: bool) {
        let reads = fs::read_link(&self.link).unwrap();
        assert!(
            fs_pathsafe::link_reads(&reads, target),
            "exchange: {exchange}: the link reads {}, not {}",
            reads.display(),
            target.display()
        );
    }
}

#[test]
fn the_recorded_link_is_rebuilt_to_read_the_copy() {
    for &exchange in SWAPS {
        let Some(view) = View::new() else { return };
        let aside = view.aside();
        let identity = view.repoint(&view.identity(), exchange).unwrap();
        view.assert_reads(&view.to, exchange);
        assert!(same_identity(&view.identity(), &identity));
        view.tidy(&aside);
    }
}

#[test]
fn a_link_replaced_since_it_was_recorded_stays() {
    for &exchange in SWAPS {
        let Some(view) = View::new() else { return };
        let aside = view.aside();
        let recorded = view.identity();
        fs::remove_file(&view.link).unwrap();
        // Same target, another link: its identity is not the recorded one.
        let other = view.link.with_file_name("other");
        create_symlink(&view.from, &other);
        fs::rename(&other, &view.link).unwrap();
        let refused = view.repoint(&recorded, exchange).unwrap_err();
        assert_eq!(refused.code, ReasonCode::DestinationChanged, "exchange: {exchange}");
        view.assert_reads(&view.from, exchange);
        view.tidy(&aside);
    }
}

#[test]
fn a_file_at_the_link_path_is_never_touched() {
    for &exchange in SWAPS {
        let Some(view) = View::new() else { return };
        let aside = view.aside();
        let recorded = view.identity();
        fs::remove_file(&view.link).unwrap();
        fs::write(&view.link, b"user data").unwrap();
        let refused = view.repoint(&recorded, exchange).unwrap_err();
        assert_eq!(refused.code, ReasonCode::DestinationChanged, "exchange: {exchange}");
        assert_eq!(fs::read(&view.link).unwrap(), b"user data");
        view.tidy(&aside);
    }
}

#[test]
fn a_link_already_reading_the_copy_is_this_archives_own() {
    for &exchange in SWAPS {
        let Some(view) = View::new() else { return };
        let aside = view.aside();
        let recorded = view.identity();
        fs::remove_file(&view.link).unwrap();
        create_symlink(&view.to, &view.link);
        let identity = view.repoint(&recorded, exchange).unwrap();
        assert!(same_identity(&view.identity(), &identity), "exchange: {exchange}");
        view.tidy(&aside);
    }
}

/// A stop between moving the old link aside and installing the new one
/// left the name free: the old link goes back first, then is rebuilt.
#[test]
fn a_stop_with_the_old_link_aside_puts_it_back_first() {
    for &exchange in SWAPS {
        let Some(view) = View::new() else { return };
        let aside = view.aside();
        let recorded = view.identity();
        fs::rename(&view.link, &aside).unwrap();
        create_symlink(&view.to, &view.staged);
        view.repoint(&recorded, exchange).unwrap();
        view.assert_reads(&view.to, exchange);
        view.tidy(&aside);
    }
}

/// A stop after the new link took the name left the old one beside it,
/// where each swap puts it: it is deleted.
#[test]
fn a_stop_after_the_swap_deletes_the_old_link() {
    for &exchange in SWAPS {
        let Some(view) = View::new() else { return };
        let aside = view.aside();
        let recorded = view.identity();
        let beside = if exchange { view.staged.clone() } else { aside.clone() };
        fs::rename(&view.link, &beside).unwrap();
        create_symlink(&view.to, &view.link);
        view.repoint(&recorded, exchange).unwrap();
        view.assert_reads(&view.to, exchange);
        view.tidy(&aside);
    }
}

// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! One app per catalog: [`CatalogOwner`] holds an exclusive OS lock on a
//! file beside the catalog for as long as the app runs.
//!
//! The project lock in [`crate::handoff`] lives in process memory, so it
//! orders Open against Clean up only inside one app. A second app on the
//! same catalog would bypass it. The shell claims the owner before it opens
//! the catalog, so a second app stops before Wrap up recovery, Open or
//! Clean up can touch the library. The OS releases the lock when the handle
//! closes or the process dies, so a crash leaves no stale owner.

use std::fs::{File, OpenOptions, TryLockError};
use std::path::Path;

/// The file beside the catalog whose OS lock marks the app that owns it.
pub const CATALOG_OWNER_FILE: &str = "catalog.sqlite.owner";

/// An exclusive OS lock on [`CATALOG_OWNER_FILE`] in a data directory.
/// Dropping it lets another app claim the catalog.
#[derive(Debug)]
pub struct CatalogOwner {
    _file: File,
}

impl CatalogOwner {
    /// Take the lock for the catalog in `data_dir`, without waiting.
    ///
    /// # Errors
    /// Another app holds it, or the lock file cannot be opened or locked.
    pub fn claim(data_dir: &Path) -> Result<Self, String> {
        let path = data_dir.join(CATALOG_OWNER_FILE);
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|error| format!("cannot open the library lock {}: {error}", path.display()))?;
        match file.try_lock() {
            Ok(()) => Ok(Self { _file: file }),
            Err(TryLockError::WouldBlock) => Err(format!(
                "PlateVault is already open with the library in {}. Close the other PlateVault \
                 window, then start it again.",
                data_dir.display()
            )),
            Err(TryLockError::Error(error)) => {
                Err(format!("cannot lock the library lock {}: {error}", path.display()))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::CatalogOwner;

    /// A second claim on the same catalog is refused while the first holds
    /// it, from a fresh file handle as a second app would, and succeeds once
    /// the first lets go. Another data directory is never blocked.
    #[test]
    fn one_app_owns_a_catalog_at_a_time() {
        let dir = tempfile::tempdir().expect("temp dir");
        let other = tempfile::tempdir().expect("temp dir");
        let first = CatalogOwner::claim(dir.path()).expect("first claim");
        let refused = CatalogOwner::claim(dir.path()).expect_err("second claim refused");
        assert!(refused.contains("already open"), "{refused}");
        assert!(refused.contains(&dir.path().display().to_string()), "{refused}");
        let elsewhere = CatalogOwner::claim(other.path()).expect("other catalog free");
        drop(first);
        let _again = CatalogOwner::claim(dir.path()).expect("claim after release");
        drop(elsewhere);
    }
}

// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The catalog-open probe: a debug-build test seam that records each open.

use std::path::Path;

/// Test seam, read only in debug builds: with `PV_CATALOG_OPEN_PROBE=<dir>`
/// set, every [`Catalog::open`](crate::Catalog::open) first writes
/// `<dir>/catalog-open-<pid>`, so a test of another process can tell that it
/// opened a catalog at all, by any path.
pub const CATALOG_OPEN_PROBE_ENV: &str = "PV_CATALOG_OPEN_PROBE";

pub fn record_open_for_probe() {
    if !cfg!(debug_assertions) {
        return;
    }
    let Some(dir) = std::env::var_os(CATALOG_OPEN_PROBE_ENV).filter(|dir| !dir.is_empty()) else {
        return;
    };
    let path = Path::new(&dir).join(format!("catalog-open-{}", std::process::id()));
    // Only a test sets the probe; an open it cannot record must not pass unseen.
    if let Err(error) = std::fs::write(&path, "") {
        panic!("cannot write the catalog open probe {}: {error}", path.display());
    }
}

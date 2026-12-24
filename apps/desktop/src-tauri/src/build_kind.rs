// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Whether a build counts as a dev build. `build.rs` includes this file by
//! path so the rule is unit-tested here; `cargo test` does not run build
//! script tests.

/// A build is a release build only when `PV_RELEASE_BUILD=1` is set, which the
/// release and release-candidate workflows do. Every other build (a plain
/// `cargo build`, `tauri build`, CI main installers) is a dev build, so it never
/// gets offered a release as an update. The release workflows assert the flag
/// and the built artifact's marker (`scripts/release/assert-release-build.mjs`),
/// so a release that forgets it fails loudly instead of shipping as dev.
pub fn is_dev_build(release_flag: Option<&str>) -> bool {
    release_flag != Some("1")
}

#[cfg(test)]
mod tests {
    use super::is_dev_build;

    #[test]
    fn an_unmarked_build_is_a_dev_build() {
        assert!(is_dev_build(None));
    }

    #[test]
    fn only_an_explicit_release_flag_makes_a_release_build() {
        assert!(!is_dev_build(Some("1")));
        assert!(is_dev_build(Some("0")));
        assert!(is_dev_build(Some("")));
        assert!(is_dev_build(Some("true")));
    }
}

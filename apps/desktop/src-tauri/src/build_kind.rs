// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Whether a build counts as a dev build. `build.rs` includes this file by
//! path so the rule is unit-tested here; `cargo test` does not run build
//! script tests.

/// A build is a dev build only when `PV_DEV_BUILD_OPT_IN=1` is set. Missing
/// git tags prove nothing: release-please builds run from a depth-1 checkout
/// of `main` with no tags, and they must stay release builds.
pub fn is_dev_build(opt_in: Option<&str>) -> bool {
    opt_in == Some("1")
}

#[cfg(test)]
mod tests {
    use super::is_dev_build;

    #[test]
    fn an_unmarked_build_is_a_release_build() {
        assert!(!is_dev_build(None));
    }

    #[test]
    fn only_an_explicit_opt_in_marks_a_dev_build() {
        assert!(is_dev_build(Some("1")));
        assert!(!is_dev_build(Some("0")));
        assert!(!is_dev_build(Some("")));
        assert!(!is_dev_build(Some("true")));
    }
}

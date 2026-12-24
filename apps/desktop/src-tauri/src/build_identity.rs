// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Which build this is: the git sha it was made from and whether it is a dev
//! build (every build is, unless `PV_RELEASE_BUILD=1`). `build.rs` embeds both; the version
//! files stay with release-please. Settings › About shows them, and the
//! updater treats a dev build as ahead of its own release line.

use serde::Serialize;

/// The short git sha the binary was built from, or `unknown` without git.
pub const GIT_SHA: &str = env!("PV_GIT_SHA");

/// Whether the binary was built without `PV_RELEASE_BUILD=1`.
pub const DEV_BUILD: bool = matches!(env!("PV_DEV_BUILD").as_bytes(), b"1");

/// Present verbatim in the binary so the release workflows can check the
/// artifact (`scripts/release/assert-release-build.mjs`). `black_box` in
/// `library_build_identity` keeps the linker from dropping it.
pub static BUILD_KIND_MARKER: &str =
    if DEV_BUILD { "pv-build-kind:dev:marker" } else { "pv-build-kind:release:marker" };

/// What Settings › About shows besides the version.
#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct BuildIdentity {
    pub git_sha: String,
    pub dev_build: bool,
}

/// The git sha and dev marker this binary was built with.
#[must_use]
#[tauri::command]
#[specta::specta]
pub fn library_build_identity() -> BuildIdentity {
    std::hint::black_box(BUILD_KIND_MARKER);
    BuildIdentity { git_sha: GIT_SHA.to_owned(), dev_build: DEV_BUILD }
}

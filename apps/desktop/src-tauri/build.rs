// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/// Run `git` with `args`, returning trimmed stdout when it succeeds.
fn git(args: &[&str]) -> Option<String> {
    let output = std::process::Command::new("git").args(args).output().ok()?;
    output.status.success().then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// A release tag is `vX.Y.Z` or a candidate `rc/vX.Y.Z-rc.N`.
fn is_release_tag(name: &str) -> bool {
    let name = name.strip_prefix("rc/").unwrap_or(name);
    name.strip_prefix('v').is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
}

/// Embed the git sha and whether this build is a dev build (not made from a
/// release tag) as `PV_GIT_SHA` and `PV_DEV_BUILD`. The version files are not
/// touched: release-please owns them.
fn embed_build_identity() {
    let ci_tag = std::env::var("GITHUB_REF_TYPE").is_ok_and(|kind| kind == "tag")
        && std::env::var("GITHUB_REF_NAME").is_ok_and(|name| is_release_tag(&name));
    let tagged = ci_tag
        || git(&["describe", "--exact-match", "--tags", "HEAD"])
            .is_some_and(|tag| is_release_tag(&tag));
    let sha = git(&["rev-parse", "--short=12", "HEAD"]).unwrap_or_else(|| "unknown".to_owned());
    println!("cargo:rustc-env=PV_GIT_SHA={sha}");
    println!("cargo:rustc-env=PV_DEV_BUILD={}", u8::from(!tagged));
    println!("cargo:rerun-if-env-changed=GITHUB_REF_TYPE");
    println!("cargo:rerun-if-env-changed=GITHUB_REF_NAME");
    if let Some(head) = git(&["rev-parse", "--git-path", "HEAD"]) {
        println!("cargo:rerun-if-changed={head}");
    }
}

fn main() {
    embed_build_identity();
    // `mut` is only exercised by the `#[cfg(windows)]` block and the
    // capability-glob branch below.
    #[allow(unused_mut)]
    let mut attributes = tauri_build::Attributes::new();

    // A capability file cannot be `cfg`-gated, so the dev-only grants live in
    // `capabilities/dev/` and this narrows the default `./capabilities/**/*`
    // glob to the top level when `dev-tools` is off. Those grants name
    // permissions from plugins the same feature gates, and an unknown
    // permission is a build error, so the two gates cannot drift apart.
    if std::env::var_os("CARGO_FEATURE_DEV_TOOLS").is_none() {
        println!("cargo:rerun-if-changed=capabilities");
        attributes = attributes.capabilities_path_pattern("./capabilities/*.json");
    }

    // Windows-only workaround for a known upstream tauri-build/embed-resource
    // limitation: `tauri_build::build()`'s default app-manifest embedding uses
    // `rustc-link-arg-bins`, which only links the manifest into the crate's
    // own [[bin]] target — never into `tests/*.rs` integration test binaries.
    // Without the Common-Controls-v6 manifest, any test binary that touches
    // `tauri::test::mock_builder()`/`mock_context()` (this crate's
    // tests/commands.rs) crashes on startup on Windows with
    // STATUS_ENTRYPOINT_NOT_FOUND (0xc0000139) before any test runs.
    // See https://github.com/tauri-apps/tauri/issues/13419 and
    // https://github.com/tauri-apps/tauri/issues/13954. Embedding the same
    // manifest ourselves via `cargo:rustc-link-arg` (no `-bins` suffix) applies
    // it to every linked artifact, including tests.
    #[cfg(windows)]
    {
        attributes = attributes
            .windows_attributes(tauri_build::WindowsAttributes::new_without_app_manifest());
        add_windows_manifest();
    }

    tauri_build::try_build(attributes).expect("tauri_build::try_build failed");
}

#[cfg(windows)]
fn add_windows_manifest() {
    static WINDOWS_MANIFEST_FILE: &str = "windows-app-manifest.xml";

    let manifest = std::env::current_dir().unwrap().join(WINDOWS_MANIFEST_FILE);

    println!("cargo:rerun-if-changed={}", manifest.display());
    // Embed the Windows application manifest file into every binary produced
    // from this crate (bins, cdylib, and test executables alike).
    println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg=/MANIFESTINPUT:{}", manifest.to_str().unwrap());
    // Turn linker warnings (e.g. a malformed manifest) into hard errors.
    println!("cargo:rustc-link-arg=/WX");
}

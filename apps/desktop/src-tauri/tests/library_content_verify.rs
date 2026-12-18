// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! `library_start_content_verify_scan` through the shell's IPC: it reaches the
//! content-verify scan, which finds a rewrite that kept its size, mtime and file
//! id, while `library_start_scan` leaves the frame's bound digest alone.
//!
//! One Unreviewed frame holds the digest its review bound. Its bytes are
//! rewritten with the same size and mtime; an ordinary scan leaves the digest,
//! the verification replaces it.

#[path = "../../../../crates/platevault-core/tests/support/scan.rs"]
mod scan_support;
mod support;

use std::path::Path;
use std::sync::Arc;

use fits_fixtures::FitsFixture;
use platevault_core::library::{InventoryProbe, Library};
use platevault_core::{ExpectedAsset, NativePath, Quality, ScanState};
use scan_support::{ScanWatch, PATIENCE};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use support::Ipc;
use tauri::test::{mock_builder, mock_context, noop_assets, MockRuntime};
use tauri::{Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

struct Shell {
    webview: WebviewWindow<MockRuntime>,
    _app: tauri::App<MockRuntime>,
}

impl Shell {
    fn open(data_dir: &Path) -> Self {
        std::fs::create_dir_all(data_dir).expect("data dir");
        let library = tauri::async_runtime::block_on(Library::open(
            &data_dir.join(desktop_shell::library_shell::CATALOG_FILE),
            None,
        ))
        .expect("open library");
        let app = mock_builder()
            .invoke_handler(tauri::generate_handler![
                desktop_shell::commands::library::library_register_location,
                desktop_shell::commands::library::library_start_scan,
                desktop_shell::commands::library::library_start_content_verify_scan,
                desktop_shell::commands::library::library_scan_status,
            ])
            .build(mock_context(noop_assets()))
            .expect("build mock app");
        app.manage(library);
        let webview = WebviewWindowBuilder::new(&app, "library", WebviewUrl::default())
            .build()
            .expect("library window");
        Self { webview, _app: app }
    }

    fn library(&self) -> Arc<Library> {
        Arc::clone(&self.webview.state::<Arc<Library>>())
    }

    /// Run a scan command to its terminal event.
    fn scan(&self, command: &str, location: &Value) {
        let watch = ScanWatch::new(&self.library());
        let started = self.call(command, &json!({ "locationId": location }));
        let id = serde_json::from_value(started["id"].clone()).expect("scan id");
        let finished = tauri::async_runtime::block_on(watch.terminal(id, PATIENCE));
        assert_eq!(finished.state, ScanState::Completed, "{finished:?}");
    }

    fn digest_of_the_frame(&self, location: &Value) -> Option<String> {
        let id = serde_json::from_value(location.clone()).expect("location id");
        let assets = tauri::async_runtime::block_on(self.library().catalog().location_assets(id))
            .expect("assets");
        assert_eq!(assets.len(), 1);
        assets[0].fingerprint.content_sha256.clone()
    }
}

impl Ipc for Shell {
    fn webview(&self) -> &WebviewWindow<MockRuntime> {
        &self.webview
    }
}

fn sha256(path: &Path) -> String {
    hex::encode(Sha256::digest(std::fs::read(path).expect("readable")))
}

/// Flip the last byte and restore the modification time, so only a hash can tell.
fn rewrite_keeping_size_and_mtime(path: &Path) {
    let modified = std::fs::metadata(path).expect("metadata").modified().expect("mtime");
    let mut bytes = std::fs::read(path).expect("read");
    let last = bytes.len() - 1;
    bytes[last] ^= 0x5a;
    std::fs::write(path, &bytes).expect("rewrite");
    let file = std::fs::OpenOptions::new().write(true).open(path).expect("open");
    file.set_times(std::fs::FileTimes::new().set_modified(modified)).expect("restore mtime");
}

#[test]
fn the_content_verify_command_finds_the_rewrite_an_ordinary_scan_does_not() {
    let temp = tempfile::tempdir().expect("temp dir");
    let root = temp.path().join("captures");
    std::fs::create_dir_all(&root).expect("root");
    let frame = root.join("light.fits");
    FitsFixture::new()
        .card("SIMPLE  =                    T")
        .card("BITPIX  =                   16")
        .card("NAXIS   =                    2")
        .card("NAXIS1  =                    4")
        .card("NAXIS2  =                    4")
        .imagetyp("LIGHT")
        .filter("Ha")
        .exptime(300.0)
        .date_obs("2026-09-18T22:00:00Z")
        .write(&frame);
    let shell = Shell::open(&temp.path().join("data"));
    let location = shell.call(
        "library_register_location",
        &json!({
            "path": serde_json::to_value(NativePath::from_path(&root)).expect("path JSON"),
            "displayName": "Captured",
            "role": "captures",
        }),
    )["id"]
        .clone();
    shell.scan("library_start_scan", &location);

    // Review binds the digest; withdrawing the decision leaves it on an Unreviewed frame.
    let library = shell.library();
    let id = serde_json::from_value(location.clone()).expect("location id");
    let catalog = library.catalog();
    let expect = |asset: &platevault_core::Asset| ExpectedAsset {
        asset_id: asset.id,
        decision_revision: asset.decision_revision,
        fingerprint: asset.fingerprint.clone(),
    };
    let asset =
        tauri::async_runtime::block_on(catalog.location_assets(id)).expect("assets").remove(0);
    tauri::async_runtime::block_on(catalog.set_quality(
        &[expect(&asset)],
        Quality::Usable,
        InventoryProbe::default(),
    ))
    .expect("review");
    let decided =
        tauri::async_runtime::block_on(catalog.location_assets(id)).expect("assets").remove(0);
    tauri::async_runtime::block_on(catalog.set_quality(
        &[expect(&decided)],
        Quality::Unreviewed,
        InventoryProbe::default(),
    ))
    .expect("withdraw");
    let original = sha256(&frame);
    assert_eq!(shell.digest_of_the_frame(&location), Some(original.clone()));

    rewrite_keeping_size_and_mtime(&frame);
    let rewritten = sha256(&frame);
    assert_ne!(original, rewritten);
    shell.scan("library_start_scan", &location);
    assert_eq!(shell.digest_of_the_frame(&location), Some(original), "an ordinary scan misses it");

    shell.scan("library_start_content_verify_scan", &location);
    assert_eq!(shell.digest_of_the_frame(&location), Some(rewritten), "the verification finds it");
}

// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The library host's updater (astro-plan-ut6sr, spec 051 FR-029, J17 S1):
//! started by the library host's own startup step, a manual check through the
//! library update commands reads the release list and the chosen release's
//! manifest this test serves on the loopback address and shows the release
//! it announces, and nothing is downloaded.
//! Without an updater the commands answer `provider_unavailable`.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use contracts_core::updates::UpdatePhase;
use desktop_services::update::offer::Offers;
use desktop_services::update::{LaunchedApp, Updater};
use desktop_shell::commands::library_update;
use desktop_shell::library_shell::{self, DATA_DIR_ENV};
use platevault_core::preferences::PreferenceStore;
use serde_json::json;
use tauri::test::{mock_builder, mock_context, noop_assets};
use tauri::Manager;

/// Serve a release list at `/releases` naming one published `v9.9.9` whose
/// `latest.json` asset is `manifest`, and 404 elsewhere; returns the release
/// list URL and every path requested.
fn serve(manifest: Vec<u8>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let base = format!("http://{}", listener.local_addr().expect("address"));
    let list = serde_json::to_vec(&json!([{
        "tag_name": "v9.9.9",
        "draft": false,
        "prerelease": false,
        "published_at": "2026-12-01T00:00:00Z",
        "assets": [{ "name": "latest.json", "browser_download_url": format!("{base}/latest.json") }],
    }]))
    .expect("release list");
    let url = format!("{base}/releases");
    let requests = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&requests);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
            let mut request_line = String::new();
            reader.read_line(&mut request_line).expect("request line");
            let mut header = String::new();
            while reader.read_line(&mut header).unwrap_or(0) > 2 {
                header.clear();
            }
            let path = request_line.split_whitespace().nth(1).unwrap_or_default().to_owned();
            let (status, body) = match path.as_str() {
                "/releases" => ("200 OK", list.clone()),
                "/latest.json" => ("200 OK", manifest.clone()),
                _ => ("404 Not Found", Vec::new()),
            };
            seen.lock().expect("requests").push(path);
            let head = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes()).and_then(|()| stream.write_all(&body));
        }
    });
    (url, requests)
}

/// A `latest.json` announcing 9.9.9 for every desktop platform's bare key,
/// its payload on the loopback release host.
fn manifest() -> Vec<u8> {
    let entry = json!({ "url": "https://127.0.0.1:9/never-downloaded", "signature": "unused" });
    let platforms: serde_json::Map<_, _> =
        ["linux-x86_64", "linux-aarch64", "darwin-x86_64", "darwin-aarch64", "windows-x86_64"]
            .into_iter()
            .map(|key| (key.to_owned(), entry.clone()))
            .collect();
    serde_json::to_vec(&json!({ "version": "9.9.9", "notes": "Notes.", "platforms": platforms }))
        .expect("manifest")
}

/// The signed feed's public key, as the shell configs carry it.
fn public_key() -> String {
    let config: serde_json::Value =
        serde_json::from_str(include_str!("../library/tauri.conf.json")).expect("library config");
    config["plugins"]["updater"]["pubkey"].as_str().expect("pubkey").to_owned()
}

#[test]
fn library_startup_registers_updates_and_a_manual_check_makes_the_offer() {
    let (releases, requests) = serve(manifest());
    // The library host reads its release list from the app config; point it
    // at the loopback list, keeping the shipped key.
    let mut context = mock_context(noop_assets());
    context
        .config_mut()
        .plugins
        .0
        .insert("updater".to_owned(), json!({ "pubkey": public_key(), "releases": releases }));
    // The settings store goes beside an isolated catalog, as a test run's does.
    let store = tempfile::tempdir().expect("store dir");
    std::env::set_var(DATA_DIR_ENV, store.path());

    // `library_shell::run` gets its app only from this step.
    let app = library_shell::build_host(
        mock_builder(),
        context,
        LaunchedApp::record(),
        Updater::for_local_feed,
    )
    .expect("library host");
    assert!(app.try_state::<Arc<PreferenceStore>>().is_some(), "the settings store is managed");

    let handle = app.handle();
    assert_eq!(library_update::status(handle).expect("status").phase, UpdatePhase::Idle);
    assert_eq!(handle.state::<Offers>().current().version, None);

    tauri::async_runtime::block_on(library_update::check(handle, false)).expect("check");

    let status = library_update::status(handle).expect("status");
    assert_eq!(status.phase, UpdatePhase::Available, "{status:?}");
    assert_eq!(status.version.as_deref(), Some("9.9.9"));
    // The offer is produced by the task the startup spawned.
    let offers = handle.state::<Offers>();
    let mut offered = None;
    for _ in 0..100 {
        offered = offers.current().version;
        if offered.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(offered.as_deref(), Some("9.9.9"), "the startup's offer names the release");
    assert_eq!(
        *requests.lock().expect("requests"),
        ["/releases", "/latest.json"],
        "one release list read, one manifest read and no download"
    );
}

#[test]
fn without_an_updater_the_commands_answer_provider_unavailable() {
    let app = mock_builder().build(mock_context(noop_assets())).expect("mock app");
    let error = library_update::status(app.handle()).expect_err("no updater");
    assert_eq!(serde_json::to_value(&error).expect("wire")["code"], "provider_unavailable");
    let error = tauri::async_runtime::block_on(library_update::check(app.handle(), false))
        .expect_err("no updater");
    assert_eq!(serde_json::to_value(&error).expect("wire")["code"], "provider_unavailable");
}

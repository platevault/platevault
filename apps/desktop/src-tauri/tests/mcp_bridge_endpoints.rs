// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Two library shells with the dev MCP bridge, alive at once, each driven
//! through the endpoint it reported (`mcp_bridge_endpoint`). Each run gets its
//! own catalog, webview, hand-off file and token. The bridge's backend state
//! carries the process's working directory, which each run sets to its own
//! catalog directory, so an endpoint that reaches the wrong app reads the
//! other run's marker. A held exact port must fail startup with no endpoint
//! reported. The shells build their GUI, so on Linux these tests need a
//! display; CI would run them under Xvfb with the `dev-tools` feature.
#![cfg(feature = "dev-tools")]

use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use desktop_shell::library_shell::{CATALOG_FILE, DATA_DIR_ENV};
use desktop_shell::mcp_bridge_endpoint::{HANDOFF_ENV, PORT_ENV, TOKEN_ENV};

const BIN: &str = env!("CARGO_BIN_EXE_platevault-library");
/// A debug build migrates a fresh catalog before its GUI comes up.
const READY: Duration = Duration::from_secs(240);
const EXIT: Duration = Duration::from_secs(60);

struct Run {
    root: tempfile::TempDir,
    catalog: PathBuf,
    handoff: PathBuf,
    token: String,
}

impl Run {
    fn new(name: &str) -> Self {
        let root = tempfile::tempdir().expect("temp dir");
        let catalog = root.path().join("catalog");
        std::fs::create_dir_all(&catalog).expect("catalog dir");
        let handoff = root.path().join("mcp-bridge.json");
        let token = format!("{name}-{}", std::process::id());
        Self { root, catalog, handoff, token }
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.root.path().join("shell.log")).unwrap_or_default()
    }

    /// The shell on this run's own data, webview and hand-off paths.
    fn shell(&self, port: &str) -> Command {
        let log = std::fs::File::create(self.root.path().join("shell.log")).expect("log");
        let mut command = Command::new(BIN);
        command
            .current_dir(&self.catalog)
            .env(DATA_DIR_ENV, &self.catalog)
            .env("PV_MCP_BRIDGE_ENABLE", "1")
            .env(PORT_ENV, port)
            .env(TOKEN_ENV, &self.token)
            .env(HANDOFF_ENV, &self.handoff)
            .env("XDG_DATA_HOME", self.root.path().join("xdg-data"))
            .env("XDG_CONFIG_HOME", self.root.path().join("xdg-config"))
            .env("XDG_CACHE_HOME", self.root.path().join("xdg-cache"))
            .env("WEBVIEW2_USER_DATA_FOLDER", self.root.path().join("webview2"))
            .env("RUST_LOG", "info")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(log);
        command
    }
}

/// Kills the shell when the test ends, pass or fail.
struct Shell(Child);

impl Drop for Shell {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn has_display() -> bool {
    if !cfg!(target_os = "linux") {
        return true;
    }
    let set = |name| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    if set("DISPLAY") || set("WAYLAND_DISPLAY") {
        return true;
    }
    assert!(!set("PV_REQUIRE_DISPLAY"), "PV_REQUIRE_DISPLAY is set but there is no display");
    eprintln!("skipped: the shell needs a display (run under xvfb-run)");
    false
}

/// The driver's side: wait for the hand-off, and accept it only when it
/// carries this run's token and the shell's own pid.
fn endpoint(run: &Run, shell: &mut Shell) -> String {
    let deadline = Instant::now() + READY;
    loop {
        if let Ok(text) = std::fs::read_to_string(&run.handoff) {
            let handoff: serde_json::Value = serde_json::from_str(&text).expect("hand-off JSON");
            assert_eq!(handoff["token"], run.token.as_str(), "hand-off of another run");
            assert_eq!(handoff["pid"], shell.0.id(), "hand-off of another process");
            return handoff["endpoint"].as_str().expect("endpoint").to_owned();
        }
        if let Some(status) = shell.0.try_wait().expect("poll shell") {
            panic!("shell exited {status} before reporting an endpoint: {}", run.log());
        }
        assert!(Instant::now() < deadline, "no endpoint within {READY:?}: {}", run.log());
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The working directory the app behind `endpoint` reports.
fn served_cwd(endpoint: &str) -> PathBuf {
    use tungstenite::Message;

    let addr = endpoint.strip_prefix("ws://").expect("ws endpoint");
    let stream = TcpStream::connect(addr).expect("connect to endpoint");
    stream.set_read_timeout(Some(Duration::from_secs(10))).expect("timeout");
    let (mut socket, _) = tungstenite::client(format!("{endpoint}/"), stream).expect("handshake");
    let request = serde_json::json!({
        "id": "catalog-marker",
        "command": "invoke_tauri",
        "args": { "command": "plugin:mcp-bridge|get_backend_state", "args": {} },
    });
    socket.send(Message::text(request.to_string())).expect("send");
    loop {
        let message = socket.read().expect("read");
        let Ok(text) = message.to_text() else { continue };
        let Ok(reply) = serde_json::from_str::<serde_json::Value>(text) else { continue };
        if reply["id"] == "catalog-marker" {
            assert_eq!(reply["success"], true, "{reply}");
            return PathBuf::from(reply["data"]["cwd"].as_str().expect("cwd"));
        }
    }
}

fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).expect("canonicalize")
}

/// Two shells alive at once each report their own endpoint, and each endpoint
/// reaches the app on its own catalog.
#[test]
fn two_shells_each_serve_their_own_catalog() {
    if !has_display() {
        return;
    }
    let runs = [Run::new("a"), Run::new("b")];
    let mut shells: Vec<Shell> =
        runs.iter().map(|run| Shell(run.shell("auto").spawn().expect("spawn"))).collect();
    let endpoints: Vec<String> =
        runs.iter().zip(&mut shells).map(|(run, shell)| endpoint(run, shell)).collect();
    assert_ne!(endpoints[0], endpoints[1]);
    for (run, endpoint) in runs.iter().zip(&endpoints) {
        assert_eq!(canonical(&served_cwd(endpoint)), canonical(&run.catalog), "{endpoint}");
        assert!(run.catalog.join(CATALOG_FILE).exists(), "each run opens its own catalog");
    }
    for shell in &mut shells {
        assert!(shell.0.try_wait().expect("poll").is_none(), "both shells stay alive");
    }
}

/// An exact port another process holds stops startup: the shell exits
/// nonzero and reports no endpoint, rather than serving the next port.
#[test]
fn a_held_exact_port_fails_startup_without_an_endpoint() {
    if !has_display() {
        return;
    }
    let held = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("hold a port");
    let port = held.local_addr().expect("port").port();
    let run = Run::new("held");
    let mut shell = Shell(run.shell(&port.to_string()).spawn().expect("spawn"));
    let deadline = Instant::now() + EXIT;
    let status = loop {
        if let Some(status) = shell.0.try_wait().expect("poll shell") {
            break status;
        }
        assert!(Instant::now() < deadline, "shell still running on a held port: {}", run.log());
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(!status.success(), "exit {status}: {}", run.log());
    assert!(!run.handoff.exists(), "no endpoint may be reported");
    drop(held);
}

// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Two app processes with the dev MCP bridge, alive at once, each driven
//! through the endpoint it reported, via the driver side of
//! `mcp_bridge_endpoint` ([`connect`]): a hand-off is taken only with the
//! spawn's own token, and the app on the connection must confirm that token
//! and the hand-off's pid before any command is sent.
//!
//! The E2E journeys launch `desktop_shell` (`crates/e2e-tests`), so the pair
//! test runs that binary with the harness's per-spawn environment, which needs
//! the `e2e` feature as well (it alone lets two copies skip the single-instance
//! guard). The library shell gets the same pair test. Each run has its own
//! data, catalog, database, webview, hand-off file and token; each app's
//! working directory is its own root, so an endpoint that reaches the wrong
//! app reads the other run's marker. On Linux these tests need a display; CI
//! runs them under Xvfb with `e2e,dev-tools` and `PV_REQUIRE_DISPLAY=1`.
#![cfg(feature = "dev-tools")]

use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use desktop_shell::library_shell::{CATALOG_FILE, DATA_DIR_ENV};
use desktop_shell::mcp_bridge_endpoint::{
    connect, BoundedStream, HANDOFF_ENV, PORT_ENV, TOKEN_ENV,
};
use tungstenite::{Message, WebSocket};

/// A debug build migrates a fresh catalog before its GUI comes up.
const READY: Duration = Duration::from_secs(240);
const EXIT: Duration = Duration::from_secs(90);

#[derive(Clone, Copy)]
enum App {
    /// The binary the E2E harness launches.
    #[cfg(feature = "e2e")]
    Desktop,
    Library,
}

struct Run {
    app: App,
    root: tempfile::TempDir,
    handoff: PathBuf,
    token: String,
}

impl Run {
    fn new(app: App) -> Self {
        let root = tempfile::tempdir().expect("temp dir");
        let handoff = root.path().join("mcp-bridge.json");
        Self { app, root, handoff, token: uuid::Uuid::new_v4().to_string() }
    }

    fn catalog(&self) -> PathBuf {
        self.root.path().join("library")
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.root.path().join("shell.log")).unwrap_or_default()
    }

    /// The app on this run's own data, webview and hand-off paths, as the
    /// E2E harness sets them (`crates/e2e-tests/tests/common/boot.rs`).
    fn command(&self, port: &str) -> Command {
        let root = self.root.path();
        std::fs::create_dir_all(self.catalog()).expect("catalog dir");
        let log = std::fs::File::create(root.join("shell.log")).expect("log");
        let mut command = match self.app {
            #[cfg(feature = "e2e")]
            App::Desktop => {
                let mut command = Command::new(env!("CARGO_BIN_EXE_desktop_shell"));
                let webdriver = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("port");
                let webdriver = webdriver.local_addr().expect("port").port().to_string();
                let db = root.join("e2e-test.db");
                command
                    .env("PV_DATA_DIR", root.join("appdata"))
                    .env("PV_DB_URL", format!("sqlite://{}?mode=rwc", db.display()))
                    .env("TAURI_WEBDRIVER_PORT", &webdriver)
                    .env("PV_E2E_INSTANCE_ID", &webdriver);
                command
            }
            App::Library => Command::new(env!("CARGO_BIN_EXE_platevault-library")),
        };
        command
            .current_dir(root)
            .env(DATA_DIR_ENV, self.catalog())
            .env("PV_MCP_BRIDGE_ENABLE", "1")
            .env(PORT_ENV, port)
            .env(TOKEN_ENV, &self.token)
            .env(HANDOFF_ENV, &self.handoff)
            .env("XDG_DATA_HOME", root.join("xdg-data"))
            .env("XDG_CONFIG_HOME", root.join("xdg-config"))
            .env("XDG_CACHE_HOME", root.join("xdg-cache"))
            .env("WEBVIEW2_USER_DATA_FOLDER", root.join("webview2"))
            .env("RUST_LOG", "info")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(log);
        command
    }

    fn spawn(&self, port: &str) -> Shell {
        Shell(self.command(port).spawn().expect("spawn"))
    }
}

/// Kills the app when the test ends, pass or fail.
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
    eprintln!("skipped: the app needs a display (run under xvfb-run)");
    false
}

/// The driver's side: a verified connection to this run's app, checked
/// against the process the test spawned.
fn drive(run: &Run, shell: &mut Shell) -> WebSocket<BoundedStream> {
    let deadline = Instant::now() + READY;
    loop {
        match connect(&run.handoff, &run.token, false, Duration::from_secs(2)) {
            Ok((socket, handoff)) => {
                assert_eq!(handoff.pid, shell.0.id(), "hand-off of another process");
                return socket;
            }
            Err(error) => {
                if let Some(status) = shell.0.try_wait().expect("poll") {
                    panic!("app exited {status} before a verified endpoint: {}", run.log());
                }
                assert!(Instant::now() < deadline, "{error}: {}", run.log());
            }
        }
    }
}

/// The working directory of the app on `socket`: its run's own root.
fn served_cwd(socket: &mut WebSocket<BoundedStream>) -> PathBuf {
    let request = serde_json::json!({
        "id": "run-marker",
        "command": "invoke_tauri",
        "args": { "command": "plugin:mcp-bridge|get_backend_state", "args": {} },
    });
    socket.send(Message::text(request.to_string())).expect("send");
    // The verified connection is unbounded; bound this wait.
    socket.get_ref().get_ref().set_read_timeout(Some(Duration::from_secs(5))).expect("timeout");
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        assert!(Instant::now() < deadline, "no get_backend_state reply");
        let message = match socket.read() {
            Ok(message) => message,
            Err(tungstenite::Error::Io(err))
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                continue;
            }
            Err(err) => panic!("read: {err}"),
        };
        let Ok(text) = message.to_text() else { continue };
        let Ok(reply) = serde_json::from_str::<serde_json::Value>(text) else { continue };
        if reply["id"] == "run-marker" {
            assert_eq!(reply["success"], true, "{reply}");
            return PathBuf::from(reply["data"]["cwd"].as_str().expect("cwd"));
        }
    }
}

fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).expect("canonicalize")
}

/// Two copies alive at once each report their own endpoint, each verified
/// connection reaches the app on its own data, and both stay up (each owns
/// its own catalog).
fn pair_each_serve_their_own_data(app: App) {
    if !has_display() {
        return;
    }
    let runs = [Run::new(app), Run::new(app)];
    let mut shells: Vec<Shell> = runs.iter().map(|run| run.spawn("auto")).collect();
    let mut sockets: Vec<_> =
        runs.iter().zip(&mut shells).map(|(run, shell)| drive(run, shell)).collect();
    for (run, socket) in runs.iter().zip(&mut sockets) {
        assert_eq!(canonical(&served_cwd(socket)), canonical(run.root.path()));
        // What each app persisted is in its own run: the catalog (library
        // shell, one owner each) or the database (desktop shell).
        let persisted = match run.app {
            #[cfg(feature = "e2e")]
            App::Desktop => run.root.path().join("e2e-test.db"),
            App::Library => run.catalog().join(CATALOG_FILE),
        };
        // The cwd reply does not wait for boot to open the database, so wait
        // for the file before calling it missing.
        let deadline = Instant::now() + Duration::from_secs(60);
        while !persisted.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(200));
        }
        assert!(persisted.exists(), "{} missing: {}", persisted.display(), run.log());
    }
    for shell in &mut shells {
        assert!(shell.0.try_wait().expect("poll").is_none(), "both apps stay alive");
    }
}

#[cfg(feature = "e2e")]
#[test]
fn two_desktop_shells_each_serve_their_own_data() {
    pair_each_serve_their_own_data(App::Desktop);
}

#[test]
fn two_library_shells_each_serve_their_own_data() {
    pair_each_serve_their_own_data(App::Library);
}

/// A relaunch on the same hand-off path, with the previous launch's file still
/// there, is driven only once the new process has published its own.
#[test]
fn a_relaunch_never_drives_the_previous_handoff() {
    if !has_display() {
        return;
    }
    let mut run = Run::new(App::Library);
    let mut first = run.spawn("auto");
    drop(drive(&run, &mut first));
    drop(first);
    assert!(run.handoff.exists(), "the previous launch's hand-off is still there");
    run.token = uuid::Uuid::new_v4().to_string();
    let mut second = run.spawn("auto");
    let mut socket = drive(&run, &mut second);
    assert_eq!(canonical(&served_cwd(&mut socket)), canonical(run.root.path()));
}

/// An exact port another process holds stops startup: the app exits nonzero,
/// says why, and reports no endpoint, rather than serving the next port.
#[test]
fn a_held_exact_port_fails_startup_without_an_endpoint() {
    if !has_display() {
        return;
    }
    // A port the app would accept as exact (1024 to 65435); the OS may assign
    // one above that range.
    let (held, port) = loop {
        let held = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("hold a port");
        let port = held.local_addr().expect("port").port();
        if (1024..=65435).contains(&port) {
            break (held, port);
        }
    };
    let run = Run::new(App::Library);
    let mut shell = run.spawn(&port.to_string());
    let deadline = Instant::now() + EXIT;
    let status = loop {
        if let Some(status) = shell.0.try_wait().expect("poll") {
            break status;
        }
        assert!(Instant::now() < deadline, "app still running on a held port: {}", run.log());
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(!status.success(), "exit {status}: {}", run.log());
    assert!(run.log().contains("another process owns it"), "diagnostic: {}", run.log());
    assert!(!run.handoff.exists(), "no endpoint may be reported");
    drop(held);
}

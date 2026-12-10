// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Test stand-in for `tauri-webdriver` and the app it launches, spawned by the
//! E2E launcher test (`tests/common/helpers.rs`, `launcher_tests`) through the
//! production launcher. It keeps "local storage" where the app's webview
//! does, under the browser-profile location the environment gives it, so two
//! spawns that share a profile read each other's value.
//!
//! `PV_STANDIN_STORAGE=key=value`: write `value` under `key`, print
//! `written`, wait for a line on stdin, then read `key` back and print
//! `key=value` lines: `read`, `profile`, `cwd`, `token`, `handoff`, `args`.
//!
//! Without `PV_STANDIN_STORAGE` it stands in for `tauri-webdriver` with an app
//! that refuses to start. It serves WebDriver on `--port`: a session request
//! carrying `tauri:options.application` spawns that program as the app (with
//! `PV_STANDIN_APP=refuse`), never reaps it, and every request is answered
//! `session not created`, as the driver does when its app's plugin never
//! comes up. The app prints WebView2's profile-in-use refusal and exits 1.

use std::io::BufRead as _;
use std::path::PathBuf;

/// Where the webview keeps its profile on this OS, from the variable the
/// E2E instance environment sets (see `InstanceEnv::isolated`).
fn profile() -> Result<PathBuf, String> {
    let (var, sub) = if cfg!(target_os = "windows") {
        ("WEBVIEW2_USER_DATA_FOLDER", "")
    } else if cfg!(target_os = "macos") {
        ("HOME", "Library/WebKit/pv-e2e-standin")
    } else {
        ("XDG_DATA_HOME", "pv-e2e-standin")
    };
    let base =
        std::env::var_os(var).filter(|v| !v.is_empty()).ok_or(format!("{var} is not set"))?;
    Ok(PathBuf::from(base).join(sub).join("localstorage"))
}

/// WebView2's refusal of a user-data folder already in use, as the app logs it.
const REFUSAL: &str = "failed to create the `main` window: WebView2 error: (0x8007139F)";

fn main() -> Result<(), String> {
    if std::env::var_os("PV_STANDIN_APP").is_some() {
        eprintln!("{REFUSAL}");
        std::process::exit(1);
    }
    let Ok(storage) = std::env::var("PV_STANDIN_STORAGE") else {
        return serve_refusing_driver();
    };
    let (key, value) = storage.split_once('=').ok_or("PV_STANDIN_STORAGE is not key=value")?;
    let dir = profile()?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let entry = dir.join(key);
    std::fs::write(&entry, value).map_err(|e| format!("{}: {e}", entry.display()))?;
    println!("written");
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line).map_err(|e| format!("stdin: {e}"))?;
    let read = std::fs::read_to_string(&entry).map_err(|e| format!("{}: {e}", entry.display()))?;
    let var = |name| std::env::var(name).unwrap_or_default();
    let cwd = std::env::current_dir().map_err(|e| format!("cwd: {e}"))?;
    println!("read={read}");
    println!("profile={}", dir.display());
    println!("cwd={}", cwd.display());
    println!("token={}", var("PV_MCP_BRIDGE_TOKEN"));
    println!("handoff={}", var("PV_MCP_BRIDGE_HANDOFF"));
    println!("args={}", std::env::args().skip(1).collect::<Vec<_>>().join(" "));
    Ok(())
}

/// The `tauri-webdriver` stand-in: see the module docs.
fn serve_refusing_driver() -> Result<(), String> {
    use std::io::{Read as _, Write as _};
    let args: Vec<String> = std::env::args().collect();
    let port = args
        .iter()
        .position(|a| a == "--port")
        .and_then(|i| args.get(i + 1))
        .ok_or("--port is missing")?;
    let listener = std::net::TcpListener::bind(format!("127.0.0.1:{port}"))
        .map_err(|e| format!("bind {port}: {e}"))?;
    // Held, never waited on: the real driver keeps its app's handle the same way.
    let mut apps = Vec::new();
    for stream in listener.incoming() {
        let mut stream = stream.map_err(|e| format!("accept: {e}"))?;
        let mut request = Vec::new();
        let mut buf = [0u8; 4096];
        // Read the headers, then the body up to Content-Length.
        let body = loop {
            let n = stream.read(&mut buf).map_err(|e| format!("read: {e}"))?;
            if n == 0 {
                break String::new();
            }
            request.extend_from_slice(&buf[..n]);
            let text = String::from_utf8_lossy(&request);
            if let Some(end) = text.find("\r\n\r\n") {
                let length = text[..end]
                    .lines()
                    .find_map(|l| {
                        let (name, value) = l.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse().ok())?
                    })
                    .unwrap_or(0usize);
                if request.len() >= end + 4 + length {
                    break String::from_utf8_lossy(&request[end + 4..end + 4 + length])
                        .into_owned();
                }
            }
        };
        let app = application(&body);
        if let Some(app) = app {
            let child = std::process::Command::new(app)
                .env("PV_STANDIN_APP", "refuse")
                .spawn()
                .map_err(|e| format!("spawn the app: {e}"))?;
            apps.push(child);
            // Answer once the app is gone, as the driver does after its plugin wait.
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        let reply = r#"{"value":{"error":"session not created","message":"Plugin server not ready after timeout","stacktrace":""}}"#;
        let _ = write!(
            stream,
            "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{reply}",
            reply.len()
        );
    }
    Ok(())
}

/// The `tauri:options.application` string in a session request, unescaped.
/// shortcut: a string scan, not a JSON parser (the bin has no serde_json);
/// enough for the one request shape the harness sends.
fn application(body: &str) -> Option<String> {
    let rest = &body[body.find("\"tauri:options\"")?..];
    let rest = &rest[rest.find("\"application\"")? + "\"application\"".len()..];
    let rest = rest.trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    let mut value = String::new();
    let mut chars = rest.chars();
    loop {
        match chars.next()? {
            '"' => return Some(value),
            '\\' => value.push(chars.next()?),
            c => value.push(c),
        }
    }
}

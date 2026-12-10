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

fn main() -> Result<(), String> {
    let storage =
        std::env::var("PV_STANDIN_STORAGE").map_err(|e| format!("PV_STANDIN_STORAGE: {e}"))?;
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

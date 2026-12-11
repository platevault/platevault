// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The program the E2E harness gives `tauri-webdriver` as the app to launch
//! (`tests/common/app.rs`, `start_session`). It spawns the real app named by
//! [`APP_VAR`] as its own child, with this process's arguments, environment
//! and standard streams, and waits for it. When the app exits, and before
//! this process exits, it writes the app's exit status to the per-launch file
//! named by [`STATUS_VAR`]: first to a temporary file beside it, then renamed
//! into place, so a reader sees either no file or the whole status. It then
//! exits with the app's own exit code. Once the app is spawned it also writes
//! `<status>.spawned`, which says only that the app was launched.
//!
//! That file is the harness's only evidence that the app exited before a
//! session opened: the launcher owns it, so an app that refuses before its
//! `main` runs, or one the driver reaps at once, still leaves it.
//!
//! On Windows Cargo builds this as `e2e_app_wrapper.exe`; the harness takes
//! its path, suffix included, from nextest's or Cargo's binary variable.

use std::path::{Path, PathBuf};
use std::process::ExitStatus;

/// The real app to launch.
pub const APP_VAR: &str = "PV_E2E_APP";
/// Where to write the app's exit status.
pub const STATUS_VAR: &str = "PV_E2E_APP_STATUS";

fn main() {
    let var = |name: &str| {
        std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| {
            eprintln!("e2e_app_wrapper: {name} is not set");
            std::process::exit(2);
        })
    };
    let (app, status_path) = (var(APP_VAR), var(STATUS_VAR));
    let spawned = std::process::Command::new(&app).args(std::env::args_os().skip(1)).spawn();
    let (status, code) = match spawned.and_then(|mut child| {
        // Tells the harness the app was launched, so its next session
        // request must not name the app again; never evidence of an exit.
        let mut marker = status_path.as_os_str().to_owned();
        marker.push(".spawned");
        let _ = std::fs::write(PathBuf::from(marker), child.id().to_string());
        child.wait()
    }) {
        Ok(status) => (describe(status), exit_code(status)),
        Err(e) => (format!("spawn or wait failed: {}: {e}", app.display()), 127),
    };
    if let Err(e) = write_atomically(&status_path, &status) {
        eprintln!("e2e_app_wrapper: cannot write {}: {e}", status_path.display());
    }
    std::process::exit(code);
}

/// `exit N`, or `signal N` for an app a signal ended.
fn describe(status: ExitStatus) -> String {
    if let Some(code) = status.code() {
        return format!("exit {code}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt as _;
        if let Some(signal) = status.signal() {
            return format!("signal {signal}");
        }
    }
    format!("{status}")
}

/// The app's exit code; a signal maps to `128 + N`, as a shell reports it.
fn exit_code(status: ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        return code;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt as _;
        if let Some(signal) = status.signal() {
            return 128 + signal;
        }
    }
    1
}

fn write_atomically(path: &Path, contents: &str) -> std::io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".tmp-{}", std::process::id()));
    std::fs::write(&tmp, contents)?;
    std::fs::rename(&tmp, path)
}

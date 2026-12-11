// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The program the E2E harness gives `tauri-webdriver` as the app to launch
//! (`tests/common/app.rs`, `start_session`). It spawns the real app named by
//! [`APP_VAR`] as its own child, with this process's arguments, environment
//! and standard streams, and waits for it. Before it exits it writes one
//! [`Record`] to the per-launch file named by [`STATUS_VAR`]: first to a
//! temporary file beside it, then renamed into place, so a reader sees either
//! no file or the whole record. It then exits with the app's own exit code,
//! or 127 when the app never ran.
//!
//! That file is the harness's only evidence of the app before a session
//! opens: the launcher owns it, so an app that refuses before its `main`
//! runs, or one the driver reaps at once, still leaves it. Only an
//! [`Record::Exited`] record says the app ran and exited; a
//! [`Record::SpawnFailed`] record is a setup error. The wrapper writes
//! nothing else: the harness never infers a launch from a file.
//!
//! On Windows Cargo builds this as `e2e_app_wrapper.exe`; the harness takes
//! its path, suffix included, from nextest's or Cargo's binary variable.

use std::path::{Path, PathBuf};
use std::process::ExitStatus;

/// The real app to launch.
pub const APP_VAR: &str = "PV_E2E_APP";
/// Where to write the app's exit status.
pub const STATUS_VAR: &str = "PV_E2E_APP_STATUS";

/// What the wrapper saw of the app: the one line it writes to the status
/// file. `tests/common/app.rs` (`WrapperRecord`) reads the same two forms.
enum Record {
    /// The app ran and exited: `exited exit N` or `exited signal N`.
    Exited(ExitStatus),
    /// The app could not be spawned, or waited on: `spawn-failed <error>`.
    /// No exit of the app was observed.
    SpawnFailed(String),
}

impl Record {
    fn line(&self) -> String {
        match self {
            Self::Exited(status) => format!("exited {}", describe(*status)),
            Self::SpawnFailed(error) => format!("spawn-failed {error}"),
        }
    }

    fn code(&self) -> i32 {
        match self {
            Self::Exited(status) => exit_code(*status),
            Self::SpawnFailed(_) => 127,
        }
    }
}

fn main() {
    let var = |name: &str| {
        std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| {
            eprintln!("e2e_app_wrapper: {name} is not set");
            std::process::exit(2);
        })
    };
    let (app, status_path) = (var(APP_VAR), var(STATUS_VAR));
    let record = match std::process::Command::new(&app).args(std::env::args_os().skip(1)).spawn() {
        Err(e) => Record::SpawnFailed(format!("spawn {}: {e}", app.display())),
        Ok(mut child) => match child.wait() {
            Ok(status) => Record::Exited(status),
            Err(e) => Record::SpawnFailed(format!("wait for {}: {e}", app.display())),
        },
    };
    if let Err(e) = write_atomically(&status_path, &record.line()) {
        eprintln!("e2e_app_wrapper: cannot write {}: {e}", status_path.display());
    }
    std::process::exit(record.code());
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

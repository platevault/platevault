// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! One app per catalog, across two OS processes running the real library
//! shell binary (`platevault-library`, so `library_shell::run`). The startup
//! probe (`STARTUP_PROBE_ENV`, debug builds only) records the refusal instead
//! of showing it, records every catalog open per process id, and stops the
//! owner before any window, so no display is needed.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use desktop_shell::library_shell::{DATA_DIR_ENV, STARTUP_PROBE_ENV};

const BIN: &str = env!("CARGO_BIN_EXE_platevault-library");
/// A debug build migrates a fresh catalog before it reports it open.
const OWNER_READY: Duration = Duration::from_secs(180);
const EXIT: Duration = Duration::from_secs(60);

struct Dirs {
    root: tempfile::TempDir,
    /// Holds `%` sequences: the refusal must carry the path as written.
    data: PathBuf,
    probe: PathBuf,
}

fn dirs() -> Dirs {
    let root = tempfile::tempdir().expect("temp dir");
    let data = root.path().join("catalog %s%n%d");
    let probe = root.path().join("probe");
    std::fs::create_dir_all(&data).expect("data dir");
    std::fs::create_dir_all(&probe).expect("probe dir");
    Dirs { root, data, probe }
}

/// The shell binary on the test's catalog. Its log goes to `<role>.log`, a
/// file rather than a pipe nobody drains while the owner runs.
fn shell(dirs: &Dirs, role: &str) -> Command {
    let log = std::fs::File::create(log_path(dirs, role)).expect("log file");
    let mut command = Command::new(BIN);
    command
        .env(DATA_DIR_ENV, &dirs.data)
        .env("RUST_LOG", "info")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log);
    command
}

fn log_path(dirs: &Dirs, role: &str) -> PathBuf {
    dirs.root.path().join(format!("{role}.log"))
}

fn log(dirs: &Dirs, role: &str) -> String {
    std::fs::read_to_string(log_path(dirs, role)).unwrap_or_default()
}

fn mark(probe: &Path, name: &str, pid: u32) -> PathBuf {
    probe.join(format!("{name}-{pid}"))
}

/// Start the owner and wait, bounded, until it has opened the catalog.
fn start_owner(dirs: &Dirs) -> Child {
    let mut owner =
        shell(dirs, "owner").env(STARTUP_PROBE_ENV, &dirs.probe).spawn().expect("spawn owner");
    let opened = mark(&dirs.probe, "opened", owner.id());
    let deadline = Instant::now() + OWNER_READY;
    while !opened.exists() {
        if let Some(status) = owner.try_wait().expect("poll owner") {
            panic!("owner exited {status} before opening the catalog: {}", log(dirs, "owner"));
        }
        if Instant::now() > deadline {
            owner.kill().expect("kill owner");
            panic!("owner did not open the catalog within {OWNER_READY:?}");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    owner
}

/// Wait, bounded, for a child to exit; kill it and fail on timeout.
fn finish(mut child: Child, dirs: &Dirs, role: &str) -> ExitStatus {
    let deadline = Instant::now() + EXIT;
    loop {
        if let Some(status) = child.try_wait().expect("poll child") {
            return status;
        }
        if Instant::now() > deadline {
            child.kill().expect("kill child");
            let _ = child.wait();
            panic!("{role} still running after {EXIT:?}: {}", log(dirs, role));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn release(owner: Child, dirs: &Dirs) -> ExitStatus {
    std::fs::write(dirs.probe.join("release"), "").expect("release owner");
    finish(owner, dirs, "owner")
}

#[test]
fn a_second_process_is_refused_with_the_path_and_never_opens_the_catalog() {
    let dirs = dirs();
    let mut owner = start_owner(&dirs);
    assert!(mark(&dirs.probe, "open", owner.id()).exists(), "owner reached catalog open");

    let second =
        shell(&dirs, "second").env(STARTUP_PROBE_ENV, &dirs.probe).spawn().expect("spawn second");
    let pid = second.id();
    let status = finish(second, &dirs, "second");
    let stderr = log(&dirs, "second");
    assert_eq!(status.code(), Some(1), "second instance must exit 1: {stderr}");
    let shown = std::fs::read_to_string(mark(&dirs.probe, "refused", pid))
        .unwrap_or_else(|error| panic!("no refusal recorded ({error}): {stderr}"));
    assert!(shown.contains("PlateVault is already open"), "{shown}");
    assert!(shown.contains(&dirs.data.display().to_string()), "path kept verbatim: {shown}");
    assert!(!mark(&dirs.probe, "open", pid).exists(), "the refused process opened the catalog");

    assert!(owner.try_wait().expect("poll owner").is_none(), "owner stopped");
    assert!(release(owner, &dirs).success(), "owner exits cleanly");
}

/// With no display the refused process cannot show the box: it logs the
/// refusal and exits non-zero instead of waiting on a dialog that never opens.
#[cfg(target_os = "linux")]
#[test]
fn without_a_display_the_refused_process_logs_and_exits() {
    let dirs = dirs();
    let owner = start_owner(&dirs);

    let second = shell(&dirs, "second")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .spawn()
        .expect("spawn second");
    let status = finish(second, &dirs, "second");
    let stderr = log(&dirs, "second");
    assert_eq!(status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("no display for the refusal message"), "{stderr}");
    assert!(stderr.contains("PlateVault is already open"), "{stderr}");

    assert!(release(owner, &dirs).success(), "owner exits cleanly");
}

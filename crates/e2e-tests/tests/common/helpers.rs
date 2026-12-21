// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Private infrastructure helpers: process management, database/storage reset,
//! path resolution, and the diagnostic log buffer.

#![allow(dead_code)]

use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};

use super::boot::{check_status_path, BridgeRun, InstanceEnv};

// ---------------------------------------------------------------------------
// Private helpers
// ---------------------------------------------------------------------------

/// A launch attempt's driver process. On Windows it also owns the job
/// object the driver was put in while still suspended ([`spawn_logged`]),
/// so the job holds the driver and every process it starts, however their
/// parents exit. The job kills its members when its handle closes.
pub(super) struct Driver {
    pub(super) child: Child,
    #[cfg(windows)]
    job: job::Job,
}

/// Kill and reap the `tauri-webdriver` CLI child process and every process
/// it started, all within `limit`. Returns whether the whole tree is known
/// to be gone: the tree kill was proven and the driver reaped. The kill
/// command and the reap are polled, never waited on, so nothing here
/// outlives `limit`.
///
/// `std::process::Child` does NOT kill on drop — letting it fall out of scope
/// leaves the CLI alive and its port occupied (the CI TRY-2 leak).
///
/// The driver's app is the wrapper's child, so killing the driver's own
/// process alone would leave it running. On Unix the driver leads its own
/// process group ([`spawn_logged`]), and the whole group is killed: driver,
/// wrapper and app. On Windows the driver's job object is terminated.
///
/// Gone means positive proof, after the driver is reaped: on Unix
/// `kill(-pgid, 0)` failing with ESRCH, on Windows the job reporting no
/// active process. A failed or timed-out command, EPERM, a failed job query,
/// or any other answer is a cleanup failure.
pub(super) fn kill_driver_proc(driver: &mut Driver, limit: Duration) -> bool {
    let until = Instant::now() + limit;
    signal_tree(driver, until);
    let child = &mut driver.child;
    let _ = child.kill();
    let reaped = loop {
        match child.try_wait() {
            Ok(Some(_)) => break true,
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(10)),
            _ => break false,
        }
    };
    // The reaped driver's orphans are reaped by init (or leave the job)
    // shortly after: poll for the proof until the limit.
    reaped
        && loop {
            match driver_probe(driver, until) {
                Probe::Empty => break true,
                Probe::Alive if Instant::now() < until => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                _ => break false,
            }
        }
}

/// What a query of the driver's tree proved.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Probe {
    /// Positively empty.
    Empty,
    /// A process of it still exists (a zombie included).
    Alive,
    /// Nothing proven: the query failed, timed out or was refused.
    Unknown,
}

/// Run `cmd` to completion by `until`, capturing its stdout and stderr: its
/// success and output, or `None` when it could not run or did not finish in
/// time (it is then killed, not waited on).
fn run_capturing(mut cmd: Command, until: Instant) -> Option<(bool, String, String)> {
    use std::io::Read as _;
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().ok()?;
    let read = |pipe: Option<Box<dyn std::io::Read + Send>>| {
        std::thread::spawn(move || {
            let mut text = String::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_string(&mut text);
            }
            text
        })
    };
    let out = read(child.stdout.take().map(|p| Box::new(p) as _));
    let err = read(child.stderr.take().map(|p| Box::new(p) as _));
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                return None;
            }
        }
    };
    Some((status.success(), out.join().ok()?, err.join().ok()?))
}

/// Read `kill -0 -- -<pgid>`'s outcome (run under `LC_ALL=C`): success means
/// a member exists; only a failure that names ESRCH ("No such process")
/// proves the group empty.
pub(super) fn classify_group_signal(outcome: Option<(bool, String, String)>) -> Probe {
    match outcome {
        Some((true, _, _)) => Probe::Alive,
        Some((false, _, stderr)) if stderr.contains("No such process") => Probe::Empty,
        _ => Probe::Unknown,
    }
}

/// Run `cmd` to completion by `until`: its success, or `None` when it could
/// not run or did not finish in time (it is then killed, not waited on).
fn run_until(mut cmd: Command, until: Instant) -> Option<bool> {
    let mut child = cmd.stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok()?;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status.success()),
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                return None;
            }
        }
    }
}

/// `kill(1)` run under `LC_ALL=C`, so its error names the errno in English.
/// shortcut: `kill(1)` because the workspace forbids the `unsafe` a
/// `killpg` call needs; replace it if a safe process-group API appears.
#[cfg(unix)]
fn kill_command(sig: &str, group: &str) -> Command {
    let mut cmd = Command::new("kill");
    cmd.env("LC_ALL", "C").args([sig, "--", group]);
    cmd
}

/// Send SIGKILL to the driver's whole process group by `until`. Its outcome
/// proves nothing; [`tree_probe`] does.
#[cfg(unix)]
fn signal_tree(driver: &mut Driver, until: Instant) {
    let _ = run_until(kill_command("-KILL", &format!("-{}", driver.child.id())), until);
}

/// Whether the driver's process group is empty.
#[cfg(unix)]
fn driver_probe(driver: &Driver, until: Instant) -> Probe {
    tree_probe(driver.child.id(), until)
}

/// Whether process group `pgid` is empty, by `kill(-pgid, 0)`.
#[cfg(unix)]
pub(super) fn tree_probe(pgid: u32, until: Instant) -> Probe {
    classify_group_signal(run_capturing(kill_command("-0", &format!("-{pgid}")), until))
}

/// Terminate the driver's job: the driver and every process it started.
/// Its outcome proves nothing; [`driver_probe`] does.
#[cfg(windows)]
fn signal_tree(driver: &mut Driver, _until: Instant) {
    driver.job.terminate();
}

/// Whether the driver's job has no active process. A failed query proves
/// nothing.
#[cfg(windows)]
fn driver_probe(driver: &Driver, _until: Instant) -> Probe {
    match driver.job.active_processes() {
        Ok(0) => Probe::Empty,
        Ok(_) => Probe::Alive,
        Err(_) => Probe::Unknown,
    }
}

/// The Win32 job object a driver runs in.
#[cfg(windows)]
mod job {
    use std::io;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::process::Child;

    use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectBasicAccountingInformation,
        JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
        TerminateJobObject, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows_sys::Win32::System::Threading::{OpenThread, ResumeThread, THREAD_SUSPEND_RESUME};

    /// A kill-on-close job object. Closing its handle (on drop) kills every
    /// process still in it.
    pub(super) struct Job(OwnedHandle);

    /// The size of a Win32 struct, as the `u32` its API takes.
    #[allow(clippy::cast_possible_truncation)] // a few dozen bytes
    const fn size_u32<T>() -> u32 {
        size_of::<T>() as u32
    }

    fn check(ok: windows_sys::core::BOOL) -> io::Result<()> {
        if ok == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    impl Job {
        /// Put `child`, spawned with `CREATE_SUSPENDED`, in a new
        /// kill-on-close job, then resume it: nothing it starts can run
        /// outside the job.
        pub(super) fn holding(child: &Child) -> io::Result<Self> {
            // SAFETY: null attributes and name are allowed; the returned
            // handle is checked and then owned.
            let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if raw.is_null() {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: `raw` is a fresh, valid handle nothing else owns.
            let job = Self(unsafe { OwnedHandle::from_raw_handle(raw) });
            // SAFETY: an all-zero limit struct is valid.
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            // SAFETY: the pointer and size describe `limits`.
            check(unsafe {
                SetInformationJobObject(
                    job.handle(),
                    JobObjectExtendedLimitInformation,
                    std::ptr::from_ref(&limits).cast(),
                    size_u32::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>(),
                )
            })?;
            // SAFETY: both handles are valid for this call.
            check(unsafe { AssignProcessToJobObject(job.handle(), child.as_raw_handle()) })?;
            resume(child.id())?;
            Ok(job)
        }

        fn handle(&self) -> HANDLE {
            self.0.as_raw_handle()
        }

        /// Kill every process in the job.
        pub(super) fn terminate(&self) {
            // SAFETY: the handle is valid; failure is read by the probe.
            unsafe { TerminateJobObject(self.handle(), 1) };
        }

        /// How many processes in the job still run.
        pub(super) fn active_processes(&self) -> io::Result<u32> {
            // SAFETY: an all-zero accounting struct is valid.
            let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { std::mem::zeroed() };
            // SAFETY: the pointer and size describe `info`.
            check(unsafe {
                QueryInformationJobObject(
                    self.handle(),
                    JobObjectBasicAccountingInformation,
                    std::ptr::from_mut(&mut info).cast(),
                    size_u32::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>(),
                    std::ptr::null_mut(),
                )
            })?;
            Ok(info.ActiveProcesses)
        }
    }

    /// Resume the threads of suspended process `pid`: its one initial
    /// thread. std gives no handle to it, so it is found by snapshot.
    fn resume(pid: u32) -> io::Result<()> {
        // SAFETY: a thread snapshot takes no process id; checked below.
        let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
        if raw == INVALID_HANDLE_VALUE || raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `raw` is a fresh, valid handle nothing else owns.
        let snapshot = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut entry = THREADENTRY32 { dwSize: size_u32::<THREADENTRY32>(), ..Default::default() };
        let mut resumed = 0;
        // SAFETY: `entry` is a valid THREADENTRY32 with its size set.
        let mut more = unsafe { Thread32First(snapshot.as_raw_handle(), &raw mut entry) } != 0;
        while more {
            if entry.th32OwnerProcessID == pid {
                // SAFETY: the returned handle is checked and then owned.
                let thread = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID) };
                if thread.is_null() {
                    return Err(io::Error::last_os_error());
                }
                // SAFETY: `thread` is a fresh, valid handle nothing else owns.
                let thread = unsafe { OwnedHandle::from_raw_handle(thread) };
                // SAFETY: the handle has THREAD_SUSPEND_RESUME access.
                if unsafe { ResumeThread(thread.as_raw_handle()) } == u32::MAX {
                    return Err(io::Error::last_os_error());
                }
                resumed += 1;
            }
            // SAFETY: as for `Thread32First`.
            more = unsafe { Thread32Next(snapshot.as_raw_handle(), &raw mut entry) } != 0;
        }
        if resumed == 0 {
            return Err(io::Error::other(format!("no thread of process {pid} to resume")));
        }
        Ok(())
    }
}

/// The total time one cleanup request may take, connect to last byte, and,
/// separately, the total time the tree kill, reap and proof may take. Longer
/// on Windows, where a terminated WebView2 tree can take seconds to exit.
pub const CLEANUP_LIMIT: Duration =
    if cfg!(windows) { Duration::from_secs(10) } else { Duration::from_secs(2) };

/// End a launch attempt's driver: ask it to kill its app over the network
/// only when `verified` (this attempt spawned it, saw it serving on
/// `proxy_port` from its own process tree, and never lost a reply from it)
/// and it still runs, then kill its whole process tree. A driver that
/// exited, or one never seen serving, may have left its port to another
/// listener, which must never be sent a DELETE: another `tauri-webdriver`
/// kills its own app on any session DELETE. Returns whether the tree is
/// known to be gone ([`kill_driver_proc`]).
///
/// Call it only from the attempt's `Drop` (`app.rs`, `Attempt`).
pub(super) fn end_driver(driver: &mut Driver, proxy_port: u16, verified: bool) -> bool {
    if verified && matches!(driver.child.try_wait(), Ok(None)) {
        blocking_session_delete(proxy_port, CLEANUP_LIMIT);
    }
    kill_driver_proc(driver, CLEANUP_LIMIT)
}

/// Whether a listener on loopback `port` belongs to `child`'s tree: the
/// driver, a descendant of it, or a process of its process group (the
/// driver leads its own, [`spawn_logged`]). `Some(false)`: there is a
/// listener on `port` and none of it is the tree's. `None`: no listener, or
/// this OS gives no way to tell.
///
/// Linux only, from `/proc`: the listening sockets' inodes in
/// `/proc/net/tcp{,6}` against the file descriptors of the tree's
/// processes. A descendant orphaned by a dead parent, outside the group,
/// reads as foreign.
#[cfg(target_os = "linux")]
pub(super) fn group_owns_listener(child: &Child, port: u16) -> Option<bool> {
    let mut inodes = std::collections::HashSet::new();
    for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
        let Ok(text) = std::fs::read_to_string(table) else { continue };
        for line in text.lines().skip(1) {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let (Some(local), Some(state), Some(inode)) =
                (fields.get(1), fields.get(3), fields.get(9))
            else {
                continue;
            };
            let listening = *state == "0A";
            let on_port = local
                .rsplit_once(':')
                .and_then(|(_, p)| u16::from_str_radix(p, 16).ok())
                .is_some_and(|p| p == port);
            if listening && on_port && *inode != "0" {
                inodes.insert(format!("socket:[{inode}]"));
            }
        }
    }
    if inodes.is_empty() {
        return None;
    }
    let root = child.id();
    // `pid (comm) state ppid pgrp ...`; `comm` may hold spaces.
    let mut procs: Vec<(u32, u32, u32)> = Vec::new();
    for entry in std::fs::read_dir("/proc").ok()?.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse().ok()) else { continue };
        let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else { continue };
        let mut rest = stat.rsplit_once(')').map(|(_, r)| r.split_whitespace().skip(1));
        let mut next = || rest.as_mut()?.next()?.parse().ok();
        if let (Some(ppid), Some(pgrp)) = (next(), next()) {
            procs.push((pid, ppid, pgrp));
        }
    }
    let mut tree: std::collections::HashSet<u32> =
        procs.iter().filter(|p| p.0 == root || p.2 == root).map(|p| p.0).collect();
    loop {
        let before = tree.len();
        for p in &procs {
            if tree.contains(&p.1) {
                tree.insert(p.0);
            }
        }
        if tree.len() == before {
            break;
        }
    }
    for pid in tree {
        let Ok(fds) = std::fs::read_dir(format!("/proc/{pid}/fd")) else { continue };
        for fd in fds.flatten() {
            if std::fs::read_link(fd.path())
                .is_ok_and(|target| inodes.contains(&*target.to_string_lossy()))
            {
                return Some(true);
            }
        }
    }
    Some(false)
}

/// Elsewhere there is no check: a live driver on a freshly picked port is
/// taken as the owner (the accepted gap, documented on the PR).
#[cfg(not(target_os = "linux"))]
pub(super) fn group_owns_listener(_child: &Child, _port: u16) -> Option<bool> {
    None
}

/// Synchronously send `DELETE /session/e2e-cleanup` to the `tauri-webdriver`
/// CLI (on `proxy_port`) over a raw std TCP socket (best-effort, no async and
/// no extra HTTP-client dependency — this must be callable from `Drop`).
/// The whole exchange, connect to the last byte read, ends within `limit`.
/// Call it only through [`end_driver`].
///
/// The CLI kills the app process it launched after ANY `/session/{id}` DELETE
/// round trip (it does not validate the id).
fn blocking_session_delete(proxy_port: u16, limit: Duration) {
    let until = Instant::now() + limit;
    let left = || until.saturating_duration_since(Instant::now());
    let attempt = || -> std::io::Result<()> {
        use std::io::{Read, Write};
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], proxy_port));
        let mut stream = std::net::TcpStream::connect_timeout(&addr, left())?;
        stream.set_write_timeout(Some(left().max(Duration::from_millis(1))))?;
        stream.write_all(
            format!(
                "DELETE /session/e2e-cleanup HTTP/1.1\r\n\
                 Host: 127.0.0.1:{proxy_port}\r\n\
                 Content-Length: 0\r\n\
                 Connection: close\r\n\r\n"
            )
            .as_bytes(),
        )?;
        // Wait for the response (the CLI kills the app only AFTER the
        // forwarded round trip completes); the body content is irrelevant.
        // Each read gets only what is left of the limit.
        let mut buf = [0u8; 1024];
        loop {
            let remaining = left();
            if remaining.is_zero() {
                return Ok(());
            }
            stream.set_read_timeout(Some(remaining))?;
            if stream.read(&mut buf)? == 0 {
                return Ok(());
            }
        }
    };
    let _ = attempt();
}

/// Pre-flight check: verify the `tauri-webdriver` CLI is on `$PATH` and the
/// `desktop_shell` binary has been built, with a named, actionable error for
/// each (FR-015). Old per-OS driver checks (`WebKitWebDriver`/`msedgedriver`)
/// are obsolete since D10 standardized on `tauri-plugin-webdriver` for every
/// OS — there is no per-OS native driver binary left to check.
pub(super) fn preflight() -> Result<()> {
    check_tauri_webdriver_cli()?;
    check_app_binary()?;
    Ok(())
}

/// Verify `tauri-webdriver` is on `$PATH` by looking for the file, without
/// running it: a probe that runs the CLI could hang before any launch
/// deadline exists.
fn check_tauri_webdriver_cli() -> Result<()> {
    let name = format!("tauri-webdriver{}", std::env::consts::EXE_SUFFIX);
    let found = std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(&name).is_file()));
    if found {
        return Ok(());
    }
    Err(anyhow!(
        "the `tauri-webdriver` CLI is not on $PATH.\n\
         Install it with: cargo install tauri-webdriver --locked\n\
         (mirrors the \"Install tauri-webdriver CLI\" step in .github/workflows/e2e.yml)"
    ))
}

/// Verify the `desktop_shell` binary this harness will launch actually
/// exists, so a missing build fails with a named error here instead of a
/// confusing WebDriver session-creation failure.
fn check_app_binary() -> Result<()> {
    let path = app_binary_path()?;
    if path.is_file() {
        Ok(())
    } else {
        Err(anyhow!(
            "desktop_shell binary not found at {}.\n\
             Build it with: cargo build -p desktop_shell --features e2e\n\
             Or point at an existing build with: PV_E2E_APP_BIN=/path/to/binary",
            path.display()
        ))
    }
}

/// Resolve the path to the built `desktop_shell` binary.
///
/// Mirrors `.github/workflows/e2e.yml`'s "Build desktop_shell with e2e
/// feature" step (`cargo build -p desktop_shell --features e2e`), which
/// places the binary at `<workspace_root>/target/debug/desktop_shell[.exe]`.
/// Override with `PV_E2E_APP_BIN=/path/to/binary` (documented in
/// `quickstart.md`) to point at a different build (e.g. a release profile).
pub(super) fn app_binary_path() -> Result<PathBuf> {
    if let Ok(path) = std::env::var("PV_E2E_APP_BIN") {
        return Ok(PathBuf::from(path));
    }

    // CARGO_MANIFEST_DIR is `<workspace_root>/crates/e2e-tests` at compile time.
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let workspace_root = manifest_dir
        .parent()
        .and_then(std::path::Path::parent)
        .ok_or_else(|| anyhow!("failed to resolve workspace root from CARGO_MANIFEST_DIR"))?;

    let binary_name = if cfg!(windows) { "desktop_shell.exe" } else { "desktop_shell" };
    Ok(workspace_root.join("target").join("debug").join(binary_name))
}

/// Cap on buffered lines per stream in [`ProcLog`]. Every reader wants the
/// *tail* — the lines immediately preceding the failure — so a ring buffer of
/// this size stays cheap even when a chatty app runs for a whole journey.
///
/// Note this is no longer a [`LAUNCH_TIMEOUT`]-bounded window: since #1204,
/// [`E2eApp::wait_bridge_ready`] also reads it, arbitrarily far into a
/// journey. The tail is still the right window, but on a long, noisy journey
/// these 200 lines may be mostly unrelated chatter — raise it if a real
/// investigation ever gets truncated.
pub(super) const DIAGNOSTIC_LOG_LINES: usize = 200;

/// Bounded ring-buffer capture of the `tauri-webdriver` CLI child process's
/// stdout/stderr, drained continuously by background threads (see
/// [`drain_into`]) — diagnostics only, read on a launch failure in
/// [`E2eApp::launch_with`] and on a bridge-wait timeout in
/// [`E2eApp::wait_bridge_ready`] (#1204). Previously nothing surfaced whether
/// the app even started on a launch failure (undiagnosable macOS
/// `Connection refused` runs, issue #489); the CLI's own child
/// (`desktop_shell`) inherits stdio from the CLI by default, so piping the
/// CLI's streams transitively captures the app's own console output too, not
/// just the CLI's log.
///
/// This is the only diagnostic channel that does not run *through* the
/// webview session, which is what makes it the useful one when the session
/// itself is the fault.
pub(super) struct ProcLog {
    pub(super) stdout: Arc<Mutex<VecDeque<String>>>,
    pub(super) stderr: Arc<Mutex<VecDeque<String>>>,
}

impl ProcLog {
    pub(super) fn dump(&self) -> String {
        format!(
            "--- tauri-webdriver CLI stdout (last {DIAGNOSTIC_LOG_LINES} lines; \
             desktop_shell inherits this fd by default, so its own console output \
             normally appears here too) ---\n{}\n\
             --- tauri-webdriver CLI stderr ---\n{}",
            Self::render(&self.stdout),
            Self::render(&self.stderr),
        )
    }

    fn render(buf: &Arc<Mutex<VecDeque<String>>>) -> String {
        let lines = buf.lock().unwrap();
        if lines.is_empty() {
            "<empty>".to_owned()
        } else {
            lines.iter().cloned().collect::<Vec<_>>().join("\n")
        }
    }
}

/// Spawn a background thread draining `reader` line-by-line into `buf`
/// (bounded to [`DIAGNOSTIC_LOG_LINES`]). Draining is mandatory, not just for
/// diagnostics: an unread OS pipe fills and blocks the writing process once
/// its buffer is full, which would hang the CLI — and therefore the app it
/// launched — mid-journey, long after a successful launch moved past the
/// code that reads this buffer's contents.
pub(super) fn drain_into<R: std::io::Read + Send + 'static>(
    reader: R,
    buf: Arc<Mutex<VecDeque<String>>>,
) {
    std::thread::spawn(move || {
        for line in BufReader::new(reader).lines().map_while(Result::ok) {
            let mut buf = buf.lock().unwrap();
            if buf.len() >= DIAGNOSTIC_LOG_LINES {
                buf.pop_front();
            }
            buf.push_back(line);
        }
    });
}

/// Spawn the `tauri-webdriver` CLI proxy as a background child process,
/// bound to the supplied ports and to this instance's isolated DB/app-data
/// root ([`InstanceEnv`]).
///
/// Ports are passed explicitly rather than read from `env` because they are
/// re-picked on every [`E2eApp::launch_with`] call — `env` holds only the
/// stable per-process app-data root, not the ports.
///
/// Mirrors `.github/workflows/e2e.yml`: the CLI is installed once
/// (`cargo install tauri-webdriver --locked`) and this harness starts it per
/// session. `--port`/`--native-port` select this instance's ephemeral ports.
///
/// `tauri-webdriver`'s own `Command::new(&app_path)` (spawning
/// `desktop_shell`) does not `env_clear()`, so every env var set here —
/// `TAURI_WEBDRIVER_PORT` (read by `tauri_plugin_webdriver::init()`,
/// `apps/desktop/src-tauri/src/lib.rs`) matching `--native-port`,
/// `PV_DB_URL`, and the app-data/config dir overrides — propagates
/// transitively into the app process, isolating it without touching
/// `.github/workflows/e2e.yml`.
///
/// stdout/stderr are piped (not inherited) and drained into a [`ProcLog`] so
/// a launch failure can print what the CLI (and transitively, the app it
/// launched) actually did — see [`ProcLog`]'s docs.
pub(super) fn spawn_tauri_webdriver(
    env: &InstanceEnv,
    bridge: &BridgeRun,
    proxy_port: u16,
    native_port: u16,
) -> Result<(Driver, ProcLog)> {
    spawn_logged(webdriver_command(env, bridge, proxy_port, native_port))
}

/// [`spawn_tauri_webdriver`] with `launcher` in place of `tauri-webdriver`.
pub(super) fn spawn_launcher(
    launcher: &std::ffi::OsStr,
    env: &InstanceEnv,
    bridge: &BridgeRun,
    proxy_port: u16,
    native_port: u16,
) -> Result<(Driver, ProcLog)> {
    spawn_logged(launcher_command(launcher, env, bridge, proxy_port, native_port))
}

/// A launch whose app exited while `tauri-webdriver` kept running: the app
/// refused to start (a WebView2 profile already in use, a fatal start-up
/// error). The launcher returns it at once, with no port retry, because
/// fresh ports cannot change the app's own refusal.
#[derive(Debug)]
pub struct AppExited {
    /// The launch attempt that saw the exit.
    pub attempt: u32,
    /// The session error `tauri-webdriver` answered with.
    pub session_error: String,
    /// The launcher's and the app's captured output, the app's refusal included.
    pub log: String,
}

impl std::fmt::Display for AppExited {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "the app exited while tauri-webdriver kept running (attempt {}, not retried): {}\n{}",
            self.attempt, self.session_error, self.log
        )
    }
}

impl std::error::Error for AppExited {}

/// A launch whose app wrapper could not spawn (or wait on) the app: a setup
/// error, such as an app path that is not executable. No app ran, so this is
/// never [`AppExited`]; the launcher returns it at once, with no port retry.
#[derive(Debug)]
pub struct AppSpawnFailed {
    /// The launch attempt that saw it.
    pub attempt: u32,
    /// The wrapper's own account of the failure.
    pub error: String,
    /// The launcher's captured output.
    pub log: String,
}

impl std::fmt::Display for AppSpawnFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "test setup error: the app wrapper could not run the app (attempt {}, not \
             retried): {}\n{}",
            self.attempt, self.error, self.log
        )
    }
}

impl std::error::Error for AppSpawnFailed {}

/// The launcher stand-in binary (`src/bin/e2e_launcher_standin.rs`): from
/// nextest's runtime variable, which points at the binary where an extracted
/// archive put it, else Cargo's build-time path (`cargo test`, where the
/// build tree is still there).
pub fn standin_path() -> std::ffi::OsString {
    std::env::var_os("NEXTEST_BIN_EXE_e2e_launcher_standin")
        .filter(|path| !path.is_empty())
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_e2e_launcher_standin").into())
}

/// The app wrapper binary (`src/bin/e2e_app_wrapper.rs`), the program every
/// launch hands the driver as its app, found as [`standin_path`] finds the
/// stand-in. On Windows both variables name `e2e_app_wrapper.exe`, suffix
/// included, so the path is used as given.
pub fn wrapper_path() -> PathBuf {
    std::env::var_os("NEXTEST_BIN_EXE_e2e_app_wrapper")
        .filter(|path| !path.is_empty())
        .map_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_e2e_app_wrapper")), PathBuf::from)
}

/// The `tauri-webdriver` launcher for one spawn: this instance's isolated
/// environment plus this spawn's own bridge token and hand-off path.
pub(super) fn webdriver_command(
    env: &InstanceEnv,
    bridge: &BridgeRun,
    proxy_port: u16,
    native_port: u16,
) -> Command {
    launcher_command("tauri-webdriver".as_ref(), env, bridge, proxy_port, native_port)
}

/// [`webdriver_command`] with another program in place of `tauri-webdriver`
/// (a test stand-in), and everything else the same.
pub(super) fn launcher_command(
    program: &std::ffi::OsStr,
    env: &InstanceEnv,
    bridge: &BridgeRun,
    proxy_port: u16,
    native_port: u16,
) -> Command {
    let mut cmd = Command::new(program);
    cmd.arg("--port")
        .arg(proxy_port.to_string())
        .arg("--native-port")
        .arg(native_port.to_string())
        .env("TAURI_WEBDRIVER_PORT", native_port.to_string())
        .env("PV_DB_URL", format!("sqlite://{}?mode=rwc", env.db_path.display()))
        // `native_port` is unique per launch attempt (re-picked by
        // `pick_port_pair` in `launch_with`), so it doubles as a cheap
        // per-instance marker. Its mere presence tells
        // `apps/desktop/src-tauri/src/lib.rs` to skip the single-instance
        // plugin entirely (see that file's plugin registration): the plugin
        // enforces one identifier-derived identity with a per-instance
        // override only on Linux, so concurrently-launched `desktop_shell`
        // instances otherwise collide and the loser is silently
        // redirected/exited without opening a window (WebDriver then times
        // out). Real users/non-e2e builds never set this, so the guard
        // stays active for them.
        .env("PV_E2E_INSTANCE_ID", native_port.to_string())
        // OS-trash boundary double for headless CI. The Windows Shell trash
        // (`trash::delete` -> `IFileOperation`) needs an interactive
        // window-station/desktop and blocks indefinitely in the non-interactive
        // CI runner context — verified: a real interactive Windows desktop
        // trashes on every volume (incl. external + no-Recycle-Bin) in <300ms,
        // only the headless session hangs. A real Recycle-Bin move is
        // unperformable here, so the app does a deterministic filesystem
        // removal instead (see `fs_executor::ops::trash_op`), matching the
        // FakeSpawner/FakeResolver boundary pattern. A release binary ignores
        // this variable: the read is compiled only under `desktop_shell/e2e`
        // (which forwards to `fs_executor/e2e-trash-fake`), so the app under
        // test must be the e2e-feature build, and production always uses real
        // OS trash.
        .env("PV_E2E_OS_TRASH_FAKE", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in env.vars.iter().cloned().chain(bridge.vars()) {
        cmd.env(key, value);
    }
    cmd
}

/// Spawn [`webdriver_command`]'s launcher, draining its output into a
/// [`ProcLog`].
fn spawn_logged(mut cmd: Command) -> Result<(Driver, ProcLog)> {
    // Its own process group, so [`kill_driver_proc`] reaches its grandchildren.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    // Suspended until it is in its job, so nothing it starts escapes it.
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(
        &mut cmd,
        windows_sys::Win32::System::Threading::CREATE_SUSPENDED,
    );
    let mut child = cmd.spawn().map_err(|e| {
        anyhow!(
            "failed to spawn tauri-webdriver: {e} \
             (install with `cargo install tauri-webdriver --locked`)"
        )
    })?;
    #[cfg(windows)]
    let job = match job::Job::holding(&child) {
        Ok(job) => job,
        Err(e) => {
            // Still suspended: nothing it would start has run.
            let _ = child.kill();
            let _ = child.wait();
            return Err(anyhow!("failed to put tauri-webdriver in a job object: {e}"));
        }
    };

    let stdout_buf = Arc::new(Mutex::new(VecDeque::new()));
    let stderr_buf = Arc::new(Mutex::new(VecDeque::new()));
    if let Some(stdout) = child.stdout.take() {
        drain_into(stdout, stdout_buf.clone());
    }
    if let Some(stderr) = child.stderr.take() {
        drain_into(stderr, stderr_buf.clone());
    }

    let driver = Driver {
        child,
        #[cfg(windows)]
        job,
    };
    Ok((driver, ProcLog { stdout: stdout_buf, stderr: stderr_buf }))
}

/// Reset the application database so each test starts from a clean state.
///
/// FR-006: if `PV_DB_URL` is set and looks like `sqlite://PATH?...`, strip
/// the `sqlite://` prefix and everything from `?` onward, then remove that
/// file (errors are ignored so a missing file doesn't fail startup).
///
/// The app connects to exactly this instance's isolated `db_path`
/// ([`InstanceEnv`], passed through as `PV_DB_URL` by
/// [`spawn_tauri_webdriver`]), so no other process/journey can share or race
/// this file. Without removing it here, state would accumulate ACROSS
/// sequential launches within the SAME process (`relaunch()`, or a journey
/// that calls `launch()` more than once) — a journey that completes
/// first-run leaves `firstrun.complete` + its registered roots +
/// unacknowledged inbox items behind for the next launch, breaking both the
/// fresh-DB startup-redirect expectation and every "only item in the list"
/// selection. The `-wal`/`-shm` sidecars are removed too so SQLite can't
/// replay a stale WAL into the fresh DB.
pub(super) fn reset_database(db_path: &Path) -> Result<()> {
    let _ = std::fs::remove_file(db_path);
    for sidecar in ["-wal", "-shm"] {
        let mut os = db_path.as_os_str().to_owned();
        os.push(sidecar);
        let _ = std::fs::remove_file(PathBuf::from(os));
    }
    Ok(())
}

/// Best-effort wipe of the webview's persisted web storage (localStorage &
/// co.) so preferences set by one journey (`alm-preferences.setupCompleted`,
/// grouping dims, theme) can't leak into the next. Without this, a journey
/// that completes first-run leaves `setupCompleted: true` behind, and the
/// next launch's `SetupPage` immediately bounces `/setup` → `/inbox`
/// (`SetupPage.tsx`), breaking the fresh-DB startup-redirect expectation the
/// journeys share. Called before the app process is spawned, so nothing
/// holds these files open. Failures are ignored (first run has no storage).
///
/// `vars` is this instance's [`InstanceEnv::vars`] — the SAME env overrides
/// passed to the spawned app, so paths resolved here always match where the
/// app actually writes, never the real (unisolated) OS profile.
pub(super) fn reset_webview_storage(vars: &[(&'static str, String)]) {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if cfg!(target_os = "windows") {
        // Since #1204 this instance's WebView2 user-data folder is wherever
        // we told the loader to put it (`WEBVIEW2_USER_DATA_FOLDER`, set in
        // `InstanceEnv::new`), so the reset targets a path this harness
        // itself chose — nothing is derived, mirrored, or guessed.
        //
        // The previous target — `<isolated LOCALAPPDATA>/<identifier>/
        // EBWebView` — never existed. `LOCALAPPDATA` does not move a Known
        // Folder, so the app had been writing to the REAL profile all along:
        // every "reset" silently deleted nothing, and Windows journeys shared
        // one localStorage no matter how carefully each one reset.
        if let Some(dir) = lookup(vars, "WEBVIEW2_USER_DATA_FOLDER") {
            candidates.push(PathBuf::from(dir));
        }
    } else if cfg!(target_os = "macos") {
        // WKWebView website data (incl. localStorage) lives under
        // ~/Library/WebKit/<identifier>/WebsiteData.
        if let Some(home) = lookup(vars, "HOME") {
            candidates.push(
                PathBuf::from(home)
                    .join("Library/WebKit/dev.astro-plan.astro-library-manager/WebsiteData"),
            );
        }
    } else if let Some(dir) = app_data_dir(vars) {
        // WebKitGTK stores localStorage / IndexedDB inside the app data dir.
        candidates.push(dir.join("localstorage"));
        candidates.push(dir.join("storage"));
    }
    for path in candidates {
        let _ = std::fs::remove_dir_all(path);
    }
}

/// The directories that hold an instance's webview storage, in a fixed
/// order, so two instances' lists pair up: what a preserving restart copies
/// into its new profile.
pub(super) fn webview_storage_dirs(vars: &[(&'static str, String)]) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if cfg!(target_os = "windows") {
        dirs.extend(lookup(vars, "WEBVIEW2_USER_DATA_FOLDER").map(PathBuf::from));
    } else if cfg!(target_os = "macos") {
        dirs.extend(lookup(vars, "HOME").map(|home| PathBuf::from(home).join("Library/WebKit")));
    } else {
        // WebKitGTK keeps website data under `XDG_DATA_HOME`; the app data
        // dir's `localstorage`/`storage` are where `reset_webview_storage`
        // looks.
        dirs.extend(lookup(vars, "XDG_DATA_HOME").map(PathBuf::from));
        if let Some(dir) = app_data_dir(vars) {
            dirs.push(dir.join("localstorage"));
            dirs.push(dir.join("storage"));
        }
    }
    dirs
}

/// Copy `from`'s webview storage into `to`'s, for a restart that preserves
/// it on a brand-new profile. A directory `from` never created is skipped.
pub(super) fn copy_webview_storage(
    from: &[(&'static str, String)],
    to: &[(&'static str, String)],
) -> Result<()> {
    let (sources, targets) = (webview_storage_dirs(from), webview_storage_dirs(to));
    anyhow::ensure!(sources.len() == targets.len(), "webview storage layouts differ");
    for (source, target) in sources.iter().zip(&targets) {
        if source.exists() {
            copy_tree(source, target).with_context(|| {
                format!(
                    "failed to copy webview storage {} -> {}",
                    source.display(),
                    target.display()
                )
            })?;
        }
    }
    Ok(())
}

/// Copy `from`'s library data directory (`PV_LIBRARY_DATA_DIR`: catalog,
/// per-user settings store) into `to`'s, for a restart that keeps the user's
/// data. A directory `from` never created is skipped.
pub(super) fn copy_library_data(
    from: &[(&'static str, String)],
    to: &[(&'static str, String)],
) -> Result<()> {
    let dir = |vars: &[(&'static str, String)]| {
        vars.iter().find(|(k, _)| *k == "PV_LIBRARY_DATA_DIR").map(|(_, v)| PathBuf::from(v))
    };
    let (Some(source), Some(target)) = (dir(from), dir(to)) else {
        anyhow::bail!("no isolated PV_LIBRARY_DATA_DIR");
    };
    if source.exists() {
        copy_tree(&source, &target).with_context(|| {
            format!("failed to copy library data {} -> {}", source.display(), target.display())
        })?;
    }
    Ok(())
}

/// Copy `from`'s window-state file into `to`'s, when it has one.
pub(super) fn copy_window_state(
    from: &[(&'static str, String)],
    to: &[(&'static str, String)],
) -> Result<()> {
    let (Some(source), Some(target)) = (window_state_path(from), window_state_path(to)) else {
        anyhow::bail!("no isolated window-state path");
    };
    if source.exists() {
        if let Some(dir) = target.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::copy(&source, &target).with_context(|| {
            format!("failed to copy window state {} -> {}", source.display(), target.display())
        })?;
    }
    Ok(())
}

/// Copy the directory tree `from` to `to`, files and directories only.
fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// Reset `tauri-plugin-window-state`'s persisted geometry (spec 051 US4)
/// before each journey launch, for the same reason `reset_database()` and
/// `reset_webview_storage()` exist: sequential journeys in the same CI job
/// share one real OS user profile, so without this a later journey's app
/// process restores whatever size/position/maximized state an EARLIER
/// journey's process happened to exit in. Kept as a defensive hygiene reset
/// (a restored off-screen/minimized geometry is a real way to hang WebDriver
/// element queries), but it is NOT a fix for the Windows real-UI E2E failure
/// on `inbox_ui_mixed_folder_splits_into_single_type_items`: CI run
/// 28782673323 (main@9ee504d1, BEFORE this function existed) and run
/// 28786351305 (this branch, AFTER it landed) fail identically — same
/// "found 0" assertion, same ~152s duration, on both TRY 1 and TRY 2. The
/// real root cause of that failure is still open; see the diagnostic dump
/// added at the failure site in `inbox_ui_journeys.rs` (round 3,
/// fix-main-e2e-interplay) for the next data point.
///
/// Issue astro-plan-qmc: `app_config_dir()` uses `dirs →
/// SHGetKnownFolderPath` on Windows and ignores `APPDATA`, so the old
/// Windows branch was deleting under a path that never existed — a silent
/// no-op. The fix in `lib.rs` redirects the plugin's store to `PV_DATA_DIR`
/// via an absolute `with_filename()` path, so this function now reads that
/// same env var directly (identical on all platforms — no per-OS branching
/// needed any more).
///
/// Logs a warning when the file can't be found at its expected location AND
/// the current app process is not a first-run (i.e. the file has had a
/// chance to be written): a missing file on the very first launch is normal,
/// but a mismatch between where the app writes and where this function deletes
/// is the bug this function is here to catch.
///
/// `vars` — see [`reset_webview_storage`]'s doc on why this takes the
/// instance's env overrides instead of reading the real OS env.
pub(super) fn reset_window_state(vars: &[(&'static str, String)]) {
    let Some(path) = window_state_path(vars) else {
        eprintln!(
            "[e2e harness] reset_window_state: neither PV_DATA_DIR nor \
             an app_config_dir override is set — window-state file not reset"
        );
        return;
    };

    match std::fs::remove_file(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // Normal on the very first launch of a fresh instance (no prior
            // session to have written it). Log at debug level only.
            eprintln!(
                "[e2e harness] reset_window_state: file not found at {} \
                 (expected on first launch)",
                path.display()
            );
        }
        Err(e) => {
            eprintln!(
                "[e2e harness] reset_window_state: failed to remove {} — {e} \
                 (window-state may bleed between sequential journeys)",
                path.display()
            );
        }
    }
}

/// Isolated `tauri-plugin-window-state` file used by the app and E2E harness.
pub(super) fn window_state_path(vars: &[(&'static str, String)]) -> Option<PathBuf> {
    app_data_dir(vars).or_else(|| app_config_dir(vars)).map(|dir| dir.join(".window-state.json"))
}

/// Look up `key` in an [`InstanceEnv::vars`]-shaped override list.
/// Whether the app can open a window here. Linux needs `DISPLAY` or
/// `WAYLAND_DISPLAY` (CI's E2E job runs under Xvfb); other OSes always have a
/// desktop. Without one this says so and returns `false`, unless
/// `PV_REQUIRE_DISPLAY` is set, which turns the skip into a failure.
pub fn has_display() -> bool {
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

pub(super) fn lookup<'a>(vars: &'a [(&'static str, String)], key: &str) -> Option<&'a str> {
    vars.iter().find(|(k, _)| *k == key).map(|(_, v)| v.as_str())
}

/// Resolve the per-OS Tauri `app_config_dir` for the app identifier
/// `dev.astro-plan.astro-library-manager` (`tauri.conf.json`) under this
/// instance's isolated env overrides (`vars`, [`InstanceEnv::vars`]) instead
/// of the real OS env. Mirrors `tauri::path::PathResolver::app_config_dir`
/// (`dirs::config_dir()/<identifier>`) without needing a Tauri runtime in the
/// test harness:
/// - Linux:   `$XDG_CONFIG_HOME`
/// - macOS:   `~/Library/Application Support` (same as `app_data_dir`)
/// - Windows: `%APPDATA%` (roaming, same as `app_data_dir`)
pub(super) fn app_config_dir(vars: &[(&'static str, String)]) -> Option<PathBuf> {
    const APP_IDENTIFIER: &str = "dev.astro-plan.astro-library-manager";
    let base = if cfg!(target_os = "windows") {
        lookup(vars, "APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        lookup(vars, "HOME").map(|h| PathBuf::from(h).join("Library/Application Support"))
    } else {
        lookup(vars, "XDG_CONFIG_HOME").map(PathBuf::from)
    };
    base.map(|b| b.join(APP_IDENTIFIER))
}

/// This instance's app-data root — the directory the app actually writes its
/// SQLite default, `simbad-cache.redb`, and logs into.
///
/// Since #1204 this is simply `PV_DATA_DIR`, which the app honours directly
/// (`desktop_shell::data_dir::resolve`), on every platform. It deliberately
/// does NOT mirror `tauri::path::PathResolver::app_data_dir`'s per-OS
/// `dirs::data_dir()/<identifier>` derivation any more: that derivation is
/// what the harness used to reimplement, and on Windows the reimplementation
/// and the app disagreed silently — the harness resetting files under the
/// isolated root while the app read and wrote the real one.
pub(super) fn app_data_dir(vars: &[(&'static str, String)]) -> Option<PathBuf> {
    lookup(vars, "PV_DATA_DIR").map(PathBuf::from)
}

/// The file the app's final `RunEvent::Exit` hook writes into its data root
/// on an orderly exit (`apps/desktop/src-tauri/src/clean_shutdown.rs`'s
/// `MARKER_FILE`, consumed again at the next boot).
pub(super) fn clean_shutdown_marker(vars: &[(&'static str, String)]) -> Option<PathBuf> {
    app_data_dir(vars).map(|dir| dir.join(".clean-shutdown"))
}

/// Whether anything accepts a TCP connection on loopback `port` right now.
///
/// Blocks for at most 250 ms: a live loopback listener accepts at once, while
/// Windows retries a refused loopback connect for about two seconds before
/// failing, so "not accepted within 250 ms" is read as "nothing listening".
pub(super) fn port_accepts(port: u16) -> bool {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(250)).is_ok()
}

/// Every Chromium `localStorage` store under a WebView2 user-data folder:
/// the `Local Storage/leveldb` directory of each profile. The profile's other
/// LevelDB stores (IndexedDB, Service Worker, …) hold no `localStorage`.
pub(super) fn local_storage_dirs(root: &Path) -> Vec<PathBuf> {
    let mut stores = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for path in entries.flatten().map(|entry| entry.path()).filter(|path| path.is_dir()) {
            if path.file_name().is_some_and(|name| name == "leveldb")
                && dir.file_name().is_some_and(|name| name == "Local Storage")
            {
                stores.push(path);
            } else {
                pending.push(path);
            }
        }
    }
    stores
}

/// Outcome of [`local_storage_on_disk_contains`].
pub(super) struct OnDiskSearch {
    pub(super) found: bool,
    /// Store directories or data files that could not be read, so a locked
    /// or vanished file is reported as unreadable rather than taken for a
    /// value that never reached disk.
    pub(super) read_errors: Vec<String>,
}

/// Whether any of `stores` holds `fragment` inside a stored value.
///
/// Chromium stores a `localStorage` value as a one-byte format tag followed
/// by Latin-1 or UTF-16LE text, so both encodings are searched. Every write
/// lands first in a store's write-ahead log (`*.log`), searched with its
/// block framing removed ([`leveldb_log_records`]); a fresh profile keeps its
/// writes there until a later open compacts them into tables. Tables
/// (`*.ldb`) are searched raw, which only finds values in uncompressed blocks.
pub(super) fn local_storage_on_disk_contains(stores: &[PathBuf], fragment: &str) -> OnDiskSearch {
    let latin1: Option<Vec<u8>> = fragment.chars().map(|c| u8::try_from(c).ok()).collect();
    let utf16: Vec<u8> = fragment.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let needles: Vec<&[u8]> = latin1.iter().map(Vec::as_slice).chain([utf16.as_slice()]).collect();
    let mut read_errors = Vec::new();
    for store in stores {
        let entries = match std::fs::read_dir(store) {
            Ok(entries) => entries,
            Err(e) => {
                read_errors.push(format!("{}: {e}", store.display()));
                continue;
            }
        };
        for path in entries.flatten().map(|entry| entry.path()) {
            let is_log = match path.extension().and_then(|ext| ext.to_str()) {
                Some("log") => true,
                Some("ldb") => false,
                _ => continue,
            };
            let bytes = match std::fs::read(&path) {
                Ok(bytes) => bytes,
                Err(e) => {
                    read_errors.push(format!("{}: {e}", path.display()));
                    continue;
                }
            };
            let data = if is_log { leveldb_log_records(&bytes) } else { bytes };
            if needles.iter().any(|needle| contains(&data, needle)) {
                return OnDiskSearch { found: true, read_errors };
            }
        }
    }
    OnDiskSearch { found: false, read_errors }
}

/// The record payloads of a LevelDB write-ahead log with its block framing
/// removed (LevelDB's `doc/log_format.md`). The log is a run of 32 KiB
/// blocks, each holding records `checksum: u32, length: u16 LE, type: u8`
/// plus `length` bytes, and a write that crosses a block boundary is split
/// into fragments — a raw search could miss a value straddling one.
fn leveldb_log_records(log: &[u8]) -> Vec<u8> {
    const BLOCK: usize = 32 * 1024;
    const HEADER: usize = 7;
    let mut payload = Vec::with_capacity(log.len());
    for block in log.chunks(BLOCK) {
        let mut rest = block;
        // A block tail shorter than a header is zero padding.
        while rest.len() >= HEADER {
            let len = usize::from(u16::from_le_bytes([rest[4], rest[5]]));
            // Type 0 marks space never written (preallocated or padding).
            if rest[6] == 0 {
                break;
            }
            // A record running past its block is a torn tail write.
            let Some(data) = rest.get(HEADER..HEADER + len) else { break };
            payload.extend_from_slice(data);
            rest = &rest[HEADER + len..];
        }
    }
    payload
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|window| window == needle)
}

/// The files in each of `stores`, with sizes, for a failure message.
pub(super) fn describe_stores(stores: &[PathBuf]) -> String {
    if stores.is_empty() {
        return "no `Local Storage/leveldb` directory yet".to_owned();
    }
    stores
        .iter()
        .map(|store| {
            let files: Vec<String> = std::fs::read_dir(store)
                .map(|entries| {
                    entries
                        .flatten()
                        .map(|entry| {
                            let size = entry.metadata().map_or(0, |m| m.len());
                            format!("{} ({size} B)", entry.file_name().to_string_lossy())
                        })
                        .collect()
                })
                .unwrap_or_default();
            format!("{}: [{}]", store.display(), files.join(", "))
        })
        .collect::<Vec<_>>()
        .join("; ")
}

#[cfg(test)]
mod window_state_tests {
    use super::{reset_window_state, window_state_path};

    #[test]
    fn reset_removes_only_the_instance_window_state_file() {
        let root = tempfile::tempdir().expect("failed to create temporary instance root");
        let data_dir = root.path().join("appdata");
        std::fs::create_dir_all(&data_dir).expect("failed to create app-data dir");
        let vars = vec![("PV_DATA_DIR", data_dir.display().to_string())];
        let path = window_state_path(&vars).expect("isolated window-state path missing");
        std::fs::write(&path, b"seed").expect("failed to seed window state");

        reset_window_state(&vars);

        assert!(!path.exists(), "reset must delete the instance state file");
        assert!(data_dir.is_dir(), "reset must not delete the instance directory");
    }
}

#[cfg(test)]
mod launcher_tests {
    use std::io::{BufRead as _, BufReader, Write as _};
    use std::path::Path;
    use std::process::Stdio;

    use super::{
        check_status_path, launcher_command, standin_path, webdriver_command, BridgeRun,
        InstanceEnv,
    };

    /// A status path the wrapper cannot write fails the launch setup, before
    /// any driver starts; a writable one is left empty for the wrapper.
    #[test]
    fn an_unwritable_status_path_is_a_setup_error() {
        let dir = tempfile::tempdir().unwrap();
        let ok = dir.path().join("app-status");
        check_status_path(&ok).unwrap();
        assert!(!ok.exists(), "the check left a status behind");
        let file = dir.path().join("a-file");
        std::fs::write(&file, "").unwrap();
        let err = check_status_path(&file.join("app-status")).unwrap_err();
        assert!(format!("{err:#}").contains("test setup error"), "{err:#}");
        std::fs::write(&ok, "exit 0").unwrap();
        assert!(check_status_path(&ok).is_err(), "a stale status passed");
    }

    fn env_of(cmd: &std::process::Command, key: &str) -> Option<String> {
        cmd.get_envs()
            .find(|(name, _)| *name == key)
            .and_then(|(_, value)| value)
            .map(|value| value.to_string_lossy().into_owned())
    }

    /// The journey launcher hands every spawn its instance's isolated
    /// environment and that spawn's own bridge token and hand-off path; a
    /// retry gets a new token and a new path.
    #[test]
    fn the_launcher_passes_each_spawn_its_own_bridge_identity() {
        let env = InstanceEnv::isolated().unwrap();
        let data = env._root.path().join("appdata").display().to_string();
        let first = BridgeRun::new(&env, Path::new("app")).unwrap();
        let retry = BridgeRun::new(&env, Path::new("app")).unwrap();
        assert_ne!(first.token, retry.token, "a retry gets a new token");
        assert_ne!(first.handoff, retry.handoff, "a retry gets a new hand-off path");
        for bridge in [&first, &retry] {
            let cmd = webdriver_command(&env, bridge, 4444, 4445);
            assert_eq!(env_of(&cmd, "PV_MCP_BRIDGE_TOKEN"), Some(bridge.token.clone()));
            assert_eq!(
                env_of(&cmd, "PV_MCP_BRIDGE_HANDOFF"),
                Some(bridge.handoff.display().to_string())
            );
            assert_eq!(env_of(&cmd, "PV_DATA_DIR"), Some(data.clone()));
        }
    }

    /// One spawned stand-in: its stdin and the lines it prints.
    struct Spawned {
        child: std::process::Child,
        lines: std::io::Lines<BufReader<std::process::ChildStdout>>,
    }

    impl Spawned {
        fn line(&mut self) -> String {
            self.lines.next().expect("stand-in output").expect("utf-8 line")
        }

        fn report(mut self) -> std::collections::HashMap<String, String> {
            writeln!(self.child.stdin.as_mut().expect("stdin")).expect("resume the stand-in");
            let report = self
                .lines
                .by_ref()
                .map_while(Result::ok)
                .filter_map(|line| line.split_once('=').map(|(k, v)| (k.into(), v.into())))
                .collect();
            assert!(self.child.wait().expect("wait").success(), "stand-in failed");
            report
        }
    }

    /// Two journeys, each in its own process with its own instance, are
    /// spawned through the production launcher. A stand-in for the app (the
    /// real one needs `tauri-webdriver` and a display) writes a different
    /// value under the same storage key in the browser profile the launcher's
    /// environment gives it, and both read back once both have written. Each
    /// reads its own value from its own profile: storage is not shared.
    #[test]
    fn two_journeys_spawned_by_the_launcher_keep_their_storage_apart() {
        let standin = standin_path();
        let standin = standin.as_os_str();
        let envs = [InstanceEnv::isolated().unwrap(), InstanceEnv::isolated().unwrap()];
        let bridges: Vec<BridgeRun> =
            envs.iter().map(|env| BridgeRun::new(env, Path::new("app")).unwrap()).collect();
        // Distinct ports per journey, as the launcher gets them in a real run.
        let ports: [(u16, u16); 2] = [(4444, 4445), (4446, 4447)];
        let mut spawned: Vec<Spawned> = envs
            .iter()
            .zip(&bridges)
            .zip(ports)
            .zip(["first", "second"])
            .map(|(((env, bridge), (proxy, native)), value)| {
                let mut cmd = launcher_command(standin, env, bridge, proxy, native);
                cmd.env("PV_STANDIN_STORAGE", format!("alm-preferences={value}"))
                    .stdin(Stdio::piped())
                    .stderr(Stdio::inherit());
                let mut child = cmd.spawn().expect("spawn the stand-in");
                let lines = BufReader::new(child.stdout.take().expect("stdout")).lines();
                Spawned { child, lines }
            })
            .collect();
        for one in &mut spawned {
            assert_eq!(one.line(), "written");
        }
        let reports: Vec<_> = spawned.into_iter().map(Spawned::report).collect();
        for (((report, value), (env, bridge)), (proxy, native)) in
            reports.iter().zip(["first", "second"]).zip(envs.iter().zip(&bridges)).zip(ports)
        {
            assert_eq!(report["read"], value, "a journey read another's storage: {report:?}");
            assert!(
                std::path::Path::new(&report["profile"]).starts_with(env._root.path()),
                "the profile is outside its instance root: {report:?}"
            );
            assert_eq!(report["token"], bridge.token);
            assert_eq!(report["handoff"], bridge.handoff.display().to_string());
            assert_eq!(report["args"], format!("--port {proxy} --native-port {native}"));
            assert!(!report["cwd"].is_empty());
        }
        assert_ne!(reports[0]["profile"], reports[1]["profile"], "one profile per journey");
    }
}

#[cfg(test)]
mod tree_proof_tests {
    use std::time::{Duration, Instant};

    use super::{classify_group_signal, Probe};

    fn failed(stderr: &str) -> Option<(bool, String, String)> {
        Some((false, String::new(), stderr.to_owned()))
    }

    /// Only a kill that fails with ESRCH proves a group empty: a failure for
    /// any other reason, or no answer, proves nothing.
    #[test]
    fn only_esrch_proves_a_group_empty() {
        assert_eq!(classify_group_signal(failed("kill: (-42) - No such process")), Probe::Empty);
        assert_eq!(
            classify_group_signal(failed("kill: (-42) - Operation not permitted")),
            Probe::Unknown
        );
        assert_eq!(classify_group_signal(failed("")), Probe::Unknown);
        assert_eq!(classify_group_signal(None), Probe::Unknown);
        assert_eq!(classify_group_signal(Some((true, String::new(), String::new()))), Probe::Alive);
    }

    /// Driver -> middle -> leaf, and the middle exits first: the job still
    /// holds the leaf, so the tree is not empty until the job is killed.
    #[cfg(windows)]
    #[test]
    fn a_job_holds_a_leaf_whose_parent_exited() {
        use std::os::windows::process::CommandExt as _;
        use std::process::{Command, Stdio};

        use super::{driver_probe, kill_driver_proc, spawn_logged};
        let until = || Instant::now() + Duration::from_secs(2);
        let mut cmd = Command::new("cmd");
        cmd.raw_arg("/c cmd /c start \"\" /b ping -n 60 127.0.0.1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let (mut driver, _log) = spawn_logged(cmd).expect("spawn the driver");
        driver.child.wait().expect("reap the driver");
        assert_eq!(driver_probe(&driver, until()), Probe::Alive);
        assert!(kill_driver_proc(&mut driver, Duration::from_secs(10)));
        assert_eq!(driver_probe(&driver, until()), Probe::Empty);
    }

    /// The real probe proves a reaped child's group empty.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_reaped_group_is_proven_empty() {
        use super::tree_probe;
        let until = || Instant::now() + Duration::from_secs(2);
        let mut child = {
            let mut cmd = std::process::Command::new("true");
            std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
            cmd.spawn().expect("spawn true")
        };
        let pgid = child.id();
        child.wait().expect("reap true");
        assert_eq!(tree_probe(pgid, until()), Probe::Empty);
    }
}

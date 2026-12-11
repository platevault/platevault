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
//! carrying `tauri:options.application` spawns that program (the harness's app
//! wrapper, which launches `PV_E2E_APP`) with `PV_STANDIN_APP=refuse`, never
//! reaps it, and every request is answered
//! `session not created`, as the driver does when its app's plugin never
//! comes up. The app runs for a second, prints WebView2's profile-in-use
//! refusal and exits 1. Only the app prints the refusal; the driver's
//! answers are generic, so a refusal in the log proves the app ran.
//!
//! The modes below key on the real app's file name, `PV_E2E_APP` (the
//! application the driver is given is always the wrapper). The app writes
//! nothing: only the wrapper reports its exit.
//!
//! When the app's file name contains [`SPLASH`], the app instead
//! opens its splash first: the driver answers `/status`, creates session
//! `splash-session` and accepts its timeouts, and on
//! `/session/splash-session/window/handles` the app prints the same refusal
//! and exits 1 (building `main` failed) while the driver stays up and answers
//! that request, and every later one, with an error.
//!
//! When it contains [`HOLD`], the splash app refuses during
//! `POST /session/splash-session/timeouts` and the driver holds that reply
//! open until it is killed.
//!
//! When it contains [`REAP`], the app is gone before any process check can
//! see it: the refusing app refuses at once and the driver reaps every app
//! it ends, so no zombie stays behind (a splash or hold app with it keeps its
//! session, then is reaped when it refuses).
//!
//! When the stand-in's own file name contains [`SLOW_DRIVER`], the driver
//! waits three seconds before it binds its port, as a slow `tauri-webdriver`
//! start does. With [`SIDECAR`] the driver keeps a live child of its own for
//! its whole life, so a process check of the driver's children never finds
//! them all gone. With [`HANG_DRIVER`] it launches a splash app that stays
//! up and never answers the session request.
//!
//! When the app's file name contains [`STALL`], the splash app stays up and
//! the driver holds the window-list reply open: a live app with an open
//! session.
//!
//! With [`LOST_BEFORE`] the driver drops every session request without a
//! reply, and launches the app 200 ms after it dropped one naming the app;
//! with [`LOST_AFTER`] it drops the request only once the app it launched is
//! up. An app whose file name contains [`COUNTED`] appends its instance id
//! to `launches.log` beside itself when it starts, so a test counts real
//! launches.
//!
//! With [`UNKNOWN_500`] the driver answers every session request naming the
//! app with HTTP 500 `unknown error`, the reply thirtyfour resends a session
//! request on, after launching the app it names and appending this attempt's
//! instance id to `spawns.log` beside it.
//!
//! With [`SQUATTER`] the driver never binds its port and stays up, after
//! starting a listener outside its tree (its own process group, reparented
//! away from the driver) that binds the port at once, records each request line to `foreign-requests.log` and never
//! replies: a port served by a process outside the driver's tree.
//!
//! With [`DROP_TIMEOUTS`] (or [`DROP_WINDOWS`]) the driver opens a splash
//! session and closes the connection of `POST .../timeouts` (of
//! `GET .../window/handles`) without a reply. Every request line the driver
//! reads is appended to `driver-requests.log` beside it in these modes.
//!
//! An app whose file name contains [`COUNTED`] logs `<instance id> <pid>`,
//! and appends `<PV_DATA_DIR> <seen>` to `profiles.log` beside itself, where
//! `seen` says whether an earlier app's marker was already in that data
//! directory, then leaves its own marker there.
//!
//! With [`MAIN`] in the app's file name the splash app stays up and the
//! driver lists a `main` window: the session opens. With [`ZOMBIE`] the app
//! also leaves a process in the driver's group whose parent is outside it
//! and never reaps it, so the group stays non-empty after a kill.
//!
//! With [`FOREIGN`] the driver exits at once, as one that could not bind its
//! port does, after starting a "foreign" listener of its own process group
//! that binds the port 300 ms later, records each request line it reads to
//! `foreign-requests.log` beside the stand-in, and never replies.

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

/// The application file-name marker that selects the splash-first refusal.
const SPLASH: &str = "pv-standin-splash";

/// The application file-name marker that selects the held timeouts reply.
const HOLD: &str = "pv-standin-hold";

/// The stand-in's own file-name marker that delays the driver's bind.
const SLOW_DRIVER: &str = "pv-standin-slowdriver";

/// The application file-name marker for an app that is gone before any
/// process check can see it: a refusing app refuses at once, and the driver
/// reaps every app it ends, so no exited child stays in the process table
/// (as Windows lists only running processes).
const REAP: &str = "pv-reaped";

/// The stand-in's own file-name marker for a driver with a live child of its
/// own besides the app.
const SIDECAR: &str = "pv-standin-sidecar";

/// The stand-in's own file-name marker for a driver that never answers the
/// session request.
const HANG_DRIVER: &str = "pv-standin-hangdriver";

/// The application file-name marker for a live splash app whose window-list
/// reply the driver holds.
const STALL: &str = "pv-standin-stall";

/// The stand-in's own file-name marker for a driver that drops session
/// requests, launching the app just after it dropped one.
const LOST_BEFORE: &str = "pv-standin-lostbefore";

/// The stand-in's own file-name marker for a driver that drops session
/// requests once the app it launched is up.
const LOST_AFTER: &str = "pv-standin-lostafter";

/// The application file-name marker for an app that logs each launch.
const COUNTED: &str = "pv-counted";

/// The application file-name marker for a live app whose `main` window the
/// driver lists.
const MAIN: &str = "pv-standin-main";

/// The application file-name marker for an app that leaves an unreaped
/// process in the driver's process group.
const ZOMBIE: &str = "pv-zombie";

/// The marker a [`COUNTED`] app leaves in its data directory.
const PROFILE_MARKER: &str = "pv-standin-marker";

/// The stand-in's own file-name marker for a driver that leaves its port to
/// a foreign listener.
const FOREIGN: &str = "pv-standin-foreign";

/// The stand-in's own file-name marker for a driver that answers the session
/// request naming the app with HTTP 500 `unknown error`.
const UNKNOWN_500: &str = "pv-standin-unknown500";

/// The stand-in's own file-name marker for a driver whose port a process of
/// another tree serves.
const SQUATTER: &str = "pv-standin-squatter";

/// The stand-in's own file-name marker for a driver that drops the timeouts
/// request.
const DROP_TIMEOUTS: &str = "pv-standin-droptimeouts";

/// The stand-in's own file-name marker for a driver that drops the window
/// list request.
const DROP_WINDOWS: &str = "pv-standin-dropwindows";

/// This program's own file name, and the directory it sits in.
fn own_location() -> (String, PathBuf) {
    let exe = std::env::current_exe().unwrap_or_default();
    let name = exe.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    (name, exe.parent().map(PathBuf::from).unwrap_or_default())
}

/// Append `line` to `file` beside this program.
fn log_beside(file: &str, line: &str) {
    use std::io::Write as _;
    let path = own_location().1.join(file);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{line}");
    }
}

/// The [`FOREIGN`] listener: see the module docs.
fn serve_foreign(port: &str) -> Result<(), String> {
    use std::io::Read as _;
    if std::env::var_os("PV_STANDIN_FOREIGN_DETACH").is_some() {
        // Start the listener and exit: it is reparented, outside the tree.
        let exe = std::env::current_exe().map_err(|e| format!("current exe: {e}"))?;
        std::process::Command::new(exe)
            .env_remove("PV_STANDIN_FOREIGN_DETACH")
            .spawn()
            .map_err(|e| format!("spawn the detached listener: {e}"))?;
        return Ok(());
    }
    if std::env::var_os("PV_STANDIN_FOREIGN_NOW").is_none() {
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
    let listener = std::net::TcpListener::bind(format!("127.0.0.1:{port}"))
        .map_err(|e| format!("bind {port}: {e}"))?;
    log_beside("foreign-requests.log", &format!("listening {port}"));
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(10));
        std::process::exit(0);
    });
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(1)));
        let mut buf = [0u8; 1024];
        let n = stream.read(&mut buf).unwrap_or(0);
        let text = String::from_utf8_lossy(&buf[..n]);
        if let Some(line) = text.lines().next().filter(|l| !l.is_empty()) {
            log_beside("foreign-requests.log", line);
        }
    }
    Ok(())
}

/// [`ZOMBIE`]: hold a child placed in process group `pgid` (the driver's)
/// without ever reaping it, from outside that group, for 15 s.
#[cfg(unix)]
fn hold_zombie(pgid: &str) -> Result<(), String> {
    let pgid: i32 = pgid.parse().map_err(|e| format!("pgid {pgid}: {e}"))?;
    let exe = std::env::current_exe().map_err(|e| format!("current exe: {e}"))?;
    let mut child = std::process::Command::new(exe);
    child.env_remove("PV_STANDIN_ZOMBIE_PGID").env("PV_STANDIN_ZOMBIE_CHILD", "1");
    std::os::unix::process::CommandExt::process_group(&mut child, pgid);
    let held = child.spawn().map_err(|e| format!("spawn the group child: {e}"))?;
    std::thread::sleep(std::time::Duration::from_secs(15));
    drop(held);
    Ok(())
}

/// This process's group id (Linux: `/proc/self/stat`).
fn own_pgid() -> Option<String> {
    let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
    let (_, rest) = stat.rsplit_once(')')?;
    rest.split_whitespace().nth(2).map(str::to_owned)
}

fn main() -> Result<(), String> {
    #[cfg(unix)]
    if let Ok(pgid) = std::env::var("PV_STANDIN_ZOMBIE_PGID") {
        return hold_zombie(&pgid);
    }
    if std::env::var_os("PV_STANDIN_ZOMBIE_CHILD").is_some() {
        std::thread::sleep(std::time::Duration::from_secs(60));
        return Ok(());
    }
    if let Ok(port) = std::env::var("PV_STANDIN_FOREIGN") {
        return serve_foreign(&port);
    }
    if std::env::var_os("PV_STANDIN_SIDECAR").is_some() {
        // Live until the driver that holds its stdin ends.
        let _ = std::io::stdin().lock().read_line(&mut String::new());
        return Ok(());
    }
    if let Some(mode) = std::env::var_os("PV_STANDIN_APP") {
        if own_location().0.contains(COUNTED) {
            let id = std::env::var("PV_E2E_INSTANCE_ID").unwrap_or_default();
            log_beside("launches.log", &format!("{id} {}", std::process::id()));
            if let Some(dir) = std::env::var_os("PV_DATA_DIR").map(PathBuf::from) {
                let marker = dir.join(PROFILE_MARKER);
                log_beside("profiles.log", &format!("{} {}", dir.display(), marker.exists()));
                let _ = std::fs::write(marker, "an earlier app ran here");
            }
            println!("started");
        }
        if own_location().0.contains(ZOMBIE) {
            let exe = std::env::current_exe().map_err(|e| format!("current exe: {e}"))?;
            let mut holder = std::process::Command::new(exe);
            holder.env("PV_STANDIN_ZOMBIE_PGID", own_pgid().ok_or("no process group id")?);
            // The holder leads a group of its own: outside the driver's.
            #[cfg(unix)]
            std::os::unix::process::CommandExt::process_group(&mut holder, 0);
            holder.spawn().map_err(|e| format!("spawn the zombie holder: {e}"))?;
        }
        if mode == "splash" {
            // Hold the splash until the driver closes stdin.
            let _ = std::io::stdin().lock().read_line(&mut String::new());
        } else if mode == "refuse" {
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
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
    let own_name = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_default();
    if own_name.contains(SLOW_DRIVER) {
        std::thread::sleep(std::time::Duration::from_secs(3));
    }
    let hang = own_name.contains(HANG_DRIVER);
    let (lost_before, lost_after) = (own_name.contains(LOST_BEFORE), own_name.contains(LOST_AFTER));
    if own_name.contains(SQUATTER) {
        let exe = std::env::current_exe().map_err(|e| format!("current exe: {e}"))?;
        let mut foreign = std::process::Command::new(exe);
        foreign
            .env("PV_STANDIN_FOREIGN", port)
            .env("PV_STANDIN_FOREIGN_NOW", "1")
            .env("PV_STANDIN_FOREIGN_DETACH", "1");
        // Its own process group: a listener outside this driver's tree.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut foreign, 0);
        foreign.spawn().map_err(|e| format!("spawn the squatter: {e}"))?;
        std::thread::sleep(std::time::Duration::from_secs(60));
        return Ok(());
    }
    let unknown_500 = own_name.contains(UNKNOWN_500);
    let (drop_timeouts, drop_windows) =
        (own_name.contains(DROP_TIMEOUTS), own_name.contains(DROP_WINDOWS));
    if own_name.contains(FOREIGN) {
        let exe = std::env::current_exe().map_err(|e| format!("current exe: {e}"))?;
        let mut foreign = std::process::Command::new(exe);
        foreign.env("PV_STANDIN_FOREIGN", port);
        // Its own process group: a listener that is not this driver's.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut foreign, 0);
        foreign.spawn().map_err(|e| format!("spawn the foreign listener: {e}"))?;
        eprintln!("bind {port}: address in use");
        std::process::exit(1);
    }
    // Held for the driver's whole life: the sidecar reads EOF when it ends.
    let _sidecar = if own_name.contains(SIDECAR) {
        let exe = std::env::current_exe().map_err(|e| format!("current exe: {e}"))?;
        let mut sidecar = std::process::Command::new(exe)
            .env("PV_STANDIN_SIDECAR", "1")
            .stdin(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| format!("spawn the sidecar: {e}"))?;
        Some((sidecar.stdin.take(), sidecar))
    } else {
        None
    };
    let listener = std::net::TcpListener::bind(format!("127.0.0.1:{port}"))
        .map_err(|e| format!("bind {port}: {e}"))?;
    // Held, never waited on: the real driver keeps its app's handle the same way.
    let mut apps = Vec::new();
    // The splash app's stdin: closing it makes the app refuse and exit.
    let mut splash_stdin = None;
    // Whether that app refuses during its timeouts, behind a held reply.
    let mut hold = false;
    // Whether the live splash app's window-list reply is held ([`STALL`]).
    let mut stall = false;
    // Whether the live splash app lists a `main` window ([`MAIN`]).
    let mut main_window = false;
    // The splash app, when the driver reaps it once it is told to refuse.
    let mut reaped = None;
    // Close the splash app's stdin (it refuses and exits) and, in [`REAP`]
    // mode, reap it before answering.
    let refuse_splash = |stdin: &mut Option<std::process::ChildStdin>,
                         reaped: &mut Option<std::process::Child>| {
        let refused = stdin.take().is_some();
        if let Some(mut child) = reaped.take() {
            let _ = child.wait();
        }
        refused
    };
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
        let head = String::from_utf8_lossy(&request);
        let line = head.lines().next().unwrap_or_default();
        let (_, path) = line.split_once(' ').unwrap_or((line, ""));
        let path = path.split(' ').next().unwrap_or_default();
        let mut reply = (500, REFUSED_SESSION.to_owned());
        if (drop_timeouts || drop_windows) && !line.is_empty() {
            log_beside("driver-requests.log", line);
        }
        if unknown_500 {
            if let Some(app) = application(&body) {
                let child = std::process::Command::new(&app)
                    .env("PV_STANDIN_APP", "splash")
                    .stdin(std::process::Stdio::piped())
                    .spawn()
                    .map_err(|e| format!("spawn the app: {e}"))?;
                // Recorded by the driver, before it replies: the count does
                // not depend on the app living long enough to log itself.
                log_beside("spawns.log", &std::env::var("PV_E2E_INSTANCE_ID").unwrap_or_default());
                apps.push(child);
                reply = (500, GONE.to_owned());
            } else if path == "/status" {
                reply = (200, r#"{"value":{"ready":true,"message":"standin"}}"#.to_owned());
            }
        } else if (drop_timeouts && path.ends_with("/timeouts"))
            || (drop_windows && path.ends_with("/window/handles"))
        {
            // The connection closes without a reply.
            continue;
        } else if lost_before || lost_after {
            // Every session request is dropped without a reply.
            if let Some(app) = application(&body) {
                if lost_before {
                    drop(stream);
                    std::thread::sleep(std::time::Duration::from_millis(200));
                }
                let mut child = std::process::Command::new(&app)
                    .env("PV_STANDIN_APP", "splash")
                    .stdin(std::process::Stdio::piped())
                    .stdout(std::process::Stdio::piped())
                    .spawn()
                    .map_err(|e| format!("spawn the app: {e}"))?;
                if lost_after {
                    // Up once it says so.
                    let out = child.stdout.take().ok_or("no app stdout")?;
                    let _ = std::io::BufReader::new(out).read_line(&mut String::new());
                }
                apps.push(child);
                continue;
            }
            if path == "/status" {
                reply = (200, r#"{"value":{"ready":true,"message":"standin"}}"#.to_owned());
            } else {
                continue;
            }
        } else if let Some(app) = application(&body) {
            // The modes key on the real app the wrapper launches.
            let name = std::env::var("PV_E2E_APP").unwrap_or_else(|_| app.clone());
            hold = name.contains(HOLD);
            stall = name.contains(STALL);
            main_window = name.contains(MAIN);
            let reap = name.contains(REAP) && !hang;
            let splash = hang
                || hold
                || stall
                || main_window
                || drop_timeouts
                || drop_windows
                || name.contains(SPLASH);
            let mut command = std::process::Command::new(&app);
            let mode = match (splash, reap) {
                (true, _) => "splash",
                (false, true) => "refuse-now",
                (false, false) => "refuse",
            };
            command.env("PV_STANDIN_APP", mode);
            if splash {
                command.stdin(std::process::Stdio::piped());
            }
            let mut child = command.spawn().map_err(|e| format!("spawn the app: {e}"))?;
            if hang {
                // The app stays up; the reply is never sent.
                let _held = (child.stdin.take(), child);
                std::thread::sleep(std::time::Duration::from_secs(300));
                return Ok(());
            }
            if splash {
                splash_stdin = child.stdin.take();
                reply = (200, SPLASH_SESSION.to_owned());
            } else if reap {
                // Gone, and reaped, before the driver answers.
                let _ = child.wait();
            } else {
                // Answer once the app is gone, as the driver does after its plugin wait.
                std::thread::sleep(std::time::Duration::from_millis(1500));
            }
            if reap && splash {
                reaped = Some(child);
            } else if !reap {
                apps.push(child);
            }
        } else if path == "/status" {
            reply = (200, r#"{"value":{"ready":true,"message":"standin"}}"#.to_owned());
        } else if main_window && path.ends_with("/window/handles") {
            reply = (200, r#"{"value":["main"]}"#.to_owned());
        } else if stall && path.ends_with("/window/handles") {
            // The app stays up; the reply is never sent.
            std::thread::sleep(std::time::Duration::from_secs(300));
        } else if path.ends_with("/window/handles") {
            let reaping = reaped.is_some();
            if refuse_splash(&mut splash_stdin, &mut reaped) && !reaping {
                // The app is refusing; answer once it is gone.
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
            reply = (500, GONE.to_owned());
        } else if hold && path.ends_with("/timeouts") {
            // The app refuses; the reply is never sent.
            refuse_splash(&mut splash_stdin, &mut reaped);
            std::thread::sleep(std::time::Duration::from_secs(300));
        } else if path.starts_with("/session/splash-session") {
            // Timeouts, and the DELETE of cleanup.
            reply = (200, r#"{"value":null}"#.to_owned());
        }
        let (code, body) = reply;
        let status = if code == 200 { "200 OK" } else { "500 Internal Server Error" };
        let _ = write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
    }
    Ok(())
}

/// The driver's answer to a session request while its app's plugin is down.
const REFUSED_SESSION: &str = r#"{"value":{"error":"session not created","message":"Plugin server not ready after timeout","stacktrace":""}}"#;

/// The driver's answer to a request once its app is gone.
const GONE: &str =
    r#"{"value":{"error":"unknown error","message":"the app is gone","stacktrace":""}}"#;

/// The driver's answer to a session request bound to the app's splash.
const SPLASH_SESSION: &str =
    r#"{"value":{"sessionId":"splash-session","capabilities":{"browserName":"standin"}}}"#;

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

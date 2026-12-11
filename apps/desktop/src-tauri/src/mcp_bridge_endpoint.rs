// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Which port this run's dev MCP bridge serves, proved before it is reported.
//!
//! `tauri-plugin-mcp-bridge` (0.13.1, and 0.13.3, the latest release) takes
//! only a bind address and a base port. Its setup scans 100 ports up from the
//! base and serves the first one free, and its WebSocket server binds later in
//! a background task whose failure only reaches the log. It has no strict-bind
//! option and accepts no listener, so a port this process probes and drops can
//! be taken by another instance before the plugin binds it.
//!
//! So this module never reports a port it chose. After the plugin starts, it
//! connects to each port the plugin may have served and sends that bridge an
//! `emit_event` carrying a per-run nonce. Only the process that serves the port
//! receives the event, so a port whose event comes back is this run's. That
//! endpoint, and nothing earlier, is logged and written to the hand-off file
//! ([`HANDOFF_ENV`]) with the run's token ([`TOKEN_ENV`]). One start-up budget
//! ([`READY_TIMEOUT`]) bounds every connect, handshake and event wait; if no
//! port proves ours within it, or an exact port is served by another process,
//! the app exits nonzero and publishes nothing.
//!
//! A driver uses [`connect`]: it accepts a hand-off only with the token it set,
//! and before it returns the connection it asks the app on that same
//! connection for its token and pid, so a port that changed hands since
//! publication is refused.
//!
//! shortcut: verify after the plugin binds. An upstream strict-bind option (or
//! a builder that takes a bound listener) would allow bind-once; drop the scan
//! here when one ships.

use std::collections::HashSet;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream};
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use tauri::{Emitter as _, Listener as _};
use tungstenite::{Message, WebSocket};

/// Base port, or `auto`, for the bridge.
pub const PORT_ENV: &str = "PV_MCP_BRIDGE_PORT";
/// The run's token; the hand-off file echoes it. A random one when unset.
pub const TOKEN_ENV: &str = "PV_MCP_BRIDGE_TOKEN";
/// Where the verified endpoint is written, as JSON.
pub const HANDOFF_ENV: &str = "PV_MCP_BRIDGE_HANDOFF";
/// Host a driver on another machine uses to reach this one (a WSL NAT
/// client's Windows gateway, say). Published as `remote_endpoint`.
pub const PUBLISH_HOST_ENV: &str = "PV_MCP_BRIDGE_PUBLISH_HOST";
/// The plugin's own default base port.
pub const PLUGIN_DEFAULT_PORT: u16 = 9223;
/// The whole start-up budget: the plugin must serve a port this run can prove
/// within it.
pub const READY_TIMEOUT: Duration = Duration::from_secs(60);

const PROBE_EVENT: &str = "pv-mcp-bridge-endpoint-probe";
/// An event the plugin forwards to every client of the bridge that emits it
/// (`element_picker.rs`). The identity answer to a driver's challenge rides on
/// it, so the driver reads it on the connection it will use.
const IDENTITY_EVENT: &str = "__element_pointed";
const IDENTITY_KEY: &str = "pvMcpBridgeIdentity";
const PROBE_ID: &str = "pv-endpoint-probe";
const IDENTITY_ID: &str = "pv-endpoint-identity";
/// Ports the plugin scans from its base (`discovery.rs`).
const SCAN_WIDTH: u16 = 100;
/// A base this high still fits the plugin's scan below 65535.
const PORTS: RangeInclusive<u16> = 1024..=65435;
/// Per-port caps inside the start-up budget, so one unresponsive port cannot
/// starve the rest of the scan.
const CONNECT_CAP: Duration = Duration::from_millis(300);
const STEP_CAP: Duration = Duration::from_secs(2);
/// Once a bridge has answered our `emit_event`, our listener has had the event
/// if this process serves that bridge: the plugin emits before it replies.
const REPLY_GRACE: Duration = Duration::from_millis(750);
const POLL: Duration = Duration::from_millis(100);

/// The ports the plugin may serve.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Port {
    /// The plugin scans up from this base; any port it serves counts.
    Scan(u16),
    /// Only this port counts; another process on it fails startup.
    Exact(u16),
}

impl Port {
    /// The base port to hand the plugin.
    #[must_use]
    pub const fn base(self) -> u16 {
        match self {
            Self::Scan(port) | Self::Exact(port) => port,
        }
    }

    fn candidates(self) -> RangeInclusive<u16> {
        match self {
            Self::Scan(base) => base..=base.saturating_add(SCAN_WIDTH - 1),
            Self::Exact(port) => port..=port,
        }
    }
}

/// Parse [`PORT_ENV`]. Unset or blank scans from the plugin default; `auto`
/// scans from an OS-assigned free port, so concurrent runs start apart; a
/// number from 1024 to 65435 is exact and must be free on `bind` now.
///
/// # Errors
/// A value that is none of those, or an exact port already bound.
pub fn requested_port(raw: Option<&str>, bind: Ipv4Addr) -> Result<Port, String> {
    let Some(raw) = raw.map(str::trim).filter(|raw| !raw.is_empty()) else {
        return Ok(Port::Scan(PLUGIN_DEFAULT_PORT));
    };
    if raw.eq_ignore_ascii_case("auto") {
        return free_port(bind).map(Port::Scan);
    }
    match raw.parse::<u16>() {
        Ok(port) if PORTS.contains(&port) => match TcpListener::bind((bind, port)) {
            Ok(_) => Ok(Port::Exact(port)),
            Err(err) if err.kind() == std::io::ErrorKind::AddrInUse => Err(format!(
                "{PORT_ENV}={port} is already in use on {bind}; another process owns it. \
                 Use {PORT_ENV}=auto for a free port per run"
            )),
            Err(err) => Err(format!("{PORT_ENV}={port} cannot be bound on {bind}: {err}")),
        },
        _ => Err(format!(
            "{PORT_ENV}={raw:?} is not `auto` or a port from {} to {}",
            PORTS.start(),
            PORTS.end()
        )),
    }
}

fn free_port(bind: Ipv4Addr) -> Result<u16, String> {
    for _ in 0..64 {
        let port = TcpListener::bind((bind, 0))
            .and_then(|listener| listener.local_addr())
            .map_err(|err| format!("{PORT_ENV}=auto found no free port: {err}"))?
            .port();
        if PORTS.contains(&port) {
            return Ok(port);
        }
    }
    Err(format!("{PORT_ENV}=auto found no free port in {PORTS:?}"))
}

/// Where the bridge is probed and how a driver reaches it. The plugin listens
/// on the bind address; these are connect addresses, never the bind itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Addresses {
    /// Where this process proves the port, and the same-host endpoint's host:
    /// loopback for an unspecified bind, else the bind address.
    pub local: Ipv4Addr,
    /// Host a driver on another machine connects to, when there is one.
    pub remote: Option<IpAddr>,
}

/// Connect addresses for a bridge bound on `bind`. `publish_host` is
/// [`PUBLISH_HOST_ENV`]; without it a specific non-loopback bind is its own
/// remote host, and an unspecified bind publishes no remote endpoint.
///
/// # Errors
/// A publish host that is not an IP address, or one given for a
/// loopback bind that no other machine can reach.
pub fn addresses(bind: Ipv4Addr, publish_host: Option<&str>) -> Result<Addresses, String> {
    let local = if bind.is_unspecified() { Ipv4Addr::LOCALHOST } else { bind };
    let publish = publish_host.map(str::trim).filter(|host| !host.is_empty());
    let remote = match publish {
        Some(host) if bind.is_loopback() => {
            return Err(format!(
                "{PUBLISH_HOST_ENV}={host:?} needs a bridge bound off loopback; it is bound on \
                 {bind}"
            ));
        }
        // A driver resolves no host names (see [`connect`]), so only an
        // address is published.
        Some(host) => Some(host.parse::<IpAddr>().map_err(|_| {
            format!(
                "{PUBLISH_HOST_ENV}={host:?} is not an IP address; a driver resolves no host \
                 names, so publish the address it connects to"
            )
        })?),
        None if bind.is_unspecified() || bind.is_loopback() => None,
        None => Some(bind.into()),
    };
    Ok(Addresses { local, remote })
}

/// The plugin that proves and reports the bridge endpoint. Register it after
/// the bridge plugin.
#[must_use]
pub fn plugin<R: tauri::Runtime>(addrs: Addresses, port: Port) -> tauri::plugin::TauriPlugin<R> {
    tauri::plugin::Builder::<R, ()>::new("pv-mcp-bridge-endpoint")
        .setup(move |app, _api| {
            let deadline = Instant::now() + READY_TIMEOUT;
            let token = std::env::var(TOKEN_ENV)
                .ok()
                .filter(|token| !token.trim().is_empty())
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
            let handoff =
                std::env::var_os(HANDOFF_ENV).filter(|path| !path.is_empty()).map(PathBuf::from);
            if let Some(path) = &handoff {
                // A stale file from an earlier run must never read as ready.
                match std::fs::remove_file(path) {
                    Ok(()) => {}
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                    Err(err) => return Err(format!("{HANDOFF_ENV}: {err}").into()),
                }
            }
            let (tx, rx) = std::sync::mpsc::channel::<String>();
            let handle = app.clone();
            let identity_token = token.clone();
            app.listen_any(PROBE_EVENT, move |event| {
                let payload = event.payload();
                if let Some(challenge) = challenge_of(payload) {
                    let _ = handle.emit(IDENTITY_EVENT, identity(&challenge, &identity_token));
                } else {
                    let _ = tx.send(payload.to_owned());
                }
            });
            std::thread::Builder::new().name("mcp-bridge-endpoint".into()).spawn(move || {
                let result = verify(addrs.local, port, &token, &rx, deadline).and_then(|served| {
                    report(&addrs, served, &token, handoff.as_deref(), deadline)
                });
                if let Err(error) = result {
                    tracing::error!(%error, "MCP bridge endpoint not verified; exiting");
                    std::process::exit(1);
                }
            })?;
            Ok(())
        })
        .build()
}

/// A driver's challenge (`{"challenge": "..."}`), if `payload` is one.
fn challenge_of(payload: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(payload).ok()?;
    value.get("challenge")?.as_str().map(str::to_owned)
}

fn identity(challenge: &str, token: &str) -> serde_json::Value {
    let mut answer = serde_json::Map::new();
    answer.insert(
        IDENTITY_KEY.to_owned(),
        serde_json::json!({ "challenge": challenge, "token": token, "pid": std::process::id() }),
    );
    serde_json::Value::Object(answer)
}

#[derive(Debug, PartialEq, Eq)]
enum Probe {
    /// This process received the nonce sent there.
    Ours,
    /// Another process serves the port: a bridge answered but its event never
    /// reached us, or the server is no WebSocket bridge at all.
    Other,
    /// Something accepted the connection but gave no answer in time.
    Unanswered,
    /// Nothing listens there yet.
    Closed,
}

/// Time left before `deadline`, at most `cap`; `None` once it has passed.
fn left(deadline: Instant, cap: Duration) -> Option<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .map(|left| left.min(cap))
        .filter(|d| !d.is_zero())
}

/// Probe the candidate ports until one proves ours, all within `deadline`.
fn verify(
    probe_ip: Ipv4Addr,
    port: Port,
    token: &str,
    rx: &Receiver<String>,
    deadline: Instant,
) -> Result<u16, String> {
    let mut proved = HashSet::new();
    let mut unanswered = false;
    while left(deadline, POLL).is_some() {
        for candidate in port.candidates() {
            if left(deadline, POLL).is_none() {
                break;
            }
            let addr = SocketAddrV4::new(probe_ip, candidate);
            match probe(addr, token, rx, &mut proved, deadline) {
                // A proof that lands after the budget is not published.
                Probe::Ours if Instant::now() < deadline => return Ok(candidate),
                Probe::Ours => break,
                Probe::Other if matches!(port, Port::Exact(_)) => {
                    return Err(format!(
                        "{PORT_ENV}={candidate} is served by another process, not this run's bridge"
                    ));
                }
                Probe::Unanswered => unanswered = true,
                Probe::Other | Probe::Closed => {}
            }
        }
        if let Some(pause) = left(deadline, Duration::from_millis(250)) {
            std::thread::sleep(pause);
        }
    }
    let why = if unanswered { " (a listener there did not answer)" } else { "" };
    Err(format!(
        "no port in {:?} proved this run's bridge within the start-up budget{why}",
        port.candidates()
    ))
}

/// Record every probe nonce this process has received, by port.
fn collect(rx: &Receiver<String>, token: &str, proved: &mut HashSet<u16>) {
    while let Ok(payload) = rx.try_recv() {
        let Ok(nonce) = serde_json::from_str::<String>(&payload) else { continue };
        if let Some(port) = nonce
            .strip_prefix(token)
            .and_then(|rest| rest.strip_prefix(':'))
            .and_then(|p| p.parse().ok())
        {
            proved.insert(port);
        }
    }
}

fn is_timeout(err: &std::io::Error) -> bool {
    matches!(err.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut)
}

/// A TCP stream whose every read and write is bounded by a deadline. Each
/// call first sets the socket's timeout to the time left (a read at most
/// `read_cap`, so a caller can poll), and fails with `TimedOut` once the
/// deadline has passed. One WebSocket handshake or message is many transport
/// reads, so bounding each one is what keeps a response or frame that
/// trickles in from outlasting the deadline. Without a deadline it is a plain
/// stream and leaves the socket's own timeouts alone.
#[derive(Debug)]
pub struct BoundedStream {
    stream: TcpStream,
    deadline: Option<Instant>,
    read_cap: Duration,
}

impl BoundedStream {
    /// The underlying socket.
    #[must_use]
    pub const fn get_ref(&self) -> &TcpStream {
        &self.stream
    }

    /// The time left for the next call, at most `cap`; `Ok(None)` when
    /// unbounded.
    fn time_left(&self, cap: Duration) -> std::io::Result<Option<Duration>> {
        let Some(deadline) = self.deadline else { return Ok(None) };
        left(deadline, cap).map(Some).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::TimedOut, "the deadline has passed")
        })
    }

    /// Drop the deadline and any timeout it left on the socket.
    fn unbound(&mut self) -> std::io::Result<()> {
        self.deadline = None;
        self.stream.set_read_timeout(None)?;
        self.stream.set_write_timeout(None)
    }
}

impl Read for BoundedStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if let Some(timeout) = self.time_left(self.read_cap)? {
            self.stream.set_read_timeout(Some(timeout))?;
        }
        self.stream.read(buf)
    }
}

impl Write for BoundedStream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if let Some(timeout) = self.time_left(Duration::MAX)? {
            self.stream.set_write_timeout(Some(timeout))?;
        }
        self.stream.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.time_left(Duration::MAX)?;
        self.stream.flush()
    }
}

/// Why [`open`] gave no socket.
#[derive(Debug)]
enum OpenError {
    /// The deadline passed during connect or handshake, or the connection
    /// dropped before the upgrade finished: nothing is known about who serves
    /// the port.
    Unanswered(String),
    /// Nothing listens there.
    Closed(String),
    /// A server gave a complete answer that refused the WebSocket upgrade: no
    /// bridge.
    NotBridge(String),
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unanswered(why) | Self::Closed(why) | Self::NotBridge(why) => f.write_str(why),
        }
    }
}

/// Whether a failed handshake says nothing about who serves the port: a
/// transport error, or a connection that ended before the upgrade answer was
/// complete.
const fn handshake_unanswered(err: &tungstenite::Error) -> bool {
    matches!(
        err,
        tungstenite::Error::Io(_)
            | tungstenite::Error::ConnectionClosed
            | tungstenite::Error::AlreadyClosed
            | tungstenite::Error::Protocol(tungstenite::error::ProtocolError::HandshakeIncomplete)
    )
}

/// Connect and complete the WebSocket handshake at `addr` before `deadline`.
/// The connect is bounded by the time left (at most `connect_cap`), and every
/// handshake read and write by the time left ([`BoundedStream`]), so the
/// deadline bounds all of it, not each read.
fn open(
    addr: SocketAddr,
    url: &str,
    deadline: Instant,
    connect_cap: Duration,
) -> Result<WebSocket<BoundedStream>, OpenError> {
    let spent = || OpenError::Unanswered(format!("{url}: start-up budget spent"));
    let budget = left(deadline, connect_cap).ok_or_else(spent)?;
    let stream = TcpStream::connect_timeout(&addr, budget).map_err(|err| {
        if is_timeout(&err) {
            OpenError::Unanswered(format!("{url}: connect: {err}"))
        } else {
            OpenError::Closed(format!("{url}: connect: {err}"))
        }
    })?;
    let stream = BoundedStream { stream, deadline: Some(deadline), read_cap: Duration::MAX };
    let mut attempt = tungstenite::client(url, stream);
    loop {
        match attempt {
            Ok((socket, _)) => return Ok(socket),
            // A read timed out (`WouldBlock` on Unix) with time still left.
            Err(tungstenite::HandshakeError::Interrupted(mid)) => {
                if left(deadline, POLL).is_none() {
                    return Err(spent());
                }
                attempt = mid.handshake();
            }
            Err(tungstenite::HandshakeError::Failure(_)) if left(deadline, POLL).is_none() => {
                return Err(spent());
            }
            Err(tungstenite::HandshakeError::Failure(err)) if handshake_unanswered(&err) => {
                return Err(OpenError::Unanswered(format!("{url}: handshake: {err}")));
            }
            Err(tungstenite::HandshakeError::Failure(err)) => {
                return Err(OpenError::NotBridge(format!("{url}: handshake: {err}")));
            }
        }
    }
}

/// Bound every transport read and write on `socket` by `deadline`, a read
/// also by [`POLL`] so a caller can poll. `false` once the deadline has
/// passed.
fn bound_io(socket: &mut WebSocket<BoundedStream>, deadline: Instant) -> bool {
    if left(deadline, POLL).is_none() {
        return false;
    }
    let stream = socket.get_mut();
    stream.deadline = Some(deadline);
    stream.read_cap = POLL;
    true
}

fn probe(
    addr: SocketAddrV4,
    token: &str,
    rx: &Receiver<String>,
    proved: &mut HashSet<u16>,
    deadline: Instant,
) -> Probe {
    // A nonce sent on an earlier attempt can arrive late; it still proves the
    // port, since it was sent only there.
    collect(rx, token, proved);
    if proved.contains(&addr.port()) {
        return Probe::Ours;
    }
    let url = format!("ws://{addr}/");
    // One port's handshake gets at most a step of the budget, so a listener
    // that never answers cannot starve the rest of the scan.
    let step = deadline.min(Instant::now() + STEP_CAP);
    let mut socket = match open(addr.into(), &url, step, CONNECT_CAP) {
        Ok(socket) => socket,
        Err(OpenError::Unanswered(_)) => return Probe::Unanswered,
        Err(OpenError::Closed(_)) => return Probe::Closed,
        Err(OpenError::NotBridge(_)) => return Probe::Other,
    };
    let verdict = await_nonce(&mut socket, addr.port(), token, rx, proved, deadline);
    let _ = socket.close(None);
    verdict
}

fn await_nonce(
    socket: &mut WebSocket<BoundedStream>,
    port: u16,
    token: &str,
    rx: &Receiver<String>,
    proved: &mut HashSet<u16>,
    deadline: Instant,
) -> Probe {
    let request = serde_json::json!({
        "id": PROBE_ID,
        "command": "invoke_tauri",
        "args": {
            "command": "plugin:mcp-bridge|emit_event",
            "args": { "eventName": PROBE_EVENT, "payload": format!("{token}:{port}") },
        },
    });
    let window = deadline.min(Instant::now() + STEP_CAP);
    if !bound_io(socket, window) || socket.send(Message::text(request.to_string())).is_err() {
        return Probe::Unanswered;
    }
    // A success reply means the plugin emitted the event before answering; an
    // error reply with our id means the emit failed, which proves nothing
    // about who serves the port, so the request is sent again.
    let mut emitted: Option<Instant> = None;
    while bound_io(socket, window) {
        collect(rx, token, proved);
        if proved.contains(&port) {
            return Probe::Ours;
        }
        if emitted.is_some_and(|at| at.elapsed() >= REPLY_GRACE) {
            return Probe::Other;
        }
        match socket.read() {
            Ok(Message::Text(text)) => {
                let reply: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
                if reply["id"] != PROBE_ID {
                    continue;
                }
                if reply["success"] == true {
                    emitted = Some(Instant::now());
                } else {
                    std::thread::sleep(POLL);
                    if !bound_io(socket, window)
                        || socket.send(Message::text(request.to_string())).is_err()
                    {
                        break;
                    }
                }
            }
            Ok(_) => {}
            Err(tungstenite::Error::Io(err)) if is_timeout(&err) => {}
            Err(_) => break,
        }
    }
    collect(rx, token, proved);
    if proved.contains(&port) {
        Probe::Ours
    } else if emitted.is_some() {
        Probe::Other
    } else {
        Probe::Unanswered
    }
}

/// Log the verified endpoint and write the hand-off file, before `deadline`.
fn report(
    addrs: &Addresses,
    port: u16,
    token: &str,
    handoff: Option<&Path>,
    deadline: Instant,
) -> Result<(), String> {
    let endpoint = format!("ws://{}:{port}", addrs.local);
    // `SocketAddr` brackets an IPv6 host, so the reader can parse it back.
    let remote = addrs.remote.map(|host| format!("ws://{}", SocketAddr::new(host, port)));
    if let Some(path) = handoff {
        let mut body = serde_json::json!({
            "endpoint": endpoint,
            "port": port,
            "token": token,
            "pid": std::process::id(),
        });
        if let Some(remote) = &remote {
            body["remote_endpoint"] = remote.clone().into();
        }
        publish(path, &format!("{body}\n"), deadline)
            .map_err(|err| format!("{HANDOFF_ENV}={}: {err}", path.display()))?;
    } else if Instant::now() >= deadline {
        return Err("the endpoint was proved after the start-up budget".to_owned());
    }
    tracing::info!(%endpoint, remote_endpoint = ?remote, "MCP bridge ready: this process serves it");
    Ok(())
}

/// Write `contents` to `path` atomically: stage it in a new file only this
/// call creates, in the same directory, then rename it over `path`. No other
/// file in the directory is opened. A staged file still waiting when
/// `deadline` passes is discarded, never renamed.
fn publish(path: &Path, contents: &str, deadline: Instant) -> std::io::Result<()> {
    publish_with(path, contents, deadline, || {})
}

/// [`publish`], calling `before_rename` once the staged file is written and
/// synced (a test seam to spend the deadline there).
fn publish_with(
    path: &Path,
    contents: &str,
    deadline: Instant,
    before_rename: impl FnOnce(),
) -> std::io::Result<()> {
    let name = path.file_name().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "path has no file name")
    })?;
    let mut staged = std::ffi::OsString::from(".");
    staged.push(name);
    staged.push(format!(".{}.staging", uuid::Uuid::new_v4().simple()));
    let staged = path.with_file_name(staged);
    // Only a file this call created is ever removed: a name collision fails
    // here and leaves that file alone.
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&staged)?;
    let written = file.write_all(contents.as_bytes()).and_then(|()| file.sync_all());
    drop(file);
    let result = written.and_then(|()| {
        before_rename();
        if Instant::now() < deadline {
            std::fs::rename(&staged, path)
        } else {
            Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "the start-up budget ran out before publication",
            ))
        }
    });
    if result.is_err() {
        let _ = std::fs::remove_file(&staged);
    }
    result
}

/// A hand-off file, as a driver reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Handoff {
    /// Same-host endpoint (loopback for an unspecified bind).
    pub endpoint: String,
    /// Endpoint for a driver on another machine, when one was published.
    pub remote_endpoint: Option<String>,
    /// The token the app was started with.
    pub token: String,
    /// The serving process.
    pub pid: u32,
}

fn read_handoff(path: &Path) -> Option<Handoff> {
    let value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    Some(Handoff {
        endpoint: value["endpoint"].as_str()?.to_owned(),
        remote_endpoint: value["remote_endpoint"].as_str().map(str::to_owned),
        token: value["token"].as_str()?.to_owned(),
        pid: u32::try_from(value["pid"].as_u64()?).ok()?,
    })
}

/// The driver's side: wait for the hand-off at `path` carrying `token`, connect
/// to its endpoint (`remote` picks `remote_endpoint`), and before returning the
/// connection, check on it that the app serving it is the hand-off's process.
/// A file with another token (an earlier launch's, say) is never accepted.
///
/// # Errors
/// No matching hand-off within `timeout`, an endpoint that cannot be reached,
/// or one served by another process.
pub fn connect(
    path: &Path,
    token: &str,
    remote: bool,
    timeout: Duration,
) -> Result<(WebSocket<BoundedStream>, Handoff), String> {
    let deadline = Instant::now() + timeout;
    let handoff = loop {
        match read_handoff(path) {
            Some(handoff) if handoff.token == token => break handoff,
            found => {
                if left(deadline, POLL).is_none() {
                    return Err(match found {
                        Some(_) => {
                            format!("{}: a hand-off of another run (token differs)", path.display())
                        }
                        None => format!("{}: no hand-off within {timeout:?}", path.display()),
                    });
                }
                std::thread::sleep(POLL);
            }
        }
    };
    let endpoint = if remote {
        handoff.remote_endpoint.clone().ok_or("the hand-off has no remote_endpoint")?
    } else {
        handoff.endpoint.clone()
    };
    let host = endpoint.strip_prefix("ws://").ok_or_else(|| format!("{endpoint}: not ws://"))?;
    let url = format!("{endpoint}/");
    let addrs = endpoint_addrs(host).map_err(|err| format!("{endpoint}: {err}"))?;
    let mut last = format!("{endpoint}: no address");
    let mut socket = None;
    for addr in addrs {
        match open(addr, &url, deadline, timeout) {
            Ok(found) => {
                socket = Some(found);
                break;
            }
            Err(err) => last = err.to_string(),
        }
    }
    let mut socket = socket.ok_or(last)?;
    await_identity(&mut socket, &endpoint, token, handoff.pid, deadline)?;
    socket.get_mut().unbound().map_err(|err| format!("{endpoint}: {err}"))?;
    Ok((socket, handoff))
}

/// The addresses of a `host:port` endpoint, with no name lookup: an IP
/// address, or `localhost`. The bridge is published by address, and a lookup
/// is a blocking call no deadline can cut short, so any other name is refused.
fn endpoint_addrs(host: &str) -> Result<Vec<SocketAddr>, String> {
    if let Ok(addr) = host.parse::<SocketAddr>() {
        return Ok(vec![addr]);
    }
    let (name, port) = host.rsplit_once(':').ok_or("no port")?;
    let port: u16 = port.parse().map_err(|_| format!("bad port {port:?}"))?;
    if name.eq_ignore_ascii_case("localhost") {
        return Ok(vec![(Ipv4Addr::LOCALHOST, port).into(), (Ipv6Addr::LOCALHOST, port).into()]);
    }
    Err(format!("{name:?} is not an IP address or localhost; a driver resolves no host names"))
}

/// Ask the app on `socket` for its token and pid, and check them against the
/// hand-off, all before `deadline`: an answer that lands later is refused.
fn await_identity(
    socket: &mut WebSocket<BoundedStream>,
    endpoint: &str,
    token: &str,
    pid: u32,
    deadline: Instant,
) -> Result<(), String> {
    let challenge = uuid::Uuid::new_v4().to_string();
    let request = serde_json::json!({
        "id": IDENTITY_ID,
        "command": "invoke_tauri",
        "args": {
            "command": "plugin:mcp-bridge|emit_event",
            "args": { "eventName": PROBE_EVENT, "payload": { "challenge": challenge } },
        },
    });
    let no_answer = || format!("{endpoint}: no identity answer in time; not this run's app");
    let mut send = true;
    loop {
        if !bound_io(socket, deadline) {
            return Err(no_answer());
        }
        if std::mem::take(&mut send) {
            socket
                .send(Message::text(request.to_string()))
                .map_err(|err| format!("{endpoint}: {err}"))?;
        }
        let text = match socket.read() {
            Ok(Message::Text(text)) => text,
            Ok(_) => continue,
            Err(tungstenite::Error::Io(err)) if is_timeout(&err) => continue,
            Err(err) => return Err(format!("{endpoint}: {err}")),
        };
        let message: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
        if message["id"] == IDENTITY_ID && message["success"] != true {
            // The emit failed; that says nothing about the app, so ask again.
            std::thread::sleep(POLL);
            send = true;
            continue;
        }
        let found = &message["payload"][IDENTITY_KEY];
        if found["challenge"] != challenge.as_str() {
            continue;
        }
        if Instant::now() >= deadline {
            return Err(no_answer());
        }
        if found["token"] != token || found["pid"] != pid {
            return Err(format!(
                "{endpoint} is served by another process (pid {}), not the hand-off's {pid}",
                found["pid"]
            ));
        }
        return Ok(());
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read as _, Write as _};
    use std::net::{Ipv4Addr, SocketAddrV4, TcpListener};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::Sender;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use super::{
        addresses, challenge_of, connect, endpoint_addrs, identity, probe, publish, publish_with,
        read_handoff, report, requested_port, verify, Addresses, Port, Probe, PLUGIN_DEFAULT_PORT,
    };

    const LO: Ipv4Addr = Ipv4Addr::LOCALHOST;

    fn within(budget: Duration) -> Instant {
        Instant::now() + budget
    }

    #[test]
    fn requested_port_parses_and_checks_the_port() {
        for unset in [None, Some(""), Some("  ")] {
            assert_eq!(requested_port(unset, LO), Ok(Port::Scan(PLUGIN_DEFAULT_PORT)));
        }
        for refused in ["1023", "65436", "70000", "-1", "port", "9323x"] {
            assert!(requested_port(Some(refused), LO).is_err(), "{refused} must be refused");
        }
        let Port::Scan(a) = requested_port(Some("auto"), LO).unwrap() else { panic!("scan") };
        let held = TcpListener::bind((LO, a)).unwrap();
        let Port::Scan(b) = requested_port(Some(" AUTO "), LO).unwrap() else { panic!("scan") };
        assert_ne!(a, b);
        let err = requested_port(Some(&a.to_string()), LO).unwrap_err();
        assert!(err.contains("another process owns it"), "{err}");
        // A free exact port is accepted: the listener that held `a` hands
        // over directly, so nothing else can take it in between.
        drop(held);
        assert_eq!(requested_port(Some(&a.to_string()), LO), Ok(Port::Exact(a)));
    }

    #[test]
    fn addresses_split_listen_from_connect() {
        let any = Ipv4Addr::UNSPECIFIED;
        assert_eq!(addresses(any, None), Ok(Addresses { local: LO, remote: None }));
        assert_eq!(
            addresses(any, Some(" 172.20.0.1 ")),
            Ok(Addresses { local: LO, remote: Some(Ipv4Addr::new(172, 20, 0, 1).into()) })
        );
        let lan = Ipv4Addr::new(192, 168, 1, 5);
        assert_eq!(addresses(lan, None), Ok(Addresses { local: lan, remote: Some(lan.into()) }));
        assert_eq!(addresses(LO, None), Ok(Addresses { local: LO, remote: None }));
        assert!(addresses(LO, Some("host.example")).is_err(), "loopback is unreachable remotely");
        assert!(addresses(any, Some("ws://x:1")).is_err());
        let err = addresses(any, Some("host.example")).unwrap_err();
        assert!(err.contains("not an IP address"), "a name is never published: {err}");
    }

    /// A driver looks up no host names: an address or `localhost` only.
    #[test]
    fn endpoint_addresses_need_no_lookup() {
        assert_eq!(endpoint_addrs("127.0.0.1:9223"), Ok(vec!["127.0.0.1:9223".parse().unwrap()]));
        assert_eq!(endpoint_addrs("[::1]:9223"), Ok(vec!["[::1]:9223".parse().unwrap()]));
        assert_eq!(
            endpoint_addrs("LocalHost:9223"),
            Ok(vec!["127.0.0.1:9223".parse().unwrap(), "[::1]:9223".parse().unwrap()])
        );
        let err = endpoint_addrs("bridge.example:9223").unwrap_err();
        assert!(err.contains("resolves no host names"), "{err}");
        assert!(endpoint_addrs("127.0.0.1").is_err());
    }

    /// The remote endpoint `report` publishes for each publish host is one
    /// the driver's reader parses back to that host and port: an IPv6 host is
    /// bracketed.
    #[test]
    fn a_published_remote_endpoint_reads_back() {
        let dir = tempfile::tempdir().unwrap();
        let any = Ipv4Addr::UNSPECIFIED;
        for (host, expected) in
            [("2001:db8::1", "[2001:db8::1]:9223"), ("172.20.0.1", "172.20.0.1:9223")]
        {
            let path = dir.path().join(format!("{}.json", host.replace(':', "_")));
            let addrs = addresses(any, Some(host)).unwrap();
            report(&addrs, 9223, &test_token(), Some(&path), within(Duration::from_secs(5)))
                .unwrap();
            let remote = read_handoff(&path).unwrap().remote_endpoint.unwrap();
            let authority = remote.strip_prefix("ws://").unwrap();
            assert_eq!(endpoint_addrs(authority), Ok(vec![expected.parse().unwrap()]), "{remote}");
        }
    }

    /// A fresh run token, as `plugin` makes one when none is set.
    fn test_token() -> String {
        uuid::Uuid::new_v4().to_string()
    }

    /// How a stand-in bridge treats an `emit_event`.
    #[derive(Clone)]
    struct Bridge {
        /// Where the event reaches: this process's listener, or nowhere
        /// (another process serves the port).
        events: Option<Sender<String>>,
        /// Hold the event this long first.
        delay: Duration,
        /// Answer the request, as the real plugin does after it emits.
        reply: bool,
        /// Answer a driver's challenge with this token and pid.
        identity: Option<(String, u32)>,
        /// Hold the identity answer this long first.
        identity_delay: Duration,
        /// Fail this many emits with an error reply and no event, as the
        /// plugin does when `emit_event` fails; shared across connections.
        failures: Arc<AtomicUsize>,
        /// Send the handshake response four bytes at a time, this far apart.
        per_chunk: Duration,
        /// Send the identity answer four bytes at a time, this far apart.
        answer_per_chunk: Duration,
        /// Drop this many connections midway through the handshake response,
        /// as a transient disconnect does; shared across connections.
        drops: Arc<AtomicUsize>,
    }

    /// A stream whose writes trickle out four bytes at a time.
    struct Slow {
        inner: std::net::TcpStream,
        per_chunk: Duration,
    }

    impl std::io::Read for Slow {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.inner.read(buf)
        }
    }

    impl std::io::Write for Slow {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if self.per_chunk.is_zero() || buf.is_empty() {
                return self.inner.write(buf);
            }
            // Four bytes a write keeps tungstenite's small-packet attack
            // check (64 packets, 128 bytes each on average) out of play.
            std::thread::sleep(self.per_chunk);
            let n = self.inner.write(&buf[..buf.len().min(4)])?;
            self.inner.flush()?;
            Ok(n)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            self.inner.flush()
        }
    }

    impl Bridge {
        fn new(events: Option<Sender<String>>) -> Self {
            Self {
                events,
                delay: Duration::ZERO,
                reply: true,
                identity: None,
                identity_delay: Duration::ZERO,
                failures: Arc::new(AtomicUsize::new(0)),
                per_chunk: Duration::ZERO,
                answer_per_chunk: Duration::ZERO,
                drops: Arc::new(AtomicUsize::new(0)),
            }
        }

        fn ours(events: Sender<String>) -> Self {
            Self::new(Some(events))
        }

        fn serve(self, listener: TcpListener) {
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let bridge = self.clone();
                    std::thread::spawn(move || bridge.session(stream));
                }
            });
        }

        fn session(self, mut stream: std::net::TcpStream) {
            if self
                .drops
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                .is_ok()
            {
                // Read the upgrade request, start the answer, then hang up.
                let _ = stream.read(&mut [0; 4096]);
                let _ = stream.write_all(b"HTTP/1.1 101 Switching Protocols\r\n");
                let _ = stream.shutdown(std::net::Shutdown::Both);
                return;
            }
            let slow = Slow { inner: stream, per_chunk: self.per_chunk };
            let Ok(mut socket) = tungstenite::accept(slow) else { return };
            socket.get_mut().per_chunk = Duration::ZERO;
            while let Ok(message) = socket.read() {
                let Ok(text) = message.to_text() else { continue };
                let Ok(request) = serde_json::from_str::<serde_json::Value>(text) else { continue };
                let payload = request["args"]["args"]["payload"].clone();
                if let Some(challenge) = challenge_of(&payload.to_string()) {
                    if let Some((token, pid)) = &self.identity {
                        std::thread::sleep(self.identity_delay);
                        let mut answer = identity(&challenge, token);
                        answer["pvMcpBridgeIdentity"]["pid"] = (*pid).into();
                        let message =
                            serde_json::json!({ "type": "element_pointed", "payload": answer });
                        socket.get_mut().per_chunk = self.answer_per_chunk;
                        let _ = socket.send(tungstenite::Message::text(message.to_string()));
                        socket.get_mut().per_chunk = Duration::ZERO;
                    }
                    continue;
                }
                let failed = self
                    .failures
                    .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                    .is_ok();
                if failed {
                    let reply = serde_json::json!({
                        "id": request["id"], "success": false, "error": "emit failed",
                    });
                    let _ = socket.send(tungstenite::Message::text(reply.to_string()));
                    continue;
                }
                if let Some(events) = &self.events {
                    let (events, delay, payload) =
                        (events.clone(), self.delay, payload.to_string());
                    std::thread::spawn(move || {
                        std::thread::sleep(delay);
                        let _ = events.send(payload);
                    });
                }
                if self.reply {
                    let reply = serde_json::json!({ "id": request["id"], "success": true });
                    let _ = socket.send(tungstenite::Message::text(reply.to_string()));
                }
            }
        }
    }

    /// Two adjacent free ports.
    fn adjacent() -> (TcpListener, TcpListener) {
        loop {
            let first = TcpListener::bind((LO, 0)).unwrap();
            let Some(next) = first.local_addr().unwrap().port().checked_add(1) else { continue };
            if let Ok(second) = TcpListener::bind((LO, next)) {
                return (first, second);
            }
        }
    }

    /// An exact port held by a server that is not a bridge fails at once; one
    /// held by a listener that never answers fails when the budget runs out,
    /// not before and not long after.
    #[test]
    fn a_port_this_process_does_not_serve_never_verifies() {
        let (_tx, rx) = std::sync::mpsc::channel();
        let token = test_token();
        let http = TcpListener::bind((LO, 0)).unwrap();
        let http_port = http.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut stream in http.incoming().flatten() {
                let _ = stream.read(&mut [0; 1024]);
                let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
            }
        });
        let started = Instant::now();
        let err = verify(LO, Port::Exact(http_port), &token, &rx, within(Duration::from_secs(20)))
            .unwrap_err();
        assert!(err.contains("served by another process"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(5), "decided at once");

        let silent = TcpListener::bind((LO, 0)).unwrap();
        let port = silent.local_addr().unwrap().port();
        let mut proved = std::collections::HashSet::new();
        let addr = SocketAddrV4::new(LO, port);
        assert_eq!(
            probe(addr, &token, &rx, &mut proved, within(Duration::from_millis(500))),
            Probe::Unanswered
        );
        let started = Instant::now();
        let err =
            verify(LO, Port::Exact(port), &token, &rx, within(Duration::from_secs(1))).unwrap_err();
        assert!(err.contains("within the start-up budget"), "{err}");
        assert!(started.elapsed() < Duration::from_millis(1500), "{:?}", started.elapsed());
        drop(silent);
        assert_eq!(
            probe(addr, &token, &rx, &mut proved, within(Duration::from_secs(1))),
            Probe::Closed
        );
    }

    /// A bridge that answers but whose event never reaches this process is
    /// another app's: an exact port fails, rather than waiting out the budget.
    #[test]
    fn another_apps_bridge_on_an_exact_port_fails_fast() {
        let (_tx, rx) = std::sync::mpsc::channel();
        let listener = TcpListener::bind((LO, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        Bridge::new(None).serve(listener);
        let started = Instant::now();
        let err =
            verify(LO, Port::Exact(port), &test_token(), &rx, within(Duration::from_secs(30)))
                .unwrap_err();
        assert!(err.contains("served by another process"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    /// An event slower than one probe's wait on the right exact port is not
    /// read as another owner: the probe is retried within the budget.
    #[test]
    fn a_slow_event_on_the_right_exact_port_still_verifies() {
        let (tx, rx) = std::sync::mpsc::channel();
        let listener = TcpListener::bind((LO, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        Bridge { delay: Duration::from_millis(2500), reply: false, ..Bridge::ours(tx) }
            .serve(listener);
        let token = test_token();
        assert_eq!(
            verify(LO, Port::Exact(port), &token, &rx, within(Duration::from_secs(15))),
            Ok(port)
        );
    }

    /// A scan skips a port held by something else and proves the one this
    /// process serves; an exact port proves only itself.
    #[test]
    fn verify_finds_the_port_this_process_serves() {
        let (tx, rx) = std::sync::mpsc::channel();
        let (other, ours) = adjacent();
        let base = other.local_addr().unwrap().port();
        let served = ours.local_addr().unwrap().port();
        Bridge::ours(tx).serve(ours);
        let token = test_token();
        let budget = Duration::from_secs(10);
        assert_eq!(verify(LO, Port::Scan(base), &token, &rx, within(budget)), Ok(served));
        assert_eq!(verify(LO, Port::Exact(served), &token, &rx, within(budget)), Ok(served));
        drop(other);
    }

    /// One budget covers connect, handshake and event: an unresponsive
    /// listener ahead of the right port cannot stretch a short budget, and a
    /// proof that would land after it is not returned.
    #[test]
    fn an_unresponsive_port_ahead_cannot_stretch_the_budget() {
        let (tx, rx) = std::sync::mpsc::channel();
        let (silent, ours) = adjacent();
        let base = silent.local_addr().unwrap().port();
        Bridge::ours(tx).serve(ours);
        let started = Instant::now();
        let result =
            verify(LO, Port::Scan(base), &test_token(), &rx, within(Duration::from_millis(800)));
        assert!(result.is_err(), "the silent port spends the budget: {result:?}");
        assert!(started.elapsed() < Duration::from_millis(1300), "{:?}", started.elapsed());
        drop(silent);
    }

    /// Publication stages in its own new file and leaves siblings alone.
    #[test]
    fn publish_leaves_sibling_files_alone() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("app.json");
        for sibling in ["app.tmp", "app.ready"] {
            std::fs::write(dir.path().join(sibling), sibling).unwrap();
        }
        let later = within(Duration::from_secs(30));
        publish(&target, "one\n", later).unwrap();
        publish(&target, "two\n", later).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "two\n");
        for sibling in ["app.tmp", "app.ready"] {
            assert_eq!(std::fs::read_to_string(dir.path().join(sibling)).unwrap(), sibling);
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3, "no staging file left");
    }

    fn write_handoff(path: &std::path::Path, port: u16, token: &str, pid: u32) {
        let body = serde_json::json!({
            "endpoint": format!("ws://127.0.0.1:{port}"), "port": port, "token": token, "pid": pid,
        });
        publish(path, &body.to_string(), within(Duration::from_secs(30))).unwrap();
    }

    /// A driver never accepts an earlier launch's hand-off, even one whose
    /// endpoint still answers, and refuses an endpoint whose app is not the
    /// hand-off's process.
    #[test]
    fn the_driver_checks_the_handoff_and_the_serving_process() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp-bridge.json");
        let (old, new) = (test_token(), test_token());
        let listener = TcpListener::bind((LO, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, _rx) = std::sync::mpsc::channel();
        Bridge { identity: Some((new.clone(), 42)), ..Bridge::ours(tx) }.serve(listener);

        // The previous launch's file is still there when the relaunch starts.
        write_handoff(&path, port, &old, 41);
        let err = connect(&path, &new, false, Duration::from_millis(500)).unwrap_err();
        assert!(err.contains("another run"), "{err}");

        // The port changed hands: the hand-off names pid 7, the app is 42.
        write_handoff(&path, port, &new, 7);
        let err = connect(&path, &new, false, Duration::from_secs(5)).unwrap_err();
        assert!(err.contains("served by another process"), "{err}");

        write_handoff(&path, port, &new, 42);
        let (_socket, handoff) = connect(&path, &new, false, Duration::from_secs(5)).unwrap();
        assert_eq!((handoff.token.as_str(), handoff.pid), (new.as_str(), 42));
        assert!(connect(&path, &new, true, Duration::from_secs(1)).is_err(), "no remote endpoint");
    }

    /// An error reply to our `emit_event` (the plugin's answer when the emit
    /// fails) is no proof of another owner: the request is retried, and the
    /// right exact port still verifies.
    #[test]
    fn an_error_reply_on_the_right_exact_port_is_retried() {
        let (tx, rx) = std::sync::mpsc::channel();
        let listener = TcpListener::bind((LO, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let bridge = Bridge::ours(tx);
        bridge.failures.store(3, Ordering::SeqCst);
        bridge.serve(listener);
        assert_eq!(
            verify(LO, Port::Exact(port), &test_token(), &rx, within(Duration::from_secs(15))),
            Ok(port)
        );
    }

    /// A bridge on `port` that answers the driver's challenge as pid 42, after
    /// a handshake trickled out `per_chunk` apart and an `identity_delay`.
    fn slow_driver_target(
        per_chunk: Duration,
        identity_delay: Duration,
    ) -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        let token = test_token();
        let listener = TcpListener::bind((LO, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, _rx) = std::sync::mpsc::channel();
        Bridge {
            identity: Some((token.clone(), 42)),
            identity_delay,
            per_chunk,
            ..Bridge::ours(tx)
        }
        .serve(listener);
        write_handoff(&dir.path().join("mcp-bridge.json"), port, &token, 42);
        (dir, token)
    }

    /// The driver's deadline bounds the whole handshake, not each read: a
    /// handshake trickled out over seconds fails at the deadline.
    #[test]
    fn a_slow_handshake_cannot_stretch_the_drivers_deadline() {
        let (dir, token) = slow_driver_target(Duration::from_millis(60), Duration::ZERO);
        let started = Instant::now();
        let path = dir.path().join("mcp-bridge.json");
        let err = connect(&path, &token, false, Duration::from_secs(1)).unwrap_err();
        assert!(err.contains("start-up budget spent"), "{err}");
        assert!(started.elapsed() < Duration::from_millis(1500), "{:?}", started.elapsed());
    }

    /// An identity answer that arrives after the deadline is refused, even
    /// when it is the right one.
    #[test]
    fn a_late_identity_is_refused() {
        let (dir, token) =
            slow_driver_target(Duration::from_millis(15), Duration::from_millis(900));
        let started = Instant::now();
        let path = dir.path().join("mcp-bridge.json");
        let err = connect(&path, &token, false, Duration::from_secs(1)).unwrap_err();
        assert!(err.contains("no identity answer in time"), "{err}");
        assert!(started.elapsed() < Duration::from_millis(1500), "{:?}", started.elapsed());
        // With time to spare the same app is accepted.
        let (_socket, handoff) = connect(&path, &token, false, Duration::from_secs(5)).unwrap();
        assert_eq!(handoff.pid, 42);
    }

    /// A publication whose deadline passes between staging and rename writes
    /// nothing: the staged file is discarded and no hand-off appears. A late
    /// proof is not reported either.
    #[test]
    fn a_late_publication_writes_no_handoff() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("mcp-bridge.json");
        let deadline = within(Duration::from_millis(200));
        let mut staged = 0;
        let err = publish_with(&target, "late\n", deadline, || {
            staged = std::fs::read_dir(dir.path()).unwrap().count();
            std::thread::sleep(Duration::from_millis(300));
        })
        .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::TimedOut);
        assert_eq!(staged, 1, "the hand-off was staged before the deadline passed");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0, "nothing left behind");
        let spent = Instant::now();
        let addrs = Addresses { local: LO, remote: None };
        assert!(report(&addrs, 9999, &test_token(), Some(&target), spent).is_err());
        assert!(report(&addrs, 9999, &test_token(), None, spent).is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0, "nothing left behind");
    }

    /// A rename that fails after staging removes the staged file and
    /// nothing else.
    #[test]
    fn a_failed_rename_removes_only_the_staged_file() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("mcp-bridge.json");
        // A directory where the hand-off goes makes the rename fail after
        // staging; the staged file is ours and is removed.
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("keep"), "x").unwrap();
        assert!(publish(&target, "x\n", within(Duration::from_secs(5))).is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1, "only the directory");
        assert!(target.join("keep").exists());
    }

    /// A dropped connection midway through the handshake says nothing about
    /// who serves the port: the right exact port is retried and verifies.
    #[test]
    fn a_disconnect_during_the_handshake_is_retried() {
        let (tx, rx) = std::sync::mpsc::channel();
        let listener = TcpListener::bind((LO, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let bridge = Bridge::ours(tx);
        bridge.drops.store(2, Ordering::SeqCst);
        let drops = Arc::clone(&bridge.drops);
        bridge.serve(listener);
        assert_eq!(
            verify(LO, Port::Exact(port), &test_token(), &rx, within(Duration::from_secs(15))),
            Ok(port)
        );
        assert_eq!(drops.load(Ordering::SeqCst), 0, "both disconnects were seen");
    }

    /// The deadline bounds each transport read, not each message: an identity
    /// answer that trickles in across the deadline returns at the deadline.
    #[test]
    fn a_frame_trickling_past_the_deadline_cannot_stretch_it() {
        let dir = tempfile::tempdir().unwrap();
        let token = test_token();
        let listener = TcpListener::bind((LO, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, _rx) = std::sync::mpsc::channel();
        Bridge {
            identity: Some((token.clone(), 42)),
            answer_per_chunk: Duration::from_millis(40),
            ..Bridge::ours(tx)
        }
        .serve(listener);
        let path = dir.path().join("mcp-bridge.json");
        write_handoff(&path, port, &token, 42);
        let started = Instant::now();
        let err = connect(&path, &token, false, Duration::from_secs(1)).unwrap_err();
        assert!(started.elapsed() < Duration::from_millis(1400), "{:?}: {err}", started.elapsed());
    }
}

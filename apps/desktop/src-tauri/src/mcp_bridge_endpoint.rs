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
//! ([`HANDOFF_ENV`]) with the run's token ([`TOKEN_ENV`]). A driver connects
//! only to an endpoint whose hand-off token matches the one it set. If no port
//! proves ours within [`READY_TIMEOUT`], or an exact port is served by another
//! process, the app exits nonzero.
//!
//! shortcut: verify after the plugin binds. An upstream strict-bind option (or
//! a builder that takes a bound listener) would allow bind-once; drop the scan
//! here when one ships.

use std::net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream};
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use tauri::Listener;

/// Base port, or `auto`, for the bridge.
pub const PORT_ENV: &str = "PV_MCP_BRIDGE_PORT";
/// The run's token; the hand-off file echoes it. A random one when unset.
pub const TOKEN_ENV: &str = "PV_MCP_BRIDGE_TOKEN";
/// Where the verified endpoint is written, as JSON.
pub const HANDOFF_ENV: &str = "PV_MCP_BRIDGE_HANDOFF";
/// The plugin's own default base port.
pub const PLUGIN_DEFAULT_PORT: u16 = 9223;
/// How long the plugin has to serve a port this run can prove.
pub const READY_TIMEOUT: Duration = Duration::from_secs(60);

const PROBE_EVENT: &str = "pv-mcp-bridge-endpoint-probe";
/// Ports the plugin scans from its base (`discovery.rs`).
const SCAN_WIDTH: u16 = 100;
/// A base this high still fits the plugin's scan below 65535.
const PORTS: RangeInclusive<u16> = 1024..=65435;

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

/// The plugin that proves and reports the bridge endpoint. Register it after
/// the bridge plugin. `probe` is where to connect (loopback for an
/// unspecified bind); `bind` is the address reported.
#[must_use]
pub fn plugin<R: tauri::Runtime>(
    probe: Ipv4Addr,
    bind: String,
    port: Port,
) -> tauri::plugin::TauriPlugin<R> {
    tauri::plugin::Builder::<R, ()>::new("pv-mcp-bridge-endpoint")
        .setup(move |app, _api| {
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
            app.listen_any(PROBE_EVENT, move |event| {
                let _ = tx.send(event.payload().to_owned());
            });
            std::thread::Builder::new().name("mcp-bridge-endpoint".into()).spawn(move || {
                let result = verify(probe, port, &token, &rx, READY_TIMEOUT)
                    .and_then(|served| report(&bind, served, &token, handoff.as_deref()));
                if let Err(error) = result {
                    tracing::error!(%error, "MCP bridge endpoint not verified; exiting");
                    std::process::exit(1);
                }
            })?;
            Ok(())
        })
        .build()
}

#[derive(Debug, PartialEq, Eq)]
enum Probe {
    /// This process received the nonce sent there.
    Ours,
    /// Something accepted the connection but is not this run's bridge.
    Other,
    /// Nothing listens there yet.
    Closed,
}

/// Probe the candidate ports until one proves ours.
fn verify(
    probe_ip: Ipv4Addr,
    port: Port,
    token: &str,
    rx: &Receiver<String>,
    timeout: Duration,
) -> Result<u16, String> {
    let deadline = Instant::now() + timeout;
    loop {
        for candidate in port.candidates() {
            match probe(SocketAddrV4::new(probe_ip, candidate), &format!("{token}:{candidate}"), rx)
            {
                Probe::Ours => return Ok(candidate),
                Probe::Other if matches!(port, Port::Exact(_)) => {
                    return Err(format!(
                        "{PORT_ENV}={candidate} is served by another process, not this run's bridge"
                    ));
                }
                Probe::Other | Probe::Closed => {}
            }
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "no port in {:?} served this run's bridge within {timeout:?}",
                port.candidates()
            ));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn probe(addr: SocketAddrV4, nonce: &str, rx: &Receiver<String>) -> Probe {
    use tungstenite::Message;

    let Ok(stream) = TcpStream::connect_timeout(&addr.into(), Duration::from_millis(300)) else {
        return Probe::Closed;
    };
    let io_timeout = Some(Duration::from_secs(2));
    if stream.set_read_timeout(io_timeout).and(stream.set_write_timeout(io_timeout)).is_err() {
        return Probe::Other;
    }
    let Ok((mut socket, _)) = tungstenite::client(format!("ws://{addr}/"), stream) else {
        return Probe::Other;
    };
    while rx.try_recv().is_ok() {}
    let request = serde_json::json!({
        "id": "pv-endpoint-probe",
        "command": "invoke_tauri",
        "args": {
            "command": "plugin:mcp-bridge|emit_event",
            "args": { "eventName": PROBE_EVENT, "payload": nonce },
        },
    });
    let mut verdict = Probe::Other;
    if socket.send(Message::text(request.to_string())).is_ok() {
        let until = Instant::now() + Duration::from_secs(2);
        while let Some(left) = until.checked_duration_since(Instant::now()) {
            match rx.recv_timeout(left) {
                Ok(payload)
                    if serde_json::from_str::<String>(&payload).is_ok_and(|got| got == nonce) =>
                {
                    verdict = Probe::Ours;
                    break;
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
    }
    let _ = socket.close(None);
    verdict
}

/// Log the verified endpoint and write the hand-off file.
fn report(bind: &str, port: u16, token: &str, handoff: Option<&Path>) -> Result<(), String> {
    let endpoint = format!("ws://{bind}:{port}");
    if let Some(path) = handoff {
        let body = serde_json::json!({
            "endpoint": endpoint,
            "port": port,
            "token": token,
            "pid": std::process::id(),
        });
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, format!("{body}\n"))
            .and_then(|()| std::fs::rename(&tmp, path))
            .map_err(|err| format!("{HANDOFF_ENV}={}: {err}", path.display()))?;
    }
    tracing::info!(%endpoint, "MCP bridge ready: this process serves it");
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::net::{Ipv4Addr, SocketAddrV4, TcpListener};
    use std::time::Duration;

    use super::{probe, requested_port, verify, Port, Probe, PLUGIN_DEFAULT_PORT};

    const LO: Ipv4Addr = Ipv4Addr::LOCALHOST;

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
        drop(held);
        assert_eq!(requested_port(Some(&a.to_string()), LO), Ok(Port::Exact(a)));
    }

    /// A port held by something that is not this run's bridge never proves
    /// ours: an exact port fails at once, and a free one is only `Closed`.
    #[test]
    fn a_port_this_process_does_not_serve_never_verifies() {
        let (_tx, rx) = std::sync::mpsc::channel();
        let token = test_token();
        let nonce = format!("{token}:1");
        let held = TcpListener::bind((LO, 0)).unwrap();
        let port = held.local_addr().unwrap().port();
        assert_eq!(probe(SocketAddrV4::new(LO, port), &nonce, &rx), Probe::Other);
        let err = verify(LO, Port::Exact(port), &token, &rx, Duration::from_secs(5)).unwrap_err();
        assert!(err.contains("served by another process"), "{err}");
        drop(held);
        assert_eq!(probe(SocketAddrV4::new(LO, port), &nonce, &rx), Probe::Closed);
        assert!(verify(LO, Port::Exact(port), &token, &rx, Duration::ZERO).is_err());
    }

    /// A fresh run token, as `plugin` makes one when none is set.
    fn test_token() -> String {
        uuid::Uuid::new_v4().to_string()
    }

    /// A stand-in bridge on `listener`: each `emit_event` payload it receives
    /// goes to `tx`, as the real plugin's event reaches this process's listener.
    fn fake_bridge(listener: TcpListener, tx: std::sync::mpsc::Sender<String>) {
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let Ok(mut socket) = tungstenite::accept(stream) else { continue };
                if let Ok(message) = socket.read() {
                    let request: serde_json::Value =
                        serde_json::from_str(message.to_text().unwrap()).unwrap();
                    let payload = &request["args"]["args"]["payload"];
                    tx.send(payload.to_string()).unwrap();
                }
            }
        });
    }

    /// A scan skips a port held by something else and proves the one this
    /// process serves; an exact port proves only itself.
    #[test]
    fn verify_finds_the_port_this_process_serves() {
        let (tx, rx) = std::sync::mpsc::channel();
        let (other, ours) = loop {
            let other = TcpListener::bind((LO, 0)).unwrap();
            let base = other.local_addr().unwrap().port();
            if let Ok(ours) = TcpListener::bind((LO, base + 1)) {
                break (other, ours);
            }
        };
        let base = other.local_addr().unwrap().port();
        fake_bridge(ours, tx);
        let timeout = Duration::from_secs(10);
        let token = test_token();
        assert_eq!(verify(LO, Port::Scan(base), &token, &rx, timeout), Ok(base + 1));
        assert_eq!(verify(LO, Port::Exact(base + 1), &token, &rx, timeout), Ok(base + 1));
        drop(other);
    }
}

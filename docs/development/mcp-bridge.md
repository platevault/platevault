# MCP bridge

The MCP bridge is a WebSocket server inside the desktop app that lets an agent
drive the running UI. `@hypothesi/tauri-mcp-server` connects to it and exposes
tool calls such as `driver_session` and `webview_execute_js`, which is how
automated journeys and manual validation sessions click through the real app
against a real backend. It scans for a port from 9223 up; the port it serves
is the one in its hand-off file, not the default (see below).

The bridge is compiled only into a build with `--features dev-tools`. Release
binaries omit that feature, so `tauri-plugin-mcp-bridge` is not linked and the
code is absent rather than switched off. `scripts/check-dev-surface-absent.sh`
fails when a default-feature build resolves the plugin crate or a shipped
capability file grants one of its permissions.

## Turning it on

| Variable | Default | Effect |
|---|---|---|
| `PV_MCP_BRIDGE_ENABLE` | unset | `1` starts the bridge. Every other value, including `0`, `true`, and empty, leaves the port closed. |
| `PV_MCP_BRIDGE_BIND` | `127.0.0.1` | IPv4 address to bind, or `localhost` for loopback. No other name is accepted: start-up looks up no host names. The plugin, port check and probe share that address. Blank falls back to the default. |
| `PV_MCP_BRIDGE_PORT` | plugin default (9223) | Both shells. `auto` scans from a free port picked for this run, so concurrent runs start apart. A number is exact: it must be free on the listen address at start-up, and if another process serves it the app exits nonzero instead of falling back. |
| `PV_MCP_BRIDGE_TOKEN` | random | Token echoed in the hand-off file. Set a new one for every launch. |
| `PV_MCP_BRIDGE_HANDOFF` | unset | File the app writes once it has proved which port it serves: `{"endpoint", "remote_endpoint"?, "port", "token", "pid"}`. `endpoint` is for a driver on the same host (loopback when the bind is `0.0.0.0`). Written to a new staging file in the same directory, then renamed into place. |
| `PV_MCP_BRIDGE_PUBLISH_HOST` | unset | IP address (IPv4 or IPv6) a driver on another machine reaches this one by (the Windows host's address as WSL sees it under NAT networking). Published as `remote_endpoint` with the verified port. Needs a bind off loopback; a specific non-loopback bind is its own remote host. |

The plugin has no strict-bind option and accepts no listener, so the app
cannot bind once. After the plugin starts, the app sends each port it may serve
an `emit_event` with a per-run nonce; only the process serving that port
receives it. That port is the one logged (`MCP bridge ready`) and written to the
hand-off file. One 60 s budget bounds every connect, handshake and event wait.
Every socket read and write is bounded by the time left, so a slow peer
cannot stretch it. A proof that would land after it is not published, and the
app exits nonzero. A connection that drops before the upgrade answer is
complete is retried; only a complete refusal counts as another server.

A driver (`desktop_shell::mcp_bridge_endpoint::connect`) waits for a hand-off
whose `token` is the one it set for this launch, so an earlier launch's file is
never taken. It connects to an IP address or `localhost` only, so no name
lookup can outlast its deadline. Before it sends a command it asks the app on
that same connection for its token and pid (an `emit_event` challenge, answered on the
`element_pointed` broadcast) and refuses an endpoint whose app is not the
hand-off's process. The E2E harness gives every spawn a new token and hand-off
path, and each run its own catalog (`PV_LIBRARY_DATA_DIR`) and data directories.

A `dev-tools` build started without `PV_MCP_BRIDGE_ENABLE=1` does not open the
port, and logs `MCP bridge not started`.

```sh
cd apps/desktop
PV_MCP_BRIDGE_ENABLE=1 pnpm tauri dev --config src-tauri/tauri.dev.conf.json --features dev-tools
```

The `tauri.dev.conf.json` overlay also enables `withGlobalTauri`, which
`webview_execute_js` needs to reach command handlers.

### Build the binary without the Tauri CLI

`generate_context!` compiles `withGlobalTauri` in rather than reading it at
startup: it embeds the global API script only when the config it sees has the
flag set (`tauri-codegen/src/context.rs`, `config.app.with_global_tauri`). That
config comes from three places:

- `apps/desktop/src-tauri/tauri.conf.json`
- the per-platform overlays, such as `tauri.windows.conf.json`
- the `TAURI_CONFIG` environment variable, merged over both

`tauri.dev.conf.json` is none of those. The `--config` flag of the Tauri CLI is
what puts its contents into `TAURI_CONFIG`.

So a plain `cargo build -p desktop_shell --features dev-tools` produces a binary
with **no** `window.__TAURI__`. The bridge still starts and still answers
`get_window_info`, but every `webview_execute_js` call times out, because the
result-return the plugin injects goes through `window.__TAURI__`. Merge the
overlay explicitly to get a drivable binary:

```sh
cd apps/desktop/src-tauri
TAURI_CONFIG="$(cat tauri.dev.conf.json)" \
  cargo build -p desktop_shell --features dev-tools
```

```powershell
cd apps\desktop\src-tauri
$env:TAURI_CONFIG = Get-Content -Raw tauri.dev.conf.json
cargo build -p desktop_shell --features dev-tools
```

`TAURI_CONFIG` is a `rerun-if-env-changed` input, so switching it in or out
rebuilds `desktop_shell` rather than reusing the previous binary. Before you
launch, confirm that the build picked the overlay up. The global API script is a
literal in the binary:

```sh
grep -ac __TAURI_IIFE__ target/debug/desktop_shell   # 1 with the overlay, 0 without
```

A debug binary loads the UI from `devUrl` (`http://localhost:5173`), so Vite must
stay up for as long as the app does. On Windows, `Start-Process` over SSH reaps
both Vite and the app when the SSH session closes, so launch each under
`schtasks` or another session-persistent launcher.

### Windows host, WSL client

`scripts\win-native-dev.ps1 -McpBridge` launches the same overlay and sets the
variable:

```powershell
cd C:\dev\astro-plan
.\scripts\win-native-dev.ps1 -McpBridge
```

Under mirrored WSL networking, `localhost` inside WSL reaches Windows loopback,
so the default bind is enough and the client connects to the hand-off's
`endpoint`. Under NAT networking the client reaches the host through the gateway
address, which a loopback-bound socket does not accept, so the bind has to widen
and the app has to publish that address:

```powershell
$env:PV_MCP_BRIDGE_PUBLISH_HOST = '<Windows host address as WSL sees it>'
.\scripts\win-native-dev.ps1 -McpBridge -McpBridgeBind 0.0.0.0
```

The client then connects to the hand-off's `remote_endpoint`. The port is the
verified one in the hand-off, never 9223 or the plugin's start-up log.

## What binding off loopback exposes

The bridge has no authentication, and `webview_execute_js` reaches every command
handler through `window.__TAURI__.core.invoke`. Anything that can open a socket
to the bind address therefore has full control of the app and of every library
the app can write to. `0.0.0.0` accepts connections from every host that can
route to the machine, so on a shared or untrusted network that is the whole
network.

Pick the narrowest address the client can actually reach, and prefer switching
WSL to mirrored networking over widening the bind. The startup log records the
address, and warns rather than informs when it is not loopback.

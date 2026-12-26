# crates/e2e-tests — spec 037 Layer-2 real-UI E2E

Thirtyfour + cargo-nextest end-to-end tests for the Astro Library Manager
desktop app.

## Status

**Real journeys, wired against the real app (spec 037 WP-C).**

Every journey here launches the real app + real SQLite + real filesystem and
drives or reads the real UI (`tests/*.rs`, one binary per file). All are
`#[ignore]`d in-source purely so the Layer-1 `cargo test --workspace` job
(ci.yml) — which has no `tauri-webdriver` CLI, no e2e-feature app build, and
no served frontend — skips them; the e2e workflow opts back in with
`--run-ignored all`. See each journey's doc comment for exactly which real
commands and UI surfaces it exercises and why.

A journey that reads no DOM does not belong here: it pays for a full app boot
to prove only backend behaviour. The five IPC-only journeys that used to live
in `tests/journeys.rs` and `tests/archive_journeys.rs` moved to
`apps/desktop/src-tauri/tests/backend_journeys.rs` (#1227), which calls the
same commands against a real backend without a webview;
`plan_review_apply_with_audit` was deleted because
`inbox_ui_journeys.rs::inbox_ui_confirm_does_not_move_then_apply_moves_to_shown_destination`
drives the same chain through the UI.

Cannot run in the WSL dev sandbox (no webview/display) — CI (`e2e.yml`, 3-OS
matrix) is the first real verification point; iterate there.

## How to run

```sh
cargo nextest run -p e2e_tests --profile e2e --run-ignored all
```

## Mechanism

- `desktop_shell` is built with `cargo build -p desktop_shell --features e2e`,
  which compiles in `tauri-plugin-webdriver` (Choochmeque) — an embedded W3C
  WebDriver server listening on `127.0.0.1:4445`. Release builds omit the
  `e2e` feature so the automation surface is never present (Constitution
  Principle V).
- The `tauri-webdriver` CLI (`cargo install tauri-webdriver --locked`) proxies
  `127.0.0.1:4444` to the embedded plugin server on `:4445`, and manages the
  target app's process lifecycle via the `tauri:options` capability — it does
  **not** take the app binary as a CLI argument.
- thirtyfour (this crate's W3C client) connects to the CLI on `:4444` and
  sends `tauri:options.application` = the built `desktop_shell` binary path in
  the New Session capabilities. No `browserName` is set.
- The app loads its own frontend from the Tauri `devUrl` (`$PV_DEV_URL`, else
  `build.devUrl`) automatically on launch; the harness does not call
  `driver.goto(...)` after connecting.
- `window.__PV_E2E__.invoke(...)` is the real-IPC invoke bridge exposed by
  the frontend when built with `VITE_E2E=1` (`apps/desktop/src/main.tsx`).

This mirrors `.github/workflows/e2e.yml` (see `specs/037-e2e-integration-testing/research.md`
D10 and `quickstart.md`).

## Prerequisites

- **tauri-webdriver** installed and on `$PATH`
  (`cargo install tauri-webdriver --locked`).
- The `desktop_shell` binary must be **built with the `e2e` feature**:
  `cargo build -p desktop_shell --features e2e`. Override the binary the
  harness launches with `PV_E2E_APP_BIN=/path/to/binary`.
- Vite dev server / `vite preview` running on the port the app loads its
  frontend from: `build.devUrl` in `apps/desktop/src-tauri/tauri.conf.json`,
  or the `PV_DEV_URL` you export. `PV_DEV_URL` is read by the app binary and by
  this harness, so exporting one value moves both. Concurrent lanes on one host
  MUST each export a distinct `PV_DEV_URL`; otherwise the second lane's app
  loads the first lane's frontend build (issue #1409). Serve with:
  - `VITE_USE_MOCKS=false` — real backend.
  - `VITE_E2E=1` — exposes the `window.__PV_E2E__` invoke bridge.

## Running journeys on demand (CI)

`.github/workflows/journeys.yml` is dispatch-only (no required check). Give it
journey ids (`J23,J38`) or `auto`, which maps the diff against `main` to the
journeys whose `journey.md` names a changed path. It runs the rebuilt-frontend
tests below on Linux, and on macOS best effort when `macos` is ticked. The
report is a PASS/FAIL row per test in the job summary, plus the JUnit file.

A journey is runnable there when a test names it: put `J<nn>` in the file's
`//!` header to map the whole binary, or in a test's `///` doc comment to map
that test. Only files that read `PV_E2E_WINDOW_LABEL` count (the rebuilt
shell). Selection logic: `scripts/ci/select-journeys.py`, tests:
`bash scripts/ci/test-select-journeys.sh`.

## The rebuilt library shell

`platevault-library` (frontend `apps/desktop-ui`) opens a window labelled
`library`, not `main`, and has no `window.__PV_E2E__` bridge. Run it with:

```sh
PV_E2E_APP_BIN=target/debug/platevault-library PV_E2E_WINDOW_LABEL=library \
  PV_DEV_URL=http://127.0.0.1:5180 PV_LIBRARY_FRONTEND_URL=http://127.0.0.1:5180 \
  cargo nextest run -p e2e_tests --profile e2e --run-ignored all -E 'binary(library_shell_harness)'
```

`tests/common/library.rs` holds what such a journey needs: `ipc` (real IPC
through `__TAURI_INTERNALS__`), `press` (keys; the WebDriver plugin drops
Home, End, Page Up/Down and F10 and sends untrusted events. Under an X
display with `xdotool` on `PATH`, as in `fleet-desktop-test`, those and Tab,
Enter, Space and Escape go through the X server as trusted events; without
it they are dispatched as script events), `register_and_scan`, and
`seed_ngc7000_project` (the J38/J42 `NGC 7000 HOO` Project, with each
session's Review finished so Add to Project admits it).
`E2eApp::relaunch_keeping_user_data` keeps the catalog and settings store
across a quit; `relaunch` keeps only webview storage.

**Volume identity.** The library refuses a location whose volume it cannot
identify (`identity_conflict`, "volume identity is unqualified"). On Linux the
identity is the filesystem UUID under `/dev/disk/by-uuid`, which the
`fleet-desktop-test` container does not have. `common::library::fixture_dir`
returns a scratch folder for a journey's fixtures and, where that directory is
missing, names the folder a volume in the table below, so no bind mount of
`/dev/disk` is needed. `PV_E2E_FIXTURE_DIR` still picks the parent folder.

**Named volumes and eject.** The `e2e` build also reads a volume table from the
file `PV_E2E_VOLUMES`, which the harness points at its instance directory.
`VolumeTable::of(&app).add(root, id, removable, device)` (in
`tests/common/library.rs`) makes each root read as its own volume with a stable
id, so a second or third volume (`Card-2`, `Spare`, `Cold-1`) needs no disk,
and a removable one with `device` true is listed under Import's removable
devices. `eject(root)` renames the folder away and `mount(root)` renames it
back; the availability check (every 30 s) and the device poll (every 2 s) see
what they see for a real eject. Without the file the build probes the host's
disks as before. Linux, and the library scan and Import there, are covered.
macOS and Windows read a held file's volume from its own handle, which the
table does not reach (`inventory/e2e_volumes.rs`). The `real_volume_*` tests
stay the check on the real probe.

**Named volumes and eject.** The `e2e` build also reads a volume table from the
file `PV_E2E_VOLUMES`, which the harness points at its instance directory.
`VolumeTable::of(&app).add(root, id, removable, device)` (in
`tests/common/library.rs`) makes each root read as its own volume with a stable
id, so a second or third volume (`Card-2`, `Spare`, `Cold-1`) needs no disk,
and a removable one with `device` true is listed under Import's removable
devices. `eject(root)` renames the folder away and `mount(root)` renames it
back; the availability check (every 30 s) and the device poll (every 2 s) see
what they see for a real eject. Without the file the build probes the host's
disks as before. Linux, and the library scan and Import there, are covered.
macOS and Windows read a held file's volume from its own handle, which the
table does not reach (`inventory/e2e_volumes.rs`). The `real_volume_*` tests
stay the check on the real probe.

## Running two lanes at once

`task e2e-dev-url` prints a `PV_DEV_URL` whose port is derived from the
checkout path: stable per worktree, distinct between worktrees. Export it in
both halves of the run:

```bash
export PV_DEV_URL="$(task e2e-dev-url)"
VITE_E2E=1 VITE_USE_MOCKS=false pnpm --filter @astro-plan/desktop preview \
  --port "${PV_DEV_URL##*:}" --strictPort &
cargo nextest run -p e2e_tests --profile e2e --run-ignored all
```

`--strictPort` exits 1 when the port is taken. Without it `vite preview` falls
back to another port, the app keeps loading `PV_DEV_URL`, and the failure looks
like a broken journey.

## Notes

- Old per-OS driver checks (`WebKitWebDriver`/`msedgedriver`) are obsolete —
  `tauri-plugin-webdriver` replaces them on every OS (research D10). The
  harness's `preflight()` only checks for the `tauri-webdriver` CLI and the
  built `desktop_shell` binary.
- Each nextest test process gets its own isolated `tauri-webdriver` proxy
  port, native plugin port, app-data/config dir, and SQLite DB file
  (`tests/common/mod.rs::InstanceEnv`), lazily allocated once per process and
  reused across `launch()`/`relaunch()` calls within that test. `PV_DB_URL`
  is set internally per instance and no longer read from the ambient
  environment — nothing to configure. Each instance also gets its own
  `PV_E2E_INSTANCE_ID`, whose presence tells `apps/desktop/src-tauri/src/lib.rs`
  to skip the single-instance plugin entirely so concurrently-launched
  `desktop_shell` processes no longer collide on Tauri's default
  identifier-derived identity. The plugin's per-instance override exists only
  on Linux (`dbus_id`) — not Windows (named mutex) or macOS — so skipping is
  the only cross-platform fix; no journey exercises single-instance behaviour.
  It is a no-op outside e2e (real users never set this env var, so the guard
  stays active). Together this lets `test-threads` in the `e2e` nextest profile
  exceed 1 without journeys racing each other; see `.config/nextest.toml`
  for the current value and its rationale.

// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Process-scoped boot infrastructure: pre-warmed cache, isolated instance
//! environment, ephemeral port allocation, and the shared timeout constants.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use anyhow::{Context, Result};
use simbad_resolver::Cache as _;

/// Pre-warmed resolve cache file, built once per process from the stripped
/// E2E seed (~200 entries). Copied into each [`InstanceEnv`]'s appdata dir
/// before launch so the app's `warm_bundled_on_first_run` sentinel check
/// immediately no-ops (~150ms) instead of warming the full 13k-row bundled
/// seed (~2-14s depending on platform/build profile).
///
/// The file is a real `simbad-cache.redb` produced by the same
/// `targeting_resolver::seed::warm_cache` + sentinel write the app uses —
/// byte-for-byte compatible with the production open path.
pub(super) struct PrewarmedCache {
    /// Temp dir keeping the pre-warmed file alive for the process lifetime.
    pub(super) _dir: tempfile::TempDir,
    /// Absolute path to the pre-warmed `.redb` file.
    pub(super) path: PathBuf,
}

impl PrewarmedCache {
    /// Build a pre-warmed resolve cache from the stripped E2E seed.
    ///
    /// Spawns a dedicated OS thread so the inner `block_on` never races with
    /// the ambient tokio runtime that `#[tokio::test]` E2E tests run under
    /// (calling `block_on` from inside an async context panics).
    pub(super) fn build() -> Result<Self> {
        let dir = tempfile::tempdir().context("failed to create pre-warm temp dir")?;
        let path = dir.path().join("simbad-cache.redb");

        let path_clone = path.clone();
        std::thread::spawn(move || -> Result<()> {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .context("failed to build tokio runtime for pre-warm")?;

            rt.block_on(async {
                let resolve_cache = targeting_resolver::simbad::ResolveCache::open(&path_clone)
                    .context("failed to open pre-warm redb file")?;
                let cache = resolve_cache.cache();
                let namespace = simbad_resolver::identity::namespace("astro-plan.targets");

                let seed = targeting_resolver::seed::bundled_e2e()
                    .context("failed to parse e2e seed asset")?;
                targeting_resolver::seed::warm_cache(&cache, &seed, &namespace)
                    .await
                    .context("failed to warm e2e seed into pre-warm cache")?;

                // Write the sentinel so `warm_bundled_on_first_run` skips the
                // full seed load. Uses the FULL seed's `generated_at` as the
                // version key (what the app's sentinel check compares against).
                let full_seed = targeting_resolver::seed::bundled()
                    .context("failed to parse full bundled seed for sentinel")?;
                let sentinel = simbad_resolver::ResolvedIdentity {
                    simbad_oid: Some(-1),
                    primary_designation: "\u{2205} ALM SEED WARM SENTINEL".to_owned(),
                    common_name: Some(full_seed.generated_at.clone()),
                    object_type: simbad_resolver::ObjectType::Other,
                    otype_raw: String::new(),
                    galdim_majaxis_arcmin: None,
                    galdim_minaxis_arcmin: None,
                    galdim_angle_deg: None,
                    ra_deg: 0.0,
                    dec_deg: 0.0,
                    v_mag: None,
                    aliases: vec![simbad_resolver::ResolvedAlias::new(
                        "\u{2205} ALM SEED WARM SENTINEL",
                        simbad_resolver::AliasKind::Designation,
                    )],
                    source: simbad_resolver::TargetSource::Seed,
                };
                cache
                    .upsert(&sentinel, &namespace)
                    .await
                    .context("failed to write pre-warm sentinel")?;

                resolve_cache.flush().await.context("failed to flush pre-warm cache")?;
                anyhow::Ok(())
            })
        })
        .join()
        .map_err(|_| anyhow::anyhow!("pre-warm thread panicked"))??;

        Ok(Self { _dir: dir, path })
    }
}

/// Process-wide pre-warmed cache singleton.
pub(super) fn prewarmed_cache() -> &'static PrewarmedCache {
    static CACHE: OnceLock<PrewarmedCache> = OnceLock::new();
    CACHE.get_or_init(|| {
        PrewarmedCache::build().expect("failed to build the pre-warmed resolve cache for E2E boot")
    })
}

/// Per-launch-attempt isolated E2E instance environment: an isolated
/// app-data/app-config/DB root — so concurrent `cargo-nextest` PROCESSES
/// (`test-threads > 1`; nextest gives each `#[test]` its own OS process, so
/// there is no in-process races to guard, only cross-process port/file
/// collisions) never share a SQLite file or webview profile.
///
/// Every launch attempt, and every relaunch, gets a new one ([`Profiles`]):
/// an app that may still run keeps its profile to itself, and a restart
/// that preserves webview storage copies it from the previous profile once
/// that app is confirmed gone.
///
/// Ports are intentionally NOT stored here; they are picked fresh on every
/// [`E2eApp::launch_with`] call (see [`pick_port_pair`]) so that a relaunch
/// never reuses a port that was freed by the preceding shutdown and may have
/// been grabbed by another process in the interim.
pub(super) struct InstanceEnv {
    /// Kept alive for the process lifetime so the paths derived from it stay
    /// valid; never read directly.
    pub(super) _root: tempfile::TempDir,
    /// Env vars to set (and transitively propagate through the
    /// `tauri-webdriver` CLI, which does not `env_clear()` its spawned
    /// `desktop_shell` child) so the app resolves its `app_data_dir`/
    /// `app_config_dir` (and, on Windows, `app_local_data_dir`) under this
    /// instance's isolated root instead of the shared real OS profile.
    pub(super) vars: Vec<(&'static str, String)>,
    /// Isolated SQLite file this instance's app connects to (`PV_DB_URL`).
    pub(super) db_path: PathBuf,
}

impl InstanceEnv {
    pub(super) fn new() -> Result<Self> {
        let env = Self::isolated()?;
        // Pre-warm: copy the once-per-process warmed resolve cache into this
        // instance's appdata dir so the app's `warm_bundled_on_first_run`
        // finds the sentinel and skips the full 13k-row seed load entirely.
        let dest = env._root.path().join("appdata").join("simbad-cache.redb");
        std::fs::copy(&prewarmed_cache().path, &dest).with_context(|| {
            format!(
                "failed to copy pre-warmed cache {} -> {}",
                prewarmed_cache().path.display(),
                dest.display()
            )
        })?;
        Ok(env)
    }

    /// A new isolated root and the environment that points the app at it,
    /// without the pre-warmed cache ([`Self::new`] adds that).
    pub(super) fn isolated() -> Result<Self> {
        let root = tempfile::tempdir().context("failed to create isolated E2E instance dir")?;
        let db_path = root.path().join("e2e-test.db");
        let appdata = root.path().join("appdata");
        std::fs::create_dir_all(&appdata).context("failed to create instance appdata dir")?;

        // Issue #1204: the per-OS location vars below are honoured on Linux
        // (`XDG_*`) and macOS (`HOME`), and silently ignored on Windows —
        // Tauri resolves app dirs through `dirs`, which calls
        // `SHGetKnownFolderPath`, and the Known Folder API reads the user's
        // shell profile rather than `APPDATA`/`LOCALAPPDATA`. So on Windows
        // every concurrent instance shared one real app-data root however
        // these were set, colliding over `simbad-cache.redb` and — fatally —
        // over the WebView2 user-data folder.
        //
        // `PV_DATA_DIR` is an explicit override the app itself honours
        // (`desktop_shell::data_dir`), so isolation no longer depends on the
        // OS agreeing to be redirected. The per-OS vars stay: they still
        // place `app_config_dir` (window-state) under this root on Linux and
        // macOS, which `PV_DATA_DIR` does not cover.
        let mut vars: Vec<(&'static str, String)> =
            vec![("PV_DATA_DIR", appdata.display().to_string())];
        // Astro-plan-02vf: the library catalog is per run too; a shared one
        // would refuse the second app (one owner per catalog). The dev MCP
        // bridge scans from a free port per run. Its token and hand-off file
        // are NOT here: they are fresh for every spawn ([`BridgeRun`]), so a
        // relaunch can never read an earlier launch's file as its own.
        vars.extend([
            ("PV_LIBRARY_DATA_DIR", root.path().join("library").display().to_string()),
            ("PV_MCP_BRIDGE_PORT", "auto".to_owned()),
        ]);
        vars.extend(if cfg!(target_os = "windows") {
            vec![
                ("APPDATA", root.path().join("appdata").display().to_string()),
                ("LOCALAPPDATA", root.path().join("localappdata").display().to_string()),
                // The other half of #1204, and the fatal half: concurrent
                // instances shared ONE WebView2 user-data folder, so the loser
                // could not create its webview at all
                // (`WindowsError(0x80070057)`), never opened a window, and
                // never brought up its WebDriver port — surfacing four layers
                // downstream as `bridge never became ready`.
                //
                // `WEBVIEW2_USER_DATA_FOLDER` is WebView2's own documented
                // loader override: when set, it REPLACES the `userDataFolder`
                // argument the app passes to
                // `CreateCoreWebView2EnvironmentWithOptions`. Microsoft
                // documents it as the intended lever for testing/deployment
                // overrides, which is exactly this.
                //
                // It is read by the WebView2 loader inside the app process, so
                // unlike APPDATA/LOCALAPPDATA it cannot be quietly bypassed by
                // a Known Folder lookup — and unlike a config-declared
                // window's `data_directory` (which must be RELATIVE, and
                // resolves under `dirs::data_local_dir()`), it takes an
                // absolute path, so the folder genuinely lives under this
                // instance's temp root instead of merely having a unique name
                // in a shared one.
                ("WEBVIEW2_USER_DATA_FOLDER", root.path().join("webview2").display().to_string()),
            ]
        } else if cfg!(target_os = "macos") {
            // app_config_dir resolves under $HOME on macOS (see
            // `app_config_dir` below).
            vec![("HOME", root.path().display().to_string())]
        } else {
            vec![
                ("XDG_DATA_HOME", root.path().join("xdg-data").display().to_string()),
                ("XDG_CONFIG_HOME", root.path().join("xdg-config").display().to_string()),
            ]
        });
        Ok(Self { _root: root, vars, db_path })
    }
}

impl InstanceEnv {
    /// The variable that places the webview's profile (its localStorage and
    /// the rest of its website data) on this OS.
    const WEBVIEW_PROFILE_VAR: &'static str = if cfg!(target_os = "windows") {
        "WEBVIEW2_USER_DATA_FOLDER"
    } else if cfg!(target_os = "macos") {
        // WKWebView names its store after the data directory, not `HOME`;
        // there is no profile variable to share.
        ""
    } else {
        // WebKitGTK keeps website data under `app_local_data_dir`, which
        // Tauri resolves from `XDG_DATA_HOME`.
        "XDG_DATA_HOME"
    };

    /// Point this instance's webview profile at `other`'s, leaving its data,
    /// catalog, database and config its own. Only for a negative control.
    pub(super) fn share_webview_profile(&mut self, other: &Self) -> Result<()> {
        let var = Self::WEBVIEW_PROFILE_VAR;
        anyhow::ensure!(!var.is_empty(), "no webview profile variable on this OS");
        let value = super::helpers::lookup(&other.vars, var)
            .with_context(|| format!("{var} is not set for the other instance"))?
            .to_owned();
        let slot = self
            .vars
            .iter_mut()
            .find(|(key, _)| *key == var)
            .with_context(|| format!("{var} is not set for this instance"))?;
        slot.1 = value;
        Ok(())
    }
}

/// One spawn's dev MCP bridge identity: a fresh token and a hand-off path no
/// earlier spawn used. With `PV_MCP_BRIDGE_ENABLE=1` the app proves which port
/// it serves and writes it, with this token, to this file; a driver connects
/// only when the token matches and the serving app confirms it on the same
/// connection (`desktop_shell::mcp_bridge_endpoint::connect`,
/// docs/development/mcp-bridge.md).
#[derive(Clone, Debug)]
pub struct BridgeRun {
    /// `PV_MCP_BRIDGE_TOKEN` for this spawn.
    pub token: String,
    /// `PV_MCP_BRIDGE_HANDOFF` for this spawn.
    pub handoff: PathBuf,
    /// `PV_E2E_APP` for this spawn: the real app the wrapper
    /// (`src/bin/e2e_app_wrapper.rs`) launches.
    pub app: PathBuf,
    /// `PV_E2E_APP_STATUS` for this spawn: the wrapper writes the app's exit
    /// status here when the app exits. The launcher's only evidence of an
    /// exit before a session opens.
    pub status: PathBuf,
}

impl BridgeRun {
    /// A new identity for the next spawn, in a directory of its own under the
    /// instance root (never the app's data directory), so no earlier spawn's
    /// file can sit at its path.
    ///
    /// The status path is checked before any driver starts: a directory the
    /// wrapper cannot write its status into is a setup error, never an app
    /// that runs forever.
    pub(super) fn new(env: &InstanceEnv, app: &Path) -> Result<Self> {
        let id = uuid::Uuid::new_v4().simple().to_string();
        let dir = env._root.path().join("mcp-bridge").join(&id);
        std::fs::create_dir_all(&dir).context("failed to create a hand-off dir for this spawn")?;
        let status = dir.join("app-status");
        check_status_path(&status)?;
        Ok(Self {
            token: uuid::Uuid::new_v4().to_string(),
            handoff: dir.join("mcp-bridge.json"),
            app: app.to_path_buf(),
            status,
        })
    }

    pub(super) fn vars(&self) -> [(&'static str, String); 4] {
        [
            ("PV_MCP_BRIDGE_TOKEN", self.token.clone()),
            ("PV_MCP_BRIDGE_HANDOFF", self.handoff.display().to_string()),
            ("PV_E2E_APP", self.app.display().to_string()),
            ("PV_E2E_APP_STATUS", self.status.display().to_string()),
        ]
    }
}

/// Fail unless the wrapper can write `status` the way it does (a temporary
/// file beside it, renamed into place), and no status is there yet.
pub(super) fn check_status_path(status: &Path) -> Result<()> {
    if status.exists() {
        anyhow::bail!("test setup error: {} already exists before the launch", status.display());
    }
    let mut probe = status.as_os_str().to_owned();
    probe.push(".probe");
    let probe = PathBuf::from(probe);
    std::fs::write(&probe, "probe")
        .and_then(|()| std::fs::rename(&probe, status))
        .and_then(|()| std::fs::remove_file(status))
        .with_context(|| {
            format!(
                "test setup error: the app's exit status cannot be written to {}",
                status.display()
            )
        })
}

/// The journey's chain of isolated profiles. Every launch attempt runs on a
/// brand-new [`InstanceEnv`] ([`Profiles::fresh`]); none is ever launched
/// twice. `current` is the newest one an app launched on (or, before any
/// launch, the one a journey seeds, e.g. its window-state file): a
/// preserving restart copies its state from there into the next profile,
/// and only once that app's teardown was confirmed.
pub struct Profiles {
    state: std::sync::Mutex<ProfilesState>,
}

struct ProfilesState {
    current: Option<Arc<InstanceEnv>>,
    /// No process launched on `current` is still known to run.
    confirmed: bool,
}

/// Every profile this process created, kept until it exits: a profile an
/// app ran on is never deleted while that app could still write to it.
/// shortcut: they are left on disk at exit, like the old process-wide
/// instance; add an exit sweep if temp space on runners becomes a problem.
static KEPT: std::sync::Mutex<Vec<Arc<InstanceEnv>>> = std::sync::Mutex::new(Vec::new());

impl Profiles {
    /// An empty chain; a test keeps one of its own with `Box::leak`.
    #[must_use]
    pub const fn new() -> Self {
        Self { state: std::sync::Mutex::new(ProfilesState { current: None, confirmed: true }) }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ProfilesState> {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// A brand-new profile, given its starting state by `seed`, and kept
    /// until the process exits.
    pub(super) fn fresh(
        seed: impl FnOnce(&mut InstanceEnv) -> Result<()>,
    ) -> Result<Arc<InstanceEnv>> {
        let mut env = InstanceEnv::new()?;
        seed(&mut env)?;
        let env = Arc::new(env);
        KEPT.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(env.clone());
        Ok(env)
    }

    /// The current profile; a fresh one nothing ran on when there is none.
    pub(super) fn current(&self) -> Result<Arc<InstanceEnv>> {
        Self::current_in(&mut self.lock())
    }

    fn current_in(state: &mut ProfilesState) -> Result<Arc<InstanceEnv>> {
        if let Some(env) = &state.current {
            return Ok(env.clone());
        }
        let env = Self::fresh(|_| Ok(()))?;
        state.current = Some(env.clone());
        state.confirmed = true;
        Ok(env)
    }

    /// The current profile, to copy state from: refused while an app that ran
    /// on it was not confirmed gone. The profile and its flag are read under
    /// one guard, so a launch in between cannot lend its flag to another
    /// profile.
    pub(super) fn restorable(&self) -> Result<Arc<InstanceEnv>> {
        let mut state = self.lock();
        let env = Self::current_in(&mut state)?;
        anyhow::ensure!(
            state.confirmed,
            "cannot restart preserving state: the previous app's teardown was not confirmed, \
             so its profile {} may still be in use; it is retired, not copied",
            env._root.path().display()
        );
        Ok(env)
    }

    /// An app launched on `env`: it is now the current profile.
    pub(super) fn launched(&self, env: &Arc<InstanceEnv>) {
        let mut state = self.lock();
        state.current = Some(env.clone());
        state.confirmed = false;
    }

    /// The app launched on `env` was torn down; `confirmed` when its whole
    /// process tree is known gone.
    pub(super) fn ended(&self, env: &Arc<InstanceEnv>, confirmed: bool) {
        let mut state = self.lock();
        if state.current.as_ref().is_some_and(|c| Arc::ptr_eq(c, env)) {
            state.confirmed = confirmed;
        }
    }
}

/// The process-wide profile chain [`E2eApp::launch`] and its variants use.
pub(super) fn profiles() -> &'static Profiles {
    static PROFILES: Profiles = Profiles::new();
    &PROFILES
}

/// Bind two ephemeral (`:0`) TCP ports on loopback and return them, dropping
/// the listeners immediately so `tauri-webdriver` can bind them itself.
///
/// This has an inherent bind-race window between the listener drop here and
/// `tauri-webdriver`'s own bind a moment later (the standard "ask the OS for
/// a free port, then let someone else use it" pattern used by e.g. the
/// `portpicker` crate). The residual TOCTOU risk is mitigated by calling this
/// fresh on every [`E2eApp::launch_with`] attempt (never reusing a port that
/// was held by a now-dead process) and by the outer port-rebind retry loop in
/// `launch_with` that re-picks on a detected early `tauri-webdriver` exit.
pub(super) fn pick_port_pair() -> Result<(u16, u16)> {
    let a = std::net::TcpListener::bind("127.0.0.1:0")
        .context("failed to bind an ephemeral port for the tauri-webdriver proxy")?;
    let b = std::net::TcpListener::bind("127.0.0.1:0")
        .context("failed to bind an ephemeral port for the tauri-plugin-webdriver native server")?;
    let proxy_port = a.local_addr().context("failed to read proxy port local_addr")?.port();
    let native_port = b.local_addr().context("failed to read native port local_addr")?.port();
    drop(a);
    drop(b);
    Ok((proxy_port, native_port))
}

/// Raw `tauri.conf.json` the app's `generate_context!` compiles in, embedded
/// here so this harness and the app cannot disagree about the default `devUrl`.
const TAURI_CONF_JSON: &str = include_str!("../../../../apps/desktop/src-tauri/tauri.conf.json");

/// Environment variable that overrides the app's `devUrl`, read by
/// `apps/desktop/src-tauri/src/lib.rs` (`desktop_shell::DEV_URL_ENV`).
const DEV_URL_ENV: &str = "PV_DEV_URL";

/// Vite dev-server / `vite preview` URL the app loads its frontend from:
/// `$PV_DEV_URL` when the lane sets one, else `build.devUrl` from
/// `tauri.conf.json`. The app resolves the same two sources in the same order,
/// so a lane that serves `dist` on its own port only has to export the var.
///
/// The app loads this URL on its own at launch — do NOT `driver.goto(app_url())`
/// after connecting. Kept for journeys that need to assert the current URL or
/// navigate within the SPA.
///
/// MUST be the `localhost` host form, byte-identical to `devUrl`: `localhost`
/// and `127.0.0.1` are DIFFERENT web origins with separate localStorage.
/// Navigating journeys to a `127.0.0.1` URL splits app state across two origins
/// — preferences written on one (e.g. `setupCompleted`,
/// `complete_first_run_gate`) are invisible on the other, which made `Shell`'s
/// localStorage-based setup gate and `SetupPage`'s backend-based check
/// ping-pong `/setup` ↔ `/inbox` indefinitely.
pub fn app_url() -> &'static str {
    static URL: OnceLock<String> = OnceLock::new();
    URL.get_or_init(|| {
        if let Some(raw) = std::env::var_os(DEV_URL_ENV) {
            return raw.to_string_lossy().trim_end_matches('/').to_string();
        }
        let conf: serde_json::Value = serde_json::from_str(TAURI_CONF_JSON)
            .expect("apps/desktop/src-tauri/tauri.conf.json is not valid JSON");
        conf["build"]["devUrl"]
            .as_str()
            .expect("tauri.conf.json declares no string `build.devUrl`")
            .trim_end_matches('/')
            .to_string()
    })
}

/// Overall deadline for WebDriver session creation in [`E2eApp::launch`].
///
/// Must comfortably cover a debug-build app boot on a cold CI runner: DB
/// connect + migrations + the ~13k-row bundled target-seed load all happen
/// BEFORE the window exists (observed ~30 s serial on ubuntu-latest, CI run
/// 28694907445), and the plugin's own per-attempt window-wait is only 10 s.
///
/// Raised from 120 s to 240 s (CI run 29592400990, PR #951): with the `e2e`
/// nextest profile's `test-threads` raised above 1, two of these CPU-heavy
/// boots (WebKitGTK/WebView2 init + SQLite migrate + seed load, all on a
/// 4-vCPU runner) can now genuinely run concurrently, and one of two
/// concurrent boots measurably exceeded 120 s on both attempts while sibling
/// tests booted normally — real contention, not a hang. 240 s keeps meaningful
/// headroom under `.config/nextest.toml`'s `slow-timeout` hard-kill ceiling
/// (`period = 60s, terminate-after = 5` => 300 s per attempt) for in-journey
/// polling after a slow-but-successful launch.
pub const LAUNCH_TIMEOUT: Duration = Duration::from_secs(240);

/// Default deadline for the convenience "find an element by aria-label /
/// button text, then act on it" helpers ([`E2eApp::click_by_aria_label`] and
/// friends). These poll for their target rather than doing a single
/// immediate `find` — see [`E2eApp::find_waiting`] for the CI race this
/// guards against. 20 s comfortably covers a debug-build route render on a
/// cold CI runner without masking a genuinely-absent element for long.
pub const DEFAULT_FIND_TIMEOUT: Duration = Duration::from_secs(20);

/// Budget for waits that depend on the ingest-resolution drain
/// (`apps/desktop/src-tauri/src/bootstrap/background.rs`,
/// `spawn_ingest_resolution_drain`).
///
/// That task is the ONLY caller of `backfill_session_targets` in the app —
/// there is no event-driven plan-applied listener for it — and its loop is
/// `sleep(30s)` FIRST, then resolve, then back-fill. A session's `targetIds`
/// therefore cannot populate until a drain tick lands, and ticks come every
/// 30 s starting 30 s after launch.
///
/// Waiting on that with a 30 s budget is a coin flip: the poll window and the
/// drain period are the SAME length, so whether a tick falls inside the window
/// depends on where setup happens to finish relative to the drain's phase.
/// That is what made `ingestion_sessions_search` flake (#1205) — it failed at
/// 155 s and passed on retry at 38 s, on the same commit.
///
/// 90 s guarantees at least two ticks inside the window regardless of phase.
///
/// Use this ONLY for predicates that gate on `targetIds` being populated.
/// Waits on `sessionKey`/`frameCount` observe session GROUPING, which is
/// event-driven and genuinely prompt — those must keep the shorter budget so
/// a real grouping regression still fails fast.
///
/// This is a test-side fix for a test-side race. It deliberately does NOT
/// change the 30 s drain interval, because that interval also sets the real
/// user-visible latency for target resolution after an ingest, and changing it
/// is a product decision (see #1205).
pub const DRAIN_BACKED_TIMEOUT: Duration = Duration::from_secs(90);

/// Deadline for a single `execute_async` script, set explicitly on the session
/// (#1205). Before this existed the suite silently inherited the driver's own
/// default — the W3C default is 30 s, which a legitimate IPC invoke can exceed
/// on a saturated Windows runner, producing a bare "Script execution timed out"
/// that names neither the command nor the budget it blew.
///
/// 90 s is chosen to sit *below* nextest's per-attempt hard kill (`period = 60s,
/// terminate-after = 5` => 300 s in `.config/nextest.toml`) so a script timeout
/// still fails as a readable test error rather than as a process kill, while
/// leaving room for several sequential invokes in one journey. Raising this
/// cannot mask a true hang: [`E2eApp::invoke`] names the in-flight command in
/// its error context, so a script that never calls back still fails loudly.
pub const SCRIPT_TIMEOUT: Duration = Duration::from_secs(90);

/// Deadline for a document navigation. `goto_route` is followed by an explicit
/// [`E2eApp::wait_bridge_ready`] poll, so this only needs to bound the raw
/// navigation itself.
pub const SCRIPT_TIMEOUT_PAGE_LOAD: Duration = Duration::from_secs(60);

#[cfg(test)]
mod profiles_tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use super::Profiles;

    /// A restart reads the current profile and its confirmation together:
    /// while unconfirmed A is switched for B and B is confirmed, a restart
    /// never gets A to copy. Reading them under two locks let B's flag
    /// approve A.
    #[test]
    fn a_switched_profile_never_lends_its_confirmation() {
        let chain: &'static Profiles = Box::leak(Box::new(Profiles::new()));
        let a = Profiles::fresh(|_| Ok(())).expect("profile a");
        let b = Profiles::fresh(|_| Ok(())).expect("profile b");
        let stop = Arc::new(AtomicBool::new(false));
        let switcher = {
            let (a, b, stop) = (a.clone(), b.clone(), stop.clone());
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    chain.launched(&a);
                    chain.launched(&b);
                    chain.ended(&b, true);
                }
            })
        };
        let until = Instant::now() + Duration::from_secs(2);
        let mut copied_a = 0;
        while Instant::now() < until {
            if chain.restorable().is_ok_and(|env| Arc::ptr_eq(&env, &a)) {
                copied_a += 1;
            }
        }
        stop.store(true, Ordering::Relaxed);
        switcher.join().expect("switcher");
        assert_eq!(copied_a, 0, "restorable returned unconfirmed profile A");
    }
}

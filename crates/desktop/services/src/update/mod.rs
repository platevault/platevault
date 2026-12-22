// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Signed software updates (spec 051 US10, astro-plan-5wcib).
//!
//! The update flow runs here, not in the UI. The UI shows the
//! [`UpdateStatus`] this module publishes through [`UpdatePort::status`] and
//! calls the [`UpdatePort`] operations when the user picks an action; the
//! system-notification actions (astro-plan-c72oo) call the same operations.
//!
//! The client reads the release's `latest.json`, the manifest
//! `tauri-plugin-updater` clients already read, and checks each payload's
//! minisign signature against the key the app embeds before anything is
//! installed. With "Include release candidates" on it also finds the newest
//! candidate's own `latest.json` through the GitHub release list
//! (`candidates`) and offers whichever is newer. One client serves every OS
//! (decision astro-plan-eub2i):
//!
//! - **Windows**: the NSIS or MSI installer runs, and the app exits for it.
//! - **macOS**: the new `.app` replaces the installed one, but only while the
//!   installed one is still the app this process was launched from
//!   ([`LaunchedApp`]), and only when the new one satisfies its designated
//!   requirement. That check is skipped while the installed copy is ad-hoc
//!   signed, which has no stable identity to pin, so the move to the
//!   self-signed identity can happen.
//! - **Linux**: an `AppImage` replaces itself; a deb or rpm is installed with
//!   `pkexec`, so the polkit prompt appears only after the user chose Install.
//!
//! An install step that runs as root, behind polkit or the macOS
//! administrator prompt, checks the payload again once it holds those rights
//! (astro-plan-ryj83; see `install`). The Windows installers, which UAC
//! elevates, are not re-checked after the prompt: the handle the app verified
//! keeps ordinary writers out until they exit, but not code that runs as the
//! user.
//!
//! Nothing is downloaded until the user chooses Install now or Install on
//! quit. A check never downloads, and the startup check runs only while
//! "Check for updates automatically" is on.
//!
//! Text the updater shows outside the webview is read from its feature-owned
//! message cache for the shared [`ActiveLocale`].

mod candidates;
mod http;
mod install;
mod manifest;
pub mod offer;
mod signature;
#[cfg(test)]
mod tests;
mod wording;
use std::fmt;
use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};
use std::time::{Duration, SystemTime};

pub use contracts_core::updates::{UpdateFailure, UpdatePhase, UpdateStatus};

/// The version a dev build (one not made from a release tag) compares as.
/// Its version files name the last release on its branch, which can be older
/// than a stable shipped from a release branch, so it is treated as ahead of
/// every release of its own line and is offered only the next line
/// (`X.(Y+1).0-0` sorts below that line's candidates and release).
///
/// # Panics
/// Never: `0` is a valid pre-release identifier.
#[must_use]
pub fn dev_build_baseline(version: &Version) -> Version {
    let mut baseline = Version::new(version.major, version.minor + 1, 0);
    baseline.pre = semver::Prerelease::new("0").expect("0 is a valid pre-release");
    baseline
}
use reqwest::Url;
use semver::Version;
use tokio::sync::{oneshot, watch};

use self::http::{is_release_asset_url, Hosts, Http, ReleasesFailure, Source};
pub use self::install::LaunchedApp;
use self::install::{InstallMode, InstallWording, Installed, Installer, OsInstaller};
use self::manifest::Release;
use self::signature::{Staged, TrustedKey};
use self::wording::Wording;
use crate::channels::Latest;
use crate::locale::{ActiveLocale, ShippedLocale};
use crate::notifications::Notice;

/// The longest an install at quit may hold the quit. Long enough for the
/// slowest legitimate case, a deb or rpm install waiting on its polkit
/// prompt; after it the app exits whatever the install is doing.
const QUIT_INSTALL_CEILING: Duration = Duration::from_secs(300);

/// How the running copy was installed, which picks its manifest entry and its
/// install step.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Package {
    /// A macOS `.app`, updated from its `.app.tar.gz`.
    App,
    AppImage,
    Deb,
    Rpm,
    Nsis,
    Msi,
}

impl Package {
    /// The bundle name in `latest.json` keys (`{os}-{arch}-{bundle}`).
    const fn manifest_name(self) -> &'static str {
        match self {
            Self::App => "app",
            Self::AppImage => "appimage",
            Self::Deb => "deb",
            Self::Rpm => "rpm",
            Self::Nsis => "nsis",
            Self::Msi => "msi",
        }
    }

    /// The staged payload's file name; the installers that run it go by the
    /// extension.
    const fn payload_file_name(self) -> &'static str {
        match self {
            Self::App => "update.app.tar.gz",
            Self::AppImage => "update.AppImage",
            Self::Deb => "update.deb",
            Self::Rpm => "update.rpm",
            Self::Nsis => "update-setup.exe",
            Self::Msi => "update.msi",
        }
    }
}

/// The machine the updater serves.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Platform {
    os: &'static str,
    arch: &'static str,
    package: Option<Package>,
}

impl Platform {
    /// This build's OS and architecture, installed as `package`: `None` for a
    /// build no installer produced, such as `cargo run`, which can check for
    /// updates but not install them.
    #[must_use]
    pub const fn current(package: Option<Package>) -> Self {
        let os = if cfg!(target_os = "macos") {
            "darwin"
        } else if cfg!(target_os = "windows") {
            "windows"
        } else {
            "linux"
        };
        let arch = if cfg!(target_arch = "aarch64") {
            "aarch64"
        } else if cfg!(target_arch = "x86") {
            "i686"
        } else if cfg!(target_arch = "arm") {
            "armv7"
        } else {
            "x86_64"
        };
        Self { os, arch, package }
    }

    /// The `latest.json` keys to look this platform up under, most specific
    /// first.
    fn manifest_keys(&self) -> Vec<String> {
        let (os, arch) = (self.os, self.arch);
        self.package
            .map(|package| format!("{os}-{arch}-{}", package.manifest_name()))
            .into_iter()
            .chain([format!("{os}-{arch}")])
            .collect()
    }
}

/// What [`Updater::new`] needs from the host.
#[derive(Clone, Debug)]
pub struct UpdaterConfig {
    /// The running app's version.
    pub current_version: Version,
    /// HTTPS URLs of the manifest, tried in order.
    pub endpoints: Vec<String>,
    /// The minisign public key every payload must be signed with: base64 of a
    /// minisign public key file, as `tauri.conf.json` stores it.
    pub public_key: String,
    pub platform: Platform,
    /// Where this process was launched from, read at startup.
    pub launched: LaunchedApp,
}

/// The host side of an install: the updater asks, the host owns the process.
pub trait UpdateHost: Send + Sync + 'static {
    /// Restart into the version that was just installed.
    fn relaunch(&self);
    /// Exit the app: an installer took over, or the install at quit is over.
    fn exit(&self);
    /// Show an OS notification of `title` and `body`, for what an install
    /// must tell the user while the app quits, and return once the OS has it
    /// or after a short wait: [`Self::exit`] follows.
    fn notify(&self, title: &str, body: &str);
}

/// What the host does with a quit request, from [`Updater::on_quit_requested`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QuitDecision {
    Proceed,
    /// Hold the quit: an install is running and calls [`UpdateHost::exit`]
    /// when it is over.
    Defer,
}

/// The update operations the UI and the notification actions call
/// (R10 §4.4). Each one publishes its progress through [`Self::status`].
pub trait UpdatePort: Send + Sync {
    /// The current status first, then each change.
    fn status(&self) -> Latest<UpdateStatus>;

    /// [`Self::status`], each stamped with the check it belongs to and its
    /// place in the order the statuses were published ([`StampedStatus`]).
    fn stamped_status(&self) -> Latest<StampedStatus>;

    /// Ask the endpoint whether a newer release exists, and with
    /// `include_candidates` the GitHub release list whether a newer release
    /// candidate does. Never downloads. A no-op while a download or install
    /// the user chose is under way.
    fn check(&self, include_candidates: bool) -> impl Future<Output = ()> + Send;

    /// Download and verify the release the last check found, without
    /// installing it. Returns whether a verified payload is staged.
    fn download(&self) -> impl Future<Output = bool> + Send;

    /// Download and verify if needed, install, then relaunch into the new
    /// version (or, on Windows, exit for the installer).
    fn install_now(&self) -> impl Future<Output = ()> + Send;

    /// Download and verify now; install when the app quits.
    fn install_on_quit(&self) -> impl Future<Output = ()> + Send;

    /// [`Self::install_now`] for release `version` only: nothing when the
    /// release the last check found is another, checked under the same lock
    /// that takes it, before anything downloads.
    fn install_release_now(&self, version: &str) -> impl Future<Output = ()> + Send;

    /// [`Self::install_on_quit`] for release `version` only, as
    /// [`Self::install_release_now`].
    fn install_release_on_quit(&self, version: &str) -> impl Future<Output = ()> + Send;

    /// Bind a button pressed on an earlier run's notification to one check,
    /// chosen at once under the state lock, before this returns: the check
    /// under way, else a new one from Idle with the release preferences of
    /// this run's startup check, even with automatic checks off. Before
    /// those preferences arrive, however long the launch takes, the press
    /// reserves the first check: the startup check, or one it starts for the
    /// press, never a second request. The handle resolves with the status
    /// that check settled on, which the button is judged against, and never
    /// a later check's; with the status shown when a check had already
    /// settled; or `None` when the updater ends first. A check it starts
    /// runs where the handle is awaited, so it may be called from a native
    /// thread without a runtime.
    fn check_for_launch(&self) -> LaunchCheck;
}

/// An update status, with the check it belongs to and when it was
/// published. Both are read under the state lock that publishes it.
#[derive(Clone, Debug)]
pub struct StampedStatus {
    /// The latest check to have entered Checking when this was published:
    /// the id a [`LaunchCheck`] of that check carries. 0 before any check.
    pub check: u64,
    /// Rises with each status published: a lower one is an older status.
    pub generation: u64,
    pub status: UpdateStatus,
}

impl StampedStatus {
    /// The status before anything was published.
    #[must_use]
    pub fn idle() -> Self {
        Self { check: 0, generation: 0, status: UpdateStatus::idle() }
    }
}

/// The one check a press from an earlier run's notification is bound to
/// ([`UpdatePort::check_for_launch`]). Resolves with the status that check
/// settled on, or `None` when the updater ended first. A check the binding
/// started runs while this is awaited, on the awaiting task's runtime, not
/// on the thread that bound it.
pub struct LaunchCheck {
    /// Which check: presses bound to the same check share it.
    pub check: u64,
    /// The check this binding started, run to its end before the result is
    /// read.
    start: Option<Pin<Box<dyn Future<Output = ()> + Send>>>,
    result: oneshot::Receiver<UpdateStatus>,
}

impl fmt::Debug for LaunchCheck {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LaunchCheck")
            .field("check", &self.check)
            .field("starts", &self.start.is_some())
            .finish_non_exhaustive()
    }
}

impl LaunchCheck {
    /// The handle of check `check`, told its status through `result`.
    #[must_use]
    pub const fn new(check: u64, result: oneshot::Receiver<UpdateStatus>) -> Self {
        Self { check, start: None, result }
    }

    /// The handle of check `check`, which `start` runs once awaited.
    #[must_use]
    pub fn starting(
        check: u64,
        start: impl Future<Output = ()> + Send + 'static,
        result: oneshot::Receiver<UpdateStatus>,
    ) -> Self {
        Self { check, start: Some(Box::pin(start)), result }
    }
}

impl Future for LaunchCheck {
    type Output = Option<UpdateStatus>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        if let Some(start) = &mut self.start {
            if start.as_mut().poll(cx).is_pending() {
                return Poll::Pending;
            }
            self.start = None;
        }
        Pin::new(&mut self.result).poll(cx).map(Result::ok)
    }
}

/// Why an update step failed. The message is English detail for the log;
/// the UI shows [`Self::failure`].
#[derive(Debug)]
pub enum UpdateError {
    /// The host configuration is unusable.
    Config(String),
    Network(String),
    Manifest(String),
    /// The payload's signature is missing, malformed or does not verify.
    Signature(String),
    /// The new macOS bundle does not satisfy the installed app's designated
    /// requirement.
    Identity(String),
    /// The macOS app at `app`, the path this process was launched from, is
    /// no longer the one launched: it was moved or replaced since, and
    /// nothing was installed. What the install found in its place and could
    /// not put back is kept at `kept`.
    AppReplaced {
        app: PathBuf,
        kept: Vec<PathBuf>,
    },
    /// The OS refused an install step its permission, or the user did not
    /// give it.
    Permission(String),
    Install(String),
    /// This copy cannot install updates.
    Unsupported(String),
    /// `cause` failed the install, and the previous app could not be put
    /// back: it is at `kept`.
    PreviousAppNotRestored {
        kept: PathBuf,
        cause: Box<Self>,
    },
    Io(io::Error),
}

impl UpdateError {
    /// What the UI shows for this error.
    #[must_use]
    pub fn failure(&self) -> UpdateFailure {
        match self {
            Self::Config(_) | Self::Unsupported(_) => UpdateFailure::Unsupported,
            Self::Network(_) => UpdateFailure::Network,
            Self::Manifest(_) => UpdateFailure::Manifest,
            Self::Signature(_) => UpdateFailure::Signature,
            Self::Identity(_) => UpdateFailure::Identity,
            Self::AppReplaced { kept, .. } => UpdateFailure::AppReplaced {
                kept_at: kept.iter().map(|kept| kept.display().to_string()).collect(),
            },
            Self::Permission(_) => UpdateFailure::Permission,
            Self::Install(_) => UpdateFailure::Install,
            Self::PreviousAppNotRestored { kept, .. } => {
                UpdateFailure::PreviousAppNotRestored { kept_at: kept.display().to_string() }
            }
            Self::Io(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                UpdateFailure::Permission
            }
            Self::Io(_) => UpdateFailure::FileSystem,
        }
    }
}

impl fmt::Display for UpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(message)
            | Self::Network(message)
            | Self::Manifest(message)
            | Self::Signature(message)
            | Self::Identity(message)
            | Self::Permission(message)
            | Self::Install(message)
            | Self::Unsupported(message) => f.write_str(message),
            Self::AppReplaced { app, kept } => {
                write!(
                    f,
                    "{} is no longer the app PlateVault was launched from, so nothing was installed",
                    app.display()
                )?;
                if kept.is_empty() {
                    return f.write_str("; a restart launches what is there now");
                }
                f.write_str("; what could not be put back is kept at ")?;
                for (index, kept) in kept.iter().enumerate() {
                    if index > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{}", kept.display())?;
                }
                Ok(())
            }
            Self::PreviousAppNotRestored { kept, cause } => write!(
                f,
                "{cause}; the previous app could not be put back and is kept at {}",
                kept.display()
            ),
            Self::Io(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for UpdateError {}

impl From<io::Error> for UpdateError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// The updater of one process. Cheap to clone; clones share one flow.
#[derive(Clone)]
pub struct Updater {
    inner: Arc<Inner>,
}

struct Inner {
    current_version: Version,
    endpoints: Vec<Url>,
    key: TrustedKey,
    platform: Platform,
    source: Box<dyn Source>,
    installer: Box<dyn Installer>,
    host: Box<dyn UpdateHost>,
    quit_install_ceiling: Duration,
    state: Mutex<State>,
    status: watch::Sender<UpdateStatus>,
    /// [`Self::status`] with its check and generation.
    stamped: watch::Sender<StampedStatus>,
    /// How many statuses were published: the generation of the latest.
    generations: AtomicU64,
    startup_checked: AtomicBool,
    /// The release-candidate preference the startup check was given, once
    /// it was ([`UpdatePort::check_for_launch`]). Read and written under the
    /// state lock.
    startup_preferences: Mutex<Option<bool>>,
    /// Who waits for the result of the check under way, or of the first
    /// check when none has run yet ([`UpdatePort::check_for_launch`]), told
    /// when it leaves Checking.
    check_waiters: Mutex<Vec<oneshot::Sender<UpdateStatus>>>,
    /// How many checks have entered Checking: the id of the latest.
    checks: AtomicU64,
    /// Until when the GitHub release list is not asked again, after it
    /// answered a rate limit with its `x-ratelimit-reset`.
    candidates_paused_until: Mutex<Option<SystemTime>>,
    locale: ActiveLocale,
}

/// The update flow. Every transition happens under the state lock, so an
/// operation that finds a state it does not act on is a no-op.
enum State {
    Idle,
    Checking,
    UpToDate,
    CheckFailed(UpdateError),
    /// Found by the last check; `staged` once [`UpdatePort::download`] ran.
    Available {
        release: Release,
        staged: Option<Arc<Staged>>,
    },
    Downloading {
        release: Release,
    },
    DownloadFailed {
        release: Release,
        error: UpdateError,
    },
    Installing {
        release: Release,
        run: Run,
    },
    /// The verified payload stays staged, so a retry installs it again.
    InstallFailed {
        release: Release,
        staged: Arc<Staged>,
        error: UpdateError,
    },
    InstallOnQuit {
        release: Release,
        staged: Arc<Staged>,
    },
    /// The install is over and the host is exiting or relaunching.
    Exiting,
}

/// Which install is running, which decides what follows it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Run {
    /// The user chose Install now. `quit_held` once a quit arrived while it
    /// runs: the app then exits when it is over, whether it worked or not.
    Now { quit_held: bool },
    /// The install the first quit started.
    AtQuit,
}

impl State {
    /// What the UI shows for this state; `None` for [`Self::Exiting`], which
    /// keeps the last status shown.
    fn status(&self) -> Option<UpdateStatus> {
        let (phase, release, error) = match self {
            Self::Idle => (UpdatePhase::Idle, None, None),
            Self::Checking => (UpdatePhase::Checking, None, None),
            Self::UpToDate => (UpdatePhase::UpToDate, None, None),
            Self::CheckFailed(error) => (UpdatePhase::CheckFailed, None, Some(error)),
            Self::Available { release, .. } => (UpdatePhase::Available, Some(release), None),
            Self::Downloading { release } => (UpdatePhase::Downloading, Some(release), None),
            Self::DownloadFailed { release, error } => {
                (UpdatePhase::DownloadFailed, Some(release), Some(error))
            }
            Self::Installing { release, .. } => (UpdatePhase::Installing, Some(release), None),
            Self::InstallFailed { release, error, .. } => {
                (UpdatePhase::InstallFailed, Some(release), Some(error))
            }
            Self::InstallOnQuit { release, .. } => {
                (UpdatePhase::InstallOnQuit, Some(release), None)
            }
            Self::Exiting => return None,
        };
        Some(UpdateStatus {
            phase,
            version: release.map(|release| release.version_text.clone()),
            body: release.and_then(|release| release.notes.clone()),
            error: error.map(UpdateError::failure),
        })
    }

    /// The release this state holds, if any.
    const fn release(&self) -> Option<&Release> {
        match self {
            Self::Available { release, .. }
            | Self::Downloading { release }
            | Self::DownloadFailed { release, .. }
            | Self::Installing { release, .. }
            | Self::InstallFailed { release, .. }
            | Self::InstallOnQuit { release, .. } => Some(release),
            Self::Idle | Self::Checking | Self::UpToDate | Self::CheckFailed(_) | Self::Exiting => {
                None
            }
        }
    }

    /// Whether this state holds a release other than `expected`, which a
    /// button for `expected` then leaves alone.
    fn holds_other_than(&self, expected: Option<&str>) -> bool {
        let (Some(expected), Some(held)) = (expected, self.release()) else { return false };
        let other = held.version_text != expected;
        if other {
            tracing::info!(expected, held = %held.version_text, "the release changed before the button ran: nothing installed");
        }
        other
    }

    /// Whether a check may replace this state: not while a check, or a
    /// download or install the user chose, is under way.
    const fn accepts_check(&self) -> bool {
        matches!(
            self,
            Self::Idle
                | Self::UpToDate
                | Self::CheckFailed(_)
                | Self::Available { .. }
                | Self::DownloadFailed { .. }
                | Self::InstallFailed { .. }
        )
    }
}

/// What a download is for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Intent {
    Stage,
    InstallNow,
    InstallOnQuit,
}

impl Intent {
    /// The state once the payload is staged.
    fn staged(self, release: Release, staged: Arc<Staged>) -> State {
        match self {
            Self::Stage => State::Available { release, staged: Some(staged) },
            Self::InstallNow => State::Installing { release, run: Run::Now { quit_held: false } },
            Self::InstallOnQuit => State::InstallOnQuit { release, staged },
        }
    }
}

/// `config`'s endpoints, each a URL `allowed` accepts, else a configuration
/// error saying it is not `what`.
fn endpoints(
    config: &UpdaterConfig,
    allowed: impl Fn(&Url) -> bool,
    what: &str,
) -> Result<Vec<Url>, UpdateError> {
    config
        .endpoints
        .iter()
        .map(|endpoint| match Url::parse(endpoint) {
            Ok(url) if allowed(&url) => Ok(url),
            _ => Err(UpdateError::Config(format!("the update endpoint {endpoint} is not {what}"))),
        })
        .collect()
}

impl Updater {
    /// An updater for the app `config` describes, installing through the OS
    /// installer for `config.platform` and asking `host` to relaunch or exit.
    ///
    /// # Errors
    ///
    /// An endpoint that is not an HTTPS URL, a public key that is not a
    /// minisign key, or an HTTP client that cannot be built.
    pub fn new(
        config: UpdaterConfig,
        host: impl UpdateHost,
        locale: ActiveLocale,
    ) -> Result<Self, UpdateError> {
        let endpoints = endpoints(&config, |url| url.scheme() == "https", "an HTTPS URL")?;
        let source = Http::new(&format!("PlateVault/{}", config.current_version))?;
        Self::from_config(config, endpoints, source, host, locale)
    }

    /// [`Self::new`] for a test feed served over plain HTTP on the loopback
    /// address, so a host test can run a real check without TLS. Only the
    /// `local-feed` feature, which no shipping build enables, has it.
    ///
    /// # Errors
    ///
    /// An endpoint that is not an HTTP(S) URL on `127.0.0.1`, or what
    /// [`Self::new`] refuses.
    #[cfg(feature = "local-feed")]
    pub fn for_local_feed(
        config: UpdaterConfig,
        host: impl UpdateHost,
        locale: ActiveLocale,
    ) -> Result<Self, UpdateError> {
        let loopback = |url: &Url| {
            url.host_str() == Some("127.0.0.1") && matches!(url.scheme(), "http" | "https")
        };
        let endpoints = endpoints(&config, loopback, "a loopback URL")?;
        let source = Http::local(&format!("PlateVault/{}", config.current_version))?;
        Self::from_config(config, endpoints, source, host, locale)
    }

    fn from_config(
        config: UpdaterConfig,
        endpoints: Vec<Url>,
        source: Http,
        host: impl UpdateHost,
        locale: ActiveLocale,
    ) -> Result<Self, UpdateError> {
        Ok(Self::assemble(Parts {
            current_version: config.current_version,
            endpoints,
            key: TrustedKey::from_config(&config.public_key)?,
            installer: Box::new(OsInstaller::new(config.platform.package, config.launched)),
            platform: config.platform,
            source: Box::new(source),
            host: Box::new(host),
            quit_install_ceiling: QUIT_INSTALL_CEILING,
            locale,
        }))
    }

    fn assemble(parts: Parts) -> Self {
        let (status, _) = watch::channel(UpdateStatus::idle());
        let (stamped, _) = watch::channel(StampedStatus::idle());
        Self {
            inner: Arc::new(Inner {
                current_version: parts.current_version,
                endpoints: parts.endpoints,
                key: parts.key,
                platform: parts.platform,
                source: parts.source,
                installer: parts.installer,
                host: parts.host,
                quit_install_ceiling: parts.quit_install_ceiling,
                state: Mutex::new(State::Idle),
                status,
                stamped,
                generations: AtomicU64::new(0),
                startup_checked: AtomicBool::new(false),
                startup_preferences: Mutex::new(None),
                check_waiters: Mutex::default(),
                checks: AtomicU64::new(0),
                candidates_paused_until: Mutex::new(None),
                locale: parts.locale,
            }),
        }
    }

    /// The locale currently selected for all backend-visible text.
    #[must_use]
    pub fn locale(&self) -> &'static ShippedLocale {
        self.inner.locale.get()
    }

    fn wording(&self) -> &'static Wording {
        Wording::for_active(&self.inner.locale)
    }

    /// The status the UI should show now.
    #[must_use]
    pub fn current_status(&self) -> UpdateStatus {
        self.inner.status.borrow().clone()
    }

    /// The check at app start: runs once per process, and only when
    /// `automatic` ("Check for updates automatically") is on. With it off,
    /// nothing contacts the update endpoint until the user checks. Either
    /// way, it first removes payloads earlier runs left in the temp dir.
    pub async fn check_on_startup(&self, automatic: bool, include_candidates: bool) {
        if self.inner.startup_checked.swap(true, Ordering::SeqCst) {
            return;
        }
        let _ = tokio::task::spawn_blocking(signature::remove_stale_payloads).await;
        // Decided with the preferences under one lock: a press that came
        // before them ([`UpdatePort::check_for_launch`]) reserved this
        // check, which then runs even with automatic checks off.
        let checking = {
            let mut state = self.lock();
            let wanted = automatic || !self.check_waiters().is_empty();
            let checking = wanted && state.accepts_check();
            if checking {
                self.set(&mut state, State::Checking);
            }
            *self.startup_preferences() = Some(include_candidates);
            drop(state);
            checking
        };
        if checking {
            self.finish_check(include_candidates).await;
        }
    }

    /// [`UpdatePort::check_for_launch`]: the check is chosen under the state
    /// lock before this returns, so a check that settles and a later one
    /// that starts before the caller awaits cannot trade places.
    fn launch_check(&self) -> LaunchCheck {
        let (send, result) = oneshot::channel();
        let mut state = self.lock();
        let latest = self.inner.checks.load(Ordering::SeqCst);
        let include_candidates = *self.startup_preferences();
        match (&*state, include_candidates) {
            (State::Checking, _) => {
                self.check_waiters().push(send);
                LaunchCheck::new(latest, result)
            }
            // No preferences yet: reserve the first check, which the
            // startup check runs or starts for this press.
            (State::Idle, None) => {
                self.check_waiters().push(send);
                LaunchCheck::new(latest + 1, result)
            }
            (State::Idle, Some(include_candidates)) => {
                self.set(&mut state, State::Checking);
                self.check_waiters().push(send);
                drop(state);
                // Not spawned here: this may run on a native callback
                // thread. The fetch runs where the handle is awaited.
                let updater = self.clone();
                let start = async move {
                    updater.finish_check(include_candidates).await;
                };
                LaunchCheck::starting(latest + 1, start, result)
            }
            // A check already settled: judge against what it left.
            _ => {
                send.send(self.current_status()).ok();
                LaunchCheck::new(latest, result)
            }
        }
    }

    /// Decide a quit. With an install on quit staged, the quit is held while
    /// the install runs on its own thread, and [`UpdateHost::exit`] follows
    /// once it is over or after [`QUIT_INSTALL_CEILING`]. A quit while an
    /// install runs is held too, so the app is never stopped half-installed;
    /// once an Install now it held is over, the app exits instead of
    /// relaunching, whether the install worked or not. Nothing is persisted,
    /// so after a failed install the next launch's check offers the update
    /// again.
    #[must_use = "a deferred quit must be prevented"]
    pub fn on_quit_requested(&self) -> QuitDecision {
        let mut state = self.lock();
        match &mut *state {
            State::InstallOnQuit { release, staged } => {
                let staged = Arc::clone(staged);
                let release = release.clone();
                let wording = self.wording().install(&release.version_text);
                self.set(&mut state, State::Installing { release, run: Run::AtQuit });
                drop(state);
                self.spawn_install_on_quit(staged, wording);
                QuitDecision::Defer
            }
            State::Installing { run: Run::Now { quit_held }, .. } => {
                *quit_held = true;
                QuitDecision::Defer
            }
            State::Installing { run: Run::AtQuit, .. } => QuitDecision::Defer,
            _ => QuitDecision::Proceed,
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.inner.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Enter [`State::Checking`] when the current state accepts a check.
    fn begin_check(&self) -> bool {
        let mut state = self.lock();
        if !state.accepts_check() {
            return false;
        }
        self.set(&mut state, State::Checking);
        drop(state);
        true
    }

    /// Enter `next` and publish its status. Leaving Checking hands that
    /// check's result to whoever waits for it.
    fn set(&self, state: &mut State, next: State) {
        let was_checking = matches!(*state, State::Checking);
        *state = next;
        if !was_checking && matches!(*state, State::Checking) {
            self.inner.checks.fetch_add(1, Ordering::SeqCst);
        }
        let status = state.status();
        if let Some(status) = &status {
            self.inner.status.send_replace(status.clone());
            let generation = self.inner.generations.fetch_add(1, Ordering::SeqCst) + 1;
            let check = self.inner.checks.load(Ordering::SeqCst);
            self.inner.stamped.send_replace(StampedStatus {
                check,
                generation,
                status: status.clone(),
            });
        }
        if was_checking && !matches!(*state, State::Checking) {
            for waiter in std::mem::take(&mut *self.check_waiters()) {
                if let Some(status) = &status {
                    waiter.send(status.clone()).ok();
                }
            }
        }
    }

    fn check_waiters(&self) -> MutexGuard<'_, Vec<oneshot::Sender<UpdateStatus>>> {
        self.inner.check_waiters.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn startup_preferences(&self) -> MutexGuard<'_, Option<bool>> {
        self.inner.startup_preferences.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn candidates_paused_until(&self) -> MutexGuard<'_, Option<SystemTime>> {
        self.inner.candidates_paused_until.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Check using the user's release-candidate preference. Never downloads.
    pub async fn check_for_update(&self, include_candidates: bool) {
        if self.begin_check() {
            self.finish_check(include_candidates).await;
        }
    }

    /// The check [`Self::begin_check`] began; the status it settled on.
    async fn finish_check(&self, include_candidates: bool) -> Option<UpdateStatus> {
        let next = match self.fetch_release(include_candidates).await {
            Ok(Some(release)) => {
                tracing::info!(version = %release.version_text, "update available");
                State::Available { release, staged: None }
            }
            Ok(None) => State::UpToDate,
            Err(error) => State::CheckFailed(error),
        };
        let mut state = self.lock();
        self.set(&mut state, next);
        state.status()
    }

    /// The newest release above this copy: the stable one, or with
    /// `include_candidates` the newest candidate when that is newer. A
    /// failed candidate lookup leaves the stable answer as it is. A failed
    /// stable check fails the check, even with a candidate: without the
    /// stable version, a candidate older than the published release could be
    /// offered.
    async fn fetch_release(
        &self,
        include_candidates: bool,
    ) -> Result<Option<Release>, UpdateError> {
        let stable = self.fetch_stable_release().await?;
        if !include_candidates {
            return Ok(stable);
        }
        let Some(candidate) = self.fetch_candidate().await else { return Ok(stable) };
        Ok(match stable {
            Some(stable) if stable.version() >= candidate.version() => Some(stable),
            _ => Some(candidate),
        })
    }

    /// The newer release the first answering endpoint announces.
    async fn fetch_stable_release(&self) -> Result<Option<Release>, UpdateError> {
        let inner = &*self.inner;
        let mut failure = UpdateError::Config("no update endpoint is configured".to_owned());
        for url in &inner.endpoints {
            let found = match inner.source.manifest(url, Hosts::Configured).await {
                Ok(None) => return Ok(None),
                Ok(Some(manifest)) => {
                    manifest::newer_release(&manifest, &inner.current_version, &inner.platform)
                }
                Err(error) => Err(error),
            };
            match found {
                Ok(release) => return Ok(release),
                Err(error) => {
                    tracing::warn!(endpoint = %url, %error, "update endpoint failed");
                    failure = error;
                }
            }
        }
        Err(failure)
    }

    /// The newest release candidate above this copy, or `None`. Every failure
    /// is logged and answers `None`; a rate limit also pauses the lookup
    /// until the limit resets.
    async fn fetch_candidate(&self) -> Option<Release> {
        let paused_until = *self.candidates_paused_until();
        if paused_until.is_some_and(|until| SystemTime::now() < until) {
            tracing::info!(
                "the GitHub release list is rate limited; offering stable releases only"
            );
            return None;
        }
        self.find_candidate().await.unwrap_or_else(|failure| {
            self.note_candidate_failure(failure);
            None
        })
    }

    /// Log why the candidate lookup failed; pause it on a rate limit.
    fn note_candidate_failure(&self, failure: ReleasesFailure) {
        match failure {
            ReleasesFailure::RateLimited { reset } => {
                tracing::warn!(
                    ?reset,
                    "the GitHub release list is rate limited; offering stable releases only"
                );
                // A reset the clock cannot represent counts as absent.
                *self.candidates_paused_until() = reset.and_then(|reset| {
                    SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(reset))
                });
            }
            ReleasesFailure::Other(error) => {
                tracing::warn!(%error, "release candidate lookup failed; offering stable releases only");
            }
        }
    }

    /// [`Self::fetch_candidate`], failing with the reason.
    async fn find_candidate(&self) -> Result<Option<Release>, ReleasesFailure> {
        let inner = &*self.inner;
        let list_url = Url::parse(candidates::RELEASES_URL).map_err(|error| {
            ReleasesFailure::Other(UpdateError::Config(format!(
                "the release list URL is not a URL: {error}"
            )))
        })?;
        let list = inner.source.releases(&list_url).await?;
        let Some(candidate) =
            candidates::newest_candidate(&list).map_err(ReleasesFailure::Other)?
        else {
            return Ok(None);
        };
        if candidate.version <= inner.current_version {
            return Ok(None);
        }
        let Some(bytes) = inner
            .source
            .manifest(&candidate.url, Hosts::GitHubReleases)
            .await
            .map_err(ReleasesFailure::Other)?
        else {
            return Ok(None);
        };
        let release = manifest::newer_release(&bytes, &inner.current_version, &inner.platform)
            .map_err(ReleasesFailure::Other)?;
        let Some(mut release) = release else { return Ok(None) };
        if release.version().as_ref() != Some(&candidate.version) {
            return Err(ReleasesFailure::Other(UpdateError::Manifest(format!(
                "the latest.json of rc/v{} announces version {}",
                candidate.version, release.version_text
            ))));
        }
        // The payload, and every redirect its download follows, stays on
        // GitHub's release hosts, as the manifest did.
        if !is_release_asset_url(&release.url) {
            return Err(ReleasesFailure::Other(UpdateError::Manifest(format!(
                "the payload URL {} of rc/v{} is not on the GitHub release hosts",
                release.url, candidate.version
            ))));
        }
        release.hosts = Hosts::GitHubReleases;
        Ok(Some(release))
    }

    /// Take the release the user may install toward `intent`, downloading
    /// and verifying it first when nothing is staged. Returns whether a
    /// verified payload is staged.
    /// With `expected`, only that release: another is left as it is.
    async fn advance(&self, intent: Intent, expected: Option<&str>) -> bool {
        let (release, staged) = {
            let mut state = self.lock();
            if state.holds_other_than(expected) {
                return false;
            }
            let (release, staged) = match &*state {
                State::Available { release, staged } => (release.clone(), staged.clone()),
                State::DownloadFailed { release, .. } => (release.clone(), None),
                State::InstallFailed { release, staged, .. } => {
                    (release.clone(), Some(Arc::clone(staged)))
                }
                State::InstallOnQuit { release, staged } if intent == Intent::InstallNow => {
                    (release.clone(), Some(Arc::clone(staged)))
                }
                State::InstallOnQuit { .. } => return true,
                _ => return false,
            };
            let next = match &staged {
                Some(staged) => intent.staged(release.clone(), Arc::clone(staged)),
                None => State::Downloading { release: release.clone() },
            };
            self.set(&mut state, next);
            drop(state);
            (release, staged)
        };

        let staged = if let Some(staged) = staged {
            staged
        } else {
            let package = self.inner.platform.package;
            let downloaded = match package {
                Some(package) => {
                    signature::download_verified(
                        &*self.inner.source,
                        &release,
                        package,
                        &self.inner.key,
                    )
                    .await
                }
                None => Err(UpdateError::Unsupported(
                    "this copy of PlateVault was not installed from a release package, so it cannot update itself"
                        .to_owned(),
                )),
            };
            let mut state = self.lock();
            match downloaded {
                Ok(staged) => {
                    let staged = Arc::new(staged);
                    self.set(&mut state, intent.staged(release.clone(), Arc::clone(&staged)));
                    staged
                }
                Err(error) => {
                    tracing::warn!(version = %release.version_text, %error, "update download failed");
                    self.set(&mut state, State::DownloadFailed { release, error });
                    return false;
                }
            }
        };

        if intent == Intent::InstallNow {
            self.install_staged_now(release, staged).await;
        }
        true
    }

    /// Install `staged`, then hand the process to the host.
    async fn install_staged_now(&self, release: Release, staged: Arc<Staged>) {
        let inner = Arc::clone(&self.inner);
        let payload = Arc::clone(&staged);
        let wording = self.wording().install(&release.version_text);
        let installed = tokio::task::spawn_blocking(move || {
            inner.installer.install(payload.reverify()?, InstallMode::Now, &wording)
        })
        .await
        .unwrap_or_else(|error| {
            Err(UpdateError::Install(format!("the install task failed: {error}")))
        });
        self.after_install_now(release, staged, installed);
    }

    /// Relaunch or exit once Install now is over, or keep `staged` for a
    /// retry after a failure. A quit held during the install wins over both:
    /// the next launch runs the new version, or offers the update again.
    fn after_install_now(
        &self,
        release: Release,
        staged: Arc<Staged>,
        installed: Result<Installed, UpdateError>,
    ) {
        let mut state = self.lock();
        let quit_held =
            matches!(*state, State::Installing { run: Run::Now { quit_held: true }, .. });
        match &installed {
            Ok(installed) => {
                tracing::info!(version = %release.version_text, ?installed, quit_held, "update installed");
            }
            Err(error) => {
                tracing::warn!(version = %release.version_text, %error, quit_held, "update install failed");
            }
        }
        let (notice, relaunch) = match installed {
            Ok(installed) => (
                self.notice_for_installed(&installed),
                matches!(installed, Installed::Relaunch { .. }) && !quit_held,
            ),
            // A held quit leaves no window to show the error in.
            Err(error) if quit_held => (self.notice_for_quit(&error), false),
            Err(error) => {
                self.set(&mut state, State::InstallFailed { release, staged, error });
                return;
            }
        };
        *state = State::Exiting;
        drop(state);
        self.leave(notice.as_ref(), relaunch);
    }

    /// Hand the process back to the host once Install now is over: show
    /// `notice` first, if there is one, then relaunch or exit.
    fn leave(&self, notice: Option<&Notice>, relaunch: bool) {
        if let Some(notice) = notice {
            self.inner.host.notify(&notice.title, &notice.body);
        }
        if relaunch {
            self.inner.host.relaunch();
        } else {
            self.inner.host.exit();
        }
    }

    /// What an install that succeeded must tell the user, as the app
    /// relaunches or exits right after it: where the macOS install kept what
    /// it found in the app's place, which no window is left to say.
    fn notice_for_installed(&self, installed: &Installed) -> Option<Notice> {
        match installed {
            Installed::Relaunch { kept_aside } if !kept_aside.is_empty() => {
                Some(self.wording().installed_kept_aside(kept_aside))
            }
            _ => None,
        }
    }

    /// What a failed install must tell the user when the app exits right
    /// after it, which leaves no window to show the error in. A previous app
    /// that could not be put back left nothing at the installed path, and the
    /// notice says where it is (astro-plan-gffqm). An app replaced after
    /// launch got nothing installed, and the next launch would run whatever
    /// is there now: the notice asks for a restart and another install, and
    /// names where what was found in the app's place is kept. Any other
    /// failure left the installed app as it was, and the next launch offers
    /// the update again.
    fn notice_for_quit(&self, error: &UpdateError) -> Option<Notice> {
        match error {
            UpdateError::PreviousAppNotRestored { kept, .. } => {
                Some(self.wording().previous_app_kept(kept))
            }
            UpdateError::AppReplaced { kept, .. } => Some(self.wording().app_replaced(kept)),
            _ => None,
        }
    }

    /// Run the install at quit on its own thread with `wording`, which asks
    /// for administrator rights if it must, with a watchdog that exits at the
    /// ceiling should the install still hold the quit.
    fn spawn_install_on_quit(&self, staged: Arc<Staged>, wording: InstallWording) {
        let installing = self.clone();
        let install = std::thread::Builder::new().name("update-install-on-quit".to_owned()).spawn(
            move || {
                let installed = staged.reverify().and_then(|payload| {
                    installing.inner.installer.install(payload, InstallMode::OnQuit, &wording)
                });
                let notice = match installed {
                    Ok(installed) => installing.notice_for_installed(&installed),
                    Err(error) => {
                        tracing::warn!(%error, "update install at quit failed; the next launch offers the update again");
                        installing.notice_for_quit(&error)
                    }
                };
                installing.exit_after_quit_install(notice.as_ref());
            },
        );
        if let Err(error) = install {
            tracing::warn!(%error, "cannot start the update install at quit; quitting without it");
            self.exit_after_quit_install(None);
            return;
        }
        let watchdog = self.clone();
        let ceiling = self.inner.quit_install_ceiling;
        let spawned = std::thread::Builder::new().name("update-install-watchdog".to_owned()).spawn(
            move || {
                std::thread::sleep(ceiling);
                if watchdog.exit_after_quit_install(None) {
                    tracing::warn!(?ceiling, "update install at quit passed its ceiling; exiting");
                }
            },
        );
        if let Err(error) = spawned {
            tracing::warn!(%error, "cannot start the update install watchdog");
        }
    }

    /// End the install at quit and exit, once, showing `notice` first: `true`
    /// for the caller that did. The state leaves the install before the
    /// notice, so the watchdog cannot exit while the notice is still being
    /// delivered.
    fn exit_after_quit_install(&self, notice: Option<&Notice>) -> bool {
        let mut state = self.lock();
        if !matches!(*state, State::Installing { run: Run::AtQuit, .. }) {
            return false;
        }
        *state = State::Exiting;
        drop(state);
        self.leave(notice, false);
        true
    }

    /// The English detail of the failure the current state shows.
    #[cfg(test)]
    fn error_text(&self) -> Option<String> {
        match &*self.lock() {
            State::CheckFailed(error)
            | State::DownloadFailed { error, .. }
            | State::InstallFailed { error, .. } => Some(error.to_string()),
            _ => None,
        }
    }
}

impl UpdatePort for Updater {
    fn status(&self) -> Latest<UpdateStatus> {
        Latest::new(self.inner.status.subscribe())
    }

    fn stamped_status(&self) -> Latest<StampedStatus> {
        Latest::new(self.inner.stamped.subscribe())
    }

    async fn check(&self, include_candidates: bool) {
        self.check_for_update(include_candidates).await;
    }

    async fn download(&self) -> bool {
        self.advance(Intent::Stage, None).await
    }

    async fn install_now(&self) {
        self.advance(Intent::InstallNow, None).await;
    }
    async fn install_on_quit(&self) {
        self.advance(Intent::InstallOnQuit, None).await;
    }

    async fn install_release_now(&self, version: &str) {
        self.advance(Intent::InstallNow, Some(version)).await;
    }

    async fn install_release_on_quit(&self, version: &str) {
        self.advance(Intent::InstallOnQuit, Some(version)).await;
    }

    fn check_for_launch(&self) -> LaunchCheck {
        self.launch_check()
    }
}

/// Everything an [`Updater`] is built from; tests swap in fakes.
struct Parts {
    current_version: Version,
    endpoints: Vec<Url>,
    key: TrustedKey,
    platform: Platform,
    source: Box<dyn Source>,
    installer: Box<dyn Installer>,
    host: Box<dyn UpdateHost>,
    quit_install_ceiling: Duration,
    locale: ActiveLocale,
}

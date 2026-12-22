// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Updater tests: signature verification, the check and its D8 setting, the
//! port's install flow and the quit gate, against a fake network, installer
//! and host. Payloads are signed with throwaway minisign keys.

use std::collections::VecDeque;
use std::io::{Cursor, Read as _};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use reqwest::Url;
use semver::Version;
use serde_json::json;

use super::http::{BoxFuture, ChunkSink, ReleasesFailure, Source, RELEASE_HOSTS};
use super::install::{InstallMode, InstallWording, Installed, Installer};
use super::manifest::Release;
use super::signature::{self, Payload, Staged, TrustedKey};
use super::{
    manifest, releases, LaunchedApp, Package, Parts, Platform, QuitDecision, UpdateError,
    UpdateFailure, UpdateHost, UpdatePhase, UpdatePort, Updater, UpdaterConfig,
};
use crate::locale::ActiveLocale;

const RELEASE: &str = "0.7.0";
const RUNNING: &str = "0.6.0";
const CANDIDATE: &str = "0.8.0-rc.3";
const PAYLOAD_URL: &str =
    "https://github.com/platevault/platevault/releases/download/v0.7.0/PlateVault_0.7.0_amd64.AppImage";
const STABLE_MANIFEST_URL: &str =
    "https://github.com/platevault/platevault/releases/download/v0.7.0/latest.json";
/// The release list the test updater reads.
const RELEASES_URL: &str =
    "https://api.github.com/repos/platevault/platevault/releases?per_page=100";
/// The legacy static endpoint old clients poll; this client never reads it.
const STATIC_ENDPOINT: &str =
    "https://github.com/platevault/platevault/releases/latest/download/latest.json";
const CANDIDATE_PAYLOAD_URL: &str =
    "https://github.com/platevault/platevault/releases/download/rc/v0.8.0-rc.3/PlateVault_0.8.0-rc.3_amd64.AppImage";
const CANDIDATE_MANIFEST_URL: &str =
    "https://github.com/platevault/platevault/releases/download/rc/v0.8.0-rc.3/latest.json";
const NOTES: &str = "Faster imports.";
/// How long a test waits for something a background thread does.
const WAIT: Duration = Duration::from_secs(10);

fn base64(text: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(text)
}

/// A throwaway minisign key pair.
struct Signer(minisign::KeyPair);

impl Signer {
    fn new() -> Self {
        Self(minisign::KeyPair::generate_unencrypted_keypair().expect("key pair"))
    }

    /// The public key as `tauri.conf.json` stores it.
    fn public_key(&self) -> String {
        base64(&self.0.pk.to_box().expect("public key box").into_string())
    }

    /// A manifest `signature` value for `data`, made like `tauri build` makes
    /// it: prehashed, with the signed version in the trusted comment.
    fn sign_with_comment(&self, data: &[u8], trusted_comment: &str) -> String {
        let signature = minisign::sign(
            Some(&self.0.pk),
            &self.0.sk,
            Cursor::new(data),
            Some(trusted_comment),
            None,
        )
        .expect("sign");
        base64(&signature.into_string())
    }

    fn sign(&self, data: &[u8]) -> String {
        self.sign_for(data, RELEASE)
    }

    fn sign_for(&self, data: &[u8], version: &str) -> String {
        self.sign_with_comment(
            data,
            &format!("timestamp:1760000000\tfile:update\tversion:{version}"),
        )
    }
}

fn manifest_json(version: &str, platforms: &[(&str, &str, &str)]) -> Vec<u8> {
    let platforms: serde_json::Map<_, _> = platforms
        .iter()
        .map(|(key, url, signature)| {
            ((*key).to_owned(), json!({ "url": url, "signature": signature }))
        })
        .collect();
    serde_json::to_vec(&json!({
        "version": version,
        "notes": NOTES,
        "pub_date": "2026-10-15T00:00:00Z",
        "platforms": platforms,
    }))
    .expect("manifest json")
}

/// One entry of the GitHub release list, with fields the client does not
/// read, as the API sends them. `manifest_url` adds a `latest.json` asset.
fn api_release(
    tag: &str,
    draft: bool,
    prerelease: bool,
    manifest_url: Option<&str>,
) -> serde_json::Value {
    let mut assets = vec![json!({
        "id": 1,
        "name": "PlateVault_amd64.AppImage",
        "browser_download_url": "https://github.com/platevault/platevault/releases/download/x/PlateVault_amd64.AppImage",
    })];
    if let Some(url) = manifest_url {
        assets.push(
            json!({ "id": 2, "name": "latest.json", "size": 4096, "browser_download_url": url }),
        );
    }
    json!({
        "id": 7,
        "tag_name": tag,
        "draft": draft,
        "prerelease": prerelease,
        "published_at": if draft { serde_json::Value::Null } else { json!("2026-12-01T00:00:00Z") },
        "body": "notes",
        "assets": assets,
    })
}

fn release_list(releases: &[serde_json::Value]) -> Vec<u8> {
    serde_json::to_vec(releases).expect("release list json")
}

/// How the fake GitHub release list answers.
enum FakeReleases {
    List(Vec<u8>),
    RateLimited { reset: Option<u64> },
}

/// The version a test manifest announces, as its release tag names it.
fn manifest_version(bytes: &[u8]) -> String {
    serde_json::from_slice::<serde_json::Value>(bytes)
        .ok()
        .and_then(|manifest| manifest["version"].as_str().map(str::to_owned))
        .map_or_else(|| RELEASE.to_owned(), |version| version.trim_start_matches('v').to_owned())
}

/// The network: the GitHub release list, the manifests it points at and one
/// payload. The stable manifest is also served at the legacy static endpoint,
/// as GitHub serves it there for old clients.
struct FakeSource {
    payload: Vec<u8>,
    /// `None` fails the request as a network error.
    releases: Option<FakeReleases>,
    /// Manifests served at their own URL, the first match winning.
    manifests: Vec<(Url, Vec<u8>)>,
    manifest_requests: Mutex<Vec<Url>>,
    release_list_requests: Mutex<Vec<Url>>,
    downloads: Mutex<Vec<Url>>,
}

impl FakeSource {
    /// `manifest` as the one published stable release, listed under the tag
    /// its version names; `None` lists no release.
    fn new(manifest: Option<Vec<u8>>, payload: &[u8]) -> Arc<Self> {
        let releases: Vec<_> =
            manifest.iter().map(|bytes| stable_release(&manifest_version(bytes))).collect();
        Self::with_candidates(manifest, payload, listing(&releases), Vec::new())
    }

    /// The release list `releases`, the manifests `manifests`, and `stable`
    /// at `STABLE_MANIFEST_URL` and the legacy static endpoint.
    fn with_candidates(
        stable: Option<Vec<u8>>,
        payload: &[u8],
        releases: impl Into<Option<FakeReleases>>,
        manifests: Vec<(&str, Vec<u8>)>,
    ) -> Arc<Self> {
        let mut served: Vec<(Url, Vec<u8>)> =
            manifests.into_iter().map(|(served, bytes)| (url(served), bytes)).collect();
        if let Some(stable) = stable {
            served.push((url(STABLE_MANIFEST_URL), stable.clone()));
            served.push((url(STATIC_ENDPOINT), stable));
        }
        Arc::new(Self {
            payload: payload.to_vec(),
            releases: releases.into(),
            manifests: served,
            manifest_requests: Mutex::default(),
            release_list_requests: Mutex::default(),
            downloads: Mutex::default(),
        })
    }

    /// A release of `payload` signed by `signer` for the `AppImage` entry.
    fn release(signer: &Signer, payload: &[u8]) -> Arc<Self> {
        let signature = signer.sign(payload);
        Self::new(
            Some(manifest_json(RELEASE, &[("linux-x86_64-appimage", PAYLOAD_URL, &signature)])),
            payload,
        )
    }

    fn manifest_requests(&self) -> usize {
        self.manifest_requests.lock().expect("manifests").len()
    }

    /// Every manifest read, in order.
    fn manifest_urls(&self) -> Vec<Url> {
        self.manifest_requests.lock().expect("manifests").clone()
    }

    fn release_list_requests(&self) -> Vec<Url> {
        self.release_list_requests.lock().expect("release lists").clone()
    }

    fn downloads(&self) -> usize {
        self.downloads.lock().expect("downloads").len()
    }

    fn download_requests(&self) -> Vec<Url> {
        self.downloads.lock().expect("downloads").clone()
    }
}

impl Source for Arc<FakeSource> {
    /// The app's rule: HTTPS on one of GitHub's release asset hosts.
    fn is_release_asset(&self, url: &Url) -> bool {
        url.scheme() == "https" && url.host_str().is_some_and(|host| RELEASE_HOSTS.contains(&host))
    }

    fn manifest<'a>(&'a self, url: &'a Url) -> BoxFuture<'a, Result<Vec<u8>, UpdateError>> {
        self.manifest_requests.lock().expect("manifests").push(url.clone());
        let served = self.manifests.iter().find(|(served, _)| served == url);
        Box::pin(async move {
            match served {
                Some((_, bytes)) => Ok(bytes.clone()),
                None => Err(UpdateError::Network(format!("{url}: 404 Not Found"))),
            }
        })
    }

    fn releases<'a>(&'a self, url: &'a Url) -> BoxFuture<'a, Result<Vec<u8>, ReleasesFailure>> {
        self.release_list_requests.lock().expect("release lists").push(url.clone());
        Box::pin(async move {
            match &self.releases {
                Some(FakeReleases::List(bytes)) => Ok(bytes.clone()),
                Some(FakeReleases::RateLimited { reset }) => {
                    Err(ReleasesFailure::RateLimited { reset: *reset })
                }
                None => Err(ReleasesFailure::Other(UpdateError::Network("offline".to_owned()))),
            }
        })
    }

    fn download<'a>(
        &'a self,
        url: &'a Url,
        sink: &'a mut ChunkSink<'_>,
    ) -> BoxFuture<'a, Result<(), UpdateError>> {
        self.downloads.lock().expect("downloads").push(url.clone());
        Box::pin(async move {
            // Two chunks, so the streaming verifier sees a split payload.
            let (head, tail) = self.payload.split_at(self.payload.len() / 2);
            sink(head)?;
            sink(tail)?;
            Ok(())
        })
    }
}

/// The OS installer: records each call, its payload and its administrator
/// prompt, answers from a queue (default `Relaunch`), and blocks while a gate
/// is set.
#[derive(Default)]
struct FakeInstaller {
    results: Mutex<VecDeque<Result<Installed, UpdateError>>>,
    calls: Mutex<Vec<(InstallMode, Vec<u8>)>>,
    wordings: Mutex<Vec<InstallWording>>,
    gate: Mutex<Option<mpsc::Receiver<()>>>,
}

impl FakeInstaller {
    fn answering(results: Vec<Result<Installed, UpdateError>>) -> Arc<Self> {
        Arc::new(Self { results: Mutex::new(results.into()), ..Self::default() })
    }

    /// An installer that blocks until the returned sender sends or drops.
    fn blocked() -> (Arc<Self>, mpsc::Sender<()>) {
        let (release, gate) = mpsc::channel();
        (Arc::new(Self { gate: Mutex::new(Some(gate)), ..Self::default() }), release)
    }

    fn calls(&self) -> Vec<(InstallMode, Vec<u8>)> {
        self.calls.lock().expect("calls").clone()
    }

    fn wordings(&self) -> Vec<InstallWording> {
        self.wordings.lock().expect("wordings").clone()
    }
}

impl Installer for Arc<FakeInstaller> {
    fn install(
        &self,
        mut payload: Payload<'_>,
        mode: InstallMode,
        wording: &InstallWording,
    ) -> Result<Installed, UpdateError> {
        let mut bytes = Vec::new();
        payload.reader().read_to_end(&mut bytes).expect("staged payload");
        self.calls.lock().expect("calls").push((mode, bytes));
        self.wordings.lock().expect("wordings").push(wording.clone());
        let gate = self.gate.lock().expect("gate").take();
        if let Some(gate) = gate {
            let _ = gate.recv();
        }
        self.results
            .lock()
            .expect("results")
            .pop_front()
            .unwrap_or_else(|| Ok(Installed::relaunch()))
    }
}

/// `bytes` staged for `package` as a download would stage it: signed with a
/// throwaway key and verified.
pub(super) async fn stage(package: Package, bytes: &[u8]) -> Staged {
    let signer = Signer::new();
    let release = Release {
        version_text: RELEASE.to_owned(),
        notes: None,
        url: Url::parse(PAYLOAD_URL).expect("url"),
        signature: signer.sign(bytes),
    };
    let source = FakeSource::new(None, bytes);
    let key = TrustedKey::from_config(&signer.public_key()).expect("key");
    signature::download_verified(&source, &release, package, &key).await.expect("staged")
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum HostCall {
    Relaunch,
    Exit,
    Notify { title: String, body: String },
}

/// Records each call; `notify` takes `notify_delay` first, as the OS can take
/// a while to accept a notification.
struct FakeHost {
    calls: Mutex<mpsc::Sender<HostCall>>,
    notify_delay: Duration,
}

impl UpdateHost for FakeHost {
    fn relaunch(&self) {
        let _ = self.calls.lock().expect("host").send(HostCall::Relaunch);
    }

    fn exit(&self) {
        let _ = self.calls.lock().expect("host").send(HostCall::Exit);
    }

    fn notify(&self, title: &str, body: &str) {
        std::thread::sleep(self.notify_delay);
        let call = HostCall::Notify { title: title.to_owned(), body: body.to_owned() };
        let _ = self.calls.lock().expect("host").send(call);
    }
}

fn test_platform(package: Option<Package>) -> Platform {
    Platform { os: "linux", arch: "x86_64", package }
}

struct Rig {
    updater: Updater,
    locale: ActiveLocale,
    host: mpsc::Receiver<HostCall>,
}

impl Rig {
    fn new(signer: &Signer, source: &Arc<FakeSource>, installer: Box<dyn Installer>) -> Self {
        Self::build(signer, source, installer, Some(Package::AppImage), WAIT)
    }

    fn build(
        signer: &Signer,
        source: &Arc<FakeSource>,
        installer: Box<dyn Installer>,
        package: Option<Package>,
        quit_install_ceiling: Duration,
    ) -> Self {
        Self::with_host(signer, source, installer, package, quit_install_ceiling, Duration::ZERO)
    }

    /// [`Self::build`] with a host whose `notify` takes `notify_delay`.
    fn with_host(
        signer: &Signer,
        source: &Arc<FakeSource>,
        installer: Box<dyn Installer>,
        package: Option<Package>,
        quit_install_ceiling: Duration,
        notify_delay: Duration,
    ) -> Self {
        let (calls, host) = mpsc::channel();
        let locale = ActiveLocale::new();
        let updater = Updater::assemble(Parts {
            current_version: Version::parse(RUNNING).expect("version"),
            releases: url(RELEASES_URL),
            key: TrustedKey::from_config(&signer.public_key()).expect("key"),
            platform: test_platform(package),
            source: Box::new(Arc::clone(source)),
            installer,
            host: Box::new(FakeHost { calls: Mutex::new(calls), notify_delay }),
            quit_install_ceiling,
            locale: locale.clone(),
        });
        Self { updater, locale, host }
    }

    fn phase(&self) -> UpdatePhase {
        self.updater.current_status().phase
    }

    fn host_calls(&self) -> Vec<HostCall> {
        self.host.try_iter().collect()
    }

    fn next_host_call(&self) -> HostCall {
        self.host.recv_timeout(WAIT).expect("a host call")
    }
}

// ── The check ───────────────────────────────────────────────────────────────

#[tokio::test]
async fn a_newer_release_is_offered_with_its_version_and_notes() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));

    rig.updater.check(false).await;

    let status = rig.updater.current_status();
    assert_eq!(status.phase, UpdatePhase::Available);
    assert_eq!(status.version.as_deref(), Some(RELEASE));
    assert_eq!(status.body.as_deref(), Some(NOTES));
    assert_eq!(source.downloads(), 0, "a check never downloads");
}

#[tokio::test]
async fn a_release_that_is_not_newer_is_up_to_date() {
    let signer = Signer::new();
    let source = FakeSource::new(
        Some(manifest_json(RUNNING, &[("linux-x86_64-appimage", PAYLOAD_URL, "unused")])),
        b"",
    );
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));
    rig.updater.check(false).await;
    assert_eq!(rig.phase(), UpdatePhase::UpToDate);
}

#[tokio::test]
async fn an_empty_release_list_is_up_to_date() {
    let signer = Signer::new();
    let source = FakeSource::new(None, b"");
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));
    rig.updater.check(false).await;
    assert_eq!(rig.phase(), UpdatePhase::UpToDate);
}

#[tokio::test]
async fn a_manifest_without_this_platform_fails_the_check() {
    let signer = Signer::new();
    let source = FakeSource::new(
        Some(manifest_json(RELEASE, &[("windows-x86_64-nsis", PAYLOAD_URL, "unused")])),
        b"",
    );
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));
    rig.updater.check(false).await;
    let status = rig.updater.current_status();
    assert_eq!(status.phase, UpdatePhase::CheckFailed);
    assert_eq!(status.error, Some(UpdateFailure::Manifest), "a code, not an English sentence");
    let detail = rig.updater.error_text().expect("detail");
    assert!(detail.contains("linux-x86_64-appimage or linux-x86_64"), "{detail}");
}

#[tokio::test]
async fn a_payload_url_that_is_not_https_fails_the_check() {
    let signer = Signer::new();
    let signature = signer.sign(b"new AppImage");
    let source = FakeSource::new(
        Some(manifest_json(
            RELEASE,
            &[("linux-x86_64-appimage", "http://example.test/PlateVault.AppImage", &signature)],
        )),
        b"new AppImage",
    );
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));
    rig.updater.check(false).await;
    assert_eq!(rig.updater.current_status().error, Some(UpdateFailure::Manifest));
    let detail = rig.updater.error_text().expect("detail");
    assert!(detail.contains("is not an HTTPS URL"), "{detail}");
    assert_eq!(source.downloads(), 0);
}

#[test]
fn the_package_entry_wins_over_the_bare_platform_entry() {
    let manifest = manifest_json(
        RELEASE,
        &[
            ("linux-x86_64", "https://example.test/bare", "bare-sig"),
            ("linux-x86_64-appimage", "https://example.test/appimage", "appimage-sig"),
        ],
    );
    let current = Version::parse(RUNNING).expect("version");
    let release =
        manifest::newer_release(&manifest, &current, &test_platform(Some(Package::AppImage)))
            .expect("manifest")
            .expect("newer");
    assert_eq!(release.url.as_str(), "https://example.test/appimage");
    assert_eq!(release.signature, "appimage-sig");
}

#[test]
fn the_bare_platform_entry_is_the_fallback() {
    let manifest =
        manifest_json(RELEASE, &[("linux-x86_64", "https://example.test/bare", "bare-sig")]);
    let current = Version::parse(RUNNING).expect("version");
    for package in [Some(Package::AppImage), None] {
        let release = manifest::newer_release(&manifest, &current, &test_platform(package))
            .expect("manifest")
            .expect("newer");
        assert_eq!(release.url.as_str(), "https://example.test/bare", "{package:?}");
    }
}

// ── Release candidates (astro-plan-e1axw) ───────────────────────────────────
// A candidate is built as X.Y.Z-rc.N, so once X.Y.Z is released its install
// is offered X.Y.Z, and a release is never offered one of its candidates.

#[test]
fn a_release_candidate_is_offered_its_release() {
    let manifest =
        manifest_json(RELEASE, &[("linux-x86_64", "https://example.test/bare", "bare-sig")]);
    let candidate = Version::parse("0.7.0-rc.1").expect("version");
    let release = manifest::newer_release(&manifest, &candidate, &test_platform(None))
        .expect("manifest")
        .expect("the release is newer than its candidate");
    assert_eq!(release.version_text, RELEASE);
}

#[test]
fn a_release_is_not_offered_its_candidate() {
    let manifest =
        manifest_json("0.7.0-rc.1", &[("linux-x86_64", "https://example.test/bare", "bare-sig")]);
    let current = Version::parse(RELEASE).expect("version");
    let offered =
        manifest::newer_release(&manifest, &current, &test_platform(None)).expect("manifest");
    assert_eq!(offered, None);
}

// ── Dev builds ──────────────────────────────────────────────────────────────
// A build not made from a release tag carries the version files of the last
// release on its branch, which can be older than a stable already shipped from
// a release branch (main reads 0.6.0 while 0.6.1 is out). It is ahead of every
// release of its own line, so it is only offered the next line.

#[test]
fn a_dev_build_is_not_offered_a_patch_of_its_own_line() {
    let manifest = manifest_json("0.6.1", &[("linux-x86_64", "https://example.test/bare", "sig")]);
    let current = super::dev_build_baseline(&Version::parse("0.6.0").expect("version"));
    let offered =
        manifest::newer_release(&manifest, &current, &test_platform(None)).expect("manifest");
    assert_eq!(offered, None);
}

#[test]
fn a_dev_build_is_still_offered_the_next_release_line() {
    for next in ["0.7.0", "0.7.0-rc.1"] {
        let manifest = manifest_json(next, &[("linux-x86_64", "https://example.test/bare", "sig")]);
        let current = super::dev_build_baseline(&Version::parse("0.6.0").expect("version"));
        let offered =
            manifest::newer_release(&manifest, &current, &test_platform(None)).expect("manifest");
        assert_eq!(offered.map(|release| release.version_text), Some(next.to_owned()));
    }
}

// ── Discovery through the GitHub release list ──────────────────────────────
// Every check reads one page of the release list and then the chosen
// release's own latest.json: the newest published vX.Y.Z, or with "Include
// release candidates" the newest of those and the rc/vX.Y.Z-rc.N
// prereleases (docs/release/release-candidates.md). Nothing falls back to the
// legacy static endpoint, which stable releases still carry for old clients.

/// The newest stable release is `stable_version`; the release list is
/// `releases`, and `CANDIDATE_MANIFEST_URL` serves CANDIDATE's own manifest.
/// Both payloads are the same bytes, each signed for its own version.
fn candidate_source(
    signer: &Signer,
    stable_version: &str,
    releases: impl Into<Option<FakeReleases>>,
) -> Arc<FakeSource> {
    let payload = b"new AppImage";
    let stable = manifest_json(
        stable_version,
        &[("linux-x86_64-appimage", PAYLOAD_URL, &signer.sign_for(payload, stable_version))],
    );
    FakeSource::with_candidates(
        Some(stable),
        payload,
        releases,
        vec![(CANDIDATE_MANIFEST_URL, candidate_manifest(signer))],
    )
}

/// CANDIDATE's own latest.json, its payload signed for CANDIDATE.
fn candidate_manifest(signer: &Signer) -> Vec<u8> {
    let signature = signer.sign_for(b"new AppImage", CANDIDATE);
    manifest_json(CANDIDATE, &[("linux-x86_64-appimage", CANDIDATE_PAYLOAD_URL, &signature)])
}

fn listing(releases: &[serde_json::Value]) -> FakeReleases {
    FakeReleases::List(release_list(releases))
}

/// CANDIDATE's published prerelease, with its latest.json.
fn published_candidate() -> serde_json::Value {
    api_release("rc/v0.8.0-rc.3", false, true, Some(CANDIDATE_MANIFEST_URL))
}

/// The published stable release `vversion`, its latest.json at
/// `STABLE_MANIFEST_URL`.
fn stable_release(version: &str) -> serde_json::Value {
    api_release(&format!("v{version}"), false, false, Some(STABLE_MANIFEST_URL))
}

/// Where the release `tag` serves its latest.json.
fn manifest_at(tag: &str) -> String {
    format!("https://github.com/platevault/platevault/releases/download/{tag}/latest.json")
}

/// `version`'s latest.json, its `AppImage` payload signed for `version`.
fn signed_manifest(signer: &Signer, version: &str) -> Vec<u8> {
    let signature = signer.sign_for(b"new AppImage", version);
    manifest_json(version, &[("linux-x86_64-appimage", PAYLOAD_URL, &signature)])
}

fn url(text: &str) -> Url {
    Url::parse(text).expect("url")
}

#[tokio::test]
async fn the_stable_channel_offers_the_newest_published_stable_release() {
    let signer = Signer::new();
    let newest = manifest_at("v0.7.1");
    let source = FakeSource::with_candidates(
        Some(signed_manifest(&signer, RELEASE)),
        b"new AppImage",
        listing(&[
            api_release("v0.9.0", true, false, Some(&manifest_at("v0.9.0"))),
            api_release("v0.8.5", false, true, Some(&manifest_at("v0.8.5"))),
            api_release("v0.8.x", false, false, Some(&manifest_at("v0.8.x"))),
            api_release("0.8.2", false, false, Some(&manifest_at("0.8.2"))),
            api_release("v0.8.1-rc.1", false, false, Some(&manifest_at("v0.8.1-rc.1"))),
            api_release("v0.8.0+build.1", false, false, Some(&manifest_at("v0.8.0+build.1"))),
            published_candidate(),
            api_release("v0.7.1", false, false, Some(&newest)),
            stable_release(RELEASE),
        ]),
        vec![(newest.as_str(), signed_manifest(&signer, "0.7.1"))],
    );
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));

    rig.updater.check(false).await;

    let status = rig.updater.current_status();
    assert_eq!((status.phase, status.version.as_deref()), (UpdatePhase::Available, Some("0.7.1")));
    assert_eq!(source.release_list_requests(), [url(RELEASES_URL)]);
    assert_eq!(source.manifest_urls(), [url(&newest)], "only the chosen release's manifest");
}

#[tokio::test]
async fn the_rc_channel_offers_a_stable_release_newer_than_every_candidate() {
    let signer = Signer::new();
    let newest = manifest_at("v0.8.0");
    let source = FakeSource::with_candidates(
        Some(signed_manifest(&signer, RELEASE)),
        b"new AppImage",
        listing(&[
            published_candidate(),
            api_release("v0.8.0", false, false, Some(&newest)),
            stable_release(RELEASE),
        ]),
        vec![
            (newest.as_str(), signed_manifest(&signer, "0.8.0")),
            (CANDIDATE_MANIFEST_URL, candidate_manifest(&signer)),
        ],
    );
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));

    rig.updater.check(true).await;

    assert_eq!(rig.updater.current_status().version.as_deref(), Some("0.8.0"));
    assert_eq!(source.manifest_urls(), [url(&newest)]);
}

#[tokio::test]
async fn an_opted_in_check_offers_a_candidate_newer_than_stable() {
    let signer = Signer::new();
    let source = candidate_source(
        &signer,
        RELEASE,
        listing(&[published_candidate(), stable_release(RELEASE)]),
    );
    let installer = FakeInstaller::answering(vec![]);
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));

    rig.updater.check(true).await;

    assert_eq!(rig.updater.current_status().version.as_deref(), Some(CANDIDATE));
    assert_eq!(source.release_list_requests(), [url(RELEASES_URL)]);
    assert_eq!(source.manifest_urls(), [url(CANDIDATE_MANIFEST_URL)]);
    rig.updater.install_now().await;
    assert_eq!(installer.calls().len(), 1, "the candidate's payload verified and installed");
    assert_eq!(
        source.download_requests(),
        [url(CANDIDATE_PAYLOAD_URL)],
        "the candidate's own payload"
    );
}

/// The static endpoint still serves a newer release, as it does for old
/// clients, but the release list has none: no channel reads the endpoint.
#[tokio::test]
async fn a_check_never_reads_the_legacy_static_endpoint() {
    let signer = Signer::new();
    let source = FakeSource::with_candidates(
        Some(signed_manifest(&signer, RELEASE)),
        b"new AppImage",
        listing(&[]),
        Vec::new(),
    );
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));

    for include_candidates in [false, true] {
        rig.updater.check(include_candidates).await;
        assert_eq!(rig.phase(), UpdatePhase::UpToDate, "candidates {include_candidates}");
    }
    assert_eq!(source.manifest_urls(), [] as [Url; 0]);
}

/// 100 candidates fill the one page a check reads; the stable release
/// behind them is not on it, and no second page is asked for.
#[tokio::test]
async fn a_check_reads_one_page_of_the_release_list() {
    let signer = Signer::new();
    let page: Vec<_> = (1..=100)
        .map(|number| api_release(&format!("rc/v0.9.0-rc.{number}"), false, true, None))
        .collect();
    let source = FakeSource::with_candidates(
        Some(signed_manifest(&signer, RELEASE)),
        b"new AppImage",
        listing(&page),
        Vec::new(),
    );
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));

    rig.updater.check(false).await;

    assert_eq!(rig.phase(), UpdatePhase::UpToDate);
    assert_eq!(source.release_list_requests(), [url(RELEASES_URL)]);
    assert_eq!(source.manifest_urls(), [] as [Url; 0]);
}

/// A record that leaves out `field` says nothing about whether it is a
/// draft, a prerelease, published or has a manifest, so the whole list is
/// malformed: neither it nor the valid older release beside it is offered.
#[tokio::test]
async fn a_release_record_missing_a_required_field_fails_the_check() {
    let signer = Signer::new();
    for field in ["draft", "prerelease", "published_at", "assets"] {
        let newest = manifest_at("v0.8.0");
        let mut record = api_release("v0.8.0", false, false, Some(&newest));
        record.as_object_mut().expect("record").remove(field);
        let source = FakeSource::with_candidates(
            Some(signed_manifest(&signer, RELEASE)),
            b"new AppImage",
            listing(&[record, stable_release(RELEASE)]),
            vec![(newest.as_str(), signed_manifest(&signer, "0.8.0"))],
        );

        let rig = assert_check_fails(&source, &signer, false, UpdateFailure::Manifest).await;

        assert_eq!(source.manifest_urls(), [] as [Url; 0], "without {field}");
        let detail = rig.updater.error_text().expect("detail");
        assert!(detail.contains(field), "without {field}: {detail}");
    }
}

/// `published_at: null` is how the API lists a draft: skipped, not malformed.
#[tokio::test]
async fn a_release_with_a_null_publication_date_is_skipped() {
    let signer = Signer::new();
    let mut unpublished = api_release("v0.8.0", false, false, Some(&manifest_at("v0.8.0")));
    unpublished["published_at"] = serde_json::Value::Null;
    let source =
        candidate_source(&signer, RELEASE, listing(&[unpublished, stable_release(RELEASE)]));
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));

    rig.updater.check(false).await;

    assert_eq!(rig.updater.current_status().version.as_deref(), Some(RELEASE));
    assert_eq!(source.manifest_urls(), [url(STABLE_MANIFEST_URL)]);
}

/// The client asks for 100 releases; an answer with more is not the page it
/// asked for, so nothing on it is offered.
#[tokio::test]
async fn a_release_list_longer_than_one_page_fails_the_check() {
    let signer = Signer::new();
    let mut page: Vec<_> = (1..=100)
        .map(|number| api_release(&format!("rc/v0.9.0-rc.{number}"), false, true, None))
        .collect();
    page.push(stable_release(RELEASE));
    let source = candidate_source(&signer, RELEASE, listing(&page));

    let rig = assert_check_fails(&source, &signer, false, UpdateFailure::Manifest).await;

    assert_eq!(source.manifest_urls(), [] as [Url; 0]);
    let detail = rig.updater.error_text().expect("detail");
    assert!(detail.contains("101"), "{detail}");
}

#[tokio::test]
async fn a_release_without_latest_json_is_not_offered() {
    let signer = Signer::new();
    let source = FakeSource::with_candidates(
        Some(signed_manifest(&signer, "0.8.0")),
        b"new AppImage",
        listing(&[api_release("v0.8.0", false, false, None)]),
        Vec::new(),
    );
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));

    rig.updater.check(false).await;

    assert_eq!(rig.phase(), UpdatePhase::UpToDate);
    assert_eq!(source.manifest_urls(), [] as [Url; 0]);
}

#[tokio::test]
async fn a_release_without_latest_json_leaves_the_next_newest_offered() {
    let signer = Signer::new();
    let source = candidate_source(
        &signer,
        RELEASE,
        listing(&[api_release("v0.8.0", false, false, None), stable_release(RELEASE)]),
    );
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));

    rig.updater.check(false).await;

    assert_eq!(rig.updater.current_status().version.as_deref(), Some(RELEASE));
    assert_eq!(source.manifest_urls(), [url(STABLE_MANIFEST_URL)]);
}

#[tokio::test]
async fn a_release_older_than_this_copy_is_not_offered() {
    let signer = Signer::new();
    let source = FakeSource::with_candidates(
        Some(signed_manifest(&signer, RELEASE)),
        b"new AppImage",
        listing(&[stable_release("0.5.0"), api_release("rc/v0.5.1-rc.1", false, true, None)]),
        Vec::new(),
    );
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));

    rig.updater.check(true).await;

    assert_eq!(rig.phase(), UpdatePhase::UpToDate);
    assert_eq!(source.manifest_urls(), [] as [Url; 0], "the tag decides; no manifest is read");
}

#[tokio::test]
async fn a_manifest_announcing_an_older_version_than_its_tag_fails_the_check() {
    let signer = Signer::new();
    let newest = manifest_at("v0.8.0");
    let source = FakeSource::with_candidates(
        Some(signed_manifest(&signer, RELEASE)),
        b"new AppImage",
        listing(&[api_release("v0.8.0", false, false, Some(&newest))]),
        vec![(newest.as_str(), signed_manifest(&signer, "0.5.0"))],
    );

    let rig = assert_check_fails(&source, &signer, false, UpdateFailure::Manifest).await;

    let detail = rig.updater.error_text().expect("detail");
    assert!(detail.contains("announces"), "{detail}");
}

/// A check that ends in `failure`: no offer, and no other release in its
/// place.
async fn assert_check_fails(
    source: &Arc<FakeSource>,
    signer: &Signer,
    include_candidates: bool,
    failure: UpdateFailure,
) -> Rig {
    let rig = Rig::new(signer, source, Box::new(FakeInstaller::answering(vec![])));
    rig.updater.check(include_candidates).await;
    let status = rig.updater.current_status();
    assert_eq!(
        (status.phase, status.version, status.error),
        (UpdatePhase::CheckFailed, None, Some(failure))
    );
    assert_eq!(source.downloads(), 0);
    rig
}

#[tokio::test]
async fn a_bad_manifest_on_the_chosen_release_fails_the_check_without_a_fallback() {
    let signer = Signer::new();
    let newest = manifest_at("v0.8.0");
    let source = FakeSource::with_candidates(
        Some(signed_manifest(&signer, RELEASE)),
        b"new AppImage",
        listing(&[
            published_candidate(),
            api_release("v0.8.0", false, false, Some(&newest)),
            stable_release(RELEASE),
        ]),
        vec![
            (newest.as_str(), b"not json".to_vec()),
            (CANDIDATE_MANIFEST_URL, candidate_manifest(&signer)),
        ],
    );

    assert_check_fails(&source, &signer, true, UpdateFailure::Manifest).await;

    assert_eq!(source.manifest_urls(), [url(&newest)], "neither the candidate nor stable is read");
}

#[tokio::test]
async fn a_candidate_payload_off_the_github_release_hosts_fails_the_check() {
    let signer = Signer::new();
    let signature = signer.sign_for(b"new AppImage", CANDIDATE);
    let foreign = manifest_json(
        CANDIDATE,
        &[("linux-x86_64-appimage", "https://example.org/PlateVault.AppImage", &signature)],
    );
    let source = FakeSource::with_candidates(
        Some(signed_manifest(&signer, RELEASE)),
        b"new AppImage",
        listing(&[published_candidate(), stable_release(RELEASE)]),
        vec![(CANDIDATE_MANIFEST_URL, foreign)],
    );

    let rig = assert_check_fails(&source, &signer, true, UpdateFailure::Manifest).await;

    let detail = rig.updater.error_text().expect("detail");
    assert!(detail.contains("not on the GitHub release hosts"), "{detail}");
}

#[tokio::test]
async fn a_stable_payload_off_the_github_release_hosts_fails_the_check() {
    let signer = Signer::new();
    let signature = signer.sign(b"new AppImage");
    let source = FakeSource::new(
        Some(manifest_json(
            RELEASE,
            &[("linux-x86_64-appimage", "https://example.org/PlateVault.AppImage", &signature)],
        )),
        b"new AppImage",
    );

    assert_check_fails(&source, &signer, false, UpdateFailure::Manifest).await;
}

#[tokio::test]
async fn a_rate_limited_release_list_fails_checks_until_it_resets() {
    let signer = Signer::new();
    let reset = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_secs()
        + 3600;
    let source =
        candidate_source(&signer, RELEASE, FakeReleases::RateLimited { reset: Some(reset) });
    let rig = assert_check_fails(&source, &signer, false, UpdateFailure::Network).await;

    rig.updater.check(true).await;

    assert_eq!(source.release_list_requests().len(), 1, "no second request before the reset");
    assert_eq!(rig.phase(), UpdatePhase::CheckFailed);
    assert_eq!(source.manifest_urls(), [] as [Url; 0]);
}

#[tokio::test]
async fn a_rate_limit_reset_past_the_clock_pauses_nothing() {
    let signer = Signer::new();
    let source =
        candidate_source(&signer, RELEASE, FakeReleases::RateLimited { reset: Some(u64::MAX) });
    let rig = assert_check_fails(&source, &signer, true, UpdateFailure::Network).await;

    rig.updater.check(true).await;

    assert_eq!(source.release_list_requests().len(), 2);
}

#[tokio::test]
async fn a_rate_limit_that_has_reset_is_asked_again() {
    let signer = Signer::new();
    let source = candidate_source(&signer, RELEASE, FakeReleases::RateLimited { reset: Some(1) });
    let rig = assert_check_fails(&source, &signer, true, UpdateFailure::Network).await;

    rig.updater.check(true).await;

    assert_eq!(source.release_list_requests().len(), 2);
}

#[tokio::test]
async fn a_malformed_release_list_fails_the_check() {
    let signer = Signer::new();
    let source = candidate_source(&signer, RELEASE, FakeReleases::List(b"{\"message\":".to_vec()));
    assert_check_fails(&source, &signer, false, UpdateFailure::Manifest).await;
    assert_eq!(source.manifest_urls(), [] as [Url; 0]);
}

#[tokio::test]
async fn an_unreachable_release_list_fails_the_check() {
    let signer = Signer::new();
    let source = candidate_source(&signer, RELEASE, None);
    assert_check_fails(&source, &signer, true, UpdateFailure::Network).await;
    assert_eq!(source.manifest_urls(), [] as [Url; 0]);
}

#[tokio::test]
async fn a_candidate_manifest_off_github_https_is_not_fetched() {
    for foreign in [
        "http://github.com/platevault/platevault/releases/download/rc/v0.8.0-rc.3/latest.json",
        "https://example.org/rc/v0.8.0-rc.3/latest.json",
        "https://github.com.example.org/latest.json",
    ] {
        let signer = Signer::new();
        let source = candidate_source(
            &signer,
            RELEASE,
            listing(&[
                api_release("rc/v0.8.0-rc.3", false, true, Some(foreign)),
                stable_release(RELEASE),
            ]),
        );
        assert_check_fails(&source, &signer, true, UpdateFailure::Manifest).await;
        assert_eq!(source.manifest_urls(), [] as [Url; 0], "{foreign} was fetched");
    }
}

#[tokio::test]
async fn a_candidate_manifest_for_another_version_fails_the_check() {
    let signer = Signer::new();
    let source = candidate_source(
        &signer,
        RELEASE,
        listing(&[
            api_release("rc/v0.9.0-rc.1", false, true, Some(CANDIDATE_MANIFEST_URL)),
            stable_release(RELEASE),
        ]),
    );
    assert_check_fails(&source, &signer, true, UpdateFailure::Manifest).await;
}

#[test]
fn the_rc_channel_chooses_the_newest_published_release_or_candidate_with_a_manifest() {
    let list = release_list(&[
        api_release("rc/v0.9.0-rc.1", true, true, Some(&manifest_at("rc/v0.9.0-rc.1"))),
        api_release("v0.9.0-beta.1", false, true, Some(&manifest_at("v0.9.0-beta.1"))),
        api_release("rc/v0.9.0-beta.1", false, true, Some(&manifest_at("rc/v0.9.0-beta.1"))),
        api_release("rc/v0.9.0-rc.2", false, false, Some(&manifest_at("rc/v0.9.0-rc.2"))),
        api_release("rc/v0.9.0-rc.3", false, true, None),
        api_release("v0.8.0", false, true, Some(&manifest_at("v0.8.0"))),
        api_release("rc/v0.8.0-rc.2", false, true, Some(&manifest_at("rc/v0.8.0-rc.2"))),
        api_release("rc/v0.8.0-rc.10", false, true, Some(&manifest_at("rc/v0.8.0-rc.10"))),
        api_release("v0.7.0", false, false, Some(&manifest_at("v0.7.0"))),
    ]);
    let chosen = releases::newest_release(&list, true).expect("list").expect("a release");
    assert_eq!(chosen.tag, "rc/v0.8.0-rc.10");
    assert_eq!(chosen.version, Version::parse("0.8.0-rc.10").expect("version"));
    assert_eq!(chosen.manifest_url, url(&manifest_at("rc/v0.8.0-rc.10")));

    let chosen = releases::newest_release(&list, false).expect("list").expect("a release");
    assert_eq!(chosen.tag, "v0.7.0", "the stable channel skips every prerelease");
}

#[test]
fn a_release_list_without_an_eligible_release_chooses_none() {
    let list = release_list(&[published_candidate(), api_release("v0.9.0", true, false, None)]);
    assert_eq!(releases::newest_release(&list, false).expect("list"), None);
    assert_eq!(releases::newest_release(b"[]", true).expect("list"), None);
}

#[test]
fn a_release_list_that_is_not_a_list_is_malformed() {
    let error = releases::newest_release(b"{\"message\":\"Not Found\"}", true).expect_err("object");
    assert!(
        matches!(&error, UpdateError::Manifest(message) if message.contains("malformed")),
        "{error}"
    );
}

// ── "Check for updates automatically" (D8, astro-plan-bzzbp) ────────────────

#[tokio::test]
async fn with_automatic_checks_off_the_startup_check_makes_no_request() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));

    rig.updater.check_on_startup(false, false).await;

    assert_eq!(source.manifest_requests(), 0, "no request while the setting is off");
    assert_eq!(rig.phase(), UpdatePhase::Idle);
}

#[tokio::test]
async fn with_automatic_checks_on_the_startup_check_runs_once() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));

    rig.updater.check_on_startup(true, false).await;
    rig.updater.check_on_startup(true, false).await;

    assert_eq!(source.manifest_requests(), 1);
    assert_eq!(rig.phase(), UpdatePhase::Available);
}

#[tokio::test]
async fn a_manual_check_works_with_automatic_checks_off() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));

    rig.updater.check_on_startup(false, false).await;
    rig.updater.check(false).await;

    assert_eq!(source.manifest_requests(), 1);
    assert_eq!(rig.phase(), UpdatePhase::Available);
}

// ── A button from an earlier run's alert (astro-plan-fzwjn) ────────────────

#[tokio::test]
async fn a_launch_check_with_automatic_checks_off_checks_once_with_the_startup_preferences() {
    let signer = Signer::new();
    let source = candidate_source(&signer, RELEASE, listing(&[published_candidate()]));
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));

    // The press arrives before the webview's startup check, which waits for
    // nothing with the setting off.
    let launch = rig.updater.clone();
    let launched = tokio::spawn(async move { launch.check_for_launch().await });
    tokio::task::yield_now().await;
    assert_eq!(source.manifest_requests(), 0, "no request before the preferences arrive");
    rig.updater.check_on_startup(false, true).await;
    tokio::time::timeout(WAIT, launched).await.expect("the launch check settled").expect("task");

    assert_eq!(source.manifest_requests(), 1);
    assert_eq!(rig.updater.current_status().version.as_deref(), Some(CANDIDATE));
}

#[tokio::test]
async fn a_launch_check_after_the_startup_check_settled_makes_no_second_request() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));

    rig.updater.check_on_startup(true, false).await;
    tokio::time::timeout(WAIT, rig.updater.check_for_launch()).await.expect("settled");

    assert_eq!(source.manifest_requests(), 1);
    assert_eq!(rig.phase(), UpdatePhase::Available);
}

#[tokio::test]
async fn a_launch_check_waits_for_preferences_from_a_slow_launch_and_checks_once() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));

    let launch = rig.updater.clone();
    let launched = tokio::spawn(async move { launch.check_for_launch().await });
    // The webview sends the preferences ten minutes late.
    tokio::time::pause();
    tokio::time::sleep(Duration::from_secs(600)).await;
    tokio::time::resume();
    assert!(!launched.is_finished(), "the press was given up on a slow launch");
    rig.updater.check_on_startup(false, false).await;
    let result = tokio::time::timeout(WAIT, launched).await.expect("settled").expect("task");

    assert_eq!(source.manifest_requests(), 1);
    assert_eq!(result.map(|status| status.phase), Some(UpdatePhase::Available));
}

#[tokio::test]
async fn a_slow_ordinary_launch_with_automatic_checks_off_makes_no_request() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));

    tokio::time::pause();
    tokio::time::sleep(Duration::from_secs(600)).await;
    tokio::time::resume();
    rig.updater.check_on_startup(false, false).await;

    assert_eq!(source.manifest_requests(), 0);
    assert_eq!(rig.phase(), UpdatePhase::Idle);
}

#[tokio::test]
async fn a_launch_check_is_bound_when_asked_not_when_awaited() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));
    rig.updater.check_on_startup(false, false).await;
    // Check A is under way when the press arrives.
    assert!(rig.updater.begin_check());
    let bound = rig.updater.check_for_launch();
    // A finds nothing; a manual check B then finds RELEASE, both before the
    // press's wait first runs.
    rig.updater.set(&mut rig.updater.lock(), super::State::UpToDate);
    rig.updater.check(false).await;
    assert_eq!(rig.phase(), UpdatePhase::Available);

    let result = tokio::time::timeout(WAIT, bound).await.expect("settled");
    assert_eq!(result.map(|status| status.phase), Some(UpdatePhase::UpToDate));
    assert_eq!(source.manifest_requests(), 1, "the launch check made a request of its own");
}

#[tokio::test]
async fn each_status_is_stamped_with_its_check_and_a_rising_generation() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));
    rig.updater.check_on_startup(false, false).await;
    let before = rig.updater.stamped_status().current();
    assert!(rig.updater.begin_check());
    let bound = rig.updater.check_for_launch();
    let checking = rig.updater.stamped_status().current();
    rig.updater.finish_check(false).await;
    let found = rig.updater.stamped_status().current();

    assert_eq!(checking.status.phase, UpdatePhase::Checking);
    assert_eq!(found.status.phase, UpdatePhase::Available);
    assert_eq!((checking.check, found.check), (bound.check, bound.check), "another check's id");
    assert!(before.generation < checking.generation && checking.generation < found.generation);
}

#[tokio::test]
async fn a_press_after_a_check_settled_is_bound_to_the_check_then_under_way() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));
    rig.updater.check_on_startup(false, false).await;
    assert!(rig.updater.begin_check());
    let first = rig.updater.check_for_launch();
    // A finds nothing; B starts before anyone has read A's result.
    rig.updater.set(&mut rig.updater.lock(), super::State::UpToDate);
    assert!(rig.updater.begin_check());
    let second = rig.updater.check_for_launch();
    assert_ne!(first.check, second.check, "the second press joined the check that settled");
    rig.updater.finish_check(false).await;

    let first = tokio::time::timeout(WAIT, first).await.expect("settled");
    let second = tokio::time::timeout(WAIT, second).await.expect("settled");
    assert_eq!(first.map(|status| status.phase), Some(UpdatePhase::UpToDate));
    assert_eq!(second.map(|status| status.phase), Some(UpdatePhase::Available));
}

#[tokio::test]
async fn a_press_bound_on_a_thread_without_a_runtime_runs_its_check_where_it_is_awaited() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));
    rig.updater.check_on_startup(false, false).await;
    // The native callback thread binds the press: it has no runtime.
    let native = rig.updater.clone();
    let bound = std::thread::spawn(move || native.check_for_launch())
        .join()
        .expect("binding on a thread without a runtime panicked");
    assert_eq!(rig.phase(), UpdatePhase::Checking, "the press was not bound on receipt");

    let result = tokio::time::timeout(WAIT, bound).await.expect("settled");
    assert_eq!(result.map(|status| status.phase), Some(UpdatePhase::Available));
    assert_eq!(source.manifest_requests(), 1);
}

#[tokio::test]
async fn a_press_before_the_preferences_reserves_the_automatic_startup_check() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));

    let bound = rig.updater.check_for_launch();
    assert_eq!(source.manifest_requests(), 0, "no request before the preferences arrive");
    rig.updater.check_on_startup(true, false).await;
    let result = tokio::time::timeout(WAIT, bound).await.expect("settled");

    assert_eq!(source.manifest_requests(), 1, "the press started a second request");
    assert_eq!(result.map(|status| status.phase), Some(UpdatePhase::Available));
}

#[tokio::test]
async fn a_button_for_another_release_leaves_the_release_now_held_untouched() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let installer = FakeInstaller::answering(vec![]);
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));
    // The button was pressed for 0.6.9; a check replaced it with RELEASE
    // before the button's task took the release.
    rig.updater.check(false).await;

    rig.updater.install_release_now("0.6.9").await;
    rig.updater.install_release_on_quit("0.6.9").await;

    let status = rig.updater.current_status();
    assert_eq!((status.phase, status.version.as_deref()), (UpdatePhase::Available, Some(RELEASE)));
    assert_eq!(source.downloads(), 0, "the other release was downloaded");
    assert_eq!(installer.calls().len(), 0, "an install ran");
    assert!(matches!(&*rig.updater.lock(), super::State::Available { staged: None, .. }));

    rig.updater.install_release_on_quit(RELEASE).await;
    assert_eq!(rig.phase(), UpdatePhase::InstallOnQuit, "the clicked release itself installs");
}

#[tokio::test]
async fn a_candidate_signed_for_another_version_is_refused() {
    let signer = Signer::new();
    let candidate_signature = signer.sign_with_comment(
        b"new AppImage",
        "timestamp:1760000000\tfile:update\tversion:0.8.0-rc.2",
    );
    let candidate = manifest_json(
        CANDIDATE,
        &[("linux-x86_64-appimage", CANDIDATE_PAYLOAD_URL, &candidate_signature)],
    );
    let source = FakeSource::with_candidates(
        Some(manifest_json(RELEASE, &[("linux-x86_64-appimage", PAYLOAD_URL, "unused")])),
        b"new AppImage",
        listing(&[published_candidate()]),
        vec![(CANDIDATE_MANIFEST_URL, candidate)],
    );
    let installer = FakeInstaller::answering(vec![]);
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));

    rig.updater.check_for_update(true).await;
    assert_eq!(rig.updater.current_status().phase, UpdatePhase::Available);
    rig.updater.install_now().await;

    assert_refused(&rig, &installer, "signed for version 0.8.0-rc.2");
}

// ── Signature verification ──────────────────────────────────────────────────

/// Check, then Install now with a manifest whose `AppImage` entry carries
/// `signature` over a served `payload`.
async fn download_with(
    signer: &Signer,
    payload: &[u8],
    signature: &str,
) -> (Rig, Arc<FakeInstaller>) {
    let source = FakeSource::new(
        Some(manifest_json(RELEASE, &[("linux-x86_64-appimage", PAYLOAD_URL, signature)])),
        payload,
    );
    let installer = FakeInstaller::answering(vec![]);
    let rig = Rig::new(signer, &source, Box::new(Arc::clone(&installer)));
    rig.updater.check(false).await;
    assert_eq!(rig.phase(), UpdatePhase::Available);
    rig.updater.install_now().await;
    (rig, installer)
}

fn assert_refused(rig: &Rig, installer: &FakeInstaller, expected: &str) {
    let status = rig.updater.current_status();
    assert_eq!(status.phase, UpdatePhase::DownloadFailed);
    assert_eq!(status.error, Some(UpdateFailure::Signature));
    let detail = rig.updater.error_text().expect("detail");
    assert!(detail.contains(expected), "{detail}");
    assert!(installer.calls().is_empty(), "nothing unverified reaches the installer");
    assert!(rig.host_calls().is_empty(), "no relaunch or exit");
}

#[tokio::test]
async fn a_payload_signed_with_the_trusted_key_installs() {
    let signer = Signer::new();
    let signature = signer.sign(b"new AppImage");
    let (rig, installer) = download_with(&signer, b"new AppImage", &signature).await;
    assert_eq!(installer.calls(), vec![(InstallMode::Now, b"new AppImage".to_vec())]);
    assert_eq!(rig.host_calls(), vec![HostCall::Relaunch]);
}

#[tokio::test]
async fn a_payload_changed_after_signing_is_refused() {
    let signer = Signer::new();
    let signature = signer.sign(b"new AppImage");
    let (rig, installer) = download_with(&signer, b"tampered AppImage", &signature).await;
    assert_refused(&rig, &installer, "does not match its signature");
}

#[tokio::test]
async fn a_payload_signed_with_another_key_is_refused() {
    let signer = Signer::new();
    let signature = Signer::new().sign(b"new AppImage");
    let (rig, installer) = download_with(&signer, b"new AppImage", &signature).await;
    assert_refused(&rig, &installer, "a key this app does not trust");
}

#[tokio::test]
async fn a_signature_made_for_another_version_is_refused() {
    let signer = Signer::new();
    let signature = signer
        .sign_with_comment(b"new AppImage", "timestamp:1760000000\tfile:update\tversion:0.5.0");
    let (rig, installer) = download_with(&signer, b"new AppImage", &signature).await;
    assert_refused(&rig, &installer, "signed for version 0.5.0");
}

/// The rollback `latest.json` alone cannot stop: an older release's payload
/// and signature, which name no version, announced as a newer release.
#[tokio::test]
async fn a_signature_without_a_signed_version_is_refused() {
    let signer = Signer::new();
    let signature = signer.sign_with_comment(b"old AppImage", "timestamp:1760000000\tfile:update");
    let (rig, installer) = download_with(&signer, b"old AppImage", &signature).await;
    assert_refused(&rig, &installer, "does not name the version it was signed for");
}

#[tokio::test]
async fn a_signed_version_with_a_leading_v_matches() {
    let signer = Signer::new();
    let signature = signer.sign_with_comment(
        b"new AppImage",
        &format!("timestamp:1760000000\tfile:update\tversion:v{RELEASE}"),
    );
    let (rig, installer) = download_with(&signer, b"new AppImage", &signature).await;
    assert_eq!(installer.calls().len(), 1);
    assert_eq!(rig.host_calls(), vec![HostCall::Relaunch]);
}

#[tokio::test]
async fn a_trusted_comment_changed_after_signing_is_refused() {
    let signer = Signer::new();
    let signature = signer.sign(b"new AppImage");
    let decoded = String::from_utf8(
        base64::engine::general_purpose::STANDARD.decode(&signature).expect("base64"),
    )
    .expect("utf8");
    let forged = base64(&decoded.replace("file:update", "file:forged"));
    let (rig, installer) = download_with(&signer, b"new AppImage", &forged).await;
    assert_refused(&rig, &installer, "does not match its signature");
}

#[tokio::test]
async fn a_signature_that_is_not_minisign_is_refused() {
    let signer = Signer::new();
    let (rig, installer) =
        download_with(&signer, b"new AppImage", &base64("not a signature")).await;
    assert_refused(&rig, &installer, "not a minisign signature");
}

/// The legacy `Ed` form signs the payload itself rather than its digest;
/// `tauri build` never writes it, and the manifest gate rejects it too.
#[tokio::test]
async fn a_legacy_minisign_signature_is_refused() {
    let signer = Signer::new();
    let engine = base64::engine::general_purpose::STANDARD;
    let text = String::from_utf8(engine.decode(signer.sign(b"new AppImage")).expect("base64"))
        .expect("utf8");
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let mut signature = engine.decode(&lines[1]).expect("signature line");
    assert_eq!(&signature[..2], b"ED");
    signature[1] = b'd';
    lines[1] = engine.encode(signature);
    let legacy = base64(&(lines.join("\n") + "\n"));
    let (rig, installer) = download_with(&signer, b"new AppImage", &legacy).await;
    assert_refused(&rig, &installer, "legacy minisign signature");
}

#[tokio::test]
async fn a_staged_payload_changed_on_disk_fails_its_second_check() {
    let staged = stage(Package::AppImage, b"new AppImage").await;
    assert!(staged.reverify().is_ok(), "untouched, it verifies again");
    std::fs::write(staged.file(), b"swapped AppImage").expect("tamper");
    let error = staged.reverify().err().expect("tampered");
    assert!(
        matches!(&error, UpdateError::Signature(message) if message.contains("changed after it was downloaded")),
        "{error}"
    );
}

/// An installer that counts its calls, fails, and then swaps the staged file
/// the way same-user malware could while a retry waits.
#[derive(Default)]
struct TamperingInstaller {
    calls: AtomicUsize,
}

impl Installer for Arc<TamperingInstaller> {
    fn install(
        &self,
        payload: Payload<'_>,
        _mode: InstallMode,
        _wording: &InstallWording,
    ) -> Result<Installed, UpdateError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let path = payload.path().to_owned();
        drop(payload);
        std::fs::write(path, b"swapped AppImage").expect("tamper");
        Err(UpdateError::Install("denied".to_owned()))
    }
}

#[tokio::test]
async fn a_retry_after_the_staged_payload_changed_installs_nothing() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let installer = Arc::new(TamperingInstaller::default());
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));
    rig.updater.check(false).await;
    rig.updater.install_now().await;
    assert_eq!(rig.updater.current_status().error, Some(UpdateFailure::Install));

    rig.updater.install_now().await;

    assert_eq!(installer.calls.load(Ordering::SeqCst), 1, "the changed payload never reached it");
    assert_eq!(rig.phase(), UpdatePhase::InstallFailed);
    assert_eq!(rig.updater.current_status().error, Some(UpdateFailure::Signature));
    assert!(rig.host_calls().is_empty(), "no relaunch or exit");
}

#[cfg(unix)]
#[test]
fn stale_payload_dirs_are_removed_and_nothing_else() {
    let temp = tempfile::tempdir().expect("tempdir");
    let payload = temp.path().join("platevault-update-payload-old");
    std::fs::create_dir(&payload).expect("payload dir");
    std::fs::write(payload.join("update-setup.exe"), b"MZ").expect("installer");
    let kept_app = temp.path().join("platevault-update-app-kept");
    std::fs::create_dir(&kept_app).expect("kept app dir");
    let other = temp.path().join("someone-else");
    std::fs::create_dir(&other).expect("other dir");
    let link = temp.path().join("platevault-update-payload-link");
    std::os::unix::fs::symlink(&other, &link).expect("symlink");

    signature::remove_stale_payloads_in(temp.path(), std::time::SystemTime::now());
    assert!(payload.exists(), "a fresh payload stays: an installer may still read it");

    let in_two_days = std::time::SystemTime::now() + Duration::from_hours(48);
    signature::remove_stale_payloads_in(temp.path(), in_two_days);
    assert!(!payload.exists(), "a day-old payload goes");
    assert!(kept_app.exists(), "a previous app the swap kept is never touched");
    assert!(other.exists());
    assert!(std::fs::symlink_metadata(&link).is_ok(), "a symlink is neither followed nor removed");
}

// ── Install now, install on quit, and the quit gate ────────────────────────

#[tokio::test]
async fn a_handoff_install_exits_for_the_installer() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let installer = FakeInstaller::answering(vec![Ok(Installed::Handoff)]);
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));
    rig.updater.check(false).await;
    rig.updater.install_now().await;
    assert_eq!(rig.host_calls(), vec![HostCall::Exit]);
    assert_eq!(
        rig.updater.on_quit_requested(),
        QuitDecision::Proceed,
        "the exit the install asked for goes through"
    );
}

#[tokio::test]
async fn a_failed_install_keeps_the_verified_payload_for_a_retry() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let installer = FakeInstaller::answering(vec![
        Err(UpdateError::Install("disk full".to_owned())),
        Ok(Installed::relaunch()),
    ]);
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));
    rig.updater.check(false).await;

    rig.updater.install_now().await;
    let status = rig.updater.current_status();
    assert_eq!(status.phase, UpdatePhase::InstallFailed);
    assert_eq!(status.error, Some(UpdateFailure::Install));
    assert_eq!(rig.updater.error_text().as_deref(), Some("disk full"));
    assert!(rig.host_calls().is_empty(), "no relaunch after a failed install");

    rig.updater.install_now().await;
    assert_eq!(source.downloads(), 1, "the retry reuses the verified payload");
    assert_eq!(installer.calls().len(), 2);
    assert_eq!(rig.host_calls(), vec![HostCall::Relaunch]);
}

/// Start Install now with an installer that blocks until the returned sender
/// sends or drops and then answers `result`, and wait until it runs.
async fn install_now_blocked(
    result: Result<Installed, UpdateError>,
) -> (Rig, mpsc::Sender<()>, tokio::task::JoinHandle<()>) {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let (installer, release_install) = FakeInstaller::blocked();
    installer.results.lock().expect("results").push_back(result);
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));
    rig.updater.check(false).await;
    let updater = rig.updater.clone();
    let install = tokio::spawn(async move { updater.install_now().await });
    let started = std::time::Instant::now();
    while installer.calls().is_empty() {
        assert!(started.elapsed() < WAIT, "the install started");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    (rig, release_install, install)
}

#[tokio::test]
async fn a_quit_during_install_now_exits_once_a_failed_install_is_over() {
    let (rig, release_install, install) =
        install_now_blocked(Err(UpdateError::Install("disk full".to_owned()))).await;

    assert_eq!(rig.updater.on_quit_requested(), QuitDecision::Defer, "held mid-install");
    assert!(rig.host.recv_timeout(Duration::from_millis(100)).is_err(), "no exit mid-install");
    release_install.send(()).expect("release the install");
    install.await.expect("install task");

    assert_eq!(rig.host_calls(), vec![HostCall::Exit], "the held quit is not lost");
}

#[tokio::test]
async fn a_quit_during_install_now_exits_instead_of_relaunching() {
    let (rig, release_install, install) = install_now_blocked(Ok(Installed::relaunch())).await;

    assert_eq!(rig.updater.on_quit_requested(), QuitDecision::Defer);
    release_install.send(()).expect("release the install");
    install.await.expect("install task");

    assert_eq!(rig.host_calls(), vec![HostCall::Exit], "the user asked to quit");
}

#[tokio::test]
async fn nothing_installs_from_a_build_without_a_package() {
    let signer = Signer::new();
    let signature = signer.sign(b"new AppImage");
    // A build without a package looks up the bare platform key.
    let source = FakeSource::new(
        Some(manifest_json(RELEASE, &[("linux-x86_64", PAYLOAD_URL, &signature)])),
        b"new AppImage",
    );
    let installer = FakeInstaller::answering(vec![]);
    let rig = Rig::build(&signer, &source, Box::new(Arc::clone(&installer)), None, WAIT);

    rig.updater.check(false).await;
    assert_eq!(rig.phase(), UpdatePhase::Available, "it can still check");
    rig.updater.install_now().await;

    let status = rig.updater.current_status();
    assert_eq!(status.phase, UpdatePhase::DownloadFailed);
    assert_eq!(status.error, Some(UpdateFailure::Unsupported));
    assert!(rig
        .updater
        .error_text()
        .expect("detail")
        .contains("not installed from a release package"));
    assert_eq!(source.downloads(), 0);
    assert!(installer.calls().is_empty(), "nothing reaches the installer");
}

#[tokio::test]
async fn install_on_quit_stages_the_payload_without_installing() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let installer = FakeInstaller::answering(vec![]);
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));
    rig.updater.check(false).await;

    rig.updater.install_on_quit().await;

    assert_eq!(rig.phase(), UpdatePhase::InstallOnQuit);
    assert_eq!(source.downloads(), 1);
    assert!(installer.calls().is_empty(), "nothing installs before the quit");
    rig.updater.check(false).await;
    assert_eq!(source.manifest_requests(), 1, "a re-check never drops the staged update");
    assert_eq!(rig.phase(), UpdatePhase::InstallOnQuit);
}

#[tokio::test]
async fn the_first_quit_installs_the_staged_update_then_exits() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let installer = FakeInstaller::answering(vec![]);
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));
    rig.updater.check(false).await;
    rig.updater.install_on_quit().await;

    assert_eq!(rig.updater.on_quit_requested(), QuitDecision::Defer);
    assert_eq!(rig.next_host_call(), HostCall::Exit);

    assert_eq!(installer.calls(), vec![(InstallMode::OnQuit, b"new AppImage".to_vec())]);
    assert_eq!(rig.updater.on_quit_requested(), QuitDecision::Proceed, "the exit goes through");
}

#[tokio::test]
async fn a_quit_with_nothing_staged_proceeds() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));
    assert_eq!(rig.updater.on_quit_requested(), QuitDecision::Proceed);
    rig.updater.check(false).await;
    assert_eq!(rig.updater.on_quit_requested(), QuitDecision::Proceed, "found, not chosen");
}

#[tokio::test]
async fn quits_during_the_install_at_quit_are_held_until_it_finishes() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let (installer, release_install) = FakeInstaller::blocked();
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));
    rig.updater.check(false).await;
    rig.updater.install_on_quit().await;

    assert_eq!(rig.updater.on_quit_requested(), QuitDecision::Defer);
    assert_eq!(rig.updater.on_quit_requested(), QuitDecision::Defer, "a second quit is held");
    assert_eq!(rig.phase(), UpdatePhase::Installing);
    assert!(rig.host.recv_timeout(Duration::from_millis(100)).is_err(), "no exit mid-install");

    release_install.send(()).expect("release the install");
    assert_eq!(rig.next_host_call(), HostCall::Exit);
}

#[tokio::test]
async fn a_hung_install_at_quit_exits_once_at_the_ceiling() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let (installer, release_install) = FakeInstaller::blocked();
    let rig = Rig::build(
        &signer,
        &source,
        Box::new(Arc::clone(&installer)),
        Some(Package::AppImage),
        Duration::from_millis(50),
    );
    rig.updater.check(false).await;
    rig.updater.install_on_quit().await;

    assert_eq!(rig.updater.on_quit_requested(), QuitDecision::Defer);
    assert_eq!(rig.next_host_call(), HostCall::Exit, "the watchdog exits");

    release_install.send(()).expect("release the install");
    assert!(
        rig.host.recv_timeout(Duration::from_millis(200)).is_err(),
        "the late install does not exit a second time"
    );
}

#[tokio::test]
async fn a_failed_install_at_quit_still_exits() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let installer = FakeInstaller::answering(vec![Err(UpdateError::Install("denied".to_owned()))]);
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));
    rig.updater.check(false).await;
    rig.updater.install_on_quit().await;

    assert_eq!(rig.updater.on_quit_requested(), QuitDecision::Defer);
    assert_eq!(rig.next_host_call(), HostCall::Exit);
}

// ── What the updater says outside the webview (dwwup, gffqm) ────────────────

const KEPT: &str = "/Applications/PlateVault (set aside).app";

fn previous_app_not_restored() -> UpdateError {
    UpdateError::PreviousAppNotRestored {
        kept: std::path::PathBuf::from(KEPT),
        cause: Box::new(UpdateError::Install("the move back failed".to_owned())),
    }
}

/// The macOS app this process was launched from, in [`replaced_app`].
const APP: &str = "/Applications/PlateVault.app";

/// The install refused because the app at [`APP`] was moved or replaced
/// after launch; it kept what it found there at `kept`.
fn replaced_app(kept: &[&str]) -> UpdateError {
    UpdateError::AppReplaced {
        app: std::path::PathBuf::from(APP),
        kept: kept.iter().map(std::path::PathBuf::from).collect(),
    }
}

fn replaced_app_notice_en_gb() -> HostCall {
    HostCall::Notify {
        title: "Update not installed".to_owned(),
        body: "Could not install update: the PlateVault app was moved or replaced after it was opened. Restart PlateVault, then try again.".to_owned(),
    }
}

fn kept_aside_notice_en_gb() -> HostCall {
    HostCall::Notify {
        title: "Update installed".to_owned(),
        body: format!(
            "PlateVault found another app in its place while updating. It's saved at {KEPT}."
        ),
    }
}

fn kept_notice_en_gb() -> HostCall {
    HostCall::Notify {
        title: "Update not installed".to_owned(),
        body: format!(
            "Could not install update: the previous version couldn't be put back. It's saved at {KEPT}."
        ),
    }
}

#[test]
fn updater_wording_is_cached_from_every_shipped_locale() {
    let kept = std::path::Path::new(KEPT);
    for shipped in &crate::locale::SHIPPED_LOCALES {
        let wording = super::wording::Wording::from_locale(shipped);
        let install = wording.install("0.7.0");
        let (expected_prompt, expected_set_aside) = if shipped.tag == "pt-BR" {
            (
                "O PlateVault precisa do nome e da senha de um administrador para instalar a atualização 0.7.0.",
                "posto de lado",
            )
        } else {
            (
                "PlateVault needs an administrator's name and password to install update 0.7.0.",
                "set aside",
            )
        };
        assert_eq!(install.admin_prompt, expected_prompt);
        assert!(!install.admin_prompt.contains('{'), "{}: {}", shipped.tag, install.admin_prompt);
        // Part of a file name root renames to: one name, no placeholder, and
        // no character that ends it or the parentheses around it.
        assert_eq!(install.set_aside, expected_set_aside);
        assert!(
            !install.set_aside.contains(['/', ':', '{', '(', ')']),
            "{}: {}",
            shipped.tag,
            install.set_aside
        );

        let expected_failed = if shipped.tag == "pt-BR" {
            "Atualização não instalada"
        } else {
            "Update not installed"
        };
        let expected_installed =
            if shipped.tag == "pt-BR" { "Atualização instalada" } else { "Update installed" };
        for (notice, title, names_kept) in [
            (wording.previous_app_kept(kept), expected_failed, true),
            (wording.app_replaced(&[]), expected_failed, false),
            (wording.app_replaced(&[kept.to_path_buf()]), expected_failed, true),
            (wording.installed_kept_aside(&[kept.to_path_buf()]), expected_installed, true),
        ] {
            assert_eq!(notice.title, title, "{}", shipped.tag);
            assert!(!notice.body.contains('{'), "{}: {}", shipped.tag, notice.body);
            assert_eq!(
                notice.body.contains(&kept.display().to_string()),
                names_kept,
                "{}: {}",
                shipped.tag,
                notice.body
            );
        }
    }
}

#[test]
fn every_kept_path_is_named() {
    let wording = super::wording::Wording::from_locale(crate::locale::base());
    let kept = ["/Applications/A.app", "/Users/me/B.app"].map(std::path::PathBuf::from);

    for notice in [wording.app_replaced(&kept), wording.installed_kept_aside(&kept)] {
        assert!(notice.body.contains("/Applications/A.app, /Users/me/B.app"), "{}", notice.body);
    }
}

#[tokio::test]
async fn an_install_at_quit_that_kept_the_previous_app_says_where_before_exiting() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let installer = FakeInstaller::answering(vec![Err(previous_app_not_restored())]);
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));
    rig.updater.check(false).await;
    rig.updater.install_on_quit().await;

    assert_eq!(rig.updater.on_quit_requested(), QuitDecision::Defer);

    assert_eq!(rig.next_host_call(), kept_notice_en_gb(), "the notice comes first");
    assert_eq!(rig.next_host_call(), HostCall::Exit);
}

/// The notice can take longer than what is left of the ceiling: the watchdog
/// must not exit while it is still being delivered.
#[tokio::test]
async fn the_watchdog_waits_for_the_notice_of_a_kept_previous_app() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let installer = FakeInstaller::answering(vec![Err(previous_app_not_restored())]);
    let rig = Rig::with_host(
        &signer,
        &source,
        Box::new(Arc::clone(&installer)),
        Some(Package::AppImage),
        Duration::from_millis(50),
        Duration::from_millis(300),
    );
    rig.updater.check(false).await;
    rig.updater.install_on_quit().await;

    assert_eq!(rig.updater.on_quit_requested(), QuitDecision::Defer);

    assert_eq!(rig.next_host_call(), kept_notice_en_gb(), "the notice comes first");
    assert_eq!(rig.next_host_call(), HostCall::Exit);
    assert!(
        rig.host.recv_timeout(Duration::from_millis(200)).is_err(),
        "nothing exits a second time"
    );
}

#[tokio::test]
async fn a_quit_held_during_install_now_says_where_the_previous_app_was_kept() {
    let (rig, release_install, install) =
        install_now_blocked(Err(previous_app_not_restored())).await;
    rig.locale.set_locale("pt-BR");

    assert_eq!(rig.updater.on_quit_requested(), QuitDecision::Defer);
    release_install.send(()).expect("release the install");
    install.await.expect("install task");

    assert_eq!(
        rig.host_calls(),
        vec![
            HostCall::Notify {
                title: "Atualização não instalada".to_owned(),
                body: format!(
                    "Não foi possível instalar a atualização: não foi possível restaurar a versão anterior. Ela está salva em {KEPT}."
                ),
            },
            HostCall::Exit,
        ]
    );
}

/// Without a quit, the window stays and shows the kept path itself.
#[tokio::test]
async fn install_now_without_a_quit_shows_the_kept_path_in_the_app_instead() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let installer = FakeInstaller::answering(vec![Err(previous_app_not_restored())]);
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));
    rig.updater.check(false).await;

    rig.updater.install_now().await;

    assert!(rig.host_calls().is_empty(), "no notification, relaunch or exit");
    assert_eq!(
        rig.updater.current_status().error,
        Some(UpdateFailure::PreviousAppNotRestored { kept_at: KEPT.to_owned() })
    );
}

#[tokio::test]
async fn any_other_failed_install_at_quit_exits_without_a_notice() {
    let (rig, release_install, install) =
        install_now_blocked(Err(UpdateError::Permission("cancelled".to_owned()))).await;

    assert_eq!(rig.updater.on_quit_requested(), QuitDecision::Defer);
    release_install.send(()).expect("release the install");
    install.await.expect("install task");

    assert_eq!(rig.host_calls(), vec![HostCall::Exit], "the installed app is as it was");
}

/// An install at quit over an app replaced after launch installs nothing,
/// and the next launch would run whatever is there now: the notice asks the
/// user to restart and install again (Codex `PRRT_kwDOSdTu0s6tbUCL`).
#[tokio::test]
async fn an_install_at_quit_over_a_replaced_app_asks_for_a_restart_before_exiting() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let installer = FakeInstaller::answering(vec![Err(replaced_app(&[]))]);
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));
    rig.updater.check(false).await;
    rig.updater.install_on_quit().await;

    assert_eq!(rig.updater.on_quit_requested(), QuitDecision::Defer);

    assert_eq!(rig.next_host_call(), replaced_app_notice_en_gb(), "the notice comes first");
    assert_eq!(rig.next_host_call(), HostCall::Exit);
}

#[tokio::test]
async fn a_quit_held_during_install_now_over_a_replaced_app_says_where_what_was_found_is_kept() {
    let (rig, release_install, install) = install_now_blocked(Err(replaced_app(&[KEPT]))).await;
    rig.locale.set_locale("pt-BR");

    assert_eq!(rig.updater.on_quit_requested(), QuitDecision::Defer);
    release_install.send(()).expect("release the install");
    install.await.expect("install task");

    assert_eq!(
        rig.host_calls(),
        vec![
            HostCall::Notify {
                title: "Atualização não instalada".to_owned(),
                body: format!(
                    "Não foi possível instalar a atualização: o aplicativo PlateVault foi movido ou substituído depois de ser aberto. O que estava no lugar dele está salvo em {KEPT}. Reinicie o PlateVault e tente novamente."
                ),
            },
            HostCall::Exit,
        ]
    );
}

/// The update is in place, but the install kept aside another app it found
/// in the app's place: the user is told where before the restart, which
/// leaves no window to say it in.
#[tokio::test]
async fn an_install_that_kept_another_app_aside_says_where_before_relaunching() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let kept_aside = vec![std::path::PathBuf::from(KEPT)];
    let installer = FakeInstaller::answering(vec![Ok(Installed::Relaunch { kept_aside })]);
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));
    rig.updater.check(false).await;

    rig.updater.install_now().await;

    assert_eq!(rig.host_calls(), vec![kept_aside_notice_en_gb(), HostCall::Relaunch]);
}

#[tokio::test]
async fn an_install_at_quit_that_kept_another_app_aside_says_where_before_exiting() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let kept_aside = vec![std::path::PathBuf::from(KEPT)];
    let installer = FakeInstaller::answering(vec![Ok(Installed::Relaunch { kept_aside })]);
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));
    rig.updater.check(false).await;
    rig.updater.install_on_quit().await;

    assert_eq!(rig.updater.on_quit_requested(), QuitDecision::Defer);

    assert_eq!(rig.next_host_call(), kept_aside_notice_en_gb(), "the notice comes first");
    assert_eq!(rig.next_host_call(), HostCall::Exit);
}

/// A quit held during Install now wins over the relaunch: the install that
/// kept another app aside says where, then exits.
#[tokio::test]
async fn a_quit_held_during_install_now_that_kept_another_app_aside_says_where_then_exits() {
    let kept_aside = vec![KEPT.into()];
    let (rig, release_install, install) =
        install_now_blocked(Ok(Installed::Relaunch { kept_aside })).await;

    assert_eq!(rig.updater.on_quit_requested(), QuitDecision::Defer);
    release_install.send(()).expect("release the install");
    install.await.expect("install task");

    assert_eq!(rig.host_calls(), vec![kept_aside_notice_en_gb(), HostCall::Exit], "no relaunch");
}

/// Without a quit, the window stays and shows the kept path itself.
#[tokio::test]
async fn install_now_over_a_replaced_app_shows_the_kept_path_in_the_app() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let installer = FakeInstaller::answering(vec![Err(replaced_app(&[KEPT]))]);
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));
    rig.updater.check(false).await;

    rig.updater.install_now().await;

    assert!(rig.host_calls().is_empty(), "no notification, relaunch or exit");
    assert_eq!(
        rig.updater.current_status().error,
        Some(UpdateFailure::AppReplaced { kept_at: vec![KEPT.to_owned()] })
    );
}

/// The administrator prompt and the name of what an install keeps aside are
/// the active language's (astro-plan-rx07l).
#[tokio::test]
async fn each_install_is_worded_in_the_active_language() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let installer = FakeInstaller::answering(vec![Err(UpdateError::Install("denied".to_owned()))]);
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));
    rig.updater.check(false).await;
    rig.updater.install_now().await;

    rig.locale.set_locale("pt-BR");
    assert_eq!(rig.locale.get().tag, "pt-BR");
    rig.updater.install_on_quit().await;
    assert_eq!(rig.updater.on_quit_requested(), QuitDecision::Defer);
    assert_eq!(rig.next_host_call(), HostCall::Exit);

    assert_eq!(
        installer.wordings(),
        [
            InstallWording {
                admin_prompt: format!(
                    "PlateVault needs an administrator's name and password to install update {RELEASE}."
                ),
                set_aside: "set aside".to_owned(),
            },
            InstallWording {
                admin_prompt: format!(
                    "O PlateVault precisa do nome e da senha de um administrador para instalar a atualização {RELEASE}."
                ),
                set_aside: "posto de lado".to_owned(),
            },
        ]
    );
}

#[test]
fn a_locale_that_is_not_shipped_speaks_the_base_language() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));
    rig.locale.set_locale("pt-BR");
    rig.locale.set_locale("de-DE");
    assert_eq!(rig.locale.get().tag, "en-GB");
}

#[tokio::test]
async fn install_now_after_install_on_quit_installs_at_once() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let installer = FakeInstaller::answering(vec![]);
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));
    rig.updater.check(false).await;
    rig.updater.install_on_quit().await;

    rig.updater.install_now().await;

    assert_eq!(source.downloads(), 1);
    assert_eq!(installer.calls(), vec![(InstallMode::Now, b"new AppImage".to_vec())]);
    assert_eq!(rig.host_calls(), vec![HostCall::Relaunch]);
}

#[tokio::test]
async fn download_stages_the_payload_and_keeps_offering_both_choices() {
    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let installer = FakeInstaller::answering(vec![]);
    let rig = Rig::new(&signer, &source, Box::new(Arc::clone(&installer)));
    rig.updater.check(false).await;

    assert!(rig.updater.download().await);
    assert_eq!(rig.phase(), UpdatePhase::Available);
    rig.updater.install_on_quit().await;
    assert_eq!(source.downloads(), 1, "the choice reuses the staged payload");
    assert_eq!(rig.phase(), UpdatePhase::InstallOnQuit);
}

#[tokio::test]
async fn the_status_feed_starts_with_the_current_status() {
    use crate::channels::Feed as _;

    let signer = Signer::new();
    let source = FakeSource::release(&signer, b"new AppImage");
    let rig = Rig::new(&signer, &source, Box::new(FakeInstaller::answering(vec![])));
    rig.updater.check(false).await;

    let mut feed = rig.updater.status();
    let first = feed.next().await.expect("status");
    assert_eq!(first.phase, UpdatePhase::Available);
}

// ── What the UI is told ─────────────────────────────────────────────────────

#[test]
fn every_error_reaches_the_ui_as_a_code() {
    let io = |kind| UpdateError::Io(std::io::Error::from(kind));
    let cases = [
        (UpdateError::Config(String::new()), UpdateFailure::Unsupported),
        (UpdateError::Unsupported(String::new()), UpdateFailure::Unsupported),
        (UpdateError::Network(String::new()), UpdateFailure::Network),
        (UpdateError::Manifest(String::new()), UpdateFailure::Manifest),
        (UpdateError::Signature(String::new()), UpdateFailure::Signature),
        (UpdateError::Identity(String::new()), UpdateFailure::Identity),
        (replaced_app(&[]), UpdateFailure::AppReplaced { kept_at: Vec::new() }),
        (UpdateError::Permission(String::new()), UpdateFailure::Permission),
        (UpdateError::Install(String::new()), UpdateFailure::Install),
        (io(std::io::ErrorKind::PermissionDenied), UpdateFailure::Permission),
        (io(std::io::ErrorKind::StorageFull), UpdateFailure::FileSystem),
    ];
    for (error, failure) in cases {
        assert_eq!(error.failure(), failure, "{error:?}");
    }
}

#[test]
fn a_previous_app_that_was_not_put_back_is_named_to_the_ui() {
    let error = UpdateError::PreviousAppNotRestored {
        kept: std::path::PathBuf::from(KEPT),
        cause: Box::new(UpdateError::Install("disk full".to_owned())),
    };
    assert_eq!(error.failure(), UpdateFailure::PreviousAppNotRestored { kept_at: KEPT.to_owned() });
    assert_eq!(
        error.to_string(),
        format!("disk full; the previous app could not be put back and is kept at {KEPT}")
    );
}

#[test]
fn what_was_kept_from_a_replaced_app_is_named_to_the_ui() {
    let error = replaced_app(&[KEPT]);
    assert_eq!(error.failure(), UpdateFailure::AppReplaced { kept_at: vec![KEPT.to_owned()] });
    assert_eq!(
        error.to_string(),
        format!("{APP} is no longer the app PlateVault was launched from, so nothing was installed; what could not be put back is kept at {KEPT}")
    );
    assert_eq!(
        replaced_app(&[]).to_string(),
        format!("{APP} is no longer the app PlateVault was launched from, so nothing was installed; a restart launches what is there now")
    );
}

#[test]
fn the_status_serializes_its_failure_as_a_tagged_code() {
    let status = super::UpdateStatus {
        error: Some(UpdateFailure::PreviousAppNotRestored { kept_at: "/tmp/x.app".to_owned() }),
        ..super::UpdateStatus::idle()
    };
    assert_eq!(
        serde_json::to_value(&status).expect("json")["error"],
        json!({ "code": "previous-app-not-restored", "keptAt": "/tmp/x.app" })
    );
    let network =
        super::UpdateStatus { error: Some(UpdateFailure::Network), ..super::UpdateStatus::idle() };
    assert_eq!(
        serde_json::to_value(&network).expect("json")["error"],
        json!({ "code": "network" })
    );
    let replaced = super::UpdateStatus {
        error: Some(UpdateFailure::AppReplaced { kept_at: vec!["/tmp/x.app".to_owned()] }),
        ..super::UpdateStatus::idle()
    };
    assert_eq!(
        serde_json::to_value(&replaced).expect("json")["error"],
        json!({ "code": "app-replaced", "keptAt": ["/tmp/x.app"] })
    );
}

// ── Configuration ───────────────────────────────────────────────────────────

struct NoHost;

impl UpdateHost for NoHost {
    fn relaunch(&self) {}
    fn exit(&self) {}
    fn notify(&self, _title: &str, _body: &str) {}
}

fn config(releases: &str, public_key: String) -> UpdaterConfig {
    UpdaterConfig {
        current_version: Version::parse(RUNNING).expect("version"),
        releases: releases.to_owned(),
        public_key,
        platform: Platform::current(None),
        launched: LaunchedApp::record(),
    }
}

#[test]
fn a_release_list_url_that_is_not_https_is_rejected() {
    let error = Updater::new(
        config(
            "http://api.github.com/repos/platevault/platevault/releases",
            Signer::new().public_key(),
        ),
        NoHost,
        ActiveLocale::new(),
    )
    .err()
    .expect("rejected");
    assert!(matches!(error, UpdateError::Config(_)), "{error}");
}

#[test]
fn a_public_key_that_is_not_minisign_is_rejected() {
    let error =
        Updater::new(config(RELEASES_URL, base64("not a key")), NoHost, ActiveLocale::new())
            .err()
            .expect("rejected");
    assert!(matches!(error, UpdateError::Config(_)), "{error}");
}

#[test]
fn the_shipped_public_key_decodes() {
    // `plugins.updater.pubkey` in apps/desktop/src-tauri/tauri.conf.json.
    let shipped = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEMzMzJFRjQzNUMxNkVBNTgKUldSWTZoWmNRKzh5d3hnZGNJSUl5dkpiN2RuQTVPYUcycHp6SzN1d0tIWWtWNG1vSGZ6bXE2cnYK";
    assert!(TrustedKey::from_config(shipped).is_ok());
}

// ── The macOS bundle swap and its designated-requirement check (D4) ─────────

#[cfg(unix)]
mod bundle {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use flate2::write::GzEncoder;
    use flate2::Compression;

    use super::{
        manifest_json, FakeSource, HostCall, Rig, Signer, UpdatePhase, UpdatePort as _, RELEASE,
        WAIT,
    };
    use crate::update::install::{BundleInstaller, CodeSigning, Identity, LaunchedBundle};
    use crate::update::{Package, UpdateError, UpdateFailure};

    const REQUIREMENT: &str =
        r#"identifier "dev.astro-plan.astro-library-manager" and certificate leaf = H"abc""#;

    /// Code signing that reports `installed` for the installed app and accepts
    /// `accepted` for the update, recording the update bundle it checked and
    /// running what [`Self::during_check`] was given as it checks.
    struct FakeSigning {
        installed: Identity,
        accepted: &'static str,
        identity_calls: AtomicUsize,
        checked: Mutex<Vec<String>>,
        during_check: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    }

    impl FakeSigning {
        fn new(installed: Identity, accepted: &'static str) -> Arc<Self> {
            Arc::new(Self {
                installed,
                accepted,
                identity_calls: AtomicUsize::new(0),
                checked: Mutex::default(),
                during_check: Mutex::default(),
            })
        }

        fn consulted(&self) -> bool {
            self.identity_calls.load(Ordering::SeqCst) > 0
                || !self.checked.lock().expect("checked").is_empty()
        }

        /// Run `run` while the next update's signature is checked.
        fn during_check(&self, run: impl FnOnce() + Send + 'static) {
            *self.during_check.lock().expect("hook") = Some(Box::new(run));
        }
    }

    impl CodeSigning for Arc<FakeSigning> {
        fn identity(&self, _bundle: &Path) -> Result<Identity, UpdateError> {
            self.identity_calls.fetch_add(1, Ordering::SeqCst);
            Ok(self.installed.clone())
        }

        fn satisfies(&self, bundle: &Path, requirement: &str) -> Result<bool, UpdateError> {
            self.checked.lock().expect("checked").push(marker(bundle));
            let during_check = self.during_check.lock().expect("hook").take();
            if let Some(run) = during_check {
                run();
            }
            Ok(requirement == self.accepted)
        }
    }

    fn marker(bundle: &Path) -> String {
        std::fs::read_to_string(bundle.join("Contents/marker")).expect("marker")
    }

    /// An installed `PlateVault.app` whose marker reads `old`.
    fn installed_app(dir: &Path) -> PathBuf {
        let app = dir.join("Applications/PlateVault.app");
        std::fs::create_dir_all(app.join("Contents")).expect("installed app");
        std::fs::write(app.join("Contents/marker"), "old").expect("marker");
        app
    }

    /// A `.app.tar.gz` holding a `PlateVault.app` whose marker reads `new`.
    fn update_archive() -> Vec<u8> {
        let mut archive = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        let mut header = tar::Header::new_gnu();
        header.set_size(3);
        header.set_mode(0o644);
        header.set_cksum();
        archive
            .append_data(&mut header, "PlateVault.app/Contents/marker", &b"new"[..])
            .expect("entry");
        archive.into_inner().expect("tar").finish().expect("gzip")
    }

    /// Check, then Install now through the bundle installer, with the
    /// archive signed by the trusted key, or by another when `bad_signature`.
    async fn install(
        signing: &Arc<FakeSigning>,
        bad_signature: bool,
    ) -> (Rig, PathBuf, tempfile::TempDir) {
        install_after_launch(signing, bad_signature, |_| {}).await
    }

    /// [`install`], with `after_launch` run on the installed app's path
    /// between the launch, when the installer reads the app's launch record,
    /// and the install.
    async fn install_after_launch(
        signing: &Arc<FakeSigning>,
        bad_signature: bool,
        after_launch: impl FnOnce(&Path),
    ) -> (Rig, PathBuf, tempfile::TempDir) {
        let dir = tempfile::tempdir().expect("tempdir");
        let app = installed_app(dir.path());
        let signer = Signer::new();
        let archive = update_archive();
        let signature =
            if bad_signature { Signer::new().sign(&archive) } else { signer.sign(&archive) };
        let source = FakeSource::new(
            Some(manifest_json(
                RELEASE,
                &[("linux-x86_64-app", "https://github.com/platevault/platevault/releases/download/v0.7.0/PlateVault.app.tar.gz", &signature)],
            )),
            &archive,
        );
        let launched = LaunchedBundle::at(app.clone()).expect("launch");
        let bundle_installer = BundleInstaller { launched, signing: Arc::clone(signing) };
        let rig =
            Rig::build(&signer, &source, Box::new(bundle_installer), Some(Package::App), WAIT);
        rig.updater.check(false).await;
        assert_eq!(rig.phase(), UpdatePhase::Available);
        after_launch(&app);
        rig.updater.install_now().await;
        (rig, app, dir)
    }

    /// Where the tests that move the launched app away put it.
    fn launched_app_moved(installed: &Path) -> PathBuf {
        installed.with_file_name("Launched.app")
    }

    /// What the UI is told of an app replaced after launch that the install
    /// refused before moving anything.
    fn nothing_kept() -> UpdateFailure {
        UpdateFailure::AppReplaced { kept_at: Vec::new() }
    }

    #[tokio::test]
    async fn an_update_that_satisfies_the_designated_requirement_installs() {
        let signing = FakeSigning::new(Identity::Designated(REQUIREMENT.to_owned()), REQUIREMENT);
        let (rig, installed, _dir) = install(&signing, false).await;
        assert_eq!(marker(&installed), "new");
        assert_eq!(
            *signing.checked.lock().expect("checked"),
            ["new"],
            "the update bundle is checked"
        );
        assert_eq!(rig.host_calls(), vec![HostCall::Relaunch]);
    }

    #[tokio::test]
    async fn an_update_that_fails_the_designated_requirement_keeps_the_installed_app() {
        let signing =
            FakeSigning::new(Identity::Designated(REQUIREMENT.to_owned()), "another identity");
        let (rig, installed, _dir) = install(&signing, false).await;
        assert_eq!(marker(&installed), "old");
        let status = rig.updater.current_status();
        assert_eq!(status.phase, UpdatePhase::InstallFailed);
        assert_eq!(status.error, Some(crate::update::UpdateFailure::Identity));
        assert!(rig.updater.error_text().expect("detail").contains("not signed by the identity"));
        assert!(rig.host_calls().is_empty(), "no relaunch");
    }

    #[tokio::test]
    async fn an_ad_hoc_installed_app_skips_the_requirement_check() {
        for identity in [Identity::AdHoc, Identity::Unsigned] {
            let signing = FakeSigning::new(identity.clone(), "never asked");
            let (rig, installed, _dir) = install(&signing, false).await;
            assert_eq!(marker(&installed), "new", "{identity:?}");
            assert!(
                signing.checked.lock().expect("checked").is_empty(),
                "{identity:?}: no requirement check"
            );
            assert_eq!(rig.host_calls(), vec![HostCall::Relaunch], "{identity:?}");
        }
    }

    #[tokio::test]
    async fn a_bad_minisign_signature_refuses_the_update_for_every_identity() {
        for (identity, accepted) in [
            (Identity::Designated(REQUIREMENT.to_owned()), REQUIREMENT),
            (Identity::Designated(REQUIREMENT.to_owned()), "another identity"),
            (Identity::AdHoc, "never asked"),
            (Identity::Unsigned, "never asked"),
        ] {
            let signing = FakeSigning::new(identity.clone(), accepted);
            let (rig, installed, _dir) = install(&signing, true).await;
            assert_eq!(rig.phase(), UpdatePhase::DownloadFailed, "{identity:?}");
            assert_eq!(marker(&installed), "old", "{identity:?}");
            assert!(!signing.consulted(), "{identity:?}: refused before any bundle check");
            assert!(rig.host_calls().is_empty(), "{identity:?}");
        }
    }

    /// Move the launched app at `app` away and put another bundle, whose
    /// marker reads `foreign`, in its place, as a user who drags another copy
    /// of the app into the folder does.
    fn swap_in_another_bundle(app: &Path) {
        std::fs::rename(app, launched_app_moved(app)).expect("move the launched app");
        std::fs::create_dir_all(app.join("Contents")).expect("swapped-in bundle");
        std::fs::write(app.join("Contents/marker"), "foreign").expect("marker");
    }

    /// The user puts another bundle at the app's path after launch and
    /// before the install (astro-plan-uyguq). The pin the
    /// install takes then would name that bundle, read its identity and
    /// replace it; the launch record refuses it before any identity is read,
    /// and both bundles stay as they were.
    #[tokio::test]
    async fn an_app_swapped_after_launch_is_refused_whatever_its_identity() {
        for identity in
            [Identity::Designated(REQUIREMENT.to_owned()), Identity::AdHoc, Identity::Unsigned]
        {
            let signing = FakeSigning::new(identity.clone(), REQUIREMENT);
            let (rig, installed, _dir) =
                install_after_launch(&signing, false, swap_in_another_bundle).await;

            assert_eq!(marker(&installed), "foreign", "{identity:?}: the swapped-in bundle stays");
            assert_eq!(marker(&launched_app_moved(&installed)), "old", "{identity:?}");
            let status = rig.updater.current_status();
            assert_eq!(status.phase, UpdatePhase::InstallFailed, "{identity:?}");
            assert_eq!(status.error, Some(nothing_kept()), "{identity:?}");
            assert!(
                rig.updater.error_text().expect("detail").contains("launched from"),
                "{identity:?}"
            );
            assert!(!signing.consulted(), "{identity:?}: refused before any identity is read");
            assert!(rig.host_calls().is_empty(), "{identity:?}: no relaunch");
        }
    }

    /// The same swap once the launch record was checked: while the update's
    /// signature is checked, which can take seconds, the user drags another
    /// copy in. The install refuses it rather than replacing
    /// and deleting it, and both bundles stay as they were.
    #[tokio::test]
    async fn an_app_swapped_while_the_update_is_checked_is_refused() {
        let signing = FakeSigning::new(Identity::Designated(REQUIREMENT.to_owned()), REQUIREMENT);
        let hook = Arc::clone(&signing);
        let (rig, installed, _dir) = install_after_launch(&signing, false, move |app| {
            let app = app.to_path_buf();
            hook.during_check(move || swap_in_another_bundle(&app));
        })
        .await;

        assert_eq!(*signing.checked.lock().expect("checked"), ["new"], "the update was checked");
        assert_eq!(marker(&installed), "foreign", "the swapped-in bundle stays");
        assert_eq!(marker(&launched_app_moved(&installed)), "old");
        let status = rig.updater.current_status();
        assert_eq!(status.phase, UpdatePhase::InstallFailed);
        assert_eq!(status.error, Some(nothing_kept()));
        assert!(rig.host_calls().is_empty(), "no relaunch");
    }

    /// The launched app moved away after launch, with nothing in its place:
    /// the user is asked to restart, not told that files could not be read.
    #[tokio::test]
    async fn an_app_moved_after_launch_is_refused() {
        let signing = FakeSigning::new(Identity::AdHoc, "never asked");
        let (rig, installed, _dir) = install_after_launch(&signing, false, |app| {
            std::fs::rename(app, launched_app_moved(app)).expect("move the launched app");
        })
        .await;

        assert!(std::fs::symlink_metadata(&installed).is_err(), "nothing is installed there");
        assert_eq!(marker(&launched_app_moved(&installed)), "old");
        assert_eq!(rig.updater.current_status().error, Some(nothing_kept()));
        assert!(!signing.consulted(), "refused before any identity is read");
        assert!(rig.host_calls().is_empty(), "no relaunch");
    }

    /// The launched app's folder replaced by a file after launch reads as a
    /// replaced app too, not as files that could not be read.
    #[tokio::test]
    async fn an_app_whose_folder_became_a_file_after_launch_is_refused() {
        let signing = FakeSigning::new(Identity::AdHoc, "never asked");
        let moved_folder = |app: &Path| app.parent().expect("folder").with_file_name("Moved");
        let (rig, installed, _dir) = install_after_launch(&signing, false, |app| {
            let folder = app.parent().expect("folder");
            std::fs::rename(folder, moved_folder(app)).expect("move the folder");
            std::fs::write(folder, "a file").expect("a file in its place");
        })
        .await;

        assert_eq!(marker(&moved_folder(&installed).join("PlateVault.app")), "old");
        assert_eq!(rig.updater.current_status().error, Some(nothing_kept()));
        assert!(!signing.consulted(), "refused before any identity is read");
        assert!(rig.host_calls().is_empty(), "no relaunch");
    }

    #[tokio::test]
    async fn an_archive_without_an_app_bundle_is_refused() {
        let dir = tempfile::tempdir().expect("tempdir");
        let installed = installed_app(dir.path());
        let mut archive = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        let mut header = tar::Header::new_gnu();
        header.set_size(3);
        header.set_mode(0o644);
        header.set_cksum();
        archive.append_data(&mut header, "README", &b"new"[..]).expect("entry");
        let archive = archive.into_inner().expect("tar").finish().expect("gzip");
        let staged = super::stage(Package::App, &archive).await;

        let signing = FakeSigning::new(Identity::AdHoc, "never asked");
        let error = crate::update::install::install_bundle(
            &LaunchedBundle::at(installed.clone()).expect("launch"),
            &mut staged.reverify().expect("verified"),
            &signing,
            &crate::update::install::InstallWording::for_tests(),
        )
        .expect_err("refused");
        assert!(
            matches!(&error, crate::update::UpdateError::Manifest(message) if message.contains("exactly one app bundle")),
            "{error}"
        );
        assert_eq!(marker(&installed), "old");
    }
}

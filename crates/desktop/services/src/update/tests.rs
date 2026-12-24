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

mod automatic;
mod notices;
mod verification;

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

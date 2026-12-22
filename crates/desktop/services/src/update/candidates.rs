// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Where an opted-in client finds the newest release candidate: the GitHub
//! release list (`docs/release/release-candidates.md`). Each `rc/vX.Y.Z-rc.N`
//! prerelease carries its own `latest.json`, written and verified before the
//! prerelease is published, so no stable release's assets ever change.
//!
//! The API answer is not trusted for integrity: it only points at a manifest,
//! which then goes through the same parsing and minisign verification as the
//! stable one. Only the fields read here are parsed, and unknown ones are
//! allowed, so an API change that adds fields breaks nothing.

use reqwest::Url;
use semver::Version;
use serde::Deserialize;

use super::UpdateError;

/// The newest releases of the repository, newest first. Twenty reaches past
/// any run of stable releases between two candidates.
pub const RELEASES_URL: &str =
    "https://api.github.com/repos/platevault/platevault/releases?per_page=20";

/// The hosts a candidate's `latest.json` download may start at: the release
/// download URL, and the asset store it redirects to.
const ASSET_HOSTS: [&str; 2] = ["github.com", "objects.githubusercontent.com"];

const MANIFEST_ASSET: &str = "latest.json";

#[derive(Deserialize)]
struct ApiRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<ApiAsset>,
}

#[derive(Deserialize)]
struct ApiAsset {
    name: String,
    browser_download_url: String,
}

/// The candidate whose `latest.json` to read.
#[derive(Debug, PartialEq, Eq)]
pub struct CandidateManifest {
    /// The version its tag names, which its manifest must announce.
    pub version: Version,
    pub url: Url,
}

/// The highest-versioned published, non-draft prerelease tagged
/// `rc/vX.Y.Z-rc.N` with a `latest.json` asset, from the release list `bytes`.
/// `None` when there is none.
///
/// # Errors
///
/// The list is not JSON of the expected shape, or the chosen candidate's
/// asset URL is not an HTTPS URL on a GitHub download host.
pub fn newest_candidate(bytes: &[u8]) -> Result<Option<CandidateManifest>, UpdateError> {
    let releases: Vec<ApiRelease> = serde_json::from_slice(bytes).map_err(|error| {
        UpdateError::Manifest(format!("the GitHub release list is malformed: {error}"))
    })?;
    let newest = releases
        .iter()
        .filter(|release| release.prerelease && !release.draft && release.published_at.is_some())
        .filter_map(|release| {
            let version = candidate_tag_version(&release.tag_name)?;
            let asset = release.assets.iter().find(|asset| asset.name == MANIFEST_ASSET)?;
            Some((version, asset))
        })
        .max_by(|(left, _), (right, _)| left.cmp(right));
    let Some((version, asset)) = newest else { return Ok(None) };
    let url = Url::parse(&asset.browser_download_url)
        .ok()
        .filter(|url| {
            url.scheme() == "https"
                && url.host_str().is_some_and(|host| ASSET_HOSTS.contains(&host))
        })
        .ok_or_else(|| {
            UpdateError::Manifest(format!(
                "the candidate manifest URL {} is not an HTTPS URL on {}",
                asset.browser_download_url,
                ASSET_HOSTS.join(" or ")
            ))
        })?;
    Ok(Some(CandidateManifest { version, url }))
}

/// The `X.Y.Z-rc.N` a `rc/vX.Y.Z-rc.N` tag names.
fn candidate_tag_version(tag: &str) -> Option<Version> {
    let version = Version::parse(tag.strip_prefix("rc/v")?).ok()?;
    is_candidate_version(&version).then_some(version)
}

/// Whether `version` is `X.Y.Z-rc.N`.
pub fn is_candidate_version(version: &Version) -> bool {
    version.build.is_empty()
        && version.pre.as_str().strip_prefix("rc.").is_some_and(|number| {
            !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
        })
}

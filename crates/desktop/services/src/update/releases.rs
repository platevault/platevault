// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Which release a check reads: one page of the GitHub release list
//! (`docs/release/release-candidates.md`). Each published `vX.Y.Z` release and
//! each `rc/vX.Y.Z-rc.N` prerelease carries its own `latest.json`, written
//! and verified while it was a draft, so a published release's assets never
//! change.
//!
//! The API answer is not trusted for integrity: it only points at a manifest,
//! which then goes through manifest parsing, the version checks and minisign
//! verification. Only the fields read here are parsed, and unknown ones are
//! allowed, so an API change that adds fields breaks nothing.

use reqwest::Url;
use semver::Version;
use serde::Deserialize;

use super::UpdateError;

const MANIFEST_ASSET: &str = "latest.json";

/// The `per_page` the release list URL asks for. A longer answer is not the
/// page asked for, so the check refuses it.
const RELEASE_PAGE_SIZE: usize = 100;

/// One release of the list. Every field it is chosen by must be present: a
/// record that leaves one out makes the whole list malformed, so a record
/// that does not say it is published and not a prerelease is never offered.
#[derive(Deserialize)]
struct ApiRelease {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    /// `null` while unpublished. `Option::deserialize` keeps serde from
    /// reading an absent field as `None`.
    #[serde(deserialize_with = "Option::deserialize")]
    published_at: Option<String>,
    assets: Vec<ApiAsset>,
}

#[derive(Deserialize)]
struct ApiAsset {
    name: String,
    browser_download_url: String,
}

/// The release whose `latest.json` a check reads.
#[derive(Debug, PartialEq, Eq)]
pub struct ChosenRelease {
    pub tag: String,
    /// The version its tag names, which its manifest must announce.
    pub version: Version,
    pub manifest_url: Url,
}

/// The highest-versioned published, non-draft release in the release list
/// `bytes` that has a `latest.json` asset: a non-prerelease tagged `vX.Y.Z`,
/// or with `include_candidates` also a prerelease tagged `rc/vX.Y.Z-rc.N`.
/// `None` when there is none. A newer eligible release without the asset is
/// skipped and logged.
///
/// # Errors
///
/// The list is not JSON of the expected shape, a record lacks a field the
/// choice reads, the list is longer than [`RELEASE_PAGE_SIZE`], or the
/// chosen release's asset URL does not parse.
pub fn newest_release(
    bytes: &[u8],
    include_candidates: bool,
) -> Result<Option<ChosenRelease>, UpdateError> {
    let releases: Vec<ApiRelease> = serde_json::from_slice(bytes).map_err(|error| {
        UpdateError::Manifest(format!("the GitHub release list is malformed: {error}"))
    })?;
    if releases.len() > RELEASE_PAGE_SIZE {
        return Err(UpdateError::Manifest(format!(
            "the GitHub release list has {} releases, more than the {RELEASE_PAGE_SIZE} one page holds",
            releases.len()
        )));
    }
    let mut eligible: Vec<(Version, &ApiRelease)> = releases
        .iter()
        .filter(|release| !release.draft && release.published_at.is_some())
        .filter_map(|release| {
            let version = if release.prerelease {
                include_candidates.then(|| candidate_tag_version(&release.tag_name)).flatten()
            } else {
                stable_tag_version(&release.tag_name)
            }?;
            Some((version, release))
        })
        .collect();
    eligible.sort_by(|(left, _), (right, _)| right.cmp(left));
    for (version, release) in eligible {
        let Some(asset) = release.assets.iter().find(|asset| asset.name == MANIFEST_ASSET) else {
            tracing::warn!(tag = %release.tag_name, "a published release has no latest.json; skipped");
            continue;
        };
        let manifest_url = Url::parse(&asset.browser_download_url).map_err(|error| {
            UpdateError::Manifest(format!(
                "the latest.json URL {} of {} is not a URL: {error}",
                asset.browser_download_url, release.tag_name
            ))
        })?;
        return Ok(Some(ChosenRelease { tag: release.tag_name.clone(), version, manifest_url }));
    }
    Ok(None)
}

/// The `X.Y.Z` a `vX.Y.Z` tag names.
fn stable_tag_version(tag: &str) -> Option<Version> {
    let version = Version::parse(tag.strip_prefix('v')?).ok()?;
    (version.pre.is_empty() && version.build.is_empty()).then_some(version)
}

/// The `X.Y.Z-rc.N` a `rc/vX.Y.Z-rc.N` tag names.
fn candidate_tag_version(tag: &str) -> Option<Version> {
    let version = Version::parse(tag.strip_prefix("rc/v")?).ok()?;
    is_candidate_version(&version).then_some(version)
}

/// Whether `version` is `X.Y.Z-rc.N`.
fn is_candidate_version(version: &Version) -> bool {
    version.build.is_empty()
        && version.pre.as_str().strip_prefix("rc.").is_some_and(|number| {
            !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
        })
}

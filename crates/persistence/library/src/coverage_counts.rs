// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Counted captures and the coverage contributions they make.

#[allow(clippy::wildcard_imports)]
use super::*;

/// One logical capture counted toward coverage, on its primary copy.
pub struct CountedCapture {
    pub asset: Asset,
    pub quality: ApplicableQuality,
    /// Oldest last completed verification behind a Usable capture.
    pub verified_at: Option<String>,
}

/// Recorded times are RFC 3339 with trailing fractional zeros trimmed, so their
/// text order is not their time order: compare the instants.
pub fn instant(text: &str) -> Option<time::OffsetDateTime> {
    time::OffsetDateTime::parse(text, &time::format_description::well_known::Rfc3339).ok()
}

pub fn oldest<'a>(times: impl IntoIterator<Item = &'a String>) -> Option<String> {
    times.into_iter().min_by_key(|text| instant(text)).cloned()
}

pub fn latest<'a>(times: impl IntoIterator<Item = &'a String>) -> Option<String> {
    times.into_iter().max_by_key(|text| instant(text)).cloned()
}

pub fn contributions_for(
    session_id: Uuid,
    date_basis: Option<&String>,
    entries: &[CountedCapture],
    candidates: &BTreeSet<Uuid>,
) -> Vec<CoverageContribution> {
    let mut groups: BTreeMap<(Uuid, String, Option<String>), CoverageContribution> =
        BTreeMap::new();
    for CountedCapture { asset, quality, verified_at } in entries {
        let quality = *quality;
        let light = asset.effective.is_light();
        if light == Some(false) {
            continue;
        }
        let channel = asset.effective.filter.clone();
        let availability = format!("{:?}", asset.availability);
        let entry = groups
            .entry((asset.location_id, availability, channel.clone()))
            .or_insert_with(|| CoverageContribution {
                session_id,
                location_id: asset.location_id,
                date_basis: date_basis.cloned(),
                channel,
                captured_seconds: 0.0,
                usable_seconds: 0.0,
                unreviewed_seconds: 0.0,
                unknown_exposure_count: 0,
                drifted_decisions: 0,
                verification_pending: 0,
                duplicate_candidates: 0,
                conflicting_decisions: 0,
                conflicting_copies: 0,
                availability: asset.availability,
                last_observed_at: asset.last_observed_at.clone(),
                last_verified_at: None,
            });
        if instant(&asset.last_observed_at) > instant(&entry.last_observed_at) {
            entry.last_observed_at.clone_from(&asset.last_observed_at);
        }
        match quality {
            ApplicableQuality::ChangedContent { .. } => entry.drifted_decisions += 1,
            ApplicableQuality::VerificationPending { .. } => entry.verification_pending += 1,
            ApplicableQuality::Conflicting => entry.conflicting_decisions += 1,
            ApplicableQuality::ConflictingCopies => entry.conflicting_copies += 1,
            _ => {}
        }
        if candidates.contains(&asset.id) {
            entry.duplicate_candidates += 1;
        }
        match (light, asset.effective.exposure_seconds) {
            (Some(true), Some(exposure)) => {
                entry.captured_seconds += exposure;
                match quality {
                    ApplicableQuality::Usable => {
                        entry.usable_seconds += exposure;
                        let behind = entry.last_verified_at.iter().chain(verified_at);
                        entry.last_verified_at = oldest(behind);
                    }
                    ApplicableQuality::Unreviewed => entry.unreviewed_seconds += exposure,
                    ApplicableQuality::Unusable
                    | ApplicableQuality::ChangedContent { .. }
                    | ApplicableQuality::VerificationPending { .. }
                    | ApplicableQuality::Conflicting
                    | ApplicableQuality::ConflictingCopies => {}
                }
            }
            _ => entry.unknown_exposure_count += 1,
        }
    }
    groups.into_values().collect()
}

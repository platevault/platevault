// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The Moon exposure penalty's typed registry constants (spec 047 FR-026,
//! `moon-penalty-design.md` C1 and C3, owner ruling 2026-12-23). Every limit
//! is a default of a Settings field and is exported as `MOON_PENALTY_THRESHOLDS`
//! and `MOON_MODEL_DEFAULT`; the UI holds no copy. The values are the design's
//! proposal, not research results.

use serde::{Deserialize, Serialize};

use super::moon_avoidance::Limits;

/// The limits of the multiplier `M` (sky-limited exposure multiplier).
///
/// `good` and `failing` are the amber and red stops of the colour ramp (green
/// at 1x). A sample is a hard stop ("not possible") when `M` exceeds
/// `not_possible` or the Moon is closer than `not_possible_separation_deg`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct MoonPenaltyThresholds {
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub good: f64,
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub failing: f64,
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub not_possible: f64,
    /// Closer than this the Moon's halo and glare make the sample impossible
    /// whatever `M` is; the model is not validated there.
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub not_possible_separation_deg: f64,
}

/// The registry defaults of the Settings fields.
pub const MOON_PENALTY_THRESHOLDS: MoonPenaltyThresholds = MoonPenaltyThresholds {
    good: 1.5,
    failing: 3.0,
    not_possible: 10.0,
    not_possible_separation_deg: 5.0,
};

/// Minutes between the samples of a night's penalty series (spec 047 data-model
/// `sample_interval_min`). The strip scale is bead astro_plan-p274p's.
pub const MOON_SAMPLE_INTERVAL_MIN: f64 = 10.0;

/// The registry defaults of the Settings fields that `MOON_PENALTY_THRESHOLDS`
/// does not hold (spec 047 data-model "Moon exposure penalty registry").
pub const MOON_LOW_CONFIDENCE_SEPARATION_DEG: f64 = 30.0;
pub const MOON_LOW_CONFIDENCE_ALTITUDE_DEG: f64 = 10.0;
pub const MOON_OPPOSITION_SURGE_DEFAULT: bool = false;

/// The Moon curve fit (spec 047 FR-030): the Moon and the Target are both at
/// this altitude, the contour is sampled at this step in days from full, a
/// contour at full Moon this wide has saturated, and a saturated band exports
/// the curve below.
pub const MOON_FIT_ALTITUDE_DEG: f64 = 45.0;
pub const MOON_FIT_AGE_STEP_DAYS: f64 = 0.5;
pub const MOON_FIT_SATURATION_DEG: f64 = 120.0;
pub const MOON_FIT_SATURATED_DISTANCE_DEG: f64 = 180.0;
pub const MOON_FIT_SATURATED_WIDTH_DAYS: f64 = 14.0;

/// The ranges a Moon penalty Settings field must keep. The ordering rules
/// (`1 < good < failing < notPossible`, `usableLimit <= notPossible`) are
/// checked beside the fields in `MoonPenaltySettings::validate`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MoonPenaltyRanges {
    /// The largest `notPossible` limit.
    pub not_possible_max: f64,
    pub not_possible_separation_deg: Limits,
    pub low_confidence_separation_deg: Limits,
    pub low_confidence_altitude_deg: Limits,
    pub sample_interval_min: Limits,
}

pub const MOON_PENALTY_RANGES: MoonPenaltyRanges = MoonPenaltyRanges {
    not_possible_max: 100.0,
    not_possible_separation_deg: Limits { min: 0.0, max: 30.0 },
    low_confidence_separation_deg: Limits { min: 0.0, max: 60.0 },
    low_confidence_altitude_deg: Limits { min: 0.0, max: 30.0 },
    sample_interval_min: Limits { min: 1.0, max: 60.0 },
};

/// Which Moon model plans a night (spec 047 FR-030).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum MoonModel {
    /// The sky-brightness model: the multiplier `M`.
    #[default]
    Physics,
    /// The per-band Moon-avoidance curve (`MoonAvoidanceCurve`), unchanged.
    Curve,
}

/// The model a library starts on.
pub const MOON_MODEL_DEFAULT: MoonModel = MoonModel::Physics;

/// The penalty of one instant for one filter (spec 047 FR-022).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct MoonPenalty {
    /// `1 + Moon photons / dark-sky photons` over the filter's passbands;
    /// 1 with the Moon below the site's obstruction floor.
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub multiplier: f64,
    /// Not possible: `multiplier` above the limit or the Moon closer than the
    /// floor separation.
    pub hard_stop: bool,
    /// The site's darkness is the library's assumed class, not set by the user.
    pub assumed: bool,
}

/// One night sample of a Moon penalty series: the penalty with what the
/// strip's tooltip states about the instant.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct MoonPenaltySample {
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub multiplier: f64,
    pub hard_stop: bool,
    pub assumed: bool,
    /// Topocentric Moon to Target separation, degrees.
    pub separation_deg: Option<f64>,
    /// The Target's geometric altitude, degrees.
    pub altitude_deg: Option<f64>,
}

/// A night's Moon penalty per sample for one Target and filter: the samples
/// sit evenly from `night_start_utc` to `night_end_utc`, both included, the
/// instants of the altitude samples. Empty when the Target has no position.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct MoonPenaltySeries {
    #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
    #[serde(with = "time::serde::rfc3339")]
    pub night_start_utc: time::OffsetDateTime,
    #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
    #[serde(with = "time::serde::rfc3339")]
    pub night_end_utc: time::OffsetDateTime,
    pub samples: Vec<MoonPenaltySample>,
}

/// The Moon numbers of a goal's usable window (spec 047 FR-022, FR-023): the
/// multiplier over the window's samples and the share of the Moon-free
/// exposure rate the Moon leaves. Numbers only; the UI colours them with
/// [`MOON_PENALTY_THRESHOLDS`].
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct MoonSummary {
    /// The largest `M` of the window's samples.
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub worst_multiplier: f64,
    /// The smallest `M` of the window's samples.
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub best_multiplier: f64,
    /// The median `M` of the window's samples.
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub median_multiplier: f64,
    /// Moon yield `sum(dt / M) / sum(dt)` over the window, 1 with no Moon.
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub moon_yield: f64,
    /// Minutes of the Moon-free window the Moon makes not possible (a hard
    /// stop, or `M` above the failing limit); they are outside the window.
    pub not_possible_minutes: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ramp_stops_are_ordered_above_one() {
        let t = MOON_PENALTY_THRESHOLDS;
        assert!(1.0 < t.good && t.good < t.failing && t.failing < t.not_possible);
    }
}

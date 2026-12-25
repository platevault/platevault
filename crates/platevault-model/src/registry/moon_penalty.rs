// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The Moon exposure penalty's typed registry constants (spec 047 FR-026,
//! `moon-penalty-design.md` C1 and C3, owner ruling 2026-12-23). Every limit
//! is a default of a Settings field and is exported as `MOON_PENALTY_THRESHOLDS`
//! and `MOON_MODEL_DEFAULT`; the UI holds no copy. The values are the design's
//! proposal, not research results.

use serde::{Deserialize, Serialize};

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ramp_stops_are_ordered_above_one() {
        let t = MOON_PENALTY_THRESHOLDS;
        assert!(1.0 < t.good && t.good < t.failing && t.failing < t.not_possible);
    }
}

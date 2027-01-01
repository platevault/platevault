// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The Moon penalty Settings of spec 047 FR-026 and spec 063 FR-044b: the
//! library's values, a Project's field-by-field override, and the effective
//! merge with each field's source.
//!
//! Every default and range is the registry's (`registry::moon_penalty`). The
//! values sit beside the plan criteria, not in them, so a criteria save and a
//! Moon save never stale each other; each has its own revision.
//!
//! There is no Moon model switch (owner ruling Q10, 2026-12-24): physics is the
//! model, and `curve_override` names the bands a curve replaces it for. A
//! band's curve itself stays in the plan criteria.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::registry::moon_penalty::{
    MoonPenaltyThresholds, MOON_LOW_CONFIDENCE_ALTITUDE_DEG, MOON_LOW_CONFIDENCE_SEPARATION_DEG,
    MOON_OPPOSITION_SURGE_DEFAULT, MOON_PENALTY_RANGES, MOON_PENALTY_THRESHOLDS,
    MOON_SAMPLE_INTERVAL_MIN,
};
use crate::registry::sky_darkness::ASSUMED_BORTLE_CLASS;
use crate::{
    bortle_class_value, Band, CriteriaSource, LibraryError, LibraryPlanCriteria,
    MoonAvoidanceCurve, Revision,
};

/// The library's Moon penalty settings, or the effective set after a merge.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct MoonPenaltySettings {
    /// The amber stop of the ramp.
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub good: f64,
    /// The red stop of the ramp.
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub failing: f64,
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub not_possible: f64,
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub not_possible_separation_deg: f64,
    /// The largest `M` a sample may have and still be usable.
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub usable_limit: f64,
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub low_confidence_separation_deg: f64,
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub low_confidence_moon_altitude_deg: f64,
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub sample_interval_min: f64,
    pub opposition_surge: bool,
    /// The Bortle class a site without its own darkness is assumed to have.
    pub assumed_bortle_class: u8,
    /// The bands graded by their curve instead of the physical model.
    pub curve_override: BTreeSet<Band>,
}

impl MoonPenaltySettings {
    /// The registry defaults: every field at its default, no curve override.
    #[must_use]
    pub fn registry_default() -> Self {
        let t = MOON_PENALTY_THRESHOLDS;
        Self {
            good: t.good,
            failing: t.failing,
            not_possible: t.not_possible,
            not_possible_separation_deg: t.not_possible_separation_deg,
            usable_limit: t.failing,
            low_confidence_separation_deg: MOON_LOW_CONFIDENCE_SEPARATION_DEG,
            low_confidence_moon_altitude_deg: MOON_LOW_CONFIDENCE_ALTITUDE_DEG,
            sample_interval_min: MOON_SAMPLE_INTERVAL_MIN,
            opposition_surge: MOON_OPPOSITION_SURGE_DEFAULT,
            assumed_bortle_class: ASSUMED_BORTLE_CLASS,
            curve_override: BTreeSet::new(),
        }
    }

    /// The limits the penalty compute reads.
    #[must_use]
    pub const fn thresholds(&self) -> MoonPenaltyThresholds {
        MoonPenaltyThresholds {
            good: self.good,
            failing: self.failing,
            not_possible: self.not_possible,
            not_possible_separation_deg: self.not_possible_separation_deg,
        }
    }

    /// # Errors
    /// `InvalidInput` naming the first field outside its registry range or
    /// out of order: `good`, `failing`, `notPossible`,
    /// `notPossibleSeparationDeg`, `usableLimit`, `lowConfidenceSeparationDeg`,
    /// `lowConfidenceMoonAltitudeDeg`, `sampleIntervalMin` or
    /// `assumedBortleClass`.
    pub fn validate(&self) -> Result<(), LibraryError> {
        let ranges = MOON_PENALTY_RANGES;
        let checks = [
            ("good", self.good > 1.0 && self.good < self.failing, "above 1 and below failing"),
            (
                "failing",
                self.failing > self.good && self.failing < self.not_possible,
                "above good and below notPossible",
            ),
            (
                "notPossible",
                self.not_possible > self.failing && self.not_possible <= ranges.not_possible_max,
                "above failing and at most the registry maximum",
            ),
            (
                "notPossibleSeparationDeg",
                ranges.not_possible_separation_deg.contains(self.not_possible_separation_deg),
                "inside the registry range",
            ),
            (
                "usableLimit",
                self.usable_limit > 1.0 && self.usable_limit <= self.not_possible,
                "above 1 and at most notPossible",
            ),
            (
                "lowConfidenceSeparationDeg",
                ranges.low_confidence_separation_deg.contains(self.low_confidence_separation_deg),
                "inside the registry range",
            ),
            (
                "lowConfidenceMoonAltitudeDeg",
                ranges.low_confidence_altitude_deg.contains(self.low_confidence_moon_altitude_deg),
                "inside the registry range",
            ),
            (
                "sampleIntervalMin",
                ranges.sample_interval_min.contains(self.sample_interval_min),
                "inside the registry range",
            ),
            (
                "assumedBortleClass",
                bortle_class_value(f64::from(self.assumed_bortle_class)).is_some(),
                "a class from 1 to 9",
            ),
        ];
        match checks.into_iter().find(|(_, valid, _)| !valid) {
            Some((field, _, rule)) => Err(LibraryError::invalid_field(
                field,
                format!("{field} must be {rule} (spec 047 Moon exposure penalty registry)"),
            )),
            None => Ok(()),
        }
    }
}

/// A Project's Moon penalty settings: `None` inherits the library's value.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct MoonPenaltyOverride {
    #[serde(default)]
    #[cfg_attr(feature = "wire", specta(type = Option<specta_typescript::Number>))]
    pub good: Option<f64>,
    #[serde(default)]
    #[cfg_attr(feature = "wire", specta(type = Option<specta_typescript::Number>))]
    pub failing: Option<f64>,
    #[serde(default)]
    #[cfg_attr(feature = "wire", specta(type = Option<specta_typescript::Number>))]
    pub not_possible: Option<f64>,
    #[serde(default)]
    #[cfg_attr(feature = "wire", specta(type = Option<specta_typescript::Number>))]
    pub not_possible_separation_deg: Option<f64>,
    #[serde(default)]
    #[cfg_attr(feature = "wire", specta(type = Option<specta_typescript::Number>))]
    pub usable_limit: Option<f64>,
    #[serde(default)]
    #[cfg_attr(feature = "wire", specta(type = Option<specta_typescript::Number>))]
    pub low_confidence_separation_deg: Option<f64>,
    #[serde(default)]
    #[cfg_attr(feature = "wire", specta(type = Option<specta_typescript::Number>))]
    pub low_confidence_moon_altitude_deg: Option<f64>,
    #[serde(default)]
    #[cfg_attr(feature = "wire", specta(type = Option<specta_typescript::Number>))]
    pub sample_interval_min: Option<f64>,
    #[serde(default)]
    pub opposition_surge: Option<bool>,
    #[serde(default)]
    pub assumed_bortle_class: Option<u8>,
    /// Only the bands the Project sets, on or off; a band left out inherits.
    #[serde(default)]
    pub curve_override: BTreeMap<Band, bool>,
}

impl MoonPenaltyOverride {
    /// Whether the override sets nothing.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// Where each effective field came from, keyed by its wire name;
/// a band's override flag is `curveOverride.<band>` (`curveOverride.Ha`).
pub type MoonSettingSources = BTreeMap<String, CriteriaSource>;

/// The settings a read used, with the source of each field.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct EffectiveMoonSettings {
    pub values: MoonPenaltySettings,
    pub sources: MoonSettingSources,
    pub library_revision: Revision,
    pub project_id: Option<Uuid>,
    pub override_revision: Option<Revision>,
}

/// The library's stored settings at their revision; revision 0 is the
/// registry defaults before any save.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct LibraryMoonSettings {
    pub settings: MoonPenaltySettings,
    pub revision: Revision,
}

/// A Project's stored override, its revision (0 before a first save) and the
/// settings it plans under.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ProjectMoonSettings {
    pub project_id: Uuid,
    pub r#override: MoonPenaltyOverride,
    pub revision: Revision,
    pub effective: EffectiveMoonSettings,
}

/// The tool a Moon curve was exported from. All three use the Lorentzian of
/// `MoonAvoidanceCurve`; the format only sets the range the tool allows.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum MoonCurveFormat {
    /// Target Scheduler Classic: Separation 0 to 180, Width 1 to 14.
    TargetScheduler,
    /// ACP `MoonAvoid`: distance and width.
    Acp,
    /// Voyager Lorentzian.
    Voyager,
}

impl MoonCurveFormat {
    /// Check `curve` as `band`'s under this tool's range.
    ///
    /// # Errors
    /// `InvalidInput` naming `curve.distanceDeg` or `curve.widthDays`.
    pub fn validate(self, band: Band, curve: &MoonAvoidanceCurve) -> Result<(), LibraryError> {
        let key = serde_json::to_value(band).ok();
        let key = key.as_ref().and_then(|v| v.as_str()).unwrap_or_default();
        curve.validate_band(key).map_err(|error| error.within_field("curve"))?;
        if self == Self::TargetScheduler && !(1.0..=14.0).contains(&curve.width_days) {
            return Err(LibraryError::invalid_field(
                "curve.widthDays",
                format!("Target Scheduler's Width is 1 to 14, got {}", curve.width_days),
            ));
        }
        Ok(())
    }
}

/// What an import changed: the library criteria (the band's curve) and the
/// library Moon settings (the band's override turned on), both committed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ImportedMoonCurve {
    // The contract's mirror type: exporting the model type too would register
    // two `LibraryPlanCriteria` definitions (plan_criteria_ts.rs).
    #[cfg_attr(feature = "wire", specta(type = crate::plan_criteria_ts::LibraryCriteria))]
    pub criteria: LibraryPlanCriteria,
    pub moon_settings: LibraryMoonSettings,
}

/// One band's fitted curve, as export writes it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct BandCurveFit {
    pub band: Band,
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub distance_deg: f64,
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub width_days: f64,
    /// The root-mean-square gap between the fitted curve and the physical
    /// contour, in degrees; absent when the contour saturated.
    #[cfg_attr(feature = "wire", specta(type = Option<specta_typescript::Number>))]
    pub fit_error_deg: Option<f64>,
    /// The contour at full Moon is too wide to fit: the curve is the registry's
    /// saturated curve, and the dialog says so.
    pub saturated: bool,
}

/// Which colour response a fit read (spec 047 FR-035, camera-response.md Q8).
/// Until the owner rules which camera a fit uses, every export is `Builtin`:
/// the built-in OSC response, independent of any rig, so it is repeatable.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum MoonFitResponseSource {
    Builtin,
}

/// The fit of every band for one site at one red stop.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct MoonFitExport {
    pub site_id: Uuid,
    /// The SQM the fit read: the site's own, its class's or the assumed one.
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub sqm: f64,
    pub sqm_source: crate::SqmSource,
    /// The red stop (`failing`) the contour was taken at.
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub failing: f64,
    /// The colour response the contour read, so a fit made with a measured
    /// response is not mistaken for the generic one.
    pub response_source: MoonFitResponseSource,
    pub bands: Vec<BandCurveFit>,
}

/// Every scalar field as (wire name, how to take the override's value into the
/// merged settings). One list drives the merge and its sources.
macro_rules! merge_scalars {
    ($merged:ident, $over:ident, $sources:ident, $($field:ident => $key:literal),+ $(,)?) => {$(
        if let Some(value) = $over.$field {
            $merged.$field = value;
            $sources.insert($key.to_owned(), CriteriaSource::Project);
        }
    )+};
}

impl EffectiveMoonSettings {
    /// The library's settings alone.
    #[must_use]
    pub fn library(library: &LibraryMoonSettings) -> Self {
        let mut sources: MoonSettingSources =
            SCALAR_KEYS.iter().map(|key| ((*key).to_owned(), CriteriaSource::Library)).collect();
        for band in Band::ALL {
            sources.insert(curve_key(band), CriteriaSource::Library);
        }
        Self {
            values: library.settings.clone(),
            sources,
            library_revision: library.revision,
            project_id: None,
            override_revision: None,
        }
    }

    /// Merge `project`'s override at `override_revision` over the library: a
    /// set field wins, an unset one inherits.
    #[must_use]
    pub fn merge(
        library: &LibraryMoonSettings,
        project_id: Uuid,
        project: &MoonPenaltyOverride,
        override_revision: Revision,
    ) -> Self {
        let mut merged = Self::library(library);
        merged.project_id = Some(project_id);
        merged.override_revision = Some(override_revision);
        let (values, sources) = (&mut merged.values, &mut merged.sources);
        merge_scalars!(values, project, sources,
            good => "good",
            failing => "failing",
            not_possible => "notPossible",
            not_possible_separation_deg => "notPossibleSeparationDeg",
            usable_limit => "usableLimit",
            low_confidence_separation_deg => "lowConfidenceSeparationDeg",
            low_confidence_moon_altitude_deg => "lowConfidenceMoonAltitudeDeg",
            sample_interval_min => "sampleIntervalMin",
            opposition_surge => "oppositionSurge",
            assumed_bortle_class => "assumedBortleClass",
        );
        for (band, on) in &project.curve_override {
            if *on {
                values.curve_override.insert(*band);
            } else {
                values.curve_override.remove(band);
            }
            sources.insert(curve_key(*band), CriteriaSource::Project);
        }
        merged
    }
}

const SCALAR_KEYS: [&str; 10] = [
    "good",
    "failing",
    "notPossible",
    "notPossibleSeparationDeg",
    "usableLimit",
    "lowConfidenceSeparationDeg",
    "lowConfidenceMoonAltitudeDeg",
    "sampleIntervalMin",
    "oppositionSurge",
    "assumedBortleClass",
];

fn curve_key(band: Band) -> String {
    let name = serde_json::to_value(band).ok();
    format!("curveOverride.{}", name.as_ref().and_then(|v| v.as_str()).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROJECT: Uuid = Uuid::from_u128(9);

    fn library() -> LibraryMoonSettings {
        LibraryMoonSettings { settings: MoonPenaltySettings::registry_default(), revision: 2 }
    }

    fn field(settings: &MoonPenaltySettings) -> Option<String> {
        settings.validate().err().and_then(|e| e.field().map(ToString::to_string))
    }

    #[test]
    fn the_registry_default_is_valid_and_matches_the_registry() {
        let defaults = MoonPenaltySettings::registry_default();
        defaults.validate().unwrap();
        assert_eq!(defaults.thresholds(), MOON_PENALTY_THRESHOLDS);
        assert!((defaults.usable_limit - MOON_PENALTY_THRESHOLDS.failing).abs() < f64::EPSILON);
        assert!(defaults.curve_override.is_empty());
    }

    #[test]
    fn out_of_range_and_out_of_order_fields_are_named() {
        let d = MoonPenaltySettings::registry_default;
        let cases: [(MoonPenaltySettings, &str); 8] = [
            (MoonPenaltySettings { good: 4.0, failing: 3.0, ..d() }, "good"),
            (MoonPenaltySettings { good: 1.0, ..d() }, "good"),
            (
                MoonPenaltySettings { not_possible_separation_deg: 31.0, ..d() },
                "notPossibleSeparationDeg",
            ),
            (MoonPenaltySettings { sample_interval_min: 0.0, ..d() }, "sampleIntervalMin"),
            (MoonPenaltySettings { not_possible: 101.0, ..d() }, "notPossible"),
            (MoonPenaltySettings { usable_limit: 11.0, ..d() }, "usableLimit"),
            (MoonPenaltySettings { assumed_bortle_class: 10, ..d() }, "assumedBortleClass"),
            (MoonPenaltySettings { good: f64::NAN, ..d() }, "good"),
        ];
        for (settings, expected) in cases {
            assert_eq!(field(&settings).as_deref(), Some(expected), "{settings:?}");
        }
    }

    #[test]
    fn a_project_override_merges_field_by_field_with_sources() {
        let mut project = MoonPenaltyOverride { not_possible: Some(6.0), ..Default::default() };
        project.curve_override.insert(Band::Ha, true);
        let merged = EffectiveMoonSettings::merge(&library(), PROJECT, &project, 3);
        assert!((merged.values.not_possible - 6.0).abs() < f64::EPSILON);
        assert!((merged.values.failing - 3.0).abs() < f64::EPSILON);
        assert_eq!(merged.values.curve_override, BTreeSet::from([Band::Ha]));
        assert_eq!(merged.sources["notPossible"], CriteriaSource::Project);
        assert_eq!(merged.sources["failing"], CriteriaSource::Library);
        assert_eq!(merged.sources["curveOverride.Ha"], CriteriaSource::Project);
        assert_eq!(merged.sources["curveOverride.SII"], CriteriaSource::Library);
        assert_eq!((merged.library_revision, merged.override_revision), (2, Some(3)));
    }

    #[test]
    fn a_project_can_turn_a_library_band_override_off() {
        let mut lib = library();
        lib.settings.curve_override.insert(Band::Oiii);
        let mut project = MoonPenaltyOverride::default();
        project.curve_override.insert(Band::Oiii, false);
        let merged = EffectiveMoonSettings::merge(&lib, PROJECT, &project, 1);
        assert!(merged.values.curve_override.is_empty());
    }
}

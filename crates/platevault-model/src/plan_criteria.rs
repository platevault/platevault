// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Library default and Project override planning criteria (D-W175,
//! `specs/063-clean-rebuild-contract/contracts/plan-criteria-ipc.md`).
//!
//! The library holds one full criteria set, seeded so a new library plans
//! without the user setting anything. A Project stores an override in which
//! every field is optional; an unset field inherits the library value. The
//! Moon merges per band, each band's curve as a whole: distance and width are
//! one Lorentzian and never mix between the library and a Project.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    Band, Darkness, LibraryError, MoonAvoidance, MoonAvoidanceCurve, MoonCriterion, PlanCriteria,
    Revision,
};

/// Every band, in [`Band`] order.
const BANDS: [Band; 7] = [Band::L, Band::R, Band::G, Band::B, Band::Ha, Band::Sii, Band::Oiii];

/// A band's wire name, as `MoonAvoidance` keys it.
const fn band_key(band: Band) -> &'static str {
    match band {
        Band::L => "L",
        Band::R => "R",
        Band::G => "G",
        Band::B => "B",
        Band::Ha => "Ha",
        Band::Sii => "SII",
        Band::Oiii => "OIII",
    }
}

/// A full criteria set: the library's, or the effective one after a merge.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct PlanCriteriaValues {
    /// Geometric altitude above a flat horizon, without refraction, in [0, 90).
    pub min_altitude_deg: f64,
    pub darkness: Darkness,
    /// The Moon rule of every band: one Moon-avoidance curve per band (spec 047 FR-009/010).
    pub moon: MoonAvoidance,
    /// Shortest window kept after inward rounding, 1 to 1440.
    pub min_duration_minutes: u32,
}

impl PlanCriteriaValues {
    /// The library seed (D-W175): 30°, astronomical darkness, spec 047's
    /// Moon curves and 60 minutes.
    pub const SEED: Self = Self {
        min_altitude_deg: 30.0,
        darkness: Darkness::Astronomical,
        moon: MoonAvoidance::DEFAULT,
        min_duration_minutes: 60,
    };

    /// These values with one flat Moon criterion, for the compute paths that
    /// grade a band at a time.
    #[must_use]
    pub const fn with_moon(&self, moon: MoonCriterion) -> PlanCriteria {
        PlanCriteria {
            min_altitude_deg: self.min_altitude_deg,
            darkness: self.darkness,
            moon,
            min_duration_minutes: self.min_duration_minutes,
        }
    }

    /// # Errors
    /// `InvalidInput` naming the field: `minAltitudeDeg`,
    /// `minDurationMinutes` or `moon.<band>.<field>`.
    pub fn validate(&self) -> Result<(), LibraryError> {
        self.with_moon(MoonCriterion::None).validate()?;
        self.moon.validate().map_err(|error| error.within_field("moon"))
    }
}

/// The ranges the criteria form offers, exported as `PLAN_CRITERIA_LIMITS` so
/// the TypeScript form keeps no copy. The library's own checks
/// ([`crate::PlanCriteria::validate`]) accept the open intervals around them:
/// an altitude below 90, a separation above 0 and below 180.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanCriteriaLimits {
    pub altitude_min_deg: f64,
    pub altitude_max_deg: f64,
    pub minutes_min: u32,
    pub minutes_max: u32,
    pub separation_min_deg: f64,
    pub separation_max_deg: f64,
}

impl PlanCriteriaLimits {
    pub const LIMITS: Self = Self {
        altitude_min_deg: 0.0,
        altitude_max_deg: 89.9,
        minutes_min: 1,
        minutes_max: crate::MAX_MINUTES,
        separation_min_deg: 1.0,
        separation_max_deg: 179.0,
    };
}

/// The bands a Project overrides; a band left out inherits the library's curve.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct MoonAvoidanceOverride {
    #[serde(rename = "L", default, skip_serializing_if = "Option::is_none")]
    pub l: Option<MoonAvoidanceCurve>,
    #[serde(rename = "R", default, skip_serializing_if = "Option::is_none")]
    pub r: Option<MoonAvoidanceCurve>,
    #[serde(rename = "G", default, skip_serializing_if = "Option::is_none")]
    pub g: Option<MoonAvoidanceCurve>,
    #[serde(rename = "B", default, skip_serializing_if = "Option::is_none")]
    pub b: Option<MoonAvoidanceCurve>,
    #[serde(rename = "Ha", default, skip_serializing_if = "Option::is_none")]
    pub ha: Option<MoonAvoidanceCurve>,
    #[serde(rename = "SII", default, skip_serializing_if = "Option::is_none")]
    pub sii: Option<MoonAvoidanceCurve>,
    #[serde(rename = "OIII", default, skip_serializing_if = "Option::is_none")]
    pub oiii: Option<MoonAvoidanceCurve>,
}

impl MoonAvoidanceOverride {
    /// `band`'s overriding curve, if the Project sets one.
    #[must_use]
    pub const fn curve(&self, band: Band) -> Option<MoonAvoidanceCurve> {
        match band {
            Band::L => self.l,
            Band::R => self.r,
            Band::G => self.g,
            Band::B => self.b,
            Band::Ha => self.ha,
            Band::Sii => self.sii,
            Band::Oiii => self.oiii,
        }
    }

    /// Set or clear `band`'s overriding curve.
    pub fn set(&mut self, band: Band, curve: Option<MoonAvoidanceCurve>) {
        *match band {
            Band::L => &mut self.l,
            Band::R => &mut self.r,
            Band::G => &mut self.g,
            Band::B => &mut self.b,
            Band::Ha => &mut self.ha,
            Band::Sii => &mut self.sii,
            Band::Oiii => &mut self.oiii,
        } = curve;
    }

    /// Whether no band is overridden.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        BANDS.iter().all(|band| self.curve(*band).is_none())
    }

    /// # Errors
    /// `InvalidInput` naming the first overridden band out of range, as
    /// `<band>.<field>`.
    pub fn validate(&self) -> Result<(), LibraryError> {
        for band in BANDS {
            if let Some(curve) = self.curve(band) {
                curve.validate_band(band_key(band))?;
            }
        }
        Ok(())
    }
}

/// A Project's overrides: `None` (or a band left out) inherits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct PlanCriteriaOverride {
    pub min_altitude_deg: Option<f64>,
    pub darkness: Option<Darkness>,
    /// Only the bands the Project overrides; a band left out inherits.
    #[serde(default)]
    pub moon: MoonAvoidanceOverride,
    pub min_duration_minutes: Option<u32>,
}

impl PlanCriteriaOverride {
    /// Whether the override sets nothing, which equals no override.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.min_altitude_deg.is_none()
            && self.darkness.is_none()
            && self.min_duration_minutes.is_none()
            && self.moon.is_empty()
    }

    /// # Errors
    /// `InvalidInput` naming the first invalid set field, as
    /// [`PlanCriteriaValues::validate`] names it.
    pub fn validate(&self) -> Result<(), LibraryError> {
        // Each set scalar is checked against the seed's others, so only the
        // set field can fail.
        let seed = PlanCriteriaValues::SEED;
        let mut probe = seed.with_moon(MoonCriterion::None);
        if let Some(altitude) = self.min_altitude_deg {
            probe.min_altitude_deg = altitude;
        }
        if let Some(minutes) = self.min_duration_minutes {
            probe.min_duration_minutes = minutes;
        }
        probe.validate()?;
        self.moon.validate().map_err(|error| error.within_field("moon"))
    }
}

/// Where an effective criteria field came from.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum CriteriaSource {
    Library,
    Project,
    /// The caller's criteria for one read, never stored.
    Request,
}

/// One source per band, keyed like `MoonAvoidance`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct BandSources {
    #[serde(rename = "L")]
    pub l: CriteriaSource,
    #[serde(rename = "R")]
    pub r: CriteriaSource,
    #[serde(rename = "G")]
    pub g: CriteriaSource,
    #[serde(rename = "B")]
    pub b: CriteriaSource,
    #[serde(rename = "Ha")]
    pub ha: CriteriaSource,
    #[serde(rename = "SII")]
    pub sii: CriteriaSource,
    #[serde(rename = "OIII")]
    pub oiii: CriteriaSource,
}

impl BandSources {
    /// Every band from `source`.
    #[must_use]
    pub const fn all(source: CriteriaSource) -> Self {
        Self { l: source, r: source, g: source, b: source, ha: source, sii: source, oiii: source }
    }

    /// `band`'s source.
    #[must_use]
    pub const fn get(&self, band: Band) -> CriteriaSource {
        match band {
            Band::L => self.l,
            Band::R => self.r,
            Band::G => self.g,
            Band::B => self.b,
            Band::Ha => self.ha,
            Band::Sii => self.sii,
            Band::Oiii => self.oiii,
        }
    }

    fn set(&mut self, band: Band, source: CriteriaSource) {
        *match band {
            Band::L => &mut self.l,
            Band::R => &mut self.r,
            Band::G => &mut self.g,
            Band::B => &mut self.b,
            Band::Ha => &mut self.ha,
            Band::Sii => &mut self.sii,
            Band::Oiii => &mut self.oiii,
        } = source;
    }
}

/// The source of each effective field.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct CriteriaSources {
    pub min_altitude_deg: CriteriaSource,
    pub darkness: CriteriaSource,
    pub moon: BandSources,
    pub min_duration_minutes: CriteriaSource,
}

impl CriteriaSources {
    /// Every field from `source`.
    #[must_use]
    pub const fn all(source: CriteriaSource) -> Self {
        Self {
            min_altitude_deg: source,
            darkness: source,
            moon: BandSources::all(source),
            min_duration_minutes: source,
        }
    }
}

/// The library's stored criteria at their revision. A catalog always holds
/// one row, seeded at revision 1.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct LibraryPlanCriteria {
    pub criteria: PlanCriteriaValues,
    pub revision: Revision,
}

/// The criteria a read used, with the source of each field.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct EffectivePlanCriteria {
    pub values: PlanCriteriaValues,
    pub sources: CriteriaSources,
    /// The library row's revision the values were merged from.
    pub library_revision: Revision,
    /// The Project the values were merged for; absent for a library-only read.
    pub project_id: Option<Uuid>,
    /// That Project's override revision (0 before its first save); absent
    /// when `project_id` is.
    pub override_revision: Option<Revision>,
}

impl EffectivePlanCriteria {
    /// The library's values alone.
    #[must_use]
    pub const fn library(library: &LibraryPlanCriteria) -> Self {
        Self {
            values: library.criteria,
            sources: CriteriaSources::all(CriteriaSource::Library),
            library_revision: library.revision,
            project_id: None,
            override_revision: None,
        }
    }

    /// Merge `project_id`'s override at `override_revision` (0 before its
    /// first save) over the library: a set field wins, an unset one
    /// inherits; the Moon merges per band, each band's curve whole.
    #[must_use]
    pub fn merge(
        library: &LibraryPlanCriteria,
        project_id: Uuid,
        project: &PlanCriteriaOverride,
        override_revision: Revision,
    ) -> Self {
        let mut merged = Self::library(library);
        merged.project_id = Some(project_id);
        merged.override_revision = Some(override_revision);
        if let Some(altitude) = project.min_altitude_deg {
            merged.values.min_altitude_deg = altitude;
            merged.sources.min_altitude_deg = CriteriaSource::Project;
        }
        if let Some(darkness) = project.darkness {
            merged.values.darkness = darkness;
            merged.sources.darkness = CriteriaSource::Project;
        }
        if let Some(minutes) = project.min_duration_minutes {
            merged.values.min_duration_minutes = minutes;
            merged.sources.min_duration_minutes = CriteriaSource::Project;
        }
        for band in BANDS {
            if let Some(curve) = project.moon.curve(band) {
                merged.values.moon.set(band, curve);
                merged.sources.moon.set(band, CriteriaSource::Project);
            }
        }
        merged
    }

    /// These criteria with a caller's values for one read: the values are the
    /// request's, and each field that differs from the value it replaces
    /// takes source `request`; an equal field keeps its source.
    #[must_use]
    pub fn with_request(mut self, request: &PlanCriteriaValues) -> Self {
        #[allow(clippy::float_cmp)]
        if request.min_altitude_deg != self.values.min_altitude_deg {
            self.sources.min_altitude_deg = CriteriaSource::Request;
        }
        if request.darkness != self.values.darkness {
            self.sources.darkness = CriteriaSource::Request;
        }
        if request.min_duration_minutes != self.values.min_duration_minutes {
            self.sources.min_duration_minutes = CriteriaSource::Request;
        }
        for band in BANDS {
            if request.moon.curve(band) != self.values.moon.curve(band) {
                self.sources.moon.set(band, CriteriaSource::Request);
            }
        }
        self.values = *request;
        self
    }
}

/// What a reminder subscription keeps: the criteria the user confirmed at
/// activation (PLAN-FR-06). A legacy subscription kept one fixed Moon
/// criterion and no provenance; a new one keeps the reviewed curves with
/// their sources and revisions. Neither shape is rewritten into the other.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ReminderCriteria {
    /// Activated before D-W175: one Moon separation every night.
    FixedMoon { criteria: PlanCriteria },
    /// Activated under D-W175: one curve per band, with the sources and
    /// revisions the user reviewed.
    MoonCurves {
        #[cfg_attr(feature = "wire", specta(type = crate::plan_criteria_ts::Effective))]
        criteria: EffectivePlanCriteria,
    },
}

impl ReminderCriteria {
    /// # Errors
    /// `InvalidInput` naming the invalid field.
    pub fn validate(&self) -> Result<(), LibraryError> {
        match self {
            Self::FixedMoon { criteria } => criteria.validate(),
            Self::MoonCurves { criteria } => criteria.values.validate(),
        }
    }

    /// The JSON a subscription row stores: a legacy value is the flat
    /// criteria byte for byte, a new one is tagged.
    ///
    /// # Errors
    /// A serialization failure.
    pub fn to_stored(&self) -> Result<String, serde_json::Error> {
        match self {
            Self::FixedMoon { criteria } => serde_json::to_string(criteria),
            Self::MoonCurves { .. } => serde_json::to_string(self),
        }
    }

    /// Read a stored value: an object with `kind: "moon_curves"` is the
    /// curves shape, any other object is the legacy flat criteria.
    ///
    /// # Errors
    /// A decoding failure for either shape.
    pub fn from_stored(text: &str) -> Result<Self, serde_json::Error> {
        let value: serde_json::Value = serde_json::from_str(text)?;
        if value.get("kind").and_then(serde_json::Value::as_str) == Some("moon_curves") {
            serde_json::from_value(value)
        } else {
            Ok(Self::FixedMoon { criteria: serde_json::from_value(value)? })
        }
    }
}

/// A Project's stored override and the criteria it plans under.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ProjectPlanCriteria {
    pub project_id: Uuid,
    /// What the Project stores; every field unset when it overrides nothing.
    pub r#override: PlanCriteriaOverride,
    /// The override's own revision: 0 until the first save, and kept when a
    /// save clears every field. Saving it stales no other Project edit, and
    /// no Project edit stales it.
    pub revision: Revision,
    pub effective: EffectivePlanCriteria,
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROJECT: Uuid = Uuid::from_u128(7);

    const fn library() -> LibraryPlanCriteria {
        LibraryPlanCriteria { criteria: PlanCriteriaValues::SEED, revision: 4 }
    }

    #[test]
    fn the_seed_is_valid() {
        PlanCriteriaValues::SEED.validate().unwrap();
    }

    #[test]
    fn no_override_reads_the_library_alone() {
        let merged =
            EffectivePlanCriteria::merge(&library(), PROJECT, &PlanCriteriaOverride::default(), 0);
        assert_eq!(merged.values, PlanCriteriaValues::SEED);
        assert_eq!(merged.sources, CriteriaSources::all(CriteriaSource::Library));
        assert_eq!(merged.library_revision, 4);
        assert_eq!((merged.project_id, merged.override_revision), (Some(PROJECT), Some(0)));
        let alone = EffectivePlanCriteria::library(&library());
        assert_eq!((alone.project_id, alone.override_revision), (None, None));
        // A cleared override keeps its revision but reads the library's values.
        let cleared =
            EffectivePlanCriteria::merge(&library(), PROJECT, &PlanCriteriaOverride::default(), 3);
        assert_eq!(cleared.values, PlanCriteriaValues::SEED);
        assert_eq!(cleared.override_revision, Some(3));
    }

    #[test]
    fn every_field_overridden_reads_the_projects() {
        let curve = MoonAvoidanceCurve { distance_deg: 45.0, width_days: 5.0 };
        let mut moon = MoonAvoidanceOverride::default();
        for band in BANDS {
            moon.set(band, Some(curve));
        }
        let project = PlanCriteriaOverride {
            min_altitude_deg: Some(45.0),
            darkness: Some(Darkness::Nautical),
            moon,
            min_duration_minutes: Some(90),
        };
        project.validate().unwrap();
        let merged = EffectivePlanCriteria::merge(&library(), PROJECT, &project, 2);
        assert!((merged.values.min_altitude_deg - 45.0).abs() < f64::EPSILON);
        assert_eq!(merged.values.darkness, Darkness::Nautical);
        assert_eq!(merged.values.min_duration_minutes, 90);
        for band in BANDS {
            assert_eq!(merged.values.moon.curve(band), curve);
        }
        assert_eq!(merged.sources, CriteriaSources::all(CriteriaSource::Project));
        assert_eq!(merged.override_revision, Some(2));
    }

    #[test]
    fn one_band_overridden_keeps_the_whole_library_curves_of_the_other_six() {
        let oiii = MoonAvoidanceCurve { distance_deg: 70.0, width_days: 3.0 };
        let mut project = PlanCriteriaOverride::default();
        project.moon.set(Band::Oiii, Some(oiii));
        let merged = EffectivePlanCriteria::merge(&library(), PROJECT, &project, 1);
        let seed = MoonAvoidance::default();
        for band in BANDS {
            if band == Band::Oiii {
                assert_eq!(merged.values.moon.curve(band), oiii);
                assert_eq!(merged.sources.moon.get(band), CriteriaSource::Project);
            } else {
                assert_eq!(merged.values.moon.curve(band), seed.curve(band));
                assert_eq!(merged.sources.moon.get(band), CriteriaSource::Library);
            }
        }
        assert_eq!(merged.sources.min_altitude_deg, CriteriaSource::Library);
    }

    #[test]
    fn request_values_mark_only_changed_fields() {
        let merged = EffectivePlanCriteria::library(&library());
        let mut request = PlanCriteriaValues::SEED;
        request.min_duration_minutes = 30;
        request.moon.set(Band::Ha, MoonAvoidanceCurve { distance_deg: 10.0, width_days: 2.0 });
        let read = merged.with_request(&request);
        assert_eq!(read.values, request);
        assert_eq!(read.sources.min_duration_minutes, CriteriaSource::Request);
        assert_eq!(read.sources.moon.get(Band::Ha), CriteriaSource::Request);
        assert_eq!(read.sources.moon.get(Band::L), CriteriaSource::Library);
        assert_eq!(read.sources.min_altitude_deg, CriteriaSource::Library);
    }

    #[test]
    fn invalid_fields_are_named() {
        let mut values = PlanCriteriaValues::SEED;
        values.moon.set(Band::Oiii, MoonAvoidanceCurve { distance_deg: 200.0, width_days: 10.0 });
        let field = values.validate().unwrap_err().field().map(ToString::to_string);
        assert_eq!(field.as_deref(), Some("moon.OIII.distanceDeg"));

        let mut project = PlanCriteriaOverride::default();
        project
            .moon
            .set(Band::Ha, Some(MoonAvoidanceCurve { distance_deg: 60.0, width_days: 0.1 }));
        let field = project.validate().unwrap_err().field().map(ToString::to_string);
        assert_eq!(field.as_deref(), Some("moon.Ha.widthDays"));

        let project = PlanCriteriaOverride { min_altitude_deg: Some(90.0), ..Default::default() };
        let field = project.validate().unwrap_err().field().map(ToString::to_string);
        assert_eq!(field.as_deref(), Some("minAltitudeDeg"));

        let project = PlanCriteriaOverride { min_duration_minutes: Some(0), ..Default::default() };
        let field = project.validate().unwrap_err().field().map(ToString::to_string);
        assert_eq!(field.as_deref(), Some("minDurationMinutes"));
    }

    #[test]
    fn an_override_round_trips_with_unset_fields_null_and_only_its_bands() {
        let mut project =
            PlanCriteriaOverride { darkness: Some(Darkness::Civil), ..Default::default() };
        project
            .moon
            .set(Band::Sii, Some(MoonAvoidanceCurve { distance_deg: 40.0, width_days: 4.0 }));
        let json = serde_json::to_value(project).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "minAltitudeDeg": null,
                "darkness": "civil",
                "moon": { "SII": { "distanceDeg": 40.0, "widthDays": 4.0 } },
                "minDurationMinutes": null,
            })
        );
        assert_eq!(serde_json::from_value::<PlanCriteriaOverride>(json).unwrap(), project);
    }
}

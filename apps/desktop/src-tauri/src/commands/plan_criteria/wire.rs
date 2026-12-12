// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The plan criteria wire shapes of contract v4.1
//! (`specs/063-clean-rebuild-contract/contracts/plan-criteria-ipc.md`, Types).
//!
//! The model types keep their compute shape; these mirror them field for
//! field so the generated TS is v4.1's and every save is decoded here, at the
//! IPC boundary, rather than by Tauri before the handler runs:
//!
//! - specta renders an `f64` as `number | null` (serde writes NaN as `null`).
//!   Every number here is validated finite, so it is [`FiniteNumber`]: TS
//!   `number`. Only an override field that inherits is `number | null`.
//! - A save argument is a [`Raw`] JSON value decoded with its field path, so a
//!   negative or fractional minute count, or an unknown band or field, is
//!   `InvalidInput` naming that field and nothing is stored.
//! - An override's `moon` map is required; each band in it is optional but
//!   never `null`, and a band left out inherits.
//! - Every object-shaped input (the record, its `moon` map, each band's
//!   curve) must be a JSON object. A derived struct would also decode an
//!   array, and an empty one would clear an override's bands.

use std::marker::PhantomData;

use platevault_core::{
    Band, CriteriaSources, Darkness, EffectivePlanCriteria, LibraryError, LibraryPlanCriteria,
    MoonAvoidance, MoonAvoidanceCurve, MoonAvoidanceOverride, PlanCriteriaOverride,
    PlanCriteriaValues, ProjectPlanCriteria, Revision,
};
use serde::de::DeserializeOwned;
use serde::de::Visitor;
use serde::{Deserialize, Deserializer, Serialize};
use specta::datatype::DataType;
use uuid::Uuid;

/// A finite JSON number: TS `number`. The decoders below read an `f64`.
pub struct FiniteNumber;

impl specta::Type for FiniteNumber {
    fn definition(types: &mut specta::Types) -> DataType {
        // Any 32-bit integer primitive renders as plain `number`.
        <u32 as specta::Type>::definition(types)
    }
}

/// A save argument as the JSON the webview sent, decoded as `D` and typed for
/// TS as `T`.
pub struct Raw<D, T>(serde_json::Value, PhantomData<(D, T)>);

impl<'de, D, T> Deserialize<'de> for Raw<D, T> {
    fn deserialize<De: Deserializer<'de>>(deserializer: De) -> Result<Self, De::Error> {
        serde_json::Value::deserialize(deserializer).map(|value| Self(value, PhantomData))
    }
}

impl<D, T: specta::Type> specta::Type for Raw<D, T> {
    fn definition(types: &mut specta::Types) -> DataType {
        T::definition(types)
    }
}

impl<D: DeserializeOwned, T> Raw<D, T> {
    /// The argument decoded as `D`. A failure is `InvalidInput` naming the
    /// field it is at, as the validators name fields (`minDurationMinutes`,
    /// `moon.OIII`); a missing key names its own path (`moon.OIII.widthDays`,
    /// `moon`); a failure of the whole value names `argument`.
    pub fn decode(self, argument: &str) -> Result<D, LibraryError> {
        let mut track = serde_path_to_error::Track::new();
        let decoded = object(serde_path_to_error::Deserializer::new(self.0, &mut track));
        decoded.map_err(|error| {
            let path = track.path().to_string();
            let detail = error.to_string();
            let parent = (path != ".").then_some(path);
            let field = match (missing_key(&detail), parent) {
                (Some(key), Some(parent)) => format!("{parent}.{key}"),
                (Some(key), None) => key.to_owned(),
                (None, Some(parent)) => parent,
                (None, None) => argument.to_owned(),
            };
            LibraryError::invalid_field(&field, detail)
        })
    }

    /// Whether the argument is an object carrying `key` at its top level.
    pub fn has_key(&self, key: &str) -> bool {
        self.0.get(key).is_some()
    }
}

/// The key serde names in a "missing field `key`" error. serde reports the
/// path of the map the key is missing from, not of the key itself.
fn missing_key(detail: &str) -> Option<&str> {
    detail.strip_prefix("missing field `")?.split('`').next()
}

/// `T` decoded only from a JSON object. A derived struct also accepts an
/// array, positionally; this refuses it, and every other non-object, as
/// `invalid type`.
fn object<'de, D: Deserializer<'de>, T: Deserialize<'de>>(deserializer: D) -> Result<T, D::Error> {
    T::deserialize(ObjectOnly(deserializer))
}

/// A deserializer that reads every request as a map.
struct ObjectOnly<D>(D);

impl<'de, D: Deserializer<'de>> Deserializer<'de> for ObjectOnly<D> {
    type Error = D::Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, D::Error> {
        self.0.deserialize_map(visitor)
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf option unit unit_struct newtype_struct seq tuple
        tuple_struct map struct enum identifier ignored_any
    }
}

/// A reply written as `D` and typed for TS as `T`.
pub struct Wired<D, T>(D, PhantomData<T>);

impl<D, T> Wired<D, T> {
    pub fn new(data: impl Into<D>) -> Self {
        Self(data.into(), PhantomData)
    }
}

impl<D: Serialize, T> Serialize for Wired<D, T> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

impl<D, T: specta::Type> specta::Type for Wired<D, T> {
    fn definition(types: &mut specta::Types) -> DataType {
        T::definition(types)
    }
}

/// Every band, in `Band` order, with its wire key.
const BANDS: [Band; 7] = [Band::L, Band::R, Band::G, Band::B, Band::Ha, Band::Sii, Band::Oiii];

/// One band's Moon-avoidance curve.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename = "PlanMoonCurve", rename_all = "camelCase", deny_unknown_fields)]
pub struct Curve {
    /// The separation required at full Moon, in [0, 180] degrees.
    distance_deg: f64,
    /// The half width in days from full Moon, in [0.5, 30].
    width_days: f64,
}

impl From<MoonAvoidanceCurve> for Curve {
    fn from(curve: MoonAvoidanceCurve) -> Self {
        Self { distance_deg: curve.distance_deg, width_days: curve.width_days }
    }
}

impl From<Curve> for MoonAvoidanceCurve {
    fn from(curve: Curve) -> Self {
        Self { distance_deg: curve.distance_deg, width_days: curve.width_days }
    }
}

/// Every band's curve.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename = "PlanMoonAvoidance", deny_unknown_fields)]
#[allow(non_snake_case)]
pub struct Moon {
    #[serde(deserialize_with = "object")]
    L: Curve,
    #[serde(deserialize_with = "object")]
    R: Curve,
    #[serde(deserialize_with = "object")]
    G: Curve,
    #[serde(deserialize_with = "object")]
    B: Curve,
    #[serde(deserialize_with = "object")]
    Ha: Curve,
    #[serde(deserialize_with = "object")]
    SII: Curve,
    #[serde(deserialize_with = "object")]
    OIII: Curve,
}

impl Moon {
    const fn curves(&self) -> [Curve; 7] {
        [self.L, self.R, self.G, self.B, self.Ha, self.SII, self.OIII]
    }
}

impl From<MoonAvoidance> for Moon {
    fn from(moon: MoonAvoidance) -> Self {
        let curve = |band| Curve::from(moon.curve(band));
        Self {
            L: curve(Band::L),
            R: curve(Band::R),
            G: curve(Band::G),
            B: curve(Band::B),
            Ha: curve(Band::Ha),
            SII: curve(Band::Sii),
            OIII: curve(Band::Oiii),
        }
    }
}

impl From<Moon> for MoonAvoidance {
    fn from(moon: Moon) -> Self {
        let mut avoidance = Self::SPEC_047;
        for (band, curve) in BANDS.into_iter().zip(moon.curves()) {
            avoidance.set(band, curve.into());
        }
        avoidance
    }
}

/// A band present in an override map: its curve object, never `null`.
fn present<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Curve>, D::Error> {
    object(deserializer).map(Some)
}

/// The bands a Project overrides; a band left out inherits the library's.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename = "PlanMoonOverride", deny_unknown_fields)]
#[allow(non_snake_case)]
pub struct MoonOverride {
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    L: Option<Curve>,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    R: Option<Curve>,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    G: Option<Curve>,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    B: Option<Curve>,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    Ha: Option<Curve>,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    SII: Option<Curve>,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    OIII: Option<Curve>,
}

impl MoonOverride {
    const fn curves(&self) -> [Option<Curve>; 7] {
        [self.L, self.R, self.G, self.B, self.Ha, self.SII, self.OIII]
    }
}

impl From<MoonAvoidanceOverride> for MoonOverride {
    fn from(moon: MoonAvoidanceOverride) -> Self {
        let curve = |band| moon.curve(band).map(Curve::from);
        Self {
            L: curve(Band::L),
            R: curve(Band::R),
            G: curve(Band::G),
            B: curve(Band::B),
            Ha: curve(Band::Ha),
            SII: curve(Band::Sii),
            OIII: curve(Band::Oiii),
        }
    }
}

impl From<MoonOverride> for MoonAvoidanceOverride {
    fn from(moon: MoonOverride) -> Self {
        let mut stored = Self::default();
        for (band, curve) in BANDS.into_iter().zip(moon.curves()) {
            stored.set(band, curve.map(Into::into));
        }
        stored
    }
}

/// A full criteria set: the library's, or the effective one after a merge.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename = "PlanCriteriaValues", rename_all = "camelCase", deny_unknown_fields)]
pub struct Values {
    /// Geometric altitude above a flat horizon, without refraction, in [0, 90).
    min_altitude_deg: f64,
    darkness: Darkness,
    /// The input Moon rule of every band.
    #[serde(deserialize_with = "object")]
    moon: Moon,
    /// Shortest window kept after inward rounding, 1 to 1440.
    min_duration_minutes: u32,
}

impl From<PlanCriteriaValues> for Values {
    fn from(values: PlanCriteriaValues) -> Self {
        Self {
            min_altitude_deg: values.min_altitude_deg,
            darkness: values.darkness,
            moon: values.moon.into(),
            min_duration_minutes: values.min_duration_minutes,
        }
    }
}

impl From<Values> for PlanCriteriaValues {
    fn from(values: Values) -> Self {
        Self {
            min_altitude_deg: values.min_altitude_deg,
            darkness: values.darkness,
            moon: values.moon.into(),
            min_duration_minutes: values.min_duration_minutes,
        }
    }
}

/// A Project's overrides: `null`, or a band left out of `moon`, inherits.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename = "PlanCriteriaOverride", rename_all = "camelCase", deny_unknown_fields)]
pub struct Override {
    min_altitude_deg: Option<f64>,
    darkness: Option<Darkness>,
    /// Only the bands the Project overrides; `{}` overrides none.
    #[serde(deserialize_with = "object")]
    moon: MoonOverride,
    min_duration_minutes: Option<u32>,
}

impl From<PlanCriteriaOverride> for Override {
    fn from(stored: PlanCriteriaOverride) -> Self {
        Self {
            min_altitude_deg: stored.min_altitude_deg,
            darkness: stored.darkness,
            moon: stored.moon.into(),
            min_duration_minutes: stored.min_duration_minutes,
        }
    }
}

impl From<Override> for PlanCriteriaOverride {
    fn from(sent: Override) -> Self {
        Self {
            min_altitude_deg: sent.min_altitude_deg,
            darkness: sent.darkness,
            moon: sent.moon.into(),
            min_duration_minutes: sent.min_duration_minutes,
        }
    }
}

/// The library's stored criteria at their revision.
#[derive(Serialize)]
#[serde(rename = "LibraryPlanCriteria", rename_all = "camelCase")]
pub struct LibraryCriteria {
    criteria: Values,
    revision: Revision,
}

impl From<LibraryPlanCriteria> for LibraryCriteria {
    fn from(library: LibraryPlanCriteria) -> Self {
        Self { criteria: library.criteria.into(), revision: library.revision }
    }
}

/// The criteria a read used, with the source of each field.
#[derive(Serialize)]
#[serde(rename = "EffectivePlanCriteria", rename_all = "camelCase")]
pub struct Effective {
    values: Values,
    sources: CriteriaSources,
    /// The library row's revision the values were merged from.
    library_revision: Revision,
    /// The Project the values were merged for; `null` for a library-only read.
    project_id: Option<Uuid>,
    /// That Project's override revision; `null` when `projectId` is.
    override_revision: Option<Revision>,
}

impl From<EffectivePlanCriteria> for Effective {
    fn from(effective: EffectivePlanCriteria) -> Self {
        Self {
            values: effective.values.into(),
            sources: effective.sources,
            library_revision: effective.library_revision,
            project_id: effective.project_id,
            override_revision: effective.override_revision,
        }
    }
}

/// A Project's stored override and the criteria it plans under.
#[derive(Serialize)]
#[serde(rename = "ProjectPlanCriteria", rename_all = "camelCase")]
pub struct ProjectCriteria {
    project_id: Uuid,
    r#override: Override,
    /// The override's own revision: 0 until the first save.
    revision: Revision,
    effective: Effective,
}

impl From<ProjectPlanCriteria> for ProjectCriteria {
    fn from(project: ProjectPlanCriteria) -> Self {
        Self {
            project_id: project.project_id,
            r#override: project.r#override.into(),
            revision: project.revision,
            effective: project.effective.into(),
        }
    }
}

/// The TS declarations of v4.1, one per wire shape above. Only their types are
/// used: the shapes above decode and write the JSON. They are kept apart
/// because a type with decode-only serde rules (unknown fields refused, a
/// band present but never `null`) would be exported twice under one name.
#[allow(dead_code, non_snake_case)]
pub mod ts {
    use platevault_core::{CriteriaSources, Darkness, Revision};
    use serde::Serialize;
    use uuid::Uuid;

    use super::FiniteNumber;

    /// One band's Moon-avoidance curve (spec 047 FR-009/010).
    #[derive(Serialize, specta::Type)]
    #[serde(rename = "PlanMoonCurve", rename_all = "camelCase")]
    pub struct Curve {
        /// The separation required at full Moon, in [0, 180] degrees.
        #[specta(type = FiniteNumber)]
        distance_deg: f64,
        /// The half width in days from full Moon, in [0.5, 30].
        #[specta(type = FiniteNumber)]
        width_days: f64,
    }

    /// Every band's Moon-avoidance curve.
    #[derive(Serialize, specta::Type)]
    #[serde(rename = "PlanMoonAvoidance")]
    pub struct Moon {
        L: Curve,
        R: Curve,
        G: Curve,
        B: Curve,
        Ha: Curve,
        SII: Curve,
        OIII: Curve,
    }

    /// The bands a Project overrides: each optional, never `null`; a band
    /// left out inherits the library's curve.
    #[derive(Serialize, specta::Type)]
    #[serde(rename = "PlanMoonOverride")]
    pub struct MoonOverride {
        #[specta(optional)]
        L: Curve,
        #[specta(optional)]
        R: Curve,
        #[specta(optional)]
        G: Curve,
        #[specta(optional)]
        B: Curve,
        #[specta(optional)]
        Ha: Curve,
        #[specta(optional)]
        SII: Curve,
        #[specta(optional)]
        OIII: Curve,
    }

    /// A full criteria set: the library's, or the effective one after a merge.
    #[derive(Serialize, specta::Type)]
    #[serde(rename = "PlanCriteriaValues", rename_all = "camelCase")]
    pub struct Values {
        /// Geometric altitude above a flat horizon, without refraction, in [0, 90).
        #[specta(type = FiniteNumber)]
        min_altitude_deg: f64,
        darkness: Darkness,
        /// The input Moon rule of every band.
        moon: Moon,
        /// Shortest window kept after inward rounding, 1 to 1440.
        min_duration_minutes: u32,
    }

    /// A Project's overrides: `null`, or a band left out of `moon`, inherits.
    #[derive(Serialize, specta::Type)]
    #[serde(rename = "PlanCriteriaOverride", rename_all = "camelCase")]
    pub struct Override {
        #[specta(type = Option<FiniteNumber>)]
        min_altitude_deg: Option<f64>,
        darkness: Option<Darkness>,
        /// Only the bands the Project overrides; `{}` overrides none.
        moon: MoonOverride,
        min_duration_minutes: Option<u32>,
    }

    /// The library's stored criteria at their revision.
    #[derive(Serialize, specta::Type)]
    #[serde(rename = "LibraryPlanCriteria", rename_all = "camelCase")]
    pub struct LibraryCriteria {
        criteria: Values,
        revision: Revision,
    }

    /// The criteria a read used, with the source of each field.
    #[derive(Serialize, specta::Type)]
    #[serde(rename = "EffectivePlanCriteria", rename_all = "camelCase")]
    pub struct Effective {
        values: Values,
        sources: CriteriaSources,
        /// The library row's revision the values were merged from.
        library_revision: Revision,
        /// The Project the values were merged for; `null` for a library-only read.
        project_id: Option<Uuid>,
        /// That Project's override revision; `null` when `projectId` is.
        override_revision: Option<Revision>,
    }

    /// A Project's stored override and the criteria it plans under.
    #[derive(Serialize, specta::Type)]
    #[serde(rename = "ProjectPlanCriteria", rename_all = "camelCase")]
    pub struct ProjectCriteria {
        project_id: Uuid,
        r#override: Override,
        /// The override's own revision: 0 until the first save.
        revision: Revision,
        effective: Effective,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw<D>(value: serde_json::Value) -> Raw<D, ()> {
        Raw(value, PhantomData)
    }

    fn field(error: &LibraryError) -> String {
        match error {
            LibraryError::InvalidField { field, .. } => field.to_string(),
            other => panic!("not a field refusal: {other:?}"),
        }
    }

    #[test]
    fn the_wire_round_trips_the_model() {
        let values = PlanCriteriaValues::SEED;
        let json = serde_json::to_value(Values::from(values)).unwrap();
        assert_eq!(json, serde_json::to_value(values).unwrap());
        let back: PlanCriteriaValues = raw::<Values>(json).decode("criteria").unwrap().into();
        assert_eq!(back, values);

        let mut stored =
            PlanCriteriaOverride { min_altitude_deg: Some(45.0), ..Default::default() };
        stored
            .moon
            .set(Band::Oiii, Some(MoonAvoidanceCurve { distance_deg: 70.0, width_days: 3.0 }));
        let json = serde_json::to_value(Override::from(stored)).unwrap();
        assert_eq!(json, serde_json::to_value(stored).unwrap());
        let back: PlanCriteriaOverride = raw::<Override>(json).decode("override").unwrap().into();
        assert_eq!(back, stored);
    }

    #[test]
    fn a_decode_failure_names_its_field() {
        let mut values = serde_json::to_value(PlanCriteriaValues::SEED).unwrap();
        values["minDurationMinutes"] = serde_json::json!(-1);
        let error = raw::<Values>(values.clone()).decode("criteria").unwrap_err();
        assert_eq!(field(&error), "minDurationMinutes");
        values["minDurationMinutes"] = serde_json::json!(1.5);
        let error = raw::<Values>(values).decode("criteria").unwrap_err();
        assert_eq!(field(&error), "minDurationMinutes");

        let sent = serde_json::json!({
            "minAltitudeDeg": null, "darkness": null, "minDurationMinutes": null,
            "moon": { "Oiii": { "distanceDeg": 32.0, "widthDays": 5.0 } },
        });
        let error = raw::<Override>(sent).decode("override").unwrap_err();
        assert_eq!(field(&error), "moon.Oiii");
        let sent = serde_json::json!({
            "minAltitudeDeg": null, "darkness": null, "minDurationMinutes": null,
            "moon": { "OIII": null },
        });
        assert_eq!(field(&raw::<Override>(sent).decode("override").unwrap_err()), "moon.OIII");
        let sent = serde_json::json!({ "minAltitudeDeg": null, "darkness": null, "minDurationMinutes": null });
        assert_eq!(field(&raw::<Override>(sent).decode("override").unwrap_err()), "moon");
        let sent = serde_json::json!({
            "minAltitudeDeg": null, "darkness": null, "minDurationMinutes": null,
            "moon": { "OIII": { "distanceDeg": 32.0 } },
        });
        let error = raw::<Override>(sent).decode("override").unwrap_err();
        assert_eq!(field(&error), "moon.OIII.widthDays");
        let mut values = serde_json::to_value(PlanCriteriaValues::SEED).unwrap();
        values["moon"]["OIII"].as_object_mut().unwrap().remove("widthDays");
        let error = raw::<Values>(values).decode("criteria").unwrap_err();
        assert_eq!(field(&error), "moon.OIII.widthDays");
        assert_eq!(
            field(&raw::<Override>(serde_json::json!(3)).decode("override").unwrap_err()),
            "override"
        );
    }

    #[test]
    fn an_array_is_refused_wherever_an_object_belongs() {
        let nulls = serde_json::json!({ "minAltitudeDeg": null, "darkness": null, "minDurationMinutes": null });
        let with_moon = |moon: serde_json::Value| {
            let mut sent = nulls.clone();
            sent["moon"] = moon;
            sent
        };
        let refused = |sent| field(&raw::<Override>(sent).decode("override").unwrap_err());
        assert_eq!(refused(with_moon(serde_json::json!([]))), "moon");
        assert_eq!(refused(with_moon(serde_json::json!({ "OIII": [32.0, 5.0] }))), "moon.OIII");
        assert_eq!(refused(serde_json::json!([null, null, {}, null])), "override");
        assert!(raw::<Override>(with_moon(serde_json::json!({}))).decode("override").is_ok());

        let seed = serde_json::to_value(PlanCriteriaValues::SEED).unwrap();
        let refused = |sent| field(&raw::<Values>(sent).decode("criteria").unwrap_err());
        let mut values = seed.clone();
        values["moon"] =
            serde_json::json!(seed["moon"].as_object().unwrap().values().collect::<Vec<_>>());
        assert_eq!(refused(values), "moon");
        let mut values = seed.clone();
        values["moon"]["OIII"] = serde_json::json!([32.0, 5.0]);
        assert_eq!(refused(values), "moon.OIII");
        let array: Vec<_> = seed.as_object().unwrap().values().cloned().collect();
        assert_eq!(refused(serde_json::Value::Array(array)), "criteria");
    }
}

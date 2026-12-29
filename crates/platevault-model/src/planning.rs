// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Observing plans (spec 072): saved sites and the default site, the Planned
//! mark, reminder subscriptions and delivery records, computed observing windows,
//! the night sky (Moon and darkness) and calendar snapshots.
//!
//! Suitability is astronomical only: no type here carries weather, equipment,
//! availability or processing readiness, and none asks for a provider account.
//! Windows, upcoming reminders and calendar snapshots are computed on read and
//! never stored. No delivery state claims that a user saw a notification.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use time::{Date, OffsetDateTime, PrimitiveDateTime, UtcOffset};
use uuid::Uuid;

use crate::registry::sky_darkness;
use crate::{
    EffectivePlanCriteria, LibraryError, NativePath, PlanCriteriaValues, ReminderCriteria, Revision,
};

/// Most nights one window request covers.
pub const MAX_NIGHTS: u32 = 366;
/// Longest minimum window duration, in minutes.
pub const MAX_MINUTES: u32 = 1440;
/// Shortest reminder lead time, in whole minutes: PLAN-FR-06 makes every
/// lead time longer than 30 minutes.
pub const MIN_LEAD_MINUTES: u32 = 31;
/// Longest reminder lead time, in minutes: 7 days (PLAN-FR-06).
pub const MAX_LEAD_MINUTES: u32 = 7 * 24 * 60;

/// Check a reminder lead time, a reminder's or the default one: longer than
/// 30 minutes and at most 7 days (PLAN-FR-06).
///
/// # Errors
/// `InvalidInput` naming `leadMinutes`.
pub fn validate_lead_minutes(lead_minutes: u32) -> Result<(), LibraryError> {
    if (MIN_LEAD_MINUTES..=MAX_LEAD_MINUTES).contains(&lead_minutes) {
        return Ok(());
    }
    Err(LibraryError::invalid_field(
        "leadMinutes",
        format!(
            "leadMinutes {lead_minutes} is not a whole number of minutes from \
             {MIN_LEAD_MINUTES} to {MAX_LEAD_MINUTES}"
        ),
    ))
}

time::serde::format_description!(iso_date, Date, "[year]-[month]-[day]");

// ---------------------------------------------------------------------------
// Sites
// ---------------------------------------------------------------------------

/// A saved observing site as the user enters it. The time zone is an IANA name
/// the user chooses; it is never derived from the coordinates.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct SiteInput {
    pub name: String,
    // Required: rendered `number`, not specta's `number | null` for `f64`.
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub latitude_deg: f64,
    /// East-positive.
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub longitude_deg: f64,
    #[serde(default)]
    pub elevation_m: Option<f64>,
    pub time_zone: String,
    /// Degrees above the horizon a Target must clear to count as visible or
    /// rising (contract `plan-criteria-ipc.md` v3). Absent keeps the stored
    /// floor on an edit and saves 0 for a new site.
    #[serde(default)]
    pub obstruction_floor_deg: Option<f64>,
    /// Bortle class, an integer 1 to 9 (contract v5). Left out keeps the
    /// stored class on an edit and saves none on a create; `null` clears it.
    /// A number, not an integer type, so 5.5 is `InvalidInput` and not a
    /// transport error.
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "wire", specta(type = Option<f64>))]
    pub bortle_class: Option<Option<f64>>,
    /// Measured SQM overriding the class, within `SQM_OVERRIDE_RANGE`. Left
    /// out, `null` and a value act as for `bortle_class`.
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "wire", specta(type = Option<f64>))]
    pub sqm_override: Option<Option<f64>>,
}

/// A field that is in the request, `null` included: `Some(None)` for `null`.
/// A field left out takes `#[serde(default)]`, `None`.
#[allow(clippy::option_option)] // the three-way field of a save request
fn present<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// Where a site's effective SQM comes from (contract v5).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum SqmSource {
    /// The site's own measured SQM.
    Override,
    /// The representative SQM of the site's Bortle class.
    Bortle,
    /// The representative SQM of the library's assumed class.
    Assumed,
}

/// The SQM a site reads under (contract v5): its override, else its class's
/// representative value, else the assumed class's. Rust is the only place this
/// is derived; the UI never recomputes it.
#[must_use]
pub fn effective_sqm(
    bortle_class: Option<u8>,
    sqm_override: Option<f64>,
    assumed_class: u8,
) -> (f64, SqmSource) {
    if let Some(sqm) = sqm_override {
        (sqm, SqmSource::Override)
    } else if let Some(class) = bortle_class {
        (sky_darkness::representative_sqm(class), SqmSource::Bortle)
    } else {
        (sky_darkness::representative_sqm(assumed_class), SqmSource::Assumed)
    }
}

impl SiteInput {
    /// Validate the fields the model can check. The zone name is checked
    /// against the bundled time-zone database by the windows module.
    ///
    /// # Errors
    /// `InvalidInput` naming the field for a blank name, a latitude outside
    /// [-90, 90], a longitude outside [-180, 180], a non-finite value or an
    /// empty zone name.
    pub fn validate(&self) -> Result<(), LibraryError> {
        if self.name.trim().is_empty() {
            return Err(LibraryError::invalid_field("name", "name: a site needs a non-empty name"));
        }
        if !self.latitude_deg.is_finite() || !(-90.0..=90.0).contains(&self.latitude_deg) {
            return Err(LibraryError::invalid_field(
                "latitudeDeg",
                format!("latitudeDeg {} is not a finite angle in [-90, 90]", self.latitude_deg),
            ));
        }
        if !self.longitude_deg.is_finite() || !(-180.0..=180.0).contains(&self.longitude_deg) {
            return Err(LibraryError::invalid_field(
                "longitudeDeg",
                format!(
                    "longitudeDeg {} is not a finite east-positive angle in [-180, 180]",
                    self.longitude_deg
                ),
            ));
        }
        if let Some(elevation) = self.elevation_m.filter(|value| !value.is_finite()) {
            return Err(LibraryError::invalid_field(
                "elevationM",
                format!("elevationM {elevation} is not a finite height"),
            ));
        }
        if self.time_zone.trim().is_empty() {
            return Err(LibraryError::invalid_field(
                "timeZone",
                "timeZone: a site needs an IANA time-zone name",
            ));
        }
        if let Some(floor) = self
            .obstruction_floor_deg
            .filter(|floor| !floor.is_finite() || !(0.0..90.0).contains(floor))
        {
            return Err(LibraryError::invalid_field(
                "obstructionFloorDeg",
                format!("obstructionFloorDeg {floor} is not a finite altitude in [0, 90)"),
            ));
        }
        // bortleClass is checked first, so both invalid names it (contract v5).
        if let Some(class) = self.bortle_class.flatten() {
            if bortle_class_value(class).is_none() {
                return Err(LibraryError::invalid_field(
                    "bortleClass",
                    format!("bortleClass {class} is not a whole number from 1 to 9"),
                ));
            }
        }
        if let Some(sqm) = self.sqm_override.flatten() {
            let range = sky_darkness::SQM_OVERRIDE_RANGE;
            if !(range.min..=range.max).contains(&sqm) {
                return Err(LibraryError::invalid_field(
                    "sqmOverride",
                    format!(
                        "sqmOverride {sqm} is not a finite SQM from {} to {}",
                        range.min, range.max
                    ),
                ));
            }
        }
        Ok(())
    }
}

/// A saved site with its own decision revision, starting at 1.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ObservingSite {
    pub id: Uuid,
    pub name: String,
    pub latitude_deg: f64,
    pub longitude_deg: f64,
    pub elevation_m: Option<f64>,
    pub time_zone: String,
    /// The site's obstruction floor in degrees, as stored; 0 for a site
    /// saved before the floor existed.
    pub obstruction_floor_deg: f64,
    /// Bortle class 1 to 9 as stored, or none (contract v5).
    pub bortle_class: Option<u8>,
    /// The measured SQM as stored, or none.
    pub sqm_override: Option<f64>,
    /// The SQM the site reads under, derived on read by [`effective_sqm`].
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub effective_sqm: f64,
    pub sqm_source: SqmSource,
    pub revision: Revision,
    pub created_at: String,
    pub updated_at: String,
}

/// A whole Bortle class 1 to 9 from a request number; `None` for anything else.
#[must_use]
pub fn bortle_class_value(class: f64) -> Option<u8> {
    let whole = class.is_finite() && class.fract() == 0.0 && (1.0..=9.0).contains(&class);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // checked whole, 1 to 9
    whole.then_some(class as u8)
}

impl ObservingSite {
    /// The site as a computation basis names it.
    #[must_use]
    pub fn basis(&self) -> SiteBasis {
        SiteBasis {
            id: self.id,
            name: self.name.clone(),
            revision: self.revision,
            latitude_deg: self.latitude_deg,
            longitude_deg: self.longitude_deg,
            elevation_m: self.elevation_m,
            obstruction_floor_deg: self.obstruction_floor_deg,
            bortle_class: self.bortle_class,
            sqm_override: self.sqm_override,
            effective_sqm: self.effective_sqm,
            sqm_source: self.sqm_source,
        }
    }
}

/// The site a window set, review or calendar snapshot was computed for.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct SiteBasis {
    pub id: Uuid,
    pub name: String,
    pub revision: Revision,
    pub latitude_deg: f64,
    pub longitude_deg: f64,
    pub elevation_m: Option<f64>,
    /// The obstruction floor the basis was computed under.
    pub obstruction_floor_deg: f64,
    /// The sky darkness the basis was computed under, so a changed assumed
    /// class changes the basis (contract v5).
    pub bortle_class: Option<u8>,
    pub sqm_override: Option<f64>,
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub effective_sqm: f64,
    pub sqm_source: SqmSource,
}

/// The one stored planning setting: the default site, or explicitly none. A
/// catalog that never saved it reads no default at revision 0.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct PlanningSettings {
    pub default_site_id: Option<Uuid>,
    pub revision: Revision,
}

/// The lead time a new reminder starts from until the user changes it
/// (PLAN-FR-06): 12 hours, in minutes.
pub const DEFAULT_REMINDER_LEAD_MINUTES: u32 = 12 * 60;

/// The stored default reminder lead time (PLAN-FR-06), set in Settings, at
/// its own revision, within [`validate_lead_minutes`]'s range so a new
/// reminder can start from it. A catalog that never saved it reads
/// [`DEFAULT_REMINDER_LEAD_MINUTES`] at revision 0. Its revision is its own,
/// so saving it stales no reminder review and no other planning setting.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ReminderLeadTime {
    pub lead_minutes: u32,
    pub revision: Revision,
}

/// Every saved site with the default site and the settings revision.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct PlanningSites {
    pub sites: Vec<ObservingSite>,
    pub default_site_id: Option<Uuid>,
    pub settings_revision: Revision,
}

/// A committed site save and the Targets whose subscriptions it moved to
/// `needs_reconfirmation` in the same transaction.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct SiteSaved {
    pub site: ObservingSite,
    pub needs_reconfirmation: Vec<Uuid>,
}

/// A committed default-site change and the Targets whose subscriptions it moved
/// to `needs_reconfirmation` in the same transaction.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct DefaultSiteSaved {
    pub settings: PlanningSettings,
    pub needs_reconfirmation: Vec<Uuid>,
}

/// A committed site removal: the planning settings after it (the default moves
/// to the first remaining site by name when the default was removed) and the
/// Targets whose subscriptions it moved to `needs_reconfirmation`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct SiteRemoved {
    pub site_id: Uuid,
    pub settings: PlanningSettings,
    pub needs_reconfirmation: Vec<Uuid>,
}

/// The plan (D-W151, PLAN-TGT-FR-18): the Targets Add to plan put on it, in
/// schedule order, under the plan's own revision. A Target is planned or not,
/// whatever the night. An unwritten plan reads empty at revision 0, and a
/// plan keeps its revision after its last Target leaves. Writing it never
/// changes a Target record.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct PlanRecord {
    pub targets: Vec<Uuid>,
    pub revision: Revision,
    pub updated_at: Option<String>,
}

// ---------------------------------------------------------------------------
// Criteria and window queries
// ---------------------------------------------------------------------------

/// How dark the sky must be: the Sun below -6, -12 or -18 degrees.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum Darkness {
    Civil,
    Nautical,
    Astronomical,
}

impl Darkness {
    /// Every level, brightest sky first.
    pub const ALL: [Self; 3] = [Self::Civil, Self::Nautical, Self::Astronomical];

    /// The row of [`Self::ALL`] that holds this level; no wildcard arm, so a
    /// new variant fails to compile until it is placed.
    const fn index(self) -> usize {
        match self {
            Self::Civil => 0,
            Self::Nautical => 1,
            Self::Astronomical => 2,
        }
    }

    /// How far below the horizon the Sun must be, in positive degrees (6, 12
    /// or 18): the number the labels and the TypeScript side show.
    #[must_use]
    pub const fn sun_angle_deg(self) -> f64 {
        -self.sun_altitude_deg()
    }

    /// The Sun's geometric altitude limit in degrees.
    #[must_use]
    pub const fn sun_altitude_deg(self) -> f64 {
        match self {
            Self::Civil => -6.0,
            Self::Nautical => -12.0,
            Self::Astronomical => -18.0,
        }
    }
}

const _: () = {
    let mut i = 0;
    while i < Darkness::ALL.len() {
        assert!(Darkness::ALL[i].index() == i);
        i += 1;
    }
};

/// The Moon limit: none, the Moon's center below the geometric horizon, or a
/// least separation whenever the Moon is up.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum MoonCriterion {
    None,
    BelowHorizon,
    MinSeparation { min_separation_deg: f64 },
}

/// How well a night suits a band under its Moon-avoidance curve
/// (PLAN-FR-02, PLAN-FR-11, PLAN-TGT-FR-06), by R10-MOON-MODEL.md §3: good
/// when the curve leaves a window whose longest keeps at least 75% of the
/// longest Moon-free window, marginal when it leaves a shorter one, poor
/// when it leaves none.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum BandGrade {
    Good,
    Marginal,
    Poor,
}

/// Explicit astronomical criteria; every field is required and none defaults.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct PlanCriteria {
    /// Geometric target altitude above a flat horizon, without refraction.
    pub min_altitude_deg: f64,
    pub darkness: Darkness,
    pub moon: MoonCriterion,
    /// Shortest window kept after inward rounding to whole minutes.
    pub min_duration_minutes: u32,
}

impl PlanCriteria {
    /// # Errors
    /// `InvalidInput` naming the field for an altitude outside [0, 90), a
    /// minimum duration outside 1 to 1440 minutes or a Moon separation outside
    /// (0, 180) degrees.
    pub fn validate(&self) -> Result<(), LibraryError> {
        if !self.min_altitude_deg.is_finite() || !(0.0..90.0).contains(&self.min_altitude_deg) {
            return Err(LibraryError::invalid_field(
                "minAltitudeDeg",
                format!(
                    "minAltitudeDeg {} is not a finite altitude in [0, 90)",
                    self.min_altitude_deg
                ),
            ));
        }
        if !(1..=MAX_MINUTES).contains(&self.min_duration_minutes) {
            return Err(LibraryError::invalid_field(
                "minDurationMinutes",
                format!(
                    "minDurationMinutes {} is not a whole number of minutes from 1 to {MAX_MINUTES}",
                    self.min_duration_minutes
                ),
            ));
        }
        if let MoonCriterion::MinSeparation { min_separation_deg } = self.moon {
            if !min_separation_deg.is_finite()
                || min_separation_deg <= 0.0
                || min_separation_deg >= 180.0
            {
                return Err(LibraryError::invalid_field(
                    "minSeparationDeg",
                    format!(
                        "moon.minSeparationDeg {min_separation_deg} is not a finite angle in (0, 180)"
                    ),
                )
                .within_field("moon"));
            }
        }
        Ok(())
    }
}

/// One window request: a saved Target, a planning site, the first night by its
/// site-local evening date, the number of nights and explicit criteria. The
/// planning site is a request parameter, never a stored record.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct WindowQuery {
    pub target_id: Uuid,
    pub site_id: Uuid,
    #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
    #[serde(with = "iso_date")]
    pub first_night: Date,
    pub nights: u32,
    /// Caller criteria for this read, never stored: absent, the effective
    /// criteria of `project_id` when set, else the library's.
    #[serde(default)]
    #[cfg_attr(feature = "wire", specta(type = Option<crate::plan_criteria_ts::Values>))]
    pub criteria: Option<PlanCriteriaValues>,
    /// The Project whose effective criteria a read without `criteria` uses.
    #[serde(default)]
    pub project_id: Option<Uuid>,
    /// The Plan area's rig selection (PLAN-FR-02): when present, each night's
    /// Moon limit is the saved Moon-avoidance curve, of the bands this
    /// selection's Filters strip shows. Absent, it plans all seven bands.
    #[serde(default)]
    pub moon_curves: Option<crate::RigSelection>,
}

impl WindowQuery {
    /// # Errors
    /// `InvalidInput` naming `nights` outside 1 to 366, or the invalid criteria.
    pub fn validate(&self) -> Result<(), LibraryError> {
        if !(1..=MAX_NIGHTS).contains(&self.nights) {
            return Err(LibraryError::invalid_field(
                "nights",
                format!("nights {} is not a count from 1 to {MAX_NIGHTS}", self.nights),
            ));
        }
        self.criteria
            .as_ref()
            .map_or(Ok(()), PlanCriteriaValues::validate)
            .map_err(|error| error.within_field("criteria"))
    }
}

// ---------------------------------------------------------------------------
// Windows
// ---------------------------------------------------------------------------

/// The identity of one window: Target, site and UTC start at a whole minute.
/// Repeat suppression and calendar UIDs both use it. Its text form is
/// `<target>/<site>/<YYYY-MM-DDTHH:MMZ>`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct WindowKey {
    target_id: Uuid,
    site_id: Uuid,
    start_utc: OffsetDateTime,
}

#[cfg(feature = "wire")]
wire_as!(WindowKey => String);

impl WindowKey {
    /// # Errors
    /// `InvalidInput` naming `windowKey` when the start is not a whole minute.
    pub fn new(
        target_id: Uuid,
        site_id: Uuid,
        start: OffsetDateTime,
    ) -> Result<Self, LibraryError> {
        let start_utc = start.to_offset(UtcOffset::UTC);
        if start_utc.second() != 0 || start_utc.nanosecond() != 0 {
            return Err(LibraryError::InvalidInput(format!(
                "windowKey start {start_utc} is not a whole UTC minute"
            )));
        }
        Ok(Self { target_id, site_id, start_utc })
    }

    #[must_use]
    pub const fn target_id(&self) -> Uuid {
        self.target_id
    }

    #[must_use]
    pub const fn site_id(&self) -> Uuid {
        self.site_id
    }

    #[must_use]
    pub const fn start_utc(&self) -> OffsetDateTime {
        self.start_utc
    }
}

impl fmt::Display for WindowKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let start = self.start_utc;
        write!(
            f,
            "{}/{}/{:04}-{:02}-{:02}T{:02}:{:02}Z",
            self.target_id,
            self.site_id,
            start.year(),
            u8::from(start.month()),
            start.day(),
            start.hour(),
            start.minute()
        )
    }
}

impl FromStr for WindowKey {
    type Err = LibraryError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let malformed = || {
            LibraryError::InvalidInput(format!("windowKey {text:?} is not <target>/<site>/<start>"))
        };
        let mut parts = text.split('/');
        let (Some(target), Some(site), Some(start), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(malformed());
        };
        let target = Uuid::parse_str(target).map_err(|_| malformed())?;
        let site = Uuid::parse_str(site).map_err(|_| malformed())?;
        let start = PrimitiveDateTime::parse(
            start,
            time::macros::format_description!("[year]-[month]-[day]T[hour]:[minute]Z"),
        )
        .map_err(|_| malformed())?;
        Self::new(target, site, start.assume_utc())
    }
}

impl Serialize for WindowKey {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for WindowKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

/// One observing window. Every listed minute meets the criteria; local times
/// carry the site zone's offset at each boundary. `peak_altitude_deg` is the
/// Target's highest geometric altitude within the window.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ObservingWindow {
    pub key: WindowKey,
    #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
    #[serde(with = "time::serde::rfc3339")]
    pub start_utc: OffsetDateTime,
    #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
    #[serde(with = "time::serde::rfc3339")]
    pub end_utc: OffsetDateTime,
    #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
    #[serde(with = "time::serde::rfc3339")]
    pub start_local: OffsetDateTime,
    #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
    #[serde(with = "time::serde::rfc3339")]
    pub end_local: OffsetDateTime,
    pub time_zone: String,
    pub duration_minutes: u32,
    #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
    #[serde(with = "iso_date")]
    pub night: Date,
    pub site_name: String,
    pub peak_altitude_deg: f64,
}

/// Why a night has no window.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum NoWindowReason {
    NeverDark,
    TargetNeverAbove,
    MoonExcluded,
    ShorterThanMinimum,
    NoOverlap,
    BelowMinimumAltitude,
}

/// Why a Target yields no nights at all. Unknown coordinates never become a
/// zero position.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum WindowUnavailableReason {
    TargetCoordinatesUnknown,
    UnsupportedCoordinateFrame,
}

/// One night, labeled by the site-local date of its evening: its windows, or the
/// reason it has none.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct NightPlan {
    #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
    #[serde(with = "iso_date")]
    pub night: Date,
    pub windows: Vec<ObservingWindow>,
    pub no_window_reason: Option<NoWindowReason>,
    /// Whether the Target is above the site's obstruction floor at some
    /// point of the night's darkness. It ignores the criteria's minimum
    /// altitude, Moon rule and minimum duration, so a visible night can have
    /// no window.
    pub visible: bool,
}

/// What a window set was computed from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct WindowBasis {
    pub target_id: Uuid,
    pub target_revision: Revision,
    pub designation: String,
    pub site: SiteBasis,
    pub time_zone: String,
    #[cfg_attr(feature = "wire", specta(type = crate::plan_criteria_ts::Effective))]
    pub criteria: EffectivePlanCriteria,
    pub method: String,
}

/// Windows for one Target and site, one entry per night.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct WindowSet {
    pub basis: WindowBasis,
    pub nights: Vec<NightPlan>,
    pub unavailable_reason: Option<WindowUnavailableReason>,
    /// The Moon limit each planned night was planned under: the band in
    /// context that left the most window time that night. Empty with no band
    /// in context.
    pub moon_limits: Vec<NightMoonLimit>,
}

impl WindowSet {
    /// Every window of every night in time order.
    pub fn windows(&self) -> impl Iterator<Item = &ObservingWindow> {
        self.nights.iter().flat_map(|night| night.windows.iter())
    }
}

// ---------------------------------------------------------------------------
// Night sky
// ---------------------------------------------------------------------------

/// The Moon's phase in eight named sectors of 45 degrees of Sun-Moon elongation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum MoonPhase {
    New,
    WaxingCrescent,
    FirstQuarter,
    WaxingGibbous,
    Full,
    WaningGibbous,
    LastQuarter,
    WaningCrescent,
}

/// The Moon on one night at one site. Illumination and phase are taken at the
/// night's midpoint. `rise_utc` and `set_utc` are the first topocentric
/// horizon crossings within the night, each absent when the Moon does not
/// cross that way between the night's local noons.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct NightMoon {
    /// Illuminated fraction of the disk, 0 to 1.
    pub illumination: f64,
    pub phase: MoonPhase,
    /// Days from full Moon at the night's midpoint: 0 at full, about 14.77 at
    /// new. The age every band's Moon-avoidance curve is read at.
    pub age_days: f64,
    #[cfg_attr(feature = "wire", specta(type = Option<String>), schemars(with = "Option<String>"))]
    #[serde(with = "time::serde::rfc3339::option")]
    pub rise_utc: Option<OffsetDateTime>,
    #[cfg_attr(feature = "wire", specta(type = Option<String>), schemars(with = "Option<String>"))]
    #[serde(with = "time::serde::rfc3339::option")]
    pub set_utc: Option<OffsetDateTime>,
}

/// The darkness window of one night, with the site zone's offset at each
/// boundary.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct DarknessWindow {
    #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
    #[serde(with = "time::serde::rfc3339")]
    pub start_utc: OffsetDateTime,
    #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
    #[serde(with = "time::serde::rfc3339")]
    pub end_utc: OffsetDateTime,
    #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
    #[serde(with = "time::serde::rfc3339")]
    pub start_local: OffsetDateTime,
    #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
    #[serde(with = "time::serde::rfc3339")]
    pub end_local: OffsetDateTime,
}

/// The Moon and the darkness window of one night at one site. `darkness` is
/// absent on a night the Sun never goes below the `level` limit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NightSky {
    #[serde(with = "iso_date")]
    pub night: Date,
    pub site: SiteBasis,
    pub time_zone: String,
    pub level: Darkness,
    pub moon: NightMoon,
    pub darkness: Option<DarknessWindow>,
    pub method: String,
}

// ---------------------------------------------------------------------------
// Reminders
// ---------------------------------------------------------------------------

/// What a reminder review or activation names explicitly: the Target, the
/// criteria and the lead time. The site is always the default site.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ReminderInput {
    pub target_id: Uuid,
    /// The Project whose effective criteria the values merge over; absent,
    /// the library's.
    #[serde(default)]
    pub project_id: Option<Uuid>,
    #[cfg_attr(feature = "wire", specta(type = crate::plan_criteria_ts::Values))]
    pub criteria: PlanCriteriaValues,
    pub lead_minutes: u32,
}

impl ReminderInput {
    /// # Errors
    /// `InvalidInput` naming `leadMinutes` outside [`validate_lead_minutes`]'s
    /// range, or the invalid criterion.
    pub fn validate(&self) -> Result<(), LibraryError> {
        validate_lead_minutes(self.lead_minutes)?;
        self.criteria.validate().map_err(|error| error.within_field("criteria"))
    }
}

/// Activation repeats the reviewed values: the default site and its revision,
/// and the settings revision, which must still match when it commits.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnableReminders {
    pub reminder: ReminderInput,
    pub site_id: Uuid,
    pub site_revision: Revision,
    pub settings_revision: Revision,
    /// The library criteria revision the review merged from.
    pub library_revision: Revision,
    /// The Project override revision the review merged, when it had a Project.
    #[serde(default)]
    pub override_revision: Option<Revision>,
    /// The subscription revision the user saw; none when there is none yet.
    #[serde(default)]
    pub expected_revision: Option<Revision>,
}

/// Why notification permission is unavailable.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum UnavailableReason {
    /// macOS authorizes only a process with a bundle identifier.
    UnbundledProcess,
    /// No qualified notification adapter exists for this platform.
    PlatformNotQualified,
    /// Provisional or ephemeral authorization, which is not full permission.
    LimitedAuthorization,
    /// The application attached no notification adapter.
    NotifierNotAttached,
}

/// OS notification permission as the notification adapter reports it. Only
/// `granted` lets a reminder be submitted.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum PermissionState {
    Granted,
    Denied,
    NotDetermined,
    Unavailable { reason: UnavailableReason },
}

impl PermissionState {
    /// Why this permission blocks a subscription; `None` when granted.
    #[must_use]
    pub const fn block_reason(&self) -> Option<BlockReason> {
        match self {
            Self::Granted => None,
            Self::Denied => Some(BlockReason::PermissionDenied),
            Self::NotDetermined => Some(BlockReason::PermissionNotDetermined),
            Self::Unavailable { reason } => Some(match reason {
                UnavailableReason::UnbundledProcess => BlockReason::UnbundledProcess,
                UnavailableReason::PlatformNotQualified => BlockReason::PlatformNotQualified,
                UnavailableReason::LimitedAuthorization => BlockReason::LimitedAuthorization,
                UnavailableReason::NotifierNotAttached => BlockReason::NotifierNotAttached,
            }),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum SubscriptionState {
    /// Activated with granted permission; the only state that schedules.
    Enabled,
    /// Permission was not granted at activation or before a submission.
    Blocked,
    /// The default site changed or was cleared, or the subscribed site was edited.
    NeedsReconfirmation,
    /// Explicitly disabled.
    Disabled,
}

/// Why a subscription is blocked.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum BlockReason {
    PermissionDenied,
    PermissionNotDetermined,
    UnbundledProcess,
    PlatformNotQualified,
    LimitedAuthorization,
    NotifierNotAttached,
}

/// What a blocked subscription offers.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum RecoveryAction {
    /// Open the platform notification settings.
    Settings,
    /// Repeat activation with the shown values.
    Retry,
}

impl BlockReason {
    /// A denial offers Settings and Retry; every other reason offers Retry.
    #[must_use]
    pub fn actions(self) -> Vec<RecoveryAction> {
        match self {
            Self::PermissionDenied => vec![RecoveryAction::Settings, RecoveryAction::Retry],
            _ => vec![RecoveryAction::Retry],
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum AppClosedReason {
    NoInstalledScheduler,
}

/// Whether reminders can arrive while the application is closed. No installed,
/// tested scheduler exists, so this is always unavailable.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct AppClosedDelivery {
    pub available: bool,
    pub reason: AppClosedReason,
}

impl AppClosedDelivery {
    pub const UNAVAILABLE: Self =
        Self { available: false, reason: AppClosedReason::NoInstalledScheduler };
}

/// A per-Target reminder subscription with the values confirmed at activation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ReminderSubscription {
    pub target_id: Uuid,
    pub site_id: Uuid,
    pub site_name: String,
    pub site_revision: Revision,
    pub settings_revision: Revision,
    pub criteria: ReminderCriteria,
    pub lead_minutes: u32,
    pub state: SubscriptionState,
    pub block_reason: Option<BlockReason>,
    /// What a blocked subscription offers; empty in every other state.
    pub actions: Vec<RecoveryAction>,
    pub revision: Revision,
    pub activated_at: String,
    pub updated_at: String,
}

/// A reminder computed on read: due from window start minus the lead time
/// until window start.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct UpcomingReminder {
    pub target_id: Uuid,
    pub designation: String,
    pub site_id: Uuid,
    pub site_name: String,
    pub window_key: WindowKey,
    #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
    #[serde(with = "time::serde::rfc3339")]
    pub due_at: OffsetDateTime,
    #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
    #[serde(with = "time::serde::rfc3339")]
    pub start_utc: OffsetDateTime,
    #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
    #[serde(with = "time::serde::rfc3339")]
    pub end_utc: OffsetDateTime,
    #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
    #[serde(with = "time::serde::rfc3339")]
    pub start_local: OffsetDateTime,
    #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
    #[serde(with = "time::serde::rfc3339")]
    pub end_local: OffsetDateTime,
    pub time_zone: String,
    #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
    #[serde(with = "iso_date")]
    pub night: Date,
    pub lead_minutes: u32,
}

/// What became of a claimed window identity. No state says delivered: an OS
/// acceptance does not prove the user saw the notice.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum DeliveryState {
    /// Committed before submission; the identity is taken.
    Sending,
    /// The OS notification center accepted the request.
    Submitted,
    /// The adapter refused or returned an error.
    Failed,
    /// Left `sending` by an interrupted run; never sent again.
    Uncertain,
    /// The window ended while `PlateVault` was closed; nothing was sent.
    Missed,
}

/// What Activity records for a window that ended while `PlateVault` was closed
/// (PLAN-FR-06).
pub const MISSED_WHILE_CLOSED: &str = "Missed while PlateVault was closed";

/// The durable record of one window identity's reminder.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ReminderDelivery {
    pub window_key: WindowKey,
    pub target_id: Uuid,
    pub site_id: Uuid,
    pub site_name: String,
    #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
    #[serde(with = "time::serde::rfc3339")]
    pub window_start_utc: OffsetDateTime,
    #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
    #[serde(with = "time::serde::rfc3339")]
    pub window_end_utc: OffsetDateTime,
    #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
    #[serde(with = "iso_date")]
    pub night: Date,
    #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
    #[serde(with = "time::serde::rfc3339")]
    pub due_at: OffsetDateTime,
    pub state: DeliveryState,
    pub reason: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// A read-only review of reminder activation against the default site.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ReminderReview {
    pub target_id: Uuid,
    pub designation: String,
    pub site: SiteBasis,
    pub time_zone: String,
    pub settings_revision: Revision,
    pub criteria: ReminderCriteria,
    pub lead_minutes: u32,
    pub permission: PermissionState,
    pub app_closed_delivery: AppClosedDelivery,
    /// The Target's current subscription revision, when one exists.
    pub subscription_revision: Option<Revision>,
    pub upcoming: Vec<UpcomingReminder>,
    /// As [`WindowSet::moon_limits`], for the nights `upcoming` covers.
    pub moon_limits: Vec<NightMoonLimit>,
}

/// Reminder state read in one call; reading it writes nothing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ReminderStatus {
    pub scheduler_running: bool,
    pub permission: PermissionState,
    pub app_closed_delivery: AppClosedDelivery,
    pub subscriptions: Vec<ReminderSubscription>,
    pub upcoming: Vec<UpcomingReminder>,
    /// Newest first.
    pub deliveries: Vec<ReminderDelivery>,
}

// ---------------------------------------------------------------------------
// Calendar export
// ---------------------------------------------------------------------------

/// The windows a calendar export confirms, by key, from one window query.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ExportSelection {
    pub query: WindowQuery,
    pub window_keys: Vec<WindowKey>,
}

impl ExportSelection {
    /// # Errors
    /// `InvalidInput` naming `windowKeys` when it is empty, or the invalid query.
    pub fn validate(&self) -> Result<(), LibraryError> {
        if self.window_keys.is_empty() {
            return Err(LibraryError::invalid_field(
                "windowKeys",
                "windowKeys: a calendar export needs at least one window",
            ));
        }
        self.query.validate().map_err(|error| error.within_field("query"))
    }
}

/// A one-time calendar snapshot: the selected windows in time order with the
/// site, zone, night range and criteria they were computed for. It is never
/// stored; the saved file is the snapshot.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct CalendarSnapshot {
    pub target_id: Uuid,
    pub target_revision: Revision,
    pub designation: String,
    pub site: SiteBasis,
    pub time_zone: String,
    #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
    #[serde(with = "iso_date")]
    pub first_night: Date,
    #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
    #[serde(with = "iso_date")]
    pub last_night: Date,
    #[cfg_attr(feature = "wire", specta(type = crate::plan_criteria_ts::Effective))]
    pub criteria: EffectivePlanCriteria,
    pub windows: Vec<ObservingWindow>,
    /// The Moon limit of each night planned under a saved Moon-avoidance
    /// curve (PLAN-FR-02), by night; empty with no band in context.
    #[serde(default)]
    pub moon_limits: Vec<NightMoonLimit>,
}

/// The Moon limit one night was planned under: the saved Moon-avoidance
/// curve of `band` at that night's Moon age, which gives `moon`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct NightMoonLimit {
    #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
    #[serde(with = "iso_date")]
    pub night: Date,
    pub band: crate::Band,
    pub moon: MoonCriterion,
    /// The largest Moon multiplier a usable sample may have, when the night
    /// was planned by the physics model (`moon` is then `None`); absent when
    /// a Moon-avoidance curve planned it.
    #[serde(default)]
    pub usable_limit: Option<f64>,
}

/// One band's windows on one night (PLAN-FR-02): the windows its saved
/// Moon-avoidance curve leaves at that night's Moon age, whatever any other
/// band's curve asks, and their total minutes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct BandNight {
    #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
    #[serde(with = "iso_date")]
    pub night: Date,
    pub band: crate::Band,
    pub moon: MoonCriterion,
    /// The band's grade that night under its curve (PLAN-FR-02, J29 S2).
    pub grade: BandGrade,
    /// In time order.
    pub windows: Vec<ObservingWindow>,
    pub clear_minutes: u32,
}

/// A Planned Target's [`BandNight`]s, one per Filters strip band per planned
/// night, in night then strip order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct PlannedBands {
    pub target_id: Uuid,
    pub nights: Vec<BandNight>,
}

/// A read-only export review; export repeats the request with its digest.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct CalendarExportReview {
    #[serde(flatten)]
    pub snapshot: CalendarSnapshot,
    pub snapshot_digest: String,
    pub suggested_file_name: String,
}

/// The Planned view's export request (PLAN-FR-04): every Planned Target's
/// windows at one site over one night range, under explicit criteria.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct PlanCalendarQuery {
    pub site_id: Uuid,
    #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
    #[serde(with = "iso_date")]
    pub first_night: Date,
    pub nights: u32,
    /// Absent, the library's criteria (the Planned view has no Project).
    #[serde(default)]
    #[cfg_attr(feature = "wire", specta(type = Option<crate::plan_criteria_ts::Values>))]
    pub criteria: Option<PlanCriteriaValues>,
    /// As [`WindowQuery::moon_curves`].
    #[serde(default)]
    pub moon_curves: Option<crate::RigSelection>,
}

impl PlanCalendarQuery {
    /// One Planned Target's window request.
    #[must_use]
    pub fn for_target(&self, target_id: Uuid) -> WindowQuery {
        WindowQuery {
            target_id,
            site_id: self.site_id,
            first_night: self.first_night,
            nights: self.nights,
            criteria: self.criteria,
            project_id: None,
            moon_curves: self.moon_curves,
        }
    }
}

/// A Planned Target by id and designation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct PlannedTarget {
    pub target_id: Uuid,
    pub designation: String,
}

/// A read-only review of the Planned view's export (PLAN-FR-04): one snapshot
/// per Planned Target with a window, all at one site and night range, written
/// as one `.ics`. Export repeats the request with its digest.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct PlanCalendarReview {
    /// The criteria the export was planned under, present with or without
    /// snapshots.
    #[cfg_attr(feature = "wire", specta(type = crate::plan_criteria_ts::Effective))]
    pub criteria: EffectivePlanCriteria,
    /// Every Planned Target, with a window in these nights or not, in id order.
    pub planned: Vec<PlannedTarget>,
    /// One per Planned Target with a window; each snapshot's windows in time order.
    pub snapshots: Vec<CalendarSnapshot>,
    pub snapshot_digest: String,
    pub suggested_file_name: String,
    /// Each night of the range, in order, with its darkness at the query's
    /// site and darkness level: where the Planned view draws each window.
    pub nights: Vec<PlanNight>,
    /// Each window's separation from the Moon at its midpoint, by key.
    pub moon_separations: Vec<WindowMoonSeparation>,
    /// Each Planned Target's per-band windows on the nights whose plan holds
    /// it, with `moonCurves`; none without. In `planned` order.
    #[serde(default)]
    pub bands: Vec<PlannedBands>,
}

/// One night of a [`PlanCalendarReview`]'s range.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct PlanNight {
    /// The site-local evening date.
    #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
    #[serde(with = "iso_date")]
    pub night: Date,
    /// Absent on a night never dark at the criteria's level.
    pub darkness: Option<DarknessWindow>,
}

/// A planned window's separation from the Moon at the window's midpoint.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct WindowMoonSeparation {
    pub key: WindowKey,
    pub moon_separation_deg: f64,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct CalendarFile {
    pub path: NativePath,
    pub byte_count: u64,
    pub sha256: String,
    pub window_count: u32,
}

/// `{saved: false}` when the save dialog was canceled and nothing was written,
/// else `{saved: true, path, byteCount, sha256, windowCount}`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct CalendarExportOutcome {
    pub saved: bool,
    #[serde(flatten)]
    pub file: Option<CalendarFile>,
}

impl CalendarExportOutcome {
    #[must_use]
    pub const fn canceled() -> Self {
        Self { saved: false, file: None }
    }

    #[must_use]
    pub const fn saved(file: CalendarFile) -> Self {
        Self { saved: true, file: Some(file) }
    }
}

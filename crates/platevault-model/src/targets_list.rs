// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The Targets list (spec 072 PLAN-TGT-FR-01..05/07..10): My targets and Browse
//! catalogues, unified search, tonight's planning columns computed in Rust,
//! Sessions and Captured per channel over live frames, and the built-in and
//! saved presets. Nothing here performs I/O.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use time::{Date, OffsetDateTime};
use uuid::Uuid;

use crate::{
    Band, BandGrade, Catalogue, DarknessWindow, EffectivePlanCriteria, FieldOfView, LibraryError,
    NightMoon, NightMoonLimit, PlanCriteriaValues, Revision, SiteBasis, TargetCandidate,
    TargetRecord,
};

use crate::registry::moon_penalty::MoonPenaltySeries;

time::serde::format_description!(iso_date, Date, "[year]-[month]-[day]");

/// Longest saved preset name, in characters.
pub const MAX_PRESET_NAME: usize = 80;

/// Altitude samples each row's sparkline plots (PLAN-TGT-FR-04): about one
/// every half hour of the night, both ends included; a night spans 23 to 25
/// hours across a clock change.
pub const ALTITUDE_SAMPLES: usize = 49;

// ---------------------------------------------------------------------------
// Query
// ---------------------------------------------------------------------------

/// What the Targets page lists: My targets (the default) or Browse catalogues.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum TargetsShow {
    #[default]
    MyTargets,
    Browse,
}

/// The built-in presets (PLAN-TGT-FR-09, PLAN-TGT-FR-12). The app offers no
/// "Avoid tonight".
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum BuiltinPreset {
    BestTonightBroadband,
    NarrowbandMoonUp,
    EmissionNebulaeHa,
    GalaxiesDarkSky,
    PlanetaryNebulaeOiii,
    /// Offered only with a rig selected.
    MosaicCandidates,
    /// Offered only with a rig selected.
    FitsNicely,
}

impl BuiltinPreset {
    /// Every built-in preset, in menu order.
    pub const ALL: [Self; 7] = [
        Self::BestTonightBroadband,
        Self::NarrowbandMoonUp,
        Self::EmissionNebulaeHa,
        Self::GalaxiesDarkSky,
        Self::PlanetaryNebulaeOiii,
        Self::MosaicCandidates,
        Self::FitsNicely,
    ];

    /// Whether the preset is offered only with a rig selected (PLAN-TGT-FR-12).
    #[must_use]
    pub const fn needs_rig(self) -> bool {
        matches!(self, Self::MosaicCandidates | Self::FitsNicely)
    }

    /// Whether the preset is hidden when the selected rigs pass no Ha, SII or
    /// OIII (PLAN-TGT-FR-13).
    #[must_use]
    pub const fn needs_narrowband(self) -> bool {
        matches!(
            self,
            Self::NarrowbandMoonUp | Self::EmissionNebulaeHa | Self::PlanetaryNebulaeOiii
        )
    }

    /// Whether the preset is offered for the selected rigs and the bands they
    /// capture together. With no rig selected every preset except the
    /// rig-only ones is offered.
    #[must_use]
    pub fn offered(self, rig_selected: bool, bands: &[Band]) -> bool {
        if self.needs_rig() {
            return rig_selected;
        }
        !(rig_selected && self.needs_narrowband() && !bands.iter().any(|band| band.is_narrowband()))
    }

    /// The English name for error text and the reserved saved-preset names;
    /// it never crosses IPC, where the frontend words the id.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::BestTonightBroadband => "Best tonight (broadband)",
            Self::NarrowbandMoonUp => "Narrowband (Moon up)",
            Self::EmissionNebulaeHa => "Emission nebulae Ha",
            Self::GalaxiesDarkSky => "Galaxies dark sky",
            Self::PlanetaryNebulaeOiii => "Planetary nebulae OIII",
            Self::MosaicCandidates => "Mosaic candidates",
            Self::FitsNicely => "Fits nicely",
        }
    }

    /// The sort the preset applies when the query names none.
    #[must_use]
    pub const fn sort(self) -> Option<TargetsSort> {
        match self {
            Self::BestTonightBroadband => {
                Some(TargetsSort { column: TargetsColumn::ImgTime, descending: true })
            }
            Self::NarrowbandMoonUp
            | Self::EmissionNebulaeHa
            | Self::GalaxiesDarkSky
            | Self::PlanetaryNebulaeOiii
            | Self::MosaicCandidates
            | Self::FitsNicely => None,
        }
    }
}

/// A sortable column.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum TargetsColumn {
    #[default]
    Designation,
    Favourite,
    Type,
    /// The peak altitude, as `MaxAlt`.
    Altitude,
    MaxAlt,
    Lunar,
    ImgTime,
    Filters,
    /// The best coverage of any selected rig's field.
    Fit,
    /// The first Project's name, in name order.
    Projects,
    Opposition,
    Sessions,
    Captured,
}

/// The sort; the default is Designation ascending. Unknown values sort last
/// in either direction.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct TargetsSort {
    pub column: TargetsColumn,
    #[serde(default)]
    pub descending: bool,
}

/// One Targets list request: the Show mode, the chosen catalogues and preset,
/// the planning site (absent: the default site), the night by its site-local
/// evening date (absent: tonight), the sort (absent: the preset's sort, else
/// Designation ascending), the row filters and an optional page. The filters
/// apply before the page, so a long list filters whole (PLAN-TGT-FR-15). The
/// criteria are the query's edited ones, else the stored ones every
/// planning read shares. The default is the list request with every field
/// absent.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct TargetsQuery {
    #[serde(default)]
    pub show: TargetsShow,
    #[serde(default)]
    pub catalogues: Vec<Catalogue>,
    #[serde(default)]
    pub preset: Option<BuiltinPreset>,
    #[serde(default)]
    pub site_id: Option<Uuid>,
    #[cfg_attr(feature = "wire", specta(type = Option<String>), schemars(with = "Option<String>"))]
    #[serde(default, with = "iso_date::option")]
    pub night: Option<Date>,
    #[serde(default)]
    pub sort: Option<TargetsSort>,
    #[serde(default)]
    pub offset: u32,
    /// Rows after `offset`; absent lists every remaining row.
    #[serde(default)]
    pub limit: Option<u32>,
    /// The rigs Fit and the Filters strip are for (absent: no rig).
    #[serde(default)]
    pub rigs: RigSelection,
    /// The Favourite filter, `?fav=` (PLAN-TGT-FR-17; absent: all).
    #[serde(default)]
    pub favourite: Option<bool>,
    /// Suitable filters (PLAN-TGT-FR-15): a row qualifies when any chosen
    /// band is good or marginal for the night; without `sort` the list
    /// orders by the longest clear time among the chosen bands, descending.
    #[serde(default)]
    pub suitable_bands: Vec<Band>,
    /// Only the subjects of this open Project, by their badge, in either
    /// Show mode (PLAN-FR-10).
    #[serde(default)]
    pub project_id: Option<Uuid>,
    /// The filter bar's search (owner 2026-12-10): only rows whose
    /// designation, common name, alias or catalogue designation contains it,
    /// ignoring case, spaces and punctuation, before paging. Absent or blank:
    /// every row.
    #[serde(default)]
    pub text: Option<String>,
    /// Criteria the filter bar edited, never saved: the rows plan under them
    /// instead of the effective ones, and only rows with at least their
    /// minimum time (or unknown planning values) stay, before paging. Absent:
    /// the effective criteria of `projectId` when set, else the library's, and
    /// no time filter.
    #[serde(default)]
    #[cfg_attr(feature = "wire", specta(type = Option<crate::plan_criteria_ts::Values>))]
    pub criteria: Option<PlanCriteriaValues>,
}

/// The toolbar's rig selector (PLAN-TGT-FR-11): no rig (the default), one rig
/// from Settings > Equipment, or "this Project's rigs" in a Project's context.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum RigSelection {
    #[default]
    None,
    Rig {
        equipment_id: Uuid,
    },
    Project {
        project_id: Uuid,
    },
}

impl TargetsQuery {
    /// # Errors
    /// `InvalidInput` for a zero limit.
    pub fn validate(&self) -> Result<(), LibraryError> {
        if self.limit == Some(0) {
            return Err(LibraryError::invalid_field(
                "limit",
                "limit must be at least 1 when given",
            ));
        }
        self.criteria
            .as_ref()
            .map_or(Ok(()), PlanCriteriaValues::validate)
            .map_err(|error| error.within_field("criteria"))
    }
    /// The sort in effect.
    #[must_use]
    pub fn effective_sort(&self) -> TargetsSort {
        self.sort.or_else(|| self.preset.and_then(BuiltinPreset::sort)).unwrap_or_default()
    }
}

// ---------------------------------------------------------------------------
// Rows
// ---------------------------------------------------------------------------

/// The open Project a My targets subject belongs to (D-W60).
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ProjectBadge {
    pub project_id: Uuid,
    pub name: String,
}

/// The ★ favourites and open-Project subjects with their badges: together
/// they make My targets.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MyTargetMarks {
    pub favourites: BTreeSet<Uuid>,
    /// Targets with at least one current, qualifying indexed session.
    pub sessions: BTreeSet<Uuid>,
    /// Open Projects by subject Target, in Project name order.
    pub badges: BTreeMap<Uuid, Vec<ProjectBadge>>,
}

impl MyTargetMarks {
    /// Whether the Target is in My targets.
    #[must_use]
    pub fn contains(&self, id: Uuid) -> bool {
        self.favourites.contains(&id)
            || self.badges.contains_key(&id)
            || self.sessions.contains(&id)
    }

    /// Every Target in My targets.
    #[must_use]
    pub fn ids(&self) -> BTreeSet<Uuid> {
        self.favourites
            .iter()
            .chain(self.badges.keys())
            .chain(self.sessions.iter())
            .copied()
            .collect()
    }
}

/// Why a row's planning columns read "-".
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum PlanningUnknownReason {
    /// "Add an observing site in Settings".
    NoSite,
    /// "This target has no catalogued coordinates, so visibility can't be computed."
    TargetCoordinatesUnknown,
    UnsupportedCoordinateFrame,
}

/// Why tonight's Img time is zero (PLAN-TGT-FR-05).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ImgTimeZeroReason {
    /// The Target does not clear the altitude criterion long enough in darkness.
    Altitude,
    /// The Moon criterion excludes the time the Target is up in darkness.
    Moon,
    /// The night is never dark enough, or not for long enough.
    Darkness,
}

/// One band of the Filters strip graded for the night under its
/// Moon-avoidance curve (PLAN-TGT-FR-06), by the rule Home's Tonight grades
/// goals with: `clearMinutes` is the total of the Plan area windows the
/// curve leaves, zero for a poor band.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct BandState {
    pub band: Band,
    pub grade: BandGrade,
    pub clear_minutes: u32,
}

impl BandState {
    /// Whether the band suits the night: good or marginal, as Suitable
    /// filters admits it (PLAN-TGT-FR-15).
    #[must_use]
    pub const fn suits(&self) -> bool {
        matches!(self.grade, BandGrade::Good | BandGrade::Marginal)
    }
}

/// The span of a row's best window.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct BestWindow {
    #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
    #[serde(with = "time::serde::rfc3339")]
    pub start_utc: OffsetDateTime,
    #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
    #[serde(with = "time::serde::rfc3339")]
    pub end_utc: OffsetDateTime,
}

/// The Filters strip's recommendation label.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum Recommendation {
    BroadbandOk,
    NarrowbandOnly,
    AvoidTonight,
}

/// Captured integration of one channel: the FILTER value, absent when the
/// frames name none.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ChannelIntegration {
    pub channel: Option<String>,
    pub seconds: f64,
    pub frames: u32,
}

/// Sessions and Captured of one Target: current sessions whose confirmed
/// Target it is, over frames outside the Trash, whatever their quality.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetActivity {
    pub sessions: u32,
    /// By channel, unnamed channel first.
    pub captured: Vec<ChannelIntegration>,
}

impl TargetActivity {
    /// Total captured seconds over every channel.
    #[must_use]
    pub fn captured_seconds(&self) -> f64 {
        self.captured.iter().map(|channel| channel.seconds).sum()
    }
}

/// One Targets list row. The planning values are for the page's night, site
/// and criteria; each is absent with `unknownReason` when it cannot be
/// computed. Img time equals the total of the Plan area windows for the night.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct TargetRow {
    pub target: TargetCandidate,
    /// Whether the Target is a saved library record.
    pub saved: bool,
    pub favourite: bool,
    /// In My targets (PLAN-TGT-FR-01): a favourite, an open-Project subject
    /// or a Target with a session, the rule search results use.
    pub in_my_targets: bool,
    /// Open Projects that have the Target as a subject.
    pub projects: Vec<ProjectBadge>,
    /// Peak geometric altitude within tonight's dark interval.
    pub max_altitude_deg: Option<f64>,
    /// Separation from the Moon at the night's midpoint.
    pub lunar_separation_deg: Option<f64>,
    pub img_time_minutes: Option<u32>,
    pub img_time_zero_reason: Option<ImgTimeZeroReason>,
    /// The clear span (earliest start to latest end) of the band with the most clear minutes, the
    /// band whose minutes are Img time (PLAN-TGT-AC-24). Absent with no
    /// clear minute or when `unknownReason` is set.
    pub best_window: Option<BestWindow>,
    /// Whether the Target is above the site's obstruction floor during the
    /// night's darkness, whatever the criteria's minimum altitude and
    /// duration: a visible Target can have no usable minute. Absent exactly
    /// when `unknownReason` is set.
    pub visible: Option<bool>,
    /// The Filters strip's bands (the page's `bands`); empty when unknown.
    pub bands: Vec<BandState>,
    /// Geometric altitude at [`ALTITUDE_SAMPLES`] instants evenly spaced from
    /// the basis's `nightStartUtc` to its `nightEndUtc`; empty when unknown.
    pub altitude_samples_deg: Vec<f64>,
    /// The night's Moon penalty (spec 047 FR-022) at the same instants, for
    /// the band that gives Img time; absent when `unknownReason` is set.
    pub moon_penalty: Option<MoonPenaltySeries>,
    pub recommendation: Option<Recommendation>,
    #[cfg_attr(feature = "wire", specta(type = Option<String>), schemars(with = "Option<String>"))]
    #[serde(with = "iso_date::option")]
    pub next_opposition: Option<Date>,
    pub unknown_reason: Option<PlanningUnknownReason>,
    pub sessions: u32,
    pub captured: Vec<ChannelIntegration>,
    /// One Fit per selected rig, in the page's `rigs` order; empty with no rig.
    pub fit: Vec<RigFit>,
}

// ---------------------------------------------------------------------------
// Rigs and Fit
// ---------------------------------------------------------------------------

/// Coverage at or above which a Target that fits one field reads "fits".
pub const FIT_MIN_COVERAGE: f64 = 0.25;
/// Coverage at or below which a fitting Target fits nicely.
pub const FITS_NICELY_MAX_COVERAGE: f64 = 0.90;

/// A selected rig as the Targets page plans for it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct TargetsRig {
    pub equipment_id: Uuid,
    pub name: String,
    /// Bands the rig captures, in [`Band`] order.
    pub bands: Vec<Band>,
    /// `None` when the sensor size, pixel size or focal length is unknown.
    pub field_of_view: Option<FieldOfView>,
}

/// Why Fit reads "-".
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum FitUnknownReason {
    /// The Target has no catalogued angular size.
    SizeUnknown,
    /// The rig's field of view is unknown.
    FieldOfViewUnknown,
}

impl FitUnknownReason {
    /// The reason shown beside "-".
    #[must_use]
    pub const fn text(self) -> &'static str {
        match self {
            Self::SizeUnknown => "Size unknown",
            Self::FieldOfViewUnknown => "Field of view unknown",
        }
    }
}

/// A Target's fit in one rig's field (PLAN-TGT-FR-11). `coverage` is the
/// Target's major axis as a share of the field's shorter side.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum Fit {
    /// Fits one field with coverage of at least 25%.
    Fits { coverage: f64 },
    /// Needs a grid of `panels` fields, at least 2.
    Panels { coverage: f64, panels: u32 },
    /// Fits one field with coverage below 25%.
    Tiny { coverage: f64 },
    /// Reads "-" with the reason.
    Unknown { reason: FitUnknownReason },
}

impl Fit {
    /// What the Fit column reads: "fits", "N panels", "tiny" or "-".
    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Self::Fits { .. } => "fits".into(),
            Self::Panels { panels, .. } => format!("{panels} panels"),
            Self::Tiny { .. } => "tiny".into(),
            Self::Unknown { .. } => "-".into(),
        }
    }

    /// The reason shown beside "-"; `None` for a known fit.
    #[must_use]
    pub const fn reason(&self) -> Option<FitUnknownReason> {
        match self {
            Self::Unknown { reason } => Some(*reason),
            Self::Fits { .. } | Self::Panels { .. } | Self::Tiny { .. } => None,
        }
    }

    /// Mosaic candidates: 2 or more panels.
    #[must_use]
    pub const fn is_mosaic_candidate(&self) -> bool {
        matches!(self, Self::Panels { .. })
    }

    /// Fits nicely: coverage of 25% to 90%.
    #[must_use]
    pub fn fits_nicely(&self) -> bool {
        matches!(self, Self::Fits { coverage } if *coverage <= FITS_NICELY_MAX_COVERAGE)
    }
}

/// One rig's Fit for a row, labeled with the rig name.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct RigFit {
    pub equipment_id: Uuid,
    pub rig_name: String,
    pub fit: Fit,
}

/// What a page's planning values were computed for: the site, the night by
/// its site-local evening date and its bounds, local noon to the next local
/// noon, which the altitude samples span.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct TargetsBasis {
    pub site: SiteBasis,
    pub time_zone: String,
    #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
    #[serde(with = "iso_date")]
    pub night: Date,
    #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
    #[serde(with = "time::serde::rfc3339")]
    pub night_start_utc: OffsetDateTime,
    #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
    #[serde(with = "time::serde::rfc3339")]
    pub night_end_utc: OffsetDateTime,
    pub method: String,
}

/// One Targets list page. The Moon and the darkness window appear here once,
/// for the toolbar and the sparklines, and in no row. Without a planning
/// site, or without Home's criteria, `basis`, `moon` and `darkness` are
/// absent and `planningUnavailable` names what is missing, the site first;
/// the rows still list. `darkness` is also absent on a night never dark at
/// the criteria's level.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct TargetsPage {
    pub basis: Option<TargetsBasis>,
    pub moon: Option<NightMoon>,
    pub darkness: Option<DarknessWindow>,
    pub planning_unavailable: Option<PlanningUnknownReason>,
    /// Browse catalogues with neither a catalogue nor a preset: no rows.
    pub needs_catalogue_or_preset: bool,
    /// Rows before paging.
    pub total: u32,
    pub rows: Vec<TargetRow>,
    /// The criteria the list planned under, with each field's source: the
    /// query's `criteria` over the effective criteria of `projectId`, else the
    /// library's. Present with or without a site. The filter bar starts from
    /// these.
    #[cfg_attr(feature = "wire", specta(type = crate::plan_criteria_ts::Effective))]
    pub criteria: EffectivePlanCriteria,
    /// The selected rigs, in selector order; empty with no rig.
    pub rigs: Vec<TargetsRig>,
    /// The Filters strip: all seven bands with no rig, else the union of the
    /// bands the selected rigs capture, in [`Band`] order.
    pub bands: Vec<Band>,
    /// The Moon separation each Filters-strip band's saved curve asks at the
    /// night's Moon age, in `bands` order; empty while the night is unplanned.
    pub band_separations: Vec<BandSeparation>,
    /// The Moon limit of each band in `bands` on `basis.night`, in `bands`
    /// order; empty while the night is unplanned.
    pub moon_limits: Vec<NightMoonLimit>,
}

/// What the Moon asks of a band on the planned night: the separation its curve
/// asks, or the multiplier the physical model allows.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct BandSeparation {
    pub band: Band,
    /// Degrees; 0 asks none, 180 or more leaves only the Moon below the horizon.
    /// Present for a band graded by its curve; absent for a band graded by the
    /// physical model, whose cost is the multiplier `usable_limit` bounds.
    pub required_separation_deg: Option<f64>,
    /// The largest Moon multiplier a sample may have and still count (the
    /// Moon settings' usable limit); present for a band graded by the physical
    /// model, absent for a curve-graded band.
    pub usable_limit: Option<f64>,
}

/// One saved Target's row (`targets_get`) with the night it is planned for,
/// as a list page under the same context carries them: the basis, the Moon,
/// the darkness window, or what is missing to plan, the site first.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct TargetDetail {
    pub row: TargetRow,
    /// The criteria the page planned under, as [`TargetsPage::criteria`].
    #[cfg_attr(feature = "wire", specta(type = crate::plan_criteria_ts::Effective))]
    pub criteria: EffectivePlanCriteria,
    pub basis: Option<TargetsBasis>,
    pub moon: Option<NightMoon>,
    pub darkness: Option<DarknessWindow>,
    pub planning_unavailable: Option<PlanningUnknownReason>,
    /// As [`TargetsPage::moon_limits`], under the same context.
    pub moon_limits: Vec<NightMoonLimit>,
}

// ---------------------------------------------------------------------------
// Search and Add to targets
// ---------------------------------------------------------------------------

/// Where a search result comes from.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum TargetsSearchSource {
    MyTargets,
    /// A saved library Target outside My targets.
    Library,
    /// A bundled catalogue.
    Catalogue,
    /// The online lookup, answered by SIMBAD.
    Simbad,
    /// The online lookup, answered by CDS Sesame.
    Sesame,
}

/// One search result. A result outside My targets is added as a favourite.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct TargetsSearchResult {
    pub target: TargetCandidate,
    /// The search table's Favourite column (PLAN-TGT-FR-17).
    pub favourite: bool,
    pub source: TargetsSearchSource,
    pub in_my_targets: bool,
    pub matched_alias: Option<String>,
}

/// Whether SIMBAD was searched. `Off` means the saved setting this search read
/// had online lookup off, so the name never left the machine; `NotSearched`
/// means lookup was on but no provider answered.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum SimbadSearch {
    Searched,
    NotSearched { reason: String },
    Off,
}

/// Search results over My targets, the bundled catalogues and SIMBAD.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct TargetsSearchResults {
    pub results: Vec<TargetsSearchResult>,
    pub simbad: SimbadSearch,
}

/// The action to take when a search result is clicked. Opening a Target is
/// distinct from adding one: My-target membership must not implicitly star it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum TargetsSearchAction {
    /// Open the current saved Target unchanged.
    Open { target: TargetRecord },
    /// Add the Target to My targets and favourite it.
    Added { target: TargetRecord },
}

// ---------------------------------------------------------------------------
// Presets
// ---------------------------------------------------------------------------

/// The filters a saved preset restores.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct PresetFilters {
    #[serde(default)]
    pub show: TargetsShow,
    #[serde(default)]
    pub catalogues: Vec<Catalogue>,
    #[serde(default)]
    pub preset: Option<BuiltinPreset>,
    /// The Favourite filter, `?fav=` (PLAN-TGT-FR-17; absent: all).
    #[serde(default)]
    pub favourite: Option<bool>,
    /// Suitable filters (PLAN-TGT-FR-15): the chosen bands, any of which
    /// must be good or marginal for a Target.
    #[serde(default)]
    pub suitable_bands: Vec<Band>,
    /// The Fit filter's rig (PLAN-TGT-FR-10): one rig, or none. "This
    /// Project's rigs" is a Project context, not a saved filter.
    #[serde(default)]
    pub rig_id: Option<Uuid>,
    #[serde(default)]
    pub sort: TargetsSort,
}

/// A built-in preset by its id; the frontend words its name and definition
/// from its message catalogue, so no English crosses IPC.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct BuiltinPresetInfo {
    pub preset: BuiltinPreset,
}

/// A saved preset at its revision, starting at 1.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct SavedPreset {
    pub id: Uuid,
    pub name: String,
    pub filters: PresetFilters,
    pub revision: Revision,
}

/// The built-ins, then the saved presets by name.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct TargetsPresets {
    pub builtin: Vec<BuiltinPresetInfo>,
    pub saved: Vec<SavedPreset>,
}

/// A preset a rename or delete names.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum PresetRef {
    Builtin { preset: BuiltinPreset },
    Saved { id: Uuid },
}

/// Refuse a blank or overlong saved preset name, or one a built-in uses.
///
/// # Errors
/// `InvalidInput` naming `name`.
pub fn validate_preset_name(name: &str) -> Result<(), LibraryError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(LibraryError::invalid_field("name", "name: a preset needs a name"));
    }
    if name.chars().count() > MAX_PRESET_NAME {
        return Err(LibraryError::invalid_field(
            "name",
            format!("name: a preset name has at most {MAX_PRESET_NAME} characters"),
        ));
    }
    if BuiltinPreset::ALL.iter().any(|preset| preset.name().eq_ignore_ascii_case(name)) {
        return Err(LibraryError::invalid_field(
            "name",
            format!("name: {name:?} is a built-in preset"),
        ));
    }
    Ok(())
}

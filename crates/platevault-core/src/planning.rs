// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Observing windows and the night sky (spec 072): pure astronomical window
//! computation for a saved Target from a saved site, and the Moon and darkness
//! window of a night, composed from skymath 0.7.2 twilight, altitude-crossing,
//! Moon-crossing, lunar-separation and Moon-phase primitives, with night
//! boundaries and local times from the bundled IANA time-zone database.
//! Suitability is astronomical only; nothing here performs I/O.
//!
//! A night runs from local noon on its date to local noon on the next date
//! (research R5). Each night intersects the dark interval, the target-above
//! intervals and the Moon-allowed intervals (R7). Crossings bracket one transit
//! or culmination each, so every primitive is queried at the night's start,
//! middle and end and the clipped results are merged. Separation intervals come
//! from 10-minute samples bisected to one second. Boundaries are rounded inward
//! to whole minutes and then checked against the same primitives, so every
//! listed minute meets the criteria. A window's peak altitude is the larger of
//! its boundary altitudes and, when the transit falls inside it, the transit
//! altitude: a fixed position's altitude has one maximum per sidereal day.

use std::sync::LazyLock;

use jiff::tz::{TimeZone, TimeZoneDatabase};
use skymath::{
    alt_az, altitude_crossings, circular_distance, lunar_separation, moon_crossings,
    moon_illumination, moon_phase_angle, moon_position_topocentric, precess, sun_position, transit,
    twilight, Angle, CrossingOutcome, Epoch, Equatorial, Location, Twilight, TwilightOutcome,
};
use time::{Date, Duration, OffsetDateTime, UtcOffset};

use crate::{
    Band, BandNight, Darkness, DarknessWindow, EffectivePlanCriteria, ImgTimeZeroReason,
    LibraryError, LibraryPlanCriteria, MoonAvoidance, MoonAvoidanceCurve, MoonCriterion, MoonPhase,
    NightMoon, NightMoonLimit, NightPlan, NightSky, NoWindowReason, ObservingSite, ObservingWindow,
    PlanCriteria, PlanCriteriaValues, TargetRecord, WindowBasis, WindowKey, WindowQuery, WindowSet,
    WindowUnavailableReason, ALTITUDE_SAMPLES,
};

/// How every window is computed; named in each window basis.
///
/// Window altitudes are geometric (no refraction). The Moon's displayed rise
/// and set cross -0.8333 degrees. Time scales are not distinguished: UT1, TT
/// and UTC are taken as equal. Moon age is the phase angle over 180 degrees
/// times half a mean synodic month.
pub const METHOD: &str = "skymath 0.7.2, geometric altitudes, no refraction; Moon rise and set at \
     -0.8333 degrees; UT1 = TT = UTC; Moon age = phase angle / 180 x half a synodic month";

/// Altitude of the Moon's centre at displayed rise and set: 34' refraction
/// plus about 15.5' semi-diameter (the topocentric position already holds
/// parallax). Window criteria keep the geometric obstruction floor.
const MOON_RISE_SET_DEG: f64 = -0.8333;

/// Separation sampling step and bisection resolution (R7).
const SEPARATION_STEP: Duration = Duration::minutes(10);
const BISECTION_RESOLUTION: Duration = Duration::seconds(1);

/// The bundled database only, never the host's zoneinfo (R3).
static ZONES: LazyLock<TimeZoneDatabase> = LazyLock::new(TimeZoneDatabase::bundled);

/// A UTC interval from `start` to `end`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Span {
    pub start: OffsetDateTime,
    pub end: OffsetDateTime,
}

/// The unrounded intervals of one night, each clipped to the night.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NightSpans {
    pub night: Date,
    /// Local noon of the night's date, in UTC.
    pub start: OffsetDateTime,
    /// Local noon of the next date, in UTC.
    pub end: OffsetDateTime,
    pub dark: Vec<Span>,
    /// Where the Target is at or above the usable altitude: the criteria's
    /// minimum or the site's obstruction floor, whichever is higher.
    pub above: Vec<Span>,
    /// Where the Target is above the site's obstruction floor: its rise and
    /// set, whatever the criteria's minimum (FR-044).
    pub visible: Vec<Span>,
    pub moon_allowed: Vec<Span>,
    /// The intersection of `dark`, `above` and `moon_allowed`, before rounding.
    pub windows: Vec<Span>,
}

/// Check that `name` is a canonical IANA zone name in the bundled database.
///
/// # Errors
/// `InvalidInput` naming `timeZone` for an unknown or non-canonical name.
pub fn validate_time_zone(name: &str) -> Result<(), LibraryError> {
    zone(name).map(drop).map_err(|error| error.within_field("timeZone"))
}

/// The night, by its site-local evening date, that holds `instant`.
///
/// # Errors
/// `InvalidInput` if the site's zone is not bundled.
pub fn night_of(instant: OffsetDateTime, site: &ObservingSite) -> Result<Date, LibraryError> {
    let zone = zone(&site.time_zone)?;
    let local = local(&zone, instant)?;
    if local.hour() < 12 {
        local.date().previous_day().ok_or_else(|| out_of_range(instant))
    } else {
        Ok(local.date())
    }
}

/// The Moon criterion a band's Moon-avoidance curve sets on a night whose
/// Moon is `moon_age_days` from full (PLAN-FR-02): its least separation
/// whenever the Moon is up, at the age the Targets list grades bands at.
/// A curve asking no separation is no limit; one asking 180° or more leaves
/// only the Moon below the horizon.
#[must_use]
pub fn curve_criterion(curve: MoonAvoidanceCurve, moon_age_days: f64) -> MoonCriterion {
    separation_criterion(curve.min_separation_deg(moon_age_days))
}

fn separation_criterion(min_separation_deg: f64) -> MoonCriterion {
    if min_separation_deg <= 0.0 {
        MoonCriterion::None
    } else if min_separation_deg >= 180.0 {
        MoonCriterion::BelowHorizon
    } else {
        MoonCriterion::MinSeparation { min_separation_deg }
    }
}

/// Compute the windows of one Target at one site under the effective
/// `criteria` the caller resolved (the query's own `criteria` and `project_id`
/// are resolved by the caller, never read here). Each night's Moon limit is
/// taken from `curves`, each the saved curve of its band (PLAN-FR-02): per
/// night, each curve's criterion at that night's Moon age plans the night as
/// the Targets list grades a band, and the night lists the windows of the
/// curve that leaves the most window time, the band whose clear minutes are
/// the row's Img time. With no curves (a context with no band) no Moon rule
/// applies. The basis keeps `criteria`; the Moon limit each night was planned
/// under comes with the set, one per night, none with no curves, and so do
/// each band's own windows on each night, one [`BandNight`] per curve per
/// night: a band's windows depend on its own curve alone.
///
/// # Errors
/// `InvalidInput` for an invalid query, a query naming another Target or site,
/// an unbundled zone or an invalid site position.
pub fn compute_windows_under(
    target: &TargetRecord,
    site: &ObservingSite,
    query: &WindowQuery,
    criteria: &EffectivePlanCriteria,
    curves: &[(Band, MoonAvoidanceCurve)],
) -> Result<(WindowSet, Vec<NightMoonLimit>, Vec<BandNight>), LibraryError> {
    compute_with(
        target,
        site,
        query,
        criteria.values.with_moon(MoonCriterion::None),
        criteria,
        curves,
    )
}

/// The fixed-criterion calculator (contract v4.1, Reminders): the windows of
/// one Target under a flat [`PlanCriteria`] whose Moon criterion plans every
/// night, with no curves. Only a reminder stored before D-W175 is planned
/// this way; the basis names the flat values under the seed Moon curves at
/// library revision 0, so it never matches a curves subscription.
///
/// # Errors
/// As [`compute_windows_under`].
pub fn compute_windows_fixed(
    target: &TargetRecord,
    site: &ObservingSite,
    query: &WindowQuery,
    criteria: &PlanCriteria,
) -> Result<WindowSet, LibraryError> {
    criteria.validate()?;
    compute_with(target, site, query, *criteria, &fixed_basis(criteria), &[]).map(|(set, ..)| set)
}

/// The basis a fixed-criterion window set names: the flat values under the
/// seed Moon curves at library revision 0. It is never shown to a client.
#[must_use]
pub fn fixed_basis(criteria: &PlanCriteria) -> EffectivePlanCriteria {
    EffectivePlanCriteria::library(&LibraryPlanCriteria {
        criteria: PlanCriteriaValues {
            min_altitude_deg: criteria.min_altitude_deg,
            darkness: criteria.darkness,
            moon: MoonAvoidance::SPEC_047,
            min_duration_minutes: criteria.min_duration_minutes,
        },
        revision: 0,
    })
}

fn compute_with(
    target: &TargetRecord,
    site: &ObservingSite,
    query: &WindowQuery,
    flat: PlanCriteria,
    criteria: &EffectivePlanCriteria,
    curves: &[(Band, MoonAvoidanceCurve)],
) -> Result<(WindowSet, Vec<NightMoonLimit>, Vec<BandNight>), LibraryError> {
    query.validate()?;
    if query.target_id != target.candidate.id || query.site_id != site.id {
        return Err(LibraryError::InvalidInput(format!(
            "window query names target {} at site {}, not target {} at site {}",
            query.target_id, query.site_id, target.candidate.id, site.id
        )));
    }
    let zone = zone(&site.time_zone)?;
    let basis = WindowBasis {
        target_id: target.candidate.id,
        target_revision: target.decision_revision,
        designation: target.candidate.designation.clone(),
        site: site.basis(),
        time_zone: site.time_zone.clone(),
        criteria: *criteria,
        method: METHOD.into(),
    };
    let position = match position(target) {
        Ok(position) => position,
        Err(reason) => {
            return Ok((
                WindowSet {
                    basis,
                    nights: Vec::new(),
                    unavailable_reason: Some(reason),
                    moon_limits: Vec::new(),
                },
                Vec::new(),
                Vec::new(),
            ))
        }
    };
    let sky = Sky {
        position,
        location: location(site)?,
        criteria: flat,
        floor_deg: site.obstruction_floor_deg,
    };
    let mut nights = Vec::new();
    let mut limits = Vec::new();
    let mut bands = Vec::new();
    let mut night = query.first_night;
    for index in 0..query.nights {
        if index > 0 {
            night = night.next_day().ok_or_else(|| out_of_range(night))?;
        }
        let plan = if curves.is_empty() {
            plan_night(&sky, &zone, target, site, &sky.night(&zone, night)?)?
        } else {
            let (limit, plan, banded) = best_curve_night(&sky, &zone, target, site, night, curves)?;
            limits.push(limit);
            bands.extend(banded);
            plan
        };
        nights.push(plan);
    }
    let moon_limits = limits.clone();
    Ok((WindowSet { basis, nights, unavailable_reason: None, moon_limits }, limits, bands))
}

/// The Moon limit of each of `curves`' bands on the context's night, in
/// `curves` order: the band's saved curve at the night's Moon age. It depends
/// on nothing else, so every reply reporting limits (Targets, Tonight, the
/// calendar, Project planning) takes them from here.
#[must_use]
pub fn night_moon_limits(
    context: &NightContext,
    curves: &[(Band, MoonAvoidanceCurve)],
) -> Vec<NightMoonLimit> {
    let age = context.moon_age_days();
    curves
        .iter()
        .map(|(band, curve)| NightMoonLimit {
            night: context.night(),
            band: *band,
            moon: curve_criterion(*curve, age),
        })
        .collect()
}

/// [`night_moon_limits`] for each of `nights` nights from `first_night` at
/// `site`, in night then `curves` order.
///
/// # Errors
/// `InvalidInput` for invalid criteria, an unbundled zone, an invalid site
/// position or a night outside the supported calendar.
pub fn moon_limits_over(
    site: &ObservingSite,
    first_night: Date,
    nights: u32,
    criteria: &PlanCriteria,
    curves: &[(Band, MoonAvoidanceCurve)],
) -> Result<Vec<NightMoonLimit>, LibraryError> {
    let mut limits = Vec::new();
    let mut night = first_night;
    for index in 0..nights {
        if index > 0 {
            night = night.next_day().ok_or_else(|| out_of_range(night))?;
        }
        limits.extend(night_moon_limits(&NightContext::new(site, night, criteria)?, curves));
    }
    Ok(limits)
}

/// The night's plan under the curve, of `curves`, that leaves the most
/// window minutes, with that curve's band and criterion; the first such
/// curve on a tie. Each curve's own windows come with it, in `curves` order.
fn best_curve_night(
    sky: &Sky,
    zone: &TimeZone,
    target: &TargetRecord,
    site: &ObservingSite,
    night: Date,
    curves: &[(Band, MoonAvoidanceCurve)],
) -> Result<(NightMoonLimit, NightPlan, Vec<BandNight>), LibraryError> {
    let context = NightContext::of(zone.clone(), sky.location, sky.criteria, sky.floor_deg, night)?;
    let age = context.moon_age_days();
    let mut best: Option<(u32, NightMoonLimit, NightPlan)> = None;
    let mut tried: Vec<(MoonCriterion, NightPlan, u32)> = Vec::new();
    let mut bands = Vec::with_capacity(curves.len());
    let longest = |plan: &NightPlan| plan.windows.iter().map(|w| w.duration_minutes).max();
    let free_sky =
        Sky { criteria: PlanCriteria { moon: MoonCriterion::None, ..sky.criteria }, ..*sky };
    let free = longest(&plan_night(&free_sky, zone, target, site, &free_sky.spans(&context))?);
    for (band, curve) in curves {
        let moon = curve_criterion(*curve, age);
        let (plan, total) =
            if let Some((_, plan, total)) = tried.iter().find(|(known, ..)| *known == moon) {
                (plan.clone(), *total)
            } else {
                let banded = Sky { criteria: PlanCriteria { moon, ..sky.criteria }, ..*sky };
                let plan = plan_night(&banded, zone, target, site, &banded.spans(&context))?;
                let total: u32 = plan.windows.iter().map(|window| window.duration_minutes).sum();
                tried.push((moon, plan.clone(), total));
                if best.as_ref().is_none_or(|(most, _, _)| total > *most) {
                    best = Some((total, NightMoonLimit { night, band: *band, moon }, plan.clone()));
                }
                (plan, total)
            };
        bands.push(BandNight {
            night,
            band: *band,
            moon,
            grade: crate::goal_grades::band_grade(longest(&plan), free),
            windows: plan.windows,
            clear_minutes: total,
        });
    }
    best.map(|(_, limit, plan)| (limit, plan, bands))
        .ok_or_else(|| LibraryError::InvalidInput("no Moon-avoidance curve".into()))
}

/// The unrounded intervals of one night, for qualification against an
/// independent reference.
///
/// # Errors
/// `InvalidInput` for invalid criteria, a Target without `icrs` coordinates,
/// an unbundled zone or an invalid site position.
pub fn night_spans(
    target: &TargetRecord,
    site: &ObservingSite,
    night: Date,
    criteria: &PlanCriteria,
) -> Result<NightSpans, LibraryError> {
    criteria.validate()?;
    let position = position(target).map_err(|reason| {
        LibraryError::InvalidInput(format!(
            "target {} has no usable position: {reason:?}",
            target.candidate.id
        ))
    })?;
    let sky = Sky {
        position,
        location: location(site)?,
        criteria: *criteria,
        floor_deg: site.obstruction_floor_deg,
    };
    sky.night(&zone(&site.time_zone)?, night)
}

/// The Moon and the darkness window of one night at one site, the darkness
/// at `level`. Moon rise and set are the first topocentric horizon crossings
/// between the night's local noons; illumination and phase are taken at the
/// night's midpoint. Instants are rounded to whole seconds.
///
/// # Errors
/// `InvalidInput` for an unbundled zone, an invalid site position or a night
/// outside the supported calendar.
pub fn night_sky(
    site: &ObservingSite,
    night: Date,
    level: Darkness,
) -> Result<NightSky, LibraryError> {
    let zone = zone(&site.time_zone)?;
    let location = location(site)?;
    let bounds = night_bounds(&zone, night)?;
    let probes = probes(bounds);
    let dark = dark_spans(level, &probes, bounds, &location);
    // The Moon's own rise and set are almanac-style: upper limb with refraction.
    let up = moon_up_spans(&probes, bounds, &location, MOON_RISE_SET_DEG);
    let rise = up.iter().map(|span| span.start).find(|at| *at > bounds.start);
    let set = up.iter().map(|span| span.end).find(|at| *at < bounds.end);
    let middle = bounds.start + (bounds.end - bounds.start) / 2;
    let darkness = match (dark.first(), dark.last()) {
        (Some(first), Some(last)) => {
            let (start, end) = (whole_second(first.start), whole_second(last.end));
            Some(DarknessWindow {
                start_utc: start,
                end_utc: end,
                start_local: local(&zone, start)?,
                end_local: local(&zone, end)?,
            })
        }
        _ => None,
    };
    Ok(NightSky {
        night,
        site: site.basis(),
        time_zone: site.time_zone.clone(),
        level,
        moon: NightMoon {
            illumination: moon_illumination(middle),
            phase: moon_phase(middle),
            age_days: moon_phase_angle(middle).degrees() / 180.0 * HALF_SYNODIC_DAYS,
            rise_utc: rise.map(whole_second),
            set_utc: set.map(whole_second),
        },
        darkness,
        method: METHOD.into(),
    })
}

/// The named phase: eight sectors of 45 degrees of Sun-Moon elongation
/// (180 degrees minus the phase angle), waxing while the illuminated fraction
/// grows.
fn moon_phase(at: OffsetDateTime) -> MoonPhase {
    let elongation = 180.0 - moon_phase_angle(at).degrees();
    let waxing = moon_illumination(at + Duration::HOUR) > moon_illumination(at);
    if elongation < 22.5 {
        MoonPhase::New
    } else if elongation >= 157.5 {
        MoonPhase::Full
    } else if elongation < 67.5 {
        if waxing {
            MoonPhase::WaxingCrescent
        } else {
            MoonPhase::WaningCrescent
        }
    } else if elongation < 112.5 {
        if waxing {
            MoonPhase::FirstQuarter
        } else {
            MoonPhase::LastQuarter
        }
    } else if waxing {
        MoonPhase::WaxingGibbous
    } else {
        MoonPhase::WaningGibbous
    }
}

/// `at` rounded to the nearest whole second.
fn whole_second(at: OffsetDateTime) -> OffsetDateTime {
    let floor = at - Duration::nanoseconds(i64::from(at.nanosecond()));
    if at.nanosecond() >= 500_000_000 {
        floor + Duration::SECOND
    } else {
        floor
    }
}

// ---------------------------------------------------------------------------
// Inputs
// ---------------------------------------------------------------------------

fn zone(name: &str) -> Result<TimeZone, LibraryError> {
    let invalid = || {
        LibraryError::InvalidInput(format!(
            "timeZone {name:?} is not an IANA name in the bundled time-zone database"
        ))
    };
    let zone = ZONES.get(name).map_err(|_| invalid())?;
    match zone.iana_name() {
        Some(canonical) if canonical == name && !zone.is_unknown() => Ok(zone),
        Some(canonical) if !zone.is_unknown() => Err(LibraryError::InvalidInput(format!(
            "timeZone {name:?} is not canonical; the bundled database names it {canonical:?}"
        ))),
        _ => Err(invalid()),
    }
}

fn position(target: &TargetRecord) -> Result<Equatorial, WindowUnavailableReason> {
    let coordinates = target
        .candidate
        .coordinates
        .as_ref()
        .ok_or(WindowUnavailableReason::TargetCoordinatesUnknown)?;
    if !coordinates.frame.eq_ignore_ascii_case("icrs") {
        return Err(WindowUnavailableReason::UnsupportedCoordinateFrame);
    }
    // ICRS and J2000 differ by milliarcseconds, far below the window resolution.
    Equatorial::j2000(
        Angle::from_degrees(coordinates.ra_deg),
        Angle::from_degrees(coordinates.dec_deg),
    )
    .map_err(|_| WindowUnavailableReason::TargetCoordinatesUnknown)
}

/// Why `target` has no usable position for windows; `None` when it has one.
#[must_use]
pub fn position_unavailable(target: &TargetRecord) -> Option<WindowUnavailableReason> {
    position(target).err()
}

/// `target`'s separation from the Moon at `at` seen from `site`, in degrees;
/// `None` when the Target has no usable position.
///
/// # Errors
/// `InvalidInput` for an invalid site position.
pub fn moon_separation_deg(
    target: &TargetRecord,
    site: &ObservingSite,
    at: OffsetDateTime,
) -> Result<Option<f64>, LibraryError> {
    let Ok(position) = position(target) else { return Ok(None) };
    Ok(Some(lunar_separation(position, at, &location(site)?).degrees()))
}

fn location(site: &ObservingSite) -> Result<Location, LibraryError> {
    // Elevation only moves the topocentric Moon by meters of parallax; an
    // unknown elevation computes at sea level.
    Location::new(
        Angle::from_degrees(site.latitude_deg),
        Angle::from_degrees(site.longitude_deg),
        site.elevation_m.unwrap_or(0.0),
    )
    .map_err(|error| LibraryError::InvalidInput(format!("site {} position: {error}", site.id)))
}

fn out_of_range(near: impl std::fmt::Display) -> LibraryError {
    LibraryError::InvalidInput(format!("night near {near} is outside the supported calendar"))
}

// ---------------------------------------------------------------------------
// Time zones
// ---------------------------------------------------------------------------

fn offset_at(zone: &TimeZone, instant: OffsetDateTime) -> Result<UtcOffset, LibraryError> {
    let stamp = jiff::Timestamp::from_second(instant.unix_timestamp())
        .map_err(|_| out_of_range(instant))?;
    UtcOffset::from_whole_seconds(zone.to_offset(stamp).seconds())
        .map_err(|_| out_of_range(instant))
}

fn local(zone: &TimeZone, instant: OffsetDateTime) -> Result<OffsetDateTime, LibraryError> {
    Ok(instant.to_offset(offset_at(zone, instant)?))
}

/// Local noon of `date` in `zone`, in UTC.
fn local_noon(zone: &TimeZone, date: Date) -> Result<OffsetDateTime, LibraryError> {
    let fail = || out_of_range(date);
    let civil = jiff::civil::date(
        i16::try_from(date.year()).map_err(|_| fail())?,
        i8::try_from(u8::from(date.month())).map_err(|_| fail())?,
        i8::try_from(date.day()).map_err(|_| fail())?,
    )
    .at(12, 0, 0, 0);
    let zoned = zone.to_zoned(civil).map_err(|_| fail())?;
    OffsetDateTime::from_unix_timestamp(zoned.timestamp().as_second()).map_err(|_| fail())
}

// ---------------------------------------------------------------------------
// One night
// ---------------------------------------------------------------------------

/// The Target-independent intervals of one night at one site under one set
/// of criteria: the night's bounds, its dark interval and where the Moon is
/// up, above the site's obstruction floor (FR-044). Every Target of a Targets list page shares one, so each listed window
/// comes from the same computation as [`compute_windows_under`].
#[derive(Clone)]
pub struct NightContext {
    zone: TimeZone,
    location: Location,
    criteria: PlanCriteria,
    /// The site's obstruction floor, which bounds Moon-up and visibility.
    floor_deg: f64,
    night: Date,
    bounds: Span,
    probes: [OffsetDateTime; 3],
    dark: Vec<Span>,
    moon_up: Vec<Span>,
    moon_down: Vec<Span>,
}

impl NightContext {
    /// The context of `night` at `site` under `criteria`.
    ///
    /// # Errors
    /// `InvalidInput` for invalid criteria, an unbundled zone, an invalid site
    /// position or a night outside the supported calendar.
    pub fn new(
        site: &ObservingSite,
        night: Date,
        criteria: &PlanCriteria,
    ) -> Result<Self, LibraryError> {
        criteria.validate()?;
        Self::of(
            zone(&site.time_zone)?,
            location(site)?,
            *criteria,
            site.obstruction_floor_deg,
            night,
        )
    }

    fn of(
        zone: TimeZone,
        location: Location,
        criteria: PlanCriteria,
        floor_deg: f64,
        night: Date,
    ) -> Result<Self, LibraryError> {
        let bounds = night_bounds(&zone, night)?;
        let probes = probes(bounds);
        let dark = dark_spans(criteria.darkness, &probes, bounds, &location);
        let moon_up = moon_up_spans(&probes, bounds, &location, floor_deg);
        let moon_down = complement(&moon_up, bounds);
        Ok(Self {
            zone,
            location,
            criteria,
            floor_deg,
            night,
            bounds,
            probes,
            dark,
            moon_up,
            moon_down,
        })
    }

    /// The night, by its site-local evening date.
    #[must_use]
    pub const fn night(&self) -> Date {
        self.night
    }

    /// The night's midpoint, where the Moon's illumination and phase and
    /// every Target's lunar separation are taken.
    #[must_use]
    pub fn middle(&self) -> OffsetDateTime {
        self.bounds.start + (self.bounds.end - self.bounds.start) / 2
    }

    /// Days from full Moon at the night's midpoint: 0 at full, about 14.77 at
    /// new, from the Moon's phase angle.
    #[must_use]
    pub fn moon_age_days(&self) -> f64 {
        moon_phase_angle(self.middle()).degrees() / 180.0 * HALF_SYNODIC_DAYS
    }

    /// Seconds of darkness at the criteria's level, each dark interval's
    /// bounds rounded to whole seconds as [`night_sky`]'s darkness window
    /// rounds them.
    #[must_use]
    pub fn dark_seconds(&self) -> u32 {
        let total: i64 = self
            .dark
            .iter()
            .map(|span| (whole_second(span.end) - whole_second(span.start)).whole_seconds())
            .sum();
        u32::try_from(total).unwrap_or(u32::MAX)
    }

    /// The night's bounds: local noon of its date to the next local noon.
    #[must_use]
    pub const fn bounds(&self) -> Span {
        self.bounds
    }

    /// The [`ALTITUDE_SAMPLES`] instants a Target's altitude is sampled at,
    /// evenly spaced from the night's start to its end, both included.
    fn sample_instants(&self) -> impl Iterator<Item = OffsetDateTime> + '_ {
        // The count is a small constant, so the casts are exact.
        #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
        let last = (ALTITUDE_SAMPLES - 1) as i32;
        let length = self.bounds.end - self.bounds.start;
        (0..=last).map(move |index| self.bounds.start + length * index / last)
    }

    /// This night under the same criteria with Moon limit `moon`: the night's
    /// bounds, darkness and Moon intervals do not depend on it, so they are
    /// reused.
    #[must_use]
    pub fn with_moon(&self, moon: MoonCriterion) -> Self {
        Self { criteria: PlanCriteria { moon, ..self.criteria }, ..self.clone() }
    }
}

/// Half a mean synodic month, in days.
const HALF_SYNODIC_DAYS: f64 = 29.530_589 / 2.0;

/// Days ahead [`target_night`] searches for the next opposition.
const OPPOSITION_SCAN_DAYS: u16 = 366;

/// One Target's values for one night (PLAN-TGT-FR-04/05): its windows,
/// exactly as [`compute_windows_under`] lists them for that night, and the Targets
/// list columns computed from the same intervals.
#[derive(Clone, Debug, PartialEq)]
pub struct TargetNight {
    pub plan: NightPlan,
    /// The total of `plan`'s windows.
    pub img_time_minutes: u32,
    /// Why `img_time_minutes` is zero; absent when it is not.
    pub img_time_zero_reason: Option<ImgTimeZeroReason>,
    /// Peak geometric altitude within the night's dark interval; absent on a
    /// night that is never dark under the criteria.
    pub peak_dark_altitude_deg: Option<f64>,
    /// Topocentric separation from the Moon at the night's midpoint.
    pub lunar_separation_deg: f64,
    /// The first night, from this one, the Sun is opposite the Target in right
    /// ascension, to the day within the next year.
    pub next_opposition: Date,
    /// Geometric altitude at the context's [`ALTITUDE_SAMPLES`] instants,
    /// evenly spaced over the night (PLAN-TGT-FR-04's sparkline).
    pub altitude_samples_deg: Vec<f64>,
}

/// One Target's [`TargetNight`] over a shared night context.
///
/// # Errors
/// `Ok(Err(reason))` for a Target without a usable position, which never
/// becomes a zero position; `InvalidInput` for a night outside the supported
/// calendar.
pub fn target_night(
    context: &NightContext,
    target: &TargetRecord,
    site: &ObservingSite,
) -> Result<Result<TargetNight, WindowUnavailableReason>, LibraryError> {
    let (sky, spans, plan) = match planned(context, target, site)? {
        Ok(planned) => planned,
        Err(reason) => return Ok(Err(reason)),
    };
    let img_time_minutes = plan.windows.iter().map(|window| window.duration_minutes).sum();
    let peak_dark_altitude_deg = spans
        .dark
        .iter()
        .map(|span| sky.peak_altitude(span.start, span.end))
        .max_by(f64::total_cmp);
    let img_time_zero_reason =
        (img_time_minutes == 0).then(|| zero_reason(&spans, context.criteria.min_duration_minutes));
    Ok(Ok(TargetNight {
        plan,
        img_time_minutes,
        img_time_zero_reason,
        peak_dark_altitude_deg,
        lunar_separation_deg: lunar_separation(sky.position, context.middle(), &context.location)
            .degrees(),
        next_opposition: next_opposition(sky.position, context)?,
        altitude_samples_deg: context.sample_instants().map(|at| sky.altitude(at)).collect(),
    }))
}

/// The minutes of `windows` while the Moon is up, above the site's
/// obstruction floor, then while it is below, over the context's night.
#[must_use]
pub fn moon_split_minutes(context: &NightContext, windows: &[ObservingWindow]) -> (u32, u32) {
    let spans: Vec<Span> = windows
        .iter()
        .map(|window| Span { start: window.start_utc, end: window.end_utc })
        .collect();
    (
        whole_minutes(&intersect(&spans, &context.moon_up)),
        whole_minutes(&intersect(&spans, &context.moon_down)),
    )
}

/// One Target's windows of the context's night, exactly as
/// [`compute_windows_under`] lists them for that night and criteria, without the
/// Targets list's other values.
///
/// # Errors
/// As [`target_night`].
pub fn night_windows(
    context: &NightContext,
    target: &TargetRecord,
    site: &ObservingSite,
) -> Result<Result<Vec<ObservingWindow>, WindowUnavailableReason>, LibraryError> {
    Ok(planned(context, target, site)?.map(|(_, _, plan)| plan.windows))
}

/// The Sky, intervals and plan of one Target over a shared night context;
/// `Ok(Err(reason))` without a usable position.
fn planned(
    context: &NightContext,
    target: &TargetRecord,
    site: &ObservingSite,
) -> Result<Result<(Sky, NightSpans, NightPlan), WindowUnavailableReason>, LibraryError> {
    let position = match position(target) {
        Ok(position) => position,
        Err(reason) => return Ok(Err(reason)),
    };
    let sky = Sky {
        position,
        location: context.location,
        criteria: context.criteria,
        floor_deg: context.floor_deg,
    };
    let spans = sky.spans(context);
    let plan = plan_night(&sky, &context.zone, target, site, &spans)?;
    Ok(Ok((sky, spans, plan)))
}

/// What keeps a night with no window empty: no darkness, the Target never
/// above the altitude in darkness, else the Moon; each judged by whether its
/// own intervals reach the minimum duration.
fn zero_reason(spans: &NightSpans, min_minutes: u32) -> ImgTimeZeroReason {
    let longest = |spans: &[Span]| {
        spans.iter().map(|span| (span.end - span.start).whole_minutes()).max().unwrap_or(0)
    };
    let minimum = i64::from(min_minutes);
    if longest(&spans.dark) < minimum {
        ImgTimeZeroReason::Darkness
    } else if longest(&intersect(&spans.dark, &spans.above)) < minimum {
        ImgTimeZeroReason::Altitude
    } else {
        ImgTimeZeroReason::Moon
    }
}

fn whole_minutes(spans: &[Span]) -> u32 {
    let total: i64 = spans.iter().map(|span| (span.end - span.start).whole_minutes()).sum();
    u32::try_from(total).unwrap_or(u32::MAX)
}

/// The day, from the context's night, whose midpoint Sun is closest to
/// opposite `position` in right ascension.
fn next_opposition(position: Equatorial, context: &NightContext) -> Result<Date, LibraryError> {
    let table = sun_ra_j2000_table(context.middle());
    let best = opposition_day(position.ra().degrees(), &table);
    context
        .night
        .checked_add(Duration::days(i64::from(best)))
        .ok_or_else(|| out_of_range(context.night))
}

/// The Sun's right ascension in degrees, in the J2000 frame, for each day
/// offset `0..=OPPOSITION_SCAN_DAYS` from `from`. `sun_position` is of date,
/// so each position is precessed back: a J2000 target compares against the
/// Sun in the same frame.
#[must_use]
pub fn sun_ra_j2000_table(from: OffsetDateTime) -> Vec<f64> {
    (0..=OPPOSITION_SCAN_DAYS)
        .map(|day| {
            let sun = sun_position(from + Duration::days(i64::from(day)));
            precess(sun, Epoch::J2000).ra().degrees()
        })
        .collect()
}

/// The day offset in `sun_table` (from [`sun_ra_j2000_table`]) whose Sun is
/// closest to opposite a target at `ra_j2000_deg`, J2000. Shortcut: whole-day
/// resolution; bisect the transit difference for hours.
#[must_use]
pub fn opposition_day(ra_j2000_deg: f64, sun_table: &[f64]) -> u32 {
    let opposite = Angle::from_degrees(ra_j2000_deg + 180.0).normalized_0_360();
    sun_table
        .iter()
        .enumerate()
        .map(|(day, sun)| {
            let gap = circular_distance(Angle::from_degrees(*sun), opposite).degrees().abs();
            (u32::try_from(day).unwrap_or(u32::MAX), gap)
        })
        .min_by(|(_, a), (_, b)| a.total_cmp(b))
        .map_or(0, |(day, _)| day)
}

struct Sky {
    position: Equatorial,
    location: Location,
    criteria: PlanCriteria,
    /// The site's obstruction floor: it bounds visibility and Moon-up, and no
    /// usable minute is below it, whatever the criteria's minimum (FR-044).
    floor_deg: f64,
}

impl Sky {
    /// The altitude a usable minute must reach: the criteria's minimum or
    /// the site's obstruction floor, whichever is higher.
    fn usable_altitude_deg(&self) -> f64 {
        self.criteria.min_altitude_deg.max(self.floor_deg)
    }

    fn night(&self, zone: &TimeZone, night: Date) -> Result<NightSpans, LibraryError> {
        let context =
            NightContext::of(zone.clone(), self.location, self.criteria, self.floor_deg, night)?;
        Ok(self.spans(&context))
    }

    /// The night's intervals for this Target over the Target-independent ones
    /// of `context`, which shares this Sky's site and criteria.
    fn spans(&self, context: &NightContext) -> NightSpans {
        let bounds = context.bounds;
        let above_at = |degrees: f64| {
            let threshold = Angle::from_degrees(degrees);
            merge(context.probes.iter().map(|near| {
                crossing_span(
                    altitude_crossings(self.position, threshold, *near, &self.location),
                    bounds,
                )
            }))
        };
        let visible = above_at(self.floor_deg);
        let above = above_at(self.usable_altitude_deg());
        let moon_allowed = match self.criteria.moon {
            MoonCriterion::None => vec![bounds],
            MoonCriterion::BelowHorizon => context.moon_down.clone(),
            MoonCriterion::MinSeparation { min_separation_deg } => {
                let apart = self.separated(bounds, min_separation_deg);
                union(&context.moon_down, &apart)
            }
        };
        let windows = intersect(&intersect(&context.dark, &above), &moon_allowed);
        NightSpans {
            night: context.night,
            start: bounds.start,
            end: bounds.end,
            dark: context.dark.clone(),
            above,
            visible,
            moon_allowed,
            windows,
        }
    }

    /// Where the topocentric separation is at least `limit` degrees.
    fn separated(&self, bounds: Span, limit: f64) -> Vec<Span> {
        let apart = |at: OffsetDateTime| {
            lunar_separation(self.position, at, &self.location).degrees() >= limit
        };
        let mut spans = Vec::new();
        let mut open = apart(bounds.start).then_some(bounds.start);
        let mut previous = bounds.start;
        while previous < bounds.end {
            let next = (previous + SEPARATION_STEP).min(bounds.end);
            let inside = apart(next);
            if inside != open.is_some() {
                let edge = bisect(previous, next, &apart, !inside);
                match open.take() {
                    Some(from) => spans.push(Span { start: from, end: edge }),
                    None => open = Some(edge),
                }
            }
            previous = next;
        }
        if let Some(from) = open {
            spans.push(Span { start: from, end: bounds.end });
        }
        spans.retain(|span| span.end > span.start);
        spans
    }

    /// Whether one instant meets every criterion under the same primitives.
    fn meets(&self, at: OffsetDateTime) -> bool {
        let altitude = alt_az(self.position, at, &self.location).altitude.degrees();
        if altitude < self.usable_altitude_deg() {
            return false;
        }
        let sun = alt_az(sun_position(at), at, &self.location).altitude.degrees();
        if sun >= self.criteria.darkness.sun_altitude_deg() {
            return false;
        }
        let moon_up = || {
            alt_az(moon_position_topocentric(at, &self.location), at, &self.location)
                .altitude
                .degrees()
                >= self.floor_deg
        };
        match self.criteria.moon {
            MoonCriterion::None => true,
            MoonCriterion::BelowHorizon => !moon_up(),
            MoonCriterion::MinSeparation { min_separation_deg } => {
                !moon_up()
                    || lunar_separation(self.position, at, &self.location).degrees()
                        >= min_separation_deg
            }
        }
    }

    /// The highest altitude within `start..=end`: the boundaries, and the
    /// transit nearest the middle when it falls inside. Any transit inside a
    /// window shorter than a sidereal day is the one nearest its middle.
    fn peak_altitude(&self, start: OffsetDateTime, end: OffsetDateTime) -> f64 {
        let altitude = |at| self.altitude(at);
        let culmination = transit(self.position, start + (end - start) / 2, &self.location);
        let edges = altitude(start).max(altitude(end));
        if start < culmination && culmination < end {
            edges.max(altitude(culmination))
        } else {
            edges
        }
    }

    /// The Target's geometric altitude at `at`.
    fn altitude(&self, at: OffsetDateTime) -> f64 {
        alt_az(self.position, at, &self.location).altitude.degrees()
    }
}

/// The night's local noons, in UTC.
fn night_bounds(zone: &TimeZone, night: Date) -> Result<Span, LibraryError> {
    let start = local_noon(zone, night)?;
    let next = night.next_day().ok_or_else(|| out_of_range(start))?;
    Ok(Span { start, end: local_noon(zone, next)? })
}

/// The instants every crossing primitive is queried at: the night's start,
/// middle and end.
fn probes(bounds: Span) -> [OffsetDateTime; 3] {
    [bounds.start, bounds.start + (bounds.end - bounds.start) / 2, bounds.end]
}

/// Where the Sun is below the `level` limit within the night.
fn dark_spans(
    level: Darkness,
    probes: &[OffsetDateTime],
    bounds: Span,
    location: &Location,
) -> Vec<Span> {
    let kind = match level {
        Darkness::Civil => Twilight::Civil,
        Darkness::Nautical => Twilight::Nautical,
        Darkness::Astronomical => Twilight::Astronomical,
    };
    merge(probes.iter().map(|near| match twilight(kind, *near, location) {
        TwilightOutcome::Night { dusk, dawn } => clip(Span { start: dusk, end: dawn }, bounds),
        TwilightOutcome::AlwaysDark => Some(bounds),
        TwilightOutcome::NeverDark => None,
    }))
}

/// Where the topocentric Moon's center is at or above `horizon_deg`, the
/// geometric horizon or a site's obstruction floor, within the night.
fn moon_up_spans(
    probes: &[OffsetDateTime],
    bounds: Span,
    location: &Location,
    horizon_deg: f64,
) -> Vec<Span> {
    let horizon = Angle::from_degrees(horizon_deg);
    merge(probes.iter().map(|near| crossing_span(moon_crossings(horizon, *near, location), bounds)))
}

/// The instant within `(low, high]` where `predicate` changes, to one second;
/// `before` is its value at `low`. Returns the first instant past the edge
/// when the span opens, and the last instant before it when the span closes.
fn bisect(
    mut low: OffsetDateTime,
    mut high: OffsetDateTime,
    predicate: &impl Fn(OffsetDateTime) -> bool,
    before: bool,
) -> OffsetDateTime {
    while high - low > BISECTION_RESOLUTION {
        let middle = low + (high - low) / 2;
        if predicate(middle) == before {
            low = middle;
        } else {
            high = middle;
        }
    }
    if before {
        low
    } else {
        high
    }
}

fn plan_night(
    sky: &Sky,
    zone: &TimeZone,
    target: &TargetRecord,
    site: &ObservingSite,
    spans: &NightSpans,
) -> Result<NightPlan, LibraryError> {
    let mut windows = Vec::new();
    for span in &spans.windows {
        let Some((start, end)) = round_inward(sky, *span) else { continue };
        let minutes = u32::try_from((end - start).whole_minutes()).unwrap_or(u32::MAX);
        if minutes < sky.criteria.min_duration_minutes {
            continue;
        }
        windows.push(ObservingWindow {
            key: WindowKey::new(target.candidate.id, site.id, start)?,
            start_utc: start,
            end_utc: end,
            start_local: local(zone, start)?,
            end_local: local(zone, end)?,
            time_zone: site.time_zone.clone(),
            duration_minutes: minutes,
            night: spans.night,
            site_name: site.name.clone(),
            peak_altitude_deg: sky.peak_altitude(start, end),
        });
    }
    let no_window_reason = windows.is_empty().then(|| {
        if spans.dark.is_empty() {
            NoWindowReason::NeverDark
        } else if spans.visible.is_empty() {
            NoWindowReason::TargetNeverAbove
        } else if intersect(&spans.dark, &spans.visible).is_empty() {
            NoWindowReason::NoOverlap
        } else if intersect(&spans.dark, &spans.above).is_empty() {
            // Visible above the floor in darkness, never at the minimum (FR-044).
            NoWindowReason::BelowMinimumAltitude
        } else if spans.windows.is_empty() {
            NoWindowReason::MoonExcluded
        } else {
            NoWindowReason::ShorterThanMinimum
        }
    });
    let visible = !intersect(&spans.dark, &spans.visible).is_empty();
    Ok(NightPlan { night: spans.night, windows, no_window_reason, visible })
}

/// Round a span inward to whole minutes, then step each boundary inward until
/// it meets the criteria under the same primitives, so every listed minute does.
fn round_inward(sky: &Sky, span: Span) -> Option<(OffsetDateTime, OffsetDateTime)> {
    let mut start = floor_minute(span.start);
    if start < span.start {
        start += Duration::MINUTE;
    }
    let mut end = floor_minute(span.end);
    while start <= end && !sky.meets(start) {
        start += Duration::MINUTE;
    }
    while end >= start && !sky.meets(end) {
        end -= Duration::MINUTE;
    }
    (start < end).then_some((start, end))
}

fn floor_minute(at: OffsetDateTime) -> OffsetDateTime {
    at - Duration::seconds(i64::from(at.second()))
        - Duration::nanoseconds(i64::from(at.nanosecond()))
}

// ---------------------------------------------------------------------------
// Interval algebra over sorted, disjoint spans
// ---------------------------------------------------------------------------

fn clip(span: Span, bounds: Span) -> Option<Span> {
    let start = span.start.max(bounds.start);
    let end = span.end.min(bounds.end);
    (end > start).then_some(Span { start, end })
}

fn crossing_span(outcome: CrossingOutcome, bounds: Span) -> Option<Span> {
    match outcome {
        CrossingOutcome::AlwaysAbove => Some(bounds),
        CrossingOutcome::NeverAbove => None,
        CrossingOutcome::Crosses { rise, set } => clip(Span { start: rise, end: set }, bounds),
    }
}

fn merge(spans: impl Iterator<Item = Option<Span>>) -> Vec<Span> {
    let mut spans: Vec<Span> = spans.flatten().collect();
    spans.sort_by_key(|span| span.start);
    let mut merged: Vec<Span> = Vec::with_capacity(spans.len());
    for span in spans {
        match merged.last_mut() {
            Some(last) if span.start <= last.end => last.end = last.end.max(span.end),
            _ => merged.push(span),
        }
    }
    merged
}

fn union(first: &[Span], second: &[Span]) -> Vec<Span> {
    merge(first.iter().chain(second).copied().map(Some))
}

fn intersect(first: &[Span], second: &[Span]) -> Vec<Span> {
    let mut out = Vec::new();
    for a in first {
        for b in second {
            if let Some(span) = clip(*a, *b) {
                out.push(span);
            }
        }
    }
    merge(out.into_iter().map(Some))
}

fn complement(spans: &[Span], bounds: Span) -> Vec<Span> {
    let mut out = Vec::new();
    let mut cursor = bounds.start;
    for span in spans {
        if span.start > cursor {
            out.push(Span { start: cursor, end: span.start });
        }
        cursor = cursor.max(span.end);
    }
    if bounds.end > cursor {
        out.push(Span { start: cursor, end: bounds.end });
    }
    out
}

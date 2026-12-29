// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Tonight (spec 072 PLAN-FR-11, PLAN-AC-11/12, D-W39, D-W63, D-W89) on the
//! [`Library`] facade: Home's Tonight section at the default site under
//! Home's stored criteria ([`Library::home_criteria`]), the one source Home's
//! Tonight and calendar read. It holds every unfinished goal of an open
//! Project graded for tonight under its channel's Moon-avoidance curve
//! ([`crate::goal_grades`]), best first, with when they are next suited, and
//! the best window tonight of every Target in My targets, which are the ★
//! favourites and every subject of an open Project (D-W60), with the night's
//! Moon and darkness window. Every window comes from
//! [`planning::compute_windows_under`] for that one night under the saved
//! Moon-avoidance curves of every band, the computation behind the Plan area
//! with no rig, so it is the Plan area's window for the same site, night and
//! criteria (PV-PLAN-SC-04). A mosaic subject is planned at its subject
//! Target's position. Targets without a window tonight are left out.
//! Read-only.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use time::{Date, OffsetDateTime};
use uuid::Uuid;

use persistence_library::ReadSnapshot;
use platevault_model::MoonPenaltySettings;

use crate::goal_grades::{
    attach_penalty_series, grade_night, next_good_night, open_project_goals, unfinished_goals,
    GoalGrade, HomePlanningUnavailable, NextGoodNight, UnfinishedGoal,
};
use crate::library::{blocking, Library};
use crate::planning::{self, NightContext};
use crate::targets_list::library_band_curves;
use crate::{
    Band, DarknessWindow, EffectivePlanCriteria, GoalProgress, LibraryError, LibraryPlanCriteria,
    MoonAvoidance, MoonAvoidanceCurve, MoonCriterion, MyTargetMarks, NightMoon, NightMoonLimit,
    ObservingSite, ObservingWindow, PlanCriteriaValues, Project, ProjectBadge, Revision,
    RigSelection, SiteBasis, TargetRecord, WindowQuery,
};

time::serde::format_description!(iso_date, Date, "[year]-[month]-[day]");

/// What Home asks Tonight for: for a fixed night, its site-local evening
/// date; absent, the night that holds now at the default site. The criteria
/// are Home's stored ones.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct TonightQuery {
    #[cfg_attr(feature = "wire", specta(type = Option<String>), schemars(with = "Option<String>"))]
    #[serde(default, with = "iso_date::option")]
    pub night: Option<Date>,
}

/// One Target's best window tonight, with why it is in My targets.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct TonightWindow {
    pub target_id: Uuid,
    pub designation: String,
    /// Marked ★.
    pub favourite: bool,
    /// The open Projects that have the Target as a subject, in name order.
    pub projects: Vec<ProjectBadge>,
    /// Start, end, peak altitude, duration, site name and time zone, exactly
    /// as the Plan area lists the window.
    pub window: ObservingWindow,
}

/// Home's Tonight section. Without a default site, or on Home when the
/// library's recorded criteria are unreadable, nothing is computed: `night`, `moon`, `darkness` and
/// `nextGoodNight` are absent, `goals` and `windows` are empty and
/// `unavailableReason` names what is missing, the site first; `site` and
/// `timeZone` name the default site when there is one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct Tonight {
    pub site: Option<SiteBasis>,
    pub time_zone: Option<String>,
    #[cfg_attr(feature = "wire", specta(type = Option<String>), schemars(with = "Option<String>"))]
    #[serde(default, with = "iso_date::option")]
    pub night: Option<Date>,
    /// The library criteria, as computed under, every source `library`. When
    /// the recorded criteria are unreadable nothing is computed and these
    /// are the seed's placeholder ([`unreadable_criteria`]).
    #[cfg_attr(feature = "wire", specta(type = platevault_model::plan_criteria_ts::Effective))]
    pub criteria: EffectivePlanCriteria,
    /// Every unfinished goal of an open Project graded for tonight, best
    /// first; the criteria's Moon limit gives way to each band's curve.
    pub goals: Vec<GoalGrade>,
    /// Whether a goal suits tonight and, when none does, the next night
    /// that suits one, no gradable goal, or none in the searched span.
    pub next_good_night: Option<NextGoodNight>,
    /// One per Target with a window tonight, by start, then designation.
    pub windows: Vec<TonightWindow>,
    pub moon: Option<NightMoon>,
    /// Tonight's darkness at the criteria's level; absent on a night that is
    /// never that dark.
    pub darkness: Option<DarknessWindow>,
    /// The Moon limit of each of the seven bands for `night`, in band order;
    /// empty without a night. A goal's grade is under its band's entry.
    pub moon_limits: Vec<NightMoonLimit>,
    pub method: String,
    pub unavailable_reason: Option<HomePlanningUnavailable>,
}

impl Tonight {
    /// Whether the Target has a window tonight: Home's Next rule 3 input
    /// (PRJ-FR-18).
    #[must_use]
    pub fn has_window(&self, target_id: Uuid) -> bool {
        self.windows.iter().any(|window| window.target_id == target_id)
    }
}

impl Library {
    /// Tonight at the default site under Home's stored criteria: every
    /// unfinished goal of an open Project graded for tonight with when they
    /// are next suited, the best window of each Target in My targets that
    /// has one, the Moon and the darkness window. Read-only.
    ///
    /// # Errors
    /// `InvalidInput` for an unbundled zone or a night outside the supported
    /// calendar; `PersistenceFailure` when the catalog or Home's recorded
    /// criteria cannot be read.
    pub async fn tonight(&self, query: &TonightQuery) -> Result<Tonight, LibraryError> {
        // The Projects and every other stored input from one snapshot.
        let mut snapshot = self.catalog().read_snapshot().await?;
        let inputs = tonight_inputs(&mut snapshot).await;
        snapshot.release().await?;
        let moon = self.plan_moon(None, RigSelection::None).await?;
        tonight_from(query, inputs?, moon).await
    }
}

/// Tonight's stored inputs, copied out of one snapshot.
enum TonightInputs {
    Ready(Box<ReadyInputs>),
    Unavailable(HomePlanningUnavailable, Option<ObservingSite>, Box<EffectivePlanCriteria>),
}

struct ReadyInputs {
    site: ObservingSite,
    criteria: EffectivePlanCriteria,
    marks: MyTargetMarks,
    records: Vec<TargetRecord>,
    goals: Vec<UnfinishedGoal>,
    avoidance: MoonAvoidance,
    curves: Vec<(Band, MoonAvoidanceCurve)>,
}

async fn tonight_inputs(snapshot: &mut ReadSnapshot) -> Result<TonightInputs, LibraryError> {
    // The site and criteria first: without a site nothing else is read, so an
    // unreadable Project or Target cannot mask NoSite.
    let (site, criteria) = match home_planning(snapshot).await? {
        HomePlanning::Ready(site, criteria) => (site, criteria),
        HomePlanning::Unavailable(reason, site, criteria) => {
            return Ok(TonightInputs::Unavailable(reason, site, Box::new(criteria)))
        }
    };
    let marks = snapshot.my_target_marks().await?;
    let mut records = Vec::new();
    for id in marks.ids() {
        records.push(snapshot.target(id).await?);
    }
    let projects = open_project_goals(snapshot).await?;
    let projects: Vec<(&Project, &[GoalProgress])> =
        projects.iter().map(|(project, goals)| (project, goals.as_slice())).collect();
    let goals = unfinished_goals(snapshot, &projects).await?;
    // The saved library Moon curves, not the workflow settings' copy: a save
    // of the library criteria writes only the library row.
    let avoidance = snapshot.library_plan_criteria().await?.criteria.moon;
    let curves = library_band_curves(&avoidance);
    Ok(TonightInputs::Ready(Box::new(ReadyInputs {
        site,
        criteria,
        marks,
        records,
        goals,
        avoidance,
        curves,
    })))
}

/// Tonight computed from its stored inputs.
async fn tonight_from(
    query: &TonightQuery,
    inputs: TonightInputs,
    moon: MoonPenaltySettings,
) -> Result<Tonight, LibraryError> {
    let unavailable = |reason, site: Option<&ObservingSite>, criteria| Tonight {
        site: site.map(ObservingSite::basis),
        time_zone: site.map(|site| site.time_zone.clone()),
        night: None,
        criteria,
        goals: Vec::new(),
        next_good_night: None,
        windows: Vec::new(),
        moon: None,
        darkness: None,
        moon_limits: Vec::new(),
        method: planning::METHOD.into(),
        unavailable_reason: Some(reason),
    };
    let (site, criteria, marks, records, goals, avoidance, curves) = match inputs {
        TonightInputs::Ready(ready) => {
            let ReadyInputs { site, criteria, marks, records, goals, avoidance, curves } = *ready;
            (site, criteria, marks, records, goals, avoidance, curves)
        }
        TonightInputs::Unavailable(reason, site, criteria) => {
            return Ok(unavailable(reason, site.as_ref(), *criteria))
        }
    };
    let night = query.night;
    let (night, sky, best, graded, next, moon_limits) = blocking(move || {
        let night = night_at(night, &site)?;
        let flat = criteria.values.with_moon(MoonCriterion::None);
        let sky = planning::night_sky(&site, night, flat.darkness)?;
        let best = best_windows(records, &site, night, &criteria, &curves, &moon)?;
        let context = NightContext::new(&site, night, &flat)?;
        let mut graded: Vec<GoalGrade> = grade_night(&goals, &site, &context, &avoidance)?
            .into_iter()
            .map(|graded| graded.grade)
            .collect();
        attach_penalty_series(&goals, &mut graded, &site, &context)?;
        let next = if graded.iter().any(GoalGrade::suits) {
            NextGoodNight::Tonight
        } else {
            next_good_night(&goals, &site, night, &flat, &avoidance)?
        };
        Ok((night, sky, best, graded, next, planning::night_moon_limits(&context, &curves)))
    })
    .await?;
    let mut windows: Vec<TonightWindow> = best
        .into_iter()
        .map(|(record, window)| {
            let id = record.candidate.id;
            TonightWindow {
                target_id: id,
                designation: record.candidate.designation,
                favourite: marks.favourites.contains(&id),
                projects: marks.badges.get(&id).cloned().unwrap_or_default(),
                window,
            }
        })
        .collect();
    windows.sort_by(|first, second| {
        first
            .window
            .start_utc
            .cmp(&second.window.start_utc)
            .then_with(|| first.designation.cmp(&second.designation))
            .then_with(|| first.target_id.cmp(&second.target_id))
    });
    Ok(Tonight {
        site: Some(sky.site),
        time_zone: Some(sky.time_zone),
        night: Some(night),
        criteria,
        goals: graded,
        next_good_night: Some(next),
        windows,
        moon: Some(sky.moon),
        darkness: sky.darkness,
        moon_limits,
        method: sky.method,
        unavailable_reason: None,
    })
}

impl Library {
    /// Which of `targets` have a window tonight at the default site under
    /// Home's stored criteria: [`Tonight::has_window`] for these Targets
    /// alone, without grading a goal or searching for the next good night.
    /// None without a default site, where Tonight has no window.
    ///
    /// # Errors
    /// As [`Self::tonight`].
    pub(crate) async fn tonight_window_targets(
        &self,
        query: &TonightQuery,
        targets: &BTreeSet<Uuid>,
    ) -> Result<BTreeSet<Uuid>, LibraryError> {
        if targets.is_empty() {
            return Ok(BTreeSet::new());
        }
        let mut snapshot = self.catalog().read_snapshot().await?;
        let inputs = window_target_inputs(&mut snapshot, targets).await;
        snapshot.release().await?;
        let Some((site, criteria, records, curves)) = inputs? else {
            return Ok(BTreeSet::new());
        };
        let night = query.night;
        let moon = self.plan_moon(None, RigSelection::None).await?;
        let best = blocking(move || {
            best_windows(records, &site, night_at(night, &site)?, &criteria, &curves, &moon)
        })
        .await?;
        Ok(best.into_iter().map(|(record, _)| record.candidate.id).collect())
    }
}

/// What [`Library::tonight_window_targets`] reads, from `snapshot`; none
/// without a default site.
async fn window_target_inputs(
    snapshot: &mut ReadSnapshot,
    targets: &BTreeSet<Uuid>,
) -> Result<WindowTargetInputs, LibraryError> {
    let HomePlanning::Ready(site, criteria) = home_planning(snapshot).await? else {
        return Ok(None);
    };
    let mut records = Vec::with_capacity(targets.len());
    for id in targets {
        records.push(snapshot.target(*id).await?);
    }
    let curves = library_band_curves(&snapshot.library_plan_criteria().await?.criteria.moon);
    Ok(Some((site, criteria, records, curves)))
}

type WindowTargetInputs = Option<(
    ObservingSite,
    EffectivePlanCriteria,
    Vec<TargetRecord>,
    Vec<(Band, MoonAvoidanceCurve)>,
)>;

/// The default site and the library criteria Tonight is computed under, or
/// that the site is missing; unreadable criteria are an error.
async fn home_planning(snapshot: &mut ReadSnapshot) -> Result<HomePlanning, LibraryError> {
    // The site before the criteria: with no site, unreadable criteria are
    // never decoded, so NoSite wins.
    let Some(site) = snapshot.default_site().await? else {
        let criteria = match snapshot.effective_plan_criteria(None, None).await {
            Ok(criteria) => criteria,
            Err(_) => {
                unreadable_criteria(snapshot.library_plan_criteria_revision().await.unwrap_or(0))
            }
        };
        return Ok(HomePlanning::Unavailable(HomePlanningUnavailable::NoSite, None, criteria));
    };
    Ok(HomePlanning::Ready(site, snapshot.effective_plan_criteria(None, None).await?))
}

/// What a reply reports as its criteria when the library's recorded criteria
/// are unreadable: the seed at the row's revision, a placeholder. Nothing is planned
/// under it; the reply's `unavailableReason` names the cause.
pub(crate) fn unreadable_criteria(revision: Revision) -> EffectivePlanCriteria {
    EffectivePlanCriteria::library(&LibraryPlanCriteria {
        criteria: PlanCriteriaValues::SEED,
        revision,
    })
}

/// What Tonight is computed under: the default site and the library
/// criteria, or why it has none, with the default site when there is one.
enum HomePlanning {
    Ready(ObservingSite, EffectivePlanCriteria),
    Unavailable(HomePlanningUnavailable, Option<ObservingSite>, EffectivePlanCriteria),
}

/// `night`, or the night that holds now at `site`.
fn night_at(night: Option<Date>, site: &ObservingSite) -> Result<Date, LibraryError> {
    match night {
        Some(night) => Ok(night),
        None => planning::night_of(OffsetDateTime::now_utc(), site),
    }
}

/// Each record's best window of `night`, planned as the Plan area plans it
/// with no rig: under `curves`, the saved curves of every band
/// (PV-PLAN-SC-04, PLAN-FR-02). A record without a usable position or
/// without a window that night is left out.
fn best_windows(
    records: Vec<TargetRecord>,
    site: &ObservingSite,
    night: Date,
    criteria: &EffectivePlanCriteria,
    curves: &[(Band, MoonAvoidanceCurve)],
    moon: &MoonPenaltySettings,
) -> Result<Vec<(TargetRecord, ObservingWindow)>, LibraryError> {
    let mut best = Vec::with_capacity(records.len());
    for record in records {
        let query = WindowQuery {
            target_id: record.candidate.id,
            site_id: site.id,
            first_night: night,
            nights: 1,
            criteria: None,
            project_id: None,
            moon_curves: Some(RigSelection::None),
        };
        let (set, ..) =
            planning::compute_windows_under(&record, site, &query, criteria, curves, Some(moon))?;
        if let Some(window) = set.nights.into_iter().flat_map(|night| night.windows).reduce(better)
        {
            best.push((record, window));
        }
    }
    Ok(best)
}

/// The better of two windows of one night: the longer, then the one with the
/// higher peak altitude, then the earlier.
pub(crate) fn better(first: ObservingWindow, second: ObservingWindow) -> ObservingWindow {
    let order = first
        .duration_minutes
        .cmp(&second.duration_minutes)
        .then_with(|| first.peak_altitude_deg.total_cmp(&second.peak_altitude_deg))
        .then_with(|| second.start_utc.cmp(&first.start_utc));
    if order.is_lt() {
        second
    } else {
        first
    }
}

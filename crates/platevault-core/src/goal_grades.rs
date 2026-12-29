// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Per-goal night grades (spec 072 PLAN-FR-02, PLAN-FR-11, PLAN-FR-12,
//! PLAN-AC-11/14, PLAN-EQ-FR-02; D-W88, D-W89) for Home's Tonight and
//! calendar. Every unfinished integration or frame-count goal of an open
//! Project is graded good, marginal or poor for a night under its channel's
//! Moon-avoidance curve, by the rule of R10-MOON-MODEL.md §3, which
//! PLAN-FR-02 cites:
//!
//! - good: the curve leaves a window, and the longest keeps at least 75% of
//!   the longest window the Moon-free criteria leave;
//! - marginal: the curve leaves a window, but the Moon takes more than a
//!   quarter of that time;
//! - poor: the curve leaves no window.
//!
//! The windows are the Plan area's ([`planning::night_windows`], the
//! computation behind [`planning::compute_windows`]) over one shared night
//! context, with the Moon criterion set to the curve's separation at the
//! night's Moon age ([`planning::curve_criterion`]), the age the Targets
//! list grades its bands at. A channel is graded under the bands it captures
//! on the Project's rigs ([`rig_bands`]): a FILTER value passes the bands of
//! the filters it names, and frames without a FILTER capture R, G and B on a
//! one-shot-colour rig and nothing on a mono one. Of those bands the one that
//! needs the most separation that night grades it. A goal whose channel
//! captures no band, or whose Target has no usable position, is ungraded. A
//! panel group's goal is graded from its subject's window (provisional,
//! PLAN-FR-11). Read-only.

use std::collections::btree_map::Entry;
use std::collections::BTreeMap;

use persistence_library::ReadSnapshot;
use platevault_model::passband::band_passband;
use platevault_model::registry::moon_penalty::{
    MoonPenaltySeries, MoonPenaltyThresholds, MoonSummary,
};
use platevault_model::MoonPenaltySettings;
use serde::{Deserialize, Serialize};
use time::Date;
use uuid::Uuid;

use crate::planning::{self, NightContext};
use crate::project_progress::progress_method;
use crate::rig::{rig_bands, rig_in};
use crate::tonight::better;
use crate::{
    Band, BandGrade, DeadlineProgress, GoalProgress, GoalShortfall, LibraryError, MoonAvoidance,
    MoonCriterion, ObservingSite, ObservingWindow, PlanCriteria, Project, Rig, SubjectDeadline,
    TargetRecord, WindowUnavailableReason,
};

time::serde::format_description!(iso_date, Date, "[year]-[month]-[day]");

/// How many nights after tonight the next good night is searched for: the
/// five weeks Home's calendar spans (PLAN-FR-12). PLAN-FR-11 sets no span.
pub const NEXT_GOOD_NIGHT_SEARCH: u32 = 35;

/// Why Home's Tonight or calendar computes nothing.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum HomePlanningUnavailable {
    /// "Add an observing site in Settings".
    NoSite,
    /// The library's recorded planning criteria are not valid; Home offers
    /// the criteria dialog, whose save replaces them. Never the seed.
    CriteriaUnreadable,
}

/// Why a goal has no grade.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum Ungraded {
    /// The channel captures no band on the Project's rigs: its FILTER value
    /// names no filter on them, or it has none and no rig is one-shot colour.
    NoBand,
    /// The subject Target has no usable position, so it has no window.
    NoPosition { reason: WindowUnavailableReason },
}

/// One unfinished goal graded for one night.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct GoalGrade {
    pub project_id: Uuid,
    pub project_name: String,
    pub goal_id: Uuid,
    pub subject_id: Uuid,
    /// The mosaic panel group of a panel goal.
    pub group_id: Option<Uuid>,
    pub target_id: Uuid,
    pub designation: String,
    /// The goal's trimmed channel; `None` for frames without a FILTER.
    pub channel: Option<String>,
    /// The band whose curve grades the goal; absent when it is ungraded.
    pub band: Option<Band>,
    /// Absent exactly when `ungraded` is set.
    pub grade: Option<BandGrade>,
    pub ungraded: Option<Ungraded>,
    /// The best window under the band's curve, as the Plan area lists it;
    /// absent when the goal is not good or marginal.
    pub window: Option<ObservingWindow>,
    /// The Moon's separation from the Target at the middle of `window`, in
    /// degrees; absent without a window.
    pub moon_separation_deg: Option<f64>,
    /// The subject's deadline seen from the graded night (PRJ-FR-23).
    pub deadline: Option<DeadlineProgress>,
    /// The Moon's multiplier and yield over `window`; present only when the
    /// physics model graded the goal and left a window.
    pub moon: Option<MoonSummary>,
    /// The night's Moon penalty per sample for the goal's band (spec 047 FR-022), the
    /// strip's data; Tonight fills it, the calendar leaves it absent. Absent too
    /// for an ungraded goal.
    pub moon_penalty: Option<MoonPenaltySeries>,
}

impl GoalGrade {
    /// Whether the night suits the goal: good or marginal, as Suitable
    /// filters admits a band (PLAN-TGT-FR-15).
    #[must_use]
    pub fn suits(&self) -> bool {
        matches!(self.grade, Some(BandGrade::Good | BandGrade::Marginal))
    }
}

/// When Tonight's goals are next suited.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum NextGoodNight {
    /// A goal suits tonight.
    Tonight,
    /// No goal can be graded: there is no unfinished goal, or none has a
    /// band and a Target with a usable position.
    NoGradableGoal,
    /// No goal suits tonight; this later night, by its site-local evening
    /// date, is the first that suits one.
    Night {
        #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
        #[serde(with = "iso_date")]
        night: Date,
    },
    /// No goal suits tonight or any of the next `nights` nights.
    NoneWithin { nights: u32 },
}

/// A goal graded for one night, and whether only the Moon keeps it poor:
/// the Moon-free criteria leave a window and the curve leaves none.
pub(crate) struct NightGrade {
    pub(crate) grade: GoalGrade,
    pub(crate) moon_ruled_out: bool,
}

/// An unfinished goal with what grading it needs.
pub(crate) struct UnfinishedGoal {
    project_id: Uuid,
    project_name: String,
    goal_id: Uuid,
    subject_id: Uuid,
    group_id: Option<Uuid>,
    target: TargetRecord,
    channel: Option<String>,
    /// The bands the channel captures on the Project's rigs, in band order.
    bands: Vec<Band>,
    /// Every filter the channel names has its own curve override on
    /// (spec 047 FR-030): the goal is graded by its curves whatever the band
    /// flags say.
    curve_filters: bool,
    /// The Moon settings the goal's Project plans under: the library's with
    /// the Project's override on top (spec 063 FR-044b).
    moon: MoonPenaltySettings,
    deadline: Option<SubjectDeadline>,
}

impl UnfinishedGoal {
    /// Why the goal cannot be graded on any night; `None` when it can.
    fn ungraded(&self) -> Option<Ungraded> {
        if self.bands.is_empty() {
            return Some(Ungraded::NoBand);
        }
        planning::position_unavailable(&self.target).map(|reason| Ungraded::NoPosition { reason })
    }

    fn graded(
        &self,
        night: Date,
        band: Option<Band>,
        grade: Result<BandGrade, Ungraded>,
        window: Option<ObservingWindow>,
        moon: Option<MoonSummary>,
        site: &ObservingSite,
    ) -> Result<GoalGrade, LibraryError> {
        let moon_separation_deg = match &window {
            Some(window) => {
                let middle = window.start_utc + (window.end_utc - window.start_utc) / 2;
                planning::moon_separation_deg(&self.target, site, middle)?
            }
            None => None,
        };
        Ok(GoalGrade {
            project_id: self.project_id,
            project_name: self.project_name.clone(),
            goal_id: self.goal_id,
            subject_id: self.subject_id,
            group_id: self.group_id,
            target_id: self.target.candidate.id,
            designation: self.target.candidate.designation.clone(),
            channel: self.channel.clone(),
            band,
            grade: grade.ok(),
            ungraded: grade.err(),
            window,
            moon_separation_deg,
            deadline: self.deadline.map(|deadline| deadline.progress(night)),
            moon,
            moon_penalty: None,
        })
    }
}

/// Every open Project with its goal progress, in Project name order, read
/// in `snapshot`.
pub(crate) async fn open_project_goals(
    snapshot: &mut ReadSnapshot,
) -> Result<Vec<(Project, Vec<GoalProgress>)>, LibraryError> {
    let method = progress_method();
    let mut projects = Vec::new();
    // Every open Project, not one page: a goal past the first page still
    // counts.
    for id in snapshot.open_project_ids(None).await? {
        let project = snapshot.project(id).await?;
        let goals = snapshot.project_progress_basis(id, &method).await?.goals;
        projects.push((project, goals));
    }
    Ok(projects)
}

/// The unfinished integration or frame-count goals of `projects`, each open
/// Project with its goal progress, in Project, then goal order, with their
/// rigs and Targets read in `snapshot`.
pub(crate) async fn unfinished_goals(
    snapshot: &mut ReadSnapshot,
    projects: &[(&Project, &[GoalProgress])],
) -> Result<Vec<UnfinishedGoal>, LibraryError> {
    let mut rigs: BTreeMap<Uuid, Rig> = BTreeMap::new();
    let mut targets: BTreeMap<Uuid, TargetRecord> = BTreeMap::new();
    let mut goals = Vec::new();
    for (project, project_progress) in projects {
        let moon = snapshot.project_moon_settings(project.id).await?.effective.values;
        for id in &project.rig_ids {
            if let Entry::Vacant(entry) = rigs.entry(*id) {
                entry.insert(rig_in(snapshot, *id).await?);
            }
        }
        let project_rigs: Vec<&Rig> = project.rig_ids.iter().map(|id| &rigs[id]).collect();
        for progress in *project_progress {
            if GoalShortfall::of(progress).is_none() {
                continue;
            }
            let Some(subject) =
                project.subjects.iter().find(|subject| subject.id == progress.goal.subject_id)
            else {
                continue;
            };
            let target = if let Some(target) = targets.get(&subject.target_id) {
                target.clone()
            } else {
                let target = snapshot.target(subject.target_id).await?;
                targets.insert(subject.target_id, target.clone());
                target
            };
            let channel = progress.goal.goal.channel().map(str::to_owned);
            goals.push(UnfinishedGoal {
                project_id: project.id,
                project_name: project.name.clone(),
                goal_id: progress.goal.id,
                subject_id: subject.id,
                group_id: progress.goal.group_id,
                target,
                bands: captured_bands(channel.as_deref(), &project_rigs),
                curve_filters: curve_filters(channel.as_deref(), &project_rigs),
                moon: moon.clone(),
                channel,
                deadline: subject.deadline,
            });
        }
    }
    Ok(goals)
}

/// The bands a channel captures on `rigs`, by [`rig_bands`]: a FILTER value
/// passes the bands of every filter it names; without one, a one-shot-colour
/// rig captures R, G and B and a mono rig nothing.
pub(crate) fn captured_bands(channel: Option<&str>, rigs: &[&Rig]) -> Vec<Band> {
    let mut bands: Vec<Band> = rigs
        .iter()
        .flat_map(|rig| match channel {
            Some(channel) => {
                let named: Vec<_> = rig
                    .filters
                    .filters
                    .iter()
                    .filter(|filter| filter.matches(channel))
                    .cloned()
                    .collect();
                rig_bands(None, &named)
            }
            None => rig_bands(rig.equipment.color_kind, &[]),
        })
        .collect();
    bands.sort_unstable();
    bands.dedup();
    bands
}

/// Whether `channel` names at least one filter on `rigs` and every filter it
/// names has its curve override on.
pub(crate) fn curve_filters(channel: Option<&str>, rigs: &[&Rig]) -> bool {
    let Some(channel) = channel else { return false };
    let mut named = rigs
        .iter()
        .flat_map(|rig| rig.filters.filters.iter())
        .filter(|filter| filter.matches(channel))
        .peekable();
    named.peek().is_some() && named.all(|filter| filter.curve_override)
}

/// Each goal graded for the context's night at `site`, whose Moon criterion
/// the curves replace, best first: good, then marginal, poor and ungraded,
/// each with the subject whose deadline is nearer first (PRJ-FR-23), then
/// by the longer window, then Project name, designation, channel and goal.
/// Blocking.
///
/// # Errors
/// `InvalidInput` for a night outside the supported calendar.
pub(crate) fn grade_night(
    goals: &[UnfinishedGoal],
    site: &ObservingSite,
    context: &NightContext,
    avoidance: &MoonAvoidance,
) -> Result<Vec<NightGrade>, LibraryError> {
    let age = context.moon_age_days();
    let night = context.night();
    let mut best: BTreeMap<(Uuid, MoonKey), Option<ObservingWindow>> = BTreeMap::new();
    let mut free_windows: BTreeMap<Uuid, Vec<ObservingWindow>> = BTreeMap::new();
    let mut graded = Vec::with_capacity(goals.len());
    for goal in goals {
        let ungraded = goal.ungraded();
        // Physics grades every band without a curve override (owner ruling
        // Q10); a goal whose bands all carry one is graded by their curves.
        // shortcut: a goal mixing both is graded by its physics bands alone.
        let physics = physics_bands(goal);
        if ungraded.is_none() && !physics.is_empty() {
            graded.push(physics_grade(goal, &physics, site, context, &mut free_windows)?);
            continue;
        }
        let (Some(band), None) = (strictest_band(goal, avoidance, age), ungraded) else {
            let ungraded = ungraded.unwrap_or(Ungraded::NoBand);
            graded.push(NightGrade {
                grade: goal.graded(night, None, Err(ungraded), None, None, site)?,
                moon_ruled_out: false,
            });
            continue;
        };
        let mut window = |moon: MoonCriterion| -> Result<Option<ObservingWindow>, LibraryError> {
            let key = (goal.target.candidate.id, MoonKey::of(moon));
            if let Some(found) = best.get(&key) {
                return Ok(found.clone());
            }
            let found = best_window(&context.with_moon(moon), &goal.target, site)?;
            best.insert(key, found.clone());
            Ok(found)
        };
        let curved = window(planning::curve_criterion(avoidance.curve(band), age))?;
        let free = window(MoonCriterion::None)?;
        let longest = |found: &Option<ObservingWindow>| found.as_ref().map(|w| w.duration_minutes);
        let grade = band_grade(longest(&curved), longest(&free));
        let moon_ruled_out = curved.is_none() && free.is_some();
        graded.push(NightGrade {
            grade: goal.graded(night, Some(band), Ok(grade), curved, None, site)?,
            moon_ruled_out,
        });
    }
    graded.sort_by(|first, second| order(&first.grade, &second.grade));
    Ok(graded)
}

/// `goal` graded for the context's night by the physics model: the window is
/// the longest stretch of usable samples ([`planning::usable_window`]) of the
/// Target's Moon-free windows, under the band whose stretch is shortest, the
/// earlier in band order on a tie. The 75 percent rule and the Moon-free
/// window are the curve model's ([`band_grade`]). `free_windows` caches the
/// Moon-free windows per Target.
fn physics_grade(
    goal: &UnfinishedGoal,
    bands: &[Band],
    site: &ObservingSite,
    context: &NightContext,
    free_windows: &mut BTreeMap<Uuid, Vec<ObservingWindow>>,
) -> Result<NightGrade, LibraryError> {
    let free = free_of(goal, site, context, free_windows)?;
    let mut strictest: Option<(Band, Option<planning::UsableWindow>)> = None;
    for band in bands {
        let usable = usable_in(goal, *band, site, context, &free)?;
        let minutes = |held: &Option<planning::UsableWindow>| {
            held.as_ref().map_or(0, |held| held.window.duration_minutes)
        };
        if strictest.as_ref().is_none_or(|(_, held)| minutes(&usable) < minutes(held)) {
            strictest = Some((*band, usable));
        }
    }
    let Some((band, usable)) = strictest else {
        // `ungraded` has already sent a goal without a band elsewhere.
        return Err(LibraryError::InvalidInput("goal has no band to grade".into()));
    };
    let curved = usable.as_ref().map(|held| held.window.duration_minutes);
    let longest = free.iter().map(|window| window.duration_minutes).max();
    let (window, moon) = match usable {
        Some(held) => (Some(held.window), Some(held.summary)),
        None => (None, None),
    };
    Ok(NightGrade {
        grade: goal.graded(
            context.night(),
            Some(band),
            Ok(band_grade(curved, longest)),
            window,
            moon,
            site,
        )?,
        moon_ruled_out: curved.is_none() && longest.is_some(),
    })
}

/// Gives each graded goal the night's Moon penalty series for its band's
/// passband, the registry's limits deciding the hard stops. Tonight only: the
/// calendar grades many nights and does not draw the strip. A goal without a
/// band or a position keeps none. Blocking.
///
/// # Errors
/// As [`planning::moon_penalty_wire_series`].
pub(crate) fn attach_penalty_series(
    goals: &[UnfinishedGoal],
    grades: &mut [GoalGrade],
    site: &ObservingSite,
    context: &NightContext,
) -> Result<(), LibraryError> {
    let mut cache: BTreeMap<(Uuid, Band), Option<MoonPenaltySeries>> = BTreeMap::new();
    for grade in grades {
        let (Some(band), Some(goal)) =
            (grade.band, goals.iter().find(|goal| goal.goal_id == grade.goal_id))
        else {
            continue;
        };
        let thresholds = goal.moon.thresholds();
        let key = (goal.target.candidate.id, band);
        let series = match cache.entry(key) {
            Entry::Occupied(held) => held.into_mut(),
            Entry::Vacant(slot) => slot.insert(
                planning::moon_penalty_wire_series(
                    context,
                    &goal.target,
                    site,
                    &[band_passband(band)],
                    &thresholds,
                )?
                .ok(),
            ),
        };
        grade.moon_penalty.clone_from(series);
    }
    Ok(())
}

/// The Target's Moon-free windows of the context's night, read once.
fn free_of(
    goal: &UnfinishedGoal,
    site: &ObservingSite,
    context: &NightContext,
    cache: &mut BTreeMap<Uuid, Vec<ObservingWindow>>,
) -> Result<Vec<ObservingWindow>, LibraryError> {
    let id = goal.target.candidate.id;
    if let Some(found) = cache.get(&id) {
        return Ok(found.clone());
    }
    let found =
        planning::night_windows(&context.with_moon(MoonCriterion::None), &goal.target, site)?
            .unwrap_or_default();
    cache.insert(id, found.clone());
    Ok(found)
}

/// The usable stretch of `free` under `band`'s passband at the site's
/// darkness; the limits are the Moon settings'.
fn usable_in(
    goal: &UnfinishedGoal,
    band: Band,
    site: &ObservingSite,
    context: &NightContext,
    free: &[ObservingWindow],
) -> Result<Option<planning::UsableWindow>, LibraryError> {
    usable_for(&goal.target, band, site, context, &goal.moon, free)
}

/// [`usable_in`] for any Target: the Targets list grades its rows with it, so
/// a row and Home's Tonight agree on the same night.
pub(crate) fn usable_for(
    target: &TargetRecord,
    band: Band,
    site: &ObservingSite,
    context: &NightContext,
    moon: &MoonPenaltySettings,
    free: &[ObservingWindow],
) -> Result<Option<planning::UsableWindow>, LibraryError> {
    if free.is_empty() {
        return Ok(None);
    }
    let thresholds = usable_thresholds(moon);
    let Ok(series) =
        planning::moon_penalty_series(context, target, site, &[band_passband(band)], &thresholds)?
    else {
        return Ok(None);
    };
    let instants: Vec<_> = context.sample_instants().collect();
    Ok(planning::usable_window(
        &instants,
        &series,
        free,
        &thresholds,
        context.min_duration_minutes(),
    ))
}

/// The bands of `goal` the physics model grades: those without a curve
/// override, none when every filter the channel names has its own.
pub(crate) fn physics_bands(goal: &UnfinishedGoal) -> Vec<Band> {
    if goal.curve_filters {
        return Vec::new();
    }
    goal.bands.iter().copied().filter(|band| !goal.moon.curve_override.contains(band)).collect()
}

/// The settings' limits with the red stop at the usable limit, which is what
/// [`planning::usable_window`] cuts at.
pub(crate) fn usable_thresholds(moon: &MoonPenaltySettings) -> MoonPenaltyThresholds {
    MoonPenaltyThresholds { failing: moon.usable_limit, ..moon.thresholds() }
}

/// The band of `goal`'s channel that needs the most separation from a Moon
/// `age` days from full, the earlier in band order on a tie; `None` when the
/// channel captures no band.
fn strictest_band(goal: &UnfinishedGoal, avoidance: &MoonAvoidance, age: f64) -> Option<Band> {
    let separation = |band: Band| avoidance.curve(band).min_separation_deg(age);
    goal.bands.iter().copied().max_by(|first, second| {
        separation(*first).total_cmp(&separation(*second)).then(second.cmp(first))
    })
}

/// A band's grade for a night under its Moon-avoidance curve, by
/// R10-MOON-MODEL.md §3, from the minutes of the longest window the curve
/// leaves and of the longest the Moon-free criteria leave: poor when the
/// curve leaves none, marginal when the Moon takes more than a quarter of
/// the Moon-free time, else good.
pub(crate) fn band_grade(curved: Option<u32>, free: Option<u32>) -> BandGrade {
    match (curved, free) {
        (None, _) => BandGrade::Poor,
        (Some(curved), Some(free)) if 4 * u64::from(curved) < 3 * u64::from(free) => {
            BandGrade::Marginal
        }
        (Some(_), _) => BandGrade::Good,
    }
}

/// When `goals` are next suited after `night`, which none suits: the first
/// of the next [`NEXT_GOOD_NIGHT_SEARCH`] nights whose curve leaves a
/// gradable goal a window, so [`grade_night`] grades it good or marginal;
/// [`NextGoodNight::NoGradableGoal`] when no goal can be graded, and
/// [`NextGoodNight::NoneWithin`] when no night in the span suits one. A
/// night without darkness at the criteria's level suits none and is
/// skipped. Blocking.
///
/// # Errors
/// `InvalidInput` for a night outside the supported calendar.
pub(crate) fn next_good_night(
    goals: &[UnfinishedGoal],
    site: &ObservingSite,
    night: Date,
    criteria: &PlanCriteria,
    avoidance: &MoonAvoidance,
) -> Result<NextGoodNight, LibraryError> {
    let gradable: Vec<&UnfinishedGoal> =
        goals.iter().filter(|goal| goal.ungraded().is_none()).collect();
    if gradable.is_empty() {
        return Ok(NextGoodNight::NoGradableGoal);
    }
    let mut candidate = night;
    for _ in 0..NEXT_GOOD_NIGHT_SEARCH {
        candidate = candidate.next_day().ok_or_else(|| {
            LibraryError::InvalidInput(format!(
                "night after {candidate} is outside the supported calendar"
            ))
        })?;
        let context = NightContext::new(site, candidate, criteria)?;
        if context.dark_seconds() == 0 {
            continue;
        }
        let age = context.moon_age_days();
        let mut tried = Vec::new();
        let mut free_windows = BTreeMap::new();
        for goal in &gradable {
            let physics = physics_bands(goal);
            if !physics.is_empty() {
                let free = free_of(goal, site, &context, &mut free_windows)?;
                for band in &physics {
                    if usable_in(goal, *band, site, &context, &free)?.is_some() {
                        return Ok(NextGoodNight::Night { night: candidate });
                    }
                }
                continue;
            }
            let Some(band) = strictest_band(goal, avoidance, age) else { continue };
            let criterion = planning::curve_criterion(avoidance.curve(band), age);
            let key = (goal.target.candidate.id, MoonKey::of(criterion));
            if tried.contains(&key) {
                continue;
            }
            tried.push(key);
            if best_window(&context.with_moon(criterion), &goal.target, site)?.is_some() {
                return Ok(NextGoodNight::Night { night: candidate });
            }
        }
    }
    Ok(NextGoodNight::NoneWithin { nights: NEXT_GOOD_NIGHT_SEARCH })
}

/// A Moon criterion as a map key: the separation by its bits.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum MoonKey {
    None,
    BelowHorizon,
    MinSeparation(u64),
}

impl MoonKey {
    pub(crate) fn of(moon: MoonCriterion) -> Self {
        match moon {
            MoonCriterion::None => Self::None,
            MoonCriterion::BelowHorizon => Self::BelowHorizon,
            MoonCriterion::MinSeparation { min_separation_deg } => {
                Self::MinSeparation(min_separation_deg.to_bits())
            }
        }
    }
}

/// The Target's best window of the context's night, by [`better`]; `None`
/// without a window or a usable position.
fn best_window(
    context: &NightContext,
    target: &TargetRecord,
    site: &ObservingSite,
) -> Result<Option<ObservingWindow>, LibraryError> {
    Ok(planning::night_windows(context, target, site)?
        .ok()
        .and_then(|windows| windows.into_iter().reduce(better)))
}

fn rank(grade: Option<BandGrade>) -> u8 {
    match grade {
        Some(BandGrade::Good) => 0,
        Some(BandGrade::Marginal) => 1,
        Some(BandGrade::Poor) => 2,
        None => 3,
    }
}

fn order(first: &GoalGrade, second: &GoalGrade) -> std::cmp::Ordering {
    let minutes = |grade: &GoalGrade| grade.window.as_ref().map_or(0, |w| w.duration_minutes);
    // A nearer deadline first; a subject without one, or whose deadline is
    // not open or still far, after every one that is.
    let urgency = |grade: &GoalGrade| {
        grade.deadline.as_ref().and_then(DeadlineProgress::urgency).unwrap_or(u32::MAX)
    };
    rank(first.grade)
        .cmp(&rank(second.grade))
        .then_with(|| urgency(first).cmp(&urgency(second)))
        .then_with(|| minutes(second).cmp(&minutes(first)))
        .then_with(|| first.project_name.cmp(&second.project_name))
        .then_with(|| first.designation.cmp(&second.designation))
        .then_with(|| first.channel.cmp(&second.channel))
        .then_with(|| first.goal_id.cmp(&second.goal_id))
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::captured_bands;
    use crate::{
        builtin_goal_templates, AssociationState, Band, ColorKind, Equipment, Provenance, Rig,
        RigFilters,
    };

    /// Home grades the applied OSC broadband goal under R, G and B on a
    /// one-shot-colour rig that has no filters (PLAN-EQ-FR-02).
    #[test]
    fn the_osc_broadband_goal_grades_rgb_on_a_filterless_osc_rig() {
        let template = builtin_goal_templates()
            .into_iter()
            .find(|template| template.name == "OSC broadband")
            .expect("the OSC broadband built-in");
        let id = Uuid::new_v4();
        let rig = Rig {
            equipment: Equipment {
                id,
                name: "OSC".into(),
                camera: None,
                telescope: None,
                focal_length_mm: None,
                pixel_size_um: None,
                sensor_width_px: None,
                sensor_height_px: None,
                color_kind: Some(ColorKind::Osc),
                decision_revision: 0,
                state: AssociationState::Confirmed,
                provenance: Provenance::User,
            },
            filters: RigFilters {
                equipment_id: id,
                revision: Default::default(),
                filters: Vec::new(),
            },
            bands: vec![Band::R, Band::G, Band::B],
            field_of_view: None,
        };
        let channel = template.goals[0].channel();
        assert_eq!(captured_bands(channel, &[&rig]), vec![Band::R, Band::G, Band::B]);
    }
}

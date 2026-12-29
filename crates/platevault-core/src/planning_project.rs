// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Project planning (spec 072 PLAN-FR-02/09/10, PLAN-AC-10; spec 065 D-W36)
//! on the [`Library`] facade. A Project owns no windows: its page lists the
//! windows of its own subjects, each from the same Target planning as the
//! Plan area at the active planning site, with each subject's per-channel
//! goal gap and, for a mosaic, each panel group with its own gap (decision
//! record §2: marking a group as a panel makes the Project a mosaic). It also
//! names the "Open in Planner" context: the Targets page limited to the
//! Project's subjects with the rig selector on "this Project's rigs". A
//! Target's Plan area reads the same gaps for every open Project that has the
//! Target as a subject. Each gap names its "in project" and "captured"
//! amounts with those labels, read from the Project's goal progress
//! (PRJ-FR-04). Read-only.

use std::collections::BTreeMap;

use persistence_library::ReadSnapshot;
use platevault_model::MoonPenaltySettings;
use serde::{Deserialize, Serialize};
use subframe_metrics::METHOD;
use time::Date;
use uuid::Uuid;

use crate::goal_grades::captured_bands;
use crate::library::{blocking, Library};
use crate::planning;
use crate::rig::rig_in;
use crate::targets_list::{curves_of, strip_bands_in};
use crate::{
    Band, EffectivePlanCriteria, FramingEvidence, GoalProgress, GoalSpec, GoalTally, GroupName,
    LibraryError, MeasurementMethod, Microseconds, MoonAvoidanceCurve, MoonCriterion,
    NightMoonLimit, ObservingSite, PlanCriteriaValues, PlanningUnknownReason, Project,
    ProjectDesired, ProjectGoal, ProjectSubject, Revision, Rig, RigSelection, SiteBasis,
    TargetRecord, WindowQuery, WindowSet,
};

time::serde::format_description!(iso_date, Date, "[year]-[month]-[day]");

/// What a Project page plans: the Project, the planning site (absent, the
/// default site), the first night by its site-local evening date, the number
/// of nights and optional caller criteria, as in a Plan area window query.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ProjectPlanningQuery {
    pub project_id: Uuid,
    #[serde(default)]
    pub site_id: Option<Uuid>,
    #[cfg_attr(feature = "wire", specta(type = String), schemars(with = "String"))]
    #[serde(with = "iso_date")]
    pub first_night: Date,
    pub nights: u32,
    /// Caller criteria for this read, never stored; absent, the Project's
    /// effective criteria.
    #[serde(default)]
    #[cfg_attr(feature = "wire", specta(type = Option<platevault_model::plan_criteria_ts::Values>))]
    pub criteria: Option<PlanCriteriaValues>,
}

/// The label a gap amount carries (D-W36).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum GapLabel {
    /// The frames of the Project's own sessions its next View places: they
    /// count toward the goal.
    #[serde(rename = "in project")]
    InProject,
    /// The frames the Project holds, placed or not, plus its suggestions'.
    #[serde(rename = "captured")]
    Captured,
}

impl GapLabel {
    /// The label's text.
    #[must_use]
    pub const fn text(self) -> &'static str {
        match self {
            Self::InProject => "in project",
            Self::Captured => "captured",
        }
    }
}

/// One labelled amount of a goal.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct GapAmount {
    pub label: GapLabel,
    pub tally: GoalTally,
}

/// What a goal still needs beyond "in project": integration time or frames,
/// zero once the goal is met.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum GapRemaining {
    Integration { seconds: Microseconds },
    FrameCount { frames: u64 },
}

/// One integration or frame-count goal's gap on one channel (PLAN-FR-02).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct GoalGap {
    pub goal: ProjectGoal,
    pub in_project: GapAmount,
    pub captured: GapAmount,
    pub remaining: GapRemaining,
    /// Read from "in project" only.
    pub met: bool,
}

/// A mosaic panel group, by its framing, with its own goals' gaps.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct PanelGaps {
    pub group_id: Uuid,
    pub name: GroupName,
    /// The panel's anchor framing; `None` reads "Framing unknown".
    pub framing: Option<FramingEvidence>,
    pub gaps: Vec<GoalGap>,
}

/// One subject's gaps: the subject-level goals and, for a mosaic, every
/// panel group that holds the subject's sessions or has its goals, in group
/// order, each with its panel goals.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct SubjectGaps {
    pub subject_id: Uuid,
    pub target_id: Uuid,
    pub designation: String,
    pub name: Option<String>,
    pub mosaic: bool,
    pub gaps: Vec<GoalGap>,
    pub panels: Vec<PanelGaps>,
}

/// One subject on a Project page: its gaps and the subject Target's windows,
/// exactly as the Plan area computes them; absent without a planning site.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct SubjectPlanning {
    #[serde(flatten)]
    pub subject: SubjectGaps,
    pub windows: Option<WindowSet>,
}

/// "Open in Planner" (PLAN-FR-10): the Targets page limited to these subject
/// Targets with the rig selector on "this Project's rigs". Clearing the
/// context returns the page to My targets.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct PlannerContext {
    pub project_id: Uuid,
    pub project_name: String,
    /// The subjects' Targets in subject order.
    pub target_ids: Vec<Uuid>,
    /// This Project's rigs in order.
    pub rig_ids: Vec<Uuid>,
}

/// A Project page's planning: only the Project's own subjects. Without a
/// planning site no window is computed and `unavailableReason` reads "Add an
/// observing site in Settings"; the gaps are listed either way.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ProjectPlanning {
    pub project_id: Uuid,
    pub project_name: String,
    pub revision: Revision,
    pub site: Option<SiteBasis>,
    pub time_zone: Option<String>,
    pub unavailable_reason: Option<PlanningUnknownReason>,
    /// The criteria the windows were planned under, with each field's source.
    #[cfg_attr(feature = "wire", specta(type = platevault_model::plan_criteria_ts::Effective))]
    pub criteria: EffectivePlanCriteria,
    /// The Moon limit of each band the Project's goals capture on its rigs,
    /// for each planned night; empty without a site.
    pub moon_limits: Vec<NightMoonLimit>,
    /// In subject order.
    pub subjects: Vec<SubjectPlanning>,
    pub planner: PlannerContext,
}

/// One open Project's gaps for a Target in its Plan area.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ProjectGaps {
    pub project_id: Uuid,
    pub project_name: String,
    pub revision: Revision,
    #[serde(flatten)]
    pub subject: SubjectGaps,
}

impl Library {
    /// The planning of Project `query.project_id`: every subject's windows at
    /// the planning site, its gaps and the "Open in Planner" context.
    /// Read-only.
    ///
    /// # Errors
    /// `InvalidInput` for an invalid query; `NotFound` for an unknown Project
    /// or site; `Conflict` when the Project changed between its reads.
    pub async fn project_planning(
        &self,
        query: &ProjectPlanningQuery,
    ) -> Result<ProjectPlanning, LibraryError> {
        let probe = WindowQuery {
            target_id: Uuid::nil(),
            site_id: Uuid::nil(),
            first_night: query.first_night,
            nights: query.nights,
            criteria: query.criteria,
            project_id: Some(query.project_id),
            moon_curves: None,
        };
        probe.validate()?;
        // Every stored input from one snapshot, released before the windows
        // are computed.
        let mut snapshot = self.catalog().read_snapshot().await?;
        let inputs = planning_inputs(&mut snapshot, query).await;
        snapshot.release().await?;
        let PlanningInputs { site, project, subjects, targets, curves, goal_curves, criteria } =
            inputs?;
        let moon = self
            .plan_moon(
                Some(query.project_id),
                RigSelection::Project { project_id: query.project_id },
            )
            .await?;
        let (windows, moon_limits) = match &site {
            Some(site) => {
                let (site, query) = (site.clone(), query.clone());
                let (windows, limits) = blocking(move || {
                    let windows =
                        subject_windows(&targets, &site, &query, &criteria, &curves, &moon)?;
                    let flat = criteria.values.with_moon(MoonCriterion::None);
                    let limits = planning::moon_limits_over(
                        &site,
                        query.first_night,
                        query.nights,
                        &flat,
                        &goal_curves,
                    )?;
                    Ok((windows, limits))
                })
                .await?;
                (Some(windows), limits)
            }
            None => (None, Vec::new()),
        };
        let mut windows = windows.map(Vec::into_iter);
        let subjects = subjects
            .into_iter()
            .map(|subject| SubjectPlanning {
                subject,
                windows: windows.as_mut().and_then(Iterator::next),
            })
            .collect();
        Ok(ProjectPlanning {
            project_id: project.id,
            project_name: project.name.clone(),
            revision: project.revision,
            unavailable_reason: site.is_none().then_some(PlanningUnknownReason::NoSite),
            criteria,
            moon_limits,
            site: site.as_ref().map(ObservingSite::basis),
            time_zone: site.map(|site| site.time_zone),
            subjects,
            planner: PlannerContext {
                project_id: project.id,
                project_name: project.name,
                target_ids: project.subjects.iter().map(|subject| subject.target_id).collect(),
                rig_ids: project.rig_ids,
            },
        })
    }

    /// The gaps a Target's Plan area shows: one entry per open Project that
    /// has the Target as a subject, in Project name order. Read-only.
    ///
    /// # Errors
    /// `NotFound` for an unknown Target; `Conflict` when a Project changed
    /// between its reads.
    pub async fn target_project_gaps(
        &self,
        target_id: Uuid,
    ) -> Result<Vec<ProjectGaps>, LibraryError> {
        let mut snapshot = self.catalog().read_snapshot().await?;
        let read = target_gaps_in(&mut snapshot, target_id).await;
        snapshot.release().await?;
        let mut found = Vec::new();
        for (project, subjects) in read? {
            found.extend(
                subjects.into_iter().filter(|subject| subject.target_id == target_id).map(
                    |subject| ProjectGaps {
                        project_id: project.id,
                        project_name: project.name.clone(),
                        revision: project.revision,
                        subject,
                    },
                ),
            );
        }
        Ok(found)
    }
}

/// What [`Library::project_planning`] reads, copied out of one snapshot.
struct PlanningInputs {
    site: Option<ObservingSite>,
    project: Project,
    subjects: Vec<SubjectGaps>,
    targets: Vec<TargetRecord>,
    curves: Vec<(Band, MoonAvoidanceCurve)>,
    /// The curves of the bands the Project's goals capture, for the limits.
    goal_curves: Vec<(Band, MoonAvoidanceCurve)>,
    criteria: EffectivePlanCriteria,
}

async fn planning_inputs(
    snapshot: &mut ReadSnapshot,
    query: &ProjectPlanningQuery,
) -> Result<PlanningInputs, LibraryError> {
    let site = match query.site_id {
        Some(id) => Some(snapshot.site(id).await?),
        None => snapshot.default_site().await?,
    };
    let (project, subjects) = project_gaps(snapshot, query.project_id).await?;
    let mut targets = Vec::with_capacity(project.subjects.len());
    for subject in &project.subjects {
        targets.push(snapshot.target(subject.target_id).await?);
    }
    let criteria =
        snapshot.effective_plan_criteria(Some(project.id), query.criteria.as_ref()).await?;
    // The curves only compute windows, which need a site.
    let (curves, goal_curves) = match site {
        Some(_) => {
            let bands =
                strip_bands_in(snapshot, RigSelection::Project { project_id: project.id }).await?;
            let goal_bands = goal_bands_in(snapshot, &project).await?;
            (
                curves_of(&criteria.values.moon, &bands),
                curves_of(&criteria.values.moon, &goal_bands),
            )
        }
        None => (Vec::new(), Vec::new()),
    };
    Ok(PlanningInputs { site, project, subjects, targets, curves, goal_curves, criteria })
}

/// The bands the goals of `project` capture on its rigs, in band order, read
/// in `snapshot`.
async fn goal_bands_in(
    snapshot: &mut ReadSnapshot,
    project: &Project,
) -> Result<Vec<Band>, LibraryError> {
    let method = MeasurementMethod::new(METHOD.name, METHOD.version);
    let basis = snapshot.project_progress_basis(project.id, &method).await?;
    let mut rigs = Vec::with_capacity(project.rig_ids.len());
    for id in &project.rig_ids {
        rigs.push(rig_in(snapshot, *id).await?);
    }
    let rigs: Vec<&Rig> = rigs.iter().collect();
    let mut bands: Vec<Band> = basis
        .goals
        .iter()
        .flat_map(|progress| captured_bands(progress.goal.goal.channel(), &rigs))
        .collect();
    bands.sort_unstable();
    bands.dedup();
    Ok(bands)
}

/// Each open Project with `target_id` as a subject, with its subjects' gaps,
/// read in `snapshot`.
async fn target_gaps_in(
    snapshot: &mut ReadSnapshot,
    target_id: Uuid,
) -> Result<Vec<(Project, Vec<SubjectGaps>)>, LibraryError> {
    snapshot.target(target_id).await?;
    let mut found = Vec::new();
    for id in snapshot.open_project_ids(Some(target_id)).await? {
        found.push(project_gaps(snapshot, id).await?);
    }
    Ok(found)
}

/// Project `id` and each subject's gaps, from its goal progress at the
/// Project's revision, read in `snapshot`.
async fn project_gaps(
    snapshot: &mut ReadSnapshot,
    id: Uuid,
) -> Result<(Project, Vec<SubjectGaps>), LibraryError> {
    {
        let project = snapshot.project(id).await?;
        let desired = snapshot.project_desired(id).await?;
        let method = MeasurementMethod::new(METHOD.name, METHOD.version);
        let basis = snapshot.project_progress_basis(id, &method).await?;
        for revision in [desired.revision, basis.revision] {
            if revision != project.revision {
                return Err(LibraryError::Conflict {
                    id,
                    current: revision,
                    successors: Vec::new(),
                });
            }
        }
        let mut by_owner: BTreeMap<(Uuid, Option<Uuid>), Vec<GoalGap>> = BTreeMap::new();
        for progress in basis.goals {
            let owner = (progress.goal.subject_id, progress.goal.group_id);
            if let Some(gap) = gap(progress) {
                by_owner.entry(owner).or_default().push(gap);
            }
        }
        let subjects = project
            .subjects
            .iter()
            .map(|subject| subject_gaps(subject, &desired, &mut by_owner))
            .collect();
        Ok((project, subjects))
    }
}

fn subject_gaps(
    subject: &ProjectSubject,
    desired: &ProjectDesired,
    by_owner: &mut BTreeMap<(Uuid, Option<Uuid>), Vec<GoalGap>>,
) -> SubjectGaps {
    let mut panels = Vec::new();
    for group in desired.groups.iter().filter(|group| group.panel) {
        let goals = by_owner.remove(&(subject.id, Some(group.id)));
        let holds = desired
            .sessions
            .iter()
            .any(|member| member.group_id == group.id && member.target_id == subject.target_id);
        if goals.is_some() || holds {
            panels.push(PanelGaps {
                group_id: group.id,
                name: group.name.clone(),
                framing: group.framing,
                gaps: goals.unwrap_or_default(),
            });
        }
    }
    SubjectGaps {
        subject_id: subject.id,
        target_id: subject.target_id,
        designation: subject.designation.clone(),
        name: subject.name.clone(),
        mosaic: desired.groups.iter().any(|group| group.panel),
        gaps: by_owner.remove(&(subject.id, None)).unwrap_or_default(),
        panels,
    }
}

/// The gap of an integration or frame-count goal.
fn gap(progress: GoalProgress) -> Option<GoalGap> {
    let remaining = match progress.goal.goal {
        GoalSpec::Integration { goal_seconds, .. } => {
            let goal = Microseconds::from_whole_seconds(goal_seconds)?;
            GapRemaining::Integration {
                seconds: Microseconds(goal.0.saturating_sub(progress.in_project.seconds.0)),
            }
        }
        GoalSpec::FrameCount { goal_frames, .. } => GapRemaining::FrameCount {
            frames: goal_frames.saturating_sub(progress.in_project.frames),
        },
    };
    Some(GoalGap {
        goal: progress.goal,
        in_project: GapAmount { label: GapLabel::InProject, tally: progress.in_project },
        captured: GapAmount { label: GapLabel::Captured, tally: progress.captured },
        remaining,
        met: progress.met,
    })
}

/// Each subject Target's windows at `site`, in subject order, planned as the
/// Target's Plan area plans them with the Project as its rig selection: under
/// `curves`, the saved curves of the Project's Filters strip bands
/// (PLAN-FR-09, PLAN-FR-02).
fn subject_windows(
    targets: &[crate::TargetRecord],
    site: &ObservingSite,
    query: &ProjectPlanningQuery,
    criteria: &EffectivePlanCriteria,
    curves: &[(Band, MoonAvoidanceCurve)],
    moon: &MoonPenaltySettings,
) -> Result<Vec<WindowSet>, LibraryError> {
    targets
        .iter()
        .map(|target| {
            let query = WindowQuery {
                target_id: target.candidate.id,
                site_id: site.id,
                first_night: query.first_night,
                nights: query.nights,
                criteria: None,
                project_id: Some(query.project_id),
                moon_curves: Some(RigSelection::Project { project_id: query.project_id }),
            };
            planning::compute_windows_under(target, site, &query, criteria, curves, Some(moon))
                .map(|(set, ..)| set)
        })
        .collect()
}

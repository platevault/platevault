// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Project goal progress and warnings (spec 065: PRJ-FR-04, PRJ-FR-11,
//! PRJ-FR-21; D-W29, D-W36, D-W66, D-W105).
//!
//! The catalog counts "in project" and "captured" per goal from one snapshot,
//! a median-FWHM bar reading this build's measurement method. The
//! exposure-mismatch warning is computed from the light sessions the Project
//! holds, per subject, rig and channel: each session's darks are checked
//! with the calibration rules its matching uses. Nothing here assigns
//! calibration, sets a goal, blocks Apply or writes anything.

use std::collections::BTreeSet;

use persistence_library::ProjectDarkBasis;
use platevault_pixels::measure;
use uuid::Uuid;

use crate::calibration::{exposure_mismatch, Rules};
use crate::library::Library;
use crate::subject_deadline::deadline_night;
use crate::{
    BalanceUnit, ChannelRatio, GoalProgress, GoalSpec, LibraryError, MeasurementMethod,
    Microseconds, PanelAmount, ProjectProgress, ProjectWarning, SubjectDeadlineProgress,
    SubjectProgress,
};

impl Library {
    /// The goal progress of Project `id`, in goal order, and its warnings.
    /// Goal met reads "in project" only; a warning is never a goal and never
    /// blocks Apply. A Closed or Archived Project reads the goals frozen in
    /// its Close snapshot, so later Library changes leave them alone
    /// (PRJ-FR-25, PRJ-AC-34). Read-only.
    ///
    /// # Errors
    /// `NotFound` for an unknown Project; `PersistenceFailure` when the
    /// catalog cannot be read.
    pub async fn project_progress(&self, id: Uuid) -> Result<ProjectProgress, LibraryError> {
        self.project_progress_between(id, || async {}).await
    }

    // `between` runs after the progress basis is read; production passes a
    // no-op.
    pub(crate) async fn project_progress_between<F, Fut>(
        &self,
        id: Uuid,
        between: F,
    ) -> Result<ProjectProgress, LibraryError>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = ()>,
    {
        let basis = self.catalog().project_progress_basis(id, &progress_method()).await?;
        between().await;
        let darks = self.catalog().project_dark_basis(id, &Rules).await?;
        let goals = match self.catalog().closed_snapshot(id).await? {
            Some(snapshot) => snapshot.goals,
            None => basis.goals,
        };
        let band = self.catalog().project_balance_band(id).await?;
        let tonight = deadline_night(self.catalog().default_site().await?.as_ref())?;
        // The deadlines come from the basis's snapshot, so they match its
        // revision.
        let deadlines = basis
            .subjects
            .iter()
            .filter_map(|subject| {
                subject.deadline.map(|deadline| SubjectDeadlineProgress {
                    subject_id: subject.id,
                    progress: deadline.progress(tonight),
                })
            })
            .collect();
        Ok(ProjectProgress {
            project_id: basis.project_id,
            revision: basis.revision,
            subjects: subject_progress(&goals),
            warnings: {
                let mut warnings = exposure_warnings(&darks);
                warnings.extend(balance_warnings(&goals, band));
                warnings
            },
            goals,
            deadlines,
        })
    }
}

/// How far a goal is from met, in 0.0..=1.0 ("in project" over the goal).
#[expect(clippy::cast_precision_loss, reason = "a ratio for ordering panels, not a count")]
fn fraction(progress: &GoalProgress) -> f64 {
    let (have, want) = match &progress.goal.goal {
        GoalSpec::Integration { goal_seconds, .. } => {
            (progress.in_project.seconds.0 as f64, *goal_seconds as f64 * 1e6)
        }
        GoalSpec::FrameCount { goal_frames, .. } => {
            (progress.in_project.frames as f64, *goal_frames as f64)
        }
    };
    if want <= 0.0 {
        1.0
    } else {
        (have / want).min(1.0)
    }
}

/// One rollup per subject, in goal order: complete only when every goal in
/// every panel group is met, the weakest panel group (lowest worst-goal
/// fraction, first on a tie), and per channel the integration asked for
/// beside the integration counted (PRJ-FR-03, PRJ-AC-13).
fn subject_progress(goals: &[GoalProgress]) -> Vec<SubjectProgress> {
    let mut subjects: Vec<Uuid> = Vec::new();
    for goal in goals {
        if !subjects.contains(&goal.goal.subject_id) {
            subjects.push(goal.goal.subject_id);
        }
    }
    subjects
        .into_iter()
        .map(|subject_id| {
            let own: Vec<&GoalProgress> =
                goals.iter().filter(|goal| goal.goal.subject_id == subject_id).collect();
            let mut panels: Vec<(Uuid, f64)> = Vec::new();
            for goal in &own {
                let Some(group) = goal.goal.group_id else { continue };
                let value = fraction(goal);
                match panels.iter_mut().find(|(id, _)| *id == group) {
                    Some(panel) => panel.1 = panel.1.min(value),
                    None => panels.push((group, value)),
                }
            }
            let weakest_group = panels
                .iter()
                .fold(None::<&(Uuid, f64)>, |best, panel| match best {
                    Some(best) if best.1 <= panel.1 => Some(best),
                    _ => Some(panel),
                })
                .map(|panel| panel.0);
            let mut channels: Vec<ChannelRatio> = Vec::new();
            for goal in &own {
                let GoalSpec::Integration { channel, goal_seconds, .. } = &goal.goal.goal else {
                    continue;
                };
                let at =
                    channels.iter().position(|row| row.channel == *channel).unwrap_or_else(|| {
                        channels.push(ChannelRatio {
                            channel: channel.clone(),
                            goal_seconds: 0,
                            counted_seconds: Microseconds::default(),
                        });
                        channels.len() - 1
                    });
                channels[at].goal_seconds = channels[at].goal_seconds.saturating_add(*goal_seconds);
                channels[at].counted_seconds =
                    channels[at].counted_seconds.saturating_add(goal.in_project.seconds);
            }
            SubjectProgress {
                subject_id,
                complete: own.iter().all(|goal| goal.met),
                weakest_group,
                channels,
            }
        })
        .collect()
}

/// The measurement method a goal's median-FWHM bar reads: this build's.
pub(crate) fn progress_method() -> MeasurementMethod {
    MeasurementMethod::new(measure::METHOD.name, measure::METHOD.version)
}

/// One exposure-mismatch warning per joined Target, rig and channel whose
/// light sessions find darks that differ from them only in exposure
/// (PRJ-FR-11). Every held light counts, its subject or rig removed or not
/// (PRJ-FR-02). In the basis's subject order, Targets no longer a subject
/// last, then channel with `None` last, then rig.
fn exposure_warnings(basis: &ProjectDarkBasis) -> Vec<ProjectWarning> {
    type Exposures = (BTreeSet<String>, BTreeSet<String>);
    type Key = (Uuid, Option<Uuid>, Uuid, Option<String>);
    let mut found: Vec<(Key, Exposures)> = Vec::new();
    let mut targets: Vec<Uuid> = Vec::new();
    for held in &basis.lights {
        if !targets.contains(&held.target_id) {
            targets.push(held.target_id);
        }
        let Some(mismatch) = exposure_mismatch(&held.light, &basis.darks, &basis.settings) else {
            continue;
        };
        let key = (held.target_id, held.subject_id, held.rig_id, mismatch.channel);
        let at = found.iter().position(|(other, _)| *other == key).unwrap_or_else(|| {
            found.push((key, Exposures::default()));
            found.len() - 1
        });
        found[at].1 .0.extend(mismatch.light_exposures);
        found[at].1 .1.extend(mismatch.dark_exposures);
    }
    let position = |target: Uuid| targets.iter().position(|id| *id == target);
    found.sort_by_key(|((target, _, _, channel), _)| {
        (position(*target), channel.is_none(), channel.clone())
    });
    found
        .into_iter()
        .map(|((target_id, subject_id, rig_id, channel), (light, dark))| {
            ProjectWarning::ExposureMismatch {
                target_id,
                subject_id,
                rig_id,
                channel,
                light_exposures: ascending(light),
                dark_exposures: ascending(dark),
            }
        })
        .collect()
}

/// One warning per subject and channel whose panel groups' counted amounts
/// stray from their mean by more than `band` percent (PRJ-FR-24). Integration
/// goals count "in project" seconds, frame-count goals frames; a channel needs
/// goals in two or more panel groups. Computed from counts, so it stays after
/// the goals are met (PRJ-AC-13) and never blocks completion.
fn balance_warnings(goals: &[GoalProgress], band: u8) -> Vec<ProjectWarning> {
    type Key = (Uuid, Option<String>, bool);
    let mut rows: Vec<(Key, Vec<PanelAmount>)> = Vec::new();
    for goal in goals {
        let Some(group_id) = goal.goal.group_id else { continue };
        let (channel, seconds, amount) = match &goal.goal.goal {
            GoalSpec::Integration { channel, .. } => {
                (channel.clone(), true, goal.in_project.seconds.0 / 1_000_000)
            }
            GoalSpec::FrameCount { channel, .. } => {
                (channel.clone(), false, goal.in_project.frames)
            }
        };
        let key = (goal.goal.subject_id, channel, seconds);
        let at = rows.iter().position(|(other, _)| *other == key).unwrap_or_else(|| {
            rows.push((key, Vec::new()));
            rows.len() - 1
        });
        match rows[at].1.iter_mut().find(|panel| panel.group_id == group_id) {
            Some(panel) => panel.amount = panel.amount.saturating_add(amount),
            None => rows[at].1.push(PanelAmount { group_id, amount }),
        }
    }
    rows.into_iter()
        .filter(|(_, panels)| out_of_band(panels, band))
        .map(|((subject_id, channel, seconds), panels)| ProjectWarning::PanelBalance {
            subject_id,
            channel,
            unit: if seconds { BalanceUnit::Seconds } else { BalanceUnit::Frames },
            band_percent: band,
            panels,
        })
        .collect()
}

/// Any panel differs from the mean by more than `band` percent of it. Integer
/// arithmetic: |amount * n - total| * 100 > band * total, with the mean total / n.
fn out_of_band(panels: &[PanelAmount], band: u8) -> bool {
    let count = panels.len() as u128;
    let total: u128 = panels.iter().map(|panel| u128::from(panel.amount)).sum();
    count >= 2
        && total > 0
        && panels.iter().any(|panel| {
            (u128::from(panel.amount) * count).abs_diff(total) * 100 > u128::from(band) * total
        })
}

/// Canonical decimal seconds, ascending by value.
fn ascending(values: BTreeSet<String>) -> Vec<String> {
    let mut values: Vec<String> = values.into_iter().collect();
    values.sort_by(|left, right| match (left.parse::<f64>(), right.parse::<f64>()) {
        (Ok(left), Ok(right)) => left.total_cmp(&right),
        _ => left.cmp(right),
    });
    values
}

#[cfg(test)]
mod tests {
    use platevault_model::{GoalTally, ProjectGoal};

    use super::*;

    fn goal(
        subject: Uuid,
        group: Option<Uuid>,
        channel: &str,
        hours: u64,
        done: u64,
    ) -> GoalProgress {
        let in_project = GoalTally {
            frames: 1,
            seconds: Microseconds::from_whole_seconds(done * 3600).unwrap(),
            ..GoalTally::default()
        };
        let spec = GoalSpec::Integration {
            channel: Some(channel.into()),
            goal_seconds: hours * 3600,
            quality_bars: Vec::new(),
        };
        GoalProgress {
            met: spec.met_by(&in_project),
            goal: ProjectGoal {
                id: Uuid::new_v4(),
                subject_id: subject,
                group_id: group,
                goal: spec,
            },
            in_project,
            captured: in_project,
            quality_bars: Vec::new(),
            unknown_for_bar: 0,
            below_bar: GoalTally::default(),
        }
    }

    /// PRJ-AC-13: Panel 1 at 5 h and Panel 2 at 3 h of Ha 5 h goals reads
    /// incomplete, with Panel 2 as the weakest.
    #[test]
    fn a_mosaic_subject_shows_its_weakest_panel_and_is_incomplete() {
        let (subject, one, two) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let rows = subject_progress(&[
            goal(subject, Some(one), "Ha", 5, 5),
            goal(subject, Some(two), "Ha", 5, 3),
        ]);
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].complete);
        assert_eq!(rows[0].weakest_group, Some(two));
        let both = subject_progress(&[
            goal(subject, Some(one), "Ha", 5, 5),
            goal(subject, Some(two), "Ha", 5, 5),
        ]);
        assert!(both[0].complete);
    }

    /// PRJ-FR-03: Ha 10 h and OIII 10 h goals imply 1:1 beside the counted time.
    #[test]
    fn channels_report_goal_seconds_beside_counted_seconds() {
        let subject = Uuid::new_v4();
        let rows = subject_progress(&[
            goal(subject, None, "Ha", 10, 8),
            goal(subject, None, "OIII", 10, 2),
        ]);
        let channels = &rows[0].channels;
        assert_eq!(channels[0].goal_seconds, channels[1].goal_seconds);
        assert_eq!(channels[0].counted_seconds.0, 4 * channels[1].counted_seconds.0);
        assert_eq!(rows[0].weakest_group, None);
    }

    /// PRJ-FR-24 / PRJ-AC-13: 5 h and 3 h read out of balance at N 10, 5 h and
    /// 4 h 50 balanced; the warning stays once both goals are met.
    #[test]
    fn panel_balance_warns_outside_the_band_and_stays_after_completion() {
        let (subject, one, two) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let skewed = [goal(subject, Some(one), "Ha", 5, 5), goal(subject, Some(two), "Ha", 5, 3)];
        let warnings = balance_warnings(&skewed, 10);
        assert!(matches!(
            warnings.as_slice(),
            [ProjectWarning::PanelBalance { band_percent: 10, unit: BalanceUnit::Seconds, .. }]
        ));
        assert_eq!(balance_warnings(&skewed, 30), [], "inside a 30 % band");
        let mut near = skewed;
        near[1].in_project.seconds = Microseconds::from_whole_seconds(4 * 3600 + 3000).unwrap();
        assert_eq!(balance_warnings(&near, 10), []);
        // Both met, still unbalanced: complete, and the warning stays.
        let met = [goal(subject, Some(one), "Ha", 5, 9), goal(subject, Some(two), "Ha", 5, 5)];
        assert!(subject_progress(&met)[0].complete);
        assert_eq!(balance_warnings(&met, 10).len(), 1);
    }

    /// One panel, or panels in different channels, have nothing to balance.
    #[test]
    fn panel_balance_needs_two_panels_in_one_channel() {
        let (subject, one, two) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        assert_eq!(balance_warnings(&[goal(subject, Some(one), "Ha", 5, 1)], 10), []);
        let mixed = [goal(subject, Some(one), "Ha", 5, 5), goal(subject, Some(two), "OIII", 5, 1)];
        assert_eq!(balance_warnings(&mixed, 10), []);
        assert_eq!(balance_warnings(&[goal(subject, None, "Ha", 5, 5)], 10), []);
    }

    /// A snapshot written before `below_bar` existed still reads.
    #[test]
    fn a_goal_written_before_below_bar_deserializes_with_it_empty() {
        let mut value = serde_json::to_value(goal(Uuid::new_v4(), None, "Ha", 1, 0)).unwrap();
        value.as_object_mut().unwrap().remove("belowBar").expect("the field is written");
        let old: GoalProgress = serde_json::from_value(value).unwrap();
        assert_eq!(old.below_bar, GoalTally::default());
    }
}

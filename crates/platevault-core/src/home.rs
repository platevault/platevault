// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Home (spec 065 PRJ-FR-17, PRJ-FR-18, PRJ-FR-19, PRJ-FR-32, PRJ-AC-18/19/
//! 20/22/23, PV-PRJ-SC-05, root FR-020, LIB-AC-09; D-W27, D-W35, D-W39,
//! D-W48, D-W96, D-W100) on the [`Library`] facade: the top line and the six
//! sections in order, composed from each feature's own reads. The top line is
//! the Sessions filters' counts, so it always equals them. Home lists the open
//! Projects only, each with its pending changes and its Next action, the first
//! rule of PRJ-FR-18 that applies. Rule 2 names what keeps the Project waiting
//! on the user, in [`ProjectWait`] order: a suggestion that needs calibration,
//! the latest Apply ending Failed or Canceled, and leftovers in
//! `View (previous)/` still waiting for review. The Projects list reads each
//! open Project's pending changes and Next action the same way, asking rule
//! 3 for tonight's windows alone. Everything is read from the local catalog:
//! no account, no network and no image file. Read-only.

use std::collections::BTreeMap;

use persistence_library::{ProgressBasis, SessionFilter, SessionQuery, SessionSummary};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::goal_grades::HomePlanningUnavailable;
use crate::library::{InventoryProbe, Library};
use crate::project_progress::progress_method;
use crate::subject_deadline::deadline_night;
use crate::tonight::{Tonight, TonightQuery};
use crate::ObservingSite;
use crate::{
    AdmissionBlocker, ApplyJournal, ApplyOutcome, DeadlineState, GoalProgress, GoalShortfall,
    HomeAction, HomeProject, ImportState, LibraryError, NextAction, PreviousItemReview, Project,
    ProjectQuery, ProjectRow, ProjectSuggestion, ProjectSummary, ProjectWait, ProjectWork,
    ReadyToAdd, ReviewContext, ReviewFilter, RunState, RunningWork, ScanState, SessionAction,
    SessionFilterCounts, StorageOperationState, SubjectDeadlineProgress, TargetStatus, UnmetGoal,
    UnreviewedSession,
};

/// Home (PRJ-FR-17, root FR-020): the top line, then its six sections in
/// order.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct HomeDashboard {
    /// "N sessions need a Target · M not in any Project" (PRJ-FR-19).
    pub top_line: SessionFilterCounts,
    /// 1. Import, New Project and Plan tonight.
    pub actions: Vec<HomeAction>,
    /// 2. Open work: the open Projects, those with a subject's deadline open
    ///    first by the fewest nights left, then by name (PRJ-FR-23, PRJ-FR-32).
    pub projects: Vec<HomeProject>,
    /// 3. New sessions needing work.
    pub new_sessions: NewSessions,
    /// 4. Tonight at the default site (PLAN-FR-11).
    pub tonight: Tonight,
    /// 5. Every Target with an unmet goal in an open Project, by designation.
    pub target_status: Vec<TargetStatus>,
    /// 6. Running scans, measurement runs, imports, each Project's one
    ///    operation (Apply, Copy to Output or a Wrap up step) and the storage
    ///    operations no Project operation carries, in that order.
    pub running_work: Vec<RunningWork>,
}

/// Home's new-sessions section (PRJ-FR-17 section 3), in group order.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct NewSessions {
    /// The Sessions "Needs a Target" list.
    pub needs_target: Vec<HomeSession>,
    /// The Sessions "Not in any Project" list.
    pub not_in_project: Vec<HomeSession>,
    /// Candidates of open Projects with Unreviewed frames, by Project.
    pub unreviewed: Vec<UnreviewedSession>,
    /// Sessions open Projects suggest and don't hold, by Project.
    pub ready_to_add: Vec<ReadyToAdd>,
}

/// A Sessions row with its one-click actions.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct HomeSession {
    pub session: SessionSummary,
    pub actions: Vec<SessionAction>,
}

/// One open Project's reads that Home and the Projects list compose.
struct ProjectReads {
    project: Project,
    goals: Vec<GoalProgress>,
    /// The candidate sessions with Unreviewed frames, in candidate order,
    /// with how many.
    unreviewed: Vec<(Uuid, u64)>,
    /// The candidate sessions in the Library's Needs review queue, each once
    /// (PRJ-FR-18 rule 1): a session stays until its review is finished.
    sessions_to_review: u64,
    suggestions: Vec<ProjectSuggestion>,
    pending_changes: u64,
    /// The latest Apply, settled or not; `None` before the first.
    latest_apply: Option<ApplyJournal>,
    /// Leftovers in `View (previous)/` still waiting for review.
    unreviewed_leftovers: u64,
}

impl ProjectReads {
    /// Whether the Project has a View: an Apply installed one, or the
    /// latest Apply found one in place when it started.
    fn view_exists(&self) -> bool {
        self.latest_apply.as_ref().is_some_and(|journal| {
            journal.outcome == Some(ApplyOutcome::Applied) || journal.expected.view.is_some()
        })
    }
}

fn count(items: usize) -> u64 {
    u64::try_from(items).unwrap_or(u64::MAX)
}

impl Library {
    /// Tonight when the library's recorded criteria are corrupt: nothing
    /// computed, no seed fallback, and `CriteriaUnreadable` as the reason,
    /// so Home offers the criteria dialog, whose save replaces the row. The
    /// other sections still render.
    async fn criteria_unreadable_tonight(&self) -> Result<Tonight, LibraryError> {
        let catalog = self.catalog();
        let revision = catalog.library_plan_criteria_revision().await?;
        let site = catalog.default_site().await?;
        let reason = if site.is_some() {
            HomePlanningUnavailable::CriteriaUnreadable
        } else {
            HomePlanningUnavailable::NoSite
        };
        Ok(Tonight {
            site: site.as_ref().map(ObservingSite::basis),
            time_zone: site.as_ref().map(|site| site.time_zone.clone()),
            night: None,
            criteria: crate::tonight::unreadable_criteria(revision),
            goals: Vec::new(),
            next_good_night: None,
            windows: Vec::new(),
            moon: None,
            darkness: None,
            moon_limits: Vec::new(),
            method: crate::planning::METHOD.into(),
            unavailable_reason: Some(reason),
        })
    }

    /// Home: the top line, then Actions, the open Projects, New sessions,
    /// Tonight for `tonight` under Home's stored criteria, Target status and
    /// Running work. Read-only.
    ///
    /// # Errors
    /// `InvalidInput` for a night outside the supported calendar;
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn home_dashboard(
        &self,
        tonight: &TonightQuery,
    ) -> Result<HomeDashboard, LibraryError> {
        self.home_dashboard_between(tonight, || async {}).await
    }

    // `between` runs after the Projects' snapshot and before their other
    // reads and Tonight; production passes a no-op.
    async fn home_dashboard_between<F, Fut>(
        &self,
        tonight: &TonightQuery,
        between: F,
    ) -> Result<HomeDashboard, LibraryError>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = ()>,
    {
        let catalog = self.catalog();
        let top_line = catalog.session_filter_counts(InventoryProbe::default()).await?;
        let needs_target =
            self.home_sessions(SessionFilter::NeedsTarget, &[SessionAction::ChooseTarget]).await?;
        let not_in_project = self
            .home_sessions(
                SessionFilter::NotInAnyProject,
                &[SessionAction::CreateProject, SessionAction::AddToProject],
            )
            .await?;
        let mut open = Vec::new();
        let every = self.every_open_project().await?;
        between().await;
        for (summary, project, progress) in every {
            let reads = self.project_reads_with(project, progress).await?;
            open.push((summary, reads));
        }
        // Tonight reads its own goals, names and badges in one snapshot, so
        // a rename after the Projects above cannot give it two names.
        let tonight = if catalog.library_criteria_corrupt().await? {
            self.criteria_unreadable_tonight().await?
        } else {
            self.tonight(tonight).await?
        };
        let night = deadline_night(catalog.default_site().await?.as_ref())?;
        let mut projects = Vec::new();
        let mut unreviewed = Vec::new();
        let mut ready_to_add = Vec::new();
        let mut status: BTreeMap<(String, Uuid), Vec<UnmetGoal>> = BTreeMap::new();
        for (summary, reads) in open {
            unreviewed.extend(unreviewed_sessions(&reads));
            ready_to_add.extend(ready_to_add_sessions(&reads));
            for (target, goal) in unmet_goals(&reads) {
                status.entry(target).or_default().push(goal);
            }
            let next = next_action(&reads, |target| tonight.has_window(target));
            let deadlines: Vec<SubjectDeadlineProgress> = reads
                .project
                .subjects
                .iter()
                .filter_map(|subject| {
                    subject.deadline.map(|deadline| SubjectDeadlineProgress {
                        subject_id: subject.id,
                        progress: deadline.progress(night),
                    })
                })
                .collect();
            let nights_left = deadlines.iter().filter_map(|entry| entry.progress.urgency()).min();
            let deadline = shown_deadline(&deadlines);
            projects.push(HomeProject {
                project: summary,
                pending_changes: reads.pending_changes,
                next,
                goals: reads.goals,
                nights_left,
                deadline,
            });
        }
        // Stable, so Projects without an open deadline keep their name order.
        projects.sort_by_key(|project| project.nights_left.unwrap_or(u32::MAX));
        let target_status = status
            .into_iter()
            .map(|((designation, target_id), goals)| TargetStatus { target_id, designation, goals })
            .collect();
        Ok(HomeDashboard {
            top_line,
            actions: HomeAction::ALL.to_vec(),
            projects,
            new_sessions: NewSessions { needs_target, not_in_project, unreviewed, ready_to_add },
            tonight,
            target_status,
            running_work: self.running_work().await?,
        })
    }

    /// The Projects list (PRJ-FR-32): `query`'s Projects, each open one with
    /// its pending changes and its Next action read as Home reads them, rule
    /// 3 against tonight's windows at the default site under Home's stored
    /// criteria. Read-only.
    ///
    /// # Errors
    /// `InvalidInput` for an unbundled zone or a night outside the supported
    /// calendar; `PersistenceFailure` when the catalog cannot be read.
    pub async fn project_rows(
        &self,
        query: &ProjectQuery,
    ) -> Result<Vec<ProjectRow>, LibraryError> {
        let mut listed = Vec::new();
        for project in self.catalog().list_projects(query).await? {
            let reads = if project.lifecycle.is_open() {
                Some(self.project_reads(project.id).await?)
            } else {
                None
            };
            listed.push((project, reads));
        }
        let targets = listed.iter().filter_map(|(_, reads)| reads.as_ref()).flat_map(unmet_targets);
        let windows =
            self.tonight_window_targets(&TonightQuery::default(), &targets.collect()).await?;
        Ok(listed
            .into_iter()
            .map(|(project, reads)| ProjectRow {
                project,
                work: reads.map(|reads| ProjectWork {
                    pending_changes: reads.pending_changes,
                    next: next_action(&reads, |target| windows.contains(&target)),
                }),
            })
            .collect())
    }

    // Every open Project's summary, saved Project and progress basis, every
    // page in one read transaction, released before any other detail is
    // read: a rename committed between two pages cannot move a Project past
    // the reader, and a row's deadline and goals are those of its revision.
    async fn every_open_project(
        &self,
    ) -> Result<Vec<(ProjectSummary, Project, ProgressBasis)>, LibraryError> {
        let mut snapshot = self.catalog().read_snapshot().await?;
        let summaries = snapshot.open_project_summaries().await?;
        let method = progress_method();
        let mut all = Vec::with_capacity(summaries.len());
        for summary in summaries {
            let project = snapshot.project(summary.id).await?;
            let progress = snapshot.project_progress_basis(summary.id, &method).await?;
            all.push((summary, project, progress));
        }
        snapshot.release().await?;
        Ok(all)
    }

    async fn home_sessions(
        &self,
        filter: SessionFilter,
        actions: &[SessionAction],
    ) -> Result<Vec<HomeSession>, LibraryError> {
        let query = SessionQuery { filter: Some(filter), ..SessionQuery::default() };
        let listed = self.catalog().list_sessions(&query).await?;
        Ok(listed
            .into_iter()
            .map(|session| HomeSession { session, actions: actions.to_vec() })
            .collect())
    }

    async fn project_reads(&self, id: Uuid) -> Result<ProjectReads, LibraryError> {
        let catalog = self.catalog();
        let project = catalog.project(id).await?;
        // The progress basis carries the suggestions it counted, so they are
        // derived once.
        let progress = catalog.project_progress_basis(id, &progress_method()).await?;
        self.project_reads_with(project, progress).await
    }

    // The reads after `project` and `progress`, which the caller read.
    async fn project_reads_with(
        &self,
        project: Project,
        progress: ProgressBasis,
    ) -> Result<ProjectReads, LibraryError> {
        let catalog = self.catalog();
        let id = project.id;
        let unreviewed = catalog.candidate_unreviewed_frames(id).await?;
        let sessions_to_review = catalog.candidate_sessions_needing_review(id).await?;
        let pending_changes = count(catalog.project_pending_changes(id).await?.len());
        let latest_apply = catalog.latest_apply_journal(id).await?;
        let leftovers = catalog.previous_items(id).await?;
        let unreviewed_leftovers = count(
            leftovers.iter().filter(|item| item.review == PreviousItemReview::Pending).count(),
        );
        Ok(ProjectReads {
            project,
            goals: progress.goals,
            unreviewed,
            sessions_to_review,
            suggestions: progress.suggestions,
            pending_changes,
            latest_apply,
            unreviewed_leftovers,
        })
    }

    /// Every Running operation, each kind through its feature's own read; one
    /// that ended since the snapshot is left out. A Project's operation is
    /// listed once, with the storage operation it carries.
    async fn running_work(&self) -> Result<Vec<RunningWork>, LibraryError> {
        let catalog = self.catalog();
        let running = catalog.running_operations().await?;
        let mut work = Vec::new();
        for id in running.scans {
            let scan = catalog.scan_status(id).await?;
            if scan.state == ScanState::Running {
                work.push(RunningWork::Scan {
                    operation_id: scan.id,
                    location_id: scan.location_id,
                    progress: scan.progress,
                    started_at: scan.started_at,
                });
            }
        }
        for id in running.measurements {
            let run = catalog.measurement_run(id).await?;
            if run.state == RunState::Running {
                work.push(RunningWork::Measurement {
                    operation_id: run.operation_id,
                    counters: run.counters,
                    started_at: run.started_at,
                });
            }
        }
        for id in running.imports {
            let import = catalog.import_record(id).await?;
            if import.state == ImportState::Running {
                work.push(RunningWork::Import {
                    import_id: import.id,
                    source_path: import.source_path,
                    updated_at: import.updated_at,
                });
            }
        }
        for running in running.projects {
            work.push(RunningWork::Project {
                operation: running.operation,
                project_name: running.project_name,
            });
        }
        for id in running.storage {
            let operation = catalog.storage_operation(id).await?;
            if operation.state == StorageOperationState::Running {
                work.push(RunningWork::Storage {
                    operation_id: operation.id,
                    action: operation.kind,
                    items: count(operation.items.len()),
                    updated_at: operation.updated_at,
                });
            }
        }
        Ok(work)
    }
}

/// The first rule of PRJ-FR-18 that applies to the open Project, rule 3
/// asking `has_window` whether a Target has a window tonight.
/// The deadline an Open work row shows (PRJ-FR-23): the open one with the
/// fewest nights left, else the season that opens soonest, else the one that
/// passed last; the first subject of a tie.
fn shown_deadline(deadlines: &[SubjectDeadlineProgress]) -> Option<SubjectDeadlineProgress> {
    let key = |entry: &&SubjectDeadlineProgress| {
        let progress = &entry.progress;
        match progress.state {
            DeadlineState::Open => (0, i64::from(progress.nights_left)),
            DeadlineState::Upcoming => (1, i64::from(progress.opens_in)),
            DeadlineState::Passed => (2, -i64::from(progress.deadline.last().to_julian_day())),
        }
    };
    deadlines.iter().min_by_key(key).copied()
}

fn next_action(reads: &ProjectReads, has_window: impl Fn(Uuid) -> bool) -> NextAction {
    let sessions = reads.sessions_to_review;
    if sessions > 0 {
        return NextAction::ReviewNewFrames {
            sessions,
            context: ReviewContext::ProjectCandidates { project_id: reads.project.id },
            filter: ReviewFilter::Unreviewed,
        };
    }
    let waits = project_waits(reads);
    if let Some(first) = waits.first() {
        return NextAction::WaitsOnUser { step: first.step(), waits };
    }
    let target_ids: Vec<Uuid> = unmet_targets(reads).filter(|target| has_window(*target)).collect();
    if !target_ids.is_empty() {
        return NextAction::PlanTonight { target_ids };
    }
    if reads.pending_changes > 0 {
        NextAction::ApplyChanges { changes: reads.pending_changes }
    } else if reads.view_exists() {
        NextAction::OpenView
    } else {
        NextAction::AddSessions
    }
}

/// The subjects' Targets with a goal unmet in project, in subject order:
/// Next rule 3's Targets before tonight's windows narrow them.
fn unmet_targets(reads: &ProjectReads) -> impl Iterator<Item = Uuid> + '_ {
    reads
        .project
        .subjects
        .iter()
        .filter(|subject| {
            reads.goals.iter().any(|goal| goal.goal.subject_id == subject.id && !goal.met)
        })
        .map(|subject| subject.target_id)
}

fn project_waits(reads: &ProjectReads) -> Vec<ProjectWait> {
    let mut waits: Vec<ProjectWait> = reads
        .suggestions
        .iter()
        .filter(|suggestion| {
            suggestion
                .blockers
                .iter()
                .any(|blocker| matches!(blocker, AdmissionBlocker::CalibrationUnsettled { .. }))
        })
        .map(|suggestion| ProjectWait::SuggestionNeedsCalibration {
            session_id: suggestion.session_id,
        })
        .collect();
    if let Some(journal) = &reads.latest_apply {
        if let Some(outcome @ (ApplyOutcome::Failed | ApplyOutcome::Canceled)) = journal.outcome {
            waits.push(ProjectWait::ApplyNotFinished {
                operation_id: journal.operation_id,
                outcome,
            });
        }
    }
    if reads.unreviewed_leftovers > 0 {
        waits.push(ProjectWait::PreviousViewHolds { files: reads.unreviewed_leftovers });
    }
    waits
}

/// The Project's candidate sessions with Unreviewed frames, in candidate
/// order.
fn unreviewed_sessions(reads: &ProjectReads) -> Vec<UnreviewedSession> {
    let project_id = reads.project.id;
    let review = SessionAction::ReviewFrames {
        context: ReviewContext::ProjectCandidates { project_id },
        filter: ReviewFilter::Unreviewed,
    };
    reads
        .unreviewed
        .iter()
        .map(|&(session_id, frames)| UnreviewedSession {
            project_id,
            session_id,
            frames,
            actions: vec![review],
        })
        .collect()
}

/// The Project's suggestions (PRJ-FR-09, PRJ-FR-19): Ready sessions it
/// doesn't hold, each offered as opening the Project's suggestions with what
/// keeps it out for now. A suggestion is never added by itself.
fn ready_to_add_sessions(reads: &ProjectReads) -> Vec<ReadyToAdd> {
    let project_id = reads.project.id;
    reads
        .suggestions
        .iter()
        .map(|suggestion| ReadyToAdd {
            project_id,
            suggestion: suggestion.clone(),
            actions: vec![SessionAction::OpenSuggestions { project_id }],
        })
        .collect()
}

/// Each unmet goal with what it still needs, keyed by its subject Target's
/// designation and id.
fn unmet_goals(reads: &ProjectReads) -> Vec<((String, Uuid), UnmetGoal)> {
    reads
        .goals
        .iter()
        .filter_map(|progress| {
            let still_needed = GoalShortfall::of(progress)?;
            let subject = reads
                .project
                .subjects
                .iter()
                .find(|subject| subject.id == progress.goal.subject_id)?;
            let goal = UnmetGoal {
                project_id: reads.project.id,
                project_name: reads.project.name.clone(),
                progress: progress.clone(),
                still_needed,
            };
            Some(((subject.designation.clone(), subject.target_id), goal))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use time::macros::date;
    use uuid::Uuid;

    use crate::library::Library;
    use crate::targets::{user_target, ObjectType, UserTargetInput, ICRS_FRAME};
    use crate::tonight::TonightQuery;
    use crate::{
        AssociationState, ColorKind, Equipment, GoalInput, GoalSpec, PlanCriteriaValues, Project,
        ProjectInput, Provenance, SiteInput, SkyCoordinates, SubjectDeadline, SubjectInput,
    };

    /// A Library with a default site, Home criteria and one open Project
    /// "Old" whose subject has no deadline, at its first revision.
    async fn open_project(dir: &std::path::Path) -> (std::sync::Arc<Library>, Project, Uuid) {
        let library = Library::open(&dir.join("library.sqlite"), None).await.unwrap();
        let catalog = library.catalog();
        let site = SiteInput {
            name: "Backyard".into(),
            latitude_deg: 52.09,
            longitude_deg: 5.12,
            elevation_m: None,
            time_zone: "Europe/Amsterdam".into(),
            obstruction_floor_deg: None,
        };
        let site = catalog.save_site(None, None, &site).await.unwrap().site;
        catalog.set_default_site(Some(site.id), 0).await.unwrap();
        let mut criteria = PlanCriteriaValues::SEED;
        criteria.min_duration_minutes = 30;
        catalog
            .save_library_plan_criteria(
                catalog.library_plan_criteria().await.unwrap().revision,
                &criteria,
            )
            .await
            .unwrap();
        let candidate = user_target(&UserTargetInput {
            designation: "Subject".into(),
            aliases: Vec::new(),
            common_name: None,
            object_type: ObjectType::EmissionNebula,
            coordinates: Some(SkyCoordinates {
                ra_deg: 314.7,
                dec_deg: 44.5,
                frame: ICRS_FRAME.into(),
            }),
        })
        .unwrap();
        catalog.save_target(&candidate, None).await.unwrap();
        let subject = candidate.id;
        let rig = Equipment {
            id: Uuid::new_v4(),
            name: "Esprit 100 + OSC".into(),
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
        };
        let rig = catalog.save_equipment(&rig, None).await.unwrap().id;
        let input = ProjectInput {
            name: "Old".into(),
            notes: None,
            subjects: vec![SubjectInput { target_id: subject, name: None }],
            rig_ids: vec![rig],
            goals: vec![GoalInput {
                target_id: subject,
                group_id: None,
                goal: GoalSpec::Integration {
                    channel: None,
                    goal_seconds: 36_000,
                    quality_bars: Vec::new(),
                },
            }],
        };
        let project = catalog.create_project(&input).await.unwrap();
        (library, project, subject)
    }

    /// Home's Tonight takes its goals' Project names and its windows' Project
    /// badges from one snapshot: a rename from Old to New committed after
    /// Home read its Projects shows New in both, never Old beside New.
    #[tokio::test]
    async fn homes_tonight_names_a_renamed_project_once() {
        let temp = tempfile::tempdir().unwrap();
        let (library, project, subject) = open_project(temp.path()).await;
        let catalog = library.catalog();
        let query = TonightQuery { night: Some(date!(2026 - 11 - 09)) };

        let home = library
            .home_dashboard_between(&query, || async {
                catalog.update_project(project.id, project.revision, "New", None).await.unwrap();
            })
            .await
            .unwrap();
        let tonight = &home.tonight;
        let goals: Vec<&str> =
            tonight.goals.iter().map(|grade| grade.project_name.as_str()).collect();
        let badges: Vec<&str> = tonight
            .windows
            .iter()
            .filter(|window| window.target_id == subject)
            .flat_map(|window| window.projects.iter().map(|badge| badge.name.as_str()))
            .collect();
        assert!(!goals.is_empty() && !badges.is_empty(), "a goal and a window: {tonight:?}");
        assert_eq!((goals, badges), (vec!["New"], vec!["New"]), "one name for one Project");
    }

    /// An Open work row reads its revision, deadline and goals from one
    /// snapshot: a deadline saved after Home read the Project's revision 1
    /// leaves the row at revision 1 with no deadline, never revision 1 with
    /// revision 2's deadline.
    #[tokio::test]
    async fn an_open_work_row_reads_one_revision() {
        let temp = tempfile::tempdir().unwrap();
        let (library, project, subject) = open_project(temp.path()).await;
        let catalog = library.catalog();
        let night = time::OffsetDateTime::now_utc().date() + time::Duration::days(30);
        let deadline = SubjectDeadline::FinishBy { night };

        let home = library
            .home_dashboard_between(&TonightQuery::default(), || async {
                catalog
                    .set_subject_deadline(project.id, project.revision, subject, Some(deadline))
                    .await
                    .unwrap();
            })
            .await
            .unwrap();
        let [row] = home.projects.as_slice() else { panic!("{:?}", home.projects) };
        assert_eq!(
            (row.project.revision, row.deadline, row.nights_left),
            (project.revision, None, None),
            "revision {} without a deadline",
            project.revision
        );
        let saved = catalog.project(project.id).await.unwrap();
        assert_eq!(
            (saved.revision, saved.subjects[0].deadline),
            (project.revision + 1, Some(deadline))
        );
    }

    /// Project progress reads its revision and deadlines from one snapshot:
    /// a deadline saved after the progress basis was read leaves the reply at
    /// the basis's revision with no deadline.
    #[tokio::test]
    async fn project_progress_reads_one_revision() {
        let temp = tempfile::tempdir().unwrap();
        let (library, project, subject) = open_project(temp.path()).await;
        let catalog = library.catalog();
        let night = time::OffsetDateTime::now_utc().date() + time::Duration::days(30);
        let deadline = SubjectDeadline::FinishBy { night };

        let progress = library
            .project_progress_between(project.id, || async {
                catalog
                    .set_subject_deadline(project.id, project.revision, subject, Some(deadline))
                    .await
                    .unwrap();
            })
            .await
            .unwrap();
        assert_eq!(
            (progress.revision, progress.deadlines.len()),
            (project.revision, 0),
            "revision {} without a deadline",
            project.revision
        );
        let saved = catalog.project(project.id).await.unwrap();
        assert_eq!(saved.subjects[0].deadline, Some(deadline), "the deadline was saved");
    }
}

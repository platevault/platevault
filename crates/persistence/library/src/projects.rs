// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Project records (spec 065) on the catalog's single serialized writer. Every
//! Project write is one `BEGIN IMMEDIATE` transaction that checks the expected
//! Project revision and every record it names, writes only the Project tables
//! and adds one to the revision. Suggestions (candidates) are derived on read
//! over `live_assets`; the sessions a Project holds are its inputs
//! (`project_inputs`). Nothing here reads or writes an image file or changes a
//! library record.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use platevault_model::{
    builtin_goal_templates, validate_balance_band, validate_goals, validate_project_name,
    validate_rigs, validate_subjects, ApplicableQuality, Asset, AssetReference, Availability,
    CaptureInclusion, CaptureMetadata, ColorKind, DeadlineRule, DuplicateRequest, EntrySource,
    ExclusionBasis, GoalIdentity, GoalInput, GoalProgress, GoalSpec, GoalTally, GoalTemplate,
    GoalTemplateInput, HoldingProject, InclusionBasis, LibraryError, MeasurementMethod,
    MeasurementOutcome, MeasurementRecord, MetricId, MetricState, MetricValue, Microseconds,
    Project, ProjectCandidate, ProjectDesired, ProjectGoal, ProjectInput, ProjectQuery,
    ProjectSubject, ProjectSuggestion, ProjectSummary, ProjectViewSettings, QualityCriterion,
    RecordValidity, ReferenceEntry, ReferenceKind, Revision, SubjectDeadline, SubjectInput, Units,
    DEFAULT_BALANCE_BAND_PERCENT,
};

use sqlx::sqlite::{SqliteConnection, SqliteRow};
use sqlx::{Connection, Row};
use target_match::{Field, Optics};
use uuid::Uuid;

use super::admission;
use super::project_inputs::{self, NewGroup};
use super::rigs::cameras::load_session_camera;
use super::{
    capture_quality, db_revision, from_json, from_text, json_ids, load_assets, load_equipment,
    load_target, measurements, next_revision, now, parse_uuid, require_revision, revision, to_json,
    to_text, CaptureView, Catalog, Result, MAX_PAGE,
};

impl Catalog {
    /// Create an open Project at revision 1 with its subjects, rigs and goals.
    /// Writes only Project rows.
    ///
    /// # Errors
    /// `InvalidInput` for invalid fields or goal scope; `NotFound` for an unsaved
    /// Target, unknown equipment, or a goal naming a Target or panel the input
    /// does not list.
    pub async fn create_project(&self, input: &ProjectInput) -> Result<Project> {
        self.create_project_from_template(input, None).await
    }

    /// [`Self::create_project`] recording the goal template the goals were
    /// copied from: the Project keeps the template's id and goals as they are
    /// now, and a subject added later with no goals of its own gets them
    /// (PRJ-FR-02, PRJ-AC-50). `None` records no template.
    ///
    /// # Errors
    /// As [`Self::create_project`]; `NotFound` for an unknown template.
    pub async fn create_project_from_template(
        &self,
        input: &ProjectInput,
        template_id: Option<Uuid>,
    ) -> Result<Project> {
        let project = write_txn!(self, |conn| {
            let id = insert_project_from_template(conn, input, template_id).await?;
            load_project(conn, id).await?
        });
        Ok(project)
    }

    /// Replace a Project's name and notes; blank notes are no notes.
    ///
    /// # Errors
    /// `Conflict` for a stale revision; `NotFound` for an unknown Project;
    /// `InvalidInput` for a blank name.
    pub async fn update_project(
        &self,
        id: Uuid,
        expected: Revision,
        name: &str,
        notes_text: Option<&str>,
    ) -> Result<Project> {
        validate_project_name(name)?;
        let project = write_txn!(self, |conn| {
            let next = next_project_revision(conn, id, expected).await?;
            sqlx::query("UPDATE projects SET name = ?2, notes = ?3 WHERE id = ?1")
                .bind(id.to_string())
                .bind(name.trim())
                .bind(notes(notes_text))
                .execute(&mut *conn)
                .await?;
            commit_revision(conn, id, next).await?;
            load_project(conn, id).await?
        });
        Ok(project)
    }

    /// Replace the subject list. A listed Target keeps its subject; an
    /// omitted subject is removed and its goals kept hidden, counted nowhere,
    /// until its Target is a subject again (D-W128). Re-pointing a subject is
    /// the same write: its old Target goes, the new one comes with any goals
    /// hidden under it (PRJ-AC-49). Suggestions follow at once; no held
    /// session changes (PRJ-FR-02).
    ///
    /// # Errors
    /// `Conflict` for a stale revision; `NotFound` for an unknown Project or an
    /// unsaved Target; `InvalidInput` for an invalid subject list.
    pub async fn set_project_subjects(
        &self,
        id: Uuid,
        expected: Revision,
        subjects: &[SubjectInput],
    ) -> Result<Project> {
        validate_subjects(subjects)?;
        let project = write_txn!(self, |conn| {
            let next = next_project_revision(conn, id, expected).await?;
            write_subjects(conn, id, subjects).await?;
            commit_revision(conn, id, next).await?;
            load_project(conn, id).await?
        });
        Ok(project)
    }

    /// Replace the rig list. Adding a rig adds its confirmed sessions to the
    /// suggestions and removing one takes them out; no held session or group
    /// changes (PRJ-FR-02).
    ///
    /// # Errors
    /// `Conflict` for a stale revision; `NotFound` for an unknown Project or
    /// equipment; `InvalidInput` for a repeated rig. An empty list is accepted
    /// (J20 S9).
    pub async fn set_project_rigs(
        &self,
        id: Uuid,
        expected: Revision,
        rig_ids: &[Uuid],
    ) -> Result<Project> {
        validate_rigs(rig_ids)?;
        let project = write_txn!(self, |conn| {
            let next = next_project_revision(conn, id, expected).await?;
            write_rigs(conn, id, rig_ids).await?;
            commit_revision(conn, id, next).await?;
            load_project(conn, id).await?
        });
        Ok(project)
    }

    /// Replace the goal list. A goal keeps its id while its subject, panel
    /// group, kind and channel stay.
    ///
    /// # Errors
    /// `Conflict` for a stale revision; `NotFound` for an unknown Project, a
    /// goal naming a Target that is no subject or an unknown group;
    /// `InvalidInput` for an invalid value, a repeated goal or a group that is
    /// not a mosaic panel.
    pub async fn set_project_goals(
        &self,
        id: Uuid,
        expected: Revision,
        goals: &[GoalInput],
    ) -> Result<Project> {
        validate_goals(goals)?;
        let project = write_txn!(self, |conn| {
            let next = next_project_revision(conn, id, expected).await?;
            write_goals(conn, id, goals).await?;
            commit_revision(conn, id, next).await?;
            load_project(conn, id).await?
        });
        Ok(project)
    }

    /// Set or clear the deadline of `target_id`'s subject (PRJ-FR-23).
    ///
    /// # Errors
    /// `Conflict` for a stale revision; `NotFound` for an unknown Project or a
    /// Target that is no subject; `InvalidInput` for a season that ends before
    /// it starts, or a Project that is not open.
    pub async fn set_subject_deadline(
        &self,
        id: Uuid,
        expected: Revision,
        target_id: Uuid,
        deadline: Option<SubjectDeadline>,
    ) -> Result<Project> {
        deadline.as_ref().map(SubjectDeadline::validate).transpose()?;
        let project = write_txn!(self, |conn| {
            let next = next_project_revision(conn, id, expected).await?;
            let Some(subject) = subject_ids(conn, id).await?.get(&target_id).copied() else {
                return Err(not_a_subject(id, target_id));
            };
            write_deadline(conn, subject, deadline).await?;
            commit_revision(conn, id, next).await?;
            load_project(conn, id).await?
        });
        Ok(project)
    }

    /// Set the Project's panel balance band, percent (PRJ-FR-24).
    ///
    /// # Errors
    /// `Conflict` for a stale revision; `NotFound` for an unknown Project;
    /// `InvalidInput` for a band over 100.
    pub async fn set_project_balance_band(
        &self,
        id: Uuid,
        expected: Revision,
        percent: u8,
    ) -> Result<Project> {
        validate_balance_band(percent)?;
        let project = write_txn!(self, |conn| {
            let next = next_project_revision(conn, id, expected).await?;
            sqlx::query("UPDATE projects SET balance_band_percent = ?2 WHERE id = ?1")
                .bind(id.to_string())
                .bind(i64::from(percent))
                .execute(&mut *conn)
                .await?;
            commit_revision(conn, id, next).await?;
            load_project(conn, id).await?
        });
        Ok(project)
    }

    /// The Project's panel balance band, percent.
    ///
    /// # Errors
    /// `NotFound` for an unknown Project.
    pub async fn project_balance_band(&self, id: Uuid) -> Result<u8> {
        let mut conn = self.reader().await?;
        let row = sqlx::query("SELECT balance_band_percent FROM projects WHERE id = ?1")
            .bind(id.to_string())
            .fetch_optional(&mut *conn)
            .await?
            .ok_or_else(|| LibraryError::NotFound(format!("project {id}")))?;
        band_from_row(&row)
    }

    /// Copy a built-in or user template's values into the goals of one
    /// subject: of the mosaic panel group `group_id`, or the subject's own
    /// goals when `None`. A copied value replaces the same goal's value and
    /// adds the others; it does not change the template the Project was created from. Templates
    /// are never filtered by rig. A template's deadline rule sets the
    /// subject's deadline (PRJ-FR-23): its "Finish by" night, or for a season
    /// rule `season`, the Target's season window the caller read; `None` there
    /// (visible all year) clears it. A template without a rule leaves it.
    /// `template_revision` is the template revision the caller read its rule
    /// at, so a rule changed since cannot write a `season` read for another.
    ///
    /// # Errors
    /// `Conflict` for a stale Project revision, or scoped to the template
    /// when it changed since `template_revision`; `NotFound` for an unknown Project,
    /// template or group, or a Target that is no subject; `InvalidInput` for
    /// a group that is not a mosaic panel.
    pub async fn apply_goal_template(
        &self,
        id: Uuid,
        expected: Revision,
        template_id: Uuid,
        template_revision: Revision,
        target_id: Uuid,
        group_id: Option<Uuid>,
        season: Option<SubjectDeadline>,
    ) -> Result<Project> {
        let project = write_txn!(self, |conn| {
            let next = next_project_revision(conn, id, expected).await?;
            let template = load_template(conn, template_id).await?;
            require_revision(template_id, template.revision, template_revision)?;
            let Some(subject) = subject_ids(conn, id).await?.get(&target_id).copied() else {
                return Err(not_a_subject(id, target_id));
            };
            match template.deadline {
                None => {}
                Some(DeadlineRule::FinishBy { night }) => {
                    write_deadline(conn, subject, Some(SubjectDeadline::FinishBy { night }))
                        .await?;
                }
                Some(DeadlineRule::Season) => write_deadline(conn, subject, season).await?,
            }
            sqlx::query("UPDATE projects SET balance_band_percent = ?2 WHERE id = ?1")
                .bind(id.to_string())
                .bind(i64::from(template.balance_band_percent))
                .execute(&mut *conn)
                .await?;
            let mut goals = goal_inputs(conn, id).await?;
            for goal in &template.goals {
                let item = GoalInput { target_id, group_id, goal: goal.normalized() };
                let same = |existing: &GoalInput| {
                    existing.target_id == target_id
                        && existing.group_id == group_id
                        && existing.goal.identity() == goal.identity()
                };
                match goals.iter_mut().find(|existing| same(existing)) {
                    Some(existing) => *existing = item,
                    None => goals.push(item),
                }
            }
            validate_goals(&goals)?;
            write_goals(conn, id, &goals).await?;
            commit_revision(conn, id, next).await?;
            load_project(conn, id).await?
        });
        Ok(project)
    }

    /// # Errors
    /// `NotFound` for an unknown Project.
    pub async fn project(&self, id: Uuid) -> Result<Project> {
        let mut conn = self.reader().await?;
        // One snapshot, so the revision matches the lists (as `wrap_up_status`).
        let mut snapshot = conn.begin().await?;
        let project = load_project(&mut snapshot, id).await?;
        snapshot.rollback().await?;
        Ok(project)
    }

    /// Project summaries by name, optionally only those with `target_id` as a
    /// subject. The Projects Wrap up closed (Closing, Closed, Archived) are
    /// listed only with `include_closed` (PRJ-FR-32). No suggestion or
    /// progress is computed.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn list_projects(&self, query: &ProjectQuery) -> Result<Vec<ProjectSummary>> {
        let mut conn = self.reader().await?;
        read_project_summaries(&mut conn, query, || async {}).await
    }

    /// Every Project holding `session_id`, whatever its lifecycle, in name then
    /// id order: one indexed read of `project_sessions`, never capped.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn projects_holding_session(&self, session_id: Uuid) -> Result<Vec<HoldingProject>> {
        let mut conn = self.reader().await?;
        sqlx::query(
            "SELECT p.id, p.name FROM project_sessions ps \
             JOIN projects p ON p.id = ps.project_id \
             WHERE ps.session_id = ?1 ORDER BY p.name, p.id",
        )
        .bind(session_id.to_string())
        .fetch_all(&mut *conn)
        .await?
        .iter()
        .map(|row| {
            Ok(HoldingProject {
                id: parse_uuid(&row.try_get::<String, _>("id")?)?,
                name: row.try_get("name")?,
            })
        })
        .collect()
    }

    /// The Project's candidates, derived now: every current session whose Target
    /// counts as confirmed and is a subject's Target, and whose confirmed rig is a
    /// Project rig, with its frames outside the Trash, whether the Project holds it
    /// or not. An OBJECT header or an unevidenced suggestion counts for nothing.
    /// In subject, rig and session order.
    ///
    /// # Errors
    /// `NotFound` for an unknown Project.
    pub async fn project_candidates(&self, id: Uuid) -> Result<Vec<ProjectCandidate>> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        require_project(&mut snapshot, id).await?;
        let found = candidates(&mut snapshot, id).await?;
        snapshot.rollback().await?;
        Ok(found)
    }

    /// The Projects holding any of `assets` as a copy of a capture they hold
    /// (`project_capture_copies`), each naming the asked assets it holds, at
    /// its Project revision. Suggestions are derived and hold nothing.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn project_references(&self, assets: &BTreeSet<Uuid>) -> Result<Vec<AssetReference>> {
        if assets.is_empty() {
            return Ok(Vec::new());
        }
        let mut conn = self.reader().await?;
        let rows = sqlx::query(
            "SELECT p.id AS project_id, p.name, p.revision, c.asset_id \
             FROM project_capture_copies c JOIN projects p ON p.id = c.project_id \
             WHERE c.asset_id IN (SELECT value FROM json_each(?1)) \
             ORDER BY p.id, c.asset_id",
        )
        .bind(json_ids(assets)?)
        .fetch_all(&mut *conn)
        .await?;
        let mut references: BTreeMap<Uuid, AssetReference> = BTreeMap::new();
        for row in &rows {
            let id = parse_uuid(&row.try_get::<String, _>("project_id")?)?;
            let asset = parse_uuid(&row.try_get::<String, _>("asset_id")?)?;
            if let Some(reference) = references.get_mut(&id) {
                reference.asset_ids.push(asset);
            } else {
                references.insert(
                    id,
                    AssetReference {
                        kind: ReferenceKind::Project,
                        id,
                        name: row.try_get("name")?,
                        revision: revision(row.try_get("revision")?)?,
                        asset_ids: vec![asset],
                        entries: Vec::new(),
                    },
                );
            }
        }
        Ok(references.into_values().collect())
    }

    /// The Projects whose installed View has an entry placing any of `assets`,
    /// each naming the asked assets those entries place and every such entry
    /// by its own path, at the View's generation. A View being built or kept
    /// as previous is not the Project's View yet or any longer; a Project that
    /// never applied one has no View and names nothing.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read, or when a View
    /// placing one of `assets` is damaged: an entry with no View header, or an
    /// installed entry that does not decode or disagrees with its index. The
    /// failure names the Project whose View it is.
    pub async fn view_references(&self, assets: &BTreeSet<Uuid>) -> Result<Vec<AssetReference>> {
        if assets.is_empty() {
            return Ok(Vec::new());
        }
        let mut conn = self.reader().await?;
        read_view_references(&mut conn, assets, || async {}).await
    }

    /// The built-in templates in display order, then the user templates by name.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn goal_templates(&self) -> Result<Vec<GoalTemplate>> {
        let mut conn = self.reader().await?;
        let rows = sqlx::query(
            "SELECT id, name, goals, revision, deadline, balance_band_percent \
             FROM goal_templates ORDER BY name, id",
        )
        .fetch_all(&mut *conn)
        .await?;
        let mut templates = builtin_goal_templates();
        for row in &rows {
            templates.push(template_from_row(row)?);
        }
        Ok(templates)
    }

    /// Save a user template: `None` creates it at revision 1, `Some` updates it by
    /// CAS. No Project changes.
    ///
    /// # Errors
    /// `InvalidInput` for invalid fields or a built-in id; `NotFound` for an
    /// unknown id; `Conflict` for a stale revision.
    pub async fn save_goal_template(
        &self,
        input: &GoalTemplateInput,
        expected: Option<Revision>,
    ) -> Result<GoalTemplate> {
        input.validate()?;
        let band = input.balance_band_percent.unwrap_or(DEFAULT_BALANCE_BAND_PERCENT);
        validate_balance_band(band)?;
        let id = input.id.unwrap_or_else(Uuid::new_v4);
        require_user_template(id)?;
        let goals: Vec<GoalSpec> = input.goals.iter().map(GoalSpec::normalized).collect();
        let saved = audited_write!(
            self,
            &crate::settings_audit::GOAL_TEMPLATES,
            crate::settings_audit::goal_templates_snapshot,
            |conn| {
                let current: Option<i64> =
                    sqlx::query_scalar("SELECT revision FROM goal_templates WHERE id = ?1")
                        .bind(id.to_string())
                        .fetch_optional(&mut *conn)
                        .await?;
                let next = match (input.id, current) {
                    (None, _) => 1,
                    (Some(_), current) => next_revision(id, current, expected, "goal template")?,
                };
                sqlx::query(
                    "INSERT INTO goal_templates (id, name, goals, revision, updated_at, deadline, \
                 balance_band_percent) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) \
                 ON CONFLICT (id) DO UPDATE SET \
                 name = excluded.name, goals = excluded.goals, revision = excluded.revision, \
                 updated_at = excluded.updated_at, deadline = excluded.deadline, \
                 balance_band_percent = excluded.balance_band_percent",
                )
                .bind(id.to_string())
                .bind(input.name.trim())
                .bind(to_json(&goals)?)
                .bind(db_revision(next)?)
                .bind(now()?)
                .bind(input.deadline.as_ref().map(to_json).transpose()?)
                .bind(i64::from(band))
                .execute(&mut *conn)
                .await?;
                load_template(conn, id).await?
            }
        );
        Ok(saved)
    }

    /// Delete a user template. Projects keep the values copied from it.
    ///
    /// # Errors
    /// `InvalidInput` for a built-in id; `NotFound` for an unknown id; `Conflict`
    /// for a stale revision.
    pub async fn delete_goal_template(&self, id: Uuid, expected: Revision) -> Result<()> {
        require_user_template(id)?;
        audited_write!(
            self,
            &crate::settings_audit::GOAL_TEMPLATES,
            crate::settings_audit::goal_templates_snapshot,
            |conn| {
                let current: Option<i64> =
                    sqlx::query_scalar("SELECT revision FROM goal_templates WHERE id = ?1")
                        .bind(id.to_string())
                        .fetch_optional(&mut *conn)
                        .await?;
                let current = current
                    .map(revision)
                    .transpose()?
                    .ok_or_else(|| LibraryError::NotFound(format!("goal template {id}")))?;
                require_revision(id, current, expected)?;
                sqlx::query("DELETE FROM goal_templates WHERE id = ?1")
                    .bind(id.to_string())
                    .execute(&mut *conn)
                    .await?;
            }
        );
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Writes
// ---------------------------------------------------------------------------

/// Notes as given; blank notes are no notes.
fn notes(text: Option<&str>) -> Option<&str> {
    text.filter(|notes| !notes.trim().is_empty())
}

fn count(row: &SqliteRow, column: &str) -> Result<u64> {
    let value: i64 = row.try_get(column)?;
    u64::try_from(value)
        .map_err(|_| LibraryError::PersistenceFailure(format!("corrupt {column} count {value}")))
}

fn not_a_subject(project: Uuid, target: Uuid) -> LibraryError {
    LibraryError::NotFound(format!("Target {target} is not a subject of project {project}"))
}

/// A new open Project at revision 1 with `input`'s subjects, rigs and goals,
/// in the caller's transaction: its id.
///
/// # Errors
/// As [`Catalog::create_project`].
pub async fn insert_project(conn: &mut SqliteConnection, input: &ProjectInput) -> Result<Uuid> {
    insert_project_from_template(conn, input, None).await
}

/// [`insert_project`] recording `template_id`'s goals on the Project, after its
/// subjects and goals are written so that creating applies none of them.
///
/// # Errors
/// As [`insert_project`]; `NotFound` for an unknown template.
pub async fn insert_project_from_template(
    conn: &mut SqliteConnection,
    input: &ProjectInput,
    template_id: Option<Uuid>,
) -> Result<Uuid> {
    input.validate()?;
    let id = Uuid::new_v4();
    let at = now()?;
    // A new Project starts in the Settings default View mode.
    let (settings, _) = crate::workflow_settings::read_workflow_settings(conn).await?;
    sqlx::query(
        "INSERT INTO projects (id, name, notes, revision, created_at, updated_at, view_mode) \
         VALUES (?1, ?2, ?3, 1, ?4, ?4, ?5)",
    )
    .bind(id.to_string())
    .bind(input.name.trim())
    .bind(notes(input.notes.as_deref()))
    .bind(&at)
    .bind(to_text(&settings.view_mode)?)
    .execute(&mut *conn)
    .await?;
    write_subjects(conn, id, &input.subjects).await?;
    write_rigs(conn, id, &input.rig_ids).await?;
    write_goals(conn, id, &input.goals).await?;
    if let Some(template_id) = template_id {
        let template = load_template(conn, template_id).await?;
        sqlx::query(
            "UPDATE projects SET goal_template_id = ?2, goal_template_goals = ?3, \
             balance_band_percent = ?4 WHERE id = ?1",
        )
        .bind(id.to_string())
        .bind(template_id.to_string())
        .bind(to_json(&template.goals)?)
        .bind(i64::from(template.balance_band_percent))
        .execute(&mut *conn)
        .await?;
    }
    Ok(id)
}

pub async fn require_project(conn: &mut SqliteConnection, id: Uuid) -> Result<Revision> {
    let current: Option<i64> = sqlx::query_scalar("SELECT revision FROM projects WHERE id = ?1")
        .bind(id.to_string())
        .fetch_optional(&mut *conn)
        .await?;
    current
        .map(revision)
        .transpose()?
        .ok_or_else(|| LibraryError::NotFound(format!("project {id}")))
}

/// The revision a write of Project `id` commits, after checking `expected`.
pub async fn next_project_revision(
    conn: &mut SqliteConnection,
    id: Uuid,
    expected: Revision,
) -> Result<Revision> {
    let current = require_project(conn, id).await?;
    require_revision(id, current, expected)?;
    Ok(current + 1)
}

pub async fn commit_revision(conn: &mut SqliteConnection, id: Uuid, next: Revision) -> Result<()> {
    sqlx::query("UPDATE projects SET revision = ?2, updated_at = ?3 WHERE id = ?1")
        .bind(id.to_string())
        .bind(db_revision(next)?)
        .bind(now()?)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// The Project's subjects by Target: each one's id.
async fn subject_ids(conn: &mut SqliteConnection, project: Uuid) -> Result<HashMap<Uuid, Uuid>> {
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT target_id, id FROM project_subjects WHERE project_id = ?1")
            .bind(project.to_string())
            .fetch_all(&mut *conn)
            .await?;
    rows.iter().map(|(target, id)| Ok((parse_uuid(target)?, parse_uuid(id)?))).collect()
}

/// Keep each listed Target's subject and remove the rest, keeping their goals
/// hidden; a Target listed again gets its hidden goals back (D-W128). A held
/// session whose subject goes stays, on the Target it joined on (PRJ-FR-02).
async fn write_subjects(
    conn: &mut SqliteConnection,
    project: Uuid,
    subjects: &[SubjectInput],
) -> Result<()> {
    for subject in subjects {
        load_target(conn, subject.target_id).await?;
    }
    let stored = subject_ids(conn, project).await?;
    let listed: BTreeSet<Uuid> = subjects.iter().map(|subject| subject.target_id).collect();
    for (target, removed) in stored.iter().filter(|(target, _)| !listed.contains(target)) {
        hide_goals(conn, *removed, *target).await?;
        sqlx::query("DELETE FROM project_subjects WHERE id = ?1")
            .bind(removed.to_string())
            .execute(&mut *conn)
            .await?;
    }
    for (position, subject) in (0_i64..).zip(subjects) {
        let id = stored.get(&subject.target_id).copied().unwrap_or_else(Uuid::new_v4);
        sqlx::query(
            "INSERT INTO project_subjects (id, project_id, target_id, name, position) \
             VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (id) DO UPDATE SET \
             name = excluded.name, position = excluded.position",
        )
        .bind(id.to_string())
        .bind(project.to_string())
        .bind(subject.target_id.to_string())
        .bind(subject.label())
        .bind(position)
        .execute(&mut *conn)
        .await?;
        if !stored.contains_key(&subject.target_id) {
            restore_hidden_goals(conn, project, subject.target_id).await?;
        }
    }
    Ok(())
}

/// Give `target`'s subject, just added to `project`, the goals
/// of the template the Project was created from, when it has no goals after
/// its hidden ones came back (PRJ-AC-50), from either way a subject is added. A Project made with no template, or
/// a subject that has goals, gets none.
async fn give_template_goals(
    conn: &mut SqliteConnection,
    project: Uuid,
    target: Uuid,
) -> Result<()> {
    let stored: Option<String> =
        sqlx::query_scalar("SELECT goal_template_goals FROM projects WHERE id = ?1")
            .bind(project.to_string())
            .fetch_one(&mut *conn)
            .await?;
    let Some(stored) = stored else { return Ok(()) };
    let has_goals: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM project_goals g JOIN project_subjects s ON s.id = g.subject_id \
         WHERE s.project_id = ?1 AND s.target_id = ?2)",
    )
    .bind(project.to_string())
    .bind(target.to_string())
    .fetch_one(&mut *conn)
    .await?;
    if has_goals {
        return Ok(());
    }
    let template_goals: Vec<GoalSpec> = from_json(&stored)?;
    let mut goals = goal_inputs(conn, project).await?;
    goals.extend(template_goals.iter().map(|goal| GoalInput {
        target_id: target,
        group_id: None,
        goal: goal.normalized(),
    }));
    validate_goals(&goals)?;
    write_goals(conn, project, &goals).await
}

/// Move the goals of `subject`, the subject of `target`, into the Project's
/// hidden goals with their ids (D-W128): no read counts or shows them.
async fn hide_goals(conn: &mut SqliteConnection, subject: Uuid, target: Uuid) -> Result<()> {
    sqlx::query(
        "INSERT INTO project_hidden_goals (id, project_id, target_id, group_id, kind, channel, \
         goal_seconds, goal_frames, quality_bars, position) \
         SELECT id, project_id, ?2, group_id, kind, channel, goal_seconds, goal_frames, \
         quality_bars, position FROM project_goals WHERE subject_id = ?1",
    )
    .bind(subject.to_string())
    .bind(target.to_string())
    .execute(&mut *conn)
    .await?;
    sqlx::query("DELETE FROM project_goals WHERE subject_id = ?1")
        .bind(subject.to_string())
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// Give `target`'s subject, just added to `project`, the goals it had when it
/// was removed, with their ids, after the Project's goals and in their order
/// (D-W128). A panel goal whose group is gone or no longer a panel is
/// dropped: no group is left for it.
pub async fn restore_hidden_goals(
    conn: &mut SqliteConnection,
    project: Uuid,
    target: Uuid,
) -> Result<()> {
    let next: i64 = sqlx::query_scalar(
        "SELECT coalesce(max(position) + 1, 0) FROM project_goals WHERE project_id = ?1",
    )
    .bind(project.to_string())
    .fetch_one(&mut *conn)
    .await?;
    sqlx::query(
        "INSERT INTO project_goals (id, project_id, subject_id, group_id, kind, channel, \
         goal_seconds, goal_frames, quality_bars, position) \
         SELECT h.id, h.project_id, s.id, h.group_id, h.kind, h.channel, h.goal_seconds, \
         h.goal_frames, h.quality_bars, ?3 + h.position FROM project_hidden_goals h \
         JOIN project_subjects s ON s.project_id = h.project_id AND s.target_id = h.target_id \
         WHERE h.project_id = ?1 AND h.target_id = ?2 AND (h.group_id IS NULL OR EXISTS \
         (SELECT 1 FROM project_groups g WHERE g.project_id = h.project_id \
         AND g.id = h.group_id AND g.panel = 1)) ORDER BY h.position",
    )
    .bind(project.to_string())
    .bind(target.to_string())
    .bind(next)
    .execute(&mut *conn)
    .await?;
    sqlx::query("DELETE FROM project_hidden_goals WHERE project_id = ?1 AND target_id = ?2")
        .bind(project.to_string())
        .bind(target.to_string())
        .execute(&mut *conn)
        .await?;
    give_template_goals(conn, project, target).await
}

/// Replace the rig list in order. A group on a removed rig stays with its
/// sessions until the user removes them (PRJ-FR-02).
async fn write_rigs(conn: &mut SqliteConnection, project: Uuid, rig_ids: &[Uuid]) -> Result<()> {
    for rig in rig_ids {
        load_equipment(conn, *rig).await?;
    }
    let stored: Vec<String> =
        sqlx::query_scalar("SELECT equipment_id FROM project_rigs WHERE project_id = ?1")
            .bind(project.to_string())
            .fetch_all(&mut *conn)
            .await?;
    let listed: BTreeSet<String> = rig_ids.iter().map(Uuid::to_string).collect();
    for rig in stored.iter().filter(|rig| !listed.contains(*rig)) {
        sqlx::query("DELETE FROM project_rigs WHERE project_id = ?1 AND equipment_id = ?2")
            .bind(project.to_string())
            .bind(rig)
            .execute(&mut *conn)
            .await?;
    }
    for (position, rig) in (0_i64..).zip(rig_ids) {
        sqlx::query(
            "INSERT INTO project_rigs (project_id, equipment_id, position) VALUES (?1, ?2, ?3) \
             ON CONFLICT (project_id, equipment_id) DO UPDATE SET position = excluded.position",
        )
        .bind(project.to_string())
        .bind(rig.to_string())
        .bind(position)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// A goal's stored scope (subject, panel group) and identity.
type GoalKey = (Uuid, Option<Uuid>, GoalIdentity);

/// Replace the goal list, resolving each goal's Target to its subject and its
/// group to a mosaic panel group of the Project, and keeping the id of each
/// goal whose key stays.
async fn write_goals(
    conn: &mut SqliteConnection,
    project: Uuid,
    goals: &[GoalInput],
) -> Result<()> {
    let subjects = subject_ids(conn, project).await?;
    let mut stored: HashMap<GoalKey, Uuid> = HashMap::new();
    for row in goal_rows(conn, project).await? {
        let goal = &row.goal;
        stored.insert((goal.subject_id, goal.group_id, goal.goal.identity()), goal.id);
    }
    let mut resolved = Vec::with_capacity(goals.len());
    for item in goals {
        let subject_id =
            *subjects.get(&item.target_id).ok_or_else(|| not_a_subject(project, item.target_id))?;
        if let Some(group) = item.group_id {
            require_panel_group(conn, project, group).await?;
        }
        let goal = item.goal.normalized();
        let key = (subject_id, item.group_id, goal.identity());
        let id = stored.get(&key).copied().unwrap_or_else(Uuid::new_v4);
        resolved.push(ProjectGoal { id, subject_id, group_id: item.group_id, goal });
    }
    sqlx::query("DELETE FROM project_goals WHERE project_id = ?1")
        .bind(project.to_string())
        .execute(&mut *conn)
        .await?;
    for (position, goal) in (0_i64..).zip(&resolved) {
        let (seconds, frames) = match &goal.goal {
            GoalSpec::Integration { goal_seconds, .. } => (Some(db_count(*goal_seconds)?), None),
            GoalSpec::FrameCount { goal_frames, .. } => (None, Some(db_count(*goal_frames)?)),
        };
        let quality_bars = to_json(goal.goal.quality_bars())?;
        sqlx::query(
            "INSERT INTO project_goals (id, project_id, subject_id, group_id, kind, channel, \
             goal_seconds, goal_frames, quality_bars, position) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        )
        .bind(goal.id.to_string())
        .bind(project.to_string())
        .bind(goal.subject_id.to_string())
        .bind(goal.group_id.map(|id| id.to_string()))
        .bind(goal.goal.kind_name())
        .bind(goal.goal.channel())
        .bind(seconds)
        .bind(frames)
        .bind(quality_bars)
        .bind(position)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

fn db_count(value: u64) -> Result<i64> {
    i64::try_from(value)
        .map_err(|_| LibraryError::InvalidInput(format!("goal {value} out of range")))
}

/// A goal's group must be a mosaic panel group of the Project (PRJ-FR-03,
/// PRJ-FR-29).
async fn require_panel_group(
    conn: &mut SqliteConnection,
    project: Uuid,
    group: Uuid,
) -> Result<()> {
    let panel: Option<i64> =
        sqlx::query_scalar("SELECT panel FROM project_groups WHERE id = ?1 AND project_id = ?2")
            .bind(group.to_string())
            .bind(project.to_string())
            .fetch_optional(&mut *conn)
            .await?;
    match panel {
        None => Err(LibraryError::NotFound(format!("group {group} of project {project}"))),
        Some(1) => Ok(()),
        Some(_) => Err(LibraryError::InvalidInput(format!(
            "group {group} is not a mosaic panel; only a panel group has its own goals"
        ))),
    }
}

fn require_user_template(id: Uuid) -> Result<()> {
    if builtin_goal_templates().iter().any(|template| template.id == id) {
        return Err(LibraryError::InvalidInput(format!(
            "built-in goal template {id} is read-only"
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Reads
// ---------------------------------------------------------------------------

async fn load_template(conn: &mut SqliteConnection, id: Uuid) -> Result<GoalTemplate> {
    if let Some(builtin) = builtin_goal_templates().into_iter().find(|template| template.id == id) {
        return Ok(builtin);
    }
    let row = sqlx::query(
        "SELECT id, name, goals, revision, deadline, balance_band_percent \
         FROM goal_templates WHERE id = ?1",
    )
    .bind(id.to_string())
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| LibraryError::NotFound(format!("goal template {id}")))?;
    template_from_row(&row)
}

fn template_from_row(row: &SqliteRow) -> Result<GoalTemplate> {
    Ok(GoalTemplate {
        id: parse_uuid(&row.try_get::<String, _>("id")?)?,
        name: row.try_get("name")?,
        builtin: false,
        revision: revision(row.try_get("revision")?)?,
        goals: from_json(&row.try_get::<String, _>("goals")?)?,
        deadline: optional_json(row)?,
        balance_band_percent: band_from_row(row)?,
    })
}

/// The row's `balance_band_percent`.
fn band_from_row(row: &SqliteRow) -> Result<u8> {
    u8::try_from(row.try_get::<i64, _>("balance_band_percent")?)
        .map_err(|_| LibraryError::PersistenceFailure("balance band out of range".into()))
}

/// The row's `deadline` JSON, absent when NULL.
fn optional_json<T: serde::de::DeserializeOwned>(row: &SqliteRow) -> Result<Option<T>> {
    row.try_get::<Option<String>, _>("deadline")?.as_deref().map(from_json).transpose()
}

/// Store `subject`'s deadline; `None` clears it.
async fn write_deadline(
    conn: &mut SqliteConnection,
    subject: Uuid,
    deadline: Option<SubjectDeadline>,
) -> Result<()> {
    sqlx::query("UPDATE project_subjects SET deadline = ?2 WHERE id = ?1")
        .bind(subject.to_string())
        .bind(deadline.as_ref().map(to_json).transpose()?)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// Give `project`, a duplicate of `source`, the subjects of `source` with
/// their deadlines.
async fn copy_subjects(conn: &mut SqliteConnection, project: Uuid, source: &Project) -> Result<()> {
    write_subjects(conn, project, &subject_inputs(source)).await?;
    let copies = subject_ids(conn, project).await?;
    for subject in &source.subjects {
        if let Some(&copy) = copies.get(&subject.target_id) {
            write_deadline(conn, copy, subject.deadline).await?;
        }
    }
    Ok(())
}

/// Version 42 to 43: add the goal template a Project was created from
/// (PRJ-AC-50), unset for every existing Project.
pub async fn upgrade_from_42(conn: &mut SqliteConnection) -> Result<()> {
    for statement in [
        "ALTER TABLE projects ADD COLUMN goal_template_id TEXT",
        "ALTER TABLE projects ADD COLUMN goal_template_goals TEXT",
    ] {
        sqlx::query(statement).execute(&mut *conn).await?;
    }
    Ok(())
}

/// Version 36 to 37: add the subject deadline and the goal template's
/// deadline rule (PRJ-FR-23), both unset.
pub async fn upgrade_from_36(conn: &mut SqliteConnection) -> Result<()> {
    for statement in [
        "ALTER TABLE project_subjects ADD COLUMN deadline TEXT",
        "ALTER TABLE goal_templates ADD COLUMN deadline TEXT",
    ] {
        sqlx::query(statement).execute(&mut *conn).await?;
    }
    Ok(())
}

/// [`Catalog::list_projects`] in the caller's transaction.
///
/// # Errors
/// As [`Catalog::list_projects`].
pub async fn list_projects_in(
    conn: &mut SqliteConnection,
    query: &ProjectQuery,
) -> Result<Vec<ProjectSummary>> {
    summaries_in(conn, query, || async {}).await
}

/// Every open Project's summary in name, then id order, page after page in
/// the caller's transaction, so a rename committed between two pages cannot
/// move a Project past the reader.
///
/// # Errors
/// As [`Catalog::list_projects`].
pub async fn open_project_summaries_in(conn: &mut SqliteConnection) -> Result<Vec<ProjectSummary>> {
    every_open_summary_in(conn, || async {}).await
}

// `between` runs after each non-empty page; production passes a no-op.
async fn every_open_summary_in<F, Fut>(
    conn: &mut SqliteConnection,
    mut between: F,
) -> Result<Vec<ProjectSummary>>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut all = Vec::new();
    loop {
        let offset = u32::try_from(all.len()).unwrap_or(u32::MAX);
        let query = ProjectQuery { offset, ..ProjectQuery::default() };
        let page = summaries_in(conn, &query, || async {}).await?;
        if page.is_empty() {
            return Ok(all);
        }
        all.extend(page);
        between().await;
    }
}

// One page of summaries in the caller's transaction. `between` runs after the
// page is read; production passes a no-op.
async fn summaries_in<F, Fut>(
    conn: &mut SqliteConnection,
    query: &ProjectQuery,
    between: F,
) -> Result<Vec<ProjectSummary>>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let rows = sqlx::query(
        "SELECT p.id, p.name, p.lifecycle, p.revision, \
         (SELECT count(*) FROM project_rigs r WHERE r.project_id = p.id) AS rigs, \
         (SELECT count(*) FROM project_goals g WHERE g.project_id = p.id) AS goals \
         FROM projects p WHERE (?1 IS NULL OR EXISTS (SELECT 1 FROM project_subjects s \
         WHERE s.project_id = p.id AND s.target_id = ?1)) AND (?4 OR p.lifecycle = 'open') \
         ORDER BY p.name, p.id LIMIT ?2 OFFSET ?3",
    )
    .bind(query.target_id.map(|id| id.to_string()))
    .bind(i64::from(if query.limit == 0 { MAX_PAGE } else { query.limit.min(MAX_PAGE) }))
    .bind(i64::from(query.offset))
    .bind(query.include_closed)
    .fetch_all(&mut *conn)
    .await?;
    between().await;
    let mut summaries = Vec::with_capacity(rows.len());
    for row in &rows {
        let id = parse_uuid(&row.try_get::<String, _>("id")?)?;
        let subjects: Vec<String> = sqlx::query_scalar(
            "SELECT coalesce(s.name, t.designation) FROM project_subjects s \
             JOIN targets t ON t.id = s.target_id WHERE s.project_id = ?1 ORDER BY s.position",
        )
        .bind(id.to_string())
        .fetch_all(&mut *conn)
        .await?;
        summaries.push(ProjectSummary {
            id,
            name: row.try_get("name")?,
            lifecycle: from_text(&row.try_get::<String, _>("lifecycle")?)?,
            revision: revision(row.try_get("revision")?)?,
            subjects,
            rig_count: count(row, "rigs")?,
            goal_count: count(row, "goals")?,
        });
    }
    Ok(summaries)
}

/// Every Project id in name, then id order, unpaged: open ones only unless
/// `include_closed`, and only those with `target_id` as a subject when given.
/// For internal readers that must see every Project, not one page.
///
/// # Errors
/// `PersistenceFailure` when the catalog cannot be read.
pub async fn project_ids_in(
    conn: &mut SqliteConnection,
    target_id: Option<Uuid>,
    include_closed: bool,
) -> Result<Vec<Uuid>> {
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT p.id FROM projects p WHERE (?1 IS NULL OR EXISTS (SELECT 1 FROM \
         project_subjects s WHERE s.project_id = p.id AND s.target_id = ?1)) \
         AND (?2 OR p.lifecycle = 'open') ORDER BY p.name, p.id",
    )
    .bind(target_id.map(|id| id.to_string()))
    .bind(include_closed)
    .fetch_all(&mut *conn)
    .await?;
    ids.iter().map(|id| parse_uuid(id)).collect()
}

pub async fn load_project(conn: &mut SqliteConnection, id: Uuid) -> Result<Project> {
    let row = sqlx::query(
        "SELECT name, notes, lifecycle, closed_at, revision, created_at, updated_at, \
         goal_template_id, balance_band_percent FROM projects WHERE id = ?1",
    )
    .bind(id.to_string())
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| LibraryError::NotFound(format!("project {id}")))?;
    let rig_ids: Vec<String> = sqlx::query_scalar(
        "SELECT equipment_id FROM project_rigs WHERE project_id = ?1 ORDER BY position",
    )
    .bind(id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    Ok(Project {
        id,
        name: row.try_get("name")?,
        notes: row.try_get("notes")?,
        lifecycle: from_text(&row.try_get::<String, _>("lifecycle")?)?,
        closed_at: row.try_get("closed_at")?,
        revision: revision(row.try_get("revision")?)?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
        subjects: load_subjects(conn, id).await?,
        rig_ids: rig_ids.iter().map(|rig| parse_uuid(rig)).collect::<Result<_>>()?,
        goals: goal_rows(conn, id).await?.into_iter().map(|row| row.goal).collect(),
        goal_template_id: row
            .try_get::<Option<String>, _>("goal_template_id")?
            .map(|template| parse_uuid(&template))
            .transpose()?,
        plan_criteria: crate::plan_criteria::read_project_for_display(conn, id).await?.effective,
        balance_band_percent: band_from_row(&row)?,
    })
}

async fn load_subjects(conn: &mut SqliteConnection, project: Uuid) -> Result<Vec<ProjectSubject>> {
    let rows = sqlx::query(
        "SELECT s.id, s.target_id, t.designation, s.name, s.deadline FROM project_subjects s \
         JOIN targets t ON t.id = s.target_id WHERE s.project_id = ?1 ORDER BY s.position",
    )
    .bind(project.to_string())
    .fetch_all(&mut *conn)
    .await?;
    rows.iter()
        .map(|row| {
            Ok(ProjectSubject {
                id: parse_uuid(&row.try_get::<String, _>("id")?)?,
                target_id: parse_uuid(&row.try_get::<String, _>("target_id")?)?,
                designation: row.try_get("designation")?,
                name: row.try_get("name")?,
                deadline: optional_json(row)?,
            })
        })
        .collect()
}

/// A stored goal with the Target that names it in inputs.
struct GoalRow {
    goal: ProjectGoal,
    target_id: Uuid,
}

async fn goal_rows(conn: &mut SqliteConnection, project: Uuid) -> Result<Vec<GoalRow>> {
    let rows = sqlx::query(
        "SELECT g.id, g.subject_id, g.group_id, g.kind, g.channel, g.goal_seconds, \
         g.goal_frames, g.quality_bars, s.target_id FROM project_goals g \
         JOIN project_subjects s ON s.id = g.subject_id \
         WHERE g.project_id = ?1 ORDER BY g.position",
    )
    .bind(project.to_string())
    .fetch_all(&mut *conn)
    .await?;
    rows.iter()
        .map(|row| {
            let channel: Option<String> = row.try_get("channel")?;
            let stored_count = |column: &str| -> Result<u64> {
                let value: Option<i64> = row.try_get(column)?;
                value.and_then(|value| u64::try_from(value).ok()).ok_or_else(|| {
                    LibraryError::PersistenceFailure(format!("corrupt goal {column}"))
                })
            };
            let kind: String = row.try_get("kind")?;
            let quality_bars = from_json(&row.try_get::<String, _>("quality_bars")?)?;
            let goal = match kind.as_str() {
                "integration" => GoalSpec::Integration {
                    channel,
                    goal_seconds: stored_count("goal_seconds")?,
                    quality_bars,
                },
                "frame_count" => GoalSpec::FrameCount {
                    channel,
                    goal_frames: stored_count("goal_frames")?,
                    quality_bars,
                },
                other => {
                    return Err(LibraryError::PersistenceFailure(format!(
                        "corrupt goal kind {other}"
                    )));
                }
            };
            let group_id: Option<String> = row.try_get("group_id")?;
            Ok(GoalRow {
                goal: ProjectGoal {
                    id: parse_uuid(&row.try_get::<String, _>("id")?)?,
                    subject_id: parse_uuid(&row.try_get::<String, _>("subject_id")?)?,
                    group_id: group_id.as_deref().map(parse_uuid).transpose()?,
                    goal,
                },
                target_id: parse_uuid(&row.try_get::<String, _>("target_id")?)?,
            })
        })
        .collect()
}

/// The stored goals as inputs, in order.
async fn goal_inputs(conn: &mut SqliteConnection, project: Uuid) -> Result<Vec<GoalInput>> {
    Ok(goal_rows(conn, project)
        .await?
        .into_iter()
        .map(|row| GoalInput {
            target_id: row.target_id,
            group_id: row.goal.group_id,
            goal: row.goal.goal,
        })
        .collect())
}

/// The Project's candidates on `conn`'s snapshot: current sessions whose
/// current Target ([`crate::admission::current_target_association`]) is a
/// subject and with a confirmed Project rig
/// that hold a frame outside the Trash, each with only those frames.
pub async fn candidates(
    conn: &mut SqliteConnection,
    project: Uuid,
) -> Result<Vec<ProjectCandidate>> {
    let rows = sqlx::query(
        "SELECT s.id AS session_id, s.grouping_revision, s.decision_revision, s.date_basis, \
         ps.id AS subject_id, ps.target_id AS subject_target, ea.equipment_id AS rig_id, \
         (SELECT json_group_array(a.id) FROM live_assets a WHERE a.session_id = s.id) AS asset_ids \
         FROM project_subjects ps \
         JOIN sessions s ON s.superseded_by IS NULL \
         JOIN associations ea ON ea.session_id = s.id AND ea.kind = 'equipment' \
         AND ea.state = 'confirmed' \
         JOIN project_rigs pr ON pr.project_id = ps.project_id AND pr.equipment_id = ea.equipment_id \
         WHERE ps.project_id = ?1 AND EXISTS (SELECT 1 FROM live_assets a WHERE a.session_id = s.id) \
         ORDER BY ps.position, pr.position, s.date_basis, s.id",
    )
    .bind(project.to_string())
    .fetch_all(&mut *conn)
    .await?;
    let targets = admission::CurrentTargets::read(conn).await?;
    let mut resolved: std::collections::HashMap<Uuid, Option<Uuid>> =
        std::collections::HashMap::new();
    let mut candidates = Vec::with_capacity(rows.len());
    for row in &rows {
        let session = parse_uuid(&row.try_get::<String, _>("session_id")?)?;
        let target = if let Some(target) = resolved.get(&session) {
            *target
        } else {
            let target = admission::session_target(conn, session, &targets).await?.target();
            resolved.insert(session, target);
            target
        };
        let subject_target = parse_uuid(&row.try_get::<String, _>("subject_target")?)?;
        if target != Some(subject_target) {
            continue;
        }
        let ids: Vec<String> = from_json(&row.try_get::<String, _>("asset_ids")?)?;
        let mut asset_ids = ids.iter().map(|id| parse_uuid(id)).collect::<Result<Vec<_>>>()?;
        asset_ids.sort_unstable();
        candidates.push(ProjectCandidate {
            session_id: parse_uuid(&row.try_get::<String, _>("session_id")?)?,
            grouping_revision: revision(row.try_get("grouping_revision")?)?,
            decision_revision: revision(row.try_get("decision_revision")?)?,
            date_basis: row.try_get("date_basis")?,
            subject_id: parse_uuid(&row.try_get::<String, _>("subject_id")?)?,
            target_id: subject_target,
            rig_id: parse_uuid(&row.try_get::<String, _>("rig_id")?)?,
            asset_ids,
        });
    }
    Ok(candidates)
}

// ---------------------------------------------------------------------------
// Progress (PRJ-FR-03, PRJ-FR-04, PRJ-FR-29, D-W36, D-W43, D-W66, D-W96)
// ---------------------------------------------------------------------------

/// A Project's goal progress, read from one catalog snapshot at the
/// Project's revision, with the suggestions its "captured" counts.
#[derive(Clone, Debug)]
pub struct ProgressBasis {
    pub project_id: Uuid,
    pub revision: Revision,
    /// One row per integration or frame-count goal, in goal order.
    pub goals: Vec<GoalProgress>,
    /// What [`Catalog::project_suggestions`] reads, from the same snapshot.
    pub suggestions: Vec<ProjectSuggestion>,
    /// The Project's subjects at `revision`, with their deadlines (PRJ-FR-23).
    pub subjects: Vec<ProjectSubject>,
}

impl Catalog {
    /// Goal progress of Project `id` (PRJ-FR-04) from one catalog snapshot.
    /// "in project" counts the frames of the Project's own sessions that its
    /// next View places, each content-identical frame once; "captured" adds
    /// its excluded frames and the frames of its suggestions. Each Project
    /// counts its own sessions, so a session two Projects hold counts in
    /// each. A median-FWHM bar reads the latest `method` record valid for the
    /// frame's current bytes (PIX R12). Hashes, measures and writes nothing.
    ///
    /// # Errors
    /// `NotFound` for an unknown Project; `PersistenceFailure` when the
    /// catalog cannot be read.
    pub async fn project_progress_basis(
        &self,
        id: Uuid,
        method: &MeasurementMethod,
    ) -> Result<ProgressBasis> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let basis = progress_basis(&mut snapshot, id, method).await?;
        snapshot.rollback().await?;
        Ok(basis)
    }
}

/// Where the Project holds a frame: the subject of its session's confirmed
/// Target and its group.
struct Holding {
    subject_id: Option<Uuid>,
    group_id: Uuid,
    /// The next build places it: its inclusion admits its live quality
    /// (VSEL-FR-15), so it counts in project.
    counts: bool,
}

/// One content-identical frame: its logical captures (D16) joined by equal
/// SHA-256, with the facts its goals read from its counted copies.
struct Frame {
    light: Option<bool>,
    channel: Option<String>,
    /// The colour kind of the rig confirmed on each session that holds or
    /// suggests the frame; `None` for no confirmed rig, a rig without a kind,
    /// or confirmed rigs that disagree.
    session_kinds: Vec<Option<ColorKind>>,
    exposure: Option<Microseconds>,
    quality: ApplicableQuality,
    /// The median FWHM in arcseconds; `None` without a valid measured value
    /// or the frame's pixel scale.
    fwhm_arcsec: Option<f64>,
    /// The subjects whose suggestions hold it.
    candidate_of: BTreeSet<Uuid>,
    holdings: Vec<Holding>,
}

impl Frame {
    /// Every session that holds or suggests the frame is confirmed on a mono
    /// rig. An unresolved or mixed kind is not mono: the frame keeps counting
    /// as it did before camera-aware matching.
    fn is_mono(&self) -> bool {
        !self.session_kinds.is_empty()
            && self.session_kinds.iter().all(|kind| *kind == Some(ColorKind::Mono))
    }
}

/// Trashed copies and copies of retired locations count toward no total.
const fn counted(asset: &Asset) -> bool {
    !matches!(asset.availability, Availability::Trashed | Availability::Retired)
}

pub async fn progress_basis(
    conn: &mut SqliteConnection,
    id: Uuid,
    method: &MeasurementMethod,
) -> Result<ProgressBasis> {
    let project = load_project(conn, id).await?;
    let suggested = project_inputs::suggested(conn, id).await?;
    let held = project_inputs::held_captures(conn, id).await?;
    let mut ids: BTreeSet<Uuid> =
        suggested.iter().flat_map(|(candidate, _)| candidate.asset_ids.iter().copied()).collect();
    ids.extend(held.iter().flat_map(|held| held.capture.copies.iter().map(|c| c.asset_id)));
    let assets: Vec<Asset> = load_assets(conn, &ids).await?.into_iter().filter(counted).collect();
    let live: HashMap<Uuid, &Asset> = assets.iter().map(|asset| (asset.id, asset)).collect();
    let captures = CaptureView::read(conn, &[], &assets).await?;
    let (of_asset, copies) = content_frames(&captures, &assets);
    let copy_ids: BTreeSet<Uuid> = copies.iter().flatten().map(|copy| copy.id).collect();
    let identities = measurements::identities(conn, &copy_ids).await?;
    let mut records =
        measurements::current_records(conn, &copy_ids, &identities, &method.name).await?;
    let mut kinds: HashMap<Uuid, Option<ColorKind>> = HashMap::new();
    let mut frames: Vec<Frame> =
        copies.iter().map(|copies| frame_of(copies, &mut records, &identities, method)).collect();
    for held in held {
        let capture = &held.capture;
        let live_copies: Vec<&Asset> =
            capture.copies.iter().filter_map(|copy| live.get(&copy.asset_id).copied()).collect();
        // A capture with no counted copy left leaves both numbers.
        let Some(index) = std::iter::once(capture.capture_key)
            .chain(capture.copies.iter().map(|copy| copy.asset_id))
            .find_map(|asset| of_asset.get(&asset).copied())
        else {
            continue;
        };
        let counts = capture.inclusion.admits(project_inputs::live_quality(&live_copies));
        let kind = session_kind(conn, &mut kinds, capture.session_id).await?;
        frames[index].session_kinds.push(kind);
        frames[index].holdings.push(Holding {
            subject_id: held.subject_id,
            group_id: held.group_id,
            counts,
        });
    }
    for (candidate, _) in &suggested {
        let kind = session_kind(conn, &mut kinds, candidate.session_id).await?;
        for asset in &candidate.asset_ids {
            let Some(&index) = of_asset.get(asset) else { continue };
            frames[index].candidate_of.insert(candidate.subject_id);
            frames[index].session_kinds.push(kind);
        }
    }
    let goals = project.goals.iter().map(|goal| goal_progress(goal, &frames)).collect();
    let suggestions = suggested.iter().map(project_inputs::suggestion_of).collect();
    Ok(ProgressBasis {
        project_id: project.id,
        revision: project.revision,
        goals,
        suggestions,
        subjects: project.subjects,
    })
}

/// Group counted copies into content-identical frames: logical captures (D16)
/// joined when any of their copies record the same SHA-256, so a byte-identical
/// duplicate in one location is one frame too. Returns each asset's frame and
/// each frame's counted copies in id order.
fn content_frames(
    captures: &CaptureView,
    assets: &[Asset],
) -> (HashMap<Uuid, usize>, Vec<Vec<Asset>>) {
    let mut copies_of: BTreeMap<String, BTreeMap<Uuid, Asset>> = BTreeMap::new();
    for asset in assets {
        let copies = copies_of.entry(captures.key(asset).to_owned()).or_default();
        copies.insert(asset.id, asset.clone());
        for copy in captures.copies_of(captures.key(asset)) {
            if counted(copy) {
                copies.insert(copy.id, copy.clone());
            }
        }
    }
    let mut parent: HashMap<String, String> = HashMap::new();
    let mut by_digest: HashMap<String, String> = HashMap::new();
    for (key, copies) in &copies_of {
        for copy in copies.values() {
            let Some(digest) = copy.fingerprint.content_sha256.as_deref() else { continue };
            match by_digest.get(digest) {
                Some(first) => {
                    let (left, right) = (root(&parent, key), root(&parent, first));
                    if left != right {
                        let (low, high) = if left < right { (left, right) } else { (right, left) };
                        parent.insert(high, low);
                    }
                }
                None => {
                    by_digest.insert(digest.to_owned(), key.clone());
                }
            }
        }
    }
    let mut joined: BTreeMap<String, BTreeMap<Uuid, Asset>> = BTreeMap::new();
    for (key, copies) in copies_of {
        joined.entry(root(&parent, &key)).or_default().extend(copies);
    }
    let mut of_asset = HashMap::new();
    let frames = joined
        .into_values()
        .enumerate()
        .map(|(index, copies)| {
            of_asset.extend(copies.keys().map(|id| (*id, index)));
            copies.into_values().collect()
        })
        .collect();
    (of_asset, frames)
}

/// The root of `key`'s set; a key without a parent is its own root.
fn root(parent: &HashMap<String, String>, key: &str) -> String {
    let mut key = key;
    while let Some(next) = parent.get(key) {
        key = next;
    }
    key.to_owned()
}

/// A frame's facts from its counted copies: image type, channel and exposure
/// from its primary copy (Available first), applicable quality over every
/// copy, and the median FWHM in arcseconds of the first copy with a valid
/// measured record and a known pixel scale.
fn frame_of(
    copies: &[Asset],
    records: &mut HashMap<Uuid, MeasurementRecord>,
    identities: &HashMap<Uuid, measurements::ContentIdentity>,
    method: &MeasurementMethod,
) -> Frame {
    let primary = copies
        .iter()
        .min_by_key(|copy| {
            (copy.availability != Availability::Available, copy.location_id, copy.id)
        })
        .expect("a frame holds at least one copy");
    let effective = &primary.effective;
    let fwhm_arcsec = copies.iter().find_map(|copy| {
        let record = records.remove(&copy.id)?;
        let identity = identities.get(&copy.id).cloned().unwrap_or_default();
        if measurements::validity(copy, &identity, Some(&record), method) != RecordValidity::Valid {
            return None;
        }
        let MeasurementOutcome::Measured { metrics, .. } = record.outcome else { return None };
        metrics
            .into_iter()
            .find(|value| {
                value.metric == MetricId::FwhmMedian && value.state == MetricState::Measured
            })
            .and_then(|value| fwhm_in_arcsec(&value, &copy.effective))
    });
    Frame {
        light: effective.is_light(),
        session_kinds: Vec::new(),
        channel: effective
            .filter
            .as_deref()
            .map(str::trim)
            .filter(|filter| !filter.is_empty())
            .map(str::to_owned),
        exposure: effective.exposure_seconds.and_then(Microseconds::from_seconds),
        quality: capture_quality(&copies.iter().collect::<Vec<_>>()),
        fwhm_arcsec,
        candidate_of: BTreeSet::new(),
        holdings: Vec::new(),
    }
}

/// The colour kind of the camera `session` was captured with, never of a
/// rig's current camera: the camera its raw set reads, else the camera of the
/// rig version the session recorded ([`load_session_camera`]), so a later
/// camera swap on the rig leaves its history alone. Only a session with no
/// resolvable camera falls back to the rig's own stored kind, as before
/// camera-aware matching: `None` for no confirmed rig, a rig without a kind,
/// or confirmed rigs that disagree. A camera of no kind also reads the rig's
/// own kind, as a rig does.
async fn session_kind(
    conn: &mut SqliteConnection,
    kinds: &mut HashMap<Uuid, Option<ColorKind>>,
    session: Uuid,
) -> Result<Option<ColorKind>> {
    if let Some(kind) = kinds.get(&session) {
        return Ok(*kind);
    }
    let camera_kind =
        load_session_camera(conn, session).await?.and_then(|camera| camera.color_kind);
    let kind = match camera_kind {
        Some(kind) => Some(kind),
        None => rig_own_kind(conn, session).await?,
    };
    kinds.insert(session, kind);
    Ok(kind)
}

/// The kind stored on the rigs confirmed on `session`, not read through any
/// camera: the one kind they all agree on, else `None`.
async fn rig_own_kind(conn: &mut SqliteConnection, session: Uuid) -> Result<Option<ColorKind>> {
    let kinds: Vec<Option<String>> = sqlx::query_scalar(
        "SELECT e.color_kind FROM associations a JOIN equipment e ON e.id = a.equipment_id \
         WHERE a.session_id = ?1 AND a.kind = 'equipment' AND a.state = 'confirmed'",
    )
    .bind(session.to_string())
    .fetch_all(&mut *conn)
    .await?;
    let kinds: Vec<Option<ColorKind>> = kinds
        .iter()
        .map(|kind| kind.as_deref().map(from_text).transpose())
        .collect::<Result<_>>()?;
    Ok(kinds.first().copied().flatten().filter(|first| kinds.iter().all(|k| *k == Some(*first))))
}

/// A median FWHM in arcseconds: an arcsecond value as recorded, a pixel value
/// through the frame's pixel scale, and `None` for another unit, no value or
/// an unknown scale (PRJ-FR-03).
fn fwhm_in_arcsec(value: &MetricValue, frame: &CaptureMetadata) -> Option<f64> {
    let fwhm = value.value?;
    match value.units {
        Units::Arcsec => Some(fwhm),
        Units::Px => Some(fwhm * pixel_scale_arcsec(frame)?),
        _ => None,
    }
}

/// Arcseconds per pixel from the frame's FOCALLEN and XPIXSZ; `None` when
/// either, or the frame size `target_match` completes the field with, is
/// unknown. XPIXSZ already includes binning ("physical X dimension of the
/// sensor's pixels in microns … Includes binning", the `MaxIm DL` FITS File
/// Header Definitions,
/// <https://cdn.diffractionlimited.com/help/maximdl/FITS_File_Header_Definitions.htm>),
/// as N.I.N.A. writes it too, so binning stays 1×1 here.
fn pixel_scale_arcsec(frame: &CaptureMetadata) -> Option<f64> {
    let pixel = frame.pixel_size_um?;
    let field = Field::from_optics(Optics {
        focal_mm: frame.focal_length_mm?,
        pixel_um: (pixel, pixel),
        binning: (1, 1),
        pixels: (frame.width?, frame.height?),
    })
    .ok()?;
    field.pixel_scale().map(|(x, _)| x)
}

/// One goal's two numbers over `frames`, each counted once. A frame is
/// captured when the Project holds it in a session on the goal's subject (in
/// the goal's panel group, for a panel goal), whether it is placed or not,
/// or when a suggestion on the subject holds it; it is in project when the
/// Project holds it there, its next View places it and every one of the goal's
/// own bars admits it (PRJ-FR-03, D-W90). Panel goals take held frames only:
/// a suggestion is in no group.
fn goal_progress(goal: &ProjectGoal, frames: &[Frame]) -> GoalProgress {
    let scoped = |scope: Option<Uuid>, of: Option<Uuid>| scope.is_none() || scope == of;
    let quality_bars = goal.goal.quality_bars().to_vec();
    let mut progress = GoalProgress {
        goal: goal.clone(),
        in_project: GoalTally::default(),
        captured: GoalTally::default(),
        met: false,
        quality_bars,
        unknown_for_bar: 0,
        below_bar: GoalTally::default(),
    };
    let channel = goal.goal.channel();
    for frame in frames {
        if frame.light == Some(false)
            || frame.channel.as_deref() != channel
            || (channel.is_none() && frame.is_mono())
        {
            continue;
        }
        let mut held = frame.holdings.iter().filter(|holding| {
            holding.subject_id == Some(goal.subject_id)
                && scoped(goal.group_id, Some(holding.group_id))
        });
        let member = held.clone().next().is_some();
        let counts = held.any(|holding| holding.counts);
        let candidate = goal.group_id.is_none() && frame.candidate_of.contains(&goal.subject_id);
        if !member && !candidate {
            continue;
        }
        progress.captured.count(frame.light, frame.exposure);
        if !counts {
            continue;
        }
        match admits(&progress.quality_bars, frame) {
            Some(true) => progress.in_project.count(frame.light, frame.exposure),
            Some(false) => {
                if over_fwhm_bar(&progress.quality_bars, frame) {
                    progress.below_bar.count(frame.light, frame.exposure);
                }
            }
            None => progress.unknown_for_bar += 1,
        }
    }
    progress.met = goal.goal.met_by(&progress.in_project);
    progress
}

/// Whether a FWHM bar refuses `frame` on a measured value while every Usable
/// bar admits it, so a frame that is Unusable anyway is not "below bar".
fn over_fwhm_bar(bars: &[QualityCriterion], frame: &Frame) -> bool {
    let usable = bars.iter().all(|bar| {
        *bar != QualityCriterion::UsableOnly || frame.quality == ApplicableQuality::Usable
    });
    usable
        && bars.iter().any(|bar| {
            matches!(bar, QualityCriterion::MaxFwhmMedian { max_arcsec }
                if frame.fwhm_arcsec.is_some_and(|value| value > *max_arcsec))
        })
}

/// Whether every bar admits `frame`; `None` when none refuses it and one cannot
/// judge it because the measurement it needs is missing (PRJ-FR-03).
fn admits(bars: &[QualityCriterion], frame: &Frame) -> Option<bool> {
    let mut unknown = false;
    for bar in bars {
        match bar {
            QualityCriterion::UsableOnly => {
                if frame.quality != ApplicableQuality::Usable {
                    return Some(false);
                }
            }
            QualityCriterion::MaxFwhmMedian { max_arcsec } => match frame.fwhm_arcsec {
                Some(value) if value <= *max_arcsec => {}
                Some(_) => return Some(false),
                None => unknown = true,
            },
        }
    }
    (!unknown).then_some(true)
}

// ---------------------------------------------------------------------------
// Duplicate (PRJ-FR-30; D-W96, D-W112). Closing is Wrap up's
// (`project_wrap_up`); there is no Reopen (PRJ-FR-32).
// ---------------------------------------------------------------------------

impl Catalog {
    /// Duplicate… (PRJ-FR-30; D-W96, D-W112): a new open Project at revision
    /// 1 with the source's subjects and rigs, the chosen `sessions` in copies
    /// of their groups with their placement, joined Target and frame
    /// overrides, and, as ticked, its goals, notes and View settings. Each
    /// session joins through the admission rule on its current calibration
    /// pins, never the source's Close snapshot. No file is copied: the
    /// duplicate has no View until its first Apply, and nothing links it to
    /// the source, which stays unchanged. Open, Closed and Archived Projects
    /// duplicate alike.
    ///
    /// # Errors
    /// `InvalidInput` for a blank name, a session the source doesn't hold,
    /// or one the admission rule refuses now, naming its blockers;
    /// `Conflict` for a session regrouped since; `NotFound` for an unknown
    /// Project.
    pub async fn duplicate_project(&self, request: &DuplicateRequest) -> Result<Project> {
        validate_project_name(&request.name)?;
        let project = write_txn!(self, |conn| {
            let source = load_project(conn, request.project_id).await?;
            let desired = project_inputs::read_desired(conn, request.project_id).await?;
            let chosen: BTreeSet<Uuid> = request.sessions.iter().copied().collect();
            if let Some(stray) = chosen
                .iter()
                .find(|session| desired.sessions.iter().all(|held| held.session_id != **session))
            {
                return Err(LibraryError::InvalidInput(format!(
                    "session {stray} is not in Project '{}'",
                    source.name
                )));
            }
            let id = Uuid::new_v4();
            insert_duplicate_row(conn, id, request, &source).await?;
            if request.settings {
                copy_view_settings(conn, id, &desired.settings).await?;
            }
            copy_subjects(conn, id, &source).await?;
            write_rigs(conn, id, &source.rig_ids).await?;
            let goal_groups: BTreeSet<Uuid> = if request.goals {
                source.goals.iter().filter_map(|goal| goal.group_id).collect()
            } else {
                BTreeSet::new()
            };
            let groups = copy_groups(conn, id, &desired, &chosen, &goal_groups).await?;
            copy_sessions(conn, id, &desired, &chosen, &groups).await?;
            if request.goals {
                let mut goals = goal_inputs(conn, request.project_id).await?;
                for goal in &mut goals {
                    goal.group_id = goal.group_id.and_then(|group| groups.get(&group).copied());
                }
                write_goals(conn, id, &goals).await?;
            }
            copy_goal_template(conn, id, request.project_id).await?;
            load_project(conn, id).await?
        });
        Ok(project)
    }
}

/// The duplicate's own row. Without "View settings" it starts in the Settings
/// default mode, as a new Project does; with them the source's mode is copied after.
async fn insert_duplicate_row(
    conn: &mut SqliteConnection,
    id: Uuid,
    request: &DuplicateRequest,
    source: &Project,
) -> Result<()> {
    let at = now()?;
    let (defaults, _) = crate::workflow_settings::read_workflow_settings(conn).await?;
    sqlx::query(
        "INSERT INTO projects \
         (id, name, notes, revision, created_at, updated_at, view_mode, balance_band_percent) \
         VALUES (?1, ?2, ?3, 1, ?4, ?4, ?5, ?6)",
    )
    .bind(id.to_string())
    .bind(request.name.trim())
    .bind(if request.notes { notes(source.notes.as_deref()) } else { None })
    .bind(&at)
    .bind(to_text(&defaults.view_mode)?)
    // The band belongs to the goals: kept with "Goals", else the default.
    .bind(i64::from(if request.goals {
        source.balance_band_percent
    } else {
        DEFAULT_BALANCE_BAND_PERCENT
    }))
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// The copy keeps the template its goals came from. Called after the copy's
/// subjects and goals are written, so re-adding them never hands out the
/// template goals (a duplicate without "Goals" stays goal-free).
async fn copy_goal_template(conn: &mut SqliteConnection, id: Uuid, source: Uuid) -> Result<()> {
    sqlx::query(
        "UPDATE projects SET (goal_template_id, goal_template_goals) = \
         (SELECT goal_template_id, goal_template_goals FROM projects WHERE id = ?2) WHERE id = ?1",
    )
    .bind(id.to_string())
    .bind(source.to_string())
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Copy the source's groups that hold a chosen session or carry a goal the
/// duplicate keeps, with fresh ids; returns the source id → copy id map.
async fn copy_groups(
    conn: &mut SqliteConnection,
    id: Uuid,
    desired: &ProjectDesired,
    chosen: &BTreeSet<Uuid>,
    goal_groups: &BTreeSet<Uuid>,
) -> Result<HashMap<Uuid, Uuid>> {
    let mut groups = HashMap::new();
    for group in &desired.groups {
        let holds = desired
            .sessions
            .iter()
            .any(|held| held.group_id == group.id && chosen.contains(&held.session_id));
        if !holds && !goal_groups.contains(&group.id) {
            continue;
        }
        let copy = NewGroup {
            id: Uuid::new_v4(),
            rig_id: group.rig_id,
            name: group.name.clone(),
            origin: group.origin,
            optics: group.optics.clone(),
            framing: group.framing,
        };
        project_inputs::insert_group(conn, id, &copy).await?;
        if group.panel {
            sqlx::query("UPDATE project_groups SET panel = 1 WHERE id = ?1")
                .bind(copy.id.to_string())
                .execute(&mut *conn)
                .await?;
        }
        groups.insert(group.id, copy.id);
    }
    Ok(groups)
}

/// Add each chosen session to its group's copy through the admission rule
/// (its current pins), on the Target it joined the source on, with its live
/// captures; the user's own frame choices carry over, every other capture
/// follows the Library as it stands now.
async fn copy_sessions(
    conn: &mut SqliteConnection,
    id: Uuid,
    desired: &ProjectDesired,
    chosen: &BTreeSet<Uuid>,
    groups: &HashMap<Uuid, Uuid>,
) -> Result<()> {
    let overrides: HashMap<Uuid, CaptureInclusion> = desired
        .captures
        .iter()
        .filter(|capture| {
            matches!(
                capture.inclusion,
                CaptureInclusion::Included { basis: InclusionBasis::Explicit }
                    | CaptureInclusion::Excluded { basis: ExclusionBasis::User }
            )
        })
        .flat_map(|capture| capture.copies.iter().map(|copy| (copy.asset_id, capture.inclusion)))
        .collect();
    for held in desired.sessions.iter().filter(|held| chosen.contains(&held.session_id)) {
        let group = groups[&held.group_id];
        let basis = admission::require_admission(conn, id, group, held.session_id, None).await?;
        project_inputs::insert_member(
            conn,
            id,
            held.session_id,
            group,
            held.placement,
            held.target_id,
            &basis,
        )
        .await?;
        for capture in project_inputs::session_captures(conn, held.session_id).await? {
            let inclusion = capture
                .copies
                .iter()
                .find_map(|copy| overrides.get(&copy.asset_id).copied())
                .unwrap_or(capture.inclusion);
            project_inputs::insert_capture(
                conn,
                id,
                capture.session_id,
                capture.capture_key,
                &capture.copies,
                inclusion,
                capture.quality_when_added,
            )
            .await?;
        }
    }
    Ok(())
}

/// The source Project's subjects as they are written for a duplicate.
fn subject_inputs(source: &Project) -> Vec<SubjectInput> {
    source
        .subjects
        .iter()
        .map(|subject| SubjectInput { target_id: subject.target_id, name: subject.name.clone() })
        .collect()
}

/// Copy the source's View settings onto the duplicate: mode, keywords,
/// profile and processing location.
async fn copy_view_settings(
    conn: &mut SqliteConnection,
    id: Uuid,
    settings: &ProjectViewSettings,
) -> Result<()> {
    sqlx::query(
        "UPDATE projects SET view_mode = ?2, group_keyword = ?3, panel_keyword = ?4, \
         profile_id = ?5, processing_parent = ?6 WHERE id = ?1",
    )
    .bind(id.to_string())
    .bind(to_text(&settings.mode)?)
    .bind(settings.keywords.as_ref().map(|keywords| keywords.group().as_str().to_owned()))
    .bind(settings.keywords.as_ref().map(|keywords| keywords.panel().as_str().to_owned()))
    .bind(settings.profile_id.map(|id| id.to_string()))
    .bind(settings.parent.as_ref().map(to_json).transpose()?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// An installed View's entry index: `seq` to (asset id, master id).
type EntryIndex = HashMap<u32, (Option<Uuid>, Option<Uuid>)>;
/// A Project's name, installed generation and entry index.
type IndexedView = (String, Revision, EntryIndex);

fn optional_uuid(row: &sqlx::sqlite::SqliteRow, column: &str) -> Result<Option<Uuid>> {
    row.try_get::<Option<String>, _>(column)?.map(|text| parse_uuid(&text)).transpose()
}

/// The installed Views' entry indexes by Project.
fn indexed_views(rows: &[SqliteRow]) -> Result<BTreeMap<Uuid, IndexedView>> {
    let mut views: BTreeMap<Uuid, IndexedView> = BTreeMap::new();
    for row in rows {
        let id = parse_uuid(&row.try_get::<String, _>("project_id")?)?;
        // A Master row is indexed by its master id and has no asset id.
        let asset = optional_uuid(row, "asset_id")?;
        let master = optional_uuid(row, "master_id")?;
        let seq = u32::try_from(row.try_get::<i64, _>("seq")?)
            .map_err(|error| LibraryError::PersistenceFailure(error.to_string()))?;
        let (_, _, placed) = match views.entry(id) {
            std::collections::btree_map::Entry::Occupied(slot) => slot.into_mut(),
            std::collections::btree_map::Entry::Vacant(slot) => slot.insert((
                row.try_get("name")?,
                revision(row.try_get("generation")?)?,
                HashMap::new(),
            )),
        };
        placed.insert(seq, (asset, master));
    }
    Ok(views)
}

// The installed Views placing `assets` in one read transaction, so a writer
// that retires a View and removes its entries between the index and the
// manifest reads cannot make a whole View read as damaged. `between` runs after
// the index is read; production passes a no-op.
async fn read_view_references<F, Fut>(
    conn: &mut SqliteConnection,
    assets: &BTreeSet<Uuid>,
    between: F,
) -> Result<Vec<AssetReference>>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let ids = json_ids(assets)?;
    let mut snapshot = conn.begin().await?;
    let conn = &mut *snapshot;
    // Entries whose View header is gone: never read as "no View".
    let orphan: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT e.project_id, p.name FROM view_manifest_entries e \
         LEFT JOIN view_manifests m ON m.project_id = e.project_id AND m.generation = e.generation \
         LEFT JOIN projects p ON p.id = e.project_id \
         WHERE m.project_id IS NULL AND e.asset_id IN (SELECT value FROM json_each(?1)) LIMIT 1",
    )
    .bind(&ids)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some((project, name)) = orphan {
        return Err(LibraryError::PersistenceFailure(format!(
            "the View of {} is unreadable: its entries have no View record",
            name.unwrap_or(project)
        )));
    }
    // Every installed entry is read, not only those the index says place
    // a retiring asset: a damaged index must not hide an entry whose own
    // stored source is in the location.
    let rows = sqlx::query(
        "SELECT p.id AS project_id, p.name, m.generation, e.seq, e.asset_id, e.master_id \
         FROM view_manifest_entries e JOIN view_manifests m \
         ON m.project_id = e.project_id AND m.generation = e.generation \
         JOIN projects p ON p.id = e.project_id WHERE m.state = 'installed' \
         ORDER BY p.id, e.seq",
    )
    .fetch_all(&mut *conn)
    .await?;
    let views = indexed_views(&rows)?;
    between().await;
    // Each View's entries are read through the manifest reader, so an entry
    // that does not decode fails the review instead of passing as read.
    let mut references = Vec::new();
    for (id, (name, generation, mut placed)) in views {
        let damaged = |detail: String| {
            LibraryError::PersistenceFailure(format!("the View of {name} is unreadable: {detail}"))
        };
        let manifest = super::project_view::read_manifest(&mut *conn, id, generation)
            .await
            .map_err(|error| damaged(error.to_string()))?;
        let mut reference = AssetReference {
            kind: ReferenceKind::View,
            id,
            name: name.clone(),
            revision: generation,
            asset_ids: Vec::new(),
            entries: Vec::new(),
        };
        for entry in &manifest.entries {
            let (indexed, indexed_master) = placed.remove(&entry.seq).unwrap_or_default();
            let source = match entry.source {
                EntrySource::Light { asset_id, .. }
                | EntrySource::CalibrationFrame { asset_id, .. } => Some(asset_id),
                EntrySource::Master { .. } => None,
            };
            let source_master = match entry.source {
                EntrySource::Master { master_id, .. } => Some(master_id),
                _ => None,
            };
            if source_master != indexed_master {
                return Err(damaged(format!("entry {} disagrees with its index", entry.seq)));
            }
            let names = |asset: Option<Uuid>| asset.is_some_and(|a| assets.contains(&a));
            if !names(source) && !names(indexed) {
                continue;
            }
            if source != indexed {
                return Err(damaged(format!("entry {} disagrees with its index", entry.seq)));
            }
            let asset = source.unwrap_or_default();
            if !reference.asset_ids.contains(&asset) {
                reference.asset_ids.push(asset);
            }
            reference.entries.push(ReferenceEntry { asset_id: asset, path: entry.path.clone() });
        }
        if let Some((seq, _)) =
            placed.iter().find(|(_, (asset, _))| asset.is_some_and(|a| assets.contains(&a)))
        {
            return Err(damaged(format!("entry {seq} is missing")));
        }
        if !reference.entries.is_empty() {
            reference.asset_ids.sort_unstable();
            references.push(reference);
        }
    }
    snapshot.rollback().await?;
    Ok(references)
}

// One page of summaries in one read transaction, so a commit between the page
// query and the subject reads cannot pair a revision with another revision's
// subjects. `between` runs after the page is read; production passes a no-op.
async fn read_project_summaries<F, Fut>(
    conn: &mut SqliteConnection,
    query: &ProjectQuery,
    between: F,
) -> Result<Vec<ProjectSummary>>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut snapshot = conn.begin().await?;
    let summaries = summaries_in(&mut snapshot, query, between).await?;
    snapshot.rollback().await?;
    Ok(summaries)
}

#[cfg(test)]
mod tests {
    use platevault_model::{
        AssociationState, Equipment, ProjectInput, ProjectQuery, Provenance, SubjectInput,
        TargetCandidate,
    };
    use uuid::Uuid;

    use super::Catalog;

    fn target() -> TargetCandidate {
        TargetCandidate {
            id: Uuid::new_v4(),
            designation: "NGC 7000".into(),
            aliases: Vec::new(),
            common_name: None,
            object_type: "nebula".into(),
            coordinates: None,
            provenance: Provenance::User,
            provider_id: None,
            angular_size: None,
            catalogues: Vec::new(),
        }
    }

    fn rig() -> Equipment {
        Equipment {
            id: Uuid::new_v4(),
            name: "RedCat 51".into(),
            camera: None,
            telescope: None,
            focal_length_mm: None,
            pixel_size_um: None,
            sensor_width_px: None,
            sensor_height_px: None,
            color_kind: None,
            decision_revision: 0,
            state: AssociationState::Confirmed,
            provenance: Provenance::User,
        }
    }

    /// The applied OSC broadband built-in counts an OSC light with no FILTER;
    /// the Dual-band built-in and a named-filter goal do not.
    #[test]
    fn the_osc_broadband_goal_counts_an_unfiltered_light_and_no_other_channel_does() {
        use platevault_model::{
            builtin_goal_templates, ApplicableQuality, GoalSpec, Microseconds, ProjectGoal,
            QualityCriterion,
        };
        use std::collections::BTreeSet;

        let subject = Uuid::new_v4();
        let group = Uuid::new_v4();
        let frame = |mono: bool| super::Frame {
            light: Some(true),
            channel: None,
            session_kinds: vec![mono.then_some(platevault_model::ColorKind::Mono)],
            exposure: Microseconds::from_seconds(300.0),
            quality: ApplicableQuality::Usable,
            fwhm_arcsec: None,
            candidate_of: BTreeSet::new(),
            holdings: vec![super::Holding {
                subject_id: Some(subject),
                group_id: group,
                counts: true,
            }],
        };
        let frames = [frame(false)];
        let progress = |goal: GoalSpec| {
            let goal =
                ProjectGoal { id: Uuid::new_v4(), subject_id: subject, group_id: None, goal };
            super::goal_progress(&goal, &frames)
        };
        let builtin = |name: &str| {
            builtin_goal_templates()
                .into_iter()
                .find(|template| template.name == name)
                .map(|template| template.goals[0].clone())
                .expect("a built-in")
        };
        let osc = progress(builtin("OSC broadband"));
        assert_eq!((osc.captured.frames, osc.in_project.frames), (1, 1));
        let mono = [frame(true)];
        let none = super::goal_progress(&osc.goal, &mono);
        assert_eq!((none.captured.frames, none.in_project.frames), (0, 0), "mono");
        let ha = GoalSpec::Integration {
            channel: Some("Ha".into()),
            goal_seconds: 3600,
            quality_bars: vec![QualityCriterion::UsableOnly],
        };
        for (name, other) in [("dual-band", builtin("OSC dual-band")), ("Ha", ha)] {
            let none = progress(other);
            assert_eq!((none.captured.frames, none.in_project.frames), (0, 0), "{name}");
        }
    }

    /// A disposable `max_page_count` catalog forces `SQLITE_FULL` on a Project
    /// write: it reports `PersistenceFailure`, and nothing of it persists.
    #[tokio::test]
    async fn sqlite_full_on_a_project_write_reports_persistence_failure_and_persists_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("catalog.sqlite");
        let catalog = Catalog::open(&path).await.unwrap();
        let target = catalog.save_target(&target(), None).await.unwrap();
        let rig = catalog.save_equipment(&rig(), None).await.unwrap();
        let subject = SubjectInput { target_id: target.candidate.id, name: None };
        let input = ProjectInput {
            name: "NGC 7000 HOO".into(),
            notes: Some("x".repeat(400_000)),
            subjects: vec![subject],
            rig_ids: vec![rig.id],
            goals: Vec::new(),
        };
        catalog.limit_writer_pages_for_test().await.unwrap();
        let error = catalog.create_project(&input).await.unwrap_err();
        assert_eq!(error.code().as_str(), "persistence_failure");
        assert!(error.to_string().contains("full"), "{error}");
        catalog.close().await.unwrap();

        let reopened = Catalog::open(&path).await.unwrap();
        let none = reopened.list_projects(&ProjectQuery::default()).await.unwrap();
        assert!(none.is_empty(), "no Project row persisted");
        let saved = reopened.create_project(&input).await.unwrap();
        assert_eq!(reopened.project(saved.id).await.unwrap(), saved, "an unlimited writer saves");
        reopened.close().await.unwrap();
    }

    /// A subject change that commits after the page is read must not give a
    /// summary its revision with the next revision's subjects.
    #[tokio::test]
    async fn project_summaries_read_one_snapshot_across_a_concurrent_subject_change() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
        let first = catalog.save_target(&target(), None).await.unwrap();
        let mut other = target();
        other.designation = "M 31".into();
        let other = catalog.save_target(&other, None).await.unwrap();
        let rig = catalog.save_equipment(&rig(), None).await.unwrap();
        let project = catalog
            .create_project(&ProjectInput {
                name: "P".into(),
                notes: None,
                subjects: vec![SubjectInput { target_id: first.candidate.id, name: None }],
                rig_ids: vec![rig.id],
                goals: Vec::new(),
            })
            .await
            .unwrap();
        let mut conn = catalog.reader().await.unwrap();
        let summaries =
            super::read_project_summaries(&mut conn, &ProjectQuery::default(), || async {
                let subjects = [SubjectInput { target_id: other.candidate.id, name: None }];
                catalog
                    .set_project_subjects(project.id, project.revision, &subjects)
                    .await
                    .unwrap();
            })
            .await
            .unwrap();
        assert_eq!(summaries[0].revision, project.revision);
        assert_eq!(summaries[0].subjects, vec!["NGC 7000".to_owned()], "{summaries:?}");
        drop(conn);
        assert_ne!(catalog.project(project.id).await.unwrap().revision, project.revision);
        catalog.close().await.unwrap();
    }

    /// 1,001 open Projects with one tied name span two pages. A rename that
    /// moves the first-read Project past the page boundary, committed between
    /// the pages, loses no Project: every page reads one transaction.
    #[tokio::test]
    async fn open_project_summaries_keep_every_project_across_a_rename_between_pages() {
        use sqlx::Connection as _;
        let dir = tempfile::tempdir().unwrap();
        let catalog = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
        let target = catalog.save_target(&target(), None).await.unwrap();
        let rig = catalog.save_equipment(&rig(), None).await.unwrap();
        let mut created = Vec::new();
        for _ in 0..1_001 {
            let input = ProjectInput {
                name: "P".into(),
                notes: None,
                subjects: vec![SubjectInput { target_id: target.candidate.id, name: None }],
                rig_ids: vec![rig.id],
                goals: Vec::new(),
            };
            created.push(catalog.create_project(&input).await.unwrap());
        }
        created.sort_by_key(|project| project.id);
        let first = created[0].clone();
        let mut conn = catalog.reader().await.unwrap();
        let mut tx = conn.begin().await.unwrap();
        let mut renamed = false;
        let listed = super::every_open_summary_in(&mut tx, || {
            let rename = !renamed;
            renamed = true;
            let catalog = &catalog;
            let first = &first;
            async move {
                if rename {
                    catalog.update_project(first.id, first.revision, "Z", None).await.unwrap();
                }
            }
        })
        .await
        .unwrap();
        tx.rollback().await.unwrap();
        drop(conn);
        assert!(renamed, "the rename ran between the pages");
        let ids: Vec<Uuid> = listed.iter().map(|summary| summary.id).collect();
        let want: Vec<Uuid> = created.iter().map(|project| project.id).collect();
        assert_eq!(ids, want, "every open Project once, in the snapshot's order");
        catalog.close().await.unwrap();
    }

    /// An installed View of generation 1 for `project` placing `asset` once,
    /// written as Apply records it; the writer connection that wrote it.
    #[cfg(unix)]
    async fn install_view(
        db: &std::path::Path,
        project: Uuid,
        asset: Uuid,
        source: &std::path::Path,
        basis: &platevault_model::ProjectBasis,
    ) -> sqlx::sqlite::SqliteConnection {
        use platevault_model::{EntryPlacement, EntrySource, ManifestEntry, NativePath};
        use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
        use sqlx::Connection;

        use crate::test_support::{file_fingerprint, sha_of};

        let entry = ManifestEntry {
            seq: 0,
            path: NativePath::from_path(std::path::Path::new("Lights/Ha_001.fits")),
            group_id: None,
            night: None,
            source: EntrySource::Light { capture_key: Uuid::new_v4(), asset_id: asset },
            placement: EntryPlacement::Symlink,
            source_sha256: sha_of(source),
            source_fingerprint: file_fingerprint(source).unwrap(),
            written: None,
            header_patch: Vec::new(),
            patched_sha256: None,
        };
        let mut writer = SqliteConnection::connect_with(
            &SqliteConnectOptions::new().filename(db).foreign_keys(true),
        )
        .await
        .unwrap();
        let (project_id, operation) = (project.to_string(), Uuid::new_v4().to_string());
        let at = "2026-12-10T00:00:00Z";
        for (sql, binds) in [
            (
                "INSERT INTO project_operations (id, project_id, kind, state, reserved_at) \
                 VALUES (?1, ?2, 'apply', 'active', ?3)",
                vec![operation.clone(), project_id.clone(), at.to_owned()],
            ),
            (
                "INSERT INTO view_manifests (project_id, generation, state, operation_id, \
                 desired_revision, mode, basis, created_at) \
                 VALUES (?1, 1, 'building', ?2, 1, 'symlinks', ?3, ?4)",
                vec![
                    project_id.clone(),
                    operation.clone(),
                    serde_json::to_string(basis).unwrap(),
                    at.to_owned(),
                ],
            ),
            (
                "INSERT INTO view_manifest_entries (project_id, generation, seq, path_key, \
                 input, placement, capture_key, asset_id, source_sha256, entry) \
                 VALUES (?1, 1, 0, CAST('Lights/Ha_001.fits' AS BLOB), 'light', 'symlink', \
                 json_extract(?3, '$.source.captureKey'), ?2, ?4, ?3)",
                vec![
                    project_id.clone(),
                    asset.to_string(),
                    serde_json::to_string(&entry).unwrap(),
                    entry.source_sha256.clone(),
                ],
            ),
            (
                "UPDATE view_manifests SET state = 'installed', installed_at = ?2 \
                 WHERE project_id = ?1 AND generation = 1",
                vec![project_id.clone(), at.to_owned()],
            ),
        ] {
            let mut query = sqlx::query(sql);
            for bind in binds {
                query = query.bind(bind);
            }
            query.execute(&mut writer).await.unwrap();
        }
        writer
    }

    /// A writer that retires the installed View and removes its entries after
    /// the index is read must not make the View read as damaged: the reader
    /// still returns the View as it stood when it began.
    #[cfg(unix)]
    #[tokio::test]
    async fn view_references_read_one_snapshot_across_a_concurrent_retirement() {
        use std::collections::BTreeSet;

        use platevault_model::ReferenceKind;
        use sqlx::Connection;

        use crate::test_support::{scan, Fixture};

        let fx = Fixture::new();
        fx.write("Ha_001.fits", b"frame Ha_001");
        let catalog = Catalog::open(&fx.db).await.unwrap();
        let location = catalog.register_location(&fx.registration()).await.unwrap();
        scan(&catalog, &fx, &location, &["Ha_001.fits"]).await;
        let asset = catalog.location_assets(location.id).await.unwrap()[0].clone();
        let first = catalog.save_target(&target(), None).await.unwrap();
        let rig = catalog.save_equipment(&rig(), None).await.unwrap();
        let project = catalog
            .create_project(&ProjectInput {
                name: "P".into(),
                notes: None,
                subjects: vec![SubjectInput { target_id: first.candidate.id, name: None }],
                rig_ids: vec![rig.id],
                goals: Vec::new(),
            })
            .await
            .unwrap();
        let basis = catalog.apply_inputs(project.id).await.unwrap().basis;
        let source = fx.root.join("Ha_001.fits");
        let mut writer = install_view(&fx.db, project.id, asset.id, &source, &basis).await;
        let project_id = project.id.to_string();
        let assets = BTreeSet::from([asset.id]);
        assert_eq!(catalog.view_references(&assets).await.unwrap().len(), 1, "the View places it");

        let mut conn = catalog.reader().await.unwrap();
        let references = super::read_view_references(&mut conn, &assets, || async {
            let mut retire = writer.begin().await.unwrap();
            for sql in [
                "UPDATE view_manifests SET state = 'retired' WHERE project_id = ?1",
                "DELETE FROM view_manifest_entries WHERE project_id = ?1",
            ] {
                sqlx::query(sql).bind(&project_id).execute(&mut *retire).await.unwrap();
            }
            retire.commit().await.unwrap();
        })
        .await
        .unwrap();
        assert_eq!(references.len(), 1, "{references:?}");
        assert_eq!(references[0].kind, ReferenceKind::View);
        assert_eq!(references[0].id, project.id);
        assert_eq!(references[0].asset_ids, vec![asset.id]);
        assert_eq!(references[0].entries.len(), 1, "{references:?}");
        drop(conn);
        assert!(
            catalog.view_references(&assets).await.unwrap().is_empty(),
            "the retirement did commit"
        );
        writer.close().await.unwrap();
        catalog.close().await.unwrap();
    }
}

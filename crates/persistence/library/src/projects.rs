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
    validate_rigs, validate_subjects, ActivityOperation, ActivitySubject, ApplicableQuality, Asset,
    AssetReference, Availability, CaptureInclusion, CaptureMetadata, ColorKind, DeadlineRule,
    DuplicateRequest, EntrySource, ExclusionBasis, GoalIdentity, GoalInput, GoalProgress, GoalSpec,
    GoalTally, GoalTemplate, GoalTemplateInput, HoldingProject, InclusionBasis, LibraryError,
    MeasurementMethod, MeasurementOutcome, MeasurementRecord, MetricId, MetricState, MetricValue,
    Microseconds, Project, ProjectCandidate, ProjectDesired, ProjectGoal, ProjectInput,
    ProjectQuery, ProjectSubject, ProjectSuggestion, ProjectSummary, ProjectViewSettings,
    QualityCriterion, RecordValidity, ReferenceEntry, ReferenceKind, Revision, SubjectDeadline,
    SubjectInput, Units, DEFAULT_BALANCE_BAND_PERCENT,
};

use sqlx::sqlite::{SqliteConnection, SqliteRow};
use sqlx::{Connection, Row};
use target_match::{Field, Optics};
use uuid::Uuid;

use super::admission;
use super::project_inputs::{self, NewGroup};
use super::rigs::cameras::load_session_camera;
use super::settings_activity::insert_created;
use super::{
    capture_quality, db_revision, from_json, from_text, json_ids, load_assets, load_equipment,
    load_target, measurements, next_revision, now, parse_uuid, require_revision, revision, to_json,
    to_text, CaptureView, Catalog, Result, MAX_PAGE,
};

mod duplicate;
#[allow(clippy::wildcard_imports)]
use duplicate::*;
mod progress;
pub use progress::*;
mod writes;
pub use writes::*;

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
        let (project, row) = write_txn!(self, |conn| {
            let id = insert_project_from_template(conn, input, template_id).await?;
            let project = load_project(conn, id).await?;
            let row = insert_project_created(conn, &project).await?;
            (project, row)
        });
        self.announce_edit(Some(&row));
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
            ensure_project_name_free(conn, name, Some(id)).await?;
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
            super::goal_progress(&goal, &frames, &platevault_model::FilterAliases::default())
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
        let none =
            super::goal_progress(&osc.goal, &mono, &platevault_model::FilterAliases::default());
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

    /// F-33: a goal counts the frames of its filter under any built-in alias
    /// (LUM is L, H-alpha is Ha), and no other filter's.
    #[test]
    fn a_goal_counts_its_filter_under_an_alias_and_no_other_filter() {
        use platevault_model::{
            ApplicableQuality, GoalSpec, Microseconds, ProjectGoal, QualityCriterion,
        };
        use std::collections::BTreeSet;

        let subject = Uuid::new_v4();
        let frame = |channel: &str| super::Frame {
            light: Some(true),
            channel: Some(channel.into()),
            session_kinds: vec![Some(platevault_model::ColorKind::Mono)],
            exposure: Microseconds::from_seconds(300.0),
            quality: ApplicableQuality::Usable,
            fwhm_arcsec: None,
            candidate_of: BTreeSet::new(),
            holdings: vec![super::Holding {
                subject_id: Some(subject),
                group_id: Uuid::new_v4(),
                counts: true,
            }],
        };
        let frames = [frame("LUM"), frame("Luminance"), frame("H-alpha"), frame("RED")];
        let counted = |channel: &str| {
            let goal = ProjectGoal {
                id: Uuid::new_v4(),
                subject_id: subject,
                group_id: None,
                goal: GoalSpec::Integration {
                    channel: Some(channel.into()),
                    goal_seconds: 3600,
                    quality_bars: vec![QualityCriterion::UsableOnly],
                },
            };
            super::goal_progress(&goal, &frames, &platevault_model::FilterAliases::default())
                .in_project
                .frames
        };
        assert_eq!(counted("L"), 2, "LUM and Luminance are L");
        assert_eq!(counted("Ha"), 1, "H-alpha is Ha");
        assert_eq!(counted("R"), 1, "RED is R");
        assert_eq!(counted("G"), 0, "no frame is G");

        // The user's own alias of L joins a goal on L, and only that goal.
        let own = platevault_model::FilterAliases::new([("Lumi 2", "L")]);
        let frames = [frame("Lumi 2"), frame("LUM")];
        let goal = |channel: &str| ProjectGoal {
            id: Uuid::new_v4(),
            subject_id: subject,
            group_id: None,
            goal: GoalSpec::Integration {
                channel: Some(channel.into()),
                goal_seconds: 3600,
                quality_bars: vec![QualityCriterion::UsableOnly],
            },
        };
        assert_eq!(super::goal_progress(&goal("L"), &frames, &own).in_project.frames, 2);
        assert_eq!(super::goal_progress(&goal("R"), &frames, &own).in_project.frames, 0);
        assert_eq!(
            super::goal_progress(&goal("L"), &frames, &platevault_model::FilterAliases::default())
                .in_project
                .frames,
            1
        );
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
        for index in 0..1_001 {
            let input = ProjectInput {
                name: format!("P{index}"),
                notes: None,
                subjects: vec![SubjectInput { target_id: target.candidate.id, name: None }],
                rig_ids: vec![rig.id],
                goals: Vec::new(),
            };
            created.push(catalog.create_project(&input).await.unwrap());
        }
        // Create refuses a repeated name, so tie the names the way a catalog that
        // predates the rule holds them.
        {
            use sqlx::Connection as _;
            let mut raw = sqlx::SqliteConnection::connect(&format!(
                "sqlite://{}",
                dir.path().join("catalog.sqlite").display()
            ))
            .await
            .unwrap();
            sqlx::query("UPDATE projects SET name = 'P'").execute(&mut raw).await.unwrap();
            raw.close().await.unwrap();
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

    fn named(name: &str, target: &TargetCandidate, rig: &Equipment) -> ProjectInput {
        ProjectInput {
            name: name.into(),
            notes: None,
            subjects: vec![SubjectInput { target_id: target.id, name: None }],
            rig_ids: vec![rig.id],
            goals: Vec::new(),
        }
    }

    async fn catalog_with_project(
        dir: &std::path::Path,
        name: &str,
    ) -> (Catalog, TargetCandidate, Equipment, platevault_model::Project) {
        let catalog = Catalog::open(&dir.join("catalog.sqlite")).await.unwrap();
        let target = catalog.save_target(&target(), None).await.unwrap().candidate;
        let rig = catalog.save_equipment(&rig(), None).await.unwrap();
        let project = catalog.create_project(&named(name, &target, &rig)).await.unwrap();
        (catalog, target, rig, project)
    }

    fn refused_as_duplicate(error: &platevault_model::LibraryError) -> bool {
        matches!(error, platevault_model::LibraryError::InvalidField { field, message }
            if field.to_string() == "name" && message.contains("already exists"))
    }

    #[tokio::test]
    async fn create_refuses_a_name_another_project_holds_ignoring_case_and_space() {
        let dir = tempfile::tempdir().unwrap();
        let (catalog, target, rig, _) = catalog_with_project(dir.path(), "Veil").await;
        let error = catalog.create_project(&named("  vEIL ", &target, &rig)).await.unwrap_err();
        assert!(refused_as_duplicate(&error), "{error:?}");
        let all = catalog.list_projects(&ProjectQuery::default()).await.unwrap();
        assert_eq!(all.len(), 1, "nothing was written");
        catalog.create_project(&named("Veil 2", &target, &rig)).await.unwrap();
        catalog.close().await.unwrap();
    }

    #[tokio::test]
    async fn rename_and_duplicate_refuse_a_taken_name_but_a_project_may_keep_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let (catalog, target, rig, first) = catalog_with_project(dir.path(), "Veil").await;
        let second = catalog.create_project(&named("Rosette", &target, &rig)).await.unwrap();
        let error =
            catalog.update_project(second.id, second.revision, "VEIL", None).await.unwrap_err();
        assert!(refused_as_duplicate(&error), "{error:?}");
        let recased =
            catalog.update_project(first.id, first.revision, "VEIL", Some("n")).await.unwrap();
        assert_eq!(recased.name, "VEIL", "its own name, recased");
        let request = platevault_model::DuplicateRequest {
            project_id: first.id,
            name: "rosette".into(),
            sessions: Vec::new(),
            goals: false,
            notes: false,
            settings: false,
        };
        let error = catalog.duplicate_project(&request).await.unwrap_err();
        assert!(refused_as_duplicate(&error), "{error:?}");
        catalog.close().await.unwrap();
    }

    #[tokio::test]
    async fn a_catalog_that_already_holds_duplicate_names_still_opens_and_renames() {
        use sqlx::{Connection as _, SqliteConnection};
        let dir = tempfile::tempdir().unwrap();
        let (catalog, target, rig, first) = catalog_with_project(dir.path(), "Veil").await;
        let second = catalog.create_project(&named("Rosette", &target, &rig)).await.unwrap();
        catalog.close().await.unwrap();
        let path = dir.path().join("catalog.sqlite");
        let mut raw =
            SqliteConnection::connect(&format!("sqlite://{}", path.display())).await.unwrap();
        sqlx::query("UPDATE projects SET name = 'Veil' WHERE id = ?1")
            .bind(second.id.to_string())
            .execute(&mut raw)
            .await
            .unwrap();
        raw.close().await.unwrap();
        let catalog = Catalog::open(&path).await.unwrap();
        let all = catalog.list_projects(&ProjectQuery::default()).await.unwrap();
        assert_eq!(all.len(), 2, "the duplicates open");
        let renamed =
            catalog.update_project(second.id, second.revision, "Rosette", None).await.unwrap();
        // The check is still live on a catalogue with legacy ties: this rename is refused (fails if the check is reverted).
        let error =
            catalog.update_project(renamed.id, renamed.revision, "veil", None).await.unwrap_err();
        assert!(refused_as_duplicate(&error), "{error:?}");
        let _ = first;
        catalog.close().await.unwrap();
    }
}

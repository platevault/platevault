// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! A Project's inputs on the catalog's single writer (spec 065 PRJ-FR-02,
//! PRJ-FR-05, PRJ-FR-08/09, PRJ-FR-27 to PRJ-FR-31; 066 VSEL-FR-10, VSEL-FR-12,
//! VSEL-FR-15/16; D-W94 to D-W96, D-W100, D-W105, D-W107, D-W109). Pairs with
//! `project_inputs.sql`.
//!
//! Every edit is one `BEGIN IMMEDIATE` transaction that checks the Project is
//! open and at the expected revision, writes only Project rows and adds one
//! to the revision. Nothing here touches the View: once it exists, an edit
//! reads as a pending change, computed on read from the desired state and
//! the live Library against the installed manifest's basis, never stored.
//!
//! A session joins only through [`Catalog::add_project_sessions`], whole,
//! after [`admission::require_admission`] in the same transaction: Ready,
//! settled and not drifted, on the group's rig, at the basis the user saw.
//! Its exact logical captures and copies are recorded as they stand, so an
//! availability change or a new matching session never changes what the
//! Project holds: there is no rekey and no implicit add. The one Library
//! write here is a regroup's: an open Project holding a session the regroup
//! replaced holds the successors that took its frames instead, with exactly
//! those frames and choices ([`carry_regrouped`], D-W100), and reads that as
//! the Library's pending change. Which group a new session joins and what a
//! new group is called is core's rule; this module records the groups and
//! placements it is given.

use std::collections::{BTreeMap, BTreeSet};

use platevault_model::{
    logical_quality, AdmissionBasis, ApplicableQuality, Asset, Availability, BasisCapture,
    BasisGroup, BasisSession, CaptureInclusion, CopyBasis, ExclusionBasis, FrameChoice,
    FramingEvidence, GroupKeywords, GroupName, GroupOrigin, InclusionBasis, LibraryError,
    NativePath, OpticsSignature, PendingChange, PickerCandidate, ProjectBasis, ProjectCandidate,
    ProjectCapture, ProjectDesired, ProjectGroup, ProjectLifecycle, ProjectSessionMember,
    ProjectSuggestion, ProjectViewSettings, Revision, SessionAdmission, SessionIntake,
    SessionLineage, SessionPlacement, SessionReadiness, SessionSite, ViewMode,
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::sqlite::SqliteConnection;
use sqlx::{Connection, Row};
use uuid::Uuid;

use super::held_frames::hidden_trashed_copies;
use super::projects::{candidates, commit_revision, next_project_revision, require_project};
use super::rigs::require_optics_records;
use super::workflow_settings::read_workflow_settings;
use super::{
    admission, from_json, from_text, load_assets, load_session_row, now, parse_uuid, revision,
    scoped_members, session_filters, to_json, to_text, CaptureView, Catalog, Members, Result,
};

mod carry_reads;
pub use carry_reads::*;
mod edits;
pub use edits::*;
mod pending_discard;
pub use pending_discard::*;
mod suggestions;
pub use suggestions::*;

/// A group an edit creates: a framing group for added sessions, or the
/// user's new or split group. It goes after the Project's last group.
#[derive(Clone, Debug, PartialEq)]
pub struct NewGroup {
    pub id: Uuid,
    pub rig_id: Uuid,
    pub name: GroupName,
    pub origin: GroupOrigin,
    pub optics: OpticsSignature,
    pub framing: Option<FramingEvidence>,
}

/// One whole session to add to `group_id`, at the admission basis the user
/// saw (`None` takes the current one), on the Target the user saw it on
/// (`target_id`). The add re-reads the session's current Target in its
/// transaction and refuses another with `StalePrefill`: a Target edit
/// (D-W124) need not change the basis, so `expected` cannot catch it.
/// `decision_revision` is the session's decision revision the user saw: a
/// decision since the preview (a Target confirmation, say) refuses the whole
/// add with `Conflict`, because the basis does not move with decisions
/// (PRJ-FR-08).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionAdd {
    pub session_id: Uuid,
    pub group_id: Uuid,
    pub placement: SessionPlacement,
    pub expected: Option<AdmissionBasis>,
    pub decision_revision: Revision,
    pub target_id: Uuid,
}

impl Catalog {
    /// The parent folder last saved for a Project (PREP-FR-22), or `None`
    /// while none was.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog or a corrupt record.
    pub async fn project_folder_default(&self) -> Result<Option<NativePath>> {
        let mut conn = self.reader().await?;
        let row: Option<String> =
            sqlx::query_scalar("SELECT parent FROM project_folder_default WHERE id = 1")
                .fetch_optional(&mut *conn)
                .await?;
        row.as_deref().map(from_json).transpose()
    }

    /// The library locations that hold the copies Project `id` takes, for
    /// the Link and Copy probe's volume comparison (PREP-FR-23).
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog or a corrupt record.
    pub async fn project_source_location_ids(&self, id: Uuid) -> Result<Vec<Uuid>> {
        let mut conn = self.reader().await?;
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT a.location_id FROM project_capture_copies c \
             JOIN assets a ON a.id = c.asset_id WHERE c.project_id = ?1 ORDER BY a.location_id",
        )
        .bind(id.to_string())
        .fetch_all(&mut *conn)
        .await?;
        rows.iter().map(|text| parse_uuid(text)).collect()
    }

    /// What Project `id` holds as its intent, read in one snapshot.
    ///
    /// # Errors
    /// `NotFound` for an unknown Project; `PersistenceFailure` for a corrupt
    /// record.
    pub async fn project_desired(&self, id: Uuid) -> Result<ProjectDesired> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let desired = read_desired(&mut snapshot, id).await?;
        snapshot.rollback().await?;
        Ok(desired)
    }

    /// Add whole sessions to Project `id` in one transaction, all or none
    /// (PRJ-FR-08). Each session must pass the admission rule now, at its
    /// `expected` basis, into its group on its own rig; `groups` are the new
    /// framing groups the adds go into, and each gets a session. Each
    /// session's live logical captures are recorded with every copy's
    /// decision revision and observation: Usable ones included, the others
    /// visibly excluded until the user includes them (VSEL-FR-15). A session
    /// whose Target or rig the Project lacks adds them too (PRJ-FR-02).
    ///
    /// # Errors
    /// `Conflict` for a stale Project revision, a superseded session (with
    /// its successors), a session whose decision revision is not the add's
    /// `decision_revision` or a basis other than `expected`; `StalePrefill` for
    /// a session whose current Target is not its add's `target_id`, which
    /// refuses the whole batch; `NotFound` for an
    /// unknown Project, group or session; `InvalidInput` for a Project that
    /// isn't open, a session listed twice or already held, a capture or copy
    /// another held session holds, a group no add uses or a name another
    /// group has, and every admission blocker; `SourceUnavailable` for a
    /// session that is not available (offline, missing, unreadable), which
    /// refuses the whole batch.
    pub async fn add_project_sessions(
        &self,
        id: Uuid,
        expected: Revision,
        groups: &[NewGroup],
        adds: &[SessionAdd],
    ) -> Result<ProjectDesired> {
        let desired = write_txn!(self, |conn| {
            let next = begin_edit(conn, id, expected).await?;
            add_members(conn, id, groups, adds).await?;
            commit_revision(conn, id, next).await?;
            read_desired_for_display(conn, id).await?
        });
        Ok(desired)
    }

    /// Remove whole sessions from Project `id` with their captures. A
    /// framing group left empty goes with them, unless it carries goals.
    /// Subjects and rigs stay (PRJ-FR-02).
    ///
    /// # Errors
    /// `Conflict` for a stale revision; `NotFound` for an unknown Project or a
    /// session it doesn't hold; `InvalidInput` for a Project that isn't open.
    pub async fn remove_project_sessions(
        &self,
        id: Uuid,
        expected: Revision,
        sessions: &[Uuid],
    ) -> Result<ProjectDesired> {
        require_distinct(sessions.iter().copied(), "session", "sessions")?;
        let desired = write_txn!(self, |conn| {
            let next = begin_edit(conn, id, expected).await?;
            for session in sessions {
                require_held(conn, id, *session).await?;
                delete_member(conn, id, *session).await?;
            }
            drop_empty_framing_groups(conn, id).await?;
            commit_revision(conn, id, next).await?;
            read_desired_for_display(conn, id).await?
        });
        Ok(desired)
    }

    /// Move held sessions into `group_id` of their own rig; the user's move
    /// survives recomputation (PRJ-FR-27, PRJ-FR-31). A framing group left
    /// empty goes, unless it carries goals.
    ///
    /// # Errors
    /// `Conflict` for a stale revision; `NotFound` for an unknown Project,
    /// group or held session; `InvalidInput` for a Project that isn't open or
    /// a group of another rig.
    pub async fn move_project_sessions(
        &self,
        id: Uuid,
        expected: Revision,
        sessions: &[Uuid],
        group_id: Uuid,
    ) -> Result<ProjectDesired> {
        require_distinct(sessions.iter().copied(), "session", "sessions")?;
        let desired = write_txn!(self, |conn| {
            let next = begin_edit(conn, id, expected).await?;
            move_sessions(conn, id, sessions, group_id).await?;
            drop_empty_framing_groups(conn, id).await?;
            commit_revision(conn, id, next).await?;
            read_desired_for_display(conn, id).await?
        });
        Ok(desired)
    }

    /// Create a group (PRJ-FR-27) and move `sessions` into it: with sessions
    /// of one group this is a split. The user names it when it is created.
    ///
    /// # Errors
    /// As [`Catalog::move_project_sessions`], and `InvalidInput` for a name
    /// another group of the Project has.
    pub async fn create_project_group(
        &self,
        id: Uuid,
        expected: Revision,
        group: &NewGroup,
        sessions: &[Uuid],
    ) -> Result<ProjectDesired> {
        require_distinct(sessions.iter().copied(), "session", "sessions")?;
        let desired = write_txn!(self, |conn| {
            let next = begin_edit(conn, id, expected).await?;
            insert_group(conn, id, group).await?;
            move_sessions(conn, id, sessions, group.id).await?;
            drop_empty_framing_groups(conn, id).await?;
            commit_revision(conn, id, next).await?;
            read_desired_for_display(conn, id).await?
        });
        Ok(desired)
    }

    /// Remove an empty group.
    ///
    /// # Errors
    /// `Conflict` for a stale revision; `NotFound` for an unknown Project or
    /// group; `InvalidInput` for a Project that isn't open, or a group that
    /// still holds sessions or goals.
    pub async fn remove_project_group(
        &self,
        id: Uuid,
        expected: Revision,
        group_id: Uuid,
    ) -> Result<ProjectDesired> {
        let desired = write_txn!(self, |conn| {
            let next = begin_edit(conn, id, expected).await?;
            require_group(conn, id, group_id).await?;
            let (sessions, goals): (i64, i64) = sqlx::query_as(
                "SELECT (SELECT count(*) FROM project_sessions WHERE group_id = ?1), \
                 (SELECT count(*) FROM project_goals WHERE group_id = ?1)",
            )
            .bind(group_id.to_string())
            .fetch_one(&mut *conn)
            .await?;
            if sessions > 0 {
                return Err(LibraryError::InvalidInput(format!(
                    "group {group_id} still holds {sessions} sessions; move or remove them first"
                )));
            }
            if goals > 0 {
                return Err(LibraryError::InvalidInput(format!(
                    "group {group_id} still has goals; remove them first"
                )));
            }
            sqlx::query("DELETE FROM project_groups WHERE id = ?1")
                .bind(group_id.to_string())
                .execute(&mut *conn)
                .await?;
            commit_revision(conn, id, next).await?;
            read_desired_for_display(conn, id).await?
        });
        Ok(desired)
    }

    /// Rename a group; its folder changes on the next Apply (PRJ-FR-27).
    ///
    /// # Errors
    /// `Conflict` for a stale revision; `NotFound` for an unknown Project or
    /// group; `InvalidInput` for a Project that isn't open or a name another
    /// group has.
    pub async fn rename_project_group(
        &self,
        id: Uuid,
        expected: Revision,
        group_id: Uuid,
        name: &GroupName,
    ) -> Result<ProjectDesired> {
        let desired = write_txn!(self, |conn| {
            let next = begin_edit(conn, id, expected).await?;
            require_group(conn, id, group_id).await?;
            rename(conn, id, group_id, name).await?;
            commit_revision(conn, id, next).await?;
            read_desired_for_display(conn, id).await?
        });
        Ok(desired)
    }

    /// Mark a group a mosaic panel, or not, optionally renaming it in the
    /// same edit (PRJ-FR-29): a panel group carries only the PANEL token and
    /// its own goals.
    ///
    /// # Errors
    /// As [`Catalog::rename_project_group`], and `InvalidInput` for unmarking
    /// a panel group that has goals.
    pub async fn set_project_group_panel(
        &self,
        id: Uuid,
        expected: Revision,
        group_id: Uuid,
        panel: bool,
        name: Option<&GroupName>,
    ) -> Result<ProjectDesired> {
        let desired = write_txn!(self, |conn| {
            let next = begin_edit(conn, id, expected).await?;
            require_group(conn, id, group_id).await?;
            if !panel && has_goals(conn, group_id).await? {
                return Err(LibraryError::InvalidInput(format!(
                    "group {group_id} has panel goals and stays a panel; remove them first"
                )));
            }
            sqlx::query("UPDATE project_groups SET panel = ?2 WHERE id = ?1")
                .bind(group_id.to_string())
                .bind(i64::from(panel))
                .execute(&mut *conn)
                .await?;
            if let Some(name) = name {
                rename(conn, id, group_id, name).await?;
            }
            commit_revision(conn, id, next).await?;
            read_desired_for_display(conn, id).await?
        });
        Ok(desired)
    }

    /// The user's choice for held frames (VSEL-FR-10, VSEL-FR-15): exclude
    /// them from this Project, include them although the Library has them
    /// Unusable, or follow the Library again. Files and library quality stay.
    ///
    /// # Errors
    /// `Conflict` for a stale revision; `NotFound` for an unknown Project or
    /// a capture it doesn't hold; `InvalidInput` for a Project that isn't
    /// open or no capture.
    pub async fn set_project_frames(
        &self,
        id: Uuid,
        expected: Revision,
        capture_keys: &[Uuid],
        choice: FrameChoice,
    ) -> Result<ProjectDesired> {
        if capture_keys.is_empty() {
            return Err(LibraryError::invalid_field("captureKeys", "no frame chosen"));
        }
        require_distinct(capture_keys.iter().copied(), "capture", "captureKeys")?;
        let desired = write_txn!(self, |conn| {
            let next = begin_edit(conn, id, expected).await?;
            let held = read_captures(conn, id).await?;
            let live = live_copies(conn, held.values().flatten()).await?;
            for key in capture_keys {
                let capture = held
                    .values()
                    .flatten()
                    .find(|capture| capture.capture_key == *key)
                    .ok_or_else(|| {
                    LibraryError::NotFound(format!("capture {key} of project {id}"))
                })?;
                let quality =
                    live_quality(&live_of(capture, &live)).unwrap_or(ApplicableQuality::Unreviewed);
                write_inclusion(conn, id, *key, CaptureInclusion::chosen(choice, quality)).await?;
            }
            commit_revision(conn, id, next).await?;
            read_desired_for_display(conn, id).await?
        });
        Ok(desired)
    }

    /// The View step's settings (VSEL-FR-16, PREP-FR-04/06, PRJ-FR-28): input
    /// mode, this Project's keyword names (`None` uses Settings), the
    /// application and the processing location. A mode switch reaches the
    /// View only through Apply.
    ///
    /// # Errors
    /// `Conflict` for a stale revision; `NotFound` for an unknown Project or
    /// application profile; `InvalidInput` for a Project that isn't open.
    pub async fn set_project_view_settings(
        &self,
        id: Uuid,
        expected: Revision,
        settings: &ProjectViewSettings,
    ) -> Result<ProjectDesired> {
        let desired = write_txn!(self, |conn| {
            let next = begin_edit(conn, id, expected).await?;
            if let Some(profile) = settings.profile_id {
                let known: bool =
                    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM profiles WHERE id = ?1)")
                        .bind(profile.to_string())
                        .fetch_one(&mut *conn)
                        .await?;
                if !known {
                    return Err(LibraryError::NotFound(format!("application profile {profile}")));
                }
            }
            let keywords = settings.keywords.as_ref();
            // STO-IMP-FR-09: keywords being saved meet the WBPP rules; the
            // recorded ones a save keeps are not refused for an older rule.
            if let Some(saving) = keywords {
                if read_desired(conn, id).await?.settings.keywords.as_ref() != Some(saving) {
                    saving.validate().map_err(|error| error.within_field("keywords"))?;
                }
            }
            sqlx::query(
                "UPDATE projects SET view_mode = ?2, group_keyword = ?3, panel_keyword = ?4, \
                 profile_id = ?5, processing_parent = ?6 WHERE id = ?1",
            )
            .bind(id.to_string())
            .bind(to_text(&settings.mode)?)
            .bind(keywords.map(|keywords| keywords.group().as_str().to_owned()))
            .bind(keywords.map(|keywords| keywords.panel().as_str().to_owned()))
            .bind(settings.profile_id.map(|profile| profile.to_string()))
            .bind(settings.parent.as_ref().map(to_json).transpose()?)
            .execute(&mut *conn)
            .await?;
            if let Some(parent) = &settings.parent {
                remember_project_folder(conn, parent).await?;
            }
            commit_revision(conn, id, next).await?;
            read_desired_for_display(conn, id).await?
        });
        Ok(desired)
    }

    /// Discard Project `id`'s own edits since its installed View (D-W100,
    /// D-W109, VSEL-FR-12, VSEL-AC-33): the sessions it added go, the ones
    /// it removed come back with the frames and choices it held, moved
    /// sessions go back to their groups, and its groups, names, mosaic
    /// marks, frame choices, input mode and keywords return to what that
    /// View was built from. A Library change stays pending, because it is
    /// fixed at its source or by removing the session, and the successors a
    /// regroup carried in place of a session stay; goals, subjects,
    /// rigs, notes and the application and processing location are no
    /// View inputs and stay. All or none, one revision.
    ///
    /// # Errors
    /// `Conflict` for a stale revision, or with its successors for a removed
    /// session the Library has since regrouped; `NotFound` for an unknown
    /// Project; `InvalidInput` for a Project that isn't open, has no View
    /// yet or no edit of its own pending, a group to remove or unmark that
    /// carries goals, or a removed session that can no longer join,
    /// naming each blocker.
    pub async fn discard_project_edits(
        &self,
        id: Uuid,
        expected: Revision,
    ) -> Result<ProjectDesired> {
        let desired = write_txn!(self, |conn| {
            let next = begin_edit(conn, id, expected).await?;
            let Some(applied) = installed_basis(conn, id).await? else {
                return Err(LibraryError::InvalidInput(format!(
                    "project {id} has no View yet, so it has no pending edit to discard"
                )));
            };
            let desired = read_desired(conn, id).await?;
            let pending = changes_against(conn, &desired, &applied).await?;
            if !pending.iter().any(PendingChange::discardable) {
                return Err(LibraryError::InvalidInput(format!(
                    "project {id} has no edit of its own to discard"
                )));
            }
            restore_basis(conn, &desired, &applied).await?;
            commit_revision(conn, id, next).await?;
            read_desired_for_display(conn, id).await?
        });
        Ok(desired)
    }

    /// Discard one of Project `id`'s own pending changes back to the basis
    /// of its installed View, in one edit (D-W109, VSEL-FR-12): an added
    /// session goes; a removed session rejoins its basis group through
    /// admission with its frames and choices; a moved session returns to
    /// its basis group and placement; frame choices, a group's name and
    /// mosaic mark, the input mode and the keywords return; an added empty
    /// group goes; a removed group comes back. A group the change needs
    /// that the Project removed comes back with it.
    ///
    /// # Errors
    /// `Conflict` for a stale revision; `NotFound` for an unknown Project;
    /// `InvalidInput` for a Library or calibration change (fixed at its
    /// source), a change that is not pending at this revision, a Project
    /// that isn't open or has no View, a basis name another group now has,
    /// an added group that still holds sessions or goals, a panel group
    /// with goals, or a removed session that can no longer join.
    pub async fn discard_project_change(
        &self,
        id: Uuid,
        expected: Revision,
        change: &PendingChange,
    ) -> Result<ProjectDesired> {
        if !change.discardable() {
            return Err(LibraryError::InvalidInput(
                "a Library or calibration change is fixed at its source, not discarded on the \
                 Project"
                    .into(),
            ));
        }
        let desired = write_txn!(self, |conn| {
            let next = begin_edit(conn, id, expected).await?;
            let Some(applied) = installed_basis(conn, id).await? else {
                return Err(LibraryError::InvalidInput(format!(
                    "project {id} has no View yet, so it has no pending edit to discard"
                )));
            };
            let desired = read_desired(conn, id).await?;
            if !changes_against(conn, &desired, &applied).await?.contains(change) {
                return Err(LibraryError::InvalidInput(format!(
                    "that change is not pending on project {id}; read its pending changes again"
                )));
            }
            discard_one(conn, &desired, &applied, change).await?;
            commit_revision(conn, id, next).await?;
            read_desired_for_display(conn, id).await?
        });
        Ok(desired)
    }

    /// The pending changes of Project `id` (VSEL-FR-12, D-W100, D-W109):
    /// its desired state with the live Library against the basis of its
    /// installed View, each labelled with its source. The Project's own
    /// edits come first, then the Library's: frames it rejected or restored,
    /// calibration reassigned on a held session, and held sessions it no
    /// longer has Ready or regrouped. A Project with no View yet, or one
    /// that isn't open, has none. Read-only.
    ///
    /// # Errors
    /// `NotFound` for an unknown Project; `PersistenceFailure` for a corrupt
    /// record.
    pub async fn project_pending_changes(&self, id: Uuid) -> Result<Vec<PendingChange>> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let changes = pending_changes(&mut snapshot, id).await?;
        snapshot.rollback().await?;
        Ok(changes)
    }

    /// The Ready sessions Project `id` suggests and doesn't hold (PRJ-FR-09),
    /// each with what keeps it out for now. A suggestion is never added by
    /// itself; a session that needs review, a superseded or Trashed one is
    /// not suggested, and a Project that isn't open suggests nothing.
    /// Read-only.
    ///
    /// # Errors
    /// `NotFound` for an unknown Project; `PersistenceFailure` for a corrupt
    /// record.
    pub async fn project_suggestions(&self, id: Uuid) -> Result<Vec<ProjectSuggestion>> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let suggestions = suggestions(&mut snapshot, id).await?;
        snapshot.rollback().await?;
        Ok(suggestions)
    }
}

impl Catalog {
    /// The sessions the Add sessions… picker lists for Project `id`
    /// (VSEL-FR-03): current Ready sessions with a confirmed Target and rig
    /// and a live frame, that the Project doesn't hold. A suggestion is one
    /// whose Target is a subject and whose rig is on the Project's list. An
    /// open Project only. Read-only.
    ///
    /// # Errors
    /// `NotFound` for an unknown Project; `PersistenceFailure` for a corrupt
    /// record.
    pub async fn project_picker_candidates(&self, id: Uuid) -> Result<Vec<PickerCandidate>> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let found = picker_candidates(&mut snapshot, id).await?;
        snapshot.rollback().await?;
        Ok(found)
    }
}

async fn picker_candidates(conn: &mut SqliteConnection, id: Uuid) -> Result<Vec<PickerCandidate>> {
    if !read_lifecycle(conn, id).await?.is_open() {
        return Ok(Vec::new());
    }
    let rows = sqlx::query(
        "SELECT s.id AS session_id, s.date_basis, ea.equipment_id AS rig_id, \
         EXISTS (SELECT 1 FROM project_rigs pr WHERE pr.project_id = ?1 \
         AND pr.equipment_id = ea.equipment_id) AS is_rig \
         FROM sessions s \
         JOIN associations ea ON ea.session_id = s.id AND ea.kind = 'equipment' \
         AND ea.state = 'confirmed' \
         WHERE s.superseded_by IS NULL \
         AND EXISTS (SELECT 1 FROM live_assets a WHERE a.session_id = s.id) \
         AND NOT EXISTS (SELECT 1 FROM project_sessions held WHERE held.project_id = ?1 \
         AND held.session_id = s.id) \
         ORDER BY s.date_basis, s.id",
    )
    .bind(id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    let subjects: BTreeSet<Uuid> =
        sqlx::query("SELECT target_id FROM project_subjects WHERE project_id = ?1")
            .bind(id.to_string())
            .fetch_all(&mut *conn)
            .await?
            .iter()
            .map(|row| parse_uuid(&row.try_get::<String, _>("target_id")?))
            .collect::<Result<_>>()?;
    let targets = crate::admission::CurrentTargets::read(conn).await?;
    let mut found = Vec::new();
    for row in &rows {
        let session_id = parse_uuid(&row.try_get::<String, _>("session_id")?)?;
        let Some(target_id) =
            crate::admission::session_target(conn, session_id, &targets).await?.target()
        else {
            continue;
        };
        let admission = admission::read_admission(conn, session_id).await?;
        if admission.intake.superseded || admission.intake.readiness() != SessionReadiness::Ready {
            continue;
        }
        found.push(PickerCandidate {
            session_id,
            target_id,
            rig_id: parse_uuid(&row.try_get::<String, _>("rig_id")?)?,
            date_basis: row.try_get("date_basis")?,
            suggested: subjects.contains(&target_id) && row.try_get::<i64, _>("is_rig")? != 0,
            admission,
        });
    }
    Ok(found)
}

/// The Project folder default becomes `parent`, in the transaction that saved
/// it as a Project's parent.
async fn remember_project_folder(conn: &mut SqliteConnection, parent: &NativePath) -> Result<()> {
    sqlx::query(
        "INSERT INTO project_folder_default (id, parent) VALUES (1, ?1) \
         ON CONFLICT (id) DO UPDATE SET parent = excluded.parent",
    )
    .bind(to_json(parent)?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// A session [`Catalog::project_confirmable_sessions`] found: the Target it
/// joins on and what is left to confirm.
#[derive(Clone, Debug)]
pub struct ConfirmableCandidate {
    pub session_id: Uuid,
    pub target_id: Uuid,
    /// The Target is only suggested: confirm it first.
    pub confirms_target: bool,
    /// The suggested rig to confirm; `None` when the session's rig is confirmed already.
    pub rig_id: Option<Uuid>,
    pub date_basis: Option<String>,
}

impl Catalog {
    /// The sessions one step from the Add sessions… picker of Project `id`
    /// (F-26): current sessions with live frames that the Project doesn't
    /// hold, whose review is finished and that lack only a Target, a rig or
    /// both: a Target that counts as confirmed and is a subject, or a
    /// suggested one that is, and a rig that is confirmed, or suggested and on
    /// the Project's list. Confirming those makes them Ready. An open Project
    /// only. Read-only.
    ///
    /// # Errors
    /// `NotFound` for an unknown Project; `PersistenceFailure` for a corrupt
    /// record.
    pub async fn project_confirmable_sessions(
        &self,
        id: Uuid,
    ) -> Result<Vec<ConfirmableCandidate>> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let found = confirmable_candidates(&mut snapshot, id).await?;
        snapshot.rollback().await?;
        Ok(found)
    }
}

pub async fn confirmable_candidates(
    conn: &mut SqliteConnection,
    id: Uuid,
) -> Result<Vec<ConfirmableCandidate>> {
    if !read_lifecycle(conn, id).await?.is_open() {
        return Ok(Vec::new());
    }
    let rows = sqlx::query(
        "SELECT s.id AS session_id, s.date_basis, \
         (SELECT ea.equipment_id FROM associations ea WHERE ea.session_id = s.id \
          AND ea.kind = 'equipment' AND ea.state = 'suggested' AND ea.equipment_id IS NOT NULL \
          AND EXISTS (SELECT 1 FROM project_rigs pr WHERE pr.project_id = ?1 \
          AND pr.equipment_id = ea.equipment_id) ORDER BY ea.equipment_id LIMIT 1) AS rig_id, \
         (SELECT ta.target_id FROM associations ta WHERE ta.session_id = s.id \
          AND ta.kind = 'target' AND ta.state = 'suggested' AND ta.target_id IS NOT NULL \
          AND EXISTS (SELECT 1 FROM project_subjects ps WHERE ps.project_id = ?1 \
          AND ps.target_id = ta.target_id) ORDER BY ta.target_id LIMIT 1) AS suggested_target \
         FROM sessions s \
         WHERE s.superseded_by IS NULL \
         AND EXISTS (SELECT 1 FROM live_assets a WHERE a.session_id = s.id) \
         AND NOT EXISTS (SELECT 1 FROM project_sessions held WHERE held.project_id = ?1 \
         AND held.session_id = s.id) \
         ORDER BY s.date_basis, s.id",
    )
    .bind(id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    let subjects: BTreeSet<Uuid> =
        sqlx::query("SELECT target_id FROM project_subjects WHERE project_id = ?1")
            .bind(id.to_string())
            .fetch_all(&mut *conn)
            .await?
            .iter()
            .map(|row| parse_uuid(&row.try_get::<String, _>("target_id")?))
            .collect::<Result<_>>()?;
    let targets = crate::admission::CurrentTargets::read(conn).await?;
    let mut found = Vec::new();
    for row in &rows {
        let session_id = parse_uuid(&row.try_get::<String, _>("session_id")?)?;
        let suggested_rig =
            row.try_get::<Option<String>, _>("rig_id")?.map(|rig| parse_uuid(&rig)).transpose()?;
        let suggested_target = row
            .try_get::<Option<String>, _>("suggested_target")?
            .map(|target| parse_uuid(&target))
            .transpose()?;
        let admission = admission::read_admission(conn, session_id).await?;
        // Review is finished; what the session lacks is its Target, its rig, or both.
        let intake = &admission.intake;
        if intake.superseded
            || !intake.review_finished
            || intake.unreviewed_frames > 0
            || intake.changed_frames > 0
        {
            continue;
        }
        let (target_id, confirms_target, rig_id) = match intake.readiness() {
            SessionReadiness::NeedsRig => {
                let Some(rig_id) = suggested_rig else { continue };
                let Some(target_id) =
                    crate::admission::session_target(conn, session_id, &targets).await?.target()
                else {
                    continue;
                };
                (target_id, false, Some(rig_id))
            }
            SessionReadiness::NeedsTarget => {
                let Some(target_id) = suggested_target else { continue };
                // A confirmed rig stands; without one the suggested rig must be on the list.
                if intake.rig_id.is_none() && suggested_rig.is_none() {
                    continue;
                }
                (target_id, true, if intake.rig_id.is_some() { None } else { suggested_rig })
            }
            _ => continue,
        };
        if !subjects.contains(&target_id) {
            continue;
        }
        found.push(ConfirmableCandidate {
            session_id,
            target_id,
            confirms_target,
            rig_id,
            date_basis: row.try_get("date_basis")?,
        });
    }
    Ok(found)
}

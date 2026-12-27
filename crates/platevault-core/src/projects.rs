// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Projects (spec 065, 066): their inputs, and the Project as a reference
//! source for Retire location review.
//!
//! A Project's inputs are edited through the catalog under the Project
//! revision (`persistence_library::project_inputs`). The edits here add the
//! core rules: where an added session goes and what a new group is called
//! ([`crate::project_groups`]), that no two groups share a folder, and that
//! the View step's processing location is absolute ([`crate::layout`]). The
//! catalog's own edits (remove or move sessions, frame choices, an empty
//! group's removal) need no core rule and are called directly. No edit
//! touches the View: once it exists, each reads as a pending change until
//! Apply (D-W100).
//!
//! A panel map derives its display geometry from groups' anchor framings
//! (PRJ-FR-29; VSEL-FR-07), alongside the Sessions step's derived data.
//!

use std::collections::hash_map::Entry;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use persistence_library::{
    Catalog, ConfirmableCandidate, NewGroup, SessionAdd, SessionDetail, SessionQuery, SessionsTxn,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::grouping::OnRig;
use crate::layout;
use crate::library::{AssetReferences, Library, ReferencesFuture};
use crate::project_groups::{
    group_folders, panel_name, place_sessions, require_distinct_folders, split_name, PlacementPlan,
    SessionToPlace,
};
use crate::rig::rig_field_of_view;
use crate::{
    AdmissionBasis, AdmissionRefusal, Association, ConfirmAndAdded, Equipment, ExpectedSession,
    FieldOfView, FramingEvidence, FramingMargins, GroupKeywords, GroupName, GroupOrigin, HeldFrame,
    LeftOut, LibraryError, OpticsSignature, PendingChange, Project, ProjectAdded, ProjectDesired,
    ProjectGroup, ProjectInput, ProjectSuggestion, ProjectViewSettings, ReferenceKind, Revision,
    RigVersion, Session, SessionAdmission, SessionPlacement,
};

/// One session to add, at the admission basis the user saw (`None` takes
/// the current one), on the Target the user saw it on: the add refuses it
/// with `StalePrefill` when the session's current Target is another. The
/// add refuses the whole batch with `Conflict` when a decision has changed a
/// session since `decision_revision` was read (PRJ-FR-08).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct SessionToAdd {
    pub session_id: Uuid,
    #[serde(default)]
    pub expected: Option<AdmissionBasis>,
    pub decision_revision: Revision,
    pub target_id: Uuid,
}

/// One group's folder in the next View; `None` while the Project has one
/// group (D-W114).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct GroupFolder {
    pub group_id: Uuid,
    pub folder: Option<String>,
}

/// A Project's Sessions step (PRJ-FR-07, VSEL-FR-02): its inputs, derived
/// folders and panel outlines, pending changes, suggestions and adjustable
/// mosaic panel offers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ProjectInputs {
    pub desired: ProjectDesired,
    pub keywords: GroupKeywords,
    pub folders: Vec<GroupFolder>,
    pub pending: Vec<PendingChange>,
    pub suggestions: Vec<ProjectSuggestion>,
    pub panels: Vec<crate::project_groups::PanelOutline>,
    pub panel_offers: Vec<crate::project_groups::PanelOffer>,
    /// Every held copy and whether it still resolves to a live frame.
    pub held_frames: Vec<HeldFrame>,
}

pub(crate) const UNKNOWN_OPTICS: OpticsSignature = OpticsSignature {
    camera_id: None,
    telescope_id: None,
    focal_length_mm: None,
    reducer_id: None,
};

impl Library {
    /// The Project's Sessions step. Read-only.
    ///
    /// # Errors
    /// `NotFound` for an unknown Project; `PersistenceFailure` for a corrupt
    /// record.
    pub async fn project_inputs(&self, id: Uuid) -> Result<ProjectInputs, LibraryError> {
        let catalog = self.catalog();
        let (desired, held_frames) = catalog.project_desired_and_held_frames(id).await?;
        let workflow = catalog.workflow_settings().await?.0;
        let keywords =
            desired.settings.keywords.clone().unwrap_or_else(|| workflow.keywords.clone());
        let folders = group_folders(&desired, &keywords)?
            .into_iter()
            .map(|(group_id, folder)| GroupFolder { group_id, folder })
            .collect();
        let panels =
            desired.groups.iter().filter_map(crate::project_groups::panel_outline).collect();
        let panel_offers = crate::project_groups::panel_offers(&desired.groups, &workflow.framing);
        let pending = catalog.project_pending_changes(id).await?;
        let suggestions = catalog.project_suggestions(id).await?;
        Ok(ProjectInputs {
            desired,
            keywords,
            folders,
            pending,
            suggestions,
            panels,
            panel_offers,
            held_frames,
        })
    }

    /// Add whole sessions to Project `id` in one edit (PRJ-FR-08): each into
    /// `group` when given, which is the user's choice, else into the framing
    /// group of its rig and optics, or a new one with its default name
    /// (PRJ-FR-27, PRJ-FR-31). Only a Ready session with settled calibration
    /// joins, at the basis the user saw; the catalog checks it inside the
    /// write. Its Target and rig join the Project when it lacks them.
    ///
    /// # Errors
    /// `InvalidInput` naming every admission blocker, or for a session with
    /// no confirmed rig; otherwise as `Catalog::add_project_sessions`.
    pub async fn add_project_sessions(
        &self,
        id: Uuid,
        expected: Revision,
        sessions: &[SessionToAdd],
        group: Option<Uuid>,
    ) -> Result<ProjectDesired, LibraryError> {
        let catalog = self.catalog();
        let desired = catalog.project_desired(id).await?;
        let plan = self.placement(&desired.groups, sessions, group).await?;
        catalog.add_project_sessions(id, expected, &plan.groups, &plan.adds).await
    }

    /// Add to Project from a session row (LIB-FR-17, PRJ-FR-08, PRJ-FR-19):
    /// the session joins whole, placed as [`Self::add_project_sessions`]
    /// places it, with its Target as a subject and its rig when the Project
    /// lacks them, in one Project revision. Only a session whose calibration
    /// is settled joins. It commits only on the session, Project revision and
    /// Target the user previewed (`Catalog::preview_project_addition`):
    /// `target_id` and whether it `adds_subject`.
    ///
    /// # Errors
    /// `InvalidInput` naming every admission blocker, such as the calibration
    /// kinds to choose first, or for a session with no confirmed rig;
    /// otherwise as `Catalog::add_session_to_project`.
    pub async fn add_session_to_project(
        &self,
        session: &ExpectedSession,
        project_id: Uuid,
        expected_revision: Revision,
        target_id: Uuid,
        adds_subject: bool,
    ) -> Result<ProjectAdded, LibraryError> {
        let catalog = self.catalog();
        let desired = catalog.project_desired(project_id).await?;
        let add = [SessionToAdd {
            session_id: session.session_id,
            expected: None,
            decision_revision: session.decision_revision,
            target_id,
        }];
        let plan = self.placement(&desired.groups, &add, None).await?;
        catalog
            .add_session_to_project(
                session,
                project_id,
                expected_revision,
                target_id,
                adds_subject,
                &plan.groups,
                &plan.adds,
            )
            .await
    }

    /// Create Project from a session row (LIB-FR-17, PRJ-FR-01): the Project
    /// `input` describes, as `Catalog::project_prefill` prefills it, holding
    /// the session in a new group of its rig, all at revision 1. Like Add to
    /// Project it holds only a session whose calibration is settled;
    /// otherwise no Project is saved. `target_id` is the Target the prefill
    /// resolved, kept apart from the editable subjects.
    ///
    /// # Errors
    /// As [`Self::add_session_to_project`], and as `Catalog::create_project`
    /// for the input.
    pub async fn create_project_from_session(
        &self,
        input: &ProjectInput,
        target_id: Uuid,
        session: &ExpectedSession,
    ) -> Result<Project, LibraryError> {
        let add = [SessionToAdd {
            session_id: session.session_id,
            expected: None,
            decision_revision: session.decision_revision,
            target_id,
        }];
        let plan = self.placement(&[], &add, None).await?;
        self.catalog()
            .create_project_with_session(input, target_id, session, &plan.groups, &plan.adds)
            .await
    }

    /// Where `sessions` go in a Project with `groups`: into `group` when
    /// given, else as [`place_sessions`] places them, with every group's
    /// folder still distinct.
    async fn placement(
        &self,
        groups: &[ProjectGroup],
        sessions: &[SessionToAdd],
        group: Option<Uuid>,
    ) -> Result<PlacementPlan, LibraryError> {
        let mut places = Vec::with_capacity(sessions.len());
        for session in sessions {
            places.push(self.session_to_place(session).await?);
        }
        self.plan_placement(groups, &places, group).await
    }

    async fn plan_placement(
        &self,
        groups: &[ProjectGroup],
        places: &[SessionToPlace],
        group: Option<Uuid>,
    ) -> Result<PlacementPlan, LibraryError> {
        let margins = self.catalog().workflow_settings().await?.0.framing;
        let plan = match group {
            Some(group_id) => PlacementPlan {
                groups: Vec::new(),
                adds: places
                    .iter()
                    .map(|place| SessionAdd {
                        session_id: place.session_id,
                        group_id,
                        placement: SessionPlacement::User,
                        expected: place.expected,
                        decision_revision: place.decision_revision,
                        target_id: place.target_id,
                    })
                    .collect(),
            },
            None => place_sessions(groups, places, &margins)?,
        };
        require_distinct_folders(
            groups.iter().map(|group| &group.name).chain(plan.groups.iter().map(|g| &g.name)),
        )?;
        Ok(plan)
    }

    /// Create a group on `rig_id`, named by the user, and move `sessions` of
    /// that rig into it (PRJ-FR-27). It takes the optics and framing of the
    /// group the first session leaves, else the rig's latest version.
    ///
    /// # Errors
    /// `InvalidInput` for a blank name or one sharing another group's folder;
    /// otherwise as `Catalog::create_project_group`.
    pub async fn create_project_group(
        &self,
        id: Uuid,
        expected: Revision,
        rig_id: Uuid,
        name: &str,
        sessions: &[Uuid],
    ) -> Result<ProjectDesired, LibraryError> {
        let desired = self.catalog().project_desired(id).await?;
        let name = GroupName::new(name)?;
        let source = sessions.first().and_then(|session| group_of(&desired, *session));
        let (optics, framing) = match source {
            Some(group) => (group.optics.clone(), group.framing),
            None => (self.latest_optics(rig_id).await?, None),
        };
        self.create_group(&desired, expected, rig_id, name, optics, framing, sessions).await
    }

    /// Split `sessions` off their group into a new group of the same rig,
    /// optics and framing, named `name` or by default "<Rig> · 2" (PRJ-FR-27).
    ///
    /// # Errors
    /// `InvalidInput` for no session, a session of another group, or a name
    /// sharing another group's folder; `NotFound` for an unknown group;
    /// otherwise as `Catalog::create_project_group`.
    pub async fn split_project_group(
        &self,
        id: Uuid,
        expected: Revision,
        group_id: Uuid,
        sessions: &[Uuid],
        name: Option<&str>,
    ) -> Result<ProjectDesired, LibraryError> {
        let desired = self.catalog().project_desired(id).await?;
        let source = desired
            .groups
            .iter()
            .find(|group| group.id == group_id)
            .ok_or_else(|| LibraryError::NotFound(format!("group {group_id} of project {id}")))?
            .clone();
        if sessions.is_empty() {
            return Err(LibraryError::InvalidInput("a split moves at least one session".into()));
        }
        if let Some(stray) = sessions
            .iter()
            .find(|session| group_of(&desired, **session).map(|g| g.id) != Some(group_id))
        {
            return Err(LibraryError::InvalidInput(format!(
                "session {stray} is not in group {}",
                source.name.as_str()
            )));
        }
        let name = match name {
            Some(name) => GroupName::new(name)?,
            None => split_name(&desired, &self.catalog().equipment(source.rig_id).await?.name)?,
        };
        self.create_group(
            &desired,
            expected,
            source.rig_id,
            name,
            source.optics.clone(),
            source.framing,
            sessions,
        )
        .await
    }

    /// Rename a group; its folder changes on the next Apply (PRJ-FR-27).
    ///
    /// # Errors
    /// `InvalidInput` for a blank name or one sharing another group's folder;
    /// otherwise as `Catalog::rename_project_group`.
    pub async fn rename_project_group(
        &self,
        id: Uuid,
        expected: Revision,
        group_id: Uuid,
        name: &str,
    ) -> Result<ProjectDesired, LibraryError> {
        let desired = self.catalog().project_desired(id).await?;
        let name = GroupName::new(name)?;
        require_renamed_folders(&desired, group_id, &name)?;
        self.catalog().rename_project_group(id, expected, group_id, &name).await
    }

    /// Mark a group a mosaic panel, or not (PRJ-FR-29). Marking it names it
    /// `name`, or by default "Panel N" from its sessions' capture name or
    /// numbered (PRJ-FR-27); unmarking keeps the name unless one is given.
    ///
    /// # Errors
    /// `InvalidInput` for a blank name or one sharing another group's folder;
    /// `NotFound` for an unknown group; otherwise as
    /// `Catalog::set_project_group_panel`.
    pub async fn set_project_group_panel(
        &self,
        id: Uuid,
        expected: Revision,
        group_id: Uuid,
        panel: bool,
        name: Option<&str>,
    ) -> Result<ProjectDesired, LibraryError> {
        let catalog = self.catalog();
        let desired = catalog.project_desired(id).await?;
        if desired.groups.iter().all(|group| group.id != group_id) {
            return Err(LibraryError::NotFound(format!("group {group_id} of project {id}")));
        }
        let name = match name {
            Some(name) => Some(GroupName::new(name)?),
            None if panel => {
                let capture_name = self.capture_name(&desired, group_id).await?;
                Some(panel_name(&desired, group_id, capture_name.as_deref())?)
            }
            None => None,
        };
        if let Some(name) = &name {
            require_renamed_folders(&desired, group_id, name)?;
        }
        catalog.set_project_group_panel(id, expected, group_id, panel, name.as_ref()).await
    }

    /// The View step's settings (VSEL-FR-16, PREP-FR-04/06, PRJ-FR-28). The
    /// processing location must be absolute, as the Project folder is made in
    /// it; a relative one is refused here, where the user chose it, and
    /// nothing is stored.
    ///
    /// # Errors
    /// `InvalidInput` naming the processing location when it is relative, or
    /// for one that is not a path of this operating system; `InvalidField`
    /// naming `parent` when the guard refuses it ([`Library::check_project_parent`],
    /// PREP-FR-22); otherwise as
    /// `Catalog::set_project_view_settings`.
    pub async fn set_project_view_settings(
        &self,
        id: Uuid,
        expected: Revision,
        settings: &ProjectViewSettings,
    ) -> Result<ProjectDesired, LibraryError> {
        if let Some(parent) = &settings.parent {
            layout::require_absolute_processing_location(&parent.to_path_buf()?)?;
            self.check_project_parent(parent).await?;
        }
        self.catalog().set_project_view_settings(id, expected, settings).await
    }

    /// What placement reads about one session to add: its confirmed rig,
    /// the optics of the rig version it was captured with, and its framing.
    async fn session_to_place(&self, add: &SessionToAdd) -> Result<SessionToPlace, LibraryError> {
        let catalog = self.catalog();
        let admission = catalog.session_admission(add.session_id).await?;
        let version = catalog.session_rig_version(add.session_id).await?;
        let equipment = match admission.intake.rig_id {
            Some(rig_id) => Some(catalog.equipment(rig_id).await?),
            None => None,
        };
        let detail = catalog.session(add.session_id).await?;
        self.place_from(add, admission, version, equipment, &detail).await
    }

    /// [`Self::session_to_place`] from what it read, so Confirm and add can
    /// read the same on its transaction.
    async fn place_from(
        &self,
        add: &SessionToAdd,
        admission: SessionAdmission,
        version: Option<RigVersion>,
        equipment: Option<Equipment>,
        detail: &SessionDetail,
    ) -> Result<SessionToPlace, LibraryError> {
        let (Some(rig_id), Some(equipment)) = (admission.intake.rig_id, equipment) else {
            return Err(AdmissionRefusal {
                session_id: add.session_id,
                blockers: admission.blockers,
            }
            .into());
        };
        let version = version.map(|v| v.optics);
        let field = self.rig_field(version.as_ref(), &equipment).await?;
        let optics = version.unwrap_or(UNKNOWN_OPTICS);
        Ok(SessionToPlace {
            session_id: add.session_id,
            rig_id,
            rig_name: equipment.name,
            optics,
            field,
            framing: detail.summary.session.framing.as_ref().map(FramingEvidence::from),
            expected: add.expected,
            decision_revision: add.decision_revision,
            target_id: add.target_id,
        })
    }

    /// Confirm the rig `equipment_id` for sessions, then recompute each on
    /// that rig's field from scratch: its frames share a session only when
    /// every pair of them is certified (PRJ-FR-31). A rig whose field is
    /// unknown moves no frame.
    ///
    /// # Errors
    /// As `Catalog::confirm_equipment` and `Catalog::regroup_on_rig`.
    pub async fn confirm_equipment(
        &self,
        expected: &[ExpectedSession],
        equipment_id: Uuid,
    ) -> Result<Vec<Association>, LibraryError> {
        Ok(self.confirm_equipment_regrouped(expected, equipment_id).await?.0)
    }

    /// [`Self::confirm_equipment`], also naming the sessions that stand after
    /// the regroup: a session a regroup replaced is represented by its
    /// successors, any other by itself.
    ///
    /// # Errors
    /// As [`Self::confirm_equipment`].
    pub(crate) async fn confirm_equipment_regrouped(
        &self,
        expected: &[ExpectedSession],
        equipment_id: Uuid,
    ) -> Result<(Vec<Association>, Vec<Uuid>), LibraryError> {
        let catalog = self.catalog();
        let confirmed = catalog.confirm_equipment(expected, equipment_id).await?;
        let margins = self.framing_margins().await?;
        let equipment = catalog.equipment(equipment_id).await?;
        let mut standing = Vec::with_capacity(confirmed.len());
        for association in &confirmed {
            let session_id = association.session_id;
            let version = catalog.session_rig_version(session_id).await?.map(|v| v.optics);
            let lineage = match self.rig_field(version.as_ref(), &equipment).await? {
                Some(field) => {
                    catalog.regroup_on_rig(session_id, OnRig { margins: &margins, field }).await?
                }
                None => None,
            };
            match lineage {
                Some(lineage) => standing.extend(lineage.successors),
                None => standing.push(session_id),
            }
        }
        Ok((confirmed, standing))
    }

    /// Confirm `rig_id` for `session` on `tx` and regroup each confirmed
    /// session on that rig's field; the sessions that stand after.
    async fn confirm_rig_in(
        &self,
        tx: &mut SessionsTxn<'_>,
        margins: &FramingMargins,
        session: Session,
        rig_id: Uuid,
    ) -> Result<Vec<Uuid>, LibraryError> {
        let expected = ExpectedSession {
            session_id: session.id,
            grouping_revision: session.grouping_revision,
            decision_revision: session.decision_revision,
        };
        let confirmed = tx.confirm_equipment(&[expected], rig_id).await?;
        let equipment = tx.equipment(rig_id).await?;
        let mut standing = Vec::with_capacity(confirmed.len());
        for association in &confirmed {
            let stands = association.session_id;
            let version = tx.session_rig_version(stands).await?.map(|v| v.optics);
            let lineage = match self.rig_field(version.as_ref(), &equipment).await? {
                Some(field) => tx.regroup_on_rig(stands, OnRig { margins, field }).await?,
                None => None,
            };
            match lineage {
                Some(lineage) => standing.extend(lineage.successors),
                None => standing.push(stands),
            }
        }
        Ok(standing)
    }

    /// What placement reads about each of `adds`, read on `tx`.
    async fn places_in(
        &self,
        tx: &mut SessionsTxn<'_>,
        adds: &[SessionToAdd],
    ) -> Result<Vec<SessionToPlace>, LibraryError> {
        let mut places = Vec::with_capacity(adds.len());
        for add in adds {
            let admission = tx.session_admission(add.session_id).await?;
            let version = tx.session_rig_version(add.session_id).await?;
            let equipment = match admission.intake.rig_id {
                Some(rig_id) => Some(tx.equipment(rig_id).await?),
                None => None,
            };
            let detail = tx.session(add.session_id).await?;
            places.push(self.place_from(add, admission, version, equipment, &detail).await?);
        }
        Ok(places)
    }

    /// Confirm the suggested Target and rig of one confirmable session on
    /// `tx`; the sessions that stand after.
    async fn confirm_one_in(
        &self,
        tx: &mut SessionsTxn<'_>,
        margins: &FramingMargins,
        found: &ConfirmableCandidate,
    ) -> Result<Vec<Uuid>, LibraryError> {
        let session_id = found.session_id;
        if found.confirms_target {
            let session = tx.session(session_id).await?.summary.session;
            let expected = ExpectedSession {
                session_id: session.id,
                grouping_revision: session.grouping_revision,
                decision_revision: session.decision_revision,
            };
            tx.associate_target(&[expected], found.target_id).await?;
        }
        // Read again: confirming the Target moves the session's revisions.
        match found.rig_id {
            Some(rig_id) => {
                let session = tx.session(session_id).await?.summary.session;
                self.confirm_rig_in(tx, margins, session, rig_id).await
            }
            None => Ok(vec![session_id]),
        }
    }

    /// Confirm the suggested Target and rig of each of `sessions`, then add
    /// what stands Ready to Project `id` whole, as [`Self::add_project_sessions`]
    /// adds (F-26). Each session must be one the picker offers as confirmable
    /// now ([`Catalog::project_confirmable_sessions`]); a stale Project
    /// revision is refused before anything is written. Confirming a rig
    /// regroups the session on that rig's field (PRJ-FR-31), and a regrouped
    /// session needs its review and calibration again, so such a session is
    /// confirmed but left out, with its blockers named. All of it is one
    /// catalog transaction (lyuk2): if any step fails, nothing is confirmed,
    /// regrouped or added.
    ///
    /// # Errors
    /// `Conflict` for a stale Project revision; `InvalidInput` for a session
    /// that is not confirmable, or as [`Self::add_project_sessions`].
    // The transaction holds the writer until commit on purpose: that is the
    // single-transaction guarantee.
    #[allow(clippy::significant_drop_tightening)]
    pub async fn confirm_and_add_project_sessions(
        &self,
        id: Uuid,
        expected_revision: Revision,
        sessions: &[Uuid],
    ) -> Result<ConfirmAndAdded, LibraryError> {
        let mut tx = self.catalog().begin_sessions_txn().await?;
        let current = tx.project_desired(id).await?.revision;
        if current != expected_revision {
            return Err(LibraryError::Conflict { id, current, successors: Vec::new() });
        }
        let confirmable = tx.confirmable_sessions(id).await?;
        let margins = self.framing_margins().await?;
        let mut adds = Vec::new();
        let mut left_out = Vec::new();
        for session_id in sessions {
            let found = confirmable.iter().find(|c| c.session_id == *session_id).ok_or_else(|| {
                LibraryError::InvalidInput(format!(
                    "session {session_id} is not one step from the Project: its Target or suggested rig changed"
                ))
            })?;
            let standing = self.confirm_one_in(&mut tx, &margins, found).await?;
            for stands in standing {
                let admission = tx.session_admission(stands).await?;
                if admission.blockers.is_empty() {
                    adds.push(SessionToAdd {
                        session_id: stands,
                        expected: None,
                        decision_revision: admission.intake.decision_revision,
                        target_id: found.target_id,
                    });
                } else {
                    left_out.push(LeftOut { session_id: stands, blockers: admission.blockers });
                }
            }
        }
        let mut desired = tx.project_desired(id).await?;
        if !adds.is_empty() {
            let places = self.places_in(&mut tx, &adds).await?;
            let plan = self.plan_placement(&desired.groups, &places, None).await?;
            desired =
                tx.add_project_sessions(id, expected_revision, &plan.groups, &plan.adds).await?;
        }
        tx.commit().await?;
        Ok(ConfirmAndAdded {
            desired,
            added: adds.iter().map(|a| a.session_id).collect(),
            left_out,
        })
    }

    /// The field of view of a session's rig (PRJ-FR-31, PLAN-EQ-FR-05): with
    /// a rig version, its camera's sensor at the telescope's focal length
    /// times the reducer's factor; a rig without versions selects no
    /// reducer, so its equipment record's sensor at its focal length. `None`
    /// when any is unknown. Placement and the picker measure coverage on it.
    pub(crate) async fn rig_field(
        &self,
        version: Option<&OpticsSignature>,
        equipment: &Equipment,
    ) -> Result<Option<FieldOfView>, LibraryError> {
        let Some(optics) = version else {
            return Ok(crate::rig::field_of_view(equipment));
        };
        let catalog = self.catalog();
        let camera = match optics.camera_id {
            Some(id) => match catalog.camera(id).await {
                Ok(camera) => Some(camera),
                Err(LibraryError::NotFound(_)) => None,
                Err(error) => return Err(error),
            },
            None => None,
        };
        let reducer = match optics.reducer_id {
            Some(id) => catalog.reducers().await?.into_iter().find(|reducer| reducer.id == id),
            None => None,
        };
        Ok(rig_field_of_view(optics, camera.as_ref(), reducer.as_ref()))
    }

    /// The field of each confirmed rig with a known field, by the id of every
    /// asset of the session it is confirmed for, in every location (a
    /// regroup reaches the sessions of a capture key wherever they are):
    /// what intake groups those sessions on ([`crate::grouping::OnRigs`]).
    ///
    /// # Errors
    /// When the catalog cannot be read.
    pub(crate) async fn rig_fields(&self) -> Result<HashMap<Uuid, FieldOfView>, LibraryError> {
        const PAGE: u32 = 500;
        let catalog = self.catalog();
        let mut fields = HashMap::new();
        let mut equipment: HashMap<Uuid, Equipment> = HashMap::new();
        let mut offset = 0;
        loop {
            let query = SessionQuery { offset, limit: PAGE, ..SessionQuery::default() };
            let page = catalog.list_sessions(&query).await?;
            for summary in &page {
                let session = &summary.session;
                let Some(rig_id) = catalog.session_admission(session.id).await?.intake.rig_id
                else {
                    continue;
                };
                let rig = match equipment.entry(rig_id) {
                    Entry::Occupied(entry) => entry.into_mut(),
                    Entry::Vacant(entry) => entry.insert(catalog.equipment(rig_id).await?),
                };
                let version = catalog.session_rig_version(session.id).await?.map(|v| v.optics);
                if let Some(field) = self.rig_field(version.as_ref(), rig).await? {
                    fields.extend(session.asset_ids.iter().map(|&id| (id, field)));
                }
            }
            if page.len() < PAGE as usize {
                return Ok(fields);
            }
            offset += PAGE;
        }
    }

    /// The optics of the rig's latest version; unknown without one.
    async fn latest_optics(&self, rig_id: Uuid) -> Result<OpticsSignature, LibraryError> {
        let versions = self.catalog().rig_versions(rig_id).await?;
        Ok(versions
            .into_iter()
            .max_by_key(|version| version.valid_from)
            .map_or(UNKNOWN_OPTICS, |version| version.optics))
    }

    /// The first OBJECT a light of the group's sessions records: NINA names
    /// mosaic panels there.
    async fn capture_name(
        &self,
        desired: &ProjectDesired,
        group_id: Uuid,
    ) -> Result<Option<String>, LibraryError> {
        for member in desired.sessions.iter().filter(|member| member.group_id == group_id) {
            let detail = self.catalog().session(member.session_id).await?;
            if let Some(object) =
                detail.assets.iter().find_map(|asset| asset.effective.object.clone())
            {
                return Ok(Some(object));
            }
        }
        Ok(None)
    }

    #[allow(clippy::too_many_arguments)]
    async fn create_group(
        &self,
        desired: &ProjectDesired,
        expected: Revision,
        rig_id: Uuid,
        name: GroupName,
        optics: OpticsSignature,
        framing: Option<FramingEvidence>,
        sessions: &[Uuid],
    ) -> Result<ProjectDesired, LibraryError> {
        require_distinct_folders(desired.groups.iter().map(|group| &group.name).chain([&name]))?;
        let group = NewGroup {
            id: Uuid::new_v4(),
            rig_id,
            name,
            origin: GroupOrigin::User,
            optics,
            framing,
        };
        self.catalog().create_project_group(desired.project_id, expected, &group, sessions).await
    }
}

/// The group a held session sits in.
fn group_of(desired: &ProjectDesired, session: Uuid) -> Option<&ProjectGroup> {
    let member = desired.sessions.iter().find(|member| member.session_id == session)?;
    desired.groups.iter().find(|group| group.id == member.group_id)
}

/// Every group's folder stays distinct once `group_id` is named `name`.
fn require_renamed_folders(
    desired: &ProjectDesired,
    group_id: Uuid,
    name: &GroupName,
) -> Result<(), LibraryError> {
    require_distinct_folders(
        desired
            .groups
            .iter()
            .filter(|group| group.id != group_id)
            .map(|group| &group.name)
            .chain([name]),
    )
}

pub(crate) struct ProjectReferences {
    pub(crate) catalog: Arc<Catalog>,
}

impl AssetReferences for ProjectReferences {
    fn kind(&self) -> ReferenceKind {
        ReferenceKind::Project
    }

    fn references_to<'a>(&'a self, assets: &'a BTreeSet<Uuid>) -> ReferencesFuture<'a> {
        Box::pin(self.catalog.project_references(assets))
    }
}

/// Installed Views (spec 066) as a reference source for Retire location
/// review: a View's entries place the library copies the Project holds.
pub(crate) struct ViewReferences {
    pub(crate) catalog: Arc<Catalog>,
}

impl AssetReferences for ViewReferences {
    fn kind(&self) -> ReferenceKind {
        ReferenceKind::View
    }

    fn references_to<'a>(&'a self, assets: &'a BTreeSet<Uuid>) -> ReferencesFuture<'a> {
        Box::pin(self.catalog.view_references(assets))
    }
}

/// Adopted masters (spec 068) as a reference source for Retire location review:
/// an adopted master holds the library copies it was generated from.
pub(crate) struct CalibrationReferences {
    pub(crate) catalog: Arc<Catalog>,
}

impl AssetReferences for CalibrationReferences {
    fn kind(&self) -> ReferenceKind {
        ReferenceKind::Calibration
    }

    fn references_to<'a>(&'a self, assets: &'a BTreeSet<Uuid>) -> ReferencesFuture<'a> {
        Box::pin(self.catalog.calibration_references(assets))
    }
}

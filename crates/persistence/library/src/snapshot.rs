// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! One read transaction that several reads share. A view built from many
//! catalog reads (Home's calendar and Tonight, a Project's planning) opens a
//! [`ReadSnapshot`], copies out every row it needs and releases it before it
//! computes anything, so a write committed while it reads cannot pair one
//! commit's rows with another's.

use platevault_model::{
    EffectivePlanCriteria, Equipment, LibraryMoonSettings, LibraryPlanCriteria, MeasurementMethod,
    MyTargetMarks, ObservingSite, PlanCriteriaValues, Project, ProjectDesired, ProjectMoonSettings,
    ProjectPlanCriteria, ProjectQuery, ProjectSummary, Revision, RigFilters, TargetRecord,
    WorkflowSettings,
};
use sqlx::{Sqlite, Transaction};
use time::Date;
use uuid::Uuid;

use crate::moon_settings::{read_library_moon, read_project_moon};
use crate::plan_criteria::{effective_in, read_library, read_project, require_project};
use crate::planning::{
    calendar_inputs_in, load_default_site, load_planned_targets, load_site, CalendarInputs,
};
use crate::project_inputs::read_desired;
use crate::projects::{
    list_projects_in, load_project, open_project_summaries_in, progress_basis, project_ids_in,
    ProgressBasis,
};
use crate::rigs::load_rig_filters;
use crate::rigs::versions::{load_current_optics, CurrentOptics};
use crate::targets_list::my_target_marks_in;
use crate::workflow_settings::read_workflow_settings;
use crate::{load_equipment, load_target, Catalog, Result};

/// A read transaction on one reader connection. Every read sees the same
/// committed state. Release it with [`ReadSnapshot::release`] once the rows
/// are copied out; dropping it also ends the transaction.
pub struct ReadSnapshot {
    tx: Transaction<'static, Sqlite>,
}

impl Catalog {
    /// Open a [`ReadSnapshot`].
    ///
    /// # Errors
    /// `PersistenceFailure` when no reader connection can start a transaction.
    pub async fn read_snapshot(&self) -> Result<ReadSnapshot> {
        Ok(ReadSnapshot { tx: self.readers.begin().await? })
    }
}

impl ReadSnapshot {
    /// End the transaction. It wrote nothing, so this changes nothing.
    ///
    /// # Errors
    /// `PersistenceFailure` when the rollback fails.
    pub async fn release(self) -> Result<()> {
        self.tx.rollback().await?;
        Ok(())
    }

    /// As [`Catalog::calendar_inputs`].
    ///
    /// # Errors
    /// As [`Catalog::calendar_inputs`].
    pub async fn calendar_inputs(&mut self, first: Date, last: Date) -> Result<CalendarInputs> {
        calendar_inputs_in(&mut self.tx, first, last, || async {}).await
    }

    /// As [`Catalog::default_site`].
    ///
    /// # Errors
    /// As [`Catalog::default_site`].
    pub async fn default_site(&mut self) -> Result<Option<ObservingSite>> {
        load_default_site(&mut self.tx).await
    }

    /// As [`Catalog::site`].
    ///
    /// # Errors
    /// As [`Catalog::site`].
    pub async fn site(&mut self, id: Uuid) -> Result<ObservingSite> {
        load_site(&mut self.tx, id).await
    }

    /// Every open Project's id in name order, with `target_id` as a subject
    /// when given; unpaged, unlike [`Self::list_projects`].
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn open_project_ids(&mut self, target_id: Option<Uuid>) -> Result<Vec<Uuid>> {
        project_ids_in(&mut self.tx, target_id, false).await
    }

    /// Every open Project's summary, every page of [`Self::list_projects`]
    /// read in this one transaction.
    ///
    /// # Errors
    /// As [`Catalog::list_projects`].
    pub async fn open_project_summaries(&mut self) -> Result<Vec<ProjectSummary>> {
        open_project_summaries_in(&mut self.tx).await
    }

    /// As [`Catalog::list_projects`].
    ///
    /// # Errors
    /// As [`Catalog::list_projects`].
    pub async fn list_projects(&mut self, query: &ProjectQuery) -> Result<Vec<ProjectSummary>> {
        list_projects_in(&mut self.tx, query).await
    }

    /// As [`Catalog::project`].
    ///
    /// # Errors
    /// As [`Catalog::project`].
    pub async fn project(&mut self, id: Uuid) -> Result<Project> {
        load_project(&mut self.tx, id).await
    }

    /// As [`Catalog::project_progress_basis`].
    ///
    /// # Errors
    /// As [`Catalog::project_progress_basis`].
    pub async fn project_progress_basis(
        &mut self,
        id: Uuid,
        method: &MeasurementMethod,
    ) -> Result<ProgressBasis> {
        progress_basis(&mut self.tx, id, method).await
    }

    /// As [`Catalog::project_desired`].
    ///
    /// # Errors
    /// As [`Catalog::project_desired`].
    pub async fn project_desired(&mut self, id: Uuid) -> Result<ProjectDesired> {
        read_desired(&mut self.tx, id).await
    }

    /// A rig and its filter list, as [`Catalog::equipment`] and
    /// [`Catalog::rig_filters`] read them.
    ///
    /// # Errors
    /// `NotFound` for unknown equipment.
    pub async fn rig(&mut self, id: Uuid) -> Result<(Equipment, RigFilters)> {
        let equipment = load_equipment(&mut self.tx, id).await?;
        let filters = load_rig_filters(&mut self.tx, id).await?;
        Ok((equipment, filters))
    }

    /// As [`Catalog::current_rig_optics`], read in this snapshot.
    ///
    /// # Errors
    /// As [`Catalog::current_rig_optics`].
    pub async fn current_rig_optics(&mut self, id: Uuid) -> Result<Option<CurrentOptics>> {
        load_current_optics(&mut self.tx, id).await
    }

    /// As [`Catalog::target`].
    ///
    /// # Errors
    /// As [`Catalog::target`].
    pub async fn target(&mut self, id: Uuid) -> Result<TargetRecord> {
        load_target(&mut self.tx, id).await
    }

    /// As [`Catalog::planned_targets`].
    ///
    /// # Errors
    /// As [`Catalog::planned_targets`].
    pub async fn planned_targets(
        &mut self,
        first: Date,
        last: Date,
    ) -> Result<std::collections::BTreeMap<Date, Vec<Uuid>>> {
        load_planned_targets(&mut self.tx, first, last).await
    }

    /// As [`Catalog::my_target_marks`].
    ///
    /// # Errors
    /// As [`Catalog::my_target_marks`].
    pub async fn my_target_marks(&mut self) -> Result<MyTargetMarks> {
        my_target_marks_in(&mut self.tx).await
    }

    /// As [`Catalog::workflow_settings`].
    ///
    /// # Errors
    /// As [`Catalog::workflow_settings`].
    pub async fn workflow_settings(&mut self) -> Result<(WorkflowSettings, Revision)> {
        read_workflow_settings(&mut self.tx).await
    }

    /// As [`Catalog::effective_plan_criteria`].
    ///
    /// # Errors
    /// As [`Catalog::effective_plan_criteria`].
    pub async fn effective_plan_criteria(
        &mut self,
        project: Option<Uuid>,
        request: Option<&PlanCriteriaValues>,
    ) -> Result<EffectivePlanCriteria> {
        effective_in(&mut self.tx, project, request).await
    }

    /// As [`Catalog::library_plan_criteria`].
    ///
    /// # Errors
    /// As [`Catalog::library_plan_criteria`].
    pub async fn library_plan_criteria(&mut self) -> Result<LibraryPlanCriteria> {
        read_library(&mut self.tx).await
    }

    /// As [`Catalog::library_moon_settings`].
    ///
    /// # Errors
    /// As [`Catalog::library_moon_settings`].
    pub async fn library_moon_settings(&mut self) -> Result<LibraryMoonSettings> {
        read_library_moon(&mut self.tx).await
    }

    /// As [`Catalog::project_moon_settings`].
    ///
    /// # Errors
    /// As [`Catalog::project_moon_settings`].
    pub async fn project_moon_settings(&mut self, project: Uuid) -> Result<ProjectMoonSettings> {
        read_project_moon(&mut self.tx, project).await
    }

    /// As [`Catalog::library_plan_criteria_revision`].
    ///
    /// # Errors
    /// As [`Catalog::library_plan_criteria_revision`].
    pub async fn library_plan_criteria_revision(&mut self) -> Result<Revision> {
        crate::plan_criteria::library_revision(&mut self.tx).await
    }

    /// As [`Catalog::project_plan_criteria`].
    ///
    /// # Errors
    /// As [`Catalog::project_plan_criteria`].
    pub async fn project_plan_criteria(&mut self, project: Uuid) -> Result<ProjectPlanCriteria> {
        require_project(&mut self.tx, project).await?;
        read_project(&mut self.tx, project).await
    }
}

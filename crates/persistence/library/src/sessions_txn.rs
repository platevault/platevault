// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! One write transaction across Target and rig confirmation and the add to a
//! Project (astro_plan-lyuk2): what the Add sessions… dialog's Confirm and add
//! does. Every read here sees the transaction's own writes; nothing is visible
//! to other readers until [`SessionsTxn::commit`], and a transaction dropped
//! uncommitted rolls all of it back.

use platevault_model::{ActivityOperation, ProjectDesired, RigVersion, SessionAdmission};

use super::admission::read_admission;
use super::project_inputs::{
    add_members, begin_edit, confirmable_candidates, read_desired_for_display, ConfirmableCandidate,
};
use super::projects::commit_revision;
use super::rigs::versions::load_session_rig_version;
use super::targets_associations::{confirm_association_in, regroup_on_rig_in};
use super::{
    load_equipment, load_session_row, read_desired, read_session_detail, Association,
    AssociationKind, Catalog, Equipment, ExpectedSession, Grouping, NewGroup, Result, Revision,
    SessionAdd, SessionDetail, SessionLineage, SessionWrite, Uuid, WriteTxn,
};

impl Catalog {
    /// Open the transaction of [`SessionsTxn`], holding the writer until it
    /// commits or is dropped.
    ///
    /// # Errors
    /// `PersistenceFailure` when the writer cannot begin.
    pub async fn begin_sessions_txn(&self) -> Result<SessionsTxn<'_>> {
        Ok(SessionsTxn {
            catalog: self,
            txn: WriteTxn::begin(self.writer().await?).await?,
            rows: Vec::new(),
        })
    }
}

/// The reads and writes of Confirm and add on one transaction.
pub struct SessionsTxn<'a> {
    catalog: &'a Catalog,
    txn: WriteTxn<'a>,
    rows: Vec<ActivityOperation>,
}

impl SessionsTxn<'_> {
    /// As [`Catalog::project_confirmable_sessions`], in the transaction.
    ///
    /// # Errors
    /// As that method.
    pub async fn confirmable_sessions(&mut self, id: Uuid) -> Result<Vec<ConfirmableCandidate>> {
        confirmable_candidates(self.txn.conn(), id).await
    }

    /// As [`Catalog::project_desired`], in the transaction.
    ///
    /// # Errors
    /// As that method.
    pub async fn project_desired(&mut self, id: Uuid) -> Result<ProjectDesired> {
        read_desired(self.txn.conn(), id).await
    }

    /// As [`Catalog::session`], in the transaction.
    ///
    /// # Errors
    /// As that method.
    pub async fn session(&mut self, id: Uuid) -> Result<SessionDetail> {
        read_session_detail(self.txn.conn(), id, || async {}).await
    }

    /// As [`Catalog::session_admission`], in the transaction.
    ///
    /// # Errors
    /// As that method.
    pub async fn session_admission(&mut self, id: Uuid) -> Result<SessionAdmission> {
        read_admission(self.txn.conn(), id).await
    }

    /// As [`Catalog::session_rig_version`], in the transaction.
    ///
    /// # Errors
    /// As that method.
    pub async fn session_rig_version(&mut self, id: Uuid) -> Result<Option<RigVersion>> {
        let conn = self.txn.conn();
        load_session_row(conn, id).await?;
        load_session_rig_version(conn, id).await
    }

    /// As [`Catalog::equipment`], in the transaction.
    ///
    /// # Errors
    /// As that method.
    pub async fn equipment(&mut self, id: Uuid) -> Result<Equipment> {
        load_equipment(self.txn.conn(), id).await
    }

    /// As [`Catalog::associate_target`], in the transaction.
    ///
    /// # Errors
    /// As that method.
    pub async fn associate_target(
        &mut self,
        expected: &[ExpectedSession],
        target_id: Uuid,
    ) -> Result<Vec<Association>> {
        self.confirm(expected, AssociationKind::Target, target_id).await
    }

    /// As [`Catalog::confirm_equipment`], in the transaction.
    ///
    /// # Errors
    /// As that method.
    pub async fn confirm_equipment(
        &mut self,
        expected: &[ExpectedSession],
        equipment_id: Uuid,
    ) -> Result<Vec<Association>> {
        self.confirm(expected, AssociationKind::Equipment, equipment_id).await
    }

    async fn confirm(
        &mut self,
        expected: &[ExpectedSession],
        kind: AssociationKind,
        subject: Uuid,
    ) -> Result<Vec<Association>> {
        let (confirmed, row) =
            confirm_association_in(self.txn.conn(), expected, kind, subject, SessionWrite::User)
                .await?;
        self.rows.push(row);
        Ok(confirmed)
    }

    /// As [`Catalog::regroup_on_rig`], in the transaction.
    ///
    /// # Errors
    /// As that method.
    pub async fn regroup_on_rig<G: Grouping>(
        &mut self,
        session_id: Uuid,
        grouping: G,
    ) -> Result<Option<SessionLineage>> {
        regroup_on_rig_in(self.txn.conn(), session_id, grouping).await
    }

    /// As [`Catalog::add_project_sessions`], in the transaction.
    ///
    /// # Errors
    /// As that method.
    pub async fn add_project_sessions(
        &mut self,
        id: Uuid,
        expected: Revision,
        groups: &[NewGroup],
        adds: &[SessionAdd],
    ) -> Result<ProjectDesired> {
        let conn = self.txn.conn();
        let next = begin_edit(conn, id, expected).await?;
        add_members(conn, id, groups, adds).await?;
        commit_revision(conn, id, next).await?;
        read_desired_for_display(conn, id).await
    }

    /// Commit every write at once, then announce the Activity rows.
    ///
    /// # Errors
    /// `PersistenceFailure` when the commit fails; nothing is then written.
    pub async fn commit(self) -> Result<()> {
        let Self { catalog, txn, rows } = self;
        crate::import::disown_and_commit(txn, ()).await?;
        for row in &rows {
            catalog.announce_edit(Some(row));
        }
        Ok(())
    }
}

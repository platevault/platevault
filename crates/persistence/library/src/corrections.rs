// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Metadata corrections: preview, confirm and apply a correction plan with its regroup.

use std::collections::{BTreeMap, BTreeSet};

use platevault_model::{CorrectionInput, ExpectedAsset, LibraryError};
use sqlx::{Connection, SqliteConnection};
use uuid::Uuid;

use super::{
    changed_project, conflict, correct_in_txn, current_member_assets, import, lineage_successors,
    load_preview, load_session_row, now, project_revisions, same_expectations, to_json,
    validate_correction_request, Catalog, CorrectionOutcome, CorrectionPreview, Grouping,
    ProjectOutcome, Result,
};

impl Catalog {
    /// Validate and durably record a correction plan with its proposed regroup.
    ///
    /// The proposal is computed against current evidence in a rolled-back
    /// transaction; only the plan record is committed. Source files are untouched.
    ///
    /// # Errors
    /// `Conflict` for a stale expected revision/fingerprint; `InvalidInput` for an
    /// unknown field, wrong value type or an invalid grouping result.
    pub async fn preview_correction<G>(
        &self,
        expected: &[ExpectedAsset],
        corrections: &[CorrectionInput],
        grouping: G,
    ) -> Result<CorrectionPreview>
    where
        G: Grouping,
    {
        self.preview_correction_as(None, expected, corrections, grouping).await
    }

    /// [`Self::preview_correction`] in import `owner`'s worker transaction.
    ///
    /// # Errors
    /// As for [`Self::preview_correction`].
    pub async fn preview_correction_as<G>(
        &self,
        owner: Option<Uuid>,
        expected: &[ExpectedAsset],
        corrections: &[CorrectionInput],
        mut grouping: G,
    ) -> Result<CorrectionPreview>
    where
        G: Grouping,
    {
        validate_correction_request(expected, corrections)?;
        let proposal = {
            let mut writer = self.writer().await?;
            let mut txn = writer.begin_with("BEGIN IMMEDIATE").await?;
            if let Some(op) = owner {
                import::own(&mut txn, op).await?;
            }
            let proposal = correct_in_txn(
                &mut txn,
                expected,
                corrections,
                &BTreeMap::new(),
                &mut grouping,
                Uuid::new_v4(),
            )
            .await?;
            txn.rollback().await?;
            drop(writer);
            proposal
        };
        let preview = CorrectionPreview {
            id: Uuid::new_v4(),
            expected: expected.to_vec(),
            corrections: corrections.to_vec(),
            proposal,
            confirmed_correction: None,
            created_at: now()?,
        };
        write_txn!(self, |conn| {
            sqlx::query(
                "INSERT INTO correction_previews (id, expected, corrections, proposal, state, \
                 created_at) VALUES (?1, ?2, ?3, ?4, 'pending', ?5)",
            )
            .bind(preview.id.to_string())
            .bind(to_json(&preview.expected)?)
            .bind(to_json(&preview.corrections)?)
            .bind(to_json(&preview.proposal)?)
            .bind(&preview.created_at)
            .execute(&mut *conn)
            .await?;
        });
        Ok(preview)
    }

    /// # Errors
    /// `NotFound` for an unknown preview.
    pub async fn correction_preview(&self, id: Uuid) -> Result<CorrectionPreview> {
        let mut conn = self.reader().await?;
        load_preview(&mut conn, id).await
    }

    /// Confirm a pending preview: the supplied expectations must equal the reviewed
    /// ones, then corrections, regroup and lineage commit in one transaction.
    ///
    /// # Errors
    /// `Conflict` for stale assets; `InvalidInput` when the preview was already
    /// confirmed or the expectations differ from the reviewed plan.
    pub async fn confirm_correction<G>(
        &self,
        preview_id: Uuid,
        expected: &[ExpectedAsset],
        grouping: G,
    ) -> Result<CorrectionOutcome>
    where
        G: Grouping,
    {
        self.confirm_correction_as(None, preview_id, expected, grouping).await
    }

    /// [`Self::confirm_correction`] in import `owner`'s worker transaction
    /// ([`import::own`]): the review's own frame types reach the sessions
    /// that import holds.
    ///
    /// # Errors
    /// As for [`Self::confirm_correction`].
    pub async fn confirm_correction_as<G>(
        &self,
        owner: Option<Uuid>,
        preview_id: Uuid,
        expected: &[ExpectedAsset],
        mut grouping: G,
    ) -> Result<CorrectionOutcome>
    where
        G: Grouping,
    {
        let correction_id = Uuid::new_v4();
        let outcome = write_txn!(self, |conn| {
            if let Some(op) = owner {
                import::own(conn, op).await?;
            }
            let preview = load_preview(conn, preview_id).await?;
            if preview.confirmed_correction.is_some() {
                return Err(LibraryError::InvalidInput(
                    "correction preview already confirmed".into(),
                ));
            }
            if !same_expectations(&preview.expected, expected) {
                return Err(LibraryError::InvalidInput(
                    "confirmation expectations differ from the reviewed preview".into(),
                ));
            }
            let revisions = project_revisions(conn).await?;
            let outcome = correct_in_txn(
                conn,
                expected,
                &preview.corrections,
                &BTreeMap::new(),
                &mut grouping,
                correction_id,
            )
            .await?;
            if let Some(project) = changed_project(
                &preview.proposal.project_consequences,
                &outcome.project_consequences,
            ) {
                // The revision before the refused carry, not the one it bumped.
                let current = revisions.get(&project).copied().unwrap_or_default();
                return Err(LibraryError::Conflict {
                    id: project,
                    current,
                    successors: Vec::new(),
                });
            }
            sqlx::query(
                "UPDATE correction_previews SET state = 'confirmed', correction_id = ?1, \
                 confirmed_at = ?2 WHERE id = ?3 AND state = 'pending'",
            )
            .bind(correction_id.to_string())
            .bind(now()?)
            .bind(preview_id.to_string())
            .execute(&mut *conn)
            .await?;
            outcome
        });
        Ok(outcome)
    }

    /// Apply catalog corrections and the supplied pure grouping in one transaction.
    ///
    /// Every expected asset is compared with its current decision revision and
    /// observation fingerprint; any mismatch refuses the whole batch. Original
    /// observed evidence and fixed asset ids are preserved; regroup lineage is stored.
    ///
    /// # Errors
    /// `Conflict` for stale input; `InvalidInput` for an invalid correction or grouping.
    pub async fn apply_correction_and_regroup<G>(
        &self,
        expected: &[ExpectedAsset],
        corrections: &[CorrectionInput],
        mut grouping: G,
    ) -> Result<CorrectionOutcome>
    where
        G: Grouping,
    {
        validate_correction_request(expected, corrections)?;
        let correction_id = Uuid::new_v4();
        let outcome = write_txn!(self, |conn| {
            correct_in_txn(
                conn,
                expected,
                corrections,
                &BTreeMap::new(),
                &mut grouping,
                correction_id,
            )
            .await?
        });
        Ok(outcome)
    }

    /// Record the user's explicit accept of measured frame types (spec 053
    /// FR-007, FR-010): `corrections` are applied and regrouped in one
    /// transaction like [`Self::apply_correction_and_regroup`], each recorded
    /// with source `heuristic_suggestion` and the confidence `confidence` holds
    /// for its frame.
    ///
    /// A regroup that would replace a session an open Project holds is refused
    /// with `InvalidInput` and nothing changes: that consequence is reviewed in
    /// the correction preview, not accepted in passing. A closing, closed or
    /// archived Project keeps its session and does not block.
    ///
    /// `session_id` is the session the user reviewed: it must still be current
    /// and still hold every corrected frame when the write runs.
    ///
    /// # Errors
    /// `Conflict` for stale input, a superseded `session_id` (with its
    /// successors) or a frame no longer in it; `InvalidInput` for an invalid
    /// correction, a frame without a confidence, or the Project consequence
    /// above.
    pub async fn apply_suggested_corrections<G>(
        &self,
        session_id: Uuid,
        expected: &[ExpectedAsset],
        corrections: &[CorrectionInput],
        confidence: &BTreeMap<Uuid, f64>,
        mut grouping: G,
    ) -> Result<CorrectionOutcome>
    where
        G: Grouping,
    {
        validate_correction_request(expected, corrections)?;
        if let Some(missing) =
            corrections.iter().find(|item| !confidence.contains_key(&item.asset_id))
        {
            return Err(LibraryError::invalid_field(
                "confidence",
                format!("no confidence for asset {}", missing.asset_id),
            ));
        }
        let correction_id = Uuid::new_v4();
        let outcome = write_txn!(self, |conn| {
            let row = load_session_row(conn, session_id).await?;
            if let Some(lineage) = row.superseded_by {
                return Err(LibraryError::Conflict {
                    id: session_id,
                    current: row.session.grouping_revision,
                    successors: lineage_successors(conn, lineage).await?,
                });
            }
            let members: BTreeSet<Uuid> = current_member_assets(conn, session_id)
                .await?
                .into_iter()
                .map(|asset| asset.id)
                .collect();
            if corrections.iter().any(|item| !members.contains(&item.asset_id)) {
                return Err(conflict(session_id, row.session.decision_revision));
            }
            let outcome = correct_in_txn(
                conn,
                expected,
                corrections,
                confidence,
                &mut grouping,
                correction_id,
            )
            .await?;
            if outcome
                .project_consequences
                .iter()
                .any(|consequence| consequence.outcome != ProjectOutcome::Kept)
            {
                return Err(LibraryError::InvalidInput(
                    "accepting these frame types would replace a session an open Project holds; \
                     review it with Correct metadata"
                        .into(),
                ));
            }
            outcome
        });
        Ok(outcome)
    }
}

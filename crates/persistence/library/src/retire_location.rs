// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Retire location: the durable review and the confirmed retirement.

use std::collections::BTreeSet;

use platevault_model::{LibraryError, Location, RetireBlock, RetireReview, Revision};
use sqlx::SqliteConnection;
use uuid::Uuid;

use super::{
    canonical_references, conflict, insert_retire_review, load_location, load_operation_row,
    load_retire_review, location_assets, now, pinned_calibration_kinds, require_active,
    require_revision, retire_assets, retire_block_message, retire_blocks, retire_projects,
    retire_sessions, retire_statement, running_operation, settings_audit, workflow_settings,
    Catalog, LocationReferences, Result,
};

impl Catalog {
    /// Durably review Retire location: the location, its root and availability,
    /// its recorded copies, the current sessions holding them and the Projects
    /// and calibration records `references` read for them. Only the review is
    /// written.
    ///
    /// # Errors
    /// `InvalidInput` for a retired location; `Conflict` with the location's current
    /// revision when its copies changed after `references` were read.
    pub async fn review_retire_location(
        &self,
        location_id: Uuid,
        references: &LocationReferences,
    ) -> Result<RetireReview> {
        let read = canonical_references(references);
        let review = write_txn!(self, |conn| {
            let location = load_location(conn, location_id).await?;
            require_active(&location, "retired again")?;
            let assets = location_assets(conn, location_id).await?;
            if assets.iter().map(|asset| asset.id).collect::<BTreeSet<_>>() != read.assets {
                return Err(conflict(location.id, location.decision_revision));
            }
            let pin_kinds = pinned_calibration_kinds(conn, &read.assets).await?;
            let blocked = retire_blocks(conn, pin_kinds).await?;
            let mut projects = retire_projects(conn, &read.references).await?;
            projects.extend(blocked.iter().flat_map(|block| match block {
                RetireBlock::PinnedCalibration { projects, .. } => projects.clone(),
            }));
            projects.sort_by_key(|project| project.project_id);
            projects.dedup_by_key(|project| project.project_id);
            let project_count = projects.len();
            let review = RetireReview {
                id: Uuid::new_v4(),
                location_id,
                location_name: location.name.clone(),
                root: location.path.clone(),
                availability: location.availability,
                expected_revision: location.decision_revision,
                assets: retire_assets(&assets),
                sessions: retire_sessions(conn, location_id).await?,
                references: read.references.clone(),
                projects: projects.clone(),
                blocked,
                consulted: read.consulted,
                statement: retire_statement(&location, assets.len(), project_count),
            };
            insert_retire_review(conn, &review).await?;
            review
        });
        Ok(review)
    }

    /// # Errors
    /// `NotFound` for an unknown review.
    pub async fn retire_review(&self, id: Uuid) -> Result<RetireReview> {
        let mut conn = self.reader().await?;
        Ok(load_retire_review(&mut conn, id).await?.0)
    }

    /// Confirm a reviewed Retire location. The location becomes Retired with its
    /// last-observed state; its copies read Retired, stay as history and leave every
    /// total; its root stops counting as an overlap. Retirement is catalog-only: it
    /// reads and changes no file bytes, so no rehash applies (D19).
    ///
    /// The location is re-read in the transaction. The copies, the sessions holding
    /// them, the location's availability and `references`, read again by the
    /// caller, must still be exactly what the review named.
    ///
    /// # Errors
    /// `Conflict` naming the location for a stale revision or review or for
    /// availability that differs from the review, or naming the operation while a
    /// scan of the location is Running; `InvalidInput` for a review of another
    /// location, an applied review or a retired location.
    pub async fn retire_location(
        &self,
        review_id: Uuid,
        location_id: Uuid,
        expected_revision: Revision,
        references: &LocationReferences,
    ) -> Result<Location> {
        let read = canonical_references(references);
        let location = audited_write!(
            self,
            &settings_audit::LOCATIONS,
            settings_audit::locations_snapshot,
            |conn| {
                let (review, state) = load_retire_review(conn, review_id).await?;
                if review.location_id != location_id {
                    return Err(LibraryError::InvalidInput(format!(
                        "retire review {review_id} is for location {}",
                        review.location_id
                    )));
                }
                if state != "reviewed" {
                    return Err(LibraryError::InvalidInput(format!(
                        "retire review {review_id} was already confirmed"
                    )));
                }
                let location = load_location(conn, location_id).await?;
                require_active(&location, "retired again")?;
                require_revision(location_id, review.expected_revision, expected_revision)?;
                require_revision(location_id, location.decision_revision, expected_revision)?;
                if let Some(operation) = running_operation(conn, location_id).await? {
                    let op = load_operation_row(conn, operation).await?;
                    return Err(conflict(op.id, op.revision));
                }
                let assets = location_assets(conn, location_id).await?;
                let current_pin_kinds = pinned_calibration_kinds(conn, &read.assets).await?;
                let current_blocked = retire_blocks(conn, current_pin_kinds).await?;
                let mut current_projects = retire_projects(conn, &read.references).await?;
                current_projects.extend(current_blocked.iter().flat_map(|block| match block {
                    RetireBlock::PinnedCalibration { projects, .. } => projects.clone(),
                }));
                current_projects.sort_by_key(|project| project.project_id);
                current_projects.dedup_by_key(|project| project.project_id);
                let unchanged = retire_assets(&assets) == review.assets
                    && assets.iter().map(|asset| asset.id).collect::<BTreeSet<_>>() == read.assets
                    && retire_sessions(conn, location_id).await? == review.sessions
                    && current_blocked == review.blocked
                    && current_projects == review.projects
                    && read.references == review.references
                    && read.consulted == review.consulted
                    && location.availability == review.availability;
                if !unchanged {
                    return Err(conflict(location_id, location.decision_revision));
                }
                if !current_blocked.is_empty() {
                    return Err(LibraryError::InvalidInput(retire_block_message(&current_blocked)));
                }
                sqlx::query(
                    "UPDATE locations SET lifecycle = 'retired', \
                 decision_revision = decision_revision + 1 WHERE id = ?1",
                )
                .bind(location_id.to_string())
                .execute(&mut *conn)
                .await?;
                workflow_settings::clear_default_archive(conn, location_id).await?;
                sqlx::query(
                    "UPDATE retire_reviews SET state = 'applied', applied_at = ?1 WHERE id = ?2",
                )
                .bind(now()?)
                .bind(review_id.to_string())
                .execute(&mut *conn)
                .await?;
                load_location(conn, location_id).await?
            }
        );
        Ok(location)
    }
}

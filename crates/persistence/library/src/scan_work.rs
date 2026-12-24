// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Scan duplicate-verification work and operation progress.

#[allow(clippy::wildcard_imports)]
use super::*;

impl Catalog {
    /// Record the scan's duplicate-candidate verification work: the unhashed
    /// cross-location duplicate candidates involving the operation's location that
    /// are readable now. Their count goes into the scan's progress. Each
    /// unambiguous candidate pair (exactly one partner per other location on both
    /// sides) is recorded as one logical capture, so differing digests make it a
    /// pair of conflicting copies rather than two captures (D16).
    ///
    /// # Errors
    /// `InvalidInput` when the scan is not running; `PersistenceFailure` otherwise.
    pub async fn duplicate_verification_work(&self, operation_id: Uuid) -> Result<Vec<Uuid>> {
        let work = write_txn!(self, |conn| {
            let op = load_operation_row(conn, operation_id).await?;
            require_running(&op)?;
            let matches = matches_of_location(conn, op.location_id).await?;
            let mut ids = BTreeSet::new();
            for found in matches.iter().filter(|found| found.candidate) {
                ids.extend([found.id, found.partner]);
            }
            for (left, right) in unambiguous_candidates(&matches, op.location_id) {
                record_copy_link(conn, left, right, "candidate").await?;
            }
            let mut work = Vec::new();
            for id in ids {
                let asset = load_asset(conn, id).await?;
                if asset.fingerprint.content_sha256.is_none()
                    && asset.availability == Availability::Available
                {
                    work.push(id);
                }
            }
            let mut progress = op.progress.clone();
            progress.duplicate_candidates = u64::try_from(work.len()).unwrap_or(u64::MAX);
            progress.duplicates_verified = 0;
            record_progress(conn, op.id, &progress).await?;
            work
        });
        Ok(work)
    }
}

pub async fn record_progress(
    conn: &mut SqliteConnection,
    operation_id: Uuid,
    progress: &ScanProgress,
) -> Result<()> {
    sqlx::query("UPDATE scan_operations SET progress = ?1, revision = revision + 1 WHERE id = ?2")
        .bind(to_json(progress)?)
        .bind(operation_id.to_string())
        .execute(&mut *conn)
        .await?;
    Ok(())
}

// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

// ── Moving a frame's record ──────────────────────────────────────────────────

/// Where a frame's catalog record moves: from the observation a transfer
/// reviewed to its verified destination copy.
pub struct RecordMove<'a> {
    pub asset_id: Uuid,
    pub from_location_id: Uuid,
    pub from_path: &'a NativePath,
    pub from_fingerprint: &'a ObservationFingerprint,
    pub to_location_id: Uuid,
    pub to_path: &'a NativePath,
    /// The destination's observation, with the verified digest.
    pub to_fingerprint: &'a ObservationFingerprint,
}

/// Move one frame's record to its verified copy in the caller's
/// transaction: it keeps its id, decisions, memberships and sessions, and
/// every basis bound to the observation it left is rebound to the
/// byte-identical copy, as a verified remap does. Returns the time it moved.
///
/// # Errors
/// `IdentityConflict` when the record is no longer what was reviewed, or
/// the catalog records another frame at the destination.
pub async fn move_asset_record(
    conn: &mut SqliteConnection,
    record: &RecordMove<'_>,
) -> Result<String> {
    let asset = load_asset(conn, record.asset_id).await?;
    if asset.location_id != record.from_location_id
        || asset.relative_path != *record.from_path
        || !fingerprint_matches(&asset.fingerprint, record.from_fingerprint)
    {
        return Err(LibraryError::IdentityConflict(format!(
            "the catalog record of {} changed since the transfer reviewed it",
            asset.relative_path.display()
        )));
    }
    let occupant: Option<String> =
        sqlx::query_scalar("SELECT id FROM assets WHERE location_id = ?1 AND path_key = ?2")
            .bind(record.to_location_id.to_string())
            .bind(path_key(record.to_path))
            .fetch_optional(&mut *conn)
            .await?;
    if occupant.is_some() {
        return Err(LibraryError::IdentityConflict(format!(
            "the catalog records another frame at {}",
            record.to_path.display()
        )));
    }
    let fingerprint = record.to_fingerprint;
    let basis = asset.quality_basis.as_ref().map(|basis| {
        if fingerprint_matches(&asset.fingerprint, basis) {
            fingerprint.clone()
        } else {
            basis.clone()
        }
    });
    let at = now()?;
    sqlx::query(
        "UPDATE assets SET location_id = ?1, path_key = ?2, fingerprint = ?3, \
         size_bytes = ?4, modified_ns = ?5, availability = 'available', \
         verification_pending = 0, quality_basis = ?6, last_verified_at = ?7 \
         WHERE id = ?8",
    )
    .bind(record.to_location_id.to_string())
    .bind(path_key(record.to_path))
    .bind(to_json(fingerprint)?)
    .bind(db_size(fingerprint.size_bytes)?)
    .bind(fingerprint.modified_ns.to_string())
    .bind(basis.as_ref().map(to_json).transpose()?)
    .bind(&at)
    .bind(asset.id.to_string())
    .execute(&mut *conn)
    .await?;
    let rebound = HashMap::from([(asset.id, (asset.fingerprint.clone(), fingerprint.clone()))]);
    rebind_association_bases(conn, &rebound).await?;
    Ok(at)
}

/// Record archive move `seq`'s outcome, when it settled and what refused it.
pub(super) async fn settle_move(
    conn: &mut SqliteConnection,
    storage_operation_id: Uuid,
    seq: u32,
    outcome: ArchiveMoveOutcome,
    reason: Option<&ItemReason>,
    refused: Option<ArchiveRefused>,
    link: Option<&KeptViewLink>,
) -> Result<()> {
    // A final link check that refused the file recorded its link before the
    // journal settled the item, so a restart between the two writes still
    // finds it: the move is refused at that link.
    let recorded: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM archive_move_refused_links \
         WHERE storage_operation_id = ?1 AND seq = ?2",
    )
    .bind(storage_operation_id.to_string())
    .bind(i64::from(seq))
    .fetch_one(&mut *conn)
    .await?;
    let refused = match outcome {
        ArchiveMoveOutcome::Archived => None,
        _ if recorded > 0 || link.is_some() => Some(ArchiveRefused::ViewLink),
        _ => refused,
    };
    if outcome == ArchiveMoveOutcome::Archived && recorded > 0 {
        sqlx::query(
            "DELETE FROM archive_move_refused_links \
             WHERE storage_operation_id = ?1 AND seq = ?2",
        )
        .bind(storage_operation_id.to_string())
        .bind(i64::from(seq))
        .execute(&mut *conn)
        .await?;
    }
    sqlx::query(
        "UPDATE archive_moves SET outcome = ?3, reason = ?4 \
         WHERE storage_operation_id = ?1 AND seq = ?2",
    )
    .bind(storage_operation_id.to_string())
    .bind(i64::from(seq))
    .bind(to_text(&outcome)?)
    .bind(reason.map(to_json).transpose()?)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "INSERT INTO archive_move_settlements (storage_operation_id, seq, refused, settled_at) \
         VALUES (?1, ?2, ?3, ?4)",
    )
    .bind(storage_operation_id.to_string())
    .bind(i64::from(seq))
    .bind(refused.map(|refused| to_text(&refused)).transpose()?)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    if let Some(link) = link {
        sqlx::query(
            "INSERT OR IGNORE INTO archive_move_refused_links \
             (storage_operation_id, seq, project_id, generation, entry_seq) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
        )
        .bind(storage_operation_id.to_string())
        .bind(i64::from(seq))
        .bind(link.project_id.to_string())
        .bind(super::super::db_revision(link.generation)?)
        .bind(i64::from(link.seq))
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

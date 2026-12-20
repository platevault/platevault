// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The rehash run of a location (D19, LIB-FR-19): arming a scan's frames,
//! ending the run, and the restore predicate that decides which frames a run
//! may keep.

use sqlx::{Row, SqliteConnection};
use uuid::Uuid;

use super::{
    components, fingerprint_matches, from_text, instant, parse_uuid, path_from_key, path_key,
    record_progress, within, Asset, Availability, LibraryError, OperationRow, Result, RunCounts,
    ScanFile, ScanProgress, PENDING_IN_LOCATION,
};

/// The first readable pass of an operation (its first verified batch, or its
/// terminal pass) begins or resumes the location's rehash run (D19) over every
/// decided live asset in its scope, and every live copy whose recorded digest
/// carries a live decided copy's decision in another location.
///
/// With no unfinished run (`unfinished_rehash`), a new run begins at the
/// operation's start and marks each of them pending. Otherwise an interruption
/// or unmount left the run unfinished and this operation resumes it
/// (LIB-FR-19): an asset the run already rehashed is kept, and only the
/// remaining ones are pending, so their count is what this scan sets out to
/// hash. A resume with no remaining file reads nothing: trashing the last one
/// does not finish the run, only a scan that reaches its end does. Each
/// successful rehash clears the mark; a canceled scan or a failed
/// rehash leaves it. Offline scans never get here, so offline inputs keep their
/// last-observed quality. A Trashed frame is in the OS Trash, so it awaits no
/// rehash (LIB-FR-18).
///
/// A content-verify scan (`verify_content`) also counts and marks every unreviewed
/// frame with a bound digest, so its progress and an interrupted run's resume
/// cover the reads it makes. A frame still marked pending from an interrupted
/// verification is part of any later scan's run, ordinary or not.
pub async fn arm_verification(
    conn: &mut SqliteConnection,
    op: &OperationRow,
    verify_content: bool,
) -> Result<Option<RunCounts>> {
    let armed = sqlx::query(
        "UPDATE scan_operations SET verification_armed = 1 WHERE id = ?1 AND verification_armed = 0",
    )
    .bind(op.id.to_string())
    .execute(&mut *conn)
    .await?
    .rows_affected();
    if armed == 0 {
        return Ok(None);
    }
    let run = unfinished_rehash(conn, op.location_id).await?;
    if run.is_none() {
        sqlx::query("UPDATE locations SET rehash_started_at = ?1 WHERE id = ?2")
            .bind(&op.started_at)
            .bind(op.location_id.to_string())
            .execute(&mut *conn)
            .await?;
    }
    let key = path_key(&op.scope);
    let rows = sqlx::query(
        "SELECT a.id, a.path_key, a.content_sha256, a.verification_pending, a.last_verified_at, \
         a.availability \
         FROM live_assets a WHERE a.location_id = ?1 \
         AND a.availability <> 'missing' AND substr(a.path_key, 1, ?2) = ?3 \
         AND (a.quality <> 'unreviewed' OR a.verification_pending = 1 OR (a.content_sha256 IS NOT NULL AND (?4 = 1 OR EXISTS ( \
             SELECT 1 FROM live_assets d WHERE d.content_sha256 = a.content_sha256 \
             AND d.location_id <> a.location_id) \
             OR EXISTS (SELECT 1 FROM copy_links k JOIN live_assets r ON r.id = k.right_id \
                 WHERE k.left_id = a.id) \
             OR EXISTS (SELECT 1 FROM copy_links k JOIN live_assets r ON r.id = k.left_id \
                 WHERE k.right_id = a.id))))",
    )
    .bind(op.location_id.to_string())
    .bind(i64::try_from(key.len()).map_err(|_| LibraryError::InvalidInput("path too long".into()))?)
    .bind(key)
    .bind(i64::from(verify_content))
    .fetch_all(&mut *conn)
    .await?;
    let mut progress =
        ScanProgress { rehash_total: 0, rehashed: 0, rehash_kept: 0, ..op.progress.clone() };
    let mut counts = RunCounts::default();
    for row in &rows {
        if !within(&path_from_key(&row.try_get::<Vec<u8>, _>("path_key")?)?, &op.scope) {
            continue;
        }
        let pending = row.try_get::<i64, _>("verification_pending")? == 1;
        let digest: Option<String> = row.try_get("content_sha256")?;
        let verified_at: Option<String> = row.try_get("last_verified_at")?;
        let stored: Availability = from_text(&row.try_get::<String, _>("availability")?)?;
        let verified = verified_since(verified_at.as_deref(), run);
        let id = parse_uuid(&row.try_get::<String, _>("id")?)?;
        // Provisional: a read of this scan revokes it (`revoke_keep`).
        if rehash_arm(pending, digest.is_some(), stored, verified) == RehashArm::Kept {
            progress.rehash_kept += 1;
            counts.kept.insert(id);
            continue;
        }
        progress.rehash_total += 1;
        counts.owed.insert(id);
        if !pending {
            sqlx::query("UPDATE assets SET verification_pending = 1 WHERE id = ?1")
                .bind(id.to_string())
                .execute(&mut *conn)
                .await?;
        }
    }
    record_progress(conn, op.id, &progress).await?;
    Ok(Some(counts))
}

/// When the location's unfinished rehash run began: a scan began or resumed it
/// and no scan has finished it since (`end_rehash_run`). Whether any asset is
/// still pending does not decide it: a remaining file trashed or read before a
/// cancel leaves the run unfinished, so its completed hashes stay kept
/// (LIB-FR-19, LIB-AC-20).
pub async fn unfinished_rehash(
    conn: &mut SqliteConnection,
    location_id: Uuid,
) -> Result<Option<time::OffsetDateTime>> {
    rehash_started_at(conn, location_id).await
}

/// When the location's latest rehash run began.
pub async fn rehash_started_at(
    conn: &mut SqliteConnection,
    location_id: Uuid,
) -> Result<Option<time::OffsetDateTime>> {
    let started: Option<String> =
        sqlx::query_scalar("SELECT rehash_started_at FROM locations WHERE id = ?1")
            .bind(location_id.to_string())
            .fetch_one(&mut *conn)
            .await?;
    Ok(started.as_deref().and_then(instant))
}

/// End the location's rehash run once a scan reached its end (Completed or
/// Partial) over the whole location, or over a subtree with none of the
/// location's assets left pending. A decided frame it could not hash stays
/// pending, but the next scan begins a new run that rechecks every decided frame
/// instead of keeping this run's rehashes (D19). A canceled, failed or root-lost
/// scan, or a subtree scan that leaves files pending elsewhere, leaves the run
/// for the next scan to resume (LIB-FR-19).
pub async fn end_rehash_run(
    conn: &mut SqliteConnection,
    op: &OperationRow,
    terminal: bool,
) -> Result<()> {
    if !terminal {
        return Ok(());
    }
    if !components(&op.scope).is_empty() {
        let pending: bool = sqlx::query_scalar(PENDING_IN_LOCATION)
            .bind(op.location_id.to_string())
            .fetch_one(&mut *conn)
            .await?;
        if pending {
            return Ok(());
        }
    }
    sqlx::query("UPDATE locations SET rehash_started_at = NULL WHERE id = ?1")
        .bind(op.location_id.to_string())
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// The rehash run an operation takes part in: the one it began or resumed once
/// armed, and before that the unfinished run it is going to resume, if any.
pub async fn rehash_run(
    conn: &mut SqliteConnection,
    op: &OperationRow,
) -> Result<Option<time::OffsetDateTime>> {
    if op.verification_armed {
        rehash_started_at(conn, op.location_id).await
    } else {
        unfinished_rehash(conn, op.location_id).await
    }
}

/// A rehash the current run already completed (LIB-FR-19): the asset is no longer
/// pending and its digest was verified since the run began, so its bytes are not
/// hashed again while its observation is unchanged. A frame `restore_needs_read`
/// holds never keeps it: its return is a read.
pub fn rehash_kept(asset: &Asset, run: Option<time::OffsetDateTime>) -> bool {
    !restore_needs_read(asset)
        && !asset.verification_pending
        && asset.fingerprint.content_sha256.is_some()
        && verified_since(asset.last_verified_at.as_deref(), run)
}

/// INVARIANT (restore): a frame that holds a bound digest and whose stored item
/// state is Missing, Unreadable or in an identity conflict becomes Available only with a
/// digest a scan read from its current bytes after that finding. Without that
/// read it keeps its state, and the scan records an issue on its path and leaves
/// that scope incomplete. Matching stats and a verification made before the
/// finding never stand in for the read, whatever the scan's kind (ordinary,
/// content-verify, retry), how an earlier one ended (canceled, resumed) or
/// whether the location was Offline in between.
///
/// This is the one predicate: `decided_digests` reads every frame it holds,
/// `rehash_kept` never keeps one, `rehash_arm` never counts one kept, and
/// `refresh_asset`, the only scan write of `availability = 'available'`, refuses
/// one without a digest. It reads the item's stored state (`scan_asset_from_row`),
/// never the state reads report: until a batch marks a remounted location
/// observed it still reads Offline, which would mask the finding.
///
/// Offline is the location's absence, not evidence about an item: it neither
/// sets nor clears the hold. A frame the location took Offline as Available
/// keeps its identity and a rehash the run completed across the remount
/// (LIB-FR-19), on the same stats any ordinary scan trusts; only a read proves
/// its bytes. A Trashed frame has the stricter rule of `observe_trashed`: any
/// return needs a read. A frame with no bound digest claims nothing about its
/// bytes and returns on its stats.
pub fn restore_needs_read(asset: &Asset) -> bool {
    held_for_read(asset.availability, asset.fingerprint.content_sha256.is_some())
}

/// The restore predicate over a stored item state and whether a digest is bound.
pub fn held_for_read(stored: Availability, digest_bound: bool) -> bool {
    digest_bound
        && matches!(
            stored,
            Availability::Missing | Availability::Unreadable | Availability::IdentityConflict
        )
}

/// How a rehash run's arm counts one frame it covers (`RunCounts`). A frame is
/// never both kept and read.
///
/// A scan arms its frames before the walk observes them, so the arm's `Kept` is
/// provisional: it stands for the bytes the run hashed. When the walk reads the
/// frame anyway (its stats moved while the location was Offline or not, or it
/// was put back from the Trash), the frame is a remaining file of the run, not a
/// completed hash (LIB-FR-19, LIB-AC-20): `revoke_keep` makes it `Owed`, and its
/// read counts once, as the rehash it settles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RehashArm {
    /// Verified since the run began and not held by the restore predicate.
    Kept,
    /// Owed a read in this scan.
    Owed,
}

pub fn rehash_arm(
    pending: bool,
    digest_bound: bool,
    stored: Availability,
    verified_since_run: bool,
) -> RehashArm {
    if !pending && digest_bound && verified_since_run && !held_for_read(stored, digest_bound) {
        RehashArm::Kept
    } else {
        RehashArm::Owed
    }
}

pub fn verified_since(verified_at: Option<&str>, run: Option<time::OffsetDateTime>) -> bool {
    run.zip(verified_at.and_then(instant)).is_some_and(|(started, verified)| verified >= started)
}

/// The walk observed exactly the recorded evidence: format, metadata and a
/// fingerprint whose recorded digest stands for otherwise identical stats.
pub fn unchanged_observation(stored: &Asset, file: &ScanFile) -> bool {
    fingerprint_matches(&stored.fingerprint, &file.fingerprint)
        && stored.format == file.format
        && stored.observed == file.metadata
}

// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Scan reconciliation: verifying a scan's root, observing files and recording
//! their assets, issues and the operation's own state.

use super::{
    arm_verification, db_revision, db_size, effective_metadata, end_rehash_run, file_ids_match,
    fingerprint_matches, from_json, from_text, held_for_read, invalidate_inferences, is_root,
    load_issue_paths, load_operation_row, mark_location_observed, measurements, next_counter, now,
    parse_uuid, path_from_key, path_key, recorded_incomplete, regroup, rehash_kept,
    rehash_started_at, restore_needs_read, same_root, same_volume, scan_asset_from_row, scoped,
    set_location_unavailable, to_json, to_text, trash, unchanged_observation, within, Asset,
    Availability, BTreeMap, BTreeSet, Cause, DigestMap, FileIdentity, Grouping, HashSet,
    LibraryError, LibraryErrorCode, Location, NativePath, ObservationFingerprint, OperationRow,
    PathSensitivity, Quality, Result, Revision, Row, RunCounts, ScanFile, ScanIssue, ScanIssueKind,
    ScanObservation, ScanProgress, ScanState, SqliteConnection, Uuid, LINK_IDENTICAL_COPIES,
};

pub struct FinishInput<'a> {
    pub observation: &'a ScanObservation,
    /// The observation's files and issues no batch of this operation applied.
    pub pending: &'a Pending<'a>,
    pub digests: &'a DigestMap,
    /// The operation also verifies the content of unreviewed frames with a bound digest.
    pub verify_content: bool,
    /// The frames the operation's progress counts (`ScanMarks::counts`).
    pub counts: RunCounts,
    pub proven: bool,
}

pub struct Pending<'a> {
    pub files: Vec<&'a ScanFile>,
    pub issues: Vec<&'a ScanIssue>,
}

pub fn require_running(op: &OperationRow) -> Result<()> {
    if op.state == ScanState::Running {
        Ok(())
    } else {
        Err(LibraryError::InvalidInput(format!("scan {} is not running", op.id)))
    }
}

pub fn verify_root(location: &Location, op: &OperationRow, observed: &FileIdentity) -> Result<()> {
    observed.volume.validate()?;
    if location.decision_revision != op.location_revision || location.identity != op.root_identity {
        return Err(LibraryError::IdentityConflict(
            "location was reselected or remapped during this scan".into(),
        ));
    }
    if !same_root(&location.identity, observed) {
        return Err(LibraryError::IdentityConflict(
            "root volume or folder identity differs from the registered location".into(),
        ));
    }
    Ok(())
}

pub fn unavailable_for(error: &LibraryError) -> Availability {
    match error.code() {
        LibraryErrorCode::AccessDenied => Availability::Unreadable,
        LibraryErrorCode::IdentityConflict => Availability::IdentityConflict,
        _ => Availability::Offline,
    }
}

pub async fn downgrade(
    conn: &mut SqliteConnection,
    op: &OperationRow,
    location: &Location,
    error: &LibraryError,
) -> Result<()> {
    let availability = unavailable_for(error);
    let reason = error.to_string();
    sqlx::query(
        "UPDATE scan_operations SET identity_verified = 0, revision = revision + 1 WHERE id = ?1",
    )
    .bind(op.id.to_string())
    .execute(&mut *conn)
    .await?;
    add_issue(conn, op.id, &op.scope, &reason, availability, ScanIssueKind::Note).await?;
    mark_scope_incomplete(conn, op.id, &op.scope).await?;
    set_location_unavailable(conn, location.id, availability, &reason).await
}

pub async fn finish_verified<G>(
    conn: &mut SqliteConnection,
    op: &OperationRow,
    location: &Location,
    input: FinishInput<'_>,
    grouping: &mut G,
) -> Result<()>
where
    G: Grouping,
{
    let observation = input.observation;
    let mut counts =
        arm_verification(conn, op, input.verify_content).await?.unwrap_or(input.counts);
    let changed = observe_batch(
        conn,
        op,
        location,
        &input.pending.files,
        &input.pending.issues,
        input.digests,
        &mut counts,
    )
    .await?;
    regroup(conn, &changed.regroup, &changed.before, grouping, Cause::Scan(op.id)).await?;
    invalidate_inferences(conn, &changed.evidence).await?;
    mark_location_observed(conn, location.id).await?;
    let op = load_operation_row(conn, op.id).await?;
    let mut incomplete = recorded_incomplete(&op, observation)?;
    let terminal = matches!(observation.state, ScanState::Completed | ScanState::Partial);
    if !terminal {
        push_unique(&mut incomplete, op.scope.clone());
    }
    let mut complete = Vec::new();
    if terminal && !input.proven {
        push_unique(&mut incomplete, op.scope.clone());
    }
    if terminal && op.identity_verified && input.proven {
        for scope in &observation.complete_scopes {
            scope
                .relative_path()
                .map_err(|error| scoped(error, scope.clone(), Some(op.location_id)))?;
            if within(scope, &op.scope) {
                push_unique(&mut complete, scope.clone());
            }
        }
    }
    if !complete.is_empty() {
        reconcile_absence(conn, &op, &complete, &incomplete).await?;
    }
    let issues = load_issue_paths(conn, op.id).await?;
    end_rehash_run(conn, &op, terminal).await?;
    let state = match observation.state {
        ScanState::Completed
            if !incomplete.is_empty() || !issues.is_empty() || complete.is_empty() =>
        {
            ScanState::Partial
        }
        other => other,
    };
    finalize_with_progress(conn, &op, observation, &counts, state, &complete, &incomplete).await
}

/// Finalize with the scan's final progress: the walk's counts plus its own
/// hashing (`walked_progress`), less the frames it ends Trashed or Missing.
pub async fn finalize_with_progress(
    conn: &mut SqliteConnection,
    op: &OperationRow,
    observation: &ScanObservation,
    counts: &RunCounts,
    state: ScanState,
    complete: &[NativePath],
    incomplete: &[NativePath],
) -> Result<()> {
    let progress = walked_progress(&op.progress, &observation.progress);
    let progress = uncount_departed(conn, counts, progress).await?;
    finalize_operation(conn, op.id, state, &progress, complete, incomplete).await
}

/// Drop from the scan's counts every frame it ends Trashed or Missing: every
/// query and total excludes a Trashed frame (LIB-FR-18), so a frame trashed
/// mid-scan is neither owed nor kept, and a frame the scan marks Missing has no
/// bytes left to hash. Counts a reopened catalog lost (`run_counts`) drop
/// nothing.
pub async fn uncount_departed(
    conn: &mut SqliteConnection,
    counts: &RunCounts,
    mut progress: ScanProgress,
) -> Result<ScanProgress> {
    for id in counts.owed.union(&counts.kept) {
        let availability: String =
            sqlx::query_scalar("SELECT availability FROM assets WHERE id = ?1")
                .bind(id.to_string())
                .fetch_one(&mut *conn)
                .await?;
        if !matches!(from_text(&availability)?, Availability::Trashed | Availability::Missing) {
            continue;
        }
        let drop = |count: &mut u64, set: &HashSet<Uuid>| {
            if set.contains(id) {
                *count = count.saturating_sub(1);
            }
        };
        drop(&mut progress.rehash_total, &counts.owed);
        drop(&mut progress.rehashed, &counts.read);
        drop(&mut progress.rehash_kept, &counts.kept);
    }
    Ok(progress)
}

pub async fn finish_unverified(
    conn: &mut SqliteConnection,
    op: &OperationRow,
    observation: &ScanObservation,
    counts: &RunCounts,
) -> Result<()> {
    let op = load_operation_row(conn, op.id).await?;
    let mut incomplete = op.incomplete.clone();
    push_unique(&mut incomplete, op.scope.clone());
    for scope in &observation.incomplete_scopes {
        push_unique(&mut incomplete, scope.clone());
    }
    let state = match observation.state {
        ScanState::Completed | ScanState::Partial => ScanState::Partial,
        other => other,
    };
    finalize_with_progress(conn, &op, observation, counts, state, &[], &incomplete).await
}

/// The walk's counts plus the hashing this operation recorded itself: duplicate
/// verification and the rehash of decided assets (D19, LIB-FR-19).
pub fn walked_progress(recorded: &ScanProgress, walked: &ScanProgress) -> ScanProgress {
    ScanProgress {
        duplicate_candidates: recorded.duplicate_candidates,
        duplicates_verified: recorded.duplicates_verified,
        rehash_total: recorded.rehash_total,
        rehashed: recorded.rehashed,
        rehash_kept: recorded.rehash_kept,
        ..walked.clone()
    }
}

/// Mark Missing every live record of a complete scope the scan did not observe.
/// A Trashed frame is in the OS Trash, never Missing (LIB-FR-18).
pub async fn reconcile_absence(
    conn: &mut SqliteConnection,
    op: &OperationRow,
    complete: &[NativePath],
    incomplete: &[NativePath],
) -> Result<()> {
    let issues = load_issue_paths(conn, op.id).await?;
    let rows = sqlx::query(
        "SELECT id, path_key FROM live_assets WHERE location_id = ?1 \
         AND availability <> 'missing' \
         AND (last_operation_id IS NULL OR last_operation_id <> ?2)",
    )
    .bind(op.location_id.to_string())
    .bind(op.id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    for row in &rows {
        let path = path_from_key(&row.try_get::<Vec<u8>, _>("path_key")?)?;
        let uncertain = incomplete.iter().chain(&issues).any(|scope| within(&path, scope));
        if within(&path, &op.scope)
            && complete.iter().any(|scope| within(&path, scope))
            && !uncertain
        {
            sqlx::query(
                "UPDATE assets SET availability = 'missing', verification_pending = 0 WHERE id = ?1",
            )
                .bind(row.try_get::<String, _>("id")?)
                .execute(&mut *conn)
                .await?;
        }
    }
    Ok(())
}

pub async fn observe_batch(
    conn: &mut SqliteConnection,
    op: &OperationRow,
    location: &Location,
    files: &[&ScanFile],
    issues: &[&ScanIssue],
    digests: &DigestMap,
    counts: &mut RunCounts,
) -> Result<BatchChanges> {
    let observed_at = now()?;
    // Runs after `arm_verification`, so the operation has begun or resumed its run.
    let run = rehash_started_at(conn, op.location_id).await?;
    let mut changed = BatchChanges::default();
    for file in files.iter().copied() {
        let read = digests.get(&path_key(&file.relative_path));
        if read.is_some() {
            revoke_keep(conn, op, location, file, counts).await?;
        }
        match read {
            Some(Err(error)) => {
                let issue = ScanIssue {
                    relative_path: file.relative_path.clone(),
                    reason: format!("frame could not be content-verified: {error}"),
                    availability: Availability::Unreadable,
                };
                record_issue(conn, op, &issue).await?;
            }
            digest => {
                let digest = digest.and_then(|digest| digest.as_ref().ok()).cloned();
                let observed = ObservedFile { file, digest, run, counts: &mut *counts };
                match observe_file(conn, op, location, observed, &observed_at).await? {
                    Change::Unchanged => {}
                    Change::Inserted(id) => {
                        changed.regroup.insert(id);
                        changed.evidence.insert(id);
                    }
                    Change::Refreshed { id, regroup } => {
                        if let Some(before) = regroup {
                            changed.regroup.insert(id);
                            changed.before.insert(id, *before);
                        }
                        changed.evidence.insert(id);
                    }
                }
            }
        }
    }
    for issue in issues.iter().copied() {
        validate_issue(issue)?;
        record_issue(conn, op, issue).await?;
    }
    Ok(changed)
}

pub struct ObservedFile<'a> {
    file: &'a ScanFile,
    digest: Option<String>,
    /// When the rehash run this operation takes part in began.
    run: Option<time::OffsetDateTime>,
    counts: &'a mut RunCounts,
}

pub enum Change {
    Unchanged,
    Inserted(Uuid),
    /// Recorded evidence (fingerprint, format or observed metadata) changed.
    Refreshed {
        id: Uuid,
        /// The asset before the refresh, when its effective metadata changed
        /// and it needs regrouping.
        regroup: Option<Box<Asset>>,
    },
}

/// Assets a batch changed: `regroup` need capture regrouping; `evidence` are new
/// members or had their recorded observation replaced, so any inference about
/// the sessions now holding them was made without their current evidence.
#[derive(Default)]
pub struct BatchChanges {
    pub regroup: BTreeSet<Uuid>,
    pub evidence: BTreeSet<Uuid>,
    /// The `regroup` assets as they were before the batch.
    pub before: BTreeMap<Uuid, Asset>,
}

/// The walk reads a frame (`decided_digests` put it in its work). A keep the arm
/// counted for it stood for the bytes the run hashed, and a frame read is never
/// also kept: its stats moved or it came back from the Trash, so it is a remaining
/// file of the run (LIB-FR-19). It becomes owed, and the read that follows settles
/// it once in `clear_verified`; a failed read leaves it owed. Only a frame of
/// `counts.kept` gives up a keep, so a frame the arm left out (Trashed, Missing,
/// outside the filter) never takes another frame's.
pub async fn revoke_keep(
    conn: &mut SqliteConnection,
    op: &OperationRow,
    location: &Location,
    file: &ScanFile,
    counts: &mut RunCounts,
) -> Result<()> {
    let matched = find_asset(conn, location, &file.relative_path, &file.fingerprint, op.id).await?;
    let AssetMatch::Existing(stored) = matched else {
        return Ok(());
    };
    if !counts.kept.remove(&stored.id) {
        return Ok(());
    }
    counts.owed.insert(stored.id);
    sqlx::query("UPDATE assets SET verification_pending = 1 WHERE id = ?1")
        .bind(stored.id.to_string())
        .execute(&mut *conn)
        .await?;
    sqlx::query(
        "UPDATE scan_operations SET progress = json_set(progress, '$.rehashKept', \
         max(coalesce(json_extract(progress, '$.rehashKept'), 0) - 1, 0), '$.rehashTotal', \
         coalesce(json_extract(progress, '$.rehashTotal'), 0) + 1) WHERE id = ?1",
    )
    .bind(op.id.to_string())
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub async fn observe_file(
    conn: &mut SqliteConnection,
    op: &OperationRow,
    location: &Location,
    observed: ObservedFile<'_>,
    observed_at: &str,
) -> Result<Change> {
    let file = observed.file;
    file.relative_path
        .relative_path()
        .map_err(|error| scoped(error, file.relative_path.clone(), Some(location.id)))?;
    if !within(&file.relative_path, &op.scope) {
        return Err(scoped(
            LibraryError::InvalidInput("observed file is outside the scan scope".into()),
            file.relative_path.clone(),
            Some(location.id),
        ));
    }
    if !same_volume(&file.fingerprint.identity.volume, &location.identity.volume) {
        let issue = ScanIssue {
            relative_path: file.relative_path.clone(),
            reason: "file is on another volume; boundary scope excluded".into(),
            availability: Availability::IdentityConflict,
        };
        record_issue(conn, op, &issue).await?;
        return Ok(Change::Unchanged);
    }
    let mut fingerprint = file.fingerprint.clone();
    fingerprint.content_sha256 = observed.digest;
    match find_asset(conn, location, &file.relative_path, &fingerprint, op.id).await? {
        AssetMatch::Existing(stored) if stored.availability == Availability::Trashed => {
            observe_trashed(conn, op, *stored, file, fingerprint, observed_at, observed.counts)
                .await
        }
        // A rehash the resumed run already completed stands for these unchanged
        // bytes: they are not hashed again (LIB-FR-19).
        AssetMatch::Existing(stored)
            if fingerprint.content_sha256.is_none()
                && rehash_kept(&stored, observed.run)
                && unchanged_observation(&stored, file) =>
        {
            refresh_asset(conn, op, &stored, file, fingerprint, observed_at, observed.counts).await
        }
        // A frame `restore_needs_read` holds is refused by `refresh_asset` instead.
        AssetMatch::Existing(stored)
            if stored.quality != Quality::Unreviewed
                && fingerprint.content_sha256.is_none()
                && !restore_needs_read(&stored) =>
        {
            let issue = ScanIssue {
                relative_path: file.relative_path.clone(),
                reason: "reviewed frame was not content-verified in this scan".into(),
                availability: Availability::Unreadable,
            };
            record_issue(conn, op, &issue).await?;
            Ok(Change::Unchanged)
        }
        AssetMatch::Existing(stored) => {
            refresh_asset(conn, op, &stored, file, fingerprint, observed_at, observed.counts).await
        }
        AssetMatch::Unproven(candidates) => {
            let reason = "path is a case/normalization variant of a catalog record \
                          without qualified file identity";
            let paths = candidates.into_iter().map(|asset| asset.relative_path);
            for relative_path in std::iter::once(file.relative_path.clone()).chain(paths) {
                let issue = ScanIssue {
                    relative_path,
                    reason: reason.into(),
                    availability: Availability::IdentityConflict,
                };
                record_issue(conn, op, &issue).await?;
            }
            Ok(Change::Unchanged)
        }
        AssetMatch::Distinct(variants) => {
            // Proven different files: the variant records stay unchanged and are
            // excluded from this scan's absence reconciliation.
            for variant in &variants {
                mark_scope_incomplete(conn, op.id, variant).await?;
            }
            insert_asset(conn, op, location, file, &fingerprint, observed_at)
                .await
                .map(Change::Inserted)
        }
        AssetMatch::New => insert_asset(conn, op, location, file, &fingerprint, observed_at)
            .await
            .map(Change::Inserted),
    }
}

/// A file at a Trashed frame's recorded path (LIB-FR-18): the user put it back,
/// or other bytes now sit there. Without a digest the frame stays Trashed and the
/// path is an issue. With one, the record leaves Trashed and its episode becomes
/// history. The record is compared against the bytes the episode trashed, so a
/// matching SHA-256 returns the frame with its decision (Unusable) and different
/// bytes are a new observation that follows the `ChangedContent` rule (LIB-FR-09).
pub async fn observe_trashed(
    conn: &mut SqliteConnection,
    op: &OperationRow,
    mut stored: Asset,
    file: &ScanFile,
    fingerprint: ObservationFingerprint,
    observed_at: &str,
    counts: &mut RunCounts,
) -> Result<Change> {
    if fingerprint.content_sha256.is_none() {
        let issue = ScanIssue {
            relative_path: file.relative_path.clone(),
            reason: "a file at a Trashed frame's path was not content-verified in this scan".into(),
            availability: Availability::Unreadable,
        };
        record_issue(conn, op, &issue).await?;
        return Ok(Change::Unchanged);
    }
    if let Some(episode) = trash::open_episode(conn, stored.id).await? {
        stored.fingerprint.content_sha256 = Some(episode.sha256);
    }
    trash::close_episode(conn, stored.id, observed_at).await?;
    // The session holding the record regains a live member either way.
    match refresh_asset(conn, op, &stored, file, fingerprint, observed_at, counts).await? {
        Change::Unchanged => Ok(Change::Refreshed { id: stored.id, regroup: None }),
        changed => Ok(changed),
    }
}

pub enum AssetMatch {
    New,
    Existing(Box<Asset>),
    /// Name variants whose qualified file identity differs from the observed file.
    Distinct(Vec<NativePath>),
    /// Name variants that cannot be told apart without qualified file identity.
    Unproven(Vec<Asset>),
}

/// Exact path, or on a case/normalization-insensitive volume the name variant
/// with identical size, nanosecond mtime and qualified stable file id, not yet
/// seen by this scan. Path equivalence alone never adopts another record.
pub async fn find_asset(
    conn: &mut SqliteConnection,
    location: &Location,
    path: &NativePath,
    fingerprint: &ObservationFingerprint,
    operation_id: Uuid,
) -> Result<AssetMatch> {
    let exact = sqlx::query(asset_sql!("WHERE a.location_id = ?1 AND a.path_key = ?2"))
        .bind(location.id.to_string())
        .bind(path_key(path))
        .fetch_optional(&mut *conn)
        .await?;
    if let Some(row) = exact {
        return scan_asset_from_row(&row).map(|asset| AssetMatch::Existing(Box::new(asset)));
    }
    let volume = &location.identity.volume;
    if volume.case != PathSensitivity::Insensitive
        && volume.normalization != PathSensitivity::Insensitive
    {
        return Ok(AssetMatch::New);
    }
    let rows = sqlx::query(asset_sql!(
        "WHERE a.location_id = ?1 AND a.size_bytes = ?2 AND a.modified_ns = ?3 \
         AND (a.last_operation_id IS NULL OR a.last_operation_id <> ?4)"
    ))
    .bind(location.id.to_string())
    .bind(db_size(fingerprint.size_bytes)?)
    .bind(fingerprint.modified_ns.to_string())
    .bind(operation_id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    let mut variants = Vec::new();
    for row in &rows {
        let asset = scan_asset_from_row(row)?;
        if asset.relative_path.same_on(path, volume) {
            variants.push(asset);
        }
    }
    if variants.is_empty() {
        return Ok(AssetMatch::New);
    }
    let observed_id = fingerprint.identity.file_id.as_deref().filter(|_| volume.file_ids_stable);
    let qualified =
        |asset: &Asset| observed_id.is_some() && asset.fingerprint.identity.file_id.is_some();
    if let Some(index) = variants.iter().position(|asset| {
        qualified(asset)
            && file_ids_match(asset.fingerprint.identity.file_id.as_deref(), observed_id)
    }) {
        return Ok(AssetMatch::Existing(Box::new(variants.swap_remove(index))));
    }
    Ok(if variants.iter().all(qualified) {
        AssetMatch::Distinct(variants.into_iter().map(|asset| asset.relative_path).collect())
    } else {
        AssetMatch::Unproven(variants)
    })
}

pub async fn refresh_asset(
    conn: &mut SqliteConnection,
    op: &OperationRow,
    stored: &Asset,
    file: &ScanFile,
    fingerprint: ObservationFingerprint,
    observed_at: &str,
    counts: &mut RunCounts,
) -> Result<Change> {
    // The restore invariant is enforced here, at the one scan write that makes a
    // frame Available: a held frame whose bytes were not read keeps its state.
    let returning = restore_needs_read(stored);
    if returning && fingerprint.content_sha256.is_none() {
        add_issue(
            conn,
            op.id,
            &file.relative_path,
            "returning frame was not content-verified in this scan",
            Availability::Unreadable,
            ScanIssueKind::Item,
        )
        .await?;
        mark_scope_incomplete(conn, op.id, &file.relative_path).await?;
        return Ok(Change::Unchanged);
    }
    // A return from a state the arm leaves out: held by the restore predicate,
    // or put back from the Trash (LIB-FR-18).
    let returned = returning || stored.availability == Availability::Trashed;
    let unchanged = fingerprint_matches(&stored.fingerprint, &fingerprint)
        && stored.format == file.format
        && stored.observed == file.metadata;
    if unchanged {
        let mut retained = stored.fingerprint.clone();
        if retained.content_sha256.is_none() {
            retained.content_sha256.clone_from(&fingerprint.content_sha256);
        }
        sqlx::query(
            "UPDATE assets SET path_key = ?1, fingerprint = ?2, availability = 'available', \
             last_observed_at = ?3, last_operation_id = ?4 WHERE id = ?5",
        )
        .bind(path_key(&file.relative_path))
        .bind(to_json(&retained)?)
        .bind(observed_at)
        .bind(op.id.to_string())
        .bind(stored.id.to_string())
        .execute(&mut *conn)
        .await?;
        // After the row holds the digest, so the verification it records is
        // judged against it (PIX-FR-01).
        clear_verified(conn, op.id, stored.id, &fingerprint, observed_at, returned, counts).await?;
        return Ok(Change::Unchanged);
    }
    if let Some(previous) = stored.fingerprint.content_sha256.as_deref() {
        if fingerprint.content_sha256.as_deref() != Some(previous) {
            // The copy diverges from the bytes it shared with copies elsewhere: record
            // that they were one capture before the digest is replaced (D16).
            sqlx::query(LINK_IDENTICAL_COPIES)
                .bind(stored.id.to_string())
                .bind(previous)
                .bind(stored.location_id.to_string())
                .execute(&mut *conn)
                .await?;
        }
    }
    // Changed stats: the bytes may have changed (PIX-FR-01).
    if !fingerprint_matches(&stored.fingerprint, &fingerprint) {
        measurements::invalidate_identity(conn, stored.id, false).await?;
    }
    let sequence = stored.observation_revision + 1;
    let effective = effective_metadata(conn, stored.id, &file.metadata).await?;
    sqlx::query(
        "UPDATE assets SET path_key = ?1, fingerprint = ?2, size_bytes = ?3, modified_ns = ?4, \
         format = ?5, availability = 'available', observed = ?6, effective = ?7, \
         observation_revision = ?8, last_observed_at = ?9, last_operation_id = ?10 WHERE id = ?11",
    )
    .bind(path_key(&file.relative_path))
    .bind(to_json(&fingerprint)?)
    .bind(db_size(fingerprint.size_bytes)?)
    .bind(fingerprint.modified_ns.to_string())
    .bind(to_text(&file.format)?)
    .bind(to_json(&file.metadata)?)
    .bind(to_json(&effective)?)
    .bind(db_revision(sequence)?)
    .bind(observed_at)
    .bind(op.id.to_string())
    .bind(stored.id.to_string())
    .execute(&mut *conn)
    .await?;
    insert_observation(conn, stored.id, op.id, sequence, &fingerprint, file, observed_at).await?;
    clear_verified(conn, op.id, stored.id, &fingerprint, observed_at, returned, counts).await?;
    let regroup = (effective != stored.effective).then(|| Box::new(stored.clone()));
    Ok(Change::Refreshed { id: stored.id, regroup })
}

/// A content digest taken in this scan finishes the asset's pending rehash and
/// is its last completed verification. A read that finishes a pending rehash or
/// returns the frame (`returned`) counts once in `rehashed`. It counts in
/// `rehash_total` too only when the scan had not counted the frame owed yet
/// (`RunCounts::owed`): a return the arm left out, Missing or Trashed, and not a
/// frame the arm counted owed and that was trashed and put back before the walk.
pub async fn clear_verified(
    conn: &mut SqliteConnection,
    operation_id: Uuid,
    id: Uuid,
    fingerprint: &ObservationFingerprint,
    verified_at: &str,
    returned: bool,
    counts: &mut RunCounts,
) -> Result<()> {
    let Some(sha256) = fingerprint.content_sha256.as_deref() else {
        return Ok(());
    };
    // The scan hashed the bytes: a digest other than the bound one is an
    // observation (PIX-FR-01), whichever branch wrote the row.
    measurements::reconcile_hashed(conn, id, sha256).await?;
    let finished = sqlx::query(
        "UPDATE assets SET verification_pending = 0, last_verified_at = ?1 \
         WHERE id = ?2 AND verification_pending = 1",
    )
    .bind(verified_at)
    .bind(id.to_string())
    .execute(&mut *conn)
    .await?
    .rows_affected();
    if finished == 0 {
        sqlx::query("UPDATE assets SET last_verified_at = ?1 WHERE id = ?2")
            .bind(verified_at)
            .bind(id.to_string())
            .execute(&mut *conn)
            .await?;
    }
    if finished == 0 && !returned {
        return Ok(());
    }
    // A pending frame was counted owed when it was marked, by this scan's arm or
    // revoke or, after a reopen lost `counts`, by the arm that marked it.
    let newly_owed = counts.owed.insert(id) && finished == 0;
    counts.read.insert(id);
    sqlx::query(
        "UPDATE scan_operations SET progress = json_set(progress, '$.rehashTotal', \
         coalesce(json_extract(progress, '$.rehashTotal'), 0) + ?2, '$.rehashed', \
         coalesce(json_extract(progress, '$.rehashed'), 0) + 1) WHERE id = ?1",
    )
    .bind(operation_id.to_string())
    .bind(i64::from(newly_owed))
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub async fn insert_asset(
    conn: &mut SqliteConnection,
    op: &OperationRow,
    location: &Location,
    file: &ScanFile,
    fingerprint: &ObservationFingerprint,
    observed_at: &str,
) -> Result<Uuid> {
    let id = Uuid::new_v4();
    let metadata = to_json(&file.metadata)?;
    sqlx::query(
        "INSERT INTO assets (id, location_id, path_key, fingerprint, size_bytes, modified_ns, \
         format, availability, observed, effective, observation_revision, decision_revision, \
         quality, last_observed_at, last_operation_id) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'available', ?8, ?8, 1, 0, 'unreviewed', ?9, ?10)",
    )
    .bind(id.to_string())
    .bind(location.id.to_string())
    .bind(path_key(&file.relative_path))
    .bind(to_json(fingerprint)?)
    .bind(db_size(fingerprint.size_bytes)?)
    .bind(fingerprint.modified_ns.to_string())
    .bind(to_text(&file.format)?)
    .bind(metadata)
    .bind(observed_at)
    .bind(op.id.to_string())
    .execute(&mut *conn)
    .await?;
    insert_observation(conn, id, op.id, 1, fingerprint, file, observed_at).await?;
    Ok(id)
}

pub async fn insert_observation(
    conn: &mut SqliteConnection,
    asset_id: Uuid,
    operation_id: Uuid,
    sequence: Revision,
    fingerprint: &ObservationFingerprint,
    file: &ScanFile,
    observed_at: &str,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO observations (asset_id, operation_id, sequence, fingerprint, format, \
         metadata, observed_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )
    .bind(asset_id.to_string())
    .bind(operation_id.to_string())
    .bind(db_revision(sequence)?)
    .bind(to_json(fingerprint)?)
    .bind(to_text(&file.format)?)
    .bind(to_json(&file.metadata)?)
    .bind(observed_at)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub fn validate_issue(issue: &ScanIssue) -> Result<()> {
    issue
        .relative_path
        .relative_path()
        .map_err(|error| scoped(error, issue.relative_path.clone(), None))?;
    if matches!(issue.availability, Availability::Available | Availability::Missing) {
        return Err(scoped(
            LibraryError::InvalidInput("scan issues cannot assert Available or Missing".into()),
            issue.relative_path.clone(),
            None,
        ));
    }
    Ok(())
}

/// Record a scan issue under its reported path, and apply it to the part of the
/// location this operation covers. A failure at or above the operation's scope
/// (root continuity loss during a subtree retry) marks only that scope incomplete
/// and changes availability only for assets inside it.
pub async fn record_issue(
    conn: &mut SqliteConnection,
    op: &OperationRow,
    issue: &ScanIssue,
) -> Result<()> {
    let scope = if within(&issue.relative_path, &op.scope) {
        issue.relative_path.clone()
    } else if within(&op.scope, &issue.relative_path) {
        op.scope.clone()
    } else {
        return Err(scoped(
            LibraryError::InvalidInput("scan issue is outside the scan scope".into()),
            issue.relative_path.clone(),
            Some(op.location_id),
        ));
    };
    // The location root is the location itself, not an item inside it: a
    // walker reports a lost root there, and that is why the scan stopped.
    let kind =
        if is_root(&issue.relative_path) { ScanIssueKind::Note } else { ScanIssueKind::Item };
    add_issue(conn, op.id, &issue.relative_path, &issue.reason, issue.availability, kind).await?;
    mark_scope_incomplete(conn, op.id, &scope).await?;
    let key = path_key(&scope);
    let rows = sqlx::query(
        "SELECT id, path_key, availability, content_sha256 FROM live_assets \
         WHERE location_id = ?1 AND substr(path_key, 1, ?2) = ?3",
    )
    .bind(op.location_id.to_string())
    .bind(i64::try_from(key.len()).map_err(|_| LibraryError::InvalidInput("path too long".into()))?)
    .bind(key)
    .fetch_all(&mut *conn)
    .await?;
    let availability = to_text(&issue.availability)?;
    let issue_holds = held_for_read(issue.availability, true);
    for row in &rows {
        let path = path_from_key(&row.try_get::<Vec<u8>, _>("path_key")?)?;
        let stored: Availability = from_text(&row.try_get::<String, _>("availability")?)?;
        let bound = row.try_get::<Option<String>, _>("content_sha256")?.is_some();
        // An Offline root issue is the location's absence: it never clears the
        // restore hold an item finding set (`restore_needs_read`).
        if within(&path, &scope) && (issue_holds || !held_for_read(stored, bound)) {
            sqlx::query("UPDATE assets SET availability = ?1 WHERE id = ?2")
                .bind(availability.as_str())
                .bind(row.try_get::<String, _>("id")?)
                .execute(&mut *conn)
                .await?;
        }
    }
    Ok(())
}

pub async fn add_issue(
    conn: &mut SqliteConnection,
    operation_id: Uuid,
    path: &NativePath,
    reason: &str,
    availability: Availability,
    kind: ScanIssueKind,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO scan_issues (operation_id, path_key, reason, availability, kind) \
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )
    .bind(operation_id.to_string())
    .bind(path_key(path))
    .bind(reason)
    .bind(to_text(&availability)?)
    .bind(to_text(&kind)?)
    .execute(&mut *conn)
    .await?;
    sqlx::query("UPDATE scan_operations SET revision = revision + 1 WHERE id = ?1")
        .bind(operation_id.to_string())
        .execute(&mut *conn)
        .await?;
    Ok(())
}

pub async fn mark_scope_incomplete(
    conn: &mut SqliteConnection,
    operation_id: Uuid,
    scope: &NativePath,
) -> Result<()> {
    let stored: String =
        sqlx::query_scalar("SELECT incomplete_scopes FROM scan_operations WHERE id = ?1")
            .bind(operation_id.to_string())
            .fetch_one(&mut *conn)
            .await?;
    let mut scopes: Vec<NativePath> = from_json(&stored)?;
    if push_unique(&mut scopes, scope.clone()) {
        sqlx::query("UPDATE scan_operations SET incomplete_scopes = ?1 WHERE id = ?2")
            .bind(to_json(&scopes)?)
            .bind(operation_id.to_string())
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

pub fn push_unique(paths: &mut Vec<NativePath>, path: NativePath) -> bool {
    if paths.contains(&path) {
        false
    } else {
        paths.push(path);
        true
    }
}

pub async fn running_operation(
    conn: &mut SqliteConnection,
    location_id: Uuid,
) -> Result<Option<Uuid>> {
    let id: Option<String> = sqlx::query_scalar(
        "SELECT id FROM scan_operations WHERE location_id = ?1 AND state = 'running'",
    )
    .bind(location_id.to_string())
    .fetch_optional(&mut *conn)
    .await?;
    id.as_deref().map(parse_uuid).transpose()
}

pub async fn insert_operation(
    conn: &mut SqliteConnection,
    id: Uuid,
    location: &Location,
    scope: &NativePath,
) -> Result<()> {
    let sequence = next_counter(conn, "scan_sequence").await?;
    sqlx::query(
        "INSERT INTO scan_operations (id, location_id, scope_key, state, root_identity, \
         location_revision, progress, complete_scopes, incomplete_scopes, identity_verified, \
         sequence, started_at) VALUES (?1, ?2, ?3, 'running', ?4, ?5, ?6, '[]', '[]', 1, ?7, ?8)",
    )
    .bind(id.to_string())
    .bind(location.id.to_string())
    .bind(path_key(scope))
    .bind(to_json(&location.identity)?)
    .bind(db_revision(location.decision_revision)?)
    .bind(to_json(&ScanProgress::default())?)
    .bind(db_revision(sequence)?)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub async fn finalize_operation(
    conn: &mut SqliteConnection,
    id: Uuid,
    state: ScanState,
    progress: &ScanProgress,
    complete: &[NativePath],
    incomplete: &[NativePath],
) -> Result<()> {
    sqlx::query(
        "UPDATE scan_operations SET state = ?1, progress = ?2, complete_scopes = ?3, \
         incomplete_scopes = ?4, finished_at = ?5, revision = revision + 1 WHERE id = ?6",
    )
    .bind(to_text(&state)?)
    .bind(to_json(progress)?)
    .bind(to_json(&complete)?)
    .bind(to_json(&incomplete)?)
    .bind(now()?)
    .bind(id.to_string())
    .execute(&mut *conn)
    .await?;
    Ok(())
}

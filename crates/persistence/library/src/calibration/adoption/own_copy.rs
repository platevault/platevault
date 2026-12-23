// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

/// A verified copy an earlier adoption installed at a destination and left
/// unregistered, known by its operation's recorded identity and the digest its
/// review recorded (CAL-FR-07).
#[derive(Clone, Debug)]
pub struct LeftoverCopy {
    operation_id: Uuid,
    installed: CreatedFile,
    sha256: String,
}

/// The copies failed or interrupted adoptions of still-open reviews left at
/// `destination`, oldest first.
pub(super) async fn leftover_copies(
    conn: &mut SqliteConnection,
    destination: &AdoptionDestination,
) -> Result<Vec<LeftoverCopy>> {
    let rows = sqlx::query(
        "SELECT o.id, o.installed, r.source FROM adoption_operations o \
         JOIN adoption_reviews r ON r.id = o.review_id \
         WHERE r.destination_location_id = ?1 AND r.destination_path_key = ?2 \
         AND r.state = 'open' AND o.state IN ('failed', 'interrupted') \
         AND o.installed IS NOT NULL ORDER BY o.rowid",
    )
    .bind(destination.location_id.to_string())
    .bind(path_key(&destination.relative_path))
    .fetch_all(&mut *conn)
    .await?;
    rows.iter()
        .map(|row| {
            let source: ReviewedSource = from_json(&row.try_get::<String, _>("source")?)?;
            Ok(LeftoverCopy {
                operation_id: parse_uuid(&row.try_get::<String, _>("id")?)?,
                installed: from_json(&row.try_get::<String, _>("installed")?)?,
                sha256: source.sha256,
            })
        })
        .collect()
}

/// The refusal naming the entry at the destination as `PlateVault`'s own copy,
/// when it is one: it holds a leftover's recorded identity and re-hashes to
/// that review's digest. `None` for any other occupant, which stays an
/// ordinary occupied-path refusal.
pub(super) fn own_copy_refusal<P: SourceProbe>(
    target: &SourceRoot,
    relative: &Path,
    probe: &P,
    leftovers: &[LeftoverCopy],
) -> Option<LibraryError> {
    let path = target.path.join(relative);
    let observed = probe.fingerprint(&path).ok()?;
    leftovers.iter().rev().find_map(|own| {
        if !observed.identity.is_recorded(&own.installed.identity) {
            return None;
        }
        let sha256 =
            contained_write::rehash_installed(target, relative, &own.installed, &observed, probe)
                .ok()?;
        (sha256 == own.sha256).then(|| {
            scoped(
                LibraryError::OwnCopy {
                    operation_id: own.operation_id,
                    detail: "a verified copy an earlier adoption left here, never registered; \
                             move it to the Trash, then adopt again"
                        .into(),
                },
                NativePath::from_path(&path),
                None,
            )
        })
    })
}

/// What a reviewed Move to Trash of `PlateVault`'s own leftover copy relies on.
#[derive(Clone, Debug)]
pub struct OwnCopyBasis {
    pub operation_id: Uuid,
    /// The Calibration location's root folder.
    pub root: NativePath,
    /// The copy's path below `root`: the adoption's destination.
    pub relative: NativePath,
    /// The identity the adoption recorded when it installed the copy.
    pub installed: CreatedFile,
    /// The digest the adoption's review recorded.
    pub sha256: String,
}

impl Catalog {
    /// The leftover copy a failed or interrupted adoption `operation_id`
    /// installed, for reviewing a Move to Trash. Nothing is read from disk
    /// and nothing is held: [`Self::begin_own_copy_trash`] decides again.
    ///
    /// # Errors
    /// `NotFound` for an unknown operation; `InvalidInput` for one that
    /// completed, installed nothing or whose location is not an online
    /// Calibration location; `IdentityConflict` when a master is registered at
    /// that destination.
    pub async fn own_copy_basis(&self, operation_id: Uuid) -> Result<OwnCopyBasis> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let basis = trash_basis(&mut snapshot, operation_id).await?;
        snapshot.rollback().await?;
        basis.map(|(basis, _)| basis).map_err(|(error, _)| error)
    }

    /// Admit one Move to Trash of the copy adoption `operation_id` left, in
    /// the writer: the copy is still unregistered, no adoption runs into its
    /// destination and no other Move to Trash is moving it. Admitted, the
    /// attempt commits `moving`, which holds the destination: no adoption
    /// starts there until [`Self::settle_own_copy_trash`] records how the
    /// move ended (or the next open records it failed). Refused, the attempt
    /// commits `refused` with its reason and the refusal is returned.
    ///
    /// # Errors
    /// `NotFound` for an unknown operation (nothing is recorded); the
    /// refusals of [`Self::own_copy_basis`]; `Conflict` scoped to the copy
    /// while an adoption runs into its destination or another Move to Trash
    /// is moving it.
    pub async fn begin_own_copy_trash(&self, operation_id: Uuid) -> Result<(Uuid, OwnCopyBasis)> {
        let attempt = Uuid::new_v4();
        let admitted = write_txn!(self, |conn| {
            let admitted = match trash_basis(conn, operation_id).await? {
                Err(refused) => Err(refused),
                Ok((basis, destination)) => {
                    let busy = adoption_running(conn, &destination).await?
                        || trash_moving(conn, &destination).await?;
                    if busy {
                        let scope = basis.root.to_path_buf()?.join(basis.relative.relative_path()?);
                        Err((
                            LibraryError::Context {
                                error: Box::new(conflict(operation_id, 0)),
                                scope: Some(NativePath::from_path(&scope)),
                                identity: Some(operation_id),
                            },
                            ItemReason::new(
                                ReasonCode::Protected,
                                "an adoption or another Move to Trash is using this copy; \
                                 nothing moved",
                            ),
                        ))
                    } else {
                        Ok((basis, destination))
                    }
                }
            };
            match admitted {
                Ok((basis, destination)) => {
                    insert_trash_attempt(conn, attempt, operation_id, &destination, None).await?;
                    Ok(basis)
                }
                Err((error, reason)) => {
                    let (location, path) = trash_destination(conn, operation_id).await?;
                    let destination =
                        AdoptionDestination { location_id: location, relative_path: path };
                    let refused = OwnCopyTrashOutcome::Refused { reason };
                    insert_trash_attempt(conn, attempt, operation_id, &destination, Some(&refused))
                        .await?;
                    Err(error)
                }
            }
        });
        admitted.map(|basis| (attempt, basis))
    }

    /// Record how an admitted Move to Trash ended, releasing its destination.
    ///
    /// # Errors
    /// `PersistenceFailure` when the attempt is not moving.
    pub async fn settle_own_copy_trash(
        &self,
        attempt: Uuid,
        outcome: &OwnCopyTrashOutcome,
    ) -> Result<()> {
        write_txn!(self, |conn| {
            let updated = sqlx::query(
                "UPDATE own_copy_trash_attempts SET state = ?1, outcome = ?2, finished_at = ?3 \
                 WHERE id = ?4 AND state = 'moving'",
            )
            .bind(trash_state(Some(outcome)))
            .bind(to_json(outcome)?)
            .bind(now()?)
            .bind(attempt.to_string())
            .execute(&mut *conn)
            .await?
            .rows_affected();
            if updated != 1 {
                return Err(LibraryError::PersistenceFailure(format!(
                    "Move to Trash {attempt} is not moving"
                )));
            }
        });
        Ok(())
    }

    /// Every Move to Trash of the copy adoption `operation_id` left, in start
    /// order; `outcome` is `None` while one is moving.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn own_copy_trash_attempts(
        &self,
        operation_id: Uuid,
    ) -> Result<Vec<OwnCopyTrashAttempt>> {
        let mut conn = self.reader().await?;
        let rows = sqlx::query(
            "SELECT id, outcome, started_at, finished_at FROM own_copy_trash_attempts \
             WHERE operation_id = ?1 ORDER BY rowid",
        )
        .bind(operation_id.to_string())
        .fetch_all(&mut *conn)
        .await?;
        rows.iter()
            .map(|row| {
                Ok(OwnCopyTrashAttempt {
                    id: parse_uuid(&row.try_get::<String, _>("id")?)?,
                    operation_id,
                    outcome: row
                        .try_get::<Option<String>, _>("outcome")?
                        .as_deref()
                        .map(from_json)
                        .transpose()?,
                    started_at: row.try_get("started_at")?,
                    finished_at: row.try_get("finished_at")?,
                })
            })
            .collect()
    }
}

/// One recorded Move to Trash of an adoption's own copy.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OwnCopyTrashAttempt {
    pub id: Uuid,
    pub operation_id: Uuid,
    /// How it ended; `None` while it is moving.
    pub outcome: Option<OwnCopyTrashOutcome>,
    pub started_at: String,
    pub finished_at: Option<String>,
}

/// What a Move to Trash of `operation_id`'s copy relies on, read in `conn`:
/// the outer error is the catalog's (an unknown operation included), the
/// inner one a refusal with the reason an attempt records.
pub(super) async fn trash_basis(
    conn: &mut SqliteConnection,
    operation_id: Uuid,
) -> Result<Result<(OwnCopyBasis, AdoptionDestination), (LibraryError, ItemReason)>> {
    let operation = load_operation(conn, operation_id).await?;
    let review = load_review(conn, operation.review_id).await?;
    let location = load_location(conn, review.destination.location_id).await?;
    if let Err(error) = require_unregistered(conn, &review.destination).await {
        let reason = ItemReason::new(ReasonCode::Protected, error.to_string());
        return Ok(Err((error, reason)));
    }
    let installed = operation.installed.filter(|_| {
        matches!(operation.state, AdoptionState::Failed | AdoptionState::Interrupted)
            && review.state == ReviewState::Open
    });
    let Some(installed) = installed else {
        let error = LibraryError::InvalidInput(format!(
            "adoption {operation_id} left no unregistered copy"
        ));
        let reason = ItemReason::new(ReasonCode::SourceUnavailable, error.to_string());
        return Ok(Err((error, reason)));
    };
    if let Err(error) = require_destination(&location) {
        let reason = ItemReason::new(ReasonCode::SourceUnavailable, error.to_string());
        return Ok(Err((error, reason)));
    }
    let basis = OwnCopyBasis {
        operation_id,
        root: location.path,
        relative: review.destination.relative_path.clone(),
        installed,
        sha256: review.source.sha256,
    };
    Ok(Ok((basis, review.destination)))
}

/// The destination of `operation_id`'s review.
pub(super) async fn trash_destination(
    conn: &mut SqliteConnection,
    operation_id: Uuid,
) -> Result<(Uuid, NativePath)> {
    let operation = load_operation(conn, operation_id).await?;
    let review = load_review(conn, operation.review_id).await?;
    Ok((review.destination.location_id, review.destination.relative_path))
}

pub(super) fn trash_state(outcome: Option<&OwnCopyTrashOutcome>) -> &'static str {
    match outcome {
        None => "moving",
        Some(OwnCopyTrashOutcome::Moved) => "moved",
        Some(OwnCopyTrashOutcome::Refused { .. }) => "refused",
        Some(OwnCopyTrashOutcome::Failed { .. }) => "failed",
    }
}

pub(super) async fn insert_trash_attempt(
    conn: &mut SqliteConnection,
    id: Uuid,
    operation_id: Uuid,
    destination: &AdoptionDestination,
    outcome: Option<&OwnCopyTrashOutcome>,
) -> Result<()> {
    let started = now()?;
    sqlx::query(
        "INSERT INTO own_copy_trash_attempts \
         (id, operation_id, location_id, path_key, state, outcome, started_at, finished_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )
    .bind(id.to_string())
    .bind(operation_id.to_string())
    .bind(destination.location_id.to_string())
    .bind(path_key(&destination.relative_path))
    .bind(trash_state(outcome))
    .bind(outcome.map(to_json).transpose()?)
    .bind(&started)
    .bind(outcome.map(|_| started.clone()))
    .execute(&mut *conn)
    .await?;
    Ok(())
}

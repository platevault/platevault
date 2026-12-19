// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Durable calibration processes (J36 P-CAL3, astro-plan-1dhpb): one row per
//! raw calibration session, saved after every step outcome with a revision
//! check, so a relaunch reads each process at the step where it stopped.
//! The transitions are `platevault_core::calibration_process`.

use std::collections::BTreeMap;

use platevault_model::{
    AdoptedMaster, AdoptionDestination, AdoptionReview, CalibrationProcess, CaptureMetadata,
    Classification, InputKind, LibraryError, MasterOrigin, MasterProvenance, NativePath,
    ObservationFingerprint, ReviewState, ReviewedSource, ToolOutput,
};
use sqlx::sqlite::SqliteConnection;
use sqlx::Row;
use uuid::Uuid;

use super::adoption::register_stored;
use crate::{from_json, load_location, now, parse_uuid, path_key, to_json, Catalog, Result};

/// The master a process stored, as Register records it.
#[derive(Clone, Debug)]
pub struct StoredMaster {
    pub location_id: Uuid,
    pub relative_path: NativePath,
    /// The stored file's fingerprint, its content digest set.
    pub fingerprint: ObservationFingerprint,
    pub classification: Classification,
    pub observed: CaptureMetadata,
    /// The application output the master was copied from (J36 S11).
    pub tool_output: ToolOutput,
}

impl Catalog {
    /// Give each raw session without a process one awaiting Stack; an
    /// existing process is never touched. Returns the processes created.
    ///
    /// # Errors
    /// A persistence failure.
    pub async fn ensure_calibration_processes(
        &self,
        sessions: &[(Uuid, InputKind)],
    ) -> Result<Vec<CalibrationProcess>> {
        if sessions.is_empty() {
            return Ok(Vec::new());
        }
        let at = now()?;
        let created = write_txn!(self, |conn| {
            let mut created = Vec::new();
            for (session_id, kind) in sessions {
                let process = CalibrationProcess::awaiting_stack(*session_id, *kind, &at);
                let inserted = sqlx::query(
                    "INSERT INTO calibration_processes (id, revision, session_id, process, \
                     updated_at) VALUES (?1, 1, ?2, ?3, ?4) ON CONFLICT (session_id) DO NOTHING",
                )
                .bind(process.id.to_string())
                .bind(session_id.to_string())
                .bind(to_json(&process)?)
                .bind(&at)
                .execute(&mut *conn)
                .await?
                .rows_affected();
                if inserted == 1 {
                    created.push(process);
                }
            }
            created
        });
        Ok(created)
    }

    /// Every calibration process, oldest first.
    ///
    /// # Errors
    /// A persistence failure or a corrupt row.
    pub async fn calibration_processes(&self) -> Result<Vec<CalibrationProcess>> {
        let mut conn = self.reader().await?;
        let rows =
            sqlx::query("SELECT revision, process FROM calibration_processes ORDER BY rowid")
                .fetch_all(&mut *conn)
                .await?;
        rows.iter().map(|row| decode(row.get(0), row.get::<&str, _>(1))).collect()
    }

    /// One process.
    ///
    /// # Errors
    /// `NotFound` for an unknown id.
    pub async fn calibration_process(&self, id: Uuid) -> Result<CalibrationProcess> {
        let mut conn = self.reader().await?;
        let row = sqlx::query("SELECT revision, process FROM calibration_processes WHERE id = ?1")
            .bind(id.to_string())
            .fetch_optional(&mut *conn)
            .await?
            .ok_or_else(|| LibraryError::NotFound(format!("calibration process {id}")))?;
        decode(row.get(0), row.get::<&str, _>(1))
    }

    /// Save a process at the revision it was read at; bumps the revision
    /// and the update time in `process`.
    ///
    /// # Errors
    /// `Conflict` when another write saved it first; `NotFound` for an
    /// unknown process.
    pub async fn save_calibration_process(&self, process: &mut CalibrationProcess) -> Result<()> {
        let saved = write_txn!(self, |conn| { save_process_on(conn, process).await? });
        *process = saved;
        Ok(())
    }
}

impl Catalog {
    /// Run `act` on a blocking thread with the catalog writer held, and save
    /// the process it returns in the same transaction (review 6, blocker 5).
    /// `act` runs only while the stored process still has `process`'s
    /// revision; otherwise nothing runs and the result is `Conflict`. The
    /// transaction runs in a task of its own that owns the writer, `act` and
    /// the save through completion, so dropping the caller's future never
    /// releases the writer while `act` runs.
    ///
    /// `act` gets the process and returns its value with the process to
    /// save, or `None` to save nothing.
    ///
    /// # Errors
    /// `Conflict` for a stale revision; a persistence failure.
    pub async fn calibration_process_guarded<T, F>(
        self: &std::sync::Arc<Self>,
        process: CalibrationProcess,
        act: F,
    ) -> Result<(T, CalibrationProcess)>
    where
        F: FnOnce(&CalibrationProcess) -> (T, Option<CalibrationProcess>) + Send + 'static,
        T: Send + 'static,
    {
        let catalog = std::sync::Arc::clone(self);
        let owned = tokio::spawn(async move {
            let outcome = write_txn!(catalog, |conn| {
                let current: Option<i64> =
                    sqlx::query_scalar("SELECT revision FROM calibration_processes WHERE id = ?1")
                        .bind(process.id.to_string())
                        .fetch_optional(&mut *conn)
                        .await?;
                let current = current.ok_or_else(|| {
                    LibraryError::NotFound(format!("calibration process {}", process.id))
                })?;
                let current = u64::try_from(current).unwrap_or_default();
                if current != process.revision {
                    return Err(LibraryError::Conflict {
                        id: process.id,
                        current,
                        successors: Vec::new(),
                    });
                }
                let checked = process.clone();
                let (value, next) =
                    tokio::task::spawn_blocking(move || act(&checked)).await.map_err(|error| {
                        LibraryError::PersistenceFailure(format!(
                            "the step did not finish: {error}"
                        ))
                    })?;
                let saved = match next {
                    Some(next) => save_process_on(conn, &next).await?,
                    None => process.clone(),
                };
                (value, saved)
            });
            Ok(outcome)
        });
        owned.await.map_err(|error| {
            LibraryError::PersistenceFailure(format!("the guarded step did not finish: {error}"))
        })?
    }
}

/// Save `process` over its revision on `conn`, returning it at the new
/// revision; the caller's transaction commits it.
async fn save_process_on(
    conn: &mut SqliteConnection,
    process: &CalibrationProcess,
) -> Result<CalibrationProcess> {
    {
        let expected = process.revision;
        let mut next = process.clone();
        next.revision = expected + 1;
        next.updated_at = now()?;
        let json = to_json(&next)?;
        let id = process.id;
        {
            let updated = sqlx::query(
                "UPDATE calibration_processes SET revision = ?3, process = ?4, updated_at = ?5 \
                 WHERE id = ?1 AND revision = ?2",
            )
            .bind(id.to_string())
            .bind(i64::try_from(expected).map_err(|_| revision_range())?)
            .bind(i64::try_from(next.revision).map_err(|_| revision_range())?)
            .bind(&json)
            .bind(&next.updated_at)
            .execute(&mut *conn)
            .await?
            .rows_affected();
            if updated == 0 {
                let current: Option<i64> =
                    sqlx::query_scalar("SELECT revision FROM calibration_processes WHERE id = ?1")
                        .bind(id.to_string())
                        .fetch_optional(&mut *conn)
                        .await?;
                return Err(match current {
                    None => LibraryError::NotFound(format!("calibration process {id}")),
                    Some(current) => LibraryError::Conflict {
                        id,
                        current: u64::try_from(current).unwrap_or_default(),
                        successors: Vec::new(),
                    },
                });
            }
        }
        Ok(next)
    }
}

impl Catalog {
    /// Register a master a calibration process stored (J36 Register,
    /// D-W93): it links to the file it came from and records no raw inputs.
    /// A master this process already registered at that path with the same
    /// bytes (its provenance names this process) is returned, so a Register
    /// resumed after a relaunch registers once. Any other master there, one
    /// adopted another way or by another process, is refused, so an old
    /// catalog row never stands in for this install (review 8, blocker 2).
    ///
    /// # Errors
    /// `InvalidInput` without a content digest or outside a Calibration
    /// location; `IdentityConflict` for another master at the path or one
    /// another process registered.
    ///
    /// `check` runs inside the transaction, with the writer held, before
    /// anything is read or written: the caller re-verifies the stored file
    /// there, so a file changed while the writer was busy is refused (review
    /// 9, blocker 5). Its error aborts the transaction with nothing written.
    pub async fn register_process_master<C>(
        &self,
        process_id: Uuid,
        stored: &StoredMaster,
        check: C,
    ) -> Result<Uuid>
    where
        C: FnOnce() -> Result<()> + Send + 'static,
    {
        let sha256 = stored.fingerprint.content_sha256.clone().ok_or_else(|| {
            LibraryError::InvalidInput("the stored master has no content digest".into())
        })?;
        let at = now()?;
        let mut check = Some(check);
        let id = write_txn!(self, |conn| {
            if let Some(check) = check.take() {
                tokio::task::spawn_blocking(check)
                    .await
                    .map_err(|error| check_unfinished(&error))??;
            }
            let existing: Option<(String, Option<String>)> = sqlx::query_as(
                "SELECT id, json_extract(provenance, '$.toolOutput.processId') FROM adopted_masters \
                 WHERE location_id = ?1 AND path_key = ?2 AND content_sha256 = ?3",
            )
            .bind(stored.location_id.to_string())
            .bind(path_key(&stored.relative_path))
            .bind(&sha256)
            .fetch_optional(&mut *conn)
            .await?;
            if let Some((existing, registered_by)) = existing {
                // Only this process's own receipt is a replay. A master
                // adopted another way, or by another process, at the same
                // path with the same bytes is not this install's (review 8,
                // blocker 2): refused, and nothing is written.
                if registered_by.as_deref() != Some(process_id.to_string().as_str()) {
                    return Err(LibraryError::IdentityConflict(format!(
                        "master {existing} at this path was not registered by this calibration \
                         process"
                    )));
                }
                refuse_held_master(&mut *conn, process_id, &existing).await?;
                parse_uuid(&existing)?
            } else {
                let location = load_location(conn, stored.location_id).await?;
                let origin = MasterOrigin::Location {
                    location_id: location.id,
                    location_name: location.name.clone(),
                    relative_path: stored.relative_path.clone(),
                };
                let source = ReviewedSource {
                    asset_id: None,
                    location_id: Some(stored.location_id),
                    offer: None,
                    import: None,
                    relative_path: stored.relative_path.clone(),
                    fingerprint: stored.fingerprint.clone(),
                    sha256: sha256.clone(),
                };
                let review = AdoptionReview {
                    id: Uuid::new_v4(),
                    revision: 1,
                    state: ReviewState::Adopted,
                    source: source.clone(),
                    classification: stored.classification.clone(),
                    observed: stored.observed.clone(),
                    origin: origin.clone(),
                    destination: AdoptionDestination {
                        location_id: stored.location_id,
                        relative_path: stored.relative_path.clone(),
                    },
                    created_at: at.clone(),
                };
                let master = AdoptedMaster {
                    id: Uuid::new_v4(),
                    revision: 1,
                    kind: stored.classification.kind,
                    location_id: stored.location_id,
                    relative_path: stored.relative_path.clone(),
                    fingerprint: stored.fingerprint.clone(),
                    classification: stored.classification.clone(),
                    observed: stored.observed.clone(),
                    provenance: MasterProvenance {
                        review_id: review.id,
                        source,
                        origin,
                        adopted_at: at.clone(),
                        tool_output: Some(ToolOutput {
                            process_id: Some(process_id),
                            ..stored.tool_output.clone()
                        }),
                    },
                    asset_id: None,
                    hidden: false,
                    version_of: None,
                };
                register_stored(conn, &review, &master).await?;
                master.id
            }
        });
        Ok(id)
    }

    /// The Projects holding a light session pinned to each raw session: the
    /// Projects Home's Open work names for a process (PRJ-FR-17 §3).
    ///
    /// # Errors
    /// A persistence failure.
    pub async fn calibration_process_projects(&self) -> Result<BTreeMap<Uuid, Vec<Uuid>>> {
        let mut conn = self.reader().await?;
        let rows = sqlx::query(
            "SELECT DISTINCT k.input_session_id, ps.project_id \
             FROM session_calibration_kinds k \
             JOIN project_sessions ps ON ps.session_id = k.session_id \
             JOIN calibration_processes cp ON cp.session_id = k.input_session_id \
             WHERE k.input_session_id IS NOT NULL \
             ORDER BY k.input_session_id, ps.project_id",
        )
        .fetch_all(&mut *conn)
        .await?;
        let mut out: BTreeMap<Uuid, Vec<Uuid>> = BTreeMap::new();
        for row in rows {
            let session: String = row.get(0);
            let project: String = row.get(1);
            out.entry(parse_uuid(&session)?).or_default().push(parse_uuid(&project)?);
        }
        Ok(out)
    }
}

fn revision_range() -> LibraryError {
    LibraryError::PersistenceFailure("calibration process revision out of range".into())
}

fn decode(revision: i64, json: &str) -> Result<CalibrationProcess> {
    let mut process: CalibrationProcess = from_json(json)?;
    process.revision = u64::try_from(revision).map_err(|_| revision_range())?;
    Ok(process)
}

/// Refuses a master already registered for a process other than `process_id`.
async fn refuse_held_master(
    conn: &mut SqliteConnection,
    process_id: Uuid,
    master_id: &str,
) -> Result<()> {
    let held: Option<String> = sqlx::query_scalar(
        "SELECT id FROM calibration_processes WHERE id != ?1 \
         AND json_extract(process, '$.masterId') = ?2",
    )
    .bind(process_id.to_string())
    .bind(master_id)
    .fetch_optional(&mut *conn)
    .await?;
    if held.is_some() {
        return Err(LibraryError::IdentityConflict(format!(
            "master {master_id} is registered for another calibration process"
        )));
    }
    Ok(())
}

/// The stored-master check's task failed before it finished.
fn check_unfinished(error: &tokio::task::JoinError) -> LibraryError {
    LibraryError::PersistenceFailure(format!("the stored master check did not finish: {error}"))
}

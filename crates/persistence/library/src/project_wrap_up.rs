// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Wrap up's catalog side (spec 065 PRJ-FR-14/15/25, 071 STO-FR-01/04/06/13
//! to STO-FR-16; D-W43, D-W80, D-W97, D-W111, D-W112): where a Project's
//! Wrap up stands, each step's record and operation, what Trash and Archive
//! read, Close's transaction with its snapshot, and the archive moves and
//! kept-View repoints, written in the order `project_lifecycle.sql` and
//! `project_wrap_up.sql` expect.
//!
//! Wrap up opens under [`ClosePolicy::CURRENT`]: on an open Project with no
//! pending change and no running operation. Each step is recorded once, in
//! order, and reopening one removes it with the later ones. Close records
//! the Archive step, the Closed snapshot and the lifecycle in one
//! transaction; the archive itself runs after, while the Project reads
//! Closing, and settles it Archived, or Closed when nothing moved.
//!
//! The catalog only records; core re-verifies and moves the files through
//! the storage journal.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use platevault_model::{
    ApplicableQuality, ArchiveFile, ArchiveMove, ArchiveMoveOutcome, ArchiveOriginals,
    ArchiveProgress, ArchiveReference, ArchiveReferenceState, ArchiveRefused, Asset, Availability,
    CleanUpReference, ClosePolicy, ClosedSnapshot, FileIdentity, InputRef, ItemChange, ItemOutcome,
    ItemPhase, ItemReason, KeptViewLink, LibraryError, Location, ManifestEntry, MeasurementMethod,
    NativePath, ObservationFingerprint, PinState, PinTarget, ProjectLifecycle, ProjectOperation,
    ProjectOperationKind, ReasonCode, Revision, StorageItemDraft, StorageOperationKind, TrashGroup,
    WrapUpBlocker, WrapUpOutcome, WrapUpRecord, WrapUpStatus, WrapUpStep, WrittenCopy,
};
use sqlx::sqlite::{SqliteConnection, SqliteRow};
use sqlx::{Connection, Row};
use uuid::Uuid;

use crate::trash::{TrashedAsset, TrashedFrame};

use super::{
    admission, asset_from_row, capture_quality, db_size, fingerprint_matches, from_json, from_text,
    json_ids, load_asset, load_assets, logical_captures, now, parse_uuid, path_from_key, path_key,
    project_inputs, project_operations, project_view, projects, rebind_association_bases,
    require_revision, revision, storage, to_json, to_text, Catalog, Result,
};

mod archive;
pub use archive::*;
mod archive_read;
#[allow(clippy::wildcard_imports)]
use archive_read::*;
mod clean_up;
#[allow(clippy::wildcard_imports)]
use clean_up::*;
mod move_record;
pub use move_record::*;
mod trash;
pub use trash::*;

fn invalid(message: impl Into<String>) -> LibraryError {
    LibraryError::InvalidInput(message.into())
}

fn corrupt(what: &str) -> LibraryError {
    LibraryError::PersistenceFailure(format!("corrupt record: {what}"))
}

const fn step_label(step: WrapUpStep) -> &'static str {
    match step {
        WrapUpStep::CleanUp => "Clean up",
        WrapUpStep::Trash => "Trash",
        WrapUpStep::Archive => "Archive",
    }
}

/// The refusal a [`WrapUpBlocker`] reads as.
fn blocked(blocker: &WrapUpBlocker) -> LibraryError {
    invalid(match blocker {
        WrapUpBlocker::NotOpen { lifecycle } => {
            format!("a {lifecycle} Project is locked; its Wrap up is a read-only record")
        }
        WrapUpBlocker::PendingChanges { count } => {
            format!("Apply or discard {count} changes first")
        }
        WrapUpBlocker::OperationRunning { kind } => {
            format!(
                "a {} operation is running on this Project; wait for it to finish",
                match kind {
                    ProjectOperationKind::Apply => "Apply",
                    ProjectOperationKind::CopyToOutput => "Copy to Output",
                    ProjectOperationKind::CleanUp => "Clean up",
                    ProjectOperationKind::Trash => "Trash",
                    ProjectOperationKind::Archive => "Archive",
                }
            )
        }
    })
}

// ── Status and steps ─────────────────────────────────────────────────────────

impl Catalog {
    /// Where Project `project_id`'s Wrap up stands, from one snapshot.
    ///
    /// # Errors
    /// `NotFound` for an unknown Project; `PersistenceFailure` for a corrupt
    /// record.
    pub async fn wrap_up_status(&self, project_id: Uuid) -> Result<WrapUpStatus> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let status = read_status(&mut snapshot, project_id).await?;
        snapshot.rollback().await?;
        Ok(status)
    }

    /// Reopen `step` from the step strip: it and every later step are no
    /// longer recorded, back to front. Only while the Project is open and
    /// nothing runs on it.
    ///
    /// # Errors
    /// `InvalidInput` for a Project that is not open or one an operation
    /// runs on; `NotFound` for an unknown Project.
    pub async fn reopen_wrap_up_step(
        &self,
        project_id: Uuid,
        step: WrapUpStep,
    ) -> Result<WrapUpStatus> {
        Ok(write_txn!(self, |conn| {
            let status = read_status(conn, project_id).await?;
            if let Some(
                blocker @ (WrapUpBlocker::NotOpen { .. } | WrapUpBlocker::OperationRunning { .. }),
            ) = &status.blocker
            {
                return Err(blocked(blocker));
            }
            for later in WrapUpStep::ORDER.iter().rev().filter(|later| **later >= step) {
                sqlx::query(
                    "DELETE FROM project_wrap_up_steps WHERE project_id = ?1 AND step = ?2",
                )
                .bind(project_id.to_string())
                .bind(to_text(later)?)
                .execute(&mut *conn)
                .await?;
            }
            read_status(conn, project_id).await?
        }))
    }

    /// Record Clean up or Trash proceeding with nothing to move: Skipped when
    /// the user selected nothing, Finished when the step had nothing left to
    /// offer. Archive is recorded by Close.
    ///
    /// # Errors
    /// `Conflict` for a stale Project revision; `InvalidInput` while Wrap up
    /// doesn't open, out of order, or for Archive.
    pub async fn record_wrap_up_step(
        &self,
        project_id: Uuid,
        expected: Revision,
        step: WrapUpStep,
        outcome: WrapUpOutcome,
    ) -> Result<WrapUpRecord> {
        if step == WrapUpStep::Archive {
            return Err(invalid("Archive's Proceed is Close project…"));
        }
        Ok(write_txn!(self, |conn| {
            require_step(conn, project_id, step, expected).await?;
            insert_record(conn, project_id, step, outcome, None).await?
        }))
    }
}

async fn read_status(conn: &mut SqliteConnection, project_id: Uuid) -> Result<WrapUpStatus> {
    let row = sqlx::query("SELECT lifecycle, revision FROM projects WHERE id = ?1")
        .bind(project_id.to_string())
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| LibraryError::NotFound(format!("project {project_id}")))?;
    let lifecycle: ProjectLifecycle = from_text(&row.try_get::<String, _>("lifecycle")?)?;
    let desired_revision = revision(row.try_get("revision")?)?;
    let records = read_records(conn, project_id).await?;
    let blocker = if lifecycle.is_open() {
        let running = project_operations::active_operation(conn, project_id).await?;
        let pending = project_inputs::pending_changes(conn, project_id).await?.len();
        if ClosePolicy::CURRENT.wrap_up_opens(pending, running.is_some()) {
            None
        } else if let Some(operation) = running {
            Some(WrapUpBlocker::OperationRunning { kind: operation.kind })
        } else {
            Some(WrapUpBlocker::PendingChanges { count: pending })
        }
    } else {
        Some(WrapUpBlocker::NotOpen { lifecycle })
    };
    let current = if lifecycle.is_open() {
        WrapUpStep::ORDER.into_iter().find(|step| records.iter().all(|record| record.step != *step))
    } else {
        None
    };
    let transitions = lifecycle.transitions(blocker.as_ref(), current);
    Ok(WrapUpStatus {
        project_id,
        lifecycle,
        desired_revision,
        blocker,
        records,
        current,
        transitions,
    })
}

async fn read_records(conn: &mut SqliteConnection, project_id: Uuid) -> Result<Vec<WrapUpRecord>> {
    let rows = sqlx::query(
        "SELECT step, outcome, operation_id, recorded_at FROM project_wrap_up_steps \
         WHERE project_id = ?1 ORDER BY CASE step WHEN 'clean_up' THEN 0 WHEN 'trash' THEN 1 \
         ELSE 2 END",
    )
    .bind(project_id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    rows.iter()
        .map(|row| {
            Ok(WrapUpRecord {
                step: from_text(&row.try_get::<String, _>("step")?)?,
                outcome: from_text(&row.try_get::<String, _>("outcome")?)?,
                operation_id: row
                    .try_get::<Option<String>, _>("operation_id")?
                    .as_deref()
                    .map(parse_uuid)
                    .transpose()?,
                recorded_at: row.try_get("recorded_at")?,
            })
        })
        .collect()
}

async fn insert_record(
    conn: &mut SqliteConnection,
    project_id: Uuid,
    step: WrapUpStep,
    outcome: WrapUpOutcome,
    operation_id: Option<Uuid>,
) -> Result<WrapUpRecord> {
    let record = WrapUpRecord { step, outcome, operation_id, recorded_at: now()? };
    sqlx::query(
        "INSERT INTO project_wrap_up_steps (project_id, step, outcome, operation_id, recorded_at) \
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )
    .bind(project_id.to_string())
    .bind(to_text(&step)?)
    .bind(to_text(&outcome)?)
    .bind(operation_id.map(|id| id.to_string()))
    .bind(&record.recorded_at)
    .execute(&mut *conn)
    .await?;
    Ok(record)
}

/// `step` may run now: Wrap up opens, the Project is still at `expected`,
/// and `step` is the current one.
async fn require_step(
    conn: &mut SqliteConnection,
    project_id: Uuid,
    step: WrapUpStep,
    expected: Revision,
) -> Result<WrapUpStatus> {
    let status = read_status(conn, project_id).await?;
    if let Some(blocker) = &status.blocker {
        return Err(blocked(blocker));
    }
    require_revision(project_id, status.desired_revision, expected)?;
    if status.current != Some(step) {
        let detail = if status.records.iter().any(|record| record.step == step) {
            format!("{} is recorded; reopen it from the step strip first", step_label(step))
        } else {
            format!(
                "Wrap up runs Clean up, Trash, then Archive; {} can't run yet",
                step_label(step)
            )
        };
        return Err(invalid(detail));
    }
    Ok(status)
}

/// Settle `operation` and record its step Finished, in the caller's
/// transaction, once the operation is still the Project's active one.
async fn finish_step(
    conn: &mut SqliteConnection,
    operation: &ProjectOperation,
    step: WrapUpStep,
) -> Result<WrapUpRecord> {
    let active = project_operations::active_operation(conn, operation.project_id).await?;
    if active.as_ref().map(|active| active.id) != Some(operation.id) {
        return Err(LibraryError::NotFound(format!("active Project operation {}", operation.id)));
    }
    let record = insert_record(
        conn,
        operation.project_id,
        step,
        WrapUpOutcome::Finished,
        Some(operation.id),
    )
    .await?;
    project_operations::settle_operation(conn, operation.id).await?;
    Ok(record)
}

#[cfg(all(test, unix))]
mod tests {
    use platevault_model::ProjectOperationState;
    use tokio::sync::MutexGuard;

    use super::*;
    use crate::project_view::project_state_support::{self, World};
    use crate::test_support as support;

    // A running operation of `kind` on a new Project, and a writer with
    // foreign keys off, so the journal rows the test inserts need no storage
    // journal, session, location or asset. `checked` turns them back on.
    async fn running(
        world: &World,
        kind: ProjectOperationKind,
    ) -> (Uuid, Uuid, MutexGuard<'_, SqliteConnection>) {
        let project = world.project("Wrap up", Vec::new()).await;
        let mut writer = world.catalog.writer().await.unwrap();
        let operation =
            project_operations::reserve_operation(&mut writer, project.id, kind).await.unwrap();
        sqlx::query("PRAGMA foreign_keys = OFF").execute(&mut *writer).await.unwrap();
        (project.id, operation.id, writer)
    }

    async fn checked(mut writer: MutexGuard<'_, SqliteConnection>) {
        sqlx::query("PRAGMA foreign_keys = ON").execute(&mut *writer).await.unwrap();
    }

    // A second connection marks the item and settles the operation in one
    // commit, between the reader's item read and its operation read.
    async fn settle(world: &World, item: &'static str, operation: Uuid, storage: Uuid) {
        let mut writer = world.catalog.writer().await.unwrap();
        let mut txn = writer.begin().await.unwrap();
        sqlx::query(item).bind(storage.to_string()).execute(&mut *txn).await.unwrap();
        sqlx::query(
            "UPDATE project_operations SET state = 'settled', settled_at = 't' WHERE id = ?1",
        )
        .bind(operation.to_string())
        .execute(&mut *txn)
        .await
        .unwrap();
        txn.commit().await.unwrap();
        drop(writer);
    }

    #[tokio::test]
    async fn wrap_up_trash_reads_items_and_operation_from_one_snapshot() {
        let world = project_state_support::world().await;
        let (project, operation, mut writer) = running(&world, ProjectOperationKind::Trash).await;
        let storage = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO wrap_up_trash_items (storage_operation_id, seq, project_id, \
             operation_id, trash_group) VALUES (?1, 0, ?2, ?3, 'processing_files')",
        )
        .bind(storage.to_string())
        .bind(project.to_string())
        .bind(operation.to_string())
        .execute(&mut *writer)
        .await
        .unwrap();
        checked(writer).await;
        let mut conn = world.catalog.reader().await.unwrap();
        let read = read_trash_snapshot(&mut conn, storage, || {
            settle(
                &world,
                "UPDATE wrap_up_trash_items SET recorded_at = 't' WHERE storage_operation_id = ?1",
                operation,
                storage,
            )
        })
        .await
        .unwrap();
        drop(conn);
        assert!(!read.items[0].recorded, "{read:?}");
        assert_eq!(read.operation.state, ProjectOperationState::Active, "{read:?}");
        let fresh = world.catalog.wrap_up_trash(storage).await.unwrap();
        assert!(fresh.items[0].recorded, "{fresh:?}");
        assert_eq!(fresh.operation.state, ProjectOperationState::Settled, "{fresh:?}");
    }

    #[tokio::test]
    async fn archive_run_reads_moves_and_operation_from_one_snapshot() {
        let world = project_state_support::world().await;
        let (project, operation, mut writer) = running(&world, ProjectOperationKind::Archive).await;
        let storage = Uuid::new_v4();
        let path = path_key(&NativePath::from_path(Path::new("a.fits")));
        let fingerprint = ObservationFingerprint {
            identity: FileIdentity { volume: support::volume(), file_id: Some("1".into()) },
            size_bytes: 5,
            modified_ns: 1,
            content_sha256: None,
        };
        sqlx::query(
            "INSERT INTO archive_moves (storage_operation_id, seq, project_id, \
             project_operation_id, session_id, asset_id, from_location_id, from_path, \
             from_fingerprint, to_location_id, to_path, size_bytes, links) \
             VALUES (?1, 0, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?6, ?7, 5, '[]')",
        )
        .bind(storage.to_string())
        .bind(project.to_string())
        .bind(operation.to_string())
        .bind(Uuid::new_v4().to_string())
        .bind(Uuid::new_v4().to_string())
        .bind(Uuid::new_v4().to_string())
        .bind(&path)
        .bind(to_json(&fingerprint).unwrap())
        .execute(&mut *writer)
        .await
        .unwrap();
        for sql in [
            "INSERT INTO storage_operations (id, kind, state, revision, created_at, updated_at) \
             VALUES (?1, 'move', 'running', 1, 't', 't')",
            "INSERT INTO storage_items (op_id, seq, path, identity, relied_on, phase, revision, \
             updated_at) VALUES (?1, 0, x'00', '{}', '[]', 'pending', 1, 't')",
        ] {
            sqlx::query(sql).bind(storage.to_string()).execute(&mut *writer).await.unwrap();
        }
        checked(writer).await;
        let mut conn = world.catalog.reader().await.unwrap();
        let read = read_archive_snapshot(&mut conn, storage, || {
            settle(
                &world,
                "UPDATE archive_moves SET repointed_at = 't' WHERE storage_operation_id = ?1",
                operation,
                storage,
            )
        })
        .await
        .unwrap();
        drop(conn);
        let state = |run: &ArchiveRun| run.project_operation.as_ref().map(|op| op.state);
        assert!(!read.moves[0].repointed, "{read:?}");
        assert_eq!(state(&read), Some(ProjectOperationState::Active), "{read:?}");
        let fresh = world.catalog.archive_run(storage).await.unwrap();
        assert!(fresh.moves[0].repointed, "{fresh:?}");
        assert_eq!(state(&fresh), Some(ProjectOperationState::Settled), "{fresh:?}");
    }
}

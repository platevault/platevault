// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Move to Trash of a whole library master (CAL-FR-17, CAL-AC-20): what the
//! review and the commit rely on, and the catalog change after the files
//! moved. The catalog never touches a file; the caller moves each one and
//! settles with the files that went.

use std::collections::BTreeSet;

use platevault_model::{
    InputRef, LibraryError, MasterRefusal, MasterRefusalReason, NativePath, ObservationFingerprint,
};
use sqlx::sqlite::SqliteConnection;
use sqlx::Connection;
use uuid::Uuid;

use super::load_master;
use super::sessions::{record_input_use, refuse_locked_project, refuse_project_use, release_pins};
use super::versions::{record_of, record_versions};
use crate::{load_location, Catalog, Result};

/// One version file of the master, as the catalog recorded it.
#[derive(Clone, Debug)]
pub struct MasterTrashVersion {
    pub id: Uuid,
    /// The master record itself, not a dated version of it.
    pub is_record: bool,
    /// The Calibration location's root folder.
    pub root: NativePath,
    pub relative: NativePath,
    pub sha256: String,
    pub fingerprint: ObservationFingerprint,
}

/// What a Move to Trash of one master relies on.
#[derive(Clone, Debug)]
pub struct MasterTrashBasis {
    /// The library master: the record, whichever version was asked.
    pub master_id: Uuid,
    /// Every version file, the record first among equal dates.
    pub versions: Vec<MasterTrashVersion>,
    /// The sessions pinned on any version; they need calibration again.
    pub sessions: Vec<Uuid>,
}

impl Catalog {
    /// Review: the files and pinned sessions of the master, read-only.
    ///
    /// # Errors
    /// `NotFound` for an unknown master; `MasterRefused` while a Project
    /// uses it (`UsedByProject`) or a Closed or Archived Project generated it.
    pub async fn master_trash_basis(&self, master_id: Uuid) -> Result<MasterTrashBasis> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let basis = basis(&mut snapshot, master_id).await;
        snapshot.rollback().await?;
        basis
    }

    /// Commit, before any file moves: the same checks again in the writer,
    /// so a Project that started using the master since the review refuses.
    ///
    /// # Errors
    /// As [`Self::master_trash_basis`].
    pub async fn begin_master_trash(&self, master_id: Uuid) -> Result<MasterTrashBasis> {
        let basis = write_txn!(self, |conn| basis(conn, master_id).await?);
        Ok(basis)
    }

    /// Commit, after the moves: release the pins of the files in `moved` and
    /// remove their records. A record whose file moved stays while a version
    /// whose file did not still hangs on it. Returns the sessions that need
    /// calibration again.
    ///
    /// # Errors
    /// `NotFound` for an unknown master; `PersistenceFailure`.
    pub async fn settle_master_trash(
        &self,
        master_id: Uuid,
        moved: &BTreeSet<Uuid>,
    ) -> Result<Vec<Uuid>> {
        let released = write_txn!(self, |conn| {
            let record = record_of(conn, master_id).await?;
            let versions = record_versions(conn, record).await?;
            let mut released = BTreeSet::new();
            for version in versions.iter().filter(|version| moved.contains(&version.id)) {
                let input = InputRef::Master { master_id: version.id, revision: version.revision };
                released.extend(release_pins(conn, &input).await?);
            }
            for version in versions.iter().filter(|v| v.version_of.is_some()) {
                if moved.contains(&version.id) {
                    remove_master(conn, version.id).await?;
                }
            }
            if moved.contains(&record) {
                let left: Option<i64> = sqlx::query_scalar(
                    "SELECT 1 FROM adopted_master_versions WHERE master_id = ?1 LIMIT 1",
                )
                .bind(record.to_string())
                .fetch_optional(&mut *conn)
                .await?;
                if left.is_none() {
                    remove_master(conn, record).await?;
                }
            }
            released.into_iter().collect::<Vec<_>>()
        });
        Ok(released)
    }
}

async fn basis(conn: &mut SqliteConnection, master_id: Uuid) -> Result<MasterTrashBasis> {
    let master = load_master(conn, master_id).await?;
    let record = master.version_of.unwrap_or(master_id);
    refuse_locked_project(conn, record, record).await?;
    let input = InputRef::Master { master_id: record, revision: master.revision };
    let used = refuse_project_use(conn, record, &input).await?;
    let versions = record_versions(conn, record).await?;
    // A View manifest names the master by a foreign key, so a Project that
    // placed it blocks removal even when no pin or snapshot names it.
    for version in &versions {
        let names: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT p.name FROM view_manifest_entries e \
             JOIN projects p ON p.id = e.project_id WHERE e.master_id = ?1 ORDER BY p.name",
        )
        .bind(version.id.to_string())
        .fetch_all(&mut *conn)
        .await?;
        if !names.is_empty() {
            let message = format!("master {record} is used by the Project(s) {}", names.join(", "));
            return Err(LibraryError::MasterRefused {
                refusal: MasterRefusal {
                    reason: MasterRefusalReason::UsedByProject,
                    master: record,
                    projects: names,
                },
                message,
            });
        }
    }
    let mut files = Vec::with_capacity(versions.len());
    let mut sessions = std::collections::BTreeSet::from_iter(used.sessions);
    for version in versions {
        let sha256: String =
            sqlx::query_scalar("SELECT content_sha256 FROM adopted_masters WHERE id = ?1")
                .bind(version.id.to_string())
                .fetch_one(&mut *conn)
                .await?;
        let input = InputRef::Master { master_id: version.id, revision: version.revision };
        sessions.extend(record_input_use(conn, &input).await?.sessions);
        files.push(MasterTrashVersion {
            id: version.id,
            is_record: version.version_of.is_none(),
            root: load_location(conn, version.location_id).await?.path,
            relative: version.relative_path,
            sha256,
            fingerprint: version.fingerprint,
        });
    }
    Ok(MasterTrashBasis {
        master_id: record,
        versions: files,
        sessions: sessions.into_iter().collect(),
    })
}

/// Delete one master row with the rows that hang on it: its version link and
/// the adoption operation that registered it (with that operation's own-copy
/// Trash attempts). The review stays.
async fn remove_master(conn: &mut SqliteConnection, id: Uuid) -> Result<()> {
    let id = id.to_string();
    for sql in [
        "DELETE FROM own_copy_trash_attempts WHERE operation_id IN \
         (SELECT id FROM adoption_operations WHERE master_id = ?1)",
        "DELETE FROM adoption_operations WHERE master_id = ?1",
        "DELETE FROM adopted_master_versions WHERE version_id = ?1",
        "DELETE FROM adopted_masters WHERE id = ?1",
    ] {
        sqlx::query(sql).bind(&id).execute(&mut *conn).await?;
    }
    Ok(())
}

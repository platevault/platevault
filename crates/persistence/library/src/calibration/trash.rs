// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Move to Trash of a library master (CAL-FR-17, CAL-AC-20; D-W82, D-W106):
//! the catalog side. The review is read-only and names every version's file
//! with its identity and SHA-256, and the sessions pinned to one; it refuses
//! while a Project uses any version. The file moves themselves are PV-STO's
//! (`platevault-core`); this module then removes the record of each file the
//! OS Trash took. A version whose file stayed keeps its record and its pins.
//!
//! Schema: none. A moved version's rows are deleted, not tombstoned: its
//! adoption review and operations go with it, and its indexed copy is
//! recorded Trashed as any other trashed file is (`asset_trash_episodes`).

use std::collections::BTreeSet;

use platevault_model::{
    AdoptedMaster, InputRef, ItemReason, LibraryError, NativePath, ObservationFingerprint, Revision,
};
use serde::{Deserialize, Serialize};
use sqlx::sqlite::SqliteConnection;
use sqlx::{Connection, Row};
use uuid::Uuid;

use super::sessions::{record_input_use, unpin_input};
use super::versions::{record_of, record_versions};
use crate::trash::{record_one, TrashedFrame};
use crate::{load_location, now, parse_uuid, Catalog, Result};

/// One version file Move to Trash would move, as the catalog recorded it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct MasterTrashFile {
    pub master_id: Uuid,
    pub revision: Revision,
    pub location_id: Uuid,
    /// The registered root of the location the file lies below.
    pub root: NativePath,
    /// The file itself.
    pub path: NativePath,
    /// Its no-follow identity, size and modification time.
    pub fingerprint: ObservationFingerprint,
    pub sha256: String,
}

/// The review of Move to Trash on a library master (CAL-FR-17): every
/// version's file, and the sessions pinned to one, which then need
/// calibration again.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct MasterTrashReview {
    /// The library master record.
    pub master_id: Uuid,
    pub files: Vec<MasterTrashFile>,
    pub sessions: Vec<Uuid>,
}

/// How Move to Trash ended for one version file.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum MasterTrashOutcome {
    /// The OS Trash took the file and its version left the library.
    Trashed,
    /// The file stays where it is, with its version and pins, naming why.
    Kept { reason: ItemReason },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct MasterTrashResult {
    pub master_id: Uuid,
    pub path: NativePath,
    pub outcome: MasterTrashOutcome,
}

/// What Move to Trash did (CAL-FR-17): each file's outcome, the sessions
/// released, which need calibration again, and whether the whole master left
/// the library.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct MasterTrashReport {
    pub results: Vec<MasterTrashResult>,
    pub released: Vec<Uuid>,
    pub master_removed: bool,
}

impl Catalog {
    /// Review Move to Trash on the library master `master_id` is, or is a
    /// version of (CAL-FR-17). Read-only: it hashes nothing and releases no
    /// pin.
    ///
    /// # Errors
    /// `NotFound` for an unknown master; `InvalidInput` naming the Projects
    /// that use any version (provisional).
    pub async fn trash_master_review(&self, master_id: Uuid) -> Result<MasterTrashReview> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let review = trash_review(&mut snapshot, master_id).await;
        snapshot.rollback().await?;
        review
    }

    /// Remove the record of each version in `moved`, whose file the OS Trash
    /// took (CAL-FR-17): its pins and suggestions are released, so those
    /// sessions need calibration again and are matched again, its indexed
    /// copy is recorded Trashed and its rows go. A version not in `moved`
    /// keeps its record and every pin; a moved record master hands the
    /// record to its earliest remaining version. Returns the released
    /// sessions.
    ///
    /// # Errors
    /// `NotFound` for an unknown master; `InvalidInput` for a `moved` id that
    /// is no version of `master_id`.
    pub async fn trash_master_files(&self, master_id: Uuid, moved: &[Uuid]) -> Result<Vec<Uuid>> {
        let released = write_txn!(self, |conn| {
            let record = record_of(conn, master_id).await?;
            let versions = record_versions(conn, record).await?;
            let moved: BTreeSet<Uuid> = moved.iter().copied().collect();
            if let Some(stray) = moved.iter().find(|id| versions.iter().all(|v| v.id != **id)) {
                return Err(LibraryError::InvalidInput(format!(
                    "master {stray} is no version of {record}"
                )));
            }
            let remaining: Vec<Uuid> =
                versions.iter().map(|v| v.id).filter(|id| !moved.contains(id)).collect();
            if moved.contains(&record) {
                if let Some((&successor, rest)) = remaining.split_first() {
                    hand_over_record(conn, record, successor, rest).await?;
                }
            }
            let (at, operation) = (now()?, Uuid::new_v4());
            let mut released = BTreeSet::new();
            for version in versions.iter().filter(|v| moved.contains(&v.id)) {
                let input = InputRef::Master { master_id: version.id, revision: version.revision };
                released.extend(unpin_input(conn, &input).await?);
                remove_version(conn, version, operation, &at).await?;
            }
            released.into_iter().collect::<Vec<_>>()
        });
        Ok(released)
    }
}

async fn trash_review(conn: &mut SqliteConnection, master_id: Uuid) -> Result<MasterTrashReview> {
    let record = record_of(conn, master_id).await?;
    let versions = record_versions(conn, record).await?;
    let mut projects = BTreeSet::new();
    let mut sessions = BTreeSet::new();
    for version in &versions {
        let input = InputRef::Master { master_id: version.id, revision: version.revision };
        let used = record_input_use(conn, &input).await?;
        for project in used.projects {
            projects.insert((project.name, project.project_id));
        }
        for (name, id) in placing_projects(conn, version.id).await? {
            projects.insert((name, id));
        }
        sessions.extend(used.sessions);
    }
    if !projects.is_empty() {
        let names: Vec<&str> = projects.iter().map(|(name, _)| name.as_str()).collect();
        return Err(LibraryError::InvalidInput(format!(
            "master {record} is used by the Project(s) {}",
            names.join(", ")
        )));
    }
    let mut files = Vec::with_capacity(versions.len());
    for version in &versions {
        files.push(trash_file(conn, version).await?);
    }
    Ok(MasterTrashReview { master_id: record, files, sessions: sessions.into_iter().collect() })
}

/// The Projects whose View places the master's file.
async fn placing_projects(
    conn: &mut SqliteConnection,
    master_id: Uuid,
) -> Result<Vec<(String, Uuid)>> {
    let rows = sqlx::query(
        "SELECT DISTINCT p.id, p.name FROM projects p JOIN view_manifest_entries e \
         ON e.project_id = p.id WHERE e.master_id = ?1",
    )
    .bind(master_id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    rows.iter()
        .map(|row| Ok((row.try_get("name")?, parse_uuid(&row.try_get::<String, _>("id")?)?)))
        .collect()
}

async fn trash_file(
    conn: &mut SqliteConnection,
    master: &AdoptedMaster,
) -> Result<MasterTrashFile> {
    let location = load_location(conn, master.location_id).await?;
    let path = location.path.to_path_buf()?.join(master.relative_path.relative_path()?);
    let sha256: String =
        sqlx::query_scalar("SELECT content_sha256 FROM adopted_masters WHERE id = ?1")
            .bind(master.id.to_string())
            .fetch_one(&mut *conn)
            .await?;
    Ok(MasterTrashFile {
        master_id: master.id,
        revision: master.revision,
        location_id: location.id,
        root: location.path,
        path: NativePath::from_path(&path),
        fingerprint: master.fingerprint.clone(),
        sha256,
    })
}

/// The record `record` leaves the library while `successor` and `rest`
/// stay: `successor` becomes the record and `rest` its versions.
async fn hand_over_record(
    conn: &mut SqliteConnection,
    record: Uuid,
    successor: Uuid,
    rest: &[Uuid],
) -> Result<()> {
    sqlx::query("DELETE FROM adopted_master_versions WHERE version_id = ?1")
        .bind(successor.to_string())
        .execute(&mut *conn)
        .await?;
    if !rest.is_empty() {
        sqlx::query("UPDATE adopted_master_versions SET master_id = ?2 WHERE master_id = ?1")
            .bind(record.to_string())
            .bind(successor.to_string())
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

/// Delete one moved version's rows; its indexed copy is recorded Trashed.
async fn remove_version(
    conn: &mut SqliteConnection,
    version: &AdoptedMaster,
    operation: Uuid,
    at: &str,
) -> Result<()> {
    let id = version.id.to_string();
    let row = sqlx::query("SELECT review_id, content_sha256 FROM adopted_masters WHERE id = ?1")
        .bind(&id)
        .fetch_one(&mut *conn)
        .await?;
    let review: String = row.try_get("review_id")?;
    let sha256: String = row.try_get("content_sha256")?;
    if let Some(asset_id) = version.asset_id {
        record_one(conn, operation, &TrashedFrame { asset_id, sha256 }, at).await?;
    }
    for statement in [
        "DELETE FROM adopted_master_versions WHERE version_id = ?1 OR master_id = ?1",
        "DELETE FROM adoption_operations WHERE review_id = \
         (SELECT review_id FROM adopted_masters WHERE id = ?1)",
        "DELETE FROM adopted_masters WHERE id = ?1",
    ] {
        sqlx::query(statement).bind(&id).execute(&mut *conn).await?;
    }
    sqlx::query("DELETE FROM adoption_reviews WHERE id = ?1")
        .bind(review)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

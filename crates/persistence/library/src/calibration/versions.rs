// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Dated versions of a library master (CAL-FR-14, CAL-AC-16): a record holds
//! one kind, camera and set of matched settings, and each version is one
//! adopted file. No version is Latest. Pins name the version, so adding one
//! moves no session; matching takes whichever version is closest to the
//! lights (CAL-FR-21). Hide and Restore act on the whole record (CAL-FR-16).

use platevault_model::{
    master_version_mismatch, AdoptedMaster, LibraryError, MasterRefusal, MasterRefusalReason,
    MatchCamera,
};
use sqlx::sqlite::SqliteConnection;
use sqlx::Connection;
use time::Date;
use uuid::Uuid;

use super::sessions::{header_date, master_camera};
use super::{load_master, master_from_row};
use crate::rigs::cameras::load_cameras;
use crate::{now, Catalog, Result};

impl Catalog {
    /// Add the adopted master `version_id` as a dated version of the library
    /// master `master_id` (CAL-FR-14). Both must be visible, single-version
    /// records; the version must share the record's kind, camera and matched
    /// settings, carry its capture date and hold other bytes. No pin changes.
    /// Returns the record's versions in capture order.
    ///
    /// # Errors
    /// `NotFound` for an unknown master; `InvalidInput` naming the reason for
    /// a version of itself, a hidden master, a master that is already a
    /// version or has versions, a duplicate of a version's bytes, or a
    /// mismatch.
    pub async fn add_master_version(
        &self,
        master_id: Uuid,
        version_id: Uuid,
    ) -> Result<Vec<AdoptedMaster>> {
        let versions = write_txn!(self, |conn| {
            if master_id == version_id {
                return Err(refused(
                    MasterRefusalReason::SelfVersion,
                    master_id,
                    format!("master {master_id} cannot be a version of itself"),
                ));
            }
            let record = load_master(conn, master_id).await.map_err(|e| e.concerning(master_id))?;
            let candidate =
                load_master(conn, version_id).await.map_err(|e| e.concerning(version_id))?;
            if let Some(of) = record.version_of {
                return Err(refused(
                    MasterRefusalReason::AlreadyAVersion,
                    master_id,
                    format!("master {master_id} is a version of {of}; add the version to {of}"),
                ));
            }
            if candidate.version_of.is_some() || has_versions(conn, version_id).await? {
                return Err(refused(
                    MasterRefusalReason::HasVersions,
                    version_id,
                    format!("master {version_id} already belongs to a master with versions"),
                ));
            }
            if record.hidden || candidate.hidden {
                let hidden = if record.hidden { master_id } else { version_id };
                return Err(refused(
                    MasterRefusalReason::Hidden,
                    hidden,
                    "a hidden master gets no versions and is no version; restore it first".into(),
                ));
            }
            let members = record_versions(conn, master_id).await?;
            let candidate_sha = candidate.fingerprint.content_sha256.as_deref();
            if members
                .iter()
                .any(|member| member.fingerprint.content_sha256.as_deref() == candidate_sha)
            {
                return Err(refused(
                    MasterRefusalReason::Duplicate,
                    version_id,
                    format!("master {version_id} duplicates the bytes of a version of {master_id}"),
                ));
            }
            if let Some(field) = master_version_mismatch(&record, &candidate) {
                return Err(refused(
                    mismatch_reason(field),
                    version_id,
                    format!(
                        "master {version_id} differs from {master_id} in {field}; \
                         import it as a new master"
                    ),
                ));
            }
            for (id, master) in [(master_id, &record), (version_id, &candidate)] {
                if captured(master).is_none() {
                    return Err(refused(
                        MasterRefusalReason::NoCaptureDate,
                        id,
                        format!("master {id} has no capture date; a dated version needs one"),
                    ));
                }
            }
            require_same_camera(conn, master_id, version_id).await?;
            sqlx::query(
                "INSERT INTO adopted_master_versions (version_id, master_id, added_at) \
                 VALUES (?1, ?2, ?3)",
            )
            .bind(version_id.to_string())
            .bind(master_id.to_string())
            .bind(now()?)
            .execute(&mut *conn)
            .await?;
            record_versions(conn, master_id).await?
        });
        Ok(versions)
    }

    /// The versions of the library master that `master_id` is, or is a
    /// version of, in capture order (CAL-FR-14). A master with no versions
    /// lists itself.
    ///
    /// # Errors
    /// `NotFound` for an unknown master; a persistence failure.
    pub async fn master_versions(&self, master_id: Uuid) -> Result<Vec<AdoptedMaster>> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let record = record_of(&mut snapshot, master_id).await?;
        let versions = record_versions(&mut snapshot, record).await?;
        snapshot.rollback().await?;
        Ok(versions)
    }
}

/// The record a master belongs to: itself, or the master it is a version of.
/// Both masters must come from the same camera, or both from none.
async fn require_same_camera(
    conn: &mut SqliteConnection,
    master_id: Uuid,
    version_id: Uuid,
) -> Result<()> {
    let cameras = load_cameras(conn).await?;
    let cameras = (
        master_camera(conn, master_id, &cameras).await?,
        master_camera(conn, version_id, &cameras).await?,
    );
    match cameras {
        (MatchCamera::Known { camera_id: a }, MatchCamera::Known { camera_id: b }) if a == b => {}
        (MatchCamera::Unlinked, MatchCamera::Unlinked) => {}
        (MatchCamera::Ambiguous, _) | (_, MatchCamera::Ambiguous) => {
            // Name the master whose camera is unresolved, not the other one.
            let ambiguous =
                if matches!(cameras.0, MatchCamera::Ambiguous) { master_id } else { version_id };
            return Err(refused(
                MasterRefusalReason::CameraAmbiguous,
                ambiguous,
                format!(
                    "the camera of a master is not known, or the rigs hold several cameras \
                     of its model; name the camera of {master_id} and {version_id} before \
                     adding a version"
                ),
            ));
        }
        _ => {
            return Err(refused(
                MasterRefusalReason::CameraDiffers,
                version_id,
                format!(
                    "master {version_id} differs from {master_id} in camera; \
                     import it as a new master"
                ),
            ));
        }
    }
    Ok(())
}

/// A refusal of `master` for `reason`, worded `message` in English for logs.
pub(super) fn refused(reason: MasterRefusalReason, master: Uuid, message: String) -> LibraryError {
    LibraryError::MasterRefused { refusal: MasterRefusal::new(reason, master), message }
}

/// The wire reason for a field `master_version_mismatch` names.
fn mismatch_reason(field: &str) -> MasterRefusalReason {
    match field {
        "kind" => MasterRefusalReason::KindDiffers,
        "camera" => MasterRefusalReason::CameraDiffers,
        "filter" => MasterRefusalReason::ChannelDiffers,
        "optical train" => MasterRefusalReason::OpticalTrainDiffers,
        _ => MasterRefusalReason::SettingsDiffer,
    }
}

pub(super) async fn record_of(conn: &mut SqliteConnection, master_id: Uuid) -> Result<Uuid> {
    Ok(load_master(conn, master_id).await?.version_of.unwrap_or(master_id))
}

/// Every version of the record `master_id`, the record first among equal
/// dates, ordered by capture date (an unknown date sorts first).
pub(super) async fn record_versions(
    conn: &mut SqliteConnection,
    master_id: Uuid,
) -> Result<Vec<AdoptedMaster>> {
    let rows = sqlx::query(concat!(
        master_sql!(),
        " WHERE m.id = ?1 OR m.id IN \
         (SELECT version_id FROM adopted_master_versions WHERE master_id = ?1)"
    ))
    .bind(master_id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    let mut versions = rows.iter().map(master_from_row).collect::<Result<Vec<_>>>()?;
    versions.sort_by_key(|version| (captured(version), version.version_of.is_some()));
    Ok(versions)
}

/// A master's capture date, as matching reads it (CAL-FR-21).
fn captured(master: &AdoptedMaster) -> Option<Date> {
    header_date(master.observed.date_obs.as_deref())
        .or_else(|| header_date(master.observed.date_local.as_deref()))
}

async fn has_versions(conn: &mut SqliteConnection, master_id: Uuid) -> Result<bool> {
    let found: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM adopted_master_versions WHERE master_id = ?1 LIMIT 1")
            .bind(master_id.to_string())
            .fetch_optional(&mut *conn)
            .await?;
    Ok(found.is_some())
}

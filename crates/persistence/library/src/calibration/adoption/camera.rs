//! The camera a master is registered on (LIB-FR-26, astro_plan-00yon).
//!
//! The identity of a master's bytes is their content digest, and only that:
//! a path, a case variant or a file's identity (inode, volume) is never
//! consulted for which camera took them. One function, [`camera_for`], folds
//! every handling record of a digest into one answer, and adoption
//! ([`prove`]) and matching (`sessions::master_camera`) both read it:
//!
//! - [`CameraFor::Chosen`]: every record that chose a camera chose this one.
//!   Adoption stores it; matching uses it, whatever the master row says.
//! - [`CameraFor::Conflict`]: records chose different cameras. Adoption
//!   refuses with a typed `IdentityConflict`; matching leaves the master out
//!   (`MatchCamera::Ambiguous`) until the user names the camera (CAL-FR-05):
//!   [`resolve`] appends a decision that names one of them.
//! - [`CameraFor::None`]: no record chose one, whether the library handled
//!   these bytes or not (CAL-FR-04/06/13: Import masters never asks the
//!   camera of a master flat). Adoption stores no camera, and only then does
//!   matching resolve the master by its header model.
//!
//! A file's path and identity still decide one thing: whether an operation
//! that has not settled may be moving this very file, in which case adoption
//! waits. A wait never chooses a camera.
//!
//! A user's decision ([`resolve`], append-only in `master_camera_decisions`)
//! is one more record of the digest, and it names the records it answers: the
//! newest decision of a digest chooses its camera and stands for every record
//! that existed when it was made. A record made after it, one it did not
//! answer, chooses its own camera as before, so a later disagreement is a
//! Conflict again.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use platevault_model::{
    FileIdentity, LibraryError, MasterRefusalReason, ReviewedSource, TransferDestination,
    WrittenCopy,
};
use sqlx::sqlite::SqliteConnection;
use sqlx::Row;
use uuid::Uuid;

use super::super::versions::refused;
use super::super::CameraChoice;
use crate::storage::StoredIdentity;
use crate::{from_json, load_location, now, parse_uuid, path_from_key, scoped, to_json, Result};

/// The camera a master is stored on, bound to the reviewed file it was
/// decided for. Built only by [`prove`].
#[derive(Debug)]
pub(super) struct MasterCamera {
    camera: Camera,
    sha256: String,
    asset_id: Option<Uuid>,
}

#[derive(Debug)]
enum Camera {
    /// [`CameraFor::Chosen`] for its digest.
    Confirmed(Uuid),
    /// [`CameraFor::None`] for its digest: stored with no camera.
    Unchosen(NoChoice),
}

/// Proof, read by [`camera_for`] in the writer, that no handling record of
/// these bytes chose a camera.
#[derive(Debug)]
struct NoChoice(());

impl MasterCamera {
    fn for_source(camera: Camera, source: &ReviewedSource) -> Self {
        Self { camera, sha256: source.sha256.clone(), asset_id: source.asset_id }
    }

    /// The `(camera_id, camera_basis)` columns of the store write of
    /// `source`; a decision made for another file is a defect.
    pub(super) fn columns(
        &self,
        source: &ReviewedSource,
    ) -> Result<(Option<String>, Option<&'static str>)> {
        if self.sha256 != source.sha256 || self.asset_id != source.asset_id {
            return Err(LibraryError::PersistenceFailure(
                "a master camera decided for another file".into(),
            ));
        }
        Ok(match &self.camera {
            Camera::Confirmed(camera) => (Some(camera.to_string()), Some("confirmed")),
            Camera::Unchosen(NoChoice(())) => (None, None),
        })
    }
}

/// What the handling records of one digest say about its camera.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::calibration) enum CameraFor {
    Chosen(Uuid),
    Conflict,
    None,
}

impl CameraFor {
    /// The conductor's 18:15Z rule, pure: one camera is chosen, two or more
    /// conflict, none is none.
    #[must_use]
    pub(in crate::calibration) fn of(chosen: impl IntoIterator<Item = Uuid>) -> Self {
        let chosen: BTreeSet<Uuid> = chosen.into_iter().collect();
        let mut each = chosen.into_iter();
        match (each.next(), each.next()) {
            (None, _) => Self::None,
            (Some(camera), None) => Self::Chosen(camera),
            (Some(_), Some(_)) => Self::Conflict,
        }
    }
}

/// The camera of the bytes `sha256`: [`CameraFor::of`] the cameras, still
/// in the rigs, chosen by every handling record keyed by that digest. A
/// handling record that can choose a camera is a row a completed operation
/// committed for the copy it produced:
///
/// - an import item whose copy indexing recorded (`detail.indexed`) or that
///   landed it (phase landed, copied, moved or source kept); one that failed,
///   was blocked, excluded, held or only previewed chose nothing;
/// - an adopted master with a confirmed camera, inserted with it in the
///   transaction that registers a completed adoption's copy or a process's
///   stored output.
///
/// Copies, moves, archives and View copies record no camera: they carry the
/// bytes, whose digest the records above are keyed by.
pub(in crate::calibration) async fn camera_for(
    conn: &mut SqliteConnection,
    sha256: &str,
) -> Result<CameraFor> {
    Ok(CameraFor::of(Box::pin(handling(conn, sha256)).await?.cameras))
}

/// What the records of one digest say, with the record of each choice.
struct Handling {
    /// The cameras chosen, after the newest decision.
    cameras: BTreeSet<Uuid>,
    /// Every record that chose a camera, answered by a decision or not.
    records: Vec<String>,
}

async fn handling(conn: &mut SqliteConnection, sha256: &str) -> Result<Handling> {
    let chosen: Vec<(String, String)> = sqlx::query_as(
        "SELECT 'i:' || i.op_id || ':' || i.seq, json_extract(i.detail, '$.camera.chosen') \
         FROM import_items i \
         WHERE i.sha256 = ?1 \
         AND json_extract(i.detail, '$.camera.chosen') IN (SELECT id FROM cameras) \
         AND (COALESCE(json_extract(i.detail, '$.indexed'), 0) = 1 \
              OR i.phase IN ('landed', 'copied', 'moved', 'source_kept')) \
         UNION ALL SELECT 'm:' || m.id, m.camera_id FROM adopted_masters m \
         WHERE m.content_sha256 = ?1 AND m.camera_basis = 'confirmed' \
         AND m.camera_id IN (SELECT id FROM cameras)",
    )
    .bind(sha256)
    .fetch_all(&mut *conn)
    .await?;
    let decision: Option<(String, bool, String)> = sqlx::query_as(
        "SELECT camera_id, camera_id IN (SELECT id FROM cameras), answered \
         FROM master_camera_decisions WHERE content_sha256 = ?1 ORDER BY seq DESC LIMIT 1",
    )
    .bind(sha256)
    .fetch_optional(&mut *conn)
    .await?;
    let mut cameras = BTreeSet::new();
    let answered: BTreeSet<String> = match decision {
        Some((camera, live, answered)) => {
            if live {
                cameras.insert(parse_uuid(&camera)?);
            }
            from_json(&answered)?
        }
        None => BTreeSet::new(),
    };
    let mut records = Vec::with_capacity(chosen.len());
    for (record, camera) in chosen {
        if !answered.contains(&record) {
            cameras.insert(parse_uuid(&camera)?);
        }
        records.push(record);
    }
    Ok(Handling { cameras, records })
}

/// The cameras the records of master `master_id`'s bytes disagree on, by
/// name; empty unless [`camera_for`] its digest is a Conflict.
pub(in crate::calibration) async fn conflicting_cameras(
    conn: &mut SqliteConnection,
    master_id: Uuid,
) -> Result<Vec<CameraChoice>> {
    let sha256: String =
        sqlx::query_scalar("SELECT content_sha256 FROM adopted_masters WHERE id = ?1")
            .bind(master_id.to_string())
            .fetch_one(&mut *conn)
            .await?;
    let cameras = Box::pin(handling(conn, &sha256)).await?.cameras;
    if cameras.len() < 2 {
        return Ok(Vec::new());
    }
    let mut named = Vec::with_capacity(cameras.len());
    for id in cameras {
        let name: String =
            sqlx::query_scalar("SELECT COALESCE(alias, model) FROM cameras WHERE id = ?1")
                .bind(id.to_string())
                .fetch_one(&mut *conn)
                .await?;
        named.push(CameraChoice { camera_id: id, name });
    }
    named.sort_by(|a, b| a.name.cmp(&b.name).then(a.camera_id.cmp(&b.camera_id)));
    Ok(named)
}

/// Record the user's decision that the bytes of master `master_id` were
/// taken with `camera` (CAL-FR-05): a new row, answering every record that
/// chose a camera now, never an edit of one. Refused unless the records of
/// the digest conflict and `camera` is one of the cameras they chose.
pub(in crate::calibration) async fn resolve(
    conn: &mut SqliteConnection,
    master_id: Uuid,
    camera: Uuid,
) -> Result<()> {
    let sha256: String =
        sqlx::query_scalar("SELECT content_sha256 FROM adopted_masters WHERE id = ?1")
            .bind(master_id.to_string())
            .fetch_optional(&mut *conn)
            .await?
            .ok_or_else(|| LibraryError::NotFound(format!("adopted master {master_id}")))?;
    let handled = Box::pin(handling(conn, &sha256)).await?;
    if handled.cameras.len() < 2 {
        return Err(refused(
            MasterRefusalReason::NoCameraConflict,
            master_id,
            format!("master {master_id} has no camera conflict"),
        ));
    }
    if !handled.cameras.contains(&camera) {
        return Err(refused(
            MasterRefusalReason::CameraOutsideConflict,
            master_id,
            format!("camera {camera} is not one the records of master {master_id} chose"),
        ));
    }
    sqlx::query(
        "INSERT INTO master_camera_decisions (content_sha256, camera_id, answered, decided_at) \
         VALUES (?1, ?2, ?3, ?4)",
    )
    .bind(&sha256)
    .bind(camera.to_string())
    .bind(to_json(&handled.records)?)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Decide the camera of the file under review by [`camera_for`] its digest,
/// once no operation that may be moving it is unsettled: `SourceUnavailable`
/// while one is, `IdentityConflict` for a conflict. Called inside the writer
/// that reviews, starts or registers, so no operation can start between this
/// read and the write.
pub(super) async fn prove(
    conn: &mut SqliteConnection,
    source: &ReviewedSource,
) -> Result<MasterCamera> {
    if let Some(reason) = unsettled(conn, source).await? {
        return Err(scoped(
            LibraryError::SourceUnavailable(reason),
            source.relative_path.clone(),
            source.asset_id,
        ));
    }
    match camera_for(conn, &source.sha256).await? {
        CameraFor::Chosen(camera) => {
            Ok(MasterCamera::for_source(Camera::Confirmed(camera), source))
        }
        CameraFor::Conflict => Err(scoped(
            LibraryError::IdentityConflict(CONFLICT.to_owned()),
            source.relative_path.clone(),
            source.asset_id,
        )),
        CameraFor::None => Ok(MasterCamera::for_source(Camera::Unchosen(NoChoice(())), source)),
    }
}

const CONFLICT: &str = "the records of these bytes chose different cameras; name the camera";

fn in_flight(what: &str) -> String {
    format!("{what} is still relocating this master; adopt it once the operation settles")
}

/// Why adoption of `source` waits, if it does: a storage operation running
/// on these bytes or an import still landing them; for a library asset also
/// an archive of it, or an unsettled operation whose record may name this
/// very file ([`wait`]).
async fn unsettled(conn: &mut SqliteConnection, source: &ReviewedSource) -> Result<Option<String>> {
    let moving: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM storage_items i \
             JOIN storage_operations o ON o.id = i.op_id \
             WHERE o.state = 'running' AND i.sha256 = ?1) \
         OR EXISTS (SELECT 1 FROM import_items i JOIN import_operations o ON o.id = i.op_id \
             WHERE o.state <> 'settled' AND i.sha256 = ?1 \
             AND i.phase IN ('pending', 'landed', 'copied', 'moved', 'source_kept') \
             AND COALESCE(json_extract(i.detail, '$.indexed'), 0) = 0)",
    )
    .bind(&source.sha256)
    .fetch_one(&mut *conn)
    .await?;
    if moving {
        return Ok(Some(in_flight("an operation on these bytes")));
    }
    let Some(asset_id) = source.asset_id else { return Ok(None) };
    let Some(location_id) = source.location_id else {
        return Ok(Some("the reviewed asset names no location".to_owned()));
    };
    let archive: Option<String> = sqlx::query_scalar(
        "SELECT storage_operation_id FROM archive_moves \
         WHERE asset_id = ?1 AND outcome IS NULL LIMIT 1",
    )
    .bind(asset_id.to_string())
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(operation) = archive {
        return Ok(Some(in_flight(&format!("archive {operation}"))));
    }
    let location = load_location(conn, location_id).await?;
    let relative = source.relative_path.to_path_buf()?;
    let file = FileRef {
        identity: Some(source.fingerprint.identity.clone()),
        path: location.path.to_path_buf()?.join(&relative),
        tail: Some(relative),
    };
    let writes = writes(conn, &source.sha256).await?;
    let landings = landings(conn, &source.sha256).await?;
    Ok(wait(&file, &writes, &landings))
}

/// A path folded for a conservative comparison.
fn folded(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

/// One file as a record names it: its identity where the record holds one,
/// the absolute path the record names, and the path below the recorded root.
#[derive(Clone, Debug)]
pub(super) struct FileRef {
    pub(super) identity: Option<FileIdentity>,
    pub(super) path: PathBuf,
    pub(super) tail: Option<PathBuf>,
}

impl FileRef {
    /// The identity, when its volume's file IDs tell files apart.
    fn stable(&self) -> Option<&FileIdentity> {
        self.identity
            .as_ref()
            .filter(|identity| identity.volume.file_ids_stable && identity.file_id.is_some())
    }

    /// Both records name one file: the same stable volume and file ID.
    fn is(&self, other: &Self) -> bool {
        match (self.stable(), other.stable()) {
            (Some(a), Some(b)) => a.is_recorded(b),
            _ => false,
        }
    }

    /// The records may name one file: [`Self::is`], a path that differs only
    /// in case, or where either side has no stable ID, the same path or the
    /// same path below a recorded root. Used only to wait. Stable IDs that
    /// differ at the same exact path are a replaced file.
    fn touches(&self, other: &Self) -> bool {
        if self.is(other) {
            return true;
        }
        let case_only = self.path != other.path && folded(&self.path) == folded(&other.path);
        match (self.stable(), other.stable()) {
            (Some(_), Some(_)) => case_only,
            _ => {
                self.path == other.path
                    || case_only
                    || matches!((&self.tail, &other.tail),
                        (Some(a), Some(b)) if folded(a) == folded(b))
            }
        }
    }
}

/// One item of an unsettled storage operation (Move, Copy, Trash; Copy to
/// Output, archives and Import transfers run on one), as the files it names.
#[derive(Clone, Debug)]
pub(super) struct Write {
    pub(super) op_id: String,
    /// Reviewed, or Running: only a Running one may be moving any file with
    /// these bytes.
    pub(super) running: bool,
    /// It carries the reviewed file's bytes.
    pub(super) same_bytes: bool,
    pub(super) source: FileRef,
    /// The destination, by the identity of the copy it wrote once it has.
    pub(super) destination: Option<FileRef>,
}

/// One import item still landing: a transfer phase indexing has not
/// recorded, of an import that has not settled.
#[derive(Clone, Debug)]
pub(super) struct Landing {
    pub(super) op_id: String,
    pub(super) same_bytes: bool,
    pub(super) source: FileRef,
    /// The landed copy: its destination, by the identity it was written with.
    pub(super) landed: Option<FileRef>,
}

/// The wait of the state model (slot-00yon-r7.md): a running operation on
/// these bytes, an import still landing them, or an unsettled operation or
/// landing whose record may name this very file. Pure; it never names a
/// camera.
pub(super) fn wait(file: &FileRef, writes: &[Write], landings: &[Landing]) -> Option<String> {
    for write in writes {
        let touches = write.source.touches(file)
            || write.destination.as_ref().is_some_and(|d| d.touches(file));
        if (write.running && write.same_bytes) || touches {
            return Some(in_flight(&format!("storage operation {}", write.op_id)));
        }
    }
    for landing in landings {
        let touches = landing.source.touches(file)
            || landing.landed.as_ref().is_some_and(|landed| landed.touches(file));
        if landing.same_bytes || touches {
            return Some(in_flight(&format!("import {}", landing.op_id)));
        }
    }
    None
}

/// Every item of an unsettled storage operation.
async fn writes(conn: &mut SqliteConnection, sha256: &str) -> Result<Vec<Write>> {
    let rows = sqlx::query(
        "SELECT i.op_id, o.state, i.path, i.root, i.identity, i.destination, i.written, \
         i.sha256 IS ?1 AS same_bytes \
         FROM storage_items i \
         JOIN storage_operations o ON o.id = i.op_id \
         WHERE o.state <> 'settled'",
    )
    .bind(sha256)
    .fetch_all(&mut *conn)
    .await?;
    rows.iter()
        .map(|row| {
            let path = path_from_key(&row.try_get::<Vec<u8>, _>("path")?)?.to_path_buf()?;
            let root: Option<Vec<u8>> = row.try_get("root")?;
            let root = root.map(|key| path_from_key(&key)?.to_path_buf()).transpose()?;
            let stored: StoredIdentity = from_json(&row.try_get::<String, _>("identity")?)?;
            let written: Option<String> = row.try_get("written")?;
            let written: Option<WrittenCopy> = written.as_deref().map(from_json).transpose()?;
            let destination: Option<String> = row.try_get("destination")?;
            let destination = destination
                .map(|text| {
                    let destination: TransferDestination = from_json(&text)?;
                    let relative = destination.relative.to_path_buf()?;
                    Ok::<_, LibraryError>(FileRef {
                        identity: written.map(|copy| copy.identity),
                        path: destination.root.to_path_buf()?.join(&relative),
                        tail: Some(relative),
                    })
                })
                .transpose()?;
            Ok(Write {
                op_id: row.try_get("op_id")?,
                running: row.try_get::<String, _>("state")? == "running",
                same_bytes: row.try_get("same_bytes")?,
                source: FileRef {
                    identity: Some(stored.fingerprint.identity),
                    tail: root.and_then(|root| path.strip_prefix(root).ok().map(Path::to_path_buf)),
                    path,
                },
                destination,
            })
        })
        .collect()
}

/// Every import item still landing (its digest may be unknown).
async fn landings(conn: &mut SqliteConnection, sha256: &str) -> Result<Vec<Landing>> {
    let rows = sqlx::query(
        "SELECT i.op_id, i.source_path, i.destination_path, l.path_key AS root, \
         i.sha256 IS ?1 AS same_bytes, \
         json_extract(i.detail, '$.evidence.fingerprint.identity') AS source_identity, \
         json_extract(i.detail, '$.written') AS written \
         FROM import_items i JOIN import_operations o ON o.id = i.op_id \
         LEFT JOIN locations l ON l.id = i.destination_location_id \
         WHERE COALESCE(json_extract(i.detail, '$.indexed'), 0) = 0 AND o.state <> 'settled' \
         AND i.phase IN ('pending', 'landed', 'copied', 'moved', 'source_kept')",
    )
    .bind(sha256)
    .fetch_all(&mut *conn)
    .await?;
    rows.iter()
        .map(|row| {
            let identity: Option<String> = row.try_get("source_identity")?;
            let written: Option<String> = row.try_get("written")?;
            let root: Option<Vec<u8>> = row.try_get("root")?;
            let destination: Option<Vec<u8>> = row.try_get("destination_path")?;
            let landed = match (root, destination) {
                (Some(root), Some(destination)) => {
                    let relative = path_from_key(&destination)?.to_path_buf()?;
                    Some(FileRef {
                        identity: written.as_deref().map(from_json).transpose()?,
                        path: path_from_key(&root)?.to_path_buf()?.join(&relative),
                        tail: Some(relative),
                    })
                }
                _ => None,
            };
            Ok(Landing {
                op_id: row.try_get("op_id")?,
                same_bytes: row.try_get("same_bytes")?,
                source: FileRef {
                    identity: identity.as_deref().map(from_json).transpose()?,
                    path: path_from_key(&row.try_get::<Vec<u8>, _>("source_path")?)?
                        .to_path_buf()?,
                    tail: None,
                },
                landed,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests;

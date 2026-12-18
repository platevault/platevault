//! The camera a master is registered on (LIB-FR-26, astro_plan-00yon).
//!
//! The store write takes a [`MasterCamera`], never an optional camera. Its one
//! variant without a camera carries a [`NoCameraRecord`], which only
//! [`prove`] can build: the field is private to this module, so no other code
//! can register a master with no camera without the proof that no record
//! names, or could name, a camera for the file.
//!
//! A camera is bound only through exact evidence: the asset an indexed import
//! landed, or a chain of settled writes whose every hop is the same stable
//! file identity (volume and file ID where the volume's IDs tell files apart).
//! A record that may name the file but cannot prove it (a path, a case
//! variant, a path below a reselected root, a volume without stable IDs)
//! refuses; it never binds and never leaves the master unbound. While any
//! operation on these bytes or on a record that may be this file has not
//! settled, adoption refuses: a hard link is the same bytes, so one inode
//! under several paths is one file for that wait.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use platevault_model::{
    FileIdentity, LibraryError, ReviewedSource, TransferDestination, WrittenCopy,
};
use sqlx::sqlite::SqliteConnection;
use sqlx::Row;
use uuid::Uuid;

use crate::storage::StoredIdentity;
use crate::{from_json, load_location, parse_uuid, path_from_key, scoped, Result};

/// The camera a master is stored on, bound to the reviewed file it was
/// proven for. Built only by [`prove`].
#[derive(Debug)]
pub(super) struct MasterCamera {
    camera: Camera,
    sha256: String,
    asset_id: Option<Uuid>,
}

#[derive(Debug)]
enum Camera {
    /// The camera its bytes were imported with, proven exactly.
    Confirmed(Uuid),
    /// No camera: the master matches by its header model.
    HeaderModel(NoCameraRecord),
}

/// Proof that no record names or could name a camera for the file.
#[derive(Debug)]
struct NoCameraRecord(());

impl MasterCamera {
    fn for_source(camera: Camera, source: &ReviewedSource) -> Self {
        Self { camera, sha256: source.sha256.clone(), asset_id: source.asset_id }
    }

    /// The `(camera_id, camera_basis)` columns of the store write of
    /// `source`; a proof made for another file is a defect.
    pub(super) fn columns(
        &self,
        source: &ReviewedSource,
    ) -> Result<(Option<String>, Option<&'static str>)> {
        if self.sha256 != source.sha256 || self.asset_id != source.asset_id {
            return Err(LibraryError::PersistenceFailure(
                "a master camera proven for another file".into(),
            ));
        }
        Ok(match &self.camera {
            Camera::Confirmed(camera) => (Some(camera.to_string()), Some("confirmed")),
            Camera::HeaderModel(NoCameraRecord(())) => (None, None),
        })
    }
}

/// Decide the camera of the file under review, or refuse with a typed
/// `SourceUnavailable` while an operation on it has not settled or its
/// records cannot prove which camera applies. Called inside the writer that
/// reviews, starts or registers, so no operation can start between this read
/// and the write. An offer or a stored process output names no asset and no
/// import record, so it has no camera.
pub(super) async fn prove(
    conn: &mut SqliteConnection,
    source: &ReviewedSource,
) -> Result<MasterCamera> {
    let refuse = |reason: String| {
        scoped(
            LibraryError::SourceUnavailable(reason),
            source.relative_path.clone(),
            source.asset_id,
        )
    };
    let (Some(asset_id), Some(location_id)) = (source.asset_id, source.location_id) else {
        return Ok(MasterCamera::for_source(Camera::HeaderModel(NoCameraRecord(())), source));
    };
    let archive: Option<String> = sqlx::query_scalar(
        "SELECT storage_operation_id FROM archive_moves \
         WHERE asset_id = ?1 AND outcome IS NULL LIMIT 1",
    )
    .bind(asset_id.to_string())
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(operation) = archive {
        return Err(refuse(in_flight(&format!("archive {operation}"))));
    }
    let location = load_location(conn, location_id).await?;
    let relative = source.relative_path.to_path_buf()?;
    let file = FileRef {
        identity: Some(source.fingerprint.identity.clone()),
        path: location.path.to_path_buf()?.join(&relative),
        tail: Some(relative),
    };
    let direct = direct_cameras(conn, asset_id, &source.sha256).await?;
    let writes = writes(conn, &source.sha256).await?;
    let landings = landings(conn, &source.sha256).await?;
    match decide(&file, &direct, &writes, &landings) {
        Decision::Bind(camera) => Ok(MasterCamera::for_source(Camera::Confirmed(camera), source)),
        Decision::Unbound => {
            Ok(MasterCamera::for_source(Camera::HeaderModel(NoCameraRecord(())), source))
        }
        Decision::Refuse(reason) => Err(refuse(reason)),
    }
}

fn in_flight(what: &str) -> String {
    format!("{what} is still relocating this master; adopt it once the operation settles")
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

    /// Proof that both records name one file: the same stable volume and
    /// file ID on both sides. A path is never proof: a reused path on a
    /// volume without stable IDs, a hard link or a case variant can all
    /// share one.
    fn is(&self, other: &Self) -> bool {
        match (self.stable(), other.stable()) {
            (Some(a), Some(b)) => a.is_recorded(b),
            _ => false,
        }
    }

    /// The records may name one file: [`Self::is`], a path that differs only
    /// in case, or where either side has no stable ID, the same path or the
    /// same path below a recorded root. Used only to wait or refuse. Stable
    /// IDs that differ at the same exact path are a replaced file.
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

/// One storage item (Move, Copy, Trash; Copy to Output, archives and Import
/// transfers run on one), as the files it names.
#[derive(Clone, Debug)]
pub(super) struct Write {
    pub(super) op_id: String,
    /// Its operation's state. Reviewed and Running have not settled; only a
    /// Running one may be moving any file with these bytes.
    pub(super) state: OpState,
    /// It wrote a copy of its source at its destination: a verified copy,
    /// outcome copied, moved or source kept, or a copy it installed and
    /// recorded before settling blocked or uncertain. A reviewed item, or one
    /// blocked before installing, only reserved its destination.
    pub(super) wrote: bool,
    /// It carried the reviewed file's bytes.
    pub(super) same_bytes: bool,
    pub(super) source: FileRef,
    /// The destination, by the identity of the copy it wrote once it has.
    pub(super) destination: Option<FileRef>,
}

/// The state of a storage operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum OpState {
    Reviewed,
    Running,
    Settled,
}

/// One import item, as the files it names.
#[derive(Clone, Debug)]
pub(super) struct Landing {
    pub(super) op_id: String,
    /// A transfer phase (pending, landed, copied, moved, source kept) that
    /// indexing has not recorded yet, of an import that has not settled.
    pub(super) in_flight: bool,
    /// The chosen camera, while it still exists.
    pub(super) camera: Option<Uuid>,
    pub(super) same_bytes: bool,
    pub(super) source: FileRef,
    /// The landed copy: its destination, by the identity it was written with.
    pub(super) landed: Option<FileRef>,
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum Decision {
    Bind(Uuid),
    Unbound,
    Refuse(String),
}

/// The state model of the report (slot-00yon-r4.md): an unsettled operation
/// on these bytes or on a file that may be this one refuses; the asset an
/// indexed import landed binds its camera; otherwise only a chain of settled
/// writes proven hop by hop by stable identity reaches an import's landed
/// copy, and any record that may be a hop or the landing without proof
/// refuses. Different cameras refuse. No record at all leaves it unbound.
pub(super) fn decide(
    file: &FileRef,
    direct: &BTreeSet<Uuid>,
    writes: &[Write],
    landings: &[Landing],
) -> Decision {
    for write in writes.iter().filter(|write| write.state != OpState::Settled) {
        let touches = write.source.touches(file)
            || write.destination.as_ref().is_some_and(|d| d.touches(file));
        if (write.state == OpState::Running && write.same_bytes) || touches {
            return Decision::Refuse(in_flight(&format!("storage operation {}", write.op_id)));
        }
    }
    for landing in landings.iter().filter(|landing| landing.in_flight) {
        let touches = landing.source.touches(file)
            || landing.landed.as_ref().is_some_and(|landed| landed.touches(file));
        if landing.same_bytes || touches {
            return Decision::Refuse(in_flight(&format!("import {}", landing.op_id)));
        }
    }
    let mut cameras = direct.clone();
    if cameras.is_empty() {
        let origins = match trace(file, writes) {
            Ok(origins) => origins,
            Err(reason) => return Decision::Refuse(reason),
        };
        for landing in landings {
            let (Some(camera), Some(landed)) = (landing.camera, &landing.landed) else { continue };
            for origin in &origins {
                if landed.is(origin) {
                    cameras.insert(camera);
                } else if landed.touches(origin) {
                    return Decision::Refuse(format!(
                        "import {} landed a file that may be this master or one it was copied \
                         from, and no stable file identity proves it",
                        landing.op_id
                    ));
                }
            }
        }
    }
    let mut each = cameras.iter();
    match (each.next(), each.next()) {
        (None, _) => Decision::Unbound,
        (Some(one), None) => Decision::Bind(*one),
        (Some(_), Some(_)) => {
            Decision::Refuse("the imports of this master chose different cameras".to_owned())
        }
    }
}

/// The file and every file it was copied from through settled writes, each
/// hop proven by stable identity. A write that may have written a file of the
/// chain but cannot prove it refuses.
fn trace(file: &FileRef, writes: &[Write]) -> std::result::Result<Vec<FileRef>, String> {
    let mut origins = vec![file.clone()];
    let mut next = 0;
    while let Some(target) = origins.get(next).cloned() {
        next += 1;
        for write in writes {
            let Some(destination) = &write.destination else { continue };
            if !destination.touches(&target) {
                continue;
            }
            if write.state != OpState::Settled {
                return Err(in_flight(&format!("storage operation {}", write.op_id)));
            }
            if !write.wrote {
                continue;
            }
            if !destination.is(&target) {
                return Err(format!(
                    "storage operation {} wrote a file that may be this master or one it was \
                     copied from, and no stable file identity proves it",
                    write.op_id
                ));
            }
            if !origins.iter().any(|seen| seen.is(&write.source)) {
                origins.push(write.source.clone());
            }
        }
    }
    Ok(origins)
}

/// The cameras the indexed imports of this asset chose, keyed by the asset
/// ID (a verified remap or a case-only rename keeps it), with the digest as
/// evidence.
async fn direct_cameras(
    conn: &mut SqliteConnection,
    asset_id: Uuid,
    sha256: &str,
) -> Result<BTreeSet<Uuid>> {
    let chosen: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT json_extract(i.detail, '$.camera.chosen') FROM import_items i \
         WHERE json_extract(i.detail, '$.indexedAsset') = ?1 AND i.sha256 = ?2 \
         AND json_extract(i.detail, '$.indexed') = 1 \
         AND json_extract(i.detail, '$.camera.chosen') IS NOT NULL \
         AND EXISTS (SELECT 1 FROM cameras c \
                     WHERE c.id = json_extract(i.detail, '$.camera.chosen'))",
    )
    .bind(asset_id.to_string())
    .bind(sha256)
    .fetch_all(&mut *conn)
    .await?;
    chosen.iter().map(|camera| parse_uuid(camera)).collect()
}

/// Every item of an unsettled storage operation, and every item that carried
/// these bytes.
async fn writes(conn: &mut SqliteConnection, sha256: &str) -> Result<Vec<Write>> {
    let rows = sqlx::query(
        "SELECT i.op_id, o.state, i.outcome, i.path, i.root, i.identity, i.destination, \
         i.written, i.sha256 IS ?1 AS same_bytes, \
         EXISTS (SELECT 1 FROM storage_verified_copies v \
                 WHERE v.op_id = i.op_id AND v.seq = i.seq) AS verified \
         FROM storage_items i \
         JOIN storage_operations o ON o.id = i.op_id \
         WHERE o.state <> 'settled' OR i.sha256 = ?1",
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
            let outcome: Option<String> = row.try_get("outcome")?;
            let state: String = row.try_get("state")?;
            let installed = destination.as_ref().is_some_and(|d| d.identity.is_some());
            Ok(Write {
                op_id: row.try_get("op_id")?,
                state: match state.as_str() {
                    "settled" => OpState::Settled,
                    "running" => OpState::Running,
                    _ => OpState::Reviewed,
                },
                wrote: installed
                    || row.try_get::<bool, _>("verified")?
                    || matches!(outcome.as_deref(), Some("copied" | "moved" | "source_kept")),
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

/// Every import item that carried these bytes, and every item still in a
/// transfer phase that indexing has not recorded (its digest may be unknown).
async fn landings(conn: &mut SqliteConnection, sha256: &str) -> Result<Vec<Landing>> {
    let rows = sqlx::query(
        "SELECT i.op_id, i.source_path, i.destination_path, l.path_key AS root, \
         i.sha256 IS ?1 AS same_bytes, \
         json_extract(i.detail, '$.evidence.fingerprint.identity') AS source_identity, \
         json_extract(i.detail, '$.written') AS written, \
         COALESCE(json_extract(i.detail, '$.indexed'), 0) = 1 AS indexed, \
         i.phase IN ('pending', 'landed', 'copied', 'moved', 'source_kept') \
         AND o.state <> 'settled' AS transfer, \
         CASE WHEN EXISTS (SELECT 1 FROM cameras c \
                           WHERE c.id = json_extract(i.detail, '$.camera.chosen')) \
              THEN json_extract(i.detail, '$.camera.chosen') END AS camera \
         FROM import_items i JOIN import_operations o ON o.id = i.op_id \
         LEFT JOIN locations l ON l.id = i.destination_location_id \
         WHERE i.sha256 = ?1 \
         OR (COALESCE(json_extract(i.detail, '$.indexed'), 0) = 0 AND o.state <> 'settled' \
             AND i.phase IN ('pending', 'landed', 'copied', 'moved', 'source_kept'))",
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
            let indexed: bool = row.try_get("indexed")?;
            let camera: Option<String> = row.try_get("camera")?;
            // A landing names a camera for a file once indexing recorded it, or
            // once it recorded the identity of the copy it wrote; an item that
            // never wrote (ready, duplicate, failed before landing) names none.
            let wrote = indexed || landed.as_ref().is_some_and(|l| l.identity.is_some());
            Ok(Landing {
                op_id: row.try_get("op_id")?,
                in_flight: !indexed && row.try_get::<bool, _>("transfer")?,
                camera: camera.filter(|_| wrote).as_deref().map(parse_uuid).transpose()?,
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

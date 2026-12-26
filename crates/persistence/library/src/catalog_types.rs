// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The catalog's public value types and the source-probe seam (moved from `lib.rs`).

use std::collections::BTreeSet;
use std::path::Path;

use platevault_model::{
    AssetReference, Availability, FileIdentity, LibraryError, Location, LocationRole, NativePath,
    ObservationFingerprint, ReferenceKind, VolumeKind,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::Result;

/// Actual writer-connection settings read back with `PRAGMA` after open.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WriterSettings {
    pub journal_mode: String,
    /// `SQLite` synchronous level; 2 is FULL.
    pub synchronous: i64,
    pub foreign_keys: bool,
    pub fullfsync: bool,
    pub checkpoint_fullfsync: bool,
}

impl WriterSettings {
    pub(crate) fn require_durable(&self) -> Result<()> {
        let platform = !cfg!(target_os = "macos") || (self.fullfsync && self.checkpoint_fullfsync);
        if self.journal_mode == "wal" && self.synchronous == 2 && self.foreign_keys && platform {
            Ok(())
        } else {
            Err(LibraryError::PersistenceFailure(format!(
                "writer durability settings were not applied: {self:?}"
            )))
        }
    }
}

/// Read-only access intent for a user-selected root; registration scans nothing.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocationRegistration {
    pub name: String,
    pub path: NativePath,
    pub role: LocationRole,
    /// Observed volume and root-folder identity of `path`.
    pub identity: FileIdentity,
    /// The kind of volume `path` is on, observed with its identity.
    pub volume_kind: VolumeKind,
}

/// Last recorded access failure of a location, kept until access is restored.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct LocationFailure {
    pub availability: Availability,
    pub reason: String,
    pub recorded_at: String,
}

/// References to one location's copies, read outside the catalog from the
/// features that hold asset ids (Projects, calibration records).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocationReferences {
    /// The location's assets the references were read for.
    pub assets: BTreeSet<Uuid>,
    pub references: Vec<AssetReference>,
    /// Reference kinds whose records were read.
    pub consulted: Vec<ReferenceKind>,
}

/// A path the catalog records in a location, as new-capture discovery reads
/// it ([`Catalog::location_recorded_paths`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordedPath {
    pub path: NativePath,
    /// For a Missing or Trashed record, whose file left the path, the size
    /// and modification time that file had when last observed: a file at the
    /// path is that file put back only while it still has them. Likewise for
    /// the path an archive move's record left while its original waits there
    /// to be retired. `None` for every other record, whose file the catalog
    /// holds there.
    pub vacated: Option<SizeAndTime>,
}

/// A file's size and modification time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SizeAndTime {
    pub size_bytes: u64,
    /// Signed nanoseconds since the Unix epoch.
    pub modified_ns: i128,
}

/// [`Catalog::location_recorded_paths`]: a location's assets, then the paths
/// the records of its unsettled archive moves left (`archive_moves_in_flight`).
pub const RECORDED_PATHS: &str =
    "SELECT path_key, availability IN ('missing', 'trashed') AS vacated, size_bytes, \
     modified_ns FROM assets WHERE location_id = ?1 \
     UNION ALL SELECT from_path, 1, json_extract(from_fingerprint, '$.sizeBytes'), \
     json_extract(from_fingerprint, '$.modifiedNs') FROM archive_moves \
     WHERE from_location_id = ?1 AND repointed_at IS NOT NULL AND outcome IS NULL";

/// Read-only source probing supplied by the inventory owner.
///
/// The catalog adds its own no-follow ancestor and open-handle checks below the
/// root and hashes the bytes itself; it never writes to sources.
///
/// A probe value may serve a whole run of reads, and every contained read
/// calls it three times (root, file, root). An implementation may reuse a
/// volume qualification across the run, but only while the entry it answers
/// for still natively reports the qualified volume: a swapped, reformatted or
/// remounted volume must be observed afresh, so the comparison with the
/// registered identity refuses it before a read or write is trusted.
pub trait SourceProbe: Send + Sync + 'static {
    /// No-follow fingerprint of a regular file, without a content digest.
    ///
    /// # Errors
    /// Source access errors; `InvalidInput` for directories, links and junctions.
    fn fingerprint(&self, path: &Path) -> Result<ObservationFingerprint>;
    /// No-follow revalidation of the location's registered volume and root folder.
    ///
    /// # Errors
    /// Source access errors or `IdentityConflict` when the root cannot be qualified.
    fn root_identity(&self, location: &Location) -> Result<FileIdentity>;
}

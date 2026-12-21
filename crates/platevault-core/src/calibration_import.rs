// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Import masters (spec 068 CAL-FR-13): master files the user picked with the
//! native dialog, read once each for a preview of their headers and how they
//! stand against the library (New, New version, Duplicate), and then, on
//! confirmation only, copied into a Calibration location under the adoption
//! custody rules. Previewing writes nothing.

use std::path::Path;

use persistence_library::{CameraChoice, ImportRead, ImportVerdict, Receiver, Receiving};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::calibration::Rules;
use crate::inventory::observe_root_identity;
use crate::library::{blocking, InventoryProbe, Library};
use crate::project_output::{header_from_prefix, read_hashed};
use crate::{
    AdoptionDestination, CalibrationRules, CaptureMetadata, EntryKind, InputKind, LibraryError,
    NativePath, Revision,
};

/// One picked file, and the camera the user named for it when the rigs hold
/// several of its model.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct MasterImportPick {
    pub path: NativePath,
    #[serde(default)]
    pub camera_id: Option<Uuid>,
}

/// Why a picked file is named and not imported.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum NotMasterReason {
    /// Neither a FITS nor an XISF file.
    NotAnImage,
    /// Its headers and name identify no calibration file.
    NotCalibration,
    /// A raw calibration frame, which Import masters does not take.
    RawFrame,
}

/// How one picked file stands.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum MasterImportStatus {
    New,
    NewVersion { master_id: Uuid },
    Duplicate { master_id: Uuid },
    NotMaster { reason: NotMasterReason },
    Unreadable { message: String },
}

/// One preview row: the headers read from the file and its match.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct MasterImportRow {
    pub path: NativePath,
    pub file_name: String,
    pub kind: Option<InputKind>,
    pub camera: Option<String>,
    pub gain: Option<f64>,
    pub offset: Option<i64>,
    pub set_temperature_c: Option<f64>,
    pub exposure_seconds: Option<f64>,
    pub status: MasterImportStatus,
    /// The cameras of the file's model, when the rigs hold two or more and
    /// none is chosen (LIB-FR-26); empty otherwise.
    pub choose_camera: Vec<CameraChoice>,
    /// The library sessions the file would serve (LIB-AC-41); empty for a
    /// file that is not imported or still needs its camera.
    pub receiving: MasterReceiving,
}

/// A library session a picked master is offered to, with the calibration
/// generation a Reassign checks.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct MasterReceiver {
    pub session_id: Uuid,
    pub generation: Revision,
    pub filter: Option<String>,
    /// The session's night, `YYYY-MM-DD`.
    pub night: Option<String>,
}

/// What importing one master does to the library's sessions: nothing changes
/// silently, so only the waiting sessions are pinned by matching, and the
/// other two lists are opt-ins the user ticks (LIB-FR-25, LIB-FR-29).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct MasterReceiving {
    /// "Used for: …": waiting sessions it will pin.
    pub used_for: Vec<MasterReceiver>,
    /// Waiting sessions it becomes the suggestion of (outside the window or
    /// with a caution): shown with Used for, never pinned.
    pub suggested_for: Vec<MasterReceiver>,
    /// "Also use for these sessions": sessions set to No it matches.
    pub also_use_for: Vec<MasterReceiver>,
    /// "Better for: …": pinned sessions it ranks strictly above.
    pub better_for: Vec<MasterReceiver>,
}

fn receivers(found: &[Receiver]) -> Vec<MasterReceiver> {
    found
        .iter()
        .map(|receiver| MasterReceiver {
            session_id: receiver.session_id,
            generation: receiver.generation,
            filter: receiver.filter.clone(),
            night: receiver.night.map(|night| night.to_string()),
        })
        .collect()
}

impl From<&Receiving> for MasterReceiving {
    fn from(found: &Receiving) -> Self {
        Self {
            used_for: receivers(&found.used_for),
            suggested_for: receivers(&found.suggested_for),
            also_use_for: receivers(&found.also_use_for),
            better_for: receivers(&found.better_for),
        }
    }
}

/// What confirming did with one picked file.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum MasterImportOutcome {
    /// Imported as a new library master.
    Imported { master_id: Uuid },
    /// Imported and added as a version of `of` (CAL-FR-14).
    ImportedVersion { master_id: Uuid, of: Uuid },
    /// Its bytes are already a library master's: skipped.
    SkippedDuplicate { master_id: Uuid },
    /// The rigs hold several cameras of its model and none was chosen: not imported.
    CameraNeeded,
    /// Not a master: named and not imported.
    NotImported { status: MasterImportStatus },
    /// The copy or the registration failed; the library names why.
    Failed { message: String },
    /// Refused: `PlateVault`'s own unregistered copy of an earlier import is at
    /// the destination (CAL-FR-07). `operation_id` names that adoption, for the
    /// reviewed Move to Trash; importing the file again then succeeds.
    OwnCopy { operation_id: Uuid },
}

impl MasterImportOutcome {
    /// What a failed import of one file shows: the own-copy refusal keeps the
    /// operation it names, any other error is its message.
    fn refused(error: &LibraryError) -> Self {
        match error {
            LibraryError::Context { error, .. } => Self::refused(error),
            LibraryError::OwnCopy { operation_id, .. } => {
                Self::OwnCopy { operation_id: *operation_id }
            }
            other => Self::Failed { message: other.to_string() },
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct MasterImportResult {
    pub path: NativePath,
    pub outcome: MasterImportOutcome,
    /// The imported master's revision, for the Reassign of a ticked session.
    #[serde(default)]
    pub master_revision: Option<Revision>,
}

/// A picked file read once.
struct Picked {
    read: ImportRead,
    file_name: String,
}

enum Read {
    Master(Box<Picked>),
    Row(Box<MasterImportRow>),
}

fn row(path: &NativePath, file_name: String, status: MasterImportStatus) -> MasterImportRow {
    MasterImportRow {
        path: path.clone(),
        file_name,
        kind: None,
        camera: None,
        gain: None,
        offset: None,
        set_temperature_c: None,
        exposure_seconds: None,
        status,
        choose_camera: Vec::new(),
        receiving: MasterReceiving::default(),
    }
}

fn describe(
    path: &NativePath,
    file_name: String,
    kind: InputKind,
    observed: &CaptureMetadata,
    status: MasterImportStatus,
) -> MasterImportRow {
    MasterImportRow {
        kind: Some(kind),
        camera: observed.camera.clone(),
        gain: observed.gain,
        offset: observed.offset,
        set_temperature_c: observed.set_temperature_c,
        exposure_seconds: observed.exposure_seconds,
        ..row(path, file_name, status)
    }
}

/// Read one picked file: no-follow, hashed once, its header classified from
/// the same bytes. A file that is no master is a row, not an error.
fn read_pick(pick: &MasterImportPick) -> Read {
    let file_name = pick
        .path
        .to_path_buf()
        .ok()
        .and_then(|path| path.file_name().map(|name| name.to_string_lossy().into_owned()))
        .unwrap_or_else(|| pick.path.display());
    let unreadable = |message: String| {
        Read::Row(Box::new(row(
            &pick.path,
            file_name.clone(),
            MasterImportStatus::Unreadable { message },
        )))
    };
    let not_master = |reason| {
        Read::Row(Box::new(row(
            &pick.path,
            file_name.clone(),
            MasterImportStatus::NotMaster { reason },
        )))
    };
    let Ok(path) = pick.path.to_path_buf() else {
        return unreadable("the path is not a native path".into());
    };
    let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
        return unreadable("the path names no file".into());
    };
    let relative = Path::new(name);
    let identity = match observe_root_identity(folder) {
        Ok(identity) => identity,
        Err(error) => return unreadable(error.to_string()),
    };
    let (evidence, prefix) = match read_hashed(folder, &path) {
        Ok(read) => read,
        Err(error) => return unreadable(error.to_string()),
    };
    let Some(sha256) = evidence.sha256.clone().filter(|_| evidence.kind == EntryKind::File) else {
        return unreadable("the path is not a regular file".into());
    };
    let Some(observed) = header_from_prefix(&path, &prefix) else {
        return not_master(NotMasterReason::NotAnImage);
    };
    let Some(classification) = Rules.classify(&observed, &NativePath::from_path(relative)) else {
        return not_master(NotMasterReason::NotCalibration);
    };
    if classification.master.is_none() {
        return Read::Row(Box::new(describe(
            &pick.path,
            file_name,
            classification.kind,
            &observed,
            MasterImportStatus::NotMaster { reason: NotMasterReason::RawFrame },
        )));
    }
    Read::Master(Box::new(Picked {
        read: ImportRead {
            folder: folder.to_path_buf(),
            folder_identity: identity,
            relative_path: NativePath::from_path(relative),
            fingerprint: evidence.fingerprint,
            sha256,
            classification,
            observed,
        },
        file_name,
    }))
}

fn status_of(verdict: &ImportVerdict) -> MasterImportStatus {
    match verdict {
        ImportVerdict::New => MasterImportStatus::New,
        ImportVerdict::NewVersion { master_id } => {
            MasterImportStatus::NewVersion { master_id: *master_id }
        }
        ImportVerdict::Duplicate { master_id } => {
            MasterImportStatus::Duplicate { master_id: *master_id }
        }
    }
}

impl Library {
    /// Preview the picked files (CAL-FR-13): each file's kind, camera, gain,
    /// offset, temperature and exposure from its headers, and its match
    /// against the library. Read-only: nothing is written or imported.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read; `InvalidInput`
    /// for a chosen camera no rig holds.
    pub async fn calibration_import_masters_preview(
        &self,
        picks: Vec<MasterImportPick>,
    ) -> Result<Vec<MasterImportRow>, LibraryError> {
        let mut rows = Vec::with_capacity(picks.len());
        for pick in picks {
            let owned = pick.clone();
            let read = blocking(move || Ok(read_pick(&owned))).await?;
            rows.push(match read {
                Read::Row(row) => *row,
                Read::Master(picked) => {
                    let sha256 = picked.read.sha256.clone();
                    let chosen = match pick.camera_id {
                        Some(camera) => Some(camera),
                        None => self.catalog().camera_chosen_for(&sha256).await?,
                    };
                    let matched = self.catalog().match_import(&picked.read, chosen).await?;
                    // A Duplicate imports nothing, and a file waiting for its
                    // camera has no camera to match by.
                    let receiving = if matches!(matched.verdict, ImportVerdict::Duplicate { .. })
                        || !matched.choose_camera.is_empty()
                    {
                        MasterReceiving::default()
                    } else {
                        let found = self
                            .catalog()
                            .preview_master_receiving(&Rules, &picked.read, chosen)
                            .await?;
                        MasterReceiving::from(&found)
                    };
                    MasterImportRow {
                        choose_camera: matched.choose_camera,
                        receiving,
                        ..describe(
                            &pick.path,
                            picked.file_name,
                            picked.read.classification.kind,
                            &picked.read.observed,
                            status_of(&matched.verdict),
                        )
                    }
                }
            });
        }
        Ok(rows)
    }

    /// Confirm an import: each picked file is read again, matched again and
    /// imported into the Calibration location `location_id` under its file
    /// name, by the same review and confirmation as any adoption. A Duplicate
    /// is skipped, a file that is no master or still needs its camera is
    /// named and not imported, and a New version is added to its master
    /// (CAL-FR-14). One file failing leaves the others to run.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn calibration_import_masters_confirm(
        &self,
        location_id: Uuid,
        picks: Vec<MasterImportPick>,
    ) -> Result<Vec<MasterImportResult>, LibraryError> {
        let mut results = Vec::with_capacity(picks.len());
        for pick in picks {
            let path = pick.path.clone();
            let outcome = match self.import_one(location_id, &pick).await {
                Ok(outcome) => outcome,
                Err(error) => MasterImportOutcome::refused(&error),
            };
            let imported = match &outcome {
                MasterImportOutcome::Imported { master_id }
                | MasterImportOutcome::ImportedVersion { master_id, .. } => Some(*master_id),
                _ => None,
            };
            // The revision a Reassign of the new master names.
            let master_revision = match imported {
                Some(id) => self
                    .catalog()
                    .library_masters()
                    .await?
                    .into_iter()
                    .find(|master| master.id == id)
                    .map(|master| master.revision),
                None => None,
            };
            results.push(MasterImportResult { path, outcome, master_revision });
        }
        Ok(results)
    }

    async fn import_one(
        &self,
        location_id: Uuid,
        pick: &MasterImportPick,
    ) -> Result<MasterImportOutcome, LibraryError> {
        let owned = pick.clone();
        let picked = match blocking(move || Ok(read_pick(&owned))).await? {
            Read::Row(row) => return Ok(MasterImportOutcome::NotImported { status: row.status }),
            Read::Master(picked) => picked,
        };
        let sha256 = picked.read.sha256.clone();
        let chosen = match pick.camera_id {
            Some(camera) => Some(camera),
            None => self.catalog().camera_chosen_for(&sha256).await?,
        };
        let matched = self.catalog().match_import(&picked.read, chosen).await?;
        let of = match matched.verdict {
            ImportVerdict::Duplicate { master_id } => {
                return Ok(MasterImportOutcome::SkippedDuplicate { master_id });
            }
            ImportVerdict::NewVersion { master_id } => Some(master_id),
            ImportVerdict::New => None,
        };
        if !matched.choose_camera.is_empty() {
            return Ok(MasterImportOutcome::CameraNeeded);
        }
        if let Some(camera) = pick.camera_id {
            self.catalog().choose_import_camera(&sha256, camera).await?;
        }
        let destination =
            AdoptionDestination { location_id, relative_path: picked.read.relative_path.clone() };
        let review = self
            .catalog()
            .review_import_adoption(&picked.read, &destination, InventoryProbe::default())
            .await?;
        let operation = self.calibration_adopt(review.id, review.revision).await?;
        let Some(master_id) = operation.master_id else {
            return Ok(MasterImportOutcome::Failed {
                message: operation.error.map_or_else(
                    || "the copy did not complete".to_owned(),
                    |error| format!("{:?}", error.code),
                ),
            });
        };
        Ok(match of {
            Some(of) => {
                self.add_master_version(of, master_id).await?;
                MasterImportOutcome::ImportedVersion { master_id, of }
            }
            None => MasterImportOutcome::Imported { master_id },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_own_copy_refusal_keeps_its_operation_through_the_scope() {
        let operation_id = Uuid::from_u128(7);
        let refused = LibraryError::Context {
            error: Box::new(LibraryError::OwnCopy { operation_id, detail: "x".into() }),
            scope: None,
            identity: None,
        };
        assert_eq!(
            MasterImportOutcome::refused(&refused),
            MasterImportOutcome::OwnCopy { operation_id }
        );
        let other = LibraryError::InvalidInput("no".into());
        assert!(matches!(MasterImportOutcome::refused(&other), MasterImportOutcome::Failed { .. }));
    }
}

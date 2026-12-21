// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! How a picked master file stands against the library (CAL-FR-13): New, a
//! New version of a library master, or a Duplicate of bytes it holds. Read
//! only: nothing is written before the user confirms.

use std::collections::BTreeSet;

use platevault_model::{
    master_version_mismatch, AdoptedMaster, CalibrationRules, Camera, CameraResolution,
    CaptureEvidence, InputKind, InputRef, LibraryError, MasterOrigin, MasterProvenance,
    MatchCamera, PinnedFile, ReviewedSource, SessionInput,
};
use serde::{Deserialize, Serialize};
use sqlx::Connection;
use uuid::Uuid;

use super::adoption::camera::{camera_for, CameraFor};
use super::sessions::{header_date, header_instant, master_camera, DraftInput, Receiving};
use super::{load_masters, CameraChoice, ImportRead};
use crate::rigs::cameras::load_cameras;
use crate::{Catalog, Result};

/// The library's answer for one picked file.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case", rename_all_fields = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum ImportVerdict {
    /// No library master has these bytes or these settings.
    New,
    /// Its kind, camera and settings match the library master `master_id`.
    NewVersion { master_id: Uuid },
    /// Its bytes are the library master `master_id`'s (provisional copy).
    Duplicate { master_id: Uuid },
}

/// A verdict, and the cameras of the file's model the user must pick from
/// when the rigs hold two or more and none is chosen (LIB-FR-26).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ImportMatch {
    pub verdict: ImportVerdict,
    pub choose_camera: Vec<CameraChoice>,
}

impl Catalog {
    /// Match one read file against the library masters. `chosen` is the
    /// camera the user named for it, when the rigs hold several of its model.
    /// A flat never asks for a camera (CAL-FR-04).
    ///
    /// # Errors
    /// `InvalidInput` for a chosen camera no rig holds; `PersistenceFailure`.
    pub async fn match_import(
        &self,
        read: &ImportRead,
        chosen: Option<Uuid>,
    ) -> Result<ImportMatch> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let masters = load_masters(&mut snapshot).await?;
        let cameras = load_cameras(&mut snapshot).await?;
        if let Some(camera) = chosen.filter(|id| cameras.iter().all(|known| known.id != *id)) {
            return Err(LibraryError::InvalidInput(format!("camera {camera} is in no rig")));
        }
        if let Some(same) = masters
            .iter()
            .find(|master| master.fingerprint.content_sha256.as_deref() == Some(&read.sha256))
        {
            snapshot.rollback().await?;
            return Ok(ImportMatch {
                verdict: ImportVerdict::Duplicate { master_id: same.id },
                choose_camera: Vec::new(),
            });
        }
        let model = read.observed.camera.as_deref();
        let resolution = model.map(|model| Camera::resolve_model(&cameras, model));
        let own = match (chosen, &resolution) {
            (Some(camera_id), _) => MatchCamera::Known { camera_id },
            (None, Some(CameraResolution::Model { camera_id })) => {
                MatchCamera::Known { camera_id: *camera_id }
            }
            (None, Some(CameraResolution::Choose { .. })) => MatchCamera::Ambiguous,
            (None, _) => MatchCamera::Unlinked,
        };
        let choose_camera = match (&resolution, chosen, read.classification.kind) {
            (Some(CameraResolution::Choose { camera_ids }), None, kind)
                if kind != InputKind::Flat =>
            {
                camera_ids
                    .iter()
                    .filter_map(|id| cameras.iter().find(|camera| camera.id == *id))
                    .map(|camera| CameraChoice {
                        camera_id: camera.id,
                        name: camera.alias.clone().unwrap_or_else(|| camera.model.clone()),
                    })
                    .collect()
            }
            _ => Vec::new(),
        };
        let candidate = candidate(read);
        let dated = |master: &AdoptedMaster| {
            header_date(master.observed.date_obs.as_deref())
                .or_else(|| header_date(master.observed.date_local.as_deref()))
                .is_some()
        };
        let mut verdict = ImportVerdict::New;
        if dated(&candidate) && own != MatchCamera::Ambiguous {
            for record in
                masters.iter().filter(|master| master.version_of.is_none() && !master.hidden)
            {
                if master_version_mismatch(record, &candidate).is_some() || !dated(record) {
                    continue;
                }
                let theirs = master_camera(&mut snapshot, record.id, &cameras).await?;
                if theirs == own {
                    verdict = ImportVerdict::NewVersion { master_id: record.id };
                    break;
                }
            }
        }
        snapshot.rollback().await?;
        Ok(ImportMatch { verdict, choose_camera })
    }

    /// The library sessions a picked master would serve (LIB-FR-25, LIB-FR-29):
    /// the waiting ones it pins or is suggested to, the ones set to No it
    /// could be opted into, and the pinned ones it outranks. Read-only.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable or corrupt catalog.
    pub async fn preview_master_receiving<R: CalibrationRules + ?Sized>(
        &self,
        rules: &R,
        read: &ImportRead,
        chosen: Option<Uuid>,
    ) -> Result<Receiving> {
        let master = candidate(read);
        let observed = &master.observed;
        let input = SessionInput {
            input: InputRef::Master {
                master_id: Uuid::new_v5(&Uuid::NAMESPACE_OID, read.sha256.as_bytes()),
                revision: 0,
            },
            kind: master.kind,
            capture: CaptureEvidence::from_metadata(observed, &BTreeSet::new(), None, None),
            captured: header_date(observed.date_obs.as_deref())
                .or_else(|| header_date(observed.date_local.as_deref())),
            captured_at: header_instant(observed.date_obs.as_deref()),
            camera: MatchCamera::Unlinked,
            rig_version_id: None,
            rotator_deg: vec![observed.mechanical_rotation_deg],
            files: vec![PinnedFile {
                asset_id: None,
                sha256: read.sha256.clone(),
                fingerprint: read.fingerprint.clone(),
            }],
            available: true,
        };
        let draft =
            DraftInput { input, camera_model: observed.camera.clone(), camera_choice: chosen };
        let mut preview = self.preview_calibration(rules, &[], &[draft]).await?;
        Ok(preview.receiving.pop().unwrap_or_default())
    }

    /// The camera the records of `sha256` already chose, if one did: an
    /// import of bytes the library handled needs no question.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn camera_chosen_for(&self, sha256: &str) -> Result<Option<Uuid>> {
        let mut conn = self.reader().await?;
        Ok(match camera_for(&mut conn, sha256).await? {
            CameraFor::Chosen(camera) => Some(camera),
            CameraFor::Conflict | CameraFor::None => None,
        })
    }
}

/// The read file as the master it would become, for the settings comparison.
fn candidate(read: &ImportRead) -> AdoptedMaster {
    let source = ReviewedSource {
        asset_id: None,
        location_id: None,
        offer: None,
        import: None,
        relative_path: read.relative_path.clone(),
        fingerprint: read.fingerprint.clone(),
        sha256: read.sha256.clone(),
    };
    AdoptedMaster {
        id: Uuid::nil(),
        revision: 1,
        kind: read.classification.kind,
        location_id: Uuid::nil(),
        relative_path: read.relative_path.clone(),
        fingerprint: read.fingerprint.clone(),
        classification: read.classification.clone(),
        observed: read.observed.clone(),
        provenance: MasterProvenance {
            review_id: Uuid::nil(),
            source,
            origin: MasterOrigin::Import {
                folder: read.relative_path.clone(),
                relative_path: read.relative_path.clone(),
            },
            adopted_at: String::new(),
            tool_output: None,
        },
        asset_id: None,
        hidden: false,
        version_of: None,
    }
}

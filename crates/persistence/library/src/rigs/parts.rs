// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! A rig is made of saved parts (rc.4 F-20): a rig save names its camera,
//! telescope and reducer by id, and the catalog answers with the records or
//! refuses. Rigs saved before that hold names no record has; they are listed,
//! never rewritten or given records.

use platevault_model::{Camera, LibraryError, Telescope, UnlinkedRig};
use uuid::Uuid;

use crate::{Catalog, Result};

impl Catalog {
    /// The camera and telescope records a save of rig `rig_id` names, with
    /// the reducer's existence checked. `update` says the rig may exist.
    ///
    /// # Errors
    /// `NotFound` for an unknown camera, telescope or reducer id.
    /// `InvalidInput` naming `cameraId` or `telescopeId` for an update that
    /// names none while the saved rig holds a camera or telescope name that
    /// no record has: saving would erase the only copy of that name, so the
    /// caller picks a saved part instead.
    pub async fn rig_parts(
        &self,
        rig_id: Uuid,
        update: bool,
        camera_id: Option<Uuid>,
        telescope_id: Option<Uuid>,
        reducer_id: Option<Uuid>,
    ) -> Result<(Option<Camera>, Option<Telescope>)> {
        let cameras = self.cameras().await?;
        let telescopes = self.telescopes().await?;
        let camera = camera_id
            .map(|id| {
                cameras
                    .iter()
                    .find(|camera| camera.id == id)
                    .cloned()
                    .ok_or_else(|| LibraryError::NotFound(format!("camera {id}")))
            })
            .transpose()?;
        let telescope = telescope_id
            .map(|id| {
                telescopes
                    .iter()
                    .find(|telescope| telescope.id == id)
                    .cloned()
                    .ok_or_else(|| LibraryError::NotFound(format!("telescope {id}")))
            })
            .transpose()?;
        if let Some(id) = reducer_id {
            if !self.reducers().await?.iter().any(|reducer| reducer.id == id) {
                return Err(LibraryError::NotFound(format!("reducer {id}")));
            }
        }
        if update && (camera_id.is_none() || telescope_id.is_none()) {
            let stored = match self.equipment(rig_id).await {
                Ok(stored) => Some(stored),
                Err(LibraryError::NotFound(_)) => None,
                Err(error) => return Err(error),
            };
            if let Some(flag) =
                stored.and_then(|stored| UnlinkedRig::of(&stored, &cameras, &telescopes))
            {
                let refused = match (&flag.camera, &flag.telescope) {
                    (Some(name), _) if camera_id.is_none() => Some(("cameraId", name)),
                    (_, Some(name)) if telescope_id.is_none() => Some(("telescopeId", name)),
                    _ => None,
                };
                if let Some((field, name)) = refused {
                    return Err(LibraryError::invalid_field(
                        field,
                        format!(
                            "rig {rig_id} was saved with {name:?}, which is no saved record: \
                             pick a saved one"
                        ),
                    ));
                }
            }
        }
        Ok((camera, telescope))
    }

    /// Rigs whose saved camera or telescope name matches no record, by rig
    /// name. Reads only.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn unlinked_rigs(&self) -> Result<Vec<UnlinkedRig>> {
        let cameras = self.cameras().await?;
        let telescopes = self.telescopes().await?;
        Ok(self
            .list_equipment()
            .await?
            .iter()
            .filter_map(|rig| UnlinkedRig::of(rig, &cameras, &telescopes))
            .collect())
    }
}

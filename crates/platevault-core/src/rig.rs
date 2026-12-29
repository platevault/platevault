// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Rigs (spec 072 PLAN-EQ-FR-01..06, LIB-FR-05 unknown filter part): the bands
//! a rig captures, its field of view, and the FILTER values its confirmed
//! sessions carry that no filter on its list matches.

use std::collections::BTreeSet;

use persistence_library::ReadSnapshot;
use uuid::Uuid;

use crate::library::Library;
use crate::{
    Band, Camera, ColorKind, Equipment, FieldOfView, FilterAliases, FilterRecord, FilterRecordEdit,
    FilterRemoval, LibraryError, OpticsSignature, Reducer, Revision, Rig, RigFilter,
    RigFilterValue, RigFilterValues, RigFilters, RigHiddenFilter,
};

/// Bands a rig captures: R, G and B without a filter on an OSC camera, plus
/// every band each listed filter passes, in [`Band`] order. A mono or unknown
/// camera captures only what its filters pass.
#[must_use]
pub fn rig_bands(color_kind: Option<ColorKind>, filters: &[RigFilter]) -> Vec<Band> {
    let mut bands: BTreeSet<Band> =
        filters.iter().flat_map(|filter| filter.bands.iter().copied()).collect();
    if color_kind == Some(ColorKind::Osc) {
        bands.extend([Band::R, Band::G, Band::B]);
    }
    bands.into_iter().collect()
}

/// Field of view from the camera's sensor size and pixel size and the rig's
/// focal length; `None` when any of them is unknown.
#[must_use]
pub fn field_of_view(equipment: &Equipment) -> Option<FieldOfView> {
    Some(sensor_field(
        equipment.focal_length_mm?,
        equipment.pixel_size_um?,
        (equipment.sensor_width_px?, equipment.sensor_height_px?),
    ))
}

/// Field of view of a rig version's optics (PLAN-EQ-FR-05, PRJ-FR-31): the
/// camera's sensor size and pixel size at the effective focal length, the
/// telescope's as the version saved it times the factor of the reducer it
/// selects. `None` when any of them is unknown, including a reducer the
/// version names that is not among `reducer`.
#[must_use]
pub fn rig_field_of_view(
    optics: &OpticsSignature,
    camera: Option<&Camera>,
    reducer: Option<&Reducer>,
) -> Option<FieldOfView> {
    let telescope_mm: f64 = optics.focal_length_mm.as_deref()?.parse().ok()?;
    let factor = match optics.reducer_id {
        None => 1.0,
        Some(id) => reducer.filter(|reducer| reducer.id == id)?.factor,
    };
    let camera = camera?;
    Some(sensor_field(
        telescope_mm * factor,
        camera.pixel_size_um?,
        (camera.sensor_width_px?, camera.sensor_height_px?),
    ))
}

fn sensor_field(focal_mm: f64, pixel_um: f64, sensor_px: (u32, u32)) -> FieldOfView {
    let pitch_mm = pixel_um / 1000.0;
    let angle = |pixels: u32| sessions::fov_angle_deg(f64::from(pixels) * pitch_mm, focal_mm);
    FieldOfView { width_deg: angle(sensor_px.0), height_deg: angle(sensor_px.1) }
}

/// A rig's latest version's optics with the camera and reducer it names.
type CurrentOptics = (OpticsSignature, Option<Camera>, Option<Reducer>);

/// A rig's field of view (PLAN-EQ-FR-05): with a version, the telescope's
/// focal length (the version's, else the equipment record's) times the factor
/// of the reducer it selects, on the camera's sensor when the camera record
/// holds it all and else the equipment record's. `None` when a reducer the
/// version names is gone, or any value is unknown. Without a version, the
/// equipment record alone.
fn current_field(equipment: &Equipment, optics: Option<&CurrentOptics>) -> Option<FieldOfView> {
    let Some((signature, camera, reducer)) = optics else {
        return field_of_view(equipment);
    };
    let factor = match signature.reducer_id {
        None => 1.0,
        Some(id) => reducer.as_ref().filter(|reducer| reducer.id == id)?.factor,
    };
    let telescope_mm = match signature.focal_length_mm.as_deref() {
        Some(text) => text.parse().ok()?,
        None => equipment.focal_length_mm?,
    };
    let sensor = camera
        .as_ref()
        .and_then(|c| Some((c.pixel_size_um?, (c.sensor_width_px?, c.sensor_height_px?))))
        .or_else(|| {
            Some((
                equipment.pixel_size_um?,
                (equipment.sensor_width_px?, equipment.sensor_height_px?),
            ))
        })?;
    Some(sensor_field(telescope_mm * factor, sensor.0, sensor.1))
}

fn rig_with(equipment: Equipment, filters: RigFilters, optics: Option<&CurrentOptics>) -> Rig {
    Rig {
        bands: rig_bands(equipment.color_kind, &filters.filters),
        field_of_view: current_field(&equipment, optics),
        equipment,
        filters,
    }
}

/// A rig from its record alone: its field of view is the equipment record's,
/// with no reducer (a reply recorded inside a write has no version to read).
fn rig(equipment: Equipment, filters: RigFilters) -> Rig {
    rig_with(equipment, filters, None)
}

/// [`Library::rig`] read in `snapshot`.
pub(crate) async fn rig_in(snapshot: &mut ReadSnapshot, id: Uuid) -> Result<Rig, LibraryError> {
    let (equipment, filters) = snapshot.rig(id).await?;
    let optics = snapshot.current_rig_optics(id).await?;
    Ok(rig_with(equipment, filters, optics.as_ref()))
}

impl Library {
    /// A rig with its filter list, captured bands and field of view.
    ///
    /// # Errors
    /// `NotFound` for unknown equipment.
    pub async fn rig(&self, equipment_id: Uuid) -> Result<Rig, LibraryError> {
        let equipment = self.catalog().equipment(equipment_id).await?;
        let filters = self.catalog().rig_filters(equipment_id).await?;
        let optics = self.catalog().current_rig_optics(equipment_id).await?;
        Ok(rig_with(equipment, filters, optics.as_ref()))
    }

    /// Every saved rig as [`Self::rig`] reads one, by name, from one catalog
    /// snapshot.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn rigs(&self) -> Result<Vec<Rig>, LibraryError> {
        let listed = self.catalog().rigs_with_filters().await?;
        let mut rigs = Vec::with_capacity(listed.len());
        for (equipment, filters) in listed {
            let optics = self.catalog().current_rig_optics(equipment.id).await?;
            rigs.push(rig_with(equipment, filters, optics.as_ref()));
        }
        Ok(rigs)
    }

    /// Replace a rig's filter list; only that rig's list changes. A failed save
    /// leaves the last saved list in effect, and retrying the same list with the
    /// same `expected_revision` saves it.
    ///
    /// # Errors
    /// `InvalidInput`, `NotFound` or `Conflict` as for
    /// [`persistence_library::Catalog::save_rig_filters`], or a
    /// `PersistenceFailure` the caller may retry.
    pub async fn save_rig_filters(
        &self,
        equipment_id: Uuid,
        filters: &[RigFilter],
        expected_revision: Revision,
    ) -> Result<Rig, LibraryError> {
        let filters =
            self.catalog().save_rig_filters(equipment_id, filters, expected_revision).await?;
        let equipment = self.catalog().equipment(equipment_id).await?;
        let optics = self.catalog().current_rig_optics(equipment_id).await?;
        Ok(rig_with(equipment, filters, optics.as_ref()))
    }

    /// Save edits of the list's filter records with the list, in one
    /// transaction: any refusal saves no record and no rig's list. Only the
    /// filters `created` names may create a record.
    ///
    /// # Errors
    /// As for [`persistence_library::Catalog::save_rig_filters_editing`].
    pub async fn save_rig_filters_editing(
        &self,
        equipment_id: Uuid,
        filters: &[RigFilter],
        expected_revision: Revision,
        edits: &[FilterRecordEdit],
        created: &[Uuid],
    ) -> Result<Rig, LibraryError> {
        let filters = self
            .catalog()
            .save_rig_filters_editing(equipment_id, filters, expected_revision, edits, created)
            .await?;
        let equipment = self.catalog().equipment(equipment_id).await?;
        let optics = self.catalog().current_rig_optics(equipment_id).await?;
        Ok(rig_with(equipment, filters, optics.as_ref()))
    }

    /// [`Self::save_rig_filters_editing`] as one user submit: a `submission`
    /// that already committed returns the whole `Rig` it answered, recorded
    /// in the same transaction, and writes nothing, even after the rig was
    /// renamed or deleted since.
    ///
    /// # Errors
    /// As for [`persistence_library::Catalog::save_rig_filters_editing_as`].
    #[allow(clippy::too_many_arguments)]
    pub async fn save_rig_filters_editing_as(
        &self,
        equipment_id: Uuid,
        filters: &[RigFilter],
        expected_revision: Revision,
        edits: &[FilterRecordEdit],
        removed: &[FilterRemoval],
        created: &[Uuid],
        submission: Option<&persistence_library::Submission>,
    ) -> Result<Rig, LibraryError> {
        self.catalog()
            .save_rig_filters_replying_as(
                equipment_id,
                filters,
                expected_revision,
                edits,
                removed,
                created,
                submission,
                rig,
            )
            .await
    }

    /// FILTER values on sessions confirmed to a rig that no filter on that rig
    /// matches, for one rig or every rig, each naming its sessions. A rig with
    /// no unknown value is left out; a session whose rig is not confirmed never
    /// contributes.
    ///
    /// # Errors
    /// `NotFound` for an unknown `equipment_id`; persistence failures.
    pub async fn rig_unknown_filters(
        &self,
        equipment_id: Option<Uuid>,
    ) -> Result<Vec<RigFilterValues>, LibraryError> {
        if let Some(id) = equipment_id {
            self.catalog().equipment(id).await?;
        }
        let aliases = self.catalog().filter_aliases().await?;
        let mut unknown = Vec::new();
        for mut observed in self.catalog().rig_filter_values(equipment_id).await? {
            let listed = self.catalog().rig_filters(observed.equipment_id).await?.filters;
            observed.values.retain(|seen| {
                !listed.iter().any(|filter| filter.matches_in(&aliases, &seen.value))
            });
            if !observed.values.is_empty() {
                unknown.push(observed);
            }
        }
        Ok(unknown)
    }

    /// FILTER values seen on confirmed sessions that no configured filter
    /// claims: not a built-in filter or one of its aliases, and not a filter
    /// record's name or FILTER value. Each value is listed once, with every
    /// session that carries it (F-33).
    ///
    /// # Errors
    /// Persistence failures.
    pub async fn unmapped_filter_values(&self) -> Result<Vec<RigFilterValue>, LibraryError> {
        let aliases = self.catalog().filter_aliases().await?;
        let records = self.catalog().filter_records().await?;
        let observed = self.catalog().rig_filter_values(None).await?;
        Ok(unmapped_values(&aliases, &records, observed))
    }

    /// FILTER values a rig's Not now hid from Settings → Equipment, every rig.
    /// A hidden value stays unknown on its sessions.
    ///
    /// # Errors
    /// Persistence failures.
    pub async fn rig_hidden_filters(&self) -> Result<Vec<RigHiddenFilter>, LibraryError> {
        self.catalog().rig_hidden_filters().await
    }

    /// Not now (`hidden`) or Show for one FILTER value on a rig. Writes no
    /// filter list, session or observation.
    ///
    /// # Errors
    /// `InvalidInput` for an empty value; `NotFound` for an unknown rig.
    /// Returns whether the write changed anything.
    pub async fn set_rig_filter_hidden(
        &self,
        equipment_id: Uuid,
        value: &str,
        hidden: bool,
    ) -> Result<(), LibraryError> {
        self.catalog().set_rig_filter_hidden(equipment_id, value, hidden).await
    }

    /// Not now or Show for several FILTER values on a rig in one transaction,
    /// all or none; answers the Undo (063 FR-029), `None` when nothing changed.
    /// A rig's hidden values are one entity: any later hide or show refuses it.
    ///
    /// # Errors
    /// As [`Self::set_rig_filter_hidden`].
    pub async fn set_rig_filters_hidden(
        &self,
        equipment_id: Uuid,
        values: &[String],
        hidden: bool,
    ) -> Result<Option<crate::UndoToken>, LibraryError> {
        let undo = self.catalog().set_rig_filters_hidden(equipment_id, values, hidden).await?;
        Ok(self.issue(undo))
    }
}

/// The observed FILTER values no built-in filter, alias or record claims, each
/// value once (by comparison) at its first spelling, with all its sessions.
fn unmapped_values(
    aliases: &FilterAliases,
    records: &[FilterRecord],
    observed: Vec<RigFilterValues>,
) -> Vec<RigFilterValue> {
    let mut unmapped: Vec<RigFilterValue> = Vec::new();
    for seen in observed.into_iter().flat_map(|rig| rig.values) {
        if aliases.built_in(&seen.value).is_some()
            || records.iter().any(|r| r.as_rig_filter().matches_in(aliases, &seen.value))
            || records.iter().any(|r| aliases.same(&r.name, &seen.value))
        {
            continue;
        }
        match unmapped.iter_mut().find(|known| aliases.same(&known.value, &seen.value)) {
            Some(known) => {
                for id in seen.session_ids {
                    if !known.session_ids.contains(&id) {
                        known.session_ids.push(id);
                    }
                }
            }
            None => unmapped.push(seen),
        }
    }
    unmapped
}

#[cfg(test)]
mod unmapped_tests {
    use super::*;

    fn seen(value: &str) -> RigFilterValues {
        RigFilterValues {
            equipment_id: Uuid::new_v4(),
            rig_name: "Rig".into(),
            values: vec![RigFilterValue { value: value.into(), session_ids: vec![Uuid::new_v4()] }],
        }
    }

    #[test]
    fn only_values_no_configured_filter_claims_are_unmapped() {
        let own = FilterRecord {
            curve_override: false,
            passbands: platevault_model::passband::legacy_passbands(&[Band::L]),
            id: Uuid::new_v4(),
            name: "Hb".into(),
            match_values: vec!["Hbeta".into()],
            bands: vec![Band::L],
            revision: 1,
        };
        let aliases = FilterAliases::new([("Lumi 2", "L")]);
        let observed = ["LUM", "Lumi 2", "Hbeta", "hb", "Dual XYZ", "dual xyz", "Mystery"]
            .map(seen)
            .into_iter()
            .collect();
        let values: Vec<_> = unmapped_values(&aliases, &[own], observed)
            .into_iter()
            .map(|v| (v.value, v.session_ids.len()))
            .collect();
        assert_eq!(values, [("Dual XYZ".to_owned(), 2), ("Mystery".to_owned(), 1)]);
    }
}

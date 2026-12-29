// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Rigs (spec 072 PLAN-EQ-FR-01, -04, -06, -07, -08): each saved equipment
//! row's list of filters, replaced whole in one writer transaction, and the
//! FILTER values observed on the sessions confirmed to each rig. A list
//! selects filter records, so one filter serves several rigs. Physical
//! cameras and calibration camera links live in [`cameras`]; telescope,
//! reducer and filter records in `records`; rig versions and the version
//! each session recorded in [`versions`]; listing every rig and deleting an
//! unused rig, camera or record in `inventory`. Their connection-level
//! functions run inside other units' transactions.

pub mod aliases;
pub mod cameras;
mod hidden;
mod inventory;
mod parts;
mod records;
pub mod versions;

pub use records::refuse_deleted;

use platevault_model::{
    normalize_rig_filters, Equipment, FilterRecord, FilterRecordEdit, FilterRemoval, LibraryError,
    OpticsSignature, Revision, RigFilter, RigFilterValue, RigFilterValues, RigFilters,
};
use sqlx::sqlite::SqliteConnection;
use sqlx::{Connection, Row};
use uuid::Uuid;

use super::{
    conflict, db_revision, from_json, load_equipment, now, parse_uuid, revision, Catalog, Result,
};

/// Every camera, telescope and reducer record `optics` names exists, read
/// inside the caller's write transaction so a record deleted since the caller
/// read it refuses the write.
///
/// # Errors
/// `NotFound` for a camera, telescope or reducer with no record.
pub async fn require_optics_records(
    conn: &mut SqliteConnection,
    optics: &OpticsSignature,
) -> Result<()> {
    if let Some(id) = optics.camera_id {
        cameras::load_camera(conn, id).await?;
    }
    if let Some(id) = optics.telescope_id {
        records::load_telescope(conn, id).await?;
    }
    if let Some(id) = optics.reducer_id {
        records::load_reducer(conn, id).await?;
    }
    Ok(())
}

impl Catalog {
    /// A rig's saved filter list; revision 0 and no filters until first saved.
    ///
    /// # Errors
    /// `NotFound` for unknown equipment.
    pub async fn rig_filters(&self, equipment_id: Uuid) -> Result<RigFilters> {
        let mut conn = self.reader().await?;
        read_rig_filters(&mut conn, equipment_id, || async {}).await
    }

    /// Replace a rig's filter list. The list is replaced whole or not at all, so
    /// a failed save leaves the previous list in effect. Each filter selects
    /// the filter record of its id, in list order; a known record keeps its
    /// saved name, FILTER values and bands, whatever the list carries, so a
    /// list read before another edit of a shared filter cannot undo that edit
    /// (`save_filter_record` edits a record). Every id with no record creates
    /// one from the filter given (the unknown-filter prompt's add); use
    /// [`Self::save_rig_filters_editing`] to tell a new filter from a
    /// selection of a record deleted since it was read.
    /// The list is checked as it will read, saved records included. Only this
    /// rig's list and the new records are written: neither the equipment
    /// record nor any session, association or observation.
    ///
    /// # Errors
    /// `InvalidInput` for an invalid list;
    /// `NotFound` for unknown equipment; `Conflict` when `expected_revision` is
    /// not the list's current revision.
    pub async fn save_rig_filters(
        &self,
        equipment_id: Uuid,
        filters: &[RigFilter],
        expected_revision: Revision,
    ) -> Result<RigFilters> {
        let created: Vec<Uuid> = filters.iter().map(|f| f.id).collect();
        self.save_rig_filters_editing(equipment_id, filters, expected_revision, &[], &created).await
    }

    /// [`Self::save_rig_filters_editing_as`] with no submission.
    ///
    /// # Errors
    /// As for [`Self::save_rig_filters_editing_as`].
    pub async fn save_rig_filters_editing(
        &self,
        equipment_id: Uuid,
        filters: &[RigFilter],
        expected_revision: Revision,
        edits: &[FilterRecordEdit],
        created: &[Uuid],
    ) -> Result<RigFilters> {
        // A caller that read no filter records: its deselections carry no revision to check.
        self.save_rig_filters_txn(
            equipment_id,
            filters,
            expected_revision,
            edits,
            None,
            created,
            None,
            |_, filters| filters,
        )
        .await
    }

    /// Save edits of filter records on a rig's list together with the list,
    /// in one writer transaction (PLAN-EQ-FR-06): each edit at the record
    /// revision it was read at, then the list as [`Self::save_rig_filters`]
    /// saves it. Every rig list selecting an edited record is checked as it
    /// will read. Any refusal saves nothing: no record, no list of any rig.
    ///
    /// `created` names the filters new to the list: only those may create a
    /// record. Any other id selects an existing record, so one deleted since
    /// the caller read it is refused as a conflict, never created again under
    /// its old id from the caller's stale fields.
    ///
    /// # Errors
    /// As for [`Self::save_rig_filters`]; also `InvalidInput` for an edit of a
    /// filter not on `filters` or one that leaves a rig list selecting it
    /// invalid, and `Conflict` (current revision 0 for a record that no
    /// longer exists) for an edit read at a stale revision, an edit of a
    /// deleted filter or a selection of a deleted filter not in `created`. A
    /// missing rig stays `NotFound`.
    ///
    /// `removed` names each filter the caller took off the list, at the
    /// record revision it read: a record edited or deleted since is a
    /// `Conflict` before any membership changes, so a removal never drops a
    /// rename saved after the caller's read. A removed filter still on
    /// `filters` is `InvalidInput`. Every filter the save takes off the list
    /// must be named in `removed`: one that is not is a `Conflict` at the
    /// list's current revision, and nothing is written.
    #[allow(clippy::too_many_arguments)]
    pub async fn save_rig_filters_editing_as(
        &self,
        equipment_id: Uuid,
        filters: &[RigFilter],
        expected_revision: Revision,
        edits: &[FilterRecordEdit],
        removed: &[FilterRemoval],
        created: &[Uuid],
        submission: Option<&crate::Submission>,
    ) -> Result<RigFilters> {
        self.save_rig_filters_replying_as(
            equipment_id,
            filters,
            expected_revision,
            edits,
            removed,
            created,
            submission,
            |_, filters| filters,
        )
        .await
    }

    /// [`Self::save_rig_filters_editing_as`], answering with `reply` built
    /// from the rig's equipment and saved list as they read inside the write
    /// transaction. The reply is what a `submission` records, so a retry of a
    /// committed submit answers it verbatim, even after the rig was renamed
    /// or deleted since.
    ///
    /// # Errors
    /// As for [`Self::save_rig_filters_editing_as`].
    #[allow(clippy::too_many_arguments)]
    pub async fn save_rig_filters_replying_as<R, F>(
        &self,
        equipment_id: Uuid,
        filters: &[RigFilter],
        expected_revision: Revision,
        edits: &[FilterRecordEdit],
        removed: &[FilterRemoval],
        created: &[Uuid],
        submission: Option<&crate::Submission>,
        reply: F,
    ) -> Result<R>
    where
        R: serde::Serialize + serde::de::DeserializeOwned,
        F: Fn(Equipment, RigFilters) -> R,
    {
        self.save_rig_filters_txn(
            equipment_id,
            filters,
            expected_revision,
            edits,
            Some(removed),
            created,
            submission,
            reply,
        )
        .await
    }

    /// The list save. With `removed` given, every filter the save takes off
    /// the list must be named there with the record revision the caller read:
    /// a deselection with no expected revision is a `Conflict`, checked
    /// before anything is written. `None` is for a caller that read no filter
    /// records, so it has no revision to send.
    #[allow(clippy::too_many_arguments, clippy::cognitive_complexity)] // the audit adds branches
    async fn save_rig_filters_txn<R, F>(
        &self,
        equipment_id: Uuid,
        filters: &[RigFilter],
        expected_revision: Revision,
        edits: &[FilterRecordEdit],
        removed: Option<&[FilterRemoval]>,
        created: &[Uuid],
        submission: Option<&crate::Submission>,
        reply: F,
    ) -> Result<R>
    where
        R: serde::Serialize + serde::de::DeserializeOwned,
        F: Fn(Equipment, RigFilters) -> R,
    {
        check_list_input(filters, edits, removed.unwrap_or(&[]))?;
        let saved = audited_submitted_write!(
            self,
            submission,
            &crate::settings_audit::EQUIPMENT,
            crate::settings_audit::equipment_snapshot,
            |conn| {
                let equipment = load_equipment(conn, equipment_id).await?;
                let current: Option<i64> = sqlx::query_scalar(
                    "SELECT revision FROM rig_filter_lists WHERE equipment_id = ?1",
                )
                .bind(equipment_id.to_string())
                .fetch_optional(&mut *conn)
                .await?;
                let current = current.map(revision).transpose()?.unwrap_or(0);
                if current != expected_revision {
                    return Err(conflict(equipment_id, current));
                }
                check_removals(conn, equipment_id, current, filters, removed).await?;
                for edit in edits {
                    records::apply_filter_edit(conn, edit).await?;
                }
                let (selected, new_records) = select_filters(conn, filters, created).await?;
                let selected = normalize_rig_filters(&selected)?;
                for index in new_records {
                    let record = FilterRecord::from_rig_filter(selected[index].clone(), 1);
                    records::write_filter(conn, &record).await?;
                }
                replace_rig_filters(conn, equipment_id, &selected, current + 1).await?;
                for edit in edits {
                    records::check_rigs_selecting(conn, edit.id).await?;
                }
                reply(equipment, load_rig_filters(conn, equipment_id).await?)
            }
        );
        Ok(saved)
    }

    /// FILTER values seen on the live frames of current sessions whose rig is
    /// confirmed, per rig, for one rig or all. Values are trimmed and listed
    /// as observed; whether a rig's filters match them is the caller's reading.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn rig_filter_values(
        &self,
        equipment_id: Option<Uuid>,
    ) -> Result<Vec<RigFilterValues>> {
        let mut conn = self.reader().await?;
        let rows = sqlx::query(
            "SELECT DISTINCT x.equipment_id, e.name, \
             trim(json_extract(a.effective, '$.filter')) AS value, s.id AS session_id \
             FROM associations x \
             JOIN equipment e ON e.id = x.equipment_id \
             JOIN sessions s ON s.id = x.session_id AND s.superseded_by IS NULL \
             JOIN live_assets a ON a.session_id = s.id \
             JOIN locations l ON l.id = a.location_id AND l.lifecycle = 'active' \
             WHERE x.kind = 'equipment' AND x.state = 'confirmed' \
             AND (?1 IS NULL OR x.equipment_id = ?1) \
             AND trim(json_extract(a.effective, '$.filter')) <> '' \
             ORDER BY e.name, x.equipment_id, value, s.id",
        )
        .bind(equipment_id.map(|id| id.to_string()))
        .fetch_all(&mut *conn)
        .await?;
        let mut rigs: Vec<RigFilterValues> = Vec::new();
        for row in rows {
            let rig = parse_uuid(&row.try_get::<String, _>("equipment_id")?)?;
            let value: String = row.try_get("value")?;
            let session = parse_uuid(&row.try_get::<String, _>("session_id")?)?;
            let seen = RigFilterValue { value, session_ids: vec![session] };
            match rigs.last_mut() {
                Some(last) if last.equipment_id == rig => match last.values.last_mut() {
                    Some(same) if same.value == seen.value => same.session_ids.push(session),
                    _ => last.values.push(seen),
                },
                _ => rigs.push(RigFilterValues {
                    equipment_id: rig,
                    rig_name: row.try_get("name")?,
                    values: vec![seen],
                }),
            }
        }
        Ok(rigs)
    }
}

/// `InvalidInput` for an edit of a filter not on `filters` or a removal of
/// one still on it.
fn check_list_input(
    filters: &[RigFilter],
    edits: &[FilterRecordEdit],
    removed: &[FilterRemoval],
) -> Result<()> {
    if let Some(edit) = edits.iter().find(|edit| filters.iter().all(|f| f.id != edit.id)) {
        return Err(LibraryError::InvalidInput(format!(
            "filter {} is edited but not on the list",
            edit.id
        )));
    }
    if let Some(removal) = removed.iter().find(|removal| filters.iter().any(|f| f.id == removal.id))
    {
        return Err(LibraryError::InvalidInput(format!(
            "filter {} is removed but still on the list",
            removal.id
        )));
    }
    Ok(())
}

/// Each removal is checked at the record revision the caller read. With
/// `removed` given, each filter the save actually takes off the rig must be
/// a named removal: one with no expected revision could drop a rename saved
/// after the caller's read, so it is a `Conflict` at the list's current
/// revision. `None` is a caller that read no filter records: nothing to check.
async fn check_removals(
    conn: &mut SqliteConnection,
    equipment_id: Uuid,
    current: Revision,
    filters: &[RigFilter],
    removed: Option<&[FilterRemoval]>,
) -> Result<()> {
    let Some(removed) = removed else { return Ok(()) };
    for removal in removed {
        records::check_removal(conn, removal).await?;
    }
    let listed = load_rig_filters(conn, equipment_id).await?;
    let unnamed = listed.filters.iter().any(|old| {
        filters.iter().all(|f| f.id != old.id) && removed.iter().all(|removal| removal.id != old.id)
    });
    if unnamed {
        return Err(conflict(equipment_id, current));
    }
    Ok(())
}

// The rig's existence check, list revision and filter rows in one read
// transaction, so a save that commits between the reads cannot show a revision
// with another save's filters. `between` runs after the revision is read;
// production passes a no-op.
async fn read_rig_filters<F, Fut>(
    conn: &mut SqliteConnection,
    equipment_id: Uuid,
    between: F,
) -> Result<RigFilters>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut tx = conn.begin().await?;
    load_equipment(&mut tx, equipment_id).await?;
    let current = load_filter_list_revision(&mut tx, equipment_id).await?;
    between().await;
    let filters = load_filter_rows(&mut tx, equipment_id).await?;
    tx.commit().await?;
    Ok(RigFilters { equipment_id, revision: current, filters })
}

pub async fn load_rig_filters(
    conn: &mut SqliteConnection,
    equipment_id: Uuid,
) -> Result<RigFilters> {
    let revision = load_filter_list_revision(conn, equipment_id).await?;
    let filters = load_filter_rows(conn, equipment_id).await?;
    Ok(RigFilters { equipment_id, revision, filters })
}

async fn load_filter_list_revision(
    conn: &mut SqliteConnection,
    equipment_id: Uuid,
) -> Result<Revision> {
    let current: Option<i64> =
        sqlx::query_scalar("SELECT revision FROM rig_filter_lists WHERE equipment_id = ?1")
            .bind(equipment_id.to_string())
            .fetch_optional(&mut *conn)
            .await?;
    Ok(current.map(revision).transpose()?.unwrap_or(0))
}

async fn load_filter_rows(
    conn: &mut SqliteConnection,
    equipment_id: Uuid,
) -> Result<Vec<RigFilter>> {
    let rows = sqlx::query(
        "SELECT f.id, f.name, f.match_values, f.passbands, f.bands, f.curve_override FROM rig_filters r \
         JOIN filters f ON f.id = r.filter_id WHERE r.equipment_id = ?1 ORDER BY r.position",
    )
    .bind(equipment_id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    rows.iter()
        .map(|row| {
            Ok(RigFilter {
                id: parse_uuid(&row.try_get::<String, _>("id")?)?,
                name: row.try_get("name")?,
                match_values: from_json(&row.try_get::<String, _>("match_values")?)?,
                passbands: from_json(&row.try_get::<String, _>("passbands")?)?,
                bands: from_json(&row.try_get::<String, _>("bands")?)?,
                curve_override: row.try_get("curve_override")?,
            })
        })
        .collect()
}

async fn replace_rig_filters(
    conn: &mut SqliteConnection,
    equipment_id: Uuid,
    filters: &[RigFilter],
    next: Revision,
) -> Result<()> {
    let rig = equipment_id.to_string();
    sqlx::query(
        "INSERT INTO rig_filter_lists (equipment_id, revision, updated_at) VALUES (?1, ?2, ?3) \
         ON CONFLICT (equipment_id) DO UPDATE SET revision = excluded.revision, \
         updated_at = excluded.updated_at",
    )
    .bind(&rig)
    .bind(db_revision(next)?)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    sqlx::query("DELETE FROM rig_filters WHERE equipment_id = ?1")
        .bind(&rig)
        .execute(&mut *conn)
        .await?;
    for (position, filter) in filters.iter().enumerate() {
        sqlx::query(
            "INSERT INTO rig_filters (equipment_id, filter_id, position) VALUES (?1, ?2, ?3)",
        )
        .bind(&rig)
        .bind(filter.id.to_string())
        .bind(
            i64::try_from(position)
                .map_err(|_| LibraryError::InvalidInput("filter list too long".into()))?,
        )
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// The filters a list save selects: a known record as saved, a filter
/// `created` names as given (its index in `new_records`), or a conflict at
/// revision 0 for any other id, whose record is gone.
async fn select_filters(
    conn: &mut SqliteConnection,
    filters: &[RigFilter],
    created: &[Uuid],
) -> Result<(Vec<RigFilter>, Vec<usize>)> {
    let mut selected = Vec::with_capacity(filters.len());
    let mut new_records = Vec::new();
    for (index, filter) in filters.iter().enumerate() {
        if let Some(record) = records::find_filter(conn, filter.id).await? {
            selected.push(record.as_rig_filter());
        } else if created.contains(&filter.id) {
            records::refuse_deleted(conn, filter.id).await?;
            new_records.push(index);
            selected.push(filter.clone());
        } else {
            return Err(conflict(filter.id, 0));
        }
    }
    Ok((selected, new_records))
}

#[cfg(test)]
mod tests {
    use platevault_model::{AssociationState, Band, Equipment, Provenance};

    use super::*;

    fn rig(id: Uuid) -> Equipment {
        Equipment {
            id,
            name: "RedCat".into(),
            camera: None,
            telescope: None,
            focal_length_mm: None,
            pixel_size_um: None,
            sensor_width_px: None,
            sensor_height_px: None,
            color_kind: None,
            decision_revision: 0,
            state: AssociationState::Confirmed,
            provenance: Provenance::User,
        }
    }

    fn named(name: &str) -> RigFilter {
        RigFilter {
            curve_override: false,
            passbands: platevault_model::passband::legacy_passbands(&[Band::Ha]),
            id: Uuid::new_v4(),
            name: name.into(),
            match_values: vec![name.into()],
            bands: vec![Band::Ha],
        }
    }

    #[tokio::test]
    async fn a_rig_reads_its_revision_and_filters_from_one_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();
        let rig = catalog.save_equipment(&rig(Uuid::new_v4()), None).await.unwrap();
        catalog.save_rig_filters(rig.id, &[named("Ha")], 0).await.unwrap();

        let mut conn = catalog.reader().await.unwrap();
        let read = read_rig_filters(&mut conn, rig.id, || async {
            catalog.save_rig_filters(rig.id, &[named("OIII"), named("SII")], 1).await.unwrap();
        })
        .await
        .unwrap();
        drop(conn);
        let names: Vec<_> = read.filters.iter().map(|f| f.name.as_str()).collect();
        assert_eq!((read.revision, names), (1, vec!["Ha"]), "the snapshot before the second save");

        let after = catalog.rig_filters(rig.id).await.unwrap();
        let names: Vec<_> = after.filters.iter().map(|f| f.name.as_str()).collect();
        assert_eq!((after.revision, names), (2, vec!["OIII", "SII"]));
        catalog.close().await.unwrap();
    }
}

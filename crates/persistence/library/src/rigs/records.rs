// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Telescope, reducer and filter records (spec 072 PLAN-EQ-FR-01, -05, -06;
//! D-W87, D-W155): listed by name, created at revision 0 and edited at the
//! revision they were read at, one record per writer transaction, so a failed
//! save leaves the saved record in effect. A save writes only the record: no
//! rig, rig version, filter list or session changes. Deleting one is in
//! `inventory`, refused while a rig or rig version uses it.

use platevault_model::passband::legacy_passbands;
use platevault_model::{
    normalize_rig_filters, FilterRecord, FilterRecordEdit, FilterRemoval, LibraryError, Reducer,
    Telescope,
};
use sqlx::sqlite::{SqliteConnection, SqliteRow};
use sqlx::Row;
use uuid::Uuid;

use crate::{
    db_revision, from_json, next_revision, now, parse_uuid, revision, to_json, Catalog, Result,
};

impl Catalog {
    /// Every telescope record, by name and then id.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn telescopes(&self) -> Result<Vec<Telescope>> {
        let mut conn = self.reader().await?;
        let rows = sqlx::query(
            "SELECT id, name, focal_length_mm, revision FROM telescopes ORDER BY name, id",
        )
        .fetch_all(&mut *conn)
        .await?;
        rows.iter().map(telescope_from_row).collect()
    }

    /// [`Self::save_telescope_as`] with no submission.
    ///
    /// # Errors
    /// As for [`Self::save_telescope_as`].
    pub async fn save_telescope(&self, telescope: &Telescope) -> Result<Telescope> {
        self.save_telescope_as(telescope, None).await
    }

    /// Create a telescope (`revision` 0) or edit it at its read revision.
    ///
    /// # Errors
    /// `InvalidInput` for a blank name or a focal length that is not
    /// positive; `NotFound` for an edit of an unknown telescope; `Conflict`
    /// for a stale revision or a new telescope whose id is taken or was deleted.
    pub async fn save_telescope_as(
        &self,
        telescope: &Telescope,
        submission: Option<&crate::Submission>,
    ) -> Result<Telescope> {
        let edit = telescope.normalized()?;
        let saved = audited_submitted_write!(
            self,
            submission,
            &crate::settings_audit::EQUIPMENT,
            crate::settings_audit::equipment_snapshot,
            |conn| {
                let current = current_revision(
                    conn,
                    "SELECT revision FROM telescopes WHERE id = ?1",
                    edit.id,
                )
                .await?;
                if current.is_none() && edit.revision == 0 {
                    refuse_deleted(conn, edit.id).await?;
                }
                let next = next(edit.id, current, edit.revision, "telescope")?;
                sqlx::query(
                    "INSERT INTO telescopes (id, name, focal_length_mm, revision, updated_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (id) DO UPDATE SET name = excluded.name, \
                 focal_length_mm = excluded.focal_length_mm, revision = excluded.revision, \
                 updated_at = excluded.updated_at",
                )
                .bind(edit.id.to_string())
                .bind(&edit.name)
                .bind(edit.focal_length_mm)
                .bind(db_revision(next)?)
                .bind(now()?)
                .execute(&mut *conn)
                .await?;
                Telescope { revision: next, ..edit }
            }
        );
        Ok(saved)
    }

    /// Every reducer record, by name and then id.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn reducers(&self) -> Result<Vec<Reducer>> {
        let mut conn = self.reader().await?;
        let rows = sqlx::query("SELECT id, name, factor, revision FROM reducers ORDER BY name, id")
            .fetch_all(&mut *conn)
            .await?;
        rows.iter().map(reducer_from_row).collect()
    }

    /// [`Self::save_reducer_as`] with no submission.
    ///
    /// # Errors
    /// As for [`Self::save_reducer_as`].
    pub async fn save_reducer(&self, reducer: &Reducer) -> Result<Reducer> {
        self.save_reducer_as(reducer, None).await
    }

    /// Create a reducer (`revision` 0) or edit it at its read revision.
    ///
    /// # Errors
    /// `InvalidInput` for a blank name or a factor that is not positive;
    /// `NotFound` for an edit of an unknown reducer; `Conflict` for a stale
    /// revision or a new reducer whose id is taken or was deleted.
    pub async fn save_reducer_as(
        &self,
        reducer: &Reducer,
        submission: Option<&crate::Submission>,
    ) -> Result<Reducer> {
        let edit = reducer.normalized()?;
        let saved = audited_submitted_write!(
            self,
            submission,
            &crate::settings_audit::EQUIPMENT,
            crate::settings_audit::equipment_snapshot,
            |conn| {
                let current =
                    current_revision(conn, "SELECT revision FROM reducers WHERE id = ?1", edit.id)
                        .await?;
                if current.is_none() && edit.revision == 0 {
                    refuse_deleted(conn, edit.id).await?;
                }
                let next = next(edit.id, current, edit.revision, "reducer")?;
                sqlx::query(
                    "INSERT INTO reducers (id, name, factor, revision, updated_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (id) DO UPDATE SET name = excluded.name, \
                 factor = excluded.factor, revision = excluded.revision, \
                 updated_at = excluded.updated_at",
                )
                .bind(edit.id.to_string())
                .bind(&edit.name)
                .bind(edit.factor)
                .bind(db_revision(next)?)
                .bind(now()?)
                .execute(&mut *conn)
                .await?;
                Reducer { revision: next, ..edit }
            }
        );
        Ok(saved)
    }

    /// Every filter record, by name and then id.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn filter_records(&self) -> Result<Vec<FilterRecord>> {
        let mut conn = self.reader().await?;
        let rows = sqlx::query(
            "SELECT id, name, match_values, passbands, bands, curve_override, revision FROM filters \
             ORDER BY name, id",
        )
        .fetch_all(&mut *conn)
        .await?;
        rows.iter().map(filter_from_row).collect()
    }

    /// [`Self::save_filter_record_as`] with no submission.
    ///
    /// # Errors
    /// As for [`Self::save_filter_record_as`].
    pub async fn save_filter_record(&self, filter: &FilterRecord) -> Result<FilterRecord> {
        self.save_filter_record_as(filter, None).await
    }

    /// Create a filter record (`revision` 0) or edit it at its read revision.
    /// Every rig list that selects it shows the edit; no list's revision
    /// changes. Each such list is checked as it will read, in the same
    /// transaction, so an edit that makes two of a rig's filters match one
    /// FILTER value saves nothing.
    ///
    /// # Errors
    /// `InvalidInput` for a blank name or FILTER value or no band, or for an
    /// edit that leaves a rig list selecting it invalid;
    /// `NotFound` for an edit of an unknown filter; `Conflict` for a stale
    /// revision or a new filter whose id is taken or was deleted.
    pub async fn save_filter_record_as(
        &self,
        filter: &FilterRecord,
        submission: Option<&crate::Submission>,
    ) -> Result<FilterRecord> {
        let edit = filter.normalized()?;
        let saved = audited_submitted_write!(
            self,
            submission,
            &crate::settings_audit::EQUIPMENT,
            crate::settings_audit::equipment_snapshot,
            |conn| {
                let current =
                    current_revision(conn, "SELECT revision FROM filters WHERE id = ?1", edit.id)
                        .await?;
                if current.is_none() && edit.revision == 0 {
                    refuse_deleted(conn, edit.id).await?;
                }
                let next = next(edit.id, current, edit.revision, "filter")?;
                let saved = FilterRecord { revision: next, ..edit };
                write_filter(conn, &saved).await?;
                check_rigs_selecting(conn, saved.id).await?;
                saved
            }
        );
        Ok(saved)
    }
}

fn next(id: Uuid, current: Option<i64>, read: u64, what: &str) -> Result<u64> {
    next_revision(id, current, (read > 0).then_some(read), what)
}

/// Refuse creating a record under the id of one deleted before: a `Conflict`
/// at revision 0, as for a deleted record's edit, so a write read before the
/// delete never reaches a record created since.
pub async fn refuse_deleted(conn: &mut SqliteConnection, id: Uuid) -> Result<()> {
    let deleted: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM deleted_equipment_records WHERE id = ?1")
            .bind(id.to_string())
            .fetch_optional(&mut *conn)
            .await?;
    match deleted {
        Some(_) => Err(crate::conflict(id, 0)),
        None => Ok(()),
    }
}

async fn current_revision(
    conn: &mut SqliteConnection,
    sql: &'static str,
    id: Uuid,
) -> Result<Option<i64>> {
    Ok(sqlx::query_scalar(sql).bind(id.to_string()).fetch_optional(&mut *conn).await?)
}

/// Refuse when a rig list selecting `filter_id` no longer passes the list
/// rules (`normalize_rig_filters`) with the records as written so far: the
/// edited record's FILTER values then match a value another filter of that
/// rig matches, which the refusal names.
pub(super) async fn check_rigs_selecting(
    conn: &mut SqliteConnection,
    filter_id: Uuid,
) -> Result<()> {
    let rigs = sqlx::query(
        "SELECT DISTINCT e.id, e.name FROM rig_filters r JOIN equipment e \
         ON e.id = r.equipment_id WHERE r.filter_id = ?1 ORDER BY e.name, e.id",
    )
    .bind(filter_id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    for rig in rigs {
        let name: String = rig.try_get("name")?;
        let list =
            super::load_rig_filters(conn, parse_uuid(&rig.try_get::<String, _>("id")?)?).await?;
        normalize_rig_filters(&list.filters).map_err(|error| match error {
            LibraryError::InvalidField { message, .. } | LibraryError::InvalidInput(message) => {
                LibraryError::invalid_field("matchValues", format!("rig {name}: {message}"))
            }
            other => other,
        })?;
    }
    Ok(())
}

/// Write the fields `edit` changed onto its record, at the revision the edit
/// was read at. A record deleted since it was read is a conflict at current
/// revision 0, so the caller reads again and recovers, as for any edit made
/// elsewhere. Rig lists are not checked here: the caller checks each list
/// selecting the record once every write of its transaction is done.
pub(super) async fn apply_filter_edit(
    conn: &mut SqliteConnection,
    edit: &FilterRecordEdit,
) -> Result<FilterRecord> {
    let Some(record) = find_filter(conn, edit.id).await? else {
        return Err(crate::conflict(edit.id, 0));
    };
    if record.revision != edit.revision {
        return Err(crate::conflict(edit.id, record.revision));
    }
    let changed = FilterRecord {
        id: record.id,
        name: edit.name.clone().unwrap_or(record.name),
        match_values: edit.match_values.clone().unwrap_or(record.match_values),
        // Edited bands alone replace the passbands with their named ones.
        passbands: match (&edit.passbands, &edit.bands) {
            (Some(passbands), _) => passbands.clone(),
            (None, Some(bands)) => legacy_passbands(bands),
            (None, None) => record.passbands,
        },
        bands: edit.bands.clone().unwrap_or(record.bands),
        curve_override: edit.curve_override.unwrap_or(record.curve_override),
        revision: record.revision + 1,
    }
    .normalized()?;
    write_filter(conn, &changed).await?;
    Ok(changed)
}

/// Refuse a removal read before its record changed: a `Conflict` at the
/// record's current revision (0 once deleted), so a rename saved after the
/// caller's read is never dropped from a rig without a word.
pub(super) async fn check_removal(
    conn: &mut SqliteConnection,
    removal: &FilterRemoval,
) -> Result<()> {
    match find_filter(conn, removal.id).await? {
        Some(record) if record.revision == removal.revision => Ok(()),
        Some(record) => Err(crate::conflict(removal.id, record.revision)),
        None => Err(crate::conflict(removal.id, 0)),
    }
}

/// Insert or overwrite a filter record at its revision.
pub(super) async fn write_filter(conn: &mut SqliteConnection, filter: &FilterRecord) -> Result<()> {
    super::aliases::refuse_clashes(conn, filter).await?;
    sqlx::query(
        "INSERT INTO filters (id, name, match_values, passbands, bands, curve_override, revision, \
         updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) ON CONFLICT (id) DO UPDATE SET \
         name = excluded.name, match_values = excluded.match_values, \
         passbands = excluded.passbands, bands = excluded.bands, \
         curve_override = excluded.curve_override, \
         revision = excluded.revision, updated_at = excluded.updated_at",
    )
    .bind(filter.id.to_string())
    .bind(&filter.name)
    .bind(to_json(&filter.match_values)?)
    .bind(to_json(&filter.passbands)?)
    .bind(to_json(&filter.bands)?)
    .bind(filter.curve_override)
    .bind(db_revision(filter.revision)?)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

pub(super) async fn load_telescope(conn: &mut SqliteConnection, id: Uuid) -> Result<Telescope> {
    let row =
        sqlx::query("SELECT id, name, focal_length_mm, revision FROM telescopes WHERE id = ?1")
            .bind(id.to_string())
            .fetch_optional(&mut *conn)
            .await?
            .ok_or_else(|| LibraryError::NotFound(format!("telescope {id}")))?;
    telescope_from_row(&row)
}

pub(super) async fn load_reducer(conn: &mut SqliteConnection, id: Uuid) -> Result<Reducer> {
    let row = sqlx::query("SELECT id, name, factor, revision FROM reducers WHERE id = ?1")
        .bind(id.to_string())
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| LibraryError::NotFound(format!("reducer {id}")))?;
    reducer_from_row(&row)
}

/// A filter record; `None` for an unknown id.
pub(super) async fn find_filter(
    conn: &mut SqliteConnection,
    id: Uuid,
) -> Result<Option<FilterRecord>> {
    let row = sqlx::query(
        "SELECT id, name, match_values, passbands, bands, curve_override, revision FROM filters \
         WHERE id = ?1",
    )
    .bind(id.to_string())
    .fetch_optional(&mut *conn)
    .await?;
    row.as_ref().map(filter_from_row).transpose()
}

fn telescope_from_row(row: &SqliteRow) -> Result<Telescope> {
    Ok(Telescope {
        id: parse_uuid(&row.try_get::<String, _>("id")?)?,
        name: row.try_get("name")?,
        focal_length_mm: row.try_get("focal_length_mm")?,
        revision: revision(row.try_get("revision")?)?,
    })
}

fn reducer_from_row(row: &SqliteRow) -> Result<Reducer> {
    Ok(Reducer {
        id: parse_uuid(&row.try_get::<String, _>("id")?)?,
        name: row.try_get("name")?,
        factor: row.try_get("factor")?,
        revision: revision(row.try_get("revision")?)?,
    })
}

fn filter_from_row(row: &SqliteRow) -> Result<FilterRecord> {
    Ok(FilterRecord {
        id: parse_uuid(&row.try_get::<String, _>("id")?)?,
        name: row.try_get("name")?,
        match_values: from_json(&row.try_get::<String, _>("match_values")?)?,
        passbands: from_json(&row.try_get::<String, _>("passbands")?)?,
        bands: from_json(&row.try_get::<String, _>("bands")?)?,
        curve_override: row.try_get("curve_override")?,
        revision: revision(row.try_get("revision")?)?,
    })
}

// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Equipment inventory (spec 072 PLAN-EQ-FR-01, D-W87, D-W155): every saved
//! rig, with its filter list, and safe deletion of a rig, a camera, or a
//! telescope, reducer or filter record. A record is
//! deleted only while nothing refers to it; otherwise the delete is refused
//! naming what uses it, and nothing is written. Nothing cascades: sessions,
//! associations, rig versions, camera links, masters and Projects stay as
//! they were. A rig's own filter list is part of the rig and goes with it;
//! the filter records it selects stay. Cameras are listed by
//! [`Catalog::cameras`], the other records by [`Catalog::telescopes`],
//! [`Catalog::reducers`] and [`Catalog::filter_records`]; a rig drops a
//! filter by saving its list without it ([`Catalog::save_rig_filters`]).

use platevault_model::{Equipment, LibraryError, Revision, RigFilters};
use sqlx::sqlite::SqliteConnection;
use sqlx::Connection;
use uuid::Uuid;

use super::cameras::load_camera;
use super::load_rig_filters;
use super::records::{find_filter, load_reducer, load_telescope};
use crate::{load_all_equipment, load_equipment, parse_uuid, require_revision, Catalog, Result};

impl Catalog {
    /// Every saved rig, by name and then id.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn list_equipment(&self) -> Result<Vec<Equipment>> {
        let mut conn = self.reader().await?;
        load_all_equipment(&mut conn).await
    }

    /// Every saved rig with its filter list, as [`Self::list_equipment`]
    /// orders them, read in one snapshot. A list never saved reads revision 0
    /// and no filters.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn rigs_with_filters(&self) -> Result<Vec<(Equipment, RigFilters)>> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let rigs = load_all_equipment(&mut snapshot).await?;
        let mut listed = Vec::with_capacity(rigs.len());
        for rig in rigs {
            let filters = load_rig_filters(&mut snapshot, rig.id).await?;
            listed.push((rig, filters));
        }
        snapshot.rollback().await?;
        Ok(listed)
    }

    /// Delete a rig nothing refers to, with its filter list.
    ///
    /// # Errors
    /// `NotFound` for an unknown rig; `Conflict` when `expected` is not its
    /// current revision; `InvalidInput` naming the rig while a session's
    /// association (confirmed or automatic), a rig version or a Project
    /// refers to it: the Project's rigs, its groups, or a group of its
    /// installed or previous View or Closed snapshot. Nothing is then written.
    pub async fn delete_equipment(&self, id: Uuid, expected: Revision) -> Result<()> {
        audited_write!(
            self,
            &crate::settings_audit::EQUIPMENT,
            crate::settings_audit::equipment_snapshot,
            |conn| {
                let rig = load_equipment(conn, id).await?;
                require_revision(id, rig.decision_revision, expected)?;
                let uses = rig_uses(conn, id).await?;
                if !uses.is_empty() {
                    return Err(LibraryError::InvalidInput(format!(
                        "rig {} is used by {}",
                        rig.name,
                        uses.join(", ")
                    )));
                }
                for sql in [
                    "DELETE FROM rig_filters WHERE equipment_id = ?1",
                    "DELETE FROM rig_filter_lists WHERE equipment_id = ?1",
                ] {
                    sqlx::query(sql).bind(id.to_string()).execute(&mut *conn).await?;
                }
                delete_row(conn, "DELETE FROM equipment WHERE id = ?1", id).await?;
            }
        );
        Ok(())
    }

    /// Delete a camera nothing refers to.
    ///
    /// # Errors
    /// `NotFound` for an unknown camera; `Conflict` when `expected` is not
    /// its current revision; `InvalidInput` naming the camera while a rig
    /// version, a session's camera link, an adopted master or a Project
    /// group's optics refer to it (as for rigs, a group of a View or Closed
    /// snapshot counts); `InvalidInput` in a `Context` whose identity is the
    /// import while a started import's item chose it in review, indexed or
    /// pending, adopted or not. Nothing is then written.
    pub async fn delete_camera(&self, id: Uuid, expected: Revision) -> Result<()> {
        audited_write!(
            self,
            &crate::settings_audit::EQUIPMENT,
            crate::settings_audit::equipment_snapshot,
            |conn| {
                let camera = load_camera(conn, id).await?;
                require_revision(id, camera.revision, expected)?;
                let label = camera.alias.as_ref().map_or_else(
                    || camera.model.clone(),
                    |alias| format!("{alias} ({})", camera.model),
                );
                let uses = camera_uses(conn, id).await?;
                if !uses.is_empty() {
                    return Err(LibraryError::InvalidInput(format!(
                        "camera {label} is used by {}",
                        uses.join(", ")
                    )));
                }
                let imports = camera_imports(conn, id).await?;
                if let Some(&import_id) = imports.first() {
                    return Err(LibraryError::Context {
                        error: Box::new(LibraryError::InvalidInput(format!(
                            "camera {label} is the camera import {import_id} chose in review{}",
                            match imports.len() {
                                1 => String::new(),
                                n => format!(" ({} more import(s) chose it too)", n - 1),
                            }
                        ))),
                        scope: None,
                        identity: Some(import_id),
                    });
                }
                delete_row(conn, "DELETE FROM cameras WHERE id = ?1", id).await?;
            }
        );
        Ok(())
    }
}

/// The groups each Project holds as `(project_id, grp)`, `grp` a group's JSON:
/// its desired groups, the groups of its installed and previous Views, the
/// groups of the last View it ever installed (Close freezes that basis even
/// after Clean up retired it; same selection as Close's `take_snapshot`), and
/// those its Closed snapshot froze. A Discard, a Close or a reopen brings a
/// View's or snapshot's group back, so a group the Project removed still
/// refers to its rig, camera and optics.
macro_rules! project_groups_sql {
    () => {
        "SELECT project_id, json_object('rigId', rig_id, 'optics', json(optics)) AS grp \
         FROM project_groups \
         UNION ALL SELECT m.project_id, g.value FROM view_manifests m, \
         json_each(m.basis, '$.groups') g WHERE m.state IN ('installed', 'previous') \
         UNION ALL SELECT m.project_id, g.value FROM view_manifests m, \
         json_each(m.basis, '$.groups') g WHERE m.installed_at IS NOT NULL \
         AND m.generation = (SELECT max(l.generation) FROM view_manifests l \
         WHERE l.project_id = m.project_id AND l.installed_at IS NOT NULL) \
         UNION ALL SELECT s.project_id, g.value FROM project_snapshots s, \
         json_each(s.snapshot, '$.basis.groups') g"
    };
}

fn refuse_used(what: &str, name: &str, uses: &[String]) -> Result<()> {
    if uses.is_empty() {
        return Ok(());
    }
    Err(LibraryError::InvalidInput(format!("{what} {name} is used by {}", uses.join(", "))))
}

/// Delete a rig, camera, telescope, reducer or filter record and retire its
/// id, so no later record is created under it (`deleted_equipment_records`):
/// a write read before the delete (a rig's list save, an edit) can never
/// reach a record created since under the same id and revision.
async fn delete_row(conn: &mut SqliteConnection, sql: &'static str, id: Uuid) -> Result<()> {
    sqlx::query(sql).bind(id.to_string()).execute(&mut *conn).await?;
    sqlx::query("INSERT OR IGNORE INTO deleted_equipment_records (id) VALUES (?1)")
        .bind(id.to_string())
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// Counts what names a telescope or reducer in its optics: rig versions by
/// their `column` and Project groups by the optics JSON `key`, as for cameras.
macro_rules! optics_uses_sql {
    ($column:literal, $key:literal) => {
        concat!(
            "SELECT (SELECT count(*) FROM rig_versions WHERE ",
            $column,
            " = ?1), (SELECT count(DISTINCT project_id) FROM (",
            project_groups_sql!(),
            ") WHERE json_extract(grp, '$.optics.",
            $key,
            "') = ?1)"
        )
    };
}

impl Catalog {
    /// Delete a telescope record nothing refers to.
    ///
    /// # Errors
    /// `NotFound` for an unknown telescope; `Conflict` when `expected` is not
    /// its current revision; `InvalidInput` naming it while a rig version or
    /// a Project group's optics name it. Nothing is then written.
    pub async fn delete_telescope(&self, id: Uuid, expected: Revision) -> Result<()> {
        audited_write!(
            self,
            &crate::settings_audit::EQUIPMENT,
            crate::settings_audit::equipment_snapshot,
            |conn| {
                let telescope = load_telescope(conn, id).await?;
                require_revision(id, telescope.revision, expected)?;
                let uses =
                    optics_uses(conn, optics_uses_sql!("telescope_id", "telescopeId"), id).await?;
                refuse_used("telescope", &telescope.name, &uses)?;
                delete_row(conn, "DELETE FROM telescopes WHERE id = ?1", id).await?;
            }
        );
        Ok(())
    }

    /// Delete a reducer record nothing refers to.
    ///
    /// # Errors
    /// As [`Self::delete_telescope`], for a reducer.
    pub async fn delete_reducer(&self, id: Uuid, expected: Revision) -> Result<()> {
        audited_write!(
            self,
            &crate::settings_audit::EQUIPMENT,
            crate::settings_audit::equipment_snapshot,
            |conn| {
                let reducer = load_reducer(conn, id).await?;
                require_revision(id, reducer.revision, expected)?;
                let uses =
                    optics_uses(conn, optics_uses_sql!("reducer_id", "reducerId"), id).await?;
                refuse_used("reducer", &reducer.name, &uses)?;
                delete_row(conn, "DELETE FROM reducers WHERE id = ?1", id).await?;
            }
        );
        Ok(())
    }

    /// Delete a filter record no rig's list selects.
    ///
    /// # Errors
    /// `NotFound` for an unknown filter; `Conflict` when `expected` is not
    /// its current revision; `InvalidInput` naming it while a rig selects it.
    /// Nothing is then written.
    pub async fn delete_filter_record(&self, id: Uuid, expected: Revision) -> Result<()> {
        audited_write!(
            self,
            &crate::settings_audit::EQUIPMENT,
            crate::settings_audit::equipment_snapshot,
            |conn| {
                let filter = find_filter(conn, id)
                    .await?
                    .ok_or_else(|| LibraryError::NotFound(format!("filter {id}")))?;
                require_revision(id, filter.revision, expected)?;
                let rigs: i64 = sqlx::query_scalar(
                    "SELECT count(DISTINCT equipment_id) FROM rig_filters WHERE filter_id = ?1",
                )
                .bind(id.to_string())
                .fetch_one(&mut *conn)
                .await?;
                refuse_used("filter", &filter.name, &uses(&[(rigs, "rig(s)")]))?;
                delete_row(conn, "DELETE FROM filters WHERE id = ?1", id).await?;
            }
        );
        Ok(())
    }
}

/// What names a telescope or reducer in its optics, as "N kind" phrases.
async fn optics_uses(
    conn: &mut SqliteConnection,
    sql: &'static str,
    id: Uuid,
) -> Result<Vec<String>> {
    let (versions, projects): (i64, i64) =
        sqlx::query_as(sql).bind(id.to_string()).fetch_one(&mut *conn).await?;
    Ok(uses(&[(versions, "rig version(s)"), (projects, "Project(s)")]))
}

/// What refers to a rig, as "N kind" phrases; empty when nothing does.
async fn rig_uses(conn: &mut SqliteConnection, id: Uuid) -> Result<Vec<String>> {
    let (sessions, projects, versions): (i64, i64, i64) = sqlx::query_as(concat!(
        "SELECT \
         (SELECT count(DISTINCT session_id) FROM associations WHERE equipment_id = ?1), \
         (SELECT count(*) FROM (SELECT project_id FROM project_rigs WHERE equipment_id = ?1 \
          UNION SELECT project_id FROM (",
        project_groups_sql!(),
        ") WHERE json_extract(grp, '$.rigId') = ?1)), \
         (SELECT count(*) FROM rig_versions WHERE equipment_id = ?1)",
    ))
    .bind(id.to_string())
    .fetch_one(&mut *conn)
    .await?;
    Ok(uses(&[(sessions, "session(s)"), (projects, "Project(s)"), (versions, "rig version(s)")]))
}

/// What refers to a camera, as "N kind" phrases; empty when nothing does.
async fn camera_uses(conn: &mut SqliteConnection, id: Uuid) -> Result<Vec<String>> {
    let (versions, sessions, masters, projects): (i64, i64, i64, i64) = sqlx::query_as(concat!(
        "SELECT \
         (SELECT count(*) FROM rig_versions WHERE camera_id = ?1), \
         (SELECT count(*) FROM session_cameras WHERE camera_id = ?1), \
         (SELECT count(*) FROM adopted_masters WHERE camera_id = ?1), \
         (SELECT count(DISTINCT project_id) FROM (",
        project_groups_sql!(),
        ") WHERE json_extract(grp, '$.optics.cameraId') = ?1)",
    ))
    .bind(id.to_string())
    .fetch_one(&mut *conn)
    .await?;
    Ok(uses(&[
        (versions, "rig version(s)"),
        (sessions, "session(s)"),
        (masters, "calibration master(s)"),
        (projects, "Project(s)"),
    ]))
}

/// The started imports whose items name a camera as their review answer,
/// indexed or pending, adopted or not, oldest first. A raw set or master
/// derives its camera from those answers, so deleting the camera would hand
/// its frames to whatever their header resolves to next. A preview holds no
/// camera: Start checks its answers instead.
async fn camera_imports(conn: &mut SqliteConnection, id: Uuid) -> Result<Vec<Uuid>> {
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT o.id FROM import_operations o WHERE o.state <> 'previewed' \
         AND EXISTS (SELECT 1 FROM import_items i WHERE i.op_id = o.id \
                     AND json_extract(i.detail, '$.camera.chosen') = ?1) \
         ORDER BY o.created_at, o.id",
    )
    .bind(id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    ids.iter().map(|id| parse_uuid(id)).collect()
}

fn uses(counts: &[(i64, &str)]) -> Vec<String> {
    counts
        .iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, what)| format!("{count} {what}"))
        .collect()
}

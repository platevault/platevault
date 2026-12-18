// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Physical cameras (spec 064 LIB-FR-26, 072 PLAN-EQ-FR-08; D-W104). A camera
//! keeps one identity across the rigs that mount it. Cameras are saved
//! together so the whole set always holds [`Camera::validate_all`]: aliases
//! unique, and an alias on every camera of a model two cameras share. A
//! calibration session names its camera by model while the rigs hold one
//! camera of it, or by the camera the user confirmed; a link, once written,
//! is never reinterpreted by a later camera, alias or default edit.

use std::collections::{BTreeMap, BTreeSet};

use platevault_model::{
    Camera, CameraBasis, CameraLink, CameraResolution, ExpectedSession, LibraryError,
};
use sqlx::sqlite::{SqliteConnection, SqliteRow};
use sqlx::{Connection, Row};
use uuid::Uuid;

use super::versions::load_session_rig_version;
use crate::{
    check_expected_sessions, current_member_assets, db_revision, from_json, from_text,
    load_session_row, next_revision, now, parse_uuid, revision, to_text, Catalog, Result,
};

impl Catalog {
    /// Every camera of the rigs, by model and then alias.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn cameras(&self) -> Result<Vec<Camera>> {
        let mut conn = self.reader().await?;
        load_cameras(&mut conn).await
    }

    /// One camera.
    ///
    /// # Errors
    /// `NotFound` for an unknown camera.
    pub async fn camera(&self, id: Uuid) -> Result<Camera> {
        let mut conn = self.reader().await?;
        load_camera(&mut conn, id).await
    }

    /// The camera each current session of `capture_key` reads, as
    /// [`load_effective_camera_link`] derives it, `None` for a session that
    /// needs an answer: the sessions new frames of that key join, and the
    /// camera they already hold. An import never writes that camera.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn linked_cameras_of_key(&self, capture_key: &str) -> Result<Vec<Option<Uuid>>> {
        let mut conn = self.reader().await?;
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT s.id FROM sessions s \
             WHERE s.capture_key = ?1 AND s.superseded_by IS NULL \
             AND EXISTS (SELECT 1 FROM assets a JOIN locations l ON l.id = a.location_id \
                         WHERE a.session_id = s.id AND l.lifecycle = 'active')",
        )
        .bind(capture_key)
        .fetch_all(&mut *conn)
        .await?;
        let mut cameras = Vec::with_capacity(rows.len());
        for id in rows {
            let link = load_effective_camera_link(&mut conn, parse_uuid(&id)?).await?;
            cameras.push(link.map(|link| link.camera_id));
        }
        Ok(cameras)
    }

    /// [`Self::save_cameras_as`] with no submission.
    ///
    /// # Errors
    /// As for [`Self::save_cameras_as`].
    pub async fn save_cameras(&self, cameras: &[Camera]) -> Result<Vec<Camera>> {
        self.save_cameras_as(cameras, None).await
    }

    /// Save new and edited cameras in one transaction, all or nothing. Each
    /// camera carries the revision it was read at, and 0 for a new one; the
    /// saved records come back with their next revision, model and alias
    /// trimmed. After the save every camera of the rigs must hold
    /// [`Camera::validate_all`]. Only camera records are written: no rig
    /// version, session or master link and no calibration pin changes, so an
    /// alias or default edit reassigns nothing (sessions are settled by a
    /// default as they are matched, never in bulk).
    ///
    /// # Errors
    /// `InvalidInput` for no camera, a camera listed twice or a set that
    /// fails validation; `NotFound` for an edit of an unknown camera;
    /// `Conflict` for a stale revision or a new camera whose id is taken.
    pub async fn save_cameras_as(
        &self,
        cameras: &[Camera],
        submission: Option<&crate::Submission>,
    ) -> Result<Vec<Camera>> {
        let edits = normalized(cameras)?;
        let saved = audited_submitted_write!(
            self,
            submission,
            &crate::settings_audit::EQUIPMENT,
            crate::settings_audit::equipment_snapshot,
            |conn| {
                let mut all: BTreeMap<Uuid, Camera> = load_cameras(conn)
                    .await?
                    .into_iter()
                    .map(|camera| (camera.id, camera))
                    .collect();
                let mut saved = Vec::with_capacity(edits.len());
                for edit in edits {
                    let current = all.get(&edit.id).map(|camera| db_revision(camera.revision));
                    if current.is_none() {
                        super::refuse_deleted(conn, edit.id).await?;
                    }
                    let expected = (edit.revision > 0).then_some(edit.revision);
                    let next = next_revision(edit.id, current.transpose()?, expected, "camera")?;
                    let camera = Camera { revision: next, ..edit };
                    all.insert(camera.id, camera.clone());
                    saved.push(camera);
                }
                let saved_ids: BTreeSet<_> = saved.iter().map(|camera| camera.id).collect();
                all.retain(|id, _| !saved_ids.contains(id));
                let stored: Vec<_> = all.into_values().collect();
                Camera::validate_all(&saved, &stored)?;
                write_cameras(conn, &saved).await?;
                saved
            }
        );
        Ok(saved)
    }

    /// Which camera calibration headers naming `model` were taken with: the
    /// one camera of that model, or the cameras the import asks between.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable catalog.
    pub async fn camera_resolution(&self, model: &str) -> Result<CameraResolution> {
        let mut conn = self.reader().await?;
        Ok(Camera::resolve_model(&load_cameras(&mut conn).await?, model))
    }

    /// The camera a session was taken with: its calibration camera link, or
    /// else the camera of the rig version it recorded. `None` while neither
    /// names one.
    ///
    /// # Errors
    /// `NotFound` for an unknown session.
    pub async fn session_camera(&self, session_id: Uuid) -> Result<Option<Camera>> {
        let mut conn = self.reader().await?;
        load_session_row(&mut conn, session_id).await?;
        load_session_camera(&mut conn, session_id).await
    }

    /// Link an unlinked calibration session to the camera its frames'
    /// camera model names, when the rigs hold exactly one camera of it. A
    /// session already linked keeps its link, whatever cameras were added
    /// since: a second camera of the model never reinterprets it.
    ///
    /// # Errors
    /// `NotFound` for an unknown session.
    pub async fn link_session_camera(&self, session_id: Uuid) -> Result<Option<CameraLink>> {
        let linked = write_txn!(self, |conn| {
            load_session_row(conn, session_id).await?;
            link_session_camera_by_model(conn, session_id).await?
        });
        Ok(linked)
    }

    /// The camera the user confirms for calibration sessions at import: the
    /// explicit match. A session linked by model to this camera becomes
    /// confirmed on it; a session already confirmed on it is left as it is.
    /// A session linked to another camera, by model or by confirmation, is
    /// never changed: an import does not re-link. Each written session's
    /// decision revision advances; the fresh expectations come back in
    /// input order.
    ///
    /// A session already confirmed on this camera is success whatever
    /// revision `expected` holds, and comes back with its current revisions.
    ///
    /// # Errors
    /// `NotFound` for an unknown camera or session; `Conflict` (with
    /// successors for a superseded session) for stale expectations, and
    /// with none for a session linked to another camera.
    pub async fn confirm_session_camera(
        &self,
        expected: &[ExpectedSession],
        camera_id: Uuid,
    ) -> Result<Vec<ExpectedSession>> {
        let confirmed = write_txn!(self, |conn| {
            load_camera(conn, camera_id).await?;
            let mut seen = BTreeSet::new();
            if expected.is_empty() || !expected.iter().all(|item| seen.insert(item.session_id)) {
                return Err(LibraryError::InvalidInput(
                    "expected sessions must be unique and non-empty".into(),
                ));
            }
            // A session already confirmed on this camera is idempotent
            // success, whatever revision the caller holds: only a superseded
            // session or another camera conflicts.
            let mut held = Vec::with_capacity(expected.len());
            let mut rest = Vec::new();
            for item in expected {
                let row = load_session_row(conn, item.session_id).await?;
                let same = row.superseded_by.is_none()
                    && matches!(
                        load_session_camera_link(conn, item.session_id).await?,
                        Some(CameraLink { camera_id: held, basis: CameraBasis::Confirmed })
                            if held == camera_id
                    );
                held.push(same.then_some(ExpectedSession {
                    session_id: row.session.id,
                    grouping_revision: row.session.grouping_revision,
                    decision_revision: row.session.decision_revision,
                }));
                if !same {
                    rest.push(item.clone());
                }
            }
            let sessions = if rest.is_empty() {
                Vec::new()
            } else {
                check_expected_sessions(conn, &rest).await?
            };
            let link = CameraLink { camera_id, basis: CameraBasis::Confirmed };
            let mut written = Vec::with_capacity(sessions.len());
            for session in sessions {
                // An existing link is never moved to another camera, however
                // it was made; the same confirmed camera changes nothing.
                match load_session_camera_link(conn, session.id).await? {
                    Some(CameraLink { camera_id: held, basis: CameraBasis::Confirmed })
                        if held == camera_id =>
                    {
                        written.push(ExpectedSession {
                            session_id: session.id,
                            grouping_revision: session.grouping_revision,
                            decision_revision: session.decision_revision,
                        });
                        continue;
                    }
                    Some(CameraLink { camera_id: held, .. }) if held != camera_id => {
                        return Err(LibraryError::Conflict {
                            id: session.id,
                            current: session.decision_revision,
                            successors: Vec::new(),
                        });
                    }
                    _ => {}
                }
                write_session_camera(conn, session.id, link).await?;
                let decision_revision = session.decision_revision + 1;
                sqlx::query("UPDATE sessions SET decision_revision = ?1 WHERE id = ?2")
                    .bind(db_revision(decision_revision)?)
                    .bind(session.id.to_string())
                    .execute(&mut *conn)
                    .await?;
                written.push(ExpectedSession {
                    session_id: session.id,
                    grouping_revision: session.grouping_revision,
                    decision_revision,
                });
            }
            let mut written = written.into_iter();
            held.into_iter().filter_map(|same| same.or_else(|| written.next())).collect()
        });
        Ok(confirmed)
    }
}

/// Trimmed copies of the cameras to save, each listed once.
fn normalized(cameras: &[Camera]) -> Result<Vec<Camera>> {
    if cameras.is_empty() {
        return Err(LibraryError::InvalidInput("no camera to save".into()));
    }
    let mut ids = BTreeSet::new();
    cameras
        .iter()
        .enumerate()
        .map(|(index, camera)| {
            if !ids.insert(camera.id) {
                return Err(LibraryError::invalid_field(
                    &format!("{index}.id"),
                    format!("camera {} is listed twice", camera.id),
                ));
            }
            let normalized = Camera {
                model: camera.model.trim().to_owned(),
                alias: camera.alias.as_deref().map(|alias| alias.trim().to_owned()),
                ..camera.clone()
            };
            normalized.validate().map_err(|error| error.within_field(&index.to_string()))?;
            Ok(normalized)
        })
        .collect()
}

/// Write saved cameras. Their aliases are released first, so two cameras
/// can swap aliases in one save without tripping the unique alias key.
async fn write_cameras(conn: &mut SqliteConnection, cameras: &[Camera]) -> Result<()> {
    for camera in cameras {
        sqlx::query("UPDATE cameras SET alias = NULL, alias_key = NULL WHERE id = ?1")
            .bind(camera.id.to_string())
            .execute(&mut *conn)
            .await?;
    }
    let updated_at = now()?;
    for camera in cameras {
        sqlx::query(
            "INSERT INTO cameras (id, model, model_key, alias, alias_key, no_darks, no_bias, \
             color_kind, pixel_size_um, sensor_width_px, sensor_height_px, revision, \
             updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13) \
             ON CONFLICT (id) DO UPDATE SET model = excluded.model, \
             model_key = excluded.model_key, alias = excluded.alias, \
             alias_key = excluded.alias_key, no_darks = excluded.no_darks, \
             no_bias = excluded.no_bias, color_kind = excluded.color_kind, \
             pixel_size_um = excluded.pixel_size_um, \
             sensor_width_px = excluded.sensor_width_px, \
             sensor_height_px = excluded.sensor_height_px, revision = excluded.revision, \
             updated_at = excluded.updated_at",
        )
        .bind(camera.id.to_string())
        .bind(&camera.model)
        .bind(camera.model_key())
        .bind(camera.alias.as_deref())
        .bind(camera.alias_key())
        .bind(camera.no_darks)
        .bind(camera.no_bias)
        .bind(camera.color_kind.as_ref().map(to_text).transpose()?)
        .bind(camera.pixel_size_um)
        .bind(camera.sensor_width_px)
        .bind(camera.sensor_height_px)
        .bind(db_revision(camera.revision)?)
        .bind(&updated_at)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

fn camera_from_row(row: &SqliteRow) -> Result<Camera> {
    Ok(Camera {
        id: parse_uuid(&row.try_get::<String, _>("id")?)?,
        model: row.try_get("model")?,
        alias: row.try_get("alias")?,
        no_darks: row.try_get("no_darks")?,
        no_bias: row.try_get("no_bias")?,
        color_kind: row
            .try_get::<Option<String>, _>("color_kind")?
            .as_deref()
            .map(from_text)
            .transpose()?,
        pixel_size_um: row.try_get("pixel_size_um")?,
        sensor_width_px: row.try_get("sensor_width_px")?,
        sensor_height_px: row.try_get("sensor_height_px")?,
        revision: revision(row.try_get("revision")?)?,
    })
}

/// Every camera of the rigs, by model and then alias.
pub async fn load_cameras(conn: &mut SqliteConnection) -> Result<Vec<Camera>> {
    let rows = sqlx::query("SELECT * FROM cameras ORDER BY model_key, alias_key, id")
        .fetch_all(&mut *conn)
        .await?;
    rows.iter().map(camera_from_row).collect()
}

/// One camera; `NotFound` for an unknown id.
pub async fn load_camera(conn: &mut SqliteConnection, id: Uuid) -> Result<Camera> {
    let row = sqlx::query("SELECT * FROM cameras WHERE id = ?1")
        .bind(id.to_string())
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| LibraryError::NotFound(format!("camera {id}")))?;
    camera_from_row(&row)
}

/// The link calibration taken with `model` makes: the camera the user chose
/// (the explicit match), else the one camera of that model. `None` while
/// the rigs hold no camera of the model, or several and none was chosen.
/// Calibration's import calls this inside its own transaction to write a
/// master's `camera_id`/`camera_basis`.
///
/// # Errors
/// `NotFound` for an unknown chosen camera.
pub async fn camera_link(
    conn: &mut SqliteConnection,
    model: Option<&str>,
    chosen: Option<Uuid>,
) -> Result<Option<CameraLink>> {
    if let Some(camera_id) = chosen {
        load_camera(conn, camera_id).await?;
        return Ok(Some(CameraLink { camera_id, basis: CameraBasis::Confirmed }));
    }
    let Some(model) = model else { return Ok(None) };
    Ok(Camera::resolve_model(&load_cameras(conn).await?, model).link())
}

/// A calibration session's camera link, if one was written.
pub async fn load_session_camera_link(
    conn: &mut SqliteConnection,
    session_id: Uuid,
) -> Result<Option<CameraLink>> {
    let row = sqlx::query("SELECT camera_id, basis FROM session_cameras WHERE session_id = ?1")
        .bind(session_id.to_string())
        .fetch_optional(&mut *conn)
        .await?;
    row.map(|row| {
        Ok(CameraLink {
            camera_id: parse_uuid(&row.try_get::<String, _>("camera_id")?)?,
            basis: from_text(&row.try_get::<String, _>("basis")?)?,
        })
    })
    .transpose()
}

/// The camera a raw set reads, as [`load_derived_camera`] derives it;
/// `None` both for a set that needs an answer and for one with no camera.
pub async fn load_effective_camera_link(
    conn: &mut SqliteConnection,
    session_id: Uuid,
) -> Result<Option<CameraLink>> {
    Ok(match load_derived_camera(conn, session_id).await? {
        DerivedCamera::Link(link) => Some(link),
        DerivedCamera::NeedsAnswer | DerivedCamera::Unset => None,
    })
}

/// What a raw set's camera derives to when read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DerivedCamera {
    /// A confirmed link, the import's answer, or a link by model.
    Link(CameraLink),
    /// Its import evidence is partial, pending or in conflict: only the
    /// user's confirmation settles it, never a link by model or a header.
    NeedsAnswer,
    /// No link and no import evidence.
    Unset,
}

/// The camera a raw set reads, derived when read (LIB-FR-26): a link the
/// user confirmed; else what its members' imports chose
/// ([`load_import_camera`]); else a link made by model; else unset. An
/// import never writes a set's link, so a frame one import transferred never
/// labels frames it did not. Import evidence that is partial, pending or in
/// conflict makes the set need an answer: it never falls back to a link by
/// model, a guess from the header that a camera edit after Start can point
/// elsewhere.
pub async fn load_derived_camera(
    conn: &mut SqliteConnection,
    session_id: Uuid,
) -> Result<DerivedCamera> {
    let stored = load_session_camera_link(conn, session_id).await?;
    if let Some(link @ CameraLink { basis: CameraBasis::Confirmed, .. }) = stored {
        return Ok(DerivedCamera::Link(link));
    }
    Ok(match load_import_camera(conn, session_id).await? {
        ImportCamera::One(camera_id) => {
            DerivedCamera::Link(CameraLink { camera_id, basis: CameraBasis::Confirmed })
        }
        ImportCamera::NeedsAnswer => DerivedCamera::NeedsAnswer,
        ImportCamera::None => stored.map_or(DerivedCamera::Unset, DerivedCamera::Link),
    })
}

/// What the import items of a session's members say about its camera.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImportCamera {
    /// No member holds an import answer.
    None,
    /// Every member's import chose this camera.
    One(Uuid),
    /// Some members hold an answer and others none, members disagree, the
    /// camera is gone, or a member's import has landed but is not indexed
    /// yet, so its answer is not readable.
    NeedsAnswer,
}

/// The camera the import items of every member asset of a session chose.
/// A member holds an answer from an indexed import item that chose a
/// camera for the asset it indexed, while the asset's current content
/// digest equals the digest that import transferred: a changed or replaced
/// file loses it. A member at the destination of a landed, unindexed item
/// that chose a camera is pending. Every member counts, trashed or not, so a
/// frame hidden for a while still holds its answer back.
// shortcut: scans import item JSON per read; index `indexedAsset` if import
// history grows large.
pub async fn load_import_camera(
    conn: &mut SqliteConnection,
    session_id: Uuid,
) -> Result<ImportCamera> {
    let rows: Vec<(String, Option<String>, i64)> = sqlx::query_as(
        "SELECT m.asset_id, \
         (SELECT json_group_array(DISTINCT json_extract(i.detail, '$.camera.chosen')) \
          FROM import_items i \
          WHERE json_extract(i.detail, '$.indexedAsset') = m.asset_id \
          AND json_extract(i.detail, '$.indexed') = 1 \
          AND json_extract(i.detail, '$.camera.chosen') IS NOT NULL \
          AND i.sha256 IS NOT NULL AND i.sha256 = a.content_sha256), \
         EXISTS (SELECT 1 FROM import_items i \
          WHERE i.destination_location_id = a.location_id AND i.destination_path = a.path_key \
          AND json_extract(i.detail, '$.landed') = 1 \
          AND json_extract(i.detail, '$.indexed') = 0 \
          AND i.phase NOT IN ('failed', 'uncertain') \
          AND json_extract(i.detail, '$.camera.chosen') IS NOT NULL) \
         FROM session_members m JOIN assets a ON a.id = m.asset_id \
         WHERE m.session_id = ?1",
    )
    .bind(session_id.to_string())
    .fetch_all(&mut *conn)
    .await?;
    if rows.iter().any(|(_, _, pending)| *pending != 0) {
        return Ok(ImportCamera::NeedsAnswer);
    }
    let mut answered = 0;
    let mut chosen = BTreeSet::new();
    for (_, cameras, _) in &rows {
        let cameras: Vec<String> =
            cameras.as_deref().map(from_json).transpose()?.unwrap_or_default();
        if !cameras.is_empty() {
            answered += 1;
        }
        chosen.extend(cameras);
    }
    if answered == 0 {
        return Ok(ImportCamera::None);
    }
    let [one] = chosen.iter().collect::<Vec<_>>()[..] else {
        return Ok(ImportCamera::NeedsAnswer);
    };
    if answered < rows.len() {
        return Ok(ImportCamera::NeedsAnswer);
    }
    let camera_id = parse_uuid(one)?;
    let exists: Option<i64> = sqlx::query_scalar("SELECT 1 FROM cameras WHERE id = ?1")
        .bind(camera_id.to_string())
        .fetch_optional(&mut *conn)
        .await?;
    Ok(exists.map_or(ImportCamera::NeedsAnswer, |_| ImportCamera::One(camera_id)))
}

/// The camera a session was taken with: the camera its raw set reads
/// ([`load_derived_camera`]), else, for a set with no link and no import
/// evidence, the camera of the rig version it recorded.
pub async fn load_session_camera(
    conn: &mut SqliteConnection,
    session_id: Uuid,
) -> Result<Option<Camera>> {
    let camera_id = match load_derived_camera(conn, session_id).await? {
        DerivedCamera::Link(link) => Some(link.camera_id),
        DerivedCamera::NeedsAnswer => None,
        DerivedCamera::Unset => load_session_rig_version(conn, session_id)
            .await?
            .and_then(|version| version.optics.camera_id),
    };
    match camera_id {
        Some(id) => Ok(Some(load_camera(conn, id).await?)),
        None => Ok(None),
    }
}

/// Link an unlinked session by its frames' camera model when that names one
/// camera; an existing link is returned unchanged.
pub async fn link_session_camera_by_model(
    conn: &mut SqliteConnection,
    session_id: Uuid,
) -> Result<Option<CameraLink>> {
    if let Some(link) = load_session_camera_link(conn, session_id).await? {
        return Ok(Some(link));
    }
    let model = current_member_assets(conn, session_id)
        .await?
        .into_iter()
        .find_map(|asset| asset.effective.camera);
    let link = camera_link(conn, model.as_deref(), None).await?;
    if let Some(link) = link {
        write_session_camera(conn, session_id, link).await?;
    }
    Ok(link)
}

/// Record a session's camera link, replacing the one it had.
pub async fn write_session_camera(
    conn: &mut SqliteConnection,
    session_id: Uuid,
    link: CameraLink,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO session_cameras (session_id, camera_id, basis, recorded_at) \
         VALUES (?1, ?2, ?3, ?4) ON CONFLICT (session_id) DO UPDATE SET \
         camera_id = excluded.camera_id, basis = excluded.basis, \
         recorded_at = excluded.recorded_at",
    )
    .bind(session_id.to_string())
    .bind(link.camera_id.to_string())
    .bind(to_text(&link.basis)?)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Upgrade a version 35 catalog to version 36, in the schema transaction: add
/// the cameras' Mono or OSC kind and sensor geometry. Each field takes the
/// value every rig whose latest version mounts the camera agrees on; rigs
/// that disagree, or none with a value, leave it unknown. No revision moves:
/// the values are ones the user already gave.
pub async fn upgrade_from_35(conn: &mut SqliteConnection) -> Result<()> {
    for statement in [
        "ALTER TABLE cameras ADD COLUMN color_kind TEXT \
         CHECK (color_kind IN ('mono', 'osc'))",
        "ALTER TABLE cameras ADD COLUMN pixel_size_um REAL \
         CHECK (pixel_size_um IS NULL OR pixel_size_um BETWEEN 4.9e-324 AND 1.7976931348623157e308)",
        "ALTER TABLE cameras ADD COLUMN sensor_width_px INTEGER \
         CHECK (sensor_width_px IS NULL OR sensor_width_px BETWEEN 1 AND 4294967295)",
        "ALTER TABLE cameras ADD COLUMN sensor_height_px INTEGER \
         CHECK (sensor_height_px IS NULL OR sensor_height_px BETWEEN 1 AND 4294967295)",
    ] {
        sqlx::query(statement).execute(&mut *conn).await?;
    }
    // Each column with the range the camera holds: a value the rigs agree on
    // outside it (infinite, or too wide for a u32) is left unknown, since the
    // camera cannot store it. Agreement counts every value the rigs hold.
    for (column, holds) in [
        ("color_kind", "IN ('mono', 'osc')"),
        ("pixel_size_um", "BETWEEN 4.9e-324 AND 1.7976931348623157e308"),
        ("sensor_width_px", "BETWEEN 1 AND 4294967295"),
        ("sensor_height_px", "BETWEEN 1 AND 4294967295"),
    ] {
        // `column` and `holds` are the fixed text above, never input.
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE cameras SET {column} = ( \
             SELECT CASE WHEN COUNT(DISTINCT e.{column}) = 1 AND MAX(e.{column}) {holds} \
             THEN MAX(e.{column}) END \
             FROM rig_versions v JOIN equipment e ON e.id = v.equipment_id \
             WHERE v.camera_id = cameras.id AND e.{column} IS NOT NULL \
             AND v.valid_from = (SELECT MAX(w.valid_from) FROM rig_versions w \
                                 WHERE w.equipment_id = v.equipment_id))"
        )))
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

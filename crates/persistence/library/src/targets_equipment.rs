// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Stored targets and equipment: validation, upsert and read-back of a target
//! record (with its aliases and cone search) and of an equipment row.

use std::collections::BTreeSet;

use platevault_model::{
    Equipment, LibraryError, Revision, TargetCandidate, TargetCone, TargetRecord,
};
use sqlx::sqlite::{SqliteConnection, SqliteRow};
use sqlx::Row;
use uuid::Uuid;

use super::{
    db_revision, from_json, from_text, now, parse_uuid, revision, to_json, to_text, Result,
};

pub fn validate_target(candidate: &TargetCandidate) -> Result<()> {
    if candidate.designation.trim().is_empty() {
        return Err(LibraryError::invalid_field("designation", "target designation is empty"));
    }
    if let Some(coordinates) = &candidate.coordinates {
        let invalid = |field| Err(LibraryError::invalid_field(field, "invalid target coordinates"));
        if !(0.0..360.0).contains(&coordinates.ra_deg) {
            return invalid("coordinates.raDeg");
        }
        if !(-90.0..=90.0).contains(&coordinates.dec_deg) {
            return invalid("coordinates.decDeg");
        }
        if coordinates.frame.trim().is_empty() {
            return invalid("coordinates.frame");
        }
    }
    let mut keys = BTreeSet::new();
    if let Some(size) = &candidate.angular_size {
        let positive = |value: f64| value.is_finite() && value > 0.0;
        if !positive(size.major_arcmin)
            || !size.minor_arcmin.is_none_or(positive)
            || !size.pa_deg.is_none_or(f64::is_finite)
        {
            return Err(LibraryError::invalid_field("angularSize", "invalid target angular size"));
        }
    }
    for (index, alias) in candidate.aliases.iter().enumerate() {
        if alias.normalized.is_empty() || !keys.insert(alias.normalized.as_str()) {
            return Err(LibraryError::invalid_field(
                &format!("aliases.{index}.normalized"),
                "alias keys must be non-empty and unique",
            ));
        }
    }
    Ok(())
}

pub async fn upsert_target(
    conn: &mut SqliteConnection,
    candidate: &TargetCandidate,
    decision_revision: Revision,
) -> Result<()> {
    let coordinates = candidate.coordinates.as_ref();
    let size = candidate.angular_size.as_ref();
    sqlx::query(
        "INSERT INTO targets (id, designation, common_name, object_type, ra_deg, dec_deg, frame, \
         provenance, provider_id, decision_revision, updated_at, size_major_arcmin, \
         size_minor_arcmin, size_pa_deg) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14) \
         ON CONFLICT (id) DO UPDATE SET \
         designation = excluded.designation, common_name = excluded.common_name, \
         object_type = excluded.object_type, ra_deg = excluded.ra_deg, dec_deg = excluded.dec_deg, \
         frame = excluded.frame, provenance = excluded.provenance, \
         provider_id = excluded.provider_id, decision_revision = excluded.decision_revision, \
         updated_at = excluded.updated_at, size_major_arcmin = excluded.size_major_arcmin, \
         size_minor_arcmin = excluded.size_minor_arcmin, size_pa_deg = excluded.size_pa_deg",
    )
    .bind(candidate.id.to_string())
    .bind(candidate.designation.trim())
    .bind(candidate.common_name.as_deref())
    .bind(candidate.object_type.as_str())
    .bind(coordinates.map(|value| value.ra_deg))
    .bind(coordinates.map(|value| value.dec_deg))
    .bind(coordinates.map(|value| value.frame.as_str()))
    .bind(to_json(&candidate.provenance)?)
    .bind(candidate.provider_id.as_deref())
    .bind(db_revision(decision_revision)?)
    .bind(now()?)
    .bind(size.map(|value| value.major_arcmin))
    .bind(size.and_then(|value| value.minor_arcmin))
    .bind(size.and_then(|value| value.pa_deg))
    .execute(&mut *conn)
    .await?;
    sqlx::query("DELETE FROM target_aliases WHERE target_id = ?1")
        .bind(candidate.id.to_string())
        .execute(&mut *conn)
        .await?;
    for (position, alias) in (0_i64..).zip(&candidate.aliases) {
        sqlx::query(
            "INSERT INTO target_aliases (target_id, normalized, text, kind, provenance, position) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )
        .bind(candidate.id.to_string())
        .bind(alias.normalized.as_str())
        .bind(alias.text.as_str())
        .bind(alias.kind.as_str())
        .bind(to_json(&alias.provenance)?)
        .bind(position)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

pub async fn load_target(conn: &mut SqliteConnection, id: Uuid) -> Result<TargetRecord> {
    #[cfg(feature = "test-counters")]
    super::test_pauses::target_read(id).await;
    let row = sqlx::query("SELECT * FROM targets WHERE id = ?1")
        .bind(id.to_string())
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| LibraryError::NotFound(format!("target {id}")))?;
    let aliases = sqlx::query(
        "SELECT text, normalized, kind, provenance FROM target_aliases WHERE target_id = ?1 \
         ORDER BY position",
    )
    .bind(id.to_string())
    .fetch_all(&mut *conn)
    .await?
    .iter()
    .map(|alias| {
        Ok(platevault_model::TargetAlias {
            text: alias.try_get("text")?,
            normalized: alias.try_get("normalized")?,
            kind: alias.try_get("kind")?,
            provenance: from_json(&alias.try_get::<String, _>("provenance")?)?,
        })
    })
    .collect::<Result<Vec<_>>>()?;
    let ra: Option<f64> = row.try_get("ra_deg")?;
    let dec: Option<f64> = row.try_get("dec_deg")?;
    let frame: Option<String> = row.try_get("frame")?;
    let coordinates = match (ra, dec, frame) {
        (Some(ra_deg), Some(dec_deg), Some(frame)) => {
            Some(platevault_model::SkyCoordinates { ra_deg, dec_deg, frame })
        }
        _ => None,
    };
    let angular_size = row.try_get::<Option<f64>, _>("size_major_arcmin")?.map(|major_arcmin| {
        Ok::<_, LibraryError>(platevault_model::AngularSize {
            major_arcmin,
            minor_arcmin: row.try_get("size_minor_arcmin")?,
            pa_deg: row.try_get("size_pa_deg")?,
        })
    });
    Ok(TargetRecord {
        candidate: TargetCandidate {
            id,
            designation: row.try_get("designation")?,
            aliases,
            common_name: row.try_get("common_name")?,
            object_type: row.try_get("object_type")?,
            coordinates,
            provenance: from_json(&row.try_get::<String, _>("provenance")?)?,
            provider_id: row.try_get("provider_id")?,
            angular_size: angular_size.transpose()?,
            catalogues: Vec::new(),
        },
        decision_revision: revision(row.try_get("decision_revision")?)?,
    })
}

pub async fn targets_in_cone(
    db: &mut SqliteConnection,
    cone: &TargetCone,
) -> Result<BTreeSet<Uuid>> {
    let rows = sqlx::query(
        "SELECT id, ra_deg, dec_deg FROM targets WHERE ra_deg IS NOT NULL \
         AND dec_deg BETWEEN ?1 AND ?2",
    )
    .bind(cone.dec_deg - cone.radius_deg)
    .bind(cone.dec_deg + cone.radius_deg)
    .fetch_all(&mut *db)
    .await?;
    let mut inside = BTreeSet::new();
    for row in &rows {
        let (ra, dec): (f64, f64) = (row.try_get("ra_deg")?, row.try_get("dec_deg")?);
        if within_cone(cone, ra, dec) {
            inside.insert(parse_uuid(&row.try_get::<String, _>("id")?)?);
        }
    }
    Ok(inside)
}

fn within_cone(cone: &TargetCone, ra_deg: f64, dec_deg: f64) -> bool {
    use skymath::{separation, Angle, Equatorial};
    let center =
        Equatorial::j2000(Angle::from_degrees(cone.ra_deg), Angle::from_degrees(cone.dec_deg));
    let point = Equatorial::j2000(Angle::from_degrees(ra_deg), Angle::from_degrees(dec_deg));
    match (center, point) {
        (Ok(center), Ok(point)) => separation(center, point).degrees() <= cone.radius_deg,
        _ => false,
    }
}

pub fn validate_equipment(equipment: &Equipment) -> Result<()> {
    if equipment.name.trim().is_empty() {
        return Err(LibraryError::invalid_field("name", "equipment name is empty"));
    }
    let positive = |value: Option<f64>| value.is_none_or(|value| value.is_finite() && value > 0.0);
    for (field, value) in
        [("focalLengthMm", equipment.focal_length_mm), ("pixelSizeUm", equipment.pixel_size_um)]
    {
        if !positive(value) {
            return Err(LibraryError::invalid_field(
                field,
                "equipment dimensions must be positive",
            ));
        }
    }
    for (field, value) in [
        ("sensorWidthPx", equipment.sensor_width_px),
        ("sensorHeightPx", equipment.sensor_height_px),
    ] {
        if value == Some(0) {
            return Err(LibraryError::invalid_field(field, "sensor size must be positive"));
        }
    }
    Ok(())
}

/// A rig whose latest version mounts a camera reads its kind and sensor from
/// that camera, so its own value is a fallback the save keeps as stored, never
/// read back: writing it must not change what the rig reads (§3.5).
macro_rules! keep_if_mounted {
    ($column:literal) => {
        concat!(
            "CASE WHEN (SELECT v.camera_id FROM rig_versions v \
             WHERE v.equipment_id = excluded.id ORDER BY v.valid_from DESC LIMIT 1) \
             IS NOT NULL THEN equipment.",
            $column,
            " ELSE excluded.",
            $column,
            " END"
        )
    };
}

pub async fn upsert_equipment(
    conn: &mut SqliteConnection,
    equipment: &Equipment,
    decision_revision: Revision,
) -> Result<()> {
    sqlx::query(concat!(
        "INSERT INTO equipment (id, name, camera, telescope, focal_length_mm, pixel_size_um, \
         sensor_width_px, sensor_height_px, color_kind, state, provenance, decision_revision, \
         updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13) \
         ON CONFLICT (id) DO UPDATE SET \
         name = excluded.name, camera = excluded.camera, telescope = excluded.telescope, \
         focal_length_mm = excluded.focal_length_mm, \
         pixel_size_um = ",
        keep_if_mounted!("pixel_size_um"),
        ", \
         sensor_width_px = ",
        keep_if_mounted!("sensor_width_px"),
        ", \
         sensor_height_px = ",
        keep_if_mounted!("sensor_height_px"),
        ", \
         color_kind = ",
        keep_if_mounted!("color_kind"),
        ", \
         state = excluded.state, provenance = excluded.provenance, \
         decision_revision = excluded.decision_revision, updated_at = excluded.updated_at"
    ))
    .bind(equipment.id.to_string())
    .bind(equipment.name.trim())
    .bind(equipment.camera.as_deref())
    .bind(equipment.telescope.as_deref())
    .bind(equipment.focal_length_mm)
    .bind(equipment.pixel_size_um)
    .bind(equipment.sensor_width_px)
    .bind(equipment.sensor_height_px)
    .bind(equipment.color_kind.as_ref().map(to_text).transpose()?)
    .bind(to_text(&equipment.state)?)
    .bind(to_json(&equipment.provenance)?)
    .bind(db_revision(decision_revision)?)
    .bind(now()?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// A rig row with the camera its latest version mounts: the camera's kind and
/// sensor geometry are the source, and the rig's own values stand only where
/// the camera has none or no version mounts a camera (PLAN-EQ-FR-02/05).
macro_rules! equipment_select {
    () => {
        "SELECT e.*, c.color_kind AS camera_color_kind, \
         c.pixel_size_um AS camera_pixel_size_um, c.sensor_width_px AS camera_sensor_width_px, \
         c.sensor_height_px AS camera_sensor_height_px FROM equipment e \
         LEFT JOIN cameras c ON c.id = (SELECT v.camera_id FROM rig_versions v \
         WHERE v.equipment_id = e.id ORDER BY v.valid_from DESC LIMIT 1)"
    };
}

pub async fn load_equipment(conn: &mut SqliteConnection, id: Uuid) -> Result<Equipment> {
    let row = sqlx::query(concat!(equipment_select!(), " WHERE e.id = ?1"))
        .bind(id.to_string())
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| LibraryError::NotFound(format!("equipment {id}")))?;
    equipment_from_row(&row)
}

/// Every saved rig, by name and then id.
pub async fn load_all_equipment(conn: &mut SqliteConnection) -> Result<Vec<Equipment>> {
    let rows = sqlx::query(concat!(equipment_select!(), " ORDER BY e.name, e.id"))
        .fetch_all(&mut *conn)
        .await?;
    rows.iter().map(equipment_from_row).collect()
}

fn equipment_from_row(row: &SqliteRow) -> Result<Equipment> {
    Ok(Equipment {
        id: parse_uuid(&row.try_get::<String, _>("id")?)?,
        name: row.try_get("name")?,
        camera: row.try_get("camera")?,
        telescope: row.try_get("telescope")?,
        focal_length_mm: row.try_get("focal_length_mm")?,
        pixel_size_um: camera_or_rig(row, "pixel_size_um")?,
        sensor_width_px: camera_or_rig(row, "sensor_width_px")?,
        sensor_height_px: camera_or_rig(row, "sensor_height_px")?,
        color_kind: camera_or_rig::<String>(row, "color_kind")?
            .as_deref()
            .map(from_text)
            .transpose()?,
        decision_revision: revision(row.try_get("decision_revision")?)?,
        state: from_text(&row.try_get::<String, _>("state")?)?,
        provenance: from_json(&row.try_get::<String, _>("provenance")?)?,
    })
}

/// A rig field from `equipment_select!`: the mounted camera's value, else
/// the rig's own.
fn camera_or_rig<'r, T>(row: &'r SqliteRow, column: &str) -> Result<Option<T>>
where
    T: sqlx::Decode<'r, sqlx::Sqlite> + sqlx::Type<sqlx::Sqlite>,
{
    let camera: Option<T> = row.try_get(format!("camera_{column}").as_str())?;
    match camera {
        Some(value) => Ok(Some(value)),
        None => Ok(row.try_get(column)?),
    }
}

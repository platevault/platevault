// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Decoders from catalog rows to model values: locations, assets and associations.

use platevault_model::{
    Asset, Association, AssociationKind, Availability, Location, LocationLifecycle, LocationRole,
};
use sqlx::sqlite::SqliteRow;
use sqlx::Row;

use super::{from_json, from_text, parse_uuid, path_from_key, revision, LocationFailure, Result};

/// The stored text of the dropped Results role (LIB-FR-32), decoded for a Retired row only.
pub const LEGACY_RESULTS_ROLE: &str = "results";

pub fn location_failure_from_row(row: &SqliteRow) -> Result<Option<LocationFailure>> {
    let availability: Availability = from_text(&row.try_get::<String, _>("availability")?)?;
    let reason: Option<String> = row.try_get("unavailable_reason")?;
    let recorded_at: Option<String> = row.try_get("unavailable_at")?;
    Ok(match (availability, reason, recorded_at) {
        (Availability::Available, _, _) | (_, None, _) | (_, _, None) => None,
        (availability, Some(reason), Some(recorded_at)) => {
            Some(LocationFailure { availability, reason, recorded_at })
        }
    })
}

pub fn location_from_row(row: &SqliteRow) -> Result<Location> {
    let lifecycle: LocationLifecycle = from_text(&row.try_get::<String, _>("lifecycle")?)?;
    let role_text: String = row.try_get("role")?;
    let role = if role_text == LEGACY_RESULTS_ROLE && lifecycle == LocationLifecycle::Retired {
        // shortcut: the dropped Results role has no variant, so its retired history
        // row reads as Captures. Every consumer of a role also requires an Active
        // location; remove this with the last catalog that stored `results`.
        LocationRole::Captures
    } else {
        from_text(&role_text)?
    };
    Ok(Location {
        id: parse_uuid(&row.try_get::<String, _>("id")?)?,
        name: row.try_get("name")?,
        path: path_from_key(&row.try_get::<Vec<u8>, _>("path_key")?)?,
        role,
        identity: from_json(&row.try_get::<String, _>("identity")?)?,
        decision_revision: revision(row.try_get("decision_revision")?)?,
        availability: from_text(&row.try_get::<String, _>("availability")?)?,
        free_bytes: None,
        used_bytes: None,
        low_space: None,
        last_observed_at: row.try_get("last_observed_at")?,
        lifecycle,
        volume_kind: from_text(&row.try_get::<String, _>("volume_kind")?)?,
    })
}

/// A copy's availability as reads report it, from its stored state and its
/// location's (`asset_sql!` columns).
pub fn read_availability(row: &SqliteRow) -> Result<Availability> {
    let stored: Availability = from_text(&row.try_get::<String, _>("availability")?)?;
    let location: Availability = from_text(&row.try_get::<String, _>("location_availability")?)?;
    let lifecycle: LocationLifecycle = from_text(&row.try_get::<String, _>("location_lifecycle")?)?;
    // A Trashed copy reads Trashed whatever its location reads: the user moved it
    // to the OS Trash, so that wins even over a retired location. Otherwise a
    // retired location's copies read Retired, never Missing; the stored state
    // stays as their last observation.
    Ok(match (lifecycle, location, stored) {
        (_, _, Availability::Trashed) => Availability::Trashed,
        (LocationLifecycle::Retired, _, _) => Availability::Retired,
        (_, Availability::Available, stored) | (_, _, stored @ Availability::Missing) => stored,
        (_, location, _) => location,
    })
}

/// A copy as a scan judges it: with its stored item state instead of the state
/// reads report. A scan's first batch marks a remounted location observed only
/// after it decided which files to hash and restore, so until then the location
/// still reads Offline, which masks an item a scan found Unreadable or in an
/// identity conflict (the restore invariant at `restore_needs_read`).
pub fn scan_asset_from_row(row: &SqliteRow) -> Result<Asset> {
    let mut asset = asset_from_row(row)?;
    asset.availability = from_text(&row.try_get::<String, _>("availability")?)?;
    Ok(asset)
}

pub fn asset_from_row(row: &SqliteRow) -> Result<Asset> {
    let availability = read_availability(row)?;
    let quality_basis: Option<String> = row.try_get("quality_basis")?;
    Ok(Asset {
        id: parse_uuid(&row.try_get::<String, _>("id")?)?,
        location_id: parse_uuid(&row.try_get::<String, _>("location_id")?)?,
        relative_path: path_from_key(&row.try_get::<Vec<u8>, _>("path_key")?)?,
        fingerprint: from_json(&row.try_get::<String, _>("fingerprint")?)?,
        observation_revision: revision(row.try_get("observation_revision")?)?,
        decision_revision: revision(row.try_get("decision_revision")?)?,
        format: from_text(&row.try_get::<String, _>("format")?)?,
        availability,
        observed: from_json(&row.try_get::<String, _>("observed")?)?,
        effective: from_json(&row.try_get::<String, _>("effective")?)?,
        quality: from_text(&row.try_get::<String, _>("quality")?)?,
        quality_basis: quality_basis.as_deref().map(from_json).transpose()?,
        verification_pending: row.try_get::<i64, _>("verification_pending")? == 1,
        last_observed_at: row.try_get("last_observed_at")?,
        last_verified_at: row.try_get("last_verified_at")?,
    })
}

pub fn association_from_row(row: &SqliteRow) -> Result<Association> {
    let kind: AssociationKind = from_text(&row.try_get::<String, _>("kind")?)?;
    let subject: Option<String> = match kind {
        AssociationKind::Target => row.try_get("target_id")?,
        AssociationKind::Equipment => row.try_get("equipment_id")?,
    };
    Ok(Association {
        session_id: parse_uuid(&row.try_get::<String, _>("session_id")?)?,
        kind,
        subject_id: subject.as_deref().map(parse_uuid).transpose()?,
        state: from_text(&row.try_get::<String, _>("state")?)?,
        evidence: from_json(&row.try_get::<String, _>("evidence")?)?,
        provenance: from_json(&row.try_get::<String, _>("provenance")?)?,
        observation_basis: from_json(&row.try_get::<String, _>("observation_basis")?)?,
        decision_revision: revision(row.try_get("decision_revision")?)?,
        recorded: row
            .try_get::<Option<String>, _>("recorded")?
            .as_deref()
            .map(from_json)
            .transpose()?,
    })
}

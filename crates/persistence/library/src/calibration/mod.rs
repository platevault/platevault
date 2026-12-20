// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Calibration inputs (spec 068): Tier 1 calibration rows in the clean catalog.
//!
//! Raw sets, detected candidates and evaluations are recomputed on read from
//! one reader snapshot and never stored; reads hash nothing. Calibration is
//! matched at ingestion and pinned on the session (`sessions`). The product
//! rules arrive as a [`CalibrationRules`] implementation, the way the
//! grouping callback does, so the semantics stay pure and outside storage.

mod adoption;
mod contained_write;
mod custody;
pub use custody::{pinned_assets, pinned_calibration_kinds};
mod import_match;
mod inventory;
pub use inventory::{MasterChecks, MasterChecksState};
mod process;
mod sessions;
mod trash;
pub use trash::{MasterTrashBasis, MasterTrashVersion};

use std::collections::BTreeSet;

use platevault_model::{
    AdoptedMaster, ApplicableQuality, AssociationKind, AssociationState, Availability,
    CalibrationRules, CandidateRef, CaptureEvidence, CaptureKey, EvidenceField, InputForm,
    InputKind, InputState, LibraryError, MasterEvidence, MasterOrigin, MasterProvenance,
    NativePath, ObservationFingerprint, Revision,
};
use serde::{Deserialize, Serialize};
use sqlx::sqlite::{SqliteConnection, SqliteRow};
use sqlx::{Connection, Row};
use uuid::Uuid;

use super::{
    from_json, from_text, load_assets, load_associations, load_session_row, parse_uuid,
    path_from_key, revision, Catalog, Result, MAX_PAGE,
};

pub use adoption::{recover_adoptions, ImportRead, OfferRead, OwnCopyBasis, OwnCopyTrashAttempt};
pub use import_match::{ImportMatch, ImportVerdict};
pub use process::StoredMaster;
pub use sessions::camera_conflict;
pub use sessions::{
    calibration_arrived, calibration_queue, master_adopted, read_observations, rig_recorded,
    session_ingested, session_needs, sessions_needs, CalibrationPreview, DraftInput, DraftKind,
    DraftLight, HeldLight, ProjectDarkBasis, Receiver, Receiving,
};

// ---------------------------------------------------------------------------
// Wire types of the inventory reads
// ---------------------------------------------------------------------------

/// Filters of the inventory listing; a zero limit reads one full page.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InputQuery {
    #[serde(default)]
    pub kind: Option<InputKind>,
    #[serde(default)]
    pub form: Option<InputForm>,
    #[serde(default)]
    pub location_id: Option<Uuid>,
    /// Show hidden (CAL-FR-16): hidden masters are listed only when set.
    #[serde(default)]
    pub show_hidden: bool,
    #[serde(default)]
    pub offset: u32,
    #[serde(default)]
    pub limit: u32,
}

/// The listing groups: kind, camera, gain/offset, channel (flats) and
/// dimensions/binning. `None` is the unknown value, never a default.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct InputGroup {
    pub kind: InputKind,
    pub camera: Option<String>,
    pub gain: Option<String>,
    pub offset: Option<String>,
    pub channel: Option<String>,
    pub dimensions: Option<String>,
    pub binning: Option<String>,
}

/// One recorded copy of an input member.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct InputCopy {
    pub asset_id: Uuid,
    pub location_id: Uuid,
    pub relative_path: NativePath,
    pub availability: Availability,
    pub fingerprint: ObservationFingerprint,
    /// The asset's decision revision: with the fingerprint it is the `ExpectedAsset` an adoption review of a candidate names.
    pub decision_revision: Revision,
}

/// One logical capture (D16) of an input with every recorded copy.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct InputMember {
    pub member_key: Uuid,
    pub quality: ApplicableQuality,
    pub copies: Vec<InputCopy>,
}

/// One listed input: a raw set, an adopted master or a detected candidate.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct CalibrationInputSummary {
    pub input: CandidateRef,
    pub kind: InputKind,
    pub form: InputForm,
    pub group: InputGroup,
    pub evidence: CaptureEvidence,
    /// Evidence the kind's criteria need that this input does not record.
    pub missing: Vec<EvidenceField>,
    pub state: InputState,
    /// The master determination and its basis; `None` for a raw set.
    pub master: Option<MasterEvidence>,
    pub origin: Option<MasterOrigin>,
    /// An adopted master's provenance.
    pub provenance: Option<MasterProvenance>,
    /// Raw sets and adopted masters; a detected candidate never is.
    pub reusable: bool,
    pub location_ids: Vec<Uuid>,
    /// Every copy of the included members.
    pub member_assets: Vec<Uuid>,
    /// Whole-day age; populated only for dark/bias masters and candidates with capture dates.
    pub age_days: Option<u32>,
    /// Whether this dark/bias master or candidate exceeds the configured CAL-FR-15 threshold.
    pub old: bool,
    /// The cameras the records of an adopted master's bytes chose when they
    /// disagree, by name (`camera_for` is Conflict); empty otherwise. The user
    /// names one with `calibration_resolve_master_camera`.
    pub camera_conflict: Vec<CameraChoice>,
}

/// A camera the user can name for a master whose records chose several.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct CameraChoice {
    pub camera_id: Uuid,
    /// The camera's alias, else its model.
    pub name: String,
}

/// One input with its members and its Library-Unusable members.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct CalibrationInputDetail {
    #[serde(flatten)]
    pub summary: CalibrationInputSummary,
    pub members: Vec<InputMember>,
    pub excluded: Vec<InputMember>,
}

// ---------------------------------------------------------------------------
// Inventory and matching reads
// ---------------------------------------------------------------------------

impl Catalog {
    /// The last rehash of the adopted masters' copies, as a snapshot.
    pub(crate) fn master_checks(&self) -> MasterChecks {
        self.master_checks_at().0
    }

    /// [`Self::master_checks`] with the revision it was read at.
    pub(crate) fn master_checks_at(&self) -> (MasterChecks, u64) {
        let state = self.master_checks.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        (state.checks.clone().unwrap_or_default(), state.revision)
    }

    /// The revision of the last rehash that changed a master's check.
    pub(crate) fn master_revision(&self) -> u64 {
        self.master_checks.lock().unwrap_or_else(std::sync::PoisonError::into_inner).revision
    }

    /// Raw sets, adopted masters and detected candidates from indexed Active
    /// locations, in group order. Retired copies are omitted; offline members
    /// are counted with their last-observed state. Hashes and writes nothing.
    ///
    /// # Errors
    /// `PersistenceFailure` when the catalog cannot be read.
    pub async fn calibration_inputs<R: CalibrationRules + ?Sized>(
        &self,
        query: &InputQuery,
        rules: &R,
    ) -> Result<Vec<CalibrationInputSummary>> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let listed =
            Box::pin(inventory::list_inputs(&mut snapshot, rules, &self.master_checks())).await?;
        snapshot.rollback().await?;
        let limit = if query.limit == 0 { MAX_PAGE } else { query.limit.min(MAX_PAGE) };
        Ok(listed
            .into_iter()
            .map(|listed| listed.summary)
            .filter(|row| query.kind.is_none_or(|kind| row.kind == kind))
            .filter(|row| query.form.is_none_or(|form| row.form == form))
            .filter(|row| query.location_id.is_none_or(|id| row.location_ids.contains(&id)))
            .filter(|row| query.show_hidden || !row.state.hidden)
            .skip(query.offset as usize)
            .take(limit as usize)
            .collect())
    }

    /// One listed input with its members, excluded members and provenance.
    ///
    /// # Errors
    /// `NotFound` for an input that is not listed at that revision.
    pub async fn calibration_input<R: CalibrationRules + ?Sized>(
        &self,
        input: &CandidateRef,
        rules: &R,
    ) -> Result<CalibrationInputDetail> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let listed =
            Box::pin(inventory::list_inputs(&mut snapshot, rules, &self.master_checks())).await?;
        snapshot.rollback().await?;
        let listed = listed
            .into_iter()
            .find(|listed| listed.summary.input == *input)
            .ok_or_else(|| LibraryError::NotFound(format!("calibration input {input:?}")))?;
        Ok(CalibrationInputDetail {
            summary: listed.summary,
            members: listed.members,
            excluded: listed.excluded,
        })
    }
}

// ---------------------------------------------------------------------------
// Evidence helpers
// ---------------------------------------------------------------------------

/// The capture evidence of one light Session from the given member copies:
/// `None` unless the Session's own type is known to be a light.
pub async fn light_capture(
    conn: &mut SqliteConnection,
    session_id: Uuid,
    assets: &BTreeSet<Uuid>,
) -> Result<Option<CaptureEvidence>> {
    let row = load_session_row(conn, session_id).await?;
    let loaded = load_assets(conn, assets).await?;
    let Some(asset) = loaded
        .iter()
        .find(|asset| asset.availability != Availability::Retired)
        .or_else(|| loaded.first())
    else {
        return Ok(None);
    };
    if asset.effective.is_light() != Some(true) {
        return Ok(None);
    }
    Ok(Some(CaptureEvidence::from_metadata(
        &asset.effective,
        &corrected_fields(conn, asset.id).await?,
        night_of(&row.session.key).as_deref(),
        confirmed_equipment(conn, session_id).await?,
    )))
}

/// The `night` value of a `capture-v1` Session key, e.g. `2026-09-18@date-loc-noon`.
pub fn night_of(key: &CaptureKey) -> Option<String> {
    key.0
        .split('|')
        .find_map(|field| field.strip_prefix("night="))
        .map(|night| night.replace("%7C", "|").replace("%25", "%"))
}

/// The capture fields a reviewed correction set on this asset.
pub async fn corrected_fields(
    conn: &mut SqliteConnection,
    asset_id: Uuid,
) -> Result<BTreeSet<String>> {
    let fields: Vec<String> =
        sqlx::query_scalar("SELECT DISTINCT field FROM corrections WHERE asset_id = ?1")
            .bind(asset_id.to_string())
            .fetch_all(&mut *conn)
            .await?;
    Ok(fields.into_iter().collect())
}

/// The Session's Confirmed Equipment; suggested associations never count (R8).
pub async fn confirmed_equipment(
    conn: &mut SqliteConnection,
    session_id: Uuid,
) -> Result<Option<Uuid>> {
    Ok(load_associations(conn, session_id).await?.into_iter().find_map(|association| {
        (association.kind == AssociationKind::Equipment
            && association.state == AssociationState::Confirmed)
            .then_some(association.subject_id)
            .flatten()
    }))
}

/// Adopted masters with the indexed destination asset a scan recorded at the
/// master's location and path with the same digest.
macro_rules! master_sql {
    () => {
        "SELECT m.*, (SELECT a.id FROM assets a WHERE a.location_id = m.location_id \
         AND a.path_key = m.path_key AND a.content_sha256 = m.content_sha256) AS asset_id, \
         (SELECT v.master_id FROM adopted_master_versions v WHERE v.version_id = m.id) \
         AS version_of FROM adopted_masters m"
    };
}

/// Every adopted master, with its indexed destination asset when a scan
/// recorded the copy at its location and path with the same digest.
pub async fn load_masters(conn: &mut SqliteConnection) -> Result<Vec<AdoptedMaster>> {
    let rows = sqlx::query(concat!(master_sql!(), " ORDER BY m.id")).fetch_all(&mut *conn).await?;
    rows.iter().map(master_from_row).collect()
}

/// One adopted master by id.
pub async fn load_master(conn: &mut SqliteConnection, id: Uuid) -> Result<AdoptedMaster> {
    let row = sqlx::query(concat!(master_sql!(), " WHERE m.id = ?1"))
        .bind(id.to_string())
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| LibraryError::NotFound(format!("adopted master {id}")))?;
    master_from_row(&row)
}

pub fn master_from_row(row: &SqliteRow) -> Result<AdoptedMaster> {
    Ok(AdoptedMaster {
        id: parse_uuid(&row.try_get::<String, _>("id")?)?,
        revision: revision(row.try_get("revision")?)?,
        kind: from_text(&row.try_get::<String, _>("kind")?)?,
        location_id: parse_uuid(&row.try_get::<String, _>("location_id")?)?,
        relative_path: path_from_key(&row.try_get::<Vec<u8>, _>("path_key")?)?,
        fingerprint: from_json(&row.try_get::<String, _>("fingerprint")?)?,
        classification: from_json(&row.try_get::<String, _>("classification")?)?,
        observed: from_json(&row.try_get::<String, _>("observed")?)?,
        provenance: from_json(&row.try_get::<String, _>("provenance")?)?,
        asset_id: row
            .try_get::<Option<String>, _>("asset_id")?
            .as_deref()
            .map(parse_uuid)
            .transpose()?,
        hidden: row.try_get::<Option<String>, _>("hidden_at")?.is_some(),
        version_of: row
            .try_get::<Option<String>, _>("version_of")?
            .as_deref()
            .map(parse_uuid)
            .transpose()?,
    })
}

// After `master_sql!`, which it uses.
mod versions;

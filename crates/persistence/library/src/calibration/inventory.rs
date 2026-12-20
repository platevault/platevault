// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Raw sets, adopted masters and detected candidates from one reader snapshot.
//!
//! A raw set is a current Session's raw calibration frames, one member per
//! logical capture (D16); Library-Unusable members are listed as excluded and
//! master files of the same Session are candidates of their own (R3, R4). A
//! detected candidate is never reusable (R5). Retired and Trashed copies are not
//! listed.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use platevault_model::{
    AdoptedMaster, ApplicableQuality, Asset, Availability, CalibrationMasterAge, CalibrationRules,
    CandidateRef, CaptureEvidence, CaptureMetadata, Classification, EvidenceField, InputForm,
    InputKind, InputState, Location, LocationLifecycle, MasterOrigin, Session,
};
use sqlx::sqlite::SqliteConnection;
use uuid::Uuid;

use super::{
    corrected_fields, load_masters, night_of, CalibrationInputSummary, InputCopy, InputGroup,
    InputMember,
};
use crate::{
    capture_quality, load_assets, load_location, load_session_row, parse_uuid, path_key,
    session_availability, CaptureView, Result,
};

/// Current non-light candidates: every live (not Trashed) copy in an Active
/// location of a current Session.
const CURRENT_ASSETS: &str = "SELECT a.id, a.session_id FROM live_assets a \
    JOIN locations l ON l.id = a.location_id JOIN sessions s ON s.id = a.session_id \
    WHERE s.superseded_by IS NULL AND l.lifecycle = 'active' ORDER BY a.session_id, a.id";

/// Adopted masters whose library copy holds other bytes than the adoption
/// digest: an Available copy at the master's location and path records
/// another digest (CAL-FR-08). A copy with no recorded digest is not drifted.
const DRIFTED_MASTERS: &str = "SELECT m.id FROM adopted_masters m WHERE EXISTS \
    (SELECT 1 FROM assets a WHERE a.location_id = m.location_id AND a.path_key = m.path_key \
    AND a.availability = 'available' AND a.content_sha256 <> m.content_sha256)";

/// Adopted masters whose indexed library copy a scan recorded as Missing.
const MISSING_MASTERS: &str = "SELECT m.id FROM adopted_masters m WHERE EXISTS \
    (SELECT 1 FROM assets a WHERE a.location_id = m.location_id AND a.path_key = m.path_key \
    AND a.availability = 'missing')";

/// Why an adopted master's library copy can't be used (CAL-FR-08): it is
/// gone from a live location, or it holds other bytes than the adoption
/// digest. `Verified` records a rehash that read the adopted bytes from a
/// regular file: it clears what a scan recorded before, and only a
/// verified copy is newly pinned.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CopyCheck {
    Missing,
    Drifted,
    Verified,
}

/// The copy checks of adopted masters, by master id.
pub type MasterChecks = BTreeMap<Uuid, CopyCheck>;

/// The last rehash of the adopted masters' copies with its revision, which
/// grows each time a rehash changes a check. A match computed from one
/// revision is written only while that revision is still current, so an
/// older match never consumes the requeue of a newer check (CAL-AC-10).
#[derive(Debug, Default)]
pub struct MasterChecksState {
    /// `None` until the first rehash since the catalog opened.
    pub checks: Option<MasterChecks>,
    pub revision: u64,
}

/// Every adopted master whose copy can't be used: the copies a scan recorded
/// drifted, then `checked` (the last rehash of the copies, indexed or not),
/// then the copies a scan recorded Missing. A copy the last rehash verified
/// is usable whatever a scan recorded before it.
pub async fn copy_states(
    conn: &mut SqliteConnection,
    checked: &MasterChecks,
) -> Result<MasterChecks> {
    let mut states = MasterChecks::new();
    let drifted: Vec<String> = sqlx::query_scalar(DRIFTED_MASTERS).fetch_all(&mut *conn).await?;
    for id in drifted {
        states.insert(parse_uuid(&id)?, CopyCheck::Drifted);
    }
    states.extend(checked.iter().map(|(id, check)| (*id, *check)));
    let missing: Vec<String> = sqlx::query_scalar(MISSING_MASTERS).fetch_all(&mut *conn).await?;
    for id in missing {
        let id = parse_uuid(&id)?;
        if checked.get(&id) != Some(&CopyCheck::Verified) {
            states.insert(id, CopyCheck::Missing);
        }
    }
    states.retain(|_, check| *check != CopyCheck::Verified);
    Ok(states)
}

/// One listed input with the members it binds.
pub struct Listed {
    pub summary: CalibrationInputSummary,
    pub members: Vec<InputMember>,
    pub excluded: Vec<InputMember>,
}

const fn form_rank(form: InputForm) -> u8 {
    match form {
        InputForm::RawSet => 0,
        InputForm::Master => 1,
        InputForm::Candidate => 2,
    }
}

fn listing_order(left: &Listed, right: &Listed) -> Ordering {
    let (left, right) = (&left.summary, &right.summary);
    left.group
        .cmp(&right.group)
        .then_with(|| form_rank(left.form).cmp(&form_rank(right.form)))
        .then_with(|| left.input.id().cmp(&right.input.id()))
}

/// Every listed input in group order. `checked` holds the last rehash of
/// the adopted masters' copies ([`copy_states`]).
pub async fn list_inputs<R: CalibrationRules + ?Sized>(
    conn: &mut SqliteConnection,
    rules: &R,
    checked: &MasterChecks,
) -> Result<Vec<Listed>> {
    let today = time::OffsetDateTime::now_utc().date();
    let old_after_days = crate::workflow_settings::read_workflow_settings(conn)
        .await?
        .0
        .calibration
        .old_master_after_days;
    let mut locations = HashMap::new();
    let masters = load_masters(conn).await?;
    // An adopted master's indexed destination and its source are never new candidates (R16).
    let destinations: BTreeSet<(Uuid, Vec<u8>)> =
        masters.iter().map(|m| (m.location_id, path_key(&m.relative_path))).collect();
    let sources: BTreeSet<Uuid> =
        masters.iter().filter_map(|m| m.provenance.source.asset_id).collect();
    let states = copy_states(conn, checked).await?;
    let newest = newest_capture_by_record(&masters);
    let mut listed = Vec::new();
    for master in masters {
        let location = cached_location(conn, &mut locations, master.location_id).await?;
        if location.lifecycle == LocationLifecycle::Active {
            let state = states.get(&master.id).copied();
            let record = master.version_of.unwrap_or(master.id);
            let captured = newest.get(&record).copied();
            // shortcut: one read per master; fold into one read when a library holds thousands.
            let conflict =
                Box::pin(super::adoption::camera::conflicting_cameras(conn, master.id)).await?;
            let mut one = master_listed(master, &location, state, captured, today, old_after_days);
            one.summary.camera_conflict = conflict;
            listed.push(one);
        }
    }

    let by_session = classified_by_session(conn, rules, &destinations).await?;
    let classified: Vec<Asset> =
        by_session.values().flatten().map(|(asset, _)| asset.clone()).collect();
    let session_ids: Vec<Uuid> = by_session.keys().copied().collect();
    let view = CaptureView::read(conn, &session_ids, &classified).await?;
    for (session_id, entries) in by_session {
        let session = load_session_row(conn, session_id).await?.session;
        let (masters, raw): (Vec<_>, Vec<_>) =
            entries.into_iter().partition(|(_, classification)| classification.master.is_some());
        if let Some((_, first)) = raw.first() {
            let kind = first.kind;
            let assets: Vec<Asset> = raw.into_iter().map(|(asset, _)| asset).collect();
            listed.push(raw_set(conn, &view, &session, kind, &assets).await?);
        }
        for (asset, classification) in masters {
            if !sources.contains(&asset.id) {
                let location = cached_location(conn, &mut locations, asset.location_id).await?;
                listed.push(
                    candidate(
                        conn,
                        &session,
                        &location,
                        asset,
                        classification,
                        today,
                        old_after_days,
                    )
                    .await?,
                );
            }
        }
    }
    listed.sort_by(listing_order);
    Ok(listed)
}

/// The current assets `rules` classify as calibration, grouped by session,
/// leaving out adopted masters' indexed `destinations`.
async fn classified_by_session<R: CalibrationRules + ?Sized>(
    conn: &mut SqliteConnection,
    rules: &R,
    destinations: &BTreeSet<(Uuid, Vec<u8>)>,
) -> Result<BTreeMap<Uuid, Vec<(Asset, Classification)>>> {
    let rows: Vec<(String, String)> = sqlx::query_as(CURRENT_ASSETS).fetch_all(&mut *conn).await?;
    let mut session_of = HashMap::with_capacity(rows.len());
    for (asset, session) in &rows {
        session_of.insert(parse_uuid(asset)?, parse_uuid(session)?);
    }
    let ids: BTreeSet<Uuid> = session_of.keys().copied().collect();
    let mut by_session: BTreeMap<Uuid, Vec<(Asset, Classification)>> = BTreeMap::new();
    for asset in load_assets(conn, &ids).await? {
        if destinations.contains(&(asset.location_id, path_key(&asset.relative_path))) {
            continue;
        }
        if let Some(classification) = rules.classify(&asset.effective, &asset.relative_path) {
            by_session.entry(session_of[&asset.id]).or_default().push((asset, classification));
        }
    }
    Ok(by_session)
}

async fn cached_location(
    conn: &mut SqliteConnection,
    cache: &mut HashMap<Uuid, Location>,
    id: Uuid,
) -> Result<Location> {
    if let Some(location) = cache.get(&id) {
        return Ok(location.clone());
    }
    let location = load_location(conn, id).await?;
    cache.insert(id, location.clone());
    Ok(location)
}

fn group(kind: InputKind, evidence: &CaptureEvidence) -> InputGroup {
    let value = |field| evidence.get(field).map(|v| v.value.clone());
    let pair = |a, b| Some(format!("{}x{}", value(a)?, value(b)?));
    InputGroup {
        kind,
        camera: value(EvidenceField::Camera),
        gain: value(EvidenceField::Gain),
        offset: value(EvidenceField::Offset),
        channel: if kind == InputKind::Flat { value(EvidenceField::Filter) } else { None },
        dimensions: pair(EvidenceField::Width, EvidenceField::Height),
        binning: pair(EvidenceField::BinningX, EvidenceField::BinningY),
    }
}

/// Evidence the kind's criteria compare that this input does not record. A
/// flat's optical train needs TELESCOP and FOCALLEN only without Confirmed
/// Equipment (R8).
fn missing(kind: InputKind, evidence: &CaptureEvidence) -> Vec<EvidenceField> {
    let mut needed = vec![
        EvidenceField::Camera,
        EvidenceField::Width,
        EvidenceField::Height,
        EvidenceField::BinningX,
        EvidenceField::BinningY,
        EvidenceField::Gain,
        EvidenceField::Offset,
    ];
    match kind {
        InputKind::Dark => needed.extend([EvidenceField::Exposure, EvidenceField::SetTemperature]),
        InputKind::Flat => {
            needed.push(EvidenceField::Filter);
            if evidence.confirmed_equipment.is_none() {
                needed.extend([EvidenceField::Telescope, EvidenceField::FocalLength]);
            }
        }
        InputKind::Bias => {}
    }
    needed.into_iter().filter(|field| evidence.get(*field).is_none()).collect()
}

fn input_copy(asset: &Asset) -> InputCopy {
    InputCopy {
        asset_id: asset.id,
        location_id: asset.location_id,
        relative_path: asset.relative_path.clone(),
        availability: asset.availability,
        fingerprint: asset.fingerprint.clone(),
        decision_revision: asset.decision_revision,
    }
}

fn count(items: usize) -> u64 {
    u64::try_from(items).unwrap_or(u64::MAX)
}

/// The raw set of `session`: its raw frames grouped into logical captures.
async fn raw_set(
    conn: &mut SqliteConnection,
    view: &CaptureView,
    session: &Session,
    kind: InputKind,
    assets: &[Asset],
) -> Result<Listed> {
    let mut members = Vec::new();
    let mut excluded = Vec::new();
    let mut included_copies: Vec<Asset> = Vec::new();
    let mut excluded_copies: Vec<Asset> = Vec::new();
    let mut evidence_asset = None;
    for (key, present) in view.group(assets) {
        let mut copies: Vec<&Asset> = view
            .copies_of(&key)
            .into_iter()
            .filter(|copy| {
                !matches!(copy.availability, Availability::Retired | Availability::Trashed)
            })
            .collect();
        if copies.is_empty() {
            copies.clone_from(&present);
        }
        let quality = capture_quality(&copies);
        let member = InputMember {
            member_key: parse_uuid(&key)?,
            quality,
            copies: copies.iter().map(|copy| input_copy(copy)).collect(),
        };
        if quality == ApplicableQuality::Unusable {
            excluded_copies.extend(copies.iter().map(|copy| (*copy).clone()));
            excluded.push(member);
        } else {
            evidence_asset =
                evidence_asset.or_else(|| present.first().map(|asset| (*asset).clone()));
            included_copies.extend(copies.iter().map(|copy| (*copy).clone()));
            members.push(member);
        }
    }
    let evidence_asset = evidence_asset.unwrap_or_else(|| assets[0].clone());
    let evidence = CaptureEvidence::from_metadata(
        &evidence_asset.effective,
        &corrected_fields(conn, evidence_asset.id).await?,
        night_of(&session.key).as_deref(),
        super::confirmed_equipment(conn, session.id).await?,
    );
    let available = members
        .iter()
        .filter(|member| member.copies.iter().any(|c| c.availability == Availability::Available))
        .count();
    let availability = session_availability(if included_copies.is_empty() {
        &excluded_copies
    } else {
        &included_copies
    });
    let location_ids: BTreeSet<Uuid> =
        included_copies.iter().chain(&excluded_copies).map(|copy| copy.location_id).collect();
    let summary = CalibrationInputSummary {
        input: CandidateRef::RawSet {
            session_id: session.id,
            grouping_revision: session.grouping_revision,
        },
        kind,
        form: InputForm::RawSet,
        group: group(kind, &evidence),
        missing: missing(kind, &evidence),
        state: InputState {
            availability,
            members: count(members.len()),
            available_members: count(available),
            excluded_members: count(excluded.len()),
            superseded: false,
            drifted: false,
            hidden: false,
        },
        evidence,
        master: None,
        origin: None,
        provenance: None,
        reusable: true,
        location_ids: location_ids.into_iter().collect(),
        member_assets: included_copies.iter().map(|copy| copy.id).collect(),
        age_days: None,
        old: false,
        camera_conflict: Vec::new(),
    };
    Ok(Listed { summary, members, excluded })
}

fn capture_date(observed: &CaptureMetadata) -> Option<time::Date> {
    super::sessions::header_date(observed.date_obs.as_deref())
        .or_else(|| super::sessions::header_date(observed.date_local.as_deref()))
}

/// The newest version's capture date of each master record, keyed by the
/// record's id (CAL-FR-15): a record is as old as its newest version.
fn newest_capture_by_record(masters: &[AdoptedMaster]) -> HashMap<Uuid, time::Date> {
    let mut newest = HashMap::new();
    for master in masters {
        if let Some(date) = capture_date(&master.observed) {
            let record = master.version_of.unwrap_or(master.id);
            newest.entry(record).and_modify(|d| *d = date.max(*d)).or_insert(date);
        }
    }
    newest
}

fn master_age(
    kind: InputKind,
    captured: Option<time::Date>,
    today: time::Date,
    old_after_days: u32,
) -> Option<CalibrationMasterAge> {
    if !matches!(kind, InputKind::Dark | InputKind::Bias) {
        return None;
    }
    let captured = captured?;
    Some(CalibrationMasterAge::from_capture_date(captured, today, old_after_days))
}

/// A detected master: labelled with its evidence basis and origin, never reusable.
async fn candidate(
    conn: &mut SqliteConnection,
    session: &Session,
    location: &Location,
    asset: Asset,
    classification: Classification,
    today: time::Date,
    old_after_days: u32,
) -> Result<Listed> {
    let evidence = CaptureEvidence::from_metadata(
        &asset.effective,
        &corrected_fields(conn, asset.id).await?,
        night_of(&session.key).as_deref(),
        None,
    );
    let kind = classification.kind;
    let age = master_age(kind, capture_date(&asset.effective), today, old_after_days);
    let available = asset.availability == Availability::Available;
    let summary = CalibrationInputSummary {
        input: CandidateRef::Candidate { asset_id: asset.id },
        kind,
        form: InputForm::Candidate,
        group: group(kind, &evidence),
        missing: missing(kind, &evidence),
        state: InputState {
            availability: asset.availability,
            members: 1,
            available_members: u64::from(available),
            excluded_members: 0,
            superseded: false,
            drifted: false,
            hidden: false,
        },
        evidence,
        master: classification.master,
        origin: Some(MasterOrigin::Location {
            location_id: location.id,
            location_name: location.name.clone(),
            relative_path: asset.relative_path.clone(),
        }),
        provenance: None,
        reusable: false,
        location_ids: vec![asset.location_id],
        member_assets: vec![asset.id],
        age_days: age.map(|age| age.days),
        old: age.is_some_and(|age| age.old),
        camera_conflict: Vec::new(),
    };
    let members = vec![InputMember {
        member_key: asset.id,
        quality: asset.applicable_quality(),
        copies: vec![input_copy(&asset)],
    }];
    Ok(Listed { summary, members, excluded: Vec::new() })
}

/// An adopted master: header evidence of the copied bytes only (R8, R16);
/// Missing while its copy is gone from a live location and `drifted` while
/// it holds other bytes (CAL-FR-08).
fn master_listed(
    master: AdoptedMaster,
    location: &Location,
    state: Option<CopyCheck>,
    captured: Option<time::Date>,
    today: time::Date,
    old_after_days: u32,
) -> Listed {
    let evidence = CaptureEvidence::from_metadata(&master.observed, &BTreeSet::new(), None, None);
    let kind = master.kind;
    let age = master_age(kind, captured, today, old_after_days);
    let availability = match (location.availability, state) {
        (Availability::Available, Some(CopyCheck::Missing)) => Availability::Missing,
        (availability, _) => availability,
    };
    let available = availability == Availability::Available;
    let summary = CalibrationInputSummary {
        input: CandidateRef::Master { master_id: master.id, revision: master.revision },
        kind,
        form: InputForm::Master,
        group: group(kind, &evidence),
        missing: missing(kind, &evidence),
        state: InputState {
            availability,
            members: 1,
            available_members: u64::from(available),
            excluded_members: 0,
            superseded: false,
            drifted: state == Some(CopyCheck::Drifted),
            hidden: master.hidden,
        },
        evidence,
        master: master.classification.master.clone(),
        origin: Some(master.provenance.origin.clone()),
        provenance: Some(master.provenance),
        reusable: true,
        location_ids: vec![master.location_id],
        member_assets: master.asset_id.into_iter().collect(),
        age_days: age.map(|age| age.days),
        old: age.is_some_and(|age| age.old),
        camera_conflict: Vec::new(),
    };
    Listed { summary, members: Vec::new(), excluded: Vec::new() }
}

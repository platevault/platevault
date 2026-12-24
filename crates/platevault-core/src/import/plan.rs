// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

#[allow(clippy::wildcard_imports)]
use super::*;

pub(super) fn preview_item(
    items: &mut [ImportItemRecord],
    id: Uuid,
    seq: u32,
) -> Result<&mut ImportItemRecord, LibraryError> {
    items
        .iter_mut()
        .find(|record| record.item.seq == seq)
        .ok_or_else(|| LibraryError::NotFound(format!("import {id} item {seq}")))
}

pub(super) fn clear_route(item: &mut ImportItem) {
    item.role = None;
    item.destination_location_id = None;
    item.destination_path = None;
    item.target_id = None;
    item.fallbacks = Vec::new();
    item.omitted = Vec::new();
    item.rig = None;
    item.unknown_filter = None;
    item.camera = None;
    item.duplicate = None;
    if !matches!(item.block, Some(ImportBlock::SourceMissing | ImportBlock::Unreadable { .. })) {
        item.block = None;
    }
}

/// Why a routed item is not Ready.
pub(super) enum Hold {
    Duplicate(ImportDuplicate),
    Block(ImportBlock),
}

impl Hold {
    pub(super) fn apply(self, item: &mut ImportItem) {
        match self {
            Self::Duplicate(duplicate) => {
                item.duplicate = Some(duplicate);
                item.phase = ImportItemPhase::Duplicate;
            }
            Self::Block(block) => {
                item.block = Some(block);
                item.phase = ImportItemPhase::Blocked;
            }
        }
    }
}

/// What routing one preview reads once and accumulates item by item.
pub(super) struct RouteContext<'a> {
    pub(super) locations: Vec<Location>,
    pub(super) writable: HashMap<Uuid, Writability>,
    pub(super) imported: HashMap<String, Uuid>,
    pub(super) choices: &'a [ImportChoice],
    /// The first item of each SHA-256 in this import.
    pub(super) first_copy: HashMap<String, (u32, NativePath)>,
    /// Destinations claimed by earlier items of this import.
    pub(super) claimed: HashMap<PathBuf, u32>,
    pub(super) rigs: HashMap<(String, Option<String>), Option<(ImportRig, RigFilters)>>,
    /// Each confirmed rig's versions, read once per routing.
    pub(super) versions: HashMap<Uuid, Vec<platevault_model::RigVersion>>,
    /// The rigs' cameras, read once per routing.
    pub(super) cameras: Vec<Camera>,
}

pub(super) const fn role_of(frame_type: NamingFrameType) -> LocationRole {
    match frame_type {
        NamingFrameType::Light => LocationRole::Captures,
        _ => LocationRole::Calibration,
    }
}

/// The location a role's items go to: the user's choice, else the only one.
pub(super) fn chosen_location<'a>(
    locations: &'a [Location],
    choices: &[ImportChoice],
    role: LocationRole,
) -> Result<&'a Location, ImportBlock> {
    let mut of_role = locations.iter().filter(|location| location.role == role);
    if let Some(choice) = choices.iter().find(|choice| choice.role == role) {
        if let Some(location) = of_role.clone().find(|location| location.id == choice.location_id) {
            return Ok(location);
        }
    }
    match (of_role.next(), of_role.next()) {
        (None, _) => Err(ImportBlock::MissingRole { role }),
        (Some(only), None) => Ok(only),
        (Some(_), Some(_)) => Err(ImportBlock::LocationNotChosen { role }),
    }
}

/// Whether each location can take new files: only its registered folder can,
/// so a location whose folder is not mounted reads not writable.
pub(super) async fn destination_writability(
    locations: &[Location],
) -> Result<HashMap<Uuid, Writability>, LibraryError> {
    let locations = locations.to_vec();
    blocking(move || {
        Ok(locations
            .iter()
            .map(|location| {
                let state = match mounted_root(location) {
                    Ok(root) => writability(&root),
                    Err(error) => Writability::NotWritable { detail: error.to_string() },
                };
                (location.id, state)
            })
            .collect())
    })
    .await
}

/// The header frame type (STO-IMP-FR-02): a calibration frame or master by
/// the calibration rules (IMAGETYP, stack count, then a labelled name
/// inference), else a single light by IMAGETYP. A file without IMAGETYP is
/// Unclassified: neither its name nor its stack count stands in for the
/// frame-type header.
pub fn classify(metadata: &CaptureMetadata, relative_path: &NativePath) -> Option<NamingFrameType> {
    if metadata.image_type.as_deref().is_none_or(|text| text.trim().is_empty()) {
        return None;
    }
    if let Some(found) = Rules.classify(metadata, relative_path) {
        let master = found.master.is_some();
        return Some(match (found.kind, master) {
            (InputKind::Bias, false) => NamingFrameType::Bias,
            (InputKind::Dark, false) => NamingFrameType::Dark,
            (InputKind::Flat, false) => NamingFrameType::Flat,
            (InputKind::Bias, true) => NamingFrameType::MasterBias,
            (InputKind::Dark, true) => NamingFrameType::MasterDark,
            (InputKind::Flat, true) => NamingFrameType::MasterFlat,
        });
    }
    let single = metadata.stack_count.is_none_or(|count| count <= 1);
    (matches!(metadata.image_type_evidence(), ImageTypeEvidence::Known(FrameType::Light)) && single)
        .then_some(NamingFrameType::Light)
}

/// The review sessions of a job's indexed lights ([`reviewed_members`]).
pub(super) struct Reviewed {
    /// Each indexed asset of a complete review session: its members.
    pub(super) complete: HashMap<Uuid, BTreeSet<Uuid>>,
    /// The decisions of the lights of a session a light will never join.
    pub(super) never: Vec<(u32, ImportDecisionKind)>,
    /// The indexed assets of a session still waiting on a light.
    pub(super) waiting: HashSet<Uuid>,
}

/// Each indexed light's session as the review showed it: the assets of every
/// light the job imports that was shown with it (the same `shown` binding).
/// A light shown alone, or a frame shown in no session, is its own.
///
/// Only a session whose every imported light is indexed is `reviewed`: one
/// still waiting on a light (to transfer, or on an offline destination) is
/// left to the pass that indexes it (`waiting`). One a light will never join
/// (it failed, or its copy changed) is not applied: each decision its
/// indexed lights carry is `never`, never a decision on the subset.
/// The items holding an Accept of the import's own raw set one of whose
/// frames is not indexed yet and still waits (Pending, or landed on an
/// offline destination): their decisions are left for the pass that indexes
/// it, never recorded as unapplied.
pub(super) fn accepts_waiting(items: &[ImportItemRecord], offline: &HashSet<Uuid>) -> HashSet<u32> {
    let waits = |seq: &u32| {
        items.iter().find(|record| record.item.seq == *seq).is_some_and(|record| {
            record.indexed_asset.is_none()
                && (record.item.phase == ImportItemPhase::Pending
                    || (record.item.landed
                        && record
                            .item
                            .destination_location_id
                            .is_some_and(|at| offline.contains(&at))))
        })
    };
    items
        .iter()
        .filter(|record| {
            record.item.calibration_choice.iter().any(|choice| {
                choice.choice == ImportCalibrationChoice::Accept
                    && choice.reviewed.as_ref().is_some_and(|input| input.items.iter().any(waits))
            })
        })
        .map(|record| record.item.seq)
        .collect()
}

pub(super) fn reviewed_members(items: &[ImportItemRecord], offline: &HashSet<Uuid>) -> Reviewed {
    #[derive(Default)]
    struct Group {
        members: BTreeSet<Uuid>,
        waiting: bool,
        never: bool,
    }
    // Whether the job imports the item at all: Start made it Pending.
    let imported = |record: &ImportItemRecord| {
        matches!(
            record.item.phase,
            ImportItemPhase::Pending
                | ImportItemPhase::Landed
                | ImportItemPhase::Copied
                | ImportItemPhase::Moved
                | ImportItemPhase::SourceKept
                | ImportItemPhase::Failed
                | ImportItemPhase::Uncertain
        )
    };
    let waiting = |record: &ImportItemRecord| {
        record.item.phase == ImportItemPhase::Pending
            || (record.item.landed
                && record.item.destination_location_id.is_some_and(|at| offline.contains(&at)))
    };
    let mut by_shown: HashMap<&DecisionBinding, Group> = HashMap::new();
    for record in items.iter().filter(|record| imported(record)) {
        let Some(shown) = &record.shown else { continue };
        let group = by_shown.entry(shown).or_default();
        match record.indexed_asset {
            Some(asset) => {
                group.members.insert(asset);
            }
            None if waiting(record) => group.waiting = true,
            None => group.never = true,
        }
    }
    let mut out = Reviewed { complete: HashMap::new(), never: Vec::new(), waiting: HashSet::new() };
    for record in items {
        let Some(asset) = record.indexed_asset else { continue };
        let Some(shown) = &record.shown else {
            out.complete.insert(asset, BTreeSet::from([asset]));
            continue;
        };
        let Some(group) = by_shown.get(shown) else { continue };
        if group.never {
            let seq = record.item.seq;
            for choice in &record.item.calibration_choice {
                if choice.choice != ImportCalibrationChoice::Later {
                    let kind = ImportDecisionKind::Calibration { input: choice.kind };
                    out.never.push((seq, kind));
                }
            }
            if record.item.target_id.is_some() {
                out.never.push((seq, ImportDecisionKind::Target));
            }
            for opt in &record.item.repin_opt_ins {
                out.never.push((seq, ImportDecisionKind::Repin { session_id: opt.session_id }));
            }
        } else if group.waiting {
            out.waiting.insert(asset);
        } else {
            out.complete.insert(asset, group.members.clone());
        }
    }
    out
}

/// A landed copy indexing found missing or replaced at its destination,
/// which was scanned just now: it keeps its transfer facts and falls short
/// as Uncertain with `DestinationChanged`, never a clean Settled.
pub(super) fn destination_changed(
    record: &ImportItemRecord,
    path: &NativePath,
) -> ImportItemRecord {
    let mut next = record.clone();
    let phase = next.item.phase;
    next.item.phase = ImportItemPhase::Uncertain;
    next.item.reason = Some(ItemReason::new(
        ReasonCode::DestinationChanged,
        format!(
            "the copy landed ({phase:?}), but the library has no frame with the identity \
             and bytes written at {}: it is missing, was replaced or was changed",
            path.display()
        ),
    ));
    next
}

/// The frame type review records on a frame: the user's type where it
/// differs from the header's classification. Indexing writes it as the
/// frame's IMAGETYP correction; Start keys sessions by it the same way.
pub(super) fn recorded_type(item: &ImportItem) -> Option<NamingFrameType> {
    item.user_type.filter(|typed| Some(*typed) != item.classification)
}

/// `metadata` with what review records on the frame applied, as the
/// frame reads once indexed: its [recorded type](recorded_type) and its
/// framing label. Start derives a frame's capture key from it.
pub(super) fn recorded_metadata(item: &ImportItem, metadata: &CaptureMetadata) -> CaptureMetadata {
    let mut metadata = metadata.clone();
    if let Some(frame_type) = recorded_type(item) {
        metadata.image_type = Some(image_type_text(frame_type).to_owned());
    }
    if let Some(label) = &item.framing_label {
        metadata.framing_label = Some(label.clone());
    }
    metadata
}

/// The IMAGETYP text a user-set frame type is recorded as.
pub(super) const fn image_type_text(frame_type: NamingFrameType) -> &'static str {
    match frame_type {
        NamingFrameType::Light => "Light",
        NamingFrameType::Flat => "Flat",
        NamingFrameType::Dark => "Dark",
        NamingFrameType::Bias => "Bias",
        NamingFrameType::MasterFlat => "Master Flat",
        NamingFrameType::MasterDark => "Master Dark",
        NamingFrameType::MasterBias => "Master Bias",
    }
}

/// What the nine naming tokens resolve from; absent values take fallbacks.
pub fn naming_metadata(metadata: &CaptureMetadata, frame_type: NamingFrameType) -> NamingMetadata {
    let number = |value: Option<f64>| {
        value.filter(|value| value.is_finite()).map(|value| (value + 0.0).to_string())
    };
    NamingMetadata {
        target: trimmed(metadata.object.as_deref()),
        filter: trimmed(metadata.filter.as_deref()),
        date: observing_night(metadata, None).map(|night| night.to_string()),
        frame_type: Some(frame_type.as_str().to_owned()),
        camera: trimmed(metadata.camera.as_deref()),
        exposure: number(metadata.exposure_seconds),
        gain: number(metadata.gain),
        binning: match (metadata.binning_x, metadata.binning_y) {
            (Some(x), Some(y)) => Some(format!("{x}x{y}")),
            _ => None,
        },
        set_temp: number(metadata.set_temperature_c),
    }
}

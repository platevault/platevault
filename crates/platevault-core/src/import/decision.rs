// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The one binding every decision of import review carries (STO-IMP-FR-03,
//! LIB-FR-24, spec 071 FR on input identity, scope and revision). A decision
//! records the digest of its exact subject as the user decided it: its own
//! value, the subject's members (seq and content SHA-256 each, and each
//! light's rig version), and the saved-Target generation or calibration
//! input where those apply. It applies only while its subject still has
//! that digest. Any other digest takes it back so it is asked again; a Leave
//! out is never taken back into the import, it holds the file until the
//! user answers for the file as it is now.
//!
//! [`held`] names every decision an item holds by destructuring the whole
//! [`ImportItem`], and every function here matches every
//! [`ImportDecisionKind`]: a field or kind added without a binding fails to
//! compile.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use platevault_model::{DecisionBinding, ImportDecision, ImportDecisionKind};
use sha2::{Digest, Sha256};

use super::{calibration, review};
use crate::{Camera, FramingMargins, ImportItem, ImportItemRecord, ImportRecord, TargetCandidate};

/// The inputs of one preview read, owned: the Settings margins, the saved
/// Targets at their generation, the cameras, and each raw calibration
/// frame's receivers for the items as they stood when read. Read once
/// (`Library::preview_inputs`) and never again within one read or edit.
pub(super) struct Inputs {
    pub defaults: FramingMargins,
    pub generation: u64,
    pub saved: Arc<Vec<TargetCandidate>>,
    pub cameras: Vec<Camera>,
    pub receiving: HashMap<u32, String>,
}

impl Inputs {
    /// The snapshot these inputs give a preview split with `margins`.
    pub fn snapshot<'a>(&'a self, margins: &'a FramingMargins) -> Snapshot<'a> {
        Snapshot {
            margins,
            generation: Some(self.generation),
            cameras: &self.cameras,
            started: false,
            receiving: &self.receiving,
        }
    }
}

/// The displayed token: a preview revision with the inputs it is shown
/// with, proven to show every item in the subject that revision recorded
/// ([`mark_shown`]). Only [`Token::check`] makes one, so a preview is
/// rendered, edited and started from inputs checked against what its
/// revision showed, never from a read of its own.
pub(super) struct Token {
    inputs: Inputs,
    margins: FramingMargins,
}

impl Token {
    /// The token of `record` shown with `inputs`; the inputs back when they
    /// would show some item in another subject than its revision recorded.
    pub fn check(record: &ImportRecord, inputs: Inputs) -> Result<Self, Inputs> {
        let margins = super::import_margins(&inputs.defaults, record);
        if view_moved(&record.items, &inputs.snapshot(&margins)) {
            return Err(inputs);
        }
        Ok(Self { inputs, margins })
    }

    /// The margins the revision's lights are shown split with.
    pub const fn margins(&self) -> &FramingMargins {
        &self.margins
    }

    pub const fn inputs(&self) -> &Inputs {
        &self.inputs
    }

    pub fn snapshot(&self) -> Snapshot<'_> {
        self.inputs.snapshot(&self.margins)
    }

    pub fn into_inputs(self) -> Inputs {
        self.inputs
    }
}

/// The inputs of one review read: the margins its lights split with, the
/// saved-Target generation (`None` where no Target is read), the cameras
/// raw calibration sets split by, and each raw calibration frame's
/// receivers: the library sessions its set is offered to, as the library
/// holds them now (`Library::receiving_subjects`).
#[derive(Clone, Copy)]
pub(super) struct Snapshot<'a> {
    pub margins: &'a FramingMargins,
    pub generation: Option<u64>,
    pub cameras: &'a [Camera],
    pub started: bool,
    pub receiving: &'a HashMap<u32, String>,
}

/// Every decision `item` holds. The whole item is destructured, so a field
/// added to [`ImportItem`] is classified here before it compiles.
pub(super) fn held(item: &ImportItem) -> Vec<ImportDecisionKind> {
    let ImportItem {
        seq: _,
        source_path: _,
        relative_path: _,
        size_bytes: _,
        sha256: _,
        image_type: _,
        classification: _,
        user_type,
        framing_label,
        target_choice,
        calibration_choice,
        repin_opt_ins,
        target_id: _,
        camera_choice,
        camera: _,
        excluded,
        role: _,
        destination_location_id: _,
        destination_path: _,
        fallbacks: _,
        omitted: _,
        rig: _,
        unknown_filter: _,
        phase: _,
        duplicate: _,
        block: _,
        reason: _,
        landed: _,
        indexed: _,
        answer_refusals: _,
    } = item;
    let mut kinds = Vec::new();
    if user_type.is_some() {
        kinds.push(ImportDecisionKind::FrameType);
    }
    if *excluded {
        kinds.push(ImportDecisionKind::LeaveOut);
    }
    if framing_label.is_some() {
        kinds.push(ImportDecisionKind::Merge);
    }
    if camera_choice.is_some() {
        kinds.push(ImportDecisionKind::Camera);
    }
    if target_choice.is_some() {
        kinds.push(ImportDecisionKind::Target);
    }
    kinds.extend(
        calibration_choice
            .iter()
            .map(|answer| ImportDecisionKind::Calibration { input: answer.kind }),
    );
    kinds.extend(
        repin_opt_ins.iter().map(|opt| ImportDecisionKind::Repin { session_id: opt.session_id }),
    );
    kinds
}

/// The value `item` holds for `kind`, as recorded.
fn value(item: &ImportItem, kind: &ImportDecisionKind) -> Option<String> {
    fn text<T: serde::Serialize>(value: &T) -> String {
        serde_json::to_string(value).unwrap_or_default()
    }
    match kind {
        ImportDecisionKind::FrameType => item.user_type.as_ref().map(text),
        ImportDecisionKind::LeaveOut => item.excluded.then(|| "left out".to_owned()),
        ImportDecisionKind::Merge => item.framing_label.clone(),
        ImportDecisionKind::Camera => item.camera_choice.as_ref().map(text),
        ImportDecisionKind::Target => item.target_choice.as_ref().map(text),
        ImportDecisionKind::Calibration { input } => {
            item.calibration_choice.iter().find(|answer| answer.kind == *input).map(text)
        }
        ImportDecisionKind::Repin { session_id } => {
            item.repin_opt_ins.iter().find(|opt| opt.session_id == *session_id).map(text)
        }
    }
}

/// Take the value of `kind` off `item`: the decision is asked again.
fn clear(item: &mut ImportItem, kind: &ImportDecisionKind) {
    match kind {
        ImportDecisionKind::FrameType => item.user_type = None,
        // A Leave out is never cleared by a changed subject: the file stays
        // out until the user answers for it (`left_out`).
        ImportDecisionKind::LeaveOut => {}
        ImportDecisionKind::Merge => item.framing_label = None,
        ImportDecisionKind::Camera => item.camera_choice = None,
        ImportDecisionKind::Target => item.target_choice = None,
        ImportDecisionKind::Calibration { input } => {
            item.calibration_choice.retain(|answer| answer.kind != *input);
        }
        ImportDecisionKind::Repin { session_id } => {
            item.repin_opt_ins.retain(|opt| opt.session_id != *session_id);
        }
    }
}

fn digest<'a>(
    kind: &ImportDecisionKind,
    value: &str,
    subject: impl IntoIterator<Item = &'a str>,
) -> DecisionBinding {
    let mut digest = Sha256::new();
    digest.update(serde_json::to_string(kind).unwrap_or_default().as_bytes());
    digest.update(b"\n");
    digest.update(value.as_bytes());
    for part in subject {
        digest.update(b"\n");
        digest.update(part.as_bytes());
    }
    DecisionBinding::from_sha256(&digest.finalize())
}

/// A file's own subject: its seq, content SHA-256 and, where its volume
/// keeps file IDs stable, the file it was observed as (volume and file ID,
/// spec 071 input identity): the same bytes renamed over it from another
/// file are another subject.
fn file_subject(record: &ImportItemRecord) -> String {
    let identity = record
        .evidence
        .as_ref()
        .map(|evidence| &evidence.fingerprint.identity)
        .filter(|identity| identity.volume.file_ids_stable)
        .map(|identity| {
            format!(
                "{}:{}",
                identity.volume.stable_id.as_deref().unwrap_or(""),
                identity.file_id.as_deref().unwrap_or("")
            )
        })
        .unwrap_or_default();
    format!("{}:{}:{identity}", record.item.seq, record.item.sha256.as_deref().unwrap_or(""))
}

/// A light as a session member: its file subject and rig version.
pub(super) fn light_subject(record: &ImportItemRecord) -> String {
    let rig = record.item.rig.as_ref();
    format!(
        "{}:{}:{}",
        file_subject(record),
        rig.map(|rig| rig.equipment_id.to_string()).unwrap_or_default(),
        rig.and_then(|rig| rig.version_id).map(|id| id.to_string()).unwrap_or_default(),
    )
}

/// The SHA-256 over sorted member subjects.
fn members<'a>(subjects: impl IntoIterator<Item = &'a str>) -> String {
    let mut subjects: Vec<&str> = subjects.into_iter().collect();
    subjects.sort_unstable();
    let mut digest = Sha256::new();
    for subject in subjects {
        digest.update(subject.as_bytes());
        digest.update(b"\n");
    }
    hex::encode(digest.finalize())
}

/// The session binding of a set of lights.
pub(super) fn session_of<'a>(lights: impl IntoIterator<Item = &'a ImportItemRecord>) -> String {
    let subjects: Vec<String> = lights.into_iter().map(light_subject).collect();
    members(subjects.iter().map(String::as_str))
}

/// The binding a Target `choice` records for the session of `session` at
/// the saved-Target `generation`.
pub(super) fn target_binding(
    item: &ImportItem,
    session: &str,
    generation: u64,
) -> Option<DecisionBinding> {
    let kind = ImportDecisionKind::Target;
    let value = value(item, &kind)?;
    Some(digest(&kind, &value, [session, &generation.to_string()]))
}

/// Every subject of one review read, computed once.
pub(super) struct Subjects {
    /// Each light's session binding.
    session: HashMap<u32, String>,
    /// Each framing label's members.
    merge: HashMap<String, String>,
    /// Each raw calibration frame's set members.
    raw_set: HashMap<u32, String>,
    /// Each raw calibration frame's receivers.
    receiving: HashMap<u32, String>,
    generation: Option<u64>,
}

impl Subjects {
    pub fn new(items: &[ImportItemRecord], snapshot: &Snapshot<'_>) -> Self {
        let by_seq: HashMap<u32, &ImportItemRecord> =
            items.iter().map(|record| (record.item.seq, record)).collect();
        let mut session = HashMap::new();
        for formed in review::sessions(items, snapshot.margins, review::imported_light) {
            for seq in formed.session.items {
                session.insert(seq, formed.binding.clone());
            }
        }
        let mut labelled: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for record in items {
            if let Some(label) = &record.item.framing_label {
                labelled.entry(label).or_default().push(light_subject(record));
            }
        }
        let merge = labelled
            .into_iter()
            .map(|(label, subjects)| {
                (label.to_owned(), members(subjects.iter().map(String::as_str)))
            })
            .collect();
        let mut raw_set = HashMap::new();
        for set in
            calibration::incoming(items, snapshot.margins, snapshot.cameras, snapshot.started)
        {
            let subjects: Vec<String> = set
                .items
                .iter()
                .filter_map(|seq| by_seq.get(seq))
                .map(|record| file_subject(record))
                .collect();
            let digest =
                format!("{}:{}", set.kind.as_str(), members(subjects.iter().map(String::as_str)));
            for seq in set.items {
                raw_set.insert(seq, digest.clone());
            }
        }
        Self {
            session,
            merge,
            raw_set,
            receiving: snapshot.receiving.clone(),
            generation: snapshot.generation,
        }
    }

    /// The binding `kind` on `record` has now; `None` when its subject is
    /// gone, so the decision holds nowhere.
    pub fn binding(
        &self,
        record: &ImportItemRecord,
        kind: &ImportDecisionKind,
    ) -> Option<DecisionBinding> {
        let item = &record.item;
        let value = value(item, kind)?;
        let file = file_subject(record);
        match kind {
            ImportDecisionKind::FrameType
            | ImportDecisionKind::LeaveOut
            | ImportDecisionKind::Camera => Some(digest(kind, &value, [file.as_str()])),
            ImportDecisionKind::Merge => {
                let members = self.merge.get(item.framing_label.as_deref()?)?;
                Some(digest(kind, &value, [members.as_str()]))
            }
            ImportDecisionKind::Target => {
                target_binding(item, self.session.get(&item.seq)?, self.generation?)
            }
            ImportDecisionKind::Calibration { input } => {
                let session = self.session.get(&item.seq)?;
                let answer = item.calibration_choice.iter().find(|answer| answer.kind == *input)?;
                // Accept binds to the input it confirms as well: a library
                // input by id, a raw set of this import by its members' content.
                let reviewed = match &answer.reviewed {
                    None => String::new(),
                    Some(reviewed) => match reviewed.input_id {
                        Some(id) => format!("library:{id}"),
                        None => self.raw_set.get(reviewed.items.first()?)?.clone(),
                    },
                };
                Some(digest(kind, &value, [session.as_str(), reviewed.as_str()]))
            }
            ImportDecisionKind::Repin { .. } => {
                // A tick reaches the library session as the review showed
                // it: another member, or another calibration generation,
                // is another subject.
                let set = self.raw_set.get(&item.seq)?;
                let receivers = self.receiving.get(&item.seq).map_or("", String::as_str);
                Some(digest(kind, &value, [set.as_str(), receivers]))
            }
        }
    }

    /// Whether the decision of `kind` on `record` was made for its subject
    /// as it is now.
    pub fn holds(&self, record: &ImportItemRecord, kind: &ImportDecisionKind) -> bool {
        let recorded = record.decisions.iter().find(|decision| decision.kind == *kind);
        match (recorded, self.binding(record, kind)) {
            (Some(recorded), Some(now)) => recorded.binding == now,
            _ => false,
        }
    }
}

/// Forget the binding of `kind` on `record`: the edit answering it binds it
/// again to its subject as it is now ([`bind_answered`]).
pub(super) fn answered(record: &mut ImportItemRecord, kind: &ImportDecisionKind) {
    record.decisions.retain(|decision| decision.kind != *kind);
}

/// Bind every decision an edit just answered (each held decision with no
/// binding) to its subject as it is now.
pub(super) fn bind_answered(items: &mut [ImportItemRecord], snapshot: &Snapshot<'_>) {
    let subjects = Subjects::new(items, snapshot);
    for record in items.iter_mut() {
        let unbound: Vec<ImportDecision> = held(&record.item)
            .into_iter()
            .filter(|kind| !record.decisions.iter().any(|decision| decision.kind == *kind))
            .filter_map(|kind| {
                let binding = subjects.binding(record, &kind)?;
                Some(ImportDecision { kind, binding })
            })
            .collect();
        record.decisions.extend(unbound);
    }
}

/// Take back every decision whose subject is no longer the one it was made
/// for, until none is left; a decision taken back can move a session
/// (a frame type, a merge), which takes back the decisions made for it.
/// A Leave out stays, held with the binding it was made with (or none),
/// so the file is held until answered. Whether any was taken back.
pub(super) fn take_back(items: &mut [ImportItemRecord], snapshot: &Snapshot<'_>) -> bool {
    let mut dropped = false;
    // Each round takes back at least one decision, so the rounds end.
    loop {
        let subjects = Subjects::new(items, snapshot);
        let mut changed = false;
        for record in items.iter_mut() {
            let stale: Vec<ImportDecisionKind> = held(&record.item)
                .into_iter()
                .filter(|kind| !subjects.holds(record, kind))
                .collect();
            for kind in stale {
                if kind == ImportDecisionKind::LeaveOut {
                    if !record.decisions.iter().any(|decision| decision.kind == kind) {
                        record
                            .decisions
                            .push(ImportDecision { kind, binding: DecisionBinding::default() });
                    }
                    continue;
                }
                clear(&mut record.item, &kind);
                changed = true;
            }
            let kinds = held(&record.item);
            record.decisions.retain(|decision| kinds.contains(&decision.kind));
        }
        if !changed {
            return dropped;
        }
        dropped = true;
    }
}

/// Whether `record` is left out for the file as it is now. A file left out
/// and changed since is held instead, never imported unasked.
pub(super) fn left_out(record: &ImportItemRecord) -> bool {
    let kind = ImportDecisionKind::LeaveOut;
    let Some(value) = value(&record.item, &kind) else { return false };
    let now = digest(&kind, &value, [file_subject(record).as_str()]);
    record.decisions.iter().any(|decision| decision.kind == kind && decision.binding == now)
}

/// Record on each item the subject this revision shows it in: its light
/// session, its raw calibration set and the saved-Target generation. The
/// revision a read returns is the token of what it showed: an edit at that
/// revision is refused while any item's subject is now another
/// ([`view_moved`]), and a read that would show another records a new
/// revision first.
pub(super) fn mark_shown(items: &mut [ImportItemRecord], snapshot: &Snapshot<'_>) {
    let shown = shown_now(items, snapshot);
    for record in items.iter_mut() {
        record.shown = shown.get(&record.item.seq).cloned();
    }
}

fn shown_now(items: &[ImportItemRecord], snapshot: &Snapshot<'_>) -> HashMap<u32, DecisionBinding> {
    let subjects = Subjects::new(items, snapshot);
    let generation = snapshot.generation.unwrap_or_default().to_string();
    items
        .iter()
        .map(|record| {
            let seq = record.item.seq;
            let mut digest = Sha256::new();
            for part in [
                subjects.session.get(&seq),
                subjects.raw_set.get(&seq),
                subjects.receiving.get(&seq),
            ] {
                digest.update(part.map_or("", String::as_str).as_bytes());
                digest.update(b"\n");
            }
            digest.update(generation.as_bytes());
            (seq, DecisionBinding::from_sha256(&digest.finalize()))
        })
        .collect()
}

/// Whether some item's subject is no longer the one its revision showed
/// (the Settings margins, the saved Targets, the cameras): an answer given
/// against it was given for a subject the user did not see.
pub(super) fn view_moved(items: &[ImportItemRecord], snapshot: &Snapshot<'_>) -> bool {
    let now = shown_now(items, snapshot);
    items.iter().any(|record| record.shown.as_ref() != now.get(&record.item.seq))
}

/// Every decision value and binding `item` holds, to compare two plans.
pub(super) fn recorded(record: &ImportItemRecord) -> Vec<(ImportDecisionKind, Option<String>)> {
    let mut decided: Vec<(ImportDecisionKind, Option<String>)> = held(&record.item)
        .into_iter()
        .map(|kind| {
            let value = value(&record.item, &kind);
            (kind, value)
        })
        .collect();
    decided.extend(
        record
            .decisions
            .iter()
            .map(|decision| (decision.kind.clone(), Some(format!("{:?}", decision.binding)))),
    );
    decided
}

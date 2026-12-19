// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The calibration import review shows and Start applies (spec 064
//! LIB-FR-24, LIB-FR-25, LIB-FR-29). Import never waits for calibration: the
//! review previews, from the recorded headers, each new light session's
//! darks, flats and bias as matching will settle them against the library
//! and the import's own raw sets, and what each incoming raw set will fill or
//! may be opted in for. The user's answers are recorded on the items; once
//! the import's copies are indexed and matched, Start confirms or declines
//! each answered kind and repins each ticked session. A pin never changes
//! silently.

use std::collections::{BTreeSet, HashMap};

use persistence_library::{
    CalibrationPreview, DraftInput, DraftKind, DraftLight, Receiver, Receiving, SessionWrite,
};
use platevault_model::camera_choice_state;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::decision::{Snapshot, Subjects};
use super::review::{self, Formed};
use crate::calibration::Rules;
use crate::grouping::{file_name, group_frames, Frame};
use crate::library::{InventoryProbe, Library};
use crate::{
    CalibrationRules, Camera, CaptureEvidence, CaptureKey, CaptureMetadata, FramingMargins,
    ImportCalibrationChoice, ImportCalibrationInput, ImportItemRecord, ImportKindChoice,
    ImportKindReview, ImportKindState, ImportReceiver, ImportReceiving, ImportRepinOptIn,
    ImportSession, InputKind, InputRef, LibraryError, MatchCamera, PinState, PinTarget, PinnedFile,
    SessionInput, SessionLight,
};
use platevault_model::{FrozenSession, ImportDecisionKind};

/// The marker of an incoming raw set's stand-in id: no catalog id carries it.
const DRAFT_MARK: u128 = 0xD8AF_u128 << 112;

/// The stand-in id of the incoming raw set whose first item is `seq`.
fn draft_id(seq: u32) -> Uuid {
    Uuid::from_u128(DRAFT_MARK | u128::from(seq))
}

/// One raw set the import brings in, as matching will read it once indexed.
pub(super) struct Incoming {
    pub kind: InputKind,
    pub items: Vec<u32>,
    draft: DraftInput,
}

/// The `night` field of a capture key, as the catalog's session keys spell it.
fn key_night(key: &CaptureKey) -> Option<String> {
    key.0.split('|').find_map(|field| field.strip_prefix("night=")).map(str::to_owned)
}

/// The camera a dark or bias matches on, as the run indexes it: once
/// `started`, the camera Start recorded on the frame, whatever the cameras
/// read since; in a preview, its answer against the cameras now.
fn frame_camera(record: &ImportItemRecord, cameras: &[Camera], started: bool) -> Option<Uuid> {
    if started {
        return record.item.camera.as_ref().and_then(|question| question.chosen);
    }
    camera_choice_state(record, cameras).camera_id()
}

/// The raw calibration frames the import brings in, grouped as intake will
/// group them. Masters are adopted, never matched as imported, and are left
/// out.
pub(super) fn incoming(
    items: &[ImportItemRecord],
    margins: &FramingMargins,
    cameras: &[Camera],
    started: bool,
) -> Vec<Incoming> {
    let raw: Vec<(&ImportItemRecord, InputKind, CaptureMetadata)> = items
        .iter()
        .filter(|record| review::imported_light(record))
        .filter_map(|record| {
            let metadata = review::effective_metadata(record)?;
            let found = Rules.classify(&metadata, &record.item.relative_path)?;
            (found.master.is_none()).then_some((record, found.kind, metadata))
        })
        .collect();
    let names: Vec<String> =
        raw.iter().map(|(record, ..)| file_name(&record.item.relative_path)).collect();
    let frames: Vec<Frame<'_>> = raw
        .iter()
        .zip(&names)
        .map(|((record, _, metadata), name)| Frame {
            id: Uuid::from_u128(u128::from(record.item.seq)),
            name,
            metadata,
        })
        .collect();
    let by_id: HashMap<Uuid, usize> =
        frames.iter().enumerate().map(|(index, frame)| (frame.id, index)).collect();
    group_frames(&frames, &[], margins, crate::grouping::Rig::None)
        .sessions
        .into_iter()
        .flat_map(|candidate| {
            let night = key_night(&candidate.key);
            // A night's darks of one model may belong to different cameras:
            // each frame matches on its own resolved alias, so the set splits
            // by camera before it is matched.
            let mut by_camera: Vec<(Option<Uuid>, Vec<usize>)> = Vec::new();
            for index in candidate.asset_ids.iter().filter_map(|id| by_id.get(id).copied()) {
                let camera = frame_camera(raw[index].0, cameras, started);
                match by_camera.iter_mut().find(|(known, _)| *known == camera) {
                    Some((_, members)) => members.push(index),
                    None => by_camera.push((camera, vec![index])),
                }
            }
            by_camera
                .into_iter()
                .filter_map(|(camera_choice, members)| {
                    incoming_set(&raw, &members, camera_choice, night.as_deref())
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// One incoming raw set of `members` (indexes into `raw`) on one resolved
/// camera.
fn incoming_set(
    raw: &[(&ImportItemRecord, InputKind, CaptureMetadata)],
    members: &[usize],
    camera_choice: Option<Uuid>,
    night: Option<&str>,
) -> Option<Incoming> {
    let &lead = members.first()?;
    let (_, kind, metadata) = &raw[lead];
    let mut files = Vec::new();
    let mut rotator_deg = Vec::new();
    for &index in members {
        let (record, _, metadata) = &raw[index];
        let fingerprint = record.observation.as_ref()?.fingerprint.clone();
        files.push(PinnedFile {
            asset_id: None,
            sha256: record.item.sha256.clone().unwrap_or_default(),
            fingerprint,
        });
        rotator_deg.push(metadata.mechanical_rotation_deg);
    }
    let seqs: Vec<u32> = members.iter().map(|&index| raw[index].0.item.seq).collect();
    let captured = night
        .and_then(|night| night.split('@').next())
        .and_then(|date| time::Date::parse(date, DATE).ok());
    Some(Incoming {
        kind: *kind,
        draft: DraftInput {
            input: SessionInput {
                input: InputRef::RawSet { session_id: draft_id(seqs[0]), grouping_revision: 0 },
                kind: *kind,
                capture: CaptureEvidence::from_metadata(metadata, &BTreeSet::new(), night, None),
                captured,
                camera: MatchCamera::Unlinked,
                rig_version_id: None,
                rotator_deg,
                files,
                available: true,
            },
            camera_model: metadata.camera.clone(),
            camera_choice,
        },
        items: seqs,
    })
}

const DATE: &[time::format_description::BorrowedFormatItem<'static>] =
    time::macros::format_description!("[year]-[month]-[day]");

/// A formed light session as matching will read it once indexed, on the
/// rig its lead light's routing confirmed.
fn draft_light(items: &[ImportItemRecord], formed: &Formed) -> Option<DraftLight> {
    let metadata = formed.frames.first()?;
    let night = key_night(&formed.session.key);
    Some(DraftLight {
        light: SessionLight {
            session_id: Uuid::nil(),
            capture: CaptureEvidence::from_metadata(
                metadata,
                &BTreeSet::new(),
                night.as_deref(),
                None,
            ),
            night: formed.session.night,
            camera: MatchCamera::Unlinked,
            rig: None,
            rotator_deg: formed.frames.iter().find_map(|frame| frame.mechanical_rotation_deg),
        },
        camera_model: metadata.camera.clone(),
        rig_id: lead(items, &formed.session)
            .and_then(|record| record.item.rig.as_ref())
            .map(|rig| rig.equipment_id),
        rig_version_id: lead(items, &formed.session)
            .and_then(|record| record.item.rig.as_ref())
            .and_then(|rig| rig.version_id),
    })
}

/// The kinds the user answered on a session: each kind's answer on its lead
/// light, while it binds to its subject as it is now.
fn session_choices(
    items: &[ImportItemRecord],
    formed: &Formed,
    subjects: &Subjects,
) -> Vec<ImportKindChoice> {
    lead(items, &formed.session)
        .map(|record| {
            record
                .item
                .calibration_choice
                .iter()
                .filter(|answered| {
                    subjects
                        .holds(record, &ImportDecisionKind::Calibration { input: answered.kind })
                })
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

/// A session's lead light.
fn lead<'a>(
    items: &'a [ImportItemRecord],
    session: &ImportSession,
) -> Option<&'a ImportItemRecord> {
    session.items.first().and_then(|seq| items.iter().find(|record| record.item.seq == *seq))
}

fn shown_input(target: &PinTarget, drafts: &HashMap<Uuid, Vec<u32>>) -> ImportCalibrationInput {
    match drafts.get(&target.input.id()) {
        Some(items) => ImportCalibrationInput {
            input_id: None,
            items: items.clone(),
            captured: target.captured,
            revision: None,
        },
        None => ImportCalibrationInput {
            input_id: Some(target.input.id()),
            items: Vec::new(),
            captured: target.captured,
            revision: Some(target.input.revision()),
        },
    }
}

/// Each incoming raw frame's receivers, digested: every list and, in it,
/// each session with its calibration generation and members.
fn receiving_by_seq(incoming: &[Incoming], receiving: &[Receiving]) -> HashMap<u32, String> {
    let mut by_seq = HashMap::new();
    for (set, found) in incoming.iter().zip(receiving) {
        let mut digest = Sha256::new();
        for list in [&found.used_for, &found.suggested_for, &found.also_use_for, &found.better_for]
        {
            for receiver in list {
                digest.update(
                    format!(
                        "{}:{:?}:{}\n",
                        receiver.session_id,
                        receiver.generation,
                        receiver.members.join(",")
                    )
                    .as_bytes(),
                );
            }
            digest.update(b"|");
        }
        let digest = hex::encode(digest.finalize());
        for seq in &set.items {
            by_seq.insert(*seq, digest.clone());
        }
    }
    by_seq
}

fn receivers(found: &[Receiver]) -> Vec<ImportReceiver> {
    found
        .iter()
        .map(|receiver| ImportReceiver {
            session_id: receiver.session_id,
            filter: receiver.filter.clone(),
            night: receiver.night,
        })
        .collect()
}

/// What the review shows: each formed session's kinds, aligned with
/// `formed`, and each incoming raw set's receivers.
pub(super) struct Shown {
    pub calibration: Vec<Vec<ImportKindReview>>,
    pub receiving: Vec<ImportReceiving>,
    /// Each incoming raw frame's receivers, digested as a token records
    /// them: the review shows exactly these.
    pub receivers: HashMap<u32, String>,
}

impl Library {
    /// Each incoming raw calibration frame's receivers as the library offers
    /// them now (every list the review shows, each session with its
    /// calibration generation and members), read as the review reads them:
    /// part of the subject a review shows the frame in, and of a tick's.
    pub(super) async fn receiving_subjects(
        &self,
        items: &[ImportItemRecord],
        margins: &FramingMargins,
        cameras: &[Camera],
        started: bool,
    ) -> Result<HashMap<u32, String>, LibraryError> {
        let incoming = incoming(items, margins, cameras, started);
        if incoming.is_empty() {
            return Ok(HashMap::new());
        }
        let lights: Vec<DraftLight> = review::sessions(items, margins, review::imported_light)
            .iter()
            .filter_map(|formed| draft_light(items, formed))
            .collect();
        let inputs: Vec<DraftInput> = incoming.iter().map(|set| set.draft.clone()).collect();
        let preview = self.catalog().preview_calibration(&Rules, &lights, &inputs).await?;
        Ok(receiving_by_seq(&incoming, &preview.receiving))
    }

    /// The library sessions the repin opt-ins of `items` reach, as Start
    /// freezes them: read once more and checked against `token`, so they are
    /// the receivers the review showed. `Conflict` when they moved.
    pub(super) async fn frozen_receivers(
        &self,
        record: &crate::ImportRecord,
        token: &super::decision::Token,
    ) -> Result<Vec<FrozenSession>, LibraryError> {
        let items = &record.items;
        let opted: BTreeSet<Uuid> = items
            .iter()
            .flat_map(|record| record.item.repin_opt_ins.iter().map(|opt| opt.session_id))
            .collect();
        if opted.is_empty() {
            return Ok(Vec::new());
        }
        let margins = token.margins();
        let cameras = &token.inputs().cameras;
        let incoming = incoming(items, margins, cameras, false);
        let lights: Vec<DraftLight> = review::sessions(items, margins, review::imported_light)
            .iter()
            .filter_map(|formed| draft_light(items, formed))
            .collect();
        let inputs: Vec<DraftInput> = incoming.iter().map(|set| set.draft.clone()).collect();
        let preview = self.catalog().preview_calibration(&Rules, &lights, &inputs).await?;
        if receiving_by_seq(&incoming, &preview.receiving) != token.inputs().receiving {
            return Err(LibraryError::Conflict {
                id: record.id,
                current: record.revision,
                successors: Vec::new(),
            });
        }
        let mut frozen: HashMap<Uuid, FrozenSession> = HashMap::new();
        let lists = preview.receiving.iter().flat_map(|receiving| {
            receiving
                .used_for
                .iter()
                .chain(&receiving.suggested_for)
                .chain(&receiving.also_use_for)
                .chain(&receiving.better_for)
        });
        for receiver in lists.filter(|receiver| opted.contains(&receiver.session_id)) {
            let members = receiver
                .members
                .iter()
                .map(|id| Uuid::parse_str(id))
                .collect::<Result<BTreeSet<Uuid>, _>>()
                .map_err(|error| LibraryError::PersistenceFailure(error.to_string()))?;
            frozen.entry(receiver.session_id).or_insert(FrozenSession {
                session_id: receiver.session_id,
                generation: receiver.generation,
                members,
            });
        }
        Ok(frozen.into_values().collect())
    }

    /// The calibration import review shows for `items` (LIB-FR-24,
    /// LIB-FR-25, LIB-FR-29), from the cameras Start recorded once
    /// `started`. Read-only; `cameras` are the ones the caller's token (or
    /// Start) holds, never read again here.
    pub(super) async fn import_calibration(
        &self,
        items: &[ImportItemRecord],
        formed: &[Formed],
        margins: &FramingMargins,
        cameras: &[Camera],
        started: bool,
    ) -> Result<Shown, LibraryError> {
        let incoming = incoming(items, margins, cameras, started);
        let drafts: Vec<Option<DraftLight>> =
            formed.iter().map(|formed| draft_light(items, formed)).collect();
        let lights: Vec<DraftLight> = drafts.iter().flatten().cloned().collect();
        let inputs: Vec<DraftInput> = incoming.iter().map(|set| set.draft.clone()).collect();
        let CalibrationPreview { lights: previewed, receiving } =
            self.catalog().preview_calibration(&Rules, &lights, &inputs).await?;
        let shown_receivers = receiving_by_seq(&incoming, &receiving);
        let snapshot =
            Snapshot { margins, generation: None, cameras, started, receiving: &shown_receivers };
        let subjects = Subjects::new(items, &snapshot);
        let by_draft: HashMap<Uuid, Vec<u32>> =
            incoming.iter().map(|set| (set.draft.input.input.id(), set.items.clone())).collect();
        let mut previewed = previewed.into_iter();
        let calibration = formed
            .iter()
            .zip(&drafts)
            .map(|(formed, draft)| {
                let Some(kinds) = draft.as_ref().and_then(|_| previewed.next()) else {
                    return Vec::new();
                };
                let choices = session_choices(items, formed, &subjects);
                kinds
                    .into_iter()
                    .map(|(kind, read)| {
                        let state = match read {
                            DraftKind::Declined(origin) => ImportKindState::Declined { origin },
                            DraftKind::Matched(found) => match found.offers.first() {
                                None => ImportKindState::NotFound,
                                Some(top) if top.pinnable() => ImportKindState::Pinned {
                                    input: shown_input(&top.target, &by_draft),
                                },
                                Some(top) => ImportKindState::Suggested {
                                    input: shown_input(&top.target, &by_draft),
                                    cautions: top.cautions.clone(),
                                },
                            },
                        };
                        let choice = choices
                            .iter()
                            .find(|answered| answered.kind == kind)
                            .map(|answered| answered.choice);
                        ImportKindReview { kind, state, choice }
                    })
                    .collect()
            })
            .collect();
        let receiving = incoming
            .iter()
            .zip(receiving)
            .map(|(set, found)| {
                let lead = set
                    .items
                    .first()
                    .and_then(|seq| items.iter().find(|record| record.item.seq == *seq));
                ImportReceiving {
                    kind: set.kind,
                    items: set.items.clone(),
                    used_for: receivers(&found.used_for),
                    suggested_for: receivers(&found.suggested_for),
                    also_use_for: receivers(&found.also_use_for),
                    better_for: receivers(&found.better_for),
                    opted_in: lead
                        .map(|record| {
                            record
                                .item
                                .repin_opt_ins
                                .iter()
                                .filter(|opt| {
                                    subjects.holds(
                                        record,
                                        &ImportDecisionKind::Repin { session_id: opt.session_id },
                                    )
                                })
                                .map(|opt| opt.session_id)
                                .collect()
                        })
                        .unwrap_or_default(),
                }
            })
            .collect();
        Ok(Shown { calibration, receiving, receivers: shown_receivers })
    }

    /// Apply what the user answered in review on the sessions the import's
    /// indexed copies formed or rejoined, after matching ran: Accept confirms
    /// a kind's suggestion only while it is the input review showed, holding
    /// the files review showed, No
    /// declines it, Later leaves it waiting in "Needs calibration"; each
    /// ticked session is reassigned to the raw set the import's calibration
    /// frames formed, only while its kind is as the user reviewed it. A kind
    /// already settled by matching, a suggestion that changed, or a session
    /// changed since review is left as it is: import never fails on
    /// calibration. `indexed` are the items to apply; `assets` maps every
    /// indexed item of the job to its frame, so a decision replayed on Retry
    /// resolves its frozen inputs from all the job's items, never from the
    /// subset still pending.
    // shortcut: sequential steps over one landed import; split when another step joins.
    #[allow(clippy::cognitive_complexity)]
    pub(super) async fn apply_import_calibration(
        &self,
        op: Uuid,
        indexed: &[(&ImportItemRecord, Uuid)],
        assets: &HashMap<u32, Uuid>,
        reviewed: &HashMap<Uuid, BTreeSet<Uuid>>,
    ) -> Result<Vec<(u32, ImportDecisionKind)>, LibraryError> {
        let mut unapplied = Vec::new();
        // Each choice, per session as the review showed it: its frozen
        // members, the first item that answered it (its frozen inputs), and
        // the items that answered it there.
        let mut by_choice: Vec<(&BTreeSet<Uuid>, ImportKindChoice, &ImportItemRecord, Vec<u32>)> =
            Vec::new();
        for (record, asset_id) in indexed {
            let Some(members) = reviewed.get(asset_id) else { continue };
            for choice in &record.item.calibration_choice {
                match by_choice
                    .iter_mut()
                    .find(|(held, known, _, _)| *held == members && known == choice)
                {
                    Some((_, _, _, seqs)) => seqs.push(record.item.seq),
                    None => {
                        by_choice.push((members, choice.clone(), record, vec![record.item.seq]));
                    }
                }
            }
        }
        for (members, choice, lead, seqs) in by_choice {
            let reviewed_input = match (&choice.choice, &choice.reviewed) {
                (ImportCalibrationChoice::Accept, Some(input)) => {
                    self.reviewed_input(input, lead, assets).await?
                }
                _ => None,
            };
            let write = match &reviewed_input {
                Some((input, files)) => {
                    SessionWrite::FrozenPin { op, members, input: *input, files: files.as_ref() }
                }
                None => SessionWrite::Frozen { op, members },
            };
            let held = self.catalog().sessions_holding(members).await?;
            let outcome = match held.as_slice() {
                [session] => {
                    self.apply_choice(session.session_id, &choice, reviewed_input.as_ref(), write)
                        .await
                }
                _ => Ok(false),
            };
            let applied = outcome.unwrap_or_else(|error| {
                tracing::warn!(%error, "import calibration choice not applied");
                false
            });
            if !applied {
                let kind = ImportDecisionKind::Calibration { input: choice.kind };
                unapplied.extend(seqs.iter().map(|seq| (*seq, kind.clone())));
            }
        }
        for (record, asset_id) in indexed {
            if record.item.repin_opt_ins.is_empty() {
                continue;
            }
            // The calibration files the review showed together.
            let Some(files) = reviewed.get(asset_id) else { continue };
            let held = BTreeSet::from([*asset_id]);
            let Some((input, kind)) = self.catalog().input_holding(&Rules, &held).await? else {
                // The raw set the ticks were for did not form: none applied.
                for opt in &record.item.repin_opt_ins {
                    let decided = ImportDecisionKind::Repin { session_id: opt.session_id };
                    unapplied.push((record.item.seq, decided));
                }
                continue;
            };
            for opt in &record.item.repin_opt_ins {
                let outcome = self.apply_repin(op, record, opt, (input, kind), files).await;
                if let Err(error) = outcome {
                    tracing::warn!(%error, session_id = %opt.session_id, "import repin not applied");
                    let decided = ImportDecisionKind::Repin { session_id: opt.session_id };
                    unapplied.push((record.item.seq, decided));
                }
            }
        }
        Ok(unapplied)
    }

    /// One calibration choice on the one session holding exactly the
    /// members the review showed (the guard checks them, and an Accept's
    /// input and its files, in the write). Whether the session now holds
    /// the choice: a kind matching settled otherwise since review (another
    /// suggestion, a pin, a raw set holding other files) is not applied.
    async fn apply_choice(
        &self,
        session_id: Uuid,
        choice: &ImportKindChoice,
        reviewed: Option<&(Uuid, Option<BTreeSet<Uuid>>)>,
        write: SessionWrite<'_>,
    ) -> Result<bool, LibraryError> {
        let status =
            self.catalog().session_calibration(session_id, InventoryProbe::default()).await?;
        let current = status.calibration.kind(choice.kind);
        let generation = status.calibration.generation;
        let reviewed_id = reviewed.map(|(input, _)| *input);
        match (choice.choice, current) {
            (ImportCalibrationChoice::Accept, PinState::Suggested { target, .. })
                if reviewed_id == Some(target.input.id()) =>
            {
                self.catalog()
                    .confirm_calibration_as(
                        write,
                        session_id,
                        choice.kind,
                        generation,
                        InventoryProbe::default(),
                    )
                    .await?;
                Ok(true)
            }
            (ImportCalibrationChoice::Accept, PinState::Pinned { target, .. }) => {
                let Some((input, files)) = reviewed else { return Ok(false) };
                if *input != target.input.id() {
                    return Ok(false);
                }
                // Pinned by matching: applied only while the raw set holds
                // the files review showed.
                let Some(files) = files else { return Ok(true) };
                let now: BTreeSet<Uuid> = self
                    .catalog()
                    .session(*input)
                    .await?
                    .assets
                    .iter()
                    .map(|asset| asset.id)
                    .collect();
                Ok(now == *files)
            }
            (ImportCalibrationChoice::No, PinState::Unresolved | PinState::Suggested { .. }) => {
                self.catalog()
                    .decline_calibration_as(write, &[(session_id, generation)], choice.kind)
                    .await?;
                Ok(true)
            }
            (ImportCalibrationChoice::No, PinState::Declined { .. })
            | (ImportCalibrationChoice::Later, _) => Ok(true),
            _ => Ok(false),
        }
    }

    /// One ticked repin, to the library session as Start froze it: its
    /// reviewed kind state, and exactly its frozen members (the guard
    /// checks them in the write), with the raw set holding exactly the
    /// calibration `files` the review showed. A session Start did not
    /// freeze, or another set of files, is a `Conflict`. A receiver already
    /// pinned to the input (a replay after a crash) is applied.
    async fn apply_repin(
        &self,
        op: Uuid,
        record: &ImportItemRecord,
        opt: &ImportRepinOptIn,
        (input, kind): (InputRef, InputKind),
        files: &BTreeSet<Uuid>,
    ) -> Result<(), LibraryError> {
        let refused =
            || LibraryError::Conflict { id: opt.session_id, current: 0, successors: Vec::new() };
        let frozen = record
            .frozen
            .iter()
            .find(|frozen| frozen.session_id == opt.session_id)
            .ok_or_else(refused)?;
        let InputRef::RawSet { session_id: set, .. } = input else { return Err(refused()) };
        let members: BTreeSet<Uuid> =
            self.catalog().session(set).await?.assets.iter().map(|asset| asset.id).collect();
        if members != *files {
            tracing::info!(session_id = %opt.session_id, "import repin skipped: the raw set holds other files than review showed");
            return Err(refused());
        }
        let status =
            self.catalog().session_calibration(opt.session_id, InventoryProbe::default()).await?;
        let current = status.calibration.kind(kind);
        if matches!(current, PinState::Pinned { target, .. } if target.input == input) {
            return Ok(());
        }
        if *current != opt.reviewed {
            tracing::info!(session_id = %opt.session_id, "import repin skipped: the session changed since review");
            return Err(refused());
        }
        self.catalog()
            .reassign_calibration_as(
                SessionWrite::FrozenPin {
                    op,
                    members: &frozen.members,
                    input: set,
                    files: Some(files),
                },
                opt.session_id,
                kind,
                input,
                status.calibration.generation,
                None,
                &Rules,
                InventoryProbe::default(),
            )
            .await
            .map(drop)
    }

    /// The input review showed, with the files a raw set held then: a
    /// library raw set as Start froze it on `lead`, a library master (no
    /// files), or the raw set the import's items formed, holding exactly
    /// their frames. `None` when those items are not all indexed or formed
    /// no raw set.
    async fn reviewed_input(
        &self,
        input: &ImportCalibrationInput,
        lead: &ImportItemRecord,
        assets: &HashMap<u32, Uuid>,
    ) -> Result<Option<(Uuid, Option<BTreeSet<Uuid>>)>, LibraryError> {
        if let Some(id) = input.input_id {
            let files = lead
                .frozen
                .iter()
                .find(|frozen| frozen.session_id == id)
                .map(|frozen| frozen.members.clone());
            return Ok(Some((id, files)));
        }
        let held: Option<BTreeSet<Uuid>> =
            input.items.iter().map(|seq| assets.get(seq).copied()).collect();
        let Some(held) = held.filter(|held| !held.is_empty()) else { return Ok(None) };
        let found = self.catalog().input_holding(&Rules, &held).await?;
        Ok(found.map(|(found, _)| (found.id(), Some(held))))
    }
}

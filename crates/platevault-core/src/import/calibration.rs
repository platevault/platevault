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

use persistence_library::{CalibrationPreview, DraftInput, DraftKind, DraftLight, Receiver};
use uuid::Uuid;

use super::review::{self, Formed};
use crate::calibration::Rules;
use crate::grouping::{file_name, group_frames, Frame};
use crate::library::Library;
use crate::{
    CalibrationRules, CaptureEvidence, CaptureKey, CaptureMetadata, FramingMargins,
    ImportCalibrationChoice, ImportCalibrationInput, ImportItemRecord, ImportKindChoice,
    ImportKindReview, ImportKindState, ImportReceiver, ImportReceiving, ImportSession, InputKind,
    InputRef, LibraryError, MatchCamera, PinState, PinTarget, PinnedFile, SessionInput,
    SessionLight,
};

/// The marker of an incoming raw set's stand-in id: no catalog id carries it.
const DRAFT_MARK: u128 = 0xD8AF_u128 << 112;

/// The stand-in id of the incoming raw set whose first item is `seq`.
fn draft_id(seq: u32) -> Uuid {
    Uuid::from_u128(DRAFT_MARK | u128::from(seq))
}

/// One raw set the import brings in, as matching will read it once indexed.
struct Incoming {
    kind: InputKind,
    items: Vec<u32>,
    draft: DraftInput,
}

/// The `night` field of a capture key, as the catalog's session keys spell it.
fn key_night(key: &CaptureKey) -> Option<String> {
    key.0.split('|').find_map(|field| field.strip_prefix("night=")).map(str::to_owned)
}

/// The raw calibration frames the import brings in, grouped as intake will
/// group them. Masters are adopted, never matched as imported, and are left
/// out.
fn incoming(items: &[ImportItemRecord], margins: &FramingMargins) -> Vec<Incoming> {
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
    group_frames(&frames, &[], margins)
        .sessions
        .into_iter()
        .filter_map(|candidate| {
            let members: Vec<usize> =
                candidate.asset_ids.iter().filter_map(|id| by_id.get(id).copied()).collect();
            let &lead = members.first()?;
            let (_, kind, metadata) = &raw[lead];
            let night = key_night(&candidate.key);
            let mut files = Vec::new();
            let mut rotator_deg = Vec::new();
            for &index in &members {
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
                .as_deref()
                .and_then(|night| night.split('@').next())
                .and_then(|date| time::Date::parse(date, DATE).ok());
            Some(Incoming {
                kind: *kind,
                draft: DraftInput {
                    input: SessionInput {
                        input: InputRef::RawSet {
                            session_id: draft_id(seqs[0]),
                            grouping_revision: 0,
                        },
                        kind: *kind,
                        capture: CaptureEvidence::from_metadata(
                            metadata,
                            &BTreeSet::new(),
                            night.as_deref(),
                            None,
                        ),
                        captured,
                        camera: MatchCamera::Unlinked,
                        rig_version_id: None,
                        rotator_deg,
                        files,
                        available: true,
                    },
                    camera_model: metadata.camera.clone(),
                },
                items: seqs,
            })
        })
        .collect()
}

const DATE: &[time::format_description::BorrowedFormatItem<'static>] =
    time::macros::format_description!("[year]-[month]-[day]");

/// A formed light session as matching will read it once indexed.
fn draft_light(formed: &Formed) -> Option<DraftLight> {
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
        rig_id: None,
    })
}

/// The kinds the user answered on a session: each kind's answer on its lead
/// light.
fn session_choices(items: &[ImportItemRecord], session: &ImportSession) -> Vec<ImportKindChoice> {
    session
        .items
        .first()
        .and_then(|seq| items.iter().find(|record| record.item.seq == *seq))
        .map(|record| record.item.calibration_choice.clone())
        .unwrap_or_default()
}

fn shown_input(target: &PinTarget, drafts: &HashMap<Uuid, Vec<u32>>) -> ImportCalibrationInput {
    match drafts.get(&target.input.id()) {
        Some(items) => ImportCalibrationInput {
            input_id: None,
            items: items.clone(),
            captured: target.captured,
        },
        None => ImportCalibrationInput {
            input_id: Some(target.input.id()),
            items: Vec::new(),
            captured: target.captured,
        },
    }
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
}

impl Library {
    /// The calibration import review shows for `items` (LIB-FR-24,
    /// LIB-FR-25, LIB-FR-29). Read-only.
    pub(super) async fn import_calibration(
        &self,
        items: &[ImportItemRecord],
        formed: &[Formed],
        margins: &FramingMargins,
    ) -> Result<Shown, LibraryError> {
        let incoming = incoming(items, margins);
        let drafts: Vec<Option<DraftLight>> = formed.iter().map(draft_light).collect();
        let lights: Vec<DraftLight> = drafts.iter().flatten().cloned().collect();
        let inputs: Vec<DraftInput> = incoming.iter().map(|set| set.draft.clone()).collect();
        let CalibrationPreview { lights: previewed, receiving } =
            self.catalog().preview_calibration(&Rules, &lights, &inputs).await?;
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
                let choices = session_choices(items, &formed.session);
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
                        .map(|record| record.item.repin_opt_ins.clone())
                        .unwrap_or_default(),
                }
            })
            .collect();
        Ok(Shown { calibration, receiving })
    }

    /// Apply what the user answered in review on the sessions the import's
    /// indexed copies formed or rejoined, after matching ran: Accept confirms
    /// a kind's suggestion, No declines it, Later leaves it waiting in "Needs
    /// calibration"; each ticked session is reassigned to the raw set the
    /// import's calibration frames formed. A kind already settled by
    /// matching, or a session no longer current, is left as it is: import
    /// never fails on calibration.
    // shortcut: sequential steps over one landed import; split when another step joins.
    #[allow(clippy::cognitive_complexity)]
    pub(super) async fn apply_import_calibration(
        &self,
        indexed: &[(&ImportItemRecord, Uuid)],
    ) -> Result<(), LibraryError> {
        let mut by_choice: Vec<(BTreeSet<Uuid>, ImportKindChoice)> = Vec::new();
        let mut opt_ins: Vec<(BTreeSet<Uuid>, Vec<Uuid>)> = Vec::new();
        for (record, asset_id) in indexed {
            for choice in &record.item.calibration_choice {
                match by_choice.iter_mut().find(|(_, known)| known == choice) {
                    Some((assets, _)) => {
                        assets.insert(*asset_id);
                    }
                    None => by_choice.push((BTreeSet::from([*asset_id]), *choice)),
                }
            }
            if !record.item.repin_opt_ins.is_empty() {
                opt_ins.push((BTreeSet::from([*asset_id]), record.item.repin_opt_ins.clone()));
            }
        }
        for (assets, choice) in by_choice {
            for session in self.catalog().sessions_holding(&assets).await? {
                let status = self.catalog().session_calibration(session.session_id).await?;
                let current = status.calibration.kind(choice.kind);
                let generation = status.calibration.generation;
                let outcome = match (choice.choice, current) {
                    (ImportCalibrationChoice::Accept, PinState::Suggested { .. }) => self
                        .catalog()
                        .confirm_calibration(session.session_id, choice.kind, generation)
                        .await
                        .map(drop),
                    (
                        ImportCalibrationChoice::No,
                        PinState::Unresolved | PinState::Suggested { .. },
                    ) => self
                        .catalog()
                        .decline_calibration(&[(session.session_id, generation)], choice.kind)
                        .await
                        .map(drop),
                    _ => Ok(()),
                };
                if let Err(error) = outcome {
                    tracing::warn!(%error, session = %session.session_id, "import calibration choice not applied");
                }
            }
        }
        for (assets, sessions) in opt_ins {
            let Some((input, kind)) = self.catalog().input_holding(&Rules, &assets).await? else {
                continue;
            };
            for session_id in sessions {
                let Ok(status) = self.catalog().session_calibration(session_id).await else {
                    continue;
                };
                if let Err(error) = self
                    .reassign_calibration(session_id, kind, input, status.calibration.generation)
                    .await
                {
                    tracing::warn!(%error, %session_id, "import repin not applied");
                }
            }
        }
        Ok(())
    }
}

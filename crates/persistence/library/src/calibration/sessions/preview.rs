// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The calibration an import review shows before anything is written (spec
//! 064 LIB-FR-24, LIB-FR-25, LIB-FR-29; LIB-AC-25, LIB-AC-26, LIB-AC-40,
//! LIB-AC-41). Read-only: each new light session's kinds as matching will
//! settle them once indexed, against the library and the import's own raw
//! sets; and for each incoming raw set, the library sessions it will fill,
//! only suggest itself to, or may be opted in for.

use platevault_model::{
    CameraBasis, CameraLink, DeclineOrigin, InputKind, KindMatch, PinState, RigVersion,
    SessionInput, SessionLight,
};
use sqlx::Connection;
use time::Date;
use uuid::Uuid;

use super::{
    camera_default, match_camera, pinned_side, read_calibration, session_light, waiting, Digests,
    Facts, KINDS,
};
use crate::rigs::versions::load_rig_versions;
use crate::{parse_uuid, Catalog, Result};
use platevault_model::{CalibrationRules, EvidenceField, LightRig, Revision};

/// A light session the import review shows, not yet in the catalog. Its
/// `camera` is resolved from `camera_model` against the rigs' cameras, and
/// its rig's versions from `rig_id`. `rig_version_id` is the version import
/// routing resolved for its night: matching reads it while the rig still has
/// it, whatever versions were added since.
#[derive(Clone, Debug)]
pub struct DraftLight {
    pub light: SessionLight,
    pub camera_model: Option<String>,
    pub rig_id: Option<Uuid>,
    pub rig_version_id: Option<Uuid>,
}

/// A raw set the import brings in, not yet in the catalog. Its `camera` is
/// resolved from `camera_choice` when the user chose one, else from
/// `camera_model`.
#[derive(Clone, Debug)]
pub struct DraftInput {
    pub input: SessionInput,
    pub camera_model: Option<String>,
    /// The camera the user chose for a dark or bias whose model names several
    /// cameras: confirmed, as indexing will confirm it on the raw set.
    pub camera_choice: Option<Uuid>,
}

/// A library session an incoming raw set is offered to, with the
/// calibration generation a repin checks and the session's members, the
/// lights a repin would reach.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Receiver {
    pub session_id: Uuid,
    pub generation: Revision,
    pub filter: Option<String>,
    pub night: Option<Date>,
    /// The member asset ids, sorted.
    pub members: Vec<String>,
}

/// What one incoming raw set will do to the library's sessions.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Receiving {
    /// Waiting sessions it will pin (LIB-AC-26 "Used for").
    pub used_for: Vec<Receiver>,
    /// Waiting sessions it becomes the suggestion of: outside the window,
    /// unknown rotation or another caution.
    pub suggested_for: Vec<Receiver>,
    /// Sessions set to No for its kind that it matches: an opt-in.
    pub also_use_for: Vec<Receiver>,
    /// Pinned sessions it ranks strictly above: an opt-in; ties are not.
    pub better_for: Vec<Receiver>,
}

/// How one kind of a draft light reads: No by its camera's default, or the
/// inputs that pass its hard checks, best first.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DraftKind {
    Declined(DeclineOrigin),
    Matched(KindMatch),
}

/// The import review's calibration, aligned with the drafts it was asked for.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CalibrationPreview {
    /// Per draft light, each kind.
    pub lights: Vec<Vec<(InputKind, DraftKind)>>,
    /// Per draft input.
    pub receiving: Vec<Receiving>,
}

impl Catalog {
    /// Preview the calibration of an import (LIB-FR-24, LIB-FR-25,
    /// LIB-FR-29): each draft light matched against the library's inputs and
    /// the import's own, with a camera's "Don't use" default as its No; and
    /// for each draft input, the current library light sessions it will pin,
    /// suggest itself to, or may be opted in for. Read-only.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable or corrupt catalog.
    // shortcut: one read-only snapshot pass; split when a fourth case joins.
    #[allow(clippy::too_many_lines, clippy::cognitive_complexity)]
    pub async fn preview_calibration<R: CalibrationRules + ?Sized>(
        &self,
        rules: &R,
        lights: &[DraftLight],
        incoming: &[DraftInput],
    ) -> Result<CalibrationPreview> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let facts =
            Facts::read(&mut snapshot, rules, &Digests::new(), &self.master_checks()).await?;
        let incoming: Vec<SessionInput> = incoming
            .iter()
            .map(|draft| {
                let mut input = draft.input.clone();
                let link = draft
                    .camera_choice
                    .map(|camera_id| CameraLink { camera_id, basis: CameraBasis::Confirmed });
                input.camera = match_camera(&facts.cameras, link, draft.camera_model.as_deref());
                input
            })
            .collect();
        let mut all = facts.inputs.clone();
        all.extend(incoming.iter().cloned());

        let mut preview = CalibrationPreview::default();
        for draft in lights {
            let mut light = draft.light.clone();
            light.camera = match_camera(&facts.cameras, None, draft.camera_model.as_deref());
            if let Some(rig_id) = draft.rig_id {
                let versions = load_rig_versions(&mut snapshot, rig_id).await?;
                let version = draft
                    .rig_version_id
                    .and_then(|id| versions.iter().find(|version| version.id == id))
                    .or_else(|| RigVersion::for_night(&versions, light.night))
                    .cloned();
                light.rig = Some(LightRig { rig_id, version, versions });
                // As `session_light` reads a session once indexed: the camera
                // its rig version recorded is the light's, not a model match.
                if let Some(camera_id) = light
                    .rig
                    .as_ref()
                    .and_then(|rig| rig.version.as_ref())
                    .and_then(|version| version.optics.camera_id)
                {
                    light.camera = platevault_model::MatchCamera::Known { camera_id };
                }
            }
            let camera = match light.camera {
                platevault_model::MatchCamera::Known { camera_id } => {
                    facts.cameras.iter().find(|camera| camera.id == camera_id)
                }
                _ => None,
            };
            let states = KINDS
                .iter()
                .map(|&kind| {
                    let declined = camera
                        .and_then(|camera| camera_default(camera, kind, &PinState::Unresolved));
                    let state = match declined {
                        Some(PinState::Declined { origin }) => DraftKind::Declined(origin),
                        _ => DraftKind::Matched(rules.match_session(
                            kind,
                            &light,
                            &all,
                            &facts.settings,
                        )),
                    };
                    (kind, state)
                })
                .collect();
            preview.lights.push(states);
        }

        preview.receiving = vec![Receiving::default(); incoming.len()];
        if incoming.is_empty() {
            snapshot.rollback().await?;
            return Ok(preview);
        }
        let sessions: Vec<String> = sqlx::query_scalar(
            "SELECT session_id FROM session_calibration \
             WHERE session_id IN (SELECT id FROM sessions WHERE superseded_by IS NULL) \
             ORDER BY session_id",
        )
        .fetch_all(&mut *snapshot)
        .await?;
        for session_id in sessions {
            let session_id = parse_uuid(&session_id)?;
            let Some(light) = session_light(&mut snapshot, session_id, &facts.cameras).await?
            else {
                continue;
            };
            let calibration = read_calibration(&mut snapshot, session_id).await?;
            let members: Vec<String> = sqlx::query_scalar(
                "SELECT asset_id FROM session_members WHERE session_id = ?1 ORDER BY asset_id",
            )
            .bind(session_id.to_string())
            .fetch_all(&mut *snapshot)
            .await?;
            let receiver = Receiver {
                session_id,
                generation: calibration.generation,
                filter: light.capture.values.get(&EvidenceField::Filter).map(|v| v.value.clone()),
                night: light.night,
                members,
            };
            for (index, input) in incoming.iter().enumerate() {
                let kind = input.kind;
                let receiving = &mut preview.receiving[index];
                let current = calibration.kind(kind);
                if waiting(current) {
                    let offered = rules.match_session(kind, &light, &all, &facts.settings);
                    match offered.offers.first() {
                        Some(top) if top.target.input == input.input && top.pinnable() => {
                            receiving.used_for.push(receiver.clone());
                        }
                        Some(top) if top.target.input == input.input => {
                            receiving.suggested_for.push(receiver.clone());
                        }
                        _ => {}
                    }
                    continue;
                }
                match current {
                    PinState::Declined { .. } => {
                        let offered = rules.match_session(
                            kind,
                            &light,
                            std::slice::from_ref(input),
                            &facts.settings,
                        );
                        if !offered.offers.is_empty() {
                            receiving.also_use_for.push(receiver.clone());
                        }
                    }
                    PinState::Pinned { target, .. } => {
                        let Some(pinned) = pinned_side(&mut snapshot, &facts, target).await? else {
                            continue;
                        };
                        let better = rules.better_than(
                            kind,
                            &light,
                            &pinned,
                            std::slice::from_ref(input),
                            &facts.settings,
                        );
                        if !better.is_empty() {
                            receiving.better_for.push(receiver.clone());
                        }
                    }
                    PinState::Unresolved | PinState::Suggested { .. } => {}
                }
            }
        }
        snapshot.rollback().await?;
        Ok(preview)
    }

    /// The current raw set or adopted master holding any of `assets`: what
    /// an imported raw set became once indexed. `None` when none does.
    ///
    /// # Errors
    /// `PersistenceFailure` for an unreadable or corrupt catalog.
    pub async fn input_holding<R: CalibrationRules + ?Sized>(
        &self,
        rules: &R,
        assets: &std::collections::BTreeSet<Uuid>,
    ) -> Result<Option<(platevault_model::InputRef, InputKind)>> {
        let mut conn = self.reader().await?;
        let mut snapshot = conn.begin().await?;
        let facts =
            Facts::read(&mut snapshot, rules, &Digests::new(), &self.master_checks()).await?;
        snapshot.rollback().await?;
        Ok(facts
            .inputs
            .into_iter()
            .find(|input| {
                input.files.iter().any(|file| file.asset_id.is_some_and(|id| assets.contains(&id)))
            })
            .map(|input| (input.input, input.kind)))
    }
}

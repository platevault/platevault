// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Session calibration pins (spec 064 LIB-FR-17, LIB-FR-23 to LIB-FR-26; 068
//! CAL-FR-02, CAL-FR-05, CAL-FR-08, CAL-FR-16/17, CAL-FR-19 to CAL-FR-22;
//! D-W101 to D-W106, D-W113).
//!
//! Ingestion records every new light session's calibration with matching
//! pending, inside the ingestion transaction, and the camera's "Don't use
//! darks" and "Don't use bias" settle those kinds as No. Matching runs after
//! the commit and again on restart: [`Catalog::match_pending_calibration`]
//! fills only kinds still waiting (unresolved or suggested), never a pin or a
//! No, and clears the pending flag in the transaction that writes the result,
//! so a crash leaves the session pending and a rerun changes nothing. A rig
//! confirmation and calibration arriving later mark sessions pending again.
//! Import never waits for any of it.
//!
//! The user confirms a suggestion, chooses No or reassigns a kind against the
//! calibration generation they saw. A pin's health is computed on read from
//! the catalog's latest observation of its files: the pin stays when a file
//! changed or went missing. Hide and Move to Trash of a master or raw set
//! read who uses it through the pin indexes and the Closed snapshots.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;

use platevault_model::{
    pin_matches, Asset, Availability, CalibrationHealth, CalibrationInputProject,
    CalibrationInputUse, CalibrationNeed, CalibrationRules, Camera, CameraBasis, CameraLink,
    CameraResolution, CaptureEvidence, CaptureKey, DeclineOrigin, InputForm, InputKind, InputRef,
    LibraryError, LibraryErrorCode, LightRig, MasterOrigin, MasterRefusal, MasterRefusalReason,
    MatchCamera, MatchCaution, MatchOffer, ObservationFingerprint, PendingChange, PinHealth,
    PinOrigin, PinState, PinTarget, PinnedFile, ProcessingMasterOffer, ProjectBasis,
    ProjectLifecycle, Revision, SessionCalibration, SessionCalibrationStatus, SessionInput,
    SessionLight, SessionNeeds, WorkflowSettings,
};
use sqlx::sqlite::SqliteConnection;
use sqlx::{Connection, Row};
use time::Date;
use uuid::Uuid;

use crate::import::{record_decided, DecidedBy};

use super::inventory::{self, CopyCheck, Listed, MasterChecks};
use super::versions::{record_of, record_versions, refused};
use super::{light_capture, load_master, night_of};
use crate::admission::read_calibration;
use crate::import::SessionWrite;
use crate::project_output::require_open;
use crate::rigs::cameras::{
    link_session_camera_by_model, load_cameras, load_derived_camera, load_session_camera,
    DerivedCamera,
};
use crate::rigs::versions::{load_rig_versions, load_session_rig_version};
use crate::workflow_settings::read_workflow_settings;
use crate::{
    blocking, current_digest, current_member_assets, fingerprint_matches, from_json, from_text,
    hash_recorded, listed_sessions, load_assets, load_location, load_session_row, now, parse_uuid,
    successors_of, to_json, to_text, Catalog, Members, Result, SourceProbe, SourceRoot,
};

mod catalog_masters;
mod catalog_matching;
mod catalog_pins;
mod hooks_facts;
pub use hooks_facts::*;
mod ingestion;
pub use ingestion::*;
mod projects_offers;
pub(super) use projects_offers::*;
mod writes_health;
pub use writes_health::*;

const KINDS: [InputKind; 3] = [InputKind::Bias, InputKind::Dark, InputKind::Flat];

mod preview;
pub use preview::{CalibrationPreview, DraftInput, DraftKind, DraftLight, Receiver, Receiving};

/// How many times matching plans again when a newer master rehash discards
/// its plan.
const MATCH_ATTEMPTS: usize = 8;

const DATE: &[time::format_description::BorrowedFormatItem<'static>] =
    time::macros::format_description!("[year]-[month]-[day]");

const DATE_TIME: &[time::format_description::BorrowedFormatItem<'static>] =
    time::macros::format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]");

/// Digests hashed for matching, by asset, with the observation they hashed.
type Digests = HashMap<Uuid, (String, ObservationFingerprint)>;

/// One light session a Project holds, with the Target it joined on, that
/// Target's subject while it is still one, and its group's rig. A held
/// session keeps its Target and group when its subject or rig is removed or
/// re-pointed (PRJ-FR-02).
#[derive(Clone, Debug)]
pub struct HeldLight {
    pub target_id: Uuid,
    pub subject_id: Option<Uuid>,
    pub rig_id: Uuid,
    pub light: SessionLight,
}

/// What a Project's exposure-mismatch warning reads (PRJ-FR-11), in one
/// snapshot: each light session it holds, by subject, rig and add order, and
/// every dark one may use.
#[derive(Clone, Debug)]
pub struct ProjectDarkBasis {
    pub settings: WorkflowSettings,
    pub lights: Vec<HeldLight>,
    pub darks: Vec<SessionInput>,
}

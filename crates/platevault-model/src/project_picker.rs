// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The Add sessions… picker's read (spec 066 VSEL-FR-03, VSEL-FR-04): the
//! Ready sessions a Project could take, the Project's suggestions first,
//! each with the evidence that orders it. Unknown geometry is `None`, never
//! zero.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{AdmissionBasis, AdmissionBlocker, FieldOfView, GroupName, Revision, SessionAdmission};

/// Where a row's field of view comes from.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub enum FovProvenance {
    /// The confirmed rig's sensor, pixel size and focal length.
    Equipment,
    /// The session's anchor frame header.
    Header,
}

/// A row's field of view with where it comes from (VSEL-FR-04).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct PickerFov {
    pub field: FieldOfView,
    pub provenance: FovProvenance,
}

/// The group an add would put a session in: a dry run of placement.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct PickerGroup {
    /// `None` for a group the add would create.
    pub group_id: Option<Uuid>,
    pub name: GroupName,
    /// The session joins flagged "Framing unknown" (PRJ-FR-31).
    pub framing_unknown: bool,
}

/// One Ready session of the picker.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct PickerRow {
    pub session_id: Uuid,
    /// The session's confirmed Target and rig: the match reason, never OBJECT.
    pub target_id: Uuid,
    pub target_designation: String,
    pub rig_id: Uuid,
    pub rig_name: String,
    /// The Project's suggestion: its Target is a subject and its rig is on the list.
    pub suggested: bool,
    /// An add puts the Target on the Project's subjects (VSEL-FR-03).
    pub adds_target: bool,
    /// An add puts the rig on the Project's rigs (VSEL-AC-18).
    pub adds_rig: bool,
    pub basis: AdmissionBasis,
    /// The session's decision revision when read; an add names it.
    pub decision_revision: Revision,
    /// What keeps it from being added for now, such as calibration not settled.
    pub blockers: Vec<AdmissionBlocker>,
    pub fov: Option<PickerFov>,
    /// Degrees from the session's pointing to the nearest subject; `None`
    /// when either position is unknown.
    pub separation_deg: Option<f64>,
    /// Percent of the footprint shared with the group it would join; `None`
    /// without a footprint on both sides.
    pub overlap_percent: Option<f64>,
    pub joins: PickerGroup,
}

/// The picker: rows in order, suggestions first.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ProjectPicker {
    pub project_id: Uuid,
    pub rows: Vec<PickerRow>,
    /// Sessions one step from the rows: their Target is a subject, their rig
    /// is only suggested and on the Project's rig list, and nothing else
    /// holds them back. `project_confirm_and_add_sessions` confirms the rig
    /// and adds them in one command.
    pub confirmable: Vec<ConfirmableSession>,
}

/// A session whose suggested Target is a subject of the Project, or whose
/// suggested rig is on its list, and that lacks nothing else; confirming
/// what is suggested makes it Ready (F-26).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ConfirmableSession {
    pub session_id: Uuid,
    pub target_id: Uuid,
    /// The Target is only suggested, and confirming it is part of the action.
    pub confirms_target: bool,
    /// The suggested rig the action confirms, with its name; `None` when the session's rig is confirmed already.
    pub rig_id: Option<Uuid>,
    pub rig_name: Option<String>,
    pub date_basis: Option<String>,
}

/// A session the catalog offers a Project before its evidence is read.
#[derive(Clone, Debug)]
pub struct PickerCandidate {
    pub session_id: Uuid,
    pub target_id: Uuid,
    pub rig_id: Uuid,
    pub date_basis: Option<String>,
    pub suggested: bool,
    pub admission: SessionAdmission,
}

/// What `project_confirm_and_add_sessions` did: confirming a rig regroups the
/// session on that rig's field, and a regrouped session needs its review and
/// calibration again, so only the sessions that stand Ready join.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct ConfirmAndAdded {
    pub desired: crate::ProjectDesired,
    /// The sessions that joined, after any regroup.
    pub added: Vec<Uuid>,
    /// Sessions with their rig confirmed that did not join, each with what
    /// keeps it out.
    pub left_out: Vec<LeftOut>,
}

/// A session that did not join after its rig was confirmed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct LeftOut {
    pub session_id: Uuid,
    pub blockers: Vec<AdmissionBlocker>,
}

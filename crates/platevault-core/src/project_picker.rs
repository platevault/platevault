// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The Add sessions… picker (spec 066 VSEL-FR-03, VSEL-FR-04, VSEL-AC-01,
//! VSEL-AC-02, VSEL-AC-08, VSEL-AC-18): the Ready sessions a Project could
//! take with their evidence, in order. The Project's suggestions come first;
//! within each tier a session with a certified coverage of the group it
//! joins sorts by that coverage, then a session with pointing by angular
//! separation, and a session without either after them. The coverage is the
//! one placement joined on ([`crate::grouping::coverage_certified`], on the
//! rig's field); unknown geometry is `None`, never zero, and never removes a
//! session.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use skymath::{separation, Angle, Equatorial};
use uuid::Uuid;

use crate::grouping::{coverage_certified, Coverage, CoverageSide};
use crate::library::Library;
use crate::project_groups::{place_sessions, SessionToPlace};
use crate::rig::field_of_view;
use crate::{
    ConfirmableSession, FieldOfView, FovProvenance, FramingEvidence, FramingMargins, LibraryError,
    OpticsSignature, PickerCandidate, PickerFov, PickerGroup, PickerRow, ProjectGroup,
    ProjectPicker, SessionPlacement,
};

/// What the picker reads about one candidate beyond the catalog's admission.
#[derive(Clone, Debug)]
pub struct PickerSession {
    pub candidate: PickerCandidate,
    pub target_designation: String,
    pub rig_name: String,
    /// The confirmed rig's field of view, when its equipment gives one.
    pub equipment_field: Option<FieldOfView>,
    /// The optics' field of view, which coverage is measured on; the
    /// framing's header field is only the exposure's own fact.
    pub field: Option<FieldOfView>,
    pub optics: OpticsSignature,
    /// `None` for a session without pointing.
    pub framing: Option<FramingEvidence>,
}

/// What the picker reads about the Project.
#[derive(Clone, Debug)]
pub struct PickerProject {
    pub groups: Vec<ProjectGroup>,
    /// The Project's subject Targets with their position, when known.
    pub subjects: Vec<(Uuid, Option<(f64, f64)>)>,
    pub rig_ids: Vec<Uuid>,
}

/// The picker's rows for `sessions`, in order.
///
/// # Errors
/// `InvalidInput` when a new group's default name leaves no folder name.
pub fn picker_rows(
    project: &PickerProject,
    sessions: Vec<PickerSession>,
    margins: &FramingMargins,
) -> Result<Vec<PickerRow>, LibraryError> {
    let mut rows = Vec::with_capacity(sessions.len());
    let mut dates = BTreeMap::new();
    let mut evidences = BTreeMap::new();
    for session in sessions {
        dates.insert(session.candidate.session_id, session.candidate.date_basis.clone());
        // A footprint (the rig's field, pointing and a sky angle), then
        // pointing only, then no geometry (VSEL-FR-04, VSEL-AC-02).
        let evidence: u8 = match session.framing.as_ref() {
            Some(framing) if session.field.is_some() && framing.sky_angle_deg.is_some() => 2,
            Some(_) => 1,
            None => 0,
        };
        evidences.insert(session.candidate.session_id, evidence);
        rows.push(row(project, session, margins)?);
    }
    rows.sort_by(|left, right| {
        order(left, right, evidences[&left.session_id], evidences[&right.session_id]).then_with(
            || {
                dates[&left.session_id]
                    .cmp(&dates[&right.session_id])
                    .then(left.session_id.cmp(&right.session_id))
            },
        )
    });
    Ok(rows)
}

fn row(
    project: &PickerProject,
    session: PickerSession,
    margins: &FramingMargins,
) -> Result<PickerRow, LibraryError> {
    let PickerSession {
        candidate,
        target_designation,
        rig_name,
        equipment_field,
        field,
        optics,
        framing,
    } = session;
    let plan = place_sessions(
        &project.groups,
        &[SessionToPlace {
            session_id: candidate.session_id,
            rig_id: candidate.rig_id,
            rig_name: rig_name.clone(),
            optics,
            framing,
            field,
            expected: None,
            decision_revision: candidate.admission.intake.decision_revision,
            target_id: candidate.target_id,
        }],
        margins,
    )?;
    let add = &plan.adds[0];
    let joined = project.groups.iter().find(|group| group.id == add.group_id);
    let name = match (joined, plan.groups.first()) {
        (Some(group), _) => group.name.clone(),
        (None, Some(created)) => created.name.clone(),
        (None, None) => unreachable!("a placement names an existing or a planned group"),
    };
    let overlap_percent = joined.and_then(|group| {
        let verdict = coverage_certified(
            CoverageSide { framing: group.framing.as_ref()?, rig_field: field },
            CoverageSide { framing: framing.as_ref()?, rig_field: field },
            margins.min_overlap_percent,
        );
        match verdict {
            Coverage::Certified { percent } => Some(percent),
            Coverage::Rejected | Coverage::Unknown => None,
        }
    });
    // The exposure's own header field carries its pixel dimensions (a crop
    // included) and capture-time optics; the rig's full-sensor field is the fallback.
    let fov = framing
        .and_then(|framing| framing.field)
        .map(|field| PickerFov { field, provenance: FovProvenance::Header })
        .or_else(|| {
            equipment_field.map(|field| PickerFov { field, provenance: FovProvenance::Equipment })
        });
    Ok(PickerRow {
        session_id: candidate.session_id,
        target_id: candidate.target_id,
        target_designation,
        rig_id: candidate.rig_id,
        rig_name,
        suggested: candidate.suggested,
        adds_target: !project.subjects.iter().any(|(id, _)| *id == candidate.target_id),
        adds_rig: !project.rig_ids.contains(&candidate.rig_id),
        basis: crate::AdmissionBasis {
            grouping_revision: candidate.admission.intake.grouping_revision,
            calibration_generation: candidate.admission.calibration.generation,
        },
        decision_revision: candidate.admission.intake.decision_revision,
        blockers: candidate.admission.blockers,
        fov,
        separation_deg: framing.and_then(|framing| nearest_subject(project, &framing)),
        overlap_percent,
        joins: PickerGroup {
            group_id: joined.map(|group| group.id),
            name,
            framing_unknown: add.placement == SessionPlacement::FramingUnknown,
        },
    })
}

/// Degrees from the framing's centre to the nearest subject with a position.
fn nearest_subject(project: &PickerProject, framing: &FramingEvidence) -> Option<f64> {
    let from = Equatorial::j2000(
        Angle::from_degrees(framing.ra_deg),
        Angle::from_degrees(framing.dec_deg),
    )
    .ok()?;
    project
        .subjects
        .iter()
        .filter_map(|(_, position)| {
            let (ra, dec) = (*position)?;
            let to = Equatorial::j2000(Angle::from_degrees(ra), Angle::from_degrees(dec)).ok()?;
            Some(separation(from, to).degrees())
        })
        .filter(|degrees| degrees.is_finite())
        .min_by(f64::total_cmp)
}

/// Suggestions first; then a footprint, a certified coverage (more first),
/// pointing, less separation first; unknown last (VSEL-FR-04, VSEL-AC-02).
fn order(left: &PickerRow, right: &PickerRow, left_evidence: u8, right_evidence: u8) -> Ordering {
    right
        .suggested
        .cmp(&left.suggested)
        .then_with(|| right_evidence.cmp(&left_evidence))
        .then_with(|| known_first(left.overlap_percent, right.overlap_percent, true))
        .then_with(|| known_first(left.separation_deg, right.separation_deg, false))
}

fn known_first(left: Option<f64>, right: Option<f64>, larger_first: bool) -> Ordering {
    match (left, right) {
        (Some(left), Some(right)) if larger_first => right.total_cmp(&left),
        (Some(left), Some(right)) => left.total_cmp(&right),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

impl Library {
    /// The Add sessions… picker of Project `id` (VSEL-FR-03, VSEL-FR-04):
    /// the Ready sessions with a confirmed Target and rig that it doesn't
    /// hold, its suggestions first, each with its match, blockers, field of
    /// view and provenance, separation, overlap and the group an add would
    /// put it in. A Project that isn't open lists none. Read-only.
    ///
    /// # Errors
    /// `NotFound` for an unknown Project; `PersistenceFailure` for a corrupt
    /// record.
    pub async fn project_session_picker(&self, id: Uuid) -> Result<ProjectPicker, LibraryError> {
        let catalog = self.catalog();
        let project = catalog.project(id).await?;
        let desired = catalog.project_desired(id).await?;
        let margins = catalog.workflow_settings().await?.0.framing;
        let mut subjects = Vec::with_capacity(project.subjects.len());
        for subject in &project.subjects {
            let position = catalog
                .target(subject.target_id)
                .await?
                .candidate
                .coordinates
                .map(|coordinates| (coordinates.ra_deg, coordinates.dec_deg));
            subjects.push((subject.target_id, position));
        }
        let mut sessions = Vec::new();
        for candidate in catalog.project_picker_candidates(id).await? {
            let equipment = catalog.equipment(candidate.rig_id).await?;
            let version =
                catalog.session_rig_version(candidate.session_id).await?.map(|v| v.optics);
            let field = self.rig_field(version.as_ref(), &equipment).await?;
            let optics = version.unwrap_or(crate::projects::UNKNOWN_OPTICS);
            let framing = catalog
                .session(candidate.session_id)
                .await?
                .summary
                .session
                .framing
                .as_ref()
                .map(FramingEvidence::from);
            sessions.push(PickerSession {
                target_designation: catalog
                    .target(candidate.target_id)
                    .await?
                    .candidate
                    .designation,
                rig_name: equipment.name.clone(),
                equipment_field: field_of_view(&equipment),
                field,
                optics,
                framing,
                candidate,
            });
        }
        let project = PickerProject { groups: desired.groups, subjects, rig_ids: project.rig_ids };
        let mut confirmable = Vec::new();
        for found in catalog.project_confirmable_sessions(id).await? {
            confirmable.push(ConfirmableSession {
                session_id: found.session_id,
                target_id: found.target_id,
                rig_id: found.rig_id,
                confirms_target: found.confirms_target,
                rig_name: match found.rig_id {
                    Some(rig) => Some(catalog.equipment(rig).await?.name),
                    None => None,
                },
                date_basis: found.date_basis,
            });
        }
        Ok(ProjectPicker {
            project_id: id,
            rows: picker_rows(&project, sessions, &margins)?,
            confirmable,
        })
    }
}

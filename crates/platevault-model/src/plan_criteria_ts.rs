// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! The TS declarations of the plan criteria contract v4.1
//! (`specs/063-clean-rebuild-contract/contracts/plan-criteria-ipc.md`,
//! Types), one per wire shape. Only their types are used: a field of the
//! model that carries criteria names one with `specta(type = ...)`, so every
//! reply and request exports the contract's `number`, not specta's
//! `number | null` for an `f64`, and the five plan criteria commands export
//! the same types. The serde rules stay on the model types.
#![allow(dead_code, non_snake_case)]

use serde::Serialize;
use uuid::Uuid;

/// A finite JSON number: TS `number`. specta renders an `f64` as
/// `number | null` (serde writes NaN as `null`); every number here is
/// validated finite.
pub struct FiniteNumber;

impl specta::Type for FiniteNumber {
    fn definition(types: &mut specta::Types) -> specta::datatype::DataType {
        // Any 32-bit integer primitive renders as plain `number`.
        <u32 as specta::Type>::definition(types)
    }
}

use crate::{CriteriaSources, Darkness, Revision};

/// One band's Moon-avoidance curve (spec 047 FR-009/010).
#[derive(Serialize, specta::Type)]
#[serde(rename = "PlanMoonCurve", rename_all = "camelCase")]
pub struct Curve {
    /// The separation required at full Moon, in [0, 180] degrees.
    #[specta(type = FiniteNumber)]
    distance_deg: f64,
    /// The half width in days from full Moon, in [0.5, 30].
    #[specta(type = FiniteNumber)]
    width_days: f64,
}

/// Every band's Moon-avoidance curve.
#[derive(Serialize, specta::Type)]
#[serde(rename = "PlanMoonAvoidance")]
pub struct Moon {
    L: Curve,
    R: Curve,
    G: Curve,
    B: Curve,
    Ha: Curve,
    SII: Curve,
    OIII: Curve,
}

/// The bands a Project overrides: each optional, never `null`; a band
/// left out inherits the library's curve.
#[derive(Serialize, specta::Type)]
#[serde(rename = "PlanMoonOverride")]
pub struct MoonOverride {
    #[specta(optional)]
    L: Curve,
    #[specta(optional)]
    R: Curve,
    #[specta(optional)]
    G: Curve,
    #[specta(optional)]
    B: Curve,
    #[specta(optional)]
    Ha: Curve,
    #[specta(optional)]
    SII: Curve,
    #[specta(optional)]
    OIII: Curve,
}

/// A full criteria set: the library's, or the effective one after a merge.
#[derive(Serialize, specta::Type)]
#[serde(rename = "PlanCriteriaValues", rename_all = "camelCase")]
pub struct Values {
    /// Geometric altitude above a flat horizon, without refraction, in [0, 90).
    #[specta(type = FiniteNumber)]
    min_altitude_deg: f64,
    darkness: Darkness,
    /// The input Moon rule of every band.
    moon: Moon,
    /// Shortest window kept after inward rounding, 1 to 1440.
    min_duration_minutes: u32,
}

/// A Project's overrides: `null`, or a band left out of `moon`, inherits.
#[derive(Serialize, specta::Type)]
#[serde(rename = "PlanCriteriaOverride", rename_all = "camelCase")]
pub struct Override {
    #[specta(type = Option<FiniteNumber>)]
    min_altitude_deg: Option<f64>,
    darkness: Option<Darkness>,
    /// Only the bands the Project overrides; `{}` overrides none.
    moon: MoonOverride,
    min_duration_minutes: Option<u32>,
}

/// The library's stored criteria at their revision.
#[derive(Serialize, specta::Type)]
#[serde(rename = "LibraryPlanCriteria", rename_all = "camelCase")]
pub struct LibraryCriteria {
    criteria: Values,
    revision: Revision,
}

/// The criteria a read used, with the source of each field.
#[derive(Serialize, specta::Type)]
#[serde(rename = "EffectivePlanCriteria", rename_all = "camelCase")]
pub struct Effective {
    values: Values,
    sources: CriteriaSources,
    /// The library row's revision the values were merged from.
    library_revision: Revision,
    /// The Project the values were merged for; `null` for a library-only read.
    project_id: Option<Uuid>,
    /// That Project's override revision; `null` when `projectId` is.
    override_revision: Option<Revision>,
}

/// A Project's stored override and the criteria it plans under.
#[derive(Serialize, specta::Type)]
#[serde(rename = "ProjectPlanCriteria", rename_all = "camelCase")]
pub struct ProjectCriteria {
    project_id: Uuid,
    r#override: Override,
    /// The override's own revision: 0 until the first save.
    revision: Revision,
    effective: Effective,
}

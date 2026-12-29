// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Telescope, reducer and filter records (spec 072 PLAN-EQ-FR-01, -05;
//! D-W87, D-W155). Each is its own Settings > Equipment record with an id and
//! a revision, edited only on itself. A rig version names its telescope and
//! reducer by id ([`crate::OpticsSignature`]) and a rig's filter list selects
//! filter records ([`crate::RigFilters`]), so one filter serves any number of
//! rigs. `revision` is 0 for a record not saved yet.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::passband::Passband;
use crate::{normalize_rig_filters, Band, LibraryError, Revision, RigFilter};

/// A telescope: its name and focal length, `None` while unknown.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct Telescope {
    pub id: Uuid,
    pub name: String,
    pub focal_length_mm: Option<f64>,
    pub revision: Revision,
}

impl Telescope {
    /// The record as saved: name trimmed.
    ///
    /// # Errors
    /// `InvalidInput` naming `name` for a blank name, or `focalLengthMm` for
    /// a focal length that is not a positive finite number.
    pub fn normalized(&self) -> Result<Self, LibraryError> {
        let name = record_name(&self.name, "telescope")?;
        if self.focal_length_mm.is_some_and(|mm| !positive(mm)) {
            return Err(LibraryError::invalid_field(
                "focalLengthMm",
                format!("telescope {name}: the focal length is not a positive length"),
            ));
        }
        Ok(Self { name, ..self.clone() })
    }
}

/// A reducer or flattener: its name and the factor it scales a telescope's
/// focal length by (D-W155).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct Reducer {
    pub id: Uuid,
    pub name: String,
    // Positive and finite once saved, so never `null` on the wire.
    #[cfg_attr(feature = "wire", specta(type = specta_typescript::Number))]
    pub factor: f64,
    pub revision: Revision,
}

impl Reducer {
    /// The record as saved: name trimmed.
    ///
    /// # Errors
    /// `InvalidInput` naming `name` for a blank name, or `factor` for a
    /// factor that is not a positive finite number.
    pub fn normalized(&self) -> Result<Self, LibraryError> {
        let name = record_name(&self.name, "reducer")?;
        if !positive(self.factor) {
            return Err(LibraryError::invalid_field(
                "factor",
                format!("reducer {name}: the factor is not a positive number"),
            ));
        }
        Ok(Self { name, ..self.clone() })
    }
}

/// A filter: its name, the FITS FILTER values it matches and the bands it
/// passes. A rig's list shows it as a [`RigFilter`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]
pub struct FilterRecord {
    pub id: Uuid,
    pub name: String,
    pub match_values: Vec<String>,
    /// 1 to 8 top-hat passbands (FR-010c); the stored description.
    #[serde(default)]
    pub passbands: Vec<Passband>,
    /// Derived from the passbands on save; legacy input with no passbands
    /// migrates to the named passbands of these bands.
    pub bands: Vec<Band>,
    /// As [`RigFilter::curve_override`].
    #[serde(default)]
    pub curve_override: bool,
    pub revision: Revision,
}

impl FilterRecord {
    /// The record as saved, normalized as a rig filter is
    /// ([`normalize_rig_filters`]).
    ///
    /// # Errors
    /// `InvalidInput` for a blank name or FILTER value, or no passband.
    pub fn normalized(&self) -> Result<Self, LibraryError> {
        let filter = normalize_rig_filters(std::slice::from_ref(&self.as_rig_filter()))
            .map_err(unindexed)?
            .remove(0);
        Ok(Self::from_rig_filter(filter, self.revision))
    }

    /// How a rig's list shows this record.
    #[must_use]
    pub fn as_rig_filter(&self) -> RigFilter {
        RigFilter {
            id: self.id,
            name: self.name.clone(),
            match_values: self.match_values.clone(),
            passbands: self.passbands.clone(),
            bands: self.bands.clone(),
            curve_override: self.curve_override,
        }
    }

    #[must_use]
    pub fn from_rig_filter(filter: RigFilter, revision: Revision) -> Self {
        let RigFilter { id, name, match_values, passbands, bands, curve_override } = filter;
        Self { id, name, match_values, passbands, bands, curve_override, revision }
    }
}

/// An edit of a filter record saved with a rig's list
/// (`Catalog::save_rig_filters_editing`): the fields the user changed, each
/// `None` keeping the saved field, at the record revision the edit was read
/// at.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FilterRecordEdit {
    pub id: Uuid,
    pub name: Option<String>,
    pub match_values: Option<Vec<String>>,
    /// Replaces the passbands; with `bands` only, the passbands become the
    /// named passbands of those bands.
    pub passbands: Option<Vec<Passband>>,
    pub bands: Option<Vec<Band>>,
    pub curve_override: Option<bool>,
    pub revision: Revision,
}

/// A filter the user took off a rig's list, saved with the list: the record
/// revision the removal was read at. A record edited since is a conflict, so
/// a removal never silently drops a rename saved after the caller's read.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct FilterRemoval {
    pub id: Uuid,
    pub revision: Revision,
}

fn record_name(name: &str, what: &str) -> Result<String, LibraryError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(LibraryError::invalid_field("name", format!("the {what} name is blank")));
    }
    Ok(name.to_owned())
}

fn positive(value: f64) -> bool {
    value.is_finite() && value > 0.0
}

/// A one-filter list's refusal names `0.field`; the record's is `field`.
fn unindexed(error: LibraryError) -> LibraryError {
    match error {
        LibraryError::InvalidField { field, message } => {
            let path = field.as_str().strip_prefix("0.").unwrap_or(field.as_str()).to_owned();
            LibraryError::invalid_field(&path, message)
        }
        error => error,
    }
}

// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Whether a frame's pointing lies inside a Target's footprint (D-W124). The
//! scan's assessment (`platevault-core`) and Project admission share it:
//! admission recomputes containment against the current library Targets
//! instead of trusting a stored inferred association.

use std::collections::HashMap;
use std::sync::OnceLock;

use platevault_model::{AngularSize, CaptureMetadata};
use target_match::skymath::{self as sky, Angle, Equatorial};
use uuid::Uuid;

/// The only frame a stored Target position is read in.
pub const ICRS_FRAME: &str = "icrs";

/// The bundled seed's catalogued extents, by Target id.
static SEED_EXTENTS: OnceLock<HashMap<Uuid, AngularSize>> = OnceLock::new();

/// Register the bundled seed's extents, so admission reads a saved Target
/// with no stored extent at the seed's, as the scan does. Core registers them
/// when it opens a library; the first registration stands.
/// shortcut: one process-wide seed, because the seed is bundled in the build;
/// pass it through the catalog if a build ever carries more than one.
pub fn register_seed_extents(extents: impl IntoIterator<Item = (Uuid, AngularSize)>) {
    let _ = SEED_EXTENTS.set(extents.into_iter().collect());
}

/// A saved Target's footprint as the scan reads it: its stored extent, else
/// the bundled seed's for the same id. A seed record nobody saved is never
/// asked for: only saved Targets reach this.
#[must_use]
pub fn effective_size(id: Uuid, stored: Option<AngularSize>) -> Option<AngularSize> {
    stored.or_else(|| SEED_EXTENTS.get()?.get(&id).copied())
}

/// A J2000 position from degrees; `None` when out of range.
#[must_use]
pub fn position(ra_deg: f64, dec_deg: f64) -> Option<Equatorial> {
    Equatorial::j2000(Angle::from_degrees(ra_deg), Angle::from_degrees(dec_deg)).ok()
}

/// Plate-solved centre when valid, else the header pointing.
#[must_use]
pub fn frame_pointing(frame: &CaptureMetadata) -> Option<(f64, f64, Equatorial)> {
    [(frame.wcs_ra_deg, frame.wcs_dec_deg), (frame.ra_deg, frame.dec_deg)].into_iter().find_map(
        |(ra, dec)| {
            let (ra, dec) = (ra?, dec?);
            position(ra, dec).map(|pointing| (ra, dec, pointing))
        },
    )
}

/// Whether `pointing` lies inside the footprint around `centre`, the ellipse
/// of `size` (major axis at its position angle east of north). Without a
/// position angle an elongated extent is read as the circle of its minor
/// axis, never larger than the object. `None` without a minor axis: a major
/// axis alone is no measured footprint.
#[must_use]
pub fn footprint_holds(
    centre: Equatorial,
    size: &AngularSize,
    pointing: Equatorial,
) -> Option<bool> {
    let major = size.major_arcmin / 2.0;
    let minor = (size.minor_arcmin? / 2.0).min(major);
    if !(major.is_finite() && minor.is_finite() && minor > 0.0) {
        return None;
    }
    let separation = sky::separation(centre, pointing).degrees() * 60.0;
    let Some(pa_deg) = size.pa_deg.filter(|_| minor < major) else {
        return Some(separation <= minor);
    };
    let bearing = sky::position_angle(centre, pointing).degrees();
    let offset = (bearing - pa_deg).to_radians();
    let (along, across) = (separation * offset.cos() / major, separation * offset.sin() / minor);
    Some(along.mul_add(along, across * across) <= 1.0)
}

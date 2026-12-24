// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! Acquisition and calibration session modeling boundaries.

pub mod camera_body;
pub mod clustering;
pub mod identity;
pub mod key;
pub mod observing_night;
pub mod optic_train;

pub use camera_body::camera_body_id;
pub use clustering::{
    angular_separation_deg, circular_mean_deg, derive_clustering, fov_angle_deg, fov_diagonal_deg,
    rotation_axial_distance_deg, Assignment, ClusteringResult, ExistingFraming, NewFramingGroup,
    SessionGeometry, ToleranceParams, UnassignedReason,
};
pub use identity::{
    dark_exposure_tolerance_us, BiasSessionDiscriminators, CameraGeometryIdentity,
    CaptureDiscriminators, DarkSessionDiscriminators, DarkTemperatureMode, FlatOrientationIdentity,
    FlatSessionDiscriminators, IdentityValue, ImageParity, LightGeometryIdentity,
    LightSessionDiscriminators, RasterDimensions, SessionDiscriminators, SessionIdentity,
    SessionKind,
};
pub use key::{observing_night, KeyError, ObserverContext, SessionKey, SessionKeyParts};
pub use observing_night::{
    observing_night_at_offset, observing_night_in_zone, ObservingNight, ObservingNightDerivation,
    ObservingNightError,
};
pub use optic_train::optic_train_key;

pub const CRATE_NAME: &str = env!("CARGO_PKG_NAME");

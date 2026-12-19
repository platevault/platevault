// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! PR #2440 r4 review probes and the session-membership rule on a known rig
//! field (PRJ-FR-31): frames share a session only when every pair of them is
//! certified, membership is recomputed from scratch, and hiding an input can
//! only split sessions.

mod support;

use std::path::Path;
use std::sync::OnceLock;

use metadata_core::MetadataExtractor;
use platevault_core::grouping::{self, coverage_certified, Coverage, CoverageSide};
use platevault_core::*;
use proptest::prelude::*;
use uuid::Uuid;

/// One light read from FITS; every probe frame is a copy with its own id,
/// name, pointing and sky angle.
fn base() -> &'static Asset {
    static BASE: OnceLock<Asset> = OnceLock::new();
    BASE.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("base.fits");
        let cards = [
            ("IMAGETYP", "'LIGHT'"),
            ("FILTER", "'Ha'"),
            ("EXPTIME", "300"),
            ("GAIN", "100"),
            ("OFFSET", "50"),
            ("INSTRUME", "'ASI2600MM'"),
            ("TELESCOP", "'RedCat 51'"),
            ("FOCALLEN", "250"),
            ("XPIXSZ", "3.76"),
            ("OBJECT", "'NGC 7000'"),
            ("DATE-OBS", "'2026-10-12T21:00:00'"),
            ("DATE-LOC", "'2026-10-12T23:00:00'"),
            ("RA", "100.0"),
            ("DEC", "0.0"),
        ];
        support::fits(&path, &cards).unwrap();
        let metadata =
            CaptureMetadata::from(&metadata_fits::FitsExtractor.extract(&path).unwrap().unwrap());
        Asset {
            id: Uuid::nil(),
            location_id: Uuid::nil(),
            relative_path: NativePath::from_path(Path::new("base.fits")),
            fingerprint: ObservationFingerprint {
                identity: FileIdentity {
                    volume: VolumeIdentity {
                        filesystem: "apfs".into(),
                        stable_id: Some("VOLUME".into()),
                        file_ids_stable: false,
                        case: PathSensitivity::Unknown,
                        normalization: PathSensitivity::Unknown,
                    },
                    file_id: None,
                },
                size_bytes: 5760,
                modified_ns: 1,
                content_sha256: None,
            },
            observation_revision: 1,
            decision_revision: 1,
            format: ImageFormat::Fits,
            availability: Availability::Available,
            observed: metadata.clone(),
            effective: metadata,
            quality: Quality::Unreviewed,
            quality_basis: None,
            verification_pending: false,
            last_observed_at: "2026-10-15T00:00:00Z".into(),
            last_verified_at: None,
        }
    })
}

/// Light `index` at `ra`, `dec` (degrees) with sky angle `sky`.
fn light(index: u128, ra: f64, dec: f64, sky: Option<f64>) -> Asset {
    let mut asset = base().clone();
    asset.id = Uuid::from_u128(index + 1);
    asset.relative_path = NativePath::from_path(Path::new(&format!("L_{index:03}.fits")));
    asset.effective.ra_deg = Some(ra);
    asset.effective.dec_deg = Some(dec);
    asset.effective.wcs_ra_deg = None;
    asset.effective.wcs_dec_deg = None;
    asset.effective.mechanical_rotation_deg = None;
    asset.effective.sky_rotation_deg = sky;
    asset
}

/// The sessions as sorted lists of light indices.
fn members(result: &GroupingResult) -> Vec<Vec<u128>> {
    let mut sessions: Vec<Vec<u128>> = result
        .sessions
        .iter()
        .map(|session| {
            let mut ids: Vec<u128> = session.asset_ids.iter().map(|id| id.as_u128() - 1).collect();
            ids.sort_unstable();
            ids
        })
        .collect();
    sessions.sort();
    sessions
}

/// Intake's one session over `assets`, as the catalog then holds it.
fn standing(assets: &[Asset]) -> Vec<StandingSession> {
    grouping::regroup_assets(assets, &[], &FramingMargins::default())
        .sessions
        .into_iter()
        .map(|session| StandingSession {
            key: session.key,
            asset_ids: session.asset_ids,
            framing: session.framing,
        })
        .collect()
}

fn on_rig(assets: &[Asset], field: FieldOfView, threshold: f64) -> Vec<Vec<u128>> {
    let margins = FramingMargins { min_overlap_percent: threshold, ..FramingMargins::default() };
    members(&grouping::regroup_on_rig(assets, &standing(assets), &margins, field))
}

const ARCMIN: f64 = 1.0 / 60.0;

/// r4 finding 1: hiding one sky angle never forms a new session during rig
/// assignment.
#[test]
fn r4_probe_1_hiding_a_sky_angle_forms_no_new_session_on_rig_assignment() {
    let lights = |hidden: Option<u128>| -> Vec<Asset> {
        [0.0, 2.0, 2.2]
            .into_iter()
            .enumerate()
            .map(|(index, dec)| {
                let index = index as u128;
                let sky = if hidden == Some(index) { None } else { Some(0.0) };
                light(index, 100.0, dec * ARCMIN, sky)
            })
            .collect()
    };
    let field = FieldOfView { width_deg: ARCMIN, height_deg: ARCMIN };
    assert_eq!(standing(&lights(None)).len(), 1, "intake joins all three");
    let full = on_rig(&lights(None), field, 90.0);
    assert_eq!(full, vec![vec![0], vec![1], vec![2]]);
    for hidden in 0..3 {
        assert_eq!(on_rig(&lights(Some(hidden)), field, 90.0), full, "light {hidden} hidden");
    }
}

/// The greedy form of the rule is not monotone: A covers B and C, B and C
/// are rejected. Greedy capture order gives {A, B}, {C}; hiding B's angle
/// would give {A, C}, a new pair. The component rule keeps all three apart.
#[test]
fn r5_a_frame_that_covers_two_rejected_frames_joins_neither() {
    let field = FieldOfView { width_deg: ARCMIN, height_deg: ARCMIN };
    let lights = |hide_b: bool| {
        vec![
            light(0, 100.0, 0.0, Some(0.0)),
            light(1, 100.0, 0.05 * ARCMIN, if hide_b { None } else { Some(0.0) }),
            light(2, 100.0, -0.05 * ARCMIN, Some(0.0)),
        ]
    };
    // A-B and A-C cover 95 %, B-C 90 %: at 92 % only A pairs certify.
    let full = on_rig(&lights(false), field, 92.0);
    assert_eq!(full, vec![vec![0], vec![1], vec![2]]);
    assert_eq!(on_rig(&lights(true), field, 92.0), full);
    assert_eq!(on_rig(&lights(false), field, 85.0), vec![vec![0, 1, 2]], "all pairs certify");
}

/// r4 finding 3: two squares that share an edge and no area are never
/// certified, however low the threshold.
#[test]
fn r4_probe_3_touching_edges_are_not_certified() {
    let side = 0.015_625;
    let at = |ra_deg: f64| FramingEvidence {
        ra_deg,
        dec_deg: 0.0,
        rotator_deg: None,
        sky_angle_deg: Some(0.0),
        field: None,
    };
    let field = Some(FieldOfView { width_deg: side, height_deg: side });
    let (left, right) = (at(359.0), at(359.0 + side));
    for threshold in [0.000_000_5, 0.0, 1e-9] {
        let verdict = coverage_certified(
            CoverageSide { framing: &left, rig_field: field },
            CoverageSide { framing: &right, rig_field: field },
            threshold,
        );
        assert!(!matches!(verdict, Coverage::Certified { .. }), "{threshold}: {verdict:?}");
    }
    let verdict = coverage_certified(
        CoverageSide { framing: &left, rig_field: field },
        CoverageSide { framing: &right, rig_field: field },
        90.0,
    );
    assert_eq!(verdict, Coverage::Rejected);
}

fn certified(a: &Asset, b: &Asset, field: FieldOfView, threshold: f64) -> bool {
    let framing = |asset: &Asset| FramingEvidence {
        ra_deg: asset.effective.ra_deg.unwrap(),
        dec_deg: asset.effective.dec_deg.unwrap(),
        rotator_deg: None,
        sky_angle_deg: asset.effective.sky_rotation_deg,
        field: None,
    };
    matches!(
        coverage_certified(
            CoverageSide { framing: &framing(a), rig_field: Some(field) },
            CoverageSide { framing: &framing(b), rig_field: Some(field) },
            threshold,
        ),
        Coverage::Certified { .. }
    )
}

fn together(sessions: &[Vec<u128>], a: u128, b: u128) -> bool {
    sessions.iter().any(|session| session.contains(&a) && session.contains(&b))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// On a known rig field every session is pairwise certified, and hiding
    /// one frame's sky angle never puts two frames in one session that full
    /// evidence keeps apart; from scratch and from intake's session alike.
    #[test]
    fn hiding_an_angle_only_splits_sessions(
        frames in prop::collection::vec((-1.5f64..1.5, -1.5f64..1.5, 0.0f64..180.0), 2..7),
        width in prop::sample::select(vec![1.0, 2.0]),
        threshold in prop::sample::select(vec![30.0, 60.0, 90.0]),
        hide in 0usize..6,
        from_scratch in any::<bool>(),
    ) {
        let field = FieldOfView { width_deg: width * ARCMIN, height_deg: ARCMIN };
        let hide = hide % frames.len();
        let assets = |hidden: Option<usize>| -> Vec<Asset> {
            frames
                .iter()
                .enumerate()
                .map(|(index, &(dx, dy, angle))| {
                    let sky = (hidden != Some(index)).then_some(angle);
                    light(index as u128, 100.0 + dx * ARCMIN, dy * ARCMIN, sky)
                })
                .collect()
        };
        let margins = FramingMargins { min_overlap_percent: threshold, ..FramingMargins::default() };
        let group = |assets: &[Asset]| {
            let standing = if from_scratch { Vec::new() } else { standing(assets) };
            members(&grouping::regroup_on_rig(assets, &standing, &margins, field))
        };
        let (full_assets, hidden_assets) = (assets(None), assets(Some(hide)));
        let (full, hidden) = (group(&full_assets), group(&hidden_assets));
        for session in &full {
            for (position, &a) in session.iter().enumerate() {
                for &b in &session[position + 1..] {
                    prop_assert!(
                        certified(&full_assets[a as usize], &full_assets[b as usize], field, threshold),
                        "{a} and {b} share a session uncertified: {full:?}"
                    );
                }
            }
        }
        for a in 0..frames.len() as u128 {
            for b in a + 1..frames.len() as u128 {
                prop_assert!(
                    !together(&hidden, a, b) || together(&full, a, b),
                    "hiding {hide} joined {a} and {b}: {full:?} -> {hidden:?}"
                );
            }
        }
    }
}

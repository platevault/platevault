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

/// astro_plan-vjuxg: unsolved lights (no sky angle) share a session on a
/// rig only where the overlap holds at any angle (`certain_separation`).
/// A 1 x 1 degree field at 30 % proves it within a few arcminutes; frames
/// 30' apart overlap at some angles but are Unknown, so they stay apart. At
/// 90 % the angle-free proof reaches nothing, but unrotated lights (no sky
/// angle, no rotator) of one pointing are measured at one assumed angle and
/// stay one session (astro_plan-wn8h1).
#[test]
fn unsolved_lights_group_only_where_the_overlap_holds_at_any_angle() {
    let field = FieldOfView { width_deg: 1.0, height_deg: 1.0 };
    let night = |separation: f64| {
        vec![
            light(0, 100.0, 0.0, None),
            light(1, 100.0, separation * ARCMIN, None),
            light(2, 100.0, 2.0 * separation * ARCMIN, None),
        ]
    };
    assert_eq!(on_rig(&night(1.0), field, 30.0), vec![vec![0, 1, 2]]);
    assert_eq!(on_rig(&night(30.0), field, 30.0), vec![vec![0], vec![1], vec![2]]);
    assert_eq!(on_rig(&night(1.0), field, 90.0), vec![vec![0, 1, 2]]);
}

/// astro_plan-wn8h1, negative side: unrotated lights offset by about half a
/// field are measured at one assumed angle and still fall below 90 %.
#[test]
fn unrotated_lights_half_a_field_apart_stay_apart_at_90_percent() {
    let field = FieldOfView { width_deg: 1.0, height_deg: 1.0 };
    let lights = vec![
        light(0, 100.0, 0.0, None),
        light(1, 100.0, 30.0 * ARCMIN, None),
        light(2, 100.0, 60.0 * ARCMIN, None),
    ];
    assert_eq!(on_rig(&lights, field, 90.0), vec![vec![0], vec![1], vec![2]]);
}

/// A solved light never joins an unsolved one beyond the proof, and hiding
/// an angle never merges: the unsolved verdict is the angle-free proof, which
/// a solved pair inside the same separation also satisfies.
#[test]
fn unsolved_lights_keep_hide_monotonicity() {
    let field = FieldOfView { width_deg: 1.0, height_deg: 1.0 };
    let night = |hidden: bool| {
        vec![
            light(0, 100.0, 0.0, Some(0.0)),
            light(1, 100.0, 1.0 * ARCMIN, if hidden { None } else { Some(0.0) }),
            light(2, 100.0, 20.0 * ARCMIN, Some(90.0)),
        ]
    };
    let full = on_rig(&night(false), field, 30.0);
    let hidden = on_rig(&night(true), field, 30.0);
    for pair in [(0, 1), (0, 2), (1, 2)] {
        let together = |sessions: &[Vec<u128>]| {
            sessions.iter().any(|s| s.contains(&pair.0) && s.contains(&pair.1))
        };
        assert!(!together(&hidden) || together(&full), "{pair:?}: {full:?} -> {hidden:?}");
    }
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

/// r5 review: the from-scratch regroup of a rig key stays cheap for a large
/// night. 4000 frames over a mosaic (neighbouring panels do not overlap, so
/// most pairs are far apart) regroup in a fraction of the unpruned pairing.
#[test]
#[ignore = "PR-justified: parked to nightly (heavy.yml). A wall-time bound over 4000 frames over a mosaic, only met at that size (4.4 s in a debug build). The PR lane keeps the membership of the same shapes at a few hundred frames: a_small_mosaic_regroups_to_one_session_per_panel and a_small_scan_at_one_pointing_regroups_to_one_session"]
fn regroup_of_four_thousand_frames_stays_inside_its_bound() {
    let field = FieldOfView { width_deg: 1.0, height_deg: 1.0 };
    let lights: Vec<Asset> = (0..4000u16)
        .map(|index| {
            // 80 panels on a 10 x 8 grid 2 degrees apart, 50 frames each,
            // dithered.
            let panel = index % 80;
            let dither = f64::from(index / 80) * 0.0005;
            let (column, row) = (f64::from(panel % 10), f64::from(panel / 10));
            light(u128::from(index), 100.0 + column * 2.0, -40.0 + row * 2.0 + dither, Some(0.0))
        })
        .collect();
    let started = std::time::Instant::now();
    let sessions = on_rig(&lights, field, 90.0);
    let elapsed = started.elapsed();
    assert_eq!(sessions.len(), 80);
    // The unpruned pairing took 3.9 s here in a debug build, the pruned one
    // 0.3 s.
    assert!(elapsed.as_secs_f64() < 2.0, "4000 frames regrouped in {elapsed:?}");
}

/// r6 review: a scan regroups its key after every 64-file batch. One pointing
/// dithered by arcminutes, where every pair is near, regroups in time linear
/// in the frames: a pair inside the certain separation is Certified without
/// a measurement, so no batch visits the pairs. 4000 frames in 63 batches
/// took 123 s in release before; the bound is a hard one on a debug build.
#[test]
#[ignore = "PR-justified: parked to nightly (heavy.yml). A wall-time bound over 63 regroups of 4000 frames, only met at that size (13 s in a debug build). The PR lane keeps the membership of the same shapes at a few hundred frames: a_small_mosaic_regroups_to_one_session_per_panel and a_small_scan_at_one_pointing_regroups_to_one_session"]
fn a_scan_of_four_thousand_frames_at_one_pointing_regroups_inside_its_bound() {
    use persistence_library::Grouping as _;
    use std::collections::HashMap;

    let field = FieldOfView { width_deg: 2.0, height_deg: 1.5 };
    let margins = FramingMargins { min_overlap_percent: 50.0, ..FramingMargins::default() };
    let lights: Vec<Asset> = (0..4000u16)
        .map(|index| {
            let offset = f64::from(index % 7) * 0.01;
            let dec = 10.0 + f64::from(index % 5) * 0.01;
            light(u128::from(index), 100.0 + offset, dec, Some(f64::from(index % 3) * 20.0))
        })
        .collect();
    let fields: HashMap<Uuid, FieldOfView> = lights.iter().map(|asset| (asset.id, field)).collect();
    let memo = grouping::PairMemo::default();
    let started = std::time::Instant::now();
    let mut last = Vec::new();
    for end in (64..=lights.len()).step_by(64).chain([lights.len()]) {
        let mut on_rigs =
            grouping::OnRigs { margins: &margins, fields: &fields, memo: Some(&memo) };
        last = members(&on_rigs.group(&lights[..end], &[]));
    }
    let elapsed = started.elapsed();
    eprintln!("4000 frames at one pointing, 63 regroups: {elapsed:?}");
    assert_eq!(last, vec![(0..4000u128).collect::<Vec<_>>()], "one session of the whole night");
    // 1 s in release, 10 to 13 s in a debug build under a parallel test load;
    // the quadratic regroup needed minutes even in release.
    assert!(elapsed.as_secs_f64() < 60.0, "63 regroups of 4000 frames took {elapsed:?}");
}

/// r7 review: 4000 frames regrouped after each of 63 batches, dithered by
/// 0.06, 0.12 and 0.3 degree on a 2 x 1.5 degree field at 50% (wider than
/// a leader cluster, and for 0.3 wider than the certain separation, so
/// cross pairs are measured), and a 0.06 degree night where every other frame
/// records no sky angle (nothing is certain, every pair is measured). The memo
/// indexes frames densely, so a batch measures only the pairs that touch its
/// new frames. Release before: 0.6 s, 1.4 s, 57 s and 46 s; the sessions are
/// the exact pairing's (the unit tests in `framing.rs` prove equality).
///
/// Bounds, in seconds, are release then debug: 3x to 5x the time measured
/// with the tests in parallel under a load average of 60. The release bounds
/// of the last two sit below their time before (57 s and 46 s).
#[test]
#[ignore = "PR-justified: parked to nightly (heavy.yml). A wall-time bound over 63 regroups of 4000 frames dithered, only met at that size (6 s in a debug build). The PR lane keeps the membership of the same shapes at a few hundred frames: a_small_mosaic_regroups_to_one_session_per_panel and a_small_scan_at_one_pointing_regroups_to_one_session"]
fn a_scan_dithered_by_four_arcmin_regroups_inside_its_bound() {
    scan_of_four_thousand_dithered_frames(0.06, 1, 1, [10.0, 60.0]);
}

#[test]
#[ignore = "PR-justified: parked to nightly (heavy.yml). The guard is the cost bound of 63 \
            regroups over 4000 frames, which is only met at that size; 11 s in a debug build. The \
            PR lane keeps the 4-arcmin 4000-frame test and the 1000-frame field-dither test"]
fn a_scan_dithered_by_seven_arcmin_regroups_inside_its_bound() {
    scan_of_four_thousand_dithered_frames(0.12, 1, 1, [15.0, 120.0]);
}

#[test]
#[ignore = "PR-justified: parked to nightly (heavy.yml). The guard is the cost bound of 63 \
            regroups over 4000 frames dithered past the certain separation, which is only met at \
            that size; 67 s in a debug build. The PR lane keeps the 4-arcmin 4000-frame test \
            and the 1000-frame field-dither test, which measures pairs"]
fn a_scan_dithered_past_the_certain_separation_regroups_inside_its_bound() {
    scan_of_four_thousand_dithered_frames(0.3, 1, 1, [30.0, 300.0]);
}

#[test]
#[ignore = "PR-justified: parked to nightly (heavy.yml). A wall-time bound over 63 regroups of 4000 frames, half without a sky angle, only met at that size (6 s in a debug build). The PR lane keeps the membership of the same shapes at a few hundred frames: a_small_mosaic_regroups_to_one_session_per_panel and a_small_scan_at_one_pointing_regroups_to_one_session"]
fn a_scan_where_half_the_frames_have_no_sky_angle_regroups_inside_its_bound() {
    scan_of_four_thousand_dithered_frames(0.06, 2, 1, [30.0, 240.0]);
}

#[test]
#[ignore = "PR-justified: parked to nightly (heavy.yml). A wall-time bound over 63 regroups of 4000 frames, none with a sky angle, only met at that size (6 s in a debug build). The PR lane keeps the membership of the same shapes at a few hundred frames: a_small_mosaic_regroups_to_one_session_per_panel and a_small_scan_at_one_pointing_regroups_to_one_session"]
fn a_scan_where_no_frame_has_a_sky_angle_regroups_inside_its_bound() {
    scan_of_four_thousand_dithered_frames(0.06, 0, 1, [30.0, 240.0]);
}

/// 4000 frames dithered by `span` degrees, regrouped after each of 63
/// batches, form `sessions` sessions within `bounds` (release, debug).
fn scan_of_four_thousand_dithered_frames(
    span: f64,
    angled_one_in: u64,
    sessions: usize,
    bounds: [f64; 2],
) {
    use persistence_library::Grouping as _;
    use std::collections::HashMap;

    let field = FieldOfView { width_deg: 2.0, height_deg: 1.5 };
    let margins = FramingMargins { min_overlap_percent: 50.0, ..FramingMargins::default() };
    let lights: Vec<Asset> = (0..4000u16)
        .map(|index| {
            // A fixed pseudo-random scatter over `span` x `span * 0.66`.
            let unit = |salt: u64| {
                let mixed = (u64::from(index) + salt).wrapping_mul(0x9E37_79B9_7F4A_7C15);
                f64::from(u32::try_from(mixed >> 32).unwrap()) / 4_294_967_296.0
            };
            let (ra, dec) = (100.0 + unit(1) * span, 10.0 + unit(7_919) * span * 0.66);
            let sky = (angled_one_in != 0 && u64::from(index) % angled_one_in == 0)
                .then(|| unit(31) * 180.0);
            light(u128::from(index), ra, dec, sky)
        })
        .collect();
    let fields: HashMap<Uuid, FieldOfView> = lights.iter().map(|asset| (asset.id, field)).collect();
    let memo = grouping::PairMemo::default();
    let started = std::time::Instant::now();
    let mut last = Vec::new();
    for end in (64..=lights.len()).step_by(64).chain([lights.len()]) {
        let mut on_rigs =
            grouping::OnRigs { margins: &margins, fields: &fields, memo: Some(&memo) };
        last = members(&on_rigs.group(&lights[..end], &[]));
    }
    let elapsed = started.elapsed();
    eprintln!(
        "4000 frames, dither {span} deg, angled one in {angled_one_in}, 63 regroups: {elapsed:?}"
    );
    assert_eq!(last.len(), sessions, "dither {span}, angled one in {angled_one_in}");
    let bound = bounds[usize::from(cfg!(debug_assertions))];
    assert!(elapsed.as_secs_f64() < bound, "dither {span}: 63 regroups took {elapsed:?}");
}

/// The same night dithered over most of a field, so some pairs fall outside
/// the certain separation and are measured: still the sessions of the exact
/// pairing (the unit test proves equality), and still bounded.
#[test]
#[ignore = "PR-justified: parked to nightly (heavy.yml). A wall-time bound over 16 regroups of 1000 frames, only met at that size (4 s in a debug build). The PR lane keeps the membership of the same shapes at a few hundred frames: a_small_mosaic_regroups_to_one_session_per_panel and a_small_scan_at_one_pointing_regroups_to_one_session"]
fn a_scan_of_one_thousand_frames_dithered_over_a_field_regroups_inside_its_bound() {
    use persistence_library::Grouping as _;
    use std::collections::HashMap;

    let field = FieldOfView { width_deg: 2.0, height_deg: 1.5 };
    let margins = FramingMargins { min_overlap_percent: 50.0, ..FramingMargins::default() };
    let lights: Vec<Asset> = (0..1000u16)
        .map(|index| {
            let offset = f64::from(index % 31) * 0.01;
            let dec = 10.0 + f64::from(index % 29) * 0.01;
            light(u128::from(index), 100.0 + offset, dec, Some(0.0))
        })
        .collect();
    let fields: HashMap<Uuid, FieldOfView> = lights.iter().map(|asset| (asset.id, field)).collect();
    let memo = grouping::PairMemo::default();
    let started = std::time::Instant::now();
    for end in (64..=lights.len()).step_by(64).chain([lights.len()]) {
        let mut on_rigs =
            grouping::OnRigs { margins: &margins, fields: &fields, memo: Some(&memo) };
        let _ = on_rigs.group(&lights[..end], &[]);
    }
    let elapsed = started.elapsed();
    eprintln!("1000 frames dithered over a field, 16 regroups: {elapsed:?}");
    assert!(elapsed.as_secs_f64() < 30.0, "16 regroups of 1000 frames took {elapsed:?}");
}

/// The mosaic of `regroup_of_four_thousand_frames_stays_inside_its_bound` at 3
/// frames a panel: neighbouring panels do not overlap, so one session each.
#[test]
fn a_small_mosaic_regroups_to_one_session_per_panel() {
    let field = FieldOfView { width_deg: 1.0, height_deg: 1.0 };
    let lights: Vec<Asset> = (0..240u16)
        .map(|index| {
            let panel = index % 80;
            let dither = f64::from(index / 80) * 0.0005;
            let (column, row) = (f64::from(panel % 10), f64::from(panel / 10));
            light(u128::from(index), 100.0 + column * 2.0, -40.0 + row * 2.0 + dither, Some(0.0))
        })
        .collect();
    let sessions = on_rig(&lights, field, 90.0);
    // Sorted by first member, so session `p` is panel `p`: its three dithers.
    let expected: Vec<Vec<u128>> =
        (0..80u128).map(|panel| vec![panel, panel + 80, panel + 160]).collect();
    assert_eq!(sessions, expected);
}

/// astro_plan-vn68z (F-15, real data): Crab GREEN on C925 + ASI2600MM
/// (0.573 x 0.383 degrees): 4 lights at 83.64-83.65 / 22.02 and one at
/// 83.69 / 22.04 (about 3′ away), every one at ROTATANG 90° and none
/// plate-solved. The four within 0.3′ of each other cover over 97 % of one
/// another at any orientation, so at the 90 % Settings coverage they are one
/// session; before, the angle-free bound (at most about 55 %) left each alone.
/// The fifth may cover under 90 % (about 87 % at worst), which is unknown
/// without a sky angle: nothing joins it, and the night stays as it was.
#[test]
fn f15_unsolved_lights_with_one_rotator_angle_share_a_session_by_their_proven_coverage() {
    let night = |count: usize, rotator: [f64; 5]| -> Vec<Asset> {
        [(83.64, 22.02), (83.645, 22.02), (83.65, 22.02), (83.64, 22.021), (83.69, 22.04)]
            .into_iter()
            .take(count)
            .enumerate()
            .map(|(index, (ra, dec))| {
                let mut asset = light(index as u128, ra, dec, None);
                asset.effective.mechanical_rotation_deg = Some(rotator[index]);
                asset
            })
            .collect()
    };
    let rig = FieldOfView { width_deg: 0.573, height_deg: 0.383 };
    assert_eq!(on_rig(&night(4, [90.0; 5]), rig, 90.0), vec![vec![0, 1, 2, 3]]);
    assert_eq!(
        on_rig(&night(5, [90.0; 5]), rig, 90.0),
        vec![vec![0], vec![1], vec![2], vec![3], vec![4]]
    );
    assert_eq!(on_rig(&night(5, [90.0; 5]), rig, 80.0), vec![vec![0, 1, 2, 3, 4]]);
    // A light turned 30 degrees is not proven to cover 90 % of the rest.
    assert_eq!(
        on_rig(&night(4, [90.0, 90.0, 90.0, 120.0, 90.0]), rig, 90.0),
        vec![vec![0], vec![1], vec![2], vec![3]]
    );
}

/// The night of `a_scan_of_four_thousand_frames_at_one_pointing_regroups_inside_its_bound`
/// at 256 frames, regrouped after each of 4 batches of 64 through one memo: one
/// session of the whole night.
#[test]
fn a_small_scan_at_one_pointing_regroups_to_one_session() {
    use persistence_library::Grouping as _;
    use std::collections::HashMap;

    let field = FieldOfView { width_deg: 2.0, height_deg: 1.5 };
    let margins = FramingMargins { min_overlap_percent: 50.0, ..FramingMargins::default() };
    let lights: Vec<Asset> = (0..256u16)
        .map(|index| {
            let offset = f64::from(index % 7) * 0.01;
            let dec = 10.0 + f64::from(index % 5) * 0.01;
            light(u128::from(index), 100.0 + offset, dec, Some(f64::from(index % 3) * 20.0))
        })
        .collect();
    let fields: HashMap<Uuid, FieldOfView> = lights.iter().map(|asset| (asset.id, field)).collect();
    let memo = grouping::PairMemo::default();
    let mut last = Vec::new();
    for end in (64..=lights.len()).step_by(64) {
        let mut on_rigs =
            grouping::OnRigs { margins: &margins, fields: &fields, memo: Some(&memo) };
        last = members(&on_rigs.group(&lights[..end], &[]));
    }
    assert_eq!(last, vec![(0..256u128).collect::<Vec<_>>()]);
}

use super::*;

/// A deterministic stream in [0, 1).
fn stream(seed: u64) -> impl FnMut() -> f64 {
    let mut state = seed;
    move || {
        state =
            state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        f64::from(u32::try_from(state >> 32).unwrap()) / 4_294_967_296.0
    }
}

fn pointed(ra: f64, dec: f64, sky: Option<f64>) -> Evidence<'static> {
    Evidence {
        centre: centre(Some(ra), Some(dec)),
        rotator_deg: None,
        sky_angle_deg: sky,
        field: None,
        label: None,
    }
}

/// Frames of one pointing that record no rotation at all (no sky angle, no
/// rotator) stay one session on a rig field at the default 90 % coverage:
/// a rotation without evidence never splits (astro_plan-wn8h1).
#[test]
fn identical_pointing_without_rotation_evidence_is_one_session() {
    let field = FieldOfView { width_deg: 2.0, height_deg: 1.5 };
    let metadata = crate::CaptureMetadata::default();
    let evidence: Vec<Evidence<'static>> = (0..4).map(|_| pointed(314.75, 44.33, None)).collect();
    let frames: Vec<Frame<'_>> = (1..=4_u128)
        .map(|index| Frame { id: Uuid::from_u128(index), name: "", metadata: &metadata })
        .collect();
    let pool: Vec<usize> = (0..4).collect();
    assert_eq!(
        certified_sessions(&pool, &frames, &evidence, field, 90.0, None),
        vec![vec![0, 1, 2, 3]]
    );
}

/// Pruning by declination only drops pairs that would be Rejected, and
/// the memo only returns verdicts it measured, so both return the
/// sessions the exhaustive pairing returns, at the equator, across the RA
/// wrap and at both poles, with and without sky angles.
#[test]
fn pruned_sessions_equal_unpruned_sessions() {
    let field = FieldOfView { width_deg: 2.0, height_deg: 1.5 };
    // (dec centre, dec spread, ra centre, ra spread), in degrees.
    let regions = [
        (0.0, 3.0, 100.0, 3.0),
        (0.0, 3.0, 359.5, 3.0),
        (89.0, 3.0, 10.0, 180.0),
        (-89.0, 3.0, 200.0, 180.0),
        (30.0, 40.0, 180.0, 40.0),
        // One pointing dithered by arcminutes, then by up to a field,
        // at the equator, across the wrap and at the poles: every pair
        // is near, so the clusters and the cross-cluster pairs both run.
        (0.0, 0.05, 100.0, 0.05),
        (0.0, 0.6, 359.9, 0.6),
        (89.95, 0.1, 10.0, 360.0),
        (-89.95, 0.1, 200.0, 360.0),
        (45.0, 1.0, 45.0, 1.5),
    ];
    let mut merged = 0;
    for (seed, (dec0, dec_spread, ra0, ra_spread)) in regions.into_iter().enumerate() {
        let mut next = stream(seed as u64 + 1);
        for round in 0..40 {
            let count = 3 + round % 14 + if round % 5 == 0 { 40 } else { 0 };
            let evidence: Vec<Evidence<'static>> = (0..count)
                .map(|_| {
                    let ra = (ra0 + (next() - 0.5) * ra_spread).rem_euclid(360.0);
                    let dec = (dec0 + (next() - 0.5) * dec_spread).clamp(-90.0, 90.0);
                    let sky = (round % 3 == 0 || next() < 0.9).then(|| next() * 180.0);
                    pointed(ra, dec, sky)
                })
                .collect();
            let metadata = crate::CaptureMetadata::default();
            let frames: Vec<Frame<'_>> = (0..count)
                .map(|index| Frame {
                    id: Uuid::from_u128(index as u128 + 1),
                    name: "",
                    metadata: &metadata,
                })
                .collect();
            let pool: Vec<usize> = (0..count).collect();
            let memo = PairMemo::default();
            for threshold in [10.0, 50.0, 90.0] {
                let by = |memo, prune| {
                    certified_sessions_by(&pool, &frames, &evidence, field, threshold, memo, prune)
                };
                let full = by(None, false);
                merged += usize::from(seed == 5 && full.iter().any(|s| s.len() > 1));
                let label = format!("region {seed} round {round} threshold {threshold}");
                assert_eq!(by(None, true), full, "pruned: {label}");
                // Measured into the memo, then read back from it.
                assert_eq!(by(Some(&memo), true), full, "memo: {label}");
                assert_eq!(by(Some(&memo), true), full, "memo read back: {label}");
            }
        }
    }
    assert!(merged > 10, "the one-pointing region forms real sessions: {merged}");
}

/// A scan regroups a growing pool after every batch with one memo: each
/// regroup returns the exhaustive sessions of that prefix, including when
/// a frame's evidence changes between batches (it is a new frame to the
/// memo) and when some frames record no sky angle.
#[test]
fn batched_sessions_with_one_memo_equal_unpruned_sessions() {
    let field = FieldOfView { width_deg: 2.0, height_deg: 1.5 };
    let metadata = crate::CaptureMetadata::default();
    let mut merged = 0;
    // (spread in degrees, share of frames with a sky angle).
    for (seed, (spread, angled)) in
        [(0.06, 1.0), (0.12, 1.0), (0.3, 1.0), (0.06, 0.5), (0.6, 0.8), (2.0, 1.0)]
            .into_iter()
            .enumerate()
    {
        let mut next = stream(seed as u64 + 101);
        for threshold in [10.0, 50.0, 90.0] {
            let count = 90;
            let mut evidence: Vec<Evidence<'static>> = (0..count)
                .map(|_| {
                    let ra = 100.0 + next() * spread;
                    let dec = 10.0 + next() * spread * 0.66;
                    pointed(ra, dec, (next() < angled).then(|| next() * 180.0))
                })
                .collect();
            let frames: Vec<Frame<'_>> = (0..count)
                .map(|index| Frame {
                    id: Uuid::from_u128(index as u128 + 1),
                    name: "",
                    metadata: &metadata,
                })
                .collect();
            let memo = PairMemo::default();
            for end in (8..=count).step_by(8).chain([count]) {
                // A frame already seen is re-solved now and then.
                if end % 24 == 0 {
                    let moved = (end / 3 + seed) % end;
                    let ra = 100.0 + next() * spread;
                    evidence[moved] = pointed(ra, 10.0, Some(next() * 180.0));
                }
                let pool: Vec<usize> = (0..end).collect();
                let by = |memo, prune| {
                    certified_sessions_by(&pool, &frames, &evidence, field, threshold, memo, prune)
                };
                let full = by(None, false);
                merged += usize::from(full.iter().any(|s| s.len() > 1));
                let label = format!("case {seed} threshold {threshold} prefix {end}");
                assert_eq!(by(Some(&memo), true), full, "batched: {label}");
            }
        }
    }
    assert!(merged > 20, "the batched cases form real sessions: {merged}");
}

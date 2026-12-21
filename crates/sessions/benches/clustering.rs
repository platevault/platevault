// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! `CodSpeed` benchmarks for session framing clustering (grouping and matching).
//!
//! The session sets are built from a fixed arithmetic pattern outside the
//! measured closure. No benchmark asserts a time.

use divan::black_box;
use domain_core::project::framing::{Clustering, Pointing};
use domain_core::EntityId;
use sessions::clustering::{
    derive_clustering, Assignment, ExistingFraming, SessionGeometry, ToleranceParams,
};
use uuid::Uuid;

fn main() {
    divan::main();
}

fn id(n: u128) -> EntityId {
    EntityId::from_uuid(Uuid::from_u128(n))
}

const TARGETS: u128 = 4;
const TRAINS: [&str; 2] = ["esprit-100/asi2600", "c8/asi533"];
const FOV_DEG: f64 = 2.4;
const SESSION_COUNT: usize = 400;

/// `count` sessions over four targets and two optic trains. Each target has a
/// few framings (pointing offsets of a fraction of the field of view), and the
/// rotation alternates between two angles 180 degrees apart.
fn sessions(count: usize) -> Vec<SessionGeometry> {
    (0..count)
        .map(|i| {
            let n = u128::try_from(i).expect("small index");
            let target = n % TARGETS;
            let framing = f64::from(u32::try_from(i / 8 % 3).expect("small index"));
            let step = u8::try_from(i % 5).expect("below five");
            let jitter = f64::from(step) * 0.004;
            SessionGeometry {
                session_id: id(1_000 + n),
                target_id: Some(id(10 + target)),
                optic_train_key: Some(TRAINS[i % 2].to_owned()),
                pointing: Some(Pointing {
                    ra_deg: 120.0
                        + 30.0 * f64::from(u32::try_from(target).expect("small"))
                        + framing * FOV_DEG * 0.8
                        + jitter,
                    dec_deg: 20.0 + framing * 0.5 + jitter,
                }),
                rotation_deg: Some(if i % 2 == 0 { 12.0 } else { 192.0 } + f32::from(step) * 0.2),
                fov_diagonal_deg: Some(FOV_DEG),
            }
        })
        .collect()
}

#[divan::bench]
fn cluster_unframed_sessions(bencher: divan::Bencher) {
    let params = ToleranceParams::defaults();
    bencher
        .with_inputs(|| sessions(SESSION_COUNT))
        .bench_refs(|sessions| derive_clustering(black_box(sessions), &[], black_box(&params)));
}

/// The same sessions with half of the framings already existing, each seeded
/// with only the first half of its members. The other members are sessions no
/// framing lists yet, so they go through the tolerance match against the
/// framing's representative instead of the direct membership lookup.
#[divan::bench]
fn cluster_against_existing_framings(bencher: divan::Bencher) {
    let params = ToleranceParams::defaults();
    bencher
        .with_inputs(|| {
            let all = sessions(SESSION_COUNT);
            let first = derive_clustering(&all, &[], &params);
            assert!(first.new_framings.len() > 1, "the sessions must form several framings");
            let kept = first.new_framings.len() / 2;
            let mut existing = Vec::new();
            let mut absent: Vec<(EntityId, EntityId)> = Vec::new();
            for (n, group) in first.new_framings.iter().take(kept).enumerate() {
                let framing_id = id(50_000 + u128::try_from(n).expect("small index"));
                let seeded = group.session_ids.len().div_ceil(2);
                absent.extend(group.session_ids[seeded..].iter().map(|s| (*s, framing_id)));
                existing.push(ExistingFraming {
                    id: framing_id,
                    target_id: Some(group.target_id),
                    optic_train_key: group.optic_train_key.clone(),
                    clustering: Clustering::Suggested,
                    member_session_ids: group.session_ids[..seeded].to_vec(),
                });
            }
            assert!(!absent.is_empty(), "some sessions must be absent from the member lists");
            let result = derive_clustering(&all, &existing, &params);
            for (session_id, framing_id) in absent {
                let assignment = result
                    .assignments
                    .iter()
                    .find(|(id, _)| *id == session_id)
                    .map(|(_, assignment)| assignment);
                assert_eq!(
                    assignment,
                    Some(&Assignment::JoinExisting(framing_id)),
                    "a session absent from the member lists must join the existing framing by matching"
                );
            }
            (all, existing)
        })
        .bench_refs(|(all, existing)| {
            derive_clustering(black_box(all), black_box(existing), &params)
        });
}

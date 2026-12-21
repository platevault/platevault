// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! `list_sessions` cost against library size (astro-plan-ocyuc.10).
//!
//! `PV_LIST_FRAMES` light frames (default 20,000) in `NIGHTS` sessions of one
//! Captures location. One scanned frame per night is multiplied by SQL, so
//! seeding takes seconds at any size. The idle default-page read is timed;
//! a release build asserts the budget, a debug build only reports. Ignored
//! because the timing depends on the host:
//!
//! ```sh
//! cargo test --release -p persistence_library --test it -- --ignored --nocapture session_list_scale::
//! PV_LIST_FRAMES=100000 cargo test --release ... (the 100k measurement)
//! ```
#![cfg(unix)]

#[path = "support/calibration.rs"]
mod calibration_support;
mod support;

use std::time::{Duration, Instant};

use calibration_support::{calibration_frame, frame, raw, scan_frames};
use persistence_library::{Catalog, SessionQuery};
use support::*;

const NIGHTS: usize = 40;
const SAMPLES: usize = 15;
/// Idle default-page read at 20,000 frames. Before the fix the median was
/// 1.3-1.5 s and after it 0.6-0.7 s, both on a busy host (load average 50);
/// the budget sits between them.
const BUDGET_20K: Duration = Duration::from_millis(1000);

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "release-build timing over a large synthetic library; run with --release --ignored"]
async fn listing_sessions_stays_fast_as_the_library_grows() {
    let frames: usize =
        std::env::var("PV_LIST_FRAMES").ok().and_then(|v| v.parse().ok()).unwrap_or(20_000);
    let fx = Fixture::new();
    let catalog = Catalog::open(&fx.db).await.unwrap();
    let location = catalog.register_location(&fx.registration()).await.unwrap();
    let files = (0..NIGHTS)
        .map(|i| {
            let night = format!("2026-09-{:02}", i % 28 + 1);
            let night = if i < 28 { night } else { format!("2026-10-{:02}", i - 27) };
            frame(
                &fx.root,
                &format!("n{i:02}/L_0000.fits"),
                calibration_frame("LIGHT", Some("L"), 300.0, &night),
            )
        })
        .collect();
    scan_frames(&catalog, &location, files).await;
    assert_eq!(catalog.list_session_ids(&SessionQuery::default()).await.unwrap().len(), NIGHTS);

    // Copies of each night's frame: new ids, paths and digests, same session.
    let per_night = frames / NIGHTS;
    let mut conn = raw(&fx.db).await;
    sqlx::query(
        "CREATE TEMP TABLE fresh AS WITH RECURSIVE n(i) AS \
         (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?1) \
         SELECT a.id AS src, n.i AS i, lower(hex(randomblob(16))) AS h FROM assets a, n",
    )
    .bind(i64::try_from(per_night - 1).unwrap())
    .execute(&mut conn)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO assets (id, location_id, path_key, fingerprint, size_bytes, modified_ns, \
         format, availability, observed, effective, observation_revision, decision_revision, \
         quality, quality_basis, verification_pending, last_observed_at, last_verified_at, \
         last_operation_id, session_id) \
         SELECT substr(f.h,1,8)||'-'||substr(f.h,9,4)||'-4'||substr(f.h,14,3)||'-a'||\
         substr(f.h,18,3)||'-'||substr(f.h,21,12), a.location_id, \
         CAST(x'00' || a.id || f.i AS BLOB), json_set(a.fingerprint, '$.contentSha256', f.h), \
         a.size_bytes, a.modified_ns, a.format, a.availability, a.observed, a.effective, \
         a.observation_revision, a.decision_revision, a.quality, a.quality_basis, \
         a.verification_pending, a.last_observed_at, a.last_verified_at, a.last_operation_id, \
         a.session_id FROM fresh f JOIN assets a ON a.id = f.src",
    )
    .execute(&mut conn)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO session_members (session_id, asset_id) \
         SELECT session_id, id FROM assets WHERE session_id IS NOT NULL \
         AND id NOT IN (SELECT asset_id FROM session_members)",
    )
    .execute(&mut conn)
    .await
    .unwrap();
    let total: i64 = sqlx::query_scalar("SELECT count(*) FROM session_members")
        .fetch_one(&mut conn)
        .await
        .unwrap();
    println!("seeded {total} frames in {NIGHTS} sessions");

    let mut times = Vec::new();
    for _ in 0..SAMPLES {
        let started = Instant::now();
        let page = catalog.list_sessions(&SessionQuery::default()).await.unwrap();
        times.push(started.elapsed());
        assert_eq!(page.len(), NIGHTS);
    }
    times.sort_unstable();
    let median = times[SAMPLES / 2];
    println!(
        "list_sessions at {total} frames: median {median:.1?} min {:.1?} max {:.1?}",
        times[0],
        times[SAMPLES - 1]
    );
    if cfg!(debug_assertions) || frames != 20_000 {
        println!("budget asserted only for the default 20,000 frames in a release build");
        return;
    }
    assert!(median <= BUDGET_20K, "median {median:?} exceeds {BUDGET_20K:?}");
}

// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! F-17 (astro_plan-a6mdf): a cheap interactive read must not queue behind a
//! page's worth of slow reads. On a loaded host the slow reads each hold a
//! reader connection for seconds; with four connections the next read waited
//! for one of them to finish.

use std::time::Duration;

use persistence_library::Catalog;

/// Slow reads a page can have in flight at once (Home, Sessions and Calibration
/// together fire about this many).
const SLOW_READS_IN_FLIGHT: usize = 12;

#[tokio::test]
async fn a_cheap_read_does_not_wait_for_a_busy_reader_pool() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = Catalog::open(&dir.path().join("catalog.sqlite")).await.unwrap();

    // A read snapshot holds its reader connection until released, like a slow read.
    let mut held = Vec::new();
    for _ in 0..SLOW_READS_IN_FLIGHT {
        let snapshot = tokio::time::timeout(Duration::from_secs(2), catalog.read_snapshot())
            .await
            .unwrap_or_else(|_| {
                panic!("a reader waited over 2 s with {} slow reads in flight", held.len())
            });
        held.push(snapshot.unwrap());
    }

    let read = tokio::time::timeout(Duration::from_secs(2), catalog.list_locations()).await;
    assert!(
        read.is_ok(),
        "list_locations waited over 2 s with {SLOW_READS_IN_FLIGHT} slow reads in flight"
    );
    read.unwrap().unwrap();

    for snapshot in held {
        snapshot.release().await.unwrap();
    }
}

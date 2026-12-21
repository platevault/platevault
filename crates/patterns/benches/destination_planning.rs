// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

//! `CodSpeed` benchmarks for import destination planning: resolving the folder
//! template of each frame in an import batch against its header metadata.
//!
//! Nothing here touches the filesystem. The metadata bundles are built outside
//! the measured closure. No benchmark asserts a time.

use divan::black_box;
use patterns::{resolve_pattern_str, MetadataBundle};

fn main() {
    divan::main();
}

const TARGETS: [&str; 5] = ["NGC 7000", "M 31", "IC 1396", "Sh2-101", "Barnard 33"];
const LIGHT_PATTERN: &str = "{target}/{filter}/{date}/light/";
const BATCH_SIZE: usize = 1000;
const FILTERS: [&str; 4] = ["Ha", "OIII", "SII", "L"];

fn bundle(pairs: &[(&str, String)]) -> MetadataBundle {
    pairs.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect()
}

/// `count` light frames over five targets, four filters and a run of nights.
/// Every seventh frame has no filter, so the fallback path runs.
fn light_batch(count: usize) -> Vec<MetadataBundle> {
    (0..count)
        .map(|i| {
            let mut pairs = vec![
                ("target", TARGETS[i % TARGETS.len()].to_owned()),
                ("date", format!("2026-09-{:02}", i % 28 + 1)),
                ("exposure", format!("{}", 60 * (1 + i % 5))),
            ];
            if i % 7 != 0 {
                pairs.push(("filter", FILTERS[i % FILTERS.len()].to_owned()));
            }
            bundle(&pairs)
        })
        .collect()
}

/// Resolve the whole batch once during setup so a bad template fails loudly
/// instead of benchmarking the error path.
fn checked(batch: Vec<MetadataBundle>, pattern: &str) -> Vec<MetadataBundle> {
    for metadata in &batch {
        resolve_pattern_str(pattern, metadata).expect("the batch must resolve");
    }
    batch
}

#[divan::bench]
fn plan_light_batch(bencher: divan::Bencher) {
    bencher.with_inputs(|| checked(light_batch(BATCH_SIZE), LIGHT_PATTERN)).bench_refs(|batch| {
        batch
            .iter()
            .flat_map(|metadata| resolve_pattern_str(black_box(LIGHT_PATTERN), metadata))
            .count()
    });
}

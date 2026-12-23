---
title: Frame measurement moves to a standalone MPL-2.0 crate behind a Samples trait
status: proposed
date: 2026-12-23
---

# Frame measurement moves to a standalone MPL-2.0 crate behind a Samples trait

## Status

Proposed. The owner decides the crate name and the licence. Spec: [067-frame-review](../../specs/067-frame-review/spec.md), PIX-FR-19 to PIX-FR-22.

## Context

`crates/platevault-pixels` holds frame measurement (`stats.rs`, `hfr.rs`, `psf.rs`, `stars.rs`, `measure.rs`, about 1,700 lines with tests and fixtures) next to FITS and XISF decoding, display and level sampling. The measurement code needs only a grid of samples with a validity category. It has no use for Tauri, SQLite, the catalog or PlateVault model types.

Reasons to split it:

- Measurement is a niche scientific library, to be published on crates.io. The owner's licence policy puts niche Rust libraries under MPL-2.0 and applications under AGPL-3.0-only.
- The noise fixes (spec 067, PIX-FR-19 to PIX-FR-22) change numeric output. A crate with its own tests and fixtures versions that behaviour in one place.
- Another tool can reuse it without the app.

`crates/platevault-pixels` has 6 commits, all by the owner, so the owner can relicense the moved files alone.

## Decision

Create the crate `<crate>` at `crates/<crate>`, MPL-2.0. `<crate>` is a placeholder: the name is open and a separate name study proposes and checks candidates. The name has no `platevault` prefix, like `fits-header` and `xisf-header`.

The owner wants it published on crates.io as its own library. It is treated as a published library from PR 1:

- It is a workspace member with no path dependency on any PlateVault crate, so it extracts to its own repository unchanged.
- MPL-2.0, with an SPDX header on every file.
- Semver: the public API is the items listed below. A breaking change needs a major version.
- A README, rustdoc on every public item, and a declared `rust-version` (MSRV).
- No `unwrap`, `expect`, indexing panic or unbounded allocation on hostile input. A malformed or oversized plane returns an error or `None`. A test feeds degenerate planes (empty, 1x1, all NaN, all masked, zero width).

### Public API

```rust
pub trait Samples {
    fn width(&self) -> u32;
    fn height(&self) -> u32;
    fn kind(&self) -> PlaneKind;                 // mono or CFA mosaic
    fn value_at(&self, i: usize) -> (f64, Category);
}

pub fn measure<S: Samples>(s: &S, p: &Params, cancel: &AtomicBool)
    -> Result<FrameMeasurement, Canceled>;
pub fn background<S: Samples>(s: &S) -> Option<Background>;
```

- `Category`, `MaskCounts`, `Params` (defaults equal the constants at `d7163ea18`), `METHOD`, `PARAMETERS`.
- Result types: `FrameMeasurement`, `Star`, `StarShape`, `StarMetrics`.
- Later additions, each in its own PR: `noise_diff`, `tile_summary(&FrameMeasurement, grid)`, and a whole-image SNR once its definition is settled (spec 067 PIX-FR-20).

### Allowed dependencies

- `std` only for the core.
- Optional `serde` feature for the result types.
- Not allowed: `tauri`, `sqlx`, SQLite, `platevault-model`, `platevault-core`, `platevault-pixels`, `fits-header`, `xisf-header`. The caller supplies the samples.

### Stays in PlateVault

| Where | What |
| --- | --- |
| `platevault-pixels` | Decoders, display, level sampling, `impl Samples for Plane`, a thin `measure(&DecodedImage, &AtomicBool)` that calls the crate so core's call sites stay unchanged, FITS and XISF fixture writers |
| `platevault-model` | `MetricId`, `Units`, `StarRecord`, `MeasurementMethod`, `InputBasis` |
| `platevault-core` | Runs, cache by SHA-256, conversion of `FrameMeasurement` to records, progress, `subframe_csv.rs` |
| `persistence/library` | SQLite persistence |
| Spec 067 policy | PIX-FR-01 cache and cancel, PIX-FR-06 method and version, PIX-FR-07 imports never relabelled |

`platevault.stars` stays the method identity. Core imports `METHOD` from the crate.

### Method version rule

The move keeps the algorithm bit-identical, so stored records of `platevault.stars` v1 stay valid. Any numeric change (noise, background, SNR) raises the method version in the PR that makes it. The version rises once per release that changes numeric output. A golden record of the synthetic fixture frames, taken before PR 1, guards the move.

### Move plan

Each PR is green alone. At most 3 unmerged PRs stack at a time (fleet-practices, stacked PRs), so PR 4 waits for PR 1 to merge.

| # | PR | Size |
| --- | --- | --- |
| 0 | This ADR and the spec 067 amendment | S, about 150 lines |
| 1 | In `platevault-pixels`: introduce `Samples`; make `stats`, `stars`, `psf`, `measure` generic over it; `impl Samples for Plane`. No file moves. `tests/measure.rs` unchanged and green | M, about 300 lines changed |
| 2 | Create `crates/<crate>` (MPL-2.0 manifest, SPDX headers, README, `rust-version`, `#![deny(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]` outside tests, hostile-plane tests); move `stats.rs`, `hfr.rs`, `psf.rs`; `platevault-pixels` depends on it | S, about 390 lines moved |
| 3 | Move `stars.rs` and the algorithm and types of `measure.rs`, plus `Category` and `MaskCounts`; keep the `measure(&DecodedImage)` wrapper and `PlaneUnits` in pixels; core imports from `<crate>` | M, about 800 lines moved |
| 4 | Move `tests/measure.rs` and the generator half of `fixtures.rs` (`SyntheticFrame`, `SyntheticStar`, `SeededRng`); pixels re-exports them under its `fixtures` feature | M, about 900 lines |
| 5 | Per-tile summary in the crate (count, median FWHM, eccentricity, HFR, background, noise, angle); replaces the TypeScript `zoneStats` | M |
| 6 | Publish: docs.rs metadata, `cargo deny`, `cargo semver-checks`, CLA workflow, name registered on crates.io, first release, decide whether the crate moves to its own repository | S |

Noise, whole-image SNR and graph work (spec 067) follow PR 4 and are not part of the move. Overlap with open PRs at `d7163ea18`: none touches `crates/platevault-pixels` or `specs/067-frame-review`. PR 2 and #2733 both touch `Cargo.toml` and `Cargo.lock`; whichever lands second merges main.

### Licence fit

| Part | Licence | Basis |
| --- | --- | --- |
| `<crate>` | MPL-2.0 | Niche Rust library row of the owner's licence policy |
| PlateVault app and `platevault-pixels` | AGPL-3.0-only | Application row |

- The AGPL app links the MPL crate. MPL-2.0 is file-level copyleft and is compatible with that use.
- The owner is the sole copyright holder of the moved files, so relicensing them needs no third-party consent.
- The CLA Assistant workflow (v2.6.1) goes into the new crate's repository setting before any outside contribution, as the policy requires for copyleft libraries.
- Each moved file gets an `SPDX-License-Identifier: MPL-2.0` header in the PR that moves it.

## Consequences

- Positive: numeric behaviour has one home with its fixtures; the app keeps one thin wrapper; another tool can reuse the crate.
- Cost: six PRs, one new manifest, a cross-crate fixture re-export, and a version rule to keep.
- Risk: a moved float that differs breaks cached records. The unchanged `tests/measure.rs` and the golden record catch it.

## Alternatives

- Keep everything in `platevault-pixels`. Rejected: the measurement code stays under AGPL with decoders and display, and cannot be reused or versioned on its own.
- Replace it with `seiza` or SEP. Rejected: PIX-FR-06 ties every value to the qualified method and version, and replacing the measurer changes it. SEP adds a C build dependency and LGPL bindings.
- Move the files and add the trait later. Rejected: the move then needs `Plane` and the decoders, which drags decoders into the crate.

---
title: Frame measurement moves to a standalone MPL-2.0 crate behind a Samples trait
status: proposed
date: 2026-12-23
---

# Frame measurement moves to a standalone MPL-2.0 crate behind a Samples trait

## Status

Proposed. The licence is decided (MPL-2.0) and the owner chose the crate name `subframe-metrics`. Spec: [067-frame-review](../../specs/067-frame-review/spec.md), PIX-FR-19 to PIX-FR-22.

## Context

`crates/platevault-pixels` holds frame measurement (`stats.rs`, `hfr.rs`, `psf.rs`, `stars.rs`, `measure.rs`: 1,102 source lines, plus 560 lines in `tests/measure.rs`) next to FITS and XISF decoding, display and level sampling. The measurement code needs only a grid of samples with a validity category. It has no use for Tauri, SQLite, the catalog or PlateVault model types.

Reasons to split it:

- Measurement is a niche scientific library, to be published on crates.io. The owner's licence policy puts niche Rust libraries under MPL-2.0 and applications under AGPL-3.0-only.
- The noise fixes (spec 067, PIX-FR-19 to PIX-FR-22) change numeric output. A crate with its own tests and fixtures versions that behaviour in one place.
- Another tool can reuse it without the app.

`crates/platevault-pixels` has 6 commits, all by the owner, so the owner can relicense the moved files alone.

## Decision

Create the crate `subframe-metrics` at `crates/subframe-metrics`, MPL-2.0. The name has no `platevault` prefix, like `fits-header` and `xisf-header`. A placeholder crate named `subframe` exists on crates.io. Availability of `subframe-metrics` must be rechecked right before the first `cargo publish` (PR 6). The ADR claims no novelty over neighbouring crates beyond what the code does; a comparison is a separate study.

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
    fn layout(&self) -> Layout;                  // Mono or Mosaic2x2
    fn saturation_known(&self) -> bool;          // false: no sample is Saturated
    fn value_at(&self, i: usize) -> (f64, Category);
}

/// The crate's own descriptor. `Mosaic2x2` means samples repeat in a 2x2
/// phase pattern; the phase of (x, y) is `(y % 2) * 2 + x % 2`, as in
/// `SyntheticFrame`. Per-phase noise (PIX-FR-19) needs only this grouping,
/// not colours or offsets.
pub enum Layout { Mono, Mosaic2x2 }

pub struct Canceled;                             // unit error

pub fn measure<S: Samples>(s: &S, p: &Params, cancel: &AtomicBool)
    -> Result<FrameMeasurement, Canceled>;
pub fn background<S: Samples>(s: &S) -> Option<Background>;
pub fn cutouts<S: Samples>(s: &S, star: &Star) -> Cutouts;
pub const fn scratch_bytes(width: u32, height: u32) -> u64;
```

- `Category`, `MaskCounts`, `Params` and the constants behind its `Default`, `METHOD`, `PARAMETERS`.
- `saturation_known()` was added in PR 1. Without a known saturation level no sample is categorised `Saturated`, and the `SaturationUnknown` star warning needs that fact from the grid, which `value_at` alone cannot give.
- Algorithms read `Params`, not the constants. The constants at `d7163ea18` (`measure.rs:28-60`, used by `stats.rs`, `stars.rs`, `psf.rs`) become the `Default` values of `Params`, so a default run is bit-identical.
- Result types: `FrameMeasurement`, `Star`, `StarShape`, `StarMetrics`, `Cutouts`, and `PlaneUnits` (an enum with no dependencies, which `FrameMeasurement.units` needs). The wrapper's `units(image)` maps the decoded image to it and stays in pixels.
- `Canceled` replaces `PixelError::Canceled` in the moved code. `platevault-pixels` implements `From<Canceled> for PixelError`, mapping it to `PixelError::Canceled`, which the decoders keep using, so core's call sites see no change.
- `Layout` is the crate's descriptor, not `PlaneKind` or `CfaEvidence`, which are decoder types and stay in pixels. `impl Samples for Plane` maps `Mono` to `Mono` and `CfaMosaic(_)` to `Mosaic2x2`. `PlaneKind::Channel` (`plane.rs:211-215`) maps to `Mono`: the wrapper refuses multi-plane images before the crate call, and `Channel` planes arise only there (`decode/fits.rs:219`, `decode/xisf.rs:541`). A mosaic still gets no star metrics (`REASON_CFA_UNQUALIFIED`, `measure.rs:283-285`).
- `FrameMeasurement.plane` and `.units` (`measure.rs:201-202`) come from the image, which the crate does not see. The crate fills them with `0` and a default `PlaneUnits`; the wrapper overwrites both after the call. `Category` and `MaskCounts` move out of `plane.rs` (`plane.rs:220,247`) in PR 2, because `stats.rs` imports them, and `Plane` then imports them from the crate.
- `cutouts` (`measure.rs:333-384`) and `scratch_bytes` (`measure.rs:106`) move with the algorithm in PR 3. `scratch_bytes` loses its `planes` argument: the wrapper returns 0 for several planes.
- Stays in the pixels wrapper: the multi-channel refusal and `Measurement::Failed` with `REASON_MULTICHANNEL_UNQUALIFIED` (`measure.rs:260-270`), because the crate measures one plane.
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

The move keeps the algorithm bit-identical, so stored records of `platevault.stars` v1 stay valid. Any numeric change (noise, background, SNR) raises the method version in the PR that makes it. The version rises once per release that changes numeric output. A golden record of the synthetic fixture frames guards the move. It is a text file committed in PR 1, `crates/platevault-pixels/tests/golden/measure-v1.txt`, written from the code before PR 1 changes any behaviour. Its content is the `{:?}` (Debug) text of each `FrameMeasurement`, one fixture frame per block with a name line. Rust prints `f64` in Debug with the shortest text that round-trips, so equality is exact and needs no tolerance and no serde (`FrameMeasurement` derives only `Debug`, `Clone`, `PartialEq`, `measure.rs:198`, and the determinism test already compares `{:?}` text, `tests/measure.rs:478`). Every move PR (1 to 4) compares the text byte for byte. The test regenerates the file when `UPDATE_GOLDEN=1` is set, and only a PR that changes numeric output may commit a regenerated file, together with the method version rise. The record and its test move with the fixtures in PR 4. The `{:?}` layout of the result types is part of what the record pins, so a field change in a move PR fails it and counts as a numeric-output change.

### Move plan

Each PR is green alone. At most 3 unmerged PRs stack at a time (fleet-practices, stacked PRs), so PR 4 waits for PR 1 to merge.

| # | PR | Size |
| --- | --- | --- |
| 0 | This ADR and the spec 067 amendment | S, about 150 lines |
| 1 | In `platevault-pixels`: introduce `Samples`, `Layout`, `Canceled` and `Params`; make `stats`, `stars`, `psf`, `measure` generic over `Samples` and read `Params`; `impl Samples for Plane`; commit the golden record. No file moves. `tests/measure.rs` unchanged and green | M, about 300 lines changed |
| 2 | Create `crates/subframe-metrics` (MPL-2.0 manifest, SPDX headers, README, `rust-version`, `#![deny(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]` outside tests, hostile-plane tests); move `stats.rs`, `hfr.rs`, `psf.rs` and `samples.rs`, with `Category`, `MaskCounts` and the `Params` constants they need; `platevault-pixels` depends on it and re-exports them | S, about 700 lines moved |
| 3 | Move `stars.rs` and the algorithm and types of `measure.rs` (including `PlaneUnits`, `cutouts`, `scratch_bytes`), keep the `measure(&DecodedImage)` wrapper, the multi-channel refusal and `Measurement::Failed` in pixels; core imports from `subframe-metrics` | M, about 800 lines moved |
| 4 | Move `tests/measure.rs` and the generator half of `fixtures.rs` (`SyntheticFrame`, `SyntheticStar`, `SeededRng`); pixels re-exports them under its `fixtures` feature | M, about 900 lines |
| 5 | Per-tile summary in the crate (count, median FWHM, eccentricity, HFR, background, noise, angle); replaces the TypeScript `zoneStats` | M |
| 6 | Publish: docs.rs metadata, `cargo deny`, `cargo semver-checks`, CLA workflow, name registered on crates.io, first release, decide whether the crate moves to its own repository | S |

Noise, whole-image SNR and graph work (spec 067) follow PR 4 and are not part of the move. The AC-24 quantise tests stay in `platevault-pixels`, because `quantize` needs `SampleFormat`, `Scaling` and `StoredSamples`, which do not move. The gradient generator (PIX-AC-25) is new fixture work, owned by bead `astro_plan-s3le4`. Overlap with open PRs at `d7163ea18`: none touches `crates/platevault-pixels` or `specs/067-frame-review`. Open PRs #2733, #2723, #2713 and #1393 touch the workspace manifests or `Cargo.lock`. Every PR that adds a crate (PR 2) conflicts with them on those files; whichever lands second merges main. PR 5 and PR 6 are independent of each other after PR 4: publishing may precede the per-tile summary.

### Licence fit

| Part | Licence | Basis |
| --- | --- | --- |
| `subframe-metrics` | MPL-2.0 | Niche Rust library row of the owner's licence policy |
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

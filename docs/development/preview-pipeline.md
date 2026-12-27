# Frame preview pipeline

How PlateVault turns a decoded plane into the tile and thumbnail that Review shows. The requirements are in [spec 067](../../specs/067-frame-review/spec.md): PIX-FR-24 to PIX-FR-31 and PIX-AC-34 to PIX-AC-42. This page says where the code is and which numbers it uses. The spec stays the source for each rule.

The code is `crates/platevault-pixels/src/display.rs`. The IPC is in `crates/platevault-core/src/frame_review.rs` (`preview_tile`, `compare_regions`) and `crates/platevault-core/src/frame_review/thumbnails.rs`.

## Colour

A frame with a recorded CFA pattern (RGGB, BGGR, GRBG or GBRG) shows as a display-only colour tile. Each 2x2 cell gives one pixel: R and B from their sites, G the mean of the two green sites. BAYERPAT, XBAYROFF, YBAYROFF and ROWORDER set the phase (PIX-FR-24). The tile is half the plane size per axis before binning, so a 6248 x 4176 frame renders at 1562 x 1044. A frame with no recorded pattern, or another pattern, stays gray as stored.

The debayer is for display only. Measurement reads the recorded mosaic, and no RGB-derived metric exists (PIX-FR-31). `ColourTile` and `DisplayTile` have no conversion to `Plane`, and `compile_fail` doctests in `display.rs` show that neither can be passed to a measurement function.

## Mask codes

Binning is a power-of-two block mean over valid samples, per channel (PIX-FR-25). A sample that is NaN, infinite, saturated or blank is never averaged in. A colour output pixel with an invalid member averages its valid members and carries one code for the worst category, in this order: NaN, positive infinity, negative infinity, saturated, blank. The tile carries one code per output pixel, not per channel, and `masks` is absent when every code is 0. The mono tile keeps its older rule: a block with any valid sample has code 0.

## Tile fields and limits

`PreviewTile` has `channels` (1 or 3), `data` (8-bit samples, interleaved R, G, B when `channels` is 3) and `masks` (PIX-FR-30). For a colour tile, `level`, `x`, `y`, `width` and `height` are in the colour grid.

The limits are registry constants in `crates/platevault-model/src/frame_review.rs`: `MAX_TILE_SIDE` (1024), `MAX_TILE_LEVEL` (8) and `THUMBNAIL_SIDE` (256). The bindings export them as `PREVIEW_MAX_TILE_SIDE`, `PREVIEW_MAX_TILE_LEVEL` and `PREVIEW_THUMBNAIL_SIDE`. A test in `crates/platevault-core/tests/frame_display.rs` checks that they equal the renderer's own values.

A cached thumbnail records the SHA-256 of its source bytes and a pipeline version, `THUMBNAIL_PIPELINE`. A thumbnail from an earlier pipeline reads as absent and is decoded again once.

## Stretch

The auto stretch is the median-based MTF stretch (PIX-FR-26): shadows clip at the median minus 2.8 sigma, with sigma the MAD times 1.4826, and the median maps to 0.25. The white point is the exact maximum of the valid samples. A colour tile uses one shared stretch for its three channels, so a neutral background stays neutral. The statistics are those of the whole mosaic: one median, one MAD and one maximum over all valid samples. Linear and MTF modes also work on colour. `AppliedStretch` reports the parameters used.

## Statistics and their accuracy bound

`display::statistics` gives the valid count, minimum, maximum, median, MAD and the mask counts (PIX-FR-27).

- 16-bit integer planes: one pass over a 65536-bin histogram. The values equal a sort-based computation exactly, including the even-count median.
- f32 planes of 1,000,000 samples or more (`STATS_EXACT_BELOW`): minimum, maximum and counts are exact. The median and MAD come from a strided sample of about 600,000 samples (`stats_sample_step`, odd and not a multiple of the row length), never fewer than 500,000 valid samples (`STATS_SAMPLE_MIN`).
- f32 planes under 1,000,000 samples: every sample.

A sampled value has three target bounds:

- The median is within 0.01 MAD of the exact median.
- The MAD is within 2 % of the exact MAD.
- No preview gray level is off by more than one step.

The 2 % MAD bound is chosen, not measured. The benchmark bead confirms or revises it on real frames.

## Budget

The budget lists targets (PIX-FR-29). No stage figure is a measurement. The reference is a 6248 x 4176 frame to a 1562 x 1044 tile on a quiet 4-thread pool.

| Stage | u16 (ms) | f32 (ms) |
| --- | --- | --- |
| Decode | 25 | 45 |
| Statistics | 20 | 10 (sampled median and MAD), 8 (minimum and maximum), 15 (counts and histogram) |
| Bin and stretch | 30 | 50 |
| Total | about 75 | about 130 |

The benchmark guard flags a run above its budget of 250 ms. The colour figures are estimates on top of these.

## Benchmark

The benchmark guard is bead astro_plan-1fxjf and has not landed. When it does, it joins the CodSpeed set in [benchmarks.md](benchmarks.md) in simulation mode, which counts instructions per stage and does not gate. A figure in ms needs a recorded run on the reference frames with the host and its load, or a CodSpeed walltime run with a `walltime-justified:` reason.

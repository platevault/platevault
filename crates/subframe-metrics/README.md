# subframe-metrics

Measure astronomical sub-frames from any grid of samples: clipped background
and noise, order statistics, elliptical Gaussian PSF fitting and a measured
half-flux radius. The caller supplies the samples through the `Samples` trait.
The crate has no dependencies, reads no files and never panics on degenerate
input (empty, 1x1, all NaN, all masked, zero width).

Status: 0.1, extracted from [PlateVault](https://github.com/platevault/platevault)
(ADR 0011). Star detection and the full-frame measurement move in later
releases. The public API may change before 1.0.

Every constant of the method is a field of `Params`; `Params::default()` holds
the published values.

## Licence

MPL-2.0. See `LICENSE`.

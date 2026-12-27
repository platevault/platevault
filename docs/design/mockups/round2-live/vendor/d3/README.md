# Vendored d3 modules (mock only)

ESM builds copied from `dist/<name>.mjs` of the installed npm packages, with each bare `from 'd3-x'` import rewritten to `./d3-x.js`. No network at run time. Each package's licence is beside it (`<name>.LICENSE`, ISC).

| Package | Version |
| --- | --- |
| d3-scale | 4.0.3 |
| d3-shape | 3.2.1 |
| d3-array | 3.2.5 |
| d3-path | 3.1.1 |
| d3-interpolate | 3.0.2 |
| d3-format | 3.1.3 |
| d3-time | 3.1.1 |
| d3-time-format | 4.1.1 |
| d3-color | 3.1.1 |

`session11.js` uses `scaleLinear` (with `nice()` and `ticks()`), `line` and `area`, the same primitives visx wraps (`@visx/scale`, `@visx/shape`).

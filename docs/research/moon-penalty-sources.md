# Moon exposure penalty: sources and checks

Backs spec 047 FR-022 to FR-032 and the data-model "Moon exposure penalty registry" (D-W183, beads
`astro_plan-thave`, `astro_plan-x39a3.1`). Research of 2026-12-23. Every number is a model estimate
unless marked as read on a source. Confidence: H read on the maker's page or paper, M retailer copy
of a maker spec, L derived or guessed.

## Why a multiplier, not a separation

- Scattered moonlight falls 25 % one day from full, 44 % at two days, 67 % at 3.7 days and 91 % at
  7.4 days (phase term of Krisciunas and Schaefer 1991). It halves at 2.4 days, so a constant-cost
  contour has a width of 1.5 to 3.3 days. Tool defaults use 7 or 14.
- The Lorentzian fits a constant-cost contour to 2° to 4° rms while the contour stays under 120°. It
  fails (6° to 29° rms) when the threshold is strict enough that the full Moon cannot be avoided at
  any separation: 18 of 20 cases at `M` 1.5 or 3. Hence the physical model is the default and the
  Lorentzian stays as the import and export format.
- A filter class cannot carry the answer. Against a Ha 7 nm profile over twelve Moon geometries
  (full and quarter Moon, 30°, 60° and 90°, SQM 21.0 and 19.9), a duo-band 7 nm filter costs 1.10 to
  1.78 times as much, an L-eNhance-type tri-band 1.22 to 2.69 times, a single Hβ, OIII or HeII line
  1.3 to 3.7 times. Only L, UV/IR-cut and CLS-like broadband filters stay within 2 % of a broadband
  profile. Model estimates, unverified.

## Model

- Krisciunas and Schaefer 1991, PASP 103, 1033 (V band; accuracy 8 to 23 % away from full Moon,
  worse near it). `skymath` holds the formula and a test table.
- Band scaling (Rayleigh and Mie exponents, solar spectrum, lunar albedo slope, extinction table): the
  author's assumptions, reproduced against the ESO SkyCalc model (Noll et al. 2012,
  [arXiv 1205.2003](https://arxiv.org/abs/1205.2003); Jones et al. 2013,
  [arXiv 1310.7030](https://arxiv.org/abs/1310.7030)) to 0.06 to 0.14 mag in B, V, R.

## Checks

| Check | Result |
| --- | --- |
| SAAO Sutherland, 96 Moon-dominated patches ([arXiv 2205.07773](https://arxiv.org/abs/2205.07773)), B, V, R | bias +0.11, +0.02, -0.05 mag; scatter 0.18, 0.22, 0.25 mag. About 20 % in `M - 1` |
| Legacy Surveys DR9 and DR10 sky (BASS g, r; Mosaic z; DECam g, r, i) | relative behaviour holds to about 0.2 mag in g and r; absolute levels untestable (catalogue zero point) |
| Opposition surge `-0.35 mag x exp(-α / 6°)` | SAAO supports it (+0.13 mag V near full), DECam and BASS do not (-0.17 g, -0.24 r). Optional, off by default |
| Within 20° of the Moon | measured sky 0.4 mag brighter than the model (8 SAAO points). Low confidence below 30° |
| Moon altitude under 10° | model about 0.2 mag too bright. Low confidence |
| OIII dark sky | 0.57 of V in SkyCalc against 0.79 interpolated. Not contradicted and not independently confirmed |
| Narrowband (Ha, OIII, SII) | no measured moonlit data could be turned into numbers. Agreement with SkyCalc is a fit. Plan for 40 % |

## Dark sky at the lines (SkyCalc, Paranal, new Moon, solar flux 130)

- Airglow near Ha: lines at 653.30, 654.40, 655.36, 656.28, 656.88 and 657.72 nm. A 3 nm window on
  656.3 nm takes 46 % of its sky photons from lines, 7 nm 37 %, 12 nm 30 %. The cluster is probably OH
  (inference, unverified). Ha 3 nm costs about 0.84 of the Ha 7 nm profile, not 0.65.
- Continuum (ph/s/m²/µm/arcsec²): 167 at 600, 149 at 656 and 672, 160 at 713 nm.
- Lit sites: lamp lines (Hg, Na, HPS) are not modelled. The sky is the natural spectrum scaled to the
  site's SQM.

## Filter passbands (datasheets)

Widths read on the maker's page (H): Optolong L-eXtreme 7 + 7 nm, Antlia ALP-T 3 nm, ZWO Duo-Band
15 + 35 nm, Askar Ultra E1 3.7 + 4.0 nm. Retailer copies (M): L-Ultimate 3 + 3, L-eNhance 10 + 24 + 24,
ALP-T 5 + 5, Askar C1 and C2, IDAS NBZ-II. One review (L): Triad Ultra 5, 4, 4, 4. No published widths
or edges: Optolong L-Pro, Baader UHC-S, STC Multispectra, the Baader Neodymium notch. L, R, G and B
edges (400 to 700, 590 to 700, 500 to 590, 400 to 500 nm) are conventions, not datasheet values.

## Open

- Narrowband validation needs reduced ESO X-Shooter moonlit spectra (bead `astro_plan-x39a3.8`).
- Datasheet and sky-feature verification: bead `astro_plan-x39a3.2`.
- Rust timing of the per-sample series has not been timed for 500 targets.

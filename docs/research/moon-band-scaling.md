# Moon model band scaling: constants, golden values, passband checks

Beads `astro_plan-oguj3` (band scaling validated, golden values fixed) and `astro_plan-x39a3.2` (filter
passbands and the 655 nm sky feature). Backs spec 047 FR-022 to FR-032 and the registry in
[`specs/047-targets-planner-moon-filters/data-model.md`](../../specs/047-targets-planner-moon-filters/data-model.md).
Research of 2026-12-23 and 2026-12-24. Companion note: [`moon-penalty-sources.md`](./moon-penalty-sources.md).

Every line is tagged **S** (read in a source or measured data, with a link), **R** (reproduced by running
the model here) or **I** (inference, assumption or estimate). Nothing here is a measurement of a PlateVault rig.

## Answer

1. **The golden table does not change.** An independent reimplementation of the corrected K&S-lite model
   reproduces all eleven rows of the data-model golden table within 2.4 % (tolerance ±15 %). **R**
2. **The band-scaling exponents hold; four constants were corrected, one was dropped from the defaults
   and one spec value is stale.** See the constants table. The stale value is the Ha Fraunhofer equivalent
   width in data-model.md (0.34 nm): the golden rows use 0.25 nm, and a measured moonlit spectrum gives 0.26 nm.
3. **First measured narrowband check** (ESO X-Shooter, one frame, 6.7° from a full Moon, Moon altitude 69°):
   the model's Ha/OIII colour is 12 % too blue and the absolute level is 3.7 times too faint. This is
   inside the existing "do not trust under 20 to 30°" rule and does not test the model at the separations
   where it matters. **S, R**
4. **The 655 nm sky feature is real** and measured by UVES, not only modelled by SkyCalc. It is a cluster
   of lines at 655.36 nm and neighbours, and its identity (probably OH) is an inference. **S, I**
5. Of the datasheet rows spot-checked live on 2026-12-24 (L-eXtreme, ALP-T 3 nm, ZWO Duo-Band, Askar E1,
   Astronomik UHC) all five match the registry. **S**

## 1. Constants: confirmed, corrected, dropped

"Design" is the first design report (`moon-penalty-design.md`, not in the repo). "Now" is the value in the
data-model registry text or, where it differs, the value the golden rows use.

| Constant | Design | Verdict | Now | Evidence |
| --- | --- | --- | --- | --- |
| Rayleigh exponent | 4.0 | Confirmed | 4.0 to 4.05 | Rayleigh optical depth runs as λ^-4.05 at 551 nm ([Noll et al. 2012](https://arxiv.org/abs/1205.2003) eq. 3; [Winkler 2022](https://arxiv.org/abs/2205.07773) eq. 13). A free refit gave 3.99 to 4.16. **S, R** |
| Mie exponent | 1.3 | Confirmed, wide bound | 1.3 to 1.4, range 0.8 to 2.0 | Paranal aerosol exponent 1.38 ± 0.06 (Patat et al. 2011, quoted by Noll 2012 eq. 4); Mauna Kea 1.3 ± 1.4; SAAO about 2.0. Moves the Ha/OIII colour by about 10 % across the range (section 3). **S, R** |
| Lunar albedo exponent | 0.9 constant | Corrected | `0.90 + 0.30 min(α, 90°) / 90°` | ROLO-based phase colours in [Coughlin, Stubbs and Claver 2016, Table 2](https://arxiv.org/abs/1510.07574) give 0.90 at 2°, 0.97 at 10°, 1.1 at 45°, 1.2 at 90° (g-r). The linear interpolation between the four points is an assumption. **S, I** |
| Solar photon temperature | 5772 K | Confirmed as a shape proxy | 5772 K | 5600 to 6000 K moves OIII/Ha by ±4 %. ESO uses a measured solar spectrum, not a blackbody ([Noll 2012](https://arxiv.org/abs/1205.2003) sect. 3.1). **S, R** |
| Moon-path k, B / V / R | 0.25 / 0.14 / 0.09 | Confirmed (rounded) | 0.238 / 0.135 / 0.093 | SkyCalc transmission at Paranal; SAAO gives 0.270 / 0.150 / 0.100 ([Winkler 2022, Table 4](https://arxiv.org/abs/2205.07773)). Differences are inside the 0.2 mag scatter. **S, R** |
| Moon-path k, OIII | 0.20 | Corrected | 0.160 | Paranal 0.160 at 500.7 nm; the extinction curve is convex, so a straight line between B and V (0.19) overshoots. +5 % on the OIII penalty. **R** |
| Moon-path k, Ha | 0.09 | Confirmed (rounded) | 0.082 | SkyCalc transmission, Paranal. **R** |
| Target-path k | 0.14 | Confirmed | 0.135 | Same as k_V. A ±0.04 change moves the absolute `f` by -27 % / +25 %, the largest absolute sensitivity. **R** |
| K&S 1991 V amplitude | 1 | Confirmed with a stated error | 0.2 mag rms | 96 SAAO Moon-dominated patches: bias +0.02 mag V, scatter 0.22 ([Winkler 2022](https://arxiv.org/abs/2205.07773) Table A4). Against SkyCalc 0.06 to 0.07 mag after the correction below. **S, R** |
| Opposition surge `-0.35 mag exp(-α/6°)` | not in design | Optional, off by default | `opposition_surge` off | SAAO supports it (+0.13 mag V at 97 to 100 % lit). DECam and BASS do not (-0.17 g, -0.24 r at α < 20°). The two datasets disagree by about 0.3 mag. The owner's own frames cannot decide it (section 4). The golden rows are surge off. **S, R** |
| `α^4` term of I* | in K&S | Confirmed | K&S | Under 0.003 mag below α = 30°; 0.4 mag at 7.4 d. SkyCalc agrees at 7.4 d and 11.1 d (+0.01, +0.09 mag). **R** |
| OIII dark sky density | 0.785 of V (interpolated) | Corrected, unverified | 0.57 of V | SkyCalc's natural dark sky at 500.7 nm, a Paranal model value. No independent measurement. Golden OIII rows stay `unverified`. At a lamp-lit site the number is not a Paranal one. **R, I** |
| OIII Moon colour factor | 1 | Corrected | ×1.06 | SkyCalc Moon spectrum is 4 to 8 % above the design at 500.7 nm. **R** |
| Ha dark sky density | 1.27 of V | Corrected | `1 + 1.2 / bw` (1.40, 1.21, 1.10 at 3, 7, 12 nm) | SkyCalc incl. the line cluster (section 5). **R** |
| Ha Fraunhofer equivalent width | 0.4 nm | Corrected | **0.25 nm** in the golden rows; **data-model.md says 0.34 nm, which is stale** | SkyCalc dip 0.23 nm; literature report 0.32 to 0.33 nm at 0.1 nm sampling; measured on a moonlit X-Shooter spectrum here: **0.26 nm** (0.25 to 0.28 over 12 continuum fits, null controls ±0.03). Using 0.34 instead of 0.25 changes Crab Ha 7 nm full-Moon `M` by 1.3 %, so no golden row changes. **S, R** |
| Hβ, Na D1, Na D2 equivalent widths | 0.29, 0.056, 0.075 nm | Dropped from the defaults | not used | From memory, unverified (data-model.md says so). No model input needs them for the first release; Na D is not in any standard passband. **I** |
| Sky B-V, V-R | 0.95, 0.65 | Confirmed with a bound | 0.95 to 0.99, 0.65 to 0.67 | Paranal 1.0 and 0.7 to 0.8 ([Patat 2003](https://arxiv.org/abs/astro-ph/0301115), [Patat 2008](https://arxiv.org/abs/0801.2270)); La Palma 0.8 and 0.9. V-R is the largest colour sensitivity: 0.50 to 0.90 moves OIII/Ha from -13 % to +26 %. Light-polluted colours not sourced. **S, I** |
| Sky continuum 656 / 672 / 713 nm | 183 / 190 / 260 | Corrected | 149 / 149 / 160 | SkyCalc (Paranal, new Moon, solar flux 130), ph/s/m²/µm/arcsec². Range over solar flux 80 to 200: 120 to 188 at 656, 128 to 204 at 713. **R** |
| OI 630.0 line, 7 nm window | 6800 | Corrected | 3200 (2300 to 4400) | SkyCalc. Independent: UVES atlas lists the 630.03 nm line at 6.89 ph/s/m²/arcsec² ([ESO line list, from Hanuschik 2003](https://www.eso.org/sci/facilities/eelt/science/drm/tech_data/data/optical_ir_sky_lines.dat)). **S, R** |
| Na D 589.3, 6 nm window | 1400 | Corrected | 1075 | SkyCalc. **R** |

Error bounds that survive: B, V, R within 0.2 mag rms of observation at separation ≥ 25°, Moon altitude
≥ 10°, 0 to 4.6 d from full (SAAO). Ha and OIII within 15 % of SkyCalc after tuning to it; absolute error
unknown; plan for 40 % in `M - 1`. Not trusted: separation under 20°, Moon altitude under 10°, light-polluted
narrowband, within 0.5 d of full. **S, R**

## 2. Golden values

### 2.1 Rows pinned by the spec (surge off, ±15 %)

These are the rows in data-model.md "Golden rows". The "check" column is an independent reimplementation of
the validation section 6 model (K&S V, band step with Rayleigh 4.0, Mie 1.3, 5772 K photons, albedo
`0.90 + 0.30 α/90`, k(λ) table from section 1, scattered path held at k_V, Moon/target 45° altitude,
Ha window ×(1 − 0.25/bw), Ha dark ×(1 + 1.2/bw), OIII dark ×0.57 and Moon ×1.06). **R**

| Case | `M` SQM 21.0 spec / check | `M` SQM 19.9 spec / check |
| --- | --- | --- |
| Crab 12°, Ha 7 nm, full Moon | 25.87 / 25.30 (0.978) | 10.03 / 9.82 (0.980) |
| Crab 12°, Ha 7 nm, 3.7 d | 9.32 / 9.34 (1.003) | 4.02 / 4.03 (1.002) |
| Crab 12°, Ha 7 nm, 7.4 d | 3.25 / 3.31 (1.020) | 1.82 / 1.84 (1.011) |
| Ha 7 nm, 30°, 3.7 d | 5.26 / 5.27 (1.002) | n/a |
| Ha 3 nm, 30°, 3.7 d | n/a | 2.23 / 2.23 (1.002) |
| Ha 12 nm, 60°, 7.4 d | 1.57 / 1.58 (1.008) | n/a |
| Crab 12°, OIII 7 nm, full Moon `unverified` | 64.69 / 65.83 (1.018) | 24.12 / 24.54 (1.017) |

Largest deviation 2.4 % (Crab Ha 7 nm full Moon). The full-Moon rows are 2 % lower in the check because the
check uses the literature k table where the validation script used k_OIII 0.20 and k_Ha 0.09. That is far
inside ±15 %, so the rows stay. A test that pins them tighter should use values regenerated from the skymath
release, as the spec already says.

With the opposition surge on, the same check gives Crab Ha 7 nm full Moon 34.55 (SQM 21.0) and 13.18
(SQM 19.9), and OIII 90.48 and 33.49. Those are not pinned. **R**

### 2.2 Reference rows with the surge on (validation report section 7)

Not pinned by any test. Moon and target altitude 45° unless noted. `M` is sky-limited. "SkyCalc M" is the
ESO model cross-check at the same geometry. **R**

| # | Band | Sep (°) | Days from full | Moon alt | SQM | Moon-only brightness | `M` | SkyCalc `M` | `M` / SkyCalc |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | V | 60 | 0 | 45 | 21.0 | V 18.14 | 14.98 | 14.10 | 1.063 |
| 2 | V | 30 | 3.7 | 45 | 21.0 | V 18.96 | 7.54 | 7.12 | 1.059 |
| 3 | V | 90 | 7.4 | 30 | 21.0 | V 21.21 | 1.82 | 1.88 | 0.968 |
| 4 | B | 60 | 0 | 45 | 21.0 | B 18.21 | 32.28 | 32.17 | 1.003 |
| 5 | B | 45 | 3.7 | 45 | 19.9 | B 19.48 | 4.52 | 4.27 | 1.058 |
| 6 | R | 60 | 0 | 45 | 21.0 | R 18.08 | 9.12 | 8.89 | 1.026 |
| 7 | R | 30 | 7.4 | 45 | 19.9 | R 20.20 | 1.42 | 1.43 | 0.991 |
| 8 | L (B, V, R mix) | 60 | 3.7 | 45 | 21.0 | n/a | 4.32 | 4.24 | 1.018 |
| 9 | Ha 7 nm | 60 | 0 | 45 | 21.0 | V-eq 18.57 | 8.99 | 8.91 | 1.009 |
| 10 | Ha 7 nm | 30 | 3.7 | 45 | 21.0 | V-eq 19.26 | 5.26 | 5.24 | 1.004 |
| 11 | Ha 3 nm | 30 | 3.7 | 45 | 19.9 | V-eq 19.31 | 2.23 | 2.22 | 1.006 |
| 12 | Ha 12 nm | 60 | 7.4 | 45 | 21.0 | V-eq 21.52 | 1.57 | 1.64 | 0.952 |
| 13 | OIII 7 nm `unverified` | 60 | 0 | 45 | 21.0 | V-eq 17.95 | 30.16 | 27.84 | 1.083 |
| 14 | OIII 3 nm `unverified` | 30 | 3.7 | 45 | 19.9 | V-eq 18.84 | 5.67 | 5.21 | 1.087 |
| 15 | OIII 7 nm `unverified` | 90 | 0 | 30 | 21.0 | V-eq 18.07 | 27.12 | 27.76 | 0.977 |
| 16 | V (Moon 10°) | 60 | 3.7 | 10 | 21.0 | V 20.01 | 3.48 | 3.39 | 1.028 |
| 17 | V (near Moon, outside validity) | 15 | 0 | 45 | 21.0 | V 16.92 | 43.67 | 38.35 | 1.139 |
| 18 | V | 60 | 11.1 | 45 | 21.0 | V 23.34 | 1.12 | 1.12 | 0.992 |
| 19 | V | 120 | 0 | 30 | 21.0 | V 18.05 | 16.14 | 15.21 | 1.061 |
| 20 | V (Moon down) | 60 | 3.7 | -5 | 21.0 | none | 1.000 | n/a | n/a |

Rows 1, 4, 6, 9, 13, 15, 17 and 19 sit at age 0, where the surge adds 38 % to `f`; with the surge off they
are lower. Rows 2, 3, 5, 7, 8, 16 and 18 equal the surge-off value to rounding. Row 9 with the surge off is not
pinned; the spec pins the Crab rows instead. Source for the table: band-scaling validation (SAAO and
SkyCalc), 2026-12-23. The values were generated by a script that is not in the repo; section 2.1 reproduces
the pinned rows independently. **R**

## 3. First measured narrowband check: ESO X-Shooter, 6.7° from a full Moon

Frame: programme 491.L-0659 sky field 7° ([Jones et al. 2019](https://arxiv.org/abs/1902.04637)), 2013-04-26,
UVB and VIS arms, reduced with the ESO X-Shooter pipeline 3.8.12 on w1 (bead `astro_plan-x39a3.8`). Geometry
from astropy at Paranal: separation 6.68°, phase angle 5.9°, illuminated fraction 0.997, Moon altitude 69.0°,
target altitude 65.0°, airmass 1.10. Moon term is more than 99 % of the sky here (**I**: the SkyCalc dark
sky at 500 to 672 nm is below 0.5 % of 44 ph/s/m²/nm/arcsec²). Measured band means, ph/s/m²/nm/arcsec² (**S**,
data in the X-Shooter report; flux scale from the ESO archive master response, not checked against SkyCalc):

| Line | 3 nm | 7 nm | 12 nm | Model, 7 nm | Model / measured |
| --- | --- | --- | --- | --- | --- |
| OIII 500.7 | 44.5 | 45.0 | 45.7 | 12.3 | 0.27 |
| Ha 656.28 | 40.8 | 43.2 | 44.1 | 10.3 (EW 0.25 nm) | 0.24 |
| SII 672.4 | 44.3 | 44.5 | 44.6 | 10.5 | 0.24 |

Model V (Vega) at this geometry: 17.31. Measured V tophat 16.05 AB (partial band, 507 to 534 nm missing)
and B 16.19 AB. **R, S**

What it says:

- **Absolute level.** The model is 1.3 mag (3.7 times) too faint at 6.7°. K&S f(ρ) is fitted for ρ ≥ about
  10°, SAAO already found the sky 0.4 mag brighter than both models at 11 to 20°, and Jones et al. 2019 report
  that the ESO scattered-moonlight model is also weak at 7° and 13°. The flux calibration is a second
  unquantified factor. This does not change a constant; it supports `low_confidence_separation_deg` = 30. **S, I**
- **Colour.** Measured Ha/OIII (7 nm) is 0.96, model 0.84, so the model is 12 % too blue at this angle.
  SII/OIII: 0.99 measured, 0.86 model. A Mie exponent of 0.8 gives 0.93, the Rayleigh 4.05 / Mie 1.4 set gives
  0.82, Mie 2.0 gives 0.74, the constant albedo 0.9 gives 0.84. At 6.7° the aureole (Mie forward scattering)
  dominates, so a low Mie exponent is expected here. This does not test the Rayleigh-dominated regime at 60°
  or more, where the colour was only checked against SkyCalc. **R, I**
- **Ha core.** The 3 nm window is 7 % below the neighbouring continuum, OIII 4 % below, SII 4 % above. Fitting
  a straight continuum through windows 4 to 14 nm either side of 656.28 nm and integrating the deficit gives an
  equivalent width of 0.26 nm (0.25 to 0.28 across settings). Equivalent width survives the instrument
  resolution, so this is the solar Hα line seen through the Moon. **R**
- **Window width.** In this one frame the 12 nm window holds 1.1 times the 3 nm Ha flux per nm (44.1 against
  40.8), all of it the Fraunhofer core; the model's 7 % core deficit at 3 nm (0.25/3 = 8 %) matches.
  The airglow lines do not show, as expected when the Moon is 300 times brighter than the dark sky. **R**

Not done: the other 17 spectra at 13°, 20°, 45°, 90° and 110° on three nights. Those cover the separations
where the model is meant to work and would settle the OIII ×1.06 factor and the Ha/OIII colour at
Rayleigh-dominated angles. This remains the single most valuable open check. The X-Shooter install on w1
(`/home/sjors/fleet/worktrees/.tmp/xsh.326M`) is kept for that run.

## 4. Owner's own frames (Q8): cannot validate the model

Analysis of 425 frames (ASI2600MM Pro, Poseidon-C PRO, DWARF 3) from the owner's sessions
(`moon-analysis.md`): the pedestal dominates the background in most frames, Moon-up and Moon-down frames
rarely share an exposure group, and 18 to 33 Moon-up frames per band survive from 1 to 5 nights. The excess
rises with illuminated fraction where a baseline exists, which any model predicts. Q7 (surge sign) is not
testable: the only frames at illumination 0.95 or higher with a baseline are 15 Dwarf frames from one night.
Decision stays: surge off in v1, bead `astro_plan-x39a3.13` stays open. A dataset that could decide needs
bias or dark frames, same-night Moon-up and Moon-down frames of one target and filter, three or more nights
each at 0.5 to 0.9 and ≥ 0.95, and one narrowband filter on the mono camera. **S (own analysis), I**

## 5. The 655 nm sky feature and the sky continuum

- **Real, and measured.** The UVES sky atlas ([Hanuschik 2003, A&A 407, 1157](https://www.aanda.org/articles/aa/full/2003/33/aa3874/aa3874.right.html);
  line list at the [ESO file](https://www.eso.org/sci/facilities/eelt/science/drm/tech_data/data/optical_ir_sky_lines.dat))
  lists lines at 653.305, 654.404, **655.363**, 656.276, 656.879 and 657.720 nm. These are the same positions
  as the SkyCalc lines (653.30, 654.40, 655.36, 656.28, 656.88, 657.72). In the UVES list the 655.363 nm line
  is the strongest of the cluster (0.223 ph/s/m²/arcsec²). The design's "655.5 nm" was a 0.1 nm-sampling
  smear of it. **S**
- **Weight.** SkyCalc, Paranal, new Moon, solar flux 130: lines carry 46 % of the sky photons in a 3 nm
  window on 656.3 nm, 37 % in 7 nm, 30 % in 12 nm. Sky per nm is 1.13 to 1.16 times higher for 3 nm than for
  7 nm (solar flux 80 to 200). The 3 nm Ha filter therefore costs about 0.84 of a 7 nm profile, not 0.65. **R**
- **Identity.** OH Meinel airglow is the likely class (OH lines dominate the red airglow, and the ESO line file
  carries the Rousselot OH list at longer wavelengths). The file does not label the 655.363 nm line, so the
  identity is an **I**. It does not change any number; it matters only for variability (OH follows solar flux
  and the night).
- **Continuum.** SkyCalc continuum (total minus lines) is 148.6 at 656 nm, 149.1 at 672, 159.7 at 713 and 167.4
  at 600 (ph/s/m²/µm/arcsec², solar flux 130; 188 and 204 at 656 and 713 for flux 200). The first design's
  713 nm value of 260 was too high. **R**
- **SkyCalc output licence.** Code is GPL v2; the licence of the output spectra is not stated on the pages
  read. ESO asks for the citations Noll et al. 2012 (A&A 543, A92) and Jones et al. 2013 (A&A 560, A91).
  Embed fitted constants, not SkyCalc spectra, and ask ESO (usd_help@eso.org) before bundling a table. **S, I**

## 6. Filter passbands (bead `astro_plan-x39a3.2`)

Full per-filter table with confidence grades: `filter-datasheets-research.md` (not in the repo; the spec
registry table in data-model.md carries the rows that ship). Re-read live on 2026-12-24 for this note:

| Registry row | Datasheet | Read today | Registry |
| --- | --- | --- | --- |
| `L_EXTREME` Ha 7, OIII 7 nm | [FLO L-eXtreme](https://www.firstlightoptics.com/narrowband/optolong-dual-band-l-extreme-2-filter.html): "FWHM O3 7nm+Ha 7nm", blocking 300 to 1000 nm | match | verified |
| `ALP_T_3` Ha 3, OIII 3 nm | [FLO ALP-T 3 nm](https://www.firstlightoptics.com/narrowband/antlia-alp-t-dual-band-3nm-ha-and-oiii-filter-2.html): FWHM 3 nm +0.6/-0.1, CWL 656.3 and 500.7 nm, peak 90 % and 82 % | match (the page adds the width tolerance, and a pre-shifted version for f/4 and faster) | verified |
| `DUO_BAND` Ha 15, OIII 35 nm | [ZWO Duo-Band](https://www.zwoastro.com/product/duo-band-filters/): "HA (15nm) OIII (35nm)" | match | verified |
| Askar Ultra E1 (not yet a constant) | [FLO Askar E1](https://www.firstlightoptics.com/narrowband/askar-colour-magic-e1-2-dual-narrow-band-filter-haoiii.html): Ha 3.7 ± 0.3 nm, OIII 4.0 ± 0.3 nm, CWL 656.6 and 500.7 nm | match; enters the registry as data later | not present |
| Astronomik UHC (not a constant) | [Astronomik UHC](https://www.astronomik.com/en/Light-Pollution/UHC/): 480 to 505 nm and above 645 nm, FWHM 25 nm | match; the red side is a long-pass, so no top hat | not present |

Rows not re-read here: L-Ultimate, L-eNhance, ALP-T 5 nm, Triad Ultra (retailer or single-review sources,
`verified: false` in the registry, correct). Not published in any text read: Optolong L-Pro widths, an ALP-T 7 nm
(no such product found), Baader UHC-S, STC Multispectra, the Baader Neodymium notch edges, and numeric
edges for Baader, Astronomik and Chroma LRGB. L, R, G, B windows are conventions. No constant ships for these.

The `crates/platevault-model/src/passband.rs` rows of PR #2803 match the data-model registry table: 7 named
passbands all `verified: false`, 7 standard filters with `verified` true for L-eXtreme, ALP-T 3 nm and
Duo-Band only. **S**

## 7. Open

- X-Shooter reduction of the remaining 17 spectra (Rayleigh-dominated separations, OIII ×1.06, colour).
- OIII dark sky 0.57 of V: no independent measurement; golden OIII rows stay `unverified`.
- Surge sign (SAAO against DECam and BASS): needs the owner's dataset described in section 4, or a better
  public one. Bead `astro_plan-x39a3.13`.
- data-model.md says Ha equivalent width 0.34 nm; the golden rows and the measurement say 0.25 to 0.26 nm.
  One-line fix, left out of this note to avoid a conflict with PR #2827, which edits the same file.
- SkyCalc output licence.
- Lamp lines (Hg, Na, HPS) are not modelled; narrowband at lit sites is unverified.

## Sources

[Noll et al. 2012](https://arxiv.org/abs/1205.2003) (A&A 543, A92); [Jones et al. 2013](https://arxiv.org/abs/1310.7030)
(A&A 560, A91); [Jones et al. 2019](https://arxiv.org/abs/1902.04637) (X-Shooter moonlit sky);
[Winkler 2022, SAAO Sutherland](https://arxiv.org/abs/2205.07773); Krisciunas and Schaefer 1991, PASP 103, 1033
([ADS](https://ui.adsabs.harvard.edu/abs/1991PASP..103.1033K/abstract)); [Coughlin, Stubbs and Claver 2016](https://arxiv.org/abs/1510.07574);
[Patat 2003](https://arxiv.org/abs/astro-ph/0301115); [Patat 2008](https://arxiv.org/abs/0801.2270);
Kieffer and Stone 2005, AJ 129, 2887 ([doi](https://doi.org/10.1086/430185));
[Hanuschik 2003 UVES atlas](https://www.aanda.org/articles/aa/full/2003/33/aa3874/aa3874.right.html);
[Legacy Surveys data](https://portal.nersc.gov/cfs/cosmo/data/legacysurvey/) for the DECam, BASS and Mosaic
checks. Datasheet URLs are in section 6.

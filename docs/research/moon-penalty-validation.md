# Moon penalty validation: skymath 0.9.0 against published sky models

Bead `astro_plan-jv92q` (V12), 2026-12-26. Checks the shipped multiplier `M = 1 + moon / sky`
(`skymath::passband_moon_to_sky`, called from `platevault_core::planning::moon_penalty`) for the
broadband bands B, V and R.

**Verdict: follow-up.** V agrees with K&S 1991 to 10 % in `M - 1`. R reads 59 to 88 % high in
`M` (63 to 100 % in `M - 1`; 0.5 to 0.75 mag) against the SAAO-fitted model, and B reads 8 % low beyond 30 degrees and
47 to 57 % low inside 10 degrees. Measured SQM-meter data were not found. Line windows and product cases
were added on 2026-12-29 against ESO SkyCalc (section "ESO SkyCalc comparison"): accept away from full Moon,
follow-up at full Moon, in B and at OI 630 and Na D. Follow-ups are listed at the end.

## What was and was not compared

Compared: skymath against two published models, with no measured Moon-lit sky data of its own.

| Reference | What it is | Bands |
| --- | --- | --- |
| Krisciunas and Schaefer 1991 (PASP 103, 1033) | V-band formula the model is built on; accurate to 8 to 23 % away from full Moon (Jones et al. 2014, Messenger 156) | V |
| Winkler 2022 single-scatter model ([arXiv 2205.07773](https://arxiv.org/abs/2205.07773)), constants fitted to SAAO Sutherland photometry | The B, V and R sky brightness tabulated in `docs/research/moon-numbers-broadband.md` section 3 (full Moon, 45 degrees zenith distance for Moon and target) | B, V, R |

Not compared, and why:

- **Measured SQM-meter or spectral data.** Table 7 and 13 of Winkler 2022 are images in the arXiv HTML,
  and no SQM-meter Moon series was found in this session. The reference above is a model fitted to
  those data, so it stands in for them at about 0.1 to 0.3 mag scatter (`moon-penalty-sources.md`: bias
  +0.11, +0.02, -0.05 mag in B, V, R; scatter 0.18, 0.22, 0.25 mag).
- **Jones et al. 2013 tables and ESO SkyCalc.** SkyCalc is a web form with no stored output here.
  Needed for the line windows (OIII, Hb, HeII, SII, NII, OI, Na D, ArIII) and the duo, tri and wide
  product cases in the bead note. Not done.
- **Moon within 20 degrees, Moon below 10 degrees altitude.** `moon-penalty-sources.md` already lists both as low confidence.

## Method

1. Run `passband_moon_to_sky` with `SkyParams::default()` (opposition surge off) for B (440 nm, FWHM 94 nm),
   V (551, 88) and R (641, 138), Moon and target at 45 degrees zenith distance, SQM 21.0.
2. Reference ratio `f = 10^(0.4 (dark - moon))`, with the reference table's Moon magnitudes and its
   Bortle 4 dark-sky scenario (B 21.95, V 21.0, R 20.35; natural colours B-V 0.95, V-R 0.65).
3. Error in magnitudes: `-2.5 log10(f_skymath / f_ref)`, positive when skymath reads the Moon fainter.
   Error in M: `(1 + f_skymath) / (1 + f_ref) - 1`.

The run is a 20-line Rust program calling the function above with those inputs. Reproduce it by
calling `passband_moon_to_sky(&[(551.0, 88.0)], &MoonGeometry { separation_deg, phase_angle_deg: 0.0, moon_zenith_deg: 45.0, target_zenith_deg: 45.0 }, 21.0, &SkyParams::default())`.

## Results: full Moon, error by band

`M ref` is the reference multiplier, `M sk` skymath's.

| Separation | Band | M ref | M sk | Error, mag | Error in M |
| --- | --- | --- | --- | --- | --- |
| 5 | B | 173.2 | 74.0 | +0.93 | -57 % |
| 5 | V | 94.8 | 47.8 | +0.76 | -50 % |
| 5 | R | 47.6 | 39.2 | +0.22 | -18 % |
| 10 | B | 119.0 | 63.6 | +0.69 | -47 % |
| 10 | V | 62.9 | 39.5 | +0.52 | -37 % |
| 10 | R | 30.9 | 31.7 | -0.03 | +3 % |
| 20 | B | 61.3 | 49.0 | +0.25 | -20 % |
| 20 | V | 29.3 | 28.3 | +0.04 | -3 % |
| 20 | R | 13.7 | 21.7 | -0.53 | +59 % |
| 30 | B | 42.7 | 39.5 | +0.09 | -8 % |
| 30 | V | 19.0 | 21.4 | -0.13 | +12 % |
| 30 | R | 8.4 | 15.8 | -0.75 | +88 % |
| 60 | B | 25.4 | 23.6 | +0.08 | -7 % |
| 60 | V | 10.6 | 11.6 | -0.11 | +10 % |
| 60 | R | 4.6 | 7.9 | -0.71 | +72 % |
| 90 | B | 19.9 | 18.3 | +0.10 | -8 % |
| 90 | V | 8.2 | 8.7 | -0.07 | +6 % |
| 90 | R | 3.6 | 5.8 | -0.65 | +59 % |
| 120 | B | 23.9 | 22.0 | +0.09 | -8 % |
| 120 | V | 9.7 | 10.3 | -0.07 | +6 % |
| 120 | R | 4.1 | 6.7 | -0.64 | +61 % |

## Results: V against K&S 1991 directly

K&S V column of the same table, full Moon. The 5 to 120 degree rows agree to -8.7 to -9.9 % in `M - 1` (0.11 mag),
a constant offset: skymath integrates a band 88 nm wide and keeps the Moon-path term per wavelength, while K&S is one V magnitude.

## Results: V by Moon age

Reference: RSS V at 10, 25, 50, 75 and 100 % illumination.

| Separation | Illumination | M ref | M sk | Error, mag | Error in M |
| --- | --- | --- | --- | --- | --- |
| 30 | 10 % | 1.125 | 1.141 | -0.13 | +1 % |
| 30 | 25 % | 1.474 | 1.537 | -0.13 | +4 % |
| 30 | 50 % | 2.629 | 2.855 | -0.14 | +9 % |
| 30 | 75 % | 5.055 | 5.621 | -0.14 | +11 % |
| 30 | 100 % | 19.03 | 21.41 | -0.13 | +12 % |
| 90 | 10 % | 1.050 | 1.053 | -0.07 | 0 % |
| 90 | 25 % | 1.191 | 1.202 | -0.07 | +1 % |
| 90 | 50 % | 1.661 | 1.700 | -0.06 | +2 % |
| 90 | 75 % | 2.644 | 2.744 | -0.06 | +4 % |
| 90 | 100 % | 8.244 | 8.706 | -0.07 | +6 % |

## Reading the numbers

- **V and age.** Within 12 % in M (0.06 to 0.14 mag) for 30 and 90 degrees at every age. That is inside the K&S 8 to 23 % accuracy, so nothing needs correcting.
- **R is the problem.** skymath's R is 0.5 to 0.75 mag brighter in Moon-to-sky terms from 20 degrees outward, a 59 to 88 % excess in `M` (63 to 100 % in `M - 1`, from the table's own M values). This is more than the K&S 20 to 30 % range.
  Two things are mixed in this number and the check cannot separate them: the reference's dark-sky V-R of 0.65 (an assumption in the source table) against skymath's own dark-sky colour table (`DARK_CONTINUUM_RELATIVE`),
  and the Moon's scattered V-R colour (reference -0.32 to -0.46; skymath's follows its Rayleigh, Mie and solar terms). Ha and SII sit in R, so a narrowband penalty inherits some of this.
- **B is low inside 20 degrees.** -47 to -57 % at 5 to 10 degrees, -8 % beyond 30. Inside 20 degrees both models are outside their stated accuracy (`moon-penalty-sources.md`: measured sky 0.4 mag brighter than the model within 20 degrees).
- **Sign.** The Moon cost reads high in R and V (conservative: the user sees a worse penalty than the reference) and low in B near the Moon (optimistic).

## Error bound for the help text

Broadband V and phase dependence: "up to about 15 % in the multiplier's excess over 1". For the R band and anything red (Ha, SII): "up to about 90 % in the multiplier (about 100 % in its excess over 1; 0.75 mag)", the current worst case. B near the Moon: "up to half".
No user-facing help text states a bound today; the numbers above are the proposal.

## ESO SkyCalc comparison: line windows and product cases (2026-12-29)

Closes the 2026-12-23 note: line windows and the duo, tri and wide product cases. Reference: the ESO SkyCalc
web service (Noll et al. 2012, A&A 543, A92; Jones et al. 2013, A&A 560, A91), a model calibrated on UVES and
X-Shooter spectra, queried through `skycalc_cli` 1.x. **No measured SQM-meter series was found, so this is
model against model; SkyCalc is the better-anchored one (measured spectra, Moon lines and airglow lines included).**

Method:

- SkyCalc input: Paranal, airmass 1.414 and Moon altitude 45 degrees (zenith distance 45 for both, as above),
  PWV 2.5 mm, zodiacal light on, airglow on, 0.1 nm grid, 380 to 1000 nm. Moon geometry: Moon-Sun separation 180
  (full), 135 (phase angle 45) and 90 (phase angle 90); target separation 10, 30, 60 and 85 degrees (SkyCalc
  rejects 90 for two 45 degree zenith distances). Moon-only flux = run with Moon minus run without.
- skymath 0.9.0: `passband_moon_to_sky`, `SkyParams::default()` (opposition surge off) and with surge on, same
  geometry (`phase_angle_deg` 0, 45, 90). Windows are top hats: B, V, R as above, L 400 to 700, lines 7 nm wide at
  OIII 500.7, Hb 486.1, HeII 468.6, SII 672.4, NII 658.4, OI 630.0, Na D 589.3, ArIII 713.6, Ha 7 and 3 nm,
  duo (Ha 15, OIII 35), tri (Ha 10, OIII 24, Hb 24; the L-eNhance widths in `moon-penalty-sources.md`) and
  L-eXtreme (7 + 7).
- Sky anchor: skymath's V sky is set to SkyCalc's own dark V (mean over 551 +- 44 nm, 21.5 mag/arcsec^2), so the
  Moon-to-sky ratio is not shifted by a different assumed darkness.
- Errors as above. Moon term: `-2.5 log10(Moon_skymath / Moon_SkyCalc)`, positive when skymath's Moon is fainter.
  Sky term likewise, positive when skymath's dark sky is fainter. `M err` is `M_skymath / M_SkyCalc - 1`.
- Files: `docs/research/moon-penalty-validation-skycalc/` (`skycalc.py`, `main.rs`, `compare.py`). Moon term
  inside the 7 nm and 3 nm windows is taken without skymath's Ha Fraunhofer and OH extras, which only touch Ha.

### Error in M, default parameters (surge off)

| Case | Sky err, mag | full 10 | full 30 | full 85 | quarter 30 | quarter 85 | 85 % 30 | 85 % 85 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| B | -0.18 | -38 % | -38 % | -43 % | -17 % | -20 % | -14 % | -20 % |
| V | +0.05 | -14 % | -19 % | -20 % | +3 % | +1 % | +8 % | +5 % |
| R | +0.09 | -9 % | -17 % | -20 % | +3 % | 0 % | +8 % | +3 % |
| L (wide) | +0.04 | -18 % | -23 % | -27 % | -1 % | -4 % | +4 % | -1 % |
| Ha 7 nm | +0.14 | -16 % | -25 % | -27 % | -4 % | -4 % | -2 % | -5 % |
| Ha 3 nm | +0.11 | -31 % | -38 % | -39 % | -15 % | -11 % | -17 % | -17 % |
| OIII 7 nm | -0.09 | -29 % | -31 % | -33 % | -10 % | -10 % | -6 % | -8 % |
| Hb 7 nm | -0.06 | -30 % | -32 % | -34 % | -11 % | -12 % | -7 % | -10 % |
| HeII 7 nm | -0.09 | -34 % | -35 % | -38 % | -14 % | -15 % | -11 % | -15 % |
| SII 7 nm | -0.32 | -37 % | -44 % | -45 % | -22 % | -18 % | -25 % | -25 % |
| NII 7 nm | +0.07 | -23 % | -30 % | -32 % | -9 % | -8 % | -8 % | -11 % |
| OI 630 7 nm | +1.19 | +139 % | +111 % | +88 % | +81 % | +37 % | +143 % | +89 % |
| Na D 7 nm | +0.44 | +23 % | +13 % | +9 % | +28 % | +15 % | +44 % | +32 % |
| ArIII 7 nm | -0.19 | -22 % | -31 % | -35 % | -10 % | -9 % | -10 % | -14 % |
| duo | -0.05 | -27 % | -31 % | -32 % | -9 % | -9 % | -6 % | -8 % |
| tri | -0.04 | -29 % | -32 % | -34 % | -11 % | -11 % | -8 % | -10 % |
| L-eXtreme | +0.07 | -23 % | -28 % | -29 % | -6 % | -6 % | -3 % | -5 % |

Columns: full Moon at 10, 30 and 85 degrees; 50 % illumination (phase angle 90) at 30 and 85 degrees; 85 % (phase
angle 45) at 30 and 85 degrees.

### Moon term in magnitudes (surge off / surge on)

| Case | full 10 | full 30 | full 85 | quarter 30 | 85 % 85 |
| --- | --- | --- | --- | --- | --- |
| B | +0.34 / -0.01 | +0.35 / 0.00 | +0.45 / +0.10 | +0.05 | +0.09 |
| V | +0.22 / -0.13 | +0.29 / -0.06 | +0.31 / -0.04 | +0.01 | -0.02 |
| R | +0.18 / -0.17 | +0.29 / -0.06 | +0.35 / 0.00 | +0.02 | +0.04 |
| Ha 7 nm | +0.13 / -0.22 | +0.26 / -0.09 | +0.32 / -0.03 | -0.01 | +0.02 |
| OIII 7 nm | +0.29 / -0.06 | +0.32 / -0.03 | +0.35 / 0.00 | +0.05 | +0.01 |
| duo | +0.25 / -0.10 | +0.31 / -0.04 | +0.35 / 0.00 | +0.04 | +0.02 |
| tri | +0.30 / -0.05 | +0.35 / 0.00 | +0.39 / +0.04 | +0.07 | +0.06 |

### What the comparison shows

- **Away from full Moon the Moon term agrees.** At 50 % and 85 % illumination the Moon term is within 0.17 mag
  for every case (the largest are B, Hb and HeII at 85 degrees). In M, excluding OI and Na D, the median error is
  9 % and the worst 25 % (SII).
- **At full Moon skymath's Moon is 0.2 to 0.45 mag too faint** (M 20 to 45 % low), in every band and window.
  With `opposition_surge: true` the same rows fall to -0.28 to +0.10 mag and M is within about 28 %. SkyCalc
  includes the opposition effect, so the default (surge off, chosen because DECam and BASS do not support
  the SAAO surge) is optimistic by up to a third at full Moon compared with SkyCalc. The surge stays a data
  question (`astro_plan-x39a3.13`).
- **The R excess seen against Winkler's SAAO fit does not appear against SkyCalc.** R is 17 to 20 % low at full Moon
  and within 3 % at quarter. The earlier +59 to +88 % came from the reference table's assumed dark-sky V-R of 0.65.
  SkyCalc's R dark sky is only 0.09 mag fainter than skymath's, so against SkyCalc the red dark colour is not
  the cause. The SAAO-based excess is probably a property of that reference (inference, not tested).
- **B is low at every phase** (-14 to -43 % in M). Two causes show in the split: skymath's B sky is 0.18 mag
  brighter than SkyCalc's (dark colour table has no point below 500.7 nm), and its Moon is fainter by 0.35
  mag at full Moon and 0.05 to 0.15 at quarter.
- **Dark-sky lines.** skymath omits OI 630.0 and Na D airglow (a documented `shortcut:` in
  `sky_brightness.rs`). OI 630 sky is 1.19 mag too faint, so M is 37 to 143 % too high there; Na D 0.44 mag, M +9 to +44 %.
  Both err toward a stronger penalty. SII is the opposite case: sky 0.32 mag too bright and M 18 to 45 % low.
- **Product cases.** duo, tri and L-eXtreme follow the line windows they contain: -27 to -34 % at full Moon, -3
  to -11 % at quarter and 85 %. L (400 to 700) tracks V.
- **Airglow varies.** SkyCalc's dark sky is one solar-cycle and season setting (SkyCalc defaults). Sky errors up to
  0.1 mag (V, R, L, Ha, duo, tri, L-eXtreme) are inside that spread, as I read it (not tested); the OI 630 and Na D gaps are not.

### Error bound for the help text, revised

"Up to about 25 %" in the exposure multiplier for broadband and line windows away from full Moon (quarter to 85 %,
median 9 %, worst 25 %). Near full Moon the shipped default reads up to about 45 % low (B and SII), and about 30 % low
for Ha, OIII, duo and tri. Windows at OI 630 or Na D read high (up to a factor 2.4 at OI 630): do not quote a bound for them.
All of this is against SkyCalc, not against measured data.

### Verdict

**Accept for the 15 windows other than OI 630 and Na D at quarter and 85 % illumination**, where the Moon term is within
0.17 mag and M within 25 %. **Follow-up** for the full Moon (decide the opposition surge default, 0.3 mag), for the
B dark colour and for the OI 630 and Na D sky lines. Nothing outside the K&S 20 to 30 % range needs a new
scattering term: the misfit is in the opposition surge and in the dark-sky table.

## Follow-ups

1. Opposition surge default at full Moon: SkyCalc says the Moon is 0.2 to 0.45 mag brighter than skymath's default.
   Needs the owner's dataset (`astro_plan-x39a3.13`) or a measured full-Moon series to settle SkyCalc against DECam and BASS.
2. B dark-sky colour (skymath 0.18 mag too bright in B): add a table point below 500.7 nm, sourced from SkyCalc or a measured spectrum.
3. OI 630.0 and Na D airglow lines (the `shortcut:` in `sky_brightness.rs`): add them when a sourced line list is available. Until then the help text gives no bound for those windows.
4. Earlier follow-up 1 (separate the R excess against SAAO Table 13) is optional: SkyCalc shows no R excess. Related `astro_plan-x39a3.2`.

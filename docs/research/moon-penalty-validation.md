# Moon penalty validation: skymath 0.9.0 against published sky models

Bead `astro_plan-jv92q` (V12), 2026-12-26. Checks the shipped multiplier `M = 1 + moon / sky`
(`skymath::passband_moon_to_sky`, called from `platevault_core::planning::moon_penalty`) for the
broadband bands B, V and R.

**Verdict: follow-up.** V agrees with K&S 1991 to 10 % in `M - 1`. R reads 59 to 88 % high in
`M` (63 to 100 % in `M - 1`; 0.5 to 0.75 mag) against the SAAO-fitted model, and B reads 8 % low beyond 30 degrees and
47 to 57 % low inside 10 degrees. Line windows, product cases and measured SQM-meter data were not
checked. Follow-up beads are listed at the end.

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

## Follow-ups

1. Separate the R excess: replace the reference's assumed dark-sky colour with `dark_sky_photons` and compare the Moon's scattered light alone against SAAO Table 13 (needs the table as text; the arXiv source files carry it).
2. Line windows and product cases against SkyCalc output (OIII, Hb, HeII, SII, NII, OI, Na D, ArIII; duo, tri, wide). Related `astro_plan-x39a3.2`.
3. If follow-up 1 confirms the R excess, propose a correction to the red scattering terms in skymath (Mie exponent or the red dark continuum), as a separate bead.

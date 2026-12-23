# Moon avoidance numbers for L, R, G, B and broadband: sources and physics (read-only research)

Item it_2a5a536a, 2026-12-23. Guides: fleet-practices, speckit-ledger, beads-guide (preflight 7 pass). No repo, bead or PR writes. Quotes are limited to 30 words per source. Scratch scripts (`model.py`, `run1-4.py`) were in a temp dir and are deleted; the method is in section 3 so it can be rerun.

## Answer in six lines

1. **No source gives different LRGB numbers per filter.** ACP, Voyager and nrStellar use one broadband profile for L, R, G and B. Q21 (R < G <= L < B) goes beyond every tool and forum I found. Only the physics supports it.
2. **Broadband numbers in the wild:** D (distance at full Moon) median 90 deg, range 76 to 120; w (width) 14 d in every case. Narrowband: D median 60, range 30 to 90; w 3 to 7 d.
3. **Physics (SAAO single-scatter model, cross-checked with Krisciunas and Schaefer 1991): at equal fractional sky brightening the required separation is about R 0.5 to 0.6, G 1.05 to 1.1, B 2.0 to 2.6 times L.** Stable across brightness threshold, zenith distance and sky colour. The ruling's order is right at every separation.
4. **The Lorentzian fits the physics badly.** Physics wants a steep phase gate (w 2 to 4 d, D far above 180), shipped 14 d is far gentler. Fit error 10 to 20 deg for thresholds up to 1.0.
5. **Recommended default (D deg / w d):** R 60/10, G 100/14, L 100/14, B 160/16. Low and high columns in section 4.
6. Confidence: band order and ratios high; absolute D medium-low (n=3 tool settings, no method behind them); w low.

## 1. Source table

Retrieved 2026-12-23. Credibility: A tool author or peer-reviewed, B tool vendor or named expert, C forum anecdote.

| # | Number | Filter | Phase | Quote | URL | Date, author | Cred |
|---|---|---|---|---|---|---|---|
| S1 | D 120, w 14 | broadband (ACP default) | full | "The values used on the ACP site are very conservative." Figure caption "Distance=120 and width=14". | [TS exposure templates](https://raw.githubusercontent.com/tcpalmer/nina-scheduler/main/target-management/exposure-templates.md) | fetched 2026-12-23, T. Palmer (Target Scheduler) | A. The ACP page itself timed out; 120/14 is from the TS doc and R10. |
| S2 | D 60, w 7 | narrowband | full; "30 at first or last quarter" | "For narrowband imaging you could get away with distance=60 and width=7" | same | same | A |
| S3 | formula, ranges | all | all | "At full Moon the avoidance will be distance, and width days before (or after) the avoidance will be one half distance." TS ranges: separation 0 to 180, width 1 to 14 | same | same (quotes ACP) | A |
| S4 | D 90, w 14, relaxation off | broadband | full | Screenshot of nrStellar's "broadband" template: Classic Separation 90, Classic Width 14 | [nrStellar guide](https://nrstellar.com/blogs/articles/target-scheduler-setup-guide) ([image](https://cdn.shopify.com/s/files/1/0686/9975/0577/files/Moon_Avoidance_Broadband.png?v=1760836443)) | Oct 2025, nrStellar | B. Read from the image myself. |
| S5 | D 35, w 3, relax scale 2, altitude -15 to 5 | narrowband | full | Screenshot of the "narrowband" template: separation 35, width 3 | same ([image](https://cdn.shopify.com/s/files/1/0686/9975/0577/files/Moon_Avoidance_Narrowband.png?v=1760836382)) | same | B |
| S6 | w "start with 14"; 3 profiles: broadband for LRGB, narrowband, free | LRGB / NB | full | "Start using 14 that is also the half of the moon period" | [Voyager wiki Setup](https://wiki.starkeeper.it/index.php/Voyager_Setup) | Voyager (Leonardo Orazi) | A. Default distances are in an image I did not read. |
| S7 | Voyager uses Lorentzian "narrowband" profile; no numbers | NB | n/a | "In particular lorentzian moon avoidance algorithm work on coupling of distance from the moon and moon phases." | [Voyager forum](https://forum.starkeeper.it/t/robotarget-selection-criteria/4265) | 2023-01-03, Voyager staff | A |
| S8 | "at least 60-90 degrees" | narrowband | any | "For narrow band targets, the recommended distance is at least 60-90 degrees." | [Telescopius forum](https://forum.telescopius.com/t/new-feature-suggestion-search-for-narrow-band-objects/292) | 2021-06-03, Telescopius dev (sebagr) | B |
| S9 | 76 deg: LRGB not recommended | LRGB | unstated | "according to CCDNavigator, this is 76 degrees from the Moon and LRGB imaging is not recommended, although NB will be OK." | [SGL Owl Nebula](https://stargazerslounge.com/topic/334189-owl-nebula-advice/) | 2019-04, forum user (CCDNavigator uses the Lorentzian) | C. Lower bound for D at an unknown phase. |
| S10 | poll: 30 (5 votes), 45 (5), 90 (7), 180 (7) | mixed, "when the Moon is very bright" | bright | "When the Moon is very bright how close do you image to the Moon?" | [SGL poll](https://stargazerslounge.com/topic/404180-how-much-moon-is-possible-for-astrophotography/) | 2022-12-21, 24 votes | C. Median 90, mean 94. |
| S11 | >10 deg and brighter than quarter: skip | LRGB and NB | > 50 % | "don't image if moon is less than 10 degrees away from your intended target and brighter than a quarter" | [SGL when NOT to image](https://stargazerslounge.com/topic/304204-when-not-to-image-with-lrgb-sii-oiii-filters/) | 2017-12, forum user | C |
| S12 | 60 deg, or 30 deg at 50 % | Ha | full / 50 % | "Maybe at 60 deg or only 50% moon at 30 deg." | [SGL how close can you go](https://stargazerslounge.com/topic/308298-how-close-can-you-go-shooting-ha-with-bright-moon-nearby/) | 2018-01 | C |
| S13 | 30 deg, 85 % worked | RGB | 85 % | "The moon was 85% illuminated and about 30 degrees away from the target ... imagined in RGB" | [SGL full moon](https://stargazerslounge.com/topic/389199-new-dso-imagers-you-dont-have-to-hide-away-from-a-full-moon/) | 2022-01 | C. Single anecdote, LED street light. |
| S14 | 30 deg | NB (PNe) | unstated | "at least 30 degrees from the moon" | [SGL PNs](https://stargazerslounge.com/topic/398156-pns-with-narrowband-filters/) | 2022-08 | C |
| S15 | 40+ deg at up to 50 % | broadband | <= 50 % | "I routinely image targets 40+ degrees away from an up to a 50% illuminated moon" | [SGL nautical darkness](https://stargazerslounge.com/topic/421929-nautical-darkness-equivalent-to-a-moonlit-sky/) | 2024-05-08 | C |
| S16 | I band flat beyond 50 deg | I | bright time | "sky brightness is approximately constant for moon distances >~50deg" | [ESO CRIRES](https://www.eso.org/sci/observing/phase2/ObsConditions.CRIRES.html) | ESO | A |
| S17 | full Moon B sky 4 mag above dark | B | full | "in the most extreme case of full moon, the night sky in the (B)-band is typically four magnitudes brighter than during dark time." | [ESO Messenger 118](http://eso.org/sci/publications/messenger/archive/no.118-dec04/messenger-no118-11-14.pdf) | 2004 | A. My model gives 3.8 to 4.1 mag at 60 to 90 deg. |
| S18 | KS91 accuracy | V | not near full | "The accuracy is between 8 and 23%, when not near full Moon and for V-band data from Mauna Kea." | [ESO Messenger 156](https://www.eso.org/sci/publications/messenger/archive/no.156-jun14/messenger-no156-31-34.pdf) | 2014, Jones, Noll et al. | A |
| S19 | KS91 constants | V | all | f(rho) = C_R(1.06+cos^2) with C_R=2.27e5; f_M = 10^(6.15-rho/40); Noll 2012 refit C_R=10^5.70, C_M=10^7.15 | [SAAO paper, arXiv:2205.07773](https://arxiv.org/abs/2205.07773) | 2022 | A |
| S20 | optical depths and offsets B, V, R | B V R | all | Table 4: tau_R 0.203/0.082/0.042; tau_M 0.032/0.020/0.015; delta 0.270/0.078/-0.027 | same | same | A |
| S21 | moonlit sky colours | B-V, V-R | 77 to 96 % | Table 7: B-V 0.05 to 0.31, V-R 0.02 to 0.20 at 18 to 82 deg | same | same | A |
| S22 | dark sky B22.6 V21.6 R20.9 | B V R | none | "22.3, 22.6, 21.6 20.9 and 19.7 mag arcsec-2 in U, B, V, R and I" | [Patat 2003](https://arxiv.org/html/astro-ph/0301115v1) | 2003 | A |
| S23 | dark sky colour B-V 0.93 | B V | none | "The color of the sky is B-V = 0.930" | [Krisciunas 1997](https://arxiv.org/html/astro-ph/9706111v1) | 1997 | A |
| S24 | Rayleigh vs Mie | all | all | "The bluer wavelength is dominated by Rayleigh scattering and the redder wavelength by Mie scattering" | [Jones 2013 Fig. 7](https://www.aanda.org/articles/aa/full_html/2013/12/aa22433-13/F7.html) | 2013 | A |
| S25 | Rayleigh moonlit sky is blue | B | any | "Rayleigh-scattered moonlight creates a blue sky at night, but our eyes are not sensitive enough to perceive the color." | [Shaw, OPN 2005](https://www.montana.edu/jshaw/documents/DigitalBlueNightSky_OPN2005Nov.pdf) | 2005 | A |

Not found or not reachable:
- **SGPro:** no moon-avoidance Lorentzian in its help or forum hits (only "set an end time at moon set" workarounds). I did not read the 256-page PDF.
- **ACP help page:** timed out.
- **AstroManager:** no hits.
- **CloudyNights, AstroBin, Reddit, PixInsight forum:** searches returned no per-band numbers.
- **SGL threads:** returned HTTP 403 to fetch, so the SGL quotes are the search-engine snippets.
- **Dual-band and OSC:** no source gives moon numbers.

## 2. Distribution and conversion

**Our parameters.** D = required separation at full Moon in degrees. w = days from full Moon at which the requirement halves. Phase age a = phase angle / 12.19 deg per day (same as skymath and `planning.rs`).

| Group | D values (deg) | D median | D range | w values (d) | w median | w range | n |
|---|---|---|---|---|---|---|---|
| Broadband tool settings (S1, S4, S9 as lower bound) | 120, 90, 76+ | **90** | 76 to 120 | 14, 14 (S6 says start at 14) | **14** | 14 | 3 |
| Broadband forum poll (S10) | 30, 45, 90, 180 | 90 | 30 to 180 | none | none | none | 24 votes |
| Broadband anecdotes (S11, S13, S15) | 10 (at over 50 %), 30 (85 %), 40 (at up to 50 %) | none: not full-Moon values | 10 to 40 | none | none | none | 3 |
| L, R, G, B separately | none | none | none | none | none | none | 0 |
| Narrowband tool settings (S2, S5, S8) | 60, 35, 75 (midpoint of 60 to 90) | **60** | 35 to 90 | 7, 3 | **5** | 3 to 7 | 3 |
| Narrowband anecdotes (S12, S14) | 60, 30 | 45 | 30 to 60 | none | none | none | 2 |
| Dual-band OSC, broadband OSC | none | none | none | none | none | none | 0 |

The poll and anecdotes are what people accept in practice, not tool defaults. They sit below the tool numbers (30 to 45 deg for 24 % to 40 % of voters), so the shipped 120 is at the high end of what imagers actually use. The TS author calls ACP's values "very conservative" (S1).

## 3. Physics cross-check

### Method

- **Model A, Krisciunas and Schaefer 1991 (V):** B[nL] = f(rho) I*(alpha) 10^(-0.4 k X(Z)) [1 - 10^(-0.4 k X(Zm))], f = 10^5.36 (1.06+cos^2 rho) + 10^(6.15 - rho/40), I* = 10^(-0.4 (3.84 + 0.026 |alpha| + 4e-9 alpha^4)), k_V 0.172, V = (20.7233 - ln(B/34.08))/0.92104.
- **Model B, SAAO single-scatter model for B, V, R (S19, S20).** Surface brightness = Moon magnitude minus 2.5 log10(p Gamma 10^delta omega).
  - p = (tau_R p_R + tau_M p_M)/(tau_R + tau_M): Rayleigh with chi 0.0148, Mie Henyey-Greenstein with g 0.8.
  - Gamma = tau sec(zeta) exp(-tau sec(zeta)) when the Moon and target have equal zenith distance.
  - tau and delta per band from Table 4 (S20).
  - Moon magnitude: V = -12.74 at full, plus 0.026 |alpha| + 4e-9 alpha^4. B = V + 0.92. R = V - 0.25. These colours are my assumptions: B-V of the Moon is a literature value I did not re-check, V-R is derived from the solar value 0.352 with a reddening guess.
  - Zenith distance 45 deg for both Moon and target unless stated.
- **Validation:**
  - Model B V and Model A agree to 0.25 mag at 5 to 120 deg (full Moon: 30 deg 17.86 vs 17.61; 90 deg 18.85 vs 18.67).
  - Model B against the SAAO observed V values in Table 7 (S21) at 18, 30, 67 deg and illuminations 0.78 to 0.96: within 0.1 to 0.3 mag.
  - ESO's "B about 4 mag over dark" (S17): model 4.1 and 3.8 mag at 60 and 90 deg.
- **Dark sky scenarios** (assumptions, V from typical SQM values, colours from S22 and S23):

| Scenario | V | B | R |
|---|---|---|---|
| Bortle 4, natural colour (B-V 0.95, V-R 0.65) | 21.0 | 21.95 | 20.35 |
| Bortle 6, natural colour | 19.9 | 20.85 | 19.25 |
| Bortle 6, light-polluted (B-V 0.75, V-R 0.45) | 19.9 | 20.65 | 19.45 |

- **L filter:** photon-weighted sum of the B, V and R fluxes (Johnson-Cousins widths 94, 88, 138 nm, Vega zero points). G is modelled as V.
- **Metric:** f = Moon flux / dark-sky flux in the same band. An exposure needs (1+f) times longer for the same sky-limited SNR, so equal f means equal exposure-time penalty per band.

### Moon sky brightness, full Moon, 45 deg zenith distance, mag/arcsec^2

| Separation | KS V | B | V | R | scattered B-V | scattered V-R |
|---|---|---|---|---|---|---|
| 5 | 16.71 | 16.36 | 16.07 | 16.18 | 0.28 | -0.11 |
| 10 | 16.92 | 16.77 | 16.52 | 16.66 | 0.25 | -0.14 |
| 20 | 17.30 | 17.50 | 17.37 | 17.59 | 0.13 | -0.23 |
| 30 | 17.61 | 17.90 | 17.86 | 18.18 | 0.03 | -0.32 |
| 60 | 18.33 | 18.48 | 18.55 | 18.97 | -0.07 | -0.42 |
| 90 | 18.67 | 18.76 | 18.85 | 19.30 | -0.09 | -0.45 |
| 120 | 18.47 | 18.55 | 18.65 | 19.11 | -0.10 | -0.46 |

Phase dependence (V, RSS / KS, separation 30 and 90): at 10, 25, 50, 75, 100 % illumination the sky is 23.26/23.01, 21.81/21.56, 20.47/20.22, 19.48/19.23, 17.86/17.61 at 30 deg, and 24.25/24.07, 22.80/22.62, 21.45/21.28, 20.46/20.29, 18.85/18.67 at 90 deg. Going from full to 50 % lit costs 2.6 mag, 50 to 25 % costs 1.3 mag, 25 to 10 % costs 1.5 mag.

Sky brightness varies little beyond 45 deg (V 18.3 at 45, 18.85 at 90, 18.65 at 120). Separation is a weak lever at full Moon, and the sky gets brighter again beyond 90 deg (back-scatter).

### Moon adds fraction f of dark sky: separation (deg) at which f is reached

`-` means no separation up to 179 deg gives f or less. `<3` means already below f at 3 deg. Columns: 10 / 25 / 50 / 75 / 100 % illumination.

Bortle 4, natural colour:

| f | Band | 10 % | 25 % | 50 % | 75 % | 100 % |
|---|---|---|---|---|---|---|
| 0.10 | B | - | - | - | - | - |
| 0.10 | V | 37.6 | - | - | - | - |
| 0.10 | R | 18.2 | 56.0 | - | - | - |
| 0.10 | L | 33.9 | - | - | - | - |
| 0.25 | B | 36.1 | - | - | - | - |
| 0.25 | V | 16.4 | 60.3 | - | - | - |
| 0.25 | R | 8.0 | 24.6 | 81.0 | - | - |
| 0.25 | L | 14.7 | 54.8 | - | - | - |
| 0.50 | B | 16.8 | 87.1 | - | - | - |
| 0.50 | V | 8.3 | 28.4 | - | - | - |
| 0.50 | R | <3 | 14.9 | 38.9 | - | - |
| 0.50 | L | 6.6 | 25.7 | - | - | - |
| 1.0 | B | 7.5 | 33.8 | - | - | - |
| 1.0 | V | <3 | 15.8 | 51.3 | - | - |
| 1.0 | R | <3 | 7.5 | 22.1 | 48.2 | - |
| 1.0 | L | <3 | 14.1 | 46.4 | - | - |

Bortle 6, light-polluted colour (the most typical imaging site):

| f | Band | 10 % | 25 % | 50 % | 75 % | 100 % |
|---|---|---|---|---|---|---|
| 0.10 | B | 25.6 | - | - | - | - |
| 0.10 | V | 15.2 | 54.1 | - | - | - |
| 0.10 | R | 8.9 | 26.3 | - | - | - |
| 0.10 | L | 14.3 | 52.6 | - | - | - |
| 0.25 | B | 9.9 | 43.4 | - | - | - |
| 0.25 | V | 4.0 | 21.4 | 80.3 | - | - |
| 0.25 | R | <3 | 13.4 | 34.4 | - | - |
| 0.25 | L | <3 | 20.4 | 77.5 | - | - |
| 0.50 | B | <3 | 19.2 | - | - | - |
| 0.50 | V | <3 | 11.9 | 35.8 | - | - |
| 0.50 | R | <3 | 5.8 | 20.1 | 42.1 | - |
| 0.50 | L | <3 | 11.0 | 34.4 | - | - |

Bortle 6 natural colour and f = 1.0, 3.0 are in the same pattern; the ratios below cover them.

What it means: for a 10 to 50 % added-sky budget, **no separation is enough once the Moon is above roughly 50 to 75 % lit**, in any band for B, in most for L and G. At full Moon the sky is 2.6 to 8 times the dark sky even at the quietest separation (about 90 deg).

### Band ratios of equal-impact separation (median over the phases where both are defined, brackets = min to max)

| Sky | f | B / L | V (G) / L | R / L |
|---|---|---|---|---|
| Bortle 4 natural | 0.25 | 2.80 [2.45, 3.09] | 1.11 [1.10, 1.11] | 0.52 [0.39, 0.59] |
| Bortle 4 natural | 0.5 | 2.55 [2.24, 3.39] | 1.11 [1.10, 1.26] | 0.50 [0.37, 0.59] |
| Bortle 4 natural | 1.0 | 2.58 [2.25, 3.45] | 1.11 [1.10, 1.21] | 0.53 [0.38, 0.59] |
| Bortle 4 natural | 3.0 | 2.56 [2.24, 3.10] | 1.11 [1.10, 1.26] | 0.54 [0.40, 0.59] |
| Bortle 6 natural | 0.5 | 2.59 [2.24, 3.10] | 1.11 [1.10, 1.28] | 0.53 [0.40, 0.59] |
| Bortle 6 light-polluted | 0.25 | 1.96 [1.75, 2.48] | 1.04 [1.03, 1.14] | 0.58 [0.44, 0.66] |
| Bortle 6 light-polluted | 0.5 | 1.99 [1.74, 2.48] | 1.05 [1.03, 1.14] | 0.59 [0.43, 0.66] |
| Bortle 6 light-polluted | 1.0 | 2.00 [1.74, 2.63] | 1.05 [1.03, 1.15] | 0.60 [0.44, 0.66] |
| Bortle 6 light-polluted | 3.0 | 1.88 [1.74, 2.43] | 1.05 [1.03, 1.14] | 0.63 [0.46, 0.66] |

Zenith distance 20 / 45 / 60 deg (Bortle 4, f 0.5 to 1.0): B/L 2.6 / 2.55 to 2.6 / 2.4; G/L 1.09 / 1.11 / 1.13; R/L 0.50 to 0.51 / 0.50 to 0.53 / 0.53 to 0.54. Ratios move by under 10 %.

### Band fraction ratio vs separation (full Moon): the ruling at small and large separation

| Separation | B4 natural B/V | B4 R/V | B6 LP B/V | B6 LP R/V |
|---|---|---|---|---|
| 5 | 1.85 | 0.50 | 1.54 | 0.60 |
| 10 | 1.91 | 0.48 | 1.59 | 0.58 |
| 30 | 2.33 | 0.41 | 1.94 | 0.49 |
| 60 | 2.55 | 0.37 | 2.12 | 0.45 |
| 90 | 2.60 | 0.36 | 2.16 | 0.44 |
| 120 | 2.63 | 0.36 | 2.19 | 0.43 |

- **Small separation (inside about 18 deg in B, 22 in V, 27 in R, where Mie scattering exceeds Rayleigh):** the scattered light is about 0.35 mag redder in B-V than at 90 deg. The band difference shrinks, B/V 1.5 to 1.9. It does not vanish: the Moon is red and the dark sky is red, so B still takes a bigger relative hit. "Mie and nearly grey" is half true.
- **Large separation:** Rayleigh dominates, scattered B-V is -0.1 against a Moon colour of 0.92, and B/V reaches 2.2 to 2.6.
- **The ruling (blue avoids more) holds at all separations.** At large separation it holds most strongly.
- **Cause of the divergence for B:** beyond 60 deg the sky is nearly flat in separation. A band whose f is 2.6 times higher therefore fails the same threshold at every separation, and its required separation jumps to infinity. This is why the B contour tables show "-".
- **G against L:** the model gives G 4 to 11 % *above* L, because the red end of L's passband is less affected. The ruling says G <= L. The difference is inside the model uncertainty (Moon colour assumed, L passband approximate), so G = L is the closest ruling-compatible choice.

### Lorentzian fit to the physics contours

Fit D/(1+(a/w)^2) to the constant-f contour, over phases where the contour lies between 5 and 170 deg, D free up to 400 deg. rmse and max error in degrees, n = phase points fitted (of 37).

| Sky | f | Band | D | w (d) | rmse | max err | n |
|---|---|---|---|---|---|---|---|
| B4 natural | 1.0 | B | 400 (cap) | 3.3 | 17.9 | 37.2 | 12 |
| B4 natural | 1.0 | V | 393 | 2.7 | 11.1 | 22.3 | 19 |
| B4 natural | 1.0 | R | 354 | 1.9 | 2.4 | 6.7 | 27 |
| B4 natural | 1.0 | L | 400 (cap) | 2.6 | 10.9 | 22.8 | 19 |
| B4 natural | 3.0 | B | 400 (cap) | 2.4 | 10.8 | 21.6 | 18 |
| B4 natural | 3.0 | V | 369 | 1.7 | 2.2 | 5.4 | 25 |
| B4 natural | 3.0 | R | 66 | 2.9 | 2.6 | 6.5 | 24 |
| B4 natural | 3.0 | L | 274 | 1.9 | 2.1 | 5.1 | 24 |
| B6 light-polluted | 1.0 | B | 400 (cap) | 2.4 | 11.4 | 25.7 | 19 |
| B6 light-polluted | 1.0 | V | 400 (cap) | 1.7 | 2.8 | 6.6 | 25 |
| B6 light-polluted | 1.0 | R | 70 | 3.4 | 1.2 | 3.6 | 25 |
| B6 light-polluted | 1.0 | L | 394 | 1.7 | 2.6 | 6.2 | 24 |
| B6 light-polluted | 3.0 | B | 212 | 1.9 | 2.1 | 4.9 | 22 |
| B6 light-polluted | 3.0 | V | 66 | 2.6 | 2.4 | 6.1 | 21 |
| B6 light-polluted | 3.0 | R | 30 | 3.3 | 1.0 | 2.2 | 15 |
| B6 light-polluted | 3.0 | L | 65 | 2.5 | 2.3 | 6.0 | 20 |

For f 0.25 and 0.5 (not tabled) rmse is 8 to 19 deg and D hits the 400 cap in most bands.

With the width fixed at the shipped 14 d and D fitted alone, rmse is 12 to 22 deg:

| Sky | f | D for B | D for G | D for R | D for L |
|---|---|---|---|---|---|
| B4 natural | 0.25 | 90 | 64 | 55 | 65 |
| B4 natural | 0.5 | 73 | 56 | 50 | 56 |
| B4 natural | 1.0 | 58 | 49 | 41 | 49 |
| B6 light-polluted | 0.25 | 57 | 53 | 47 | 51 |
| B6 light-polluted | 0.5 | 51 | 48 | 39 | 47 |
| B6 light-polluted | 1.0 | 47 | 39 | 28 | 38 |

At w = 14 the fitted ratios are B/L 1.1 to 1.4, G/L about 1.0, R/L 0.7 to 0.9: milder than the per-phase ratios because the fit is a compromise over a mismatched shape.

### Where the Lorentzian fails

1. **Near full Moon it is finite, the physics diverges.** For L with f 0.25 to 1.0 at Bortle 4, no separation works above about 55 to 75 % lit, and the Lorentzian says 78 to 100 deg. It is a gate, not a distance.
2. **Near new Moon it is too high.** 100/14 asks 59 deg at 10 % lit, physics (f = 0.25, Bortle 4, L) says 15 deg. The floor at new Moon is 57 deg for 120/14, as `moon-avoidance-history.md` B6 notes.
3. **Wrong width.** Physics prefers w of 1.7 to 4 d. The shipped 14 d makes the curve far gentler than any constant-f contour.
4. **The Moon-down exception is needed for B.** B has no usable separation at most phases, so only the "Moon below horizon" rule frees it. With D = 160 to 180 B behaves that way in practice.
5. **Fit error:** 10 to 18 deg rmse for f <= 1 in B, V, L at Bortle 4, about 2 to 3 deg for f = 3, which is the only range where the Lorentzian is a decent description.

Implied f along the shipped 120/14 curve (Bortle 4 natural): L 0.05 at 10 % lit, 0.18 at 25 %, 0.61 at 50 %, 1.61 at 75 %, 8.07 at full. Same curve for B: 0.15, 0.52, 1.72, 4.56, 22.9; for R: 0.02, 0.07, 0.24, 0.63, 3.12. So today's flat 120/14 protects R far more than needed and B too little, which is the bug Q21 describes.

## 4. Recommendation (D deg / w d)

Rationale: pivot L on the broadband tool numbers (median 90, ACP 120, nrStellar 90). Band ratios come from the physics, compressed toward 1 because the physics ratio for B (2.0 to 2.6) cannot be reached under the 180 deg ceiling and the dark-sky colour is an assumption. Wider w for B and narrower w for R push the mid-phase ratio the way the physics does.

| Band | Low | Default | High |
|---|---|---|---|
| R | 40 / 7 | **60 / 10** | 70 / 12 |
| G | 70 / 12 | **100 / 14** | 120 / 14 |
| L | 70 / 12 | **100 / 14** | 120 / 14 |
| B | 105 / 12 | **160 / 16** | 180 / 20 |

- All columns satisfy R < G = L < B at every phase (D and w both ordered). G equals L, which the ruling allows (G <= L). Equal G and L is the closest fit to the model (G/L 1.04 to 1.11).
- **High** keeps the shipped L and G at 120/14 (ACP) and adds the differentiation. **Low** is the lenient end, near the forum poll median of 45 to 90 and the 76 deg lower bound.
- Required separation (deg), default set, at 10 / 25 / 50 / 75 / 100 % lit: R 25.2, 30.5, 38.8, 48.3, 60.0; G and L 58.7, 66.9, 78.2, 89.0, 100.0; B 104.0, 116.1, 131.9, 146.2, 160.0. Ratio B/L 1.77 to 1.60, R/L 0.43 to 0.60. Physics ratios are B/L 2.0 to 2.6, R/L 0.5 to 0.6: R is close, B is deliberately lower.
- Against the physics contours the default is conservative: bias of +23 to +39 deg for L at Bortle 4 f 0.25 to 1.0, up to +78 deg for B. R is within 10 deg (bias -4 to +10, rmse 17).
- Confidence: ratio direction R < G ~ L < B: **high** (two independent moonlit-sky datasets, S17 and S21, plus the model). Ratio size R/L ~0.55: **medium**. B/L: **medium** (2.0 to 2.6 per phase, capped). Absolute D: **medium-low** (3 tool settings, no stated method). w: **low**.
- Dual-band OSC: use the narrowband profile (60/7 or 35/3) until a source says otherwise. Broadband OSC: use L. Neither has a source with numbers.

## 5. Unverified

- **Moon colour** (B-V 0.92, V-R 0.25) is assumed. The Lane and Irvine 1973 data (ADS 1973AJ....78..267L) exist but I did not extract the values. A 0.1 mag error moves the B/V ratio by 10 %.
- **Dark-sky colours and Bortle V magnitudes** (21.0 and 19.9) are assumptions. The light-polluted colours (B-V 0.75, V-R 0.45) are a guess; real LED and sodium skies differ. The ratio B/L moves from 2.6 to 2.0 between my two colour scenarios.
- **L and G filters** are modelled as Johnson-Cousins B, V and R sums. Real LRGB filter curves, camera QE and airglow lines are not modelled. G = V assumes the G filter is V-like.
- **Single scattering plus an empirical offset.** The model is validated against the SAAO data and ESO's B statement. I did not compare against Noll 2012 or Yoachim 2016 (LSST) numerically. Multiple scattering near the Moon and the back-scatter rise beyond 100 deg come only from the SAAO fit.
- **Geometry:** Moon and target at the same zenith distance (45 deg, with 20 and 60 deg tried). Moon below 30 deg altitude, extinction changes and clouds are not modelled.
- **Source gaps:** the ACP Constraints page, SGPro and Voyager default numbers (image) and all CloudyNights, AstroBin, Reddit and PixInsight numbers were not reachable. The SGL numbers are search snippets, each a single post. Dates are approximate (SGL snippet dates).
- **Sample size:** broadband tool values n=3, narrowband n=3. A median of three is not a distribution.
- **Not tested:** how a 10 to 25 % added-sky budget maps to image quality (gradients, flat-field errors, SNR loss) for an actual LRGB frame. The metric is exposure time, not gradient severity. Gradients scale with the sky brightness variation across the frame, which is steepest at small separation, so small separations still need an extra cap for wide fields.
- The nrStellar numbers (S4, S5) match R10's notes, so R10's secondary quotes are now confirmed from the images.

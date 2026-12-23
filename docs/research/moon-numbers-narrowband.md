# Moon avoidance numbers for narrowband (Ha, SII, OIII): online research

Item it_56ee077d. Read-only research, no repo, bead or PR writes. Guides read: fleet-practices (sec. 4: this is a hand-off copy in `~/fleet/shared`, not stored in Kiro Files), speckit-ledger, beads-guide. Starting point: `/home/sjors/fleet/shared/beads-run/platevault/moon-avoidance-history.md`. Fetched 2026-12-23. Page text is treated as data.

Formula (ours): `required separation = distance / (1 + (days_from_full / width)^2)`. `distance` = degrees at full Moon, `width` = days from full at which it halves.

## Answer first

1. **Very few numbers exist online.** Only about six sources give a degree figure for narrowband. Nothing gives a width except NINA Target Scheduler (7) and nrStellar (3). Reddit, CloudyNights, AstroBin, SGPro and ACP/Voyager forum text yielded no quotable numbers (several pages return HTTP 403, section 6).
2. **Distance at full Moon:** community Ha cluster 35 to 75 degrees (median 40 to 60), OIII 45 to 90 (median 60). The shipped Ha 60 is inside the cluster. Shipped OIII 110 is above every external number.
3. **Width:** physics (Krisciunas-Schaefer, section 3) says the Moon's brightness falls fast with phase (halves by about 2 days from full), so a constant-cost curve fits widths of **1.5 to 3.3 days**, not 7 to 10. R10's 3 days for Ha/SII is supported. Shipped 7 and 10 are too wide (too strict at crescent and quarter).
4. **OIII stricter than Ha: yes, about 1.7 times in distance** (physics: Moon flux per nm at 500.7 nm is 1.1 to 1.8 times that at 656.3 nm; the fit gives 1.66). Both 110/60 (1.83) and R10 60/35 (1.71) already encode about that ratio. Width should be the same for both, not wider for OIII.
5. **Filter bandwidth (owner addition): not significant between 3, 5, 7 and 12 nm** (at most 5 degrees at full Moon, 12 degrees on the steep part at 2 days, under 0.5 day of window). It is significant between narrowband and broadband (15 to 25 degrees, about 1 day). A numeric `bandwidth_nm` field is not needed for the narrowband bands. Section 7 gives the formula if the owner wants it anyway.

## 1. Source table

Phase: "unspecified" means the source gives none. Bandwidth: none of the sources state it unless shown.

| # | Number | Filter | BW | Phase condition | Quote (short) | URL, date | Credibility |
|---|---|---|---|---|---|---|---|
| S1 | distance 60, width 7 (60 at full, 30 at quarter) | "narrowband" (all) | none | full, quarter | "For narrowband imaging you could get away with distance=60 and width=7" | [TS exposure templates](https://raw.githubusercontent.com/tcpalmer/nina-scheduler/main/target-management/exposure-templates.md), fetched live 2026-12-23 | documented tool guidance (author of the plugin) |
| S2 | ACP values called "very conservative" (chart examples 120/14 and 120/4) | broadband | none | n/a | "The values used on the ACP site are very conservative." | same page | documented tool guidance |
| S3 | 35 / 3 narrowband; 90 / 14 broadband | NB, BB | none | n/a | settings shown as an image in the guide (not readable as text) | [nrStellar TS guide](https://nrstellar.com/blogs/articles/target-scheduler-setup-guide), 2025-10-19 | expert post. The numbers come from R10 (secondary), I could not read them. |
| S4 | 60 to 90 degrees "at least" | narrowband | none | unspecified | "For narrow band targets, the recommended distance is at least 60-90 degrees." | [Telescopius forum](https://forum.telescopius.com/t/new-feature-suggestion-search-for-narrow-band-objects/292), 2021-06-03, answer by the developer | documented tool guidance |
| S5 | about 45, Ha "slightly less" | OIII, Ha | none | unspecified (thread title: Moon, no astro darkness) | "approximately 45 degrees or more away from the moon ... when using Oiii (slightly less with Ha)" | [SGL 358025](https://stargazerslounge.com/topic/358025-ha-and-oiii-filters-with-moon-and-no-astrodarkness/), 2020-07-06 (search snippet, page 403) | anecdote (one imager) |
| S6 | 10 degrees | narrowband "any kind" | none | Moon brighter than a quarter | "don't image if moon is less than 10 degrees away ... and brighter than a quarter" | [SGL 304204](https://stargazerslounge.com/topic/304204-when-not-to-image-with-lrgb-sii-oiii-filters/), 2017-12-08 (snippet) | anecdote, likely a floor, not a recommendation |
| S7 | 76 degrees judged fine | NB | none | unspecified | "CCDNavigator ... 76 degrees from the Moon and LRGB imaging is not recommended, although NB will be OK" | [SGL 334189](https://stargazerslounge.com/topic/334189-owl-nebula-advice/), 2019-04-22 (snippet) | tool verdict (CCDNavigator), no threshold given |
| S8 | "at least 60 degrees clearance" | general (not narrowband) | none | bright Moon | "We suggest you give the moon at least 60 degrees clearance." | [iTelescope support](https://support.itelescope.net/support/solutions/articles/143066-what-are-the-effects-of-the-bright-moon-on-my-choice-of-target-), 2018-08-31 (snippet) | documented service guidance, broadband context |
| S9 | no number: OIII worse than Ha | Ha, SII, OIII | none | full | "Ha and SII are possible during full moon ... OIII ... more difficult" | [PixInsight forum 7242](https://pixinsight.com/forum/index.php?threads/narrowband-images-and-full-moon-how-big-is-the-effect.7242/), 2014-09-08 (read in full) | expert post (reasoning, no measurement) |
| S10 | no number: OIII, SII hit harder than Ha | Ha, OIII, SII | none | any | "Narrowband OIII at 501nm and SII at 672nm don't have similar dips" | [SGL 342898](https://stargazerslounge.com/topic/342898-what-to-shoot-when-the-moon-is-out/), 2019-10 (snippet) | anecdote. Ha dip is real (Fraunhofer, section 3) but SII claim is wrong: 672 nm has no deep line, it just lies on a redder, fainter continuum. |
| S11 | no number: "do not image OIII and SII while Moon is Full, or if target is close" | OIII, SII | none | full | quote as shown | [SGL 331713](https://stargazerslounge.com/topic/331713-narrowband-subs/), 2019-03-26 (snippet) | anecdote |
| S12 | no number | Ha | none | full | "If the moon isn't right beside the target you are fine" (10 min subs) | [SGL 160333](https://stargazerslounge.com/topic/160333-ha-imaging-with-the-moon/), 2012-08-31 (snippet) | anecdote |
| S13 | no number: OIII "all but given up" under Moon | OIII 5 nm | 5 nm | moonlit | "I have all but given up OIII imaging in moonlight and I've got a 5nm filter" | [SGL 195753](https://stargazerslounge.com/topic/195753-narrowband-imaging-in-heavy-lp/), 2013-09 (snippet) | anecdote |
| S14 | no number: full Moon sky 17k ADU, OIII drowned | OIII | none | full | "background brightness of 17k ADU, this would drown out almost all of the OIII signal" | [SGL 198173](https://stargazerslounge.com/topic/198173-moon-affecting-narrow-band-imaging/), 2013-11 (snippet) | anecdote, bright-sky site |
| S15 | "about 10 degrees" Horsehead imaged | unspecified | none | unspecified | "Horsehead was probably around 10 Degrees from the moon." | [SGL 231107](https://stargazerslounge.com/topic/231107-quick-quiz/), 2014-12 (snippet) | anecdote, outcome unknown |
| S16 | no number; Lorentzian "narrowband" preset exists | NB | none | n/a | staff: "lorentzian moon avoidance algorithm work on coupling of distance from the moon and moon phases" | [Voyager forum 4265](https://forum.starkeeper.it/t/robotarget-selection-criteria/4265), 2023-01-03 (read) | documented tool (preset values not found) |
| S17 | 3 nm passes about 43 % of what 7 nm passes | 3 vs 7 nm | 3, 7 nm | n/a | "a 3nm filter lets in roughly 43% of the background a 7nm filter does" | [Ontario Telescope blog](https://ontariotelescope.com/blogs/blog/3nm-vs-7nm-narrowband-filters), snippet | vendor, matches 3/7 = 0.43 |
| S18 | sky constant beyond about 50 degrees (I band) | I band | broadband | bright time | "sky brightness is approximately constant for moon distances >~50deg" | [ESO X-shooter conditions](https://www.eso.org/sci/observing/phase2/ObsConditions.XSHOOTER.html), snippet | professional observatory document, I band only |

Not found or not readable: ACP Scheduler constraints page (timeout; formula and "very conservative" come from S1), SGPro (help and forum show no distance-based Moon setting; users schedule by Moon set time), Reddit, CloudyNights, AstroBin (no numeric hits), Astronomy StackExchange 55548 (403; the snippet says the classic formula is "parameterized ... to account for wavelength - e.g. narrowband vs wideband"), AstroManager and the Stellarium plugins (nothing found), AstroPlanner and TheSkyX (nothing found).

## 2. Distribution and mapping to our parameters

Mapping: our `distance` = degrees at full Moon. A source that gives one number with no phase is taken as the full-Moon figure (the conservative reading). Telescopius 60 to 90 is entered as its midpoint 75 with the range kept. S5 "slightly less" for Ha is entered as 35 to 45 (my reading, flagged). S6 is a floor for any Moon above quarter and is entered as 10.

| Band | Entries (degrees at full) | Median | Range | Notes |
|---|---|---|---|---|
| Ha | 35 (S3), 60 (S1), 75 (S4, range 60 to 90), 40 (S5, inferred 35 to 45), 10 (S6, floor) | **40** (60 without the floor and inference) | 10 to 90 | the 60/7 shipped default equals S1 |
| SII | 35 (S3), 60 (S1), 75 (S4) | **60** | 35 to 90 | no SII-specific number anywhere. Treat as Ha, slightly stricter (redder continuum, physics 0.95 of Ha). |
| OIII | 45 (S5), 60 (S1), 75 (S4) | **60** | 45 to 90 | S1 and S3 give one number for all narrowband, so OIII is not separated there |
| Width (days) | 7 (S1), 3 (S3), 14 broadband (S2, S3) | 5 | 3 to 7 | only two narrowband data points. Physics: 1.5 to 3.3 |

Counts are small (3 to 5 per band), so the median carries little weight. One implication: S1 and S3 treat all narrowband bands alike, while S5, S9 to S11 say OIII needs more. Our shipped differentiated OIII is in line with the qualitative community view.

## 3. Physics cross-check (Krisciunas and Schaefer 1991)

Method (script was in a scratch dir, now deleted; reproducible from this text). V-band scattered moonlight from K&S91: `B = [10^5.36 (1.06 + cos^2 rho) + 10^(6.15 - rho/40)] x I* x 10^(-0.4 k X(Zm)) x (1 - 10^(-0.4 k X(Z)))`, with `I* = 10^(-0.4 (3.84 + 0.026 |alpha| + 4e-9 alpha^4))`, alpha = phase angle = 12.19 degrees x days from full. Moon altitude 45, target altitude 50, k = 0.14. Wavelength step (my assumption, not K&S91, which is V only): Rayleigh term scaled by (551/lambda)^4, Mie term by (551/lambda)^1.3, a 5772 K solar spectrum, lunar albedo proportional to lambda^0.9 (reddening), extinction k 0.20 / 0.14 / 0.09 / 0.085 at 500.7 / 551 / 656.3 / 672.4 nm, and the Ha Fraunhofer line (0.4 nm equivalent width) removed from the Ha window. Noll et al. 2012 and Jones et al. 2013 (read: arXiv 1310.7030) replace K&S91 with a spectroscopic version and state about 20 % accuracy over the optical. Not run here: their code. Rig: 100 mm f/5, 1.55"/px, QE 0.8, filter T 0.9, 300 s subs, read noise 1.5 e, dark-sky continuum flat per nm.

**Moon sky brightness (V, mag per arcsec^2, Moon contribution only; dark sky is about 21.9):**

| Days from full | 15 deg | 30 | 60 | 90 | 120 |
|---|---|---|---|---|---|
| 0 | 17.35 | 17.85 | 18.56 | 18.91 | 18.71 |
| 3.7 | 18.54 | 19.03 | 19.75 | 20.09 | 19.89 |
| 7.4 | 19.96 | 20.46 | 21.17 | 21.52 | 21.32 |
| 11.1 | 22.21 | 22.70 | 23.42 | 23.77 | 23.56 |
| 14.8 | 26.23 | 26.73 | 27.45 | 27.79 | 27.59 |

At full Moon the sky is 79 times dark at 10 degrees, 29 times at 45, 16 times at 90 (the Rayleigh floor). The brightness halves within about 2 days of full (opposition effect plus phase).

**Moon flux per nm relative to V, full Moon:** OIII 500.7 nm 0.99 / 1.06 / 1.12 / 1.15 at rho 10 / 30 / 60 / 90 degrees; Ha 0.89 / 0.79 / 0.69 / 0.66; SII 0.87 / 0.76 / 0.65 / 0.61. OIII over Ha: 1.11 at 10, 1.34 at 30, 1.62 at 60, 1.75 at 90 degrees. The blue-green is stronger because of the Rayleigh share, which grows with separation.

**Narrowband versus unfiltered (moon photons passing the filter at rho 60, full):** Ha 3 / 5 / 7 nm pass 1/144, 1/86, 1/62 of the 300 nm (L) amount and 1/42, 1/25, 1/18 of V (88 nm). SII is 1/153, 1/92, 1/66 of L. OIII is 1/89, 1/54, 1/38 of L. This is the "rejection scales with bandwidth" effect (S17).

**But the bandwidth does not change the Moon penalty much.** Dark sky and light pollution scale with bandwidth too, so the ratio Moon to background barely changes. A narrow filter helps only because it is closer to read-noise-limited and because the nebula line passes in full. Integration-time multiplier versus a moonless sky at rho 60, full Moon (time needed for the same SNR):

| Sky (V) | Ha 3 / 5 / 7 / 12 nm | OIII 3 / 5 / 7 / 12 nm | L 300 nm |
|---|---|---|---|
| 21.9 (dark) | 7.3 / 9.5 / 10.8 / 12.5 | 12.8 / 15.9 / 17.7 / 20.2 | 22.5 |
| 20.4 | 3.6 / 4.0 / 4.2 / 4.4 | 5.8 / 6.3 / 6.5 / 6.7 | 6.4 |
| 19.0 | 1.84 / 1.92 / 1.95 / 1.99 | 2.57 / 2.61 / 2.63 / 2.65 | 2.5 |

So a Moon at 60 degrees from full costs Ha 3.6 to 7 times the time on a dark to suburban sky, OIII 6 to 13 times. Community practice (S5 to S7) accepts a multiplier of about 3 to 7. At a moderately polluted sky (19.0) OIII and L are equal: the narrow OIII filter gives no relief over unfiltered, because the background there is already moon plus light pollution continuum in my flat-continuum assumption. This is a limit of the model (real light pollution is partly line emission that the filter rejects), so read the 19.0 rows as optimistic for the Moon.

**Separation needed for a time multiplier of 3** (the penalty most of the community seems to accept; the multiplier is a policy choice, not physics). 3 nm unless stated:

| Sky | Line | 0 d | 2 d | 3.7 d | 5 d | 7.4 d | Lorentzian fit (d / w, rmse) |
|---|---|---|---|---|---|---|---|
| 19.0 | Ha | 28 | 12.5 | 1 | 0 | 0 | 28 / 1.5, 1.6 |
| 19.0 | SII | 31 | 22 | 4 | 0 | 0 | 32 / 1.5, 1.6 |
| 19.0 | OIII | 46 | 33 | 6 | 0 | 0 | 48 / 1.5, 2.2 |
| 20.4 | Ha | 76 | 46 | 28.5 | 17.5 | 0 | 73 to 76 / 2.5, 4.4 |
| 20.4 | OIII | none (above 180) | 90 | 48 | 29 | 0.5 | no fit (saturates) |
| 21.9 | Ha | none | none | 63 | 45 | 18 | no fit, w 3.25 at best (rmse 21) |

Reading: at T = 3, Ha 3 nm needs 28 (sky 19) to 76 (sky 20.4) degrees at full and about 1.5 to 2.5 days of width. OIII over Ha is 1.66 times at sky 19 (46/28). At a dark site, a multiplier of 3 cannot be met at full Moon at any separation (Rayleigh floor, 16 times dark at 90 degrees): the planner would have to drop the filter entirely at full Moon.

**Implied cost of the candidate curves** (3 nm, sky 21.9 / 20.4 / 19.0; multiplier at full, at 7.4 d):

| Candidate | Full | Quarter (7.4 d) |
|---|---|---|
| Ha 60/7 | 7.3 / 3.6 / 1.8 | 2.3 / 1.5 / 1.2 |
| Ha 35/3 | 12.9 / 5.9 / 2.6 | 4.4 / 2.4 / 1.4 |
| OIII 110/10 | 10.6 / 4.9 / 2.3 | 1.9 / 1.4 / 1.1 |
| OIII 60/7 | 12.8 / 5.8 / 2.6 | 3.0 / 1.8 / 1.3 |

A good curve has about the same multiplier along it. 60/7 allows 7.3 at full but only 2.3 at quarter: too strict at quarter and crescent. 35/3 is flatter (12.9 to 4.4 on a dark sky, 2.6 to 1.4 at sky 19) and so closer to constant-cost in shape, but is loose at full Moon. OIII 110/10 and Ha 60/7 are the same cost at full within about 1.5 times (10.6 versus 7.3), so the 110 is the same strictness as the Ha 60 once the OIII physics is applied, which is a point in its favour. OIII 60/7 costs 12.8 at full (the worst), supporting a larger OIII distance.

**Is the Lorentzian a fair approximation?** For the part of the curve that matters (0 to about 7 days from full) with a fitted width of 1.5 to 3, rmse is 1.6 to 4.4 degrees when the curve is defined (T = 3, sky 19 to 20.4 for Ha and SII). It fails in three places:
1. **Saturation at full Moon.** At dark sites the Rayleigh halo makes the full-Moon cost large at any separation: no Lorentzian value in [0, 180] reproduces "no safe separation". Rmse jumps to 30 to 45 degrees. Needs an explicit "avoid the band" threshold (for example a Moon-up cut at illumination above a limit), or the model must allow distance 180.
2. **The crescent tail.** Physics goes to zero beyond about 7 to 9 days (Moon 2 to 6 magnitudes below the dark sky). The Lorentzian keeps a positive floor, for example 11 degrees (Ha 60/7) and 34.6 degrees (OIII 110/10) at new Moon. Our spec 063 knows this (history file B6). It is harmless for Ha and SII, noticeable for OIII at 110/10: a new-Moon exclusion of 35 degrees has no physical basis.
3. **Moon altitude.** The K&S91 value does not include altitude; below about 5 to 10 degrees altitude the contribution collapses (S1's relaxation). We handle that separately (Moon below the floor allows all).

## 4. Recommendation (distance at full Moon in degrees / width in days)

Basis: community median and range (section 2), physics fit at multiplier 2 to 3 on a Bortle 4 to 6 sky (section 3). The multiplier 3 policy is mine, not the owner's.

| Band | Low (permissive) | Default | High (strict) | Confidence | Why |
|---|---|---|---|---|---|
| Ha | 30 / 2.5 | **50 / 4** | 75 / 6 | low to medium | community 35 to 75, physics 28 to 76 at T = 3, width 1.5 to 2.5 physics vs 3 to 7 community |
| SII | 30 / 2.5 | **55 / 4** | 80 / 6 | low | no sources; physics 1.1 times Ha (redder continuum, weaker Moon) |
| OIII | 50 / 3 | **80 / 4** | 110 / 7 | low to medium | physics 1.66 times Ha; community 45 to 90 (median 60) is lower than physics, because most posts do not say how much loss they accept |

**Should OIII be stricter than Ha?** Yes. The Moon flux per nm at 500.7 nm is 1.1 times Ha at 10 degrees and 1.75 times at 90 degrees (Rayleigh share grows with separation), and the full-Moon cost at rho 60 is 1.4 to 1.75 times (table in section 3). The fitted ratio is 1.66 and the community text (S5, S9, S10, S11, S13, S14) is consistent. OIII does not need a wider width: where both fits are defined (T = 3, sky 19.0: 1.5 versus 1.5; T = 3, sky 20.4: 2.25 versus 2.5) the widths agree within 0.25 day. At T = 2, sky 19.0 the OIII fit saturates (176 degrees, width 1.0), so the width is undetermined there. SII is about 1.1 times Ha, not between Ha and OIII.

## 5. What the candidates have going for them

| Candidate | Distance evidence | Width evidence | Verdict |
|---|---|---|---|
| Ha, SII 60/7 (shipped) | 60 = S1; within S4 (60 to 90); above S3 35 and S5 about 40; physics 28 to 76 | 7 = S1; physics 1.5 to 3.3 | **distance supported, width 2 to 4 times too wide.** Too strict at quarter and crescent. |
| Ha, SII 35/3 (R10) | 35 = S3; low end of S1, S4, S5 | 3 = S3; matches physics 1.5 to 3.3 | **width supported; distance on the permissive side** (a 12.9 times time cost at full on a dark sky). |
| OIII 110/10 (shipped) | above every external number (45 to 90); physics 1.7 times Ha 50 to 60 gives 85 to 100 | 10 not supported (physics 1.5 to 4.5) | **distance plausible only at the strict end; width not supported; the 35 degrees floor at new Moon is not physical.** |
| OIII 60/7 (R10) | equals the community median 60 and S1 | 7 same as Ha shipped | **distance matches the community; ignores that OIII is stricter than Ha** (costs 12.8 at full vs Ha 7.3). |

None is fully supported. The best-supported combination is Ha/SII distance 50 to 60 with width about 3 to 4, and OIII distance 80 to 90 with the same width. That is a mix of the shipped distance and the R10 width.

## 6. Unverified

1. Physics wavelength step (Rayleigh and Mie scaling, albedo slope, extinction coefficients, flat dark-sky continuum, a rig of my choosing) is my assumption; K&S91 itself is V band only and fitted to 33 Mauna Kea points (8 to 23 percent error away from full Moon, per Jones et al. 2013). Absolute multipliers are indicative (factor of 2). The ratios (OIII to Ha 1.7; 3 to 12 nm small) are more robust.
2. The nrStellar numbers (35/3, 90/14) are taken from R10; I could not read the screenshot in the guide.
3. Stargazers Lounge, ACP, SGPro, Voyager and AstroBin pages: several returned HTTP 403 or timed out. SGL quotes come from search snippets with their listed dates; thread context (phase, filter bandwidth, site) was not readable.
4. Voyager's "Lorentzian narrowband" and "broadband" presets exist (S16) but their distance and width values were not found. ACP's defaults were not read.
5. No source gives phase for its distance, so the full-Moon mapping is a reading, not a fact.
6. Multiplier policy (3) is mine. The owner or the community picks the acceptable loss. The recommendation table moves directly with it (T = 2 gives Ha about 52 / 2.25 at sky 19; T = 3 gives 28 / 1.5).
7. Astronomy.com "Tips for imaging during a Full Moon" (Rayleigh blueing) was seen only as a snippet.

## 7. Filter bandwidth as a model input (owner addition)

**How much does it matter?** Fixed multiplier T = 3, Ha, separation in degrees by days from full:

| Sky | Filter | 0 d | 2 d | 3.7 d | 5 d | 7.4 d |
|---|---|---|---|---|---|---|
| 19.0 | 3 nm | 28 | 12.5 | 1 | 0 | 0 |
| 19.0 | 5 nm | 30.5 | 14.5 | 3 | 0 | 0 |
| 19.0 | 7 nm | 31.5 | 15.5 | 3.5 | 0 | 0 |
| 19.0 | 12 nm | 33 | 16.5 | 4.5 | 0 | 0 |
| 19.0 | L 300 nm | 45.5 | 22.5 | 8 | 0 | 0 |
| 20.4 | 3 nm | 75.5 | 46 | 28.5 | 17.5 | 0 |
| 20.4 | 5 nm | none | 52 | 33.5 | 21 | 0 |
| 20.4 | 7 nm | none | 55 | 35.5 | 23 | 1.5 |
| 20.4 | 12 nm | none | 58 | 37.5 | 25 | 3 |
| 20.4 | L 300 nm | none | none | 55 | 36 | 7.5 |

OIII behaves the same (3 to 12 nm: 46.5 to 49.5 at full, sky 19; 48 to 57.5 at 3.7 days, sky 20.4).

| Comparison | Change in required separation | Change in usable window | Significant (more than 10 degrees or more than 1 day)? |
|---|---|---|---|
| 3 to 7 nm | 3.5 degrees at full (sky 19), 7 degrees at 3.7 d (sky 20.4) | under 0.3 day | No |
| 3 to 12 nm | 5 degrees at full (sky 19), 12 degrees at 2 d (sky 20.4), 9 degrees at 3.7 d | under 0.5 day | Borderline only where the curve is steep. In practice no. |
| 7 nm to L 300 nm | 14 degrees at full (sky 19), 19 degrees at 3.7 d (sky 20.4) | about 1 day (at 7.4 d the separation needed is 7.5 versus 1.5 degrees; at 3.7 d it is 55 versus 35.5 degrees at sky 20.4) | **Yes** |
| Time multiplier at rho 60, full | Ha 3 to 12 nm: 7.3 to 12.5 at sky 21.9, 3.6 to 4.4 at 20.4, 1.84 to 1.99 at 19.0 | n/a | only at a dark site (1.7 times from 3 to 12 nm) |

**So:** the narrowband versus broadband class matters (roughly 15 to 20 degrees and 1 day). Within 3 to 12 nm the bandwidth is a second-order effect, smaller than the uncertainty on the numbers (sections 3 and 6) and smaller than the spread between community sources (35 to 75). **Recommendation: do not add a numeric bandwidth to the core model.** Keep a per-band class (narrowband bands Ha, SII, OIII get the narrowband curve, L, R, G, B the broadband curve) and let the user tune distance and width directly, as today.

**If the owner still wants it (optional, low priority):**
- **Scaling rule** (fit on Ha and OIII, T = 2 to 3, sky 19): `distance(bw) = distance_at_7nm x (1 + 0.10 x ln(bw / 7))`, `width(bw) = width_at_7nm x (1 + 0.05 x ln(bw / 7))`. Fit error: at most 2 degrees on distance and 0.25 day on width across 3, 5, 7, 12 nm at sky 19 (fitted distances 28/31/31/33 for 3/5/7/12 nm against 28.4/30.0/31/32.7 predicted from base 31; fitted widths 1.5/1.5/1.75/1.75). Weaker fit at sky 20.4, where saturation makes the fitted distance jump (76 versus 177 degrees): the rule is not valid there, and the error is then up to 100 degrees on the fitted distance (it is a saturation artefact, not the rule).
- **Range:** 2 to 15 nm only. Do not extend to broadband (the effect is 15 to 20 degrees, ten times the rule's slope); use the class switch for that.
- **Where it lives:** a `bandwidthNm` field (number, optional) on the filter record in the equipment model (next to name and band), with a library default per band of 7 nm for Ha, SII, OIII, and none for L, R, G, B. A central wavelength is useful only for the OIII versus Ha ratio (500.7, 656.3, 672.4 nm are fixed by the line, so derive from the band, not a separate field).
- **Validation:** 1 to 50 nm, number or null; null for broadband bands.
- **Planner and mock read:** the planner computes the effective curve as `curve(band)` then applies the rule above when `bandwidthNm` is set. The mock reads the same field and shows the effective distance and width next to the editable curve. The curve stays user-overridable.
- **Not recommended** because the effect is small, the fit rests on assumptions (section 6) and a new setting costs a registry key, a validation range and a migration for under 5 degrees of effect.

**How tools handle it:**
- **NINA Target Scheduler:** per exposure template, two numbers (Classic Separation 0 to 180, Classic Width integer 1 to 14); no bandwidth (S1 doc).
- **ACP:** the same formula with distance and width, per observation (page not readable, taken from S1).
- **Voyager RoboTarget:** a selectable Lorentzian "narrowband" or broadband algorithm (S16), so a class switch, not a bandwidth number.
- **Telescopius:** a filter "too close to the Moon" with 60 to 90 degrees for narrowband (S4), again a class.
- **Lightbucket Astro Planner** uses bandwidth in nm (prompted on NINA profile import), but only to estimate sub-exposure length (narrower filters suppress sky), not for Moon avoidance ([repo README](https://github.com/LightbucketAstro/lightbucket-astro-planner)).
- **Stack Exchange note** (snippet) says the classic formula is "parameterized ... to account for wavelength - e.g. narrowband vs wideband", which is the class view. No tool found uses a bandwidth number for Moon separation.

## 8. What I did not do

No Reddit, CloudyNights or AstroBin numbers (no text reachable); no live NINA source or GitHub issue read beyond the docs page; no run of the Noll/Jones code; no check of `skymath` or the repo (read-only, out of scope).

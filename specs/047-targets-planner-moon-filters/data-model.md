# Data Model: Targets Planner — Track A (spec 047)

**Scope**: one persisted settings key (spec-018 store) + non-persisted
frontend-derived shapes. No new tables, no SQL migration (the spec-018
`settings` table is a generic key/value store; adding a key is a
registry/descriptor change only). Per ADR-0001, all astronomy values are
UI-derived decorations and MUST NOT be persisted or audited.

## Persisted state

> **Amended 2026-12-10 (D-W175)**: this value moves to the `moon` column of
> `library_plan_criteria`, seeded band by band from the catalog's workflow settings (`moonAvoidance`)
> or the defaults below; the per-user `plannerMoonAvoidance` key is not read. A Project's
> `project_plan_criteria_override.moon` holds only the bands it overrides, each a whole
> `{distanceDeg, widthDays}` curve; a band left out inherits the library's curve. The key below
> is history. Shape and IPC: [`plan-criteria-ipc.md`](../063-clean-rebuild-contract/contracts/plan-criteria-ipc.md) (FROZEN v4).

### Settings key: `plannerMoonAvoidance` (spec-018 settings store) — superseded by D-W175

One structured JSON value (precedent: the `PatternsByType` structured key).

```jsonc
{
  "L":    { "distanceDeg": 100, "widthDays": 14 },
  "R":    { "distanceDeg": 60,  "widthDays": 10 },
  "G":    { "distanceDeg": 100, "widthDays": 14 },
  "B":    { "distanceDeg": 160, "widthDays": 16 },
  "Ha":   { "distanceDeg": 50,  "widthDays": 4 },
  "SII":  { "distanceDeg": 55,  "widthDays": 4 },
  "OIII": { "distanceDeg": 80,  "widthDays": 4 }
}
```

| Property | Value |
| --- | --- |
| Key | `plannerMoonAvoidance` |
| Value shape | object with **exactly** the seven band keys `L,R,G,B,Ha,SII,OIII`; each value `{ distanceDeg: number, widthDays: number }` |
| Validation | `distanceDeg ∈ [0, 180]`; `widthDays ∈ [0.5, 30]`; unknown/missing band keys or extra properties → `value.invalid` |
| Default | [Default table](#default-table) (R 60/10 · G 100/14 · L 100/14 · B 160/16 · Ha 50/4 · SII 55/4 · OIII 80/4) |
| `noisy` | false (explicit user edits; audited normally) |
| `overridable` (per-source) | false |
| Reset | included in `settings.restore-defaults` (whole key restored atomically) |

Backend changes (all within the existing spec-018 machinery):

- `crates/app/settings/src/descriptors.rs`: new `Descriptor` +
  `ValidationRule::MoonAvoidanceBands` (structured-object rule, modelled on
  `PatternsByType`).
- `SettingsState` (contracts core DTO): new field
  `planner_moon_avoidance` / `plannerMoonAvoidance` with serde default =
  shipped table (old persisted states hydrate cleanly — no migration).
- Default-value + hydration arms in `crates/app/settings/src/lib.rs`
  (`default_value_for_key`, `apply_value_to_state`), covered by the existing
  `descriptor_keys_match_state_defaults` test.

### Default table

Amended 2026-12-23 (owner ruling "ship what the physics and we support"). This table is the spec copy. The code
copy is the typed registry entry (bead lliwo), and the golden test (bead cxfqb) pins the two together.
Other places that repeat numbers (047 spec FR-010, spec 063 `plan-criteria-ipc.md`, spec 072 PLAN-FR-02,
D-W181) are pointers to this table; if one differs, this table wins.

These curves apply only where a curve override is on, per band or per filter (FR-030); the physical model (FR-022) does not read them. Each band has a `curve_override` flag (default off, stored with its curve in the library criteria, spec 063 FR-044) and each filter record has one (default off, spec 072 PLAN-EQ-FR-01).

| Band | Distance at full Moon (°) | Width (days) |
| --- | --- | --- |
| R | 60 | 10 |
| G | 100 | 14 |
| L | 100 | 14 |
| B | 160 | 16 |
| Ha | 50 | 4 |
| SII | 55 | 4 |
| OIII | 80 | 4 |

Researched defaults, tunable, low to medium confidence. Narrowband: low to medium for Ha and OIII,
low for SII. Broadband: ratio direction R < G = L < B high, absolute distance medium-low, width low.
Sources: `docs/research/moon-numbers-broadband.md` and `docs/research/moon-numbers-narrowband.md`
(section 4 tables; section 5 and 6 list what is unverified). Order R < G = L < B satisfies Q21
(2026-07-14). The numbers are physics fits and community settings, not a measurement of any rig.

Formula, unchanged: `required = distance / (1 + (days_from_full / width)^2)`, `days_from_full`
clamped at 0, a sample viable when separation >= required (FR-009).
[`docs/research/r10-moon-model.md`](../../docs/research/r10-moon-model.md) remains the derivation.

**Golden table.** Required separation in degrees, each cell computed by the formula and rounded to
2 decimals. Check by hand, for example Ha at 3.7 d: `(3.7/4)^2 = 0.855625`, `50 / 1.855625 = 26.95`;
B at 14.77 d: `(14.77/16)^2 = 0.852132`, `160 / 1.852132 = 86.39`. A test pins every cell to
±0.01; a test that compares the code with itself does not count.

| Days from full | R | G | L | B | Ha | SII | OIII |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 0 | 60.00 | 100.00 | 100.00 | 160.00 | 50.00 | 55.00 | 80.00 |
| 3.7 | 52.78 | 93.47 | 93.47 | 151.88 | 26.95 | 29.64 | 43.11 |
| 7.4 | 38.77 | 78.16 | 78.16 | 131.81 | 11.31 | 12.44 | 18.09 |
| 11.1 | 26.88 | 61.40 | 61.40 | 108.01 | 5.75 | 6.32 | 9.19 |
| 14.77 | 18.86 | 47.33 | 47.33 | 86.39 | 3.42 | 3.76 | 5.47 |

**Crab acceptance case.** The Crab Nebula 12° from a full Moon (age 0) fails every band (all
required values at age 0 exceed 12°). With 12° it passes Ha from 7.12 d from full, SII from
7.57 d, OIII from 9.52 d (`width * sqrt(distance/12 - 1)`). R, G, L and B would need 20.0, 37.9,
37.9 and 56.2 d, so they never pass within one lunation (14.77 d).

**Filter to band (curve override).** A filter has no class (FR-010a, D-W183). Where a curve override applies to a filter (FR-030), it uses
the curve of each band derived from its passbands (FR-010c), the strictest when it maps to several: a passband containing 656.3 nm is Ha,
671.6 or 673.1 nm is SII, 495.9 or 500.7 nm is OIII, and the L, R, G and B windows are those bands. A
filter whose passbands map to no band (Hβ, ArIII) has no curve and shows no pill. The earlier rule
that a class picks the L or Ha curve for such a filter is gone. Why a class cannot stand in for
passbands: against a Ha 7 nm profile, a duo-band 7 nm filter costs 1.10 to 1.78 times as much, an
L-eNhance-type tri-band 1.22 to 2.69 times, and a single Hβ, OIII or HeII line 1.3 to 3.7 times, over
twelve Moon geometries ([`docs/research/moon-penalty-sources.md`](../../docs/research/moon-penalty-sources.md); model estimates, unverified).

### Persisted by D-W183

- `passbands` on each filter record in the library `filters` table (`TEXT NOT NULL`, a JSON array of
  `{ centreNm, fwhmNm }`), migrated from the legacy `bands` (FR-010c). Specs 072 PLAN-EQ-FR-01.
- The Moon penalty settings of FR-026 in the library's plan criteria and, per field, in a Project's
  override (spec 063 FR-044b).

### Explicitly NOT persisted

- The exposure multiplier, the per-sample strip, the Moon yield and the low-confidence flags: derived
  per read from the passbands, the site and the Moon (ADR-0001).

- Moon phase/illumination/position, lunar separations, viability pills,
  derived recommendation, opposition dates — recomputed per observing night
  (ADR-0001 revisit-trigger applies if that ever changes).
- The usable-altitude threshold stays in localStorage untouched (FR-016;
  Track B promotes it to settings).
- The observing night itself (pure function of the system clock).

## Filter passbands

Spec: FR-010a to FR-010d. Stored on the filter record as `passbands`, a JSON array of
`{ centreNm, fwhmNm }` with 1 to 8 entries, and no class column. The seven-band `bands` field is
derived from it (FR-010c) and stays the interface of the Targets Filters strip and the curve override.

**Named passbands** (top hats; `verified` is false for every row because no maker publishes edges
for them, so they are conventions):

| Constant | Display name | Centre (nm) | FWHM (nm) | Edges (nm) |
| --- | --- | --- | --- | --- |
| `L` | L | 550 | 300 | 400 to 700 |
| `R` | R | 645 | 110 | 590 to 700 |
| `G` | G | 545 | 90 | 500 to 590 |
| `B` | B | 450 | 100 | 400 to 500 |
| `HA` | Ha | 656.3 | 7 | 652.8 to 659.8 |
| `SII` | SII | 672.4 | 7 | 668.9 to 675.9 |
| `OIII` | OIII | 500.7 | 7 | 497.2 to 504.2 |

**Standard lines** (centre, nm): HeII 468.6, Hβ 486.1, OIII 495.9 and 500.7, Na D 589.3, OI 630.0,
NII 654.8 and 658.4, Hα 656.3, SII 671.6, 672.4 (doublet centre) and 673.1, ArIII 713.6.
**Standard widths** (FWHM, nm): 3, 4, 5, 6, 7, 8.5, 10, 12, 15, 18, 24, 35. A line at a width is one
passband whose display name is the line and the width, for example "Ha 7 nm".

**Standard filters.** Each is `{ id, name, passbands, aliases, verified }`. `verified` follows the
datasheet research: true only for a width read on the maker's page and a centre at or better than
nominal.

| Constant | Passbands (centre / FWHM, nm) | `verified` | Source |
| --- | --- | --- | --- |
| `L_EXTREME` | Ha 656.3 / 7, OIII 500.7 / 7 | true | First Light Optics spec: "FWHM O3 7nm + Ha 7nm" |
| `L_ULTIMATE` | Ha 656.3 / 3, OIII 500.7 / 3 | false | retailer page (David Astro) |
| `L_ENHANCE` | Ha 656.3 / 10, OIII 500.7 / 24, Hβ 486.1 / 24 | false | retailer page (OPT). The Hβ and OIII bands overlap and merge |
| `ALP_T_5` (ALP-T) | Ha 656.3 / 5, OIII 500.7 / 5 | false | retailer page (David Astro) |
| `ALP_T_3` (ALP-T) | Ha 656.3 / 3, OIII 500.7 / 3 | true | First Light Optics: "FWHM half-bandwidth designed at 3 nm" |
| `DUO_BAND` | Ha 656.3 / 15, OIII 500.7 / 35 | true | ZWO page: "HA (15nm) OIII (35nm)" |
| `TRIAD` (OPT Triad Ultra) | Hβ 486.1 / 5, OIII 500.7 / 4, Ha 656.3 / 4, SII 672.4 / 4 | false | one review (Astrobackyard) |

No constant ships for Optolong L-Pro, a 7 nm ALP-T (no such product was found), Baader UHC-S, STC
Multispectra and the Baader Neodymium notch: no widths or edges are published. Askar Ultra E1
(Ha 656.6 / 3.7, OIII 500.7 / 4.0, verified) and the other products of the datasheet research enter
the registry as data in later changes; this spec fixes the shape, not the catalogue. The Astronomik
UHC and CLS have a red long-pass edge, which the passband top hat cannot hold; they are not
constants until the model has an upper edge from the sensor (open point in the PR).

**Names.** "ALP-T" in the spec (FR-010b(d)) means both constants, `ALP_T_5` and `ALP_T_3`; the name "Triad" in
earlier text is the OPT Triad Ultra.

**Aliases.** The names and aliases of the seven named passbands come from the built-in filters of spec 072
PLAN-EQ-FR-04a (PRs #2727 and #2730); this table attaches passbands to them. `aliases` on the other standard
filters holds the FITS FILTER spellings that pre-select a constant. It replaces the regex guess of the
unknown-filter dialog.

## Moon exposure penalty registry

Spec: FR-022 to FR-033. One typed block in the registry module, exported to TypeScript through the
bindings. The values below are defaults; every row marked "setting" has a Settings field (FR-026).
This table is the only place the defaults are stated. Other specs and the UI legend cite it and read
the values from the registry (ADR 0012); if one differs, this table wins. The unset-site class is
the `assumedBortleClass` setting of PR #2758 (default 5), not a row here.

| Name | Default | Range | Setting |
| --- | --- | --- | --- |
| `ramp_amber_x` | 1.5 | above 1, below the red stop | yes |
| `ramp_red_x` | 3 | above the amber stop, below the not-possible limit | yes |
| `not_possible_x` | 10 | above the red stop, up to 100 | yes |
| `not_possible_separation_deg` | 5 | 0 to 30 | yes |
| `usable_limit_x` | the red stop | up to the not-possible limit | yes |
| `low_confidence_separation_deg` | 30 | 0 to 60 | yes |
| `low_confidence_moon_altitude_deg` | 10 | 0 to 30 | yes |
| `sample_interval_min` | 10 | 1 to 60 | yes |
| `opposition_surge` | off | on or off | yes |
| `integration_step_nm` | 5 | fixed | no |
| `night_grade_share` | 75 % | fixed | no |
| `colour_blind_delta_e` | 10 | fixed | no |
| `curve_mode_scope` | `band_and_filter` | fixed: the curve override is per band and per filter, never a global switch (owner Q10, 2026-12-24, FR-030) | no |
| `bayer_response` | R 610 nm σ 50, G 535 nm σ 40, B 465 nm σ 35 (Gaussian proxies, `unverified`); pixel shares 1 : 2 : 1 | the built-in default; a measured per-camera response overrides it (FR-035, `camera-response.md`) | no |

The model constants live in `skymath` and the registry, with the source named next to each:

- Krisciunas and Schaefer 1991 (PASP 103, 1033): `I*(α) = 10^(-0.4 (3.84 + 0.026 |α| + 4e-9 α^4))`,
  `f(ρ) = 10^5.36 (1.06 + cos² ρ) + 10^(6.15 - ρ / 40)`, `X(Z) = (1 - 0.96 sin² Z)^-0.5`, `k` 0.135,
  `α = 12.19° x days from full`.
- Spectral shape (assumptions, tracked by `astro_plan-x39a3.2`): Rayleigh exponent 4.05 and Mie
  exponent 1.4 relative to 551 nm, a 5772 K solar photon spectrum, lunar albedo exponent
  `0.90 + 0.30 min(α, 90°) / 90°`, Moon-path extinction `k(λ)` of 0.238 at 440, 0.160 at 500.7,
  0.135 at 551, 0.093 at 641, 0.082 at 656.3 and 0.070 at 672.4 nm, Fraunhofer equivalent widths
  Ha 0.34, Hβ 0.29, Na D1 0.056 and D2 0.075 nm (all but Ha from memory, unverified).
- Dark sky: ESO SkyCalc continuum (Paranal, new Moon, solar flux 130) of 167 at 600, 149 at 656
  and 672, 160 at 713 (ph/s/m²/µm/arcsec², at V 21.55), and airglow lines in the passband added
  as flux, all scaled by `10^(-0.4 (SQM - 21.55))`. The OH cluster at 655.36 nm and the neighbours
  at 653.30, 654.40, 656.28, 656.88 and 657.72 nm put 46 % of the sky photons of a 3 nm Ha window
  in lines (37 % at 7 nm). The OIII dark sky is 0.57 of V and is unconfirmed.
- Sources and the checks behind each number: [`docs/research/moon-penalty-sources.md`](../../docs/research/moon-penalty-sources.md).

**Golden rows** (sky-limited `M`, opposition surge off, Moon and Target both at 45° altitude,
tolerance ±15 % on the first release). The rows are the corrected values of the band-scaling
validation (`band-scaling-validation.md`, section 6 model; the section 7 table gives the
30° and 60° rows), without read noise, so they match FR-022, which defines `M` as
sky-limited. The Crab rows (12°) are recomputed from the same section 6 formulas, surge off. They are regenerated from the skymath release before a
test pins them at a tighter tolerance. The OIII row is `unverified` (the OIII dark sky at 0.57 of V
is unconfirmed) and no test pins it.

| Case | `M` at SQM 21.0 | `M` at SQM 19.9 | Ramp at 21.0 / 19.9 |
| --- | --- | --- | --- |
| Crab, 12° from a full Moon, Ha 7 nm | 25.87 | 10.03 | Not possible / Not possible (10.03 is at the 10x limit) |
| Crab, 12°, Ha 7 nm, Moon 3.7 d from full | 9.32 | 4.02 | red / red |
| Crab, 12°, Ha 7 nm, Moon 7.4 d from full | 3.25 | 1.82 | red / amber |
| Ha 7 nm, 30° from the Moon, 3.7 d from full | 5.26 | not generated | red / not generated |
| Ha 3 nm, 30° from the Moon, 3.7 d from full | not generated | 2.23 | not generated / amber |
| Ha 12 nm, 60° from the Moon, 7.4 d from full | 1.57 | not generated | amber / not generated |
| Crab, 12°, OIII 7 nm, full Moon | 64.69 `unverified` | 24.12 `unverified` | Not possible / Not possible, `unverified` |

The ramp states follow the default stops (1.5x amber, 3x red, 10x hard stop). "Not generated"
means the validation report has no value for that cell; a test does not pin it until the skymath
release produces one.

**Colour and contrast.** The tokens of FR-025 are defined in every theme file. The first proposal's
Okabe-Ito class colours were measured in two themes (`platevault-dark`, `platevault-light`) and are
superseded: the ramp anchors are measured again, at 3:1 against the background in all shipped
themes and under protan, deutan and tritan simulation (Machado 2009), as an implementation task.

## Derived (frontend-only) shapes

### `ObservingNight`

Produced once per night by `features/targets/astro/observing-night.ts` +
`moon-state.ts`; memo key `nightKey`.

| Field | Type | Notes |
| --- | --- | --- |
| `nightKey` | `string` | local calendar date of the anchoring midnight (e.g. `2026-07-05`) |
| `midnight` | `Date` | the upcoming/in-progress local midnight instant (evaluation time) |
| `phaseName` | 8-phase enum | `new · waxing-crescent · first-quarter · waxing-gibbous · full · waning-gibbous · last-quarter · waning-crescent` (i18n-rendered) |
| `waxing` | `boolean` | phase angle < 180° |
| `illuminationFrac` | `number 0..1` | `Illumination(Body.Moon).phase_fraction` |
| `moonAgeFromFullDays` | `number 0..14.77` | `|phaseAngle − 180| / 360 × 29.530588` — Lorentzian input |
| `moonVec` | unit vector | geocentric Moon direction at `midnight` |

### `RowMoonPlanning` (per target row; replaces the mocked fields)

| Field | Type | Notes |
| --- | --- | --- |
| `lunarSeparationDeg` | `number 0..180 \| null` | null = unknown coordinates |
| `bandViability` | `Record<Band, boolean> \| null` | `sep ≥ minSep(band, age, params)`; boundary counts viable |
| `recommendation` | `'broadband-ok' \| 'narrowband-only' \| 'avoid-tonight' \| 'unknown'` | derived from `bandViability` |
| `nextOppositionDate` | `string (ISO date) \| null` | date-level; null = unknown coordinates |
| `daysToOpposition` | `number \| null` | sort key, soonest-next; unknowns last |

`Band = 'L' | 'R' | 'G' | 'B' | 'Ha' | 'SII' | 'OIII'` (fixed, v1).

### `MoonAvoidanceParams`

Frontend mirror of the settings key value: `Record<Band, { distanceDeg:
number; widthDays: number }>`. Exported from `astro/moon-avoidance.ts`
together with `DEFAULT_MOON_AVOIDANCE` so Track B (spec 044) imports the same
types, defaults, and rule functions — single shared module, single settings
key.

## Relationships

```text
settings store ──plannerMoonAvoidance──▶ MoonAvoidanceParams ─┐
system clock  ──────────▶ ObservingNight (1 per night) ───────┼─▶ RowMoonPlanning (per target)
target.list row ─raDeg/decDeg──────────────────────────────────┘
ObserverSite existence (Track B key) ──▶ site gate (render/no-render only; never an input)
```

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

| Band | Class | Distance at full Moon (°) | Width (days) |
| --- | --- | --- | --- |
| R | broadband | 60 | 10 |
| G | broadband | 100 | 14 |
| L | broadband | 100 | 14 |
| B | broadband | 160 | 16 |
| Ha | narrowband | 50 | 4 |
| SII | narrowband | 55 | 4 |
| OIII | narrowband | 80 | 4 |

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

**Filter class.** A filter is narrowband or broadband. The class selects the profile:

- A filter that maps to a band uses that band's curve (R, G, L, B, Ha, SII, OIII).
- A filter that maps to no band uses the L curve when broadband and the Ha curve when narrowband.
  A dual-band filter is narrowband.
- A filter without a class counts as broadband. The user can set it.
- A new filter gets its class guessed from its name (for example Ha, SII, OIII, "nm" or
  "narrowband" give narrowband). The user can edit it.
- There is no numeric bandwidth. Research (`moon-numbers-narrowband.md` section 7): 3 to 12 nm
  changes the required separation by 5° at full Moon (sky 19.0) and 9 to 12° at 2 to 3.7 d (sky 20.4),
  inside the uncertainty of the numbers; the class switch moves it 14 to 19° and about 1 day.

### Explicitly NOT persisted

- Moon phase/illumination/position, lunar separations, viability pills,
  derived recommendation, opposition dates — recomputed per observing night
  (ADR-0001 revisit-trigger applies if that ever changes).
- The usable-altitude threshold stays in localStorage untouched (FR-016;
  Track B promotes it to settings).
- The observing night itself (pure function of the system clock).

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

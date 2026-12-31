# Feature Specification: Targets Planner — Track A (Moon-Aware, Filter-Aware Planning)

> **Status: Partly superseded** by D-W88 (2026-12-11): the recommendation-category filter of FR-011 and the "unknown" filter choice of FR-013 are replaced by Suitable filters ("A Target qualifies when any chosen band suits it"); FR-013's unknown guidance state stands. FR-015's placeholder clause was superseded in place on 2026-07-15; its enduring half stands ("Track A MUST NOT request or use observer location"). The other FRs stand. See specs/063-clean-rebuild-contract/workflow-decisions.md.

**Feature Branch**: `047-targets-planner-moon-filters`

**Created**: 2026-07-04

**Amended 2026-12-10 (D-W175, owner's ruling, quoted in full there)**:

> Settings holds a LIBRARY DEFAULT. It is seeded with fixed values so first run sets nothing: 30 degrees altitude, astronomical darkness, the current per-band Moon rules, 60 min minimum. The owner can change them in Settings. [...] A PROJECT can override any field. An unset field inherits the library value.

The per-band Moon-avoidance curves of FR-009 and FR-010, with their shipped defaults, are now the
`moon` field of the library planning criteria, edited with the other criteria in Settings. A
Project can override any band's curve; an unset band inherits the library's curve. The merge is
per band, each band's curve as a whole: `distance` and `width` make one Lorentzian, so a Project's
distance is never paired with the library's width. A read with no band in context grades all
seven bands and keeps the best. The `plannerMoonAvoidance` settings key is retired. IPC:
[`specs/063-clean-rebuild-contract/contracts/plan-criteria-ipc.md`](../063-clean-rebuild-contract/contracts/plan-criteria-ipc.md) (FROZEN v4).

**Status**: Implemented (post-hoc record, verified 2026-08-24 — surfaces for all
four user stories located on `origin/main` a52c637f2; per-FR verification was not
performed, so treat individual FRs as unconfirmed rather than closed). Track A,
split out of the spec 044 placeholder; spec 044 is now Track B. US1 moon summary
`apps/desktop/src/features/targets/MoonSummary.tsx` over
`features/targets/astro/moon-state.ts` (phase / illumination); US2 real lunar
distance `features/targets/astro/lunar-separation.ts`; US3 per-band viability and
filter guidance `features/targets/GuidanceCell.tsx` and `FilterBadges.tsx`, with
the tunable per-band `(distance, width)` parameters in
`features/settings/PlannerSettings.tsx` over the `plannerMoonAvoidance` setting
(`crates/app/settings/src/descriptors.rs`); US4 opposition / best-season
`features/targets/astro/opposition.ts` (`nextOpposition:104`,
`oppositionRelative:161`) and `astro/best-moon-date.ts`. Each `astro/` module has
a colocated `.test.ts`. `iteration-2026-07-15-applied.md` in this directory
records a further applied iteration.

**Input**: User description: "Track A of the Targets Planner: moon-aware,
filter-aware target planning using existing target data and simple well-known
astronomy formulas. Track B (ephemeris/observer engine) is explicitly out of
scope and handled separately; Track A must not depend on it."

## Track Split (governing scope rule)

The spec 044 placeholder covered the whole planner-astronomy surface. That
scope is now split across two specs:

- **Track A (THIS spec — 047)** — everything computable from **date/time plus each
  target's catalogued sky coordinates (RA/Dec)** at *planning granularity*
  (whole-degree, whole-date precision). This covers Moon phase, Moon
  illumination, Moon sky position (geocentric), target↔Moon angular
  separation, moon-driven filter guidance, and opposition/best-season
  indication.
- **Track B (spec 044 — separate, research-gated effort, NOT this spec)** —
  everything requiring the **observer's location** (latitude/longitude/elevation/timezone
  precision): true altitude curves, max altitude tonight, imaging time above a
  threshold, visible-tonight determination, rise/set/transit times, moonrise
  and moonset, and observer-location capture itself.

**Boundary rule**: if a value cannot be computed without observer coordinates,
it belongs to Track B and stays a clearly-labeled placeholder in the planner
until Track B lands. Track A MUST NOT introduce any dependency on observer
location, and nothing in Track A blocks on Track B.

Planning-granularity tolerance is explicit and acceptable: the Moon's position
is evaluated geocentrically, which can differ from the observer's true
(topocentric) view by up to about 1 degree — irrelevant for deciding whether a
target is "near" or "far from" the Moon for filter selection.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Tonight's Moon at a glance (Priority: P1)

An astrophotographer opens the Targets Planner while deciding what to image
tonight. The planner shows the real Moon situation for tonight: phase name
(e.g., "Waxing Gibbous"), illumination percentage, and whether the Moon is
waxing or waning. The imager immediately knows whether tonight is a
"broadband night" (dark, near new Moon) or a "narrowband night" (bright Moon).

**Why this priority**: every other moon-aware feature derives from the nightly
Moon state; it is independently valuable even before any per-target column
exists, and it retires the first piece of fake data in the planner.

**Independent Test**: open the planner on a known date and compare the shown
phase name and illumination percentage against a published lunar almanac for
that date; repeat for dates around new Moon, full Moon, and both quarters.

**Acceptance Scenarios**:

1. **Given** tonight is a night near full Moon, **When** the user opens the
   Planner, **Then** the moon summary shows "Full Moon" (or the correct
   neighboring phase name) and an illumination percentage within tolerance of
   published almanac values for that date.
2. **Given** tonight is near new Moon, **When** the user opens the Planner,
   **Then** the summary shows a low illumination percentage and a
   new-Moon-adjacent phase name.
3. **Given** the app stays open across local midnight into the same night,
   **When** the user looks at the summary, **Then** the values still describe
   the same observing night (no mid-night flip to "tomorrow").

---

### User Story 2 - Real lunar distance per target (Priority: P1)

While comparing candidate targets, the imager sees, for each target row in the
planner, the real angular separation between that target and tonight's Moon,
and can sort the table by it — putting the most Moon-safe targets on top.

**Why this priority**: lunar separation is the per-target half of the
moon-avoidance decision and the direct replacement for the most misleading
mocked column. It requires only target RA/Dec (already available on every
planner row) plus the nightly Moon position from Story 1.

**Independent Test**: on a known date, compare the displayed separation for
several well-known targets (e.g., M31, M42) against a planetarium reference;
verify sorting orders rows by the displayed values.

**Acceptance Scenarios**:

1. **Given** a target with known catalogued coordinates, **When** the planner
   renders its row, **Then** the lunar distance column shows the real
   target↔Moon separation for tonight, in whole degrees, within the documented
   planning tolerance of a reference value.
2. **Given** the user clicks the lunar distance column header, **When** the
   sort applies, **Then** rows order by separation (ascending/descending
   toggle), with ties broken deterministically.
3. **Given** a target whose coordinates are not yet known to the library,
   **When** its row renders, **Then** the lunar distance shows an explicit
   "unknown" placeholder (not a fabricated number) and sorts after all rows
   with known values.

---

### User Story 3 - Filter guidance from Moon conditions (Priority: P2)

For each target, the planner shows per-band viability — for each filter band
in the fixed set L, R, G, B, Ha, SII, OIII, whether that band is workable
tonight given the Moon's brightness and the target's lunar distance — rendered
as compact per-band pills, plus a derived summary recommendation (broadband
OK / narrowband only / avoid tonight). The imager can filter the target list
to only the targets where their intended filter works tonight. The user
can see why a recommendation was made and can tune the per-band avoidance
parameters that drive it.

**Why this priority**: this is the planner's headline decision-support value
("what can I shoot tonight with the Moon up?"), but it depends on Stories 1–2
landing first.

**Independent Test**: with a near-full-Moon date, verify targets close to the
Moon show only the moon-tolerant narrowband pills as viable and distant
targets show all bands viable; change per-band parameters in Settings and
verify pills and the derived recommendation update accordingly.

**Acceptance Scenarios**:

1. **Given** tonight's Moon is near full and a target's lunar distance is
   below a band's required minimum separation for tonight, **When** the row
   renders, **Then** that band's pill shows not-viable while bands whose
   requirement is met show viable, and the derived summary reads "narrowband
   only" when no broadband band is viable but at least one narrowband band is.
2. **Given** the Moon is near new OR the target is far enough from the Moon
   that every band's requirement is met, **When** the row renders, **Then**
   all pills show viable and the derived summary reads broadband OK
   (L/R/G/B and narrowband).
3. **Given** the user applies the planner's guidance filter set to
   "narrowband only", **When** the list refreshes, **Then** only targets with
   that derived recommendation remain visible.
4. **Given** the user inspects a row's guidance, **When** they hover or focus
   the guidance cell, **Then** an explanation states the inputs that produced
   it (tonight's Moon illumination/age, this target's lunar distance, and the
   per-band required separations from the active parameters).
5. **Given** the user changes any band's avoidance parameters in Settings,
   **When** they return to the planner, **Then** pills and recommendations
   reflect the new parameters, and a "reset to defaults" action restores the
   shipped values.
6. **Given** a target with unknown coordinates, **When** its row renders,
   **Then** the guidance shows an explicit "unknown" state rather than a
   recommendation.
7. **Given** the shipped defaults and a full Moon (age 0 d from full), **When**
   the Crab Nebula (M1) is 12° from the Moon, **Then** all seven bands show
   not-viable and the derived summary reads avoid tonight. Required separations
   are R 60°, G 100°, L 100°, B 160°, Ha 50°, SII 55°, OIII 80°, each above 12°.
   The Crab passes at 12° only when the Moon is far from full: Ha from 7.12 d
   from full (`4 * sqrt(50/12 - 1)`), SII from 7.57 d, OIII from 9.52 d.
   R, G, L and B need 20.0, 37.9, 37.9 and 56.2 d, beyond a lunation (14.77 d
   at most), so they never pass.
8. **Given** a filter with passbands Ha 7 nm and OIII 7 nm, **When** the planner
   reads its Moon penalty, **Then** the model reads those two passbands and
   nothing else about the filter: no class, no name (FR-010a). **Given** a
   filter renamed "My duo", **Then** its penalty is unchanged.
9. **Given** the Crab Nebula 12° from a full Moon at a site of SQM 21.0, **When**
   the Targets list renders its Ha row, **Then** it shows the exposure
   multiplier as a number on the colour ramp with the hard-stop state "Not
   possible" (FR-022 to FR-025); at SQM 19.9 it shows the number alone, still on
   the red end of the ramp (golden rows in
   [`data-model.md`](data-model.md#moon-exposure-penalty-registry)).

---

### User Story 4 - Opposition / best-season indication (Priority: P3)

The imager sees, per target, when that target is next "in season" — the date
it culminates near local midnight (its opposition-like best-visibility
moment) — and can sort by it to find targets peaking soon. This replaces the
current empty "—" opposition column with real, date-level values.

**Why this priority**: valuable for seasonal planning but less
decision-critical night-to-night than the Moon columns; it is independent of
the Moon work and only needs target RA plus the Sun's seasonal position at
date-level precision.

**Independent Test**: verify well-known seasonal anchors (e.g., Orion-region
targets culminate near midnight in December, Sagittarius-region targets in
June/July) within the documented date tolerance, and that sorting orders rows
by soonest-next-opposition.

**Acceptance Scenarios**:

1. **Given** a target with known coordinates, **When** its row renders,
   **Then** the opposition column shows the next date (at date-level
   precision) the target culminates near local midnight, replacing the "—"
   stub.
2. **Given** the user sorts by opposition, **When** the sort applies, **Then**
   rows order by how soon that date arrives (targets at/near opposition now
   first), deterministically.
3. **Given** a target with unknown coordinates, **When** its row renders,
   **Then** the opposition column shows the explicit "unknown" placeholder and
   sorts last.

---

### Edge Cases

- Target exactly at a band's required minimum separation for tonight:
  viability MUST be deterministic and documented (separation equal to the
  requirement counts as viable: `separation ≥ min_separation` → viable).
- Targets missing coordinates (never resolved, or user-created without
  lookup): all Track A columns show an explicit unknown state, never invented
  numbers; unknowns group after known values under any sort.
- Night spanning local midnight: all Track A values for "tonight" refer to one
  observing night, not the calendar date, so nothing flips at 00:00 while the
  user is planning.
- Date/clock changes (system timezone change, DST transition, user returns
  the next day with the app still open): the planner presents the correct
  current observing night after refresh/reopen; a stale night is never mixed
  with a fresh one within one rendered view.
- Extreme dates far in the past/future: values stay plausible (no crashes or
  nonsense such as illumination outside 0–100% or separation outside 0–180°).
- Per-band parameters set to extremes (e.g., required separation at full Moon
  = 180°, or halving width at its minimum): guidance follows the configured
  rule literally; the settings surface constrains inputs to valid ranges so
  no invalid state is storable.
- No observing site configured yet (fresh install pre-wizard, or wizard
  skipped): the planner presents an explicit "set up your observing site"
  prompt state instead of rendering astronomy values; no
  location-independent fallback rendering is offered.

## Requirements *(mandatory)*

### Functional Requirements

**Nightly Moon state**

- **FR-001**: The system MUST compute, for the current observing night, the
  Moon's phase (including waxing/waning direction) and illumination fraction
  from date/time alone, using well-established published low-precision lunar
  formulas, with no dependency on observer location.
- **FR-002**: The planner MUST display a moon summary for tonight: phase name
  (standard eight-phase vocabulary), illumination percentage, and
  waxing/waning direction.
- **FR-003**: Illumination MUST be within ±3 percentage points, and the phase
  name correct or adjacent-boundary-correct, versus published almanac values
  for any date within at least the 2000–2050 range.
- **FR-004**: The system MUST compute the Moon's sky position for the night at
  planning granularity (geocentric; documented tolerance approximately 1°
  versus a topocentric view) for use in per-target separation.
- **FR-005**: All Track A values shown together at one time MUST describe the
  same single observing night, defined as the night containing the upcoming
  (or in-progress) local midnight; values MUST NOT flip mid-night at 00:00.

**Per-target lunar distance**

- **FR-006**: For every planner row with known target coordinates, the system
  MUST show the real target↔Moon angular separation for tonight, in whole
  degrees (0–180°), replacing the previous placeholder values.
- **FR-007**: Lunar distance MUST be sortable ascending/descending with
  deterministic tie-breaking; rows with unknown coordinates MUST show an
  explicit unknown state and group after all known values.
- **FR-008**: Displayed separations MUST be within ±2° of reference
  planetarium values for the same date (planning tolerance, inclusive of the
  geocentric simplification).

**Filter guidance**

- **FR-009**: The system MUST derive per-band viability for tonight, for the
  fixed band set L, R, G, B, Ha, SII, OIII, using the Moon-avoidance
  Lorentzian rule: a band is viable for a target when the target's lunar
  distance is at least `distance_b / (1 + (age / width_b)²)`, where `age` is
  days from full Moon (derived from tonight's Moon state), and `distance_b`
  (required separation at full Moon, degrees) and `width_b` (days from full
  at which the requirement halves) are per-band parameters. Separation equal
  to the requirement counts as viable. This replaces the previous placeholder
  rule with real inputs. The band set is fixed in v1 (not derived from the
  user's filter inventory) and there is no narrowband/broadband mode
  selector; target type does not modulate the rule.
- **FR-009a**: The planner MUST render per-band viability as compact pills in
  the row's filter-guidance column, plus a derived summary recommendation:
  broadband OK (all bands workable), narrowband only (no broadband band
  viable, at least one narrowband band viable), avoid tonight (no band
  viable), or unknown.
- **FR-010**: The per-band parameters (`distance_b`, `width_b` for each of
  the seven bands) MUST be user-configurable via a compact per-band table in
  Settings → Target Planner, constrained to valid ranges, MUST persist across
  restarts, and MUST offer a reset-to-defaults action. Shipped defaults
  (amended 2026-12-23, owner ruling "ship what the physics and we support";
  distance at full Moon in degrees / width in days): R 60/10; G 100/14;
  L 100/14; B 160/16; Ha 50/4; SII 55/4; OIII 80/4. One table, in
  [`data-model.md`](data-model.md#default-table). The order R < G = L < B
  satisfies the 2026-07-14 Q21 ruling. The numbers are researched defaults,
  tunable, low to medium confidence (Moon sources:
  `docs/research/moon-numbers-broadband.md`,
  `docs/research/moon-numbers-narrowband.md`). The formula is unchanged
  (FR-009); `docs/research/r10-moon-model.md` stays its derivation.
- **FR-010a** (filter passbands, replaces the 2026-12-23 filter class, owner's
  ruling of 2026-12-23, D-W183): The Moon and sky model takes the filter as a
  list of passbands and nothing else: `&[Passband]` with
  `Passband { centre_nm, fwhm_nm }`, plus the site and the Moon geometry. No
  filter class, no filter name, no product id and no band name is an input to
  the model, to skymath or to `moon_penalty`. A passband entered as minimum and
  maximum edges converts on input (centre = (min + max) / 2, fwhm = max - min).
  Every filter has 1 to 8 passbands; there is no class-only fallback and no
  unmapped-filter rule. A passband list integrates as one filter: the
  composite multiplier of a duo-band is the integral over its two passbands.
  The per-band Lorentzian curves (FR-009, FR-010) are a per-band and per-filter
  override (FR-030) that reads the seven fixed bands, which are derived from the
  passbands (FR-010c); they are not the model's input.
- **FR-010b** (standard passbands and filters, D-W183): Standard passbands and
  standard filters are typed constants in one registry module of
  `platevault-model`, exported to TypeScript through the bindings like the other
  registry constants (ADR 0012). They are constants, not a lookup function. The
  user picks a standard constant or enters a custom passband (a standard line at
  a standard width, centre and FWHM, or min and max edges). The registry holds:
  (a) the standard lines HeII 468.6, Hβ 486.1, OIII 495.9 and 500.7, Na D 589.3,
  OI 630.0, NII 654.8 and 658.4, Hα 656.3, SII 671.6, 672.4 (doublet centre) and
  673.1, ArIII 713.6 nm; (b) the standard widths 3, 4, 5, 6, 7, 8.5, 10, 12, 15,
  18, 24 and 35 nm; (c) the named single passbands L, R, G, B, Ha, SII and OIII
  ([`data-model.md`](data-model.md#filter-passbands)); (d) the standard filters
  Duo-band, L-eXtreme, L-eNhance, L-Ultimate, ALP-T (both constants `ALP_T_5`
  and `ALP_T_3`) and Triad Ultra (the constant `TRIAD`, the OPT Triad Ultra),
  each as `{ id, name, passbands, aliases, verified }`. Each passband constant
  carries a short display name (Ha, OIII, L), from which the summary line is
  built (FR-010d). The names and aliases of the seven named passbands are not
  defined here: the built-in filters L, R, G, B, Ha, SII and OIII and their
  aliases come from PLAN-EQ-FR-04a (PRs #2727 and #2730), and this spec attaches
  a passband to each built-in by that id (PLAN-EQ-FR-04). The `aliases` of the
  other standard filters are the FITS FILTER spellings that pre-select a
  constant in the unknown-filter dialog; matching a header value to a constant is
  a UI step on data and never a model input. `verified` is false for
  every constant whose width or edges are not read on a maker's datasheet
  ([`data-model.md`](data-model.md#filter-passbands) lists the flag per row).
  A product with no published width or edges (L-Pro, Baader UHC-S, STC
  Multispectra, the Neodymium notch) ships no constant; the user enters it.
- **FR-010c** (passband validation and migration, D-W183): One validation, in
  the filter normaliser that rejects a bad rig filter: a centre inside
  300 to 1100 nm, an FWHM inside 0.5 to 400 nm, and 1 to 8 passbands per filter.
  The centre and FWHM ranges are the only ranges: there is no separate rule on
  the edges, so a centre of 300 with an FWHM of 400 is valid. A passband entered
  as edges must have min below max, and fails on the field `passbands.<i>.maxNm`
  (`minNm` and `maxNm` exist only on input; they convert to centre and FWHM
  before the check and are not stored). A failure is `InvalidInput` naming the
  field path (for example `passbands.0.centreNm`), with no write.
  Overlapping passbands are a warning, not an error, and merge for the
  calculation. A centre outside 400 to 750 nm saves and shows "model estimate",
  because the Moon and sky tables are tuned there. The seven fixed bands of a
  filter are derived from its passbands: a passband containing 656.3 gives Ha,
  one containing 671.6 or 673.1 gives SII, one containing 495.9 or 500.7 gives
  OIII, and the L, R, G and B windows give those bands. A filter whose passbands
  map to no band (Hβ, ArIII) has no band and is legal; the rule "a filter passes
  at least one band" becomes "a filter has at least one passband". Migration
  gives each existing filter the passbands of its legacy bands through the named
  constants (L 400 to 700, R 590 to 700, G 500 to 590, B 400 to 500 nm; Ha, SII
  and OIII at 7 nm) and invents nothing else. A migrated passband is `verified:
  false` for the user until edited, and the filter dialog shows its passband
  table so the user can correct it.
- **FR-010d** (no filter class label, D-W183): No narrowband or broadband
  label describes a filter anywhere in the UI: not in the filter dialog, the
  Equipment list, the Targets filter bar or a tooltip. Carve-out: the band-set
  labels "broadband OK", "narrowband only" and "avoid tonight" (FR-009a), the
  Targets filter on them (FR-011) and the presets "Best tonight (broadband)" and
  "Narrowband (Moon up)" (spec 072 PLAN-TGT-FR-09) name a set of bands that are
  viable tonight, over the seven fixed bands (for a band graded by physics a band is viable
  when its window has usable samples, FR-029; for one under a curve override,
  FR-030, when the curve passes). They are
  band-set wording, not a stored or shown filter class, and they stay. Each filter shows a read-only passband
  summary built from the display names of its passbands, for example "Ha 7 nm +
  OIII 7 nm" or "L 400 to 700 nm". A derived class (broadband when the widest
  passband is 40 nm or more or the total width is 80 nm or more, multiband for
  two or more narrower passbands, else narrowband) may exist as an internal
  function. It is not shown, not stored and not read by the model.
- **FR-011**: The user MUST be able to filter the planner's target list by
  derived recommendation category, and the existing group-by-recommendation
  behavior MUST operate on the real values.
- **FR-012**: Each recommendation MUST be explainable in place: the user can
  see the inputs (tonight's illumination/Moon age, this target's separation)
  and the per-band required separations produced by the active parameters.
- **FR-013**: Targets with unknown coordinates MUST show an unknown guidance
  state, excluded from recommendation-based filters except via an explicit
  "unknown" choice.

**Opposition / best season**

- **FR-014**: For every planner row with known coordinates, the system MUST
  show the next date (date-level precision, tolerance ±7 days) the target
  culminates near local midnight, derived from the target's catalogued
  position and the Sun's seasonal position — no observer coordinates —
  replacing the "—" stub. The column MUST be sortable by soonest-next.
  *(Iteration 2026-07-15)*: the opposition column is retained in the
  consolidated planner table and MUST be sized to its real content
  ("14 Apr · in 9 months") per spec 044's content-driven sizing requirement
  (closes #792); soonest-next sort semantics (SC-003) are unchanged.
  *(Iteration 2026-07-17)*: the LIST opposition column remains this pure
  geometric transit-at-midnight date. Spec 044's detail-panel Moon-aware
  best date (044 FR-009 amendment) consumes this opposition search and the
  shared Lorentzian rule (FR-009) as-is — it never redefines the rule, the
  parameters, or this column's value/sort.

**Boundary and placeholder integrity**

- **FR-015** *(superseded, iteration 2026-07-15)*: ~~The planner columns that
  require observer location — max altitude, imaging time tonight, visible
  tonight, and the per-row altitude sparkline — MUST remain in place but stay
  clearly presented as estimates/placeholders, unchanged in behavior, until
  Track B delivers real values.~~ Track B (spec 044) shipped real values, and
  the 044 observability iterate (D4, resolved Q2) removes the per-row
  altitude sparkline column and folds visible-tonight into the imaging-time
  glyph — the "remain in place unchanged" obligation no longer binds. The
  enduring half stands: Track A MUST NOT request or use observer location.
- **FR-016** *(fulfilled, iteration 2026-07-15)*: The existing usable-altitude
  threshold setting was retained and has carried over to Track B as planned
  (spec 044 FR-004 owns it now); historical.
- **FR-017**: After Track A ships, no moon-related or opposition value in the
  planner may be derived from placeholder/deterministic-hash sources; every
  displayed Track A number is a real planning-granularity computation or an
  explicit unknown state.
- **FR-018**: All new visible text MUST follow the product's existing
  localization approach, and new columns/controls MUST remain operable
  keyboard-first with correct sort-state announcement, consistent with the
  product's accessibility baseline (WCAG AA).
- **FR-019**: The planner MUST NOT render Track A astronomy values until an
  observing site exists (prompt-for-site-first): when no default observer
  site is configured, the planner shows an explicit prompt to complete site
  setup instead of the astronomy columns/summary. Track A only CONSUMES the
  site-existence signal (the default site is created by the setup-wizard work
  coordinated under Track B/spec 048); Track A does not build the wizard step
  and does not use the site's coordinates in any computation.
- **FR-020** *(added, iteration 2026-07-15 — 044 D7)*: Rule consumers MAY
  aggregate the per-band required separations across an OSC camera's
  passband by taking the strictest (maximum) `minSeparationDeg` over the
  passband's bands for a given Moon age. The aggregation lives on the
  consumer (Track B / spec 044) side; this spec's rule, per-band
  `(distance, width)` parameters, shipped defaults, and viability pills are
  unchanged, and no scalar aggregate parameter is introduced (the
  `min_lunar_separation_deg` scalar remains rejected — see plan.md:255-260
  and contracts/settings.plannerMoonAvoidance.md).
- **FR-021** *(added 2026-12-23, D-W182)*: The Moon exposure penalty (epic
  `astro_plan-x39a3`) MUST take the site's darkness from the site's `effectiveSqm` and no other
  source: no Bortle table, SQM or default in the penalty code or the UI. Every penalty readout
  MUST name the SQM it used and, when `sqmSource` is `assumed`, say "assumed". A site with a
  different darkness gives a different multiplier for the same Moon and Target. The field,
  its registry and its save rules are spec 063 FR-044a; this spec owns only the reading.
  AC: given two sites that differ only in SQM (21.0 and 19.9), the same night and Target
  give two multipliers, and each readout names its SQM; given a site with neither field, the
  readout says "assumed" and uses the assumed class's value.

**Moon exposure penalty** *(added 2026-12-23, D-W183, beads `astro_plan-thave` and
`astro_plan-x39a3.1`, epic `astro_plan-x39a3`)*. The numbers, constants and golden rows
are in [`data-model.md`](data-model.md#moon-exposure-penalty-registry). Site darkness is read from
the site's effective SQM and its source (override, Bortle class or assumed), never from a copy
in the penalty code or the UI. The site field (Bortle dropdown, SQM override) belongs to the
spec "site sky darkness" (PR #2758, FR-021, D-W182, FR-044a), which this spec cites by those ids
once #2758 lands; until then this spec states only the unset rule (FR-022a).

- **FR-022** (the model): The default Moon model is physical. For a filter's
  passbands, a site and a sample (Moon altitude and phase, the Target's altitude
  and its separation from the Moon), it returns the exposure multiplier
  `M = 1 + m / s`: the exposure time needed for the same signal-to-noise as a
  moonless sky, where `m` is the scattered-moonlight photon flux and `s` the
  dark-sky photon flux, each integrated over the passbands (overlaps merged,
  the integration step in the registry, `integration_step_nm`). It is
  sky-limited and independent of the Target; it takes the camera type and, for a
  colour camera, the Bayer channel response (FR-033). Help text says "up
  to" and that a colour camera on a single-line Target can do better or worse.
  Moonlight follows Krisciunas and Schaefer 1991 (PASP 103, 1033) for the V band
  and the wavelength shape in the registry (Rayleigh and Mie weights, solar
  photon spectrum, lunar albedo slope, Moon-path extinction). The dark sky is the
  natural sky spectrum scaled to the site's SQM, with no lamp lines: a lit site
  is not modelled beyond its SQM and the tooltip says "natural sky spectrum".
  A sample with the Moon below the site's obstruction floor has `M = 1`.
  The golden rows are sky-limited with the opposition surge off (FR-032).
  AC: given the golden rows of the data model, `moon_penalty` for the Crab 12°
  from a full Moon in Ha 7 nm at SQM 21.0 is 25.9 within the stated tolerance
  (surge off); given the same filter renamed, the same value.
- **FR-022a** (unset site darkness): A site with no Bortle class and no SQM
  override has a darkness that is assumed. The class is the library setting
  `assumedBortleClass` (default Bortle 5), owned by PR #2758 (FR-044a, D-W182):
  `ObservingSite::effective_sqm(assumed_class)` returns the SQM and `sqmSource`
  (`override`, `bortle` or `assumed`). The penalty takes both from there and
  shows "assumed" wherever it is shown (FR-028) when `sqmSource` is `assumed`.
  AC: given a site with no Bortle class and no SQM, when `moon_penalty` runs,
  then it uses the `effective_sqm` value and `sqmSource` is `assumed` (the
  default class reads 20.0, and `assumedBortleClass` 6 reads 18.9, as in #2758
  FR-044a-AC-01); given a site with an SQM override, then `sqmSource` is
  `override` and the override is used. The setting, the Bortle dropdown, the SQM
  override and their storage are the site sky darkness spec (PR #2758), not this one.
- **FR-023** (the number and the ramp): Wherever the penalty is shown, the UI
  shows the multiplier as a number ("1.8x", one decimal below 10x, whole above)
  with a continuous colour ramp: green at 1x, amber at the first stop, red at the
  second stop, red beyond it up to the hard stop. The stops are the amber stop
  and the red stop of the registry; colours interpolate between stops. The UI
  shows no word for a class: no good, poor, failing and no narrowband or
  broadband. The legend is the ramp with the configured stop values read from
  Settings, the hard stop and the "Not possible" swatch. AC: given the stops 1.5 and 3, `M` 2.2 reads "2.2x" in a
  colour between the amber and red tokens; with the stops edited to 2 and 5, the
  same `M` reads a colour nearer amber.
- **FR-024** (hard stop, "Not possible"): A sample is Not possible when `M` is
  above the not-possible limit or the Moon is closer than the not-possible
  separation (both in the registry), whatever `M`. It is a state distinct from the
  ramp: a cross-hatch on a neutral fill, an icon with an accessible name, and
  the words "Not possible" in the cell's tooltip, its aria text and wherever the
  state is shown as a state. The number stays visible. AC: the Crab 12° from a
  full Moon at SQM 21.0 in Ha shows Not possible; a Target 4° from a first-quarter
  Moon shows Not possible whatever its number is.
- **FR-025** (colour never alone): Colour never carries the state alone. The
  number is always text; the hard stop has its icon, hatch and words; the strip
  has a text alternative (FR-028). The ramp colours are theme tokens
  (`--moon-ramp-green`, `--moon-ramp-amber`, `--moon-ramp-red`,
  `--moon-hard-stop`) defined per theme and checked at 3:1 against the theme's
  background in every shipped theme, and the colour-blind check passes in every
  shipped theme: under each of protan, deutan and tritan simulation (Machado
  2009), the pairwise CIEDE2000 difference between the green, amber, red and
  hard-stop fills is at least the registry value `colour_blind_delta_e` (10; a
  difference of about 2.3 is just noticeable, so 10 is clearly separate). AC:
  the theme check computes the six pairs per simulation per theme and fails the
  build on any pair below the value. The four class tokens of the first
  proposal (`--moon-good`, `--moon-poor`, `--moon-failing`, `--moon-impossible`) do
  not exist.
- **FR-026** (every threshold is a setting): Every limit is a typed registry
  default with a Settings field, none hardcoded: the amber stop, the red stop,
  the not-possible limit, the not-possible separation, the usable limit (FR-029), the
  low-confidence separation and Moon altitude (FR-027), the sample interval,
  and the opposition surge switch (FR-032). The curve overrides of FR-030 are
  not thresholds: they are per-band and per-filter flags beside the curves. Settings >
  Target Planner > Moon holds them as library defaults, a Project overrides each
  field and resets it to the library value, in the same shape as the per-band
  curves (spec 063 FR-044b). Each field is validated against its registry range and the order `1 < amber <
  red < not-possible`; an
  invalid value is marked, and Save sends nothing. Reset restores the registry
  defaults in one action.
- **FR-027** (low confidence): A sample whose separation from the Moon is
  below the low-confidence separation or whose Moon is above the obstruction
  floor but below the low-confidence altitude (both in the registry) shows "Low
  confidence" as a cue next to the number (an icon with an accessible name and
  the words in the tooltip), because the model is not validated there: the
  measured sky is about 0.4 mag brighter than the model within 20° of the Moon,
  and about 0.2 mag fainter than it at a Moon altitude under 10°. The number
  stays visible and keeps its colour.
- **FR-028** (the strip): Under the altitude graph the UI draws a strip 6 px
  high, one cell per sample (one per sample interval of the registry), on the
  graph's x scale, each cell filled from the ramp or the hard-stop fill. A cell
  has a tooltip on hover and focus, `23:40 · 2.2x · Moon 52° away, 18° high`,
  plus the SQM and the word "assumed" when the site's darkness is assumed
  (FR-022a) and the low-confidence cue. The strip is
  `role="img"` with an `aria-label` that gives the worst, best and median `M` and
  the share of dark time that is Not possible. The best window of the altitude
  graph stays marked. A Target card shows the strip for the Target's best
  filter: the filter of the selected rig with the lowest median `M` over the
  window (ties go to the first filter in the rig's order); a filter graded by
  curve (FR-030) has no `M` and is not a candidate, and when every filter of the
  rig is graded by curve the card shows no strip. The Target page shows
  it for every filter of the selected rig that is graded by physics.
- **FR-029** (composition with the window grade): A sample is usable when it
  is not Not possible and `M` is at or below the usable limit of the registry. The curved window is the stretch of usable samples; the Moon-free
  window is unchanged; the night grade keeps its words (good, marginal, poor) and
  is the only place those words appear. Its rule, new in this spec: the share is
  the usable time divided by the Moon-free window; the night is good when the
  share is at least `night_grade_share` (75 %), poor when no sample is usable and
  marginal otherwise. The UI adds the Moon yield beside it, `sum(dt / M) / sum(dt)`
  over the window ("0.62 of a Moon-free night"), display only: it grades
  nothing and ranks nothing in this spec. A window can read good while a cell
  inside it reads 2.9x; the strip shows that. AC: given a Moon-free window of 8
  hours of which 6 hours are usable, the grade is good; given 5.9 hours, marginal;
  given none, poor. For a filter graded by curve (FR-030) the window
  is computed as before, and the strip and the yield are not shown for that filter.
- **FR-030** (curve override, import and export; amended 2026-12-24, owner Q10,
  bead `astro_plan-x39a3.9`): The Lorentzian curve of FR-009 is an override of the
  physical model, set per band and per filter. There is no global Moon model
  switch and no `moon_model` setting: physics is the model, and a curve replaces it
  only where the user chose that. The curve is also the format of Target
  Scheduler (Classic Separation 0 to 180, Width 1 to 14), ACP (MoonAvoid distance
  and width) and Voyager. Two flags, both default off, choose the scope:
  (a) a band override on one of the seven bands (library setting, spec 063
  FR-044), and (b) a filter override on one filter record (`curve_override`, spec
  072 PLAN-EQ-FR-01). A filter is graded by curve when its filter override is on,
  or when it maps to at least one band (FR-010c) and every band it maps to has its
  band override on; a filter with several mapped bands then takes the strictest
  (largest) required separation (FR-020). Every other filter is graded by the
  physical model. A filter that maps to no band (Hβ, ArIII) has no curve, so its
  filter override cannot be turned on. Moon rules are then per filter: two filters
  of one rig can be graded by different models in the same night. A curve-graded
  filter behaves as it did before this spec, with the defaults of the data-model
  "Default table", which apply to curve-graded filters only; it shows a pill and no
  multiplier, strip or Moon yield. The physical model never reads a curve and a
  curve never reads `M`. Export fits `(distance, width)` per band at the
  red stop for the user's site and prints the fit error (2° to 4° rms when the
  contour stays under 120°); when the contour saturates, export writes 180/14
  and says so. Import keeps the imported `(distance, width)` as that band's
  curve and turns on that band's override, and nothing else: the other bands, every
  filter override and the physical model are unchanged, with no migration of stored
  curves. Resetting a band's curve to the library default keeps its override flag;
  turning the flag off returns the band to physics and keeps the stored curve. AC:
  given a Target Scheduler profile with Ha 60/7, when the user imports it, then
  the Ha curve is 60/7, the Ha override is on, every other band stays on physics,
  and an OIII filter still shows a multiplier; given the default red stop and
  SQM 21.0, when the user exports Ha, then the file reads 180/14 and the dialog
  says the contour saturated; given a duo-band filter mapped to Ha and OIII with
  only the Ha override on, then it is graded by physics, and with both on, by the
  strictest of the two curves.
- **FR-031** (what Rust owns): `skymath` gets the wavelength-continuous
  functions: `moon_photons(lambda_nm, geometry, params)` (Krisciunas and
  Schaefer V band plus the spectral shape and the Fraunhofer table),
  `dark_sky_photons(lambda_nm, sqm, params)` (continuum and airglow lines) and
  `passband_moon_to_sky(&[(centre_nm, fwhm_nm)], ...)`. They take centre and
  FWHM pairs and know no filter concept. PlateVault keeps the policy:
  `Passband`, the standard constants, the validation, the thresholds, the site
  darkness, `moon_penalty(passbands, site, sample) -> MoonPenalty { multiplier,
  hard_stop, low_confidence, sqm_source }`, the per-sample series and the usable rule. The
  UI does no physics; it reads the generated bindings. A new skymath release
  follows 0.8.0.
- **FR-032** (accuracy and unverified inputs): The penalty is an estimate and
  says so. Broadband agrees with measured sky to about 0.2 mag (20 % in `M - 1`).
  Narrowband agrees with the ESO SkyCalc model to about 15 % and has no measured
  check, so plan for 40 %. Golden rows for OIII are marked `unverified` because
  the OIII dark sky at 0.57 of V is unconfirmed. The opposition surge term
  (-0.35 mag x exp(-alpha / 6°)) stays OFF in v1 (owner Q7, 2026-12-24): SAAO
  data give +0.13 mag V near full Moon and DECam, BASS and Mosaic give -0.17 g
  and -0.24 r, so the sign is open. The switch stays as it is, default off, and
  no default changes until the owner's own session backgrounds settle the sign
  (`astro_plan-oguj3`); the term's final form is the future bead
  `astro_plan-x39a3.13`. Lamp lines (HPS sodium 589 nm, mercury) are out of v1:
  the sky is the natural spectrum scaled to the site's SQM, and a site-declared
  lamp-line input is the future bead `astro_plan-x39a3.12`, which needs a verified
  lamp spectrum first. Not verified in this spec and
  tracked by `astro_plan-x39a3.2`: the widths of unverified filter constants,
  the sky continuum at 589 to 713 nm, and the airglow cluster near 655.4 nm.
- **FR-033** (camera type and Bayer channel response; added 2026-12-24, owner
  Q5, bead `astro_plan-x39a3.10`): `moon_penalty` takes the camera as an input:
  `CameraResponse::Mono` or `CameraResponse::Osc { channels: [R, G, B] }`, where
  each channel has a response `r_c(λ)` (a registry constant, below) and a pixel
  share `n_c` (1 : 2 : 1 for an RGGB mosaic, the two green pixels counted as one
  channel). The camera type comes from the rig's camera (spec 072 PLAN-EQ-FR-02;
  the camera model already holds Mono or OSC, `astro_plan-zn7r1`). Mono is the
  single channel `r(λ) = 1`, `n = 1`, so every mono value of FR-022 is unchanged.
  For an OSC camera, per channel `c`, `s_c` and `m_c` are the dark-sky and
  moonlight photon fluxes of FR-022 integrated over the passbands and weighted
  by `r_c(λ)`. The filter-only signal is a flat spectrum across the passbands,
  `S_c = ∫ r_c(λ) dλ` over the passbands (overlaps merged); no Target line
  table is read (that is the post-v1 refinement, FR-034). The multiplier is the
  optimal channel combination:
  `M = [Σ_c n_c S_c² / s_c] / [Σ_c n_c S_c² / (s_c + m_c)]`. A channel with
  `S_c = 0` contributes nothing, and when every `S_c` is 0 the rig has no usable
  channel and the readout says so instead of a number. The three response
  curves are one registry constant in `platevault-model` (like the standard
  passbands, ADR 0012), exported through the bindings, with the source named
  beside them; v1 ships the Gaussian proxies of the design note (B 465 nm,
  σ 35 nm; G 535 nm, σ 40 nm; R 610 nm, σ 50 nm), marked `unverified`, because no
  measured sensor curve was fetched. A per-camera measured response is
  specified in FR-035. The same `M` feeds the ramp, the hard stop, the strip, the window grade and
  the Moon yield (FR-023 to FR-029). The curve override of FR-030 is independent
  of the camera. AC: given a mono camera, every golden row of the data-model is
  unchanged; given an OSC camera with an L UV/IR-cut filter at full Moon 60°
  and SQM 21.0, `M` is 12.50 (golden pin, approximate vs design 3.3 11.2, the
  one target-independent row); given an OSC camera and a duo-band 7 nm filter, `M`
  differs from the mono composite of 10.9 and lies between the Ha-dominated
  (7.2) and planetary-nebula (17.6) values of that table; those rows depend on
  the Target, so the exact value is pinned by a golden row from the reference
  implementation, not by the table. The bead's wording "matches the design
  3.3 table within 5 percent" cannot hold for the duo rows, which need a Target;
  this is raised on `astro_plan-x39a3.10`. Owner ruling 2026-12-30: the OSC
  rows of design 3.3 are approximate (its channel curves are estimates, not
  measured); the shipped OSC values (L UV/IR 12.50, duo Ha-dominated 8.51) are
  golden pins with no accuracy claim against the table. The built-in curves are
  defaults; a user-supplied response overrides them per camera (FR-035).
- **FR-034** (target refinement, post-v1; defined 2026-12-24, bead
  `astro_plan-x39a3.11`): Not part of v1. The definition is in
  [`target-refinement.md`](./target-refinement.md). With refinement off, which is
  the only v1 state, every number of FR-022 to FR-033 is unchanged.

- **FR-035** (user-supplied camera response; specified 2026-12-31, bead
  `astro_plan-x39a3.17`, implementation `astro_plan-x39a3.18`): an OSC camera
  record MAY hold a measured per-channel (R, G, B) response, imported from a CSV
  of wavelength and relative response or quantum efficiency, that replaces the
  built-in `bayer_response` for that camera in FR-033. The import is validated
  whole and refused with `InvalidInput` on any failure; an absent, disabled or
  invalid curve falls back to the built-in approximation with a warning. It is
  independent of the curve override of FR-030. The definition, file format,
  validation, acceptance criteria and open owner questions are in
  [`camera-response.md`](./camera-response.md). With no curve stored, which is
  the only state before the implementation lands, every number of FR-022 to
  FR-033 is unchanged.

### Key Entities

- **Observing Night**: the single night all planner values describe; carries
  the Moon's phase name, waxing/waning direction, illumination fraction, and
  planning-granularity sky position for that night. One per night; shared by
  the summary and every row.
- **Target Planning Row**: a library target as seen in the planner; key
  planning attributes: designation/label, catalogued coordinates (may be
  unknown), lunar distance tonight, filter recommendation tonight, next
  opposition date, plus the existing Track-B placeholder fields.
- **Filter Guidance Policy**: the per-band Moon-avoidance parameter table —
  for each band in the fixed set {L, R, G, B, Ha, SII, OIII} a
  (`distance`, `width`) pair with shipped defaults and valid ranges — plus
  the Lorentzian rule that turns (Moon age, lunar distance) into per-band
  viability and a derived summary recommendation (broadband-OK,
  narrowband-only, avoid-tonight, unknown). Shared as ONE frontend rule
  module with Track B (spec 044), which integrates the same rule over its
  observer-location geometry; spec 047 owns the rule and its parameters.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: For any date between 2000 and 2050, the planner's Moon
  illumination is within ±3 percentage points of published almanac values,
  and the phase name matches (or is boundary-adjacent within one day of a
  phase transition).
- **SC-002**: For a benchmark set of at least 10 well-known targets across
  the sky on at least 5 spread dates, displayed lunar distances are within
  ±2° of planetarium reference values in 100% of cases.
- **SC-003**: For a benchmark set of seasonal anchor targets, the opposition
  date is within ±7 days of reference best-visibility dates in 100% of cases.
- **SC-004**: Zero planner values in the moon/filter/opposition columns
  originate from placeholder generators after release; audit of the planner
  on any date shows real values or explicit unknown states only.
- **SC-005**: A user can go from opening the planner to a Moon-safe shortlist
  (sorted by lunar distance, filtered to the filters of their rig) in under 30
  seconds using only planner controls.
- **SC-006**: 100% of guidance recommendations expose an in-place explanation
  of their inputs and thresholds.
- **SC-007**: With a library of 5,000 planner targets, enabling the new
  columns does not perceptibly degrade planner responsiveness (interaction
  remains under typical desktop-app responsiveness expectations, e.g.,
  sorting completes without visible stall).
- **SC-008**: Changing any band's guidance parameter updates every visible
  pill and recommendation without restart, and reset-to-defaults restores
  shipped behavior in one action.
- **SC-009** *(D-W183)*: With 500 targets, 49 samples and every filter of one
  rig, the penalty data (`moon_penalty` per target, sample and filter) is computed in
  under 0.2 seconds in Rust on the reference development machine, measured by a
  benchmark in `platevault-model`. Every penalty cell
  has its number as text, and a screen reader hears the same facts as the
  strip's `aria-label`.

## Assumptions

- **Tonight-only planning**: Track A plans for the current observing night
  only. Choosing an arbitrary future night (date picker) is out of scope
  unless promoted later (flagged as an open question).
- **Observing-night definition**: "tonight" is the night containing the
  upcoming or in-progress local midnight, using the system clock/timezone;
  the nightly Moon state is evaluated once per night at local midnight,
  which is sufficient at planning granularity (the Moon moves ~0.5°/hour;
  well inside the ±2° separation tolerance across a session).
- **Guidance model is per-band Lorentzian and Moon-only**: per-band viability
  from the Moon-avoidance Lorentzian rule (the model used by ACP Scheduler
  and NINA's Target Scheduler), driven solely by Moon age/illumination and
  separation. Target type/brightness (e.g., "galaxies don't benefit from
  narrowband") does NOT influence Track A guidance — galaxies are handled
  naturally by reading the L/R/G/B pills; no target-type auto-modulation.
  (Amended 2026-12-23, D-W183: the physical penalty reads the filter's
  passbands, FR-010a and FR-022, and the Lorentzian guidance above is the
  per-band and per-filter curve override, FR-030; there is still no per-target selector.)
- **Fixed filter vocabulary**: the band set is the fixed broadband set
  L/R/G/B and narrowband set Ha/SII/OIII; it is not derived from the user's
  actual filter inventory in session metadata.
- **Default parameters** (amended 2026-12-23): the table in
  [`data-model.md`](data-model.md#default-table), R 60/10, G 100/14, L 100/14,
  B 160/16, Ha 50/4, SII 55/4, OIII 80/4. They replace the spec-044 guess
  (L/R/G/B 120/14, Ha/SII 60/7, OIII 110/10), which had no source for OIII and
  ignored Q21. OIII is stricter than Ha because its Moon flux is higher;
  user-adjustable per FR-010.
- **Site gate, not site input**: the planner requires an observing site to
  exist before rendering astronomy (product decision shared with Track B),
  but no Track A computation reads the site's coordinates; "tonight" uses the
  system clock/timezone.
- **Coordinates are available**: target coordinates (RA/Dec) are already
  supplied per planner row by the existing target list (the former
  enrichment blocker is resolved); Track A consumes them and never looks up
  coordinates itself. Rows can still legitimately lack coordinates.
- **Opposition presentation**: shown at date-level precision (e.g., month +
  day); the exact display form (absolute date vs relative "in N months") is
  a presentation decision deferred to design, but sorting is by
  soonest-next in all cases.
- **Moonrise/moonset excluded**: rise/set times require observer location →
  Track B, so the Track A moon summary deliberately omits them.
- **No processing**: the planner recommends and organizes only; it never
  processes, calibrates, or edits images (PixInsight boundary preserved).
- **Existing planner behaviors retained**: catalogue filtering, grouping,
  designation sort, and the usable-altitude setting continue unchanged;
  Track A only replaces the values feeding the moon/filter/opposition
  columns and adds the moon summary.

## Out of Scope (Track B and beyond)

- Observer location capture (settings, geolocation, per-root) and anything
  derived from it: altitude curves, max altitude, imaging time, visibility,
  rise/set/transit, moonrise/moonset, twilight times (dusk/dawn windows).
- Arbitrary-night planning (date picker), multi-night calendars, session
  scheduling.
- Telescopius-parity guidance modeling that weighs target type, surface
  brightness, or the user's filter inventory.
- Any image processing, stacking, or calibration (constitutional boundary).

# Plan criteria IPC contract: FROZEN v5

Status: **FROZEN v5** (2026-12-23, D-W182). It follows **v4** (2026-12-10, D-W178), which was
clarified as **v4.2** (D-W181). v5 adds site sky darkness ([Changes from v4](#changes-from-v4)). v4 makes a site
save's obstruction floor optional. v4.1 (D-W179) fixes which catalogs the migration upgrades. v4.2
seeds new Moon defaults. The rest is
v3 as clarified by D-W177. w1 builds the UI against this file; w2 implements it.
A wire change after freeze is the next version (v5) with a new decision entry, never an edit in place. A
clarification that changes no wire shape is listed under the clarifications of its version
([Clarifications of v4](#clarifications-of-v4), [of v3](#clarifications-of-v3)) with its own
decision entry.
Canonical copy: `specs/063-clean-rebuild-contract/contracts/plan-criteria-ipc.md` in the repo;
the hand-off copy is `/local/home/sjors/fleet/shared/beads-run/platevault/w2r3-plan-criteria-ipc.md`.
Decisions: D-W175 (the ruling), D-W176 (v3), D-W177 (v3 clarifications), D-W178 (v4), D-W179
(v4.1), D-W181 (v4.2) and D-W182 (v5) in `specs/063-clean-rebuild-contract/workflow-decisions.md`.

## Changes from v4

Owner's ruling of 2026-12-23 (epic `astro_plan-x39a3`, D-W182). v5 is a new version, not a
clarification: `SiteInput`, `ObservingSite` and `SiteBasis` gain fields, so the generated TS
changes. No command, error code or key is added. Every v4 request stays valid: a client that
sends neither new field keeps working.

1. **Sites carry sky darkness.** `bortleClass` (1 to 9) and `sqmOverride` (mag per square
   arcsecond), both optional, plus the read-only `effectiveSqm` and `sqmSource`
   ([Site sky darkness](#site-sky-darkness)).
2. **The Bortle table is a registry entry.** The nine classes, their SQM ranges and the
   representative values are typed constants exported through the bindings; the default assumed
   class is a library setting ([Site sky darkness](#site-sky-darkness)).
3. **No migration step.** The columns go into `planning.sql` in place, as the pre-release rule
   requires ([Migration](#migration), the sky darkness note).

## Clarifications of v4

v4.1, GPT review of PR #2073 at `969fcc2b`; conductor decisions of 2026-12-10, D-W179. No type,
field, key, command or error code changes: the generated TS is v4's.

1. **The migration upgrades from v29 only.** v4 asked for a catalog at the last released
   version to upgrade. That release, `rc/v0.7.0-rc.2`, is at schema 23. #2082 at `c3595eab`
   upgrades only from 29 (`UPGRADE_FROM = 29`, one step `29 => upgrade_from_29`). v29 is the
   supported baseline of the v30 step. A v29 catalog upgrades and keeps its data; a v23 catalog
   is refused and left unchanged, as D-W115 rules for any catalog older than the baseline
   ([Migration](#migration)). The landing-order rule is unchanged.

v4.2, owner's ruling of 2026-12-23, D-W181. No type, field, key, command or error code changes.

2. **The seeded Moon defaults change.** The seed value of `moon` in `PlanCriteriaValues::SEED`
   (the seed table under [Types](#types)) is the D-W181 set. The seed is data, so the wire shape is
   v4's. Existing libraries keep their stored curves; a new library and an invalid-band
   migration fallback take the new values ([Migration](#migration)).

## Changes from v3

v3 was frozen and replaced the same day (GPT review of PR #2073 at `771ede2a`; conductor
decisions of 2026-12-10, D-W178). v3 saved 0° whenever a site save left out the floor, so a
client that renamed a 10° site cleared its floor.

1. **`SiteInput.obstructionFloorDeg` is optional.** The Rust input is `Option<f64>` with serde
   default `None`, as PR #2082 ships it at `47838788` (`crates/platevault-model/src/planning.rs`
   lines 67-73). PR #2083 at `004229b4` still has `f64` with serde default 0 and moves to the
   `Option` input. The generated TypeScript reads `obstructionFloorDeg?: number | null` in both,
   but a missing or `null` floor now keeps the stored one on an edit
   ([Site obstruction floor](#site-obstruction-floor)).
2. `ObservingSite`, `SiteBasis` and `observing_sites` are unchanged: they always hold a number.

## Clarifications of v3

GPT review of PR #2073 at `a4e56b95`; conductor decisions of 2026-12-10, D-W177. No type, field,
key, command or error code changes: the generated TS is v3's. Each item fixes what an
implementation computes, sends or answers.

1. **Single-target export review is flat.** `CalendarExportReview` flattens its snapshot
   (`#[serde(flatten)]`), so a client reads `review.criteria` and `review.moonLimits`. The reply
   has no `snapshot` key ([Calendar export](#calendar-export)).
2. **Export checks the digest before emptiness.** A stale batch that recomputes empty answers
   `Conflict` with `LIBRARY_CRITERIA_ID` and the library revision. `InvalidInput` (field
   `query`) is only for an empty review that is unchanged. Neither opens the save dialog
   ([Calendar export](#calendar-export)).
3. **A context with no band plans no Moon limit.** A selected rig with no Filters strip band (a
   mono rig without filters) plans each night with no Moon rule. Its `moonLimits` is empty, and no
   winning band is reported. List, detail, windows and export agree
   ([No band in context](#no-band-in-context)).
4. **Override saves are shown as complete requests.** `moon` is required, a band present must be
   a curve, and an explicit `null` band is `InvalidInput`
   ([Override save](#override-save-and-revision)).
5. **Legacy reminders use the internal fixed-criterion calculator,** not the public
   `WindowQuery` ([Reminders](#reminders)).
6. **Schema version and landing order** for the criteria migration are fixed
   ([Migration](#migration)).
7. The 30° control of the altitude acceptance case is pinned to a night where the Moon cannot
   bind, and it compares named results, not whole replies ([Altitude](#altitude-site-floor-and-criteria)).

## Changes from v2

v2 was frozen and replaced the same day, before any client built against it (GPT review of PR
#2073 at `a8a9becc`; conductor decisions of 2026-12-10, D-W176).

1. **Visible is physical.** A Target is visible on a night when it is above the site's obstruction
   floor during that night's darkness window. The usable window is the separate, criteria-based
   part and can be empty while the Target is visible. `NightPlan` and `TargetRow` gain `visible`,
   and `NoWindowReason` gains `below_minimum_altitude`
   ([Altitude](#altitude-site-floor-and-criteria)).
2. **Library sites carry the floor.** `SiteInput`, `ObservingSite`, `SiteBasis` and the
   `observing_sites` table gain `obstructionFloorDeg` (default 0 for existing sites), shipped in
   the criteria migration ([Site obstruction floor](#site-obstruction-floor)).
3. **One criteria location per Targets reply.** `TargetsBasis.criteria` (the flat Moon rule) is
   removed; `TargetsPage.criteria` and `TargetDetail.criteria` are the effective criteria with
   sources. Computed nightly Moon limits have one named location in every reply: Targets,
   Tonight, the calendar, Project planning, windows and exports
   ([Where Moon limits are reported](#where-moon-limits-are-reported)).
4. **Reminders keep their sources.** A new activation stores the reviewed
   `EffectivePlanCriteria` (values, sources and revisions); enable checks the reviewed criteria
   revisions. A legacy fixed-Moon row carries no sources and reads back as `fixed_moon`
   ([Reminders](#reminders)).
5. **Both calendar exports are covered.** The Planned view's batch export
   (`PlanCalendarQuery`, `PlanCalendarReview`) takes optional criteria and reports them even with
   no snapshots. The digests cover the criteria and Moon limits; the export outcome is unchanged
   and carries none ([Calendar export](#calendar-export)).

## Changes from v1

v1 was frozen and replaced the same day, before any client built against it (GPT review of PR
#2073 at `3bd15446`).

1. Sites keep their obstruction floor for rise, set and visibility; the effective minimum
   altitude bounds usable imaging windows only ([Altitude](#altitude-site-floor-and-criteria)).
2. Every planning reply carries `EffectivePlanCriteria` with each field's source, the window
   basis included. Tonight, the calendar and `WindowBasis` change type. Computed per-night Moon
   limits are reported apart from the input curves ([Moon](#moon-input-curves-and-nightly-limits)).
3. Reminders have an old and a new stored shape with defined evaluation and read-back
   ([Reminders](#reminders)).
4. The legacy `projects_get` is out of scope; only `project_get` carries the criteria.
5. Migration keeps each valid old field, keeps the original rows, and takes the Moon from the
   catalog's workflow settings. `workflow_settings_save` loses `moonAvoidance`
   ([Migration](#migration)).
6. A Project override row is never deleted by clearing: a save replaces the whole override and
   raises its revision ([Override save](#override-save-and-revision)).
7. The library conflict identity is the fixed UUID `LIBRARY_CRITERIA_ID`, and conflicts are
   shown as wire fields.

## Owner ruling 2026-12-10 (binding, quoted)

> Planning criteria are min altitude, darkness, Moon and min duration (PlanCriteria in
> crates/platevault-model/src/planning.rs:296).
> - Settings holds a LIBRARY DEFAULT. It is seeded with fixed values so first run sets nothing:
>   30 degrees altitude, astronomical darkness, the current per-band Moon rules, 60 min minimum.
>   The owner can change them in Settings. This replaces the "every field is required, none
>   defaults" rule for the library value.
> - A PROJECT can override any field. An unset field inherits the library value. The override is
>   stored and exposed over IPC, and the EFFECTIVE criteria are included in the project and
>   planning reads.
> - Targets planning reads take OPTIONAL criteria from the caller, so the Targets page can filter
>   by them. The default is the project's effective values when opened from a project, else the
>   library value.
> - First-run setup no longer asks for criteria, and Start scan no longer depends on them.

## Types

Rust types live in `crates/platevault-model/src/planning.rs` with
`#[serde(rename_all = "camelCase")]` and `#[cfg_attr(feature = "wire", derive(specta::Type, schemars::JsonSchema))]`.
TS types are generated by specta into `apps/desktop/src/bindings/library-index.ts`; the TS below is
what generation must produce. `Band`, `Darkness`, `MoonAvoidance`, `MoonAvoidanceCurve`,
`MoonCriterion`, `NightMoonLimit`, `RigSelection` and `Revision` are the existing types
(`rig.rs:30`, `planning.rs:249`, `planning.rs:272`, `planning.rs:999`,
`workflow_settings.rs:279,321`, `lib.rs:161`).

### `PlanCriteriaValues`: a full criteria set

```rust
pub struct PlanCriteriaValues {
    /// Geometric altitude above a flat horizon, without refraction, in [0, 90).
    /// Bounds usable imaging windows only; see "Altitude".
    pub min_altitude_deg: f64,
    pub darkness: Darkness,
    /// The input Moon rule of every band: one Moon-avoidance curve per band (spec 047 FR-009/010).
    pub moon: MoonAvoidance,
    /// Shortest window kept after inward rounding, 1 to 1440.
    pub min_duration_minutes: u32,
}
```

```ts
export type PlanCriteriaValues = {
  minAltitudeDeg: number
  darkness: "civil" | "nautical" | "astronomical"
  moon: MoonAvoidance // { L, R, G, B, Ha, SII, OIII: { distanceDeg: number; widthDays: number } }
  minDurationMinutes: number
}
```

Validation is `PlanCriteria::validate` for the scalar fields and `MoonAvoidance::validate` for
`moon`; a failure is `InvalidInput` naming the field (D-W171), for example `minAltitudeDeg`,
`minDurationMinutes`, or `moon.OIII.distanceDeg`.

The seed (`PlanCriteriaValues::SEED`, a `const`):

| Field | Seed |
| --- | --- |
| `minAltitudeDeg` | `30` |
| `darkness` | `"astronomical"` |
| `moon` | `MoonAvoidance::default()`, amended by D-W181 (2026-12-23): R 60°/10 d; G, L 100°/14 d; B 160°/16 d; Ha 50°/4 d; SII 55°/4 d; OIII 80°/4 d. The code copy is the typed registry entry (bead lliwo); the spec copy is spec 047 `data-model.md` "Default table"; the golden test (bead cxfqb) pins them together. This row repeats the numbers as a pointer |
| `minDurationMinutes` | `60` |

### `PlanCriteriaOverride`: a project's overrides

```rust
pub struct PlanCriteriaOverride {
    pub min_altitude_deg: Option<f64>,
    pub darkness: Option<Darkness>,
    /// Only the bands the project overrides; a band left out inherits.
    pub moon: MoonAvoidanceOverride,
    pub min_duration_minutes: Option<u32>,
}

pub struct MoonAvoidanceOverride {
    // Each band: `#[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]`,
    // where `present` decodes a `MoonAvoidanceCurve` and wraps it in `Some`. A key left out is
    // `None` (inherit); a key sent as `null` fails to decode (`InvalidInput`, field `moon.<band>`).
    #[serde(rename = "L", ...)]    pub l: Option<MoonAvoidanceCurve>,
    #[serde(rename = "R", ...)]    pub r: Option<MoonAvoidanceCurve>,
    #[serde(rename = "G", ...)]    pub g: Option<MoonAvoidanceCurve>,
    #[serde(rename = "B", ...)]    pub b: Option<MoonAvoidanceCurve>,
    #[serde(rename = "Ha", ...)]   pub ha: Option<MoonAvoidanceCurve>,
    #[serde(rename = "SII", ...)]  pub sii: Option<MoonAvoidanceCurve>,
    #[serde(rename = "OIII", ...)] pub oiii: Option<MoonAvoidanceCurve>,
}
```

```ts
export type PlanCriteriaOverride = {
  minAltitudeDeg: number | null
  darkness: "civil" | "nautical" | "astronomical" | null
  moon: Partial<Record<"L" | "R" | "G" | "B" | "Ha" | "SII" | "OIII", MoonAvoidanceCurve>>
  minDurationMinutes: number | null
}
```

`null` (or a band key left out) means inherit. Every set value is validated as in
`PlanCriteriaValues`. An override with every field unset is valid and plans like "no override";
its stored row and revision stay (see [Override save](#override-save-and-revision)).

How each part of a saved override decodes (`project_save_plan_criteria`, decoded at the IPC
boundary with the field path, unknown keys refused):

| Sent | Meaning |
| --- | --- |
| `minAltitudeDeg`, `darkness` or `minDurationMinutes` as `null`, or the key left out | that field inherits |
| a band key left out of `moon` | that band inherits |
| a band key in `moon` with a curve | that band is overridden |
| a band key in `moon` as `null` | `InvalidInput`, field `moon.<band>` (for example `moon.Ha`) |
| no `moon` key, or `moon: null` | `InvalidInput`, field `moon` |

A refused save stores nothing: the previous override and its revision stay.

### `CriteriaSource` and `EffectivePlanCriteria`

```rust
#[serde(rename_all = "snake_case")]
pub enum CriteriaSource { Library, Project, Request }

pub struct CriteriaSources {
    pub min_altitude_deg: CriteriaSource,
    pub darkness: CriteriaSource,
    /// One source per band, keyed like `MoonAvoidance`.
    pub moon: BandSources, // { L, R, G, B, Ha, SII, OIII: CriteriaSource }
    pub min_duration_minutes: CriteriaSource,
}

pub struct EffectivePlanCriteria {
    pub values: PlanCriteriaValues,
    pub sources: CriteriaSources,
    /// The library row's revision the values were merged from.
    pub library_revision: Revision,
    /// The Project the values were merged for; absent for a library-only read.
    pub project_id: Option<Uuid>,
    /// That Project's override revision (0 before its first save); absent when `project_id` is.
    pub override_revision: Option<Revision>,
}
```

```ts
export type CriteriaSource = "library" | "project" | "request"
export type EffectivePlanCriteria = {
  values: PlanCriteriaValues
  sources: {
    minAltitudeDeg: CriteriaSource
    darkness: CriteriaSource
    moon: Record<"L" | "R" | "G" | "B" | "Ha" | "SII" | "OIII", CriteriaSource>
    minDurationMinutes: CriteriaSource
  }
  libraryRevision: number
  projectId: string | null
  overrideRevision: number | null
}
```

### Merge rule

Field by field: a set override field wins, an unset one takes the library value. The Moon merges
**per band, each band's curve as a whole**: a project that sets OIII gets its own OIII
`{distanceDeg, widthDays}` and every other band's library curve. Distance and width are never
merged separately, because the pair is one Lorentzian. A project's distance with the library's
width would be a curve neither the owner nor the project set. The merge is per band, not for the
Moon as a whole, because a narrowband project changes only the bands it shoots.

The effective values are validated as a whole after the merge; they always pass when both inputs
passed, since every field is validated on its own.

Caller criteria on a read (`TargetsQuery.criteria`, `ProjectPlanningQuery.criteria`,
`WindowQuery.criteria`) replace the merged values for that read only; they are never stored. The
reply echoes them as `criteria.values`. Each field whose value differs from the merged value it
replaces has source `request`; a field equal to it keeps that value's `library` or `project`
source. Caller values are validated like a save; an invalid value is `InvalidInput` naming the
field under `criteria` (for example `criteria.minAltitudeDeg`), and the read returns nothing.

### Altitude: site floor and criteria

Two altitude limits exist and stay separate (spec 044 FR-018):

| Limit | Where it lives | What it bounds |
| --- | --- | --- |
| Site obstruction floor (`obstructionFloorDeg`, per library site, default 0°; see [Site obstruction floor](#site-obstruction-floor)) | the site | rise and set, **visibility**, Moon-up; refraction applies at the true horizon |
| Effective `minAltitudeDeg` | `EffectivePlanCriteria.values` | usable imaging windows only: a window sample counts when the target is at or above `max(obstructionFloorDeg, minAltitudeDeg)` |

**Visible** is physical: a Target is visible on a night when any altitude sample inside that
night's darkness window (at the effective `darkness` level) is at or above the site's obstruction
floor. It does not read `minAltitudeDeg`. The **usable window** is the separate, criteria-based
part: the darkness window, the effective minimum altitude, the Moon rule and the minimum duration.
A visible Target can have no usable window.

| Field | Meaning |
| --- | --- |
| `NightPlan.visible: bool` (new) | visible on that night, as above |
| `TargetRow.visible: bool \| null` (new) | visible on the page's night; `null` exactly when `unknownReason` is set |
| `NoWindowReason::TargetNeverAbove` (`target_never_above`) | never above the site floor in the darkness window: `visible` is false |
| `NoWindowReason::BelowMinimumAltitude` (`below_minimum_altitude`, new) | visible, but never at or above the effective minimum altitude in the darkness window |

The other reasons (`never_dark`, `moon_excluded`, `shorter_than_minimum`, `no_overlap`) keep their
meaning and imply nothing about `visible`, except that `never_dark` means `visible` is false.

Raising a Project's minimum altitude to 45° shortens its usable windows and changes no rise or
set time and no `visible` flag.

Acceptance case (w2 tests it through the site API, not only the window calculator): save a
library site with `obstructionFloorDeg: 10` through `planning_save_site`; `planning_list_sites`
reads 10 back. A Target whose peak altitude in the darkness window is 35°, planned for a Project
whose minimum altitude is 45°: `planning_compute_windows` answers that night with
`visible: true`, `windows: []` and `noWindowReason: "below_minimum_altitude"`, and
`planning_target_rows` for the Project answers `visible: true` and `imgTimeMinutes: 0`. With the
library's 30°, the same night has a window, and its start and end are where the Target crosses
30°. The rise and set times are where it crosses 10° in both cases. With the floor saved back to
0, both reads are unchanged except rise and set.

Acceptance case for an edit without the floor (w2 tests it through `planning_save_site` and
`planning_list_sites`): save a site with `obstructionFloorDeg: 10`. Rename it by a save at its
revision whose request leaves the floor out. The reply and a fresh `planning_list_sites` read
the new name, 10° and the revision one higher. Save it again with `obstructionFloorDeg: 0`: it
reads 0° at the next revision. A create that leaves the floor out reads 0°. A save sending 90
or -1 answers `InvalidInput` with field `obstructionFloorDeg`, and the site reads back with its
floor and revision unchanged.

The night is pinned so only the altitude can bind: its darkness window lasts at least 120
minutes, the Target is above 30° for at least 60 of them, and the Moon is below the horizon for
the whole darkness window, so no band's curve removes any of it. Saving the floor raises the site
revision and changes `SiteBasis`, so the test compares the named results (`visible`, `windows`
start and end, `noWindowReason`, rise and set, `imgTimeMinutes`), never whole replies.

### Site obstruction floor

The library site is the rebuilt planner's only site store. It gains the floor:

| Item | Change |
| --- | --- |
| `SiteInput` (`planning.rs`) | `obstructionFloorDeg?: number \| null` (`Option<f64>`, serde default `None`); when present, validated finite and in [0, 90), else `InvalidInput` with field `obstructionFloorDeg` |
| `ObservingSite` | `obstructionFloorDeg: number`, as stored |
| `SiteBasis` | `obstructionFloorDeg: number`, so every basis names the floor it was computed under |
| `observing_sites` | column `obstruction_floor_deg REAL NOT NULL DEFAULT 0 CHECK (obstruction_floor_deg >= 0 AND obstruction_floor_deg < 90)` |

- **Save:** `planning_save_site` writes it with the other fields over the site revision, which
  rises by one. A save that changes only the floor is a site change like any other: it moves the
  site's reminder subscriptions to `needs_reconfirmation` (`SiteSaved.needsReconfirmation`).
  The floor in a save request has four cases:

  | Request | Create (no site id) | Edit (existing site) |
  | --- | --- | --- |
  | field left out, or `null` | saves 0° | keeps the stored floor |
  | a number in [0, 90) | saves it | saves it |
  | `0` | saves 0° | clears it to 0° |
  | not finite, below 0, or 90 and above | `InvalidInput` naming `obstructionFloorDeg`; nothing is written | `InvalidInput` naming `obstructionFloorDeg`; the stored site and its revision stay |

  A client that edits other fields and does not show the floor leaves it out. The sites dialog
  sends it only when the user changes it.
- **Read:** `planning_list_sites` and every `SiteBasis` return the stored value.
- **Compute:** rise, set, `visible` and Moon-up use it, and a usable sample is at or above
  `max(obstructionFloorDeg, minAltitudeDeg)`.
- **Old sites:** the criteria migration adds the column with `DEFAULT 0`, so every existing site
  reads 0 and plans as before.
- **No mapping to the legacy store:** the spec-018 settings site list (`minHorizonAltDeg` in
  `crates/app/settings`) is not read or written by the rebuilt planner, and nothing copies
  between the two stores.

### Moon: input curves and nightly limits

`criteria.values.moon` is always the **input**: the seven curves the read was planned under.
A computed per-night Moon limit (the band curve chosen that night, evaluated at that night's
Moon age) is **output** and is reported only as `NightMoonLimit` entries
(`{ night, band, moon: MoonCriterion }`, `planning.rs:999`) in a reply's `moonLimits` list, never
folded into `criteria`. Every window computation plans each night under the curves of the bands
in context (`WindowQuery.moonCurves`; absent = all seven bands, keeping the band that leaves the
most window time, as the Targets list with no rig does today, `targets_list.rs` `targets_rigs`,
`RigSelection::None` → `BANDS`). A selection whose strip has no band plans under no Moon rule
(see [No band in context](#no-band-in-context)). No read takes a flat Moon criterion any more.
`MoonCriterion` and the flat `PlanCriteria` stay as internal compute types, and as the stored
shape of legacy reminders.

### No band in context

"No band in context" is a rig selection whose Filters strip has no band: a selected mono rig
with no filters (`RigSelection::Rig` whose strip is empty). It differs from "no rig"
(`RigSelection::None`, `moonCurves` absent), which plans all seven bands.

| Read | No rig (`RigSelection::None`) | Rig with no band |
| --- | --- | --- |
| Moon rule each night | the band of the seven that leaves the most window time | none: `MoonCriterion::None`. Windows are bounded by darkness, the effective minimum altitude and the minimum duration only |
| `moonLimits` | one per band (Targets page, detail) or one per night (windows, snapshots) | empty, `[]`. No band is reported as the winner |
| `noWindowReason` | any | never `moon_excluded` |
| `TargetRow.bands` | seven | empty |
| `criteria.values.moon` | the seven input curves | the seven input curves, unused that read; their sources as usual |

The Targets row, `targets_get` under the same context, `planning_compute_windows` with
`moonCurves` set to that rig, and both calendar exports of that query compute the same windows
the same way: `imgTimeMinutes` is the sum of those windows, and an export snapshot holds them with
`moonLimits: []`. A preset that reads Moon-down minutes (Galaxies dark sky) still reads them from
the Moon's altitude; it is a filter, not the window's Moon rule.

Acceptance case (w2 tests it): at one site and night, a night when the Moon is up and every
band's curve removes some window time. No rig: `moonLimits` holds seven entries and the windows
are those of the winning band. A selected mono rig with no filters: `bands: []`,
`moonLimits: []`, `imgTimeMinutes` greater than the no-rig row's, and
`planning_compute_windows` with that rig answers the same windows and `moonLimits: []`.

### Where Moon limits are reported

A band's limit on a night depends only on the band's input curve and that night's Moon age, so
every limit is one `NightMoonLimit` naming its `night` and `band`. Each reply has exactly one
location for them, and no reply folds a limit into `criteria`:

| Reply | Location | Entries |
| --- | --- | --- |
| `TargetsPage` (`planning_target_rows`) | `TargetsPage.moonLimits` (new) | one per band in `TargetsPage.bands`, for `basis.night`; empty when `basis` is absent |
| `TargetDetail` (`targets_get`) | `TargetDetail.moonLimits` (new) | as the page under the same context |
| `Tonight` (`planning_tonight`) | `Tonight.moonLimits` (new) | one per band, all seven, for `night`; empty when `night` is absent. A `GoalGrade` names its `band`; its limit is that band's entry |
| `PlanningCalendar` (`planning_calendar`) | `CalendarNight.moonLimits` (new) | one per band, all seven, for that `CalendarNight.night` |
| `ProjectPlanning` (`planning_project_windows`) | `ProjectPlanning.moonLimits` (new) | one per planned night and band of the Project's goals; empty without a site |
| `WindowSet` (`planning_compute_windows`) | `WindowSet.moonLimits` (new) | one per planned night: the band in context that left the most window time that night; empty with [no band in context](#no-band-in-context) |
| `CalendarSnapshot` (both exports) | `CalendarSnapshot.moonLimits` (kept) | as `WindowSet`, per snapshot |
| `ReminderReview` | `ReminderReview.moonLimits` (new) | as `WindowSet`, for the nights `upcoming` covers |

Acceptance case (w2 tests it): the library holds Ha `{distanceDeg: 50, widthDays: 4}` and OIII
`{distanceDeg: 80, widthDays: 4}` (the seed), and a night has a 10-day-old Moon. With no rig,
`planning_target_rows` for that night answers two different entries for Ha and OIII in
`moonLimits`, each with its own band and the page's night. `targets_get` for a row of that page
answers the same two entries. `planning_tonight` and the calendar's night for the same date
answer the same Ha and OIII limits. A Ha goal and an OIII goal in Tonight's `goals` are each
graded under their own band's entry.

## Commands

All are `#[tauri::command] #[specta::specta]` in `apps/desktop/src-tauri/src/commands/observing_plans.rs`
unless named otherwise, return `Reply<T>` and fail with `ErrorResponse` (`crates/platevault-model/src/lib.rs:356`).

### New

| Command | Args | Returns | Errors |
| --- | --- | --- | --- |
| `planning_library_criteria` | none | `LibraryPlanCriteria` | `PersistenceFailure` (catalog unreadable) |
| `planning_save_library_criteria` | `criteria: PlanCriteriaValues`, `expectedRevision: Revision` | `LibraryPlanCriteria` | `InvalidInput` naming the field; `Conflict` for a stale revision; nothing stored on either |
| `planning_reset_library_criteria` | `expectedRevision: Revision` | `LibraryPlanCriteria` (the seed at the next revision) | `Conflict` as above |
| `project_plan_criteria` (in `commands/project_goals.rs`) | `projectId: Uuid` | `ProjectPlanCriteria` | `NotFound` (unknown Project); `PersistenceFailure` |
| `project_save_plan_criteria` (in `commands/project_goals.rs`) | `projectId: Uuid`, `override: PlanCriteriaOverride`, `expectedRevision: Revision` | `ProjectPlanCriteria` | `NotFound`; `InvalidInput` naming the field (`moon.Ha.widthDays`); `Conflict` for a stale override revision; a Closed or Archived Project is `InvalidInput` with field `projectId` |

Conflicts on the wire (`ErrorResponse`, other fields at their empty values):

| Save | `code` | `identity` | `currentRevision` |
| --- | --- | --- | --- |
| library criteria | `"conflict"` | `LIBRARY_CRITERIA_ID` = `7a3c51e0-0072-5000-8000-000000000004` (a `const` beside `HOME_CRITERIA_ID` in `crates/persistence/library/src/planning.rs`) | the stored library revision |
| Project override | `"conflict"` | the `projectId` | the stored override revision |

```rust
pub struct LibraryPlanCriteria { pub criteria: PlanCriteriaValues, pub revision: Revision }
pub struct ProjectPlanCriteria {
    pub project_id: Uuid,
    /// What the project stores; every field unset when it overrides nothing.
    pub r#override: PlanCriteriaOverride,
    /// The override's own revision: 0 until the first save. Saving it stales no
    /// other Project edit, and no Project edit stales it.
    pub revision: Revision,
    pub effective: EffectivePlanCriteria,
}
```

```ts
export type LibraryPlanCriteria = { criteria: PlanCriteriaValues; revision: number }
export type ProjectPlanCriteria = {
  projectId: string
  override: PlanCriteriaOverride
  revision: number
  effective: EffectivePlanCriteria
}
```

A library catalog always reads a criteria row (seeded at migration or catalog creation at
revision 1), so `planning_library_criteria` never answers "none".

### Override save and revision

`project_save_plan_criteria` **replaces** the whole stored override with the one sent: every
field and every Moon band. A field sent `null`, or a band left out of `moon`, inherits again
after the save, whatever was stored before. To clear one band, send the override without that
band key; to clear everything, send every field `null` and `moon: {}`.

The override row, once written, is kept until its Project is deleted; clearing never deletes it.
Each successful save, a clearing save included, stores revision `expectedRevision + 1`. So:

| Step | Sent `expectedRevision` | Sent `override` | Result |
| --- | --- | --- | --- |
| A reads the Project (no row) | | | `revision: 0` |
| B saves altitude 45 | 0 | `{"minAltitudeDeg": 45, "darkness": null, "moon": {}, "minDurationMinutes": null}` | revision 1 |
| B sends a `null` band | 1 | `{"minAltitudeDeg": 45, "darkness": null, "moon": {"Ha": null}, "minDurationMinutes": null}` | `InvalidInput`, field `moon.Ha`; the override stays altitude 45 at revision 1 |
| B clears | 1 | `{"minAltitudeDeg": null, "darkness": null, "moon": {}, "minDurationMinutes": null}` | revision 2, every source `library` |
| A saves nautical | 0 | `{"minAltitudeDeg": null, "darkness": "nautical", "moon": {}, "minDurationMinutes": null}` | `Conflict`, `identity` = the projectId, `currentRevision: 2`; nothing stored |

The whole command argument is `{projectId, override, expectedRevision}`. A scalar key may also be
left out (it inherits like `null`); `moon` may not. Acceptance case (w2 tests it): after B's
revision-1 save, a save with `moon: {"Ha": null}` and one with no `moon` key each answer
`InvalidInput` naming `moon.Ha` and `moon`, and `project_plan_criteria` then reads the same
override (altitude 45) at revision 1.

### Removed

| Command or key | Replaced by |
| --- | --- |
| `planning_home_criteria` | `planning_library_criteria` |
| `planning_save_home_criteria` | `planning_save_library_criteria` |
| settings key `plannerMoonAvoidance` (scope `planner`, `commands/settings.rs:97`) | `moon` of the library criteria; `settings_update` with that key answers `InvalidInput` with field `key` |
| `WorkflowSettings.moonAvoidance` (`workflow_settings.rs:408`), saved by `workflow_settings_save` | `moon` of the library criteria; see [Migration](#migration) |
| `HomeCriteria` type (`planning.rs:177`) | `LibraryPlanCriteria` |
| `PlanningUnknownReason::NoCriteria` (`targets_list.rs:297`) and `Tonight`/`PlanningCalendar` `no_criteria` | nothing: criteria always exist |

### Changed reads: effective criteria and optional caller criteria

Every planning reply below carries `criteria: EffectivePlanCriteria`: the values it was computed
under and each field's source.

| Command | Request change | Response change |
| --- | --- | --- |
| `project_get` (`commands/project_goals.rs:33`) | none | `Project` gains `planCriteria: EffectivePlanCriteria` |
| `planning_project_windows` (`observing_plans.rs:385`) | `ProjectPlanningQuery.criteria: PlanCriteriaValues \| null` (was required `PlanCriteria`); absent = the Project's effective criteria | `ProjectPlanning` gains `criteria: EffectivePlanCriteria` and `moonLimits` |
| `planning_target_rows` (`commands/targets_list.rs`) | `TargetsQuery.criteria: PlanCriteriaValues \| null`, new, serde default null; absent = the effective criteria of `projectId` when set, else the library's | `TargetsPage` gains `criteria: EffectivePlanCriteria` (always present, with or without a site) and `moonLimits`; `TargetsBasis.criteria` (flat `PlanCriteria`) is **removed**; `TargetRow` gains `visible` |
| `targets_get` (`commands/targets_list.rs:35`) | via `context: TargetsQuery`, same rule | `TargetDetail` gains `criteria: EffectivePlanCriteria` and `moonLimits`, as the page; its `basis` loses `criteria` as above |
| `planning_tonight` (`observing_plans.rs:351`) | none (Home uses the library value) | `Tonight.criteria: EffectivePlanCriteria` (was `Option<PlanCriteria>`), every source `library`; `Tonight` gains `moonLimits` |
| `planning_calendar` (`observing_plans.rs:369`) | none (library value) | `PlanningCalendar.criteria: EffectivePlanCriteria` (was `Option<PlanCriteria>`), every source `library`; each `CalendarNight` gains `moonLimits` |
| `planning_compute_windows` (`observing_plans.rs:155`) | `WindowQuery.criteria: PlanCriteriaValues \| null` (was required `PlanCriteria`); new `WindowQuery.projectId: Uuid \| null`, serde default null; absent criteria = the effective criteria of `projectId` when set, else the library's | `WindowSet.basis.criteria: EffectivePlanCriteria` (was `PlanCriteria`); `WindowSet` gains `moonLimits: NightMoonLimit[]`, one per planned night; `NightPlan` gains `visible` |
| `planning_review_calendar_export`, `planning_export_calendar`, `planning_review_plan_calendar_export`, `planning_export_plan_calendar` | see [Calendar export](#calendar-export) | see there |
| reminder commands | see [Reminders](#reminders) | see there |
| `planning_save_site`, `planning_list_sites` | `SiteInput.obstructionFloorDeg?: number \| null` (left out keeps the stored floor on an edit) | `ObservingSite` and `SiteBasis` gain `obstructionFloorDeg`; see [Site obstruction floor](#site-obstruction-floor). v5: `SiteInput` also takes `bortleClass?` and `sqmOverride?`, and both outputs gain `bortleClass`, `sqmOverride`, `effectiveSqm` and `sqmSource`; see [Site sky darkness](#site-sky-darkness) |

The legacy `projects_get` (`commands/projects.rs:75`) is **out of scope**: it reads the spec-013
project store through `AppState` and returns `ProjectDetailDto` (`crates/contracts/core/src/projects_v2.rs:172`)
with `ContractError`. Those projects are not Library Projects and have no override.
`ProjectDetailDto` gains no criteria field, and the Projects page reads criteria with
`project_get` or `project_plan_criteria`.

## Reminders

A reminder subscription keeps the criteria the user confirmed at activation, with their sources
(PLAN-FR-06). Two stored shapes exist in `reminder_subscriptions.criteria`:

| Shape | Stored JSON | Written by | Evaluated as |
| --- | --- | --- | --- |
| legacy, fixed Moon | `PlanCriteria` (`{minAltitudeDeg, darkness, moon: MoonCriterion, minDurationMinutes}`) | activations before this change | every night under its fixed `moon` criterion, by the internal fixed-criterion calculator (below) |
| curves | `{ "kind": "moon_curves", "criteria": EffectivePlanCriteria }` | every activation after this change | each night under the stored `criteria.values` curves of all seven bands, keeping the band that leaves the most window time |

A stored value is the curves shape when it is an object with `kind: "moon_curves"`; any other
object is read as the legacy shape. Neither is ever rewritten into the other: no migration
touches `reminder_subscriptions`.

**The fixed-criterion calculator.** A legacy row cannot go through the public `WindowQuery`: in
v3 its `criteria` is `PlanCriteriaValues` and an absent `moonCurves` plans all seven curves. The
legacy row is planned by an internal calculator that takes the stored flat `PlanCriteria` and no
curves (today `planning::compute_windows_under` with an empty curve list, which applies
`criteria.moon` to every night). It is a core function, not an IPC request: no command takes a
flat `PlanCriteria`. The same calculator, under `MoonCriterion::None`, plans a
[context with no band](#no-band-in-context).

```rust
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ReminderCriteria {
    /// A subscription activated before D-W175: one Moon separation every night.
    /// Its sources were never recorded, so it carries none.
    FixedMoon { criteria: PlanCriteria },
    /// A subscription activated under D-W175: one curve per band, with the sources
    /// and revisions the user reviewed.
    MoonCurves { criteria: EffectivePlanCriteria },
}
```

```ts
export type ReminderCriteria =
  | { kind: "fixed_moon"; criteria: PlanCriteria }
  | { kind: "moon_curves"; criteria: EffectivePlanCriteria }
```

**Legacy rows have no provenance.** `fixed_moon` has no `sources`, `libraryRevision`,
`projectId` or `overrideRevision`, and no reply invents them: no default source, no current
library revision, no conversion to curves. A client shows a `fixed_moon` subscription as "set
before criteria sources were recorded" with its own fixed separation.

**What activation records.** The sources and revisions are those of the review:

1. `ReminderInput` gains `projectId: Uuid | null` (serde default null) and its `criteria` becomes
   `PlanCriteriaValues` (was `PlanCriteria`). Review merges the base exactly as a planning read
   does (the Project's effective criteria when `projectId` is set, else the library's) and labels
   each field by the [merge rule](#merge-rule): equal to the base keeps the base's `library` or
   `project` source; a differing field is `request`.
2. `planning_review_reminders` returns `ReminderReview.criteria: ReminderCriteria`, always
   `moon_curves` with that `EffectivePlanCriteria`.
3. `EnableReminders` gains `libraryRevision: Revision` and `overrideRevision: Revision | null`,
   copied from the review's `criteria`. Enable merges again and commits only when both still
   match; otherwise it answers `Conflict` and stores nothing. The conflict's `identity` is
   `LIBRARY_CRITERIA_ID` with the library revision, or the `projectId` with the override revision,
   the library checked first.
4. Enable stores `{kind: "moon_curves", criteria}` with exactly the reviewed values, sources,
   `libraryRevision`, `projectId` and `overrideRevision`.

| Command | Change |
| --- | --- |
| `planning_review_reminders` | as above; `ReminderReview` gains `moonLimits: NightMoonLimit[]` for the nights its `upcoming` covers |
| `planning_enable_reminders` | as above. Enable over a legacy subscription means the user confirmed new values; it replaces the legacy value at the next revision |
| `planning_disable_reminders` and every state change other than enable | keep the stored criteria byte for byte, either shape |
| `planning_reminder_status` | `ReminderSubscription.criteria: ReminderCriteria` (was `PlanCriteria`), as stored: a legacy row reads back `fixed_moon` with its own separation and no sources; a new one reads back `moon_curves` with its own values, sources and revisions. Status computes upcoming reminders under that shape |

No reminder read substitutes the library's or a Project's current criteria, sources or revisions
for the stored ones. A later library or Project change affects only activations made after it.

Acceptance cases (w2 tests both):

- Legacy: a subscription stored with `moon: {kind: "min_separation", minSeparationDeg: 40}`.
  `planning_reminder_status` returns `{kind: "fixed_moon", criteria: {…, moon: {kind:
  "min_separation", minSeparationDeg: 40}}}` with no `sources` key. Its windows use a fixed 40°
  limit every night, whatever the library curves are. After a library save it reads the same.
  The test picks a night where the two rules differ: the 40° separation keeps a window that the
  effective curves remove, or the reverse. Status's upcoming windows for that night equal the
  fixed-criterion calculator's under the stored 40° rule, and differ from
  `planning_compute_windows` for the same Target, site and night with no rig.
- New: the library at revision 1 at the seed; Project P overrides OIII to
  `{distanceDeg: 30, widthDays: 3}` (override revision 1). An activation for P sends Ha
  `{distanceDeg: 90, widthDays: 12}` and every other field at P's effective value. Status returns
  `moon_curves` with those values, sources OIII `project`, Ha `request`, every other field
  `library`, `libraryRevision: 1`, `projectId: P`, `overrideRevision: 1`. It returns exactly the
  same values **and sources** at three points: after enable, after disable and re-enable with the
  same review, and after a library save that changes L to 100°/12 d (library revision 2).
- Stale review: review as above, then a library save, then enable with `libraryRevision: 1`:
  `Conflict`, `identity` `LIBRARY_CRITERIA_ID`, `currentRevision: 2`; nothing stored.

## Calendar export

Both exports are read-only reviews followed by an export that repeats the request with the
review's digest. The digest binds what the user reviewed: the criteria with their sources and
revisions, the Moon limits and the windows.

| Path | Request | Review reply | Export reply |
| --- | --- | --- | --- |
| one Target (`planning_review_calendar_export`, `planning_export_calendar`) | `ExportSelection { query: WindowQuery, windowKeys }`; `query` is the v3 `WindowQuery` (optional `criteria`, optional `projectId`) | `CalendarExportReview`, **flat**: the `CalendarSnapshot` fields at the top level (`#[serde(flatten)]`) beside `snapshotDigest` and `suggestedFileName`, with no `snapshot` key. `review.criteria: EffectivePlanCriteria` (was `PlanCriteria`); `review.moonLimits` one per planned night | `CalendarExportOutcome`, **unchanged**: `{saved: false}` or `{saved: true, path, byteCount, sha256, windowCount}` |
| Planned view, every Planned Target (`planning_review_plan_calendar_export`, `planning_export_plan_calendar`) | `PlanCalendarQuery.criteria: PlanCriteriaValues \| null` (was required `PlanCriteria`), serde default null; absent = the library's (the Planned view has no Project). `for_target` copies it into each `WindowQuery.criteria` with `projectId` null | `PlanCalendarReview` gains `criteria: EffectivePlanCriteria`, present with or without snapshots; each snapshot carries the same `criteria` and its own Target's `moonLimits` | `CalendarExportOutcome`, unchanged |

- **Digest.** The single digest is SHA-256 over the canonical JSON of the snapshot (the reply
  without `snapshotDigest` and `suggestedFileName`), `criteria` and `moonLimits` included. The
  batch digest is SHA-256 over the canonical JSON of `{criteria, snapshots}` (today it covers
  `snapshots` only), so a review with no snapshots still binds its criteria.
- **Export.** Both exports recompute the review from the request before the save dialog opens,
  and check in this order, stopping at the first that applies. None of them opens the dialog or
  writes a file.
  1. Single path only: a reviewed window key missing from the recomputed windows answers
     `WindowConflict` as today (the key, the site and the Target's current revision).
  2. The recomputed digest differs from the one sent: `Conflict`. Its identity is the Target and
     its revision on the single path. On the batch path it is the first recomputed snapshot's
     Target and revision, or, when the recomputed batch is empty, `LIBRARY_CRITERIA_ID` with the
     current library revision.
  3. Batch path only: the digest matches and the batch is empty: `InvalidInput` with field
     `query`. This is only for an empty review the user saw unchanged.

  A library or Project criteria save between review and export changes the recomputed
  `criteria` revisions, so it answers step 1 or step 2, even when the request carried every value.
- **Outcome.** `CalendarExportOutcome` carries no criteria and no limits. The reviewed snapshot
  is the record of what was exported: export writes only when the recomputed snapshot has the
  reviewed digest, and the `.ics` holds exactly that snapshot's windows. A canceled dialog writes
  nothing and answers `{saved: false}`.

Acceptance cases (w2 tests them on both paths):

- The single review's serialized JSON has top-level keys `criteria`, `moonLimits`, `windows`,
  `snapshotDigest` and `suggestedFileName`, and no `snapshot` key. The test reads the JSON object
  the command returns, not Rust fields.
- Review, then export with the digest and no change: the file holds the reviewed windows and
  `windowCount` equals the review's.
- Review, then a library save that changes OIII, then export with the old digest: `Conflict`,
  nothing written.
- Review with explicit `criteria` whose OIII differs from the library: the snapshot's OIII source
  is `request` and its `moonLimits` use that curve; export with that digest writes.
- Batch review with no Planned Target in the nights: `snapshots: []`, `criteria` present (every
  source `library`); export with that digest and no change answers `InvalidInput` with field
  `query`.
- Batch review with one Planned Target and one window, then a library save that raises
  `minAltitudeDeg` until that window is gone, then export with the old digest: `Conflict` with
  `identity` `LIBRARY_CRITERIA_ID` and `currentRevision` the new library revision. Not
  `InvalidInput`.
- In each refused export above, the save dialog is not opened and no file is written: the test
  uses a dialog stub that records calls and checks the target path does not exist.

### Site sky darkness

A site's sky darkness feeds the Moon exposure penalty (spec 047 FR-021). The user sets a Bortle
class (a dropdown) and may enter a measured SQM that overrides it. Both are optional. The Rust
type is `Option<Option<T>>` on `SiteInput` (a missing key, `null` and a value are three
different requests; shortcut: a serde double-option helper, specta must still render
`T | null | undefined`, and if it cannot, `bortleClass` and `sqmOverride` become a tagged patch
type in v6).

| Item | Change |
| --- | --- |
| `SiteInput` | `bortleClass?: number \| null` (integer 1 to 9) and `sqmOverride?: number \| null` (finite, in the registry's override range) |
| `ObservingSite` | `bortleClass: number \| null`, `sqmOverride: number \| null`, as stored; `effectiveSqm: number` and `sqmSource: "override" \| "bortle" \| "assumed"`, derived on read |
| `SiteBasis` | the same four fields, so a basis names the darkness it was computed under and a changed assumed class changes the basis |
| `observing_sites` | `bortle_class INTEGER NULL CHECK (bortle_class BETWEEN 1 AND 9)`, `sqm_override REAL NULL` (no range CHECK: the range is a registry constant) |

- **Effective SQM:** one Rust function, `ObservingSite::effective_sqm(assumed_class)`:
  1. `sqmOverride` set: its value, source `override`.
  2. else `bortleClass` set: that class's representative SQM from the registry, source `bortle`.
  3. else the representative SQM of the library's assumed class, source `assumed`.

  The UI never recomputes it. An override outside the chosen class's range is allowed (the class
  is a label, the number is a measurement); the editor shows no note about it.
- **Registry:** `platevault_model::registry::sky_darkness`, listed in `registry::exports()` and
  emitted by `Builder::constant` as `BORTLE_CLASSES`, `ASSUMED_BORTLE_CLASS` and
  `SQM_OVERRIDE_RANGE` (ADR 0012, section 3; the UI reads them through `api/ipc.ts`). The class
  list has a private exhaustive `match` so a tenth class cannot compile unhandled. It holds
  `BORTLE_CLASSES: [BortleClass; 9]`, each `{ class, labelKey, hintKey, sqmMin, sqmMax,
  representativeSqm }` (values in [Bortle classes](#bortle-classes); `sqmMin` is null for
  classes 8 and 9, which read "below 18.0"), `ASSUMED_BORTLE_CLASS = 5` (the default of the setting below)
  and `SQM_OVERRIDE_RANGE = { min: 16.0, max: 22.5 }`. The UI holds no copy of any of them. The
  keys are i18n keys in every catalogue (`apps/desktop-ui/messages/*.json`); the text is one line
  each.
- **Assumed class:** a library setting `assumedBortleClass` (integer 1 to 9, default
  `ASSUMED_BORTLE_CLASS`), stored and edited with the other Moon penalty settings (bead
  `astro_plan-rvv59`). A site with neither field reads `sqmSource: "assumed"` and shows
  "assumed". Changing the setting does not touch a site's stored row or revision.
- **Save:** both fields follow the obstruction floor's rules ([Site obstruction
  floor](#site-obstruction-floor), D-W176, D-W178), with one difference: `null` clears, because
  the stored value is nullable.

  | Request (each field alone) | Create (no site id) | Edit (existing site) |
  | --- | --- | --- |
  | field left out | saves NULL | keeps the stored value |
  | `null` | saves NULL | clears it to NULL |
  | a valid value | saves it | saves it |
  | invalid | `InvalidInput` naming `bortleClass` or `sqmOverride`; nothing is written | the same; the stored site and its revision stay |

  Invalid (a non-integer such as 5.5 is `InvalidInput`, not a transport error): `bortleClass`
  not an integer in 1 to 9; `sqmOverride` not finite, below
  `SQM_OVERRIDE_RANGE.min` or above `.max` (both bounds are valid). When both fields are invalid,
  the error names `bortleClass`.
- **Revision:** a successful save rises the site revision by one, whatever it changes, as the
  floor does. A save that changes only the darkness is a site change like any other: it moves
  the site's reminder subscriptions to `needs_reconfirmation` (`SiteSaved.needsReconfirmation`)
  and a cached grade keyed by the old `SiteBasis` is not reused.
- **Old sites:** both columns read NULL, so every site that has not set darkness reads
  `assumed`. Nothing is guessed from coordinates.
- **Read:** `planning_list_sites` and every `SiteBasis` return the stored fields and the derived
  pair. The first run asks for none of it ([FR-044-AC-04](../spec.md)).

#### Bortle classes

The registry values, with their sources in
`docs/research/bortle-sqm-sources.md`. Names are Bortle's
(Sky & Telescope, February 2001). Bortle published no SQM values; the ranges are the widely used
third-party table that Wikipedia and go-astronomy.com reproduce and Unihedron points to. The
representative is the range midpoint to within 0.05; class 5 is the owner's 20.0, and classes 8
and 9, which the table gives one range, are PlateVault's choice.

| Class | Name | SQM range (mag per square arcsecond) | Representative |
| --- | --- | --- | --- |
| 1 | Excellent dark-sky site | 21.75 to 22.0 | 21.9 |
| 2 | Typical truly dark site | 21.6 to 21.75 | 21.7 |
| 3 | Rural sky | 21.3 to 21.6 | 21.45 |
| 4 | Rural/suburban transition | 20.3 to 21.3 | 20.8 |
| 5 | Suburban sky | 19.25 to 20.3 | 20.0 |
| 6 | Bright suburban sky | 18.5 to 19.25 | 18.9 |
| 7 | Suburban/urban transition | 18.0 to 18.5 | 18.25 |
| 8 | City sky | below 18.0 | 17.5 |
| 9 | Inner-city sky | below 18.0 | 16.5 |

The dropdown shows `Bortle <n> · <name> · SQM <range>` on one line and the class's `hintKey`
text as a second line. Classes 8 and 9 show the same range: the sources give no separate SQM.

## Storage (for w2; w1 sees none of it)

```sql
-- Library default planning criteria (D-W175): one row, seeded at revision 1.
CREATE TABLE IF NOT EXISTS library_plan_criteria (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    min_altitude_deg REAL NOT NULL CHECK (min_altitude_deg >= 0 AND min_altitude_deg < 90),
    darkness TEXT NOT NULL CHECK (darkness IN ('civil', 'nautical', 'astronomical')),
    moon TEXT NOT NULL CHECK (json_valid(moon)),          -- MoonAvoidance JSON, all 7 bands
    min_duration_minutes INTEGER NOT NULL CHECK (min_duration_minutes BETWEEN 1 AND 1440),
    revision INTEGER NOT NULL CHECK (revision > 0),
    updated_at TEXT NOT NULL
) STRICT;

-- A Project's overrides (D-W175): NULL inherits. No row = never saved, revision 0.
-- A row is never deleted by a save, a clearing save included; only the Project's
-- deletion removes it.
CREATE TABLE IF NOT EXISTS project_plan_criteria_override (
    project_id TEXT PRIMARY KEY REFERENCES projects (id) ON DELETE CASCADE,
    min_altitude_deg REAL CHECK (min_altitude_deg IS NULL OR (min_altitude_deg >= 0 AND min_altitude_deg < 90)),
    darkness TEXT CHECK (darkness IS NULL OR darkness IN ('civil', 'nautical', 'astronomical')),
    moon TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(moon)),   -- object of overridden bands only
    min_duration_minutes INTEGER CHECK (min_duration_minutes IS NULL OR min_duration_minutes BETWEEN 1 AND 1440),
    revision INTEGER NOT NULL CHECK (revision > 0),
    updated_at TEXT NOT NULL
) STRICT;

-- The site obstruction floor (D-W176): existing sites read 0.
ALTER TABLE observing_sites ADD COLUMN obstruction_floor_deg REAL NOT NULL DEFAULT 0
    CHECK (obstruction_floor_deg >= 0 AND obstruction_floor_deg < 90);

-- Site sky darkness (D-W182, v5): NULL means unset. No range CHECK on sqm_override: the range is
-- a registry constant (SQM_OVERRIDE_RANGE), validated in Rust. Written in planning.sql in
-- place, last in the table (see the sky darkness note under Migration).
ALTER TABLE observing_sites ADD COLUMN bortle_class INTEGER
    CHECK (bortle_class IS NULL OR bortle_class BETWEEN 1 AND 9);
ALTER TABLE observing_sites ADD COLUMN sqm_override REAL;
```

## Migration

At the next free `SCHEMA_VERSION`, in one transaction. `origin/main` is at 29 on 2026-12-10, and
three open PRs each claim 30: #2043, #2007 and #2082 (this migration). Landing order and
numbering:

- Whichever lands first keeps 30. Each later one rebases onto `main` before it lands, takes
  `main`'s `SCHEMA_VERSION + 1`, and renumbers its own step; no two migrations share a number.
- A PR never lands with a version that `main` already uses. The criteria migration (#2082) lands
  after #2043 and #2007 when they are ready first, and does not wait for them otherwise.
- The supported baseline is the version just below the criteria step. That is 29 for the v30
  step, or `main`'s version at rebase time when the step is renumbered. Upgrade runs from the baseline
  only (`UPGRADE_FROM`). A catalog below it, such as one from the last release
  (`rc/v0.7.0-rc.2`, schema 23), is refused: `InvalidInput` ("unsupported catalog schema
  version 23"), and the catalog is left as it was (D-W115, D-W179). A catalog already at the
  criteria version skips the step; a catalog at a version above it refuses to open, as today.

The steps:

1. Create both tables, and add `observing_sites.obstruction_floor_deg` with `DEFAULT 0` (bead
   `astro_plan-64mn5` ships it in this migration; see [Site obstruction floor](#site-obstruction-floor)).
2. Seed `library_plan_criteria` at revision 1, **field by field**:
   - `min_altitude_deg`, `darkness` and `min_duration_minutes` each come from the old
     `home_criteria.criteria` JSON when that field parses and validates on its own. Otherwise
     that field takes the seed. A bad field never discards a good one; the old row's flat `moon` is not read.
   - `moon`, **band by band**: from the catalog's live workflow settings
     (`workflow_settings` row, JSON key `moonAvoidance`, the value Targets, Tonight and the
     calendar read today, `targets_list.rs:85`) when that band's curve parses and validates; else
     that band of `MoonAvoidance::default()`.
   - The per-user settings key `plannerMoonAvoidance` (spec-018 store, outside the library) is not
     read: no rebuild read uses it, and the catalog's value wins when both exist.
3. Keep the originals: rename `home_criteria` to `home_criteria_retired` (read by nothing), and
   leave the stored `workflow_settings` JSON as it is. A `workflow_settings` read ignores its
   `moonAvoidance` key; the next `workflow_settings_save` writes the document without it.
4. Do not touch `reminder_subscriptions` (see [Reminders](#reminders)).

Writers after the migration:

| Writer | Before | After |
| --- | --- | --- |
| `workflow_settings_save` | the whole `WorkflowSettings`, `moonAvoidance` included | the whole `WorkflowSettings` without `moonAvoidance`; a request carrying a `moonAvoidance` key answers `InvalidInput` with field `moonAvoidance`, nothing stored |
| `settings_update` key `plannerMoonAvoidance` | the per-user curves | `InvalidInput` with field `key`, nothing stored |
| `planning_save_library_criteria` | (new) | the only writer of the library curves |

Acceptance cases (w2 tests them):

- A catalog built at the baseline (v29) with a project, a library site and a `home_criteria`
  row upgrades to the criteria version. It reads the criteria tables, the seeded library row and
  `obstruction_floor_deg = 0`, and its project, site and `home_criteria_retired` row are all
  still there with their values.
- A catalog at the released v23 is refused with `InvalidInput`. After the refusal its
  `schema_version` is still 23, it has no criteria table and no `obstruction_floor_deg` column,
  and its tables and rows are unchanged.
- `home_criteria` holds altitude 25, nautical, 45 minutes and an invalid Moon
  (`minSeparationDeg: 400`). The library row reads 25, nautical, 45. `home_criteria_retired`
  still holds the original text.
- `home_criteria` holds altitude 95 (invalid), darkness civil, duration 90: the row reads 30
  (seed), civil, 90.
- The catalog's `moonAvoidance` has OIII 80°/5 d and the per-user `plannerMoonAvoidance` has OIII
  40°/2 d: the library row's OIII is 80°/5 d.
- The catalog's `moonAvoidance` has Ha with `widthDays: 0` (invalid) and SII 70°/8 d: the row's Ha
  is the default 50°/4 d (D-W181) and SII 70°/8 d.
- Existing libraries keep their stored curves: a catalog's valid `moonAvoidance` curve, such as an
  old 120°/14 d, is carried over unchanged. Only a new library and the fallback for an invalid
  band take the D-W181 defaults.

**Sky darkness columns (v5, D-W182).** The catalog is pre-release: `SCHEMA_VERSION` is 1, a schema
change edits `planning.sql` in place, and there are no upgrade steps
(`docs/development/database-baseline-and-migrations.md`). `bortle_class` and `sqm_override` go
last in `observing_sites`; a fresh catalog has them, and existing development databases need the
documented reset. The v29 to v30 steps above are the history of the floor, not a template. A
catalog after the first release gets a real step that adds both columns NULL, so every existing
site reads `assumed`.

## Change log

- v1 (2026-12-10): frozen.
- v2 (2026-12-10): frozen, replacing v1 before any client built against it; see
  [Changes from v1](#changes-from-v1).
- v3 (2026-12-10): frozen, replacing v2 before any client built against it (D-W176); see
  [Changes from v2](#changes-from-v2).
- v3 clarified (2026-12-10, D-W177): no wire shape changes; the flat export review, the export
  check order, no band in context, complete override requests, the legacy reminder calculator and
  the migration's landing order; see [Clarifications of v3](#clarifications-of-v3).
- v4 (2026-12-10, D-W178): frozen, replacing v3. `SiteInput.obstructionFloorDeg` is optional: left
  out saves 0° on a create and keeps the stored floor on an edit, as PR #2082 ships it; PR #2083
  moves to it. See [Changes from v3](#changes-from-v3).
- v4.1 (2026-12-10, D-W179): clarified, no wire shape changes. The criteria migration upgrades
  from the v29 baseline only; a catalog from the last release (v23) is refused unchanged. See
  [Clarifications of v4](#clarifications-of-v4).
- v4.2 (2026-12-23, D-W181): clarified, no wire shape change; seeded Moon defaults. See
  [Clarifications of v4](#clarifications-of-v4).
- v5 (2026-12-23, D-W182): frozen, replacing v4. Sites carry `bortleClass` and `sqmOverride`, and
  `ObservingSite` and `SiteBasis` report `effectiveSqm` and `sqmSource`. See [Changes from
  v4](#changes-from-v4).

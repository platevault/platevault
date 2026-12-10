# Data model: 073 Equipment browse

Every field here is derived on read. This spec adds no table, no column and no migration, and it writes nothing.

A section or field marked "Q1" exists only if Q1 keeps User Story 3; one marked "Q3" only if Q3 = show. The DTOs are the same under both answers to Q2 and Q5: those answers change only what the frontend sends and shows.

## Sources (main at `cccc88954`)

| Fact | Where it lives |
| --- | --- |
| Saved rigs (id, name, camera, telescope text, focal length) | `equipment` table, `crates/persistence/library/src/schema.sql:266`; model `Equipment`, `crates/platevault-model/src/lib.rs:1649` |
| A session's rig, or its suggested rig | `associations` row with `kind = 'equipment'` and its `state`, `crates/persistence/library/src/schema.sql:283` |
| A session's rig version | `session_rig_versions`, `crates/persistence/library/src/rig_versions.sql:49`; written only for a `confirmed` equipment association (trigger at `:56`) |
| A rig version's optics on main | `rig_versions.optics` JSON (`rig_versions.sql:27`), an `OpticsSignature` of camera id, focal length and reducer (`crates/platevault-model/src/rig_version.rs:224-228`). Main has no telescope id. |
| A rig version's telescope record (Q1) | Open PR #2007 (`astro-plan-wre19.16`) adds the `telescopes` table (`rigs.sql:10` on that branch: id, name, focal length) and `rig_versions.telescope_id` (`rig_versions.sql:33` on that branch). |
| Session identity | `sessions.capture_key`, which already holds `camera`, `camera_id`, `telescope` and `focal_length_mm` (`crates/platevault-core/src/grouping.rs:220`) |
| Status options and their members | `SessionFilter` (`crates/persistence/library/src/lib.rs:379`); `Members::of` (`lib.rs:1404`) |
| Sessions with a counting issue | Session-owned issues (`crates/platevault-core/src/issues.rs:105-130`), from catalog rows: see below the table. |

The browse read derives session-owned issues in its own transaction (EQB-FR-16). Pin drift comes from the calibration queue. Changed frames come from each session's intake (`crates/persistence/library/src/issues.rs:117-136`). Dismissals come from `issue_dismissals`.

## Request

### `SessionBrowseQuery` (new)

| Field | Type | Rule |
| --- | --- | --- |
| `locationId` | `Uuid \| null` | Scope, as `SessionQuery.location_id` (`lib.rs:402`). |
| `includeSuperseded` | `bool` | Scope, as `SessionQuery.include_superseded`. |
| `status` | `SessionFilter \| null` | The Status option; `null` is All. Trashed switches the members (064 LIB-FR-18). |
| `rig` | `RigFacet \| null` | See below. |
| `telescope` (Q1) | `TelescopeFacet \| null` | See below. |
| `withIssues` | `bool` | Keep only sessions in the issue set: a session-owned issue that is not dismissed, derived in the browse transaction (EQB-FR-16). |
| `search` | `String \| null` | Trimmed, case-insensitive substring (EQB-FR-10). Blank is no search. |
| `sort` | `SessionSort` | Column and direction. Default: `night`, descending, today's order. |
| `group` | `SessionGroup` | `none`, `night`, `rig`, or `telescope` (Q1). |
| `offset`, `limit` | `u32` | Cut after every narrowing, the group order and the sort (EQB-FR-03). `limit` is capped at `MAX_PAGE` (`lib.rs:146`). |

### `RigFacet` (new)

| Field | Type | Rule |
| --- | --- | --- |
| `equipmentIds` | `Uuid[]` | Sessions whose rig is any of these. An id that names no saved rig is ignored. |
| `includeNoRig` | `bool` | Also sessions with no rig. |

`null`, or an empty `equipmentIds` with `includeNoRig = false`, applies no rig filter. If Q2 = single, the frontend sends at most one option (one id, or `includeNoRig` alone). The backend accepts both shapes and refuses neither.

### `TelescopeFacet` (new, Q1)

| Field | Type | Rule |
| --- | --- | --- |
| `telescopeIds` | `Uuid[]` | Sessions whose telescope is any of these. Unknown ids are ignored. |
| `includeNoTelescope` | `bool` | Also sessions with no telescope (EQB-FR-14). |

### `SessionSort` (new)

| Field | Type | Rule |
| --- | --- | --- |
| `column` | `SessionSortColumn` | See the values below. |
| `descending` | `bool` | |

`SessionSortColumn` values: `session`, `night`, `filter`, `exposure`, `frames`, `availability`, `provisional`, `rig`, `telescope`.

- `telescope` is Q1 only.
- `session` orders by night, filter, exposure, then framing ordinal. These are the parts of the label, never its localized text.
- `rig` and `telescope` order by current name, then id. The missing value comes last in both directions.

Every tie falls back to the default order (newest night first), then session id, so a page boundary is stable.

## Response

### `SessionBrowse` (new)

| Field | Type | Rule |
| --- | --- | --- |
| `rows` | `SessionSummary[]` | The page, in group order then sort order. |
| `total` | `u64` | Size of the matched set. |
| `groups` | `GroupTotal[]` | Empty for `group = none`. One entry per group in the matched set, in group order, each counted over the whole matched set. |
| `facets` | `SessionFacets` | Every facet count (EQB-FR-04). |

All four fields come from one read transaction on `Catalog::reader` (EQB-FR-16).

### `GroupTotal` (new)

| Field | Type |
| --- | --- |
| `key` | `String \| null`: the night, equipment id or telescope id; `null` for No rig or No telescope |
| `count` | `u64` |

### `SessionFacets` (new)

| Field | Type | Rule |
| --- | --- | --- |
| `status` | `StatusCounts` | Each option over its own members, with every other narrowing (EQB-FR-04). |
| `rig` | `RigCount[]` | Every saved rig by name (id as tie-breaker), with 0 for a rig without sessions, then No rig. Counted with `rig` set to that option alone. |
| `withIssues` | `u64` | Counted over the selected Status option's members and narrowing, with `withIssues = true`. |
| `telescope` (Q1) | `TelescopeCount[]` | Every telescope record, then No telescope. Counted over the selected Status option's members and narrowing, with `telescope` set to that option alone. |

Each Status option counts its own members: Trashed counts the Trashed members, the other four the Live ones. The selected option never changes them. The `rig`, `withIssues` and `telescope` (Q1) counts use the selected option's members.

`StatusCounts`: `all`, `needsTarget`, `notInAnyProject`, `needsCalibration`, `trashed`, each `u64`. These are the five options of the Status facet (`apps/desktop-ui/src/features/library/sessions-page.tsx:35-55`). The existing `SessionFilterCounts` (`crates/platevault-model/src/session_filters.rs:18-25`) has only three of them; it stays as it is for Home.

`RigCount`: `equipmentId: Uuid | null` (`null` = No rig), `name: String | null`, `count: u64`.

`TelescopeCount` (Q1): `telescopeId: Uuid | null` (`null` = No telescope), `name: String | null`, `count: u64`.

## Additions to `SessionSummary`

`SessionSummary` (`crates/persistence/library/src/lib.rs:414`) gains fields. Old readers of `library_list_sessions` get them too and ignore them.

### `rig: SessionRig | null`

| Field | Type | Rule |
| --- | --- | --- |
| `equipmentId` | `Uuid` | The `confirmed` equipment association's `equipment_id`. |
| `name` | `String` | `equipment.name` at read time (EQB-FR-11). |

`null` means "No rig": no equipment row, or one in any state but `confirmed` (EQB-FR-05). This field never carries a suggested rig.

### `suggestedRig: SuggestedRig | null` (Q3)

| Field | Type | Rule |
| --- | --- | --- |
| `equipmentId` | `Uuid` | The association's `equipment_id`. |
| `name` | `String` | `equipment.name` at read time. |
| `state` | `suggested \| needs_review` | The association's state. |

It is set under three conditions (EQB-FR-20). The `rig` is `null`. The equipment association is `suggested` or `needs_review`. Its `equipment_id` names a saved rig. A regroup that merges two confirmed rigs writes a `needs_review` association with no `equipment_id` (`crates/persistence/library/src/lib.rs:5063-5072`). It gives `suggestedRig: null`, and with `rig: null` the cell reads "No rig". A confirmed row also has `suggestedRig: null`; its cell shows `rig.name` (EQB-FR-20 display rule). Display only: no facet, count, group, sort or search reads it (EQB-FR-05, EQB-FR-10). If Q3 = hide, the field does not exist.

### `telescope: SessionTelescope | null` (Q1)

| Field | Type | Rule |
| --- | --- | --- |
| `telescopeId` | `Uuid` | `rig_versions.telescope_id` of the session's recorded rig version (PR #2007). |
| `name` | `String` | `telescopes.name` at read time. |

`null` means "No telescope" (EQB-FR-14).

## Invariants

- No field above is stored. A rig or telescope rename leaves every stored session field unchanged: identity, capture key, revisions, associations and rig version. It changes `name` on the next read. Name-based search matches, group and sort order, and the counts a search narrows can change with it.
- One browse read takes one read transaction on `Catalog::reader`. Its rows, `total`, `groups`, `facets` and issue set all see the same snapshot and the same location and superseded scope (EQB-FR-16). Only the member set differs: each Status count uses its own, every other field the selected option's.
- With no rig facet, the `rig` counts add up to `total`. With the Status option All, `facets.status.all` equals `total`; with Trashed, `facets.status.trashed` equals `total`. With `group != none`, the `groups` counts add up to `total`.
- A session's capture key, revisions, associations and rig version are the same before and after any read (EQB-FR-06).

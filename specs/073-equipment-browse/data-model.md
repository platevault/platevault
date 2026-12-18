# Data model: 073 Equipment browse

Every field here is derived on read. This spec adds no table, no column and no migration, and it writes nothing.

It follows the decided defaults of spec.md (owner 2026-12-10): rig only (Q1), multi-select (Q2), no suggested rig shown (Q3). It defines no telescope field and no suggested-rig field.

## Sources (main at `cccc88954`)

| Fact | Where it lives |
| --- | --- |
| Saved rigs (id, name, camera, telescope text, focal length) | `equipment` table, `crates/persistence/library/src/schema.sql:266`; model `Equipment`, `crates/platevault-model/src/lib.rs:1649` |
| A session's rig | `associations` row with `kind = 'equipment'` and its `state`, `crates/persistence/library/src/schema.sql:283` |
| A session's rig version | `session_rig_versions`, `crates/persistence/library/src/rig_versions.sql:49`; written only for a `confirmed` equipment association (trigger at `:56`) |
| A rig version's optics on main | `rig_versions.optics` JSON (`rig_versions.sql:27`), an `OpticsSignature` of camera id, focal length and reducer (`crates/platevault-model/src/rig_version.rs:224-228`). Main has no telescope id. |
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
| `withIssues` | `bool` | Keep only sessions in the issue set: a session-owned issue that is not dismissed, derived in the browse transaction (EQB-FR-16). |
| `severity`, `libraryIssues` | `IssueSeverity \| null`, `bool` | Keep only sessions with an issue of that severity that is not dismissed, replacing `withIssues`; `libraryIssues` also counts the Library counts the session is a member of (the status-bar severity links). Narrows before the page is cut. |
| `dismissedIssues` | `bool` | Show dismissed: keep only sessions holding a dismissed issue, own or a Library count's. |
| `sessionIds` | `Uuid[] \| null` | Keep only these sessions (Pending work's set). `null` is no narrowing; empty keeps none. |
| `search` | `String \| null` | Trimmed, case-insensitive substring (EQB-FR-10). Blank is no search. |
| `sort` | `SessionSort` | Column and direction. Default: `night`, descending, today's order. |
| `group` | `SessionGroup` | `none`, `night` or `rig`. |
| `after` | `String \| null` (default `null`) | Keyset cursor: the `next` of the page before; `null` reads the first page. See Paging below. |
| `limit` | `u32` | Page size, cut after every narrowing, the group order and the sort (EQB-FR-03). `0`, or past `MAX_PAGE` (`lib.rs:184`), reads `MAX_PAGE`. |

### `RigFacet` (new)

| Field | Type | Rule |
| --- | --- | --- |
| `equipmentIds` | `Uuid[]` | Sessions whose rig is any of these. An id that names no saved rig is ignored. |
| `includeNoRig` | `bool` | Also sessions with no rig. |

`null`, or an empty `equipmentIds` with `includeNoRig = false`, applies no rig filter. The facet is multi-select (Q2): any number of ids, with or without `includeNoRig`.

### `SessionSort` (new)

| Field | Type | Rule |
| --- | --- | --- |
| `column` | `SessionSortColumn` | See the values below. |
| `descending` | `bool` | |

`SessionSortColumn` values: `session`, `night`, `filter`, `exposure`, `frames`, `duplicates`, `availability`, `provisional`, `rig`.

- `duplicates` orders by the extra copies a session holds (LIB-FR-22); a session with none counts 0.

- `session` orders by night, filter, exposure, then framing ordinal. These are the parts of the label, never its localized text.
- `rig` orders by current name, then id. No rig comes last in both directions.

Every tie falls back to the default order (newest night first, then the listing order: `date_basis` newest first, then the capture key), then session id. That is a total order, so a page boundary is stable.

### Paging

The browse pages by keyset cursor, never by offset. A page is the matches strictly after the cursor in the total order, at most `limit`. `next` is the cursor of the page's last row, `null` on the last page. The cursor is opaque and belongs to the query that returned it; an unknown cursor is `InvalidInput`.

The contract of a walk (first page, then `next` until `null`):

- A session matched for the whole walk is read exactly once.
- A session that leaves the set after it was read shifts nothing.
- A session that joins ahead of the cursor shows on the next walk; one that joins behind it shows on this one.
- A session whose own sort value changes mid-walk may cross the cursor.

The rule behind these: a page holds the rows that match when it is read and whose key is strictly after the cursor. The cursor is the last row's whole key and its id, and resuming seeks past that tuple without reading the row itself, so removing or editing that row moves nothing. A session put back or edited mid-walk is read on this walk only if its key at the next read is after the cursor; an edited session already read whose key moves ahead of the cursor is read again.

Whole-set readers (Pending work, the rows' Library membership, Home's and Sessions' needs-calibration list, the Needs review queue) walk every page. Their `total` is the rows they read; `groups` and `facets` are the last page's. A write that lands mid-walk refreshes these reads, so the next walk picks up what this one missed.

`library_trashed_assets(sessionId, after, limit)` pages one session's Trashed frames the same way, over (`trashed_at`, episode id) newest first, and returns `TrashedPage { rows, next }`. A frame trashed mid-walk sorts first, so it shows on the next walk.

Both reads also bound a page by bytes. A page stops before the row that would take its JSON reply, `next` cursor included, past 512 KiB, and `next` resumes after the last row sent. The Sessions cursor is exact, never cut: the last row's whole sort key and its session id, so a cursor can be as long as that row's key texts, and its bytes count toward the budget. A cursor of another key shape is `InvalidInput`. A page always holds one row, so a row larger than the budget goes alone on its own page and that reply passes 512 KiB. The envelope (group totals, facets) is never cut; if it alone passes the budget, a page holds its one row. The specs name no reply size. 512 KiB is an implementation figure: `MAX_REPLY_BYTES` in `crates/persistence/library/src/lib.rs`.

## Response

### `SessionBrowse` (new)

| Field | Type | Rule |
| --- | --- | --- |
| `rows` | `SessionSummary[]` | The page, in group order then sort order. Each row's `session.assetIds` holds at most 8 member ids, the first by id; `assetCount` is the full count. A session's members come from its detail read, a Trashed session's frames from `library_trashed_assets`. |
| `total` | `u64` | Size of the matched set. |
| `groups` | `GroupTotal[]` | Empty for `group = none`. One entry per group in the matched set, in group order, each counted over the whole matched set. |
| `facets` | `SessionFacets` | Every facet count (EQB-FR-04). |
| `next` | `String \| null` | The cursor of the page after this one; `null` on the last page. |

`rows`, `total`, `groups` and `facets` come from one read transaction on `Catalog::reader` (EQB-FR-16).

### `GroupTotal` (new)

| Field | Type |
| --- | --- |
| `key` | `String \| null`: the night or equipment id; `null` for No rig |
| `count` | `u64` |

### `SessionFacets` (new)

| Field | Type | Rule |
| --- | --- | --- |
| `status` | `StatusCounts` | Each option over its own members, with every other narrowing (EQB-FR-04). |
| `rig` | `RigCount[]` | Every saved rig by name (id as tie-breaker), with 0 for a rig without sessions, then No rig. Counted with `rig` set to that option alone. |
| `withIssues` | `u64` | Counted over the selected Status option's members and narrowing, with `withIssues = true`. |

Each Status option counts its own members: Trashed counts the Trashed members, the other four the Live ones. The selected option never changes them. The `rig` and `withIssues` counts use the selected option's members.

`StatusCounts`: `all`, `needsTarget`, `notInAnyProject`, `needsCalibration`, `trashed`, each `u64`. These are the five options of the Status facet (`apps/desktop-ui/src/features/library/sessions-page.tsx:35-55`). The existing `SessionFilterCounts` (`crates/platevault-model/src/session_filters.rs:18-25`) has only three of them; it stays as it is for Home.

`RigCount`: `equipmentId: Uuid | null` (`null` = No rig), `name: String | null`, `count: u64`.

## Additions to `SessionSummary`

`SessionSummary` (`crates/persistence/library/src/lib.rs:414`) gains fields. Old readers of `library_list_sessions` get them too and ignore them.

### `rig: SessionRig | null`

| Field | Type | Rule |
| --- | --- | --- |
| `equipmentId` | `Uuid` | The `confirmed` equipment association's `equipment_id`. |
| `name` | `String` | `equipment.name` at read time (EQB-FR-11). |

`null` means "No rig": no equipment row, or one in any state but `confirmed` (EQB-FR-05). This field never carries a suggested rig, and no other field does (Q3, EQB-FR-20). The Rig cell shows `name`, or "No rig" when `rig` is `null`.

## Invariants

- No field above is stored. A rig rename leaves every stored session field unchanged: identity, capture key, revisions, associations and rig version. It changes `name` on the next read. Name-based search matches, group and sort order, and the counts a search narrows can change with it.
- One browse read takes one read transaction on `Catalog::reader`. Its rows, `total`, `groups`, `facets` and issue set all see the same snapshot and the same location and superseded scope (EQB-FR-16). Only the member set differs: each Status count uses its own, every other field the selected option's.
- With no rig facet, the `rig` counts add up to `total`. With the Status option All, `facets.status.all` equals `total`; with Trashed, `facets.status.trashed` equals `total`. With `group != none`, the `groups` counts add up to `total`.
- A session's capture key, revisions, associations and rig version are the same before and after any read (EQB-FR-06).

# Data model: 073 Equipment browse

Every field here is derived on read. This spec adds no table, no column and no migration, and it writes nothing.

## Sources (main at `cccc88954`)

| Fact | Where it lives |
| --- | --- |
| Saved rigs (id, name, camera, telescope text, focal length) | `equipment` table, `crates/persistence/library/src/schema.sql:266`; model `Equipment`, `crates/platevault-model/src/lib.rs:1649` |
| A session's rig | `associations` row with `kind = 'equipment'`, `crates/persistence/library/src/schema.sql:283` |
| A session's rig version | `session_rig_versions`, `crates/persistence/library/src/rig_versions.sql:49`; written only for a `confirmed` equipment association (trigger at `:56`) |
| A rig version's telescope record | `rig_versions.telescope_id`, added by open PR #2007 (`astro-plan-wre19.16`). On main at `cccc88954` it is in the `rig_versions.optics` JSON (`rig_versions.sql:27`) |
| Session identity | `sessions.capture_key`, which already holds `camera`, `camera_id`, `telescope` and `focal_length_mm` (`crates/platevault-core/src/grouping.rs:220`) |

## Read-model additions

### `SessionRig` (new, on `SessionSummary`)

| Field | Type | Rule |
| --- | --- | --- |
| `equipmentId` | `Uuid` | The confirmed equipment association's `equipment_id`. |
| `name` | `String` | `equipment.name` at read time (EQB-FR-11). |
| `telescope` | `SessionTelescope \| null` | US3 only: the telescope record of the session's recorded rig version. `null` when the version selects none (EQB-FR-14). |

`SessionSummary.rig: SessionRig | null` (`crates/persistence/library/src/lib.rs:414`). `null` means "No rig": no equipment row, or one in any state but `confirmed` (EQB-FR-05).

### `SessionTelescope` (US3 only)

| Field | Type |
| --- | --- |
| `telescopeId` | `Uuid` (a PR #2007 telescope record) |
| `name` | `String` |

### `RigFacet` (new, on `SessionQuery`)

| Field | Type | Rule |
| --- | --- | --- |
| `equipmentIds` | `Uuid[]` | Sessions whose rig is any of these. |
| `includeNoRig` | `bool` | Also sessions with no rig. |

`SessionQuery.rig: RigFacet | null` (`crates/persistence/library/src/lib.rs:402`). `null`, or an empty facet with `includeNoRig = false`, applies no rig filter. The filter is applied in `session_page` before `offset` and `limit` (EQB-FR-03).

### `RigCount` (new)

| Field | Type |
| --- | --- |
| `equipmentId` | `Uuid \| null` (`null` = "No rig") |
| `name` | `String \| null` |
| `count` | `u64` |

Counts cover the query's `locationId`, `includeSuperseded` and Status `filter`, ignoring its own rig facet, so each option shows what picking it would give (EQB-FR-04).

## Invariants

- No field above is stored. A rig rename changes `name` on the next read and nothing else.
- Reading these fields takes the reader connection only (`Catalog::reader`), inside one snapshot with the page it decorates.
- A session's capture key, revisions, associations and rig version are the same before and after any read (EQB-FR-06).

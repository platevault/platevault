# Contract: Sessions equipment dimensions

Extends the Library commands in [`specs/064-library-inventory/contracts/library.md`](../../064-library-inventory/contracts/library.md). Field shapes are in [`data-model.md`](../data-model.md). Every change is additive: an old caller that sends no `rig` gets today's result plus a `rig` field per row.

| Command | Change | Result |
| --- | --- | --- |
| `library_list_sessions` (`library.md:16`) | New optional input `rig: RigFacet`. | Rows narrowed by rig before paging (EQB-FR-03). Each `SessionSummary` carries `rig: SessionRig \| null`. |
| `library_session_filter_counts` (`apps/desktop/src-tauri/src/commands/session_filters.rs:36`) | New optional input `rig: RigFacet`. | `SessionFilterCounts` counts follow the rig facet (EQB-FR-04). |
| `library_session_rig_counts` (new) | Inputs: `locationId?`, `includeSuperseded`, `filter?: SessionFilter`. | `RigCount[]`: every saved rig by name, then "No rig" last, each with its count. A rig with 0 sessions is listed with 0. |

## Errors

- An `equipmentIds` entry that names no saved rig is ignored, not refused: a stale URL value must not break the page (EQB-FR-07). The frontend drops it from the URL.
- A catalog read failure is `PersistenceFailure`, as for the other Sessions reads.

## Not changed

- `library_list_equipment`, `library_save_equipment`, `library_delete_equipment` (`library.md:25-27`).
- Naming template commands and tokens (EQB-FR-12).
- `crates/contracts/core/src/sessions.rs` (legacy frontend DTOs).

## Bindings

The `apps/desktop/src/bindings/library-index.ts` types are regenerated from the Rust types; they are not edited by hand.

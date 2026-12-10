# Contract: Sessions equipment dimensions

Extends the Library commands in [`specs/064-library-inventory/contracts/library.md`](../../064-library-inventory/contracts/library.md). Field shapes are in [`data-model.md`](../data-model.md). Items marked Q1 exist only if Q1 keeps User Story 3; items marked Q3 only if Q3 = show.

| Command | Change | Result |
| --- | --- | --- |
| `library_sessions_browse` (new) | Input: `SessionBrowseQuery`: scope, Status option, `rig`, `telescope` (Q1), `withIssues`, `search`, `sort`, `group`, `offset`, `limit`. | `SessionBrowse`: the page, the matched-set `total`, the `groups` totals and every facet count, from one read transaction with one scope (EQB-FR-03, EQB-FR-04, EQB-FR-16). |
| `library_list_sessions` (`library.md:16`) | No new input. | Each `SessionSummary` gains `rig`, plus `suggestedRig` (Q3) and `telescope` (Q1). Rows and order are unchanged. |
| `library_session_filter_counts` (`apps/desktop/src-tauri/src/commands/session_filters.rs:36`) | None. | Unchanged; Home's top line and Pending work keep it. Sessions no longer calls it. |

Sessions calls `library_sessions_browse` alone for its rows and counts. No count on the page comes from a second call, so no import between two reads can split one session across two rig states.

## Order of work inside `library_sessions_browse`

1. Read the set of sessions with a counting issue (`Library::issues`, owner kind `session`). Issues depend on state outside the catalog, so this set is taken once, before step 2, and every later step uses it.
2. Open one read transaction on `Catalog::reader`.
3. List the scope: `locationId`, `includeSuperseded`, and the members of the Status option (Live, or Trashed for the Trashed option, 064 LIB-FR-18).
4. Derive each session's rig, suggested rig (Q3) and telescope (Q1).
5. Compute every facet count over the scope (EQB-FR-04): for each facet, apply every other narrowing, then count per option.
6. Apply every narrowing to get the matched set, and its `total`.
7. Order the matched set by the group, then the sort, then the default order and session id. Compute `groups` over the whole matched set.
8. Cut the page with `offset` and `limit`, then summarize those rows.
9. Roll the transaction back. Nothing is written.

## Errors

- An `equipmentIds` or `telescopeIds` (Q1) entry that names no saved record is ignored, not refused: a stale URL value must not break the page (EQB-FR-07). The frontend drops it from the URL.
- A `RigFacet` with more than one option is accepted in both answers to Q2. Under Q2 = single, the frontend never sends one.
- A catalog read failure is `PersistenceFailure`, as for the other Sessions reads. An issue read failure is the same error; the browse read then returns nothing, not counts without issues.

## Not changed

- `library_list_equipment`, `library_save_equipment`, `library_delete_equipment` (`library.md:25-27`).
- Naming template commands and tokens (EQB-FR-12).
- `crates/contracts/core/src/sessions.rs` (legacy frontend DTOs).

## Bindings

The `apps/desktop/src/bindings/library-index.ts` types are regenerated from the Rust types; they are not edited by hand.

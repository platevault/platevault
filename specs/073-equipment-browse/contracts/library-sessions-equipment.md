# Contract: Sessions equipment dimensions

Extends the Library commands in [`specs/064-library-inventory/contracts/library.md`](../../064-library-inventory/contracts/library.md). Field shapes are in [`data-model.md`](../data-model.md). Items marked Q1 exist only if Q1 keeps User Story 3; items marked Q3 only if Q3 = show.

| Command | Change | Result |
| --- | --- | --- |
| `library_sessions_browse` (new) | Input: `SessionBrowseQuery`: scope, Status option, `rig`, `telescope` (Q1), `withIssues`, `search`, `sort`, `group`, `offset`, `limit`. | `SessionBrowse`: the page, `total`, `groups` and every facet count, from one read transaction (EQB-FR-03, EQB-FR-04, EQB-FR-16). |
| `library_list_sessions` (`library.md:16`) | No new input. | Each `SessionSummary` gains `rig`, plus `suggestedRig` (Q3) and `telescope` (Q1). Rows and order are unchanged. |
| `library_session_filter_counts` (`apps/desktop/src-tauri/src/commands/session_filters.rs:36`) | None. | Unchanged; Home's top line and Pending work keep it. Sessions no longer calls it. |

Sessions calls `library_sessions_browse` alone for its rows and counts. No count on the page comes from a second call, so no import between two reads can split one session across two rig states.

## Order of work inside `library_sessions_browse`

1. Open one read transaction on `Catalog::reader`. Every later step reads through it.
2. Derive the session issue set: the session-owned issues (pin drift and changed frames) as `Library::issues` derives them (`crates/platevault-core/src/issues.rs:105-130`), with the dismissals read from `issue_dismissals`. A session is in the set when one of its issues is not dismissed (EQB-FR-16).
3. Fix the scope: `locationId` and `includeSuperseded`. List two member sets in it: Live, and Trashed (064 LIB-FR-18).
4. Derive each listed session's rig, suggested rig (Q3, EQB-FR-20) and telescope (Q1).
5. Compute the Status counts. For each of the five options, take that option's own members (Trashed for Trashed, Live for the other four), apply that option and every other narrowing, and count (EQB-FR-04).
6. Take the selected Status option's members (Trashed if it is Trashed, else Live) and apply that option. Over them, compute the Rig, issues and telescope (Q1) counts: for each of these facets, apply every other narrowing, then count per option.
7. Apply every narrowing to the selected members to get the matched set, and its `total`.
8. Order the matched set by the group, then the sort, then the default order and session id. Compute `groups` over the whole matched set.
9. Cut the page with `offset` and `limit`, then summarize those rows.
10. Roll the transaction back. Nothing is written.

## Errors

- An `equipmentIds` or `telescopeIds` (Q1) entry that names no saved record is ignored, not refused: a stale URL value must not break the page (EQB-FR-07). The frontend drops it from the URL.
- A `RigFacet` with more than one option is accepted in both answers to Q2. Under Q2 = single, the frontend never sends one.
- A catalog read failure is `PersistenceFailure`, as for the other Sessions reads. A failure while deriving the issue set is the same error. The browse read then returns nothing, not counts without issues.

## Not changed

- `library_list_equipment`, `library_save_equipment`, `library_delete_equipment` (`library.md:25-27`).
- Naming template commands and tokens (EQB-FR-12).
- `crates/contracts/core/src/sessions.rs` (legacy frontend DTOs).

## Bindings

The `apps/desktop/src/bindings/library-index.ts` types are regenerated from the Rust types; they are not edited by hand.

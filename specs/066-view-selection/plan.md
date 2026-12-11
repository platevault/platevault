# Implementation Plan: 066 Project inputs (View selection)

**Spec**: [spec.md](spec.md) · **Run**: `astro-plan-mol-3tb` · **Implement step**: `astro-plan-mol-0ug`
**Basis**: `origin/main` at `8abab6cc1` (2026-12-11). Static source and test audit; nothing was run.

## Summary

The spec was amended to the F4 Project model (D-W100). The backend moved to that model in
`6a758ece5` ("cut the backend over to the Project model"), which deleted the run-era
`view_selection.rs`, `view_geometry.rs` and `views.rs`. Most of the backend is built; the
gaps are mostly on the Project's Sessions step and the Apply sheet in `apps/desktop-ui`.

| Kind | Built | Partly built | Not built | Withdrawn | Total |
|---|---|---|---|---|---|
| FR (VSEL-FR-01..21) | 2 | 12 | 3 | 4 | 21 |
| AC (VSEL-AC-01..35) | 8 | 17 | 1 | 9 | 35 |

This plan replaces the run-era backend plan on the unmerged commit `ac4d6d259`
(branch `066-view-selection-plan`). Its tasks T001 to T011 are closed under
`astro-plan-mol-0ug`; T012 (`astro-plan-j7fik`) stays as the final acceptance task.

Path prefixes: `P/` = `apps/desktop-ui/src/features/projects/`, `L/` =
`apps/desktop-ui/src/features/library/`, `M/` = `crates/platevault-model/src/`,
`C/` = `crates/platevault-core/`, `DB/` = `crates/persistence/library/`,
`IPC/` = `apps/desktop/src-tauri/src/commands/`.

## Technical context

- Rust workspace: model types in `M/`, behaviour in `C/src`, SQL only in `DB/src`, Tauri
  commands in `IPC/`, generated bindings in `apps/desktop/src/bindings/library-index.ts`.
- UI: React + TanStack Query in `apps/desktop-ui`, tests with vitest beside each module.
- Lanes: **w1** owns UI in `apps/desktop-ui`; **w2** owns `crates/`, the IPC commands and
  the bindings.

## Existing work this plan links to (not duplicated)

| Bead | Lane | Covers |
|---|---|---|
| `astro_plan-e0r0d` T3-A (in progress) | w1 | Project session picker: filters, chips, selection, linked sky, summary (FR-03..09) |
| `astro_plan-4offy` T3-B | w1 | Held sessions: readiness, association evidence, last-observed counts, per-frame exclude/restore (FR-09/10/15) |
| `astro_plan-bmt16` T3-C | w1 | Pending changes on Sessions, truthful View reads, leftovers review and exact changes in the sheet, stale-sheet reason, SASpro two-pass (FR-12..14/16/21) |
| `astro_plan-i5u1j` | w2 | Apply preview exposes missing kept-file paths (FR-14, AC-34) |
| `astro_plan-3krbo` | w2 | Quality-state session filter, per-state counts, measurement columns (FR-05) |
| `astro_plan-efr8w` (PR #2146) | w2 | Frozen Project lists its Trashed frame; held-frame read splits Trashed from Retired, with bindings (AC-25). Linked under the implement step |
| `astro-plan-j7fik` T012 | w1 | Final-frontend acceptance through the Tauri MCP bridge |

The gap audit behind T3-A/B/C is `~/fleet/shared/beads-run/platevault/w1-gap-T3.md`.

## Requirement status

### Functional requirements

| ID | Status | Evidence on main | Gap and owner |
|---|---|---|---|
| FR-01 | Built | Sessions join only by an add: `DB/src/project_inputs.rs:104` `add_project_sessions`. Tests: `C/tests/project_inputs.rs:322` `nothing_joins_by_itself_and_a_regroup_never_rekeys_held_frames`, `:671` `each_project_counts_its_own_sessions_and_the_target_counts_them_once` | none |
| FR-02 | Partly | Groups and held sessions `P/sessions-tab.tsx:265` `HeldTable`; suggestions `:393` `suggestionsSection` | "its pending changes (VSEL-FR-12)" are listed on View only (`P/view-tab.tsx:363` `PendingTable`): `bmt16` |
| FR-03 | Partly | Suggestions are Ready sessions with a confirmed subject Target and rig, open Projects only: `DB/src/project_inputs.rs:2082` `suggested`; admission blockers `M/project_inputs.rs:594` `ProjectSuggestion`. Add with basis `P/sessions-tab.tsx:157` | No picker (`e0r0d`). No read of other eligible sessions ("A session of another rig or Target can be added explicitly"), none of "distance, footprint evidence and the group it would join", and no order "by overlap and then angular separation": **T066-01** (w2), **T066-02** (w1) |
| FR-04 | Partly | A session without pointing joins a framing-unknown group: `C/src/project_groups.rs:86` `place_sessions`; test `C/tests/project_inputs.rs:435` `sessions_group_by_rig_optics_and_framing_without_chaining` | "FOV from confirmed equipment … shown with its provenance", "Position unknown", sort after evidence, never zero: **T066-01**, **T066-02** |
| FR-05 | Not built | Session read has no quality filter or measurement fields (`DB/src/lib.rs:475` `SessionSummary`) | Backend `3krbo`; filters and chips in the picker `e0r0d` |
| FR-06 | Not built | Shared table selection exists (`apps/desktop-ui/src/components/app/data-table.test.tsx:330`) | "Selected outside current filters: N", Show selected, Clear selection: `e0r0d` |
| FR-07 | Not built | Each session carries its framing centre and field: `M/session_framing.rs:34` `SessionFraming` | Linked sky toggle and panel outlines: `e0r0d` |
| FR-08 | Partly | A logical capture is held once with its copies: test `DB/tests/f4_schema.rs:592` `captures_copies_and_group_names_are_held_once_per_project`; `C/tests/project_inputs.rs:148` | Picker summary by channel and group with unresolved and Unusable counts: `e0r0d`; copies named on held rows: `4offy` |
| FR-09 | Partly | `M/project_apply.rs:66` `OriginalOffline` blocks Apply. The row links to Locations (`P/apply-words.ts:31`). Planning drops all-Retired or all-Trashed captures (`DB/src/project_view.rs:1094`). The sheet cannot flag it. | `4offy` adds last-observed counts. **T066-06** (w2) adds a typed read. **T066-05** (w1) adds Reconnect, Locate and Remove. |
| FR-10 | Partly | Frame inclusion write `DB/src/project_inputs.rs:308` `set_project_frames`; pending `FramesExcluded` (`M/project_inputs.rs:620`) | UI excludes whole sessions only; per-frame exclude, show and restore: `4offy` |
| FR-11 | Withdrawn | none | - |
| FR-12 | Partly | Changes with sources `M/project_inputs.rs:607` `ChangeSource`, `:620` `PendingChange`; a reopened review reaches every open Project: `C/tests/apply_held_ready.rs:155`, `:339`; Discard of own edits only: `C/tests/project_discard_change.rs:344`, `P/view-tab.tsx:340` `pendingUndo` | "The Sessions step lists the pending changes with their sources": `bmt16`; "the session reads Needs review there": `4offy` |
| FR-13 | Built | Stale edits refused: `C/tests/project_inputs.rs:296` `a_stale_basis_or_revision_is_a_conflict`; restart restores: `C/tests/project_apply.rs:1140`, `:1157`, `:1171`; failed build keeps the View for retry `:1187` | Rendered Retry is checked in `j7fik` |
| FR-14 | Partly | Preview type `M/project_apply.rs:263` `ApplyPreview`. Sheet `P/apply-sheet.tsx:106`, tree `:502` `folderTree`. Pin drift test `C/tests/project_apply.rs:218`. Kept-folder moves `:448`, `:476` | Leftovers first in the sheet, frame deltas, SASpro note: `bmt16`. Missing kept paths before Apply: `i5u1j` |
| FR-15 | Partly | Unusable frames start excluded: `M/project_inputs.rs:432` `on_add`; a later rejection is `LibraryRejected` | Explicit per-frame inclusion: `4offy`. Unavailable inputs flagged before Apply: **T066-06** (FR-15 in its bead) |
| FR-16 | Partly | View step with application, mode, pending count, Apply… and Open in: `P/view-tab.tsx:46` `ViewTab`; tests `P/view-tab.test.tsx:131`, `:227` | Failed reads shown as zero pending: `bmt16` |
| FR-17 | Withdrawn | none | - |
| FR-18 | Withdrawn | none | - |
| FR-19 | Withdrawn | none | - |
| FR-20 | Partly | `M/project_apply.rs` `ForeignFile`; tick boxes in the sheet; test `C/tests/project_apply.rs:580` | Review of kept files on the next Apply, in the sheet: `bmt16` |
| FR-21 | Partly | Basis digest refusal: `C/tests/project_apply.rs:293` `a_sheet_the_project_or_the_library_moved_past_is_refused`; stale notice `P/apply-sheet.tsx:117`, `:168` | "names what changed": `bmt16` |

### Acceptance scenarios

| ID | Status | Evidence on main | Gap and owner |
|---|---|---|---|
| AC-01 | Partly | Suggestions follow confirmed Target and rig, never OBJECT (`DB/src/project_inputs.rs:2082`) | "the Esprit sessions follow"; order: **T066-01**, **T066-02** |
| AC-02 | Partly | Joins a framing-unknown group (FR-04 evidence) | "Position unknown and no distance value (not 0)", sorts after: **T066-01**, **T066-02** |
| AC-03 | Not built | none | `e0r0d` |
| AC-04 | Partly | One Project's exclusion leaves other Projects' totals alone: `C/tests/project_inputs.rs:697` | Excluding six frames in the UI: `4offy` |
| AC-05 | Withdrawn | none | - |
| AC-06 | Partly | A new session is suggested, and an add waits for Apply: `C/tests/project_inputs.rs:777` `edits_never_touch_the_view_and_read_as_pending_changes_by_source` | Offline row reads Unavailable: `4offy` |
| AC-07 | Withdrawn | none | - |
| AC-08 | Partly | An add keeps identities: `C/tests/project_inputs.rs:250` | Reason names the Target and rig: `e0r0d` with **T066-01** |
| AC-09 | Partly | `OriginalOffline` blocker with a Locations link | Reconnect, locate and remove on the row: **T066-05** |
| AC-10 | Built | A Library rejection is a labelled pending removal: `C/tests/project_inputs.rs:849`; Project edits never touch the View: `:777` | none |
| AC-11 | Withdrawn | none | - |
| AC-12 | Built | `C/tests/project_inputs.rs:777`; swap keeps `View (previous)/`: `C/tests/project_apply.rs:326` | none |
| AC-13 | Partly | `capture_inclusion` starts Unusable excluded | Explicit inclusion: `4offy` |
| AC-14 | Withdrawn | none | - |
| AC-15 | Partly | One capture per logical frame: `DB/tests/f4_schema.rs:592` | "Each frame names its other physical copy" on held rows: `4offy` |
| AC-16 | Partly | Add to Project for one session into an open Project: `L/add-to-project.tsx:23` | Several selected Sessions, and "asks for a Project, new or existing": **T066-03** (w1) |
| AC-17 | Partly | Groups by rig, optics and framing: `C/tests/project_inputs.rs:435`; goals per subject: `DB/tests/project_progress.rs:403` (one session only). Placement fits by rig and optics, not subject: `C/src/project_groups.rs:95`-`:107`; without pointing it takes the first match, so a second subject's session joins the first subject's group | Each subject in its own groups, with per-subject goals: **T066-08** (w2). Rendered in `j7fik` |
| AC-18 | Partly | The add names the rig it adds (`features/targets/add-to-project.tsx:156`); groups never mix rigs (`C/tests/project_inputs.rs:435`) | The rig note in the picker: **T066-02**, from the **T066-01** read |
| AC-19 | Built | `C/tests/project_inputs.rs:671`, `:777` | none |
| AC-20 | Built | No suggestions unless open: `DB/src/project_inputs.rs:2086`; none once closed `DB/tests/f4_schema.rs:641`; UI `P/view-tab.test.tsx:639` | none |
| AC-21 | Withdrawn | none | - |
| AC-22 | Withdrawn | none | - |
| AC-23 | Withdrawn | none | - |
| AC-24 | Partly | Association change is `SessionNotReady`, the session stays (`M/project_inputs.rs:691`); a re-confirmed held session keeps counting: `DB/tests/project_progress.rs:533` | New Target on the held row: `4offy` |
| AC-25 | Partly | `Members::Trashed` at `DB/src/lib.rs:1453`, unproven for frozen Projects. The held-frame read folds Trashed and Retired into one `Unresolved` state (`DB/src/held_frames.rs:110`) | The Trashed state in the read, its bindings and the frozen-Project test: `efr8w` (PR #2146). The marker on held frames: **T066-04** (w1) |
| AC-26 | Withdrawn | none | - |
| AC-27 | Withdrawn | none | - |
| AC-28 | Built | `C/tests/apply_final_gate.rs:122`, `C/tests/project_apply.rs:326`; sheet lists changed copies | none |
| AC-29 | Partly | Refusal: `C/tests/project_apply.rs:293` | The refreshed sheet names the new removal: `bmt16` |
| AC-30 | Partly | Changes `P/apply-sheet.tsx:365` `ChangesSection`, tree `:502`, re-add note `P/apply-words.ts:161` `changesFolderLayout`, two-View space `P/apply-sheet.space.test.tsx` | Frames added as counts: `bmt16` |
| AC-31 | Built | `C/tests/project_apply.rs:188` `an_offline_original_refuses_apply_and_changes_nothing` | none |
| AC-32 | Built | `C/tests/project_apply.rs:326`, `:580` | none |
| AC-33 | Built | `P/view-tab.test.tsx:561`-`:639`; `C/tests/project_discard_change.rs:344` | none |
| AC-34 | Partly | Backend review and kept moves: `C/tests/project_apply.rs:448`, `:476`, `:494` | Review first in the sheet: `bmt16`; kept missing before Apply: `i5u1j` |
| AC-35 | Partly | The changed file reaches the preview: `C/tests/project_apply.rs:218`; reassign link `P/apply-words.ts:53` | The sheet names the pin's kind only, not its file: **T066-05** |

## Gap plan

### T066-01 (`astro_plan-qjb1i`): Picker evidence read (w2, backend)

Covers FR-03, FR-04, AC-01, AC-02, AC-08, AC-18. Spec: "Footprint and pointing evidence,
where present, order the list by overlap and then angular separation. Each row shows …
distance, footprint evidence and the group it would join."

- Approach: one read-only command `project_session_picker(project_id)`. It lists the Ready,
  confirmed-Target, not-superseded, not-held sessions: the Project's suggestions first
  (reuse `suggested`, `DB/src/project_inputs.rs:2082`), then other rigs and Targets with
  what an add would add. Each row has its match reason (subject and rig ids) and admission blockers.
  It also has the FOV with its provenance (confirmed equipment or header). It has the
  angular separation to the nearest subject and the overlap with the group it would join,
  both `None` when unknown. The group it
  would join comes from a dry run of `place_sessions` (`C/src/project_groups.rs:86`) with
  `framing_offset` (`C/src/grouping/framing.rs:152`). Order: suggested, then overlap,
  then separation, unknown last.
- Files: new `M/project_picker.rs`, `C/src/project_picker.rs`,
  `C/tests/project_picker.rs`, `IPC/project_picker.rs`; one read in
  `DB/src/project_inputs.rs`; registration in `IPC/mod.rs` and `library_shell.rs`;
  regenerated bindings. No edit of `DB/src/lib.rs` (held by `3krbo`).
- Failing test first: `C/tests/project_picker.rs`: suggestions before an Esprit session,
  a session with no pointing last with `separation_deg == None`, and a no-Target session
  absent.

### T066-02 (`astro_plan-2abx9`): Picker rows show evidence (w1, UI)

Covers FR-03, FR-04, AC-01, AC-02, AC-18. Waits on T066-01 and `e0r0d` (same files).
T3-A (`e0r0d`) ships the picker without these columns; T066-02 takes them over once
the read lands. Render distance, overlap, FOV and its provenance, "Position unknown" with no distance, the
group it would join and the rig/Target note; sort as the read orders. Files:
`P/session-picker*` and tests. Failing test first: a row without pointing reads
Position unknown, shows no distance and sorts last.

### T066-03 (`astro_plan-t4g72`): Add selected Sessions to a Project, new or existing (w1, UI)

Covers AC-16. Spec: "PlateVault asks for a Project, new or existing, and adds the sessions
only once that Project exists." Reuse `L/add-to-project.tsx` and the New Project dialog
(`P/new-project-dialog.tsx`); add a batch action on the Sessions list. The dialog today
navigates on success; give it an `onCreated(id, revision)` callback so the batch adds at that
revision. The existing `project_add_sessions` takes several sessions. Files:
`L/add-to-project.tsx`, `L/sessions-page.tsx`, `P/new-project-dialog.tsx`, new
`L/add-to-project.test.tsx`. Waits on `astro_plan-serlt` (T3-F) and `astro_plan-mrzig`
(073 rig facet), which edit `sessions-page.tsx`; the T2 cluster `astro_plan-ilwo5` waits on it. Failing test first: two selected sessions, New Project, one
`projectAddSessions` call after the create returns, none on cancel.

### T066-04 (`astro_plan-j7swj`): Trashed marker on a frozen Project's frames (w1, UI)

Covers AC-25. A Closed or Archived Project lists the held frame "marked Trashed". Waits on
`4offy` (owns `P/held-captures*`) and `efr8w` (PR #2146: the Trashed state and the backend proof). Files: `P/held-captures*`
and tests. Failing test first: a Closed Project's held capture whose copies are all
Trashed reads Trashed and is not counted in totals.

### T066-05 (`astro_plan-r7x5z`): Unresolved inputs offer reconnect, locate and remove in the sheet (w1, UI)

Covers FR-09, AC-09. Spec: "Reconnect, locate or explicit removal are offered, and Apply
cannot omit it silently." Each unresolved input from T066-06 offers Locate a copy and Remove session from Project
(`projectRemoveSessions`). Reconnect (Locations) is offered too, except for retired inputs. A pin-drift row also names the
pinned file (AC-35). Waits on T066-06, on `bmt16` and on `astro_plan-45p0w` (T4-U6),
which edit `P/apply-sheet.tsx` and `P/apply-words.ts`. Files: `P/apply-sheet.tsx`, `P/apply-words.ts`,
`P/apply-sheet.unresolved.test.tsx`. Failing test first: an offline original row offers
the three actions and Apply stays disabled.

### T066-06 (`astro_plan-pu85p`): Apply preview lists unresolved inputs (w2, backend)

Covers FR-09, FR-15, AC-09. Spec: "An unresolved logical frame is flagged; it can be replaced,
removed, or blocks Apply." FR-15: an input that became unavailable is flagged before Apply,
never dropped. Add a typed list of unresolved inputs to `ApplyPreview` (`M/project_apply.rs:263`).
List each held, included capture with no live copy or an offline original. Give its
session id, capture key, last path and reason (offline, missing, unreadable, retired, trashed). Today a capture
whose copies are all Retired or Trashed is dropped at `DB/src/project_view.rs:1094`. Files:
`M/project_apply.rs`, `C/src/apply.rs`, `DB/src/project_view.rs`,
`C/tests/project_apply.rs`, bindings. Waits on `astro_plan-i5u1j` (same files). Failing
test first: a held capture whose only copy is Trashed appears in the preview with its
session id and reason trashed, and Apply refuses. For FR-15, a held, included capture that
became unavailable after it joined is listed, not omitted, and Apply refuses.

### T066-07: withdrawn, duplicate of `astro_plan-efr8w`

The Trashed/Retired split in the held-frame read is PR #2146 (`efr8w`): model, held-frame
read, bindings and a Closed and Archived Project test. Its bead `pxioz` is closed as a
duplicate. `efr8w` is linked under the implement step; T066-04 and `j7fik` wait on it.

### T066-08 (`astro_plan-9jz97`): Each subject's sessions get their own framing groups (w2, backend)

Covers AC-17. Spec: a two-subject Project keeps each subject's sessions in their own framing
groups, with goals per subject. `place_sessions` (`C/src/project_groups.rs:95`-`:107`) fits a
group by rig and optics only; without pointing it takes the first match. Neither
`SessionToPlace` (`:38`) nor `ProjectGroup` (`M/project_inputs.rs:304`) carries a subject.
Carry the subject Target into placement (built at `C/src/projects.rs:395`) and require it in
the fit. Files: `C/src/project_groups.rs`, `C/src/projects.rs`, `M/project_inputs.rs` if the
group gains a field, `DB/src/project_inputs.rs`, `C/tests/project_inputs.rs`,
`DB/tests/project_progress.rs`, bindings if the model changes. Waits on T066-06 (bindings).
Failing test first: an NGC and an M81 session on one rig and optics, without pointing, land
in two groups (today one); with both held, each subject's goal counts only its own frames.

## Order

Four w2 tasks share the generated bindings file.
They run in turn: `i5u1j`, T066-01, T066-06, T066-08.
`efr8w` (PR #2146) also changes them; whichever lands second regenerates on rebase.
`3krbo` also changes the bindings. It runs after T066-08 and regenerates them on rebase.

```
i5u1j -> T066-01 -> T066-06 -> T066-08            (w2)
efr8w (PR #2146, in progress)                      (w2)
T066-01, e0r0d ---------------------> T066-02     (w1)
serlt, mrzig -----------------------> T066-03 -> ilwo5
4offy, efr8w -----------------------> T066-04     (w1)
bmt16, 45p0w, T066-06 --------------> T066-05     (w1)
all of the above, 3krbo -----------> j7fik (final acceptance; ilwo5 is spec 064/065 scope, not a 066 gate)
```

## Notes

- `j7fik`'s acceptance text predates D-W100: it names membership revisions, Refresh
  selection and a Review step, all withdrawn. Its acceptance is rewritten to the current IDs (see the bead).
- Not checked: rendered behaviour, the fixtures, and UI Retry on a failed write.

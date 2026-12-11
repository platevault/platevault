# Implementation Plan: Results in Output/, Copy to Output and the master offer

**Spec**: [spec.md](spec.md) (`070-results-reuse`)
**Base**: `origin/main` at `8abab6cc1` (2026-12-11), schema v32
**Run**: `astro-plan-mol-clr`, implement step `astro-plan-mol-asw`

This plan replaces the pre-F4 plan on branch `070-results-reuse-plan` (`d1b06c33`). That plan
covered acceptance, lineage, product inputs and runs, which D-W93, D-W94 and D-W98 withdrew.

## Summary

The backend, the catalog and the IPC are built. The Output tab exists in `apps/desktop-ui`.
Three things are left. The UI must match the spec, a few tests must name its outcomes, and the
final acceptance runs through the dev Tauri MCP bridge.

| Status | FRs | ACs | Total |
| --- | --- | --- | --- |
| Built | 2 | 3 | 5 |
| Partial | 4 | 10 | 14 |
| Missing | 0 | 0 | 0 |

Withdrawn ids (FR-03, 04, 05, 09, 10; AC-03 to 05, 08 to 10, 13, 14, 16 to 22, 26) get no tasks.
PV-RES-SC-04 and the removal edge case are Built. PV-RES-SC-01 and SC-02 close with T013.

## Existing implement-step children

`bd list --parent astro-plan-mol-asw`: 13 children, 12 closed, 1 open.

| Bead | State | What it delivered |
| --- | --- | --- |
| T001 `astro-plan-x0l7q` to T012 `astro-plan-dd5ff` | closed | Backend, catalog, IPC and verification (PRs #1782, #1784, #1785, then the F4 cutover #1851) |
| T013 `astro-plan-jd1y1` | open | Final-frontend acceptance; blocked by `astro-plan-ocyuc` (w1 frontend epic) |

Other open beads that already cover a gap, linked to the implement step rather than duplicated:

| Bead | Lane | Covers |
| --- | --- | --- |
| `astro_plan-12h20` (PR #2128, open) | w1 | Kind and Channel as row cells; Copy to Output starts in `Processing/`; recorded table after Close/Archive |
| `astro_plan-j7uiw` | w1 (spec:068, spec:070) | Generated master offers on the Output step, with Hide and Restore, refused on a Closed or Archived Project |

Both had no acceptance criteria. This run added them with `bd update`, and gave `astro_plan-j7uiw`
the `spec:070` label.

## Requirement status

Code pointers are `path:line` on `8abab6cc1`. Tests are named by function or `it` text.

### Functional requirements

| Id | Status | Evidence | Gap and owner |
| --- | --- | --- | --- |
| RES-FR-01 | Partial | Watcher `crates/platevault-core/src/project_output/watch.rs:102`, started at `apps/desktop/src-tauri/src/library_shell.rs:531`; set details `crates/platevault-core/src/project_output.rs:691`; kinds `crates/platevault-model/src/project_output.rs:46`; UI `apps/desktop-ui/src/features/projects/output-tab.tsx:90`. Tests: `the_watcher_lists_every_file_as_it_is_written_and_settles_it`, `the_library_sets_a_results_kind_and_channel`, `kind_and_channel_stay_through_every_pass`, `every_dropdown_kind_decodes`, output-tab "offers every Kind RES-FR-01 names and the Channels…" | Kind and Channel are one text cell plus a dialog (`output-tab.tsx:114`), not row dropdowns: `astro_plan-12h20`. UI tests for state and panel: T-B2 |
| RES-FR-02 | Partial | `copy_to_output` `crates/platevault-core/src/project_output.rs:721`, IPC `apps/desktop/src-tauri/src/commands/project_output.rs:40`. Tests: `copy_to_output_lists_a_verified_copy_and_leaves_the_source`, `copy_to_output_never_overwrites`, `a_restart_finishes_copies_and_finds_what_arrived_while_closed` | Picker opens without a start folder (`apps/desktop/src-tauri/src/commands/library_dialogs.rs:333`): `astro_plan-12h20`. No image-file filters: T-B1 |
| RES-FR-06 | Built | Protection `crates/platevault-core/src/project_output.rs:837`, used by `crates/platevault-core/src/wrap_up/clean_up.rs:129` and `wrap_up/trash.rs:151`. Tests: `clean_up_retires_only_the_reviewed_rows_and_never_output`, `trash_offers_an_adopted_master_source_as_a_duplicate_and_never_output`, `output_and_offered_masters_are_protected` | An explicit "close with no Result" test: T-B4. |
| RES-FR-07 | Partial | See the list below the table. | Closed Output shows no table (`output-tab.tsx:123`): `astro_plan-12h20`. Output step offers: `astro_plan-j7uiw`. Wrap up UI test: T-B3. |
| RES-FR-08 | Built | `OUTPUT_PANELS` `crates/platevault-model/src/project_output.rs:28`; membership `panel_of` `crates/platevault-core/src/project_output.rs:95`, set on each scanned file at `crates/platevault-core/src/project_output/watch.rs:463`; panel column `output-tab.tsx:115`. Test: `a_panel_result_belongs_to_its_panel_folder_alone` | UI test of the panel column: T-B2 |
| RES-FR-11 | Partial | Classify `crates/platevault-core/src/project_output.rs:429`, offers `:650`, Hide `:476`, Restore `:499`; IPC `commands/project_output.rs:114` (`astro_plan-ixjo4`). Tests: `a_generated_master_is_offered_once_per_digest`, `processing_master_offers_list_age_from_capture_date_and_hidden` | No desktop-ui caller of `projectProcessingMastersList`: `astro_plan-j7uiw` |

RES-FR-07 evidence:

- Closed is read-only: `copy_waits_for_another_operation_and_a_closed_output_is_read_only`.
- Hide and Restore of an offer are refused when closed: `a_master_offer_cannot_be_hidden_or_restored_on_a_closed_or_archived_project` (`astro-plan-wre19.17`).
- The IPC names the refused master: `hiding_and_restoring_a_master_name_the_master_they_refuse`.
- One operation per Project: `one_active_operation_per_project_and_none_once_closed`.
- The Wrap up blocker is at `crates/persistence/library/src/project_wrap_up.rs:174`.
- Its test is `wrap_up_runs_its_steps_in_order_and_reopens_back_to_front`.

### Acceptance scenarios

| Id | Status | Evidence | Gap and owner |
| --- | --- | --- | --- |
| RES-AC-01 | Partial | `the_watcher_lists_every_file_as_it_is_written_and_settles_it` proves the backend state. The State cell (`output-tab.tsx:76`) shows `output_refused_writing`, which reads "The file is still being written" (`apps/desktop-ui/messages/en-GB.json:6562`), not "Still being written" | Label fix and an exact State-cell assertion: T-B2 |
| RES-AC-02 | Partial | `copy_to_output_lists_a_verified_copy_and_leaves_the_source` | Start in `Processing/`: `astro_plan-12h20`; UI copy test: T-B2 |
| RES-AC-06 | Partial | Close has no Result gate (`crates/persistence/library/src/project_wrap_up.rs:71`) | No test closes with an empty `Output/`: T-B4 |
| RES-AC-07 | Partial | Backend blocker `project_wrap_up.rs:174`, test `wrap_up_runs_its_steps_in_order_and_reopens_back_to_front`; UI reason `apps/desktop-ui/src/features/projects/wrap-up.tsx:74` | No UI test names the running Apply: T-B3 |
| RES-AC-11 | Built | `panel_of` `crates/platevault-core/src/project_output.rs:95`, `watch.rs:463`; test `a_panel_result_belongs_to_its_panel_folder_alone` | UI test: T-B2 |
| RES-AC-12 | Partial | No mosaic completeness check exists | No test closes a mosaic without an assembled image: T-B4 |
| RES-AC-15 | Partial | `a_generated_master_is_offered_once_per_digest` | Offer on the Output step: `astro_plan-j7uiw` |
| RES-AC-23 | Partial | Watcher test above; UI refetch `output-tab.tsx:95`; Rescan in More `output-tab.tsx:111`, `watch.rs:126`. The State cell has the RES-AC-01 copy gap | Label fix, exact State-cell assertion and a UI test of Rescan in More: T-B2 |
| RES-AC-24 | Partial | `the_library_sets_a_results_kind_and_channel`; output-tab "sets one Result's Kind and Channel…" | Row dropdowns: `astro_plan-12h20` |
| RES-AC-25 | Partial | `copy_to_output_never_overwrites` | Start folder: `astro_plan-12h20`; image-file filters: T-B1 |
| RES-AC-27 | Built | Paths kept relative to `Output/` at `crates/platevault-core/src/project_output/watch.rs:449` (`strip_prefix`), shown by `output-tab.tsx:113`; the watcher only reads the tree (`watch.rs:390`). Test: same watcher test (`final/`, `drafts/` at `crates/platevault-core/tests/project_output.rs:380`) | none |
| RES-AC-28 | Built | Copy and scan are separate paths: `copy_to_output` `crates/platevault-core/src/project_output.rs:721` writes `Output/`, the scan at `watch.rs:392-409` only reads it. Test: `a_tool_rerun_changes_no_output_byte` | none |
| RES-AC-29 | Partial | `a_master_offer_cannot_be_hidden_or_restored_on_a_closed_or_archived_project` (core only) | Output step, Closed and Archived: `astro_plan-j7uiw`. Calibration's Show hidden list, Closed and Archived: T-B5 |
| PV-RES-SC-04 | Built | As RES-AC-28: `project_output.rs:721` and `watch.rs:392-409`. Test: `a_tool_rerun_changes_no_output_byte` | none |
| Edge: removal | Built | Scan reconciliation `record_output_scan` `crates/persistence/library/src/project_output.rs:196`; an unreadable folder stops at `watch.rs:443`. Test: `removal_leaves_the_table_and_an_unreadable_folder_keeps_its_files` | none |

## New task beads

| Plan id | Bead | Lane | Labels |
| --- | --- | --- | --- |
| T-B1 | `astro_plan-ke342` | w1 | desktop-ui |
| T-B2 | `astro_plan-3yj06` | w1 | desktop-ui |
| T-B3 | `astro_plan-4131s` | w2 | desktop-ui |
| T-B4 | `astro_plan-firse` | w2 | backend |
| T-B5 | `astro_plan-7twa7` | w1 | desktop-ui |

The implement step `astro-plan-mol-asw` waits on all five and on `astro_plan-12h20` and
`astro_plan-j7uiw`. T013 waits on the same seven.

## Design of the remaining work

### T-B1: image-file filters on Copy to Output

- Extend `library_pick_file_in`, the command PR #2128 adds in `apps/desktop/src-tauri/src/commands/library_dialogs.rs`, with filters.
- Reuse the builder pattern of `apps/desktop/src-tauri/src/commands/native.rs:77`.
- The filters are "Images" (`fit`, `fits`, `fts`, `xisf`, `tif`, `tiff`, `png`, `jpg`, `jpeg`) and "All files".
- Keep "All files" because a user may keep any file in `Output/`.
- The filter list is fixed in the command, so the IPC signature does not change.
- **Bindings**: none, if the signature stays fixed. If filters become an argument, regenerate `apps/desktop/src/bindings/library-index.ts`, at the `libraryPickFileIn` entry beside `libraryPickFile` (around line 2301).

### T-B2: Output tab tests

Add `apps/desktop-ui/src/features/projects/output-tab.test.tsx` cases for:

- the State cell of a settling row reading exactly "Still being written" (RES-AC-01, RES-AC-23);
- the panel column (RES-AC-11);
- Rescan in More replacing the listing (RES-AC-23);
- a copy that lands, and the no-overwrite refusal shown in the dialog (RES-AC-02, RES-AC-25);
- relative paths under subfolders (RES-AC-27).

Tests, plus one production fix: the settling State cell uses `output_refused_writing` ("The file
is still being written"), so T-B2 changes that cell to the spec's "Still being written". Any other
production change only if a test exposes a defect.

### T-B3: Wrap up refusal names the running Apply

A test in `apps/desktop-ui/src/features/projects/wrap-up-close.test.tsx`: given
`wrap_up_status` with `operation_running` of kind Apply, the Wrap up item is unavailable and
its reason names Apply (RES-AC-07).

### T-B4: Close needs no Result

A new core test file, `crates/platevault-core/tests/close_without_result.rs`. PR #2108 edits
`tests/wrap_up.rs`, so the test does not go there. Cases:

- an empty `Output/` closes (RES-AC-06);
- a mosaic with panel results and no assembled image closes (RES-AC-12);
- every file in `Output/` is unchanged after Close without archive (RES-FR-06).

### T-B5: Calibration's Show hidden refuses a Closed or Archived Project's offer

RES-AC-29 needs the refusal on two screens. `astro_plan-j7uiw` owns the Output step. On
`8abab6cc1` no desktop-ui screen renders Calibration's Show hidden list: the
`calibration_hidden_masters` messages have no caller. T-B5 adds the refusal there, for Hide and
Restore, on a Closed and on an Archived Project, after `astro-plan-fd7y7` builds the Calibration
Hidden and Restore surface. The backend refusal is `crates/platevault-core/src/project_output.rs:476`
and `:499`.

### Data model, IPC and migration

- **Data model**: no change. `OutputObservation` and `ProcessingMasterOffer` (`crates/platevault-model/src/project_output.rs:114`, `:167`) hold every field the spec needs.
- **IPC**: only the picker command of PR #2128, plus T-B1's filters inside it.
- **Migration**: none needed. The schema stays at main's v32.

### Final acceptance

`astro-plan-jd1y1` (T013) runs J26, J27 and J24/S15 through the dev Tauri MCP bridge after the
UI work lands. Its acceptance still names pre-F4 behaviour (Attach, Accept, Reopen, Move run to
Trash). This run rewrites it to the F4 ACs and makes it wait on the UI beads above.

## Task order

```
astro_plan-x12sk (PR #2083) -> astro_plan-12h20 (PR #2128) -> astro_plan-j7uiw -> T-B1 -> T-B2 -> astro-plan-jd1y1
astro_plan-tuuyi -> T-B3                                                                  -> astro-plan-jd1y1
T-B4 (independent)                                                                        -> astro-plan-jd1y1
astro-plan-fd7y7 -> T-B5                                                                  -> astro-plan-jd1y1
astro-plan-ocyuc                                                                          -> astro-plan-jd1y1
```

The four beads that edit `output-tab*` (12h20, j7uiw, T-B1, T-B2) form one chain, so no two of
them edit those files at once.

Two more files are shared, and `bd dep add` orders them:

- `apps/desktop-ui/src/features/projects/wrap-up.tsx`: `astro_plan-tuuyi` owns it; T-B3 edits it
  only for a defect fix, so T-B3 waits on tuuyi.
- `apps/desktop/src/bindings/library-index.ts`: `astro_plan-x12sk` regenerates it, and its PR
  #2083 is approved. `astro_plan-12h20` (PR #2128) also changes it, so 12h20 waits on x12sk and
  regenerates after a rebase. T-B1 changes it only if its signature changes, and already waits
  on 12h20.

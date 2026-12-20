# Library inventory: backend verification

**Backend: 75 met, 2 n/a (UI only: LIB-FR-14, LIB-AC-13), 77 in all. UI: 22 are pending-UI.** No requirement is partial or missing. The [specification](spec.md) skips LIB-AC-44. The rendered Library UI is not yet shown running: `astro-plan-4zm11` (the w1 J19 run) is open, so every UI clause stays **pending-UI**, not met. `astro-plan-mol-tih` can close its backend part only. It must not close as a whole until 4zm11 reports.

Reviewed main at `4566bbb7068726930a7d7d23567b9eb3f4ab5132` (2026-12-20). The earlier review, at `45ef61943a5b9582287effa5426d3a8bb371806c`, found 44 verified, 30 partial and 3 missing and filed 16 gap beads. All 16 are closed with merged PRs, listed below. Checkmarks cover backend behavior only. This report makes no UI verdict.

## What ran

Rust 1.99.0, Linux aarch64, locked dependencies, on main at the commit above. Two targeted runs, no failures:

| Run | Scope | Passed | Failed |
| --- | --- | ---: | ---: |
| 1 | `persistence_library` (unit and every integration target), `platevault_model` field paths and preferences | 596 | 0 |
| 2 | `platevault_core` (every integration target, including `duplicate_scan`, `calibration_import`, `wrap_up`, `library_confirmed_target`) | 619 | 0 |

Run 1 also tried `-p platevault_core --test activity_feed`; that target does not exist in `platevault_core` (the Activity tests live in `persistence_library`). Reproduce with `cargo test --locked --no-fail-fast -j 4 -p <package> --test <target>`. These are targeted runs, not the whole workspace.

Not run: desktop IPC tests (`apps/desktop/src-tauri/tests`), UI tests, the ignored `real_volume_*` tests, live SMB and live SIMBAD. Those rows say "source" where they rest on reading code. Fixture tests do not establish rendered results.

Paths: C = `crates/platevault-core/tests`. CS = `crates/platevault-core/src`. P = `crates/persistence/library/tests`. PS = `crates/persistence/library/src`. M = `crates/platevault-model/src`. MT = `crates/platevault-model/tests`. IPC = `apps/desktop/src-tauri/src`. Rows that were verified at the earlier commit and whose test files are unchanged and green in the runs above keep their earlier evidence by file and test; line numbers for `PS/lib.rs` have moved since, so cite tests by name there.

## Gaps closed since the earlier review

| Gap bead | Requirements | PR (merge commit) | Evidence on main (read at the commit above) |
| --- | --- | --- | --- |
| kxd8k | FR-01 | #2130 `83c40e79` | `PS/setup.rs:32-47`: Finish returns `InvalidInput` with no active Captures location |
| 0doqz | FR-05, AC-39 | #2133 `942db948` | `C/library_confirmed_target.rs`: `a_confirmed_off_field_target_keeps_its_footprint_mismatch` |
| e4fx1 | FR-09, AC-14 | #2138 `a6b19949` | `M/frame_review.rs:1481-1492` (`ChangedContent` filter); `C/frame_review_intake.rs:403` `the_changed_content_filter_selects_only_drifted_frames` |
| ggdwo | FR-12, AC-37 | #2380 `bca15d3f` | `PS/activity_feed.rs:301,651` read `session_lineage` for corrections |
| yrz6j (dup of e4bby) | FR-17, FR-20, AC-21 | #2376 `3c66b60e` | `PS/session_filters.rs:333-337` computes the Needs review queue and its count |
| efr8w | FR-18, AC-19 | #2146 `0baf6faa` | `C/wrap_up.rs:2523` `a_frozen_project_lists_its_trashed_frame_marked_trashed` |
| g7m9f (dup of 7mer6) | FR-22, AC-24 | #2370 `4efbbe3a` | `P/session_duplicates.rs:136` `the_duplicates_filter_lists_sessions_with_extra_hashed_copies`, `:125` unhashed copies are no duplicates, `:168` trashed copy counts none |
| cvobn | FR-23, AC-33 | #2199 `e617186e` | `P/f4_schema.rs:594` `a_session_leaves_needs_calibration_when_its_pinned_bytes_return` |
| 1jxbj, wcxhw | FR-24, FR-25, FR-29, AC-25, AC-26, AC-40, AC-41 | #2236 `dfca16d4` | `PS/calibration/sessions/preview.rs` (new); tests `review_shows_each_new_sessions_calibration_before_anything_is_written`, `a_no_chosen_in_review_is_recorded_on_the_imported_session`, `moving_a_split_slider_keeps_each_sessions_calibration` |
| n9xrh | FR-26, AC-28 | #2135 `2f3cfcd7` | `PS/calibration/adoption.rs`; tests `a_master_imported_as_one_camera_is_adopted_on_that_camera`, `a_second_import_never_replaces_a_confirmed_camera` |
| 5nanr (dup of spp3x) | FR-28, AC-38 | #2225 `a6813fee` | `PS/lib.rs:889,5890-5966,6495-6524` carry name and notes with the first frame; `P/session_edit.rs:50,170` |
| c1jxz | FR-30 | #2127 `a40eb997` | `P/location_inventory.rs`: `blank_display_name_is_refused_as_the_display_name_field` |
| jxgoa | AC-46 | #2144 `68aaa7f5` | `P/plan_criteria.rs:130-139`: a negative `minAltitudeDeg` through the Library save names the field and stores nothing |
| sydyp | AC-42 | #2148 `cbba811a` | `C/session_calibration.rs`: `restoring_a_hidden_flat_master_matches_the_waiting_and_hints_the_pinned` |
| 0ero2 | AC-43 | #2456 `a3d810b7` | `C/duplicate_scan.rs` (index and import each start a duplicate scan) |

Legacy note: `inventory_session_notes_update` is still registered (`IPC/commands/inventory.rs:63`). It writes the old `acquisition_session` tables, not the Library Session, so it counts toward no requirement. Removing it is cleanup, not a 064 item.

## Legend

`[x]` means the backend behavior is met. **pending-UI** means a rendered control, route, label or interaction in the row still waits on `astro-plan-4zm11`. A pending-UI row is not met until that run reports.

## Functional requirements

- [x] **LIB-FR-01** ([spec:90](spec.md#L90)). Independent roots and editable names (`P/catalog.rs`); Finish needs an active Captures location (`PS/setup.rs:32-47`, `kxd8k`). **pending-UI**: row columns.
- [x] **LIB-FR-02** ([spec:91](spec.md#L91)). `C/library.rs`, `C/inventory.rs`: real FITS and XISF scanned, digests unchanged.
- [x] **LIB-FR-03** ([spec:92](spec.md#L92)). `C/inventory.rs`, `P/catalog.rs`: per-file issues, progress, batch regroup, provisional locations.
- [x] **LIB-FR-04** ([spec:93](spec.md#L93)). `C/inventory.rs`, `C/session_framing.rs`, `C/import.rs`.
- [x] **LIB-FR-05** ([spec:94](spec.md#L94)). `C/library_confirmed_target.rs` (`0doqz`), `C/targets.rs`.
- [x] **LIB-FR-06** ([spec:95](spec.md#L95)). `C/inventory.rs`, `P/catalog.rs`.
- [x] **LIB-FR-07** ([spec:96](spec.md#L96)). `C/library.rs`, `P/catalog.rs`.
- [x] **LIB-FR-08** ([spec:97](spec.md#L97)). `C/library.rs`, `P/catalog.rs`.
- [x] **LIB-FR-09** ([spec:98](spec.md#L98)). Distinct `ChangedContent` filter (`M/frame_review.rs:1481-1492`, `e4fx1`); `C/library.rs`, `C/apply_held_ready.rs`.
- [x] **LIB-FR-10** ([spec:99](spec.md#L99)). `C/library.rs`, `C/targets.rs`, `P/activity_feed.rs`. **pending-UI**: navigation and section ownership.
- [x] **LIB-FR-11** ([spec:100](spec.md#L100)). `P/plan_criteria.rs`, `P/activity_feed.rs`.
- [x] **LIB-FR-12** ([spec:101](spec.md#L101)). Lineage is read by Activity (`PS/activity_feed.rs:301,651`, `ggdwo`); `P/catalog.rs`, `C/apply_held_ready.rs`.
- [x] **LIB-FR-13** ([spec:102](spec.md#L102)). `C/targets.rs`, `C/library_targets.rs`.
- [ ] **LIB-FR-14** ([spec:103](spec.md#L103)). **pending-UI.** Only the release guard is in source (`IPC/library_shell.rs`); the live index, session query and navigation run is `astro-plan-4zm11`.
- [x] **LIB-FR-15** ([spec:104](spec.md#L104)). `P/catalog.rs`, `C/library.rs`.
- [x] **LIB-FR-16** ([spec:105](spec.md#L105)). `CS/import.rs`, `C/import.rs`.
- [x] **LIB-FR-17** ([spec:106](spec.md#L106)). Needs review filter and count (`PS/session_filters.rs:333-337`, `yrz6j`); `P/session_filters.rs`. **pending-UI**: rig note.
- [x] **LIB-FR-18** ([spec:107](spec.md#L107)). `C/wrap_up.rs:2523` (`efr8w`); `P/trash.rs`, `P/project_progress.rs`, `C/library_cleanup.rs`.
- [x] **LIB-FR-19** ([spec:108](spec.md#L108)). `P/network.rs` (simulated unmount and remount, not a physical SMB mount).
- [x] **LIB-FR-20** ([spec:109](spec.md#L109)). Next Needs review row from the queue (`yrz6j`); `C/frame_review_intake.rs`, `C/apply_held_ready.rs`. **pending-UI**: corrections table.
- [x] **LIB-FR-21** ([spec:110](spec.md#L110)). `C/preferences.rs`, `P/location_inventory.rs`. **pending-UI**: layout, OS theme changes, first paint.
- [x] **LIB-FR-22** ([spec:111](spec.md#L111)). Per-session extra copies, bytes and Duplicates filter (`P/session_duplicates.rs:125-237`, `g7m9f`); `C/library_cleanup.rs`. **pending-UI**: row badges.
- [x] **LIB-FR-23** ([spec:112](spec.md#L112)). `P/f4_schema.rs:594` (`cvobn`); `C/session_calibration.rs`, `C/session_matching.rs`.
- [x] **LIB-FR-24** ([spec:113](spec.md#L113)). Per-kind calibration in import review (`PS/calibration/sessions/preview.rs`, `1jxbj`); `C/calibration_import.rs`.
- [x] **LIB-FR-25** ([spec:114](spec.md#L114)). Recipients previewed and opt-in at import (`wcxhw`); `C/session_calibration.rs`.
- [x] **LIB-FR-26** ([spec:115](spec.md#L115)). Import asks which camera an ambiguous model used (`n9xrh`); `P/rig_versions.rs`, `C/session_calibration.rs`.
- [x] **LIB-FR-27** ([spec:116](spec.md#L116)). `P/setup_state.rs`. **pending-UI**: walk, route, replay.
- [x] **LIB-FR-28** ([spec:117](spec.md#L117)). Name and notes on the Library Session, carried to the first-frame successor (`PS/lib.rs:889,5890-5966,6495-6524`, `5nanr`); `P/session_edit.rs:50,170`.
- [x] **LIB-FR-29** ([spec:118](spec.md#L118)). `C/session_calibration.rs`, import opt-in (`wcxhw`).
- [x] **LIB-FR-30** ([spec:119](spec.md#L119)). `MT/field_paths.rs`; blank location name names `displayName` (`P/location_inventory.rs`, `c1jxz`).
- [x] **LIB-FR-31** ([spec:120](spec.md#L120)). `P/plan_criteria.rs`, `CS/library.rs`, `PS/setup.rs`. **pending-UI**: single page and redirects.

## Acceptance criteria

- [x] **LIB-AC-01** ([spec:35](spec.md#L35)). Captures alone suffices (`C/library.rs`, `PS/setup.rs:32-47`). **pending-UI**: optional-row display.
- [x] **LIB-AC-02** ([spec:36](spec.md#L36)). `C/inventory.rs`, `C/library.rs`.
- [x] **LIB-AC-03** ([spec:37](spec.md#L37)). `C/inventory.rs`, `C/targets.rs`.
- [x] **LIB-AC-04** ([spec:38](spec.md#L38)). `C/inventory.rs`, `P/catalog.rs`.
- [x] **LIB-AC-05** ([spec:39](spec.md#L39)). `P/catalog.rs`, `C/library.rs`, `C/project_apply.rs`.
- [x] **LIB-AC-06** ([spec:40](spec.md#L40)). `C/library.rs`, `PS/lib.rs`.
- [x] **LIB-AC-07** ([spec:41](spec.md#L41)). `C/inventory.rs`, `C/library.rs`. **pending-UI**: buttons.
- [x] **LIB-AC-08** ([spec:42](spec.md#L42)). `P/plan_criteria.rs`, `P/activity_feed.rs`.
- [x] **LIB-AC-09** ([spec:43](spec.md#L43)). `C/library.rs`. **pending-UI**: startup and navigation.
- [x] **LIB-AC-10** ([spec:44](spec.md#L44)). `P/catalog.rs`, `C/library.rs`, `C/apply_held_ready.rs`.
- [x] **LIB-AC-11** ([spec:45](spec.md#L45)). `P/catalog.rs`, `M/project_inputs.rs`.
- [x] **LIB-AC-12** ([spec:46](spec.md#L46)). `C/targets.rs`, `C/library_targets.rs`.
- [ ] **LIB-AC-13** ([spec:47](spec.md#L47)). **pending-UI.** The live desktop bridge run of the indexing and navigation sequence is `astro-plan-4zm11`.
- [x] **LIB-AC-14** ([spec:48](spec.md#L48)). Drift filter (`e4fx1`); `C/library.rs`, `C/apply_held_ready.rs`.
- [x] **LIB-AC-15** ([spec:49](spec.md#L49)). `C/library.rs`.
- [x] **LIB-AC-16** ([spec:50](spec.md#L50)). `C/library.rs`, `P/catalog.rs`, `C/retire_views.rs`.
- [x] **LIB-AC-17** ([spec:51](spec.md#L51)). `CS/import.rs`, `C/import.rs`.
- [x] **LIB-AC-18** ([spec:52](spec.md#L52)). `P/session_filters.rs`.
- [x] **LIB-AC-19** ([spec:53](spec.md#L53)). `C/wrap_up.rs:2523` (`efr8w`); `P/trash.rs`, `P/project_progress.rs`.
- [x] **LIB-AC-20** ([spec:54](spec.md#L54)). `P/network.rs`.
- [x] **LIB-AC-21** ([spec:55](spec.md#L55)). Queue before and after Finish (`yrz6j`); `C/frame_review_intake.rs`, `P/session_reviews.rs`. **pending-UI**: confirmation dialog.
- [x] **LIB-AC-22** ([spec:56](spec.md#L56)). `C/project_inputs.rs`, `C/apply_held_ready.rs`.
- [x] **LIB-AC-23** ([spec:57](spec.md#L57)). `C/preferences.rs`, `P/location_inventory.rs`. **pending-UI**: controls, columns, shade, Help, About.
- [x] **LIB-AC-24** ([spec:58](spec.md#L58)). `P/session_duplicates.rs` (`g7m9f`), `C/library_cleanup.rs`.
- [x] **LIB-AC-25** ([spec:59](spec.md#L59)). Per-light suggestions and No decisions before confirmation (`1jxbj`); `C/session_matching.rs`, `C/calibration_import.rs`.
- [x] **LIB-AC-26** ([spec:60](spec.md#L60)). Incoming-set recipient review (`wcxhw`); `C/session_calibration.rs`.
- [x] **LIB-AC-27** ([spec:61](spec.md#L61)). `C/session_calibration.rs`, `P/rig_versions.rs`. **pending-UI**: the No darks display.
- [x] **LIB-AC-28** ([spec:62](spec.md#L62)). Master imported as one camera is adopted on it (`n9xrh`).
- [x] **LIB-AC-29** ([spec:63](spec.md#L63)). `P/rig_versions.rs`, `C/session_matching.rs`.
- [x] **LIB-AC-30** ([spec:64](spec.md#L64)). `C/session_calibration.rs`, `C/project_inputs.rs`.
- [x] **LIB-AC-31** ([spec:65](spec.md#L65)). `C/session_framing.rs`, `C/import.rs`. **pending-UI**: labels and sliders.
- [x] **LIB-AC-32** ([spec:66](spec.md#L66)). `C/session_framing.rs`.
- [x] **LIB-AC-33** ([spec:67](spec.md#L67)). `P/f4_schema.rs:594` (`cvobn`): the session leaves Needs calibration once the pinned bytes return; `:551` a settled drifted pin still joins; `C/project_apply.rs` Apply waits. **pending-UI**: Add to Project control.
- [x] **LIB-AC-34** ([spec:68](spec.md#L68)). `C/session_framing.rs`, `C/import.rs`.
- [x] **LIB-AC-35** ([spec:69](spec.md#L69)). `P/setup_state.rs`. **pending-UI**: walk order, skip, relaunch, Help replay.
- [x] **LIB-AC-36** ([spec:70](spec.md#L70)). `C/apply_held_ready.rs`.
- [x] **LIB-AC-37** ([spec:71](spec.md#L71)). Correction lineage in Activity (`PS/activity_feed.rs:301,651`, `ggdwo`); `C/apply_held_ready.rs`.
- [x] **LIB-AC-38** ([spec:72](spec.md#L72)). First-frame successor inherits name and notes (`P/session_edit.rs:170`, `5nanr`).
- [x] **LIB-AC-39** ([spec:73](spec.md#L73)). `C/library_confirmed_target.rs` (`0doqz`).
- [x] **LIB-AC-40** ([spec:74](spec.md#L74)). Reviewed repin opt-in at import (`wcxhw`); `C/session_calibration.rs`.
- [x] **LIB-AC-41** ([spec:75](spec.md#L75)). Strictly closer dark opts in at import (`wcxhw`); `C/session_calibration.rs`.
- [x] **LIB-AC-42** ([spec:76](spec.md#L76)). `C/session_calibration.rs`: `restoring_a_hidden_flat_master_matches_the_waiting_and_hints_the_pinned` (`sydyp`). **pending-UI**: the Better match available label.
- [x] **LIB-AC-43** ([spec:77](spec.md#L77)). `C/duplicate_scan.rs`, `C/import.rs` (`0ero2`).
- [x] **LIB-AC-45** ([spec:78](spec.md#L78)). `C/preferences.rs`, `IPC/commands/appearance.rs`. **pending-UI**: live application and first frame.
- [x] **LIB-AC-46** ([spec:79](spec.md#L79)). `P/plan_criteria.rs:130-139` (`jxgoa`): a Library save with a negative `minAltitudeDeg` names the field and stores nothing.
- [x] **LIB-AC-47** ([spec:80](spec.md#L80)). `P/plan_criteria.rs`, `CS/library.rs`, `PS/setup.rs`. **pending-UI**: setup controls and Home routing.

## Totals

77 requirements (31 FR, 46 AC). Backend met: 75. Backend n/a (UI only): 2. Partial: 0. Missing: 0. Pending-UI (22, of which LIB-FR-14 and LIB-AC-13 are wholly UI): LIB-FR-01, 10, 14, 17, 20, 21, 22, 27, 31; LIB-AC-01, 07, 09, 13, 21, 23, 27, 31, 33, 35, 42, 45, 47. Rows marked `[x]` that name a pending-UI clause are backend-met only.

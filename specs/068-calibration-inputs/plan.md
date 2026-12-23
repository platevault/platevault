# Implementation plan: 068-calibration-inputs

**Spec**: [spec.md](spec.md) · **Base**: `origin/main` 8abab6cc1 (2026-12-11) · **Run**: `astro-plan-mol-8mv`, implement step `astro-plan-mol-xc2`

**Method.** I traced the code statically and ran no tests. A Built verdict names the production symbol and a test function that exists; it does not claim the test passes. The current UI is `apps/desktop-ui/src`; the legacy UI in `apps/desktop/src/features/calibration` does not count. The legacy crates `crates/calibration/*`, `crates/app/calibration` and `crates/persistence/calibration` are not wired to `library_shell` and count for nothing here.

Path keys: `M` = `crates/platevault-model/src`, `C` = `crates/platevault-core/src`, `P` = `crates/persistence/library/src`, `CT` = `crates/platevault-core/tests`, `PT` = `crates/persistence/library/tests`, `UI` = `apps/desktop-ui/src`, `IPC` = `apps/desktop/src/bindings/library-index.ts`.

## Summary

| Verdict | FR | AC | Total |
|---|---|---|---|
| Built | 3 | 7 | 10 |
| Partial | 17 | 18 | 35 |
| Missing | 3 | 4 | 7 |

Withdrawn ids (CAL-FR-10, 11, 12, 18; CAL-AC-11, 13, 22) are not counted.

**Main finding.** The backend is mostly built. The desktop-ui has the read-only Calibrate diagram and Settings > Matching, but no Calibration page (`UI/routes.tsx:13` names `/calibration` only in a comment). No live page offers Confirm, Choose, No, Reassign…, Why this match, Better match, Hide or adoption. Bindings for most of these already exist (`IPC:1198-1317`, `IPC:735-758`). So most Partial verdicts close through UI work that existing beads already own.

## Existing implement-step children

| Bead | State | Delivered |
|---|---|---|
| astro-plan-niwjf T001 | closed | model types, rules trait |
| astro-plan-qoj6t T002 | closed | D13 criteria, candidate order |
| astro-plan-7neo8 T003 | closed | calibration schema, inventory reads |
| astro-plan-e0n1r T004 | closed | D05 adoption, verified copy, journal |
| astro-plan-yktb0 T005 | closed | plan, accept, exception, D19 hashing |
| astro-plan-5dr2n T006 | closed | custody facts |
| astro-plan-9cfma T007 | closed | Library composition |
| astro-plan-vcbo6 T008 | closed | `calibration_*` IPC |
| astro-plan-m6hum T009 | closed | RES offer seam |
| astro-plan-9vxpf T010 | closed | STO CustodyFacts |
| astro-plan-l6kxj T011 | closed | workspace verification |
| astro-plan-fp4c6 T012 | closed | Tauri MCP verification |
| astro-plan-i5op2 T013 | open | final-frontend acceptance: per-night Calibrate diagram, no assignment control, Reassign… on the session (CAL-FR-09); withdrawn readiness, Review matches and missing-calibration checks removed 2026-12-11; waits on `astro-plan-ocyuc` (w1), fd7y7, j7uiw, cyqxw and 8ftd1 (see Bead order) |

The backend landed in PR #1780 (U05 `astro-plan-xxac7`), #1782 (U17 `astro-plan-5pdlo`), #1783 (U22 `astro-plan-jux7q`) and #1851 (matching at ingestion). T001 to T012 predate the F4 model; the verdicts below are traced on current main, not taken from those beads.

## FR and AC status

### Built

| Id | Evidence (production symbol; test) |
|---|---|
| CAL-FR-09 | `UI/features/projects/calibrate-tab.tsx`, `UI/components/domain/calibration-diagram.tsx:85-110`; `calibration-diagram.test.tsx` "holds no control…", "marks mixed versions…"; per-night layout `C/apply/plan.rs:400` `per_night_calibration`; test `C/apply/plan.rs:817` `two_dark_versions_with_the_same_settings_go_to_their_nights` |
| CAL-FR-19 | `C/calibration.rs:445` hard checks, `:633` rig version; `CT/session_matching.rs` `flats_from_another_rig_version_are_never_offered_and_an_unconfirmed_rig_suggests`; `CT/calibration_rules.rs` `flats_need_the_same_channel_and_a_known_optical_train` |
| CAL-FR-23 | `M/calibration.rs:96-101` (dark flats are no kind); `CT/calibration_model.rs` `calibration_kinds_are_bias_dark_and_flat`; pins are per session |
| CAL-AC-07 | `P/calibration/adoption.rs:162` `adopt_master`; `PT/calibration_adoption.rs` `adoption_copies_verifies_and_registers_the_master_with_provenance`, `a_source_changed_after_review_fails_before_install_and_removes_the_temporary_file` |
| CAL-AC-24 | `C/calibration.rs:445` `hard_checks`, `:508` `session_offer`; `CT/session_matching.rs` `the_flat_window_counts_nights_either_way_and_is_a_setting` |
| CAL-AC-25 | `C/calibration.rs:79` `classify`; `CT/calibration_rules.rs` `raw_frames_map_through_the_v1_table_and_a_count_decides_master` ("Dark Flat" → None) |
| CAL-AC-27 | `UI/components/domain/calibration-from-library.ts:136` `diagramGroups`, `UI/components/domain/calibration-diagram.tsx:94` `CalibrationCell`, `C/apply/plan.rs:400` `per_night_calibration`; tests `calibration-diagram.test.tsx` "marks mixed versions…", `C/apply/plan.rs:817` |
| CAL-AC-28 | as AC-27; "No flats" is `NO_KIND_NAME.flat` → `calibration_no_flats` (`UI/components/domain/calibration-model.ts:84`). Tests `calibration-diagram.test.tsx`, `calibration-from-library.test.ts` "names a master by its dated version…", `calibrate-tab.test.tsx`. Test gap: the diagram and tab tests assert No bias, not No flats (G7) |
| CAL-AC-30 | `C/calibration.rs:445` `hard_checks`; `CT/session_matching.rs` `a_bias_ignores_exposure_and_a_dark_needs_it` |
| CAL-AC-14 | `C/calibration.rs:445` `hard_checks`, `:508` `session_offer`; `CT/session_matching.rs` `another_camera_is_never_offered_and_an_unnamed_one_of_several_is_suggested` (another-train case on the session path is a test gap, G7) |

CAL-FR-20's backend is built: matching reads every threshold from `WorkflowSettings` (`C/calibration.rs:375,680`), with no literals. It counts as Partial for its UI.

### Partial

Backend gaps and test gaps carry a gap id (G1 to G8, below). "UI" means a page in desktop-ui.

| Id | Exists | Missing | Owner |
|---|---|---|---|
| CAL-FR-02 | `P/calibration/sessions.rs:94` `match_pending_calibration`; `CT/session_calibration.rs` `ingestion_records_light_calibration_and_matching_pins_it_once_the_rig_is_known`, `calibration_imported_later_fills_only_kinds_still_waiting`, `a_strictly_closer_dark_is_a_better_match_and_never_replaces_the_pin` (ingestion, later import, no repin) | best match under CAL-FR-21: both matcher inputs are date-only (`M/session_matching.rs:56` `night`, `:75` `captured`), built from `key_night` and `header_date` (`P/calibration/sessions.rs:1117,1262,1296-1297`), so two same-day versions tie (G6) | astro_plan-3b816 |
| CAL-FR-01 | inventory `P/calibration/inventory.rs:375`, `PT/calibration_inventory.rs` `raw_sets_and_candidates_list_grouped_with_their_missing_evidence`; IPC `calibration_list_inputs` | Calibration page | astro-plan-fd7y7 (U1) |
| CAL-FR-03 | `M/calibration.rs:396,437`; pin keeps its evaluation `M/session_calibration.rs:49-55` | live Why this match (only unhosted `UI/components/domain/calibration-choices.tsx`) | astro-plan-fd7y7 (U2) |
| CAL-FR-04 | `CT/session_matching.rs` `a_master_beats_a_raw_set_and_a_tie_is_only_suggested`; reassign `P/calibration/sessions.rs:256` | switch-to-raw action in UI | astro-plan-fd7y7 (U2) |
| CAL-FR-05 | confirm/decline `P/calibration/sessions.rs:196,225`; `CT/session_calibration.rs` `confirm_no_and_reassign_check_the_generation_the_user_saw` | "pick another input" list (G5); UI | astro_plan-fxas0, astro-plan-fd7y7 |
| CAL-FR-06 | offer once per digest `C/project_output/watch.rs:580`, `CT/project_output.rs` `a_generated_master_is_offered_once_per_digest`; hide keeps candidate | adopting an offer (`M/calibration.rs:582-589` has only `Asset`); Output UI | astro_plan-6ccwa, astro_plan-j7uiw |
| CAL-FR-07 | digest-bound review, verified copy; an occupant with no recorded install is refused (`PT/calibration_adoption.rs` `adoption_refuses_existing_destination_file`); a retry of the same review resumes from the recorded installed copy (`P/calibration/adoption.rs:193-200`, `Attempt::start` `Start::Resume` at `:503-545`; test `sqlite_full_before_registration_records_failure_and_registers_nothing`) | a retry of a drift-failed review must not resume; own-copy recognition for a new review, reviewed Move to Trash, then retry (G2); UI | astro_plan-5aeq0, astro-plan-fd7y7 |
| CAL-FR-08 | pin SHA-256, drift keeps pin, Apply refuses (AC-29 tests) | adopted master drift: `P/calibration/inventory.rs:397` always sets `drifted: false` (G1) | astro_plan-ucsc1 |
| CAL-FR-15 | `M/calibration.rs:24-37` age tests; `PT/calibration_adoption.rs` `calibration_master_rows_report_age_from_capture_date_and_current_threshold` | flat-exempt test (G7); badge on a page | astro_plan-9rh9k, astro-plan-fd7y7 |
| CAL-FR-16 | `P/calibration/sessions.rs:474,500`; `PT/calibration_custody.rs` `hiding_a_master_keeps_its_file_releases_sessions_and_restore_matches_again`; D-W168 `CT/project_output.rs` `a_master_offer_cannot_be_hidden_or_restored_on_a_closed_or_archived_project` | test that `hide_master` is refused for a master a Project uses (G7); Hide / Show hidden UI; Closed/Archived offer refusal in Calibration Show hidden and on the Output step | astro_plan-9rh9k, astro-plan-fd7y7, astro_plan-7twa7 (Calibration), astro_plan-j7uiw (Output) |
| CAL-FR-20 | rotation, window, ranking `C/calibration.rs:420,680-727`; `CT/session_matching.rs` `flats_within_two_degrees_pin_up_to_five_warn_and_beyond_are_not_offered` | suggestion date, evidence and Confirm on the session page | astro-plan-fd7y7 (U2) |
| CAL-FR-21 | closest version, 365-day window, camera alias (`C/calibration.rs:434,601-631,753`) | temperature tolerance (exact match today), drift warning, capture-time ordering (G6) | astro_plan-3b816 |
| CAL-FR-22 | `P/calibration/sessions.rs:754-776`; `CT/session_calibration.rs` `a_cameras_dont_use_darks_settles_new_sessions_as_no_darks` | override test over a camera-default No (G7); Reassign… UI | astro_plan-9rh9k, astro-plan-fd7y7 |
| CAL-FR-24 | route `UI/routes.tsx:108`; `UI/features/settings/matching-page.tsx`; `settings.test.tsx` matching cases | Setting / Value / Unit table; Darks and Bias split; dark/bias check rows (G8) | astro_plan-cyqxw, astro_plan-8ftd1 |
| CAL-FR-25 | `P/calibration/sessions.rs:355-464`; `CT/session_calibration.rs` `a_strictly_closer_dark_is_a_better_match_and_never_replaces_the_pin` (also asserts an equal-ranked set is not better, lines 712-724) | Better match hint UI; import and restore paths | astro-plan-1dhpb, astro-plan-fd7y7 |
| CAL-FR-26 | `C/calibration_process/mod.rs` `begin_stack`, `cancel`, `retry`, `recover`, `detect`. `C/calibration_process/library.rs` `calibration_stack`, `calibration_detect_now`, `calibration_cancel_stack`, `calibration_retry`, `calibration_watch`. Tests in `CT/calibration_process.rs` and `CT/calibration_process_library.rs` | The Calibration page with the Process rows (J36 S1 failed on 2026-12-11: no `/calibration` route) | astro-plan-fd7y7 |
| CAL-FR-27 | `C/calibration_process/mod.rs` `advance` (Kept or pending review, Raws after Register), and `UI/features/settings/matching-page.tsx` Raw frames group | Moving reviewed raws to the OS Trash (confirmed raw retirement) | astro-plan-1dhpb |
| CAL-FR-29 | dark flats are already unreachable in matching (`C/calibration.rs:79` `classify`) | delete the DarkFlat variants and spellings, keep the dark/flat pair rule, read per string (IMAGETYP, file name, folder segment; header wins), one generated spelling per kind, SQL edited in place | astro_plan-jvol0, astro_plan-fnmhe, astro_plan-fp0wu, astro_plan-aa1os, astro_plan-1mgy7 |
| CAL-AC-01 | automatic pins test (FR-02) | Why this match on a page | astro-plan-fd7y7 |
| CAL-AC-02 | `the_flat_window_counts_nights_either_way_and_is_a_setting`; admission refusal `CT/project_inputs.rs` | confirm or choose action | astro-plan-fd7y7 |
| CAL-AC-03 | confirm writes only the session's pin (`P/calibration/sessions.rs:204-211`) | test (G7) | astro_plan-9rh9k |
| CAL-AC-04 | candidates are no input (`P/calibration/sessions.rs:1139-1141`) | matching-level test (G7) | astro_plan-9rh9k |
| CAL-AC-05 | backend: `PT/calibration_adoption.rs` `adoption_copies_verifies_and_registers_the_master_with_provenance`; `CT/session_matching.rs` `a_master_beats_a_raw_set_and_a_tie_is_only_suggested` | live Calibration listing with origin and provenance | astro-plan-fd7y7 (U1) |
| CAL-AC-06 | `a_missing_angle_is_unknown_on_a_rotator_rig_and_no_blocker_without_one` | confirm action | astro-plan-fd7y7 |
| CAL-AC-08 | an occupant with no recorded install is refused | own copy left by a failed review: named as PlateVault's own on a new review, never resumed by a retry of the drift-failed review (G2) | astro_plan-5aeq0 |
| CAL-AC-09 | `P/calibration/adoption.rs:162` `adopt_master` re-hashes the source before registration; `PT/calibration_adoption.rs` `a_source_changed_after_review_fails_before_install_and_removes_the_temporary_file`, `P/calibration/adoption.rs:1369` `source_drift_between_copy_and_registration_registers_nothing` | a new review after drift (`spec.md:41`): once the source bytes return, a retry of the drift-failed review resumes its installed copy (`P/calibration/adoption.rs:192-201,504-544`) and registers it; the test at `:1369-1403` retries without restoring the bytes (G2) | astro_plan-5aeq0 |
| CAL-AC-12 | offer once; hide keeps candidate | adopt from Calibration (6ccwa); Output offer UI | astro_plan-6ccwa, astro_plan-j7uiw |
| CAL-AC-17 | dark/bias age built | flat-exempt test (G7); page | astro_plan-9rh9k, astro-plan-fd7y7 |
| CAL-AC-18 | hide/restore built | Project-refusal test (G7); page | astro_plan-9rh9k, astro-plan-fd7y7 |
| CAL-AC-19 | batch decline, no reason; `a_no_over_many_sessions_names_the_session_it_refuses_and_declines_none` | multi-select No bias in Needs calibration | astro-plan-fd7y7 |
| CAL-AC-21 | master preferred; reassign | master→raw then Apply test (G7); switch UI | astro_plan-9rh9k, astro-plan-fd7y7 |
| CAL-AC-23 | `darks_pin_the_closest_version_inside_365_days_and_only_suggest_outside` (exact AC dates) | both dates and Confirm on the page | astro-plan-fd7y7 |
| CAL-AC-26 | `flats_within_two_degrees_pin_up_to_five_warn_and_beyond_are_not_offered` | caution kept on a stored suggestion (G5); warning UI | astro_plan-fxas0, astro-plan-fd7y7 |
| CAL-AC-29 | backend: `CT/project_apply.rs` `a_drifted_pin_blocks_apply_until_its_bytes_return_or_it_is_reassigned`; `CT/session_calibration.rs` `a_changed_pinned_flat_keeps_its_pin_and_waits_in_needs_calibration`; `CT/project_inputs.rs` `a_settled_drifted_pin_can_join_and_does_not_remove_a_held_session`; Apply blocker links to the session (`UI/features/projects/apply-words.ts:53-56`) | Reassign… on the session | astro-plan-fd7y7 (U2) |
| CAL-AC-31 | rule covers it (`C/calibration.rs:715-721`) | split-night test (G7) | astro_plan-9rh9k |
| CAL-AC-32 | route, defaults, Edit… | table shape; end-to-end "4° used by next ingestion" test (G7) | astro_plan-cyqxw, astro_plan-9rh9k |
| CAL-AC-34 | `crates/calibration/master-detect/src/lib.rs:142-170` `parse_frame_type` (the DarkFlat guard it replaces) | the case table of AC-34 as a test (incl. path-segment and header-vs-name rows); plural and fused-token rule; no joined file name and path in `infer_frame_type_from_path`; `DARKFLAT/` marker removal (`import/devices.rs:406`) | astro_plan-jvol0, astro_plan-1mgy7 |

### Missing

| Id | Searched | Owner |
|---|---|---|
| CAL-FR-13 Import masters | no production command; catalogue mockups only. Searched `import_master`, `ImportMaster`, `MasterImport`, `ImportPreview`, `Duplicate` in model, core, persistence, commands: none | astro_plan-dwhlk (G4) |
| CAL-FR-14 master versions | no production persistence; version types exist only in UI catalogue fixtures. Searched `master_version`, `MasterVersion`, `add_version`: none; `adopted_masters` (`P/calibration.sql:28`) holds one file | astro-plan-1dhpb ("add master version") |
| CAL-FR-17 Move to Trash of a master | no production command. Searched `trash.*master`: comments only | astro_plan-it0ch (G3) |
| CAL-AC-10 adopted master drift | `drifted` is never set (`P/calibration/inventory.rs:397`) | astro_plan-ucsc1 (G1) |
| CAL-AC-15 import preview | as FR-13 | astro_plan-dwhlk |
| CAL-AC-16 Add version… | as FR-14 | astro-plan-1dhpb, then astro-plan-fd7y7 |
| CAL-AC-20 Move to Trash | as FR-17 | astro_plan-it0ch |

### Edge cases and success criteria

- Top-ranked pinned, tie suggested: Built (`a_master_beats_a_raw_set_and_a_tie_is_only_suggested`). Others listed as alternatives: Missing (G5).
- A user's reassign is never overridden: the mechanism is Built (`P/calibration/sessions.rs:778-780` fills only waiting kinds). The test on a Reassigned pin is G7.
- A hidden Processing master that changes is offered again: Built. Offers are keyed by `(project_id, sha256)` (`P/project_output.rs:377-405`); `CT/project_output.rs` `a_hidden_offer_keeps_its_own_age_after_its_path_is_replaced` hides the old digest, rewrites the same path and asserts two records with distinct ids, and `a_generated_master_is_offered_once_per_digest` checks once per digest.
- PV-CAL-SC-04 and SC-05: Built (see AC-23, AC-26, AC-14). SC-01 to SC-03: Partial until the gaps close.

## Gap designs

Every new bead is under the implement step. Schema needs are named, not numbered: main is v32 (`P/lib.rs:144`), and v33 and v34 are taken.

**G1 · adopted master drift (astro_plan-ucsc1).** Rehash an adopted master's copy against its adoption digest before listing and matching, even when size and mtime are unchanged. Set `InputState.drifted`, which matching already skips. Restored bytes clear it with no new adoption. Schema need: possibly a last-verified digest and time per adopted master, if the indexed asset row lacks it. IPC: none; `drifted` is already on the wire.

**G2 · own leftover copy at the destination and the stale-review retry (astro_plan-5aeq0; CAL-AC-08, CAL-AC-09).** Today a retry of the same review resumes: `adopt_master` passes the last recorded installed copy to `Attempt::start` (`P/calibration/adoption.rs:193-200`), which checks identity and digest and returns `Start::Resume`, and `run` then skips copying (`:503-545`). That is right for an interruption or a failed registration write, but not after a source-drift failure: if the source bytes are restored, the same review re-hashes equal and registers the leftover copy. Split the two cases. (1) A retry of a review whose operation failed for source drift is refused; that review is spent, and nothing resumes from its copy. Interruption recovery and the `sqlite_full…` retry keep resuming. (2) A new review that finds PlateVault's own unregistered copy, known by an `adoption_operations` entry and its digest, names it as PlateVault's own (not an unrelated occupant) and offers a reviewed Move to Trash under STO-FR-04/05; adoption then retries with every check. Changing the occupied-path error alone misses the resume branch. Tests: restoring the source bytes after a drift failure does not revive that review and registers nothing; an interrupted adoption still resumes and registers once. Schema: none expected. IPC: a refusal variant plus trash review and confirm for the copy.

**G3 · Move to Trash of a whole master (astro_plan-it0ch).** Review names each file with identity and SHA-256, lists pinned sessions, and refuses while any Project uses the master. Review is read-only: it uses `input_use` (`P/calibration/sessions.rs:1583-1620`), not `release_input`, which clears pins and queues rematching. Commit rechecks Project use, re-verifies each file before the move (D19), uses OS Trash only, then removes the master record. On a partial OS Trash failure the master record and every pin to a file not moved stay; only pins to moved files are released, and the remaining files are named. It waits on master versions (astro-plan-1dhpb) and tests a master with several files. Schema: none expected; confirm whether removal needs a tombstone column. IPC: `calibration_trash_master_review`, `calibration_trash_master`.

**G4 · Import masters (astro_plan-dwhlk).** Native multi-file dialog (FITS, XISF), header preview classifying New, New version of {master} and Duplicate (SHA-256), naming non-masters, asking for a camera alias (astro_plan-n9xrh), then confirm into a Calibration location under STO-IMP-FR-03..05. It needs master versions from astro-plan-1dhpb first. Schema: only that master-version table. IPC: pick, preview and confirm commands.

**G5 · alternatives and cautions (astro_plan-fxas0).** `KindMatch::state` keeps only `offers.first()` (`M/session_matching.rs:153-160`), and `PinState::Suggested` drops cautions (`M/session_calibration.rs:126-128`). Add a read-only `calibration_candidates(session, kind)` that recomputes ranked offers with evaluations and cautions. Keep cautions on a stored suggestion as a serde-defaulted field in the pin JSON. Schema: no table change. IPC: one new read command.

**G6 · dark and bias tolerances (astro_plan-3b816).** Add a temperature tolerance and a drift warning level to `DarkBiasRules` (`M/workflow_settings.rs:180`), and order versions by capture time rather than date. Capture time must reach the ranker: today both matcher inputs are dates (`M/session_matching.rs:56` `LightSide.night`, `:75` `SessionInput.captured`), and persistence builds them with `key_night` (`P/calibration/sessions.rs:1117,1262`) and `header_date` (`:1296-1297`), dropping the hours. So G6 also owns those model fields and persistence reads, carrying DATE-OBS time (serde-defaulted, date-only stays readable), and a test through `P/calibration/sessions.rs` matching: two dark versions on the same day, the one closer in time pins. Settings are JSON in `workflow_settings.settings`, so no table change. IPC: the `WorkflowSettings` binding changes, and `SessionInput` if it is on the wire. D-W114 sets only the 365-day window, and D13 forbids guessing a tolerance. So before code, record fixture-qualified values in the spec, or ship both fields unset by default with today's exact match and no drift caution.

**G7 · test gaps (astro_plan-9rh9k).** Tests only, for AC-03, 04, 14 (train), 18 (Project refusal), 21, 31 and 32 (end to end), FR-15 (flat exempt), FR-22 (camera-default override), AC-28 (a night set to No flats reads No flats, in `calibration-diagram.test.tsx`) and a Reassigned pin. FR-25's tie and the hidden offer changed at the same path are already covered (FR-25 row; edge cases) and are not repeated. A failing case is filed as its own bug.

**G8 · Matching rows for G6 (astro_plan-8ftd1, lane-w1).** Adds the new Darks and Bias rows after astro_plan-cyqxw reshapes the page into a Setting / Value / Unit table.

## Where `apps/desktop/src/bindings/library-index.ts` changes

| Bead | Change |
|---|---|
| astro_plan-6ccwa | `AdoptionSource` gains a Processing-offer variant (`calibrationReviewAdoption`, about :1223) |
| astro_plan-5aeq0 | adoption refusal type gains an own-copy variant; new trash-copy commands near :1232 |
| astro_plan-fxas0 | new `calibrationCandidates`; `PinState` Suggested gains `cautions` |
| astro_plan-it0ch | new `calibrationTrashMasterReview`, `calibrationTrashMaster` near :1299 |
| astro_plan-dwhlk | new import-masters pick, preview and confirm commands |
| astro_plan-3b816 | `WorkflowSettings` / `DarkBiasRules` fields (about :11412); `SessionInput` capture time if exposed |
| astro-plan-1dhpb | master versions and `add master version` (its own scope) |

Each regenerates bindings once and passes the drift gate. The writers are ordered by dependencies, not by rebasing: astro_plan-6ccwa waits on astro-plan-1dhpb, so the chain is 1dhpb → 6ccwa → 5aeq0 → fxas0 → it0ch → dwhlk → 3b816. The backend beads share `P/calibration/sessions.rs`, `C/calibration_inputs.rs`, the calibration command file and the bindings file.

## Existing owners

| Bead | Check for this spec |
|---|---|
| astro-plan-1dhpb | labels `lane-w2`, `spec:068`; scope unchanged |
| astro-plan-fd7y7 | labels `lane-w1`, `spec:068`; its owned path `features/v5/e-targets-plan-settings` is absent on main and becomes a new `UI/features/calibration/` page plus `UI/components/domain/calibration-choices.tsx` and `calibration-model.ts` |
| astro_plan-6ccwa | adopting a Project Processing offer: `AdoptionSource` gains the offer variant, `review_adoption` / `adopt_master` accept it, and a `PT/calibration_adoption.rs` test adopts an offered master and registers it once with its Project provenance; files `M/calibration.rs`, `P/calibration/adoption.rs`, `C/calibration_inputs.rs`, IPC |
| astro_plan-cyqxw | Matching half: `UI/features/settings/matching-page.tsx` renders thresholds as one Setting / Value / Unit table, checked by a `settings.test.tsx` matching case (CAL-FR-24, CAL-AC-32); not astro-plan-rrk88, which tests goal templates and naming |
| astro_plan-7twa7, astro_plan-j7uiw | CAL-FR-16 Closed/Archived offer refusal, Calibration and Output halves; linked under the implement step, not reassigned |

## Bead order

```
1dhpb → 6ccwa → 5aeq0 (also after ucsc1) → fxas0 (G5) → it0ch (G3, also after 1dhpb)
  → dwhlk (G4, also after 1dhpb and n9xrh) → 3b816 (G6) → 8ftd1 (G8, also after cyqxw)
9rh9k (tests) → ucsc1 (G1) → 5aeq0
fd7y7 (UI library and session pinning) waits on 5aeq0, fxas0, it0ch, dwhlk
7twa7 waits on fd7y7
i5op2 (acceptance) waits on ocyuc, fd7y7, j7uiw, cyqxw and 8ftd1
```

Existing open beads linked under the implement step: astro_plan-6ccwa, astro_plan-j7uiw, astro_plan-7twa7, astro_plan-cyqxw, astro-plan-fd7y7, astro-plan-1dhpb.

## Risks

- astro-plan-1dhpb is in progress on the same calibration files (its open PR #2113). astro_plan-6ccwa waits on it by a dependency, and every later backend bead waits on 6ccwa.
- PR #2102 and #2083 touch `P/calibration/{mod,sessions}.rs` and `PT/calibration_inventory.rs`. The first new bead starts after they land or rebases on them.
- No test was run for this plan. A Built verdict may still hide a failing test; verify (`astro-plan-mol-7v3`) runs them.

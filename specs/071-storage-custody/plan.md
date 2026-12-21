# Implementation Plan: 071-storage-custody

**Spec**: [spec.md](spec.md) · **Run**: `astro-plan-mol-e7r` · **Implement step**: `astro-plan-mol-8c2`
**Baseline**: `origin/main` at `3b6e4c9b7` (2026-12-11; first written against `8abab6cc1`, rechecked after review 1 of PR #2218). Schema on main is v32; v33 and v34 are taken, so migrations named here carry no number.

## Summary

| Verdict | Count |
| --- | --- |
| Built | 23 |
| Partial | 42 |
| Missing | 1 |
| Withdrawn | 9 |
| **Ids mapped** | **75** |

Built means core, IPC and the production UI (`apps/desktop-ui`) deliver it, with a test. Partial items are mostly backend-done with UI, field or test gaps. Built items are not re-planned; the per-id evidence follows below.

## Implement step children

`astro-plan-mol-8c2` has **14 children: 13 closed, 1 open**.

| Bead | Status | Delivered by |
| --- | --- | --- |
| astro-plan-0h0q5 T001 foundation | closed | PR #1780, #1785 (superseded by U08/U29/U31) |
| astro-plan-nr0mc T002 catalog tables | closed | PR #1780 (U08) |
| astro-plan-47nb7 T003 catalog reads | closed | PR #1782, #1785 (U29/U16) |
| astro-plan-rzlxr T004 filesystem writes | closed | PR #1780, #1785 |
| astro-plan-5r84w T005 OS Trash port | closed | PR #1780 (U08) |
| astro-plan-0c5c3 T006 cleanup policy | closed | PR #1785 (U29) |
| astro-plan-ejbwd T007 storage service | closed | PR #1785 (U29) |
| astro-plan-4al3f T008 verified archive | closed | PR #1785 (U31) |
| astro-plan-qvhba T009 storage overview | closed | PR #1784 (U32) |
| astro-plan-qkjb2 T010 storage IPC | closed | PR #1784, #1785 |
| astro-plan-kmjfu T011 workspace verification | closed | PR #1785 |
| astro-plan-g33dq T012 platform Trash gates | closed | PR #2010 |
| astro-plan-4gp43 T013 Tauri MCP verification | closed | PR #1785 |
| astro-plan-ma6xc T014 final-frontend acceptance | **open** | waits on epic `astro-plan-ocyuc` (w1) |

## Open beads that already cover gaps (linked, not duplicated)

| Bead | Lane | Covers |
| --- | --- | --- |
| astro_plan-tuuyi | w1 | Wrap up cleanup review and archive review by session (STO-FR-01/04/05/06). Grouped review, itemized results, Reveal location and per-session archive files shipped in `2868a2b38`; open for the clauses named per row |
| astro_plan-keptc | w1 | Duplicates and Unusable cleanup outside Projects (STO-FR-18, AC-31/32) |
| astro_plan-cge93 | w1 | running and interrupted archives in status bar and Activity (STO-FR-08/11). Status bar and Activity list shipped in `7c42a3211`; open for detail and Retry |
| astro_plan-0ev47 | w1 | Naming page inline previews (STO-IMP-FR-07, AC-08) |
| astro_plan-2iewq | w2 | safe Trash capability and entry evidence (STO-FR-04/05, AC-03/09) |
| astro_plan-1w5z0 | w2 | archive journal phases, reclaim, targeted retry (STO-FR-07/08, AC-05/10) |
| astro_plan-zi72k.1 | w2 | Archive keep-or-trash originals (PR #2108, open) |
| astro-plan-ca2nh | — | Import final-UI acceptance (STO-IMP-*) |
| astro-plan-s31em | — | Wrap up final-UI acceptance (STO-AC-17..24, FR-13..17) |
| astro_plan-o72aw | — | journey step for STO-FR-18 |

## Gap beads (filed under `astro-plan-mol-8c2`)

Every gap has a named bead. Each blocks `astro-plan-mol-8c2` and carries label `spec:071`, except two exceptions: `astro_plan-i5u1j` (STO-AC-30 backend) and `astro_plan-bmt16` (STO-AC-30 Apply sheet). Both carry `spec:066`, and neither blocks `astro-plan-mol-8c2`. The backend's direct dependents are `bmt16` and `qjb1i`.

| Gap | Layer | Ids | Bead | Migration | `library-index.ts` |
| --- | --- | --- | --- | --- | --- |
| View (previous): kept item not asked again; reason per kind incl. unverified link | desktop-ui | STO-FR-10, AC-26 | astro_plan-yep7h (w1; narrowed, keep/move/Trash and Apply-waits already tested) | no | no |
| Apply preview names missing kept files | backend + UI | STO-AC-30 | backend: astro_plan-i5u1j (spec:066); Apply sheet: astro_plan-bmt16 | no | yes (`ApplyPreview.kept_missing`) |
| Clean up review checks the original on disk | backend | STO-AC-04 | astro_plan-3phs5 (w2) | no | no |
| Move to Trash step names moved files | desktop-ui | STO-AC-09 | astro_plan-v2oob (w1) | no | no |
| Trash size excludes hard-linked bytes | backend | STO-FR-14 | astro_plan-qg7e8 (w2) | no | only if a reclaim field is added |
| Wrap up Trash-step scenario tests | backend tests | STO-AC-18/19/21/23/28 | astro_plan-ibho9 (w2) | no | no |
| Trash step names candidate masters | desktop-ui (+ model kind) | STO-FR-16, AC-21 | astro_plan-879m1 (w1) | no | yes if `TrashReview` gains a master kind |
| Archive scenario tests | backend tests | STO-AC-07/17 | astro_plan-vd4x2 (w2) | no | no |
| Group keyword rule (WBPP hyphen rule) | backend | STO-IMP-FR-09, AC-12 | astro_plan-fwlbz | no | no |
| Import camera alias and calibration state | backend | STO-IMP-FR-03, AC-11 | astro_plan-c3vln (w2) | likely (unnumbered) | yes (new import commands and fields) |
| Import review: alias, calibration, unknown filter | desktop-ui | STO-IMP-FR-03, AC-11 | astro_plan-0e0o5 (w1) | no | follows the backend gap |
| Register a missing Calibration location from the Import block | desktop-ui | STO-IMP-FR-02 | astro_plan-covb6 (w1) | no | no |
| Network-source hash progress and resume during preview | backend | STO-IMP-FR-06 | astro_plan-mtee1 (w2) | no | only if a progress event is added |
| Adoption recovery of PlateVault's own leftover copy | backend | STO-FR-12 | astro_plan-g881x (w2) | no | no |
| Activity record for a kept-View repoint | backend | STO-FR-06, AC-27/29 | astro_plan-p70vx (w2) | no | no |

Closed as shipped: astro_plan-1yssk (Add existing library folder beside Import; see STO-IMP-FR-01).

## Bindings

`apps/desktop/src/bindings/library-index.ts` changes only for: `ApplyPreview.kept_missing`, a master kind on `TrashReview`, the new import alias and calibration commands, and any fields that astro_plan-1w5z0 and astro_plan-2iewq add to the Wrap up model.

## Per-id evidence

### map-A: STO custody ids on main (Clean up, Trash, View (previous))

Verdict: 5 Built, 12 Partial, 0 Missing, 2 Withdrawn (19 ids: 7 FR + 12 AC).

Paths used below: core = `crates/platevault-core/src`; UI = `apps/desktop-ui/src/features/projects`; cmd = `apps/desktop/src-tauri/src/commands`.

Shared evidence:
- Clean up backend: `core/wrap_up/clean_up.rs:45-72` (review), `:83-196` (execute), `:275-345` (rows: Copies preselected, Symlinks and leftovers unticked), `:356-410` (link: no-follow `files::old_link`, then delete; copy: identity check, then `trash::retire` with the original as kept copy), `:417-437` (folders removed once empty).
- Custody Trash: `core/custody/trash.rs:89-142` (`retire` checks support, then kept copies, then the source, and only then moves), `:144-175` (immediate-delete, read-only and unqualified count as unsupported).
- IPC: `cmd/project_wrap_up.rs:238` `project_clean_up_review`, `:257` `project_clean_up`; `cmd/view_previous.rs:35` `project_previous_items`, `:50` `project_review_previous_item`.
- UI: `UI/wrap-up.tsx` `useCleanUpAction`: since `2868a2b38` (astro_plan-tuuyi) the review is grouped into View and View (previous), each with its own toggle, keeps each processed entry with its outcome, and offers Reveal location when a volume has no Trash (`wrap-up.tsx:289,300`). Tests `UI/wrap-up-clean-up.test.tsx:216,238,254,271,304,322`. `UI/view-tab.tsx` PreviousTable with keep/move/Trash, tested at `UI/project-page.test.tsx:317`; the Apply sheet holds Apply on `leftovers_pending`, tested at `UI/projects.test.tsx:134`.

| Id | Verdict | Evidence (path:line, test) | Gap | Covering bead |
|---|---|---|---|---|
| STO-FR-01 | Partial | core clean_up.rs:275-345; cmd project_wrap_up.rs:238; UI grouped review `wrap-up-clean-up.test.tsx:216` (groups into View and View (previous), then reviews Trash, deleted links and what stays), `:238` (each group ticks on its own). Tests: `crates/platevault-core/tests/wrap_up.rs::clean_up_retires_only_the_reviewed_rows_and_never_output`, `::clean_up_removes_every_view_copy_without_changing_originals_output_or_processing` | Grouping and the group toggle are built. Unverified: a count and size per group, and Inspect files. | astro_plan-tuuyi; acceptance astro-plan-ma6xc |
| STO-FR-02 | Partial | `CleanUpEntry` rows in clean_up.rs:288-344 (path, kind, other_projects, retained_original, size; size is 0 for a link, :307); UI columns wrap-up.tsx:271-282. Test `wrap_up.rs::clean_up_rows_name_other_project_references_and_retained_original_evidence`; UI "shows the retained original on record…" | Mostly built. Nothing labels the sizes as estimates. "Role" is only the kind, Copy/Link/Previous. Reviewed entry evidence (identity/SHA) is not returned per row (w1-gap B2). | astro_plan-2iewq (evidence); ma6xc |
| STO-FR-03 | Built | Clean up lists only View and leftovers (clean_up.rs:281-338) and refuses protected Output (:133-135). Rejected originals go only through wrap_up/trash.rs and library_cleanup.rs. Test `wrap_up.rs::clean_up_removes_every_view_copy_without_changing_originals_output_or_processing` | Final-UI acceptance only | astro-plan-s31em (acceptance) |
| STO-FR-04 | Partial | no-follow link check and delete (clean_up.rs:362-375); copy goes through retire with identity + original re-verify (:376-409, trash.rs:110-118). Tests `wrap_up.rs::symlinks_are_deleted_after_their_no_follow_check`, `custody.rs::in_place_change_with_preserved_stats_blocks_trash`, `::missing_retained_original_blocks_removal` | Review sends no per-location Trash support with movable/blocked counts. Review records no SHA/identity per entry: execution re-reads from the manifest. The final review of selected vs retained is built (`wrap-up-clean-up.test.tsx:216`). | astro_plan-2iewq (backend) |
| STO-FR-05 | Partial | per-item results in `CleanUpReport.results` (clean_up.rs:180-195); removals recorded via `record_view_entry_removal` (:155-162); no permanent-delete fallback (`custody.rs::no_permanent_delete_fallback`). UI keeps each processed entry with its outcome (`wrap-up-clean-up.test.tsx:322`) and offers Reveal location for a volume with no Trash (`:271`, `wrap-up.tsx:289`). | No progress display during execution. No Keep files action on an unsupported item. | astro_plan-tuuyi + astro_plan-2iewq |
| STO-FR-10 | Partial | swap retire/keep: `core/apply.rs:1897` swap, `apply/files.rs:1349` old_link, `:1373` copy deleted outright after original re-verify; kept-folder move `apply.rs:2054-2214`, `files.rs:896-1048`; blocker `LeftoversPending` model/project_apply.rs:80; `kept_missing` apply.rs:1159. UI view-tab.tsx:99-103,398-450; Clean up offers leftovers. Tests `crates/platevault-core/tests/project_apply.rs::the_swap_retires_verified_copies_and_keeps_changed_unknown_and_unverified_ones`, `::switching_to_copies_unlinks_old_links_without_following_them`, `::the_next_apply_moves_a_kept_file_to_view_kept_at_its_view_path`, `::a_kept_file_whose_name_view_kept_holds_takes_the_next_free_number`, `::a_kept_file_gone_from_disk_is_named_in_the_apply_outcome`; UI `project-page.test.tsx:317` (keep, move, Trash), `projects.test.tsx:134` (Apply held on `leftovers_pending`) | Backend is built, and keep/move/Trash and Apply-waits are tested. Left: no test that a kept item is not asked again. The kept file reported missing is named only in the post-Apply report, not in the Apply sheet (see AC-30). | astro_plan-yep7h; astro_plan-i5u1j (AC-30) |
| STO-FR-12 | Partial | no-replace or verified-copy fallback: `core/custody/transfer.rs:4,10,320,461-600`; tests `crates/platevault-core/tests/apply_noreplace.rs::an_empty_folder_at_view_refuses_the_install_and_the_old_view_is_kept`, `apply_exfat.rs::a_copies_apply_on_exfat_places_every_entry_as_a_verified_copy` | Not built. Adoption refuses to register over an existing copy (`require_unregistered`, `crates/persistence/library/src/calibration/adoption.rs:681`), and `:1364-1370` tests only that a drifted copy stays unregistered. Nothing recognises PlateVault's own recorded leftover at a master's destination, offers a reviewed Move to Trash, then retries. `rg D-W119` finds no code. | astro_plan-g881x (w2). Not astro-plan-2c1kt (UI track) or astro-plan-fd7y7 (consumes adoption APIs) |
| STO-AC-01 | Built | review preselection clean_up.rs:305,337 (Copies ticked, Symlinks and leftovers not). Test `wrap_up.rs::clean_up_counts_other_projects_pins_and_only_the_previous_entries_that_remain`; UI wrap-up-menu.test.tsx "opens at Clean up…", grouped View row `wrap-up-clean-up.test.tsx:216,238` | Final-UI acceptance only | s31em |
| STO-AC-02 | Withdrawn | — | — | — |
| STO-AC-03 | Partial | `trash.rs:99-105` returns Unsupported with nothing deleted; test `custody.rs::immediate_delete_volume_counts_as_unsupported_and_keeps_file`; UI Reveal location for the folder that kept the files, `wrap-up-clean-up.test.tsx:271` | The UI has no blocked group before execution (needs per-location Trash support) and no Keep files action. | astro_plan-2iewq + astro_plan-tuuyi |
| STO-AC-04 | Partial | clean_up.rs:383-388 (`KeptCopyUnproven`), trash.rs:110-114; test `custody.rs::missing_retained_original_blocks_removal`; UI review holds back a copy or link with no original on record, with why, and sends nothing: `wrap-up-clean-up.test.tsx:254,304` | The spec deletes the original on disk before review (`spec.md:32`). Review builds the original from catalog paths (`apply/files.rs:1320-1328`) and stats only the View entry before returning `OnRecord` (`clean_up.rs:288-307`), so the row stays selectable. The UI test supplies `evidence: "missing"` directly (`wrap-up-clean-up.test.tsx:254-262`); `custody.rs:359-368` deletes the file after review. Execution blocks, review does not | astro_plan-3phs5; ma6xc |
| STO-AC-08 | Built | link deleted without following (clean_up.rs:364-375); duplicate names the kept copy in the Trash step (wrap_up/trash.rs:736 `adopted_kept_copy`; UI wrap-up-menu.test.tsx "lists each file Move to Trash takes and the duplicate copy that stays"). Tests `custody.rs::link_trashed_without_following_target`, `wrap_up.rs::symlinks_are_deleted_after_their_no_follow_check` | Final-UI acceptance only | ma6xc |
| STO-AC-09 | Partial | results per item (clean_up.rs:180-195); unsupported moves zero (trash.rs:99-105); UI keeps each processed entry with its outcome (`wrap-up-clean-up.test.tsx:322`) and shows what Clean up did on the next step (`:271`) | The separate Move to Trash step counts both sets but names only refused paths (`wrap-up.tsx:430-433,445-446,469`); its mixed-result test checks only the refused path (`wrap-up-menu.test.tsx:374-386`). `spec.md:37` needs both named | astro_plan-v2oob; s31em |
| STO-AC-11 | Built | test `project_apply.rs::the_swap_retires_verified_copies_and_keeps_changed_unknown_and_unverified_ones`; blocker `LeftoversPending` project_apply.rs:80; UI keep/move/Trash `project-page.test.tsx:317`; Apply held on `leftovers_pending` `projects.test.tsx:134` | Final-UI acceptance only | ma6xc |
| STO-AC-12 | Withdrawn | — | — | — |
| STO-AC-15 | Partial | trash.rs:110-118 re-verifies the source and its kept copies; tests `custody.rs::in_place_change_with_preserved_stats_blocks_trash`, `wrap_up.rs::clean_up_trashes_a_patched_copy_only_while_it_holds_its_patch` | For Clean up copies, identity is compared with `written` (clean_up.rs:389-401). The digest is the manifest's, and review captures none (B2). The summary names blocked items only in KeptNotice. Import side is out of scope here. | astro_plan-2iewq; s31em |
| STO-AC-25 | Built | clean_up.rs:362-375 keeps a changed or replaced link with `DestinationChanged` and deletes the rest; no Trash for links. Tests `wrap_up.rs::symlinks_are_deleted_after_their_no_follow_check` (`tests/wrap_up.rs:492-515` replaces a link with one pointing elsewhere; `apply/files.rs:1366-1383` checks its target); UI wrap-up-menu.test.tsx "keeps the files Clean up left in place, with why…" | Tested at 40/38 scale: wrap-up-clean-up.test.tsx "deletes 38 of 40 links" | ma6xc |
| STO-AC-26 | Partial | test `project_apply.rs::switching_to_copies_unlinks_old_links_without_following_them` (regular file stays in View (previous), originals unchanged); `files.rs:846 clear_previous` | Backend is built. The UI naming of the kept regular file (PreviousTable reason `view_previous_unverified_link`, view-tab.tsx:411) has no test. | astro_plan-yep7h |
| STO-AC-30 | Partial | `apply.rs:1159 kept_missing`; `ApplyReport.kept_missing` model/project_apply.rs:423; UI view-tab.tsx:197-198. Test `project_apply.rs::a_kept_file_gone_from_disk_is_named_in_the_apply_outcome` | `ApplyPreview` (project_apply.rs:263-301) has no `kept_missing`, so the Apply sheet cannot name K before Apply runs; only the post-Apply report does. No UI test. | astro_plan-i5u1j |

#### Tasks

- **T-A2 (astro_plan-yep7h): View (previous) review UI tests, narrowed.** Keep/move/Trash (`project-page.test.tsx:317`) and Apply held on `leftovers_pending` (`projects.test.tsx:134`) are already tested. Left:
  - PreviousTable names each reason, including `view_previous_unverified_link` (STO-AC-26).
  - A kept item is not asked about again.

  No migration, no IPC change, no library-index.ts change.
- **T-A3 (backend astro_plan-i5u1j, spec:066; Apply sheet astro_plan-bmt16): Name missing kept files in the Apply preview (STO-AC-30).**
  - Backend: add `kept_missing: Vec<NativePath>` to `ApplyPreview`, filled from `apply.rs:1159 kept_missing` in the preview path.
    - Files: `crates/platevault-model/src/project_apply.rs`, `crates/platevault-core/src/apply.rs`, `crates/platevault-core/tests/project_apply.rs` (new test: preview names a kept file deleted from disk).
    - No migration. IPC payload changes with no new command. library-index.ts is regenerated.
  - UI: `astro_plan-bmt16` renders it in `apply-sheet.tsx`, with a test.
- No other new tasks: the remaining gaps fall under astro_plan-tuuyi (group counts and sizes, Inspect files, Keep files), astro_plan-2iewq (Trash support per location, reviewed evidence, rows blocked before execution), and ma6xc/s31em (acceptance).
- STO-FR-12 adoption recovery: astro_plan-g881x (w2) owns the backend refusal, the reviewed Move to Trash and the retry.

#### Residual risks
- I did not open every cited test body. Verdicts rest on test names plus a reading of the core code.
- `verify_source` (custody/mod.rs) was not read. Assumption: it rehashes SHA-256.

### Map B — STO-FR-06..18 / STO-AC subset (main)

Paths are relative to the repo root. Core = `crates/platevault-core/src`; UI = `apps/desktop-ui/src/features`; IPC = `apps/desktop/src-tauri/src/commands`. All IPC named below is registered in `apps/desktop/src-tauri/src/library_shell.rs:214-232`.

| Id | Verdict | Evidence (path:line, test) | Gap | Covering bead |
|---|---|---|---|---|
| STO-FR-06 | Partial | Core `wrap_up/archive.rs:117` wrap_up_archive_review, `:131` sessions_archive_review, `:259` archive_plan, `:731` repoint, `:797` probe_destination; IPC `project_wrap_up.rs:312`, `sessions_archive.rs:34`; UI `projects/wrap-up.tsx:407-415` (volume, identity, free space, writability), `:517-523,563-566` (link current/proposed table), `library/sessions-archive.tsx:101,197-207`; tests `tests/wrap_up.rs::a_repointed_kept_view_opens_and_a_link_replaced_since_does_not` (:1433), `::a_repointed_link_is_checked_against_the_archive_record_not_the_apply_digest` (:1574), `::archive_refuses_a_destination_folder_replaced_at_its_path` (:1228), `wrap-up-archive.test.tsx:163` (each session's own files from and to, the session named beside each link it repoints), `:197`, `:263,302`, `library/sessions-archive.test.tsx`, `library/library.test.tsx:1096` | Sessions expand to their files (`2868a2b38`). Affected Projects per row are not verified. No Activity entry is written for a kept-View repoint: repoints live on the archive record only (`archive.rs:1407-1462`); astro_plan-cge93 displays Activity but does not produce this record. | astro_plan-p70vx (Activity repoint record) |
| STO-FR-07 | Partial | `custody/transfer.rs` verified copy and remove_source (:821), `custody/journal.rs:245` retire, `wrap_up/archive.rs:878` verified_copy, `:676` settle_move, `:705` keep_source; tests `tests/custody.rs::source_drift_retains_both_versions` (:293), `tests/wrap_up.rs::a_copy_changed_after_its_verification_moves_no_record_or_link` (:1365), `custody/transfer.rs::a_source_replaced_after_the_copy_is_left_alone` (:1528) | No reference state (completed/blocked/uncertain) in the model or UI. Expected and observed reclaim are not kept separate. The model has only a repointed flag and an outcome (gap doc row J28 S6). | astro_plan-1w5z0 |
| STO-FR-08 | Partial | Resume: `tests/wrap_up.rs::a_stopped_close_resumes_to_archived_with_its_kept_view_repointed` (:910), `::close_status_reads_durable_archive_progress_before_and_after_restart` (:1167), `tests/custody.rs::journal_resumes_after_interruption_without_filename_presence` (:406). Offline refusal: `tests/project_apply.rs::an_offline_original_refuses_apply_and_changes_nothing` (:188). UI: ClosingView per-file outcome `wrap-up.tsx:586-599` | No destination-verified / source-retained / reference-updated / pending phases exposed. No targeted Retry in UI. | astro_plan-1w5z0 (backend), astro_plan-cge93 (UI) |
| STO-FR-09 | Withdrawn | — | — | — |
| STO-FR-11 | Partial | Settings › Locations footprints `settings/locations.tsx:30-33,310-329`; Apply footprint `projects/apply-sheet.tsx:477-483` | Sessions has no Duplicates filter, row badge or Duplicates review (no "duplicat" in `library/sessions-page.tsx`/`parts.tsx`). Running archives are in the status bar (`app/status-bar.tsx:71-73,253-258`, `7c42a3211`). Project-page footprint not verified. | astro_plan-keptc (Duplicates) |
| STO-FR-13 | Built | Core `archive.rs:171` close_project, `:198` archivable_sessions, `:147` sessions_archive; IPC `project_wrap_up.rs:149` project_close, `sessions_archive.rs:51`; UI `wrap-up.tsx:392-396` offerStatus "stays used by", `:484-485` disabled with nothing checked, `wrap-up-flow.tsx:79`; `sessions-archive.tsx:45-48`, no Stop in sessions-archive; tests `tests/wrap_up.rs::archive_refuses_a_session_another_open_project_holds` (:1050), `::a_stopped_close_resumes_to_archived_with_its_kept_view_repointed` (:910), `wrap-up-close.test.tsx:174` (Close without archive), `:211`, `wrap-up-flow.test.tsx:184`, `library.test.tsx:1177` (STO-AC-29) | Not FR-13 text, but D-W174's keep-originals choice is disabled (`wrap-up.tsx:546-547`) | astro_plan-zi72k.1 / PR #2108 |
| STO-FR-14 | Partial | Core `wrap_up/trash.rs:75` trash_review, `:91` wrap_up_trash, `:333` plan_rejected, `:212` refuse_partial_frames, `:189` record_trashed; IPC `project_wrap_up.rs:275,294`; UI `wrap-up.tsx:328-389`; tests `wrap-up-menu.test.tsx:231,339,374`, `tests/wrap_up.rs::trash_moves_a_row_only_when_it_is_ticked` (:522) | (a) Size isn't reduced for bytes held by another hard link: `size_bytes` is a plain sum (`trash.rs:375-378`) and nothing in wrap_up checks nlink. (b) No core test of rejected-frame scope (open-View refusal; Closed/Archived kept View included). (c) Per-location Trash capability not reported. | (a) astro_plan-qg7e8, (b) astro_plan-ibho9, (c) astro_plan-2iewq |
| STO-FR-15 | Partial | `trash.rs:212` whole-frame refusal, `:266` movable (D19); `custody/trash.rs:144` unsupported, `:157` mac_volume, `:498` windows_volume; tests `tests/custody.rs::in_place_change_with_preserved_stats_blocks_trash` (:323), `custody/trash.rs::macos_network_volumes_delete_immediately_so_they_are_unsupported` (:805), `tests/library_cleanup.rs::a_second_move_failing_reports_a_partial_frame` (:575) | Trash capability and entry evidence aren't shown before the move. Progress during execution is only a count (`wrap-up.tsx` uses result only). No Wrap up rejected-frame drift test. | astro_plan-2iewq; astro_plan-ibho9 for the test |
| STO-FR-16 | Partial | `trash.rs:477-540` Processing files with adopted-source kept copy, `:387` plan_duplicates, `:676` keeper, `:736` adopted_kept_copy; tests `tests/wrap_up.rs::trash_offers_an_adopted_master_source_as_a_duplicate_and_never_output` (:707), `::trash_keeps_every_copy_of_an_offered_master` (:771), `::trash_refuses_an_adopted_master_source_rewritten_since_adoption` (:818); UI duplicate keeps-copy `wrap-up.tsx:324` | Protected/candidate masters appear only as a count notice (`wrap-up.tsx:381`). A candidate isn't named, so the user can't adopt it first. No Wrap up test for duplicate re-verification or the catalogued-first keeper. | P3 astro_plan-879m1 (UI naming); P2 astro_plan-ibho9 (tests) |
| STO-FR-17 | Withdrawn | — | — | — |
| STO-FR-18 | Partial | Core `wrap_up/library_cleanup.rs:53` review, `:117` library_cleanup, `:369` recovery; IPC `library_cleanup.rs:31,45`; tests `tests/library_cleanup.rs` (:95,122,183,209,310,339,547,873,916) | No production UI calls `libraryCleanupReview`/`libraryCleanup` (grep of `apps/desktop-ui/src`). No journey step. | astro_plan-keptc, astro_plan-o72aw |
| STO-AC-05 | Partial | As FR-07/08: `tests/custody.rs::source_drift_retains_both_versions`, `::journal_resumes_after_interruption_without_filename_presence`, `tests/wrap_up.rs::a_resumed_archive_writes_nothing_into_a_replaced_destination_folder` (:1325) | Phases not distinguished in model or UI. No Retry. | astro_plan-1w5z0, astro_plan-cge93 |
| STO-AC-06 | Withdrawn | — | — | — |
| STO-AC-07 | Partial | `tests/project_apply.rs::an_offline_original_refuses_apply_and_changes_nothing` (:188); Apply blockers rendered `apply-sheet.tsx:268-273` | No test covers an Archived Project whose archive went offline, or its duplicate's Apply listing offline originals (totals and membership unchanged). | astro_plan-vd4x2 (P4) |
| STO-AC-10 | Partial | `tests/wrap_up.rs::archive_refuses_a_destination_folder_replaced_at_its_path` (:1228), `wrap-up-archive.test.tsx:239` (impostor volume), `archive.rs::a_link_replaced_since_it_was_recorded_stays` (:1236) | References aren't marked blocked or uncertain (no such state). | astro_plan-1w5z0 |
| STO-AC-13 | Withdrawn | — | — | — |
| STO-AC-14 | Partial | `tests/custody.rs::source_drift_retains_both_versions` (:293), `tests/wrap_up.rs::a_copy_changed_after_its_verification_moves_no_record_or_link` (:1365), `tests/import.rs::move_trashes_source_only_after_verify_and_reverify` (:702) | No reviewed-evidence Retry path. Drift is named only through generic `reasonText`. | astro_plan-1w5z0 |
| STO-AC-16 | Withdrawn | — | — | — |
| STO-AC-17 | Partial | `tests/wrap_up.rs:1050` (open holder stays), `:910`; UI `wrap-up.tsx:392-396,566`; session rows expand to their files `wrap-up-archive.test.tsx:163` | No test combines "suggestion doesn't count" with an Archived co-holder that stays unchanged. | astro_plan-vd4x2 (P4) |
| STO-AC-18 | Partial | `trash.rs:466-472` (Unusable lights), `persistence/library/src/project_wrap_up.rs:1265-1270` (in_open_views via copy_facts) | No test proves the offer count includes Closed/Archived kept-View frames and refuses open-View frames with a reason. | astro_plan-ibho9 (P2) |
| STO-AC-19 | Partial | `tests/custody.rs::in_place_change_with_preserved_stats_blocks_trash`, `custody/trash.rs:805,823`, `trash.rs:189` record_trashed, UI `wrap-up-menu.test.tsx:374` | No Wrap up rejected-frame test (drift plus immediate-delete location, Trashed marking). | astro_plan-ibho9 (P2) |
| STO-AC-20 | Partial | `tests/wrap_up.rs::clean_up_removes_every_view_copy_without_changing_originals_output_or_processing` (:410) | The library Unusable clean-up has no UI. I did not verify that the Project page offers no Trash. | astro_plan-keptc, astro_plan-o72aw |
| STO-AC-21 | Partial | `tests/wrap_up.rs:707,771`; `trash.rs:477-540` | A candidate master is not named in the UI. No test with multiple tool folders asserts the count. | astro_plan-879m1 (P3, UI), astro_plan-ibho9 (P2, test) |
| STO-AC-22 | Withdrawn | — | — | — |
| STO-AC-23 | Partial | Shared keeper and re-verify code `trash.rs:387-445,705`; library-route tests `tests/library_cleanup.rs::a_copy_changed_after_review_is_refused_and_the_other_moves` (:183), `::an_unreadable_kept_copy_refuses_the_copies_that_rely_on_it` (:209) | No test on the Wrap up duplicate-copies route. | astro_plan-ibho9 (P2) |
| STO-AC-24 | Withdrawn | — | — | — |
| STO-AC-27 | Partial | `tests/wrap_up.rs:910,1433,1574` | No Activity record of the repoint for D (repoints live on the archive record only). | astro_plan-p70vx |
| STO-AC-28 | Partial | `trash.rs:676` keeper with first_observed (`:460`); test only on the library route `tests/library_cleanup.rs::two_identical_files_in_one_location_are_duplicates` (:873) | No Wrap up test. | astro_plan-ibho9 (P2) |
| STO-AC-29 | Partial | `library/library.test.tsx:1177` ("STO-AC-29: …"), `sessions-archive.tsx:45-48` (no Stop) | No Activity record of the repoint for D. Not verified in core tests for the Sessions route. | astro_plan-p70vx |
| STO-AC-31 | Partial | `tests/library_cleanup.rs::unusable_cleanup_offers_only_what_no_view_holds_and_content_still_matches` (:310), `::confirming_an_unusable_frame_trashes_it_and_records_it` (:339) | No UI. | astro_plan-keptc |
| STO-AC-32 | Partial | `tests/library_cleanup.rs::duplicates_review_names_the_kept_copy_and_changes_nothing` (:95), `::confirming_moves_only_the_selected_copy_and_marks_it_trashed` (:122) | No Sessions › Duplicates UI. | astro_plan-keptc |

#### Tasks (filed)

- **P1 (astro_plan-qg7e8): Trash size excludes bytes still held by another hard link (STO-FR-14)**
  - Layer: backend.
  - Owned files: `crates/platevault-core/src/wrap_up/trash.rs` (plan_rejected, plan_duplicates, the processing-file sizes), with possible help from `custody/rooted.rs`; `tests/wrap_up.rs`.
  - Acceptance: a copy with nlink > 1 adds 0, or only its unshared share, to `size_bytes`, and the group size reflects that. A test covers a hard-linked rejected frame.
  - Schema migration: none. IPC: none.
  - `library-index.ts`: changes only if a separate "expected reclaim" field is added. Coordinate with astro_plan-1w5z0.
- **P2 (astro_plan-ibho9): Wrap up Trash-step core tests for STO-AC-18/19/21/23/28**
  - Layer: backend (tests only, plus any fixes they expose).
  - Owned files: `crates/platevault-core/tests/wrap_up.rs`.
  - Acceptance:
    - Rejected frames in an open Project's View are refused, naming that View. Frames in a Closed or Archived kept View are offered.
    - Drift with size and mtime preserved, and an immediate-delete location, are both refused. The moved frames read Trashed.
    - A duplicate copy whose bytes changed or whose kept copy is unreadable is refused.
    - On a tie in one location, the catalogued-first copy is kept.
    - The Processing count includes the adopted source and leaves out `Output/`.
  - Schema migration: none. IPC: none. `library-index.ts`: no.
- **P3 (astro_plan-879m1): Trash step names each protected or candidate master so the user can adopt it first (STO-FR-16, STO-AC-21)**
  - Layer: desktop-ui.
  - Owned files: `apps/desktop-ui/src/features/projects/wrap-up.tsx` (around :381), `wrap-up-menu.test.tsx`.
  - Acceptance: each `protectedMasters` path is listed. A candidate (not adopted) master is labelled as such, with a link to adopt it.
  - Schema migration: none.
  - IPC and `library-index.ts`: if adopted and candidate must be told apart, `TrashReview` needs a kind per master. That is a small backend field in `trash.rs`/model, and then `library-index.ts` changes. Otherwise neither changes. May overlap astro_plan-tuuyi's files; serialize with it.
- **P4 (astro_plan-vd4x2): Archive scenario tests (STO-AC-07, STO-AC-17)**
  - Layer: backend (tests).
  - Owned files: `crates/platevault-core/tests/wrap_up.rs`, possibly `tests/project_apply.rs`.
  - Acceptance:
    - (a) Archive, then take the destination offline. The Archived Project's totals and membership are unchanged and its inputs read Offline. Apply on its duplicate changes nothing and lists the offline originals.
    - (b) An A/B/C/E fixture: S2 stays, naming B. S3 (only a suggestion) and S4 (also held by Archived E) move. B's and E's sessions are unchanged.
  - Schema migration: none. IPC: none. `library-index.ts`: no.

### Map C: STO-IMP-FR-01..10, STO-IMP-AC-01..15, Edge Cases (main)

Core: `crates/platevault-core/src/import.rs` (preview 168, recheck 197, set type 228, choose location 265, start 411, run 430). IPC: `apps/desktop/src-tauri/src/commands/import.rs` (import_preview 76, import_set_type 106, import_start 244, import_retry 262), `commands/import_devices.rs:26`, `commands/naming.rs:26-66`. UI: `apps/desktop-ui/src/features/library/import-{source,review,run,sheet}.tsx`, `features/settings/naming-page.tsx`. Backend tests: `crates/platevault-core/tests/import.rs` (T below). UI tests: `apps/desktop-ui/src/features/library/library.test.tsx` (U below).

| Id | Verdict | Evidence (path:line, test) | Gap | Covering bead |
|---|---|---|---|---|
| STO-IMP-FR-01 | Built | Saved sources and Import new: core import.rs:124,144. Import entry: shell toolbar app/shell.tsx:157-158, Home home-page.tsx:274. Add existing library folder on the Source step: `import-source.tsx:123-129,233-244` registers the folder as Captures and starts its scan, no Copy or Move (`39c6ded32`). T::sha_duplicate_skipped_incl_same_import_and_import_new (499); U `library.test.tsx:295-319` (registers without Copy, Move or Import preview) | Final-UI journey acceptance only | ca2nh |
| STO-IMP-FR-02 | Partial | Routing, holds and missing role: T::preview_routes_lights_and_calibration_with_templated_paths (292), unclassified_held_until_typed (397), growing_file_waits_to_settle (464), sha_duplicate_… (499), missing_calibration_role_blocks_only_calibration_items (913-936). UI: Use location, Type as and Leave out, `import-review.tsx:140-143,215-239`; blockText 209 | A missing role blocks its items, but nothing in the review registers the missing Calibration location (spec.md:119). The review offers only existing locations, type changes and exclusion; the Source step registers Captures only | astro_plan-covb6 (w1) |
| STO-IMP-FR-03 | Partial | Paths, counts and free space: import-review.tsx:118; T::a_location_reports_its_free_space… (2025). Target recommend: T::several_pointing_matches_keep_unclassified_and_recommend_the_nearest (1421), UI import-review.tsx:160-167. Split and merge: T (1287,1374), IPC import.rs:159,175. Unknown filter in backend: model import.rs:231, T::unknown_filter_prompt_holds_nothing_back (940) | (a) There is no camera-alias question for darks/bias (no alias or camera field in model or core import). (b) There is no per-session pinned/suggested/not-found calibration state in the preview (ImportSession, model import.rs:439-475, has no calibration field). (c) The UI does not render `unknown_filter` or the "Add {value} to {rig}" prompt: no reference in import-*.tsx | (a, b) astro_plan-c3vln (w2); (c) and the UI for (a, b) astro_plan-0e0o5 (w1) |
| STO-IMP-FR-04 | Built | T::copy_verifies_and_leaves_source (628), move_trashes_source_only_after_verify_and_reverify (702), no_trash_volume_reports_copied_source_kept (770). UI Copy/Move import-review.tsx:57-58,104 | Final-UI journey acceptance not run | ca2nh |
| STO-IMP-FR-05 | Built | T::collision_with_different_bytes_blocks_item (580). UI blockText import-review.tsx:209 | — | ca2nh |
| STO-IMP-FR-06 | Partial | Run interruption and resume: T::network_source_unmount_resumes (812), replaced_source_folder_interrupts_until_it_returns (1097), destination_offline_before_indexing_interrupts_until_indexed (1137), a_settled_copy_import_is_one_activity_row_after_reopening (659). UI import-run.tsx:9-10,57; U "lists running, stopped… with Retry" (967) | Hashing a network source is not shown to show progress or resume. Preview hashes file evidence before the import is recorded (`import.rs:179-185,862-875`) and the dialog awaits it with no progress (`import-dialog.tsx:90-96`). The unmount test drops the share only after the first source reached the Trash (`tests/import.rs:824-843`), so it proves run resume, not hash resume (spec.md:123) | astro_plan-mtee1 (w2) |
| STO-IMP-FR-07 | Partial | Core naming.rs:30-131. IPC naming_get, naming_save and naming_restore_defaults at commands/naming.rs:26-51, naming_preview at 66. Tests in crates/platevault-core/tests/naming.rs: defaults_per_type (39), only_overrides_stored (80), dotdot_and_reserved_names_refused_on_save_and_resolve (124), overlong_templates_and_paths_refused (167), preview_names_left_out_tokens (187), restore_defaults (223). T::a_destination_with_every_token_missing_is_held_naming_them (370). UI token table naming-page.tsx:46-60 | The UI preview appears only inside the Edit… dialog (naming-page.tsx:7-10). The spec asks for a live preview beside each field, inline | 0ev47 |
| STO-IMP-FR-08 | Built | T::imported_lights_appear_in_sessions_without_inbox (864) | — | ca2nh |
| STO-IMP-FR-09 | Partial | GroupKeyword at crates/platevault-model/src/project_inputs.rs:47-75. UI Group keywords on naming-page.tsx:2-11,77. applications-page.tsx has no keyword row (grep: 0 hits) | **The backend rule contradicts the spec.** `GroupKeyword::new` accepts only ASCII letters and digits (project_inputs.rs:58-62), so `MOSAIC-PANEL` is refused. The code has no letter-first rule and no check for a keyword read inside another at a hyphen (SET-GROUP, NIGHT-SET). The refusal text does not name WBPP. The UI has one combined Edit…, not one per row | astro_plan-fwlbz (backend rule); 0ev47 (UI independent edits) |
| STO-IMP-FR-10 | Built | Core import/devices.rs:76-321 (recognise 321). IPC import_devices.rs:26 plus the IMPORT_DEVICES_EVENT. UI import-source.tsx:5-13,63-72. Tests import/devices/tests.rs: an_asiair_card_… (45), a_nina_… (56), a_sharpcap_… (65), an_ekos_… (86), an_sgp_… (95), a_voyager_… (101), an_unrecognised_layout_is_a_generic_device (109), the_most_specific_layout_wins… (120), recognition_follows_no_link (155). U "Removable devices (STO-IMP-FR-10)" (234-245) | — | — |
| STO-IMP-AC-01 | Built | T::preview_routes_lights_and_calibration_with_templated_paths (292), growing_file_waits_to_settle (464), unclassified_held_until_typed (397) | Final-UI journey not run | ca2nh |
| STO-IMP-AC-02 | Built | T::copy_verifies_and_leaves_source (628) | — | ca2nh |
| STO-IMP-AC-03 | Built | T::move_trashes_source_only_after_verify_and_reverify (702), no_trash_volume_reports_copied_source_kept (770). UI: Import's run names each file, its outcome and reason, and the count of sources kept (`import-run.tsx:51-56,91,97`) | — | ca2nh |
| STO-IMP-AC-04 | Built | T::sha_duplicate_skipped_incl_same_import_and_import_new (499) | — | ca2nh |
| STO-IMP-AC-05 | Built | Import Source step: Add existing library folder, `import-source.tsx:123-129,233-244`; U `library.test.tsx:295-319`. Settings › Locations: add and scan in place, locations.tsx:441; locations-scan.test.tsx | Final-UI journey acceptance only | ca2nh |
| STO-IMP-AC-06 | Built | T::collision_with_different_bytes_blocks_item (580) | — | ca2nh |
| STO-IMP-AC-07 | Built | T::unclassified_held_until_typed (397), untyped_master_names_held_unclassified (1019). UI Type as import-review.tsx:227 | — | ca2nh |
| STO-IMP-AC-08 | Partial | naming.rs tests above. UI naming-page.tsx | The UI has no inline live preview beside the field (dialog only) | 0ev47 |
| STO-IMP-AC-09 | Built | T::network_source_unmount_resumes (812). UI Offline source import-source.tsx:47-52; Retry import-run.tsx:9-10 | — | ca2nh (does not list AC-09 explicitly) |
| STO-IMP-AC-10 | Built | T::a_destination_with_every_token_missing_is_held_naming_them (370), a_session_with_no_pointing_or_no_match_imports_under_unclassified (1502). UI leftOutText import-review.tsx:202-204; Sessions "Needs a Target" filter `library/sessions-page.tsx:37,51-52,117` | — | ca2nh |
| STO-IMP-AC-11 | Missing | — | No camera-alias question and no per-session darks/flats state (pinned/suggested/not found). No "add flat files to this import", "No flats" or "leave for later" at import time. The "Needs calibration" landing at import is unverified | astro_plan-c3vln (backend), astro_plan-0e0o5 (UI) |
| STO-IMP-AC-12 | Partial | project_inputs.rs:58-66 | `MOSAIC-PANEL` is refused today. `SET-GROUP` and `NIGHT-SET` are refused, but only because of the hyphen, not for the WBPP reason. Per-row Edit… is missing | astro_plan-fwlbz (rule); 0ev47 (UI) |
| STO-IMP-AC-13 | Built | T::replaced_source_folder_interrupts_until_it_returns (1097), network_source_unmount_resumes (812). UI Retry (import-run.tsx:57) | No test simulates a removable card specifically; it shares the mount-loss path | ca2nh |
| STO-IMP-AC-14 | Built | devices/tests.rs:45-120. U (245, 274) | — | — |
| STO-IMP-AC-15 | Built | devices/tests.rs: a_volumes_name_not_yet_mounted_lists_again_on_the_next_poll (233). U "reads a saved source on a pulled card as Offline…" (295) | — | — |
| Edge: no Calibration location | Built | T::missing_calibration_role_blocks_only_calibration_items (913) | — | — |
| Edge: one operation per Project | Built | ProjectOperation, model project_lifecycle.rs:124-160. reserve_operation at persistence/library/src/project_operations.rs:75, called for Apply (project_view.rs:1429), Output (project_output.rs:267) and Wrap up (project_wrap_up.rs:302,693,1733,2365). Tests: crates/platevault-core/tests/project_apply.rs::one_operation_runs_per_project (1109), crates/persistence/library/tests/f4_schema.rs::one_active_operation_per_project_and_none_once_closed (641) | I did not check that Wrap up opens only once no change is pending (PRJ-FR-14 belongs to another map) | — |

Counts: 19 Built (17 ids and both edge rows), 7 Partial, 1 Missing, 0 Withdrawn. Since review 1: FR-01 and AC-05 moved to Built; FR-02 and FR-06 moved to Partial.

#### Tasks (filed)

1. **Group keyword rule per STO-IMP-FR-09 (WBPP)** (astro_plan-fwlbz)
   - Layer: backend.
   - Owned files: `crates/platevault-model/src/project_inputs.rs` and its tests.
   - Acceptance:
     - A name must start with a letter, followed by letters, digits or `-`. `_` is refused.
     - A name that reads another keyword at a hyphen is refused. This covers the other group keyword and NIGHT, GAIN and OFFSET: `SET-GROUP` and `NIGHT-SET` are refused, `MOSAIC-PANEL` saves.
     - The refusal reason names WBPP.
   - Schema migration: no. Stored values that pass today stay valid, unless one starts with a digit (risk, unverified).
   - IPC: none.
   - `library-index.ts`: no change.
   - PRJ-FR-28 overrides use the same type.
2. **Import preview: camera-alias question and per-session calibration state** (astro_plan-c3vln)
   - Layer: backend.
   - Owned files: `crates/platevault-core/src/import.rs`, `crates/platevault-model/src/import.rs`, `apps/desktop/src-tauri/src/commands/import.rs`, `library_shell.rs` registration, `tests/import.rs`.
   - Acceptance (STO-IMP-FR-03 and STO-IMP-AC-11):
     - When the rigs hold two or more cameras of a dark's or bias's model, the preview asks for the alias (LIB-FR-26).
     - Each light session shows darks, flats and bias as pinned, suggested or not found.
     - For a not-found kind the user can add files, choose No flats or leave it for later. A session left for later lands in Needs calibration.
     - Import never waits.
   - Schema migration: likely, if the alias choice and calibration decisions persist on the import record.
   - IPC: new commands, such as `import_choose_camera` and `import_set_calibration_choice`, plus new ImportSession fields.
   - `library-index.ts`: changes.
3. **Import review UI: alias prompt, calibration column, unknown-filter prompt** (astro_plan-0e0o5)
   - Layer: desktop-ui.
   - Owned files: `apps/desktop-ui/src/features/library/import-review.tsx`, `words.ts`, a new test.
   - Acceptance:
     - The review renders task 2's alias question and the per-session calibration state with its actions.
     - It renders `ImportItem.unknown_filter` as "Add {value} to {rig}" (PLAN-EQ-FR-04), and the prompt holds nothing back.
   - Depends on task 2; the filter prompt part does not.
   - Schema migration: no.
   - IPC: none beyond task 2.
   - `library-index.ts`: no change beyond task 2.
4. **Register a missing Calibration location from the Import block (STO-IMP-FR-02)** (astro_plan-covb6)
   - Layer: desktop-ui.
   - Owned files: `apps/desktop-ui/src/features/library/import-review.tsx` and its test.
   - Acceptance: a `MissingRole { calibration }` block offers Add Calibration location; it registers the folder with role calibration and the preview rechecks.
   - Schema migration: no. IPC: none (`libraryRegisterLocation` takes a role). `library-index.ts`: no change.
5. **Network-source hash progress and resume during Import preview (STO-IMP-FR-06)** (astro_plan-mtee1)
   - Layer: backend.
   - Owned files: `crates/platevault-core/src/import.rs`, `crates/platevault-core/tests/import.rs`.
   - Acceptance: a test unmounts the source while preview hashes, then resumes without rehashing finished files whose size, mtime, file ID and change time are unchanged; a finished file rewritten while the source was away, size and mtime kept, is rehashed. On a volume that keeps no change time (FAT, exFAT, WebDAV, SMB without server file IDs), finished files whose size, mtime and file ID are unchanged are not rehashed either (LIB-AC-20); execution verifies their bytes before anything moves. Progress is reported while hashing.
   - Schema migration: no. IPC and `library-index.ts`: only if a progress event is added.

"Add existing library folder" beside Import (old task 4) shipped in `39c6ded32`; its bead astro_plan-1yssk is closed.

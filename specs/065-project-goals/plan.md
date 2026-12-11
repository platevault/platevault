# Implementation Plan: Projects, goals and Home

**Branch**: `063-clean-rebuild-contract`
**Spec**: [065-project-goals](spec.md)
**Base**: origin/main `8abab6cc1` (catalog `SCHEMA_VERSION` 32), 2026-12-11
**Implement step**: `astro-plan-mol-247` (molecule `astro-plan-mol-7m4`)

## Summary

The PV-PRJ backend landed on the F4 Project model. Most of the desktop-ui Project page, Wrap up and Home exist too. This plan records each requirement's state on current main. It plans only the gaps: work still to build, wording that differs from the spec, and tests the spec asks for that do not exist yet. It doesn't re-plan built work.

Of 89 ids (32 FR, 50 AC, 7 SC):

| Status | Count |
| --- | --- |
| Built | 23 |
| Partial | 52 |
| Missing | 3 |
| Withdrawn or Reserved | 11 |

Missing means no layer implements it yet. Partial means part of it is built, and the table names the missing part. Most Partial rows are a desktop-ui gap or a missing composed test on top of a complete backend.

## What landed

The implement step's earlier task children are closed, and their FRs count as Built where the table says so:

| Bead | Task | Delivered |
| --- | --- | --- |
| astro-plan-hsfu2 | T001 model types and validation (PRJ-FR-01, PRJ-FR-03) | commit ec645067, PR #1780 |
| astro-plan-13sck | T002 catalog Project tables, writes, CAS, durability | commit cc13ffd5, PR #1780 |
| astro-plan-tv12u | T003 progress basis and asset references | PR #1780 |
| astro-plan-vpc6x | T004 pure checklist evaluation | commit 1e9c48f7, PR #1780 |
| astro-plan-nxts3 | T005 `Library::project_detail`, ProjectReferences | PR #1780 |
| astro-plan-f07j9 | T006 desktop `project_*` IPC | PR #1780 |
| astro-plan-vx5lw | T007 integrated workspace verification | PR #1780 |
| astro-plan-sb6b6 | T008 dev-app verification through Tauri MCP | PR #1780 |
| astro-plan-mol-247.3 | T010 per-goal quality bars, GoalSpec, catalog v29 | PR #2034 (`88343794a`) |

PRs #1782 to #1785 (backend waves) and #1851 (`6a758ece5`, the F4 Project model cut-over) carried the rest of the backend. The desktop-ui Project page, Wrap up and Home landed through the lane-w1 T2, T4 and T5 tracks.

Open beads already covering parts of this spec, now linked to the implement step:

- astro-plan-z8seb, T009: final-frontend acceptance of the Projects surface and the J20/J22 Project steps. It waits on astro-plan-ocyuc.
- astro-plan-wre19.28: subject deadline or season window in the backend (PRJ-FR-23).
- astro_plan-ilwo5, T2 cluster: progress warnings (PRJ-FR-11) and group-name prefill (PRJ-FR-27, PRJ-AC-44).

Other open beads that touch these files or ids are cited in the table and sequenced against:

- astro_plan-e0r0d: session picker (PRJ-FR-08)
- astro_plan-tuuyi: Wrap up review
- astro_plan-tc4qm: Home overflow links
- astro_plan-efr8w: backend proof that a frozen Project lists its Trashed frame
- astro_plan-e4bby: Needs review intake queue
- astro-plan-chx3d: final-UI acceptance of Home
- astro-plan-rrk88: final-UI acceptance of Goal templates
- astro-plan-s31em: final-UI acceptance of Wrap up
- astro-plan-t4ws5: final-UI acceptance of groups and mosaics
- astro-plan-mol-bgw: the verify step

## Technical context

- **Backend:**
  - Rust model: `crates/platevault-model` (`project.rs`, `project_inputs.rs`, `home.rs`, `workflow_settings.rs`)
  - Catalog: `crates/persistence/library` (`projects.rs`, `projects.sql`, `project_inputs.rs`, `project_wrap_up.rs`, `schema.sql`)
  - Core: `crates/platevault-core` (`project_progress.rs`, `project_groups.rs`, `grouping/framing.rs`, `home.rs`, `wrap_up/`)
- **IPC:** `apps/desktop/src-tauri/src/commands/{projects,project_goals,project_progress,project_inputs,project_wrap_up,home}.rs`.
- **Bindings:** `apps/desktop/src/bindings/library-index.ts`. The file is generated: regenerate it with `just library-bindings` and check it with `just check-generated`, never by hand.
- **UI:** `apps/desktop-ui/src` (`features/projects`, `features/library/home-page.tsx`, `features/settings/goal-templates-page.tsx`, `components/domain`). `apps/desktop/src` is the legacy frontend, and this plan doesn't change it.
- **Catalog:** a schema change raises `SCHEMA_VERSION` and adds an `upgrade_step` from the previous version. `open` upgrades a catalog from `UPGRADE_FROM` up one version at a time and refuses anything older (`crates/persistence/library/src/lib.rs:2814`). Other open work has claimed versions 33 and 34, so this plan assigns no numbers: each bead takes the next free version when it lands.

## Design for the gaps

### Subject and rig edits (PRJ-FR-02)

Removing a subject or rig changes only the suggestions. Held sessions stay until the user removes them, and each keeps its own Target. Removed subjects' goals persist hidden, as they do today. Re-pointing a subject becomes the same write as remove plus add, so it can't strand held sessions. Today's refusal and its pinning test are removed (B1, `astro_plan-rzfsk`).

For PRJ-AC-50, the Project keeps a reference to the goal template it was created from, with the copied values. An empty subject added back gets the template's goals. A panel goal whose group is removed is deleted, not hidden. This needs a catalog schema change: a template reference on `projects`. B2 (`astro_plan-60tjw`) also owns the create path, so `project_create` and `new-project-dialog.tsx` send the template id.

### Goal progress (PRJ-FR-03, PRJ-FR-24, PRJ-FR-25)

`GoalProgress` gains three things, with no schema change (B3, `astro_plan-c0pzf`):

- below-bar time and frames, kept apart from unknown;
- a per-subject rollup: a mosaic subject is complete only when every panel group meets its goals, and its progress shows the weakest panel;
- the counted channel ratio beside the ratio the goals imply.

The new fields default when an older `ClosedSnapshot.goals` is read, so frozen Projects still load.

Panel balance is `ProjectWarning::PanelBalance`, with the band N on the Project and on goal templates, default 10 % (B4, `astro_plan-hcsza`). This needs a schema change: B4 adds the band column, after B2.

`project_progress` returns `ClosedSnapshot.goals` for a Closed or Archived Project instead of live numbers (B5, `astro_plan-jkoyh`). No schema change.

### Framing (PRJ-FR-31)

`framing_offset` and `place_sessions` also require coverage of at least `min_overlap_percent`, from the rig's field of view at its effective focal length. Intake applies the same rule. No schema change (B6, `astro_plan-rl2u1`).

### Capture site (PRJ-AC-04)

The Project sessions read returns each session's own capture site, and the Project gets no site field. The site comes from stored FITS/XISF coordinates matched to observing sites where that is enough. A session with no evidence reads unknown, and one whose frames disagree reads conflicting. A schema change is needed only for a separately stored assignment (B7, `astro_plan-bdl51`).

### Home (PRJ-FR-17, PRJ-FR-18, PRJ-FR-22, PRJ-FR-32)

`home_dashboard` adds calibration processes to Open work, from astro-plan-1dhpb. It also adds every needs-review session, from the LIB intake queue (astro_plan-e4bby), to Pending work. `top_line` stays, because `home-page.tsx` reads it for counts and empty states (B8, `astro_plan-fg0qm`).

The UI fixes:

- Rule 1 opens Sessions filtered to Needs review.
- Open work shows its pending count and sits in the left column.
- The empty states match PRJ-FR-22 (U7).
- Deadline sorting and "N nights left" follow once astro-plan-wre19.28 lands (U8). astro-plan-wre19.28 covers the backend and IPC only.

### UI wording and missing UI

- U1: goal line, below bar, weakest panel and ratio.
- U2: panel map, panel offers, balance and the Project's band editor.
- U3: "Choose its flats first", and an atomic Add to Project from a Target.
- U4: per-Project GROUP and PANEL keywords.
- U5: Wrap up Trash offers and the pending-change gate.
- U6: frozen goals and the Trashed mark on a Closed or Archived Project, kept distinct from Retired. It waits on astro_plan-efr8w.
- U9: deadline editing, template conditions, nights left on Project progress, and Tonight ranking.
- U10: capture site.

### Composed acceptance tests

One new test file, `crates/platevault-core/tests/project_acceptance.rs`, drives PRJ-AC-12, 16, 27, 30, 32 and 43, and PV-PRJ-SC-05 and 06, end to end (B9, `astro_plan-985as`). PRJ-AC-12 uses the Target alias for M 82, because main has no separate also-in-field record (D-W9).

### Catalog and bindings impact

| Bead | Schema change | `library-index.ts` types |
| --- | --- | --- |
| B2 | template reference on `projects` | `Project`, `ProjectInput` |
| B3 | none | `GoalProgress` (≈5316), `ProjectProgress` (≈8484) |
| B4 | panel band on `projects` and `goal_templates` | `ProjectWarning` (≈8608), `Project`, `GoalTemplate` (≈5374) |
| B7 | only if no session site is recorded | `ProjectSessionMember` (≈8510) |
| B8 | none | `HomeDashboard` (≈5465) |
| astro-plan-wre19.28 | subject deadline | `ProjectSubject` (≈8524), `GoalTemplate`, `HomeProject` (≈5525) |

B2, B4, B7 and wre19.28 each take the next free schema version when they land. They run in the order B2, B4, B7, then wre19.28, so their schema edits never race. B8 follows wre19.28, because both change the Home backend.

## Task beads

All are children of `astro-plan-mol-247`, labelled `spec:065`. Within a lane, two beads that share a file have a dependency between them.

| Key | Bead | Lane | Label | Title | Depends on |
| --- | --- | --- | --- | --- | --- |
| B1 | astro_plan-rzfsk | w2 | backend | subject and rig removal or re-point changes only suggestions | none |
| B2 | astro_plan-60tjw | w2 | backend | Project remembers its goal template | B1 |
| B5 | astro_plan-jkoyh | w2 | backend | Closed or Archived Project reads frozen goals | none |
| B3 | astro_plan-c0pzf | w2 | backend | below-bar time, weakest panel, channel ratio | B5, B2 |
| B4 | astro_plan-hcsza | w2 | backend | panel balance warning and band | B3 |
| B6 | astro_plan-rl2u1 | w2 | backend | 90 % coverage rule in framing | none |
| B7 | astro_plan-bdl51 | w2 | backend | capture site on the sessions read | B4, B6 |
| B8 | astro_plan-fg0qm | w2 | backend | Home: calibration processes and all needs-review | B7, astro_plan-e4bby, astro-plan-1dhpb, astro-plan-wre19.28 |
| B9 | astro_plan-985as | w2 | backend | composed acceptance tests, AC-12, AC-32 | B5 |
| U1 | astro_plan-teozl | w1 | desktop-ui | goal line, below bar, weakest panel, ratio | B3, astro_plan-ilwo5 |
| U2 | astro_plan-9aiv7 | w1 | desktop-ui | panel map, offers and balance | B4 |
| U3 | astro_plan-10d2m | w1 | desktop-ui | "Choose its flats first"; atomic Add to Project | U1 |
| U4 | astro_plan-6u7fb | w1 | desktop-ui | per-Project GROUP/PANEL keywords | none |
| U5 | astro_plan-0qrl4 | w1 | desktop-ui | Wrap up Trash offers and gate copy | astro_plan-tuuyi |
| U6 | astro_plan-f6tfv | w1 | desktop-ui | frozen goals and Trashed mark | U3, B5, astro_plan-efr8w |
| U7 | astro_plan-yazrr | w1 | desktop-ui | Home Next rule 1, counts, layout, empty states | astro_plan-tc4qm |
| U8 | astro_plan-um5dg | w1 | desktop-ui | Home deadline sort, nights left, processes | U7, B8, astro-plan-wre19.28 |
| U9 | astro_plan-zxnxo | w1 | desktop-ui | deadlines, template conditions, nights left, Tonight | B4, U10, astro-plan-wre19.28 |
| U10 | astro_plan-rthyb | w1 | desktop-ui | capture site on the Sessions step | U6, B7 |

astro-plan-wre19.28 now waits on B4 and B7, for schema order, and a comment on it adds the upgrade step, progress nights left and Tonight ranking to its acceptance. Verification stays with `astro-plan-mol-bgw`. Final-UI acceptance stays with astro-plan-z8seb and the crosswalk beads (chx3d, rrk88, s31em, t4ws5).

## Requirement status on main

Each Built row cites the test that proves it. Each Partial or Missing row says what is missing, and the last column names the beads that close it. The pointers are from a static read of `8abab6cc1`; no tests were run for this plan.

| ID | Status | Evidence (Built) or gap | Beads |
| --- | --- | --- | --- |
| PRJ-FR-01 | Built | `new-project-dialog.test.tsx::creates the Project with its picked subject and rigs`, `::copies HOO's two goals into the sheet and creates the Project with those two only, adding no quality bar`, `::keeps Create unavailable until a subject is picked`, `persistence/library/tests/session_filters.rs::create_project_from_a_row_holds_the_session_only_when_settled`. |: |
| PRJ-FR-02 | Partial | (1) removal of a subject with held sessions or a rig with groups is refused (PL:489-502, 604-612) while the spec says "changes only the suggestions, sessions stay". (2) No re-point operation: re-pointing = remove+add in one `set_project_subjects` call, which works for hidden-goal swap only when no held session joined on the old subject. (3) "A subject removed with no goals comes back with the template's goals" is not implemented: the Project stores no template provenance (project_subjects has no template column). Fix touches PL `write_subjects`/`write_rigs`, `hide_goals`, held-session counting (a held session whose subject was removed must still count/show), tests. (3) needs a catalog schema change (template link on subject, or stored template goals) + possibly `ProjectSubject` model/bindings. (1),(2) probably no schema change (project_sessions keeps target_id): unverified. | astro_plan-rzfsk, astro_plan-60tjw |
| PRJ-FR-03 | Partial | (a) "+N h below bar" not computed or shown (needs a below-bar tally in `GoalProgress`/`GoalTally` in M + `progress_basis` PL:1123/`goal_progress` :1320, `sessions-tab.tsx goalLine`, IPC/bindings change, no schema change). (b) Mosaic: no subject-level rollup "completes when every panel group meets, progress shows the weakest panel" (only per-goal rows labelled "subject · group", Home `summariseGoals` picks least-reached goal, `components/domain/open-work.ts:100-107`): model + UI change. (c) Channel-balance ratio (counted time per channel vs ratio implied by goals) not shown anywhere: new read-model field + `ProjectProgress` bindings + project page UI. No schema change for (a)-(c). | astro_plan-c0pzf, astro_plan-teozl |
| PRJ-FR-04 | Built | `persistence/library/tests/project_progress.rs::in_project_counts_held_sessions_minus_exclusions_rejects_trashed`, `::captured_is_suggestions_plus_held_sessions`, `::in_project_never_exceeds_captured`, `::goal_met_uses_in_project_only`, `::content_identical_frame_counts_once`, `::drifted_frame_leaves_in_project`, `platevault-core/tests/project_inputs.rs::each_project_counts_its_own_sessions_and_the_target_counts_them_once`, `persistence/library/tests/project_state.rs::goals_met_never_close_the_project`. | astro_plan-teozl |
| PRJ-FR-05 | Built | `persistence/library/tests/projects.rs::project_write_changes_no_file_quality_or_membership` (l.983, dumps library tables before/after), `platevault-core/tests/project_inputs.rs::edits_never_touch_the_view_and_read_as_pending_changes_by_source` (l.777), `::nothing_joins_by_itself_and_a_regroup_never_rekeys_held_frames`. |: |
| PRJ-FR-06 | Partial | Project has no site field (crates/platevault-model/src/project.rs:522-544), as required, but no read exposes each session's own site, so the Project page cannot show it. | astro_plan-bdl51, astro_plan-rthyb |
| PRJ-FR-07 | Partial | no single test asserts the whole page order (subjects/rigs/goals/planning above the four steps) or that Sessions/View/Output are editable and Calibrate read-only while open. I did not verify the page layout order by render, treat as "Partial (unverified: layout order, read-only Calibrate)". Also the Project page does not show a per-session capture site (see PRJ-AC-04). Files: `project-page.tsx`, `sessions-tab.tsx`, tests. No schema/IPC change expected. | astro-plan-z8seb |
| PRJ-FR-08 | Partial | - **UI: no "Add sessions…" action on the Sessions step.** | astro_plan-10d2m, astro_plan-e0r0d |
| PRJ-FR-09 | Partial | **UI copy.** The spec wants "Choose its flats first" (or darks/bias). | astro_plan-10d2m |
| PRJ-FR-10 | Withdrawn |: |: |
| PRJ-FR-11 | Partial | - UI warning display and its i18n copy (project page goals area or sessions-tab). | astro_plan-ilwo5 |
| PRJ-FR-12 | Partial | "A template also carries the goal conditions of PRJ-FR-23 and PRJ-FR-24" (deadline/season, panel-balance N) is not implemented: `GoalTemplate`/`GoalSpec` (M:576, 437) and `goal_templates.goals` JSON hold only goals. Fix: M, PL template save/load/apply, settings editor UI, bindings, needs catalog schema change (a conditions column/JSON on `goal_templates`, or widen the stored JSON: an additive-JSON change may avoid a column, undecided). | astro_plan-60tjw, astro_plan-hcsza, astro_plan-zxnxo, astro-plan-rrk88 |
| PRJ-FR-13 | Withdrawn |: |: |
| PRJ-FR-14 | Partial | (a) the gate copy is `flow_wrapup_pending` "{count} pending changes aren't applied yet" + link "Apply or discard changes" (`messages/en-GB.json:5227-5245`, `wrap-up.tsx:~28`), not "Apply or discard N changes first ▸" (copy is marked provisional), (b) no test of the gate on either side: `PendingChanges` blocker (`project_wrap_up.rs:176`) has no test in crates (`project_state.rs` only asserts `OperationRunning`/`NotOpen`), and no UI test passes a `pending_changes` blocker (`wrap-up-flow.test.tsx:63` passes `gate={null}`), (c) Trash step labels are "Unusable frames / Processing files / Duplicates" with count/size columns, not "Move N … to Trash (size)" (see FR-15). Files: `wrap-up.tsx`, `messages/{en-GB,pt-BR}.json`, `wrap-up-flow.test.tsx`, `crates/persistence/library/tests/project_state.rs`. No schema change, no IPC change. | astro_plan-0qrl4, astro_plan-tuuyi |
| PRJ-FR-15 | Partial | UI copy. Plural messages `wrapup_offer_rejected` / `_duplicates` / `_processing` ("Move {n} … to Trash ({size})", en-GB.json:1093-1140, :1415) exist but are unused in `src` (only `wrapup_offer_rejects`, `_processing_label`, `_duplicates_label` are used, `wrap-up.tsx:309`). Fix: use them as row labels in `useTrashAction` (`wrap-up.tsx:318-385`). Also the refused-frame row shows only a count column plus the generic "kept in place" list, the rejected-frame refusal is not shown per row. No schema/IPC change. | astro_plan-0qrl4, astro_plan-tuuyi |
| PRJ-FR-16 | Partial | Closed/Archived Project page does not mark Trashed frames (needs the held-frame Unresolved/Trashed state exposed on the Project's sessions read and a badge in `sessions-tab.tsx`, probably binding change only if the existing `ProjectCapture` lacks availability: unverified). No schema change. | astro_plan-f6tfv, astro_plan-efr8w |
| PRJ-FR-17 | Partial | "All N ›" missing on Pending work and Status and unfiltered where present, Open work has no nights left, deadline sort or calibration-process rows (placeholder), needs-review rows cover only open Projects' candidates. | astro_plan-fg0qm, astro_plan-yazrr, astro_plan-um5dg, astro_plan-tc4qm, astro-plan-chx3d |
| PRJ-FR-18 | Partial | `project-next-step.ts:11` rule 1 (`review_new_frames`) links to the Project page with no search, not "Sessions filtered to Needs review", the payload carries `context`/`filter` (`ReviewContext::ProjectCandidates`, `ReviewFilter::Unreviewed`) that the UI ignores. Fix: `project-next-step.ts` plus the Sessions page filter param (`features/library/sessions-page.tsx`), no schema/IPC change. Rule 2 opens at `step` (sessions/view): matches. | astro_plan-yazrr |
| PRJ-FR-19 | Built | `tests/home.rs::top_line_counts_match_session_filters`, `::six_sections_in_order`. |: |
| PRJ-FR-20 | Withdrawn |: |: |
| PRJ-FR-21 | Built | `persistence/library/tests/project_progress.rs::in_project_never_exceeds_captured` (:501), `::reconfirmed_held_session_counts_in_both`. | astro_plan-teozl |
| PRJ-FR-22 | Partial | First-run variants differ from the spec, "No unfinished goals." offers New Project… instead of Add a Goal. | astro_plan-yazrr, astro-plan-chx3d |
| PRJ-FR-23 | Missing | per-subject "Finish by"/season window (prefilled from Target visibility), nights-left in progress, ranking in Home Open work and Tonight, template-carried conditions. Touches M (`ProjectSubject`, `SubjectInput`, `ProjectProgress`), PL (`write_subjects`, progress), `platevault-core` home/tonight ranking, IPC commands + bindings, UI (subjects dialog, goals table, Home, Settings › Goal templates). Needs catalog schema change (new columns on `project_subjects`, `goal_templates` conditions) and IPC/bindings change. Needs Target visibility read (season window): not checked. | astro_plan-um5dg, astro_plan-zxnxo, astro-plan-wre19.28 |
| PRJ-FR-24 | Missing | N (default 10 %) per Project/template, `ProjectWarning::PanelBalance` computed in `CP project_progress` from per-panel counted integration, UI warning on Project page. Touches M, CP, PL basis, bindings, UI, settings. Needs catalog schema change (N on projects and/or goal_templates) and IPC/bindings change. | astro_plan-hcsza, astro_plan-9aiv7, astro_plan-zxnxo |
| PRJ-FR-25 | Partial | goal figures are not frozen on screen. `Library::project_progress` (`platevault-core/src/project_progress.rs:27-39`) always recomputes live via `project_progress_basis` (`persistence/library/src/projects.rs:1080`), the stored `ClosedSnapshot.goals` is read by no UI (`queries.ts:36` uses the snapshot only for `takenAt`, Calibrate, Duplicate). A later Library rejection therefore changes a Closed Project's goal numbers. Fix: serve `snapshot.goals` from `project_progress` (or the goals UI) when the Project is not open: `project_progress.rs`, optionally `goals-dialog`/progress display in `project-page.tsx`, no schema change (snapshot already stored), no binding change if served through `project_progress`. Also no UI test for the Closed menu (only Duplicate, Edit disabled, no Wrap up…). | astro_plan-jkoyh, astro_plan-f6tfv |
| PRJ-FR-26 | Withdrawn |: |: |
| PRJ-FR-27 | Partial | - **UI never prefills the name.** `SessionsDialog` starts with `initial = ""` (sessions-tab.tsx:~503). | astro_plan-ilwo5 |
| PRJ-FR-28 | Partial | **no per-Project keyword editor in the UI.** "Can be changed per Project" is backend-only. Touches `features/projects/view-settings.tsx`/`view-tab.tsx`. The setting already exists in the IPC, so there is no schema or IPC change. | astro_plan-6u7fb |
| PRJ-FR-29 | Partial | UI. Render `MosaicField` on the Project page from `inputs.panels`/`desired.groups`, and show a "could be panels" offer from `inputs.panelOffers`. Touches `features/projects/project-page.tsx` or `sessions-tab.tsx` plus tests. No IPC or schema change. | astro_plan-9aiv7 |
| PRJ-FR-30 | Built | - Lib `tests/project_state.rs::duplicate_continues_a_closed_project_with_its_joined_target` |: |
| PRJ-FR-31 | Partial | **the "coverage ≥ 90 %" criterion is not applied.** | astro_plan-rl2u1 |
| PRJ-FR-32 | Partial | add a pending-changes column/cell to Home Open work (`home-page.tsx`, `open-work-cells.tsx`, message in `messages/*.json`), data (`HomeProject.pending_changes`) already reaches the UI. No schema/IPC change. | astro_plan-yazrr |
| PRJ-AC-01 | Partial | no single test creates "NGC 7000 HOO" end to end and checks the two labelled numbers, prefill from the Target page flow tested only as `project-page.test.tsx::opens with the Target page's Target as its subject and leaves the URL`. Test-only gap (unverified: Target-page "New Project" entry in `features/targets`). | astro-plan-z8seb |
| PRJ-AC-02 | Built | `persistence/library/tests/projects.rs::project_write_changes_no_file_quality_or_membership`, `project_inputs.rs::edits_never_touch_the_view_and_read_as_pending_changes_by_source` |: |
| PRJ-AC-03 | Partial | the sentence `Ha 6h10 in project · 9h15 captured · goal 10h` is not rendered (UI uses table columns), 6h10/9h15 case untested. Copy/format only, no IPC/schema change. | astro_plan-teozl |
| PRJ-AC-04 | Partial | either sessions have no capture site yet (needs catalog change: session capture-site column or derive from observing site) or the Project page doesn't surface it. Files: `crates/persistence/library/src/*` schema + session summary, `sessions-tab.tsx`, bindings. Unverified where capture site would come from. | astro_plan-bdl51, astro_plan-rthyb |
| PRJ-AC-05 | Partial | UI adds suggestions and applies, no single test adds two suggestions, applies and checks goals unchanged. | astro-plan-z8seb |
| PRJ-AC-06 | Partial | Steps and menu exist with per-component tests, no composite test of page order, two groups plus Output/, or read-only Calibrate. | astro-plan-z8seb |
| PRJ-AC-07 | Partial | "+N h below bar" not computed/shown (see FR-03(a)), exposure-mismatch warning has no UI (`ProjectProgress.warnings` unread in desktop-ui). Needs model/IPC/bindings (below-bar tally) + UI, no schema change. | astro_plan-c0pzf, astro_plan-teozl |
| PRJ-AC-08 | Withdrawn |: |: |
| PRJ-AC-09 | Built | - Lib `tests/projects.rs::candidates_require_confirmed_target_and_project_rig` |: |
| PRJ-AC-10 | Built | - Core `tests/project_inputs.rs::nothing_joins_by_itself_and_a_regroup_never_rekeys_held_frames` |: |
| PRJ-AC-11 | Withdrawn |: |: |
| PRJ-AC-12 | Partial | No "also in field" representation exists (D-W9), no test with two far-apart subjects checks separate goals, groups and attribution end to end. | astro_plan-985as |
| PRJ-AC-13 | Partial | no subject rollup showing the weakest panel / not-complete, no ±N % balance warning (FR-24). See FR-03(b), FR-24. Schema change for N. | astro_plan-c0pzf, astro_plan-hcsza, astro_plan-teozl, astro_plan-9aiv7, astro-plan-t4ws5 |
| PRJ-AC-14 | Built | `persistence/library/tests/projects.rs::hoo_template_copies_goals_editable_and_rig_independent`, `new-project-dialog.test.tsx::copies HOO's two goals into the sheet and creates the Project with those two only, adding no quality bar` |: |
| PRJ-AC-15 | Partial | the exact "Move N rejected frames to Trash (size)", "Move N processing files…", "Move N duplicate copies…" strings are not rendered (see FR-15). Otherwise behaviour is covered. | astro_plan-0qrl4 |
| PRJ-AC-16 | Partial | test only (+ UI copy per FR-15): add a `crates/platevault-core/tests/wrap_up.rs` fixture with open/Closed/Archived Projects (reuse `other_project`, wrap_up.rs:248). No schema/IPC change. | astro_plan-985as |
| PRJ-AC-17 | Built | `crates/persistence/library/tests/trash.rs::trashed_frame_is_absent_from_sessions_coverage_and_totals`, `::put_back_and_rescan_returns_unusable_and_keeps_episode`, `crates/platevault-core/tests/wrap_up.rs::trash_moves_a_row_only_when_it_is_ticked`, `tests/library_cleanup.rs` (~:1207-1265 put-back episode), `persistence/library/tests/projects.rs` (Trashed frames never candidates). The "Project page and Home" part follows from the same filters (Home tested at `home.rs` ~:440 closed-project listing only, Trashed-on-Home not asserted directly: unverified). |: |
| PRJ-AC-18 | Partial | "All N ›" opening a filtered owning page is missing for Pending work and Status, and not filtered for others (see PRJ-FR-17), no UI test with >5 rows. | astro_plan-fg0qm, astro_plan-um5dg, astro-plan-chx3d |
| PRJ-AC-19 | Partial | "N sessions need review" must open Sessions filtered to Needs review, the UI opens the Project page (`project-next-step.ts:11`). Label wording `domain_next_review_new_frames` exists. | astro_plan-yazrr |
| PRJ-AC-20 | Built | `platevault-core/tests/home.rs::top_line_counts_match_session_filters` (backend, final-UI check under astro-plan-chx3d) |: |
| PRJ-AC-21 | Partial | no test of the pending-changes gate (no backend test constructing 2 pending changes and asserting `PendingChanges{count:2}`, no UI test that the item is held with the reason and the View link), copy differs from "Apply or discard 2 changes first ▸" (provisional). Files: `crates/persistence/library/tests/project_state.rs`, `wrap-up.tsx`, `messages/*.json`, a test in `wrap-up-menu.test.tsx`. No schema/IPC change. | astro_plan-0qrl4 |
| PRJ-AC-22 | Built | `platevault-core/tests/home.rs::closed_projects_are_not_listed` |: |
| PRJ-AC-23 | Partial | Backend built (home.rs Next rules), UI wording only partly verified. | astro-plan-chx3d |
| PRJ-AC-24 | Withdrawn |: |: |
| PRJ-AC-25 | Partial | Removing RedCat/NGC 7000 whose sessions the Project holds is refused (`write_rigs` PL:604-612, `write_subjects` PL:489-502, pinned by `projects.rs::removing_subject_or_rig_the_project_holds_is_refused_naming_it`). Spec says allowed, held sessions stay. Fix in PL + test inversion, held sessions of a removed subject/rig must still count/show (design work). Likely no schema change (unverified). | astro_plan-rzfsk |
| PRJ-AC-26 | Partial | Backend built, the UI row for this case is unverified in the final UI. | astro-plan-z8seb |
| PRJ-AC-27 | Partial | no test chains Archive(S1,S3) → Duplicate → duplicate holds S1/S3 at their archive paths → first Apply refused while the archive location is offline. Test only (`crates/platevault-core/tests/wrap_up.rs` or `project_apply.rs`), behaviour likely works because Duplicate reads current assets (unverified for archived paths). No schema/IPC change. | astro_plan-985as |
| PRJ-AC-28 | Partial | Backend built (`wrap_up.rs::trash_offers_an_adopted_master_source_as_a_duplicate_and_never_output`), the UI does not render "Move 120 processing files to Trash (size)" with count and size. | astro_plan-0qrl4 |
| PRJ-AC-29 | Withdrawn |: |: |
| PRJ-AC-30 | Partial | no F1-F4 fixture in the wrap-up Trash step (esp. F4: Archived Project's kept View must not block, F3: open Project's symlink source refused with reason, "Move 3 duplicate copies" count). Test only: `crates/platevault-core/tests/wrap_up.rs`. UI copy per FR-15. No schema/IPC change. | astro_plan-985as, astro_plan-0qrl4 |
| PRJ-AC-31 | Built | `wrap-up-flow.test.tsx::walks Clean up, Move to Trash, Finish with one Proceed, recording Skipped when nothing is ticked`, `wrap-up-menu.test.tsx::changes nothing on Escape or Cancel`, `::archives only the checked sessions, all checked at first, and holds Archive with none checked`, `::lists each file Archive moves, from where to where, before the confirm`, `::opens Finish with the Default destination preselected and the originals' fate, and archives there`, `project-page.test.tsx::reads durable file progress while Closing and offers Stop`, `::refreshes project reads when durable archive status settles`, `wrap_up.rs::a_stopped_close_resumes_to_archived_with_its_kept_view_repointed`, `::close_status_reads_durable_archive_progress_before_and_after_restart`. |: |
| PRJ-AC-32 | Partial | Mixed time and frame goals work (`goal_met_uses_in_project_only`, `goal-fields.test.ts`), no test creates an untemplated Project with Ha 10h and OIII 120 frames end to end. | astro_plan-985as |
| PRJ-AC-33 | Missing | No deadline, season window or nights left anywhere (model, catalog, IPC, UI). | astro_plan-um5dg, astro_plan-zxnxo, astro-plan-wre19.28 |
| PRJ-AC-34 | Partial | goals show live figures, not those frozen at Close (see FR-25), menu content for Closed/Archived untested. Same files as FR-25. No schema/IPC change. | astro_plan-jkoyh, astro_plan-f6tfv |
| PRJ-AC-35 | Withdrawn |: |: |
| PRJ-AC-36 | Withdrawn |: |: |
| PRJ-AC-37 | Withdrawn |: |: |
| PRJ-AC-38 | Partial | spec requires allowed with a View and sessions held, today refused when sessions are held on that subject. No test for the View case. Same fix as AC-25, no schema change expected (unverified). | astro_plan-rzfsk |
| PRJ-AC-39 | Partial | copy. The UI says "N sessions need calibration" rather than "Choose its flats first" (see FR-09). No UI test for the disabled → enabled transition on a calibration blocker. | astro_plan-10d2m |
| PRJ-AC-40 | Built | `set_project_goals` (crates/persistence/library/src/projects.rs:138), `project-page.test.tsx::reads unmet, met, unmet as a goal goes 10 h, 9 h, 10 h, and the Project stays open (J22 S12)` |: |
| PRJ-AC-41 | Built | - Lib `tests/rig_versions.rs::a_remount_is_a_new_version_but_not_a_new_group` |: |
| PRJ-AC-42 | Built | `platevault-core/tests/project_inputs.rs::each_project_counts_its_own_sessions_and_the_target_counts_them_once` |: |
| PRJ-AC-43 | Built | Lib `tests/project_state.rs::duplicate_continues_a_closed_project_with_its_joined_target`. UI `project-page.test.tsx` "A locked Project". | astro_plan-985as |
| PRJ-AC-44 | Partial | the name field is not prefilled (starts as ""). There is no UI test of Split. See FR-27. | astro_plan-ilwo5 |
| PRJ-AC-45 | Built | - Core `tests/project_inputs.rs::sessions_group_by_rig_optics_and_framing_without_chaining` (10°/13°/18° ROTATANG and the 180° sky-angle case) |: |
| PRJ-AC-46 | Partial | the Project page has no panel map (`MosaicField` is catalogue-only). The 20 %-overlap offer is not shown. See FR-29. Not verified: the Apply sheet UI test for `PANEL_` folders (none found). | astro_plan-9aiv7, astro-plan-t4ws5 |
| PRJ-AC-47 | Built | - Core `tests/session_framing.rs::intake_splits_by_framing_and_rescans_keep_every_session_id` |: |
| PRJ-AC-48 | Built | - Core `tests/project_inputs.rs::group_folders_are_distinct_hyphenated_and_only_with_several_groups` (a lone "Panel 1" panel → `None`) |: |
| PRJ-AC-49 | Partial | no re-point flow/test, blocked when sessions are held on the old subject (FR-02 gap), `ProjectSubject` identity: swap keeps position? unverified. | astro_plan-rzfsk |
| PRJ-AC-50 | Partial | "subject from a goal template removed while it has no goals and added back returns with the template's goals" is not implemented (no template provenance, see FR-02 gap, needs schema change). | astro_plan-60tjw |
| PV-PRJ-SC-01 | Partial | Holds only when every Partial and Missing row here is closed and z8seb's final-UI acceptance passes. | astro-plan-z8seb, astro-plan-mol-bgw |
| PV-PRJ-SC-02 | Partial | Owned steps have requirements, independent acceptance evidence is the verify step's job. | astro-plan-mol-bgw |
| PV-PRJ-SC-03 | Built | `projects.rs::project_write_changes_no_file_quality_or_membership`, Apply and Wrap up go through review and custody (platevault-core apply, wrap_up) |: |
| PV-PRJ-SC-04 | Built | candidate fixture in `persistence/library/tests/projects.rs` (`suggested`), no suggestion joins without the user adding it |: |
| PV-PRJ-SC-05 | Partial | One backend test per Next rule, no sweep over every Next state and no projectNextStep table test. | astro_plan-985as |
| PV-PRJ-SC-06 | Partial | test only, add to `crates/platevault-core/tests/wrap_up.rs` with `ScopedTrash` (`bin(&world)`) asserting the bin holds only approved items. | astro_plan-985as |
| PV-PRJ-SC-07 | Partial | Grouping never mixes rigs, the 90 % coverage rule is not applied (FR-31). | astro_plan-rl2u1 |


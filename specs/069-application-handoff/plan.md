# Implementation plan: 069 application handoff

**Spec**: [`spec.md`](spec.md) · **Run**: `astro-plan-mol-pe6`, implement step `astro-plan-mol-917` · **Planned against**: `origin/main` at `8abab6cc1` (2026-12-11)

## Summary

Most of this feature is on main. The backend builds the View from the originals, verifies it and swaps it in; places links, copies and clones; writes patched copies with the full FITS and XISF alias table; detects applications; and re-verifies the View before Open. The UI has the Apply sheet, the View tab and Settings > Applications.

What is left is mostly UI completion, a few backend facts the UI needs, the Siril working sets, and acceptance tests for behaviour that is built but unproven.

| | Built | Partly built | Not built | Withdrawn |
|---|---:|---:|---:|---:|
| Functional requirements (21) | 2 | 13 | 1 | 5 |
| Acceptance scenarios (40) | 5 | 23 | 4 | 8 |

"Built" needs code and a test. Code with no test counts as partly built.

## How the work is split

- **Lane w2** owns `crates/`, the Tauri commands in `apps/desktop/src-tauri` and the generated bindings in `apps/desktop/src/bindings/library-index.ts`.
- **Lane w1** owns the UI in `apps/desktop-ui`.
- The bindings file and the locale dictionaries (`apps/desktop-ui/messages/*.json`) are generated or append-only. A task that changes the IPC surface regenerates the bindings on rebase; a UI task only adds message keys. Neither counts as file ownership below.
- Tasks that share a hand-edited file are chained. Tasks with disjoint files run in parallel.
- Every task starts with a test that fails on main. A task that adds tests for built behaviour (T08) instead proves each test fails when the guarded check is removed.
- Dependencies on the existing beads below are `blocks` edges in Beads. The bead graph, not [`tasks.graph.json`](tasks.graph.json), is the source of truth for order: the graph file was the input to the first create, and the review changes after it (T05 narrowed, T13 closed, T15 and T16 added, extra chains) were made in Beads.

Existing open beads that already cover a gap are linked, not refiled:

| Bead | Lane | Covers |
|---|---|---|
| `astro_plan-cyqxw` | w1 | [PR #2151](https://github.com/platevault/platevault/pull/2151), open. In Settings > Applications it lists detected applications with paths and a Retry on a read error. The name follows each pick until typed. Name and executable refusals sit under their fields. Each profile has a "Corrected values" row. It adds `CorrectionRoute` (`PatchedCopies` only) and `Profile.correction_route`; Apply reads the route, but the profiles table does not store it. Default View mode moves to Applications. This covers PREP-FR-01, PREP-FR-02, PREP-AC-23 and PREP-AC-40 in part. It edits `prepare.rs`, `profiles.rs`, `core/handoff.rs`, `applications-page.tsx`, `applications-page.test.tsx` and `ui/view-tab.test.tsx`. T04, T10 and T12 wait for it, rebase and keep only what it leaves open |
| `astro_plan-rsact` | w1 | [PR #2147](https://github.com/platevault/platevault/pull/2147), open. The View report labels corrected values, not patched copies, tested with one and three values (PREP-AC-39 wording) |
| `astro_plan-qztsw` | w2 | Siril working sets in `Processing/Siril/`; the link prerequisite in Copies mode (PREP-FR-07, PREP-FR-15 Siril part, PREP-FR-17, PREP-AC-03 Siril part, PREP-AC-08 Siril part, PREP-AC-37) |
| `astro_plan-3zacf` | w2 | New, owned and unrelated Project roots (PREP-FR-06, PREP-AC-02) |
| `astro_plan-45p0w` | w1 | The first-Apply input and Project layout review in the Apply sheet (PREP-FR-06/08 UI, PREP-AC-01, PREP-AC-02 UI, PREP-AC-09 UI, PREP-AC-13 UI) |
| `astro_plan-l3mt2` | w1 | Apply phases, clone outcomes and the last Open result on the View tab (PREP-FR-09 UI, PREP-FR-10 Choose application, PREP-AC-10 UI, PREP-AC-25 outcome) |
| `astro-plan-hb23b` | w1 | Final-frontend acceptance of the whole surface; it waits on every open UI task below |

## Requirement status

Code paths are relative to the repository root. `core` is `crates/platevault-core/src`, `ct` is `crates/platevault-core/tests`, `ui` is `apps/desktop-ui/src/features/projects`.

### Built

| Id | Code | Tests |
|---|---|---|
| PREP-FR-20 | `core/patched_copy.rs:72-181` (field and alias table, `FLENGTH` in metres, `EXPTIME` added only when neither card is present); `crates/metadata/fits/src/patch.rs`; `crates/metadata/xisf/src/patch.rs` | `core/patched_copy.rs:645-664`; `crates/metadata/fits/src/patch.rs:426,489,535,575,593`; `crates/metadata/xisf/src/patch.rs:270-331`; `ct/project_apply.rs:1255-1309,1675-1785,1853-1879` |
| PREP-FR-21 | Evidence record. The aliases it cites are written by `core/patched_copy.rs:104-136` | `crates/metadata/fits/src/patch.rs:426`; `ct/project_apply.rs:1255-1309` |
| PREP-AC-12 | `core/apply/files.rs:230-262`; swap `core/apply.rs:1897-1951` | `ct/project_apply.rs:326,1064-1089`; `ct/apply_noreplace.rs:32` |
| PREP-AC-15 | `core/handoff.rs:238-250,775-786`; `ui/view-tab.tsx:252-257` | `ct/view_open.rs:144`; `ui/view-tab.test.tsx:143-160` |
| PREP-AC-31 | `core/apply/plan.rs:374` | `core/apply/plan.rs:789-815` |
| PREP-AC-35 | `core/apply/plan.rs:400` | `core/apply/plan.rs:817-836` |
| PREP-AC-36 | `core/layout.rs:192-240` | `ct/project_apply.rs:166-175`; `ct/view_layout.rs:74` |

### Partly built and not built

Each row names what is on main, the gap in the spec's words, and the task that closes it.

| Id | On main | Gap | Task |
|---|---|---|---|
| PREP-FR-01 | Detection `core/handoff.rs:869-969` (tests `:1041-1124`), IPC `prepare_profile_detect` (`apps/desktop/src-tauri/src/commands/profiles.rs:112`); Add application… with the native picker and arguments (`apps/desktop-ui/src/features/settings/applications-page.tsx:91-168`); the View dropdown lists configured profiles (`ui/view-tab.tsx:297-301`) | "PlateVault detects installed applications": the UI never calls `prepareProfileDetect`. "Unsupported configuration is named": capability is only `CapabilityEvidence{input_behavior, proofs}` (`crates/platevault-model/src/prepare.rs:98-104`) | T04, T10 |
| PREP-FR-02 | Duplicate name and executable refusal (`crates/persistence/library/src/profiles.rs:142-175`, tests `ct/view_open.rs:309,674`); no input-write field in the dialog | "the name follows the chosen application until the user types one" (the picker sets only the executable, `applications-page.tsx:133`); the executable refusal has no field mapping (`PROFILE_PATHS`, `:121`); "An application's details row names how its profile receives corrected values" has no model field. "Input-write behaviour … is named only where it refuses a mode": the View summary always shows it (`ui/view-settings.tsx:85-87`). A detected application has no arguments or profile id (`crates/platevault-model/src/prepare.rs:266-275`), so it cannot be selected in the View until saved as a profile | T04, T10, T12 |
| PREP-FR-03 | Sheet lists corrected values and names the route (`ui/apply-sheet.tsx:323,428-446`); only copies are patched, beside the links in Symlinks mode (`ct/project_apply.rs:1255-1309,1886-1925`) | "a correction recorded on a held session after the last Apply reaches the open Project as a pending change labelled with its source": `PendingChange` (`crates/platevault-model/src/project_inputs.rs:620-704`) has no correction variant. "the footprint reads 'N linked · N frames copied · X GB'": `ViewFootprint` (`crates/platevault-model/src/project_apply.rs:496-504`) has no linked count, and `view_footprint_linked` is unused. The route "through the application's supported configuration" is not modelled | T03, T04, T06, T11 |
| PREP-FR-04 | Symlinks and Copies, clones, no hard links (`core/apply.rs:764-858`, `core/apply/files.rs:296-321`; tests `ct/project_apply.rs:39,82,1961`); peak and free space (`ui/apply-sheet.tsx:469-491`); the default mode setting (`crates/platevault-model/src/workflow_settings.rs:415`, IPC test `apps/desktop/src-tauri/tests/library_commands.rs:870-889`, control `apps/desktop-ui/src/features/settings/matching-page.tsx:225-230`) | "with the default in Settings": `insert_project` (`crates/persistence/library/src/projects.rs:412-418`) ignores the setting, so every Project starts with the column default. "The Apply sheet shows each mode's semantics, limits and storage": the sheet shows the mode name only (`ui/apply-sheet.tsx:322`) | T05, T11 |
| PREP-FR-06 | Build and swap (`core/apply.rs:1759-1951`); occupied folder, offline originals, unavailable parent, leftovers and readiness blockers (`core/apply.rs:912-1229`) | `prepare_tree` (`core/apply.rs:1294-1314`) creates only the Project folder, not "`Processing/<Tool>/` … and `Output/`"; new and owned roots are not told apart (`astro_plan-3zacf`) | T02, `astro_plan-3zacf`, `astro_plan-45p0w` |
| PREP-FR-07 | The launch hands the tool the View, never the Project folder (`core/handoff.rs:35-41,95`) | "Tools work only in `Processing/<Tool>/`": nothing creates that folder, and the launcher sets the working directory to `View/` (`apps/desktop/src-tauri/src/commands/profiles.rs:123`) | T02, `astro_plan-qztsw` |
| PREP-FR-08 | `ApplyPreview` (`crates/platevault-model/src/project_apply.rs:263-301`); sheet key-value list (`ui/apply-sheet.tsx:320-330`) | No "application", "excluded count", "calibration of each group and night", "operation count", and no "subset that cannot use the mode … listed with paths and footprint" | T03, `astro_plan-45p0w` |
| PREP-FR-09 | Snapshot, prove and pre-swap gate (`core/apply/files.rs:171-361`); tests `ct/apply_final_gate.rs:92,212,219,246`, `ct/project_apply.rs:1093,1187` | "Running and progress": `ApplyProgress` has a phase only (`crates/platevault-model/src/project_apply.rs:462-468`) | T03, `astro_plan-l3mt2` |
| PREP-FR-10 | Open, Reveal, re-verify and drift (`core/handoff.rs:162-328`; tests `ct/view_open.rs:123-292`, `ct/wrap_up.rs:1433`); UI `ui/view-tab.tsx:211-258` | "the View reads unverified until those bytes return": drift is computed per Open and not kept. "Apply details" and "Choose application" on a missing executable are missing from the UI; the Open menu has only Open and Reveal (`ui/view-tab.tsx:211-228`) | T07, T12, `astro_plan-l3mt2` |
| PREP-FR-15 | Registry read (`apps/desktop/src-tauri/src/commands/library_dialogs.rs:70-113`); refusal (`core/apply.rs:703-712,1054`); notice (`ui/apply-sheet.tsx:185-257`) | Siril in Copies mode is not refused (`core/apply.rs:945-949` probes only in Symlinks mode; `astro_plan-qztsw`). The copy differs: the spec reads "Can't apply · symlinks need Windows Developer Mode ▸" and "Use copies for this Project" | `astro_plan-qztsw`, T11 |
| PREP-FR-16 | Night, group, filter, gain and offset folders (`core/apply/plan.rs:209-277`, `core/layout.rs:113-129`) | "for darks then the exposure, such as `Darks/GAIN_120_300s/`": `calibration_folder` (`core/apply/plan.rs:240-243`) has no exposure part, and `ct/project_apply.rs:106-107` asserts the wrong `Darks/GAIN_100/` | T01, T14 |
| PREP-FR-17 | Not built: no Siril set builder in `crates/` | "`Processing/Siril/<set>/` holds Siril's standard `lights/`, `flats/`, `darks/` and `biases/` as symlinks into View". The tool notes are not planned (see below) | `astro_plan-qztsw` |
| PREP-FR-18 | Wait for a held file (`core/apply/files.rs:1164-1216`; tests `ct/apply_wait.rs:28,69`, run only with `--features test-pacing`) | The UI reads "Waiting since {time} for a tool to release a file in {path}", not "Waiting for a tool to release a file in View". Naming the holding app through Windows Restart Manager is not built; `ApplyWait` carries only the path and time | T12, T09, T16 |
| PREP-FR-19 | One operation per Project (`crates/persistence/library/src/project_operations.rs:1-50`, `core/apply.rs:907-910`; tests `ct/project_apply.rs:1109-1128`) | No test refuses an Apply racing an Apply or an Archive; no UI test for `operation_running` (`ui/apply-words.ts:35-36`) | T08, T12 |
| PREP-AC-06 | Two corrected values listed with session, field, header and corrected value; only copies change (`ct/project_apply.rs:1255-1337,1886-1925`; `ui/apply-sheet.corrected.test.tsx:61-101`) | The tests correct the object and rig, not "two held sessions whose filter the user corrected" | T08 |
| PREP-AC-32 | Backend `core/apply/plan.rs:209-277`, test `:766-786` | The UI test renders a prebuilt fixture tree (`apps/desktop-ui/src/components/domain/view-folder-tree.test.tsx:13-30`), not the Apply sheet's `folderTree()` output | T14 |
| PREP-AC-33 | Backend `core/apply/plan.rs:205`, tests `:789-836` | Same UI gap as PREP-AC-32 | T14 |
| PREP-AC-34 | `core/apply/plan.rs:435`; Copies case `ct/project_apply.rs:82-125` | "In Symlinks mode each folder links to it" is untested | T08 |
| PREP-AC-01 | "Linked · 0 B" (`ct/project_apply.rs:39-44`, `ui/apply-sheet.tsx:487-488`) | "shows Work/Processing/NGC 7000 HOO/ with `View/`, `Processing/Siril/` and `Output/`" and "the mode and its limits" | T02, T03, `astro_plan-45p0w` |
| PREP-AC-02 | `ProjectFolderOccupied` (`core/apply.rs:1137-1152`), no test | "Apply asks for another name or location" | `astro_plan-3zacf`, `astro_plan-45p0w` |
| PREP-AC-03 | `LinksUnsupported` (`core/apply.rs:713-720,1055`; test `:2605`) | "only Copies is offered, with its footprint": the UI offers no Copies action for this refusal. Siril part: `astro_plan-qztsw` | T11, `astro_plan-qztsw` |
| PREP-AC-05 | Failed Apply names the count (`core/apply.rs:1768-1773`; tests `ct/project_apply.rs:1187,2056`) | "Apply fails with the 3 blocked inputs named. `View (building)/` is kept for Retry": Apply stops at the first placement error (`core/apply.rs:1830-1832`), and a snapshot failure comes before `View (building)/` exists (`:1767-1780`) | T15, T12 |
| PREP-AC-07 | Not built | "the unsupported capability is named" on the Apply sheet | T03, T04, T11 |
| PREP-AC-08 | `core/apply.rs:709-711,1054`; `ui/apply-sheet.tsx:215-257`; tests `ui/view-tab.test.tsx:364,396,408` | Exact copy and actions; Siril in Copies (`astro_plan-qztsw`) | T11, `astro_plan-qztsw` |
| PREP-AC-09 | `ProcessingLocationUnavailable` (`core/apply.rs:1026-1043`); a missing parent is asserted beside other blockers (`ct/project_apply.rs:2015-2029`) | No test that the location is never substituted; "another location must be chosen explicitly" in the UI | T08, `astro_plan-45p0w` |
| PREP-AC-10 | `core/handoff.rs:145`; tests `ct/view_open.rs:255,292,717` | "Choose application or Reveal View is offered" on the refusal | `astro_plan-l3mt2` |
| PREP-AC-11 | `core/apply.rs:1068-1080`; test `ct/project_apply.rs:1539`; words `ui/apply-words.ts:47-48` | No UI test renders the `input_write_risk` blocker with its Copies offer | T11 |
| PREP-AC-13 | `CalibrationUnsettled` (`core/apply.rs:920-925`) | No preview test for it, and no proof that "quality decisions are not changed" | T08, `astro_plan-45p0w` |
| PREP-AC-14 | Pre-swap source check (`core/apply/files.rs:333-337`) | No test changes a source "after its snapshot is hashed and before the swap, with size and mtime preserved" (`ct/project_apply.rs:1193` changes it before). The check runs at `core/apply.rs:1842`, before the wait for a held file (`:1989`), so a rewrite during the wait is not caught. Retry after the bytes return is untested | T15 |
| PREP-AC-23 | Detection (`core/handoff.rs:869-900`; tests `:1041,1063,1081`) | "PixInsight and Siril are listed as detected with their paths" | T10 |
| PREP-AC-24 | `ui/view-tab.tsx:297-301`; test `ui/view-tab.test.tsx:169` | No test that the dropdown lists "exactly those two" | T12 |
| PREP-AC-25 | Clones (`core/apply.rs:841-858`; tests `ct/project_apply.rs:1961`, `core/apply.rs:2663`) | No UI test for "18 frames copied · 3.4 GB (cloned)" | T11, `astro_plan-l3mt2` |
| PREP-AC-26 | `core/apply/files.rs:1164-1216`; tests `ct/apply_wait.rs:28` | Copy differs (see PREP-FR-18) | T12 |
| PREP-AC-28 | Refusal names the operation (`ui/apply-words.ts:35-36`); Wrap up has its own refusal (`crates/persistence/library/src/project_wrap_up.rs:169-176`) | The test seeds a copy-to-Output operation, not "Wrap up or another Apply" against a running Apply; no UI test | T08, T12 |
| PREP-AC-37 | Not built | Siril sets | `astro_plan-qztsw` |
| PREP-AC-40 | Duplicate refusals (`crates/persistence/library/src/profiles.rs:142-175`; tests `ct/view_open.rs:309,674`) | The name does not follow each choice, the executable refusal is not under its field, and no details row names the corrections route (paraphrased; see the spec line) | T04, T10 |
| PREP-AC-38 | Lights and flats carry `GAIN_` (`ct/project_apply.rs:97-104`) | "`Darks/GAIN_100_300s/` and `Darks/GAIN_0_300s/`"; the WBPP GAIN note is not planned | T01, T14 |
| PREP-AC-39 | `ct/project_apply.rs:1265-1325,1853-1879`; sheet `ui/apply-sheet.corrected.test.tsx:64-101` | "Apply reports 'N corrected values written to patched copies'": the View report uses `view_corrections_patched`, "{n} patched copies" (`apps/desktop-ui/messages/en-GB.json:6841-6842`, `ui/view-tab.tsx:191`). [PR #2147](https://github.com/platevault/platevault/pull/2147) (`astro_plan-rsact`) changes that wording and tests one and three values; T12 adds only the linked count | `astro_plan-rsact`, T12 |
| PREP-AC-27 | Pending mode switch (`ct/home.rs:287-291`); Copies build and swap (`core/apply.rs:812-813`, `ct/project_apply.rs:136,1064`); peak space (`ui/apply-sheet.tsx:476-483`, test `ui/apply-sheet.space.test.tsx:29,66,72`) | Space clause partial. The spec reads "space for two full Views" (line 57) and "the installed and the new View together" (line 83). The second governs: the peak is the bytes of the installed View plus the new View, and links count 0 B (`ViewFootprint::of`, `crates/platevault-model/src/project_apply.rs:509`). So an all-link View switched to a 6 GB Copies View needs 6 GB, not 12 GB. The cited test starts from a 5 GB installed View, so the all-link switch is untested | T11 |
| PREP-AC-29, PREP-AC-30 | Not built | Tool notes on the Apply sheet | Not planned (below) |

## Not planned

- **Tool notes** (PREP-FR-17's WBPP, APP, DSS and SASpro notes; PREP-AC-29; PREP-AC-30; the WBPP GAIN note in PREP-AC-38). The spec marks them provisional. The owner's copy rule (`astro-plan-4g1b5`, #2030) removed the View layout note, `docs/design/copy.md:13` bans layout-explaining notes, and `astro_plan-0k68e` was closed as superseded: "Reopen only if the owner asks for fact rows". They wait on that owner decision, which this PR asks for. Until it is made, PREP-AC-29, PREP-AC-30 and the note part of PREP-AC-38 stay open, and the verify step cannot pass them.
- **A configuration route for corrections** (PREP-FR-03). No profile has evidence that it reads corrected values through its configuration. T04 adds the route field so the details row can name it, and every profile reports "As patched copies" until such evidence is recorded.
- **Withdrawn ids**: PREP-FR-05, PREP-FR-11 to PREP-FR-14, PREP-AC-04 and PREP-AC-16 to PREP-AC-22.

## Gap approach

### Open PRs that come first

[PR #2151](https://github.com/platevault/platevault/pull/2151) (`astro_plan-cyqxw`) already covers part of PREP-FR-01, PREP-FR-02, PREP-AC-23 and PREP-AC-40 (see the table above). T04, T10 and T12 block on it in Beads. Each rebases on it and keeps only the unmet tests. Its failing-first test must fail on the rebased main.

### Backend (lane w2)

- **T01 · Dark and bias exposure part** (PREP-FR-16, PREP-AC-38). Add the exposure to dark folder names in `calibration_folder`, so a mixed-gain Project gets `Darks/GAIN_100_300s/`; bias stays `Bias/GAIN_100/`. Fix the assertion at `ct/project_apply.rs:106-107`. Files: `core/apply/plan.rs`, `ct/project_apply.rs`. After `astro_plan-qztsw`, which also edits `plan.rs`.
- **T02 · Project layout on disk and in the preview** (PREP-FR-06, PREP-FR-07, PREP-AC-01). Apply creates `Processing/<Tool>/` for the chosen application and `Output/`, never inside `View/`. The preview lists the Project layout, each folder marked new or present. Open starts the View tool with its working directory in `Processing/<Tool>/`, creating the folder for a Project applied before this change; the input argument still names the verified View. The calibration process launch (`apps/desktop/src-tauri/src/commands/calibration_process.rs:22-28`) keeps its working directory. Reuse `layout::PROCESSING_FOLDER` and `OUTPUT_FOLDER` (`core/layout.rs:34-37`) and `project_output.rs`'s path resolution. Files: `core/apply.rs` (`prepare_tree`, preview), `core/layout.rs`, `core/handoff.rs`, `crates/platevault-model/src/project_apply.rs`, `apps/desktop/src-tauri/src/commands/profiles.rs`, `ct/project_apply.rs`, `ct/view_open.rs`. After `astro_plan-3zacf`, T01 and T07.
- **T03 · Review facts, progress and the linked count** (PREP-FR-03, PREP-FR-08, PREP-FR-09, PREP-AC-07). Add to `ApplyPreview`: the application, the excluded count, the calibration of each group and night, the operation count, the subset that cannot use the mode with paths and footprint, free space and a read-only footprint for the other mode, so the sheet can offer Copies with its footprint, and an unsupported capability read from T04. An unsupported capability blocks Apply only when the chosen mode or corrections route needs it; otherwise it is a named warning, and a generic profile keeps a valid Copies route. Add a linked count to `ViewFootprint` and placed and total item counts to `ApplyProgress`, carried through the View status. Files: `core/apply.rs`, `crates/platevault-model/src/project_apply.rs`, `crates/persistence/library/src/project_view.rs`, `ct/project_apply.rs`. After T02 and T04.
- **T04 · Profile corrections route and unsupported configuration** (PREP-FR-01, PREP-FR-02, PREP-FR-03, PREP-AC-40). Give the profile capability a corrections route (`PatchedCopies` or `Configuration`, default `PatchedCopies`) and a list of unsupported capabilities, stored with the profile's `CapabilityEvidence` (`crates/persistence/library/src/profiles.rs:210-229`) and returned by `prepare_profiles`. Detection records each detected application as a profile, idempotently and without duplicating one with the same executable and arguments, so the View dropdown lists "the detected and added applications". Files: `crates/platevault-model/src/prepare.rs`, `crates/persistence/library/src/profiles.rs`, `apps/desktop/src-tauri/src/commands/profiles.rs`, `core/handoff.rs`. #2151 already adds the `CorrectionRoute` enum with `PatchedCopies` and `Profile.correction_route`; T04 adds the `Configuration` variant, stores the route and the unsupported capabilities, and records detections as profiles. After `astro_plan-cyqxw` (#2151, same files).
- **T05 · A new Project takes the default View mode** (PREP-FR-04). The setting, its IPC and the Settings control exist (see PREP-FR-04). Make `insert_project` (`crates/persistence/library/src/projects.rs:412-418`) write `WorkflowSettings.view_mode` instead of relying on the column default. Files: `crates/persistence/library/src/projects.rs`, `crates/persistence/library/tests/projects.rs`.
- **T06 · A correction after the last Apply is a pending change** (PREP-FR-03). A correction recorded on a held session after the last Apply appears as a `PendingChange` labelled with its session and field; a re-split session waits for Ready. Reuse `pending_changes` (`crates/persistence/library/src/project_inputs.rs:1354`). Files: `crates/platevault-model/src/project_inputs.rs`, `crates/persistence/library/src/project_inputs.rs`.
- **T07 · The View stays unverified after drift** (PREP-FR-10). Record Open's drift result on the View and expose it in the View status until the bytes return or Apply replaces the View. Add a latest-report read by Project, so Apply details works after the report is closed (today the status read needs an operation id, `ui/apply-run.ts:87,135-137`). Files: `core/handoff.rs`, `crates/platevault-model/src/project_view.rs`, `crates/persistence/library/src/project_view.rs`, `apps/desktop/src-tauri/src/commands/profiles.rs`, `ct/view_open.rs`. After T04, which also edits `commands/profiles.rs`, and `astro_plan-qztsw`.
- **T08 · Acceptance tests for built behaviour** (PREP-AC-06, PREP-AC-09, PREP-AC-13, PREP-AC-28, PREP-AC-34, PREP-FR-19). One new test file covering: filter corrections on two sessions, a missing stored parent that is never substituted, an unsettled calibration, a flat set linked from two night folders in Symlinks mode, a second Apply and starting Wrap up while a real Apply holds the reservation, and an Archive during an Apply. Files: `ct/apply_acceptance_069.rs` (new).
- **T15 · Name every blocked input, keep the build and re-verify after a wait** (PREP-AC-05, PREP-AC-14, PREP-FR-09). Record every placement failure instead of stopping at the first, with a three-unreadable-input regression test; keep `View (building)/` for Retry when inputs fail; re-verify the sources and the build after waiting for a held file and restore the old View on drift, tested with a same-size, same-mtime rewrite during the wait; Retry places an item only when its source matches a fresh snapshot. Files: `core/apply.rs`, `core/apply/files.rs`, `ct/apply_wait.rs`, `ct/project_apply.rs`; tests run with `--features test-pacing`. After T03.
- **T09 · Name the holding application on Windows** (PREP-FR-18, provisional). Use the Windows Restart Manager to name the tool holding a View file and carry the name in `ApplyWait` and the View status, recorded where the wait starts (`core/apply.rs:1977-1987`). Windows test output is required evidence (`ct/apply_wait.rs` does not run on Windows today). Files: `core/apply.rs`, `core/apply/files.rs`, `crates/platevault-model/src/project_apply.rs`, `crates/persistence/library/src/project_view.rs`. Windows only; lowest priority. After T15.

### UI (lane w1)

- **T10 · Settings > Applications** (PREP-FR-01, PREP-FR-02, PREP-AC-23, PREP-AC-40). #2151 already lists detected applications from `prepareProfileDetect` with their paths, lets the name follow each pick until typed, shows the executable refusal under its field and shows the "Corrected values" row. T10 adds what is left: each detected application recorded as a profile by T04 has its own arguments field and is listed in the View dropdown with no separate Add step. Files: `apps/desktop-ui/src/features/settings/applications-page.tsx`, `applications-page.test.tsx` (created by #2151). After `astro_plan-cyqxw` and T04.
- **T11 · Apply sheet refusals, modes and footprint** (PREP-FR-03, PREP-FR-04, PREP-FR-15, PREP-AC-03, PREP-AC-07, PREP-AC-08, PREP-AC-11, PREP-AC-25, PREP-AC-27). The Developer Mode refusal reads "Can't apply · symlinks need Windows Developer Mode ▸" with Open Windows settings, Check again and Use copies for this Project; `links_unsupported` and `input_write_risk` offer Copies with its footprint, and for Siril ask for another processing location; the mode-incompatible subset is listed with paths and footprint; the unsupported capability is named; each mode's semantics, limits and storage, and free space in both modes, are shown; the Symlinks footprint reads "N linked · N frames copied · X GB"; a correction pending change has its row; a test switches an all-link View to a 6 GB Copies View and expects a 6 GB peak and the space refusal only below 6 GB free (PREP-AC-27). Files: `ui/apply-sheet.tsx`, `ui/apply-words.ts`, a new `ui/apply-sheet.refusals.test.tsx`. After `astro_plan-45p0w` (same files), T03 and T06.
- **T12 · View tab report and state** (PREP-FR-10, PREP-FR-18, PREP-FR-19, PREP-AC-05, PREP-AC-24, PREP-AC-26, PREP-AC-28, PREP-AC-39). Show the unverified View; add Apply details; show input-write behaviour only where it refuses a mode; list every blocked input in a Failed report with Retry; the report shows the linked count (its corrected-values wording comes from #2147, not retested here); the wait reads "Waiting for a tool to release a file in View", still inline in `view-tab.tsx`; tests for the failure list, the exact dropdown and `operation_running`. Files: `ui/view-tab.tsx`, `ui/view-tab.test.tsx`, `ui/view-settings.tsx`, `ui/apply-run.ts`. After `astro_plan-cyqxw` (#2151 edits `view-tab.test.tsx`), `astro_plan-rsact` (#2147), `astro_plan-l3mt2` (same files), T03, T07 and T15.
- **T13** was planned as a default-mode control and closed: the control exists (`apps/desktop-ui/src/features/settings/matching-page.tsx:225-230`).
- **T14 · Apply sheet folder tree tests** (PREP-AC-32, PREP-AC-33, PREP-AC-38). Test the sheet's `folderTree()` from previews: two groups and two cameras, one group, mixed gain and uniform gain. Correct the fixture's dark names. Files: `apps/desktop-ui/src/app/catalogue/fixtures/view-tree.ts`, `apps/desktop-ui/src/components/domain/view-folder-tree.test.tsx`, `ui/apply-sheet.tree.test.tsx` (new). After T01.
- **T16 · Name the holding application in the wait** (PREP-FR-18, provisional). Render T09's holder name. T16 creates `ui/view-wait.tsx` and its test, moves T12's wait line into it and imports it in `ui/view-tab.tsx`. T16 owns both new files; its `view-tab.tsx` edit comes after T12's. After T09 and T12.

## Order

```text
astro_plan-qztsw -> T01 -> T14
astro_plan-qztsw -> astro_plan-3zacf -> T02 -> T03 -> astro_plan-45p0w -> T11
T01 -> T02                      (ct/project_apply.rs)
astro_plan-qztsw -> T07 -> T02  (core/handoff.rs, commands/profiles.rs, ct/view_open.rs)
astro_plan-qztsw -> T04 (core/handoff.rs);  T04 -> T03;  T04 -> T07;  T04 -> T10
astro_plan-cyqxw -> T04, T10, T12  (PR #2151: prepare.rs, profiles.rs, handoff.rs, applications-page*, view-tab.test.tsx)
astro_plan-rsact -> T12  (PR #2147: corrected-values wording)
T03 -> T15 -> T09 -> T16        (core/apply.rs, core/apply/files.rs, project_view.rs)
T03, T07, T15, astro_plan-l3mt2 -> T12 -> T16
T06 -> T11
T05, T08: no dependencies
astro-plan-hb23b waits on T10, T11, T12, T14 and T16
```

## Task beads

All sit under `astro-plan-mol-917`, with `spec_id` `069-application-handoff` and the labels `spec:069`, `lane-w1` or `lane-w2`, and `ui` or `backend`. The graph input is [`tasks.graph.json`](tasks.graph.json); Beads holds the state from here on.

| Task | Bead | Lane |
|---|---|---|
| T01 | `astro_plan-o37sr` | w2 |
| T02 | `astro_plan-ava2k` | w2 |
| T03 | `astro_plan-0qpxn` | w2 |
| T04 | `astro_plan-6qps6` | w2 |
| T05 | `astro_plan-acb8n` | w2 |
| T06 | `astro_plan-40sjh` | w2 |
| T07 | `astro_plan-0f0ta` | w2 |
| T08 | `astro_plan-q9jg6` | w2 |
| T09 | `astro_plan-b5497` | w2 |
| T10 | `astro_plan-kjtig` | w1 |
| T11 | `astro_plan-6fnpk` | w1 |
| T12 | `astro_plan-4prrh` | w1 |
| T13 | `astro_plan-smr9d` (closed, not needed) | w1 |
| T14 | `astro_plan-b9sdv` | w1 |
| T15 | `astro_plan-999sm` | w2 |
| T16 | `astro_plan-j183g` | w1 |

## Data and IPC changes

All are additive fields on existing commands; no new command is needed.

| Type | File | Change | Task |
|---|---|---|---|
| `ApplyPreview` | `crates/platevault-model/src/project_apply.rs` | Project layout folders, application, excluded count, calibration per group and night, operation count, mode-incompatible subset, `UnsupportedCapability` blocker | T02, T03 |
| `ViewFootprint` | same | `linked` count | T03 |
| `ApplyProgress` | same | placed and total counts | T03 |
| Profile capability | `crates/platevault-model/src/prepare.rs` | corrections route, unsupported capabilities | T04 |
| `PendingChange` | `crates/platevault-model/src/project_inputs.rs` | corrected value after the last Apply | T06 |
| View status | `crates/platevault-model/src/project_view.rs` | unverified entries since the last Open | T07 |
| `ApplyWait` | `crates/platevault-model/src/project_apply.rs` | holding application (Windows) | T09 |

## Verification

Each task's own test fails on main first. When the tasks close, the run's `verify` step (`astro-plan-mol-v5v`) runs `cargo test -p platevault-core --features test-pacing` (the wait tests need the feature), `cargo test -p persistence_library` and the Tauri command tests, with Windows test output for T09, the desktop-ui tests and typecheck, and `astro-plan-hb23b` walks J23 and J24 in the real app. The walk does not replace the acceptance scenarios: each open PREP-AC id must have its test, or the owner's scope decision for the tool notes.

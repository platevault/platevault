# Implementation plan: 067 Frame pixel review and measurements

**Spec**: [spec.md](spec.md) · **Run**: `astro-plan-mol-u5k` (speckit-basic) · **Implement step**: `astro-plan-mol-66p`
**Basis**: `origin/main` at `8abab6cc1` (2026-12-11). Static reading of the code and tests, not a run of the product.
**Replaces**: the first plan (`9eef3e27`, branch `067-frame-review-plan`) never reached `main`. Its tasks T001 to T012 are beads under the implement step; T001 to T010 are closed.

This plan re-baselines spec 067 against what is on `main`. Requirements that are built are marked done with code and test pointers and are not planned again. Only the gaps get tasks. Task state lives in beads under `astro-plan-mol-66p`, not in this file.

## Lanes and file ownership

| Lane | Owns | Label |
| --- | --- | --- |
| w1 | UI in `apps/desktop-ui` | `lane-w1`, `ui` |
| w2 | `crates/`, IPC commands in `apps/desktop/src-tauri`, generated bindings | `lane-w2`, `backend` |

Shared UI files have one writer at a time: tasks that touch the same file are chained by a `blocks` edge, so no two ready beads edit the same file.

| Shared file | Writers, in landing order |
| --- | --- |
| `features/review/queries.ts`, `features/review/__fixtures__/review-host.ts` | `astro_plan-3pz4n` (PR #2126) → `astro_plan-wmu9r` (PR #2131) → `astro_plan-nq6p1` → `astro_plan-j36tt` (T013) |
| `features/review/review-workspace.tsx`, `columns.tsx` | `astro_plan-3pz4n` → `astro_plan-nq6p1` → `astro_plan-j36tt` |
| `features/library/session-intake.tsx` | `astro_plan-serlt` (PR #2124) → `astro_plan-ve8y4` (T014) |
| `crates/platevault-model/src/frame_review.rs`, `crates/platevault-core/src/frame_review/review_list.rs` | `astro_plan-e4fx1` (PR #2138) → `astro_plan-n2ikv` |
| `apps/desktop/src-tauri/src/commands/frame_review.rs` | `astro_plan-z420o` (PR #2142) → `astro_plan-n2ikv` |

The message catalogs (`apps/desktop-ui/messages/en-GB.json`, `pt-BR.json`) are split by key, not chained: about ten open PRs from other specs edit them too. Each bead adds only new keys under its own prefix (for example `review_plate_*`) and never edits or removes another bead's key; the later lander resolves an adjacent-line conflict at rebase.

## Status at the basis

Counts over the 18 FR ids (FR-17 is withdrawn) and 22 AC ids (AC-13 and AC-18 are withdrawn).

| | Built | Partly built | Not built | Withdrawn |
| --- | --- | --- | --- | --- |
| PIX-FR | 8 | 9 | 0 | 1 |
| PIX-AC | 13 | 7 | 0 | 2 |

"Partly built" means the backend and most of the surface exist, and a named gap remains below. No requirement is wholly unbuilt.

### Functional requirements

| ID | Spec line | State | Evidence on main | Gap and task |
| --- | --- | --- | --- | --- |
| PIX-FR-01 | spec.md:64 | Partly | Explicit Measure frames, current frame first, progress and Cancel: `features/review/review-workspace.tsx:243-275`; idle open: test `review-workspace.test.tsx:941`; cache by SHA-256 and Verifying: `features/review/columns.tsx:163`, `crates/persistence/library/tests/measurements.rs:305`; seam with a real View: open | "selected work first" covers only the current frame; earlier built-in values are not kept as history. `astro_plan-3pz4n`, `astro_plan-n2ikv`, `astro_plan-nq6p1`, `astro-plan-jztxh` |
| PIX-FR-02 | spec.md:65 | Built | Shared current frame across views and plots: `review-workspace.tsx:802`, `components/domain/session-plots.tsx:133`; header metadata and full path: `features/review/frame-inspector.tsx:23`; test `review-workspace.test.tsx:394`, `:688` | — |
| PIX-FR-03 | spec.md:66 | Partly | Zoom, pan, fullscreen, Compare, corner inspector: test `review-workspace.test.tsx:314`; linear histogram computed in `crates/platevault-pixels/src/display.rs:115` and carried in `PlaneSummary.histogram` (`crates/platevault-model/src/frame_review.rs:934`) | The plate does not render the histogram (`features/review/frame-plate.tsx:72-79`); thumbnails ignore the chosen stretch. `astro_plan-wmu9r`, `astro_plan-z420o`, `astro_plan-nq6p1` |
| PIX-FR-04 | spec.md:67 | Built | Measurement reads linear planes only: `crates/platevault-pixels/tests/display.rs`, `crates/platevault-pixels/tests/measure.rs` | — |
| PIX-FR-05 | spec.md:68 | Built | Stars overlay and star details, failed fit with no FWHM: `features/review/star-details.tsx`, `features/review/stars.ts`; tests `review-workspace.test.tsx:1164`, `:1197`; `crates/platevault-pixels/tests/measure.rs` | — |
| PIX-FR-06 | spec.md:69 | Partly | Source, method, basis and time notes: `columns.tsx:227-261`, test `review-workspace.test.tsx:1124`; imports read content unverified: `crates/platevault-core/src/frame_review.rs:594` | Disclosure does not separate current from earlier built-in bases. `astro_plan-n2ikv`, `astro_plan-nq6p1` |
| PIX-FR-07 | spec.md:70 | Built | SubframeSelector CSV parse and mapping review: `crates/platevault-core/tests/subframe_csv.rs`, `crates/platevault-core/tests/measurement_import.rs`; dialog `features/review/import-measurements.tsx`, test `import-measurements.test.tsx` | — |
| PIX-FR-08 | spec.md:71 | Built | Threshold only selects: `features/review/threshold.ts:2`; imports change no quality: `crates/platevault-core/tests/measurement_import.rs` | — |
| PIX-FR-09 | spec.md:72 | Partly | Invalid and masked samples, CFA plane kept: `crates/platevault-pixels/tests/decode.rs`, `display.rs`, `measure.rs` | Mask and invalid counts are not shown on the plate. `astro_plan-wmu9r` |
| PIX-FR-10 | spec.md:73 | Partly | Three heights with T and the toolbar, remembered drag height: `features/review/model.ts:15`, `features/review/prefs.ts:20`, `review-workspace.tsx:798`; tests `review-workspace.test.tsx:176`, `:191`, `:203`; table windowing `components/app/data-table.tsx:631` | The preview shows no histogram (`features/review/frame-plate.tsx:72-79`). `astro_plan-wmu9r` (PR #2131) |
| PIX-FR-11 | spec.md:74 | Built | One list in table, filmstrip and grid: `model.ts:1-7`; windowed strip and grid `components/domain/frame-thumbnails.tsx:213`; tests `review-workspace.test.tsx:252`, `:394`, `frame-thumbnails.test.tsx:39` | — |
| PIX-FR-12 | spec.md:75 | Partly | Cached thumbnails bound to SHA-256: `crates/platevault-core/src/frame_review/thumbnails.rs`, `crates/persistence/library/src/frame_thumbnails.rs`, `crates/platevault-core/tests/frame_display.rs`; pending state `review-workspace.tsx:159-169` | Thumbnails render Auto only (`thumbnails.rs:224,231`); list errors read as pending. `astro_plan-z420o` (PR #2142), `astro_plan-nq6p1` |
| PIX-FR-13 | spec.md:76-85 | Built | One key map for every view: `features/review/keys.ts:73`; tests `keys.test.ts`, `review-workspace.test.tsx:226-365`, `:887` (text fields keep their keys) | — |
| PIX-FR-14 | spec.md:86 | Built | P, X, U set library quality; ⌘A and threshold selections ask first: `review-workspace.tsx:207-224`; Mark rest usable asks and names the count: `:226-241`; tests `review-workspace.test.tsx:346`, `:709`, `:803`, `:862`; `crates/persistence/library/src/review_lists.rs:241` | — |
| PIX-FR-15 | spec.md:87 | Partly | Select by threshold dialog with Not measured named: `features/review/threshold-dialog.tsx`, `threshold.ts`; tests `threshold.test.ts`, `review-workspace.test.tsx:781` | A threshold cannot be started from a plot (`review-workspace.tsx:802-806` only moves the current frame). `astro_plan-3pz4n` (PR #2126) |
| PIX-FR-16 | spec.md:88 | Partly | Backend resolves `NameTemplate::FileName` and `Tokens` with left-out tokens: `crates/platevault-model/src/frame_review.rs:1511`, `crates/platevault-core/src/frame_review/review_list.rs:81,179`, command `apps/desktop/src-tauri/src/commands/frame_review.rs:352`; hideable and sortable columns: `columns.tsx:206-220`; full path in the inspector: `frame-inspector.tsx:23` | No preset chooser: the list is always read with the default template (`features/review/queries.ts:100`). The Name cell shows no full path on hover (`columns.tsx:202-204`). **New task T013** |
| PIX-FR-17 | spec.md:89 | Withdrawn | D-W78 | — |
| PIX-FR-18 | spec.md:90 | Partly | Review is the intake's Review step: `features/library/session-intake.tsx:162-172`; Trashed frames never listed: `crates/persistence/library/src/review_lists.rs:284`, `crates/platevault-core/tests/frame_review_intake.rs`; reopen and finish commands: `frame_review.rs:450`, `:468` | Finish review returns to the same session; Import ends on unfiltered Sessions; no Needs review filter. `astro_plan-serlt` (PR #2124), which blocks on `astro_plan-e4bby`. No UI calls `pix_reopen_review`. **New task T014** |

### Acceptance scenarios

| ID | State | Evidence or remaining task |
| --- | --- | --- |
| PIX-AC-01 | Partly | `crates/persistence/library/tests/measurements.rs`, `review-workspace.test.tsx:941-1107`; real View seam `astro-plan-jztxh` |
| PIX-AC-02 | Built | `crates/platevault-pixels/tests/display.rs` |
| PIX-AC-03 | Built | `crates/platevault-pixels/tests/measure.rs`, `review-workspace.test.tsx:1197` |
| PIX-AC-04 | Built | `crates/platevault-core/tests/measurement_import.rs`, `subframe_csv.rs`, `import-measurements.test.tsx` |
| PIX-AC-05 | Built | `crates/platevault-core/tests/measurement_import.rs`, `subframe_csv.rs` |
| PIX-AC-06 | Partly | `crates/platevault-core/tests/frame_review.rs:357`; VSEL filter seam `astro-plan-jztxh` |
| PIX-AC-07 | Built | `review-workspace.test.tsx:394`, `:688`, `:1124` |
| PIX-AC-08 | Partly | Backend `crates/platevault-pixels/tests/{decode,display,measure}.rs`; evidence on the plate `astro_plan-wmu9r` |
| PIX-AC-09 | Built | `crates/platevault-pixels/tests/{decode,display,measure}.rs` |
| PIX-AC-10 | Partly | Import history built; built-in history `astro_plan-n2ikv`, disclosure `astro_plan-nq6p1` |
| PIX-AC-11 | Built | `crates/platevault-core/tests/measurement_import.rs:411` |
| PIX-AC-12 | Built | `features/review/model.test.ts:71`, `review-workspace.test.tsx:284`; Project pending removals are 066's (VSEL-FR-15) |
| PIX-AC-13 | Withdrawn | D-W79 |
| PIX-AC-14 | Built | `threshold.test.ts:42`, `review-workspace.test.tsx:781` |
| PIX-AC-15 | Built | `model.test.ts:6`, `review-workspace.test.tsx:176`, `:226` |
| PIX-AC-16 | Partly | Views keep state `review-workspace.test.tsx:394`; cache `crates/platevault-core/tests/frame_display.rs`; stretch-aware thumbnails `astro_plan-z420o`, `astro_plan-nq6p1` |
| PIX-AC-17 | Partly | Columns hide and sort built; preset switch and path on hover **T013** |
| PIX-AC-18 | Withdrawn | D-W78 |
| PIX-AC-19 | Built | `crates/persistence/library/src/review_lists.rs:284`, `crates/platevault-core/tests/frame_review_intake.rs` |
| PIX-AC-20 | Built | `review-workspace.test.tsx:709-765` |
| PIX-AC-21 | Built | `review-workspace.test.tsx:346`, `:803`, `:862`, `:875` |
| PIX-AC-22 | Partly | Table and thumbnail windowing built (`data-table.tsx:631`, `frame-thumbnails.test.tsx:39`); the long-list check across table, filmstrip and grid is in the acceptance of `astro-plan-70po3` (T012) |

Success criteria: PV-PIX-SC-03 is covered by `crates/persistence/library/tests/measurements.rs` and `crates/platevault-core/tests/measurement_import.rs`. PV-PIX-SC-04 and PV-PIX-SC-05 are covered by the key and mark tests above. PV-PIX-SC-01, 02 and 06 are certified only by `astro-plan-70po3` and the run's verify step.

## Gap work

### Already filed, now linked to this plan

These beads came from the T3 gap audit (`fleet/shared/beads-run/platevault/w1-gap-T3.md`, basis `45ef61943`). They are not filed again.

| Bead | Lane | Covers | State |
| --- | --- | --- | --- |
| `astro_plan-wmu9r` T3-D | w1 | PIX-FR-03, 09, 10; AC-08 — histogram in the preview, mask evidence, tile failures on the plate | in progress, PR #2131; lands after 3pz4n |
| `astro_plan-3pz4n` T3-E1 | w1 | PIX-FR-15, 01 — threshold from a plot, selected frames first | in progress, PR #2126; lands first |
| `astro_plan-nq6p1` T3-E2 | w1 | PIX-FR-12, 06, 01; AC-10, 16 — thumbnail stretch, earlier bases, ChangedContent filter | open, waits on 3pz4n, wmu9r, z420o, n2ikv, e4fx1 |
| `astro_plan-serlt` T3-F | w1 | PIX-FR-18 — Finish review and Import continue through Needs review | in progress, PR #2124; waits on e4bby |
| `astro_plan-z420o` | w2 | PIX-FR-03, 12 — stretch-aware display thumbnails | in progress, PR #2142 |
| `astro_plan-n2ikv` | w2 | PIX-FR-01, 06; AC-10 — keep built-in measurements by content identity | open, waits on e4fx1, z420o (shared files) |
| `astro_plan-e4fx1` | w2 | PIX-FR-01 — ChangedContent as its own review filter | in progress, PR #2138 |
| `astro_plan-e4bby` | w2 | PIX-FR-18 via LIB-FR-17 — Needs review queue in the browse contract | open, spec 064 |
| `astro-plan-jztxh` T011 | w2 | PIX-AC-01, 06 — seam with a real 066 View | open |
| `astro-plan-70po3` T012 | w1 | Final frontend acceptance, J22, including the PIX-AC-22 long-list check in all three views; certifies no withdrawn behaviour (PIX-FR-17, AC-13, AC-18) | open, waits on every UI gap |

### T013 — Display-name presets and full path on hover (w1, ui)

Spec: "Frame names use a display template with presets, built from the naming tokens and resolved like a naming template … the default preset is the file name. The template changes display only and never renames files. … The full path shows on hover and in the inspector" (spec.md:88). PIX-AC-17 (spec.md:44).

- **Approach**: add a Name preset group to the Review Display menu. Presets are UI constants: File name (default, `{kind:"file_name"}`), and token templates built from the naming tokens the Naming settings page already offers (`features/settings/naming-page.tsx`). Pass the chosen `NameTemplate` to `pixSessionReviewList` (today `queries.ts:100` passes `null`). Remember the choice in `features/review/prefs.ts`. The Name cell shows the full path on hover (`display.path`).
- **Files**: `features/review/name-presets.ts` (new), `features/review/prefs.ts`, `features/review/queries.ts`, `features/review/columns.tsx`, `features/review/review-workspace.tsx`, tests.
- **Data and IPC**: none new. `pix_session_review_list` already takes `names: Option<NameTemplate>` (`commands/frame_review.rs:400`).
- **Test first**: in `review-workspace.test.tsx`, switching the preset re-reads the list with that template, every Name cell re-renders, and no rename command is sent; hovering a name exposes its full path.
- **Order**: after `astro_plan-nq6p1` (same files).

### T014 — Reopen review on a Ready session (w1, ui)

Spec: "Reopening review on a Ready session is always allowed: the marks it changes reach the open Projects that hold the session as pending changes labelled with their source, and never touch a Closed or Archived Project" (spec.md:90).

- **Approach**: a Ready session's intake shows Review as finished. Offer Reopen review there, which calls `pix_reopen_review` (`commands/frame_review.rs:468`) and then shows the Review step editable; Finish review closes it again. The pending changes in Projects are 066's (VSEL-FR-12); this task proves only that the marks are allowed and the session reads Needs review while frames are Unreviewed.
- **Files**: `features/library/session-intake.tsx`, `features/library/session-intake.test.tsx` (new or existing intake test).
- **Data and IPC**: none new; `pixReopenReview` is in the bindings.
- **Test first**: a Ready session's intake offers Reopen review; choosing it sends `pix_reopen_review` once, Review accepts a U mark, and Finish review is disabled while that frame is Unreviewed.
- **Order**: after `astro_plan-serlt` (same file).

## Order

```
w2:  astro_plan-e4fx1 ──┬──> astro_plan-n2ikv ──┐
     astro_plan-z420o ──┘                      │  (e4fx1, z420o, n2ikv all feed nq6p1)
w1:  astro_plan-3pz4n ──> astro_plan-wmu9r ────┴──> astro_plan-nq6p1 ──> T013 ──┐
     astro_plan-e4bby (w2) ──> astro_plan-serlt ──> T014 ──────────────────────┼──> astro-plan-70po3 (T012)
     astro-plan-jztxh (w2, independent)
```

`astro_plan-nq6p1` waits on `3pz4n`, `wmu9r`, `z420o`, `n2ikv` and `e4fx1`. `astro_plan-n2ikv` waits on `e4fx1` and `z420o`.

`astro-plan-70po3` waits on every UI gap bead. `astro-plan-jztxh` stays independent: it waits on 066's View draft, not on this UI work.

## Not planned

- Any change to measurement methods, decode or the catalog schema beyond `astro_plan-n2ikv`: built and fixture-qualified (T002 to T005, closed).
- Project pending changes for marks (VSEL-FR-12, VSEL-FR-15): spec 066.
- Needs review queue predicate (LIB-FR-17): spec 064, `astro_plan-e4bby`.
- Table and filmstrip windowing beyond what is built: `astro-plan-ocyuc.12`.

# Frontend requirement map, specs 063 to 072

Bead: astro_plan-jpak2.9, the deliverable of acceptance criterion 2 of astro-plan-ocyuc. It maps each requirement id in `specs/063-*` to `specs/072-*` (`spec.md`) to the desktop-ui code that cites it and the tests and journeys that cite it. Base: `origin/main` at `b68836ad9`.

## How the table was built

The table is generated, not hand-judged. A script took every `FR-nnn`, `<PREFIX>-FR-nn` and `SC-nn` id at the start of a line in those ten `spec.md` files (269 distinct ids), then searched these roots for the same id as a whole word:

- `apps/desktop-ui/src`, `apps/desktop-ui/e2e` and `apps/desktop-ui/scripts`
- `crates/e2e-tests`
- `docs/journeys`

A file counts as a validator when its name ends in `.test.ts(x)` or `.spec.ts`, or it sits under `apps/desktop-ui/e2e` or `crates/e2e-tests/tests`. Any other file under `apps/desktop-ui/src` counts as code. Journeys are the `docs/journeys/J<nn>-*` folders.

The surface route comes from the cited file's path, through a prefix table (for example `features/projects` gives `/projects` and `/projects/$projectId`). The routes themselves are in `apps/desktop-ui/src/routes.tsx` (`appPages`, `settingsPages`, `setupPages`, `importRoute`). A file under `components/` or `app/` is shown as a shared component or the app shell, because it is not tied to one route.

## Status values

| Status | Meaning |
| --- | --- |
| covered | Code and a test both cite the id. |
| VALIDATOR | Was GAP-V or UNCITED. The row names an existing test file that should validate it (jpak2.16). The file was matched by name and subject, then each row's test titles were checked against the spec line (jpak2.16 follow-up). Titles, not assertion bodies, were read. |
| TEST-NEEDED | Was GAP-V or UNCITED. The row names the test file to write or extend, because no existing file covers it (jpak2.16). |
| BACKEND-ONLY | Was GAP-V or UNCITED. The spec line describes behaviour below the UI. The row cites it and, where one exists, the Rust test that holds it (jpak2.16). |
| NOT-UI | Was GAP-V or UNCITED. The spec line says nothing is built or the item is a target for a benchmark, not UI behaviour (jpak2.16). |
| JOURNEY-ONLY | No code or test cites the id, a journey does. None are left: all 68 were classified in astro_plan-jpak2.16 (second part) as VALIDATOR, TEST-NEEDED, BACKEND-ONLY or NOT-UI. |
| WITHDRAWN | The requirement text, within its first 140 characters, contains the word "Withdrawn". |
| TOKEN-covered | Spec 063 only. See the limits. |

## Limits

- A citation proves the id appears in a file, not that the file implements or tests the requirement. One test file can cite an id in a comment only. The reviewer spot-check checks the cell against the file.
- Spec 063 ids are unprefixed (`FR-001`). Older specs use the same bare form, so a bare match in code or a test can belong to another spec. Every 063 row that has a citation is marked TOKEN-.
- The map does not decide which requirements are UI-bearing. The 68 JOURNEY-ONLY rows and the 71 GAP-V, TOKEN-GAP-V and UNCITED rows were read against their spec line in astro_plan-jpak2.16 and carry the statuses VALIDATOR, TEST-NEEDED, BACKEND-ONLY or NOT-UI, detailed in the last section.
- Only the first two files per cell are listed, and the surface column lists up to three routes.
- A journey id lists the journeys whose files contain the requirement id. Journey results are not read here.
- One row per distinct base id. Acceptance-criterion ids (`FR-044-AC-01`) and lettered ids (`FR-044a`, `FR-044b`, `FR-042a`) are not rows of their own: the first version of this map cut them down to the base id and listed 16 duplicate rows in spec 063 (`FR-044` 12 times, `FR-042` 3, `FR-032`, `FR-043` and `FR-045` 2 each), which are now merged. The whole-word search treats `-` as a word break, so a file that cites `FR-044-AC-01` counts as citing `FR-044`, while a file that cites only `FR-044a` does not. AC ids and lettered ids are out of scope of this map.
- The ids in a row are the first token of a requirement line. A requirement defined inside a table cell, or a line that starts differently, is not in the map.
- Feature parity beyond route names is not assessed here. The legacy-only feature list was a separate owner decision (astro_plan-jpak2.8).

An earlier, separate review of journey traces is `docs/reviews/2026-12-10-spec-coverage-064-072.md`. It measures which requirements journeys trace, not which code and tests cite them.

## Totals

| Status | Rows |
| covered | 89 |
| TOKEN-covered | 16 |
| VALIDATOR | 81 |
| TEST-NEEDED | 18 |
| BACKEND-ONLY | 30 |
| NOT-UI | 10 |
| JOURNEY-ONLY | 0 |
| WITHDRAWN | 25 |
| Total | 269 |

## Rows

## 063 clean rebuild contract

BACKEND-ONLY 8, NOT-UI 3, TEST-NEEDED 3, TOKEN-covered 16, VALIDATOR 30.

| Requirement | Surface route | Code that cites it | Validator that cites it | Journeys citing it | Status |
| --- | --- | --- | --- | --- | --- |
| FR-001 | shared component<br>/sessions/$sessionId | `src/components/app/walk.tsx`<br>`src/components/templates/dock.ts`<br>+1 more | `src/features/library/frame-type-suggestions.test.tsx`<br>`e2e-tests/onboarding_journey.rs` | J02, J03, J04, J08, J09, J18, J19 | TOKEN-covered |
| FR-002 | none | none | none | J02, J09, J18, J19 | VALIDATOR |
| FR-003 | shared component<br>no route (lib, api or script) | `src/components/templates/dock.ts`<br>`src/main.tsx` | `e2e-tests/onboarding_journey.rs` | J02, J03, J09, J10, J11, J18, J40 | TOKEN-covered |
| FR-004 | none | none | `e2e-tests/onboarding_journey.rs` | J01, J02, J04, J05, J06, J07, J08, J10, J11 | VALIDATOR |
| FR-005 | shared component<br>no route (lib, api or script) | `src/components/templates/dock.ts`<br>`src/lib/route-contract.ts` | `src/lib/route-contract.test.ts`<br>`src/routes-search.test.ts` | J01, J02, J03, J04, J09, J18 | TOKEN-covered |
| FR-006 | app shell<br>/sessions/$sessionId | `src/app/splash.tsx`<br>`src/features/library/frame-type-suggestions.tsx` | `src/features/library/frame-type-suggestions.test.tsx`<br>`e2e-tests/common/helpers.rs`<br>+2 more | J02, J09 | TOKEN-covered |
| FR-007 | /sessions/$sessionId<br>/settings/* | `src/features/library/frame-type-suggestions.tsx`<br>`src/features/settings/language-field.tsx` | `src/features/settings/language-field.test.tsx`<br>`e2e-tests/common/app.rs`<br>+2 more | J09, J40 | TOKEN-covered |
| FR-008 | none | none | `e2e-tests/common/app.rs` | J09, J16 | VALIDATOR |
| FR-009 | shared component<br>/sessions/$sessionId<br>no route (lib, api or script) | `src/components/templates/detail-panel.tsx`<br>`src/features/library/frame-type-suggestions.tsx`<br>+1 more | `src/lib/route-contract.test.ts`<br>`e2e-tests/targets_journeys.rs` | J02, J09, J34 | TOKEN-covered |
| FR-010 | /sessions/$sessionId | `src/features/library/frame-type-suggestions.tsx` | `src/features/library/frame-type-suggestions.test.tsx` | none | TOKEN-covered |
| FR-011 | none | none | none | J05, J28, J30, J34 | VALIDATOR |
| FR-012 | /sessions/$sessionId<br>/targets, /targets/$targetId | `src/features/library/frame-type-suggestions.tsx`<br>`src/features/targets/targets.tsx` | `src/features/library/frame-type-suggestions.test.tsx` | J16, J19, J32 | TOKEN-covered |
| FR-013 | none | none | none | J16, J29 | VALIDATOR |
| FR-014 | none | none | none | J02, J03, J29 | VALIDATOR |
| FR-015 | none | none | `e2e-tests/common/fixtures.rs`<br>`e2e-tests/common/helpers.rs`<br>+1 more | J02, J03, J19, J29 | NOT-UI |
| FR-016 | none | none | `e2e-tests/inbox_ui_journeys.rs` | J02 | NOT-UI |
| FR-017 | none | none | `e2e-tests/inbox_ui_journeys.rs` | J02, J22, J31 | VALIDATOR |
| FR-018 | none | none | none | none | VALIDATOR |
| FR-019 | none | none | `e2e-tests/inbox_ui_journeys.rs` | J02, J03 | VALIDATOR |
| FR-020 | / | `src/features/library/home-page.tsx` | `e2e-tests/inbox_ui_journeys.rs` | J18, J43 | TOKEN-covered |
| FR-021 | none | none | none | J06, J34 | VALIDATOR |
| FR-022 | /projects, /projects/$projectId | `src/features/projects/wrap-up-flow.tsx` | none | J02, J03, J05, J06, J27, J34 | TEST-NEEDED |
| FR-023 | none | none | none | J02, J05, J14, J18, J20, J21, J29 | VALIDATOR |
| FR-024 | /projects, /projects/$projectId | `src/features/projects/wrap-up-flow.tsx` | none | J06, J11, J27, J28, J34, J39, J42 | VALIDATOR |
| FR-044 | none | none | none | none | VALIDATOR |
| FR-045 | none | none | none | none | BACKEND-ONLY |
| FR-025 | none | none | none | J02, J42 | VALIDATOR |
| FR-026 | /activity | `src/features/settings/activity-page.tsx` | none | J11, J13, J42 | VALIDATOR |
| FR-027 | /sessions, /sessions/$sessionId | `src/features/library/session-facts.tsx` | none | J42 | VALIDATOR |
| FR-028 | /sessions, /sessions/$sessionId | `src/features/library/session-dock.tsx`<br>`src/features/library/sessions-page.tsx` | `src/features/library/library.test.tsx` | J04, J13 | TOKEN-covered |
| FR-029 | app shell<br>shared component<br>/import | `src/app/preferences.ts`<br>`src/components/app/reversible.ts`<br>+11 more | `src/components/app/reversible.test.ts`<br>`src/features/library/import-undo.test.tsx`<br>+7 more | J17, J22, J39, J43 | TOKEN-covered |
| FR-030 | none | none | none | J17, J40 | VALIDATOR |
| FR-031 | none | none | `e2e-tests/onboarding_journey.rs` | J16, J17, J42 | VALIDATOR |
| FR-032 | /settings/* | `src/features/settings/software-update-page.tsx` | `src/features/library/library.test.tsx`<br>`src/features/library/sessions-equipment.test.tsx`<br>+1 more | J01, J17, J19, J32, J37, J38, J39, J43 | TOKEN-covered |
| FR-037 | app shell<br>/sessions/$sessionId (review) | `src/app/shortcuts.tsx`<br>`src/features/review/keys.ts` | `src/features/review/keys.test.ts`<br>`src/features/review/review-workspace.test.tsx` | J38, J42 | TOKEN-covered |
| FR-038 | shared component | `src/components/app/notification-history.ts` | `src/app/status-bar.test.tsx` | J13, J38, J40, J43 | TOKEN-covered |
| FR-039 | /import<br>/activity | `src/features/library/ingestions.tsx`<br>`src/features/settings/activity-page.tsx` | `src/features/library/library.test.tsx`<br>`src/features/settings/reminders-activity.test.tsx` | J38 | TOKEN-covered |
| FR-040 | none | none | none | J38, J40 | VALIDATOR |
| FR-041 | none | none | none | J40 | TEST-NEEDED |
| FR-042 | app shell<br>/sessions/$sessionId (review)<br>no route (lib, api or script) | `src/app/command-palette.tsx`<br>`src/app/navigation.ts`<br>+3 more | `src/app/shell.test.tsx`<br>`src/features/review/review-workspace.test.tsx`<br>+1 more | J16, J32, J40, J42 | TOKEN-covered |
| FR-043 | none | none | none | none | VALIDATOR |
| FR-033 | none | none | none | J14, J20, J21 | VALIDATOR |
| FR-034 | none | none | none | J14, J20, J21 | VALIDATOR |
| FR-035 | none | none | none | J14, J20, J21 | VALIDATOR |
| FR-036 | none | none | none | J34 | TEST-NEEDED |
| SC-001 | none | none | none | J02 | NOT-UI |
| SC-002 | none | none | none | J19, J31, J32, J37, J42 | BACKEND-ONLY |
| SC-003 | none | none | none | J07 | VALIDATOR |
| SC-004 | none | none | none | J02 | VALIDATOR |
| SC-005 | none | none | none | J22 | BACKEND-ONLY |
| SC-006 | none | none | none | none | BACKEND-ONLY |
| SC-007 | none | none | none | J02, J28 | BACKEND-ONLY |
| SC-008 | none | none | none | J02, J03 | VALIDATOR |
| SC-009 | none | none | none | J02, J13, J17 | BACKEND-ONLY |
| SC-010 | none | none | none | J02, J34 | BACKEND-ONLY |
| SC-011 | none | none | none | none | VALIDATOR |
| SC-012 | none | none | none | none | VALIDATOR |
| SC-013 | none | none | none | none | VALIDATOR |
| SC-014 | none | none | none | none | VALIDATOR |
| SC-015 | none | none | none | none | BACKEND-ONLY |

## 064 library inventory

BACKEND-ONLY 3, NOT-UI 2, TEST-NEEDED 5, VALIDATOR 6, covered 16.

| Requirement | Surface route | Code that cites it | Validator that cites it | Journeys citing it | Status |
| --- | --- | --- | --- | --- | --- |
| LIB-FR-01 | app shell<br>/settings/*<br>/setup | `src/app/shell.tsx`<br>`src/features/settings/locations-page.tsx`<br>+3 more | none | J01, J18, J19, J31 | TEST-NEEDED |
| LIB-FR-02 | /import | `src/features/library/import-source.tsx` | none | J01, J03, J19, J28, J31 | VALIDATOR |
| LIB-FR-03 | /activity<br>/setup | `src/features/settings/activity-page.tsx`<br>`src/features/settings/setup-pages.tsx` | none | J03, J18, J19, J32, J39, J43 | TEST-NEEDED |
| LIB-FR-04 | /sessions/$sessionId<br>/sessions, /sessions/$sessionId | `src/features/library/correct-metadata.tsx`<br>`src/features/library/session-page.tsx` | none | J19, J31, J33 | BACKEND-ONLY |
| LIB-FR-05 | no route (lib, api or script)<br>shared component<br>/sessions, /sessions/$sessionId | `src/api/equipment.ts`<br>`src/components/app/evidence-list.tsx`<br>+1 more | none | J15, J18, J19, J28, J31, J37, J43 | VALIDATOR |
| LIB-FR-06 | /settings/* | `src/features/settings/locations.tsx` | `src/features/settings/locations-scan.test.tsx` | J19 | covered |
| LIB-FR-07 | shared component<br>/sessions, /sessions/$sessionId<br>/settings/* | `src/components/app/status.tsx`<br>`src/features/library/session-page.tsx`<br>+1 more | `src/features/library/library.test.tsx`<br>`src/features/settings/locations-scan.test.tsx` | J01, J19, J38 | covered |
| LIB-FR-08 | shared component<br>/targets, /targets/$targetId | `src/components/app/data.tsx`<br>`src/features/targets/coverage.ts`<br>+1 more | `src/features/targets/target.projects.test.tsx` | J14, J20, J25 | covered |
| LIB-FR-09 | /sessions, /sessions/$sessionId<br>/sessions/$sessionId (review) | `src/features/library/session-page.tsx`<br>`src/features/review/model.ts`<br>+1 more | `src/features/review/model.test.ts`<br>`src/features/review/review-workspace.test.tsx` | J19, J22, J31, J44 | covered |
| LIB-FR-10 | none | none | none | J13, J15, J18, J19, J20, J31, J32 | NOT-UI |
| LIB-FR-11 | none | none | none | J15, J19 | VALIDATOR |
| LIB-FR-12 | shared component<br>/activity | `src/components/domain/readiness-badge.tsx`<br>`src/features/settings/activity-page.tsx` | none | J19, J23, J37 | TEST-NEEDED |
| LIB-FR-13 | /settings/*<br>/targets, /targets/$targetId | `src/features/settings/target-lookup-page.tsx`<br>`src/features/targets/coordinate-search.tsx`<br>+1 more | `src/features/targets/t2-coordinate-search.test.tsx` | J09, J35 | covered |
| LIB-FR-14 | none | none | none | none | NOT-UI |
| LIB-FR-15 | /settings/* | `src/features/settings/locations.tsx` | `src/features/settings/retire-location.test.tsx` | J01, J28 | covered |
| LIB-FR-16 | /sessions, /sessions/$sessionId | `src/features/library/session-page.tsx`<br>`src/features/library/sessions-page.tsx` | none | J01, J04, J18, J31 | TEST-NEEDED |
| LIB-FR-17 | /sessions<br>/sessions (shared library parts)<br>/sessions, /sessions/$sessionId | `src/features/library/add-to-project.tsx`<br>`src/features/library/create-project.ts`<br>+2 more | `src/features/library/library.test.tsx`<br>`src/features/library/t2-session-actions.test.tsx` | J04, J14, J19, J20, J21, J22, J24, J28, J31, J32, J37, J38 | covered |
| LIB-FR-18 | /sessions (shared library parts)<br>/sessions, /sessions/$sessionId<br>/projects, /projects/$projectId | `src/features/library/queries.ts`<br>`src/features/library/sessions-page.tsx`<br>+2 more | `src/features/projects/project-page.test.tsx` | J34, J39, J44 | covered |
| LIB-FR-19 | none | none | none | J19, J31 | BACKEND-ONLY |
| LIB-FR-20 | /sessions, /sessions/$sessionId<br>/sessions/$sessionId (review) | `src/features/library/session-intake.tsx`<br>`src/features/review/queries.ts` | `src/features/library/library.test.tsx`<br>`src/routes.test.tsx` | J14, J18, J19, J20, J21, J22, J23, J31, J32, J33, J37, J43 | covered |
| LIB-FR-21 | no route (lib, api or script)<br>app shell<br>/settings/* | `src/api/app-info.ts`<br>`src/app/preferences.ts`<br>+9 more | `src/features/settings/locations-footprint.test.tsx`<br>`src/features/settings/settings.test.tsx` | J10, J17, J18, J40, J41, J42 | covered |
| LIB-FR-22 | shared component<br>/sessions/$sessionId/duplicates<br>/sessions (clean-up) | `src/components/domain/duplicates-badge.tsx`<br>`src/features/library/duplicates-review.tsx`<br>+3 more | `src/features/library/library.test.tsx`<br>`src/features/projects/project-page.test.tsx` | J04, J38, J39, J43 | covered |
| LIB-FR-23 | shared component<br>/sessions, /sessions/$sessionId<br>/projects, /projects/$projectId | `src/components/domain/calibration-choices.tsx`<br>`src/components/domain/calibration-model.ts`<br>+2 more | none | J08, J14, J15, J18, J19, J20, J21, J22, J23, J24, J28, J31, J32, J33, J37, J38, J42, J43 | VALIDATOR |
| LIB-FR-24 | /sessions/$sessionId<br>/import<br>/sessions, /sessions/$sessionId | `src/features/library/correct-metadata.tsx`<br>`src/features/library/import-review.tsx`<br>+3 more | `src/features/library/import-refusal.test.tsx`<br>`src/features/library/t2-import-split.test.tsx` | J18, J19, J31, J37 | covered |
| LIB-FR-25 | shared component | `src/components/domain/calibration-choices.tsx` | none | J23, J25, J28 | VALIDATOR |
| LIB-FR-26 | /import | `src/features/library/import-review.tsx` | `src/features/library/t2-import-camera.test.tsx` | J15, J19, J23 | covered |
| LIB-FR-27 | /settings/*<br>/setup | `src/features/settings/help-page.tsx`<br>`src/features/settings/setup-pages.tsx`<br>+1 more | `src/features/settings/settings.test.tsx` | J01, J18 | covered |
| LIB-FR-28 | /sessions/$sessionId | `src/features/library/edit-session.tsx` | `src/features/library/t2-session-actions.test.tsx` | J04, J09, J19, J34 | covered |
| LIB-FR-29 | none | none | none | J23 | VALIDATOR |
| LIB-FR-30 | none | none | none | J41 | BACKEND-ONLY |
| LIB-FR-31 | /setup<br>no route (lib, api or script) | `src/features/settings/setup-pages.tsx`<br>`src/routes.tsx` | `src/features/settings/settings.test.tsx` | J01, J18, J19, J29 | covered |
| LIB-FR-32 | none | none | none | none | TEST-NEEDED |

## 065 project goals

BACKEND-ONLY 1, TEST-NEEDED 2, VALIDATOR 8, WITHDRAWN 4, covered 17.

| Requirement | Surface route | Code that cites it | Validator that cites it | Journeys citing it | Status |
| --- | --- | --- | --- | --- | --- |
| PRJ-FR-01 | no route (lib, api or script)<br>/sessions (shared library parts)<br>/projects, /projects/$projectId | `src/api/equipment.ts`<br>`src/features/library/create-project.ts`<br>+3 more | `src/features/library/t2-session-actions.test.tsx`<br>`src/features/projects/new-project-dialog.test.tsx`<br>+3 more | J05, J14, J18, J20, J21, J33, J37 | covered |
| PRJ-FR-02 | /projects, /projects/$projectId | `src/features/projects/subjects-rigs-dialog.tsx` | none | J14, J20, J21, J33, J35, J37 | VALIDATOR |
| PRJ-FR-03 | shared component<br>/projects, /projects/$projectId<br>/settings/* | `src/components/domain/goal-fields.tsx`<br>`src/features/projects/goal-draft.ts`<br>+3 more | `src/components/domain/goal-fields.test.ts`<br>`src/features/projects/goal-draft.test.ts`<br>+2 more | J14, J20, J33, J41 | covered |
| PRJ-FR-04 | /settings/* | `src/features/settings/goal-templates-page.tsx` | none | J05, J14, J20, J21, J22, J25, J27, J29, J32 | VALIDATOR |
| PRJ-FR-05 | none | none | none | J05, J14, J20, J32, J33 | BACKEND-ONLY |
| PRJ-FR-06 | none | none | `src/features/projects/sessions-tab.test.tsx` | J20 | VALIDATOR |
| PRJ-FR-07 | shared component<br>/projects, /projects/$projectId | `src/components/templates/parts.tsx`<br>`src/features/projects/planning-box.tsx`<br>+3 more | `src/features/projects/planning-box.test.tsx` | J05, J14, J18, J20, J21, J29, J32, J33, J34, J35, J41, J42 | covered |
| PRJ-FR-08 | /sessions (shared library parts) | `src/features/library/create-project.ts` | `src/features/library/t2-session-actions.test.tsx`<br>`src/features/projects/t2-session-prefill.test.tsx` | J05, J14, J18, J20, J21, J22, J25, J32, J33, J35, J37, J43 | covered |
| PRJ-FR-09 | /projects, /projects/$projectId | `src/features/projects/sessions-tab.tsx` | `src/features/projects/sessions-tab.test.tsx` | J14, J20, J21, J22, J25, J28, J32, J33, J34, J37, J42, J43 | covered |
| PRJ-FR-10 | none | none | none | none | WITHDRAWN |
| PRJ-FR-11 | none | none | `src/features/projects/project-page.test.tsx` | J20, J21 | VALIDATOR |
| PRJ-FR-12 | none | none | none | J20, J37, J41 | VALIDATOR |
| PRJ-FR-13 | none | none | none | none | WITHDRAWN |
| PRJ-FR-14 | app shell<br>shared component<br>/projects, /projects/$projectId | `src/app/catalogue/templates.tsx`<br>`src/components/app/status.tsx`<br>+3 more | `src/features/projects/wrap-up-menu.test.tsx` | J07, J20, J27, J28, J32, J33, J34, J39, J42, J44 | covered |
| PRJ-FR-15 | /projects, /projects/$projectId | `src/features/projects/wrap-up.tsx` | `src/features/projects/wrap-up-menu.test.tsx` | J07, J27, J34, J38, J39, J42, J44 | covered |
| PRJ-FR-16 | none | none | none | J33, J34, J44 | TEST-NEEDED |
| PRJ-FR-17 | no route (lib, api or script)<br>shared component<br>/ | `scripts/census.mjs`<br>`src/components/app/status.tsx`<br>+5 more | `src/features/library/home-page.test.tsx` | J01, J18, J19, J20, J29, J31, J32, J37, J38, J42, J43 | covered |
| PRJ-FR-18 | shared component<br>/<br>/projects, /projects/$projectId | `src/components/domain/project-next-step.ts`<br>`src/features/library/home-page.tsx`<br>+1 more | `src/components/domain/project-next-step.test.ts` | J20, J29, J32, J34, J37, J38 | covered |
| PRJ-FR-19 | shared component<br>/sessions<br>/ | `src/components/domain/add-selection.ts`<br>`src/components/domain/add-to-project-dialog.tsx`<br>+4 more | `src/components/domain/add-selection.test.ts`<br>`src/features/library/library.test.tsx` | J14, J18, J19, J32, J37 | covered |
| PRJ-FR-20 | none | none | none | J20, J27 | WITHDRAWN |
| PRJ-FR-21 | none | none | none | J14, J20, J21, J22, J25, J29, J32 | VALIDATOR |
| PRJ-FR-22 | /<br>/import | `src/features/library/home-page.tsx`<br>`src/features/library/home-planning.tsx`<br>+1 more | `src/features/library/home-page.test.tsx` | J18 | covered |
| PRJ-FR-23 | shared component<br>/sessions (shared library parts)<br>/projects, /projects/$projectId | `src/components/domain/deadline-fields.tsx`<br>`src/features/library/open-work-sort.ts`<br>+2 more | `src/features/library/home-page.test.tsx`<br>`src/features/library/home-planning.test.tsx`<br>+2 more | J41 | covered |
| PRJ-FR-24 | /projects, /projects/$projectId<br>/settings/* | `src/features/projects/panel-map.tsx`<br>`src/features/settings/goal-templates-page.tsx` | `src/features/projects/panel-map.test.tsx`<br>`src/features/settings/goal-templates-page.test.tsx` | J33 | covered |
| PRJ-FR-25 | shared component<br>/projects, /projects/$projectId | `src/components/app/status.tsx`<br>`src/features/projects/duplicate-dialog.tsx` | `src/features/projects/project-page.test.tsx` | J05, J07, J12, J27, J28, J34, J43 | covered |
| PRJ-FR-26 | none | none | none | none | WITHDRAWN |
| PRJ-FR-27 | /projects, /projects/$projectId | `src/features/projects/group-name.ts`<br>`src/features/projects/sessions-tab.tsx` | `src/features/projects/project-page.test.tsx` | J14, J20, J21, J32, J33, J37, J41, J42 | covered |
| PRJ-FR-28 | /projects, /projects/$projectId | `src/features/projects/view-tab.tsx` | none | J33, J41, J42 | VALIDATOR |
| PRJ-FR-29 | shared component<br>/projects, /projects/$projectId | `src/components/domain/mosaic-field.tsx`<br>`src/features/projects/panel-map.tsx`<br>+1 more | `src/features/projects/panel-map.test.tsx` | J29, J32, J33, J41 | covered |
| PRJ-FR-30 | none | none | none | J07, J18, J27, J28, J32, J34, J42, J43 | TEST-NEEDED |
| PRJ-FR-31 | /projects, /projects/$projectId<br>/settings/* | `src/features/projects/queries.ts`<br>`src/features/settings/matching-page.tsx` | none | J14, J20, J21, J24, J25, J33, J41 | VALIDATOR |
| PRJ-FR-32 | shared component<br>/projects, /projects/$projectId | `src/components/app/status.tsx`<br>`src/features/projects/project-page.tsx`<br>+1 more | `src/features/library/home-page.test.tsx` | J18, J20, J27, J32, J34, J42 | covered |

## 066 view selection

VALIDATOR 5, WITHDRAWN 4, covered 12.

| Requirement | Surface route | Code that cites it | Validator that cites it | Journeys citing it | Status |
| --- | --- | --- | --- | --- | --- |
| VSEL-FR-01 | none | none | none | J14, J18, J20, J21, J26 | VALIDATOR |
| VSEL-FR-02 | /projects, /projects/$projectId | `src/features/projects/sessions-tab.tsx` | none | J21, J33, J42 | VALIDATOR |
| VSEL-FR-03 | /projects, /projects/$projectId | `src/features/projects/session-picker-model.ts`<br>`src/features/projects/session-picker.tsx` | `src/features/projects/session-picker-model.test.ts`<br>`src/features/projects/session-picker.test.tsx` | J14, J18, J20, J21, J22, J25, J37, J42 | covered |
| VSEL-FR-04 | /projects, /projects/$projectId | `src/features/projects/session-picker-model.ts` | `src/features/projects/session-picker-model.test.ts` | J21, J33 | covered |
| VSEL-FR-05 | shared component | `src/components/app/data.tsx` | `src/features/projects/session-picker-model.test.ts` | J21 | covered |
| VSEL-FR-06 | /projects, /projects/$projectId | `src/features/projects/session-picker-model.ts` | `src/features/projects/session-picker-model.test.ts`<br>`src/features/projects/session-picker.test.tsx` | J21 | covered |
| VSEL-FR-07 | /projects, /projects/$projectId | `src/features/projects/picker-sky.tsx`<br>`src/features/projects/sessions-tab.tsx` | `src/features/projects/session-picker.test.tsx` | J21, J33 | covered |
| VSEL-FR-08 | /projects, /projects/$projectId | `src/features/projects/picker-summary.ts` | `src/features/projects/picker-summary.test.ts` | J21, J25, J33 | covered |
| VSEL-FR-09 | /projects, /projects/$projectId | `src/features/projects/apply-sheet.tsx`<br>`src/features/projects/held-session-status.ts`<br>+2 more | `src/features/projects/apply-sheet.unresolved.test.tsx` | J14, J21, J25, J28 | covered |
| VSEL-FR-10 | /projects, /projects/$projectId | `src/features/projects/held-captures.tsx` | `src/features/projects/held-captures.test.tsx` | J25 | covered |
| VSEL-FR-11 | none | none | none | none | WITHDRAWN |
| VSEL-FR-12 | /projects, /projects/$projectId | `src/features/projects/apply-words.ts`<br>`src/features/projects/pending-panel.tsx`<br>+1 more | `src/features/projects/pending-and-leftovers.test.tsx` | J14, J18, J20, J21, J22, J23, J24, J25, J26, J27, J28, J33, J34, J37, J43, J44 | covered |
| VSEL-FR-13 | none | none | none | J22, J24, J25 | VALIDATOR |
| VSEL-FR-14 | shared component<br>/projects, /projects/$projectId | `src/components/domain/view-folder-tree.tsx`<br>`src/features/projects/apply-run.ts`<br>+3 more | `src/features/projects/apply-words.test.ts`<br>`src/features/projects/pending-and-leftovers.test.tsx` | J14, J18, J20, J21, J23, J24, J25, J33, J42 | covered |
| VSEL-FR-15 | /projects, /projects/$projectId | `src/features/projects/sessions-tab-count.ts` | none | J22, J25, J33, J34, J37, J44 | VALIDATOR |
| VSEL-FR-16 | /projects, /projects/$projectId | `src/features/projects/pending-panel.tsx` | `src/features/projects/pending-and-leftovers.test.tsx` | J14, J18, J20, J21, J24, J25, J42 | covered |
| VSEL-FR-17 | none | none | none | J25, J27 | WITHDRAWN |
| VSEL-FR-18 | none | none | none | none | WITHDRAWN |
| VSEL-FR-19 | none | none | none | none | WITHDRAWN |
| VSEL-FR-20 | none | none | none | J25, J26 | VALIDATOR |
| VSEL-FR-21 | /projects, /projects/$projectId | `src/features/projects/apply-sheet.tsx`<br>`src/features/projects/apply-words.ts`<br>+1 more | `src/features/projects/apply-words.test.ts`<br>`src/features/projects/pending-and-leftovers.test.tsx` | J24, J25 | covered |

## 067 frame review

BACKEND-ONLY 8, NOT-UI 2, TEST-NEEDED 3, VALIDATOR 4, WITHDRAWN 1, covered 13.

| Requirement | Surface route | Code that cites it | Validator that cites it | Journeys citing it | Status |
| --- | --- | --- | --- | --- | --- |
| PIX-FR-01 | shared component<br>/sessions/$sessionId (review) | `src/components/app/status.tsx`<br>`src/features/review/columns.tsx`<br>+2 more | `src/features/review/review-workspace.test.tsx` | J22 | covered |
| PIX-FR-02 | shared component<br>/sessions/$sessionId (review) | `src/components/domain/session-plots.tsx`<br>`src/features/review/columns.tsx`<br>+1 more | `src/features/review/review-workspace.test.tsx` | J22 | covered |
| PIX-FR-03 | app shell<br>shared component<br>/sessions/$sessionId (review) | `src/app/catalogue/fixtures/raster.ts`<br>`src/components/domain/plate-evidence.tsx`<br>+3 more | `src/features/review/plate-evidence.test.tsx` | J22 | covered |
| PIX-FR-04 | app shell<br>/sessions/$sessionId (review) | `src/app/catalogue/fixtures/raster.ts`<br>`src/features/review/pixels.ts`<br>+1 more | none | J22 | VALIDATOR |
| PIX-FR-05 | shared component<br>/sessions/$sessionId (review) | `src/components/domain/star-cutouts.tsx`<br>`src/features/review/frame-plate.tsx`<br>+4 more | `src/features/review/review-workspace.test.tsx` | J22 | covered |
| PIX-FR-06 | /sessions/$sessionId (review) | `src/features/review/columns.tsx`<br>`src/features/review/import-measurements.tsx` | `src/features/review/import-measurements.test.tsx`<br>`src/features/review/review-workspace.test.tsx` | J22 | covered |
| PIX-FR-07 | none | none | none | J22 | VALIDATOR |
| PIX-FR-08 | /sessions/$sessionId (review) | `src/features/review/threshold.ts` | none | J22 | VALIDATOR |
| PIX-FR-09 | shared component<br>/sessions/$sessionId (review) | `src/components/domain/plate-evidence.tsx`<br>`src/features/review/stars.ts` | `src/features/review/plate-evidence.test.tsx` | J22 | covered |
| PIX-FR-10 | /sessions/$sessionId (review) | `src/features/review/model.ts`<br>`src/features/review/prefs.ts`<br>+1 more | `e2e/review-table-states.spec.ts`<br>`src/features/review/review-workspace.test.tsx` | J22 | covered |
| PIX-FR-11 | shared component<br>/sessions/$sessionId (review) | `src/components/domain/frame-thumbnails.tsx`<br>`src/features/review/model.ts` | `src/features/review/review-workspace.test.tsx` | J22 | covered |
| PIX-FR-12 | shared component<br>/sessions/$sessionId (review) | `src/components/domain/frame-thumbnails.tsx`<br>`src/features/review/pixels.ts`<br>+1 more | none | J22 | VALIDATOR |
| PIX-FR-13 | /sessions/$sessionId (review) | `src/features/review/keys.ts`<br>`src/features/review/model.ts` | `src/features/review/keys.test.ts`<br>`src/features/review/review-workspace.test.tsx` | J22, J37, J43 | covered |
| PIX-FR-14 | /sessions/$sessionId (review) | `src/features/review/columns.tsx`<br>`src/features/review/model.ts`<br>+3 more | `src/features/review/review-workspace.test.tsx` | J18, J22, J32, J37, J43 | covered |
| PIX-FR-15 | shared component<br>/sessions/$sessionId (review) | `src/components/app/data-table.tsx`<br>`src/components/domain/session-plots.tsx`<br>+3 more | `src/features/review/review-workspace.test.tsx`<br>`src/features/review/threshold.test.ts` | J22 | covered |
| PIX-FR-16 | /sessions/$sessionId (review) | `src/features/review/__fixtures__/review-host.ts`<br>`src/features/review/columns.tsx`<br>+3 more | `src/features/review/review-workspace.test.tsx` | J22 | covered |
| PIX-FR-17 | none | none | none | none | WITHDRAWN |
| PIX-FR-18 | /import<br>/sessions (shared library parts)<br>/sessions, /sessions/$sessionId | `src/features/library/import-run.tsx`<br>`src/features/library/review-queue.ts`<br>+1 more | `src/features/library/library.test.tsx`<br>`src/routes.test.tsx`<br>+1 more | J18, J22, J31, J37, J43 | covered |
| PIX-FR-19 | none | none | none | none | TEST-NEEDED |
| PIX-FR-20 | none | none | none | none | NOT-UI |
| PIX-FR-21 | none | none | none | none | BACKEND-ONLY |
| PIX-FR-22 | none | none | none | none | TEST-NEEDED |
| PIX-FR-24 | none | none | none | none | BACKEND-ONLY |
| PIX-FR-25 | none | none | none | none | BACKEND-ONLY |
| PIX-FR-26 | none | none | none | none | BACKEND-ONLY |
| PIX-FR-27 | none | none | none | none | BACKEND-ONLY |
| PIX-FR-28 | none | none | none | none | BACKEND-ONLY |
| PIX-FR-29 | none | none | none | none | NOT-UI |
| PIX-FR-30 | none | none | none | none | BACKEND-ONLY |
| PIX-FR-31 | none | none | none | none | BACKEND-ONLY |
| PIX-FR-23 | none | none | none | none | TEST-NEEDED |

## 068 calibration inputs

BACKEND-ONLY 1, NOT-UI 1, TEST-NEEDED 1, VALIDATOR 7, WITHDRAWN 4, covered 15.

| Requirement | Surface route | Code that cites it | Validator that cites it | Journeys citing it | Status |
| --- | --- | --- | --- | --- | --- |
| CAL-FR-01 | none | none | none | J08, J36 | VALIDATOR |
| CAL-FR-02 | shared component<br>/projects, /projects/$projectId | `src/components/domain/calibration-from-library.ts`<br>`src/features/projects/calibrate-tab.tsx` | `src/components/domain/calibration-from-library.test.ts`<br>`src/features/projects/calibrate-tab.test.tsx` | J08, J19, J23, J31, J36, J37 | covered |
| CAL-FR-03 | shared component<br>/calibration<br>/sessions, /sessions/$sessionId | `src/components/domain/calibration-model.ts`<br>`src/features/library/calibration-page.tsx`<br>+1 more | `src/features/library/session-calibration.test.tsx` | J23 | covered |
| CAL-FR-04 | shared component | `src/components/domain/calibration-model.ts` | none | J19, J23, J28 | TEST-NEEDED |
| CAL-FR-05 | shared component<br>/sessions, /sessions/$sessionId<br>/projects, /projects/$projectId | `src/components/domain/calibration-choices.tsx`<br>`src/components/domain/calibration-from-library.ts`<br>+3 more | `src/features/library/session-calibration.test.tsx`<br>`src/features/projects/calibrate-tab.test.tsx` | J08, J11, J18, J19, J23, J25, J34 | covered |
| CAL-FR-06 | app shell<br>/calibration<br>/sessions (shared library parts) | `src/app/adopt-offer.tsx`<br>`src/features/library/calibration-adopt.tsx`<br>+2 more | `src/features/library/calibration-adopt.test.tsx` | J23, J26, J32, J34, J38 | covered |
| CAL-FR-07 | /calibration | `src/features/library/calibration-adopt.tsx`<br>`src/features/library/calibration-import-masters.tsx`<br>+1 more | `src/features/library/calibration-adopt.test.tsx`<br>`src/features/library/calibration-import-masters.test.tsx` | J23, J26, J34, J36 | covered |
| CAL-FR-08 | shared component<br>/sessions, /sessions/$sessionId | `src/components/domain/calibration-model.ts`<br>`src/features/library/session-calibration.tsx` | `src/features/library/session-calibration.test.tsx` | J23, J24, J26 | covered |
| CAL-FR-09 | shared component | `src/components/domain/mixed-darks-notice.tsx` | none | J08, J19, J20, J21, J23, J24, J25, J26, J33, J37, J42 | VALIDATOR |
| CAL-FR-10 | none | none | none | J08, J23 | WITHDRAWN |
| CAL-FR-11 | none | none | none | none | WITHDRAWN |
| CAL-FR-12 | none | none | none | none | WITHDRAWN |
| CAL-FR-13 | shared component<br>/calibration | `src/components/app/status.tsx`<br>`src/features/library/calibration-import-masters.tsx` | `src/features/library/calibration-import-masters.test.tsx` | J08, J23, J36 | covered |
| CAL-FR-14 | shared component<br>/calibration | `src/components/app/previews.tsx`<br>`src/components/domain/calibration-model.ts`<br>+2 more | `src/features/library/master-versions.test.tsx`<br>`src/features/projects/calibrate-tab.test.tsx` | J23, J36 | covered |
| CAL-FR-15 | /projects, /projects/$projectId<br>/settings/* | `src/features/projects/output-masters.tsx`<br>`src/features/settings/matching-page.tsx` | `src/components/domain/master-age-badge.test.tsx` | J23, J40 | covered |
| CAL-FR-16 | /calibration<br>/sessions (shared library parts) | `src/features/library/calibration-page.tsx`<br>`src/features/library/queries.ts` | `src/features/library/calibration-page.test.tsx` | J23, J26, J36 | covered |
| CAL-FR-17 | shared component<br>/calibration | `src/components/app/contracts.ts`<br>`src/features/library/calibration-page.tsx` | none | J36 | VALIDATOR |
| CAL-FR-18 | none | none | none | J08 | WITHDRAWN |
| CAL-FR-19 | /settings/* | `src/features/settings/matching-page.tsx` | none | J19, J23, J40 | VALIDATOR |
| CAL-FR-20 | shared component | `src/components/domain/calibration-model.ts` | none | J19, J23 | VALIDATOR |
| CAL-FR-21 | shared component<br>/settings/* | `src/components/domain/calibration-model.ts`<br>`src/features/settings/matching-page.tsx` | `src/features/settings/matching-page.test.tsx`<br>`src/features/settings/settings.test.tsx` | J08, J19, J23 | covered |
| CAL-FR-22 | none | none | none | J15, J23 | VALIDATOR |
| CAL-FR-23 | none | none | none | J19, J23 | VALIDATOR |
| CAL-FR-24 | /settings/* | `src/features/settings/matching-page.tsx` | `src/features/settings/matching-page.test.tsx`<br>`src/features/settings/settings.test.tsx` | J08, J31, J36, J41 | covered |
| CAL-FR-25 | shared component<br>/sessions, /sessions/$sessionId | `src/components/domain/calibration-choices.tsx`<br>`src/features/library/session-calibration.tsx` | `src/features/library/session-calibration.test.tsx` | J23 | covered |
| CAL-FR-26 | /calibration | `src/features/library/calibration-process.tsx` | `src/features/library/calibration-process.test.tsx` | J36 | covered |
| CAL-FR-27 | /calibration | `src/features/library/calibration-raw-sets.tsx` | `src/features/library/calibration-raw-sets.test.tsx` | J36 | covered |
| CAL-FR-28 | none | none | none | none | BACKEND-ONLY |
| CAL-FR-29 | none | none | none | J08, J36 | NOT-UI |

## 069 application handoff

BACKEND-ONLY 4, TEST-NEEDED 3, VALIDATOR 5, WITHDRAWN 5, covered 6.

| Requirement | Surface route | Code that cites it | Validator that cites it | Journeys citing it | Status |
| --- | --- | --- | --- | --- | --- |
| PREP-FR-01 | /projects, /projects/$projectId<br>/settings/* | `src/features/projects/view-settings.tsx`<br>`src/features/projects/view-tab.tsx`<br>+1 more | `src/features/projects/view-tab.test.tsx`<br>`src/features/settings/applications-page.test.tsx` | J23, J24, J33, J36, J41 | covered |
| PREP-FR-02 | /projects, /projects/$projectId<br>/settings/* | `src/features/projects/view-settings.tsx`<br>`src/features/settings/applications-page.tsx` | `src/features/settings/applications-page.test.tsx` | J23, J24, J41 | covered |
| PREP-FR-03 | /projects, /projects/$projectId<br>/settings/* | `src/features/projects/apply-sheet.tsx`<br>`src/features/projects/words.ts`<br>+1 more | `src/features/projects/apply-sheet.corrected.test.tsx`<br>`src/features/projects/apply-sheet.refusals.test.tsx` | J23 | covered |
| PREP-FR-04 | /projects, /projects/$projectId<br>/settings/* | `src/features/projects/apply-sheet.tsx`<br>`src/features/settings/applications-page.tsx`<br>+1 more | `src/features/settings/applications-page.test.tsx`<br>`src/features/settings/matching-page.test.tsx` | J18, J23, J24, J27, J33, J41, J42 | covered |
| PREP-FR-05 | none | none | none | none | WITHDRAWN |
| PREP-FR-06 | /projects, /projects/$projectId | `src/features/projects/apply-review.tsx` | none | J12, J18, J23, J24, J25, J33, J41, J42, J43 | TEST-NEEDED |
| PREP-FR-07 | none | none | none | J18, J24, J25, J26, J33 | BACKEND-ONLY |
| PREP-FR-08 | none | none | none | J23, J24, J25 | VALIDATOR |
| PREP-FR-09 | shared component<br>/projects, /projects/$projectId | `src/components/app/operation-panel.tsx`<br>`src/features/projects/apply-run.ts` | none | J11, J12, J23, J24, J25, J33, J43 | TEST-NEEDED |
| PREP-FR-10 | /projects, /projects/$projectId | `src/features/projects/apply-run.ts`<br>`src/features/projects/view-tab.tsx` | `src/features/projects/view-tab.test.tsx` | J24, J28, J33 | covered |
| PREP-FR-11 | none | none | none | J24 | WITHDRAWN |
| PREP-FR-12 | none | none | none | none | WITHDRAWN |
| PREP-FR-13 | none | none | none | none | WITHDRAWN |
| PREP-FR-14 | none | none | none | J27 | WITHDRAWN |
| PREP-FR-15 | app shell<br>/projects, /projects/$projectId<br>/settings/* | `src/app/shell-contract.ts`<br>`src/features/projects/apply-sheet.tsx`<br>+2 more | none | J18, J24, J41 | VALIDATOR |
| PREP-FR-16 | shared component | `src/components/domain/calibration-from-library.ts` | none | J23, J24, J25, J26, J33, J41, J42 | VALIDATOR |
| PREP-FR-17 | /projects, /projects/$projectId | `src/features/projects/apply-sheet.tsx`<br>`src/features/projects/view-settings.tsx` | none | J24 | VALIDATOR |
| PREP-FR-18 | /projects, /projects/$projectId | `src/features/projects/view-wait.tsx` | `src/features/projects/view-wait.test.tsx` | J24, J25, J33 | covered |
| PREP-FR-19 | none | none | none | J24, J25, J27 | BACKEND-ONLY |
| PREP-FR-20 | none | none | none | J23 | BACKEND-ONLY |
| PREP-FR-21 | none | none | none | J23 | BACKEND-ONLY |
| PREP-FR-22 | none | none | none | none | VALIDATOR |
| PREP-FR-23 | none | none | none | none | TEST-NEEDED |

## 070 results reuse

BACKEND-ONLY 1, VALIDATOR 4, WITHDRAWN 5, covered 1.

| Requirement | Surface route | Code that cites it | Validator that cites it | Journeys citing it | Status |
| --- | --- | --- | --- | --- | --- |
| RES-FR-01 | /projects, /projects/$projectId | `src/features/projects/output-tab.tsx` | `src/features/projects/output-tab.test.tsx` | J05, J18, J24, J26, J27, J33, J34, J41, J42 | covered |
| RES-FR-02 | none | none | none | J26, J33, J42 | VALIDATOR |
| RES-FR-03 | none | none | none | none | WITHDRAWN |
| RES-FR-04 | none | none | none | none | WITHDRAWN |
| RES-FR-05 | none | none | none | J26 | WITHDRAWN |
| RES-FR-06 | none | none | none | J06, J27, J33, J34 | BACKEND-ONLY |
| RES-FR-07 | /projects, /projects/$projectId | `src/features/projects/output-tab.tsx` | none | J23, J24, J25, J26, J27 | VALIDATOR |
| RES-FR-08 | /projects, /projects/$projectId | `src/features/projects/output-tab.tsx` | none | J33 | VALIDATOR |
| RES-FR-09 | none | none | none | none | WITHDRAWN |
| RES-FR-10 | none | none | none | J21, J24, J27 | WITHDRAWN |
| RES-FR-11 | /projects, /projects/$projectId | `src/features/projects/output-masters.tsx` | none | J26, J32, J38 | VALIDATOR |

## 071 storage custody

BACKEND-ONLY 3, NOT-UI 1, VALIDATOR 6, WITHDRAWN 2, covered 6.

| Requirement | Surface route | Code that cites it | Validator that cites it | Journeys citing it | Status |
| --- | --- | --- | --- | --- | --- |
| STO-FR-01 | /projects, /projects/$projectId | `src/features/projects/wrap-up.tsx` | none | J27, J33, J34 | VALIDATOR |
| STO-FR-02 | /projects, /projects/$projectId | `src/features/projects/wrap-up.tsx` | `src/features/projects/wrap-up-clean-up.test.tsx` | J27 | covered |
| STO-FR-03 | none | none | none | J06, J19, J27, J37, J39, J41, J42, J43, J44 | BACKEND-ONLY |
| STO-FR-04 | /projects, /projects/$projectId | `src/features/projects/clean-up-session.ts`<br>`src/features/projects/wrap-up.tsx` | none | J06, J26, J27, J39 | VALIDATOR |
| STO-FR-05 | /projects, /projects/$projectId | `src/features/projects/wrap-up.tsx` | `src/features/projects/wrap-up-clean-up.test.tsx` | J04, J06, J07, J27, J39 | covered |
| STO-FR-06 | /sessions, /sessions/$sessionId<br>/projects, /projects/$projectId<br>/activity | `src/features/library/sessions-archive.tsx`<br>`src/features/projects/wrap-up.tsx`<br>+2 more | `src/features/library/library.test.tsx`<br>`src/features/library/sessions-archive.test.tsx`<br>+1 more | J07, J27, J28, J34, J41 | covered |
| STO-FR-07 | /sessions, /sessions/$sessionId | `src/features/library/sessions-archive.tsx` | none | J26, J27, J28, J34 | VALIDATOR |
| STO-FR-08 | /projects, /projects/$projectId | `src/features/projects/close-run.ts` | none | J28, J34 | VALIDATOR |
| STO-FR-09 | none | none | none | none | WITHDRAWN |
| STO-FR-10 | /projects, /projects/$projectId | `src/features/projects/apply-sheet.tsx`<br>`src/features/projects/previous-panel.tsx` | `src/features/projects/view-tab.test.tsx` | J24, J25, J27 | covered |
| STO-FR-11 | none | none | none | J28, J39 | NOT-UI |
| STO-FR-12 | none | none | none | J26, J31 | BACKEND-ONLY |
| STO-FR-13 | /sessions, /sessions/$sessionId<br>/projects, /projects/$projectId | `src/features/library/sessions-archive.tsx`<br>`src/features/projects/wrap-up.tsx` | `src/features/library/library.test.tsx` | J27, J28, J34, J42 | covered |
| STO-FR-14 | none | none | none | J27, J33, J34, J44 | VALIDATOR |
| STO-FR-15 | none | none | none | J27, J33, J34, J44 | BACKEND-ONLY |
| STO-FR-16 | /sessions/$sessionId/duplicates | `src/features/library/duplicates-review.tsx` | none | J26, J27, J34, J38, J39 | VALIDATOR |
| STO-FR-17 | none | none | none | J27, J34 | WITHDRAWN |
| STO-FR-18 | /sessions (clean-up) | `src/features/library/library-cleanup.tsx` | `src/features/library/library-cleanup.test.tsx`<br>`src/features/library/library.test.tsx` | J39, J44 | covered |

## 072 observing plans

BACKEND-ONLY 1, NOT-UI 1, TEST-NEEDED 1, VALIDATOR 6, covered 3.

| Requirement | Surface route | Code that cites it | Validator that cites it | Journeys citing it | Status |
| --- | --- | --- | --- | --- | --- |
| PLAN-FR-01 | none | none | none | J15, J20, J29 | VALIDATOR |
| PLAN-FR-02 | app shell<br>shared component<br>/settings/* | `src/app/catalogue/planning-fields.tsx`<br>`src/components/domain/moon-limits.tsx`<br>+3 more | none | J29 | VALIDATOR |
| PLAN-FR-03 | /settings/*<br>/targets, /targets/$targetId | `src/features/settings/sites-page.tsx`<br>`src/features/targets/parts.tsx`<br>+1 more | none | J29 | VALIDATOR |
| PLAN-FR-04 | none | none | none | J29 | VALIDATOR |
| PLAN-FR-05 | none | none | none | J29 | NOT-UI |
| PLAN-FR-06 | no route (lib, api or script)<br>/settings/*<br>/targets, /targets/$targetId | `src/api/native-shell.ts`<br>`src/features/settings/reminder-settings.tsx`<br>+2 more | `src/features/settings/reminders-activity.test.tsx` | J29 | covered |
| PLAN-FR-07 | /settings/* | `src/features/settings/reminder-settings.tsx` | none | J29 | TEST-NEEDED |
| PLAN-FR-08 | none | none | none | J29, J35 | BACKEND-ONLY |
| PLAN-FR-09 | none | none | none | J20, J29 | VALIDATOR |
| PLAN-FR-10 | shared component | `src/components/domain/planning-site.ts` | none | J20, J29, J35 | VALIDATOR |
| PLAN-FR-11 | app shell<br>shared component<br>/ | `src/app/catalogue/planning-fields.tsx`<br>`src/components/domain/plan-criteria-dialog.tsx`<br>+5 more | `src/features/library/home-planning.test.tsx` | J15, J18, J19, J29, J32 | covered |
| PLAN-FR-12 | /<br>/sessions (shared library parts)<br>/settings/* | `src/features/library/home-page.tsx`<br>`src/features/library/home-planning.tsx`<br>+2 more | `src/features/library/home-planning.test.tsx` | J32 | covered |

## GAP-V and UNCITED rows after the per-row read (astro_plan-jpak2.16)

Each row below was GAP-V, TOKEN-GAP-V or UNCITED in the first map. VALIDATOR means the named file exists and was matched by name and subject. Its assertions were not read for each row, so confirm it when the row is used to retire a legacy test. TEST-NEEDED names the file to write. For BACKEND-ONLY and NOT-UI the cell gives the spec line (`spec/line`) that says so.

| Requirement | Status | Validator, or the spec line that classifies it |
| --- | --- | --- |
| FR-018 (063) | VALIDATOR | `src/features/projects/sessions-tab.test.tsx` (suggestions list) |
| FR-022 (063) | TEST-NEEDED | write `src/features/projects/project-page.test.tsx` case for the step list Sessions, Calibrate, View, Output and which steps stay editable (`wrap-up-flow.test.tsx` covers Wrap up only) |
| FR-024 (063) | VALIDATOR | `src/features/projects/wrap-up-flow.test.tsx` |
| FR-044 (063) | VALIDATOR | `crates/persistence/library/tests/plan_criteria.rs` (seeded criteria set) |
| FR-045 (063) | BACKEND-ONLY | 063-clean-rebuild-contract/spec.md:192: a Library command error contract |
| FR-026 (063) | VALIDATOR | `src/components/app/row-actions.test.tsx`, `src/components/app/data-table.test.tsx` |
| FR-027 (063) | VALIDATOR | `src/components/app/data-table.test.tsx` |
| FR-043 (063) | VALIDATOR | `src/components/app/data-table.test.tsx` (long-list case) |
| SC-006 (063) | BACKEND-ONLY | 063-clean-rebuild-contract/spec.md:295: Trash and file custody; validator `crates/platevault-core/tests/wrap_up_trash.rs` |
| SC-011 (063) | VALIDATOR | `crates/platevault-core/tests/home.rs`, `src/components/domain/project-next-step.test.ts` |
| SC-012 (063) | VALIDATOR | `crates/platevault-core/tests/apply_acceptance_069.rs` (offline-original fixture) |
| SC-013 (063) | VALIDATOR | `src/components/app/data-table.test.tsx` (long-list fixture) |
| SC-014 (063) | VALIDATOR | `crates/platevault-core/tests/planning_library/part_01.rs` |
| SC-015 (063) | BACKEND-ONLY | 063-clean-rebuild-contract/spec.md:304: a Library command error contract |
| LIB-FR-01 (064) | TEST-NEEDED | update `src/features/settings/setup-roles.test.tsx`: its header still calls Results optional, but the spec has two roles and no Results (`locations-scan.test.tsx` covers scan recovery only) |
| LIB-FR-02 (064) | VALIDATOR | `src/features/library/library.test.tsx` |
| LIB-FR-03 (064) | TEST-NEEDED | write `src/features/settings/activity-page.test.tsx` (indexing progress) |
| LIB-FR-04 (064) | BACKEND-ONLY | 064-library-inventory/spec.md:95: intake splits sessions by framing; validator `crates/platevault-core/tests/session_framing.rs` |
| LIB-FR-05 (064) | VALIDATOR | `src/components/app/evidence-list.test.tsx` |
| LIB-FR-12 (064) | TEST-NEEDED | write `src/features/library/correct-metadata.test.tsx` (regroup revision) |
| LIB-FR-16 (064) | TEST-NEEDED | write `src/features/library/sessions-page.test.tsx` (no Inbox, no confirm step) |
| LIB-FR-23 (064) | VALIDATOR | `src/components/domain/calibration-choices.test.tsx`, `src/features/projects/calibrate-tab.test.tsx` |
| LIB-FR-25 (064) | VALIDATOR | `src/features/library/calibration-import-masters.test.tsx` ("Used for and Better for" block); `calibration-choices.test.tsx` covers the pin offer only |
| LIB-FR-32 (064) | TEST-NEEDED | write a case in `src/features/settings/setup-roles.test.tsx` that offers only Captures and Calibration (`locations-footprint.test.tsx` has two footprint-read tests and no role assertion) |
| PRJ-FR-02 (065) | VALIDATOR | `src/features/projects/project-page.test.tsx` ("Subjects and rigs…": editing subjects and rigs sends `project_add_sessions` and `project_remove_sessions` never). It does not test hidden goals coming back when a subject is re-added or re-pointed |
| PRJ-FR-04 (065) | VALIDATOR | `src/features/projects/sessions-tab.test.tsx`, `crates/persistence/library/tests/project_progress.rs` |
| PRJ-FR-28 (065) | VALIDATOR | `src/features/projects/view-tab.test.tsx` |
| PRJ-FR-31 (065) | VALIDATOR | `crates/app/projects/tests/group_queries.rs` (grouping by rig and framing) |
| VSEL-FR-02 (066) | VALIDATOR | `src/features/projects/sessions-tab.test.tsx` |
| VSEL-FR-15 (066) | VALIDATOR | `src/features/projects/sessions-tab-count.test.ts` |
| PIX-FR-04 (067) | VALIDATOR | `src/features/review/pixels.test.ts`, `crates/platevault-pixels/tests/display.rs` |
| PIX-FR-08 (067) | VALIDATOR | `src/features/review/threshold.test.ts` |
| PIX-FR-12 (067) | VALIDATOR | `crates/platevault-core/tests/frame_display.rs` (`thumbnail_cached_by_sha_and_redecoded_on_change`: the thumbnail's `sha256` equals the frame digest, and a digest change decodes it again); `src/components/domain/frame-thumbnails.test.tsx` covers the states only |
| PIX-FR-19 (067) | TEST-NEEDED | write the noise tests of PIX-AC-23 to PIX-AC-27 in `crates/platevault-pixels/tests/measure.rs` (the noise estimator is in `measure.rs`; `display.rs` has no noise test, and no test checks the PIX-FR-19 estimator properties; the golden file `crates/platevault-pixels/tests/golden/measure-v1.txt` pins one `background_noise` value only) |
| PIX-FR-20 (067) | NOT-UI | 067-frame-review/spec.md: definition fixed 2026-12-28 (PIX-AC-43 to PIX-AC-47); crate #2927, storage, wire and the SessionPlots series and table cell in afklk part 2 |
| PIX-FR-21 (067) | BACKEND-ONLY | 067-frame-review/spec.md:118: version of the method `platevault.stars` |
| PIX-FR-22 (067) | TEST-NEEDED | write a case in `src/features/review/review-workspace.test.tsx` for the "undersampled" label below 2 px (no test or source file holds that word) |
| PIX-FR-24 (067) | BACKEND-ONLY | 067-frame-review/spec.md:120: display-only debayer; validator `crates/platevault-pixels/tests/display.rs` |
| PIX-FR-25 (067) | BACKEND-ONLY | 067-frame-review/spec.md:121: block mean in the pixel crate; validator `crates/platevault-pixels/tests/display.rs` |
| PIX-FR-26 (067) | BACKEND-ONLY | 067-frame-review/spec.md:122: auto-stretch in the pixel crate; validator `crates/platevault-pixels/tests/display.rs` |
| PIX-FR-27 (067) | BACKEND-ONLY | 067-frame-review/spec.md:123: plane statistics pass; validator `crates/platevault-pixels/tests/display.rs` |
| PIX-FR-28 (067) | BACKEND-ONLY | 067-frame-review/spec.md:124: fused render pass, thread pool; validator `crates/platevault-pixels/tests/display.rs` |
| PIX-FR-29 (067) | NOT-UI | 067-frame-review/spec.md:125: time-budget targets for the benchmark guard astro_plan-1fxjf |
| PIX-FR-30 (067) | BACKEND-ONLY | 067-frame-review/spec.md:126: tile type; validator `crates/platevault-pixels/tests/display.rs` |
| PIX-FR-31 (067) | BACKEND-ONLY | 067-frame-review/spec.md:127: compile_fail doctest in `crates/platevault-pixels/src/display.rs` |
| PIX-FR-23 (067) | TEST-NEEDED | write a case in `src/app/shell.test.tsx` for Review keys in the `?` dialog (its dialog test lists the go-to keys only) |
| CAL-FR-04 (068) | TEST-NEEDED | write `src/components/domain/calibration-model.test.ts` (master flat vs raw flats) |
| CAL-FR-09 (068) | VALIDATOR | `src/features/projects/calibrate-tab.test.tsx` |
| CAL-FR-17 (068) | VALIDATOR | `src/features/library/calibration-page.test.tsx` |
| CAL-FR-19 (068) | VALIDATOR | `crates/platevault-core/tests/calibration_rules.rs` (`flats_need_the_same_channel_and_a_known_optical_train`); the Matching page test shows thresholds, not the hard checks; the cited test covers channel and optical train only, with no rig-version or sensor-size case |
| CAL-FR-20 (068) | VALIDATOR | `crates/platevault-core/tests/session_framing.rs` (rotation thresholds) |
| CAL-FR-28 (068) | BACKEND-ONLY | 068-calibration-inputs/spec.md:109: detection never reads the role; validator `crates/platevault-core/tests/session_calibration.rs` |
| PREP-FR-06 (069) | TEST-NEEDED | write `src/features/projects/apply-review.test.tsx` (processing location) |
| PREP-FR-09 (069) | TEST-NEEDED | write the Running, Applied, Failed and Canceled states in `src/features/projects/apply-sheet.test.tsx` (`operation-panel.test.tsx` covers the controls only) |
| PREP-FR-15 (069) | VALIDATOR | `src/features/projects/apply-sheet.refusals.test.tsx` |
| PREP-FR-16 (069) | VALIDATOR | `crates/platevault-core/tests/view_layout.rs` (`a_group_folder_carries_its_keyword_only_for_its_kind` asserts `GROUP_RedCat` and `PANEL_Panel-2`; later cases assert the `GROUP_RedCat/NIGHT_…/Lights` and `Flats/Ha` folders) |
| PREP-FR-17 (069) | VALIDATOR | `crates/platevault-core/src/apply/tests.rs` (Siril sets are symlinks, PREP-AC-03/08); the layout folders `lights/`, `flats/`, `darks/`, `biases/` are built in `apply/plan.rs` and have no test of their own |
| PREP-FR-22 (069) | VALIDATOR | `crates/platevault-core/src/project_folder/tests.rs` |
| PREP-FR-23 (069) | TEST-NEEDED | extend `crates/platevault-core/src/link_probe/tests.rs`: its 2 tests check one folder with no sources (symlink Available, hard link, `other_volume` false) and that the probe leaves no file. No case covers a different volume, a removable or network volume, or a refused symlink (PREP-AC-44, 46) |
| RES-FR-07 (070) | VALIDATOR | `src/features/projects/output-tab.test.tsx` |
| RES-FR-08 (070) | VALIDATOR | `src/features/projects/output-tab.test.tsx` |
| RES-FR-11 (070) | VALIDATOR | `crates/platevault-core/tests/project_output/part_01.rs` |
| STO-FR-01 (071) | VALIDATOR | `src/features/projects/wrap-up-clean-up.test.tsx` |
| STO-FR-04 (071) | VALIDATOR | `src/features/projects/wrap-up-clean-up.test.tsx` (review of what goes to the Trash); `clean-up-session.test.ts` covers the opening stamp only |
| STO-FR-07 (071) | VALIDATOR | `crates/platevault-core/tests/custody.rs` (`transfer_rereads_destination_and_retains_source_on_mismatch` asserts the destination re-read, `DestinationMismatch`, source kept, nothing trashed; `source_drift_retains_both_versions`) |
| STO-FR-08 (071) | VALIDATOR | `crates/platevault-core/tests/project_apply/part_01.rs` (`an_offline_original_refuses_apply_and_changes_nothing`), `crates/platevault-core/tests/custody.rs` (`journal_resumes_after_interruption_without_filename_presence`), `src/features/projects/apply-sheet.unresolved.test.tsx` (offline input actions). No test asserts that totals and membership are kept after a disconnect |
| STO-FR-16 (071) | VALIDATOR | `crates/platevault-core/tests/wrap_up_trash.rs`, `src/features/projects/wrap-up-menu.test.tsx` |
| PLAN-FR-02 (072) | VALIDATOR | `src/features/settings/matching-page.test.tsx`, `src/features/targets/planned-calendar.test.tsx` |
| PLAN-FR-03 (072) | VALIDATOR | `src/features/settings/sites-page.test.tsx` |
| PLAN-FR-07 (072) | TEST-NEEDED | write `src/features/settings/reminder-settings.test.tsx` (permission denial) |
| PLAN-FR-10 (072) | VALIDATOR | `crates/platevault-core/tests/planning_project.rs` (Open in Planner) |

## JOURNEY-ONLY rows after the per-row read (astro_plan-jpak2.16, part 2)

Each of the 68 rows was read against its spec line. VALIDATOR names existing test files matched by subject and file name; assertions were not read per row (same limit as above). Paths were checked to exist. TEST-NEEDED names the file to write or extend. BACKEND-ONLY names the Rust test or says the behaviour sits below the UI. NOT-UI means the spec line states a principle, scope or target with nothing to test.

Counts: VALIDATOR 39, TEST-NEEDED 4, BACKEND-ONLY 17, NOT-UI 8

| Id | Class | Validator or reason |
| --- | --- | --- |
| FR-002 | VALIDATOR | crates/platevault-core/tests/session_framing.rs |
| FR-004 | VALIDATOR | apps/desktop-ui/src/features/projects/apply-sheet.unresolved.test.tsx, crates/platevault-core/tests/apply_unresolved.rs |
| FR-008 | VALIDATOR | crates/platevault-core/tests/measurement_import.rs, apps/desktop-ui/src/features/review/import-measurements.test.tsx |
| FR-011 | VALIDATOR | crates/platevault-core/tests/archive_destinations.rs, apps/desktop-ui/src/features/projects/wrap-up-archive.test.tsx |
| FR-013 | VALIDATOR | apps/desktop-ui/src/features/projects/new-project-dialog.test.tsx, apps/desktop-ui/src/features/projects/project-page.test.tsx |
| FR-014 | VALIDATOR | apps/desktop-ui/src/features/settings/sites-page.test.tsx, apps/desktop-ui/src/features/settings/reminders-activity.test.tsx |
| FR-015 | NOT-UI | product principle (local-first, no account); no UI behaviour to test |
| FR-016 | NOT-UI | rebuild-process rule (old app stays recoverable); no UI behaviour |
| FR-017 | VALIDATOR | crates/platevault-core/tests/custody.rs, crates/platevault-core/tests/content_verify_scan.rs |
| FR-019 | VALIDATOR | apps/desktop-ui/src/features/projects/sessions-tab.test.tsx, apps/desktop-ui/src/features/projects/sessions-tab-count.test.ts |
| FR-021 | VALIDATOR | apps/desktop-ui/src/features/projects/wrap-up-clean-up.test.tsx, apps/desktop-ui/src/features/library/library-cleanup.test.tsx |
| FR-023 | VALIDATOR | apps/desktop-ui/src/features/projects/no-folder-wording.test.ts, apps/desktop-ui/src/components/domain/goal-fields.test.ts |
| FR-025 | VALIDATOR | apps/desktop-ui/src/components/app/actions.test.tsx |
| FR-030 | VALIDATOR | apps/desktop-ui/src/i18n-scan-wording.test.ts, apps/desktop-ui/src/lib/copy-rule.test.tsx |
| FR-031 | VALIDATOR | apps/desktop-ui/src/components/app/row-actions.test.tsx, apps/desktop-ui/e2e/j42-keyboard.spec.ts |
| FR-040 | VALIDATOR | apps/desktop-ui/src/messages-keys.test.ts, apps/desktop-ui/src/lib/catalogue-translated.test.ts |
| FR-041 | TEST-NEEDED | no test found for the 1280x640 minimum or the off-screen restore; window config is Tauri-side (desktop shell); needs a Rust test of the restore clamp |
| FR-033 | VALIDATOR | apps/desktop-ui/src/features/projects/project-page.test.tsx ("Sessions groups": mark a panel, Split group); `sessions-tab.test.tsx` does not test groups |
| FR-034 | VALIDATOR | apps/desktop-ui/src/features/projects/apply-gate.test.ts, crates/platevault-core/tests/apply_final_gate.rs |
| FR-035 | VALIDATOR | apps/desktop-ui/src/features/projects/calibrate-tab.test.tsx, apps/desktop-ui/src/features/library/session-calibration.test.tsx |
| FR-036 | TEST-NEEDED | no UI test of Duplicate; add to apps/desktop-ui/src/features/projects/projects-row-menu.test.tsx |
| SC-001 | NOT-UI | journey-coverage measure over docs/journeys, not behaviour |
| SC-002 | BACKEND-ONLY | crates/platevault-core/tests/content_verify_scan.rs, crates/platevault-core/tests/import.rs |
| SC-003 | VALIDATOR | crates/platevault-core/tests/apply_unresolved.rs |
| SC-004 | VALIDATOR | crates/platevault-core/tests/project_acceptance.rs |
| SC-005 | BACKEND-ONLY | crates/platevault-core/tests/frame_display.rs |
| SC-007 | BACKEND-ONLY | crates/platevault-core/tests/archive_destinations.rs |
| SC-008 | VALIDATOR | apps/desktop-ui/src/components/app/evidence-list.test.tsx, crates/platevault-core/tests/measurement_import.rs |
| SC-009 | BACKEND-ONLY | crates/platevault-core/tests/grouping_membership_r5.rs |
| SC-010 | BACKEND-ONLY | crates/platevault-core/tests/wrap_up_trash.rs |
| LIB-FR-10 | NOT-UI | ownership statement between features (PV-LIB vs PV-PLAN); no behaviour |
| LIB-FR-11 | VALIDATOR | apps/desktop-ui/src/api/save-inputs.test.ts, apps/desktop-ui/src/api/changes.test.tsx |
| LIB-FR-14 | NOT-UI | build-profile rule for the Tauri MCP bridge; checked by the release gate (jpak2.3), not by a UI test |
| LIB-FR-19 | BACKEND-ONLY | crates/platevault-core/src/inventory/identity/tests.rs (network volume flag); row display is in apps/desktop-ui/src/features/settings/locations-scan.test.tsx |
| LIB-FR-29 | VALIDATOR | apps/desktop-ui/src/features/library/session-calibration.test.tsx |
| LIB-FR-30 | BACKEND-ONLY | field identifier in the Library refusal; Rust refusal tests under crates/platevault-core/tests/library.rs |
| PRJ-FR-05 | BACKEND-ONLY | crates/platevault-core/tests/project_acceptance.rs (no file change before Apply) |
| PRJ-FR-06 | VALIDATOR | apps/desktop-ui/src/features/projects/sessions-tab.test.tsx |
| PRJ-FR-11 | VALIDATOR | apps/desktop-ui/src/features/projects/project-page.test.tsx |
| PRJ-FR-12 | VALIDATOR | apps/desktop-ui/src/features/settings/goal-templates-page.test.tsx (deadline, band, season rule, Finish-by), apps/desktop-ui/src/features/settings/settings.test.tsx (lists the built-in goals, duplicates a template). Partial: no test deletes a template or creates one from blank |
| PRJ-FR-16 | TEST-NEEDED | no test for Trashed records hidden from Project, totals and Home; extend apps/desktop-ui/src/features/projects/projects.test.tsx |
| PRJ-FR-21 | VALIDATOR | apps/desktop-ui/src/features/projects/no-folder-wording.test.ts, apps/desktop-ui/src/components/domain/goal-fields.test.ts |
| PRJ-FR-30 | TEST-NEEDED | no Duplicate test; add to apps/desktop-ui/src/features/projects/projects-row-menu.test.tsx (same gap as FR-036) |
| VSEL-FR-01 | VALIDATOR | apps/desktop-ui/src/features/projects/session-picker.test.tsx |
| VSEL-FR-13 | VALIDATOR | apps/desktop-ui/src/features/projects/pending-and-leftovers.test.tsx, apps/desktop-ui/src/api/save-inputs.test.ts |
| VSEL-FR-20 | VALIDATOR | apps/desktop-ui/src/features/projects/pending-and-leftovers.test.tsx |
| PIX-FR-07 | VALIDATOR | apps/desktop-ui/src/features/review/import-measurements.test.tsx, crates/platevault-core/tests/measurement_import.rs |
| CAL-FR-01 | VALIDATOR | apps/desktop-ui/src/features/library/calibration-page.test.tsx, apps/desktop-ui/src/features/library/calibration-raw-sets.test.tsx |
| CAL-FR-22 | VALIDATOR | crates/platevault-core/tests/calibration_rules.rs, apps/desktop-ui/src/components/domain/mixed-darks-notice.test.tsx |
| CAL-FR-23 | VALIDATOR | apps/desktop-ui/src/components/domain/view-folder-tree.test.tsx, apps/desktop-ui/src/features/projects/calibrate-tab.test.tsx |
| CAL-FR-29 | NOT-UI | code-structure target (one source for kind spellings); no UI behaviour. Dark flats do not exist, so nothing to test |
| PREP-FR-07 | BACKEND-ONLY | crates/platevault-core/src/apply/files/tests.rs, crates/app/projects/src/project_setup/tests.rs (Processing/ outside View/) |
| PREP-FR-08 | VALIDATOR | apps/desktop-ui/src/features/projects/apply-sheet.review.test.tsx |
| PREP-FR-19 | BACKEND-ONLY | crates/platevault-core/src/apply/files/tests.rs (entry naming, suffix) |
| PREP-FR-20 | BACKEND-ONLY | crates/platevault-core/tests/profile_corrections.rs; UI side apps/desktop-ui/src/features/projects/apply-sheet.corrected.test.tsx |
| PREP-FR-21 | BACKEND-ONLY | spec is guide evidence for header keys; tests in crates/persistence/sessions/src/repositories/calibration_sessions/handoff/tests.rs |
| RES-FR-02 | VALIDATOR | apps/desktop-ui/src/features/projects/output-tab.test.tsx |
| RES-FR-06 | BACKEND-ONLY | Output/ is a plain folder, no location role; crates/app/projects/src/project_setup/tests.rs |
| STO-FR-03 | BACKEND-ONLY | crates/platevault-core/tests/custody.rs, crates/platevault-core/tests/wrap_up_trash.rs |
| STO-FR-11 | NOT-UI | statement that no Storage surface exists; the route list is checked by apps/desktop-ui/src/lib/route-contract.test.ts |
| STO-FR-12 | BACKEND-ONLY | crates/platevault-core/tests/apply_noreplace.rs, crates/platevault-core/tests/apply_exfat.rs |
| STO-FR-14 | VALIDATOR | apps/desktop-ui/src/features/projects/wrap-up-clean-up.test.tsx, crates/platevault-core/tests/wrap_up_trash.rs |
| STO-FR-15 | BACKEND-ONLY | crates/platevault-core/tests/wrap_up_trash.rs, crates/platevault-core/tests/library_cleanup.rs |
| PLAN-FR-01 | VALIDATOR | apps/desktop-ui/src/features/settings/sites-page.test.tsx |
| PLAN-FR-04 | VALIDATOR | apps/desktop-ui/src/features/targets/targets.test.tsx (Planned view: the Export calendar dialog shows the file name and the window count over seven nights, and sends `planning_export_plan_calendar` with the reviewed digest). The site and time zone lines are not asserted |
| PLAN-FR-05 | NOT-UI | scope statement (astronomical only, no weather or account); nothing to test |
| PLAN-FR-08 | BACKEND-ONLY | crates/platevault-core/tests/planning_windows.rs |
| PLAN-FR-09 | VALIDATOR | crates/platevault-core/tests/planning_project.rs, apps/desktop-ui/src/features/targets/target.projects.test.tsx |

# Frontend requirement map, specs 063 to 072

Bead: astro_plan-jpak2.9, the deliverable of acceptance criterion 2 of astro-plan-ocyuc. It maps each requirement id in `specs/063-*` to `specs/072-*` (`spec.md`) to the desktop-ui code that cites it and the tests and journeys that cite it. Base: `origin/main` at `b68836ad9`.

## How the table was built

The table is generated, not hand-judged. A script took every `FR-nnn`, `<PREFIX>-FR-nn` and `SC-nn` id at the start of a line in those ten `spec.md` files (285 ids), then searched these roots for the same id as a whole word:

- `apps/desktop-ui/src`, `apps/desktop-ui/e2e` and `apps/desktop-ui/scripts`
- `crates/e2e-tests`
- `docs/journeys`

A file counts as a validator when its name ends in `.test.ts(x)` or `.spec.ts`, or it sits under `apps/desktop-ui/e2e` or `crates/e2e-tests/tests`. Any other file under `apps/desktop-ui/src` counts as code. Journeys are the `docs/journeys/J<nn>-*` folders.

The surface route comes from the cited file's path, through a prefix table (for example `features/projects` gives `/projects` and `/projects/$projectId`). The routes themselves are in `apps/desktop-ui/src/routes.tsx` (`appPages`, `settingsPages`, `setupPages`, `importRoute`). A file under `components/` or `app/` is shown as a shared component or the app shell, because it is not tied to one route.

## Status values

| Status | Meaning |
| --- | --- |
| covered | Code and a test both cite the id. |
| GAP-V | Code cites the id, no test does. Named in bead astro_plan-jpak2.16. |
| JOURNEY-ONLY | No code or test cites the id, a journey does. The requirement may be backend-only. Not classified yet (astro_plan-jpak2.16). |
| UNCITED | Nothing cites the id. Not classified yet (astro_plan-jpak2.16). |
| WITHDRAWN | The requirement text, within its first 140 characters, contains the word "Withdrawn". |
| TOKEN-covered, TOKEN-GAP-V | Spec 063 only. See the limits. |

## Limits

- A citation proves the id appears in a file, not that the file implements or tests the requirement. One test file can cite an id in a comment only. The reviewer spot-check checks the cell against the file.
- Spec 063 ids are unprefixed (`FR-001`). Older specs use the same bare form, so a bare match in code or a test can belong to another spec. Every 063 row that has a citation is marked TOKEN-.
- The map does not decide which requirements are UI-bearing. UNCITED and JOURNEY-ONLY rows stay open until astro_plan-jpak2.16 reads each requirement.
- Only the first two files per cell are listed, and the surface column lists up to three routes.
- A journey id lists the journeys whose files contain the requirement id. Journey results are not read here.
- The ids in a row are the first token of a requirement line. A requirement defined inside a table cell, or a line that starts differently, is not in the map.
- Feature parity beyond route names is not assessed here. The legacy-only feature list was a separate owner decision (astro_plan-jpak2.8).

An earlier, separate review of journey traces is `docs/reviews/2026-12-10-spec-coverage-064-072.md`. It measures which requirements journeys trace, not which code and tests cite them.

## Totals

| Status | Rows |
| --- | --- |
| covered | 89 |
| TOKEN-covered | 19 |
| GAP-V | 40 |
| TOKEN-GAP-V | 4 |
| JOURNEY-ONLY | 68 |
| UNCITED | 40 |
| WITHDRAWN | 25 |
| Total | 285 |

## Rows

## 063 clean rebuild contract

JOURNEY-ONLY 30, TOKEN-GAP-V 4, TOKEN-covered 19, UNCITED 23.

| Requirement | Surface route | Code that cites it | Validator that cites it | Journeys citing it | Status |
| --- | --- | --- | --- | --- | --- |
| FR-001 | shared component<br>/sessions/$sessionId | `src/components/app/walk.tsx`<br>`src/components/templates/dock.ts`<br>+1 more | `src/features/library/frame-type-suggestions.test.tsx`<br>`e2e-tests/onboarding_journey.rs` | J02, J03, J04, J08, J09, J18, J19 | TOKEN-covered |
| FR-002 | none | none | none | J02, J09, J18, J19 | JOURNEY-ONLY |
| FR-003 | shared component<br>no route (lib, api or script) | `src/components/templates/dock.ts`<br>`src/main.tsx` | `e2e-tests/onboarding_journey.rs` | J02, J03, J09, J10, J11, J18, J40 | TOKEN-covered |
| FR-004 | none | none | `e2e-tests/onboarding_journey.rs` | J01, J02, J04, J05, J06, J07, J08, J10, J11 | JOURNEY-ONLY |
| FR-005 | shared component<br>no route (lib, api or script) | `src/components/templates/dock.ts`<br>`src/lib/route-contract.ts` | `src/lib/route-contract.test.ts`<br>`src/routes-search.test.ts` | J01, J02, J03, J04, J09, J18 | TOKEN-covered |
| FR-006 | app shell<br>/sessions/$sessionId | `src/app/splash.tsx`<br>`src/features/library/frame-type-suggestions.tsx` | `src/features/library/frame-type-suggestions.test.tsx`<br>`e2e-tests/common/helpers.rs`<br>+2 more | J02, J09 | TOKEN-covered |
| FR-007 | /sessions/$sessionId<br>/settings/* | `src/features/library/frame-type-suggestions.tsx`<br>`src/features/settings/language-field.tsx` | `src/features/settings/language-field.test.tsx`<br>`e2e-tests/common/app.rs`<br>+2 more | J09, J40 | TOKEN-covered |
| FR-008 | none | none | `e2e-tests/common/app.rs` | J09, J16 | JOURNEY-ONLY |
| FR-009 | shared component<br>/sessions/$sessionId<br>no route (lib, api or script) | `src/components/templates/detail-panel.tsx`<br>`src/features/library/frame-type-suggestions.tsx`<br>+1 more | `src/lib/route-contract.test.ts`<br>`e2e-tests/targets_journeys.rs` | J02, J09, J34 | TOKEN-covered |
| FR-010 | /sessions/$sessionId | `src/features/library/frame-type-suggestions.tsx` | `src/features/library/frame-type-suggestions.test.tsx` | none | TOKEN-covered |
| FR-011 | none | none | none | J05, J28, J30, J34 | JOURNEY-ONLY |
| FR-012 | /sessions/$sessionId<br>/targets, /targets/$targetId | `src/features/library/frame-type-suggestions.tsx`<br>`src/features/targets/targets.tsx` | `src/features/library/frame-type-suggestions.test.tsx` | J16, J19, J32 | TOKEN-covered |
| FR-013 | none | none | none | J16, J29 | JOURNEY-ONLY |
| FR-014 | none | none | none | J02, J03, J29 | JOURNEY-ONLY |
| FR-015 | none | none | `e2e-tests/common/fixtures.rs`<br>`e2e-tests/common/helpers.rs`<br>+1 more | J02, J03, J19, J29 | JOURNEY-ONLY |
| FR-016 | none | none | `e2e-tests/inbox_ui_journeys.rs` | J02 | JOURNEY-ONLY |
| FR-017 | none | none | `e2e-tests/inbox_ui_journeys.rs` | J02, J22, J31 | JOURNEY-ONLY |
| FR-018 | none | none | none | none | UNCITED |
| FR-019 | none | none | `e2e-tests/inbox_ui_journeys.rs` | J02, J03 | JOURNEY-ONLY |
| FR-020 | / | `src/features/library/home-page.tsx` | `e2e-tests/inbox_ui_journeys.rs` | J18, J43 | TOKEN-covered |
| FR-021 | none | none | none | J06, J34 | JOURNEY-ONLY |
| FR-022 | /projects, /projects/$projectId | `src/features/projects/wrap-up-flow.tsx` | none | J02, J03, J05, J06, J27, J34 | TOKEN-GAP-V |
| FR-023 | none | none | none | J02, J05, J14, J18, J20, J21, J29 | JOURNEY-ONLY |
| FR-024 | /projects, /projects/$projectId | `src/features/projects/wrap-up-flow.tsx` | none | J06, J11, J27, J28, J34, J39, J42 | TOKEN-GAP-V |
| FR-044 | none | none | none | none | UNCITED |
| FR-044 | none | none | none | none | UNCITED |
| FR-044 | none | none | none | none | UNCITED |
| FR-044 | none | none | none | none | UNCITED |
| FR-044 | none | none | none | none | UNCITED |
| FR-044 | none | none | none | none | UNCITED |
| FR-044 | none | none | none | none | UNCITED |
| FR-044 | none | none | none | none | UNCITED |
| FR-044 | none | none | none | none | UNCITED |
| FR-044 | none | none | none | none | UNCITED |
| FR-044 | none | none | none | none | UNCITED |
| FR-044 | none | none | none | none | UNCITED |
| FR-045 | none | none | none | none | UNCITED |
| FR-045 | none | none | none | none | UNCITED |
| FR-025 | none | none | none | J02, J42 | JOURNEY-ONLY |
| FR-026 | /activity | `src/features/settings/activity-page.tsx` | none | J11, J13, J42 | TOKEN-GAP-V |
| FR-027 | /sessions, /sessions/$sessionId | `src/features/library/session-facts.tsx` | none | J42 | TOKEN-GAP-V |
| FR-028 | /sessions, /sessions/$sessionId | `src/features/library/session-dock.tsx`<br>`src/features/library/sessions-page.tsx` | `src/features/library/library.test.tsx` | J04, J13 | TOKEN-covered |
| FR-029 | app shell<br>shared component<br>/import | `src/app/preferences.ts`<br>`src/components/app/reversible.ts`<br>+11 more | `src/components/app/reversible.test.ts`<br>`src/features/library/import-undo.test.tsx`<br>+7 more | J17, J22, J39, J43 | TOKEN-covered |
| FR-030 | none | none | none | J17, J40 | JOURNEY-ONLY |
| FR-031 | none | none | `e2e-tests/onboarding_journey.rs` | J16, J17, J42 | JOURNEY-ONLY |
| FR-032 | /settings/* | `src/features/settings/software-update-page.tsx` | `src/features/library/library.test.tsx`<br>`src/features/library/sessions-equipment.test.tsx`<br>+1 more | J01, J17, J19, J32, J37, J38, J39, J43 | TOKEN-covered |
| FR-032 | /settings/* | `src/features/settings/software-update-page.tsx` | `src/features/library/library.test.tsx`<br>`src/features/library/sessions-equipment.test.tsx`<br>+1 more | J01, J17, J19, J32, J37, J38, J39, J43 | TOKEN-covered |
| FR-037 | app shell<br>/sessions/$sessionId (review) | `src/app/shortcuts.tsx`<br>`src/features/review/keys.ts` | `src/features/review/keys.test.ts`<br>`src/features/review/review-workspace.test.tsx` | J38, J42 | TOKEN-covered |
| FR-038 | shared component | `src/components/app/notification-history.ts` | `src/app/status-bar.test.tsx` | J13, J38, J40, J43 | TOKEN-covered |
| FR-039 | /import<br>/activity | `src/features/library/ingestions.tsx`<br>`src/features/settings/activity-page.tsx` | `src/features/library/library.test.tsx`<br>`src/features/settings/reminders-activity.test.tsx` | J38 | TOKEN-covered |
| FR-040 | none | none | none | J38, J40 | JOURNEY-ONLY |
| FR-041 | none | none | none | J40 | JOURNEY-ONLY |
| FR-042 | app shell<br>/sessions/$sessionId (review)<br>no route (lib, api or script) | `src/app/command-palette.tsx`<br>`src/app/navigation.ts`<br>+3 more | `src/app/shell.test.tsx`<br>`src/features/review/review-workspace.test.tsx`<br>+1 more | J16, J32, J40, J42 | TOKEN-covered |
| FR-042 | app shell<br>/sessions/$sessionId (review)<br>no route (lib, api or script) | `src/app/command-palette.tsx`<br>`src/app/navigation.ts`<br>+3 more | `src/app/shell.test.tsx`<br>`src/features/review/review-workspace.test.tsx`<br>+1 more | J16, J32, J40, J42 | TOKEN-covered |
| FR-042 | app shell<br>/sessions/$sessionId (review)<br>no route (lib, api or script) | `src/app/command-palette.tsx`<br>`src/app/navigation.ts`<br>+3 more | `src/app/shell.test.tsx`<br>`src/features/review/review-workspace.test.tsx`<br>+1 more | J16, J32, J40, J42 | TOKEN-covered |
| FR-043 | none | none | none | none | UNCITED |
| FR-043 | none | none | none | none | UNCITED |
| FR-033 | none | none | none | J14, J20, J21 | JOURNEY-ONLY |
| FR-034 | none | none | none | J14, J20, J21 | JOURNEY-ONLY |
| FR-035 | none | none | none | J14, J20, J21 | JOURNEY-ONLY |
| FR-036 | none | none | none | J34 | JOURNEY-ONLY |
| SC-001 | none | none | none | J02 | JOURNEY-ONLY |
| SC-002 | none | none | none | J19, J31, J32, J37, J42 | JOURNEY-ONLY |
| SC-003 | none | none | none | J07 | JOURNEY-ONLY |
| SC-004 | none | none | none | J02 | JOURNEY-ONLY |
| SC-005 | none | none | none | J22 | JOURNEY-ONLY |
| SC-006 | none | none | none | none | UNCITED |
| SC-007 | none | none | none | J02, J28 | JOURNEY-ONLY |
| SC-008 | none | none | none | J02, J03 | JOURNEY-ONLY |
| SC-009 | none | none | none | J02, J13, J17 | JOURNEY-ONLY |
| SC-010 | none | none | none | J02, J34 | JOURNEY-ONLY |
| SC-011 | none | none | none | none | UNCITED |
| SC-012 | none | none | none | none | UNCITED |
| SC-013 | none | none | none | none | UNCITED |
| SC-014 | none | none | none | none | UNCITED |
| SC-015 | none | none | none | none | UNCITED |

## 064 library inventory

GAP-V 9, JOURNEY-ONLY 6, UNCITED 1, covered 16.

| Requirement | Surface route | Code that cites it | Validator that cites it | Journeys citing it | Status |
| --- | --- | --- | --- | --- | --- |
| LIB-FR-01 | app shell<br>/settings/*<br>/setup | `src/app/shell.tsx`<br>`src/features/settings/locations-page.tsx`<br>+3 more | none | J01, J18, J19, J31 | GAP-V |
| LIB-FR-02 | /import | `src/features/library/import-source.tsx` | none | J01, J03, J19, J28, J31 | GAP-V |
| LIB-FR-03 | /activity<br>/setup | `src/features/settings/activity-page.tsx`<br>`src/features/settings/setup-pages.tsx` | none | J03, J18, J19, J32, J39, J43 | GAP-V |
| LIB-FR-04 | /sessions/$sessionId<br>/sessions, /sessions/$sessionId | `src/features/library/correct-metadata.tsx`<br>`src/features/library/session-page.tsx` | none | J19, J31, J33 | GAP-V |
| LIB-FR-05 | no route (lib, api or script)<br>shared component<br>/sessions, /sessions/$sessionId | `src/api/equipment.ts`<br>`src/components/app/evidence-list.tsx`<br>+1 more | none | J15, J18, J19, J28, J31, J37, J43 | GAP-V |
| LIB-FR-06 | /settings/* | `src/features/settings/locations.tsx` | `src/features/settings/locations-scan.test.tsx` | J19 | covered |
| LIB-FR-07 | shared component<br>/sessions, /sessions/$sessionId<br>/settings/* | `src/components/app/status.tsx`<br>`src/features/library/session-page.tsx`<br>+1 more | `src/features/library/library.test.tsx`<br>`src/features/settings/locations-scan.test.tsx` | J01, J19, J38 | covered |
| LIB-FR-08 | shared component<br>/targets, /targets/$targetId | `src/components/app/data.tsx`<br>`src/features/targets/coverage.ts`<br>+1 more | `src/features/targets/target.projects.test.tsx` | J14, J20, J25 | covered |
| LIB-FR-09 | /sessions, /sessions/$sessionId<br>/sessions/$sessionId (review) | `src/features/library/session-page.tsx`<br>`src/features/review/model.ts`<br>+1 more | `src/features/review/model.test.ts`<br>`src/features/review/review-workspace.test.tsx` | J19, J22, J31, J44 | covered |
| LIB-FR-10 | none | none | none | J13, J15, J18, J19, J20, J31, J32 | JOURNEY-ONLY |
| LIB-FR-11 | none | none | none | J15, J19 | JOURNEY-ONLY |
| LIB-FR-12 | shared component<br>/activity | `src/components/domain/readiness-badge.tsx`<br>`src/features/settings/activity-page.tsx` | none | J19, J23, J37 | GAP-V |
| LIB-FR-13 | /settings/*<br>/targets, /targets/$targetId | `src/features/settings/target-lookup-page.tsx`<br>`src/features/targets/coordinate-search.tsx`<br>+1 more | `src/features/targets/t2-coordinate-search.test.tsx` | J09, J35 | covered |
| LIB-FR-14 | none | none | none | none | JOURNEY-ONLY |
| LIB-FR-15 | /settings/* | `src/features/settings/locations.tsx` | `src/features/settings/retire-location.test.tsx` | J01, J28 | covered |
| LIB-FR-16 | /sessions, /sessions/$sessionId | `src/features/library/session-page.tsx`<br>`src/features/library/sessions-page.tsx` | none | J01, J04, J18, J31 | GAP-V |
| LIB-FR-17 | /sessions<br>/sessions (shared library parts)<br>/sessions, /sessions/$sessionId | `src/features/library/add-to-project.tsx`<br>`src/features/library/create-project.ts`<br>+2 more | `src/features/library/library.test.tsx`<br>`src/features/library/t2-session-actions.test.tsx` | J04, J14, J19, J20, J21, J22, J24, J28, J31, J32, J37, J38 | covered |
| LIB-FR-18 | /sessions (shared library parts)<br>/sessions, /sessions/$sessionId<br>/projects, /projects/$projectId | `src/features/library/queries.ts`<br>`src/features/library/sessions-page.tsx`<br>+2 more | `src/features/projects/project-page.test.tsx` | J34, J39, J44 | covered |
| LIB-FR-19 | none | none | none | J19, J31 | JOURNEY-ONLY |
| LIB-FR-20 | /sessions, /sessions/$sessionId<br>/sessions/$sessionId (review) | `src/features/library/session-intake.tsx`<br>`src/features/review/queries.ts` | `src/features/library/library.test.tsx`<br>`src/routes.test.tsx` | J14, J18, J19, J20, J21, J22, J23, J31, J32, J33, J37, J43 | covered |
| LIB-FR-21 | no route (lib, api or script)<br>app shell<br>/settings/* | `src/api/app-info.ts`<br>`src/app/preferences.ts`<br>+9 more | `src/features/settings/locations-footprint.test.tsx`<br>`src/features/settings/settings.test.tsx` | J10, J17, J18, J40, J41, J42 | covered |
| LIB-FR-22 | shared component<br>/sessions/$sessionId/duplicates<br>/sessions (clean-up) | `src/components/domain/duplicates-badge.tsx`<br>`src/features/library/duplicates-review.tsx`<br>+3 more | `src/features/library/library.test.tsx`<br>`src/features/projects/project-page.test.tsx` | J04, J38, J39, J43 | covered |
| LIB-FR-23 | shared component<br>/sessions, /sessions/$sessionId<br>/projects, /projects/$projectId | `src/components/domain/calibration-choices.tsx`<br>`src/components/domain/calibration-model.ts`<br>+2 more | none | J08, J14, J15, J18, J19, J20, J21, J22, J23, J24, J28, J31, J32, J33, J37, J38, J42, J43 | GAP-V |
| LIB-FR-24 | /sessions/$sessionId<br>/import<br>/sessions, /sessions/$sessionId | `src/features/library/correct-metadata.tsx`<br>`src/features/library/import-review.tsx`<br>+3 more | `src/features/library/import-refusal.test.tsx`<br>`src/features/library/t2-import-split.test.tsx` | J18, J19, J31, J37 | covered |
| LIB-FR-25 | shared component | `src/components/domain/calibration-choices.tsx` | none | J23, J25, J28 | GAP-V |
| LIB-FR-26 | /import | `src/features/library/import-review.tsx` | `src/features/library/t2-import-camera.test.tsx` | J15, J19, J23 | covered |
| LIB-FR-27 | /settings/*<br>/setup | `src/features/settings/help-page.tsx`<br>`src/features/settings/setup-pages.tsx`<br>+1 more | `src/features/settings/settings.test.tsx` | J01, J18 | covered |
| LIB-FR-28 | /sessions/$sessionId | `src/features/library/edit-session.tsx` | `src/features/library/t2-session-actions.test.tsx` | J04, J09, J19, J34 | covered |
| LIB-FR-29 | none | none | none | J23 | JOURNEY-ONLY |
| LIB-FR-30 | none | none | none | J41 | JOURNEY-ONLY |
| LIB-FR-31 | /setup<br>no route (lib, api or script) | `src/features/settings/setup-pages.tsx`<br>`src/routes.tsx` | `src/features/settings/settings.test.tsx` | J01, J18, J19, J29 | covered |
| LIB-FR-32 | none | none | none | none | UNCITED |

## 065 project goals

GAP-V 4, JOURNEY-ONLY 7, WITHDRAWN 4, covered 17.

| Requirement | Surface route | Code that cites it | Validator that cites it | Journeys citing it | Status |
| --- | --- | --- | --- | --- | --- |
| PRJ-FR-01 | no route (lib, api or script)<br>/sessions (shared library parts)<br>/projects, /projects/$projectId | `src/api/equipment.ts`<br>`src/features/library/create-project.ts`<br>+3 more | `src/features/library/t2-session-actions.test.tsx`<br>`src/features/projects/new-project-dialog.test.tsx`<br>+3 more | J05, J14, J18, J20, J21, J33, J37 | covered |
| PRJ-FR-02 | /projects, /projects/$projectId | `src/features/projects/subjects-rigs-dialog.tsx` | none | J14, J20, J21, J33, J35, J37 | GAP-V |
| PRJ-FR-03 | shared component<br>/projects, /projects/$projectId<br>/settings/* | `src/components/domain/goal-fields.tsx`<br>`src/features/projects/goal-draft.ts`<br>+3 more | `src/components/domain/goal-fields.test.ts`<br>`src/features/projects/goal-draft.test.ts`<br>+2 more | J14, J20, J33, J41 | covered |
| PRJ-FR-04 | /settings/* | `src/features/settings/goal-templates-page.tsx` | none | J05, J14, J20, J21, J22, J25, J27, J29, J32 | GAP-V |
| PRJ-FR-05 | none | none | none | J05, J14, J20, J32, J33 | JOURNEY-ONLY |
| PRJ-FR-06 | none | none | `src/features/projects/sessions-tab.test.tsx` | J20 | JOURNEY-ONLY |
| PRJ-FR-07 | shared component<br>/projects, /projects/$projectId | `src/components/templates/parts.tsx`<br>`src/features/projects/planning-box.tsx`<br>+3 more | `src/features/projects/planning-box.test.tsx` | J05, J14, J18, J20, J21, J29, J32, J33, J34, J35, J41, J42 | covered |
| PRJ-FR-08 | /sessions (shared library parts) | `src/features/library/create-project.ts` | `src/features/library/t2-session-actions.test.tsx`<br>`src/features/projects/t2-session-prefill.test.tsx` | J05, J14, J18, J20, J21, J22, J25, J32, J33, J35, J37, J43 | covered |
| PRJ-FR-09 | /projects, /projects/$projectId | `src/features/projects/sessions-tab.tsx` | `src/features/projects/sessions-tab.test.tsx` | J14, J20, J21, J22, J25, J28, J32, J33, J34, J37, J42, J43 | covered |
| PRJ-FR-10 | none | none | none | none | WITHDRAWN |
| PRJ-FR-11 | none | none | `src/features/projects/project-page.test.tsx` | J20, J21 | JOURNEY-ONLY |
| PRJ-FR-12 | none | none | none | J20, J37, J41 | JOURNEY-ONLY |
| PRJ-FR-13 | none | none | none | none | WITHDRAWN |
| PRJ-FR-14 | app shell<br>shared component<br>/projects, /projects/$projectId | `src/app/catalogue/templates.tsx`<br>`src/components/app/status.tsx`<br>+3 more | `src/features/projects/wrap-up-menu.test.tsx` | J07, J20, J27, J28, J32, J33, J34, J39, J42, J44 | covered |
| PRJ-FR-15 | /projects, /projects/$projectId | `src/features/projects/wrap-up.tsx` | `src/features/projects/wrap-up-menu.test.tsx` | J07, J27, J34, J38, J39, J42, J44 | covered |
| PRJ-FR-16 | none | none | none | J33, J34, J44 | JOURNEY-ONLY |
| PRJ-FR-17 | no route (lib, api or script)<br>shared component<br>/ | `scripts/census.mjs`<br>`src/components/app/status.tsx`<br>+5 more | `src/features/library/home-page.test.tsx` | J01, J18, J19, J20, J29, J31, J32, J37, J38, J42, J43 | covered |
| PRJ-FR-18 | shared component<br>/<br>/projects, /projects/$projectId | `src/components/domain/project-next-step.ts`<br>`src/features/library/home-page.tsx`<br>+1 more | `src/components/domain/project-next-step.test.ts` | J20, J29, J32, J34, J37, J38 | covered |
| PRJ-FR-19 | shared component<br>/sessions<br>/ | `src/components/domain/add-selection.ts`<br>`src/components/domain/add-to-project-dialog.tsx`<br>+4 more | `src/components/domain/add-selection.test.ts`<br>`src/features/library/library.test.tsx` | J14, J18, J19, J32, J37 | covered |
| PRJ-FR-20 | none | none | none | J20, J27 | WITHDRAWN |
| PRJ-FR-21 | none | none | none | J14, J20, J21, J22, J25, J29, J32 | JOURNEY-ONLY |
| PRJ-FR-22 | /<br>/import | `src/features/library/home-page.tsx`<br>`src/features/library/home-planning.tsx`<br>+1 more | `src/features/library/home-page.test.tsx` | J18 | covered |
| PRJ-FR-23 | shared component<br>/sessions (shared library parts)<br>/projects, /projects/$projectId | `src/components/domain/deadline-fields.tsx`<br>`src/features/library/open-work-sort.ts`<br>+2 more | `src/features/library/home-page.test.tsx`<br>`src/features/library/home-planning.test.tsx`<br>+2 more | J41 | covered |
| PRJ-FR-24 | /projects, /projects/$projectId<br>/settings/* | `src/features/projects/panel-map.tsx`<br>`src/features/settings/goal-templates-page.tsx` | `src/features/projects/panel-map.test.tsx`<br>`src/features/settings/goal-templates-page.test.tsx` | J33 | covered |
| PRJ-FR-25 | shared component<br>/projects, /projects/$projectId | `src/components/app/status.tsx`<br>`src/features/projects/duplicate-dialog.tsx` | `src/features/projects/project-page.test.tsx` | J05, J07, J12, J27, J28, J34, J43 | covered |
| PRJ-FR-26 | none | none | none | none | WITHDRAWN |
| PRJ-FR-27 | /projects, /projects/$projectId | `src/features/projects/group-name.ts`<br>`src/features/projects/sessions-tab.tsx` | `src/features/projects/project-page.test.tsx` | J14, J20, J21, J32, J33, J37, J41, J42 | covered |
| PRJ-FR-28 | /projects, /projects/$projectId | `src/features/projects/view-tab.tsx` | none | J33, J41, J42 | GAP-V |
| PRJ-FR-29 | shared component<br>/projects, /projects/$projectId | `src/components/domain/mosaic-field.tsx`<br>`src/features/projects/panel-map.tsx`<br>+1 more | `src/features/projects/panel-map.test.tsx` | J29, J32, J33, J41 | covered |
| PRJ-FR-30 | none | none | none | J07, J18, J27, J28, J32, J34, J42, J43 | JOURNEY-ONLY |
| PRJ-FR-31 | /projects, /projects/$projectId<br>/settings/* | `src/features/projects/queries.ts`<br>`src/features/settings/matching-page.tsx` | none | J14, J20, J21, J24, J25, J33, J41 | GAP-V |
| PRJ-FR-32 | shared component<br>/projects, /projects/$projectId | `src/components/app/status.tsx`<br>`src/features/projects/project-page.tsx`<br>+1 more | `src/features/library/home-page.test.tsx` | J18, J20, J27, J32, J34, J42 | covered |

## 066 view selection

GAP-V 2, JOURNEY-ONLY 3, WITHDRAWN 4, covered 12.

| Requirement | Surface route | Code that cites it | Validator that cites it | Journeys citing it | Status |
| --- | --- | --- | --- | --- | --- |
| VSEL-FR-01 | none | none | none | J14, J18, J20, J21, J26 | JOURNEY-ONLY |
| VSEL-FR-02 | /projects, /projects/$projectId | `src/features/projects/sessions-tab.tsx` | none | J21, J33, J42 | GAP-V |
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
| VSEL-FR-13 | none | none | none | J22, J24, J25 | JOURNEY-ONLY |
| VSEL-FR-14 | shared component<br>/projects, /projects/$projectId | `src/components/domain/view-folder-tree.tsx`<br>`src/features/projects/apply-run.ts`<br>+3 more | `src/features/projects/apply-words.test.ts`<br>`src/features/projects/pending-and-leftovers.test.tsx` | J14, J18, J20, J21, J23, J24, J25, J33, J42 | covered |
| VSEL-FR-15 | /projects, /projects/$projectId | `src/features/projects/sessions-tab-count.ts` | none | J22, J25, J33, J34, J37, J44 | GAP-V |
| VSEL-FR-16 | /projects, /projects/$projectId | `src/features/projects/pending-panel.tsx` | `src/features/projects/pending-and-leftovers.test.tsx` | J14, J18, J20, J21, J24, J25, J42 | covered |
| VSEL-FR-17 | none | none | none | J25, J27 | WITHDRAWN |
| VSEL-FR-18 | none | none | none | none | WITHDRAWN |
| VSEL-FR-19 | none | none | none | none | WITHDRAWN |
| VSEL-FR-20 | none | none | none | J25, J26 | JOURNEY-ONLY |
| VSEL-FR-21 | /projects, /projects/$projectId | `src/features/projects/apply-sheet.tsx`<br>`src/features/projects/apply-words.ts`<br>+1 more | `src/features/projects/apply-words.test.ts`<br>`src/features/projects/pending-and-leftovers.test.tsx` | J24, J25 | covered |

## 067 frame review

GAP-V 3, JOURNEY-ONLY 1, UNCITED 13, WITHDRAWN 1, covered 13.

| Requirement | Surface route | Code that cites it | Validator that cites it | Journeys citing it | Status |
| --- | --- | --- | --- | --- | --- |
| PIX-FR-01 | shared component<br>/sessions/$sessionId (review) | `src/components/app/status.tsx`<br>`src/features/review/columns.tsx`<br>+2 more | `src/features/review/review-workspace.test.tsx` | J22 | covered |
| PIX-FR-02 | shared component<br>/sessions/$sessionId (review) | `src/components/domain/session-plots.tsx`<br>`src/features/review/columns.tsx`<br>+1 more | `src/features/review/review-workspace.test.tsx` | J22 | covered |
| PIX-FR-03 | app shell<br>shared component<br>/sessions/$sessionId (review) | `src/app/catalogue/fixtures/raster.ts`<br>`src/components/domain/plate-evidence.tsx`<br>+3 more | `src/features/review/plate-evidence.test.tsx` | J22 | covered |
| PIX-FR-04 | app shell<br>/sessions/$sessionId (review) | `src/app/catalogue/fixtures/raster.ts`<br>`src/features/review/pixels.ts`<br>+1 more | none | J22 | GAP-V |
| PIX-FR-05 | shared component<br>/sessions/$sessionId (review) | `src/components/domain/star-cutouts.tsx`<br>`src/features/review/frame-plate.tsx`<br>+4 more | `src/features/review/review-workspace.test.tsx` | J22 | covered |
| PIX-FR-06 | /sessions/$sessionId (review) | `src/features/review/columns.tsx`<br>`src/features/review/import-measurements.tsx` | `src/features/review/import-measurements.test.tsx`<br>`src/features/review/review-workspace.test.tsx` | J22 | covered |
| PIX-FR-07 | none | none | none | J22 | JOURNEY-ONLY |
| PIX-FR-08 | /sessions/$sessionId (review) | `src/features/review/threshold.ts` | none | J22 | GAP-V |
| PIX-FR-09 | shared component<br>/sessions/$sessionId (review) | `src/components/domain/plate-evidence.tsx`<br>`src/features/review/stars.ts` | `src/features/review/plate-evidence.test.tsx` | J22 | covered |
| PIX-FR-10 | /sessions/$sessionId (review) | `src/features/review/model.ts`<br>`src/features/review/prefs.ts`<br>+1 more | `e2e/review-table-states.spec.ts`<br>`src/features/review/review-workspace.test.tsx` | J22 | covered |
| PIX-FR-11 | shared component<br>/sessions/$sessionId (review) | `src/components/domain/frame-thumbnails.tsx`<br>`src/features/review/model.ts` | `src/features/review/review-workspace.test.tsx` | J22 | covered |
| PIX-FR-12 | shared component<br>/sessions/$sessionId (review) | `src/components/domain/frame-thumbnails.tsx`<br>`src/features/review/pixels.ts`<br>+1 more | none | J22 | GAP-V |
| PIX-FR-13 | /sessions/$sessionId (review) | `src/features/review/keys.ts`<br>`src/features/review/model.ts` | `src/features/review/keys.test.ts`<br>`src/features/review/review-workspace.test.tsx` | J22, J37, J43 | covered |
| PIX-FR-14 | /sessions/$sessionId (review) | `src/features/review/columns.tsx`<br>`src/features/review/model.ts`<br>+3 more | `src/features/review/review-workspace.test.tsx` | J18, J22, J32, J37, J43 | covered |
| PIX-FR-15 | shared component<br>/sessions/$sessionId (review) | `src/components/app/data-table.tsx`<br>`src/components/domain/session-plots.tsx`<br>+3 more | `src/features/review/review-workspace.test.tsx`<br>`src/features/review/threshold.test.ts` | J22 | covered |
| PIX-FR-16 | /sessions/$sessionId (review) | `src/features/review/__fixtures__/review-host.ts`<br>`src/features/review/columns.tsx`<br>+3 more | `src/features/review/review-workspace.test.tsx` | J22 | covered |
| PIX-FR-17 | none | none | none | none | WITHDRAWN |
| PIX-FR-18 | /import<br>/sessions (shared library parts)<br>/sessions, /sessions/$sessionId | `src/features/library/import-run.tsx`<br>`src/features/library/review-queue.ts`<br>+1 more | `src/features/library/library.test.tsx`<br>`src/routes.test.tsx`<br>+1 more | J18, J22, J31, J37, J43 | covered |
| PIX-FR-19 | none | none | none | none | UNCITED |
| PIX-FR-20 | none | none | none | none | UNCITED |
| PIX-FR-21 | none | none | none | none | UNCITED |
| PIX-FR-22 | none | none | none | none | UNCITED |
| PIX-FR-24 | none | none | none | none | UNCITED |
| PIX-FR-25 | none | none | none | none | UNCITED |
| PIX-FR-26 | none | none | none | none | UNCITED |
| PIX-FR-27 | none | none | none | none | UNCITED |
| PIX-FR-28 | none | none | none | none | UNCITED |
| PIX-FR-29 | none | none | none | none | UNCITED |
| PIX-FR-30 | none | none | none | none | UNCITED |
| PIX-FR-31 | none | none | none | none | UNCITED |
| PIX-FR-23 | none | none | none | none | UNCITED |

## 068 calibration inputs

GAP-V 5, JOURNEY-ONLY 4, UNCITED 1, WITHDRAWN 4, covered 15.

| Requirement | Surface route | Code that cites it | Validator that cites it | Journeys citing it | Status |
| --- | --- | --- | --- | --- | --- |
| CAL-FR-01 | none | none | none | J08, J36 | JOURNEY-ONLY |
| CAL-FR-02 | shared component<br>/projects, /projects/$projectId | `src/components/domain/calibration-from-library.ts`<br>`src/features/projects/calibrate-tab.tsx` | `src/components/domain/calibration-from-library.test.ts`<br>`src/features/projects/calibrate-tab.test.tsx` | J08, J19, J23, J31, J36, J37 | covered |
| CAL-FR-03 | shared component<br>/calibration<br>/sessions, /sessions/$sessionId | `src/components/domain/calibration-model.ts`<br>`src/features/library/calibration-page.tsx`<br>+1 more | `src/features/library/session-calibration.test.tsx` | J23 | covered |
| CAL-FR-04 | shared component | `src/components/domain/calibration-model.ts` | none | J19, J23, J28 | GAP-V |
| CAL-FR-05 | shared component<br>/sessions, /sessions/$sessionId<br>/projects, /projects/$projectId | `src/components/domain/calibration-choices.tsx`<br>`src/components/domain/calibration-from-library.ts`<br>+3 more | `src/features/library/session-calibration.test.tsx`<br>`src/features/projects/calibrate-tab.test.tsx` | J08, J11, J18, J19, J23, J25, J34 | covered |
| CAL-FR-06 | app shell<br>/calibration<br>/sessions (shared library parts) | `src/app/adopt-offer.tsx`<br>`src/features/library/calibration-adopt.tsx`<br>+2 more | `src/features/library/calibration-adopt.test.tsx` | J23, J26, J32, J34, J38 | covered |
| CAL-FR-07 | /calibration | `src/features/library/calibration-adopt.tsx`<br>`src/features/library/calibration-import-masters.tsx`<br>+1 more | `src/features/library/calibration-adopt.test.tsx`<br>`src/features/library/calibration-import-masters.test.tsx` | J23, J26, J34, J36 | covered |
| CAL-FR-08 | shared component<br>/sessions, /sessions/$sessionId | `src/components/domain/calibration-model.ts`<br>`src/features/library/session-calibration.tsx` | `src/features/library/session-calibration.test.tsx` | J23, J24, J26 | covered |
| CAL-FR-09 | shared component | `src/components/domain/mixed-darks-notice.tsx` | none | J08, J19, J20, J21, J23, J24, J25, J26, J33, J37, J42 | GAP-V |
| CAL-FR-10 | none | none | none | J08, J23 | WITHDRAWN |
| CAL-FR-11 | none | none | none | none | WITHDRAWN |
| CAL-FR-12 | none | none | none | none | WITHDRAWN |
| CAL-FR-13 | shared component<br>/calibration | `src/components/app/status.tsx`<br>`src/features/library/calibration-import-masters.tsx` | `src/features/library/calibration-import-masters.test.tsx` | J08, J23, J36 | covered |
| CAL-FR-14 | shared component<br>/calibration | `src/components/app/previews.tsx`<br>`src/components/domain/calibration-model.ts`<br>+2 more | `src/features/library/master-versions.test.tsx`<br>`src/features/projects/calibrate-tab.test.tsx` | J23, J36 | covered |
| CAL-FR-15 | /projects, /projects/$projectId<br>/settings/* | `src/features/projects/output-masters.tsx`<br>`src/features/settings/matching-page.tsx` | `src/components/domain/master-age-badge.test.tsx` | J23, J40 | covered |
| CAL-FR-16 | /calibration<br>/sessions (shared library parts) | `src/features/library/calibration-page.tsx`<br>`src/features/library/queries.ts` | `src/features/library/calibration-page.test.tsx` | J23, J26, J36 | covered |
| CAL-FR-17 | shared component<br>/calibration | `src/components/app/contracts.ts`<br>`src/features/library/calibration-page.tsx` | none | J36 | GAP-V |
| CAL-FR-18 | none | none | none | J08 | WITHDRAWN |
| CAL-FR-19 | /settings/* | `src/features/settings/matching-page.tsx` | none | J19, J23, J40 | GAP-V |
| CAL-FR-20 | shared component | `src/components/domain/calibration-model.ts` | none | J19, J23 | GAP-V |
| CAL-FR-21 | shared component<br>/settings/* | `src/components/domain/calibration-model.ts`<br>`src/features/settings/matching-page.tsx` | `src/features/settings/matching-page.test.tsx`<br>`src/features/settings/settings.test.tsx` | J08, J19, J23 | covered |
| CAL-FR-22 | none | none | none | J15, J23 | JOURNEY-ONLY |
| CAL-FR-23 | none | none | none | J19, J23 | JOURNEY-ONLY |
| CAL-FR-24 | /settings/* | `src/features/settings/matching-page.tsx` | `src/features/settings/matching-page.test.tsx`<br>`src/features/settings/settings.test.tsx` | J08, J31, J36, J41 | covered |
| CAL-FR-25 | shared component<br>/sessions, /sessions/$sessionId | `src/components/domain/calibration-choices.tsx`<br>`src/features/library/session-calibration.tsx` | `src/features/library/session-calibration.test.tsx` | J23 | covered |
| CAL-FR-26 | /calibration | `src/features/library/calibration-process.tsx` | `src/features/library/calibration-process.test.tsx` | J36 | covered |
| CAL-FR-27 | /calibration | `src/features/library/calibration-raw-sets.tsx` | `src/features/library/calibration-raw-sets.test.tsx` | J36 | covered |
| CAL-FR-28 | none | none | none | none | UNCITED |
| CAL-FR-29 | none | none | none | J08, J36 | JOURNEY-ONLY |

## 069 application handoff

GAP-V 5, JOURNEY-ONLY 5, UNCITED 2, WITHDRAWN 5, covered 6.

| Requirement | Surface route | Code that cites it | Validator that cites it | Journeys citing it | Status |
| --- | --- | --- | --- | --- | --- |
| PREP-FR-01 | /projects, /projects/$projectId<br>/settings/* | `src/features/projects/view-settings.tsx`<br>`src/features/projects/view-tab.tsx`<br>+1 more | `src/features/projects/view-tab.test.tsx`<br>`src/features/settings/applications-page.test.tsx` | J23, J24, J33, J36, J41 | covered |
| PREP-FR-02 | /projects, /projects/$projectId<br>/settings/* | `src/features/projects/view-settings.tsx`<br>`src/features/settings/applications-page.tsx` | `src/features/settings/applications-page.test.tsx` | J23, J24, J41 | covered |
| PREP-FR-03 | /projects, /projects/$projectId<br>/settings/* | `src/features/projects/apply-sheet.tsx`<br>`src/features/projects/words.ts`<br>+1 more | `src/features/projects/apply-sheet.corrected.test.tsx`<br>`src/features/projects/apply-sheet.refusals.test.tsx` | J23 | covered |
| PREP-FR-04 | /projects, /projects/$projectId<br>/settings/* | `src/features/projects/apply-sheet.tsx`<br>`src/features/settings/applications-page.tsx`<br>+1 more | `src/features/settings/applications-page.test.tsx`<br>`src/features/settings/matching-page.test.tsx` | J18, J23, J24, J27, J33, J41, J42 | covered |
| PREP-FR-05 | none | none | none | none | WITHDRAWN |
| PREP-FR-06 | /projects, /projects/$projectId | `src/features/projects/apply-review.tsx` | none | J12, J18, J23, J24, J25, J33, J41, J42, J43 | GAP-V |
| PREP-FR-07 | none | none | none | J18, J24, J25, J26, J33 | JOURNEY-ONLY |
| PREP-FR-08 | none | none | none | J23, J24, J25 | JOURNEY-ONLY |
| PREP-FR-09 | shared component<br>/projects, /projects/$projectId | `src/components/app/operation-panel.tsx`<br>`src/features/projects/apply-run.ts` | none | J11, J12, J23, J24, J25, J33, J43 | GAP-V |
| PREP-FR-10 | /projects, /projects/$projectId | `src/features/projects/apply-run.ts`<br>`src/features/projects/view-tab.tsx` | `src/features/projects/view-tab.test.tsx` | J24, J28, J33 | covered |
| PREP-FR-11 | none | none | none | J24 | WITHDRAWN |
| PREP-FR-12 | none | none | none | none | WITHDRAWN |
| PREP-FR-13 | none | none | none | none | WITHDRAWN |
| PREP-FR-14 | none | none | none | J27 | WITHDRAWN |
| PREP-FR-15 | app shell<br>/projects, /projects/$projectId<br>/settings/* | `src/app/shell-contract.ts`<br>`src/features/projects/apply-sheet.tsx`<br>+2 more | none | J18, J24, J41 | GAP-V |
| PREP-FR-16 | shared component | `src/components/domain/calibration-from-library.ts` | none | J23, J24, J25, J26, J33, J41, J42 | GAP-V |
| PREP-FR-17 | /projects, /projects/$projectId | `src/features/projects/apply-sheet.tsx`<br>`src/features/projects/view-settings.tsx` | none | J24 | GAP-V |
| PREP-FR-18 | /projects, /projects/$projectId | `src/features/projects/view-wait.tsx` | `src/features/projects/view-wait.test.tsx` | J24, J25, J33 | covered |
| PREP-FR-19 | none | none | none | J24, J25, J27 | JOURNEY-ONLY |
| PREP-FR-20 | none | none | none | J23 | JOURNEY-ONLY |
| PREP-FR-21 | none | none | none | J23 | JOURNEY-ONLY |
| PREP-FR-22 | none | none | none | none | UNCITED |
| PREP-FR-23 | none | none | none | none | UNCITED |

## 070 results reuse

GAP-V 3, JOURNEY-ONLY 2, WITHDRAWN 5, covered 1.

| Requirement | Surface route | Code that cites it | Validator that cites it | Journeys citing it | Status |
| --- | --- | --- | --- | --- | --- |
| RES-FR-01 | /projects, /projects/$projectId | `src/features/projects/output-tab.tsx` | `src/features/projects/output-tab.test.tsx` | J05, J18, J24, J26, J27, J33, J34, J41, J42 | covered |
| RES-FR-02 | none | none | none | J26, J33, J42 | JOURNEY-ONLY |
| RES-FR-03 | none | none | none | none | WITHDRAWN |
| RES-FR-04 | none | none | none | none | WITHDRAWN |
| RES-FR-05 | none | none | none | J26 | WITHDRAWN |
| RES-FR-06 | none | none | none | J06, J27, J33, J34 | JOURNEY-ONLY |
| RES-FR-07 | /projects, /projects/$projectId | `src/features/projects/output-tab.tsx` | none | J23, J24, J25, J26, J27 | GAP-V |
| RES-FR-08 | /projects, /projects/$projectId | `src/features/projects/output-tab.tsx` | none | J33 | GAP-V |
| RES-FR-09 | none | none | none | none | WITHDRAWN |
| RES-FR-10 | none | none | none | J21, J24, J27 | WITHDRAWN |
| RES-FR-11 | /projects, /projects/$projectId | `src/features/projects/output-masters.tsx` | none | J26, J32, J38 | GAP-V |

## 071 storage custody

GAP-V 5, JOURNEY-ONLY 5, WITHDRAWN 2, covered 6.

| Requirement | Surface route | Code that cites it | Validator that cites it | Journeys citing it | Status |
| --- | --- | --- | --- | --- | --- |
| STO-FR-01 | /projects, /projects/$projectId | `src/features/projects/wrap-up.tsx` | none | J27, J33, J34 | GAP-V |
| STO-FR-02 | /projects, /projects/$projectId | `src/features/projects/wrap-up.tsx` | `src/features/projects/wrap-up-clean-up.test.tsx` | J27 | covered |
| STO-FR-03 | none | none | none | J06, J19, J27, J37, J39, J41, J42, J43, J44 | JOURNEY-ONLY |
| STO-FR-04 | /projects, /projects/$projectId | `src/features/projects/clean-up-session.ts`<br>`src/features/projects/wrap-up.tsx` | none | J06, J26, J27, J39 | GAP-V |
| STO-FR-05 | /projects, /projects/$projectId | `src/features/projects/wrap-up.tsx` | `src/features/projects/wrap-up-clean-up.test.tsx` | J04, J06, J07, J27, J39 | covered |
| STO-FR-06 | /sessions, /sessions/$sessionId<br>/projects, /projects/$projectId<br>/activity | `src/features/library/sessions-archive.tsx`<br>`src/features/projects/wrap-up.tsx`<br>+2 more | `src/features/library/library.test.tsx`<br>`src/features/library/sessions-archive.test.tsx`<br>+1 more | J07, J27, J28, J34, J41 | covered |
| STO-FR-07 | /sessions, /sessions/$sessionId | `src/features/library/sessions-archive.tsx` | none | J26, J27, J28, J34 | GAP-V |
| STO-FR-08 | /projects, /projects/$projectId | `src/features/projects/close-run.ts` | none | J28, J34 | GAP-V |
| STO-FR-09 | none | none | none | none | WITHDRAWN |
| STO-FR-10 | /projects, /projects/$projectId | `src/features/projects/apply-sheet.tsx`<br>`src/features/projects/previous-panel.tsx` | `src/features/projects/view-tab.test.tsx` | J24, J25, J27 | covered |
| STO-FR-11 | none | none | none | J28, J39 | JOURNEY-ONLY |
| STO-FR-12 | none | none | none | J26, J31 | JOURNEY-ONLY |
| STO-FR-13 | /sessions, /sessions/$sessionId<br>/projects, /projects/$projectId | `src/features/library/sessions-archive.tsx`<br>`src/features/projects/wrap-up.tsx` | `src/features/library/library.test.tsx` | J27, J28, J34, J42 | covered |
| STO-FR-14 | none | none | none | J27, J33, J34, J44 | JOURNEY-ONLY |
| STO-FR-15 | none | none | none | J27, J33, J34, J44 | JOURNEY-ONLY |
| STO-FR-16 | /sessions/$sessionId/duplicates | `src/features/library/duplicates-review.tsx` | none | J26, J27, J34, J38, J39 | GAP-V |
| STO-FR-17 | none | none | none | J27, J34 | WITHDRAWN |
| STO-FR-18 | /sessions (clean-up) | `src/features/library/library-cleanup.tsx` | `src/features/library/library-cleanup.test.tsx`<br>`src/features/library/library.test.tsx` | J39, J44 | covered |

## 072 observing plans

GAP-V 4, JOURNEY-ONLY 5, covered 3.

| Requirement | Surface route | Code that cites it | Validator that cites it | Journeys citing it | Status |
| --- | --- | --- | --- | --- | --- |
| PLAN-FR-01 | none | none | none | J15, J20, J29 | JOURNEY-ONLY |
| PLAN-FR-02 | app shell<br>shared component<br>/settings/* | `src/app/catalogue/planning-fields.tsx`<br>`src/components/domain/moon-limits.tsx`<br>+3 more | none | J29 | GAP-V |
| PLAN-FR-03 | /settings/*<br>/targets, /targets/$targetId | `src/features/settings/sites-page.tsx`<br>`src/features/targets/parts.tsx`<br>+1 more | none | J29 | GAP-V |
| PLAN-FR-04 | none | none | none | J29 | JOURNEY-ONLY |
| PLAN-FR-05 | none | none | none | J29 | JOURNEY-ONLY |
| PLAN-FR-06 | no route (lib, api or script)<br>/settings/*<br>/targets, /targets/$targetId | `src/api/native-shell.ts`<br>`src/features/settings/reminder-settings.tsx`<br>+2 more | `src/features/settings/reminders-activity.test.tsx` | J29 | covered |
| PLAN-FR-07 | /settings/* | `src/features/settings/reminder-settings.tsx` | none | J29 | GAP-V |
| PLAN-FR-08 | none | none | none | J29, J35 | JOURNEY-ONLY |
| PLAN-FR-09 | none | none | none | J20, J29 | JOURNEY-ONLY |
| PLAN-FR-10 | shared component | `src/components/domain/planning-site.ts` | none | J20, J29, J35 | GAP-V |
| PLAN-FR-11 | app shell<br>shared component<br>/ | `src/app/catalogue/planning-fields.tsx`<br>`src/components/domain/plan-criteria-dialog.tsx`<br>+5 more | `src/features/library/home-planning.test.tsx` | J15, J18, J19, J29, J32 | covered |
| PLAN-FR-12 | /<br>/sessions (shared library parts)<br>/settings/* | `src/features/library/home-page.tsx`<br>`src/features/library/home-planning.tsx`<br>+2 more | `src/features/library/home-planning.test.tsx` | J32 | covered |

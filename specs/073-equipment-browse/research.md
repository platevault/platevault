# Research: 073 Equipment browse

Answers to the questions `astro-plan-v25w` and issue #1370 leave for this spec, from main at `cccc88954` (2026-12-10). Open items carry their question number from the spec and the hand-over.

## R1. Why no path token (settled; recorded for traceability)

- Decision: no `{telescope}`, `{rig}` or `{optic_train}` naming token (owner 2026-07-20 and 2026-10-14; D-W20 in `specs/063-clean-rebuild-contract/workflow-decisions.md:21`).
- The rebuild's naming bundle has exactly nine tokens and none is equipment beyond `camera` (`crates/platevault-core/src/naming.rs:184-198`).
- The legacy patterns crate still pins `telescope` as unknown (`crates/patterns/src/registry.rs:174`). This spec leaves it.

## R2. Display identity: rig name, not the header composite

- The rebuild has a registered rig per session: the `confirmed` equipment association (`crates/persistence/library/src/schema.sql:283`), named by `equipment.name` (`schema.sql:266`). 064 defines the rig as that association (`specs/064-library-inventory/spec.md:94`, LIB-FR-05; Rig entity at `:146`).
- The legacy composite `telescop|instrume|focal_length_mm` (`crates/sessions/src/optic_train.rs:31-54`) with its `-` sentinel is an attribution key, not a display name. This spec does not show it.
- Fallback: a session with no confirmed rig reads "No rig". The string already exists in the UI messages (`apps/desktop-ui/messages/en-GB.json:808`, `session_no_rig`), as does the column header `sessions_column_rig` (`:834`). The session page already shows the rig name or "no rig" (`apps/desktop-ui/src/features/library/session-page.tsx:106`).
- Open: whether an unconfirmed (Suggested or Needs review) rig shows its name (Q3).

## R3. Filtering never changes identity

- Sessions are keyed by `capture_key` (`schema.sql:96`). The key already includes `camera`, `camera_id`, `telescope` and `focal_length_mm` from the headers (`crates/platevault-core/src/grouping.rs:220-223`). So frames from two telescopes are already in different sessions; a rig filter only selects among them.
- The rig association and rig version are separate rows (`schema.sql:283`, `rig_versions.sql:49`), so reading them for a filter cannot touch the key.

## R4. Where equipment is a query dimension today

- Legacy frontend (`apps/desktop`): camera is a filter and sort (`apps/desktop/src/features/sessions/SessionsPage.tsx:66-81`). That frontend is not the target.
- Rebuild frontend (`apps/desktop-ui/src/features/library/sessions-page.tsx`). Sessions has:
  - a Status facet, `?filter=` (`:36`), and an issues facet (`:111`);
  - a search over the session label (`:97`);
  - Group by None or Night (`:88`, `:176-182`);
  - columns Session, Night, Filter, Exposure, Frames, Availability and Provisional (`:115-127`).
- No equipment dimension exists there, not even camera.
- So "wherever camera already is" from the 2026-07-20 bead maps to nothing in the rebuild. This spec scopes to the Sessions list (Q7 for other lists; Q6 for camera).

## R5. The filter must be server-side

- The frontend reads one page of 500 sessions (`apps/desktop-ui/src/features/library/queries.ts:19`, `:30`) and filters search and issues on that page (`sessions-page.tsx:97`). A client-side rig filter would miss older sessions on a large library.
- `SessionQuery` carries only `locationId`, `includeSuperseded`, `filter`, `offset` and `limit` (`crates/persistence/library/src/lib.rs:402`). The rig facet belongs there (EQB-FR-03).
- `SessionFilter` is an enum of exclusive Status values (`lib.rs:379`). A rig is orthogonal to Status, so it is a separate field, not a new enum value.

## R6. Size of the contract work

- Backend: `SessionQuery.rig`, `SessionSummary.rig`, one counts command, the joins in `session_page` and `session_filter_counts` (`crates/persistence/library/src/session_filters.rs:51`), Tauri command wiring, regenerated bindings, tests. Estimate M (about one PR).
- UI: a Rig facet, a Rig column, Group by Rig, search over the rig name, `?rig=` in the URL, i18n strings. Estimate M (about one PR).
- Telescope (US3): small on top, but it needs PR #2007's telescope records first.

## R7. Telescope source

- Today `equipment.telescope` is free text (`schema.sql:270`). PR #2007 (open, `astro-plan-wre19.16`) adds telescope records and a `telescope_id` on rig versions, which 072 PLAN-EQ-FR-01 asks for (`specs/072-observing-plans/spec.md:192`).
- A telescope dimension from header `TELESCOP` text would bring back the spelling variants that alias arrays exist to collapse (PR #1364 reasoning). So US3 uses the rig version's telescope record only, and waits for #2007.
- Open: whether a telescope dimension is wanted at all (Q1).

## R8. Overlap with other specs

| Spec | Overlap | Effect here |
| --- | --- | --- |
| 030 UI audit | FR-005 shared list controls (`specs/030-ui-audit-revision/spec.md:209`); FR-071 coverage per optical train (`:303`) | 030 is superseded (`specs/SPEC_STATUS.md:78`). No conflict. |
| 043 UI redesign | One group-by and sort in the top toolbar (`specs/043-ui-redesign-platevault/spec.md:100`); auto-add cameras and telescopes from FITS (`:171`) | The toolbar layout is reused. Auto-add is a non-goal here (EQB-FR-15) and was rejected by PR #1364. |
| 062 session heterogeneity | Stable optical-profile identity for lights and flats (`specs/062-session-heterogeneity/spec.md:470`, `:654`) | Identity stays where 062 and the capture key put it. This spec adds no identity. |
| 064 library inventory | LIB-FR-17 Sessions filters (`spec.md:106`) lack the rig filter the 2026-10-14 decision re-scoped to it | 064 is not edited here (open PR #2073 changes it). A follow-up amends LIB-FR-17 to point at 073. |
| 072 observing plans | Rig records, versions, Targets rig selector (PLAN-EQ-FR-01, -03, -07; `spec.md:192-198`) | Consumed, not changed. Planner use of the rig stays in 072. |
| 063 root | Rig entity, D-W37 project rigs (`spec.md:245`; `workflow-decisions.md:38`) | Consumed, not changed. |

## R9. Process note

- `speckit_start` could not pour a run: this repo's `.beads/formulas` holds no `speckit-*` formula (`bd formula list` shows `design-system` and two journey formulas). Tasks are filed as child beads of `astro-plan-v25w` instead. Installing the formulas is a setup change for the owner (`speckit_setup`).

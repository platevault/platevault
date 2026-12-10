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
- Open: whether a suggested or needs-review rig shows its name (Q3). In both answers it is not the session's rig: 064 LIB-FR-05 defines the rig as the confirmed association. So Q3 changes display only, through a separate `suggestedRig` field (data-model.md). A needs-review association can carry no equipment id: a regroup that merges two confirmed rigs writes such a conflict (`crates/persistence/library/src/lib.rs:5063-5072`). It has no name to show, so `suggestedRig` is `null` there and the cell reads "No rig" (EQB-FR-20).

## R3. Filtering never changes identity

- Sessions are keyed by `capture_key` (`schema.sql:96`). The key already includes `camera`, `camera_id`, `telescope` and `focal_length_mm` from the headers (`crates/platevault-core/src/grouping.rs:220-223`). So frames whose header text differs are already in different sessions, and a rig filter only selects among them. Matching header text can group frames together, but only when the other key fields (camera, camera id, focal length, night, filter, exposure) match too. The header text does not prove the physical telescope: two telescopes with the same, or an absent, `TELESCOP` value can land in one session. That is why the rig, not the header, is the dimension.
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

## R5. Narrowing, sort and group must be server-side

- The frontend reads one page of 500 sessions (`apps/desktop-ui/src/features/library/queries.ts:19`, `:30`). The backend has already cut that page (`crates/persistence/library/src/lib.rs:1481-1491`). The frontend then applies search and the issues facet to it (`sessions-page.tsx:89-99`), and sorts and groups only those rows. So a session on row 501 cannot be found, sorted onto page one or counted in a group header. A client-side rig filter would fail the same way.
- So every narrowing (rig, telescope (Q1), issues, search), the sort and the group move into one backend browse read. All of them run before the page cut (EQB-FR-03).
- `SessionQuery` carries only `locationId`, `includeSuperseded`, `filter`, `offset` and `limit` (`lib.rs:402`), and other callers use it. The browse read gets its own query type, `SessionBrowseQuery`, and leaves `SessionQuery` alone.
- `SessionFilter` is an enum of exclusive Status values (`lib.rs:379`). A rig is orthogonal to Status, so it is a separate field, not a new enum value.
- `session_filter_counts` opens its own transaction and fixes its scope to all locations without superseded sessions (`crates/persistence/library/src/session_filters.rs:51-60`). Its `SessionFilterCounts` has three fields (`crates/platevault-model/src/session_filters.rs:18-25`), not the Status facet's five options. Two calls, one for rows and one for counts, could straddle an import. So the browse read returns rows and every count from one transaction and one scope (EQB-FR-16), and Home keeps the old call.

## R6. Size of the contract work

- Backend: `library_sessions_browse` with its query and response types, the rig joins, server-side search, sort and group, facet counts, Tauri command wiring, regenerated bindings, tests. Estimate L (one or two PRs).
- UI: move Sessions to the browse read; a Rig facet, a Rig column, Group by Rig, `?rig=` in the URL, i18n strings. Estimate M (about one PR).
- Telescope (Q1): small on top, but it needs PR #2007's telescope records first.

## R7. Telescope source

- Today `equipment.telescope` is free text (`schema.sql:270`). On main a rig version's `OpticsSignature` holds camera id, focal length and reducer, not a telescope id (`crates/platevault-model/src/rig_version.rs:224-228`). PR #2007 (open, `astro-plan-wre19.16`) adds a `telescopes` table (id, name, focal length; `rigs.sql:10` on that branch) and `rig_versions.telescope_id` (`rig_versions.sql:33` there), which 072 PLAN-EQ-FR-01 asks for (`specs/072-observing-plans/spec.md:192`).
- A telescope dimension from header `TELESCOP` text would bring back the spelling variants that alias arrays exist to collapse (PR #1364 reasoning). So US3 uses the rig version's telescope record only, and waits for #2007.
- Open: whether a telescope dimension is wanted at all (Q1). The 2026-07-20 decision names telescope and search by telescope name. The 2026-10-14 decision requires the rig filter and does not drop telescope. If Q1 keeps it, the spec defines it in full (EQB-FR-13, -14, -17 to -19). That covers telescope id and name, facet, column, group and search, all before paging. Each missing case reads "No telescope".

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

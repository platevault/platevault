# Feature Specification: Equipment browse: rig and telescope as Sessions dimensions

**Feature Branch**: `spec/073-equipment-browse`

**Spec ID**: `073-equipment-browse`

**Created**: 2026-12-10

**Input**: Epic `astro-plan-v25w` and GitHub issue #1370.

- Owner decision of 2026-07-20: equipment is a query surface, not a path-token surface.
- Owner decision of 2026-10-14, a comment on `astro-plan-v25w`: Sessions gets a rig (optical train) filter beside the 064 Status filters. PlateVault adds no telescope or optical-train path token (D-W20).

**Scope at 2026-12-10**: this file states requirements only. Seven open questions carry [NEEDS CLARIFICATION] and the hand-over lists them as Q1 to Q7. No plan, tasks or code exist for it.

**Parent contracts**: [063 root contract](../063-clean-rebuild-contract/spec.md) (Rig entity, D-W20, D-W37), [064 Library inventory](../064-library-inventory/spec.md) (LIB-FR-05, LIB-FR-17, LIB-FR-20, LIB-FR-26), [072 Observing plans](../072-observing-plans/spec.md) (PLAN-EQ-FR-01, PLAN-EQ-FR-07).

## Terms

- **Rig**: the optical train of a session: its confirmed equipment association (064 LIB-FR-05, Rig entity in 064 and 063). A rig has a registered name and dated versions (PLAN-EQ-FR-07).
- **Telescope**: the telescope record that the session's recorded rig version selects (PLAN-EQ-FR-01). It is never the raw `TELESCOP` header text.
- **Equipment dimension**: rig or telescope, used to filter, sort, group or search the Sessions list.

## User Scenarios & Testing

### User Story 1 - Filter Sessions by rig (Priority: P1)

The user narrows Sessions to the sessions of one or more rigs. The rig filter works alone or with a Status filter.

**Why this priority**: The owner decided this on 2026-10-14, and it is the epic's acceptance. Projects already pick sessions by rig (063 FR-018, D-W37), but Sessions cannot show "everything on RedCat".

**Independent Test**: Use a library with sessions on two rigs and sessions with no confirmed rig. Pick each rig in the Rig facet. Check the rows and the counts, and check that no session record changes.

**Acceptance Scenarios**:

- **EQB-AC-01**: Given 12 light sessions: 7 on rig RedCat, 3 on rig Esprit and 2 with no confirmed rig. When the user picks RedCat in the Rig facet, Sessions lists exactly the 7 RedCat sessions. The facet reads RedCat 7, Esprit 3, No rig 2. (EQB-FR-01, EQB-FR-04)
- **EQB-AC-02**: Given the RedCat filter and the Status filter "Needs calibration", then Sessions lists only the RedCat sessions that need calibration. The Rig facet counts follow the Status filter, and the Status counts follow the Rig filter. (EQB-FR-02, EQB-FR-04)
- **EQB-AC-03**: Given 620 light sessions, 40 of them on Esprit and all 40 outside the newest 500. When the user picks Esprit, Sessions lists all 40, because the library applies the rig filter before paging. (EQB-FR-03)
- **EQB-AC-04**: Given the user picks "No rig", then Sessions lists every session without a confirmed rig, whatever its automatic equipment row says. (EQB-FR-05)
- **EQB-AC-05**: Given the user applies and clears any rig filter, group or sort. Then no session's id, capture key, revisions, equipment association or recorded rig version changes. No regroup runs and no measurement starts. (EQB-FR-06)
- **EQB-AC-06**: Given the user opens `/sessions?rig=<RedCat id>` after a restart, then the RedCat filter is active. Given a `rig` value that names no saved rig, Sessions drops that value from the URL and lists as without it. (EQB-FR-07)

---

### User Story 2 - Sort, group and search by rig (Priority: P2)

The user sees each session's rig as a column. The user sorts and groups by it, and finds sessions by rig name in the search.

**Why this priority**: The filter answers "show me RedCat". The column and the group answer "what did I shoot on which rig" without picking a rig first.

**Independent Test**: On the same library, show the Rig column and sort it both ways. Group by rig, then search for part of a rig name.

**Acceptance Scenarios**:

- **EQB-AC-07**: Given the Rig column, then each row shows its rig's current name, or "No rig". Sorting by Rig orders rows by rig name, and "No rig" sorts last in both directions. (EQB-FR-08)
- **EQB-AC-08**: Given Group by Rig, then Sessions shows one header per rig, in rig-name order, each with its session count. A last header reads "No rig". The rows and counts match the ungrouped list. (EQB-FR-09)
- **EQB-AC-09**: Given a search for "red", then Sessions lists the sessions whose rig name contains "red", beside the sessions whose label contains it. (EQB-FR-10)
- **EQB-AC-10**: Given the user renames rig RedCat to "RedCat 51", then the Rig column, group headers, facet and search show the new name at once. No session, file path or naming preview changes. (EQB-FR-11, EQB-FR-12)

---

### User Story 3 - Telescope as a dimension (Priority: P3)

[NEEDS CLARIFICATION: Q1. Does the owner want a telescope dimension beside the rig? The 2026-10-14 decision names only the rig.]

If Q1 keeps this story, the user sorts, groups and filters Sessions by telescope. The telescope is the one that the session's rig version selects. Two rigs that share a telescope then share a group.

**Acceptance Scenarios** (only if Q1 keeps the story):

- **EQB-AC-11**: Given rigs RedCat and RedCat-0.8x select the same telescope record "RedCat 51", and the second adds a reducer. When the user groups by Telescope, both rigs' sessions show under "RedCat 51". The column still shows each session's own rig. (EQB-FR-13)
- **EQB-AC-12**: Given a session's recorded rig version selects no telescope record, then its telescope reads "No telescope". The `TELESCOP` header text never fills it. (EQB-FR-14)

### Edge Cases

- A rig association in state Suggested or Needs review counts as "No rig" for every dimension. The session keeps its Rig step in intake (064 LIB-FR-20). [NEEDS CLARIFICATION: Q3. Must an unconfirmed rig show as "{name} (unconfirmed)" instead?]
- A rig with several versions (PLAN-EQ-FR-07) stays one rig for every dimension. Versions are not a dimension. [NEEDS CLARIFICATION: Q4]
- The "Trashed" filter keeps its own scope (064 LIB-FR-18). A rig filter with it narrows the Trashed sessions by rig.
- `library_delete_equipment` refuses a rig that a session uses (`specs/064-library-inventory/contracts/library.md:27`). Every listed session thus resolves its rig's name.
- This spec leaves each session's frame-level equipment as it is: camera, `TELESCOP` and focal length in its capture key. The session's evidence still shows them (064 LIB-FR-05).

## Requirements

### Functional Requirements

- **EQB-FR-01**: Sessions MUST offer a Rig facet. It lists every saved rig by name, then "No rig". A session matches when its rig is any picked rig. [NEEDS CLARIFICATION: Q2. Multi-select or single-select?]
- **EQB-FR-02**: The Rig facet MUST combine by AND with the Status facet (064 LIB-FR-17), the issues facet and the search.
- **EQB-FR-03**: `library_list_sessions` MUST apply the rig filter before paging. The result MUST NOT depend on the page size the frontend reads (`apps/desktop-ui/src/features/library/queries.ts:19`).
- **EQB-FR-04**: Each Rig facet option MUST show its session count over the current scope and Status filter. Each Status count MUST follow the Rig filter. All counts come from one catalog snapshot.
- **EQB-FR-05**: A session's rig MUST be its equipment association in state `confirmed`. A session records a rig version under the same rule (`crates/persistence/library/src/rig_versions.sql:56`). Any other session has no rig.
- **EQB-FR-06**: Every equipment dimension MUST be read-only. It MUST NOT change the session identity, capture key, revisions, associations or recorded rig version. It MUST NOT start a regroup, measurement or scan.
- **EQB-FR-07**: The URL MUST keep the Rig filter as `?rig=`, one value per picked rig and `none` for "No rig". It then survives back, forward and restart like `?filter=`. Sessions MUST drop a value that names no saved rig.
- **EQB-FR-08**: Sessions MUST offer a hideable Rig column that sorts by rig name, with "No rig" last in both directions. [NEEDS CLARIFICATION: Q5. Shown or hidden by default?]
- **EQB-FR-09**: Group by MUST offer Rig beside None and Night. Each group header names the rig and its session count. "No rig" comes last.
- **EQB-FR-10**: The Sessions search MUST match the rig name as well as the session label.
- **EQB-FR-11**: Every equipment dimension MUST show the rig's current registered name. A rename MUST change only the display.
- **EQB-FR-12**: PlateVault MUST NOT gain a `{telescope}`, `{rig}` or `{optic_train}` naming token. Naming templates keep their nine tokens (D-W20, `crates/platevault-core/src/naming.rs:184`).
- **EQB-FR-13**: If Q1 keeps User Story 3, sort, Group by and a Telescope facet MUST use one telescope record. It is the one the session's recorded rig version selects.
- **EQB-FR-14**: If Q1 keeps User Story 3, a session without a telescope record MUST read "No telescope". No equipment dimension MUST read raw header text.
- **EQB-FR-15**: This feature MUST NOT create equipment records from header text (PR #1364 reasoning, a non-goal of `astro-plan-v25w`).

### Key Entities

- **Session rig view**: per listed session, the rig id and its current name. If US3 stays, it also holds the telescope record id and name. The library derives it on read, as [data-model.md](data-model.md) describes.
- **Rig facet counts**: per rig and for "No rig", the number of sessions in the current scope and Status filter.

## Boundaries

This spec leaves these to their owners:

- Path tokens of any kind (EQB-FR-12). The `telescope` rejected-token fixture in `crates/patterns/src/registry.rs:174` stays.
- The legacy frontend and its DTOs, such as `optical_train_id` in `crates/contracts/core/src/sessions.rs:79`. The rebuild frontend is `apps/desktop-ui`.
- The Targets planner rig selector and field of view. 072 owns them (PLAN-TGT-FR-06, PLAN-TGT-FR-11, PLAN-EQ-FR-03).
- Project rig lists and suggestions. 063 FR-018 and D-W37 own them.
- Camera as its own dimension. [NEEDS CLARIFICATION: Q6]
- Other session lists, such as a Target's sessions or a Project's sessions. [NEEDS CLARIFICATION: Q7]

## Success criteria

- **EQB-SC-01**: Take a library of 5 000 light sessions over 6 rigs. Picking a rig lists its sessions and updates the counts within the Sessions list's current load budget. The frontend reads no full library to do it.
- **EQB-SC-02**: An automated test proves EQB-AC-05. Catalog rows are byte-identical before and after the test applies and clears every dimension.

## Assumptions

- User Story 3 needs open PR #2007 (`astro-plan-wre19.16`) to land first. That PR adds telescope records and a `telescope_id` on rig versions. User Stories 1 and 2 need only the `equipment` and `associations` tables on main at `cccc88954`.
- A follow-up amends 064 LIB-FR-17 to point at this spec once the owner accepts it. This PR leaves 064 alone, because open PR #2073 changes `specs/064-library-inventory/spec.md`.

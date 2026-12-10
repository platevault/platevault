# Feature Specification: Equipment browse: rig and telescope as Sessions dimensions

**Feature Branch**: `spec/073-equipment-browse`

**Spec ID**: `073-equipment-browse`

**Created**: 2026-12-10

**Input**: Epic `astro-plan-v25w` and GitHub issue #1370.

- Owner decision of 2026-07-20: equipment is a query surface, not a path-token surface. The decision names rig and telescope, and search by telescope name.
- Owner decision of 2026-10-14, a comment on `astro-plan-v25w`: Sessions gets a rig (optical train) filter beside the 064 Status filters. PlateVault adds no telescope or optical-train path token (D-W20). The decision requires the rig filter. It does not drop the telescope dimension; Q1 asks about it.

**Scope at 2026-12-10**: this file states requirements only. Seven open questions carry [NEEDS CLARIFICATION] and the hand-over lists them as Q1 to Q7. Every behaviour that Q1 to Q5 would change is written as a branch for each answer ("If Q2 = multi ... If Q2 = single ..."). Q6 and Q7 stay open. No plan and no code exist. Two child beads of `astro-plan-v25w` hold the build: `astro_plan-nllqg` (backend) and `astro_plan-mrzig` (UI). Both wait on the owner's answers where they touch a branch.

**Parent contracts**: [063 root contract](../063-clean-rebuild-contract/spec.md) (Rig entity, D-W20, D-W37), [064 Library inventory](../064-library-inventory/spec.md) (LIB-FR-05, LIB-FR-17, LIB-FR-18, LIB-FR-20, LIB-FR-26), [072 Observing plans](../072-observing-plans/spec.md) (PLAN-EQ-FR-01, PLAN-EQ-FR-07).

## Terms

- **Rig**: the optical train of a session: its equipment association in state `confirmed` (064 LIB-FR-05, Rig entity in 064 and 063). A rig has a registered name and dated versions (PLAN-EQ-FR-07). A suggested or needs-review association is never the session's rig, in any answer to Q3.
- **Suggested rig**: a session's equipment association in state `suggested` or `needs_review`. It is a display hint only, and only if Q3 = show.
- **Telescope**: the telescope record that the session's recorded rig version selects (PLAN-EQ-FR-01). It is never the raw `TELESCOP` header text. It exists only if Q1 keeps User Story 3.
- **Equipment dimension**: rig, or telescope if Q1 keeps it, used to filter, sort, group or search the Sessions list.
- **Matched set**: every session in the Sessions scope (location, superseded, Status members) that all active narrowings match. The narrowings are the Status, rig, issues and telescope (Q1) facets, and the search. The page is cut from the matched set, never the reverse.
- **Browse read**: the one backend call behind Sessions. From one catalog snapshot, it returns the page, the matched-set total, the group totals and every facet count. It derives the session issue set from that same snapshot (EQB-FR-16).
- **Status members**: the sessions a Status option lists from. All, Needs a Target, Not in any Project and Needs calibration list from the Live members. Trashed lists from the Trashed members: sessions holding any Trashed frame (064 LIB-FR-18). A session can be in both.

## User Scenarios & Testing

### User Story 1 - Filter Sessions by rig (Priority: P1)

The user narrows Sessions to the sessions of a rig. The rig filter works alone or with the Status facet, the issues facet and the search.

**Why this priority**: The owner decided this on 2026-10-14, and it is the epic's acceptance. Projects already pick sessions by rig (063 FR-018, D-W37), but Sessions cannot show "everything on RedCat".

**Independent Test**: Use a library with sessions on two rigs and sessions with no confirmed rig. Pick each rig in the Rig facet. Check the rows and the counts, and check that no session record changes.

**Acceptance Scenarios**:

- **EQB-AC-01**: Given 12 light sessions: 7 on rig RedCat, 3 on rig Esprit and 2 with no confirmed rig. When the user picks RedCat in the Rig facet, Sessions lists exactly the 7 RedCat sessions. The facet reads RedCat 7, Esprit 3, No rig 2. (EQB-FR-01, EQB-FR-04)
- **EQB-AC-02**: Given the RedCat filter and the Status option "Needs calibration", then Sessions lists only the RedCat sessions that need calibration. Each Rig option counts the sessions that need calibration on that rig. Each Status option counts the RedCat sessions in that option. (EQB-FR-02, EQB-FR-04)
- **EQB-AC-03**: Given 620 light sessions, 40 of them on Esprit and all 40 outside the newest 500. When the user picks Esprit, Sessions lists all 40, because the browse read applies the rig filter before paging. (EQB-FR-03)
- **EQB-AC-04**: Given the user picks "No rig", then Sessions lists every session without a confirmed rig, whatever state its automatic equipment row has. (EQB-FR-05)
- **EQB-AC-05**: Given the user applies and clears any rig filter, group, sort or search. Then no session's id, capture key, revisions, equipment association or recorded rig version changes. No regroup runs and no measurement starts. (EQB-FR-06)
- **EQB-AC-06**: Given the user opens `/sessions?rig=<RedCat id>` after a restart, then the RedCat filter is active. Given a `rig` value that names no saved rig, Sessions drops that value from the URL and lists as without it. (EQB-FR-07)
- **EQB-AC-13** (only if Q2 = multi): Given the 12 sessions of EQB-AC-01. When the user picks RedCat and Esprit, Sessions lists the 10 sessions on either rig. The facet still reads RedCat 7, Esprit 3, No rig 2. (EQB-FR-01, EQB-FR-04)
- **EQB-AC-14** (only if Q2 = single): Given RedCat is picked. When the user picks Esprit, RedCat is no longer picked. Sessions lists the 3 Esprit sessions. `/sessions?rig=<RedCat id>&rig=<Esprit id>` opens with RedCat alone. Sessions drops the second value from the URL. (EQB-FR-01, EQB-FR-07)
- **EQB-AC-15**: Given 620 light sessions, and the only session with an issue is the 501st in the default order. When the user picks the issues facet "With issues", Sessions lists that session. (EQB-FR-02, EQB-FR-03)
- **EQB-AC-16**: Given an import commits new sessions while Sessions refreshes. Then the browse response on the page is consistent. With no rig facet, its Rig counts (every rig plus No rig) add up to its `total`. No session counts under two rig options. (EQB-FR-16)
- **EQB-AC-23**: Given rig RedCat with three light sessions: L1 and L2 hold only Live frames and T holds only Trashed frames. Location and superseded scope are fixed. The user picks RedCat with the Status option All. Then Sessions lists L1 and L2. Status reads All 2 and Trashed 1, and the Rig facet reads RedCat 2. The user then picks Trashed. Then Sessions lists T alone. Status still reads All 2 and Trashed 1, and the Rig facet reads RedCat 1. Copying the selected total into both Status counts would read 2 and 2, then 1 and 1, so the test rejects it. (EQB-FR-04, EQB-FR-16)
- **EQB-AC-24**: Given session S on RedCat with a pin-drift issue and no other issue, and session S2 on Esprit with none. A writer commits, in one transaction, the end of S's pin drift and S2's move to RedCat. A browse read runs with RedCat selected and "With issues" off. The test pins the writer's commit between the read's two steps: after it derives the issue set (contract step 2) and before it reads the rigs (step 4). Starting both at the same time does not force that split. In that one response, `(total, facets.withIssues)` MUST be `(1, 1)` (the before snapshot: S listed, S has its issue) or `(2, 0)` (the after snapshot: S and S2 listed, no issue). An issue set from before beside rigs from after reads `(2, 1)`; the test fails on it, and on any other pair. The test runs twice: once with the writer resolving S's pin drift, once with the writer dismissing it in `issue_dismissals` instead. (EQB-FR-16)

---

### User Story 2 - Sort, group and search by rig (Priority: P2)

The user sees each session's rig as a column. The user sorts and groups by it, and finds sessions by rig name in the search.

**Why this priority**: The filter answers "show me RedCat". The column and the group answer "what did I shoot on which rig" without picking a rig first.

**Independent Test**: On the same library, show the Rig column and sort it both ways. Group by rig, then search for part of a rig name. Repeat on a library where the match lies past the first page.

**Acceptance Scenarios**:

- **EQB-AC-07**: Given the Rig column. The cell shows `rig.name` when the session has a rig, in both answers to Q3. If Q3 = hide, every other session shows "No rig". If Q3 = show, a session with no rig and a non-null `suggestedRig` shows "{suggestedRig.name} (unconfirmed)", and every other session shows "No rig". Sorting by Rig orders the matched set by rig name. Every session without a rig, suggested or not, sorts as "No rig", last in both directions. (EQB-FR-08)
- **EQB-AC-25** (only if Q3 = show): Given session A, whose equipment association is `suggested` for saved rig Esprit. Given session B, whose association is `needs_review` with no equipment id (a regroup merged two confirmed rigs). Then A's Rig cell reads "Esprit (unconfirmed)" and B's reads "No rig". A's `suggestedRig` names Esprit and B's is `null`. Both have `rig: null`. Given control session C, confirmed on saved rig RedCat: C has `rig` RedCat and `suggestedRig: null`, and its cell reads "RedCat". Both A and B count under No rig in the Rig facet and Group by Rig, and neither counts under Esprit. A search for "esprit" lists neither. (EQB-FR-05, EQB-FR-10, EQB-FR-20)
- **EQB-AC-08**: Given Group by Rig, then Sessions shows one header per rig in the matched set, in rig-name order. Each header counts its sessions over the whole matched set. A last header reads "No rig". The headers' counts add up to the matched-set total. (EQB-FR-09)
- **EQB-AC-09**: Given a search for "red", then Sessions lists the sessions whose rig name contains "red". It also lists those whose capture key or framing label contains it. (EQB-FR-10)
- **EQB-AC-10**: Given the user renames rig RedCat to "RedCat 51". Then the next browse read shows the new name in the Rig column, group headers, facet and search. No session, file path or naming preview changes. (EQB-FR-11, EQB-FR-12)
- **EQB-AC-17**: Given 620 light sessions with no rig filter. The only session on Esprit is the 501st in the default order, and every other session is on RedCat or has no rig. When the user searches "esprit", Sessions lists that one session and reports a total of 1. (EQB-FR-03, EQB-FR-10)
- **EQB-AC-18**: Given the library of EQB-AC-17 with no rig filter and no search. When the user sorts by Rig ascending, the Esprit session is the first row of the first page. (EQB-FR-03, EQB-FR-08)
- **EQB-AC-19**: Given the library of EQB-AC-17. When the user groups by Rig, the headers read Esprit 1, RedCat and No rig. Their counts add up to 620, though the first page holds only 500 rows. (EQB-FR-03, EQB-FR-09)
- **EQB-AC-20**: Given a search for "esprit" on the library of EQB-AC-17. Then the Rig facet reads Esprit 1, RedCat 0, No rig 0, and the Status option "All" reads 1: the search narrows every count. (EQB-FR-04, EQB-FR-10)

---

### User Story 3 - Telescope as a dimension (Priority: P3)

[NEEDS CLARIFICATION: Q1. Does the owner want a telescope dimension beside the rig? The 2026-07-20 decision names telescope and search by telescope name. The 2026-10-14 decision requires the rig filter and is silent on telescope.]

Everything in this story, and every requirement marked "If Q1 keeps US3", applies only if Q1 keeps it. If Q1 drops it, none of them applies and no telescope field, facet, column, group or search exists.

If Q1 keeps this story, the user filters, sorts, groups and searches Sessions by telescope. The telescope is the record that the session's recorded rig version selects (PR #2007). Two rigs that select the same telescope record share one telescope option and one telescope group.

**Acceptance Scenarios** (only if Q1 keeps the story):

- **EQB-AC-11**: Given rigs RedCat and RedCat-0.8x select the same telescope record "RedCat 51", and the second adds a reducer. When the user groups by Telescope, both rigs' sessions show under one header "RedCat 51". The Rig column still shows each session's own rig. (EQB-FR-13, EQB-FR-18)
- **EQB-AC-12**: Given a session with no confirmed rig, or no recorded rig version, or a version that selects no telescope record. Then its telescope reads "No telescope". The `TELESCOP` header text never fills it. (EQB-FR-14)
- **EQB-AC-21**: Given 620 light sessions, and the only sessions on telescope "Esprit 100" lie past the newest 500. When the user picks "Esprit 100" in the Telescope facet, Sessions lists all of them. The Telescope facet counts each telescope over the matched set without its own facet. (EQB-FR-17)
- **EQB-AC-22**: Given a search for "esprit 1", then Sessions lists the sessions whose telescope name contains it, beside the rig, key and label matches. (EQB-FR-19)

### Edge Cases

- A rig association in state Suggested or Needs review counts as "No rig" for filtering, sorting, grouping, counting and search, in both answers to Q3. The session keeps its Rig step in intake (064 LIB-FR-20). [NEEDS CLARIFICATION: Q3. Does the Rig column show such a session as "{name} (unconfirmed)" instead of "No rig"?] If Q3 = show, only the Rig column cell and the session's row tooltip change, and only when the association names a saved rig (EQB-FR-20). A Needs review association with no equipment id, such as the conflict a regroup writes when it merges two confirmed rigs (`crates/persistence/library/src/lib.rs:5063-5072`), reads "No rig". If Q3 = hide, they all read "No rig".
- A rig with several versions (PLAN-EQ-FR-07) is one rig option, one rig group and one rig name. The rig dimension keys on the equipment id. [NEEDS CLARIFICATION: Q4. Does the owner want rig versions as a dimension of their own?] If Q4 = no, this spec adds none. If Q4 = yes, a later amendment adds a version dimension beside the rig. The rig dimension above stays as written in both answers.
- The "Trashed" Status option keeps its own members (064 LIB-FR-18): sessions holding any Trashed frame, each summarized over its Trashed frames alone. A rig filter with it narrows those sessions by rig. The Status counts do not switch members with the selected option: each counts over its own members (EQB-FR-04, EQB-AC-23).
- `library_delete_equipment` refuses a rig that a session uses (`specs/064-library-inventory/contracts/library.md:27`). Every listed session thus resolves its rig's name.
- Two rigs can share a name. The rig dimension keys on the equipment id, so they stay two options and two groups. Equal names sort by equipment id as the tie-breaker.
- This spec leaves each session's frame-level equipment as it is: camera, `TELESCOP` and focal length in its capture key. The session's evidence still shows them (064 LIB-FR-05).

## Requirements

### Functional Requirements

- **EQB-FR-01**: Sessions MUST offer a Rig facet. It lists every saved rig by name (equipment id as tie-breaker), then "No rig". [NEEDS CLARIFICATION: Q2. Multi-select or single-select?] If Q2 = multi, the user picks any number of options and a session matches when its rig is any picked option. If Q2 = single, picking an option replaces the picked one.
- **EQB-FR-02**: The Rig facet MUST combine by AND with every other narrowing: the Status facet (064 LIB-FR-17), the issues facet and the search. If Q1 keeps US3, the telescope facet joins them.
- **EQB-FR-03**: The browse read MUST apply every narrowing (Status, rig, telescope, issues, search) first. Then it orders by group and sort. Only then does it cut the page with `offset` and `limit`. The matched set, `total`, the group totals and the facet counts MUST NOT depend on `limit` (`apps/desktop-ui/src/features/library/queries.ts:19`). The rows are the matched set's slice at `offset` and `limit`. The frontend MUST NOT filter, search, sort or group the returned rows itself.
- **EQB-FR-04**: Each facet option MUST show its count. The count is the size of the matched set if that facet held only that option, with every other narrowing kept. These options are counted:
  - Status: All, Needs a Target, Not in any Project, Needs calibration, Trashed. Each option counts over its own Status members, whatever option is selected: Trashed over the Trashed members, the other four over the Live members. All counts its members with no further Status narrowing. Location and superseded scope are the same for all five, and every other narrowing is kept.
  - Rig: every saved rig, including those with 0 sessions, then No rig.
  - Issues: With issues.
  - Telescope, if Q1 keeps US3: every saved telescope record, then No telescope.

  The search narrows every count. A facet never narrows its own counts, so under Q2 = multi, each rig option shows its own count, not the union. The Rig, issues and telescope (Q1) counts use the Status members and narrowing of the selected Status option.
- **EQB-FR-05**: A session's rig MUST be its equipment association in state `confirmed`. A session records a rig version under the same rule (`crates/persistence/library/src/rig_versions.sql:56`). Any other session has no rig, in both answers to Q3.
- **EQB-FR-06**: Every equipment dimension MUST be read-only. It MUST NOT change the session identity, capture key, revisions, associations or recorded rig version. It MUST NOT start a regroup, measurement or scan.
- **EQB-FR-07**: The URL MUST keep the Rig filter as `?rig=`, with an equipment id per picked rig and `none` for "No rig". If Q2 = multi, it repeats `?rig=` once per picked option. If Q2 = single, it holds at most one, and Sessions drops every value after the first. The filter survives back, forward and restart like `?filter=`. Sessions MUST drop a value that names no saved rig.
- **EQB-FR-08**: Sessions MUST offer a hideable Rig column. [NEEDS CLARIFICATION: Q5. Is the column shown or hidden by default?] If Q5 = shown, the column is visible until the user hides it. If Q5 = hidden, it starts hidden, like the Provisional column. Sorting by the column orders the matched set by rig name, with equipment id as tie-breaker. "No rig" comes last in both directions.
- **EQB-FR-09**: Group by MUST offer Rig beside None and Night. Each group header names the rig and its count over the whole matched set. "No rig" comes last. Groups follow rig-name order, equipment id as tie-breaker.
- **EQB-FR-10**: The search MUST match the trimmed text as a case-insensitive substring. It matches against the session's capture key, its framing label and its rig's current name. If Q1 keeps US3, it also matches the telescope's current name. In both answers to Q3, a suggested rig's name is not matched.
- **EQB-FR-11**: The rig dimension MUST show the rig's current registered name. The telescope dimension, if Q1 keeps US3, MUST show the telescope record's current name. A rename MUST change only the display.
- **EQB-FR-12**: PlateVault MUST NOT gain a `{telescope}`, `{rig}` or `{optic_train}` naming token. Naming templates keep their nine tokens (D-W20, `crates/platevault-core/src/naming.rs:184`).
- **EQB-FR-13**: If Q1 keeps US3, a session's telescope MUST be the `telescopes` record that `rig_versions.telescope_id` names for the session's recorded rig version (`session_rig_versions`). Both come from PR #2007 (`crates/persistence/library/src/rigs.sql:10`, `rig_versions.sql:33` on that branch).
- **EQB-FR-14**: If Q1 keeps US3, a session MUST read "No telescope" in three cases. It has no confirmed rig, or no recorded rig version, or a version whose `telescope_id` is null. No equipment dimension MUST read raw header text.
- **EQB-FR-15**: This feature MUST NOT create equipment records from header text (PR #1364 reasoning, a non-goal of `astro-plan-v25w`).
- **EQB-FR-16**: Sessions MUST get its page, matched-set total, group totals and every facet count from one browse read. That read uses one catalog read transaction for all of them, with one location and superseded scope. Each Status option keeps its own members (EQB-FR-04). The issues facet's session set MUST be derived inside that transaction. A session is in it when it carries a session-owned issue that is not dismissed. Those issues are pin drift and changed frames (`crates/platevault-core/src/issues.rs:105-130`), and the dismissals come from `issue_dismissals` in the same transaction. The issue kinds, counts, fingerprints and dismissal rule are those of `Library::issues`. Every row and count in the response uses that one set. No part of the response may come from an earlier snapshot.
- **EQB-FR-17**: If Q1 keeps US3, Sessions MUST offer a Telescope facet keyed on the telescope record id, with "No telescope" last. It follows the Q2 answer for the Rig facet, uses `?telescope=` with `none` like EQB-FR-07, and is applied before paging (EQB-FR-03).
- **EQB-FR-18**: If Q1 keeps US3, Sessions MUST offer a hideable Telescope column and Group by Telescope. Both order by telescope name, telescope id as tie-breaker, with "No telescope" last. Group totals cover the whole matched set.
- **EQB-FR-19**: If Q1 keeps US3, the search MUST match the telescope's current name (EQB-FR-10).
- **EQB-FR-20**: If Q3 = show, `suggestedRig` MUST be set only under three conditions. The rig is null, the equipment association is `suggested` or `needs_review`, and its `equipment_id` names a saved rig. Otherwise `suggestedRig` MUST be `null`. This rule sets the field only; the Rig cell follows a separate display rule. The cell shows `rig.name` when `rig` is set, in both answers to Q3. Only when `rig` is null and Q3 = show does it fall back to "{suggestedRig.name} (unconfirmed)", if `suggestedRig` is set. Otherwise it reads "No rig". A suggested rig MUST NOT count as a rig in any facet, group, sort or search (EQB-FR-05, EQB-FR-10).

### Key Entities

- **Session rig view**: per listed session, the rig id and its current name. If Q3 = show, also the suggested rig's id, name and state, kept apart from the rig. If Q1 keeps US3, also the telescope record id and name. The library derives it on read, as [data-model.md](data-model.md) describes.
- **Browse read**: one request holds the scope, every narrowing, the sort, the group and the page. One response holds the rows, the totals and every facet count ([contracts/library-sessions-equipment.md](contracts/library-sessions-equipment.md)).

## Boundaries

This spec leaves these to their owners:

- Path tokens of any kind (EQB-FR-12). The `telescope` rejected-token fixture in `crates/patterns/src/registry.rs:174` stays.
- The legacy frontend and its DTOs, such as `optical_train_id` in `crates/contracts/core/src/sessions.rs:79`. The rebuild frontend is `apps/desktop-ui`.
- Home's top line and Pending work keep `library_session_filter_counts` as it is (`apps/desktop/src-tauri/src/commands/session_filters.rs:36`).
- The Targets planner rig selector and field of view. 072 owns them (PLAN-TGT-FR-06, PLAN-TGT-FR-11, PLAN-EQ-FR-03).
- Project rig lists and suggestions. 063 FR-018 and D-W37 own them.
- Camera as its own dimension. [NEEDS CLARIFICATION: Q6]
- Other session lists, such as a Target's sessions or a Project's sessions. [NEEDS CLARIFICATION: Q7]
- The Status options "Needs review" (064 LIB-FR-17) and "Duplicates" (064 LIB-FR-22). Today's Sessions UI does not offer them. The 064 follow-up owns these gaps. This spec counts the five options the UI has today (EQB-FR-04).

## Success criteria

- **EQB-SC-01**: Take a catalog fixture of 5 000 light sessions over 6 rigs. One browse read with a rig facet, a search and Group by Rig returns in under 500 ms. The release-mode persistence test on CI measures it. Its response holds at most one page of rows. The frontend reads no other page to show the counts or group totals. (The 500 ms figure is this spec's proposal; 064 states no Sessions load budget.)
- **EQB-SC-02**: An automated test proves EQB-AC-05. Catalog rows are byte-identical before and after the test applies and clears every dimension, sort and search.

## Assumptions

- User Story 3 needs open PR #2007 (`astro-plan-wre19.16`) to land first. That PR adds the `telescopes` table and a `telescope_id` on rig versions. On main at `cccc88954` a rig version's `OpticsSignature` holds only camera id, focal length and reducer (`crates/platevault-model/src/rig_version.rs:224-228`). User Stories 1 and 2 need only the `equipment` and `associations` tables on main.
- Today's frontend search also matches its localized session label (`apps/desktop-ui/src/features/library/sessions-page.tsx:97`). The label's night, filter and exposure come from the capture key (`apps/desktop-ui/src/components/domain/session-label.ts:26-35`), so the backend matches their raw key text. A localized display form, such as "No filter" or a formatted exposure, is not matched.
- Session-owned issues (pin drift and changed frames) come from catalog rows alone: the calibration queue, each session's intake and `issue_dismissals` (`crates/platevault-core/src/issues.rs:51-53`, `:105-130`; `crates/persistence/library/src/issues.rs:117-136`). That is why EQB-FR-16 derives them inside the browse transaction. Issues owned by a location or an import are not session-owned and do not enter the issues facet.
- A follow-up amends 064 LIB-FR-17 to point at this spec once the owner accepts it. This PR leaves 064 alone, because open PR #2073 changes `specs/064-library-inventory/spec.md`.

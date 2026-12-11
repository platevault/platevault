# Feature Specification: Equipment browse: rig as a Sessions dimension

**Feature Branch**: `spec/073-equipment-browse`

**Spec ID**: `073-equipment-browse`

**Created**: 2026-12-10

**Input**: Epic `astro-plan-v25w` and GitHub issue #1370.

- Owner decision of 2026-07-20: equipment is a query surface, not a path-token surface. The decision names rig and telescope, and search by telescope name.
- Owner decision of 2026-10-14, a comment on `astro-plan-v25w`: Sessions gets a rig (optical train) filter beside the 064 Status filters. PlateVault adds no telescope or optical-train path token (D-W20). The decision requires the rig filter. It does not drop the telescope dimension; the Q1 default defers it.

**Scope at 2026-12-10**: this file states requirements only. No plan and no code exist. Two child beads of `astro-plan-v25w` hold the build: `astro_plan-nllqg` (backend) and `astro_plan-mrzig` (UI).

## Decided defaults

The owner set these defaults on 2026-12-10. They are still open to revision. A change to one comes as an amendment to this spec.

| Q | Question | Default |
| --- | --- | --- |
| Q1 | A telescope dimension beside the rig? | No: rig only. User Story 3 is deferred. |
| Q2 | Rig facet multi-select or single-select? | Multi-select |
| Q3 | Show a suggested or needs-review rig by name? | No: it reads "No rig" |
| Q4 | Rig versions as a dimension of their own? | No: versions stay hidden |
| Q5 | Rig column shown or hidden by default? | Shown |
| Q6 | Camera as its own dimension? | No |
| Q7 | Equipment dimensions on other session lists? | No: the Sessions list only |

**Parent contracts**: [063 root contract](../063-clean-rebuild-contract/spec.md) (Rig entity, D-W20, D-W37), [064 Library inventory](../064-library-inventory/spec.md) (LIB-FR-05, LIB-FR-17, LIB-FR-18, LIB-FR-20, LIB-FR-26), [072 Observing plans](../072-observing-plans/spec.md) (PLAN-EQ-FR-01, PLAN-EQ-FR-07).

## Terms

- **Rig**: the optical train of a session: its equipment association in state `confirmed` (064 LIB-FR-05, Rig entity in 064 and 063). A rig has a registered name and dated versions (PLAN-EQ-FR-07). A suggested or needs-review association is never the session's rig, in any answer to Q3.
- **Suggested rig**: a session's equipment association in state `suggested` or `needs_review`. It never shows: such a session reads "No rig" everywhere (Q3).
- **Equipment dimension**: the rig, used to filter, sort, group or search the Sessions list.
- **Matched set**: every session in the Sessions scope (location, superseded, Status members) that all active narrowings match. The narrowings are the Status, rig and issues facets, and the search. The page is cut from the matched set, never the reverse.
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
- **EQB-AC-13**: Given the 12 sessions of EQB-AC-01. When the user picks RedCat and Esprit, Sessions lists the 10 sessions on either rig. The facet still reads RedCat 7, Esprit 3, No rig 2. (EQB-FR-01, EQB-FR-04)
- **EQB-AC-14**: Withdrawn. It covered single-select, and the Q2 default is multi-select (EQB-AC-13).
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

- **EQB-AC-07**: Given the Rig column. A session with a rig shows `rig.name`. Every other session shows "No rig", including one with a suggested or needs-review association (Q3). Sorting by Rig orders the matched set by rig name. Every session without a rig, suggested or not, sorts as "No rig", last in both directions. (EQB-FR-08)
- **EQB-AC-25**: Given session A, whose equipment association is `suggested` for saved rig Esprit. Given session B, whose association is `needs_review` with no equipment id (a regroup merged two confirmed rigs). Given control session C, confirmed on saved rig RedCat. Then A's and B's Rig cells read "No rig", and C's reads "RedCat". A and B have `rig: null`; C has `rig` RedCat. No row carries a suggested rig. A and B count under No rig in the Rig facet and Group by Rig, and neither counts under Esprit. A search for "esprit" lists neither. (EQB-FR-05, EQB-FR-10, EQB-FR-20)
- **EQB-AC-08**: Given Group by Rig, then Sessions shows one header per rig in the matched set, in rig-name order. Each header counts its sessions over the whole matched set. A last header reads "No rig". The headers' counts add up to the matched-set total. (EQB-FR-09)
- **EQB-AC-09**: Given a search for "red", then Sessions lists the sessions whose rig name contains "red". It also lists those whose capture key or framing label contains it. (EQB-FR-10)
- **EQB-AC-10**: Given the user renames rig RedCat to "RedCat 51". Then the next browse read shows the new name in the Rig column, group headers, facet and search. No session, file path or naming preview changes. (EQB-FR-11, EQB-FR-12)
- **EQB-AC-17**: Given 620 light sessions with no rig filter. The only session on Esprit is the 501st in the default order, and every other session is on RedCat or has no rig. When the user searches "esprit", Sessions lists that one session and reports a total of 1. (EQB-FR-03, EQB-FR-10)
- **EQB-AC-18**: Given the library of EQB-AC-17 with no rig filter and no search. When the user sorts by Rig ascending, the Esprit session is the first row of the first page. (EQB-FR-03, EQB-FR-08)
- **EQB-AC-19**: Given the library of EQB-AC-17. When the user groups by Rig, the headers read Esprit 1, RedCat and No rig. Their counts add up to 620, though the first page holds only 500 rows. (EQB-FR-03, EQB-FR-09)
- **EQB-AC-20**: Given a search for "esprit" on the library of EQB-AC-17. Then the Rig facet reads Esprit 1, RedCat 0, No rig 0, and the Status option "All" reads 1: the search narrows every count. (EQB-FR-04, EQB-FR-10)

---

### User Story 3 - Telescope as a dimension (deferred)

The Q1 default is rig only. This spec adds no telescope field, facet, column, group or search. The IDs EQB-AC-11, EQB-AC-12, EQB-AC-21, EQB-AC-22, EQB-FR-13, EQB-FR-14 and EQB-FR-17 to EQB-FR-19 are reserved for a later amendment that adds the telescope. That amendment needs open PR #2007.

### Edge Cases

- A rig association in state Suggested or Needs review counts as "No rig" everywhere: filtering, sorting, grouping, counting, search and the Rig column (Q3). The session keeps its Rig step in intake (064 LIB-FR-20). A Needs review association can have no equipment id: a regroup writes one when it merges two confirmed rigs (`crates/persistence/library/src/lib.rs:5063-5072`). It reads "No rig" as well.
- A rig with several versions (PLAN-EQ-FR-07) is one rig option, one rig group and one rig name. The rig dimension keys on the equipment id. The Q4 default adds no version dimension. A later amendment can add one beside the rig; the rig dimension above stays as written.
- The "Trashed" Status option keeps its own members (064 LIB-FR-18): sessions holding any Trashed frame, each summarized over its Trashed frames alone. A rig filter with it narrows those sessions by rig. The Status counts do not switch members with the selected option: each counts over its own members (EQB-FR-04, EQB-AC-23).
- `library_delete_equipment` refuses a rig that a session uses (`specs/064-library-inventory/contracts/library.md:27`). Every listed session thus resolves its rig's name.
- Two rigs can share a name. The rig dimension keys on the equipment id, so they stay two options and two groups. Equal names sort by equipment id as the tie-breaker.
- This spec leaves each session's frame-level equipment as it is: camera, `TELESCOP` and focal length in its capture key. The session's evidence still shows them (064 LIB-FR-05).

## Requirements

### Functional Requirements

- **EQB-FR-01**: Sessions MUST offer a Rig facet. It lists every saved rig by name (equipment id as tie-breaker), then "No rig". It is multi-select (Q2): the user picks any number of options, and a session matches when its rig is any picked option.
- **EQB-FR-02**: The Rig facet MUST combine by AND with every other narrowing: the Status facet (064 LIB-FR-17), the issues facet and the search.
- **EQB-FR-03**: The browse read MUST apply every narrowing (Status, rig, issues, search) first. Then it orders by group and sort. Only then does it cut the page with `offset` and `limit`. The matched set, `total`, the group totals and the facet counts MUST NOT depend on `limit` (`apps/desktop-ui/src/features/library/queries.ts:19`). The rows are the matched set's slice at `offset` and `limit`. The frontend MUST NOT filter, search, sort or group the returned rows itself.
- **EQB-FR-04**: Each facet option MUST show its count. The count is the size of the matched set if that facet held only that option, with every other narrowing kept. These options are counted:
  - Status: All, Needs a Target, Not in any Project, Needs calibration, Trashed. Each option counts over its own Status members, whatever option is selected: Trashed over the Trashed members, the other four over the Live members. All counts its members with no further Status narrowing. Location and superseded scope are the same for all five, and every other narrowing is kept.
  - Rig: every saved rig, including those with 0 sessions, then No rig.
  - Issues: With issues.

  The search narrows every count. A facet never narrows its own counts, so each rig option shows its own count, not the union. The Rig and issues counts use the Status members and narrowing of the selected Status option.
- **EQB-FR-05**: A session's rig MUST be its equipment association in state `confirmed`. A session records a rig version under the same rule (`crates/persistence/library/src/rig_versions.sql:56`). Any other session has no rig.
- **EQB-FR-06**: Every equipment dimension MUST be read-only. It MUST NOT change the session identity, capture key, revisions, associations or recorded rig version. It MUST NOT start a regroup, measurement or scan.
- **EQB-FR-07**: The URL MUST keep the Rig filter as `?rig=`, with an equipment id per picked rig and `none` for "No rig". It repeats `?rig=` once per picked option (Q2). The filter survives back, forward and restart like `?filter=`. Sessions MUST drop a value that names no saved rig.
- **EQB-FR-08**: Sessions MUST offer a hideable Rig column. It is shown by default (Q5) and stays visible until the user hides it. Sorting by the column orders the matched set by rig name, with equipment id as tie-breaker. "No rig" comes last in both directions.
- **EQB-FR-09**: Group by MUST offer Rig beside None and Night. Each group header names the rig and its count over the whole matched set. "No rig" comes last. Groups follow rig-name order, equipment id as tie-breaker.
- **EQB-FR-10**: The search MUST match the trimmed text as a case-insensitive substring. It matches against the session's capture key, its framing label and its rig's current name. A suggested rig's name is not matched (Q3).
- **EQB-FR-11**: The rig dimension MUST show the rig's current registered name. A rename MUST change only the display.
- **EQB-FR-12**: PlateVault MUST NOT gain a `{telescope}`, `{rig}` or `{optic_train}` naming token. Naming templates keep their nine tokens (D-W20, `crates/platevault-core/src/naming.rs:184`).
- **EQB-FR-13**: Reserved for the deferred telescope dimension (User Story 3, Q1).
- **EQB-FR-14**: Reserved for the deferred telescope dimension (User Story 3, Q1).
- **EQB-FR-15**: This feature MUST NOT create equipment records from header text (PR #1364 reasoning, a non-goal of `astro-plan-v25w`).
- **EQB-FR-16**: Sessions MUST get its page, matched-set total, group totals and every facet count from one browse read. That read uses one catalog read transaction for all of them, with one location and superseded scope. Each Status option keeps its own members (EQB-FR-04). The issues facet's session set MUST be derived inside that transaction. A session is in it when it carries a session-owned issue that is not dismissed. Those issues are pin drift and changed frames (`crates/platevault-core/src/issues.rs:105-130`), and the dismissals come from `issue_dismissals` in the same transaction. The issue kinds, counts, fingerprints and dismissal rule are those of `Library::issues`. Every row and count in the response uses that one set. No part of the response may come from an earlier snapshot.
- **EQB-FR-17**: Reserved for the deferred telescope dimension (User Story 3, Q1).
- **EQB-FR-18**: Reserved for the deferred telescope dimension (User Story 3, Q1).
- **EQB-FR-19**: Reserved for the deferred telescope dimension (User Story 3, Q1).
- **EQB-FR-20**: A suggested or needs-review association MUST NOT show in the Rig column (Q3). The cell shows `rig.name` when `rig` is set, and "No rig" otherwise. No response field carries a suggested rig. A suggested rig MUST NOT count as a rig in any facet, group, sort or search (EQB-FR-05, EQB-FR-10).

### Key Entities

- **Session rig view**: per listed session, the rig id and its current name. The library derives it on read, as [data-model.md](data-model.md) describes.
- **Browse read**: one request holds the scope, every narrowing, the sort, the group and the page. One response holds the rows, the totals and every facet count ([contracts/library-sessions-equipment.md](contracts/library-sessions-equipment.md)).

## Boundaries

This spec leaves these to their owners:

- Path tokens of any kind (EQB-FR-12). The `telescope` rejected-token fixture in `crates/patterns/src/registry.rs:174` stays.
- The legacy frontend and its DTOs, such as `optical_train_id` in `crates/contracts/core/src/sessions.rs:79`. The rebuild frontend is `apps/desktop-ui`.
- Home's top line and Pending work keep `library_session_filter_counts` as it is (`apps/desktop/src-tauri/src/commands/session_filters.rs:36`).
- The Targets planner rig selector and field of view. 072 owns them (PLAN-TGT-FR-06, PLAN-TGT-FR-11, PLAN-EQ-FR-03).
- Project rig lists and suggestions. 063 FR-018 and D-W37 own them.
- Camera as its own dimension (Q6 default: none).
- Other session lists, such as a Target's sessions or a Project's sessions (Q7 default: the Sessions list only).
- The Status options "Needs review" (064 LIB-FR-17) and "Duplicates" (064 LIB-FR-22). Today's Sessions UI does not offer them. The 064 follow-up owns these gaps. This spec counts the five options the UI has today (EQB-FR-04).

## Success criteria

- **EQB-SC-01**: Take a catalog fixture of 5 000 light sessions over 6 rigs. One browse read with a rig facet, a search and Group by Rig returns in under 500 ms. The release-mode persistence test on CI measures it. Its response holds at most one page of rows. The frontend reads no other page to show the counts or group totals. (The 500 ms figure is this spec's proposal; 064 states no Sessions load budget.)
- **EQB-SC-02**: An automated test proves EQB-AC-05. Catalog rows are byte-identical before and after the test applies and clears every dimension, sort and search.

## Assumptions

- The deferred telescope dimension (User Story 3) needs open PR #2007 (`astro-plan-wre19.16`) to land first. That PR adds the `telescopes` table and a `telescope_id` on rig versions. On main at `cccc88954` a rig version's `OpticsSignature` holds only camera id, focal length and reducer (`crates/platevault-model/src/rig_version.rs:224-228`). User Stories 1 and 2 need only the `equipment` and `associations` tables on main.
- Today's frontend search also matches its localized session label (`apps/desktop-ui/src/features/library/sessions-page.tsx:97`). The label's night, filter and exposure come from the capture key (`apps/desktop-ui/src/components/domain/session-label.ts:26-35`), so the backend matches their raw key text. A localized display form, such as "No filter" or a formatted exposure, is not matched.
- Session-owned issues (pin drift and changed frames) come from catalog rows alone: the calibration queue, each session's intake and `issue_dismissals` (`crates/platevault-core/src/issues.rs:51-53`, `:105-130`; `crates/persistence/library/src/issues.rs:117-136`). That is why EQB-FR-16 derives them inside the browse transaction. Issues owned by a location or an import are not session-owned and do not enter the issues facet.
- A follow-up amends 064 LIB-FR-17 to point at this spec once the owner accepts it. This PR leaves 064 alone, because open PR #2073 changes `specs/064-library-inventory/spec.md`.

---
id: J02
title: Move newly-arrived frames from an inbox drop folder into the library
version: 9
status: deprecated
last_reviewed: 2026-07-14
actors: [astrophotographer]
surfaces: [inbox-confirm, plans, audit]
interfaces: [desktop-ui, desktop-ui-macos]
trace:
  - pre-migration journey.md @ git 42c596d6
  - deltas/2026-07-14-jval-docdrift.md
  - PR #938 (fixes #557 — Inbox page infinite render loop)
  - PR #939 (fixes #552, #569, #553, #554 — mixed-folder banner copy,
    scrollable detail body, missing-attribute banner placement)
  - PR #898 (framing-attribution backend: ranked attribution candidates +
    chosenAttribution apply-path at Inbox confirm)
  - issue #943 (`inbox.attribution.suggest` + Inbox attribution picker —
    the UI caller for PR #898's backend)
  - docs/product/journeys/J02-ingest-review-reclassify-confirm-move/deltas/2026-07-14-q27-f5.md,
    2026-07-14-q27-f6.md, 2026-07-14-q27-f10.md (legacy pre-merge drafts;
    superseded by S5 below)
  - docs/development/windows-journeys/journey-11-framing-clustering-attribution.md
  - e2e-agentic-test/041-inbox-plan-surface/mixed-folder-single-type-subitems/scenario.md
  - e2e-agentic-test/041-inbox-plan-surface/missing-mandatory-gate/scenario.md
  - e2e-agentic-test/041-inbox-plan-surface/reclassify-field-agnostic/scenario.md
  - e2e-agentic-test/041-inbox-plan-surface/confirm-move-vs-catalogue/scenario.md
  - e2e-agentic-test/041-inbox-plan-surface/plan-overlay-apply-audit/scenario.md
  - e2e-agentic-test/025-filesystem-plan-application/plan-overlap-guard/scenario.md
  - e2e-agentic-test/journeys/grand-inbox-journey/scenario.md
  - spec-058-inbox-drop-parent-items (D-001, D-006, D-007, FR-001–FR-009,
    FR-015–FR-017, FR-023, FR-025, SC-001–SC-004, SC-010 — a scanned folder
    produces no placeholder inbox item; source-group row before classification,
    N item rows after, no aggregate row ever)
  - specs/058-inbox-drop-parent-items/sc-009-boundary.md (SC-009 is knowingly
    NOT delivered by spec 058; the supersession mechanism lands in
    specs/tiny/reclassify-split-per-item-and-rederivation.md, PR #1097)
  - PR #1740 (explicit approval before an inbox plan applies)
  - PR #1724 (one pattern token renders one folder level)
  - spec-054-adaptive-detail-dock (FR-001, FR-003, FR-005 — shared adaptive
    dock: Inbox uses the same side-≥1400px/bottom-below placement, per-page
    Auto/Bottom/Right override, and drag-resizable side width as every other
    list page; FR-014/FR-015's permanent Inbox split was never built and was
    withdrawn in #1068)
---

## Goal

Deprecated 2026-12-11: this legacy journey describes the pre-rebuild app and is no longer validated. See J31 (Import; not equivalent to the inbox move) and J37 (confirm and cull a new night). The body below is kept for history.

The user has raw frame files sitting unorganized in an inbox drop folder and
wants them safely relocated into the registered light-frames library, with
any missing per-frame metadata resolved before anything moves. "Done" is:
every file that started in the inbox now lives at its computed destination
path under a registered library root, no file was moved without an
explicit, reviewed plan, and the action is visible in the audit history.

## Preconditions

- P1: At least one inbox root and at least one registered light-frames
  library root exist.
- P2: One or more files sit under the inbox root, not yet scanned.

## Steps

### S1 — Rescan the inbox and see items split by type {#S1}
- **Do:** Trigger a rescan of the inbox.
- **Expect:** A newly scanned folder appears in the queue immediately, as a
  single **source-group row** — the folder itself, not an inbox item. That row
  is structurally non-confirmable: it has no frame type, no classification, no
  confirm affordance, and states nothing about its files beyond what scanning
  alone established. Once classification runs on that folder, its source-group
  row is replaced by exactly N **item rows**, one per detected frame-type
  group: one row for a uniform folder, N rows for a folder whose files mix
  frame types (e.g. `light · Ha · 300s`, `light · Ha · 120s`, `dark · 300s`).
  Every row states only facts about its own files. Siblings from one folder
  remain identifiable as a set, and grouping the list by folder shows them
  together under one header; grouping by target or frame type nests them
  correctly. The inbox badge, the status-bar breakdown, and the number of
  visible rows agree by construction, because there is no additional row to
  reconcile away.
- **Expect (negative):** Scanning never creates an inbox item representing a
  folder as a whole — no placeholder, not even transiently, and no aggregate
  row survives classification alongside the item rows it produced. No queue
  item is shown as an undifferentiated "mixed" type. No sibling in a split set
  is primary or distinguished; none carries the others' lifecycle. The badge
  never disagrees with the number of visible queue rows.
  Opening the Inbox page and leaving it open never spins the page in a runaway
  re-render loop (previously the page re-rendered continuously the entire
  time it was open, driven by an unstable page-status node identity and a
  freshly-allocated empty-items array while the item-list query was
  unresolved).
- **Expect (negative):** Replacing a source-group row with its item rows never
  silently drops the user's selection.
- **Trace (stability):** `apps/desktop/src/features/inbox/InboxPage.tsx`
  (`useSetPageStatus` call site, `listData?.items ?? []`); PR #938 fixes
  #557.
- **Trace (058):** spec-058 FR-001/FR-004 (no frame-type-less item ever
  created or exposed), FR-002/FR-003 (1 row for uniform, N for N groups),
  FR-005/FR-006 (sibling set, no primary), FR-015/FR-016/FR-017 (scan creates
  the source group; classification replaces its row), FR-023 (selection
  continuity), FR-025 (group-by-folder), D-001/D-006/D-007. **Not yet
  implemented as of `38227ca3`** — see G2.

### S2 — Inspect an item's per-file detail {#S2}
- **Do:** Open Sessions → Import, proceed to Preview, and read the Files table.
- **Expect:** The Files table lists each file with its filename, frame type, destination path, size and state (for example `a.fits · Light · Ready`). It shows the source filename, not the source path. Per-file detail is not an Inbox dock: there is no Inbox in the rebuild.
- **Trace (current):** `specs/071-storage-custody/spec.md:118,120` (STO-IMP-FR-01: the app has no Inbox); `apps/desktop-ui/src/features/library/import-review.tsx:12-16, 201-224`. The Inbox dock is out of date (w1 J02 S2).

### S3 — Resolve missing metadata via bulk reclassify {#S3}
- **Do:** Read a held file and resolve it in the Import preview.
- **Expect:** A file with no frame type is Unclassified: it is held in the preview until the user sets a type (`Type as` / `Leave out`). It is never imported untyped. A held file does not block other ready files in the same import.
- **Expect:** An unclassified Target does not block Import. There is no bulk correction across an Inbox queue.
- **Trace (current):** `specs/071-storage-custody/spec.md` STO-IMP-FR-02, STO-IMP-FR-03; `apps/desktop-ui/src/features/library/import-review.tsx:224-236`. The bulk-reclassify step is out of date (w1 J02 S3).

### S4 — Choose a destination library root, when more than one applies {#S4}
- **Do:** If more than one Captures location is registered, choose the import's destination role location with Use location.
- **Expect:** The choice applies to the whole import, not to one item. With one Captures location, no Use action is shown.
- **Trace (current):** `specs/071-storage-custody/spec.md:119` (STO-IMP-FR-02: a role with several locations, one chosen per import); `apps/desktop-ui/src/features/library/import-review.tsx:116-143`. The per-item root picker is out of date (w1 J02 S4).

### S5 — Confirm a classified item into a plan {#S5}
- **Do:** Confirm a fully-classified (not needs-review) item.
- **Expect:** Confirm turns the item into a reviewable plan; it never
  moves a file by itself. If no destination root was pre-selected in S4
  and more than one valid root exists, confirm still proceeds, a toast
  tells the user to choose a destination, and the root choice surfaces
  inside the plan review surface (S6) rather than an inline dialog at
  confirm time. Once a plan exists, the item stays visible in the queue,
  now marked "planned" — it does not disappear from the list.
- **Expect (negative):** No file on disk changes as a result of Confirm
  alone.
- **Expect (light-frame items — attribution pick):** Confirm on a
  light-frame item first shows a ranked list of attribution suggestions
  matching the item against existing framings and projects: add to a
  framing, start a new framing (including a mosaic project's first new
  panel), add to a project flagged with an optic-train mismatch, or start
  a new project. A candidate whose project is completed carries a reopen
  warning about archived raw subs. A "Leave unassigned" option is always
  offered. Picking an option and choosing "Confirm with this attribution"
  produces the plan and persists framing/project membership in the same
  single confirm call. Cancelling dismisses the list without creating a
  plan.
- **Expect (negative):** No option is preselected, and no plan is created
  while the list is on screen. Membership is written only for the option
  the user picked. A confirm that fails, or is refused because the plan
  can no longer be opened, creates no framing or project and reopens no
  completed project.
- **Trace:** `crates/app/inbox/src/attribution.rs`
  (`suggest_candidates`, `resolve_chosen_attribution`,
  `PendingAttribution::write`),
  `apps/desktop/src-tauri/src/commands/inbox.rs`
  (`inbox_attribution_suggest`),
  `apps/desktop/src/features/inbox/AttributionPicker.tsx`,
  `apps/desktop/src/features/inbox/InboxPage.tsx` (`handlePickAttribution`).
  Issue: #943.

### S6 — Review the plan before anything touches disk {#S6}
- **Do:** Open the plan review surface (e.g. via a "Review plans (N)"
  control) for one or more planned items.
- **Expect:** Every plan item shows its action and its source and
  destination path in full. Closing the review (Escape or Discard) causes
  no mutation. A pending destination-root choice from S5 is resolvable
  from inside this surface.
- **Expect (negative):** Nothing under the inbox or the destination root
  changes as a result of opening or discarding this review.
- **Trace (correction):** dropped "any protection status" — the Inbox
  move-plan review surface is `PlanApprovalOverlay`/`PlanPanel.tsx`
  (`apps/desktop/src/features/inbox/`), which has no protection-status
  rendering at all. The generic `PlanReviewOverlay`
  (`apps/desktop/src/features/plans/PlanReviewOverlay.tsx`) that DOES
  gate on protection (spec-016 `PlanProtectionGate`) explicitly documents
  itself as NOT used by Inbox: "Feature-specific bulk surfaces (the
  inbox multi-plan PlanApprovalOverlay) predate it and remain separate."
  Protection is a source/archive-plan concept (spec-016); it does not
  currently apply to inbox move-mode plans.

### S7 — Apply the plan {#S7}
- **Do:** Apply one plan item, or apply all reviewed plan items.
- **Expect:** Applying reports an aggregate outcome (a toast naming the
  applied count and, when any item failed, the failed count) for both
  single-item and apply-all/apply-selected flows. Files move to the path
  resolved from the per-frame-type folder pattern (e.g.
  `{target}/{filter}/{date}/light/`).
- **Expect:** One pattern token always renders exactly one folder level, no
  matter what the metadata says: a `FILTER` of `Ha/OIII` or an `OBJECT` of
  `M42/Trapezium` lands in a single folder whose name contains no separator,
  so the applied path has the depth the reviewed plan showed. A target name
  carrying a Greek letter (`α Centauri`) resolves to its own folder rather
  than falling back.
- **Trace (paths):** `crates/safe-filename/src/lib.rs:105` (`/` is
  substituted like every other reserved character), `:210-220`
  (`EmptyAfterSanitize` instead of an empty segment); PR #1724.
- **Expect:** The Apply gesture stays one click: applying records the user's
  approval for exactly the plans that were on screen, then applies them.
- **Expect (negative):** A plan whose source file changed on disk since it
  was confirmed refuses to apply rather than silently applying an outdated
  action list. A destination collision is refused rather than silently
  overwritten.
- **Expect (negative):** No inbox plan is ever applied without an approval
  the user's own gesture recorded: a plan carrying no approval is refused
  with `plan.approval_required` and nothing moves. A plan that appeared after
  the render the user reviewed is therefore refused rather than applied
  unseen — in an apply-all it is reported in the failed count, not moved.
- **Trace (approval):** `crates/app/core/src/inbox_plan.rs:202-212` (reads
  the recorded approval, never mints one; `:56-59`
  `ErrorCode::PlanApprovalRequired`);
  `apps/desktop/src/features/inbox/useInboxPlanApplyFlow.ts:97`, `:131-133`
  (batch handlers approve the displayed plans only); the mkdir-only
  `plans::auto_apply` path remains the one documented auto-apply exception;
  PR #1740.
- **Trace (correction):** the backend apply response
  (`InboxPlanApplyResult { inboxItemId, planId, state, error }`) carries a
  per-item error, but no inbox UI code renders it per item — only an
  aggregate count reaches the user
  (`apps/desktop/src/features/inbox/InboxPage.tsx`
  `handleApplySelected`/`handleApplyAll`). Corrected from "a failed item
  is identifiable by name with a reason." Also dropped the unverified
  "View session" post-apply link claim — no such affordance found in
  `PlanPanel.tsx`/`PlanApprovalOverlay.tsx`/`usePlanApplyProgress.ts` or
  the message catalog. Stale-source refusal is confirmed via the executor
  CAS check (`crates/fs/executor/src/ops/cas_check.rs:43`, called from
  `run/loop_.rs:467`); destination-collision refusal is confirmed via
  `FailureCode::ConflictDestinationExists`
  (`crates/fs/executor/src/failure.rs:63`, `:113`, `:178` — a destination that
  already exists is an item failure, never an overwrite).

### S8 — Verify the applied outcome {#S8}
- **Do:** After an import, check Activity and Sessions.
- **Expect:** Import records per-item results and an exact summary in Activity (imported, skipped duplicates, held, blocked, failed verifications, Move sources trashed or kept). Lights appear in Sessions and calibration frames in the Calibration library. There is no Inbox badge or Confirm all counter.
- **Trace (current):** `specs/071-storage-custody/spec.md:123,125` (STO-IMP-FR-06, STO-IMP-FR-08); `specs/064-library-inventory/spec.md:105`. The Inbox counters are out of date (w1 J02 S8).

## Success criteria

- SC1: After S1, a classified source folder mixing frame types produces
  exactly N single-type queue items (N = distinct detected type/setting
  combinations in that folder) and zero aggregate rows — not 1 mixed item,
  and not N items plus a folder row.
- SC2: An item missing a mandatory attribute cannot be confirmed through
  either the UI (Confirm disabled) or a direct confirm request (typed
  `inbox.missing_path_attributes` rejection) — S3.
- SC3: Every file present in the inbox before S1 is, by the end of S7,
  either present at its resolved destination path under a registered
  library root, or still queued, with the backend apply response
  recording a per-item failure reason even though the current UI only
  surfaces an aggregate applied/failed count (S7).
- SC4: Every successful apply in S7 and every refused destination
  collision in S7 has a matching row in the audit history (S8).
- SC5: A plan whose source file changed after confirm is refused at apply
  time, never silently applied (S7).
- SC6: A folder scanned but not yet classified is visible in the queue as
  exactly one row, and that row cannot be confirmed (S1).
- SC7: Confirming one sibling of an N-way split leaves the other N−1 unchanged
  in state, classification, and plan binding (S5).

## Known gaps

- G1: (dissolved 2026-07-15) — tracked as issue #880; registry editor UI exposes only common fields.
- G2: The spec-058 behaviour described in S1, S2, SC1, SC6 and SC7 is the
  SPECIFIED end state and is **not yet implemented** as of `38227ca3`
  (2026-07-20); phases 2–4 are in flight in a parallel lane. What still holds
  on that commit: scanning creates a folder placeholder inbox item
  (`apps/desktop/src-tauri/src/commands/inbox.rs::persist_folder_placeholder`),
  the placeholder is hidden from the queue by a read-side suppression
  predicate (`crates/persistence/db/src/repositories/inbox.rs::exclude_split_placeholder!`,
  which spec-058 SC-007 deletes), and no source-group row is rendered — the
  Inbox list has no source-group row type
  (`apps/desktop/src/features/inbox/InboxPage.tsx` uses `sourceGroupId` only
  as a detail key/prop). Validate S1/S2 against this gap, not against the
  journey body, until spec 058 lands.
- G3: SC-009 of spec 058 (a superseded sibling's open plan is blocked and the
  user gets an explicit superseded signal) is **knowingly not delivered by
  spec 058** and is therefore deliberately absent from this journey. It lands
  with `specs/tiny/reclassify-split-per-item-and-rederivation.md` (PR #1097).
  See `specs/058-inbox-drop-parent-items/sc-009-boundary.md`. Until then, a
  folder-wide reclassify refusal survives when any sibling has an open plan —
  that refusal is intended, not a defect.

## Delta log

- **Δ2** 2026-07-17 · S5 · behavior-change
  Confirm's backend now computes ranked framing/project attribution
  candidates for light-frame items and accepts a `chosenAttribution` pick
  that persists membership at confirm time — but no Inbox UI surfaces
  either the candidates or the pick, so nothing changes on screen for this
  step yet.
  Evidence: PR #898 · by: journey-scribe (intent-gated)

- **Δ3** 2026-07-17 · S1, S2, S3 · behavior-change
  The Inbox page no longer runs a continuous re-render loop while open
  (PR #938 fixes #557). The stale "mixed" parent-row banner (S1's known
  `#549` residual-row case) no longer promises a Confirm-triggered split
  that cannot happen — it now describes the automatic single-type-item
  split that already occurred (PR #939 fixes #552, #569). The detail body
  is now its own scroll region instead of being clipped by the docked
  panel's overflow (PR #939 fixes #553). The missing-required-attribute
  banner (S3) now renders inline in the Files column, below the popover
  trigger it explains, instead of as a separate trailing alert column (PR
  #939 fixes #554).
  Evidence: PR #938 (fixes #557), PR #939 (fixes #552, #553, #554, #569) ·
  by: journey-scribe (intent-gated)

- **Δ4** 2026-07-19 · S1 · behavior-change
  A folder row whose files resolve to no frame type no longer reports
  "classified" in the Type column. It now reads "unclassified", agreeing
  with what the detail panel already said about that same item — the list
  badge is read from the item's own cached classification instead of from
  its scan state, which is set to "classified" for every scanned folder
  regardless of the result.
  Evidence: commit 4a96389b (fix(inbox): list badge no longer reports
  Classified for an unsplit folder), issue #711 Instance A · by:
  journey-scribe (intent-gated)

- **Δ5** 2026-07-20 · S5 · behavior-change
  Confirm on a light-frame item shows a ranked attribution picker before
  creating the plan. The user's pick rides the same single confirm call
  that creates the plan, so framing/project membership is persisted at
  confirm time. Nothing is preselected and nothing is merged without a
  pick. A read-only `inbox.attribution.suggest` command supplies the
  candidates; reading them from the confirm response was unusable, because
  that confirm's plan blocks any second confirm on the item.
  Evidence: issue #943, spec-008 US7/FR-019/FR-022/SC-008 · by: rust-pro

- **Δ6** 2026-07-21 · S1, S2, SC1, +SC6, +SC7, +G2, +G3 · behavior-change
  A scanned folder no longer produces a placeholder inbox row. Before
  classification the folder appears as a source-group row that is structurally
  non-confirmable; after classification it becomes exactly N item rows, one
  per frame-type group, with no aggregate row alongside them and no hidden row
  to suppress. Every row states only facts about its own files, so the badge,
  the status-bar breakdown and the visible rows agree by construction. The
  residual "mixed" parent row and its advisory banner are gone. SC-009's
  supersession signal is explicitly NOT part of this change (G3).
  Evidence: spec-058-inbox-drop-parent-items (D-001/D-006/D-007,
  FR-001–FR-009, FR-015–FR-017, FR-023, FR-025) ·
  by: journey-scribe (intent-gated) · IMPLEMENTED on
  spec/058-inbox-drop-parent-items (PR #1194); Layer-3 journeys green in CI
  on both Linux and Windows

- **Δ7** 2026-08-24 · S7 · behavior-change
  Applying an inbox plan now requires an approval recorded by the user's own
  gesture: the Apply / Apply all controls approve exactly the plans they
  displayed and the backend refuses an unapproved plan with
  `plan.approval_required`. Previously the apply use case minted its own
  approval, so a plan that appeared after the render was applied unseen and
  the audit record credited the approval to the code.
  Evidence: PR #1740 (c0f7e10ea) · by: journey-scribe (intent-gated)

- **Δ8** 2026-08-24 · S7 · behavior-change
  A metadata value containing `/` no longer adds a folder level to the
  applied destination — one token renders one segment — a dots-only literal
  segment no longer vanishes, and a Greek-letter target name such as
  `α Centauri` is accepted instead of being rejected as mixed-script.
  Evidence: PR #1724 (7b6867f04) · by: journey-scribe (intent-gated)

- **Δ9** 2026-12-11 · S2, S3, S4, S5 · behavior-change
  Import has no Inbox. The Files table shows each file's name, type,
  destination path, size and state. A file with no type is held until the user
  sets one. With several Captures locations the user picks one per import with
  Use location.
  Evidence: specs/071-storage-custody/spec.md STO-IMP-FR-01, STO-IMP-FR-02;
  PR #2154 · by: agent (intent-gated)

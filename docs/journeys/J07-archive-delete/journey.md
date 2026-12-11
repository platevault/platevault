---
id: J07
title: Archive a completed project, then trash or permanently delete it
version: 7
status: deprecated
last_reviewed: 2026-07-14
actors: [astrophotographer]
surfaces: [archive, projects, plans, audit]
interfaces: [desktop-ui, desktop-ui-macos]
trace:
  - pre-migration docs/product/journeys/J07-archive-delete/journey.md @ 66026463
  - deltas/2026-07-14-jval-docdrift.md (folded — verified in apps/desktop/src/features/projects/ProjectDetail.tsx)
  - deltas/2026-07-14-q15-t123.md (folded — verified in crates/app/core/src/protection.rs)
  - deltas/2026-07-14-q16-t132.md (folded — verified in apps/desktop/src/features/archive/ArchiveTable.tsx, ArchiveDetail.tsx)
  - specs/016-source-protection-defaults/spec.md (FR-004, SC-003)
  - specs/030-ui-audit-revision/spec.md (FR-090, FR-130–FR-134, FR-135–FR-140)
  - e2e-agentic-test/017-cleanup-archive-review-plans/archive-lifecycle/scenario.md (D7/D14/D15/D24)
  - docs/development/journey-run-2026-07-14.md (Journey 7 section — live-app validation, build 7e522c16)
  - PR #401, PR #415, PR #826, PR #849
  - PR #883 (issue #732 — send-to-trash and permanently-delete perform real
    filesystem work; the earlier audit-only stubs are gone)
  - spec-054-adaptive-detail-dock (FR-004 — shared adaptive dock)
  - PR #1190 (design-refresh handoff 06 — Approve & apply variant scoped to
    delete-only plans)
  - PR #1738 (archive destination containment)
---

## Goal

Deprecated 2026-12-11: this legacy journey describes the pre-rebuild app and is no longer validated. See J28 (verified archive transfer) and J34 (Archive on Wrap up Finish); permanent delete has no successor. The body below is kept for history.

An astrophotographer who considers a project's imaging work finished moves
that project's files out of the active library into a reviewable, audited
archive location. Before archiving, reviewed files go to the OS Trash. "Done"
means: the project's files are relocated only through an approved, reviewable
plan; the project's lifecycle field reads `archived` only after that plan has
actually been applied; and no permanent deletion exists.

## Preconditions

- P1: An open Project exists with no change pending and no PlateVault operation running on it.
- P2: The project has real files on disk under a registered library root
  (source) available to archive.

## Steps

### S1 — Start wrapping up a Project {#S1}
- **Do:** From the Project's menu choose **Wrap up…**. Press **Proceed** on Clean up, then on Move to Trash (S6 runs here, before any archive), until Finish opens. S2 and S3 follow on the same Project after Finish.
- **Expect:** One Wrap up dialog runs Clean up, Move to Trash, then Finish, in that order. Each step lists the exact files its action moves, and **Back** reopens the step before. Finish offers **Archive and close** or **Close without archive**. Archive and close stays disabled until a destination is set and at least one session is checked.
- **Expect (negative):** Opening or proceeding through the dialog never marks the Project Archived; an empty step records Skipped or Finished and moves nothing. Escape and Cancel change nothing only on a step not yet confirmed: **Proceed** calls projectCleanUp or projectWrapUpTrash at once, and closing the dialog afterwards does not undo either call.
- **Trace:** `065 PRJ-FR-14` (the Wrap up… item, the step order); `apps/desktop-ui/src/features/projects/wrap-up.tsx:1-22,23-28,126-130,259,346`; `apps/desktop-ui/src/features/projects/wrap-up-flow.tsx:81,146`; `docs/journeys/REBUILD-MAPPING.json:36-38`; J34.

### S2 — Review the generated archive plan {#S2}
- **Do:** Review the plan's item list before approving.
- **Expect:** Each item shows both its source path and its destination path
  (the app-managed archive folder for this plan). Items from a protected
  source are called out separately from normal/unprotected items and are
  flagged as requiring acknowledgement, with a stated reason.
- **Expect:** Acknowledging a protected item writes a durable audit record
  (checkable via the Audit Log) for that acknowledgement.
- **Expect (negative):** Approving/applying the plan stays unavailable until
  every protected item has been individually acknowledged.
- **Trace:** crates/app/core/src/protection.rs (`plan_protection_check`,
  `acknowledge_protected_item`); specs/016-source-protection-defaults/spec.md
  FR-004.

### S3 — Apply the archive plan {#S3}
- **Do:** Approve and apply the reviewed plan.
- **Expect:** "Approve & apply" (`plan-review-approve-apply`) renders in the
  app's neutral primary style, not the red destructive style: the shared
  plan-review overlay (also used by J06) styles an item destructive when its
  action is `delete`, or when the plan's destination is the OS bin. An
  archive plan's items all carry action `archive` and its destination is the
  archive folder, so neither holds.
- **Expect:** Files move into an app-managed, collision-free archive folder
  scoped to this plan (`.astro-plan-archive/<planId>/…`, a documented
  deviation from the originally specced token-pattern destination, D24).
  Only once apply succeeds does the project's lifecycle flip to `archived`,
  and the project's Edit pane becomes read-only with a stated reason.
- **Expect (negative):** If apply has not run, or fails, the lifecycle stays
  unchanged and the Edit pane stays editable.
- **Expect (negative):** Apply never overwrites an existing file at the
  destination.
- **Expect (negative):** No file is ever written outside the library root the
  project's files live under, even if the plan's stored archive destination
  points there: apply refuses such an item, marks it `refused` with
  `root_escape` (or `path.invalid` for an unrooted relative destination),
  keeps the file where it is, and carries on with the plan's remaining items
  rather than pausing the run. A refused item leaves the project's lifecycle
  unchanged.
- **Trace:** `crates/fs/executor/src/run/loop_.rs:171-188`
  (`resolve_item_paths` resolves the archive destination against the source
  root through the same gate as the other two sides), refusal codes at
  `crates/fs/executor/src/ops/path_gate.rs:125-132`, refusal handling and
  run continuation at `crates/fs/executor/src/run/loop_.rs:442-461`
  (`triggers_pause` is false for both codes,
  `crates/fs/executor/src/failure.rs:168-170`); PR #1738.

### S4 — Find the archived Project in the Projects list {#S4}
- **Do:** Open Projects and set the State filter to **Archived**. Search by Project name or subject, and sort by any column.
- **Expect:** The archived Project appears as a row with its subjects, rigs, goals, next step, pending changes and State **Archived**. A Closing Project reads with Closed. The list holds only real Projects.
- **Expect:** Opening the row opens the Project page. There is no separate Archive page.
- **Expect (negative):** A missing value reads **None**, never a fabricated `0`. The search does not match archive reason or original path.
- **Trace:** `apps/desktop-ui/src/features/projects/projects-page.tsx:2-10,34-38,67,98,124`; `065 PRJ-FR-25,32`; `docs/journeys/REBUILD-MAPPING.json:36-38`.

### S5 — Read the archived Project and its Activity journal {#S5}
- **Do:** Open the archived Project, then open Activity.
- **Expect:** The Project header reads Archived and its menu has no Wrap up… and **Edit…** is unavailable, saying "Project closed · Duplicate ▸". Storage custody requires Activity to list the archive transfer as its own entries, each with its per-item phases (copied, written, verified, references updated, retired).
- **Expect (negative):** The Project page holds no transfer journal of its own, and Activity shows no entry for a transfer that never ran.
- **Gap:** Today Activity builds rows from scans, measurements and adoptions only (`apps/desktop-ui/src/features/activity/activity-page.tsx:40-47,62-72`), so archive entries and per-file phases cannot be read there yet. See G7.
- **Trace:** `065 PRJ-FR-25`; `071 STO-FR-06,07`; `apps/desktop-ui/src/features/projects/project-page.tsx:5-8`; `apps/desktop-ui/src/routes.tsx:153`; J28 S5, S6.

### S5a — A closed Project cannot be restored {#S5a}
- **Do:** Open the archived Project's menu.
- **Expect:** The menu offers **Duplicate…**; **Edit…** is unavailable. There is no Restore, no Reopen and no Wrap up…. Duplicate… copies only the parts the user leaves on (goals, notes and settings can each be turned off; `apps/desktop-ui/src/features/projects/duplicate-dialog.tsx:67-69`; `065 PRJ-FR-30`), and no files; it is how the user continues the work.
- **Expect (negative):** No path returns archived files to their original location or reopens the Project.
- **Trace:** `065 PRJ-FR-25,30`; `docs/journeys/J28-verified-archive-transfer/journey.md:23`; `apps/desktop-ui/src/features/projects/project-page.tsx:5-8`.

### S6 — Move files to the OS Trash before archiving {#S6}
- **Do:** Run this from S1, before Finish and before S3: once S3 archives the Project, Wrap up… is gone from its menu. Otherwise start S6 on a second open Project that has eligible files. In Wrap up, on **Move to Trash**, tick the groups to move (rejected frames, Processing files, duplicate copies) and press **Proceed**.
- **Expect:** The step lists each file it moves, and each refused file with its reason, such as "Linked by {project} ▸". Approved files go to the OS Trash once they pass the custody rules. The step shows per-item outcomes and an exact complete or partial summary,.
- **Expect:** Trash comes before Archive. Proceeding with nothing selected records the step Skipped.
- **Expect (negative):** A volume with no Trash refuses the item and offers Keep files or Reveal location. No file is deleted permanently.
- **Trace:** `065 PRJ-FR-14,15`; `071 STO-FR-05`; `apps/desktop-ui/src/features/projects/wrap-up.tsx:12-14`.

### S7 — No permanent deletion exists {#S7}
- **Do:** Look in the Project menu, every Wrap up step and Finish for a permanent-delete command.
- **Expect:** None exists. Trash is the only removal, and recovery relies on the OS Trash, with no guarantee once it is emptied.
- **Expect (negative):** No typed-confirmation delete and no setting that adds one. Do not add a destructive command to satisfy this step.
- **Trace:** `071 STO-FR-05` ("No permanent-delete fallback exists"); `065 PRJ-FR-15`; `docs/journeys/REBUILD-MAPPING.json:36-38` (permanent delete has no successor).

### S8 — Reveal archived files {#S8}
- **Do:** Choose the platform-native reveal control ("Show in File
  Explorer" on Windows) for a selected archived entry.
- **Expect:** The control is present and its label follows the OS-native
  convention.
- **Expect (negative):** Today this control is always disabled — it does
  not silently no-op; a tooltip states it, and no files are opened (see
  Known gaps G3).

## Success criteria

- SC1: Wrap up… on an open Project opens one dialog whose steps run Clean up, Move to Trash, Finish, and no step changes the lifecycle on its own (S1).
- SC2: A project's lifecycle field reads `archived` if and only if an
  `origin=archive` plan for that project has been applied (S3).
- SC5: Every protected-item acknowledgement during archive-plan review
  (S2) resolves to a durable `audit_log_entry` row.
- SC6: Every Trash step lists each file it moves and each refusal with its reason, and sends nothing to permanent deletion (S6).
- SC7: No permanent-delete command and no Restore exists anywhere in the Project menu or Wrap up (S5a, S7).
- SC9: Every file written by an applied archive plan lies under the library
  root its source lay under; an item that would write outside it ends
  `refused` with zero bytes written and does not stop the run (S3).

## Known gaps

- G1: (dissolved 2026-07-15) — tracked as issue #885; Restore is a reviewable restore-plan generator, archive confirmed a real file move.
- G2: (dissolved 2026-07-15) — tracked as issue #886; masters archivable tracked as #886; targets stay non-archivable (DB-only); session files archivable via session-scoped cleanup flow (J06 S5-S6).
- G7: Activity does not yet list archive transfers or their per-file phases (S5).
- G3: (dissolved 2026-07-15) — tracked as issue #874; reveal is a permanently disabled stub.

## Delta log

- **Δ2** 2026-07-14 · S4, S5 · behavior-change
  Archive adopts the shared value renderer: missing size/reason never
  render as a fabricated value (S4). The detail pane drops its duplicate
  "Details" table (archived-at/reason/size/type/path all already shown on
  the row or in the header) in favor of a minimal header plus the audit
  history, per the detail-panel-adds-new-information rule (S5).
  Evidence: PR #849 (merged 2026-07-14T20:01Z),
  specs/030-ui-audit-revision/spec.md FR-135–FR-140 (Wave-0 Q16, decision
  T133) · by: journey-scribe (intent-gated)

- **Δ3** 2026-07-17 · S5 · behavior-change
  Archive detail now uses the shared adaptive dock (side when wide,
  bottom when narrow, resizable, pin persists) — same mechanism as
  Sessions/Calibration/Projects/Targets.
  Evidence: spec-054-adaptive-detail-dock (FR-004) · by: journey-scribe
  (intent-gated)

- **Δ4** 2026-07-20 · S3 · behavior-change
  "Approve & apply" on the archive plan now renders in the neutral primary
  button style instead of the red destructive style, since an archive plan
  never deletes — previously the button was unconditionally styled
  destructive regardless of plan content, on every plan reviewed through
  the shared `PlanReviewOverlay` (also used by J06).
  Evidence: PR #1190 · by: journey-scribe (intent-gated)

- **Δ5** 2026-07-15 · S6, S7 · behavior-change
  Send-to-trash and permanently-delete now perform real filesystem work:
  trash hands each archived file to the OS trash/Recycle Bin, and permanent
  delete removes it from disk with no trash copy and no rollback. Both
  previously recorded only an audit event and left every file in place.
  Evidence: PR #883 (issue #732) · by: journey-scribe (intent-gated)

- **Δ6** 2026-08-24 · S3, +SC9 · behavior-change
  An archive plan item whose stored archive destination resolves outside the
  library root is now refused at apply with `root_escape` (or `path.invalid`
  when it has no root and a relative destination) and the file stays put;
  previously that destination was never resolved against any root, so a
  relative value was written relative to the process working directory and an
  absolute one was written wherever it pointed, and the item recorded as
  succeeded.
  Evidence: PR #1738 (de30f13c8), astro-plan-zboex · by: journey-scribe
  (intent-gated)

- **Δ7** 2026-12-11 · S1, S4, S5, S5a, S6, S7, −P3, SC1, SC3, SC4, SC6, SC7, SC8, −G4, G5, G6, +G7 · behavior-change
  Archive starts from Project › Wrap up… (Clean up, Move to Trash, Finish), not an Archive action on a completed Project. Archived Projects are found in Projects › State › Archived, and transfer history is in Activity. Trash comes before archive. There is no Restore and no permanent delete. S6 now runs from S1 before archive; Duplicate copies only the chosen parts; Activity archive entries are a recorded gap (G7).
  Evidence: specs/065-project-goals PRJ-FR-14,15,25,30; specs/071-storage-custody STO-FR-05,06; docs/journeys/REBUILD-MAPPING.json:36-38; astro_plan-801zg · by: journey-scribe (intent-gated)

---
id: J05
title: Run a project from creation through tool launch and output tracking
version: 8
status: draft
last_reviewed: 2026-07-14
actors: [astrophotographer]
surfaces: [projects, plans, audit]
interfaces: [desktop-ui, desktop-ui-macos]
trace:
  - pre-migration journey.md @ git 66026463
  - e2e-agentic-test/008-project-create-onboard-edit/*
  - e2e-agentic-test/024-project-manifests-and-notes/manifests-notes-reveal-labels/scenario.md
  - e2e-agentic-test/011-processing-tool-launch/tool-launch-containment/scenario.md
  - e2e-agentic-test/012-processing-artifact-observation/artifact-attribution/scenario.md
  - e2e-agentic-test/journeys/full-project-lifecycle/scenario.md
  - deltas/2026-07-14-jval-docdrift.md (folded as correction)
  - "spec-054-adaptive-detail-dock (FR-004, FR-011 -- unified adaptive dock, bottom-mode usability at its then-minimum window size)"
  - "PR #1725 (absolute-PATH auto-detect; the macOS working-folder claim corrected in the product)"
---

## Goal
The user turns a set of already-confirmed acquisition sessions into a
tracked project: create it, attach the sessions it should use, watch its
documentation (per-channel numbers, manifests, notes) stay accurate as the
project changes, launch their processing tool against it, and have the
outputs that tool writes get recorded automatically. Done means the project
detail view reflects real attached data at every stage and every filesystem
side effect (folder creation, tool launch, artifact discovery) is either
safe-by-construction or was explicitly reviewed.

## Preconditions
- P1: At least one confirmed acquisition session exists and is unattached to
  any other project (see J02/J03).
- P2: A library root is registered so project folders and tool working
  directories have somewhere valid to resolve into.
- P3: A processing-tool profile (e.g. PixInsight) with a configured
  executable path exists if S5 (tool launch) is to be exercised; project
  creation and the rest of the journey do not require it.

## Steps

### S1 — Create the project {#S1}
- **Do:** Open New Project (from Projects, or from a Target to prefill that
  Target). Enter a name, add one or more subjects (Targets) and choose one or
  more rigs. Optionally add goals directly or copy them from a template, add
  notes, and choose Create.
- **Expect:** Create stays unavailable and names what is missing until the name,
  at least one subject and at least one rig are set. On success the user lands
  on the new Project's page. The Project writes only catalog records; no file
  changes until Apply.
- **Expect (negative):** The library refuses a Project without a subject or a
  rig, so the dialog names the missing field before it submits. A failed rig or
  template read shows its own error with Retry and does not block the rest of
  the dialog.
- **Trace:** `specs/065-project-goals/spec.md:99` (PRJ-FR-01 subjects and rigs
  required; PRJ-FR-05 no file changes until Apply);
  `apps/desktop-ui/src/features/projects/new-project-dialog.tsx:57` (missing
  name, subject or rig), `:73` (navigates to the new Project); `:78-104`
  (subjects, rigs, goals, templates, notes). Replaces the legacy wizard flow
  (processing-tool profile choice, folder-creation toast, duplicate-name error
  on submit); folder creation is now Apply's work (PRJ-FR-05).

### S2 — Attach sources {#S2}
- **Do:** On the project's Sessions step, choose Add sessions… and pick
  sessions from the picker, or add one from the suggestions. To remove a
  session, select it and choose Remove.
- **Expect:** Edit… does not edit sources. The picker offers only Ready sessions
  with settled calibration. Removing a source takes effect immediately, except
  the last confirmed source, which asks for confirmation first.
- **Expect (negative):** Not-yet-confirmed inbox data never appears as an
  attachable source. Removing the last confirmed source without confirmation
  fails (`confirmLastSource` must be true). A Closed or Archived project refuses
  source edits with an explicit reason.
- **Trace:** e2e-agentic-test/008-.../edit-project-sources/scenario.md;
  spec 008 `project.source.remove` contract, `confirmLastSource` (lines 80–83);
  spec 065 PRJ-FR-07, PRJ-FR-08, PRJ-FR-25 (sources join a project on the
  Sessions step, not in Edit…); `apps/desktop-ui/src/features/projects/sessions-tab.tsx`;
  astro_plan-nezfu. The Add sessions picker is not yet built on main; see G3.

### S3 — Review real goal numbers {#S3}
- **Do:** Open the Project page at 1280×640 and at a wide window. Read the
  Sessions tab.
- **Expect:** The Project is a page with the tabs Sessions, Calibrate, View
  and Output. It has no adaptive detail dock, side panel or bottom dock. Each
  goal shows two labelled numbers, "in project" and "captured", in hours and
  minutes for a time goal and as a count for a frame goal. "in project" counts
  the qualifying frames of the sessions the Project holds, not the sessions.
  "captured" counts those plus the matching suggested frames, so with two suggested frames and none held the counts are 0 and
  2. "in project" never exceeds "captured".
- **Expect (negative):** For a time goal an absent value reads as zero
  (`sessions-tab.tsx:443` renders missing seconds as 0); the page does not
  separate missing from zero. No part of the page is unreachable or clipped at the 1280×640 minimum.
- **Trace:** `specs/063-clean-rebuild-contract/spec.md:165-166` (FR-022 Project
  page steps at 165; FR-023 at 166 "in project" and "captured");
  `specs/065-project-goals/spec.md` PRJ-FR-04 (the two numbers);
  `apps/desktop-ui/src/features/projects/project-page.tsx:130-151`
  (`TabBody`, no dock), `:209-214` (tabs);
  `apps/desktop-ui/src/features/projects/sessions-tab.tsx:437-455` (goal
  line, `in-project` and `captured` columns);
  `crates/persistence/library/tests/project_progress.rs:470-480` (captured
  includes suggestions).

### S4 — Track manifests and notes {#S4}
- **Do:** Trigger any lifecycle-relevant change (creation, a source change,
  a later completed cleanup/archive) and, separately, type freeform notes on
  the project.
- **Expect:** Each lifecycle-relevant change appends a new manifest
  snapshot to an append-only list; opening "reveal" on a manifest opens its
  folder. Notes are edited in the Project's Edit… dialog (spec 065
  PRJ-FR-01, PRJ-FR-05) and written when the user chooses Save, against the
  record's revision. There is no autosave and no byte counter.
- **Expect (negative):** No manifest is ever overwritten or removed by a
  later change — the history of prior snapshots stays intact.
- **Trace:** e2e-agentic-test/024-project-manifests-and-notes/manifests-notes-reveal-labels/scenario.md

### S5 — Launch the processing tool {#S5}
- **Do:** With a tool executable configured, choose "Open in {tool}" from
  the project.
- **Expect:** The tool process launches without changing the project's
  lifecycle state. Whether the project's working folder reaches the tool
  depends on how the tool is started: a launch that runs the executable
  directly starts it in that folder, while a macOS launch of an `.app` bundle
  goes through Launch Services, which ignores the caller's folder — every
  seeded macOS profile takes that arm. The one-time hint shown for such a tool
  says only that the tool takes no folder to open, and no longer tells the user
  the working folder is anchored to the project.
- **Expect (negative):** If the project's working directory would resolve
  outside every registered library root, the launch is refused with a
  plain explanation instead of spawning into an unexpected location. If the
  OS itself fails to spawn the process, that failure is reported plainly,
  not swallowed.
- **Expect (negative):** Auto-detecting a tool's executable never offers a
  path that depends on where the app happened to be started: only absolute
  `PATH` directories are searched, so an empty `PATH` element cannot produce a
  candidate resolved against the current folder.
- **Trace:** e2e-agentic-test/011-processing-tool-launch/tool-launch-containment/scenario.md;
  `crates/workflow/profiles/src/launch.rs:12` (the macOS `open -b` arm),
  `:159-166` (`working_dir` is not applied and cannot be), `:148`, `:187`,
  `:198` (`current_dir` on the direct-exec arms); hint string
  `projects_tool_cwd_anchored_hint`
  (`apps/desktop/messages/en-GB.json:1570`); PR #1725.

### S6 — Observe artifacts the tool produces {#S6}
- **Do:** Leave the project open while the processing tool writes files
  into its output folder; separately, close the project and let files land
  while it is closed, then reopen it.
- **Expect:** While open, new files in the output folder are recorded as
  artifacts with a kind (intermediate/master/final) and a confidence level.
  Files written while the project was closed are picked up the next time it
  is reopened.
- **Expect (negative):** The watcher only observes the project's own output
  folder, never the whole library, and the application never modifies or
  deletes an artifact file itself.
- **Trace:** e2e-agentic-test/012-processing-artifact-observation/artifact-attribution/scenario.md

## Success criteria
- SC1: Creating a project with a name, a subject and a rig results in the
  project appearing in the projects list, with no file written (S1).
- SC2: A project without a name, subject or rig is never created; Create names
  the missing field (S1).
- SC3: The last-remaining-source removal is always intercepted by a
  confirmation; every other removal is immediate (S2).
- SC4: A goal's "in project" and "captured" numbers always follow the
  rule in S3 ("in project" counts qualifying frames of held sessions, "captured" adds
  matching suggested frames), and "in project" never exceeds "captured" (S3).
- SC5: The manifest list length only grows; it never shrinks or replaces an
  existing entry (S4).
- SC6: A tool launch whose working directory falls outside all registered
  roots never spawns a process (S5).
- SC7: Every file appearing in a project's output folder — whether the
  project was open or closed at the time — is eventually recorded as an
  artifact with a kind and confidence (S6).

## Known gaps
- G1: Rejecting an unconfirmed session as a project source is enforced by
  the backend but has no dedicated UI path to trigger it today (carried
  from legacy doc). (accepted by user, 2026-07-15)
- G2: (dissolved 2026-07-15) — tracked as issue #887 (also #719); dialog-vs-wizard design review.
- G3: The Sessions step has no "Add sessions…" picker on main yet (its actions
  add all eligible suggestions or one row). Tracked by bead astro_plan-e0r0d.
  S2's picker expectation stands as the spec states it; do not treat it as built.
- G4: S5 and S6 still carry the pre-rebuild wording (tool profile, output
  folder watcher); not reviewed here. Tracked by the rebuild journey drift
  list, astro-plan-97mav.

## Delta log

- **Δ2** 2026-07-17 · S3 · behavior-change
  At the then-current 1100×720 minimum, Project detail was unified onto the
  shared adaptive dock (side when wide, bottom when narrow, resizable, pin
  persists) instead of its previous bespoke side-and-bottom dual layout.
  Evidence: spec-054-adaptive-detail-dock (FR-004, FR-011) · by:
  journey-scribe (intent-gated)

- **Δ3** 2026-07-20 · S2 · behavior-change
  The project edit view now opens as a real dialog (role=dialog, Escape,
  focus trap, backdrop) — previously a bare positioned div with no
  containing block covered the entire 1280x800 window, including the
  sidebar and action bars, with none of those affordances.
  Evidence: PR #1290 (closes #660) · by: journey-scribe (intent-gated)

- **Δ4** 2026-07-20 · S3 · behavior-change
  Total integration time now renders as "1h 30m" (h/m grammar), matching
  Sessions and the setup wizard — previously Projects showed a decimal-hours
  variant ("1.5h") for the same quantity.
  Evidence: PR #1288 (refs #631) · by: journey-scribe (intent-gated)

- **Δ5** 2026-08-24 · S5 · behavior-change
  Tool auto-detect now searches only absolute `PATH` directories, so it can no
  longer suggest an executable path that resolves against whatever folder the
  app was started from. On macOS the one-time hint no longer claims the tool
  starts in the project folder: a bundle launch goes through Launch Services,
  which ignores the caller's folder, and the hint now says only that the tool
  takes no folder to open.
  Evidence: PR #1725 (079da6535) · by: journey-scribe (intent-gated)

- **Δ6** 2026-10-26 · S3 · behavior-change
  The app's minimum window is now 1280×640 on macOS, Windows and Linux; the
  project detail remains fully reachable at that minimum in bottom-dock mode.
  Evidence: D-W163, astro-plan-ocyuc.2, PR #1889 · by: WindowDocs (intent-gated)

- **Δ7** 2026-12-11 · S2 · behavior-change
  Sources join a project on the Sessions step (Add sessions…, suggestions, a
  session row's Add to Project), not in Edit…. Removing the last confirmed
  source asks for confirmation. The Add sessions picker is not built yet (G3).
  Evidence: PR #2153 (astro_plan-nezfu); spec 065 PRJ-FR-07, PRJ-FR-08;
  spec 008 project.source.remove · by: agent (intent-gated)

- **Δ8** 2026-12-11 · S1, S3, S4, SC1, SC2, SC4 · behavior-change
  S1: New Project takes a name, subjects and rigs (goals, notes optional) and
  opens the new Project; folders are not created at creation. S3: the Project
  is a tabbed page with no adaptive dock, and goals show "in project" and
  "captured" ("in project" counts qualifying frames of held sessions, not sessions;
  "captured" includes matching suggested frames; for a time goal an
  absent value reads as zero). The older wizard, folder-outcome toast, duplicate-name-on-submit
  error and dock text are gone from S1 and S3. S4: notes are saved from Edit… with Save; no
  autosave or byte counter. See G4.
  Evidence: specs 063 FR-022 (line 165)/FR-023 (line 166), 065 PRJ-FR-04, PRJ-FR-01/05 (astro_plan-qegxd); new-project-dialog.tsx:57,
  project-page.tsx:130-151 · by: agent (intent-gated)

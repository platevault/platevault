---
id: J01
title: Register data source folders and keep them current
version: 11
status: deprecated
last_reviewed: 2026-07-14
actors: [astrophotographer]
surfaces: [setup, data-sources]
interfaces: [desktop-ui, desktop-ui-macos]
trace: [docs/product/journeys/J01-first-run-setup-data-sources/journey.md, docs/product/journeys/J01-first-run-setup-data-sources/deltas/2026-07-14-jval-docdrift.md, docs/product/journeys/J01-first-run-setup-data-sources/deltas/2026-07-14-q15-t123.md, docs/product/journeys/J01-first-run-setup-data-sources/deltas/2026-07-14-q15-t125.md, docs/development/journey-run-2026-07-14.md, PR-440, PR-686, PR-404, PR-405, PR-826, issue-647, spec-030 FR-130-FR-134, PR #872, PR #893, PR #894, PR #908, PR #907, PR #903, PR #901, PR #904, PR #911, PR #925, PR #1176, PR #1185, spec-061 FR-004, spec-061 FR-005, PR #1719, PR #1733, PR #1737 (an unparsable FITS/XISF header is an error, not a crash)]
---

> **Deprecated.** J19 (index captures in place, `docs/journeys/J19-index-captures-in-place`) replaces this journey. Do not validate J01 or file new beads against it.
> Owner ruling 2026-12-12: S11 and S13 are dropped. There is no Disable/Enable and no per-location protection override.

## Goal
An astrophotographer takes a fresh PlateVault install from an empty database
to a configured library — light, calibration, project-output, and inbox
folders registered, a processing tool pointed at, and an observing site set —
then keeps those data sources current over time (rescan, remap a moved
drive, disable/re-enable, retire an offline one) without ever risking an
unreviewed filesystem mutation. Done means: setup is marked complete and
skipped on every later relaunch, and every data-source lifecycle action
produces both a visible answer-back and a durable audit record.

## Preconditions
- P1: Empty database (first launch), or the user has chosen **Settings →
  Help → Restart setup** and confirmed (a confirm-gated control).
- P2 (for S9–S14 only): setup has already been completed with at least one
  registered source.

## Steps
### S1 — Open the setup wizard {#S1}
- **Do:** Launch the app for the first time, or run Settings → Help → Restart setup (P1) and confirm.
- **Expect:** The wizard opens on one `Welcome to PlateVault` page with the sections Language, Captures, Calibration and Scan. There is no step bar and no seven-step flow. On a restart, every registered location is pre-filled.
- **Expect (negative):** A first-run restart never deletes registered locations.
- **Trace (current):** `apps/desktop-ui/src/features/settings/setup-pages.tsx:2-8`; `specs/064-library-inventory/spec.md` LIB-FR-01 (role-based locations, no workspace root assumed). Replaces the 7-step wizard, which is out of date (w1 J01 S1).

### S1a — Choose a language (Step: Language) {#S1a}
- **Do:** Choose the interface language from the Language select.
- **Expect:** The Language field is a combobox, not a card list. Picking a language switches the wizard text at once (for example `Boas-vindas ao PlateVault`), and the wizard stays on `/setup`.
- **Expect:** The choice persists after Open library and across restarts, and is the same preference Settings → Appearance reads (J10).
- **Trace (current):** `apps/desktop-ui/src/features/settings/language-field.tsx:2-7`; `specs/064-library-inventory/spec.md` (setup as a single page). Card-based language step is out of date (w1 J01 S1a).

### S2 — Add source folders (Step: Source Folders) {#S2}
- **Do:** In the Captures and Calibration sections, add folders with the native picker, one row per folder. Edit each row's display name if needed.
- **Expect:** Captures is Required; Calibration is Optional and can stay empty. Neither has a "Set up later" action. There is no Results section (LIB-FR-32). Each role takes several folders. Each row shows path, role, volume kind (local, removable, network), access state and online state.
- **Expect:** Adding a folder records only access and indexing intent. It indexes in place and does not copy, rename, move or delete anything (LIB-FR-02). Nothing is registered until Add location in the section's dialog submits; the section's own Add button only opens that dialog.
- **Expect:** No workspace root is assumed and no organized/unorganized control is shown.
- **Trace (current):** `specs/064-library-inventory/spec.md` LIB-FR-01, LIB-FR-02, lines 90-91, 105; `apps/desktop-ui/src/features/settings/locations.tsx`. Replaces the four-category setup with a required Light and Project output pair (w1 J01 S2).

### S3 — Point at a processing tool (Step: Processing Tools) {#S3}
- **Do:** Set up processing tools later in Settings → Applications (Profiles, Add application…).
- **Expect:** Setup does not include a processing-tool step or an executable picker. Adding a tool is a Settings action after setup.
- **Trace (current):** `specs/064-library-inventory/spec.md:120`; `apps/desktop-ui/src/routes.tsx:113`. The setup step is out of date (w1 J01 S3).

### S4 — Configure basic settings (Step: Configuration) {#S4}
- **Do:** Set the theme in Settings → Appearance after setup.
- **Expect:** Setup has no theme, density or default-protection step. Appearance is a separate page. Density is fixed: there is no density setting.
- **Trace (current):** `specs/064-library-inventory/spec.md:110,120`; `apps/desktop-ui/src/features/settings/` Appearance page. The setup step is out of date (w1 J01 S4).

### S5 — Register an observing site (Step: Observing Site) {#S5}
- **Do:** Add the observing site in Settings → Sites after setup.
- **Expect:** Setup has no observing-site editor. Settings → Sites holds a table with Coordinates, Elevation and Time zone.
- **Trace (current):** `apps/desktop-ui/src/routes.tsx:110`; `specs/064-library-inventory/spec.md:120`. The setup step is out of date (w1 J01 S5).

### S6 — Confirm sources (Step: Confirm) {#S6}
- **Do:** Add each location from its own section's Add dialog.
- **Expect:** Each role opens its own Add dialog. Add location submits there, and a refused registration stays in the dialog with Retry. Setup has no batch Confirm summary, and Start scan is a separate action.
- **Expect (negative):** Nothing is registered until a dialog's Add location is pressed.
- **Trace (current):** `apps/desktop-ui/src/features/settings/locations.tsx:10-12, 441-478`; `specs/064-library-inventory/spec.md:91,120`. The batch Confirm step is out of date (w1 J01 S6).

### S7 — Scan registered folders (Step: Scan) {#S7}
- **Do:** Wait for every registered folder to scan.
- **Expect:** Each source that was actually registered by this flush reaches
  a terminal state, including "0 items" for an empty folder. A folder that
  was **genuinely already registered before this wizard run** (S6's
  benign-no-op case, from a prior wizard session) is skipped here rather
  than scanned again under a synthetic root id — it was already ingested
  under its real, existing root. A source that registered on an *earlier
  attempt within this same wizard session* but was never actually scanned
  (e.g. because an unrelated source in that same batch failed and the user
  retried) is rescanned here rather than silently dropped from the Scan step
  with no items and no error. Per-source "Detected types" and the
  file-count chip account for unclassified (no/unmapped IMAGETYP) files
  and calibration masters, so the shown breakdown always reconciles with the
  folder's total file count instead of silently under-counting. An expanded
  folder table's root row shows "(root)" in the Folder/File cell, never a
  blank cell.
- **Expect (negative):** Finish never enables while any source is still
  scanning. No source registered earlier in this wizard session
  disappears from the Scan step with neither a scan result nor an error,
  merely because it carries the `alreadyRegistered` flag.
- **Expect (negative):** One unreadable file never takes the app down: a
  `.fits`/`.fit`/`.fts` or `.xisf` file whose header cannot be parsed — a
  damaged file, or a non-astronomical one that merely carries the extension —
  becomes a metadata error for that file and the scan continues over the rest
  of the folder.
- **Trace (robustness):** `crates/metadata/fits/Cargo.toml:14`
  (`fits-header = "0.5.0"`; since 0.4.3 each field is sliced from the raw card
  bytes, so no offset can land inside a multi-byte character; PR #1733);
  `crates/metadata/fits/src/lib.rs:83` and `crates/metadata/xisf/src/lib.rs:60`
  (parsing additionally runs under `catch_unwind`, so any surviving panic
  becomes `MetadataExtractError::Parse`, which every caller already handles;
  PR #1719); `crates/metadata/fits/src/lib.rs:98-106` (a header in which no
  keyword is recognised is an error rather than empty metadata; PR #1737).
- **Trace:** `apps/desktop/src/features/setup/steps/StepScan.tsx` (PR #893
  fixes #704 — scanning an already-registered row via the path-as-rootId
  fallback previously failed the `registered_sources` join and orphaned
  inbox items). PR #904 fixes #513 (unreconciled counts, hidden
  unclassified/masters, blank root row). PR #925 fixes #916 (a
  same-session-retry `alreadyRegistered` source that was never actually
  scanned is now rescanned instead of vanishing).

### S8 — Finish setup {#S8}
- **Do:** Press Open library when the scan ends.
- **Expect:** The footer offers Open library, which opens Home (`#/`, heading `Home`). Home plans under the seeded library criteria.
- **Expect:** Setup is marked complete and is not shown again after a relaunch.
- **Trace (current):** `specs/064-library-inventory/spec.md:116`; `specs/063-clean-rebuild-contract/workflow-decisions.md:259` (removes Set up later). Replaces Finish → Inbox, which is out of date (w1 J01 S8).

### S9 — Rescan a data source {#S9}
- **Do:** From Settings → Data Sources, open a source card's "⋯" menu and
  choose Rescan.
- **Expect:** The scan re-runs without re-prompting for a path, with an
  explicit started→finished signal and a count delta at the control. A
  user-initiated rescan writes a durable, workflow-severity audit row.
- **Expect (negative):** An automatic/periodic rescan writes only a
  diagnostic-severity audit row, never a workflow one.
- **Trace:** issue-647, spec-030 FR-130-FR-134, PR-826. PR #894 fixes #562:
  every per-source action described in S9–S14 (Rescan, Reconcile, Remap,
  Edit protection, Disable/Enable, reveal, Delete) is now reached through
  one consolidated kebab (`role="menu"`/`menuitem`) instead of separate
  card buttons; the answer-back and audit contract for each action is
  unchanged, only its entry point moved.

### S10 — Remap a data source {#S10}
- **Do:** Click Remap, paste a different valid existing path, click Verify,
  then — only if Verify succeeds — click Apply remap.
- **Expect:** Verify checks the new path against every recorded item for
  that root (all confirmed `file_record` rows plus any pending inbox items —
  not a bounded sample) with no file movement, reporting an exhaustive
  "{matched} of {total} recorded items were found" count; a root with zero
  recorded items gets its own distinct message rather than reading as a
  vacuous "all found." Apply remap persists the new path in PlateVault's own
  record and writes a durable audit row recording old→new path.
- **Expect:** Editing the path after a Verify invalidates that result — Apply
  remap becomes unavailable again until a fresh Verify runs against the
  edited path.
- **Expect (negative):** Verify on an empty or nonexistent path never
  reports success; Apply remap is not clickable before a successful Verify;
  no file on disk moves at any point, regardless of outcome. Applying an
  unverified remap is refused server-side (not merely UI-disabled) with a
  `remap.not_verified` error and a `refused` audit row — a scripted or
  replayed Apply call cannot bypass the gate through the UI alone. The
  server independently recomputes the verification result rather than
  trusting a caller-supplied `verified` flag, so a stale preview or a
  direct IPC call also cannot bypass the gate.
- **Trace:** issue-647, spec-030 FR-130-FR-134, PR-826;
  `apps/desktop/src/features/settings/RemapRootDialog.tsx`. PR #893 fixes
  #560 (`relative_paths_for_root` replaces the old 5-row
  `sample_relative_paths`) and #707 (`apply_root_remap` now enforces the
  verified flag at the IPC boundary,
  `crates/app/core/src/first_run.rs`); PR #911 closes the remaining gap by
  having `apply_root_remap` recompute verification itself
  (`compute_remap_verification`) instead of trusting the caller's claim.

### S11 — Check a location's row actions {#S11}
- **Dropped** by owner ruling 2026-12-12: no Disable/Enable and no per-location protection override. Kept for history only.
- **Do:** Open Settings → Locations and open the row actions of an available, registered location.
- **Expect:** The menu offers Rescan (or Index now), Rename, Remap, Make default when the location can be the default, and Retire after a separator (`apps/desktop-ui/src/features/settings/locations.tsx:357-410`). No Disable or Enable item appears. A retired location shows no row actions (`locations.tsx:359`).
- **Expect (negative):** No Disable or Enable control appears on any location.
- **Trace:** `apps/desktop-ui/src/features/settings/locations.tsx:357-410` (`rowActions`); `specs/064-library-inventory/spec.md:104`. Disable/Enable is not on main (w1 review finding 5).

### S12 — Delete (un-register) a data source {#S12}
- **Do:** Open a source card's "⋯" menu and choose Delete, whether the
  source is online or offline.
- **Expect:** A confirm appears; confirming un-registers the source and
  writes a durable audit row. If the source has dependent records
  (sessions/projects), Delete is blocked/disabled with an explanatory
  message instead.
- **Expect (negative):** Delete never removes files from disk; it never
  succeeds while dependent records exist.
- **Trace:** PR-404; issue-647, spec-030 FR-130-FR-134, PR-826;
  `DataSources.disable-delete.test.tsx`. PR #894 fixes #559: Delete is now
  reachable for online sources too (previously the control was withheld
  entirely from an online card, forcing a disable-first detour).

### S13 — Set / remove a per-source protection override {#S13}
- **Dropped** by owner ruling 2026-12-12: no per-location protection override exists. Kept for history only.
- **Do:** Set a protection override on a source, confirm it is listed, then
  remove it.
- **Expect:** The change is visible in the pane and confirmed by a backend
  readback; each of set and remove writes a durable audit row with a
  resolvable `auditId`; "Restore defaults" states which settings it resets
  and every one of them is visible somewhere in the pane.
- **Expect (negative):** Merely opening or reading the Data Sources pane
  produces no audit row.
- **Trace:** issue-647, spec-030 FR-130-FR-134, PR-826.

### S14 — Reveal a source folder in the OS file manager {#S14}
- **Do:** Click the "Show in File Explorer" (or platform-equivalent) control
  on a source card.
- **Expect:** The OS-native file manager opens at exactly that folder, not a
  parent directory.

## Success criteria
- SC1: S1–S8 (including S1a) complete once per install; after S8,
  relaunching the app never re-shows `/setup`.
- SC2: Each of S9–S13 produces both a visible answer-back at its control and
  a durable audit row; S10 and S12 leave zero filesystem mutation beyond
  PlateVault's own registration state.
- SC3: Required-category gating holds at S2 — Light frames and Project
  outputs block progress when empty; Calibration and Inbox never do.

## Known gaps
<!-- - G1: <step or environment that cannot be validated, and why> -->

## Delta log

- **Δ2** 2026-07-15 · S4 · behavior-change
  The wizard's Configuration step now has a live Theme control (was a
  disabled single-option stub) and a Density control whose choice actually
  previews live during setup (the wizard renders outside the main shell, so
  it needed its own density class to reflect the choice).
  Evidence: PR #872 (fixes #504, #505) · by: journey-scribe (intent-gated)

- **Δ3** 2026-07-15 · S1, S2, S6, S7, S10 · behavior-change
  Registering a source now rejects roots that overlap (parent/nested with)
  an already-registered or same-batch root, and an exact-duplicate is a
  hard rejection rather than a bypassable warning. Remap's Verify reports
  an exhaustive matched/total count instead of a 5-row sample, and Apply is
  refused server-side (not just UI-disabled) when unverified. A restart
  re-confirm of unchanged, pre-filled folders no longer sticks on a
  misleading batch-failure banner, and Scan no longer tries to re-scan
  already-registered rows. The wizard's step-tab bar is now real, focusable
  buttons with free backward jumps and validation-gated forward jumps.
  Evidence: PR #893 (fixes #501, #560, #707, #704, #512) · by: journey-scribe
  (intent-gated)

- **Δ4** 2026-07-15 · S9, S12 · behavior-change
  Every per-source card action (Rescan, Reconcile, Remap, Edit protection,
  Disable/Enable, reveal, Delete) is now reached through one consolidated
  "⋯" kebab menu instead of separate card buttons. Delete is now reachable
  for online sources too (previously withheld from a card entirely while
  its source was online).
  Evidence: PR #894 (fixes #559, #562) · by: journey-scribe (intent-gated)

- **Δ5** 2026-07-17 · S2, S3, S5, S6, S7, S10 · behavior-change
  Source Folders: required categories now list before optional ones under
  explicit headings, every category has a help tooltip, adding a folder
  checks it against everything already in the working buffer (not just
  against previously-registered roots) and rejects duplicates/overlaps
  inline, and the scan-depth control is gone (every scan was already
  recursive). Processing Tools: the executable picker rejects a
  non-executable pick inline instead of showing a false "OK". Observing
  Site: Name is now required as soon as coordinates are entered — previously
  valid coordinates could be silently dropped on Finish. Confirm: the
  summary now states each folder's organized/unorganized state, not just
  scan depth. Scan: per-source detected-type counts reconcile with the total
  file count (unclassified files and masters no longer disappear from the
  breakdown) and an expanded root row reads "(root)" instead of blank.
  Remap: the overlap check case-folds on Windows, and Apply independently
  re-verifies server-side instead of trusting a caller-supplied flag.
  Evidence: PR #908 (fixes #496, #497, #502, #509, #714), PR #907 (fixes
  #511, #510), PR #903 (fixes #516), PR #901 (fixes #515), PR #904 (fixes
  #513), PR #911 (carried nJ01a review nits, no matching issues) · by:
  journey-scribe (intent-gated)

- **Δ6** 2026-07-17 · S7 · behavior-change
  Scan now distinguishes a source that is *genuinely* already registered
  from a prior wizard session (still skipped, unchanged) from one that
  registered on an earlier attempt within the *same* session but was never
  actually scanned — e.g. because an unrelated source in that batch failed
  and the user retried. The latter case previously vanished from the Scan
  step silently (no items, no error); it is now correctly rescanned.
  Evidence: PR #925 (fixes #916, carried nJ01a review nit deferred out of
  PR #911's Rust-only file boundary) · by: journey-scribe (intent-gated)

- **Δ7** 2026-07-20 · S4 · behavior-change
  Choosing System (the wizard's default) now resolves a dark OS preference
  to Observatory Cool instead of Observatory. Also documents a real,
  pre-existing inconsistency the design-refresh wave exposed: the wizard's
  Theme select still lists all 6 registry themes unfiltered, while Settings
  → Appearance (J10/S2) now shows only the 4 canonical themes grouped by
  family — the picker-filtering change in PR #1176 was not applied to the
  wizard's control.
  Evidence: PR #1185 (merged, default dark theme), PR #1176 (closes #1139,
  Settings picker filtering not mirrored in
  apps/desktop/src/features/setup/steps/StepCatalogs.tsx) · by:
  journey-scribe (intent-gated)

- **Δ8** 2026-07-20 · S1, +S1a · behavior-change
  A new Language step is now the wizard's first step, ahead of Source
  Folders and everything else — the wizard is 7 steps, not 6. Picking a
  language applies to the wizard's own interface immediately (no reload),
  survives Back-navigation back to this step, and carries through Finish
  into the running app and across a full restart. Every option shows its
  own native name and a flag; the accessible name is the native name.
  Evidence: spec-061 FR-004, FR-005, US1 · by: journey-scribe (intent-gated)

- **Δ9** 2026-08-24 · S7 · behavior-change
  A file whose FITS or XISF header cannot be parsed now reports a metadata
  error for that file instead of crashing the app: a scan over one damaged file
  previously took the whole app down, because the header parser sliced a
  lossy-decoded card at a byte offset that could land inside a multi-byte
  character. #1719 caught the panic and turned it into that error; #1733 fixed
  the parser itself, so the panic no longer occurs; #1737 kept the outcome an
  error once the fixed parser started returning such a header as empty
  metadata.
  Evidence: PR #1719 (54615f80e), PR #1733 (f91e60fee), PR #1737 (c7f23e22b) ·
  by: journey-scribe (intent-gated)

- **Δ10** 2026-12-11 · S1, S1a, S2, S3, S4, S5, S6, S8, S11 · behavior-change
  Setup is one `Welcome to PlateVault` page, reopened from Settings → Help →
  Restart setup and ended with Open library. Calibration and Results can stay
  empty, with no Set up later. Processing tools, theme, observing site and
  locations are Settings actions. Density is fixed. There is no Disable or
  Enable for a location: S11 now lists the row actions main offers (Rescan,
  Rename, Remap, Make default, Retire; `apps/desktop-ui/src/features/settings/locations.tsx:357-410`).
  Evidence: specs/064-library-inventory/spec.md LIB-FR-01, LIB-FR-15; D-W173;
  PR #2154 · by: agent (intent-gated)
- **Δ11** 2026-12-24 · S1, S2 · behavior-change
  Setup has two location roles, Captures and Calibration. The Results section is gone.
  Evidence: specs/064-library-inventory/spec.md LIB-FR-01, LIB-FR-32; PR #2741 · by: agent (intent-gated)

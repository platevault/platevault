---
id: J16
title: Drive PlateVault end to end without a pointer
version: 5
status: draft
last_reviewed: 2026-07-14
actors: [astrophotographer]
surfaces: [shell]
interfaces: [desktop-ui, desktop-ui-macos]
trace:
  - docs/product/journeys/J16-keyboard-first-navigation/journey.md @ 66026463 (pre-migration doc)
  - PR #530 (a11y/theming/design-system consistency — commit 1f4ba13f: keyboard-operable
    table rows + focus-visible ring on primitives)
  - issue #747 (Inbox has zero keyboard shortcuts, open)
  - issue #797 (Sidebar nav items lack :focus-visible, open)
  - issue #771 (Sessions detail panel does not close on Escape, open)
  - issue #842 (Log panel expand state does not persist across restart, open)
  - issue #844 (Modal overlays do not return focus to the invoking control, open)
  - issue #581 (Command palette unstyled — no .pv-palette* CSS anywhere; search/nav/click
    confirmed functional in a 2026-07-12 follow-up, open)
  - issue #617 (Command palette Pages group lists 3 dead routes: /review, /plans, /audit, open)
  - issue #810 (--pv-focus-ring token misused as outline-color on 3 selectors, open)
  - issue #660 (Projects Edit pane overlay has no dialog chrome/Escape/focus-trap, open)
  - issue #767 (Plan-review overlay can get stuck open after Apply all, open)
  - docs/development/journey-run-2026-07-14.md (Journey 16 section — real Windows-app
    validation: row traversal PASS, Escape-close FAIL, new-window PASS, sidebar-persist
    PASS, log-panel-persist FAIL; bridge cannot drive Tab/native-button keyboard activation)
  - e2e-agentic-test/043-ui-redesign-platevault/global-search-command-palette/scenario.md
  - e2e-agentic-test/043-ui-redesign-platevault/a11y-keyboard-and-aria-sort/scenario.md
  - PR #884 (merged, fixes #581)
  - spec-054-adaptive-detail-dock (FR-012, FR-013 — placement-neutral
    keyboard contract)
  - PR #1175 (design-refresh handoff 02 — Home/End on table rows, closes
    #1138)
---

## Goal

An efficiency-focused user drives PlateVault primarily without a mouse: jump
to any page or entity from anywhere, traverse and act on list rows, and keep
the sidebar layout across restarts. Done means every one of those actions is reachable,
operable, and observable using only the keyboard, from any page.

## Preconditions

- P1: The app is running with the main window focused and Single-key
  shortcuts switched on (Settings). The library holds at least one session,
  so Sessions has a row that can be selected and is not yet selected (S3, S4).
  Other steps need no particular library state.
- P2: For the command palette's entity-search results (S1) to return
  non-empty results, at least one target, session, or project exists;
  otherwise the palette still opens and still lists pages/actions.

## Steps

### S1 — Open the command palette from anywhere {#S1}
- **Do:** Press Ctrl+K (Cmd+K on macOS) from any page; type to filter; press
  Escape. Note the page and the focused control, then press Ctrl/Cmd+K again
  from that control, filter, and press Enter on a highlighted entry.
- **Expect:** The palette opens as a dialog. It lists pages, actions and
  entities in per-feature groups; the navigation group is `Go to`. Filtering
  matches each typed word against a result's label, its alias text and its
  group. Escape closes the open palette without navigating: the route is
  unchanged and focus returns to the control that held it. Enter on the
  highlighted result then closes the palette and opens or runs it, the same
  as a click; a page entry navigates first so focus lands on the new page.
  The palette lists no unavailable destination.
- **Expect (negative):** A compact query such as `M31` is not promised to
  find a spaced designation such as `M 31`; FR-042 does not require it.
  A second Ctrl/Cmd+K is not promised to close the palette; only Escape is.
- **Trace:** `specs/063-clean-rebuild-contract/spec.md:202-203` (FR-042,
  FR-042-AC-01); `apps/desktop-ui/src/app/shortcuts.tsx:156`;
  `apps/desktop-ui/src/components/app/palette.tsx:39-44`;
  `apps/desktop-ui/src/app/command-palette.tsx:62-79` (Go to and Actions
  groups), `:92-101` (Enter navigates, closes, then runs),
  `:105` (Escape and outside-close call `closePanel`).

### S2 — Palette actions run in the one app window {#S2}
- **Do:** Open the palette and read its Actions group.
- **Expect:** The Actions group is built from the same app action descriptors
  as the toolbar's More menu, so an action they share has one label, shortcut
  and run. The lists differ: More omits Theme and adds a Theme submenu, and
  the palette also lists feature actions such as Import. All app routes render
  in one mounted window, so there is no pop-out action.
- **Expect (negative):** The palette has no `Open in new window` action, and
  nothing opens a second window.
- **Trace:** `specs/063-clean-rebuild-contract/spec.md:202`;
  `apps/desktop-ui/src/app/shell.tsx:120-124` (More uses the app actions
  minus `theme`); `apps/desktop-ui/src/app/command-palette.tsx:71-78`
  (palette Actions: app actions plus contributed feature actions);
  `apps/desktop-ui/src/features/library/shell.tsx:18` (Import).

### S3 — Traverse a list page by keyboard {#S3}
- **Do:** On Sessions, Tab to the table, move the focused row with ArrowUp and
  ArrowDown, then press Home and End; press Space, then Enter, on a focused
  row; separately, Tab to a sortable column header and activate it.
- **Expect:** Arrow keys move focus row-to-row without a pointer; Home moves
  focus to the first row and End to the last. Space toggles the focused row's
  selection (an unselected row becomes selected) and keeps the list open. Enter opens the row (its row action or primary
  action). The focused row and every Tab-reachable control show a visible
  focus ring; sortable headers are keyboard-reachable and expose `aria-sort`
  when active.
- **Expect (negative):** Moving focus with the arrow keys alone neither
  selects nor opens a row. Space does not open a row.
  With Single-key shortcuts off, or on a row that cannot be selected, Space
  does nothing; a second Space on a selected row clears it.
- **Trace:** `apps/desktop-ui/src/components/app/data-table.tsx:768`;
  `:807-819` (Enter opens via `onRowClick` or the primary action; Space calls
  `toggleRow` only when the table has selection, `singleKeyShortcuts` is on
  and the row `canSelect`, so it toggles).

### S4 — Open a row's route by keyboard {#S4}
- **Do:** On Sessions, focus a row and press Enter; then use ArrowDown and
  Escape.
- **Expect:** Enter navigates to that session's route
  (`#/sessions/<id>`). No detail dock opens beside the list.
- **Expect (negative):** ArrowDown and Escape on the opened route neither
  re-target nor dismiss a dock, because none exists; the route stays active.
- **Trace:** `apps/desktop-ui/src/features/library/sessions-page.tsx:161`;
  `apps/desktop-ui/src/components/app/data-table.tsx:812-814` (Enter runs
  `onRowClick`).

### S5 — Layout choices persist across restart {#S5}
- **Do:** Collapse the sidebar to the rail, then restart the app. Open
  Activity from the source list.
- **Expect:** The collapsed choice is saved in local storage when toggled and
  read back at startup, so the sidebar is still the rail after restart. In the rail each
  link keeps its accessible name and shows its name in a custom tooltip.
  Activity is a main destination: a page whose table lists the operation history.
- **Expect (negative):** Rail links carry no native `title` tooltip, and
  Activity is not an expandable log panel.
- **Trace:** `apps/desktop-ui/src/components/app/nav-list.tsx:137-138`;
  `apps/desktop-ui/src/app/navigation.ts:55`;
  `apps/desktop-ui/src/app/ui-state.ts:27,44-50` (sidebar choice persisted
  and restored); `apps/desktop-ui/src/features/settings/activity-page.tsx:79`
  (history table);
  `specs/063-clean-rebuild-contract/spec.md:202`.

### S6 — Overlays trap focus and close on Escape {#S6}
- **Do:** Open an overlay built on the shared Modal (the command palette,
  a confirm dialog, a plan-review overlay); press Tab repeatedly; press
  Escape.
- **Expect:** Tab cycles only among controls inside the open overlay
  (focus never escapes to the page behind it); Escape closes the overlay;
  a backdrop click also dismisses it where enabled.
- **Expect (negative):** Focus does not currently return to the control
  that opened the overlay after it closes — carried as Known gap G5, not
  claimed as working. Not every overlay in the app is built on the shared
  Modal; the exceptions in Known gap G8 do not reliably trap focus or
  close on Escape. A list page's detail dock (side or bottom placement, on
  every adopting page including Inbox, which uses the same shared adaptive
  dock as every other list page) is NOT built on Modal and carries no
  overlay/modal semantics — it never traps Tab, and Escape on it dismisses
  whichever overlay is topmost (per S4), not the page behind it.
- **Trace:** `apps/desktop/src/components/Modal.tsx`; Known gaps G5, G8;
  spec-054/FR-012, FR-013.

## Success criteria

- SC1: Ctrl/Cmd+K opens the palette from every page, and it lists no unavailable destination (S1).
- SC2: 100% of rows on Sessions are reachable via ArrowUp/ArrowDown (or
  directly via Home/End for the first/last row), selectable with Space (when
  the row allows selection and Single-key shortcuts are on) and openable with
  Enter without a pointer (S3).
- SC3: Sidebar collapse/expand state matches its pre-restart value 100% of
  the time after an app restart (S5).
- SC4: The palette offers no pop-out action; every route stays in the one app window (S2).
- SC5: Every Tab-reachable control exercised in S1–S3 and S6 shows a
  visible focus indicator (S3, S6), except the specific components named
  in Known gaps G2 and G7.

## Known gaps

- G1: (dissolved 2026-07-15) — tracked as issue #747; Inbox has no keyboard shortcuts.
- G2: (dissolved 2026-07-15) — tracked as issue #797; Sidebar nav links lack focus-visible.
- G3: (dissolved 2026-07-15, resolved via PR #906) — tracked as issue #771;
  list-page detail panels now close on Escape (see S4).
- G4: (dissolved 2026-07-15) — tracked as issue #842; Activity log expand/collapse doesn't persist.
- G5: (dissolved 2026-07-15) — tracked as issue #844; Modal doesn't return focus on close.
- G6: (dissolved 2026-07-15; #581 resolved 2026-07-15 via PR #884, see S1)
  — tracked as issues #581 and #617; command palette unstyled (fixed) and
  dead routes (#617, still open).
- G7: (dissolved 2026-07-15) — tracked as issue #810; focus-ring token misapplied on three selectors.
- G8: (dissolved 2026-07-15) — tracked as issues #660 and #767; two overlays don't trap focus/Escape.

## Delta log

- **Δ2** 2026-07-15 · S1 · behavior-change
  The command palette now renders as a styled floating overlay, matches
  aliases client-side (reusing the Targets page's matcher), and its
  keyboard/click selection works reliably — a focus-ownership race
  previously left cmdk's keyboard/click handling unreachable. The 3 dead
  Pages-group routes are unaffected by this fix and remain open (#617).
  Evidence: PR #884 (fixes #581) · by: journey-scribe (intent-gated)

- **Δ3** 2026-07-17 · S3, S4, S6 · behavior-change
  The list-page detail panel now has adaptive placement (side dock on wide
  windows, bottom dock when narrow), shared by every adopting page
  including Inbox — there is no separate Inbox-only placement. Row
  traversal, arrow-key-follow into an already-open detail, and Escape-close
  are placement-neutral — identical behavior in side and bottom placement
  on every page. The dock carries no overlay/modal semantics (no focus
  trap); an open overlay's own Escape handling takes precedence, leaving
  the panel open. Also folded a stale correction:
  S4 previously described Escape as not closing the panel at all — G3 had
  already dissolved (PR #906/#771, see J04/S4 Δ4) but S4's body text was
  never updated to match.
  Evidence: spec-054-adaptive-detail-dock (FR-012, FR-013) · by:
  journey-scribe (intent-gated)

- **Δ4** 2026-07-20 · S3, +SC2 · behavior-change
  Table row traversal gains Home/End in the existing roving-keyboard idiom:
  Home moves focus to the first row and End to the last row of the current
  scope, without arrowing through the rows in between.
  Evidence: PR #1175 (closes #1138) · by: journey-scribe (intent-gated)

- **Δ5** 2026-12-11 · Goal, P1, S1, S2, S3, S4, S5 · behavior-change
  Review fixes: S1 tests Escape from an open palette, then Enter from a
  reopened one; S2 says shared actions use the same descriptors, not that the
  menus match; S3 selects with Space only on a selectable Sessions row with
  Single-key shortcuts on; P1 requires a Sessions row; the Goal drops pop-out;
  each rewritten step cites `apps/desktop-ui` source. S1-S5 now follow the rebuild shell: a per-feature palette with no
  second-chord close, no pop-out window, Space selects and Enter opens a row,
  a row opens its route with no detail dock, and the rail shows a custom
  tooltip with Activity as a page. SC1, SC2 and SC4 follow.
  Evidence: specs/063-clean-rebuild-contract/spec.md:202-203 · bead astro_plan-vhrwf · by: w1-ui (intent-gated)

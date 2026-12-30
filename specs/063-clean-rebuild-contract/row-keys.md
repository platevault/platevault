# Row keys per page (063 FR-042a, beads 13a to 13d)

Lightroom-style row keys come to four pages, one PR each, in the owner's order (ruling of 2026-12-30):

1. Sessions list (astro_plan-4mxf9, 13a)
2. Review grid (astro_plan-zor1e, 13b)
3. Targets list (astro_plan-m2ysj, 13c)
4. Projects list (astro_plan-u14pb, 13d)

## Rules every page follows

- Every key is a registry entry (`apps/desktop-ui/src/app/hotkeys.ts`, FR-042a) and every printed form reads `hotkeyLabel`. A page types no chord.
- A row key is a single-key shortcut, so it fires only while single-key shortcuts are on (FR-042) and the keyboard is free.
- The key acts on the focused row, or on every selected row when two or more are selected and the focused row is one of them.
- One key press is one batch. One toast names the count and offers Undo; Ctrl+Z (⌘Z on macOS) undoes the whole batch in one step. Ctrl+Z inside a text field stays the field's own undo.
- A page binds only the keys its rows have a reversible meaning for. A key with no meaning on a page is left unbound, never faked.

## Page 1: Sessions list

A session row has no quality mark (marks belong to frames, 067 PIX-FR-13), so `P` is unbound here. The two reversible writes a session row owns are the issue Dismiss and Restore (F7, P-ISS1).

- `X` (`table.dismiss`) dismisses every dismissable issue the row owns.
- `U` (`table.restore`) restores every dismissed issue the row owns.
- Ctrl+Z / ⌘Z (`table.undo`) puts the last batch back by the inverse write for the fingerprints it changed.
- A library-wide count a row is only a member of (Needs a Target, Not in any Project, Needs calibration) is not the row's own issue. One key on one row would change it for every row, so these keys leave it alone; its Dismiss stays in the row menu.
- A key with nothing to change does nothing and keeps its default.

**FR-042a-AC-03 on Sessions**: given two Sessions rows picked by hand that each own an issue, when the user presses `X`, then both issues are dismissed, one toast shows "Dismissed 2 issues" with Undo, and Ctrl+Z restores both in one step.

## Pages 2 to 4

Each is specified by its own bead before its code, in this file, under its own heading. The Review grid already has `P`, `X` and `U` on frames (067 PIX-FR-13); its bead moves its multi-select and batch undo onto the shared rules above.

# J40 S3 contrast audit of the desktop-ui themes

Date: 2026-12-09
Bead: astro-plan-ocyuc.14 (J40 S3, WCAG 2.2 AA 1.4.3 and 1.4.11)
Build: `apps/desktop-ui` at `e7a5401f` on the Vite dev server.
Browser: Chromium through playwright-core 1.61.1.
Author model: amazon-bedrock global.anthropic.claude-opus-5-5. Reviewer model: gpt-6.2-astra (round 1, request changes on 3fcec027).

## Result

Eleven rows fail, in six problems. Each problem has its own bead under `astro-plan-ocyuc`, linked `discovered-from` `astro-plan-ocyuc.14`.

| Bead | Element and state | Theme | Measured | Need | Token to change |
|---|---|---|---|---|---|
| astro_plan-gio17 | Primary button text, hover | dark | `#ffffff` on `#2d79d3` = 4.39 | 4.5 | hover fill `color-mix(in oklch, var(--primary), white 8%)` in `components/ui/button.tsx`, or dark `--primary` |
| astro_plan-jtxf8 | Settings nav current row fill against the page | dark | `#1762b6` on `#1a1c1f` = 2.81 | 3 | dark `--selected` (`oklch(0.5 0.15 255)`) in `src/themes.css` |
| astro_plan-ztwu4 | DataTable current row (`aria-current=true`) bar and fill | dark | bar `#106dce` on `#36393d` = 2.27; fill on table = 1.47 | 3 | bar colour `var(--primary)` in `components/ui/table.tsx`; use `var(--ring)` in dark (4.72) |
| astro_plan-wxb4t | Unselected segmented tab label | light | `#6e7072` on `#eef0f3` = 4.34 | 4.5 | `text-foreground/60` in `components/ui/tabs.tsx` |
| astro_plan-tjvkf | Selected segmented tab indicator | light | fill `#fbfcfd` on `#eef0f3` = 1.11, no border | 3 | add the dark rule's `border-input` to light, or a 2px `--primary` bar |
| astro_plan-z4ibg | Checked checkbox on a selected table row (the selection cue) | dark | `#106dce` on the row tint `#192a3b` = 2.87; tint on table = 1.16 | 3 | dark `--primary` for the checkbox fill, or the row tint `data-selected:bg-primary/16` in `components/ui/table.tsx` |

The text sweep found no other text below 4.5:1 in either theme. Every measured focus ring is 3:1 or more against the colour it touches. Six focus rows are unmeasured: the elements have `tabIndex` -1 (two Step spans and one table row per theme), so they take no keyboard focus.

Revision 2 (after review) changed the probe in three ways:

- Hover and focus rows count only when the element matches `:hover` or `:focus-visible`. Other rows are recorded as unmeasured.
- Verdicts use unrounded ratios.
- An inset ring (negative `outline-offset` or an inset shadow) is measured against the element's own fill.

The re-run kept every earlier verdict but two light focus rows, which now pass at 5.57:1 (the ring is inset on the current nav link). It added the dark selected-row checkbox failure (astro_plan-z4ibg), measured by the new second-cue probe `p12.mjs`.

Revision 3 (after the second review) closed three gaps:

- A failing focus ring is a failure unless a bead names it. A text label or border no longer excuses it.
- The text sweeps in `audit.mjs` and `p11.mjs` filter and rank on the unrounded ratio. `p11.mjs` groups by colour pair and threshold.
- The primary-button hover in `p7.mjs` and the focus ring in `p11.mjs` count only when the element matches `:hover` or `:focus-visible`.

The re-run wrote the same six JSON files byte for byte, so every verdict and both tables are unchanged.

Bead ids use the store prefix `astro_plan-`. `bd create --parent astro-plan-ocyuc` refuses the `astro-plan-` form (prefix mismatch), so each bead links its parent with a `parent-child` dependency.

## Method

1. Start Vite from `apps/desktop-ui` on 127.0.0.1:5191. An init script (`evidence/2026-12-09-j40-s3/scripts/mock.js`) stubs `window.__TAURI_INTERNALS__.invoke` with fixture data for the commands each page calls.
2. Open each page at 1280 x 900 in `platevault-dark` and `platevault-light`, with transitions turned off. The window's minimum width is 1280, so narrower widths render the same layout.
3. For each element class, measure one visible element per distinct class list (`evidence/2026-12-09-j40-s3/scripts/audit.mjs`). Disabled controls are measured and marked exempt, because 1.4.3 and 1.4.11 exclude inactive controls.
4. Measure each state:
   - default;
   - hover after `locator.hover()`, only if the element then matches `:hover`;
   - focus after a keyboard `focus()`, only if the element then matches `:focus-visible`.

   A state that does not match is recorded as unmeasured.
5. Compute colours from the rendered computed style (`evidence/2026-12-09-j40-s3/scripts/measure.js`). Semi-transparent layers are composited over every ancestor background up to the body. Text is measured against the composited background behind it. A border or outer ring is measured against the colour outside it. An inset ring is measured against the element's own fill. Every verdict compares the unrounded ratio with the threshold; tables show two decimals.
6. Sweep every visible text node on each page, grouped by colour pair, and report the lowest pair.
7. Run `p7.mjs` and `p8.mjs` for states the generic pass cannot see:
   - the current-row bar and the pressed toggle bar
   - segmented tabs
   - the checked checkbox and radio
   - the primary button on hover
8. Run `p9.mjs` for icon colour pairs, `p11.mjs` for the J40 S3 themes and `p12.mjs` for the second cues below.
9. Run `report.py`. It re-checks every cue it relies on against 3:1, and exits 1 when a failing row has neither a bead nor a passing cue. A focus ring has no second cue.

Thresholds: 4.5:1 for text below 18.66 px bold or 24 px; 3:1 for large text, icons, focus rings, control boundaries and state indicators.

### When a low fill is not a failure

1.4.11 asks for 3:1 for what a user needs to identify a control or its state. A row marked "not required" has a low ratio. A second visual cue on the same element passes instead. `report.py` reads each cue from `extra.json`, `cues.json` or `rows.json`. If a token change drops a cue below 3:1, the row becomes a failure.

The cues:

- Buttons, badges, pills, chips and count badges are identified by their text, so the fill or border needs no contrast.
- A hover tint is never the only cue: the focus ring and the pointer also show where the pointer is.
- A selected table row shows its checked checkbox. Against the row tint it passes in light (4.31) and fails in dark (2.87, astro_plan-z4ibg).
- A pressed toggle shows a 2px bar (6.27 dark, 4.57 light).
- Line-variant tabs show a 2px `--foreground` bar under the selected tab (14.31 dark, 16.81 light).
- A checked radio in the theme picker also turns its option's border to `--ring` (6.95 dark, 4.79 light). The radio fill alone is 2.90 in dark on the option's tint.
- A later stage pip is outline only, and its outline passes. PR #1977 recorded the same pip and goal-bar values on Home.

## State coverage

Count of measured rows per state class:

| State class | Dark | Light |
|---|---|---|
| Text | 217 | 217 |
| Icons | 3 | 3 |
| Default | 168 | 168 |
| Hover | 65 | 65 |
| Focus ring | 48 | 48 |
| Disabled (exempt) | 23 | 23 |
| Current or selected row | 14 | 13 |
| Chips | 30 | 30 |
| Badges | 37 | 37 |
| Pips | 7 | 7 |
| Links | 12 | 12 |
| Status colours | 19 | 19 |

Icon rows are the lowest colour pair per page (three pages); `icons.json` holds all 97 pairs.

## Text sweep

| Page | Theme | Text elements | Colour pairs | Lowest pair | Ratio | Below 4.5:1 |
|---|---|---|---|---|---|---|
| Sessions | dark | 63 | 17 | `#ffffff` on `#106dce` ("Skip to main content") | 5.12 | none |
| Settings > Locations | dark | 80 | 20 | `#ffffff` on `#106dce` ("Skip to main content") | 5.12 | none |
| Settings > Appearance | dark | 54 | 15 | `#ffffff` on `#106dce` ("Skip to main content") | 5.12 | none |
| Home | dark | 51 | 17 | `#ffffff` on `#106dce` ("Skip to main content") | 5.12 | none |
| Design system | dark | 3009 | 84 | `#0078a8` on `#f8f8f8` ("© OpenStreetMap cont") | 4.66 | none |
| Sessions | light | 63 | 13 | `#5b5e61` on `#e8eaec` ("Locations:") | 5.41 | none |
| Settings > Locations | light | 80 | 16 | `#834d00` on `#dcd5ca` ("5 need attention") | 4.75 | none |
| Settings > Appearance | light | 49 | 11 | `#834d00` on `#dcd5ca` ("5 need attention") | 4.75 | none |
| Home | light | 51 | 14 | `#834d00` on `#dcd5ca` ("5 need attention") | 4.75 | none |
| Design system | light | 3004 | 74 | `#6e7072` on `#eef0f3` ("Targets") | 4.34 | `#6e7072` on `#eef0f3` 4.34 ("Targets") |

The light Design system fail is the same segmented tab label as astro_plan-wxb4t.

## J40 S3 themes

J40 S3 names Nord, Catppuccin Latte and Solarized Light. A text and focus sweep of Home and Sessions in those themes found no text below 4.5:1:

| Theme | Page | Text elements | Lowest pair | Ratio | Below 4.5:1 | Focus ring | Input or checkbox border |
|---|---|---|---|---|---|---|---|
| nord | Home | 51 | `#bcc4d3` on `#494f5e` ('Search or jump to…') | 4.65 | 0 | `#88c0d0` on `#343b49` 5.62 | - |
| nord | Sessions | 63 | `#bcc4d3` on `#494f5e` ('Search or jump to…') | 4.65 | 0 | `#88c0d0` on `#343b49` 5.62 | 3.84 |
| catppuccin-latte | Home | 51 | `#eff1f5` on `#1a62f1` ('Skip to main conte') | 4.57 | 0 | `#677aef` on `#e6e9ef` 3.08 | - |
| catppuccin-latte | Sessions | 63 | `#eff1f5` on `#1a62f1` ('Skip to main conte') | 4.57 | 0 | `#677aef` on `#e6e9ef` 3.08 | 3.33 |
| solarized-light | Home | 51 | `#715501` on `#dad1b3` ('5 need attention') | 4.57 | 0 | `#2389cf` on `#eee8d5` 3.09 | - |
| solarized-light | Sessions | 63 | `#fdf6e3` on `#0175b8` ('Skip to main conte') | 4.59 | 0 | `#2389cf` on `#eee8d5` 3.09 | 3.28 |

Catppuccin Latte (3.08) and Solarized Light (3.09) pass the 3:1 ring threshold with little margin. The full state pass ran on the two PlateVault themes only.

## Screenshots

- Pages: `evidence/2026-12-09-j40-s3/page-home-*.png`, `evidence/2026-12-09-j40-s3/page-sessions-*.png`, `evidence/2026-12-09-j40-s3/page-settings_locations-*.png`
- Failures: `evidence/2026-12-09-j40-s3/fail-primary-hover-*.png`, `evidence/2026-12-09-j40-s3/fail-settings-nav-current-*.png`, `evidence/2026-12-09-j40-s3/fail-current-row-*.png`, `evidence/2026-12-09-j40-s3/fail-segment-tabs-*.png`
- Theme picker radio: `evidence/2026-12-09-j40-s3/radio-checked-*.png`
- J40 S3 themes: `evidence/2026-12-09-j40-s3/j40-*.png`

Raw measurements: `evidence/2026-12-09-j40-s3/rows.json` (main pass), `extra.json`, `current.json`, `icons.json`, `j40.json`, `cues.json`. To re-run the probe, follow `evidence/2026-12-09-j40-s3/scripts/README.md`. A clean re-run into a temporary folder with `run.sh` reproduced `rows.json` and every fail row.

## Other checks

The probe build with mocked IPC gave these observations. They do not close either bead.

| Check | Bead | Observed |
|---|---|---|
| Calibration chips in the Sessions list | astro-plan-c081x | None rendered: no calibration column, no `[data-status^=calibration]` match. |
| Command palette | astro-plan-ocyuc.5 | Ctrl K opens it. Typing "Sessions" lists the Sessions page first, then sessions. Enter opens `#/sessions`. |
| Go-to keys | astro-plan-ocyuc.5 | G S, G P, G T, G A and G H open Sessions, Projects, Targets, Activity and Home. |
| Show dismissed | astro-plan-ocyuc.5 | Not found: the Issues filter offers only All and With issues. |

Notes on the table:

- `CalibrationChoices` renders only in `components/domain` and the catalogue, so c081x has no rendered offset to measure.
- No component uses the strings `issues_filter_dismissed` and `issues_filter_none_dismissed` in `messages/en-GB.json`.
- The status bar counter opens a list ("1 info", "Sessions (3)") with no Dismissed entry.

## Measurements

Rows are deduplicated by page, element, state, theme and colour pair. "Measured" names what was measured: text size, fill, border, outline or ring.

| Page | Element | State | Theme | Measured | fg | bg | Ratio | Need | Result |
|---|---|---|---|---|---|---|---|---|---|
| Design system | Alert "Indexing only reads filesIndexin" | default | dark | 13px | `#eaebed` | `#202225` | 13.37 | 4.5:1 | pass |
| Design system | Alert "Indexing only reads filesIndexin" | default | dark | border 1px | `#2f3033` | `#1a1c1f` | 1.3 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | Alert "Indexing only reads filesIndexin" | default | light | 13px | `#191b1d` | `#f5f7f9` | 16.08 | 4.5:1 | pass |
| Design system | Alert "Indexing only reads filesIndexin" | default | light | border 1px | `#dfe0e1` | `#fbfcfd` | 1.28 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | Alert "Offline: Cold-1 is not connected" | default | dark | 13px | `#eaebed` | `#292722` | 12.5 | 4.5:1 | pass |
| Design system | Alert "Offline: Cold-1 is not connected" | default | dark | border 1px | `#5b4b2d` | `#1a1c1f` | 2.03 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | Alert "Offline: Cold-1 is not connected" | default | light | 13px | `#191b1d` | `#f2efeb` | 15.1 | 4.5:1 | pass |
| Design system | Alert "Offline: Cold-1 is not connected" | default | light | border 1px | `#d6c7b1` | `#fbfcfd` | 1.62 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | Alert "OfflineAstro-T7 is offline. Its " | default | dark | 13px | `#ff8880` | `#202225` | 6.9 | 4.5:1 | pass |
| Design system | Alert "OfflineAstro-T7 is offline. Its " | default | light | 13px | `#ad0512` | `#f5f7f9` | 6.97 | 4.5:1 | pass |
| Design system | Alert "Read-only source" | default | dark | 13px | `#eaebed` | `#212326` | 13.2 | 4.5:1 | pass |
| Design system | Alert "Read-only source" | default | light | 13px | `#191b1d` | `#f3f4f5` | 15.7 | 4.5:1 | pass |
| Design system | Badge "Offline" | default | dark | 12px | `#f3b94c` | `#1a1c1f` | 9.64 | 4.5:1 | pass |
| Design system | Badge "Offline" | default | dark | fill | `#1a1c1f` | `#1a1c1f` | 1 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | Badge "Offline" | default | light | 12px | `#834d00` | `#fbfcfd` | 6.75 | 4.5:1 | pass |
| Design system | Badge "Offline" | default | light | fill | `#fbfcfd` | `#fbfcfd` | 1 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | Badge "Online" | default | dark | 12px | `#5ccb89` | `#1a1c1f` | 8.42 | 4.5:1 | pass |
| Design system | Badge "Online" | default | light | 12px | `#016739` | `#fbfcfd` | 6.81 | 4.5:1 | pass |
| Design system | Badge "Provisional" | default | dark | 12px | `#eaebed` | `#1a1c1f` | 14.31 | 4.5:1 | pass |
| Design system | Badge "Provisional" | default | light | 12px | `#191b1d` | `#fbfcfd` | 16.81 | 4.5:1 | pass |
| Design system | Badge "Retired" | default | dark | 12px | `#a8abaf` | `#1a1c1f` | 7.41 | 4.5:1 | pass |
| Design system | Badge "Retired" | default | light | 12px | `#5b5e61` | `#fbfcfd` | 6.35 | 4.5:1 | pass |
| Design system | Badge "Unreadable" | default | dark | 12px | `#ff8880` | `#1a1c1f` | 7.39 | 4.5:1 | pass |
| Design system | Badge "Unreadable" | default | light | 12px | `#ad0512` | `#fbfcfd` | 7.28 | 4.5:1 | pass |
| Design system | Badge "default" | default | dark | 11px | `#ffffff` | `#106dce` | 5.12 | 4.5:1 | pass |
| Design system | Badge "default" | default | dark | fill | `#106dce` | `#1a1c1f` | 3.33 | 3:1 | pass |
| Design system | Badge "default" | default | light | 11px | `#ffffff` | `#0267c7` | 5.57 | 4.5:1 | pass |
| Design system | Badge "default" | default | light | fill | `#0267c7` | `#fbfcfd` | 5.43 | 3:1 | pass |
| Design system | Badge "destructive" | default | dark | 11px | `#ff8880` | `#362a2b` | 5.99 | 4.5:1 | pass |
| Design system | Badge "destructive" | default | dark | fill | `#362a2b` | `#1a1c1f` | 1.23 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | Badge "destructive" | default | light | 11px | `#ad0512` | `#f2dee0` | 5.81 | 4.5:1 | pass |
| Design system | Badge "destructive" | default | light | fill | `#f2dee0` | `#fbfcfd` | 1.25 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | Badge "link" | default | dark | 11px | `#73b6fa` | `#1a1c1f` | 7.97 | 4.5:1 | pass |
| Design system | Badge "link" | default | light | 11px | `#0859ac` | `#fbfcfd` | 6.74 | 4.5:1 | pass |
| Design system | Badge "outline" | default | dark | border 1px | `#2f3033` | `#1a1c1f` | 1.3 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | Badge "outline" | default | light | border 1px | `#dfe0e1` | `#fbfcfd` | 1.28 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | Badge "secondary" | default | dark | 11px | `#eaebed` | `#292b2e` | 11.9 | 4.5:1 | pass |
| Design system | Badge "secondary" | default | dark | fill | `#292b2e` | `#1a1c1f` | 1.2 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | Badge "secondary" | default | light | 11px | `#191b1d` | `#ebedef` | 14.72 | 4.5:1 | pass |
| Design system | Badge "secondary" | default | light | fill | `#ebedef` | `#fbfcfd` | 1.14 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | Button "Choose a folder…" | default | dark | 13px | `#eaebed` | `#2a2c2f` | 11.73 | 4.5:1 | pass |
| Design system | Button "Choose a folder…" | default | dark | fill | `#2a2c2f` | `#1a1c1f` | 1.22 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | Button "Choose a folder…" | default | light | 13px | `#191b1d` | `#fbfcfd` | 16.81 | 4.5:1 | pass |
| Design system | Button "Choose a folder…" | default | light | fill | `#fbfcfd` | `#fbfcfd` | 1 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | Button "Choose a folder…" | focus | dark | outline 2px offset 1px | `#60aaf3` | `#1a1c1f` | 6.95 | 3:1 | pass |
| Design system | Button "Choose a folder…" | focus | light | outline 2px offset 1px | `#1570d1` | `#fbfcfd` | 4.79 | 3:1 | pass |
| Design system | Button "Choose a folder…" | hover | dark | 13px | `#eaebed` | `#36383a` | 9.92 | 4.5:1 | pass |
| Design system | Button "Choose a folder…" | hover | dark | fill | `#36383a` | `#1a1c1f` | 1.44 | 3:1 | not required: hover tint; the resting state and the focus ring identify the control |
| Design system | Button "Choose a folder…" | hover | light | 13px | `#191b1d` | `#eef0f3` | 15.13 | 4.5:1 | pass |
| Design system | Button "Choose a folder…" | hover | light | fill | `#eef0f3` | `#fbfcfd` | 1.11 | 3:1 | not required: hover tint; the resting state and the focus ring identify the control |
| Design system | Button "Create Project" | default | dark | 13px | `#ffffff` | `#106dce` | 5.12 | 4.5:1 | pass |
| Design system | Button "Create Project" | default | dark | fill | `#106dce` | `#1a1c1f` | 3.33 | 3:1 | pass |
| Design system | Button "Create Project" | default | dark | 13px | `#eaebed` | `#1a1c1f` | 14.31 | 4.5:1 | pass |
| Design system | Button "Create Project" | default | dark | fill | `#1a1c1f` | `#1a1c1f` | 1 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | Button "Create Project" | default | dark | 13px | `#ffafa8` | `#483133` | 6.76 | 4.5:1 | pass |
| Design system | Button "Create Project" | default | dark | fill | `#483133` | `#1a1c1f` | 1.44 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | Button "Create Project" | default | dark | 13px | `#73b6fa` | `#1a1c1f` | 7.97 | 4.5:1 | pass |
| Design system | Button "Create Project" | default | light | 13px | `#ffffff` | `#0267c7` | 5.57 | 4.5:1 | pass |
| Design system | Button "Create Project" | default | light | fill | `#0267c7` | `#fbfcfd` | 5.43 | 3:1 | pass |
| Design system | Button "Create Project" | default | light | 13px | `#8c010b` | `#f3e3e5` | 8 | 4.5:1 | pass |
| Design system | Button "Create Project" | default | light | fill | `#f3e3e5` | `#fbfcfd` | 1.2 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | Button "Create Project" | default | light | 13px | `#0859ac` | `#fbfcfd` | 6.74 | 4.5:1 | pass |
| Design system | Button "Create Project" | disabled | dark | 13px | `#818284` | `#16406e` | 2.73 | exempt | exempt: inactive control |
| Design system | Button "Create Project" | disabled | dark | 13px | `#78797c` | `#212326` | 3.61 | exempt | exempt: inactive control |
| Design system | Button "Create Project" | disabled | dark | border 1px | `#313336` | `#1a1c1f` | 1.35 | exempt | exempt: inactive control |
| Design system | Button "Create Project" | disabled | dark | 13px | `#78797c` | `#1a1c1f` | 3.92 | exempt | exempt: inactive control |
| Design system | Button "Create Project" | disabled | dark | 13px | `#815e5d` | `#2f2628` | 2.6 | exempt | exempt: inactive control |
| Design system | Button "Create Project" | disabled | dark | 13px | `#426182` | `#1a1c1f` | 2.66 | exempt | exempt: inactive control |
| Design system | Button "Create Project" | disabled | light | 13px | `#fdfdfe` | `#8bb9e5` | 2.04 | exempt | exempt: inactive control |
| Design system | Button "Create Project" | disabled | light | 13px | `#959798` | `#fbfcfd` | 2.86 | exempt | exempt: inactive control |
| Design system | Button "Create Project" | disabled | light | border 1px | `#c3c5c6` | `#fbfcfd` | 1.69 | exempt | exempt: inactive control |
| Design system | Button "Create Project" | disabled | light | 13px | `#c98b90` | `#f8f1f2` | 2.48 | exempt | exempt: inactive control |
| Design system | Button "Create Project" | disabled | light | 13px | `#8eb3d9` | `#fbfcfd` | 2.14 | exempt | exempt: inactive control |
| Design system | Button "Create Project" | hover | dark | 13px | `#ffffff` | `#2d79d3` | 4.39 | 4.5:1 | **fail**, astro_plan-gio17 |
| Design system | Button "Create Project" | hover | dark | fill | `#2d79d3` | `#1a1c1f` | 3.89 | 3:1 | pass |
| Design system | Button "Create Project" | hover | dark | 13px | `#eaebed` | `#292b2e` | 11.89 | 4.5:1 | pass |
| Design system | Button "Create Project" | hover | dark | fill | `#292b2e` | `#1a1c1f` | 1.2 | 3:1 | not required: hover tint; the resting state and the focus ring identify the control |
| Design system | Button "Create Project" | hover | dark | 13px | `#ffafa8` | `#5f3d3d` | 5.4 | 4.5:1 | pass |
| Design system | Button "Create Project" | hover | dark | fill | `#5f3d3d` | `#1a1c1f` | 1.8 | 3:1 | not required: hover tint; the resting state and the focus ring identify the control |
| Design system | Button "Create Project" | hover | dark | 13px | `#73b6fa` | `#1a1c1f` | 7.97 | 4.5:1 | pass |
| Design system | Button "Create Project" | hover | dark | fill | `#1a1c1f` | `#1a1c1f` | 1 | 3:1 | not required: hover tint; the resting state and the focus ring identify the control |
| Design system | Button "Create Project" | hover | light | 13px | `#ffffff` | `#2774cd` | 4.7 | 4.5:1 | pass |
| Design system | Button "Create Project" | hover | light | fill | `#2774cd` | `#fbfcfd` | 4.58 | 3:1 | pass |
| Design system | Button "Create Project" | hover | light | 13px | `#191b1d` | `#ebeced` | 14.63 | 4.5:1 | pass |
| Design system | Button "Create Project" | hover | light | fill | `#ebeced` | `#fbfcfd` | 1.15 | 3:1 | not required: hover tint; the resting state and the focus ring identify the control |
| Design system | Button "Create Project" | hover | light | 13px | `#8c010b` | `#f0d7da` | 7.28 | 4.5:1 | pass |
| Design system | Button "Create Project" | hover | light | fill | `#f0d7da` | `#fbfcfd` | 1.32 | 3:1 | not required: hover tint; the resting state and the focus ring identify the control |
| Design system | Button "Create Project" | hover | light | 13px | `#0859ac` | `#fbfcfd` | 6.74 | 4.5:1 | pass |
| Design system | Button "Create Project" | hover | light | fill | `#fbfcfd` | `#fbfcfd` | 1 | 3:1 | not required: hover tint; the resting state and the focus ring identify the control |
| Design system | Button `[data-slot=button]` default variant text | hover | dark | text | `#ffffff` | `#2d79d3` | 4.39 | 4.5:1 | **fail**, astro_plan-gio17 |
| Design system | Button `[data-slot=button]` default variant text | hover | light | text | `#ffffff` | `#2774cd` | 4.7 | 4.5:1 | pass |
| Design system | Calendar night "Thursday 15 October: Moon 28% Wa" | default | dark | 11px | `#eaebed` | `#1a1c1f` | 14.31 | 4.5:1 | pass |
| Design system | Calendar night "Thursday 15 October: Moon 28% Wa" | default | light | 11px | `#191b1d` | `#fbfcfd` | 16.81 | 4.5:1 | pass |
| Design system | Calendar night "Thursday 15 October: Moon 28% Wa" | focus | dark | outline 2px offset 1px | `#60aaf3` | `#1a1c1f` | 6.95 | 3:1 | pass |
| Design system | Calendar night "Thursday 15 October: Moon 28% Wa" | focus | light | outline 2px offset 1px | `#1570d1` | `#fbfcfd` | 4.79 | 3:1 | pass |
| Design system | Calendar night "Thursday 15 October: Moon 28% Wa" | hover | dark | fill | `#232528` | `#1a1c1f` | 1.11 | 3:1 | not required: hover tint; the resting state and the focus ring identify the control |
| Design system | Calendar night "Thursday 15 October: Moon 28% Wa" | hover | light | fill | `#eef0f3` | `#fbfcfd` | 1.11 | 3:1 | not required: hover tint; the resting state and the focus ring identify the control |
| Design system | Checkbox | disabled | dark | 13px | `#eaebed` | `#3a3b40` | 9.33 | exempt | exempt: inactive control |
| Design system | Checkbox | disabled | dark | border 1px | `#84868a` | `#1a1c1f` | 4.68 | exempt | exempt: inactive control |
| Design system | Checkbox | disabled | light | 13px | `#191b1d` | `#fbfcfd` | 16.81 | exempt | exempt: inactive control |
| Design system | Checkbox | disabled | light | border 1px | `#7f8083` | `#fbfcfd` | 3.84 | exempt | exempt: inactive control |
| Design system | Checkbox "Select all 6 shown" | default | dark | border 1px | `#84868a` | `#212326` | 4.32 | 3:1 | pass |
| Design system | Checkbox "Select all 6 shown" | default | dark | fill | `#3f4044` | `#212326` | 1.53 | 3:1 | not required: second cue passes: checkbox border #84868a on #212326 4.32 |
| Design system | Checkbox "Select all 6 shown" | default | light | border 1px | `#7f8083` | `#edeff1` | 3.43 | 3:1 | pass |
| Design system | Checkbox "Select all 6 shown" | default | light | fill | `#edeff1` | `#edeff1` | 1 | 3:1 | not required: second cue passes: checkbox border #7f8083 on #edeff1 3.43 |
| Design system | Checkbox "Select all 6 shown" | focus | dark | outline 2px offset -2px | `#60aaf3` | `#3f4044` | 4.2 | 3:1 | pass |
| Design system | Checkbox "Select all 6 shown" | focus | light | outline 2px offset -2px | `#1570d1` | `#edeff1` | 4.27 | 3:1 | pass |
| Design system | Checkbox "Select all 6 shown" | hover | dark | border 1px | `#84868a` | `#212326` | 4.32 | 3:1 | pass |
| Design system | Checkbox "Select all 6 shown" | hover | light | border 1px | `#7f8083` | `#edeff1` | 3.43 | 3:1 | pass |
| Design system | Checkbox `[data-checked]` fill | selected | dark | fill | `#106dce` | `#212326` | 3.08 | 3:1 | pass |
| Design system | Checkbox `[data-checked]` fill | selected | light | fill | `#0267c7` | `#edeff1` | 4.84 | 3:1 | pass |
| Design system | Checkbox check mark | selected | dark | fill | `#ffffff` | `#106dce` | 5.12 | 3:1 | pass |
| Design system | Checkbox check mark | selected | light | fill | `#ffffff` | `#0267c7` | 5.57 | 3:1 | pass |
| Design system | Checkbox on a selected row `[data-selected] [data-checked]` | selected | dark | fill | `#106dce` | `#192a3b` | 2.87 | 3:1 | **fail**, astro_plan-z4ibg |
| Design system | Checkbox on a selected row `[data-selected] [data-checked]` | selected | light | fill | `#0267c7` | `#d3e5f4` | 4.31 | 3:1 | pass |
| Design system | Chip remove "Remove filter Channel: Ha" | default | dark | 13px | `#eaebed` | `#292b2e` | 11.9 | 4.5:1 | pass |
| Design system | Chip remove "Remove filter Channel: Ha" | default | light | 13px | `#191b1d` | `#ebedef` | 14.72 | 4.5:1 | pass |
| Design system | Chip remove "Remove filter Channel: Ha" | focus | dark | outline 2px offset 1px | `#60aaf3` | `#292b2e` | 5.77 | 3:1 | pass |
| Design system | Chip remove "Remove filter Channel: Ha" | focus | light | outline 2px offset 1px | `#1570d1` | `#ebedef` | 4.19 | 3:1 | pass |
| Design system | Chip remove "Remove filter Channel: Ha" | hover | dark | 13px | `#eaebed` | `#37393c` | 9.71 | 4.5:1 | pass |
| Design system | Chip remove "Remove filter Channel: Ha" | hover | dark | fill | `#37393c` | `#292b2e` | 1.23 | 3:1 | not required: hover tint; the resting state and the focus ring identify the control |
| Design system | Chip remove "Remove filter Channel: Ha" | hover | light | 13px | `#191b1d` | `#dcdee0` | 12.84 | 4.5:1 | pass |
| Design system | Chip remove "Remove filter Channel: Ha" | hover | light | fill | `#dcdee0` | `#ebedef` | 1.15 | 3:1 | not required: hover tint; the resting state and the focus ring identify the control |
| Design system | Count badge "3" | default | dark | 11px | `#eaebed` | `#2f3134` | 10.92 | 4.5:1 | pass |
| Design system | Count badge "3" | default | dark | fill | `#2f3134` | `#1a1c1f` | 1.31 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | Count badge "3" | default | dark | 11px | `#a8abaf` | `#2f3134` | 5.65 | 4.5:1 | pass |
| Design system | Count badge "3" | default | dark | 11px | `#73b6fa` | `#283442` | 5.88 | 4.5:1 | pass |
| Design system | Count badge "3" | default | dark | fill | `#283442` | `#1a1c1f` | 1.36 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | Count badge "3" | default | dark | 11px | `#5ccb89` | `#253830` | 6.11 | 4.5:1 | pass |
| Design system | Count badge "3" | default | dark | fill | `#253830` | `#1a1c1f` | 1.38 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | Count badge "3" | default | dark | 11px | `#f3b94c` | `#3d3626` | 6.79 | 4.5:1 | pass |
| Design system | Count badge "3" | default | dark | fill | `#3d3626` | `#1a1c1f` | 1.42 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | Count badge "3" | default | dark | 11px | `#ff8880` | `#3f2e2f` | 5.56 | 4.5:1 | pass |
| Design system | Count badge "3" | default | dark | fill | `#3f2e2f` | `#1a1c1f` | 1.33 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | Count badge "3" | default | light | 11px | `#191b1d` | `#e4e5e6` | 13.73 | 4.5:1 | pass |
| Design system | Count badge "3" | default | light | fill | `#e4e5e6` | `#fbfcfd` | 1.22 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | Count badge "3" | default | light | 11px | `#5b5e61` | `#e4e5e6` | 5.19 | 4.5:1 | pass |
| Design system | Count badge "3" | default | light | 11px | `#0558ab` | `#d4e1ef` | 5.3 | 4.5:1 | pass |
| Design system | Count badge "3" | default | light | fill | `#d4e1ef` | `#fbfcfd` | 1.29 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | Count badge "3" | default | light | 11px | `#016739` | `#d3e5dd` | 5.32 | 4.5:1 | pass |
| Design system | Count badge "3" | default | light | fill | `#d3e5dd` | `#fbfcfd` | 1.28 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | Count badge "3" | default | light | 11px | `#834d00` | `#e8e0d4` | 5.28 | 4.5:1 | pass |
| Design system | Count badge "3" | default | light | fill | `#e8e0d4` | `#fbfcfd` | 1.28 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | Count badge "3" | default | light | 11px | `#ad0512` | `#efd4d7` | 5.38 | 4.5:1 | pass |
| Design system | Count badge "3" | default | light | fill | `#efd4d7` | `#fbfcfd` | 1.35 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | DataTable row `[data-slot=table-row][aria-current=true]` bar | current | dark | fill | `#106dce` | `#36393d` | 2.27 | 3:1 | **fail**, astro_plan-ztwu4 |
| Design system | DataTable row `[data-slot=table-row][aria-current=true]` bar | current | light | fill | `#0267c7` | `#e0e3e7` | 4.33 | 3:1 | pass |
| Design system | DataTable row `[data-slot=table-row][aria-current=true]` fill | current | dark | fill | `#36393d` | `#1a1c1f` | 1.47 | 3:1 | **fail**, astro_plan-ztwu4 |
| Design system | DataTable row `[data-slot=table-row][aria-current=true]` fill | current | light | fill | `#e0e3e7` | `#fbfcfd` | 1.25 | 3:1 | not required: second cue passes: current-row bar #0267c7 on #e0e3e7 4.33 |
| Design system | Goal bar segment | default | dark | fill | `#73b6fa` | `#232528` | 7.17 | 3:1 | pass |
| Design system | Goal bar segment | default | dark | fill | `#f3b94c` | `#232528` | 8.67 | 3:1 | pass |
| Design system | Goal bar segment | default | light | fill | `#0558ab` | `#eef0f3` | 6.15 | 3:1 | pass |
| Design system | Goal bar segment | default | light | fill | `#834d00` | `#eef0f3` | 6.08 | 3:1 | pass |
| Design system | Input | default | dark | 13px | `#eaebed` | `#1a1c1f` | 14.31 | 4.5:1 | pass |
| Design system | Input | default | dark | border 1px | `#84868a` | `#1a1c1f` | 4.68 | 3:1 | pass |
| Design system | Input | default | light | 13px | `#191b1d` | `#fbfcfd` | 16.81 | 4.5:1 | pass |
| Design system | Input | default | light | border 1px | `#7f8083` | `#fbfcfd` | 3.84 | 3:1 | pass |
| Design system | Input | disabled | dark | 13px | `#828486` | `#1a1c1f` | 4.53 | exempt | exempt: inactive control |
| Design system | Input | disabled | dark | border 1px | `#84868a` | `#1a1c1f` | 4.68 | exempt | exempt: inactive control |
| Design system | Input | disabled | light | 13px | `#8a8c8d` | `#fbfcfd` | 3.3 | exempt | exempt: inactive control |
| Design system | Input | disabled | light | border 1px | `#7f8083` | `#fbfcfd` | 3.84 | exempt | exempt: inactive control |
| Design system | Input | focus | dark | outline 2px offset 1px | `#60aaf3` | `#1a1c1f` | 6.95 | 3:1 | pass |
| Design system | Input | focus | light | outline 2px offset 1px | `#1570d1` | `#fbfcfd` | 4.79 | 3:1 | pass |
| Design system | Input | hover | dark | border 1px | `#84868a` | `#1a1c1f` | 4.68 | 3:1 | pass |
| Design system | Input | hover | light | border 1px | `#7f8083` | `#fbfcfd` | 3.84 | 3:1 | pass |
| Design system | Kbd "Ctrl K" | default | dark | 11px | `#a8abaf` | `#232528` | 6.66 | 4.5:1 | pass |
| Design system | Kbd "Ctrl K" | default | dark | fill | `#232528` | `#333639` | 1.27 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | Kbd "Ctrl K" | default | light | 11px | `#5b5e61` | `#eef0f3` | 5.71 | 4.5:1 | pass |
| Design system | Kbd "Ctrl K" | default | light | fill | `#eef0f3` | `#fbfcfd` | 1.11 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | Link "Home" | default | dark | 13px | `#ffffff` | `#106dce` | 5.12 | 4.5:1 | pass |
| Design system | Link "Home" | default | light | 13px | `#ffffff` | `#0267c7` | 5.57 | 4.5:1 | pass |
| Design system | Link "Home" | focus | dark | outline 2px offset -2px | `#ffffff` | `#106dce` | 5.12 | 3:1 | pass |
| Design system | Link "Home" | focus | light | outline 2px offset -2px | `#ffffff` | `#0267c7` | 5.57 | 3:1 | pass |
| Design system | Link "Home" | hover | dark | 13px | `#ffffff` | `#106dce` | 5.12 | 4.5:1 | pass |
| Design system | Link "Home" | hover | light | 13px | `#ffffff` | `#0267c7` | 5.57 | 4.5:1 | pass |
| Design system | Link "Open master: masterDark_BIN-1_EX" | default | dark | 13px | `#a8abaf` | `#1a1c1f` | 7.41 | 4.5:1 | pass |
| Design system | Link "Open master: masterDark_BIN-1_EX" | default | light | 13px | `#5b5e61` | `#fbfcfd` | 6.35 | 4.5:1 | pass |
| Design system | Link "Open master: masterDark_BIN-1_EX" | focus | dark | outline 2px offset 1px | `#60aaf3` | `#1a1c1f` | 6.95 | 3:1 | pass |
| Design system | Link "Open master: masterDark_BIN-1_EX" | focus | light | outline 2px offset 1px | `#1570d1` | `#fbfcfd` | 4.79 | 3:1 | pass |
| Design system | Link "Open master: masterDark_BIN-1_EX" | hover | dark | 13px | `#eaebed` | `#292b2e` | 11.89 | 4.5:1 | pass |
| Design system | Link "Open master: masterDark_BIN-1_EX" | hover | light | 13px | `#191b1d` | `#ebeced` | 14.63 | 4.5:1 | pass |
| Design system | Link "Orion 2026" | default | dark | 13px | `#73b6fa` | `#1a1c1f` | 7.97 | 4.5:1 | pass |
| Design system | Link "Orion 2026" | default | light | 13px | `#0859ac` | `#fbfcfd` | 6.74 | 4.5:1 | pass |
| Design system | Link "Orion 2026" | hover | dark | 13px | `#73b6fa` | `#1a1c1f` | 7.97 | 4.5:1 | pass |
| Design system | Link "Orion 2026" | hover | light | 13px | `#0859ac` | `#fbfcfd` | 6.74 | 4.5:1 | pass |
| Design system | Link "Projects, 1 blocked" | default | dark | 13px | `#e3e5e6` | `#1f2225` | 12.65 | 4.5:1 | pass |
| Design system | Link "Projects, 1 blocked" | default | light | 13px | `#191b1d` | `#edeff1` | 14.98 | 4.5:1 | pass |
| Design system | Link "Projects, 1 blocked" | focus | dark | outline 2px offset -2px | `#60aaf3` | `#1f2225` | 6.5 | 3:1 | pass |
| Design system | Link "Projects, 1 blocked" | focus | light | outline 2px offset -2px | `#1570d1` | `#edeff1` | 4.27 | 3:1 | pass |
| Design system | Link "Projects, 1 blocked" | hover | dark | 13px | `#e3e5e6` | `#333638` | 9.67 | 4.5:1 | pass |
| Design system | Link "Projects, 1 blocked" | hover | light | 13px | `#191b1d` | `#d8dadb` | 12.28 | 4.5:1 | pass |
| Design system | Pill / chip "Ha" | default | dark | 11px | `#5ccb89` | `#22322c` | 6.67 | 4.5:1 | pass |
| Design system | Pill / chip "Ha" | default | dark | fill | `#22322c` | `#1a1c1f` | 1.26 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | Pill / chip "Ha" | default | light | 11px | `#016739` | `#dceae5` | 5.67 | 4.5:1 | pass |
| Design system | Pill / chip "Ha" | default | light | fill | `#dceae5` | `#fbfcfd` | 1.2 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | Pill / chip "L" | default | dark | 11px | `#ff8880` | `#362a2b` | 5.99 | 4.5:1 | pass |
| Design system | Pill / chip "L" | default | dark | fill | `#362a2b` | `#1a1c1f` | 1.23 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | Pill / chip "L" | default | light | 11px | `#ad0512` | `#f2dee0` | 5.81 | 4.5:1 | pass |
| Design system | Pill / chip "L" | default | light | fill | `#f2dee0` | `#fbfcfd` | 1.25 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | Pill / chip "OIII" | default | dark | 11px | `#f3b94c` | `#352f24` | 7.52 | 4.5:1 | pass |
| Design system | Pill / chip "OIII" | default | dark | fill | `#352f24` | `#1a1c1f` | 1.28 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | Pill / chip "OIII" | default | light | 11px | `#834d00` | `#ede6de` | 5.62 | 4.5:1 | pass |
| Design system | Pill / chip "OIII" | default | light | fill | `#ede6de` | `#fbfcfd` | 1.2 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | Pill / chip "Projects" | default | dark | 11px | `#eaebed` | `#232528` | 12.88 | 4.5:1 | pass |
| Design system | Pill / chip "Projects" | default | dark | fill | `#232528` | `#1a1c1f` | 1.11 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | Pill / chip "Projects" | default | dark | 11px | `#a8abaf` | `#232528` | 6.66 | 4.5:1 | pass |
| Design system | Pill / chip "Projects" | default | dark | 11px | `#73b6fa` | `#252f39` | 6.37 | 4.5:1 | pass |
| Design system | Pill / chip "Projects" | default | dark | fill | `#252f39` | `#1a1c1f` | 1.25 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | Pill / chip "Projects" | default | light | 11px | `#191b1d` | `#eef0f3` | 15.13 | 4.5:1 | pass |
| Design system | Pill / chip "Projects" | default | light | fill | `#eef0f3` | `#fbfcfd` | 1.11 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | Pill / chip "Projects" | default | light | 11px | `#5b5e61` | `#eef0f3` | 5.71 | 4.5:1 | pass |
| Design system | Pill / chip "Projects" | default | light | 11px | `#0558ab` | `#dde8f3` | 5.67 | 4.5:1 | pass |
| Design system | Pill / chip "Projects" | default | light | fill | `#dde8f3` | `#fbfcfd` | 1.21 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Design system | Radio | default | dark | border 1px | `#106dce` | `#26282b` | 2.9 | 3:1 | not required: second cue passes: radio option border #60aaf3 on #1a1c1f 6.95 |
| Design system | Radio | default | light | border 1px | `#0267c7` | `#f1f2f4` | 4.97 | 3:1 | pass |
| Design system | Radio | disabled | dark | 13px | `#ffffff` | `#106dce` | 5.12 | exempt | exempt: inactive control |
| Design system | Radio | disabled | dark | border 1px | `#106dce` | `#1a1c1f` | 3.33 | exempt | exempt: inactive control |
| Design system | Radio | disabled | light | 13px | `#ffffff` | `#0267c7` | 5.57 | exempt | exempt: inactive control |
| Design system | Radio | disabled | light | border 1px | `#0267c7` | `#fbfcfd` | 5.43 | exempt | exempt: inactive control |
| Design system | Radio | focus | dark | outline 2px offset 1px | `#60aaf3` | `#26282b` | 6.04 | 3:1 | pass |
| Design system | Radio | focus | light | outline 2px offset 1px | `#1570d1` | `#f1f2f4` | 4.39 | 3:1 | pass |
| Design system | Segmented tab `[role=tab][aria-selected=false]` label | default | dark | text | `#a8abaf` | `#232528` | 6.66 | 4.5:1 | pass |
| Design system | Segmented tab `[role=tab][aria-selected=false]` label | default | light | text | `#6e7072` | `#eef0f3` | 4.34 | 4.5:1 | **fail**, astro_plan-wxb4t |
| Design system | Segmented tab `[role=tab][aria-selected=true]` border | selected | dark | fill | `#84868a` | `#232528` | 4.21 | 3:1 | pass |
| Design system | Segmented tab `[role=tab][aria-selected=true]` fill | selected | dark | fill | `#404246` | `#232528` | 1.52 | 3:1 | not required: second cue passes: selected segment border #84868a on #232528 4.21 |
| Design system | Segmented tab `[role=tab][aria-selected=true]` fill | selected | light | fill | `#fbfcfd` | `#eef0f3` | 1.11 | 3:1 | **fail**, astro_plan-tjvkf |
| Design system | Select trigger "Choose a location▼" | default | dark | 13px | `#a8abaf` | `#222427` | 6.75 | 4.5:1 | pass |
| Design system | Select trigger "Choose a location▼" | default | dark | border 1px | `#84868a` | `#1a1c1f` | 4.68 | 3:1 | pass |
| Design system | Select trigger "Choose a location▼" | default | light | 13px | `#5b5e61` | `#eeeff0` | 5.67 | 4.5:1 | pass |
| Design system | Select trigger "Choose a location▼" | default | light | border 1px | `#7f8083` | `#fbfcfd` | 3.84 | 3:1 | pass |
| Design system | Select trigger "Choose a location▼" | focus | dark | outline 2px offset 1px | `#60aaf3` | `#1a1c1f` | 6.95 | 3:1 | pass |
| Design system | Select trigger "Choose a location▼" | focus | light | outline 2px offset 1px | `#1570d1` | `#fbfcfd` | 4.79 | 3:1 | pass |
| Design system | Select trigger "Planning site" | default | dark | 13px | `#eaebed` | `#222427` | 13.04 | 4.5:1 | pass |
| Design system | Select trigger "Planning site" | default | light | 13px | `#191b1d` | `#eeeff0` | 15 | 4.5:1 | pass |
| Design system | Select trigger "Planning site" | disabled | dark | 13px | `#828486` | `#1e2023` | 4.33 | exempt | exempt: inactive control |
| Design system | Select trigger "Planning site" | disabled | dark | border 1px | `#84868a` | `#1a1c1f` | 4.68 | exempt | exempt: inactive control |
| Design system | Select trigger "Planning site" | disabled | light | 13px | `#8a8c8d` | `#f5f6f7` | 3.12 | exempt | exempt: inactive control |
| Design system | Select trigger "Planning site" | disabled | light | border 1px | `#7f8083` | `#fbfcfd` | 3.84 | exempt | exempt: inactive control |
| Design system | Slider | default | dark | fill | `#232528` | `#1a1c1f` | 1.11 | 3:1 | not required: second cue passes: slider range on track #106dce on #232528 3 |
| Design system | Slider | default | dark | fill | `#106dce` | `#232528` | 3 | 3:1 | pass |
| Design system | Slider | default | dark | fill | `#1a1c1f` | `#1a1c1f` | 1 | 3:1 | not required: second cue passes: slider range on track #106dce on #232528 3 |
| Design system | Slider | default | dark | border 1px | `#106dce` | `#1a1c1f` | 3.33 | 3:1 | pass |
| Design system | Slider | default | light | fill | `#eef0f3` | `#fbfcfd` | 1.11 | 3:1 | not required: second cue passes: slider range on track #0267c7 on #eef0f3 4.88 |
| Design system | Slider | default | light | fill | `#0267c7` | `#eef0f3` | 4.88 | 3:1 | pass |
| Design system | Slider | default | light | fill | `#fbfcfd` | `#fbfcfd` | 1 | 3:1 | not required: second cue passes: slider range on track #0267c7 on #eef0f3 4.88 |
| Design system | Slider | default | light | border 1px | `#0267c7` | `#fbfcfd` | 5.43 | 3:1 | pass |
| Design system | Stage pip current | default | dark | fill | `#60aaf3` | `#1a1c1f` | 6.95 | 3:1 | pass |
| Design system | Stage pip current | default | dark | border 1px | `#eaebed` | `#1a1c1f` | 14.31 | 3:1 | pass |
| Design system | Stage pip current | default | light | fill | `#0267c7` | `#fbfcfd` | 5.43 | 3:1 | pass |
| Design system | Stage pip current | default | light | border 1px | `#191b1d` | `#fbfcfd` | 16.81 | 3:1 | pass |
| Design system | Stage pip done | default | dark | fill | `#60aaf3` | `#1a1c1f` | 6.95 | 3:1 | pass |
| Design system | Stage pip done | default | dark | border 1px | `#c0c2c4` | `#1a1c1f` | 9.54 | 3:1 | pass |
| Design system | Stage pip done | default | light | fill | `#0267c7` | `#fbfcfd` | 5.43 | 3:1 | pass |
| Design system | Stage pip done | default | light | border 1px | `#46484a` | `#fbfcfd` | 8.94 | 3:1 | pass |
| Design system | Stage pip later | default | dark | fill | `#1a1c1f` | `#1a1c1f` | 1 | 3:1 | not required: second cue passes: later pip outline #c0c2c4 on #1a1c1f 9.54 |
| Design system | Stage pip later | default | dark | border 1px | `#c0c2c4` | `#1a1c1f` | 9.54 | 3:1 | pass |
| Design system | Stage pip later | default | light | fill | `#fbfcfd` | `#fbfcfd` | 1 | 3:1 | not required: second cue passes: later pip outline #46484a on #fbfcfd 8.94 |
| Design system | Stage pip later | default | light | border 1px | `#46484a` | `#fbfcfd` | 8.94 | 3:1 | pass |
| Design system | Step "RigRig, current step" | default | dark | 13px | `#f0f2f4` | `#36393d` | 10.34 | 4.5:1 | pass |
| Design system | Step "RigRig, current step" | default | light | 13px | `#151618` | `#e0e3e7` | 14.06 | 4.5:1 | pass |
| Design system | Step "RigRig, current step" | focus | dark | element does not match :focus-visible after focus() | `-` | `-` | - | - | unmeasured: element does not match :focus-visible after focus() |
| Design system | Step "RigRig, current step" | focus | light | element does not match :focus-visible after focus() | `-` | `-` | - | - | unmeasured: element does not match :focus-visible after focus() |
| Design system | Step "RigRig, current step" | hover | dark | 13px | `#f0f2f4` | `#36393d` | 10.34 | 4.5:1 | pass |
| Design system | Step "RigRig, current step" | hover | light | 13px | `#151618` | `#e0e3e7` | 14.06 | 4.5:1 | pass |
| Design system | Step "TargetTarget, finished" | default | dark | 13px | `#a8abaf` | `#1a1c1f` | 7.41 | 4.5:1 | pass |
| Design system | Step "TargetTarget, finished" | default | light | 13px | `#5b5e61` | `#fbfcfd` | 6.35 | 4.5:1 | pass |
| Design system | Step "TargetTarget, finished" | hover | dark | 13px | `#a8abaf` | `#1a1c1f` | 7.41 | 4.5:1 | pass |
| Design system | Step "TargetTarget, finished" | hover | light | 13px | `#5b5e61` | `#fbfcfd` | 6.35 | 4.5:1 | pass |
| Design system | Step "TrashTrash, to do" | focus | dark | outline 2px offset 1px | `#60aaf3` | `#1a1c1f` | 6.95 | 3:1 | pass |
| Design system | Step "TrashTrash, to do" | focus | light | outline 2px offset 1px | `#1570d1` | `#fbfcfd` | 4.79 | 3:1 | pass |
| Design system | Step "TrashTrash, to do" | hover | dark | 13px | `#eaebed` | `#1a1c1f` | 14.31 | 4.5:1 | pass |
| Design system | Step "TrashTrash, to do" | hover | light | 13px | `#191b1d` | `#fbfcfd` | 16.81 | 4.5:1 | pass |
| Design system | Switch | default | dark | fill | `#106dce` | `#1a1c1f` | 3.33 | 3:1 | pass |
| Design system | Switch | default | light | fill | `#0267c7` | `#fbfcfd` | 5.43 | 3:1 | pass |
| Design system | Switch | disabled | dark | 13px | `#828486` | `#4f5155` | 2.11 | exempt | exempt: inactive control |
| Design system | Switch | disabled | light | 13px | `#8a8c8d` | `#bdbec0` | 1.82 | exempt | exempt: inactive control |
| Design system | Switch | focus | dark | outline 2px offset 1px | `#60aaf3` | `#1a1c1f` | 6.95 | 3:1 | pass |
| Design system | Switch | focus | light | outline 2px offset 1px | `#1570d1` | `#fbfcfd` | 4.79 | 3:1 | pass |
| Design system | Tab "Calibration" | disabled | dark | 13px | `#66686c` | `#232528` | 2.75 | exempt | exempt: inactive control |
| Design system | Tab "Calibration" | disabled | light | 13px | `#aeb0b3` | `#eef0f3` | 1.9 | exempt | exempt: inactive control |
| Design system | Tab "Lights6" | default | dark | 13px | `#eaebed` | `#1a1c1f` | 14.31 | 4.5:1 | pass |
| Design system | Tab "Lights6" | default | dark | fill | `#1a1c1f` | `#1a1c1f` | 1 | 3:1 | not required: second cue passes: line tab bar #eaebed on #1a1c1f 14.31 |
| Design system | Tab "Lights6" | default | light | 13px | `#191b1d` | `#fbfcfd` | 16.81 | 4.5:1 | pass |
| Design system | Tab "Lights6" | default | light | fill | `#fbfcfd` | `#fbfcfd` | 1 | 3:1 | not required: second cue passes: line tab bar #191b1d on #fbfcfd 16.81 |
| Design system | Tab "Lights6" | focus | dark | outline 2px offset 1px | `#60aaf3` | `#1a1c1f` | 6.95 | 3:1 | pass |
| Design system | Tab "Lights6" | focus | light | outline 2px offset 1px | `#1570d1` | `#fbfcfd` | 4.79 | 3:1 | pass |
| Design system | Tab "Lights6" | hover | dark | 13px | `#eaebed` | `#1a1c1f` | 14.31 | 4.5:1 | pass |
| Design system | Tab "Lights6" | hover | light | 13px | `#191b1d` | `#fbfcfd` | 16.81 | 4.5:1 | pass |
| Design system | Table row "--z-page0Page content" | default | dark | 13px | `#eaebed` | `#1a1c1f` | 14.31 | 4.5:1 | pass |
| Design system | Table row "--z-page0Page content" | default | light | 13px | `#191b1d` | `#fbfcfd` | 16.81 | 4.5:1 | pass |
| Design system | Table row "--z-page0Page content" | focus | dark | element does not match :focus-visible after focus() | `-` | `-` | - | - | unmeasured: element does not match :focus-visible after focus() |
| Design system | Table row "--z-page0Page content" | focus | light | element does not match :focus-visible after focus() | `-` | `-` | - | - | unmeasured: element does not match :focus-visible after focus() |
| Design system | Table row "--z-page0Page content" | hover | dark | 13px | `#eaebed` | `#1a1c1f` | 14.31 | 4.5:1 | pass |
| Design system | Table row "--z-page0Page content" | hover | dark | fill | `#1a1c1f` | `#1a1c1f` | 1 | 3:1 | not required: hover tint; the resting state and the focus ring identify the control |
| Design system | Table row "--z-page0Page content" | hover | light | 13px | `#191b1d` | `#fbfcfd` | 16.81 | 4.5:1 | pass |
| Design system | Table row "--z-page0Page content" | hover | light | fill | `#fbfcfd` | `#fbfcfd` | 1 | 3:1 | not required: hover tint; the resting state and the focus ring identify the control |
| Design system | Table row "2 SepL300 s141h 10mM31Needs revi" | focus | dark | outline 2px offset 1px | `#60aaf3` | `#1a1c1f` | 6.95 | 3:1 | pass |
| Design system | Table row "2 SepL300 s141h 10mM31Needs revi" | focus | light | outline 2px offset 1px | `#1570d1` | `#fbfcfd` | 4.79 | 3:1 | pass |
| Design system | Table row selected "M 42 · View1.0 GB" | default | dark | 13px | `#eaebed` | `#192a3b` | 12.33 | 4.5:1 | pass |
| Design system | Table row selected "M 42 · View1.0 GB" | default | dark | fill | `#192a3b` | `#1a1c1f` | 1.16 | 3:1 | **fail**, astro_plan-z4ibg (selected-row checkbox #106dce on #192a3b 2.87) |
| Design system | Table row selected "M 42 · View1.0 GB" | default | light | 13px | `#191b1d` | `#d3e5f4` | 13.34 | 4.5:1 | pass |
| Design system | Table row selected "M 42 · View1.0 GB" | default | light | fill | `#d3e5f4` | `#fbfcfd` | 1.26 | 3:1 | not required: second cue passes: selected-row checkbox #0267c7 on #d3e5f4 4.31 |
| Design system | Table row selected "M 42 · View1.0 GB" | focus | dark | outline 2px offset 1px | `#60aaf3` | `#1a1c1f` | 6.95 | 3:1 | pass |
| Design system | Table row selected "M 42 · View1.0 GB" | focus | light | outline 2px offset 1px | `#1570d1` | `#fbfcfd` | 4.79 | 3:1 | pass |
| Design system | Table row selected "M 42 · View1.0 GB" | hover | dark | 13px | `#eaebed` | `#192a3b` | 12.33 | 4.5:1 | pass |
| Design system | Table row selected "M 42 · View1.0 GB" | hover | dark | fill | `#192a3b` | `#1a1c1f` | 1.16 | 3:1 | not required: hover tint; the resting state and the focus ring identify the control |
| Design system | Table row selected "M 42 · View1.0 GB" | hover | light | 13px | `#191b1d` | `#d3e5f4` | 13.34 | 4.5:1 | pass |
| Design system | Table row selected "M 42 · View1.0 GB" | hover | light | fill | `#d3e5f4` | `#fbfcfd` | 1.26 | 3:1 | not required: hover tint; the resting state and the focus ring identify the control |
| Design system | Toggle "Copies" | disabled | dark | 13px | `#828486` | `#1a1c1f` | 4.53 | exempt | exempt: inactive control |
| Design system | Toggle "Copies" | disabled | dark | border 1px | `#84868a` | `#1a1c1f` | 4.68 | exempt | exempt: inactive control |
| Design system | Toggle "Copies" | disabled | light | 13px | `#8a8c8d` | `#fbfcfd` | 3.3 | exempt | exempt: inactive control |
| Design system | Toggle "Copies" | disabled | light | border 1px | `#7f8083` | `#fbfcfd` | 3.84 | exempt | exempt: inactive control |
| Design system | Toggle "Favourite" | default | dark | 13px | `#eaebed` | `#1a1c1f` | 14.31 | 4.5:1 | pass |
| Design system | Toggle "Favourite" | default | dark | fill | `#1a1c1f` | `#1a1c1f` | 1 | 3:1 | not required: second cue passes: pressed toggle bar #60aaf3 on #192634 6.27 |
| Design system | Toggle "Favourite" | default | light | 13px | `#191b1d` | `#fbfcfd` | 16.81 | 4.5:1 | pass |
| Design system | Toggle "Favourite" | default | light | fill | `#fbfcfd` | `#fbfcfd` | 1 | 3:1 | not required: second cue passes: pressed toggle bar #0267c7 on #dceaf6 4.57 |
| Design system | Toggle "Favourite" | focus | dark | outline 2px offset 1px | `#60aaf3` | `#1a1c1f` | 6.95 | 3:1 | pass |
| Design system | Toggle "Favourite" | focus | light | outline 2px offset 1px | `#1570d1` | `#fbfcfd` | 4.79 | 3:1 | pass |
| Design system | Toggle "Favourite" | hover | dark | 13px | `#eaebed` | `#232528` | 12.88 | 4.5:1 | pass |
| Design system | Toggle "Favourite" | hover | dark | fill | `#232528` | `#1a1c1f` | 1.11 | 3:1 | not required: hover tint; the resting state and the focus ring identify the control |
| Design system | Toggle "Favourite" | hover | light | 13px | `#191b1d` | `#eef0f3` | 15.13 | 4.5:1 | pass |
| Design system | Toggle "Favourite" | hover | light | fill | `#eef0f3` | `#fbfcfd` | 1.11 | 3:1 | not required: hover tint; the resting state and the focus ring identify the control |
| Design system | Toggle "Fit" | default | dark | 13px | `#eaebed` | `#192634` | 12.92 | 4.5:1 | pass |
| Design system | Toggle "Fit" | default | dark | fill | `#192634` | `#1a1c1f` | 1.11 | 3:1 | not required: second cue passes: pressed toggle bar #60aaf3 on #192634 6.27 |
| Design system | Toggle "Fit" | default | light | 13px | `#191b1d` | `#dceaf6` | 14.15 | 4.5:1 | pass |
| Design system | Toggle "Fit" | default | light | fill | `#dceaf6` | `#fbfcfd` | 1.19 | 3:1 | not required: second cue passes: pressed toggle bar #0267c7 on #dceaf6 4.57 |
| Design system | Toggle "Fit" | hover | dark | 13px | `#eaebed` | `#182b3e` | 12.1 | 4.5:1 | pass |
| Design system | Toggle "Fit" | hover | dark | fill | `#182b3e` | `#1a1c1f` | 1.18 | 3:1 | not required: hover tint; the resting state and the focus ring identify the control |
| Design system | Toggle "Fit" | hover | light | 13px | `#191b1d` | `#cee1f3` | 12.94 | 4.5:1 | pass |
| Design system | Toggle "Fit" | hover | light | fill | `#cee1f3` | `#fbfcfd` | 1.3 | 3:1 | not required: hover tint; the resting state and the focus ring identify the control |
| Design system | Toggle `[data-pressed]` bar | selected | dark | fill | `#60aaf3` | `#192634` | 6.27 | 3:1 | pass |
| Design system | Toggle `[data-pressed]` bar | selected | light | fill | `#0267c7` | `#dceaf6` | 4.57 | 3:1 | pass |
| Home | Icon `svg` (lowest of 14 colour pairs, "Locations: 2 of 3 online") | default | light | fill | `#5b5e61` | `#e8eaec` | 5.41 | 3:1 | pass |
| Home | Icon `svg` (lowest of 15 colour pairs, "Home") | default | dark | fill | `#ffffff` | `#106dce` | 5.12 | 3:1 | pass |
| Home | Row action button "Scan" | default | dark | 11px | `#eaebed` | `#2f3134` | 10.94 | 4.5:1 | pass |
| Home | Row action button "Scan" | default | light | 11px | `#191b1d` | `#fbfcfd` | 16.81 | 4.5:1 | pass |
| Home | Row action button "Scan" | focus | dark | outline 2px offset -2px | `#60aaf3` | `#2f3134` | 5.31 | 3:1 | pass |
| Home | Row action button "Scan" | focus | light | outline 2px offset -2px | `#1570d1` | `#fbfcfd` | 4.79 | 3:1 | pass |
| Home | Row action button "Scan" | hover | dark | 11px | `#eaebed` | `#434547` | 8.08 | 4.5:1 | pass |
| Home | Row action button "Scan" | hover | dark | fill | `#434547` | `#292b2e` | 1.47 | 3:1 | not required: hover tint; the resting state and the focus ring identify the control |
| Home | Row action button "Scan" | hover | light | 11px | `#191b1d` | `#eef0f3` | 15.13 | 4.5:1 | pass |
| Home | Row action button "Scan" | hover | light | fill | `#eef0f3` | `#ebeced` | 1.03 | 3:1 | not required: hover tint; the resting state and the focus ring identify the control |
| Sessions | Availability status "Not found" | default | dark | 12px | `#ff8880` | `#1a1c1f` | 7.39 | 4.5:1 | pass |
| Sessions | Availability status "Not found" | default | light | 12px | `#ad0512` | `#fbfcfd` | 7.28 | 4.5:1 | pass |
| Sessions | Availability status "Offline" | default | dark | 12px | `#f3b94c` | `#1f2124` | 9.07 | 4.5:1 | pass |
| Sessions | Availability status "Offline" | default | light | 12px | `#834d00` | `#f6f7f8` | 6.47 | 4.5:1 | pass |
| Sessions | Availability status "Online" | default | dark | 12px | `#5ccb89` | `#1a1c1f` | 8.42 | 4.5:1 | pass |
| Sessions | Availability status "Online" | default | light | 12px | `#016739` | `#fbfcfd` | 6.81 | 4.5:1 | pass |
| Sessions | Icon `svg` (lowest of 15 colour pairs, "Locations: 2 of 3 online") | default | light | fill | `#5b5e61` | `#e8eaec` | 5.41 | 3:1 | pass |
| Sessions | Icon `svg` (lowest of 18 colour pairs, "Sessions55 need attentio") | default | dark | fill | `#ffffff` | `#106dce` | 5.12 | 3:1 | pass |
| Sessions | Search input "Search sessions" | default | dark | 13px | `#eaebed` | `#1a1c1f` | 14.31 | 4.5:1 | pass |
| Sessions | Search input "Search sessions" | default | dark | border 1px | `#84868a` | `#1a1c1f` | 4.68 | 3:1 | pass |
| Sessions | Search input "Search sessions" | default | light | 13px | `#191b1d` | `#fbfcfd` | 16.81 | 4.5:1 | pass |
| Sessions | Search input "Search sessions" | default | light | border 1px | `#7f8083` | `#fbfcfd` | 3.84 | 3:1 | pass |
| Sessions | Search input "Search sessions" | focus | dark | outline 2px offset 1px | `#60aaf3` | `#1a1c1f` | 6.95 | 3:1 | pass |
| Sessions | Search input "Search sessions" | focus | light | outline 2px offset 1px | `#1570d1` | `#fbfcfd` | 4.79 | 3:1 | pass |
| Sessions | Search placeholder | default | dark | 13px | `#a8abaf` | `#1a1c1f` | 7.41 | 4.5:1 | pass |
| Sessions | Search placeholder | default | light | 13px | `#5b5e61` | `#fbfcfd` | 6.35 | 4.5:1 | pass |
| Sessions | Table row "12 Sep · Ha · 300 s12 Sep 2026Ha" | default | dark | 13px | `#eaebed` | `#1a1c1f` | 14.31 | 4.5:1 | pass |
| Sessions | Table row "12 Sep · Ha · 300 s12 Sep 2026Ha" | default | light | 13px | `#191b1d` | `#fbfcfd` | 16.81 | 4.5:1 | pass |
| Sessions | Table row "12 Sep · Ha · 300 s12 Sep 2026Ha" | focus | dark | outline 2px offset 1px | `#60aaf3` | `#1a1c1f` | 6.95 | 3:1 | pass |
| Sessions | Table row "12 Sep · Ha · 300 s12 Sep 2026Ha" | focus | light | outline 2px offset 1px | `#1570d1` | `#fbfcfd` | 4.79 | 3:1 | pass |
| Sessions | Table row "12 Sep · Ha · 300 s12 Sep 2026Ha" | hover | dark | 13px | `#eaebed` | `#252729` | 12.63 | 4.5:1 | pass |
| Sessions | Table row "12 Sep · Ha · 300 s12 Sep 2026Ha" | hover | dark | fill | `#252729` | `#1a1c1f` | 1.13 | 3:1 | not required: hover tint; the resting state and the focus ring identify the control |
| Sessions | Table row "12 Sep · Ha · 300 s12 Sep 2026Ha" | hover | light | 13px | `#191b1d` | `#eff0f1` | 15.16 | 4.5:1 | pass |
| Sessions | Table row "12 Sep · Ha · 300 s12 Sep 2026Ha" | hover | light | fill | `#eff0f1` | `#fbfcfd` | 1.11 | 3:1 | not required: hover tint; the resting state and the focus ring identify the control |
| Settings > Appearance | Radio | default | dark | border 1px | `#106dce` | `#26282b` | 2.9 | 3:1 | not required: second cue passes: radio option border #60aaf3 on #1a1c1f 6.95 |
| Settings > Appearance | Radio | default | light | border 1px | `#0267c7` | `#f1f2f4` | 4.97 | 3:1 | pass |
| Settings > Appearance | Radio | focus | dark | outline 2px offset 1px | `#60aaf3` | `#26282b` | 6.04 | 3:1 | pass |
| Settings > Appearance | Radio | focus | light | outline 2px offset 1px | `#1570d1` | `#f1f2f4` | 4.39 | 3:1 | pass |
| Settings > Appearance | Radio | hover | dark | border 1px | `#106dce` | `#252729` | 2.94 | 3:1 | not required: second cue passes: radio option border #60aaf3 on #1a1c1f 6.95 |
| Settings > Appearance | Radio | hover | light | border 1px | `#0267c7` | `#eff0f1` | 4.89 | 3:1 | pass |
| Settings > Appearance | Select "British English▼" | default | dark | 13px | `#eaebed` | `#222427` | 13.04 | 4.5:1 | pass |
| Settings > Appearance | Select "British English▼" | default | dark | border 1px | `#84868a` | `#1a1c1f` | 4.68 | 3:1 | pass |
| Settings > Appearance | Select "British English▼" | default | light | 13px | `#191b1d` | `#eeeff0` | 15 | 4.5:1 | pass |
| Settings > Appearance | Select "British English▼" | default | light | border 1px | `#7f8083` | `#fbfcfd` | 3.84 | 3:1 | pass |
| Settings > Appearance | Select "British English▼" | focus | dark | outline 2px offset 1px | `#60aaf3` | `#1a1c1f` | 6.95 | 3:1 | pass |
| Settings > Appearance | Select "British English▼" | focus | light | outline 2px offset 1px | `#1570d1` | `#fbfcfd` | 4.79 | 3:1 | pass |
| Settings > Appearance | Select "British English▼" | hover | dark | fill | `#222427` | `#1a1c1f` | 1.1 | 3:1 | not required: hover tint; the resting state and the focus ring identify the control |
| Settings > Appearance | Select "British English▼" | hover | light | fill | `#eeeff0` | `#fbfcfd` | 1.12 | 3:1 | not required: hover tint; the resting state and the focus ring identify the control |
| Settings > Appearance | Theme option border `[data-theme-option]` (checked) | selected | dark | fill | `#60aaf3` | `#1a1c1f` | 6.95 | 3:1 | pass |
| Settings > Appearance | Theme option border `[data-theme-option]` (checked) | selected | light | fill | `#1570d1` | `#fbfcfd` | 4.79 | 3:1 | pass |
| Settings > Locations | Icon `svg` (lowest of 17 colour pairs, "Locations: 2 of 3 online") | default | light | fill | `#5b5e61` | `#e8eaec` | 5.41 | 3:1 | pass |
| Settings > Locations | Icon `svg` (lowest of 18 colour pairs, "Settings") | default | dark | fill | `#ffffff` | `#106dce` | 5.12 | 3:1 | pass |
| Settings > Locations | Settings nav current "Locations" | default | dark | 13px | `#ffffff` | `#1762b6` | 6.07 | 4.5:1 | pass |
| Settings > Locations | Settings nav current "Locations" | default | dark | fill | `#1762b6` | `#1a1c1f` | 2.81 | 3:1 | **fail**, astro_plan-jtxf8 |
| Settings > Locations | Settings nav current "Locations" | default | light | 13px | `#ffffff` | `#0267c7` | 5.57 | 4.5:1 | pass |
| Settings > Locations | Settings nav current "Locations" | default | light | fill | `#0267c7` | `#fbfcfd` | 5.43 | 3:1 | pass |
| Settings > Locations | Settings nav link "Appearance" | default | dark | 13px | `#eaebed` | `#1a1c1f` | 14.31 | 4.5:1 | pass |
| Settings > Locations | Settings nav link "Appearance" | default | light | 13px | `#191b1d` | `#fbfcfd` | 16.81 | 4.5:1 | pass |
| Settings > Locations | Settings nav link "Appearance" | focus | dark | outline 2px offset -2px | `#60aaf3` | `#1a1c1f` | 6.95 | 3:1 | pass |
| Settings > Locations | Settings nav link "Appearance" | focus | light | outline 2px offset -2px | `#1570d1` | `#fbfcfd` | 4.79 | 3:1 | pass |
| Settings > Locations | Settings nav link "Appearance" | hover | dark | 13px | `#eaebed` | `#2f3134` | 10.92 | 4.5:1 | pass |
| Settings > Locations | Settings nav link "Appearance" | hover | dark | fill | `#2f3134` | `#1a1c1f` | 1.31 | 3:1 | not required: hover tint; the resting state and the focus ring identify the control |
| Settings > Locations | Settings nav link "Appearance" | hover | light | 13px | `#191b1d` | `#e4e5e6` | 13.73 | 4.5:1 | pass |
| Settings > Locations | Settings nav link "Appearance" | hover | light | fill | `#e4e5e6` | `#fbfcfd` | 1.22 | 3:1 | not required: hover tint; the resting state and the focus ring identify the control |
| Settings > Locations | Status chip "Captures" | default | dark | 12px | `#eaebed` | `#202225` | 13.37 | 4.5:1 | pass |
| Settings > Locations | Status chip "Captures" | default | dark | fill | `#202225` | `#202225` | 1 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Settings > Locations | Status chip "Captures" | default | light | 12px | `#191b1d` | `#f5f7f9` | 16.08 | 4.5:1 | pass |
| Settings > Locations | Status chip "Captures" | default | light | fill | `#f5f7f9` | `#f5f7f9` | 1 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Settings > Locations | Status chip "Locations" | default | dark | 13px | `#ffffff` | `#1762b6` | 6.07 | 4.5:1 | pass |
| Settings > Locations | Status chip "Locations" | default | dark | fill | `#1762b6` | `#1a1c1f` | 2.81 | 3:1 | **fail**, astro_plan-jtxf8 |
| Settings > Locations | Status chip "Locations" | default | light | 13px | `#ffffff` | `#0267c7` | 5.57 | 4.5:1 | pass |
| Settings > Locations | Status chip "Locations" | default | light | fill | `#0267c7` | `#fbfcfd` | 5.43 | 3:1 | pass |
| Settings > Locations | Status chip "Offline" | default | dark | 12px | `#f3b94c` | `#25272a` | 8.43 | 4.5:1 | pass |
| Settings > Locations | Status chip "Offline" | default | dark | fill | `#25272a` | `#25272a` | 1 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Settings > Locations | Status chip "Offline" | default | light | 12px | `#834d00` | `#f0f2f4` | 6.19 | 4.5:1 | pass |
| Settings > Locations | Status chip "Offline" | default | light | fill | `#f0f2f4` | `#f0f2f4` | 1 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Settings > Locations | Status chip "Online" | default | dark | 12px | `#5ccb89` | `#202225` | 7.87 | 4.5:1 | pass |
| Settings > Locations | Status chip "Online" | default | light | 12px | `#016739` | `#f5f7f9` | 6.52 | 4.5:1 | pass |
| Shell | Nav count badge "55 need attention" | default | dark | 11px | `#106dce` | `#ffffff` | 5.12 | 4.5:1 | pass |
| Shell | Nav count badge "55 need attention" | default | dark | fill | `#ffffff` | `#106dce` | 5.12 | 3:1 | pass |
| Shell | Nav count badge "55 need attention" | default | light | 11px | `#0267c7` | `#ffffff` | 5.57 | 4.5:1 | pass |
| Shell | Nav count badge "55 need attention" | default | light | fill | `#ffffff` | `#0267c7` | 5.57 | 3:1 | pass |
| Shell | Nav link "Home" | default | dark | 13px | `#e3e5e6` | `#1f2225` | 12.65 | 4.5:1 | pass |
| Shell | Nav link "Home" | default | light | 13px | `#191b1d` | `#edeff1` | 14.98 | 4.5:1 | pass |
| Shell | Nav link "Home" | focus | dark | outline 2px offset -2px | `#60aaf3` | `#1f2225` | 6.5 | 3:1 | pass |
| Shell | Nav link "Home" | focus | light | outline 2px offset -2px | `#1570d1` | `#edeff1` | 4.27 | 3:1 | pass |
| Shell | Nav link "Home" | hover | dark | 13px | `#e3e5e6` | `#333638` | 9.67 | 4.5:1 | pass |
| Shell | Nav link "Home" | hover | dark | fill | `#333638` | `#1f2225` | 1.31 | 3:1 | not required: hover tint; the resting state and the focus ring identify the control |
| Shell | Nav link "Home" | hover | light | 13px | `#191b1d` | `#d8dadb` | 12.28 | 4.5:1 | pass |
| Shell | Nav link "Home" | hover | light | fill | `#d8dadb` | `#edeff1` | 1.22 | 3:1 | not required: hover tint; the resting state and the focus ring identify the control |
| Shell | Nav link current "Sessions55 need attention" | default | dark | 13px | `#ffffff` | `#106dce` | 5.12 | 4.5:1 | pass |
| Shell | Nav link current "Sessions55 need attention" | default | dark | fill | `#106dce` | `#1f2225` | 3.12 | 3:1 | pass |
| Shell | Nav link current "Sessions55 need attention" | default | light | 13px | `#ffffff` | `#0267c7` | 5.57 | 4.5:1 | pass |
| Shell | Nav link current "Sessions55 need attention" | default | light | fill | `#0267c7` | `#edeff1` | 4.84 | 3:1 | pass |
| Shell | Nav link current "Sessions55 need attention" | focus | dark | outline 2px offset -2px | `#ffffff` | `#106dce` | 5.12 | 3:1 | pass |
| Shell | Nav link current "Sessions55 need attention" | focus | light | outline 2px offset -2px | `#ffffff` | `#0267c7` | 5.57 | 3:1 | pass |
| Shell | Nav link current "Sessions55 need attention" | hover | dark | 13px | `#ffffff` | `#106dce` | 5.12 | 4.5:1 | pass |
| Shell | Nav link current "Sessions55 need attention" | hover | light | 13px | `#ffffff` | `#0267c7` | 5.57 | 4.5:1 | pass |
| Shell | Status bar item "1 error" | default | dark | 11px | `#a8abaf` | `#24272a` | 6.51 | 4.5:1 | pass |
| Shell | Status bar item "1 error" | default | light | 11px | `#5b5e61` | `#e8eaec` | 5.41 | 4.5:1 | pass |
| Shell | Status bar item "1 error" | focus | dark | outline 2px offset 1px | `#60aaf3` | `#24272a` | 6.11 | 3:1 | pass |
| Shell | Status bar item "1 error" | focus | light | outline 2px offset 1px | `#1570d1` | `#e8eaec` | 4.08 | 3:1 | pass |
| Shell | Status bar item "1 error" | hover | dark | 11px | `#eaebed` | `#323538` | 10.3 | 4.5:1 | pass |
| Shell | Status bar item "1 error" | hover | dark | fill | `#323538` | `#24272a` | 1.22 | 3:1 | not required: hover tint; the resting state and the focus ring identify the control |
| Shell | Status bar item "1 error" | hover | light | 11px | `#191b1d` | `#dadbdd` | 12.5 | 4.5:1 | pass |
| Shell | Status bar item "1 error" | hover | light | fill | `#dadbdd` | `#e8eaec` | 1.15 | 3:1 | not required: hover tint; the resting state and the focus ring identify the control |
| Shell | Toolbar button "Import…" | default | dark | 13px | `#eaebed` | `#333639` | 10.15 | 4.5:1 | pass |
| Shell | Toolbar button "Import…" | default | dark | border 1px | `#3a3d40` | `#24272a` | 1.38 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Shell | Toolbar button "Import…" | default | light | 13px | `#191b1d` | `#fbfcfd` | 16.81 | 4.5:1 | pass |
| Shell | Toolbar button "Import…" | default | light | border 1px | `#b8bbbd` | `#e8eaec` | 1.6 | 3:1 | not required: text label identifies it (1.4.11 asks nothing of the fill or border) |
| Shell | Toolbar button "Import…" | focus | dark | outline 2px offset 1px | `#60aaf3` | `#24272a` | 6.11 | 3:1 | pass |
| Shell | Toolbar button "Import…" | focus | light | outline 2px offset 1px | `#1570d1` | `#e8eaec` | 4.08 | 3:1 | pass |
| Shell | Toolbar button "Import…" | hover | dark | 13px | `#eaebed` | `#3f4144` | 8.57 | 4.5:1 | pass |
| Shell | Toolbar button "Import…" | hover | dark | fill | `#3f4144` | `#24272a` | 1.47 | 3:1 | not required: hover tint; the resting state and the focus ring identify the control |
| Shell | Toolbar button "Import…" | hover | light | 13px | `#191b1d` | `#eef0f3` | 15.13 | 4.5:1 | pass |
| Shell | Toolbar button "Import…" | hover | light | fill | `#eef0f3` | `#e8eaec` | 1.06 | 3:1 | not required: hover tint; the resting state and the focus ring identify the control |
| Shell | Toolbar button "Locations: 2 of 3 online" | default | dark | 11px | `#a8abaf` | `#24272a` | 6.51 | 4.5:1 | pass |
| Shell | Toolbar button "Locations: 2 of 3 online" | default | light | 11px | `#5b5e61` | `#e8eaec` | 5.41 | 4.5:1 | pass |
| Shell | Toolbar button "Locations: 2 of 3 online" | hover | dark | 11px | `#eaebed` | `#323538` | 10.3 | 4.5:1 | pass |
| Shell | Toolbar button "Locations: 2 of 3 online" | hover | dark | fill | `#323538` | `#24272a` | 1.22 | 3:1 | not required: hover tint; the resting state and the focus ring identify the control |
| Shell | Toolbar button "Locations: 2 of 3 online" | hover | light | 11px | `#191b1d` | `#dadbdd` | 12.5 | 4.5:1 | pass |
| Shell | Toolbar button "Locations: 2 of 3 online" | hover | light | fill | `#dadbdd` | `#e8eaec` | 1.15 | 3:1 | not required: hover tint; the resting state and the focus ring identify the control |
| Shell | Toolbar button "Search or jump to…Ctrl K" | default | dark | 13px | `#a8abaf` | `#333639` | 5.25 | 4.5:1 | pass |
| Shell | Toolbar button "Search or jump to…Ctrl K" | default | light | 13px | `#5b5e61` | `#fbfcfd` | 6.35 | 4.5:1 | pass |

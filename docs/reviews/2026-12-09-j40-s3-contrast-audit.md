# J40 S3 contrast audit of the desktop-ui themes

Date: 2026-12-09
Bead: astro-plan-ocyuc.14 (J40 S3, WCAG 2.2 AA 1.4.3 and 1.4.11)
Build: `apps/desktop-ui` at `e7a5401f` on the Vite dev server.
Browser: Chromium through playwright-core 1.61.1.
Author model: amazon-bedrock global.anthropic.claude-opus-5-5. Reviewer model: gpt-6.2-sol.

## Result

Eight rows fail, in five problems. Each problem has its own bead under `astro-plan-ocyuc`, linked `discovered-from` `astro-plan-ocyuc.14`.

| Bead | Element and state | Theme | Measured | Need | Token to change |
|---|---|---|---|---|---|
| astro_plan-gio17 | Primary button text, hover | dark | `#ffffff` on `#2d79d3` = 4.39 | 4.5 | hover fill `color-mix(in oklch, var(--primary), white 8%)` in `components/ui/button.tsx`, or dark `--primary` |
| astro_plan-jtxf8 | Settings nav current row fill against the page | dark | `#1762b6` on `#1a1c1f` = 2.81 | 3 | dark `--selected` (`oklch(0.5 0.15 255)`) in `src/themes.css` |
| astro_plan-ztwu4 | DataTable current row (`aria-current=true`) bar and fill | dark | bar `#106dce` on `#36393d` = 2.27; fill on table = 1.47 | 3 | bar colour `var(--primary)` in `components/ui/table.tsx`; use `var(--ring)` in dark (4.72) |
| astro_plan-wxb4t | Unselected segmented tab label | light | `#6e7072` on `#eef0f3` = 4.34 | 4.5 | `text-foreground/60` in `components/ui/tabs.tsx` |
| astro_plan-tjvkf | Selected segmented tab indicator | light | fill `#fbfcfd` on `#eef0f3` = 1.11, no border | 3 | add the dark rule's `border-input` to light, or a 2px `--primary` bar |

The text sweep found no other text below 4.5:1 in either theme. Every focus ring measured 3:1 or more against what is next to it.

Bead ids use the store prefix `astro_plan-`. `bd create --parent astro-plan-ocyuc` refuses the `astro-plan-` form (prefix mismatch), so each bead links its parent with a `parent-child` dependency.

## Method

1. Start Vite from `apps/desktop-ui` on 127.0.0.1:5191. An init script (`evidence/2026-12-09-j40-s3/scripts/mock.js`) stubs `window.__TAURI_INTERNALS__.invoke` with fixture data for the commands each page calls.
2. Open each page at 1280 x 900 in `platevault-dark` and `platevault-light`, with transitions turned off. The window's minimum width is 1280, so narrower widths render the same layout.
3. For each element class, measure one visible element per distinct class list (`evidence/2026-12-09-j40-s3/scripts/audit.mjs`). Disabled controls are measured and marked exempt, because 1.4.3 and 1.4.11 exclude inactive controls.
4. Per state: default; hover with `locator.hover()`; focus through a keyboard `focus()` while `:focus-visible` matches.
5. Compute colours from the rendered computed style (`evidence/2026-12-09-j40-s3/scripts/measure.js`). Semi-transparent layers are composited over every ancestor background up to the body. Text is measured against the composited background behind it. A ring, outline or border is measured against the colour outside it, and against the element's own fill ("vs inner").
6. Sweep every visible text node on each page, grouped by colour pair, and report the lowest pair.
7. Run `p7.mjs` and `p8.mjs` for states the generic pass cannot see:
   - the current-row bar and the pressed toggle bar
   - segmented tabs
   - the checked checkbox and radio
   - the primary button on hover
8. Run `p9.mjs` for icon colour pairs and `p11.mjs` for the J40 S3 themes.

Thresholds: 4.5:1 for text below 18.66 px bold or 24 px; 3:1 for large text, icons, focus rings, control boundaries and state indicators.

### When a low fill is not a failure

1.4.11 asks for 3:1 for what a user needs to identify a control or its state. A row marked "not required" has a low ratio, but a second visual cue on the same element passes:

- Buttons, badges, pills, chips and count badges are identified by their text, so the fill or border needs no contrast.
- A hover tint is never the only cue: the focus ring and the pointer also show where the pointer is.
- A selected table row shows its checked checkbox (3.08 dark, 4.84 light).
- A pressed toggle shows a 2px bar (6.27 dark, 4.57 light).
- Line-variant tabs show a 2px `--foreground` bar under the selected tab.
- A checked radio in the theme picker also turns its option's border to `--ring` (6.95 dark, 4.79 light). The radio fill alone is 2.90 in dark on the option's tint.
- A later stage pip is outline only, and its outline passes. PR #1977 recorded the same pip and goal-bar values on Home.

## State coverage

Count of measured rows per state class:

| State class | Dark | Light |
|---|---|---|
| Text | 108 | 106 |
| Icons | 4 | 4 |
| Default | 126 | 124 |
| Hover | 49 | 49 |
| Focus ring | 26 | 26 |
| Disabled (exempt) | 18 | 17 |
| Current or selected row | 7 | 7 |
| Chips | 22 | 22 |
| Badges | 27 | 27 |
| Pips | 6 | 6 |
| Links | 11 | 11 |
| Status colours | 14 | 14 |

## Text sweep

| Page | Theme | Text elements | Colour pairs | Lowest pair | Ratio | Below 4.5:1 |
|---|---|---|---|---|---|---|
| Sessions | dark | 63 | 17 | `#ffffff` on `#106dce` ("Skip to main content") | 5.12 | none |
| Settings > Locations | dark | 80 | 20 | `#ffffff` on `#106dce` ("Skip to main content") | 5.12 | none |
| Settings > Appearance | dark | 54 | 15 | `#ffffff` on `#106dce` ("Skip to main content") | 5.12 | none |
| Home | dark | 51 | 17 | `#ffffff` on `#106dce` ("Skip to main content") | 5.12 | none |
| Design system | dark | 3007 | 84 | `#0078a8` on `#f8f8f8` ("© OpenStreetMap cont") | 4.66 | none |
| Sessions | light | 63 | 13 | `#5b5e61` on `#e8eaec` ("Locations:") | 5.41 | none |
| Settings > Locations | light | 80 | 16 | `#834d00` on `#dcd5ca` ("5 need attention") | 4.75 | none |
| Settings > Appearance | light | 49 | 11 | `#834d00` on `#dcd5ca` ("5 need attention") | 4.75 | none |
| Home | light | 51 | 14 | `#834d00` on `#dcd5ca` ("5 need attention") | 4.75 | none |
| Design system | light | 3002 | 74 | `#6e7072` on `#eef0f3` ("Targets") | 4.34 | `#6e7072` on `#eef0f3` 4.34 ("Targets") |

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

Raw measurements: `evidence/2026-12-09-j40-s3/rows.json` (main pass), `extra.json`, `current.json`, `icons.json`, `j40.json`. The scripts in `evidence/2026-12-09-j40-s3/scripts/` re-run the probe against a dev server on port 5191.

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

Rows are deduplicated by page, element, state, theme and colour pair. "Measured" names what was measured: text, fill, border, ring, bar or icon.

| Page | Element | State | Theme | Measured | fg | bg | Ratio | Need | Result |
|---|---|---|---|---|---|---|---|---|---|
| Design system | Alert `[data-slot=alert]` "Indexing only reads fi" | default | dark | text | `#eaebed` | `#202225` | 13.37 | 4.5:1 | pass |
| Design system | Alert `[data-slot=alert]` "Indexing only reads fi" | default | light | text | `#191b1d` | `#f5f7f9` | 16.08 | 4.5:1 | pass |
| Design system | Alert `[data-slot=alert]` "Offline: Cold-1 is not" | default | dark | text | `#eaebed` | `#292722` | 12.5 | 4.5:1 | pass |
| Design system | Alert `[data-slot=alert]` "Offline: Cold-1 is not" | default | dark | border | `#5b4b2d` | `#1a1c1f` | 2.03 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | Alert `[data-slot=alert]` "Offline: Cold-1 is not" | default | light | text | `#191b1d` | `#f2efeb` | 15.1 | 4.5:1 | pass |
| Design system | Alert `[data-slot=alert]` "Offline: Cold-1 is not" | default | light | border | `#d6c7b1` | `#fbfcfd` | 1.62 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | Alert `[data-slot=alert]` "OfflineAstro-T7 is off" | default | dark | text | `#ff8880` | `#202225` | 6.9 | 4.5:1 | pass |
| Design system | Alert `[data-slot=alert]` "OfflineAstro-T7 is off" | default | light | text | `#ad0512` | `#f5f7f9` | 6.97 | 4.5:1 | pass |
| Design system | Alert `[data-slot=alert]` "Read-only source" | default | dark | text | `#eaebed` | `#212326` | 13.2 | 4.5:1 | pass |
| Design system | Alert `[data-slot=alert]` "Read-only source" | default | dark | border | `#2f3033` | `#1a1c1f` | 1.3 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | Alert `[data-slot=alert]` "Read-only source" | default | light | text | `#191b1d` | `#f3f4f5` | 15.7 | 4.5:1 | pass |
| Design system | Alert `[data-slot=alert]` "Read-only source" | default | light | border | `#dfe0e1` | `#fbfcfd` | 1.28 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | Badge `[data-slot=badge]` "Offline" | default | dark | text | `#f3b94c` | `#1a1c1f` | 9.64 | 4.5:1 | pass |
| Design system | Badge `[data-slot=badge]` "Offline" | default | light | text | `#834d00` | `#fbfcfd` | 6.75 | 4.5:1 | pass |
| Design system | Badge `[data-slot=badge]` "Online" | default | dark | text | `#5ccb89` | `#1a1c1f` | 8.42 | 4.5:1 | pass |
| Design system | Badge `[data-slot=badge]` "Online" | default | dark | fill | `#1a1c1f` | `#1a1c1f` | 1 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | Badge `[data-slot=badge]` "Online" | default | light | text | `#016739` | `#fbfcfd` | 6.81 | 4.5:1 | pass |
| Design system | Badge `[data-slot=badge]` "Online" | default | light | fill | `#fbfcfd` | `#fbfcfd` | 1 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | Badge `[data-slot=badge]` "Provisional" | default | dark | text | `#eaebed` | `#1a1c1f` | 14.31 | 4.5:1 | pass |
| Design system | Badge `[data-slot=badge]` "Provisional" | default | light | text | `#191b1d` | `#fbfcfd` | 16.81 | 4.5:1 | pass |
| Design system | Badge `[data-slot=badge]` "Retired" | default | dark | text | `#a8abaf` | `#1a1c1f` | 7.41 | 4.5:1 | pass |
| Design system | Badge `[data-slot=badge]` "Retired" | default | light | text | `#5b5e61` | `#fbfcfd` | 6.35 | 4.5:1 | pass |
| Design system | Badge `[data-slot=badge]` "Unreadable" | default | dark | text | `#ff8880` | `#1a1c1f` | 7.39 | 4.5:1 | pass |
| Design system | Badge `[data-slot=badge]` "Unreadable" | default | light | text | `#ad0512` | `#fbfcfd` | 7.28 | 4.5:1 | pass |
| Design system | Badge `[data-slot=badge]` "default" | default | dark | text | `#ffffff` | `#106dce` | 5.12 | 4.5:1 | pass |
| Design system | Badge `[data-slot=badge]` "default" | default | dark | fill | `#106dce` | `#1a1c1f` | 3.33 | 3:1 | pass |
| Design system | Badge `[data-slot=badge]` "default" | default | light | text | `#ffffff` | `#0267c7` | 5.57 | 4.5:1 | pass |
| Design system | Badge `[data-slot=badge]` "default" | default | light | fill | `#0267c7` | `#fbfcfd` | 5.43 | 3:1 | pass |
| Design system | Badge `[data-slot=badge]` "destructive" | default | dark | text | `#ff8880` | `#362a2b` | 5.99 | 4.5:1 | pass |
| Design system | Badge `[data-slot=badge]` "destructive" | default | dark | fill | `#362a2b` | `#1a1c1f` | 1.23 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | Badge `[data-slot=badge]` "destructive" | default | light | text | `#ad0512` | `#f2dee0` | 5.81 | 4.5:1 | pass |
| Design system | Badge `[data-slot=badge]` "destructive" | default | light | fill | `#f2dee0` | `#fbfcfd` | 1.25 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | Badge `[data-slot=badge]` "link" | default | dark | text | `#73b6fa` | `#1a1c1f` | 7.97 | 4.5:1 | pass |
| Design system | Badge `[data-slot=badge]` "link" | default | light | text | `#0859ac` | `#fbfcfd` | 6.74 | 4.5:1 | pass |
| Design system | Badge `[data-slot=badge]` "outline" | default | dark | border | `#2f3033` | `#1a1c1f` | 1.3 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | Badge `[data-slot=badge]` "outline" | default | light | border | `#dfe0e1` | `#fbfcfd` | 1.28 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | Badge `[data-slot=badge]` "secondary" | default | dark | text | `#eaebed` | `#292b2e` | 11.9 | 4.5:1 | pass |
| Design system | Badge `[data-slot=badge]` "secondary" | default | dark | fill | `#292b2e` | `#1a1c1f` | 1.2 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | Badge `[data-slot=badge]` "secondary" | default | light | text | `#191b1d` | `#ebedef` | 14.72 | 4.5:1 | pass |
| Design system | Badge `[data-slot=badge]` "secondary" | default | light | fill | `#ebedef` | `#fbfcfd` | 1.14 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | Button `[data-slot=button]` "Create Project" | default | dark | text | `#ffffff` | `#106dce` | 5.12 | 4.5:1 | pass |
| Design system | Button `[data-slot=button]` "Create Project" | default | dark | fill | `#106dce` | `#1a1c1f` | 3.33 | 3:1 | pass |
| Design system | Button `[data-slot=button]` "Create Project" | default | dark | text | `#eaebed` | `#1a1c1f` | 14.31 | 4.5:1 | pass |
| Design system | Button `[data-slot=button]` "Create Project" | default | dark | fill | `#1a1c1f` | `#1a1c1f` | 1 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | Button `[data-slot=button]` "Create Project" | default | dark | text | `#ffafa8` | `#483133` | 6.76 | 4.5:1 | pass |
| Design system | Button `[data-slot=button]` "Create Project" | default | dark | fill | `#483133` | `#1a1c1f` | 1.44 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | Button `[data-slot=button]` "Create Project" | default | dark | text | `#73b6fa` | `#1a1c1f` | 7.97 | 4.5:1 | pass |
| Design system | Button `[data-slot=button]` "Create Project" | default | light | text | `#ffffff` | `#0267c7` | 5.57 | 4.5:1 | pass |
| Design system | Button `[data-slot=button]` "Create Project" | default | light | fill | `#0267c7` | `#fbfcfd` | 5.43 | 3:1 | pass |
| Design system | Button `[data-slot=button]` "Create Project" | default | light | text | `#8c010b` | `#f3e3e5` | 8 | 4.5:1 | pass |
| Design system | Button `[data-slot=button]` "Create Project" | default | light | fill | `#f3e3e5` | `#fbfcfd` | 1.2 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | Button `[data-slot=button]` "Create Project" | default | light | text | `#0859ac` | `#fbfcfd` | 6.74 | 4.5:1 | pass |
| Design system | Button `[data-slot=button]` "Create Project" | disabled | dark | text | `#818284` | `#16406e` | 2.73 | exempt | exempt: inactive control |
| Design system | Button `[data-slot=button]` "Create Project" | disabled | dark | text | `#78797c` | `#212326` | 3.61 | exempt | exempt: inactive control |
| Design system | Button `[data-slot=button]` "Create Project" | disabled | dark | border | `#313336` | `#1a1c1f` | 1.35 | exempt | exempt: inactive control |
| Design system | Button `[data-slot=button]` "Create Project" | disabled | dark | text | `#78797c` | `#1a1c1f` | 3.92 | exempt | exempt: inactive control |
| Design system | Button `[data-slot=button]` "Create Project" | disabled | dark | text | `#815e5d` | `#2f2628` | 2.6 | exempt | exempt: inactive control |
| Design system | Button `[data-slot=button]` "Create Project" | disabled | dark | text | `#426182` | `#1a1c1f` | 2.66 | exempt | exempt: inactive control |
| Design system | Button `[data-slot=button]` "Create Project" | disabled | light | text | `#fdfdfe` | `#8bb9e5` | 2.04 | exempt | exempt: inactive control |
| Design system | Button `[data-slot=button]` "Create Project" | disabled | light | text | `#959798` | `#fbfcfd` | 2.86 | exempt | exempt: inactive control |
| Design system | Button `[data-slot=button]` "Create Project" | disabled | light | border | `#c3c5c6` | `#fbfcfd` | 1.69 | exempt | exempt: inactive control |
| Design system | Button `[data-slot=button]` "Create Project" | disabled | light | text | `#c98b90` | `#f8f1f2` | 2.48 | exempt | exempt: inactive control |
| Design system | Button `[data-slot=button]` "Create Project" | disabled | light | text | `#8eb3d9` | `#fbfcfd` | 2.14 | exempt | exempt: inactive control |
| Design system | Button `[data-slot=button]` "Create Project" | hover | dark | text | `#ffffff` | `#2d79d3` | 4.39 | 4.5:1 | **fail**, astro_plan-gio17 |
| Design system | Button `[data-slot=button]` "Create Project" | hover | dark | fill | `#2d79d3` | `#1a1c1f` | 3.89 | 3:1 | pass |
| Design system | Button `[data-slot=button]` "Create Project" | hover | dark | text | `#eaebed` | `#292b2e` | 11.89 | 4.5:1 | pass |
| Design system | Button `[data-slot=button]` "Create Project" | hover | dark | fill | `#292b2e` | `#1a1c1f` | 1.2 | 3:1 | not required: hover tint; hover is never the only cue |
| Design system | Button `[data-slot=button]` "Create Project" | hover | dark | text | `#ffafa8` | `#5f3d3d` | 5.4 | 4.5:1 | pass |
| Design system | Button `[data-slot=button]` "Create Project" | hover | dark | fill | `#5f3d3d` | `#1a1c1f` | 1.8 | 3:1 | not required: hover tint; hover is never the only cue |
| Design system | Button `[data-slot=button]` "Create Project" | hover | dark | text | `#73b6fa` | `#1a1c1f` | 7.97 | 4.5:1 | pass |
| Design system | Button `[data-slot=button]` "Create Project" | hover | dark | fill | `#1a1c1f` | `#1a1c1f` | 1 | 3:1 | not required: hover tint; hover is never the only cue |
| Design system | Button `[data-slot=button]` "Create Project" | hover | light | text | `#ffffff` | `#2774cd` | 4.7 | 4.5:1 | pass |
| Design system | Button `[data-slot=button]` "Create Project" | hover | light | fill | `#2774cd` | `#fbfcfd` | 4.58 | 3:1 | pass |
| Design system | Button `[data-slot=button]` "Create Project" | hover | light | text | `#191b1d` | `#ebeced` | 14.63 | 4.5:1 | pass |
| Design system | Button `[data-slot=button]` "Create Project" | hover | light | fill | `#ebeced` | `#fbfcfd` | 1.15 | 3:1 | not required: hover tint; hover is never the only cue |
| Design system | Button `[data-slot=button]` "Create Project" | hover | light | text | `#8c010b` | `#f0d7da` | 7.28 | 4.5:1 | pass |
| Design system | Button `[data-slot=button]` "Create Project" | hover | light | fill | `#f0d7da` | `#fbfcfd` | 1.32 | 3:1 | not required: hover tint; hover is never the only cue |
| Design system | Button `[data-slot=button]` "Create Project" | hover | light | text | `#0859ac` | `#fbfcfd` | 6.74 | 4.5:1 | pass |
| Design system | Button `[data-slot=button]` "Create Project" | hover | light | fill | `#fbfcfd` | `#fbfcfd` | 1 | 3:1 | not required: hover tint; hover is never the only cue |
| Design system | Button `[data-slot=button]` "Loading state" | default | dark | text | `#eaebed` | `#2a2c2f` | 11.73 | 4.5:1 | pass |
| Design system | Button `[data-slot=button]` "Loading state" | default | dark | fill | `#2a2c2f` | `#1a1c1f` | 1.22 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | Button `[data-slot=button]` "Loading state" | default | light | text | `#191b1d` | `#fbfcfd` | 16.81 | 4.5:1 | pass |
| Design system | Button `[data-slot=button]` "Loading state" | default | light | fill | `#fbfcfd` | `#fbfcfd` | 1 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | Button `[data-slot=button]` "Loading state" | focus | dark | ring | `#60aaf3` | `#1a1c1f` | 6.95 | 3:1 | pass |
| Design system | Button `[data-slot=button]` "Loading state" | focus | light | ring | `#1570d1` | `#fbfcfd` | 4.79 | 3:1 | pass |
| Design system | Button `[data-slot=button]` "Loading state" | hover | dark | text | `#eaebed` | `#36383a` | 9.92 | 4.5:1 | pass |
| Design system | Button `[data-slot=button]` "Loading state" | hover | dark | fill | `#36383a` | `#1a1c1f` | 1.44 | 3:1 | not required: hover tint; hover is never the only cue |
| Design system | Button `[data-slot=button]` "Loading state" | hover | light | text | `#191b1d` | `#eef0f3` | 15.13 | 4.5:1 | pass |
| Design system | Button `[data-slot=button]` "Loading state" | hover | light | fill | `#eef0f3` | `#fbfcfd` | 1.11 | 3:1 | not required: hover tint; hover is never the only cue |
| Design system | Button `[data-slot=button]` default variant text | hover | dark | text | `#ffffff` | `#2d79d3` | 4.39 | 4.5:1 | **fail**, astro_plan-gio17 |
| Design system | Button `[data-slot=button]` default variant text | hover | light | text | `#ffffff` | `#2774cd` | 4.7 | 4.5:1 | pass |
| Design system | Calendar night `a[data-night]` "Wednesday 14 October: " | default | dark | text | `#eaebed` | `#1a1c1f` | 14.31 | 4.5:1 | pass |
| Design system | Calendar night `a[data-night]` "Wednesday 14 October: " | default | light | text | `#191b1d` | `#fbfcfd` | 16.81 | 4.5:1 | pass |
| Design system | Calendar night `a[data-night]` "Wednesday 14 October: " | focus | dark | ring | `#60aaf3` | `#1a1c1f` | 6.95 | 3:1 | pass |
| Design system | Calendar night `a[data-night]` "Wednesday 14 October: " | focus | light | ring | `#1570d1` | `#fbfcfd` | 4.79 | 3:1 | pass |
| Design system | Calendar night `a[data-night]` "Wednesday 14 October: " | hover | dark | fill | `#232528` | `#1a1c1f` | 1.11 | 3:1 | not required: hover tint; hover is never the only cue |
| Design system | Calendar night `a[data-night]` "Wednesday 14 October: " | hover | light | fill | `#eef0f3` | `#fbfcfd` | 1.11 | 3:1 | not required: hover tint; hover is never the only cue |
| Design system | Checkbox `[data-slot=checkbox][data-checked]` fill | selected | dark | fill | `#106dce` | `#212326` | 3.08 | 3:1 | pass |
| Design system | Checkbox `[data-slot=checkbox][data-checked]` fill | selected | light | fill | `#0267c7` | `#edeff1` | 4.84 | 3:1 | pass |
| Design system | Checkbox `[data-slot=checkbox]` | disabled | dark | text | `#eaebed` | `#3a3b40` | 9.33 | exempt | exempt: inactive control |
| Design system | Checkbox `[data-slot=checkbox]` | disabled | dark | border | `#84868a` | `#1a1c1f` | 4.68 | exempt | exempt: inactive control |
| Design system | Checkbox `[data-slot=checkbox]` | disabled | light | text | `#191b1d` | `#fbfcfd` | 16.81 | exempt | exempt: inactive control |
| Design system | Checkbox `[data-slot=checkbox]` | disabled | light | border | `#7f8083` | `#fbfcfd` | 3.84 | exempt | exempt: inactive control |
| Design system | Checkbox `[data-slot=checkbox]` "Select all 6 shown" | default | dark | border | `#84868a` | `#212326` | 4.32 | 3:1 | pass |
| Design system | Checkbox `[data-slot=checkbox]` "Select all 6 shown" | default | dark | fill | `#3f4044` | `#212326` | 1.53 | 3:1 | not required: the checkbox border carries the boundary (border row passes) |
| Design system | Checkbox `[data-slot=checkbox]` "Select all 6 shown" | default | light | border | `#7f8083` | `#edeff1` | 3.43 | 3:1 | pass |
| Design system | Checkbox `[data-slot=checkbox]` "Select all 6 shown" | default | light | fill | `#edeff1` | `#edeff1` | 1 | 3:1 | not required: the checkbox border carries the boundary (border row passes) |
| Design system | Checkbox `[data-slot=checkbox]` "Select all 6 shown" | focus | dark | ring | `#60aaf3` | `#212326` | 6.41 | 3:1 | pass |
| Design system | Checkbox `[data-slot=checkbox]` "Select all 6 shown" | focus | light | ring | `#1570d1` | `#edeff1` | 4.27 | 3:1 | pass |
| Design system | Checkbox `[data-slot=checkbox]` "Select all 6 shown" | hover | dark | border | `#84868a` | `#212326` | 4.32 | 3:1 | pass |
| Design system | Checkbox `[data-slot=checkbox]` "Select all 6 shown" | hover | light | border | `#7f8083` | `#edeff1` | 3.43 | 3:1 | pass |
| Design system | Checkbox check mark  | selected | dark | icon | `#ffffff` | `#106dce` | 5.12 | 3:1 | pass |
| Design system | Checkbox check mark  | selected | light | icon | `#ffffff` | `#0267c7` | 5.57 | 3:1 | pass |
| Design system | Chip remove `[data-chip-remove]` "Remove filter Channel:" | default | dark | text | `#eaebed` | `#292b2e` | 11.9 | 4.5:1 | pass |
| Design system | Chip remove `[data-chip-remove]` "Remove filter Channel:" | default | light | text | `#191b1d` | `#ebedef` | 14.72 | 4.5:1 | pass |
| Design system | Chip remove `[data-chip-remove]` "Remove filter Channel:" | focus | dark | ring | `#60aaf3` | `#292b2e` | 5.77 | 3:1 | pass |
| Design system | Chip remove `[data-chip-remove]` "Remove filter Channel:" | focus | light | ring | `#1570d1` | `#ebedef` | 4.19 | 3:1 | pass |
| Design system | Chip remove `[data-chip-remove]` "Remove filter Channel:" | hover | dark | text | `#eaebed` | `#37393c` | 9.71 | 4.5:1 | pass |
| Design system | Chip remove `[data-chip-remove]` "Remove filter Channel:" | hover | dark | fill | `#37393c` | `#292b2e` | 1.23 | 3:1 | not required: hover tint; hover is never the only cue |
| Design system | Chip remove `[data-chip-remove]` "Remove filter Channel:" | hover | light | text | `#191b1d` | `#dcdee0` | 12.84 | 4.5:1 | pass |
| Design system | Chip remove `[data-chip-remove]` "Remove filter Channel:" | hover | light | fill | `#dcdee0` | `#ebedef` | 1.15 | 3:1 | not required: hover tint; hover is never the only cue |
| Design system | Count badge `[data-count-badge]` "3" | default | dark | text | `#eaebed` | `#2f3134` | 10.92 | 4.5:1 | pass |
| Design system | Count badge `[data-count-badge]` "3" | default | dark | fill | `#2f3134` | `#1a1c1f` | 1.31 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | Count badge `[data-count-badge]` "3" | default | dark | text | `#a8abaf` | `#2f3134` | 5.65 | 4.5:1 | pass |
| Design system | Count badge `[data-count-badge]` "3" | default | dark | text | `#73b6fa` | `#283442` | 5.88 | 4.5:1 | pass |
| Design system | Count badge `[data-count-badge]` "3" | default | dark | fill | `#283442` | `#1a1c1f` | 1.36 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | Count badge `[data-count-badge]` "3" | default | dark | text | `#5ccb89` | `#253830` | 6.11 | 4.5:1 | pass |
| Design system | Count badge `[data-count-badge]` "3" | default | dark | fill | `#253830` | `#1a1c1f` | 1.38 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | Count badge `[data-count-badge]` "3" | default | dark | text | `#f3b94c` | `#3d3626` | 6.79 | 4.5:1 | pass |
| Design system | Count badge `[data-count-badge]` "3" | default | dark | fill | `#3d3626` | `#1a1c1f` | 1.42 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | Count badge `[data-count-badge]` "3" | default | dark | text | `#ff8880` | `#3f2e2f` | 5.56 | 4.5:1 | pass |
| Design system | Count badge `[data-count-badge]` "3" | default | dark | fill | `#3f2e2f` | `#1a1c1f` | 1.33 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | Count badge `[data-count-badge]` "3" | default | light | text | `#191b1d` | `#e4e5e6` | 13.73 | 4.5:1 | pass |
| Design system | Count badge `[data-count-badge]` "3" | default | light | fill | `#e4e5e6` | `#fbfcfd` | 1.22 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | Count badge `[data-count-badge]` "3" | default | light | text | `#5b5e61` | `#e4e5e6` | 5.19 | 4.5:1 | pass |
| Design system | Count badge `[data-count-badge]` "3" | default | light | text | `#0558ab` | `#d4e1ef` | 5.3 | 4.5:1 | pass |
| Design system | Count badge `[data-count-badge]` "3" | default | light | fill | `#d4e1ef` | `#fbfcfd` | 1.29 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | Count badge `[data-count-badge]` "3" | default | light | text | `#016739` | `#d3e5dd` | 5.32 | 4.5:1 | pass |
| Design system | Count badge `[data-count-badge]` "3" | default | light | fill | `#d3e5dd` | `#fbfcfd` | 1.28 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | Count badge `[data-count-badge]` "3" | default | light | text | `#834d00` | `#e8e0d4` | 5.28 | 4.5:1 | pass |
| Design system | Count badge `[data-count-badge]` "3" | default | light | fill | `#e8e0d4` | `#fbfcfd` | 1.28 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | Count badge `[data-count-badge]` "3" | default | light | text | `#ad0512` | `#efd4d7` | 5.38 | 4.5:1 | pass |
| Design system | Count badge `[data-count-badge]` "3" | default | light | fill | `#efd4d7` | `#fbfcfd` | 1.35 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | DataTable row `[data-slot=table-row][aria-current=true]` bar | current | dark | bar | `#106dce` | `#36393d` | 2.27 | 3:1 | **fail**, astro_plan-ztwu4 |
| Design system | DataTable row `[data-slot=table-row][aria-current=true]` bar | current | light | bar | `#0267c7` | `#e0e3e7` | 4.33 | 3:1 | pass |
| Design system | DataTable row `[data-slot=table-row][aria-current=true]` fill | current | dark | fill | `#36393d` | `#1a1c1f` | 1.47 | 3:1 | **fail**, astro_plan-ztwu4 |
| Design system | DataTable row `[data-slot=table-row][aria-current=true]` fill | current | light | fill | `#e0e3e7` | `#fbfcfd` | 1.25 | 3:1 | not required: light: the bar passes |
| Design system | Goal bar segment `[data-goal-bar] [data-segment]` | default | dark | fill | `#73b6fa` | `#232528` | 7.17 | 3:1 | pass |
| Design system | Goal bar segment `[data-goal-bar] [data-segment]` | default | dark | fill | `#f3b94c` | `#232528` | 8.67 | 3:1 | pass |
| Design system | Goal bar segment `[data-goal-bar] [data-segment]` | default | light | fill | `#0558ab` | `#eef0f3` | 6.15 | 3:1 | pass |
| Design system | Goal bar segment `[data-goal-bar] [data-segment]` | default | light | fill | `#834d00` | `#eef0f3` | 6.08 | 3:1 | pass |
| Design system | Input `[data-slot=input]` | disabled | dark | text | `#828486` | `#1a1c1f` | 4.53 | exempt | exempt: inactive control |
| Design system | Input `[data-slot=input]` | disabled | dark | border | `#84868a` | `#1a1c1f` | 4.68 | exempt | exempt: inactive control |
| Design system | Input `[data-slot=input]` | disabled | light | text | `#8a8c8d` | `#fbfcfd` | 3.3 | exempt | exempt: inactive control |
| Design system | Input `[data-slot=input]` | disabled | light | border | `#7f8083` | `#fbfcfd` | 3.84 | exempt | exempt: inactive control |
| Design system | Input `[data-slot=input]` "Filter sessions" | default | dark | text | `#eaebed` | `#1a1c1f` | 14.31 | 4.5:1 | pass |
| Design system | Input `[data-slot=input]` "Filter sessions" | default | dark | border | `#84868a` | `#1a1c1f` | 4.68 | 3:1 | pass |
| Design system | Input `[data-slot=input]` "Filter sessions" | default | light | text | `#191b1d` | `#fbfcfd` | 16.81 | 4.5:1 | pass |
| Design system | Input `[data-slot=input]` "Filter sessions" | default | light | border | `#7f8083` | `#fbfcfd` | 3.84 | 3:1 | pass |
| Design system | Input `[data-slot=input]` "Filter sessions" | focus | dark | ring | `#60aaf3` | `#1a1c1f` | 6.95 | 3:1 | pass |
| Design system | Input `[data-slot=input]` "Filter sessions" | focus | light | ring | `#1570d1` | `#fbfcfd` | 4.79 | 3:1 | pass |
| Design system | Input `[data-slot=input]` "Filter sessions" | hover | dark | border | `#84868a` | `#1a1c1f` | 4.68 | 3:1 | pass |
| Design system | Input `[data-slot=input]` "Filter sessions" | hover | light | border | `#7f8083` | `#fbfcfd` | 3.84 | 3:1 | pass |
| Design system | Kbd `[data-slot=kbd]` "Ctrl K" | default | dark | text | `#a8abaf` | `#232528` | 6.66 | 4.5:1 | pass |
| Design system | Kbd `[data-slot=kbd]` "Ctrl K" | default | dark | fill | `#232528` | `#333639` | 1.27 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | Kbd `[data-slot=kbd]` "Ctrl K" | default | light | text | `#5b5e61` | `#eef0f3` | 5.71 | 4.5:1 | pass |
| Design system | Kbd `[data-slot=kbd]` "Ctrl K" | default | light | fill | `#eef0f3` | `#fbfcfd` | 1.11 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | Link `main a[data-slot]` "Home" | default | dark | text | `#ffffff` | `#106dce` | 5.12 | 4.5:1 | pass |
| Design system | Link `main a[data-slot]` "Home" | default | light | text | `#ffffff` | `#0267c7` | 5.57 | 4.5:1 | pass |
| Design system | Link `main a[data-slot]` "Home" | focus | dark | ring | `#ffffff` | `#1f2225` | 15.98 | 3:1 | pass |
| Design system | Link `main a[data-slot]` "Home" | focus | light | ring | `#ffffff` | `#edeff1` | 1.15 | 3:1 | pass (ring drawn inside the current row; adjacent colour is the fill (vs inner)) |
| Design system | Link `main a[data-slot]` "Home" | hover | dark | text | `#ffffff` | `#106dce` | 5.12 | 4.5:1 | pass |
| Design system | Link `main a[data-slot]` "Home" | hover | light | text | `#ffffff` | `#0267c7` | 5.57 | 4.5:1 | pass |
| Design system | Link `main a[data-slot]` "Open master: masterDar" | default | dark | text | `#a8abaf` | `#1a1c1f` | 7.41 | 4.5:1 | pass |
| Design system | Link `main a[data-slot]` "Open master: masterDar" | default | light | text | `#5b5e61` | `#fbfcfd` | 6.35 | 4.5:1 | pass |
| Design system | Link `main a[data-slot]` "Open master: masterDar" | hover | dark | text | `#eaebed` | `#292b2e` | 11.89 | 4.5:1 | pass |
| Design system | Link `main a[data-slot]` "Open master: masterDar" | hover | light | text | `#191b1d` | `#ebeced` | 14.63 | 4.5:1 | pass |
| Design system | Link `main a[data-slot]` "Orion 2026" | default | dark | text | `#73b6fa` | `#1a1c1f` | 7.97 | 4.5:1 | pass |
| Design system | Link `main a[data-slot]` "Orion 2026" | default | light | text | `#0859ac` | `#fbfcfd` | 6.74 | 4.5:1 | pass |
| Design system | Link `main a[data-slot]` "Orion 2026" | focus | dark | ring | `#60aaf3` | `#1a1c1f` | 6.95 | 3:1 | pass |
| Design system | Link `main a[data-slot]` "Orion 2026" | focus | light | ring | `#1570d1` | `#fbfcfd` | 4.79 | 3:1 | pass |
| Design system | Link `main a[data-slot]` "Orion 2026" | hover | dark | text | `#73b6fa` | `#1a1c1f` | 7.97 | 4.5:1 | pass |
| Design system | Link `main a[data-slot]` "Orion 2026" | hover | light | text | `#0859ac` | `#fbfcfd` | 6.74 | 4.5:1 | pass |
| Design system | Link `main a[data-slot]` "Projects, 1 blocked" | default | dark | text | `#e3e5e6` | `#1f2225` | 12.65 | 4.5:1 | pass |
| Design system | Link `main a[data-slot]` "Projects, 1 blocked" | default | light | text | `#191b1d` | `#edeff1` | 14.98 | 4.5:1 | pass |
| Design system | Link `main a[data-slot]` "Projects, 1 blocked" | focus | dark | ring | `#60aaf3` | `#1f2225` | 6.5 | 3:1 | pass |
| Design system | Link `main a[data-slot]` "Projects, 1 blocked" | focus | light | ring | `#1570d1` | `#edeff1` | 4.27 | 3:1 | pass |
| Design system | Link `main a[data-slot]` "Projects, 1 blocked" | hover | dark | text | `#e3e5e6` | `#333638` | 9.67 | 4.5:1 | pass |
| Design system | Link `main a[data-slot]` "Projects, 1 blocked" | hover | light | text | `#191b1d` | `#d8dadb` | 12.28 | 4.5:1 | pass |
| Design system | Pill / chip `[data-pill]` "Projects" | default | dark | text | `#eaebed` | `#232528` | 12.88 | 4.5:1 | pass |
| Design system | Pill / chip `[data-pill]` "Projects" | default | dark | fill | `#232528` | `#1a1c1f` | 1.11 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | Pill / chip `[data-pill]` "Projects" | default | dark | text | `#a8abaf` | `#232528` | 6.66 | 4.5:1 | pass |
| Design system | Pill / chip `[data-pill]` "Projects" | default | dark | text | `#73b6fa` | `#252f39` | 6.37 | 4.5:1 | pass |
| Design system | Pill / chip `[data-pill]` "Projects" | default | dark | fill | `#252f39` | `#1a1c1f` | 1.25 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | Pill / chip `[data-pill]` "Projects" | default | dark | text | `#5ccb89` | `#22322c` | 6.67 | 4.5:1 | pass |
| Design system | Pill / chip `[data-pill]` "Projects" | default | dark | fill | `#22322c` | `#1a1c1f` | 1.26 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | Pill / chip `[data-pill]` "Projects" | default | dark | text | `#f3b94c` | `#352f24` | 7.52 | 4.5:1 | pass |
| Design system | Pill / chip `[data-pill]` "Projects" | default | dark | fill | `#352f24` | `#1a1c1f` | 1.28 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | Pill / chip `[data-pill]` "Projects" | default | dark | text | `#ff8880` | `#362a2b` | 5.99 | 4.5:1 | pass |
| Design system | Pill / chip `[data-pill]` "Projects" | default | dark | fill | `#362a2b` | `#1a1c1f` | 1.23 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | Pill / chip `[data-pill]` "Projects" | default | light | text | `#191b1d` | `#eef0f3` | 15.13 | 4.5:1 | pass |
| Design system | Pill / chip `[data-pill]` "Projects" | default | light | fill | `#eef0f3` | `#fbfcfd` | 1.11 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | Pill / chip `[data-pill]` "Projects" | default | light | text | `#5b5e61` | `#eef0f3` | 5.71 | 4.5:1 | pass |
| Design system | Pill / chip `[data-pill]` "Projects" | default | light | text | `#0558ab` | `#dde8f3` | 5.67 | 4.5:1 | pass |
| Design system | Pill / chip `[data-pill]` "Projects" | default | light | fill | `#dde8f3` | `#fbfcfd` | 1.21 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | Pill / chip `[data-pill]` "Projects" | default | light | text | `#016739` | `#dceae5` | 5.67 | 4.5:1 | pass |
| Design system | Pill / chip `[data-pill]` "Projects" | default | light | fill | `#dceae5` | `#fbfcfd` | 1.2 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | Pill / chip `[data-pill]` "Projects" | default | light | text | `#834d00` | `#ede6de` | 5.62 | 4.5:1 | pass |
| Design system | Pill / chip `[data-pill]` "Projects" | default | light | fill | `#ede6de` | `#fbfcfd` | 1.2 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | Pill / chip `[data-pill]` "Projects" | default | light | text | `#ad0512` | `#f2dee0` | 5.81 | 4.5:1 | pass |
| Design system | Pill / chip `[data-pill]` "Projects" | default | light | fill | `#f2dee0` | `#fbfcfd` | 1.25 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Design system | Radio `[data-slot=radio-group-item]` | default | dark | border | `#106dce` | `#26282b` | 2.9 | 3:1 | not required: checked radio also shows the option border in --ring (6.95 dark, 4.79 light) |
| Design system | Radio `[data-slot=radio-group-item]` | default | light | border | `#0267c7` | `#f1f2f4` | 4.97 | 3:1 | pass |
| Design system | Radio `[data-slot=radio-group-item]` | disabled | dark | text | `#ffffff` | `#106dce` | 5.12 | exempt | exempt: inactive control |
| Design system | Radio `[data-slot=radio-group-item]` | disabled | dark | border | `#106dce` | `#1a1c1f` | 3.33 | exempt | exempt: inactive control |
| Design system | Radio `[data-slot=radio-group-item]` | disabled | light | text | `#ffffff` | `#0267c7` | 5.57 | exempt | exempt: inactive control |
| Design system | Radio `[data-slot=radio-group-item]` | disabled | light | border | `#0267c7` | `#fbfcfd` | 5.43 | exempt | exempt: inactive control |
| Design system | Radio `[data-slot=radio-group-item]` | focus | dark | ring | `#60aaf3` | `#26282b` | 6.04 | 3:1 | pass |
| Design system | Radio `[data-slot=radio-group-item]` | focus | light | ring | `#1570d1` | `#f1f2f4` | 4.39 | 3:1 | pass |
| Design system | Segmented tab `[role=tab][aria-selected=false]` label | default | dark | text | `#a8abaf` | `#232528` | 6.66 | 4.5:1 | pass |
| Design system | Segmented tab `[role=tab][aria-selected=false]` label | default | light | text | `#6e7072` | `#eef0f3` | 4.34 | 4.5:1 | **fail**, astro_plan-wxb4t |
| Design system | Segmented tab `[role=tab][aria-selected=true]` border | selected | dark | border | `#84868a` | `#232528` | 4.21 | 3:1 | pass |
| Design system | Segmented tab `[role=tab][aria-selected=true]` fill | selected | dark | fill | `#404246` | `#232528` | 1.52 | 3:1 | not required: dark: the selected segment's border passes (4.21) |
| Design system | Segmented tab `[role=tab][aria-selected=true]` fill | selected | light | fill | `#fbfcfd` | `#eef0f3` | 1.11 | 3:1 | **fail**, astro_plan-tjvkf |
| Design system | Select trigger `[data-slot=select-trigger]` "Choose a location▼" | default | dark | text | `#a8abaf` | `#222427` | 6.75 | 4.5:1 | pass |
| Design system | Select trigger `[data-slot=select-trigger]` "Choose a location▼" | default | dark | border | `#84868a` | `#1a1c1f` | 4.68 | 3:1 | pass |
| Design system | Select trigger `[data-slot=select-trigger]` "Choose a location▼" | default | light | text | `#5b5e61` | `#eeeff0` | 5.67 | 4.5:1 | pass |
| Design system | Select trigger `[data-slot=select-trigger]` "Choose a location▼" | default | light | border | `#7f8083` | `#fbfcfd` | 3.84 | 3:1 | pass |
| Design system | Select trigger `[data-slot=select-trigger]` "Choose a location▼" | focus | dark | ring | `#60aaf3` | `#1a1c1f` | 6.95 | 3:1 | pass |
| Design system | Select trigger `[data-slot=select-trigger]` "Choose a location▼" | focus | light | ring | `#1570d1` | `#fbfcfd` | 4.79 | 3:1 | pass |
| Design system | Select trigger `[data-slot=select-trigger]` "Planning site" | default | dark | text | `#eaebed` | `#222427` | 13.04 | 4.5:1 | pass |
| Design system | Select trigger `[data-slot=select-trigger]` "Planning site" | default | light | text | `#191b1d` | `#eeeff0` | 15 | 4.5:1 | pass |
| Design system | Select trigger `[data-slot=select-trigger]` "Planning site" | disabled | dark | text | `#828486` | `#1e2023` | 4.33 | exempt | exempt: inactive control |
| Design system | Select trigger `[data-slot=select-trigger]` "Planning site" | disabled | dark | border | `#84868a` | `#1a1c1f` | 4.68 | exempt | exempt: inactive control |
| Design system | Select trigger `[data-slot=select-trigger]` "Planning site" | disabled | light | text | `#8a8c8d` | `#f5f6f7` | 3.12 | exempt | exempt: inactive control |
| Design system | Select trigger `[data-slot=select-trigger]` "Planning site" | disabled | light | border | `#7f8083` | `#fbfcfd` | 3.84 | exempt | exempt: inactive control |
| Design system | Slider `[data-slot=slider-*]` | default | dark | fill | `#232528` | `#1a1c1f` | 1.11 | 3:1 | not required: the range against the track (3.00 dark, 4.88 light) and the thumb border carry the value |
| Design system | Slider `[data-slot=slider-*]` | default | dark | fill | `#106dce` | `#232528` | 3 | 3:1 | pass |
| Design system | Slider `[data-slot=slider-*]` | default | dark | fill | `#1a1c1f` | `#1a1c1f` | 1 | 3:1 | not required: the range against the track (3.00 dark, 4.88 light) and the thumb border carry the value |
| Design system | Slider `[data-slot=slider-*]` | default | dark | border | `#106dce` | `#1a1c1f` | 3.33 | 3:1 | pass |
| Design system | Slider `[data-slot=slider-*]` | default | light | fill | `#eef0f3` | `#fbfcfd` | 1.11 | 3:1 | not required: the range against the track (3.00 dark, 4.88 light) and the thumb border carry the value |
| Design system | Slider `[data-slot=slider-*]` | default | light | fill | `#0267c7` | `#eef0f3` | 4.88 | 3:1 | pass |
| Design system | Slider `[data-slot=slider-*]` | default | light | fill | `#fbfcfd` | `#fbfcfd` | 1 | 3:1 | not required: the range against the track (3.00 dark, 4.88 light) and the thumb border carry the value |
| Design system | Slider `[data-slot=slider-*]` | default | light | border | `#0267c7` | `#fbfcfd` | 5.43 | 3:1 | pass |
| Design system | Stage pip current `[data-pip][data-state=current]` | default | dark | fill | `#60aaf3` | `#1a1c1f` | 6.95 | 3:1 | pass |
| Design system | Stage pip current `[data-pip][data-state=current]` | default | dark | border | `#eaebed` | `#1a1c1f` | 14.31 | 3:1 | pass |
| Design system | Stage pip current `[data-pip][data-state=current]` | default | light | fill | `#0267c7` | `#fbfcfd` | 5.43 | 3:1 | pass |
| Design system | Stage pip current `[data-pip][data-state=current]` | default | light | border | `#191b1d` | `#fbfcfd` | 16.81 | 3:1 | pass |
| Design system | Stage pip done `[data-pip][data-state=done]` | default | dark | fill | `#60aaf3` | `#1a1c1f` | 6.95 | 3:1 | pass |
| Design system | Stage pip done `[data-pip][data-state=done]` | default | dark | border | `#c0c2c4` | `#1a1c1f` | 9.54 | 3:1 | pass |
| Design system | Stage pip done `[data-pip][data-state=done]` | default | light | fill | `#0267c7` | `#fbfcfd` | 5.43 | 3:1 | pass |
| Design system | Stage pip done `[data-pip][data-state=done]` | default | light | border | `#46484a` | `#fbfcfd` | 8.94 | 3:1 | pass |
| Design system | Stage pip later `[data-pip][data-state=later]` | default | dark | fill | `#1a1c1f` | `#1a1c1f` | 1 | 3:1 | not required: later pip is outline only; the outline passes |
| Design system | Stage pip later `[data-pip][data-state=later]` | default | dark | border | `#c0c2c4` | `#1a1c1f` | 9.54 | 3:1 | pass |
| Design system | Stage pip later `[data-pip][data-state=later]` | default | light | fill | `#fbfcfd` | `#fbfcfd` | 1 | 3:1 | not required: later pip is outline only; the outline passes |
| Design system | Stage pip later `[data-pip][data-state=later]` | default | light | border | `#46484a` | `#fbfcfd` | 8.94 | 3:1 | pass |
| Design system | Step `[data-step-strip] [data-step]` "RigRig, current step" | default | dark | text | `#f0f2f4` | `#36393d` | 10.34 | 4.5:1 | pass |
| Design system | Step `[data-step-strip] [data-step]` "RigRig, current step" | default | light | text | `#151618` | `#e0e3e7` | 14.06 | 4.5:1 | pass |
| Design system | Step `[data-step-strip] [data-step]` "RigRig, current step" | hover | dark | text | `#f0f2f4` | `#36393d` | 10.34 | 4.5:1 | pass |
| Design system | Step `[data-step-strip] [data-step]` "RigRig, current step" | hover | light | text | `#151618` | `#e0e3e7` | 14.06 | 4.5:1 | pass |
| Design system | Step `[data-step-strip] [data-step]` "TargetTarget, finished" | default | dark | text | `#a8abaf` | `#1a1c1f` | 7.41 | 4.5:1 | pass |
| Design system | Step `[data-step-strip] [data-step]` "TargetTarget, finished" | default | light | text | `#5b5e61` | `#fbfcfd` | 6.35 | 4.5:1 | pass |
| Design system | Step `[data-step-strip] [data-step]` "TargetTarget, finished" | focus | dark | fill | `-` | `-` | - | 3:1 | n/a |
| Design system | Step `[data-step-strip] [data-step]` "TargetTarget, finished" | focus | light | fill | `-` | `-` | - | 3:1 | n/a |
| Design system | Step `[data-step-strip] [data-step]` "TargetTarget, finished" | hover | dark | text | `#a8abaf` | `#1a1c1f` | 7.41 | 4.5:1 | pass |
| Design system | Step `[data-step-strip] [data-step]` "TargetTarget, finished" | hover | light | text | `#5b5e61` | `#fbfcfd` | 6.35 | 4.5:1 | pass |
| Design system | Step `[data-step-strip] [data-step]` "TrashTrash, to do" | focus | dark | ring | `#60aaf3` | `#1a1c1f` | 6.95 | 3:1 | pass |
| Design system | Step `[data-step-strip] [data-step]` "TrashTrash, to do" | focus | light | ring | `#1570d1` | `#fbfcfd` | 4.79 | 3:1 | pass |
| Design system | Step `[data-step-strip] [data-step]` "TrashTrash, to do" | hover | dark | text | `#eaebed` | `#1a1c1f` | 14.31 | 4.5:1 | pass |
| Design system | Step `[data-step-strip] [data-step]` "TrashTrash, to do" | hover | light | text | `#191b1d` | `#fbfcfd` | 16.81 | 4.5:1 | pass |
| Design system | Switch `[data-slot=switch]` | default | dark | fill | `#106dce` | `#1a1c1f` | 3.33 | 3:1 | pass |
| Design system | Switch `[data-slot=switch]` | default | light | fill | `#0267c7` | `#fbfcfd` | 5.43 | 3:1 | pass |
| Design system | Switch `[data-slot=switch]` | disabled | dark | text | `#828486` | `#4f5155` | 2.11 | exempt | exempt: inactive control |
| Design system | Switch `[data-slot=switch]` | disabled | light | text | `#8a8c8d` | `#bdbec0` | 1.82 | exempt | exempt: inactive control |
| Design system | Switch `[data-slot=switch]` | focus | dark | ring | `#60aaf3` | `#1a1c1f` | 6.95 | 3:1 | pass |
| Design system | Switch `[data-slot=switch]` | focus | light | ring | `#1570d1` | `#fbfcfd` | 4.79 | 3:1 | pass |
| Design system | Tab `[role=tab]` "Calibration" | disabled | dark | text | `#66686c` | `#232528` | 2.75 | exempt | exempt: inactive control |
| Design system | Tab `[role=tab]` "Calibration" | disabled | light | text | `#aeb0b3` | `#eef0f3` | 1.9 | exempt | exempt: inactive control |
| Design system | Tab `[role=tab]` "Lights6" | default | dark | text | `#eaebed` | `#1a1c1f` | 14.31 | 4.5:1 | pass |
| Design system | Tab `[role=tab]` "Lights6" | default | dark | fill | `#1a1c1f` | `#1a1c1f` | 1 | 3:1 | not required: line tabs: the selected tab has a 2px bar in --foreground |
| Design system | Tab `[role=tab]` "Lights6" | default | light | text | `#191b1d` | `#fbfcfd` | 16.81 | 4.5:1 | pass |
| Design system | Tab `[role=tab]` "Lights6" | default | light | fill | `#fbfcfd` | `#fbfcfd` | 1 | 3:1 | not required: line tabs: the selected tab has a 2px bar in --foreground |
| Design system | Tab `[role=tab]` "Lights6" | focus | dark | ring | `#60aaf3` | `#1a1c1f` | 6.95 | 3:1 | pass |
| Design system | Tab `[role=tab]` "Lights6" | focus | light | ring | `#1570d1` | `#fbfcfd` | 4.79 | 3:1 | pass |
| Design system | Tab `[role=tab]` "Lights6" | hover | dark | text | `#eaebed` | `#1a1c1f` | 14.31 | 4.5:1 | pass |
| Design system | Tab `[role=tab]` "Lights6" | hover | light | text | `#191b1d` | `#fbfcfd` | 16.81 | 4.5:1 | pass |
| Design system | Table row `[data-slot=table-row][data-row]` "--z-page0Page content" | default | dark | text | `#eaebed` | `#1a1c1f` | 14.31 | 4.5:1 | pass |
| Design system | Table row `[data-slot=table-row][data-row]` "--z-page0Page content" | default | light | text | `#191b1d` | `#fbfcfd` | 16.81 | 4.5:1 | pass |
| Design system | Table row `[data-slot=table-row][data-row]` "--z-page0Page content" | focus | dark | fill | `-` | `-` | - | 3:1 | n/a |
| Design system | Table row `[data-slot=table-row][data-row]` "--z-page0Page content" | focus | light | fill | `-` | `-` | - | 3:1 | n/a |
| Design system | Table row `[data-slot=table-row][data-row]` "--z-page0Page content" | hover | dark | text | `#eaebed` | `#1a1c1f` | 14.31 | 4.5:1 | pass |
| Design system | Table row `[data-slot=table-row][data-row]` "--z-page0Page content" | hover | dark | fill | `#1a1c1f` | `#1a1c1f` | 1 | 3:1 | not required: hover tint; hover is never the only cue |
| Design system | Table row `[data-slot=table-row][data-row]` "--z-page0Page content" | hover | light | text | `#191b1d` | `#fbfcfd` | 16.81 | 4.5:1 | pass |
| Design system | Table row `[data-slot=table-row][data-row]` "--z-page0Page content" | hover | light | fill | `#fbfcfd` | `#fbfcfd` | 1 | 3:1 | not required: hover tint; hover is never the only cue |
| Design system | Table row `[data-slot=table-row][data-row]` "2 SepL300 s141h 10mM31" | focus | dark | ring | `#60aaf3` | `#1a1c1f` | 6.95 | 3:1 | pass |
| Design system | Table row `[data-slot=table-row][data-row]` "2 SepL300 s141h 10mM31" | focus | light | ring | `#1570d1` | `#fbfcfd` | 4.79 | 3:1 | pass |
| Design system | Table row selected `[data-slot=table-row][data-selected]` "M 42 · View1.0 GB" | default | dark | text | `#eaebed` | `#192a3b` | 12.33 | 4.5:1 | pass |
| Design system | Table row selected `[data-slot=table-row][data-selected]` "M 42 · View1.0 GB" | default | dark | fill | `#192a3b` | `#1a1c1f` | 1.16 | 3:1 | not required: the row's checked checkbox shows selection (3.08 dark, 4.84 light) |
| Design system | Table row selected `[data-slot=table-row][data-selected]` "M 42 · View1.0 GB" | default | light | text | `#191b1d` | `#d3e5f4` | 13.34 | 4.5:1 | pass |
| Design system | Table row selected `[data-slot=table-row][data-selected]` "M 42 · View1.0 GB" | default | light | fill | `#d3e5f4` | `#fbfcfd` | 1.26 | 3:1 | not required: the row's checked checkbox shows selection (3.08 dark, 4.84 light) |
| Design system | Table row selected `[data-slot=table-row][data-selected]` "M 42 · View1.0 GB" | focus | dark | ring | `#60aaf3` | `#1a1c1f` | 6.95 | 3:1 | pass |
| Design system | Table row selected `[data-slot=table-row][data-selected]` "M 42 · View1.0 GB" | focus | light | ring | `#1570d1` | `#fbfcfd` | 4.79 | 3:1 | pass |
| Design system | Table row selected `[data-slot=table-row][data-selected]` "M 42 · View1.0 GB" | hover | dark | text | `#eaebed` | `#192a3b` | 12.33 | 4.5:1 | pass |
| Design system | Table row selected `[data-slot=table-row][data-selected]` "M 42 · View1.0 GB" | hover | dark | fill | `#192a3b` | `#1a1c1f` | 1.16 | 3:1 | not required: hover tint; hover is never the only cue |
| Design system | Table row selected `[data-slot=table-row][data-selected]` "M 42 · View1.0 GB" | hover | light | text | `#191b1d` | `#d3e5f4` | 13.34 | 4.5:1 | pass |
| Design system | Table row selected `[data-slot=table-row][data-selected]` "M 42 · View1.0 GB" | hover | light | fill | `#d3e5f4` | `#fbfcfd` | 1.26 | 3:1 | not required: hover tint; hover is never the only cue |
| Design system | Toggle `[data-slot=toggle-group-item][data-pressed]` bar | selected | dark | bar | `#60aaf3` | `#192634` | 6.27 | 3:1 | pass |
| Design system | Toggle `[data-slot=toggle-group-item][data-pressed]` bar | selected | light | bar | `#0267c7` | `#dceaf6` | 4.57 | 3:1 | pass |
| Design system | Toggle `[data-slot=toggle-group-item]` "Copies" | disabled | dark | text | `#828486` | `#1a1c1f` | 4.53 | exempt | exempt: inactive control |
| Design system | Toggle `[data-slot=toggle-group-item]` "Copies" | disabled | dark | border | `#84868a` | `#1a1c1f` | 4.68 | exempt | exempt: inactive control |
| Design system | Toggle `[data-slot=toggle-group-item]` "Copies" | disabled | light | text | `#8a8c8d` | `#fbfcfd` | 3.3 | exempt | exempt: inactive control |
| Design system | Toggle `[data-slot=toggle-group-item]` "Copies" | disabled | light | border | `#7f8083` | `#fbfcfd` | 3.84 | exempt | exempt: inactive control |
| Design system | Toggle `[data-slot=toggle-group-item]` "Favourite" | default | dark | text | `#eaebed` | `#1a1c1f` | 14.31 | 4.5:1 | pass |
| Design system | Toggle `[data-slot=toggle-group-item]` "Favourite" | default | dark | fill | `#1a1c1f` | `#1a1c1f` | 1 | 3:1 | not required: pressed state shows a 2px bar (6.27 dark, 4.57 light); the border passes |
| Design system | Toggle `[data-slot=toggle-group-item]` "Favourite" | default | light | text | `#191b1d` | `#fbfcfd` | 16.81 | 4.5:1 | pass |
| Design system | Toggle `[data-slot=toggle-group-item]` "Favourite" | default | light | fill | `#fbfcfd` | `#fbfcfd` | 1 | 3:1 | not required: pressed state shows a 2px bar (6.27 dark, 4.57 light); the border passes |
| Design system | Toggle `[data-slot=toggle-group-item]` "Favourite" | focus | dark | ring | `#60aaf3` | `#1a1c1f` | 6.95 | 3:1 | pass |
| Design system | Toggle `[data-slot=toggle-group-item]` "Favourite" | focus | light | ring | `#1570d1` | `#fbfcfd` | 4.79 | 3:1 | pass |
| Design system | Toggle `[data-slot=toggle-group-item]` "Favourite" | hover | dark | text | `#eaebed` | `#232528` | 12.88 | 4.5:1 | pass |
| Design system | Toggle `[data-slot=toggle-group-item]` "Favourite" | hover | dark | fill | `#232528` | `#1a1c1f` | 1.11 | 3:1 | not required: hover tint; hover is never the only cue |
| Design system | Toggle `[data-slot=toggle-group-item]` "Favourite" | hover | light | text | `#191b1d` | `#eef0f3` | 15.13 | 4.5:1 | pass |
| Design system | Toggle `[data-slot=toggle-group-item]` "Favourite" | hover | light | fill | `#eef0f3` | `#fbfcfd` | 1.11 | 3:1 | not required: hover tint; hover is never the only cue |
| Design system | Toggle `[data-slot=toggle-group-item]` "Fit" | default | dark | text | `#eaebed` | `#192634` | 12.92 | 4.5:1 | pass |
| Design system | Toggle `[data-slot=toggle-group-item]` "Fit" | default | dark | fill | `#192634` | `#1a1c1f` | 1.11 | 3:1 | not required: pressed state shows a 2px bar (6.27 dark, 4.57 light); the border passes |
| Design system | Toggle `[data-slot=toggle-group-item]` "Fit" | default | light | text | `#191b1d` | `#dceaf6` | 14.15 | 4.5:1 | pass |
| Design system | Toggle `[data-slot=toggle-group-item]` "Fit" | default | light | fill | `#dceaf6` | `#fbfcfd` | 1.19 | 3:1 | not required: pressed state shows a 2px bar (6.27 dark, 4.57 light); the border passes |
| Design system | Toggle `[data-slot=toggle-group-item]` "Fit" | hover | dark | text | `#eaebed` | `#182b3e` | 12.1 | 4.5:1 | pass |
| Design system | Toggle `[data-slot=toggle-group-item]` "Fit" | hover | dark | fill | `#182b3e` | `#1a1c1f` | 1.18 | 3:1 | not required: hover tint; hover is never the only cue |
| Design system | Toggle `[data-slot=toggle-group-item]` "Fit" | hover | light | text | `#191b1d` | `#cee1f3` | 12.94 | 4.5:1 | pass |
| Design system | Toggle `[data-slot=toggle-group-item]` "Fit" | hover | light | fill | `#cee1f3` | `#fbfcfd` | 1.3 | 3:1 | not required: hover tint; hover is never the only cue |
| Home | Icon `svg` (lowest of 14 colour pairs, "Locations: 2 of 3 online") | default | light | icon | `#5b5e61` | `#e8eaec` | 5.41 | 3:1 | pass |
| Home | Icon `svg` (lowest of 15 colour pairs, "Home") | default | dark | icon | `#ffffff` | `#106dce` | 5.12 | 3:1 | pass |
| Home | Row action button `main [data-slot=button]` "Scan" | default | dark | text | `#eaebed` | `#2f3134` | 10.94 | 4.5:1 | pass |
| Home | Row action button `main [data-slot=button]` "Scan" | default | light | text | `#191b1d` | `#fbfcfd` | 16.81 | 4.5:1 | pass |
| Home | Row action button `main [data-slot=button]` "Scan" | focus | dark | ring | `#60aaf3` | `#1f2124` | 6.54 | 3:1 | pass |
| Home | Row action button `main [data-slot=button]` "Scan" | focus | light | ring | `#1570d1` | `#f6f7f8` | 4.59 | 3:1 | pass |
| Home | Row action button `main [data-slot=button]` "Scan" | hover | dark | text | `#eaebed` | `#434547` | 8.08 | 4.5:1 | pass |
| Home | Row action button `main [data-slot=button]` "Scan" | hover | dark | fill | `#434547` | `#292b2e` | 1.47 | 3:1 | not required: hover tint; hover is never the only cue |
| Home | Row action button `main [data-slot=button]` "Scan" | hover | light | text | `#191b1d` | `#eef0f3` | 15.13 | 4.5:1 | pass |
| Home | Row action button `main [data-slot=button]` "Scan" | hover | light | fill | `#eef0f3` | `#ebeced` | 1.03 | 3:1 | not required: hover tint; hover is never the only cue |
| Sessions | Availability status `[data-status^=availability]` "Not found" | default | dark | text | `#ff8880` | `#1a1c1f` | 7.39 | 4.5:1 | pass |
| Sessions | Availability status `[data-status^=availability]` "Not found" | default | light | text | `#ad0512` | `#fbfcfd` | 7.28 | 4.5:1 | pass |
| Sessions | Availability status `[data-status^=availability]` "Offline" | default | dark | text | `#f3b94c` | `#1f2124` | 9.07 | 4.5:1 | pass |
| Sessions | Availability status `[data-status^=availability]` "Offline" | default | light | text | `#834d00` | `#f6f7f8` | 6.47 | 4.5:1 | pass |
| Sessions | Availability status `[data-status^=availability]` "Online" | default | dark | text | `#5ccb89` | `#1a1c1f` | 8.42 | 4.5:1 | pass |
| Sessions | Availability status `[data-status^=availability]` "Online" | default | light | text | `#016739` | `#fbfcfd` | 6.81 | 4.5:1 | pass |
| Sessions | Icon `svg` (lowest of 15 colour pairs, "Locations: 2 of 3 online") | default | light | icon | `#5b5e61` | `#e8eaec` | 5.41 | 3:1 | pass |
| Sessions | Icon `svg` (lowest of 18 colour pairs, "Sessions55 need attentio") | default | dark | icon | `#ffffff` | `#106dce` | 5.12 | 3:1 | pass |
| Sessions | Search input `main [data-slot=input]` "Search sessions" | default | dark | text | `#eaebed` | `#1a1c1f` | 14.31 | 4.5:1 | pass |
| Sessions | Search input `main [data-slot=input]` "Search sessions" | default | dark | border | `#84868a` | `#1a1c1f` | 4.68 | 3:1 | pass |
| Sessions | Search input `main [data-slot=input]` "Search sessions" | default | light | text | `#191b1d` | `#fbfcfd` | 16.81 | 4.5:1 | pass |
| Sessions | Search input `main [data-slot=input]` "Search sessions" | default | light | border | `#7f8083` | `#fbfcfd` | 3.84 | 3:1 | pass |
| Sessions | Search input `main [data-slot=input]` "Search sessions" | focus | dark | ring | `#60aaf3` | `#1a1c1f` | 6.95 | 3:1 | pass |
| Sessions | Search input `main [data-slot=input]` "Search sessions" | focus | light | ring | `#1570d1` | `#fbfcfd` | 4.79 | 3:1 | pass |
| Sessions | Search placeholder `[data-slot=input]::placeholder` | default | dark | text | `#a8abaf` | `#1a1c1f` | 7.41 | 4.5:1 | pass |
| Sessions | Search placeholder `[data-slot=input]::placeholder` | default | light | text | `#5b5e61` | `#fbfcfd` | 6.35 | 4.5:1 | pass |
| Sessions | Table row `[data-slot=table-row][data-row]` "12 Sep · Ha · 300 s12 " | default | dark | text | `#eaebed` | `#1a1c1f` | 14.31 | 4.5:1 | pass |
| Sessions | Table row `[data-slot=table-row][data-row]` "12 Sep · Ha · 300 s12 " | default | light | text | `#191b1d` | `#fbfcfd` | 16.81 | 4.5:1 | pass |
| Sessions | Table row `[data-slot=table-row][data-row]` "12 Sep · Ha · 300 s12 " | focus | dark | ring | `#60aaf3` | `#1a1c1f` | 6.95 | 3:1 | pass |
| Sessions | Table row `[data-slot=table-row][data-row]` "12 Sep · Ha · 300 s12 " | focus | light | ring | `#1570d1` | `#fbfcfd` | 4.79 | 3:1 | pass |
| Sessions | Table row `[data-slot=table-row][data-row]` "12 Sep · Ha · 300 s12 " | hover | dark | text | `#eaebed` | `#252729` | 12.63 | 4.5:1 | pass |
| Sessions | Table row `[data-slot=table-row][data-row]` "12 Sep · Ha · 300 s12 " | hover | dark | fill | `#252729` | `#1a1c1f` | 1.13 | 3:1 | not required: hover tint; hover is never the only cue |
| Sessions | Table row `[data-slot=table-row][data-row]` "12 Sep · Ha · 300 s12 " | hover | light | text | `#191b1d` | `#eff0f1` | 15.16 | 4.5:1 | pass |
| Sessions | Table row `[data-slot=table-row][data-row]` "12 Sep · Ha · 300 s12 " | hover | light | fill | `#eff0f1` | `#fbfcfd` | 1.11 | 3:1 | not required: hover tint; hover is never the only cue |
| Settings > Appearance | Radio `[data-slot=radio-group-item]` | default | dark | border | `#106dce` | `#26282b` | 2.9 | 3:1 | not required: checked radio also shows the option border in --ring (6.95 dark, 4.79 light) |
| Settings > Appearance | Radio `[data-slot=radio-group-item]` | default | light | border | `#0267c7` | `#f1f2f4` | 4.97 | 3:1 | pass |
| Settings > Appearance | Radio `[data-slot=radio-group-item]` | focus | dark | ring | `#60aaf3` | `#26282b` | 6.04 | 3:1 | pass |
| Settings > Appearance | Radio `[data-slot=radio-group-item]` | focus | light | ring | `#1570d1` | `#f1f2f4` | 4.39 | 3:1 | pass |
| Settings > Appearance | Radio `[data-slot=radio-group-item]` | hover | dark | border | `#106dce` | `#252729` | 2.94 | 3:1 | not required: hover tint; hover is never the only cue |
| Settings > Appearance | Radio `[data-slot=radio-group-item]` | hover | light | border | `#0267c7` | `#eff0f1` | 4.89 | 3:1 | pass |
| Settings > Appearance | Select `[data-slot=select-trigger]` "British English▼" | default | dark | text | `#eaebed` | `#222427` | 13.04 | 4.5:1 | pass |
| Settings > Appearance | Select `[data-slot=select-trigger]` "British English▼" | default | dark | border | `#84868a` | `#1a1c1f` | 4.68 | 3:1 | pass |
| Settings > Appearance | Select `[data-slot=select-trigger]` "British English▼" | default | light | text | `#191b1d` | `#eeeff0` | 15 | 4.5:1 | pass |
| Settings > Appearance | Select `[data-slot=select-trigger]` "British English▼" | default | light | border | `#7f8083` | `#fbfcfd` | 3.84 | 3:1 | pass |
| Settings > Appearance | Select `[data-slot=select-trigger]` "British English▼" | focus | dark | ring | `#60aaf3` | `#1a1c1f` | 6.95 | 3:1 | pass |
| Settings > Appearance | Select `[data-slot=select-trigger]` "British English▼" | focus | light | ring | `#1570d1` | `#fbfcfd` | 4.79 | 3:1 | pass |
| Settings > Appearance | Select `[data-slot=select-trigger]` "British English▼" | hover | dark | fill | `#222427` | `#1a1c1f` | 1.1 | 3:1 | not required: hover tint; hover is never the only cue |
| Settings > Appearance | Select `[data-slot=select-trigger]` "British English▼" | hover | light | fill | `#eeeff0` | `#fbfcfd` | 1.12 | 3:1 | not required: hover tint; hover is never the only cue |
| Settings > Locations | Icon `svg` (lowest of 17 colour pairs, "Locations: 2 of 3 online") | default | light | icon | `#5b5e61` | `#e8eaec` | 5.41 | 3:1 | pass |
| Settings > Locations | Icon `svg` (lowest of 18 colour pairs, "Settings") | default | dark | icon | `#ffffff` | `#106dce` | 5.12 | 3:1 | pass |
| Settings > Locations | Settings nav current `main [data-nav-link][aria-current=page]` "Locations" | default | dark | text | `#ffffff` | `#1762b6` | 6.07 | 4.5:1 | pass |
| Settings > Locations | Settings nav current `main [data-nav-link][aria-current=page]` "Locations" | default | dark | fill | `#1762b6` | `#1a1c1f` | 2.81 | 3:1 | **fail**, astro_plan-jtxf8 |
| Settings > Locations | Settings nav current `main [data-nav-link][aria-current=page]` "Locations" | default | light | text | `#ffffff` | `#0267c7` | 5.57 | 4.5:1 | pass |
| Settings > Locations | Settings nav current `main [data-nav-link][aria-current=page]` "Locations" | default | light | fill | `#0267c7` | `#fbfcfd` | 5.43 | 3:1 | pass |
| Settings > Locations | Settings nav link `main [data-nav-link]` "Appearance" | default | dark | text | `#eaebed` | `#1a1c1f` | 14.31 | 4.5:1 | pass |
| Settings > Locations | Settings nav link `main [data-nav-link]` "Appearance" | default | light | text | `#191b1d` | `#fbfcfd` | 16.81 | 4.5:1 | pass |
| Settings > Locations | Settings nav link `main [data-nav-link]` "Appearance" | focus | dark | ring | `#60aaf3` | `#1a1c1f` | 6.95 | 3:1 | pass |
| Settings > Locations | Settings nav link `main [data-nav-link]` "Appearance" | focus | light | ring | `#1570d1` | `#fbfcfd` | 4.79 | 3:1 | pass |
| Settings > Locations | Settings nav link `main [data-nav-link]` "Appearance" | hover | dark | text | `#eaebed` | `#2f3134` | 10.92 | 4.5:1 | pass |
| Settings > Locations | Settings nav link `main [data-nav-link]` "Appearance" | hover | dark | fill | `#2f3134` | `#1a1c1f` | 1.31 | 3:1 | not required: hover tint; hover is never the only cue |
| Settings > Locations | Settings nav link `main [data-nav-link]` "Appearance" | hover | light | text | `#191b1d` | `#e4e5e6` | 13.73 | 4.5:1 | pass |
| Settings > Locations | Settings nav link `main [data-nav-link]` "Appearance" | hover | light | fill | `#e4e5e6` | `#fbfcfd` | 1.22 | 3:1 | not required: hover tint; hover is never the only cue |
| Settings > Locations | Status chip `main [data-status]` "Captures" | default | dark | text | `#eaebed` | `#202225` | 13.37 | 4.5:1 | pass |
| Settings > Locations | Status chip `main [data-status]` "Captures" | default | dark | fill | `#202225` | `#202225` | 1 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Settings > Locations | Status chip `main [data-status]` "Captures" | default | light | text | `#191b1d` | `#f5f7f9` | 16.08 | 4.5:1 | pass |
| Settings > Locations | Status chip `main [data-status]` "Captures" | default | light | fill | `#f5f7f9` | `#f5f7f9` | 1 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Settings > Locations | Status chip `main [data-status]` "Locations" | default | dark | text | `#ffffff` | `#1762b6` | 6.07 | 4.5:1 | pass |
| Settings > Locations | Status chip `main [data-status]` "Locations" | default | dark | fill | `#1762b6` | `#1a1c1f` | 2.81 | 3:1 | **fail**, astro_plan-jtxf8 |
| Settings > Locations | Status chip `main [data-status]` "Locations" | default | light | text | `#ffffff` | `#0267c7` | 5.57 | 4.5:1 | pass |
| Settings > Locations | Status chip `main [data-status]` "Locations" | default | light | fill | `#0267c7` | `#fbfcfd` | 5.43 | 3:1 | pass |
| Settings > Locations | Status chip `main [data-status]` "Offline" | default | dark | text | `#f3b94c` | `#25272a` | 8.43 | 4.5:1 | pass |
| Settings > Locations | Status chip `main [data-status]` "Offline" | default | dark | fill | `#25272a` | `#25272a` | 1 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Settings > Locations | Status chip `main [data-status]` "Offline" | default | light | text | `#834d00` | `#f0f2f4` | 6.19 | 4.5:1 | pass |
| Settings > Locations | Status chip `main [data-status]` "Offline" | default | light | fill | `#f0f2f4` | `#f0f2f4` | 1 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Settings > Locations | Status chip `main [data-status]` "Online" | default | dark | text | `#5ccb89` | `#202225` | 7.87 | 4.5:1 | pass |
| Settings > Locations | Status chip `main [data-status]` "Online" | default | light | text | `#016739` | `#f5f7f9` | 6.52 | 4.5:1 | pass |
| Shell | Nav count badge `[data-count-badge]` "55 need attention" | default | dark | text | `#106dce` | `#ffffff` | 5.12 | 4.5:1 | pass |
| Shell | Nav count badge `[data-count-badge]` "55 need attention" | default | dark | fill | `#ffffff` | `#106dce` | 5.12 | 3:1 | pass |
| Shell | Nav count badge `[data-count-badge]` "55 need attention" | default | light | text | `#0267c7` | `#ffffff` | 5.57 | 4.5:1 | pass |
| Shell | Nav count badge `[data-count-badge]` "55 need attention" | default | light | fill | `#ffffff` | `#0267c7` | 5.57 | 3:1 | pass |
| Shell | Nav link `[data-nav-link]` "Home" | default | dark | text | `#e3e5e6` | `#1f2225` | 12.65 | 4.5:1 | pass |
| Shell | Nav link `[data-nav-link]` "Home" | default | light | text | `#191b1d` | `#edeff1` | 14.98 | 4.5:1 | pass |
| Shell | Nav link `[data-nav-link]` "Home" | focus | dark | ring | `#60aaf3` | `#1f2225` | 6.5 | 3:1 | pass |
| Shell | Nav link `[data-nav-link]` "Home" | focus | light | ring | `#1570d1` | `#edeff1` | 4.27 | 3:1 | pass |
| Shell | Nav link `[data-nav-link]` "Home" | hover | dark | text | `#e3e5e6` | `#333638` | 9.67 | 4.5:1 | pass |
| Shell | Nav link `[data-nav-link]` "Home" | hover | dark | fill | `#333638` | `#1f2225` | 1.31 | 3:1 | not required: hover tint; hover is never the only cue |
| Shell | Nav link `[data-nav-link]` "Home" | hover | light | text | `#191b1d` | `#d8dadb` | 12.28 | 4.5:1 | pass |
| Shell | Nav link `[data-nav-link]` "Home" | hover | light | fill | `#d8dadb` | `#edeff1` | 1.22 | 3:1 | not required: hover tint; hover is never the only cue |
| Shell | Nav link current `[data-nav-link][aria-current=page]` "Sessions55 need attent" | default | dark | text | `#ffffff` | `#106dce` | 5.12 | 4.5:1 | pass |
| Shell | Nav link current `[data-nav-link][aria-current=page]` "Sessions55 need attent" | default | dark | fill | `#106dce` | `#1f2225` | 3.12 | 3:1 | pass |
| Shell | Nav link current `[data-nav-link][aria-current=page]` "Sessions55 need attent" | default | light | text | `#ffffff` | `#0267c7` | 5.57 | 4.5:1 | pass |
| Shell | Nav link current `[data-nav-link][aria-current=page]` "Sessions55 need attent" | default | light | fill | `#0267c7` | `#edeff1` | 4.84 | 3:1 | pass |
| Shell | Nav link current `[data-nav-link][aria-current=page]` "Sessions55 need attent" | focus | dark | ring | `#ffffff` | `#1f2225` | 15.98 | 3:1 | pass |
| Shell | Nav link current `[data-nav-link][aria-current=page]` "Sessions55 need attent" | focus | light | ring | `#ffffff` | `#edeff1` | 1.15 | 3:1 | pass (ring drawn inside the current row; adjacent colour is the fill (vs inner)) |
| Shell | Nav link current `[data-nav-link][aria-current=page]` "Sessions55 need attent" | hover | dark | text | `#ffffff` | `#106dce` | 5.12 | 4.5:1 | pass |
| Shell | Nav link current `[data-nav-link][aria-current=page]` "Sessions55 need attent" | hover | light | text | `#ffffff` | `#0267c7` | 5.57 | 4.5:1 | pass |
| Shell | Status bar item `footer button` "Locations: 2 of 3 onli" | default | dark | text | `#a8abaf` | `#24272a` | 6.51 | 4.5:1 | pass |
| Shell | Status bar item `footer button` "Locations: 2 of 3 onli" | default | light | text | `#5b5e61` | `#e8eaec` | 5.41 | 4.5:1 | pass |
| Shell | Status bar item `footer button` "Locations: 2 of 3 onli" | focus | dark | ring | `#60aaf3` | `#24272a` | 6.11 | 3:1 | pass |
| Shell | Status bar item `footer button` "Locations: 2 of 3 onli" | focus | light | ring | `#1570d1` | `#e8eaec` | 4.08 | 3:1 | pass |
| Shell | Status bar item `footer button` "Locations: 2 of 3 onli" | hover | dark | text | `#eaebed` | `#323538` | 10.3 | 4.5:1 | pass |
| Shell | Status bar item `footer button` "Locations: 2 of 3 onli" | hover | dark | fill | `#323538` | `#24272a` | 1.22 | 3:1 | not required: hover tint; hover is never the only cue |
| Shell | Status bar item `footer button` "Locations: 2 of 3 onli" | hover | light | text | `#191b1d` | `#dadbdd` | 12.5 | 4.5:1 | pass |
| Shell | Status bar item `footer button` "Locations: 2 of 3 onli" | hover | light | fill | `#dadbdd` | `#e8eaec` | 1.15 | 3:1 | not required: hover tint; hover is never the only cue |
| Shell | Toolbar button `[data-chrome] [data-slot=button]` "Import…" | default | dark | text | `#eaebed` | `#333639` | 10.15 | 4.5:1 | pass |
| Shell | Toolbar button `[data-chrome] [data-slot=button]` "Import…" | default | light | text | `#191b1d` | `#fbfcfd` | 16.81 | 4.5:1 | pass |
| Shell | Toolbar button `[data-chrome] [data-slot=button]` "Locations: 2 of 3 onli" | default | dark | text | `#a8abaf` | `#24272a` | 6.51 | 4.5:1 | pass |
| Shell | Toolbar button `[data-chrome] [data-slot=button]` "Locations: 2 of 3 onli" | default | light | text | `#5b5e61` | `#e8eaec` | 5.41 | 4.5:1 | pass |
| Shell | Toolbar button `[data-chrome] [data-slot=button]` "Locations: 2 of 3 onli" | hover | dark | text | `#eaebed` | `#323538` | 10.3 | 4.5:1 | pass |
| Shell | Toolbar button `[data-chrome] [data-slot=button]` "Locations: 2 of 3 onli" | hover | dark | fill | `#323538` | `#24272a` | 1.22 | 3:1 | not required: hover tint; hover is never the only cue |
| Shell | Toolbar button `[data-chrome] [data-slot=button]` "Locations: 2 of 3 onli" | hover | light | text | `#191b1d` | `#dadbdd` | 12.5 | 4.5:1 | pass |
| Shell | Toolbar button `[data-chrome] [data-slot=button]` "Locations: 2 of 3 onli" | hover | light | fill | `#dadbdd` | `#e8eaec` | 1.15 | 3:1 | not required: hover tint; hover is never the only cue |
| Shell | Toolbar button `[data-chrome] [data-slot=button]` "Search or jump to…Ctrl" | default | dark | text | `#a8abaf` | `#333639` | 5.25 | 4.5:1 | pass |
| Shell | Toolbar button `[data-chrome] [data-slot=button]` "Search or jump to…Ctrl" | default | dark | border | `#3a3d40` | `#24272a` | 1.38 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Shell | Toolbar button `[data-chrome] [data-slot=button]` "Search or jump to…Ctrl" | default | light | text | `#5b5e61` | `#fbfcfd` | 6.35 | 4.5:1 | pass |
| Shell | Toolbar button `[data-chrome] [data-slot=button]` "Search or jump to…Ctrl" | default | light | border | `#b8bbbd` | `#e8eaec` | 1.6 | 3:1 | not required: text label identifies it; a fill or border is not needed (1.4.11) |
| Shell | Toolbar button `[data-chrome] [data-slot=button]` "Search or jump to…Ctrl" | focus | dark | ring | `#60aaf3` | `#24272a` | 6.11 | 3:1 | pass |
| Shell | Toolbar button `[data-chrome] [data-slot=button]` "Search or jump to…Ctrl" | focus | light | ring | `#1570d1` | `#e8eaec` | 4.08 | 3:1 | pass |
| Shell | Toolbar button `[data-chrome] [data-slot=button]` "Search or jump to…Ctrl" | hover | dark | text | `#eaebed` | `#3f4144` | 8.57 | 4.5:1 | pass |
| Shell | Toolbar button `[data-chrome] [data-slot=button]` "Search or jump to…Ctrl" | hover | dark | fill | `#3f4144` | `#24272a` | 1.47 | 3:1 | not required: hover tint; hover is never the only cue |
| Shell | Toolbar button `[data-chrome] [data-slot=button]` "Search or jump to…Ctrl" | hover | light | text | `#191b1d` | `#eef0f3` | 15.13 | 4.5:1 | pass |
| Shell | Toolbar button `[data-chrome] [data-slot=button]` "Search or jump to…Ctrl" | hover | light | fill | `#eef0f3` | `#e8eaec` | 1.06 | 3:1 | not required: hover tint; hover is never the only cue |

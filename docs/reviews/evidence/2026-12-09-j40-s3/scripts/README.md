# J40 S3 contrast probe

Re-run from a repository checkout:

1. Install dependencies: `pnpm install` at the repository root.
2. Start the dev server: `cd apps/desktop-ui && pnpm exec vite --host 127.0.0.1 --port 5191 --strictPort`.
3. In another shell: `CONTRAST_OUT=$(mktemp -d) docs/reviews/evidence/2026-12-09-j40-s3/scripts/run.sh`.

`run.sh` writes the JSON, the screenshots and `table.md` to `CONTRAST_OUT`. Without `CONTRAST_OUT` it overwrites the evidence folder. `CONTRAST_BASE` overrides the server address.

`lib.mjs` loads Chromium from the `@playwright/test` dependency of `apps/desktop-ui`. It reads `mock.js` and `measure.js` from its own folder. `report.py` exits 1 when a row fails without a bead or a passing second cue. It also exits 1 when a probe value is null, missing or empty. After you change `report.py`, run `python3 test_report.py`. It needs no browser. After you change `p11.mjs`, run `node test_p11_summary.mjs`.

| Script | Writes |
|---|---|
| `audit.mjs` | `rows.json`, `a-*.png`: default, hover and focus per element; text sweep |
| `p7.mjs` | `extra.json`, `fail-*.png`: toggle bar, segmented tabs, checkbox, switch, radio, primary hover, Settings nav |
| `p8.mjs` | `current.json`: current-row fill, text and bar |
| `p9.mjs` | `icons.json`, `shot-*.png`: icon colour pairs |
| `p11.mjs` | `j40.json`, `j40-*.png`: Nord, Catppuccin Latte and Solarized Light |
| `p12.mjs` | `cues.json`: second cues (line tab bar, theme option border, selected-row checkbox, checkbox border) |
| `other.mjs` | `o-*.png`: palette, go-to keys, Issues menu, calibration chips |
| `report.py` | `table.md`, `sweep.md`, `table.json` |
| `test_report.py` | nothing: nulls one probe value of each kind on a copy and checks that report.py records a failed row, never a traceback |
| `test_p11_summary.mjs` | nothing: checks that the p11.mjs summary line survives a J40 entry with an empty text sweep |

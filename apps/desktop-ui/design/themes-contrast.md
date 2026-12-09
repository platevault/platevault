# Theme contrast

Generated output from `scripts/themes.mjs`; do not edit by hand.

Method: OKLCH to linear sRGB through OKLab (Ottosson's matrices), chroma reduced until the colour is inside sRGB, WCAG 2.x relative luminance and contrast ratio. Tints are composited over their surface in gamma-encoded sRGB, as the browser blends an alpha fill. Floors: 4.5:1 for every text and tone token on every surface, for fill text (primary, selection), for tone text on its own 16% tint (status pills and tinted badges at hover strength) and for destructive-button text on a 30% destructive tint, and for placeholder and value text in a dark grouped field (`--input` at 30% over the page or a card); 3:1 for UI glyphs, control boundaries and state fills (`--input`, `--tab-edge`, `--ring`, `--selected`) and for a checked checkbox (`--primary`) on a selected row's tint (NaN% light, NaN% dark). The primary button's hover fill (`--primary-hover`) steps 0.04 OKLCH lightness from `--primary`, away from its text. Hover fills sit at least 0.05 OKLCH lightness from the surface they hover on.

Surfaces: `--background`, `--card`, `--popover`, `--secondary`, `--muted`, `--accent`, `--chrome`, `--sidebar`, `--sidebar-accent`, `--mount`. The frame plate is an image well and carries no text.

## Summary

| Theme | Scheme | Min text | Min fill text | Min tint text | Min UI glyph | Passes | Adjusted from the palette |
|---|---|---|---|---|---|---|---|
| PlateVault Dark | dark | 4.58 | 4.63 | 4.58 | 3.07 | yes | `--primary`, `--muted-foreground`, `--accent`, `--destructive`, `--destructive-foreground`, `--selected` |
| PlateVault Light | light | 4.80 | 5.59 | 4.57 | 3.32 | yes | `--destructive`, `--destructive-foreground`, `--success`, `--warning`, `--info`, `--sidebar-accent` |
| Gruvbox Dark | dark | 4.57 | 6.09 | 4.57 | 3.07 | yes | `--muted-foreground`, `--link`, `--destructive`, `--success`, `--info`, `--input` |
| Gruvbox Light | light | 4.57 | 5.82 | 4.57 | 3.07 | yes | `--muted-foreground`, `--link`, `--success`, `--warning`, `--info`, `--input` |
| Nord | dark | 4.57 | 6.26 | 4.56 | 3.09 | yes | `--accent`, `--foreground`, `--muted-foreground`, `--link`, `--destructive`, `--success`, `--info`, `--input` |
| Dracula | dark | 4.61 | 5.91 | 4.60 | 3.07 | yes | `--muted-foreground`, `--link`, `--destructive`, `--input` |
| Solarized Dark | dark | 4.56 | 4.57 | 4.57 | 3.08 | yes | `--foreground`, `--muted-foreground`, `--link`, `--primary`, `--selected`, `--destructive`, `--success`, `--warning`, `--info`, `--ring`, `--input` |
| Solarized Light | light | 4.59 | 4.60 | 4.57 | 3.06 | yes | `--foreground`, `--muted-foreground`, `--link`, `--primary`, `--selected`, `--destructive`, `--success`, `--warning`, `--info`, `--ring`, `--input` |
| Catppuccin Mocha | dark | 4.57 | 8.89 | 4.58 | 3.08 | yes | `--muted-foreground`, `--link`, `--destructive`, `--input` |
| Catppuccin Latte | light | 4.56 | 4.57 | 4.58 | 3.09 | yes | `--foreground`, `--muted-foreground`, `--link`, `--primary`, `--selected`, `--destructive`, `--success`, `--warning`, `--info`, `--ring`, `--input` |
| Tokyo Night | dark | 4.59 | 6.79 | 4.57 | 3.07 | yes | `--accent`, `--muted-foreground`, `--destructive`, `--input` |
| One Dark | dark | 4.58 | 6.50 | 4.57 | 3.07 | yes | `--accent`, `--sidebar-accent`, `--foreground`, `--muted-foreground`, `--link`, `--destructive`, `--success`, `--info`, `--ring`, `--input` |
| Rosé Pine | dark | 4.58 | 8.44 | 4.61 | 3.09 | yes | `--sidebar-accent`, `--muted-foreground`, `--destructive`, `--input` |

## PlateVault Dark (`platevault-dark`)

| Text token | background | card | popover | secondary | muted | accent | chrome | sidebar | sidebar-accent | mount |
|---|---|---|---|---|---|---|---|---|---|---|
| `--foreground` | 14.34 | 13.42 | 11.83 | 11.84 | 12.83 | 9.78 | 12.63 | 13.42 | 10.64 | 11.03 |
| `--accent-foreground` | 15.22 | 14.24 | 12.56 | 12.56 | 13.62 | 10.38 | 13.41 | 14.24 | 11.29 | 11.71 |
| `--sidebar-foreground` | 13.50 | 12.63 | 11.14 | 11.14 | 12.08 | 9.20 | 11.89 | 12.63 | 10.01 | 10.38 |
| `--muted-foreground` | 7.52 | 7.04 | 6.21 | 6.21 | 6.73 | 5.13 | 6.63 | 7.04 | 5.58 | 5.79 |
| `--link` | 8.01 | 7.49 | 6.61 | 6.61 | 7.17 | 5.46 | 7.06 | 7.49 | 5.94 | 6.16 |
| `--success` | 8.43 | 7.89 | 6.96 | 6.96 | 7.54 | 5.75 | 7.43 | 7.89 | 6.25 | 6.48 |
| `--warning` | 9.67 | 9.04 | 7.98 | 7.98 | 8.65 | 6.59 | 8.51 | 9.04 | 7.17 | 7.44 |
| `--info` | 8.01 | 7.49 | 6.61 | 6.61 | 7.17 | 5.46 | 7.06 | 7.49 | 5.94 | 6.16 |
| `--destructive` | 7.39 | 6.91 | 6.10 | 6.10 | 6.61 | 5.04 | 6.51 | 6.91 | 5.48 | 5.68 |

Fill text: `--primary-foreground` on `--primary` 4.63; `--primary-foreground` on `--primary-hover` 5.50; `--selected-foreground` on `--selected` 5.19; `--sidebar-primary-foreground` on `--sidebar-primary` 5.13.

Tint text (minimum per tone): `--success` 5.05; `--warning` 5.60; `--info` 4.83; `--destructive` 4.59; `--destructive-foreground` 4.58.

UI glyphs: `--input` on `--background` 4.70; `--input` on `--card` 4.39; `--input` on `--popover` 3.88; `--tab-edge` on `--muted` 4.70; `--ring` on `--background` 6.93; `--ring` on `--card` 6.48; `--ring` on `--popover` 5.72; `--ring` on `--sidebar` 6.48; `--ring` on `--chrome` 6.10; `--ring` on `--accent` 4.72; `--selected` on `--background` 3.29; `--selected` on `--card` 3.08; `--selected` on `--sidebar` 3.08.

State cues: `--primary` on primary/8% on background 3.43; `--ring` on primary/8% on background 6.43; `--primary` on primary/8% on card 3.20; `--ring` on primary/8% on card 6.01; `--primary` on primary/12% on background 3.29; `--ring` on primary/12% on background 6.17; `--primary` on primary/12% on card 3.07; `--ring` on primary/12% on card 5.77; `--tab-edge` on input/30% on muted 3.07.

Grouped field text: `--muted-foreground` on input/30% on background 4.89; `--foreground` on input/30% on background 9.31; `--muted-foreground` on input/30% on card 4.58; `--foreground` on input/30% on card 8.74.

Adjusted: `--primary` oklch(0.54 0.17 255) → oklch(0.564 0.17 255); `--muted-foreground` oklch(0.74 0.006 255) → oklch(0.744 0.006 255); `--accent` oklch(0.33 0.008 255) → oklch(0.342 0.008 255); `--destructive` oklch(0.72 0.17 25) → oklch(0.756 0.146 25); `--destructive-foreground` oklch(0.82 0.1 25) → oklch(0.828 0.095 25); `--selected` oklch(0.5 0.15 255) → oklch(0.536 0.15 255); `--tab-edge` oklch(0.62 0.006 255) → oklch(0.648 0.006 255).

## PlateVault Light (`platevault-light`)

| Text token | background | card | popover | secondary | muted | accent | chrome | sidebar | sidebar-accent | mount |
|---|---|---|---|---|---|---|---|---|---|---|
| `--foreground` | 16.82 | 16.11 | 17.31 | 14.74 | 15.19 | 13.46 | 14.30 | 14.96 | 12.73 | 15.64 |
| `--accent-foreground` | 17.59 | 16.84 | 18.10 | 15.41 | 15.88 | 14.07 | 14.96 | 15.65 | 13.31 | 16.35 |
| `--sidebar-foreground` | 16.82 | 16.11 | 17.31 | 14.74 | 15.19 | 13.46 | 14.30 | 14.96 | 12.73 | 15.64 |
| `--muted-foreground` | 6.35 | 6.08 | 6.54 | 5.56 | 5.73 | 5.08 | 5.40 | 5.65 | 4.80 | 5.90 |
| `--link` | 6.72 | 6.43 | 6.91 | 5.89 | 6.07 | 5.38 | 5.71 | 5.98 | 5.08 | 6.25 |
| `--success` | 6.85 | 6.55 | 7.04 | 6.00 | 6.18 | 5.48 | 5.82 | 6.09 | 5.18 | 6.36 |
| `--warning` | 6.77 | 6.48 | 6.97 | 5.93 | 6.11 | 5.42 | 5.76 | 6.02 | 5.12 | 6.29 |
| `--info` | 6.84 | 6.55 | 7.04 | 5.99 | 6.17 | 5.47 | 5.81 | 6.08 | 5.17 | 6.36 |
| `--destructive` | 7.27 | 6.96 | 7.48 | 6.37 | 6.56 | 5.81 | 6.18 | 6.46 | 5.50 | 6.76 |

Fill text: `--primary-foreground` on `--primary` 5.59; `--primary-foreground` on `--primary-hover` 6.63; `--selected-foreground` on `--selected` 5.59; `--sidebar-primary-foreground` on `--sidebar-primary` 5.59.

Tint text (minimum per tone): `--success` 4.59; `--warning` 4.57; `--info` 4.58; `--destructive` 4.61; `--destructive-foreground` 4.61.

UI glyphs: `--input` on `--background` 3.83; `--input` on `--card` 3.67; `--input` on `--popover` 3.95; `--tab-edge` on `--muted` 3.46; `--ring` on `--background` 4.78; `--ring` on `--card` 4.58; `--ring` on `--popover` 4.92; `--ring` on `--sidebar` 4.25; `--ring` on `--chrome` 4.06; `--ring` on `--accent` 3.82; `--selected` on `--background` 5.44; `--selected` on `--card` 5.20; `--selected` on `--sidebar` 4.83.

State cues: `--primary` on primary/16% on background 4.31; `--ring` on primary/16% on background 3.79; `--primary` on primary/16% on card 4.14; `--ring` on primary/16% on card 3.64; `--primary` on primary/22% on background 3.93; `--ring` on primary/22% on background 3.45; `--primary` on primary/22% on card 3.78; `--ring` on primary/22% on card 3.32.

Adjusted: `--destructive` oklch(0.5 0.19 27) → oklch(0.472 0.19 27); `--destructive-foreground` oklch(0.5 0.19 27) → oklch(0.404 0.164 27); `--success` oklch(0.47 0.116 155) → oklch(0.45 0.111 155); `--warning` oklch(0.48 0.107 65) → oklch(0.472 0.106 65); `--info` oklch(0.47 0.15 255) → oklch(0.466 0.15 255); `--sidebar-accent` oklch(0.905 0.006 255) → oklch(0.897 0.006 255).

## Gruvbox Dark (`gruvbox-dark`)

| Text token | background | card | popover | secondary | muted | accent | chrome | sidebar | sidebar-accent | mount |
|---|---|---|---|---|---|---|---|---|---|---|
| `--foreground` | 10.74 | 9.56 | 8.45 | 8.45 | 9.56 | 6.43 | 9.56 | 9.56 | 6.43 | 8.45 |
| `--accent-foreground` | 10.74 | 9.56 | 8.45 | 8.45 | 9.56 | 6.43 | 9.56 | 9.56 | 6.43 | 8.45 |
| `--sidebar-foreground` | 10.74 | 9.56 | 8.45 | 8.45 | 9.56 | 6.43 | 9.56 | 9.56 | 6.43 | 8.45 |
| `--muted-foreground` | 7.71 | 6.86 | 6.07 | 6.07 | 6.86 | 4.61 | 6.86 | 6.86 | 4.61 | 6.07 |
| `--link` | 7.63 | 6.79 | 6.01 | 6.01 | 6.79 | 4.57 | 6.79 | 6.79 | 4.57 | 6.01 |
| `--success` | 8.08 | 7.20 | 6.36 | 6.36 | 7.20 | 4.84 | 7.20 | 7.20 | 4.84 | 6.36 |
| `--warning` | 8.68 | 7.73 | 6.83 | 6.83 | 7.73 | 5.20 | 7.73 | 7.73 | 5.20 | 6.83 |
| `--info` | 8.17 | 7.27 | 6.43 | 6.43 | 7.27 | 4.89 | 7.27 | 7.27 | 4.89 | 6.43 |
| `--destructive` | 8.13 | 7.24 | 6.40 | 6.40 | 7.24 | 4.87 | 7.24 | 7.24 | 4.87 | 6.40 |

Fill text: `--primary-foreground` on `--primary` 6.09; `--primary-foreground` on `--primary-hover` 7.06; `--selected-foreground` on `--selected` 6.09; `--sidebar-primary-foreground` on `--sidebar-primary` 6.09.

Tint text (minimum per tone): `--success` 4.57; `--warning` 4.83; `--info` 4.59; `--destructive` 4.59; `--destructive-foreground` 4.58.

UI glyphs: `--input` on `--background` 3.93; `--input` on `--card` 3.50; `--input` on `--popover` 3.10; `--tab-edge` on `--muted` 4.50; `--ring` on `--background` 5.48; `--ring` on `--card` 4.88; `--ring` on `--popover` 4.31; `--ring` on `--sidebar` 4.88; `--ring` on `--chrome` 4.88; `--ring` on `--accent` 3.28; `--selected` on `--background` 5.48; `--selected` on `--card` 4.88; `--selected` on `--sidebar` 4.88.

State cues: `--primary` on primary/8% on background 4.81; `--ring` on primary/8% on background 4.81; `--primary` on primary/8% on card 4.29; `--ring` on primary/8% on card 4.29; `--primary` on primary/12% on background 4.49; `--ring` on primary/12% on background 4.49; `--primary` on primary/12% on card 4.01; `--ring` on primary/12% on card 4.01; `--tab-edge` on input/30% on muted 3.07.

Grouped field text: `--muted-foreground` on input/30% on background 5.13; `--foreground` on input/30% on background 7.15; `--muted-foreground` on input/30% on card 4.68; `--foreground` on input/30% on card 6.52.

Adjusted: `--muted-foreground` oklch(0.69 0.035 76.3) → oklch(0.794 0.035 76.3); `--link` oklch(0.693 0.042 169.8) → oklch(0.785 0.042 169.8); `--destructive` oklch(0.66 0.218 30.4) → oklch(0.82 0.101 30.4); `--success` oklch(0.765 0.158 110.8) → oklch(0.801 0.158 110.8); `--info` oklch(0.693 0.042 169.8) → oklch(0.805 0.042 169.8); `--input` oklch(0.55 0.023 62.6) → oklch(0.614 0.023 62.6); `--destructive-foreground` oklch(0.74 0.153 30.4) → oklch(0.904 0.05 30.4); `--tab-edge` oklch(0.55 0.023 62.6) → oklch(0.678 0.023 62.6).

## Gruvbox Light (`gruvbox-light`)

| Text token | background | card | popover | secondary | muted | accent | chrome | sidebar | sidebar-accent | mount |
|---|---|---|---|---|---|---|---|---|---|---|
| `--foreground` | 10.24 | 9.23 | 10.52 | 8.45 | 9.23 | 6.75 | 8.45 | 9.23 | 6.75 | 8.45 |
| `--accent-foreground` | 10.24 | 9.23 | 10.52 | 8.45 | 9.23 | 6.75 | 8.45 | 9.23 | 6.75 | 8.45 |
| `--sidebar-foreground` | 10.24 | 9.23 | 10.52 | 8.45 | 9.23 | 6.75 | 8.45 | 9.23 | 6.75 | 8.45 |
| `--muted-foreground` | 6.95 | 6.27 | 7.14 | 5.74 | 6.27 | 4.58 | 5.74 | 6.27 | 4.58 | 5.74 |
| `--link` | 6.93 | 6.24 | 7.12 | 5.72 | 6.24 | 4.57 | 5.72 | 6.24 | 4.57 | 5.72 |
| `--success` | 6.96 | 6.27 | 7.15 | 5.74 | 6.27 | 4.59 | 5.74 | 6.27 | 4.59 | 5.74 |
| `--warning` | 6.94 | 6.26 | 7.13 | 5.73 | 6.26 | 4.58 | 5.73 | 6.26 | 4.58 | 5.73 |
| `--info` | 7.05 | 6.35 | 7.24 | 5.82 | 6.35 | 4.65 | 5.82 | 6.35 | 4.65 | 5.82 |
| `--destructive` | 7.62 | 6.87 | 7.82 | 6.29 | 6.87 | 5.02 | 6.29 | 6.87 | 5.02 | 6.29 |

Fill text: `--primary-foreground` on `--primary` 5.82; `--primary-foreground` on `--primary-hover` 6.93; `--selected-foreground` on `--selected` 5.82; `--sidebar-primary-foreground` on `--sidebar-primary` 5.82.

Tint text (minimum per tone): `--success` 4.59; `--warning` 4.57; `--info` 4.58; `--destructive` 4.70; `--destructive-foreground` 4.59.

UI glyphs: `--input` on `--background` 3.40; `--input` on `--card` 3.07; `--input` on `--popover` 3.50; `--tab-edge` on `--muted` 3.07; `--ring` on `--background` 5.82; `--ring` on `--card` 5.24; `--ring` on `--popover` 5.98; `--ring` on `--sidebar` 5.24; `--ring` on `--chrome` 4.80; `--ring` on `--accent` 3.84; `--selected` on `--background` 5.82; `--selected` on `--card` 5.24; `--selected` on `--sidebar` 5.24.

State cues: `--primary` on primary/16% on background 4.59; `--ring` on primary/16% on background 4.59; `--primary` on primary/16% on card 4.17; `--ring` on primary/16% on card 4.17; `--primary` on primary/22% on background 4.18; `--ring` on primary/22% on background 4.18; `--primary` on primary/22% on card 3.82; `--ring` on primary/22% on card 3.82.

Adjusted: `--muted-foreground` oklch(0.55 0.023 62.6) → oklch(0.438 0.023 62.6); `--link` oklch(0.471 0.082 215.8) → oklch(0.431 0.076 215.8); `--success` oklch(0.546 0.112 106.5) → oklch(0.434 0.092 106.5); `--warning` oklch(0.618 0.128 70.7) → oklch(0.442 0.095 70.7); `--info` oklch(0.471 0.082 215.8) → oklch(0.427 0.075 215.8); `--input` oklch(0.619 0.029 67.3) → oklch(0.607 0.029 67.3); `--destructive-foreground` oklch(0.437 0.178 28.3) → oklch(0.373 0.152 28.3); `--tab-edge` oklch(0.619 0.029 67.3) → oklch(0.607 0.029 67.3).

## Nord (`nord`)

| Text token | background | card | popover | secondary | muted | accent | chrome | sidebar | sidebar-accent | mount |
|---|---|---|---|---|---|---|---|---|---|---|
| `--foreground` | 9.72 | 8.73 | 7.83 | 7.83 | 8.73 | 6.26 | 7.83 | 8.73 | 6.70 | 7.83 |
| `--accent-foreground` | 9.72 | 8.73 | 7.83 | 7.83 | 8.73 | 6.26 | 7.83 | 8.73 | 6.70 | 7.83 |
| `--sidebar-foreground` | 9.72 | 8.73 | 7.83 | 7.83 | 8.73 | 6.26 | 7.83 | 8.73 | 6.70 | 7.83 |
| `--muted-foreground` | 7.53 | 6.76 | 6.06 | 6.06 | 6.76 | 4.84 | 6.06 | 6.76 | 5.19 | 6.06 |
| `--link` | 7.18 | 6.44 | 5.78 | 5.78 | 6.44 | 4.62 | 5.78 | 6.44 | 4.94 | 5.78 |
| `--success` | 8.13 | 7.30 | 6.55 | 6.55 | 7.30 | 5.23 | 6.55 | 7.30 | 5.60 | 6.55 |
| `--warning` | 8.01 | 7.19 | 6.45 | 6.45 | 7.19 | 5.16 | 6.45 | 7.19 | 5.52 | 6.45 |
| `--info` | 8.13 | 7.30 | 6.55 | 6.55 | 7.30 | 5.23 | 6.55 | 7.30 | 5.60 | 6.55 |
| `--destructive` | 8.10 | 7.27 | 6.52 | 6.52 | 7.27 | 5.21 | 6.52 | 7.27 | 5.58 | 6.52 |

Fill text: `--primary-foreground` on `--primary` 6.26; `--primary-foreground` on `--primary-hover` 7.18; `--selected-foreground` on `--selected` 6.26; `--sidebar-primary-foreground` on `--sidebar-primary` 6.26.

Tint text (minimum per tone): `--success` 4.59; `--warning` 4.56; `--info` 4.58; `--destructive` 4.60; `--destructive-foreground` 4.56.

UI glyphs: `--input` on `--background` 3.83; `--input` on `--card` 3.44; `--input` on `--popover` 3.09; `--tab-edge` on `--muted` 4.59; `--ring` on `--background` 6.26; `--ring` on `--card` 5.62; `--ring` on `--popover` 5.04; `--ring` on `--sidebar` 5.62; `--ring` on `--chrome` 5.04; `--ring` on `--accent` 4.03; `--selected` on `--background` 6.26; `--selected` on `--card` 5.62; `--selected` on `--sidebar` 5.62.

State cues: `--primary` on primary/8% on background 5.34; `--ring` on primary/8% on background 5.34; `--primary` on primary/8% on card 4.82; `--ring` on primary/8% on card 4.82; `--primary` on primary/12% on background 4.92; `--ring` on primary/12% on background 4.92; `--primary` on primary/12% on card 4.46; `--ring` on primary/12% on card 4.46; `--tab-edge` on input/30% on muted 3.10.

Grouped field text: `--muted-foreground` on input/30% on background 4.94; `--foreground` on input/30% on background 6.38; `--muted-foreground` on input/30% on card 4.57; `--foreground` on input/30% on card 5.90.

Adjusted: `--accent` oklch(0.416 0.032 264.1) → oklch(0.432 0.032 264.1); `--foreground` oklch(0.899 0.016 262.7) → oklch(0.915 0.016 262.7); `--muted-foreground` oklch(0.743 0.023 263.5) → oklch(0.835 0.023 263.5); `--link` oklch(0.775 0.062 217.5) → oklch(0.815 0.062 217.5); `--destructive` oklch(0.606 0.121 15.3) → oklch(0.866 0.072 15.3); `--success` oklch(0.768 0.075 131.1) → oklch(0.852 0.075 131.1); `--info` oklch(0.697 0.059 248.7) → oklch(0.857 0.059 248.7); `--input` oklch(0.452 0.035 264.1) → oklch(0.648 0.035 264.1); `--destructive-foreground` oklch(0.686 0.085 15.3) → oklch(0.954 0.022 15.3); `--tab-edge` oklch(0.452 0.035 264.1) → oklch(0.724 0.035 264.1).

## Dracula (`dracula`)

| Text token | background | card | popover | secondary | muted | accent | chrome | sidebar | sidebar-accent | mount |
|---|---|---|---|---|---|---|---|---|---|---|
| `--foreground` | 13.35 | 12.19 | 11.06 | 11.06 | 12.19 | 8.57 | 14.81 | 14.81 | 11.06 | 11.06 |
| `--accent-foreground` | 13.35 | 12.19 | 11.06 | 11.06 | 12.19 | 8.57 | 14.81 | 14.81 | 11.06 | 11.06 |
| `--sidebar-foreground` | 13.35 | 12.19 | 11.06 | 11.06 | 12.19 | 8.57 | 14.81 | 14.81 | 11.06 | 11.06 |
| `--muted-foreground` | 7.37 | 6.73 | 6.10 | 6.10 | 6.73 | 4.73 | 8.18 | 8.18 | 6.10 | 6.10 |
| `--link` | 7.18 | 6.56 | 5.95 | 5.95 | 6.56 | 4.61 | 7.96 | 7.96 | 5.95 | 5.95 |
| `--success` | 10.39 | 9.48 | 8.60 | 8.60 | 9.48 | 6.66 | 11.52 | 11.52 | 8.60 | 8.60 |
| `--warning` | 8.37 | 7.64 | 6.93 | 6.93 | 7.64 | 5.37 | 9.28 | 9.28 | 6.93 | 6.93 |
| `--info` | 10.31 | 9.41 | 8.54 | 8.54 | 9.41 | 6.61 | 11.43 | 11.43 | 8.54 | 8.54 |
| `--destructive` | 7.68 | 7.01 | 6.36 | 6.36 | 7.01 | 4.93 | 8.52 | 8.52 | 6.36 | 6.36 |

Fill text: `--primary-foreground` on `--primary` 5.91; `--primary-foreground` on `--primary-hover` 6.86; `--selected-foreground` on `--selected` 5.91; `--sidebar-primary-foreground` on `--sidebar-primary` 5.91.

Tint text (minimum per tone): `--success` 5.85; `--warning` 4.92; `--info` 5.70; `--destructive` 4.60; `--destructive-foreground` 4.62.

UI glyphs: `--input` on `--background` 3.75; `--input` on `--card` 3.43; `--input` on `--popover` 3.11; `--tab-edge` on `--muted` 4.48; `--ring` on `--background` 5.91; `--ring` on `--card` 5.39; `--ring` on `--popover` 4.89; `--ring` on `--sidebar` 6.55; `--ring` on `--chrome` 6.55; `--ring` on `--accent` 3.79; `--selected` on `--background` 5.91; `--selected` on `--card` 5.39; `--selected` on `--sidebar` 6.55.

State cues: `--primary` on primary/8% on background 5.13; `--ring` on primary/8% on background 5.13; `--primary` on primary/8% on card 4.70; `--ring` on primary/8% on card 4.70; `--primary` on primary/12% on background 4.77; `--ring` on primary/12% on background 4.77; `--primary` on primary/12% on card 4.37; `--ring` on primary/12% on card 4.37; `--tab-edge` on input/30% on muted 3.07.

Grouped field text: `--muted-foreground` on input/30% on background 4.96; `--foreground` on input/30% on background 8.98; `--muted-foreground` on input/30% on card 4.62; `--foreground` on input/30% on card 8.37.

Adjusted: `--muted-foreground` oklch(0.56 0.08 270.1) → oklch(0.792 0.08 270.1); `--link` oklch(0.742 0.149 301.9) → oklch(0.794 0.125 301.9); `--destructive` oklch(0.682 0.206 24.4) → oklch(0.814 0.104 24.4); `--input` oklch(0.56 0.08 270.1) → oklch(0.612 0.08 270.1); `--destructive-foreground` oklch(0.762 0.141 24.4) → oklch(0.898 0.053 24.4); `--tab-edge` oklch(0.56 0.08 270.1) → oklch(0.68 0.08 270.1).

## Solarized Dark (`solarized-dark`)

| Text token | background | card | popover | secondary | muted | accent | chrome | sidebar | sidebar-accent | mount |
|---|---|---|---|---|---|---|---|---|---|---|
| `--foreground` | 9.32 | 8.69 | 8.07 | 8.07 | 8.69 | 6.29 | 8.07 | 8.69 | 6.29 | 8.07 |
| `--accent-foreground` | 9.32 | 8.69 | 8.07 | 8.07 | 8.69 | 6.29 | 8.07 | 8.69 | 6.29 | 8.07 |
| `--sidebar-foreground` | 9.32 | 8.69 | 8.07 | 8.07 | 8.69 | 6.29 | 8.07 | 8.69 | 6.29 | 8.07 |
| `--muted-foreground` | 7.00 | 6.53 | 6.06 | 6.06 | 6.53 | 4.73 | 6.06 | 6.53 | 4.73 | 6.06 |
| `--link` | 6.76 | 6.30 | 5.85 | 5.85 | 6.30 | 4.56 | 5.85 | 6.30 | 4.56 | 5.85 |
| `--success` | 7.11 | 6.63 | 6.15 | 6.15 | 6.63 | 4.80 | 6.15 | 6.63 | 4.80 | 6.15 |
| `--warning` | 6.90 | 6.43 | 5.97 | 5.97 | 6.43 | 4.66 | 5.97 | 6.43 | 4.66 | 5.97 |
| `--info` | 7.25 | 6.77 | 6.28 | 6.28 | 6.77 | 4.90 | 6.28 | 6.77 | 4.90 | 6.28 |
| `--destructive` | 6.76 | 6.31 | 5.85 | 5.85 | 6.31 | 4.57 | 5.85 | 6.31 | 4.57 | 5.85 |

Fill text: `--primary-foreground` on `--primary` 4.57; `--primary-foreground` on `--primary-hover` 5.33; `--selected-foreground` on `--selected` 4.57; `--sidebar-primary-foreground` on `--sidebar-primary` 4.57.

Tint text (minimum per tone): `--success` 4.60; `--warning` 4.58; `--info` 4.57; `--destructive` 4.60; `--destructive-foreground` 4.61.

UI glyphs: `--input` on `--background` 3.59; `--input` on `--card` 3.35; `--input` on `--popover` 3.11; `--tab-edge` on `--muted` 4.39; `--ring` on `--background` 4.57; `--ring` on `--card` 4.26; `--ring` on `--popover` 3.95; `--ring` on `--sidebar` 4.26; `--ring` on `--chrome` 3.95; `--ring` on `--accent` 3.08; `--selected` on `--background` 4.57; `--selected` on `--card` 4.26; `--selected` on `--sidebar` 4.26.

State cues: `--primary` on primary/8% on background 4.08; `--ring` on primary/8% on background 4.08; `--primary` on primary/8% on card 3.81; `--ring` on primary/8% on card 3.81; `--primary` on primary/12% on background 3.84; `--ring` on primary/12% on background 3.84; `--primary` on primary/12% on card 3.59; `--ring` on primary/12% on card 3.59; `--tab-edge` on input/30% on muted 3.10.

Grouped field text: `--muted-foreground` on input/30% on background 4.88; `--foreground` on input/30% on background 6.49; `--muted-foreground` on input/30% on card 4.62; `--foreground` on input/30% on card 6.14.

Adjusted: `--foreground` oklch(0.698 0.016 196.8) → oklch(0.842 0.016 196.8); `--muted-foreground` oklch(0.654 0.02 205.3) → oklch(0.758 0.02 205.3); `--link` oklch(0.615 0.139 244.9) → oklch(0.747 0.139 244.9); `--primary` oklch(0.615 0.139 244.9) → oklch(0.643 0.139 244.9); `--selected` oklch(0.615 0.139 244.9) → oklch(0.643 0.139 244.9); `--destructive` oklch(0.586 0.206 27.1) → oklch(0.766 0.138 27.1); `--success` oklch(0.644 0.15 118.6) → oklch(0.756 0.15 118.6); `--warning` oklch(0.654 0.133 85.7) → oklch(0.758 0.133 85.7); `--info` oklch(0.615 0.139 244.9) → oklch(0.767 0.127 244.9); `--ring` oklch(0.615 0.139 244.9) → oklch(0.643 0.139 244.9); `--input` oklch(0.523 0.028 219.1) → oklch(0.583 0.028 219.1); `--destructive-foreground` oklch(0.666 0.144 27.1) → oklch(0.834 0.091 27.1); `--tab-edge` oklch(0.523 0.028 219.1) → oklch(0.651 0.028 219.1).

## Solarized Light (`solarized-light`)

| Text token | background | card | popover | secondary | muted | accent | chrome | sidebar | sidebar-accent | mount |
|---|---|---|---|---|---|---|---|---|---|---|
| `--foreground` | 9.24 | 8.69 | 9.24 | 8.13 | 8.69 | 6.80 | 8.13 | 8.13 | 6.54 | 8.13 |
| `--accent-foreground` | 9.24 | 8.69 | 9.24 | 8.13 | 8.69 | 6.80 | 8.13 | 8.13 | 6.54 | 8.13 |
| `--sidebar-foreground` | 9.24 | 8.69 | 9.24 | 8.13 | 8.69 | 6.80 | 8.13 | 8.13 | 6.54 | 8.13 |
| `--muted-foreground` | 6.55 | 6.16 | 6.55 | 5.76 | 6.16 | 4.82 | 5.76 | 5.76 | 4.64 | 5.76 |
| `--link` | 6.48 | 6.09 | 6.48 | 5.71 | 6.09 | 4.77 | 5.71 | 5.71 | 4.59 | 5.71 |
| `--success` | 6.57 | 6.18 | 6.57 | 5.78 | 6.18 | 4.83 | 5.78 | 5.78 | 4.65 | 5.78 |
| `--warning` | 6.50 | 6.11 | 6.50 | 5.72 | 6.11 | 4.78 | 5.72 | 5.72 | 4.60 | 5.72 |
| `--info` | 6.59 | 6.20 | 6.59 | 5.80 | 6.20 | 4.85 | 5.80 | 5.80 | 4.67 | 5.80 |
| `--destructive` | 7.01 | 6.59 | 7.01 | 6.17 | 6.59 | 5.15 | 6.17 | 6.17 | 4.96 | 6.17 |

Fill text: `--primary-foreground` on `--primary` 4.60; `--primary-foreground` on `--primary-hover` 5.45; `--selected-foreground` on `--selected` 4.60; `--sidebar-primary-foreground` on `--sidebar-primary` 4.60.

Tint text (minimum per tone): `--success` 4.62; `--warning` 4.57; `--info` 4.57; `--destructive` 4.59; `--destructive-foreground` 4.58.

UI glyphs: `--input` on `--background` 3.28; `--input` on `--card` 3.08; `--input` on `--popover` 3.28; `--tab-edge` on `--muted` 3.08; `--ring` on `--background` 4.37; `--ring` on `--card` 4.11; `--ring` on `--popover` 4.37; `--ring` on `--sidebar` 3.85; `--ring` on `--chrome` 3.85; `--ring` on `--accent` 3.22; `--selected` on `--background` 4.60; `--selected` on `--card` 4.32; `--selected` on `--sidebar` 4.05.

State cues: `--primary` on primary/16% on background 3.70; `--ring` on primary/16% on background 3.52; `--primary` on primary/16% on card 3.50; `--ring` on primary/16% on card 3.33; `--primary` on primary/22% on background 3.40; `--ring` on primary/22% on background 3.23; `--primary` on primary/22% on card 3.22; `--ring` on primary/22% on card 3.06.

Adjusted: `--foreground` oklch(0.523 0.028 219.1) → oklch(0.379 0.028 219.1); `--muted-foreground` oklch(0.568 0.029 221.9) → oklch(0.46 0.029 221.9); `--link` oklch(0.615 0.139 244.9) → oklch(0.463 0.116 244.9); `--primary` oklch(0.615 0.139 244.9) → oklch(0.543 0.136 244.9); `--selected` oklch(0.615 0.139 244.9) → oklch(0.543 0.136 244.9); `--destructive` oklch(0.586 0.206 27.1) → oklch(0.47 0.191 27.1); `--success` oklch(0.644 0.15 118.6) → oklch(0.456 0.106 118.6); `--warning` oklch(0.654 0.133 85.7) → oklch(0.466 0.095 85.7); `--info` oklch(0.615 0.139 244.9) → oklch(0.459 0.115 244.9); `--ring` oklch(0.615 0.139 244.9) → oklch(0.555 0.139 244.9); `--input` oklch(0.698 0.016 196.8) → oklch(0.626 0.016 196.8); `--destructive-foreground` oklch(0.586 0.206 27.1) → oklch(0.402 0.164 27.1); `--tab-edge` oklch(0.698 0.016 196.8) → oklch(0.626 0.016 196.8).

## Catppuccin Mocha (`catppuccin-mocha`)

| Text token | background | card | popover | secondary | muted | accent | chrome | sidebar | sidebar-accent | mount |
|---|---|---|---|---|---|---|---|---|---|---|
| `--foreground` | 11.35 | 12.14 | 8.70 | 8.70 | 12.14 | 6.31 | 12.14 | 12.14 | 8.70 | 8.70 |
| `--accent-foreground` | 11.35 | 12.14 | 8.70 | 8.70 | 12.14 | 6.31 | 12.14 | 12.14 | 8.70 | 8.70 |
| `--sidebar-foreground` | 11.35 | 12.14 | 8.70 | 8.70 | 12.14 | 6.31 | 12.14 | 12.14 | 8.70 | 8.70 |
| `--muted-foreground` | 8.24 | 8.82 | 6.32 | 6.32 | 8.82 | 4.58 | 8.82 | 8.82 | 6.32 | 6.32 |
| `--link` | 8.22 | 8.80 | 6.31 | 6.31 | 8.80 | 4.57 | 8.80 | 8.80 | 6.31 | 6.31 |
| `--success` | 11.04 | 11.80 | 8.46 | 8.46 | 11.80 | 6.13 | 11.80 | 11.80 | 8.46 | 8.46 |
| `--warning` | 12.89 | 13.79 | 9.89 | 9.89 | 13.79 | 7.16 | 13.79 | 13.79 | 9.89 | 9.89 |
| `--info` | 8.69 | 9.30 | 6.67 | 6.67 | 9.30 | 4.83 | 9.30 | 9.30 | 6.67 | 6.67 |
| `--destructive` | 8.32 | 8.89 | 6.38 | 6.38 | 8.89 | 4.62 | 8.89 | 8.89 | 6.38 | 6.38 |

Fill text: `--primary-foreground` on `--primary` 8.89; `--primary-foreground` on `--primary-hover` 10.22; `--selected-foreground` on `--selected` 8.89; `--sidebar-primary-foreground` on `--sidebar-primary` 8.89.

Tint text (minimum per tone): `--success` 5.73; `--warning` 6.41; `--info` 4.78; `--destructive` 4.64; `--destructive-foreground` 4.58.

UI glyphs: `--input` on `--background` 4.02; `--input` on `--card` 4.29; `--input` on `--popover` 3.08; `--tab-edge` on `--muted` 4.58; `--ring` on `--background` 9.18; `--ring` on `--card` 9.81; `--ring` on `--popover` 7.04; `--ring` on `--sidebar` 9.81; `--ring` on `--chrome` 9.81; `--ring` on `--accent` 5.10; `--selected` on `--background` 7.77; `--selected` on `--card` 8.31; `--selected` on `--sidebar` 8.31.

State cues: `--primary` on primary/8% on background 6.70; `--ring` on primary/8% on background 7.91; `--primary` on primary/8% on card 7.23; `--ring` on primary/8% on card 8.53; `--primary` on primary/12% on background 6.17; `--ring` on primary/12% on background 7.28; `--primary` on primary/12% on card 6.66; `--ring` on primary/12% on card 7.86; `--tab-edge` on input/30% on muted 3.10.

Grouped field text: `--muted-foreground` on input/30% on background 5.58; `--foreground` on input/30% on background 7.67; `--muted-foreground` on input/30% on card 5.96; `--foreground` on input/30% on card 8.20.

Adjusted: `--muted-foreground` oklch(0.751 0.04 273.9) → oklch(0.783 0.04 273.9); `--link` oklch(0.766 0.111 259.9) → oklch(0.782 0.11 259.9); `--destructive` oklch(0.756 0.13 2.8) → oklch(0.8 0.122 2.8); `--input` oklch(0.477 0.034 278.6) → oklch(0.593 0.034 278.6); `--destructive-foreground` oklch(0.836 0.091 2.8) → oklch(0.876 0.07 2.8); `--tab-edge` oklch(0.477 0.034 278.6) → oklch(0.609 0.034 278.6).

## Catppuccin Latte (`catppuccin-latte`)

| Text token | background | card | popover | secondary | muted | accent | chrome | sidebar | sidebar-accent | mount |
|---|---|---|---|---|---|---|---|---|---|---|
| `--foreground` | 8.82 | 8.19 | 8.82 | 7.54 | 8.19 | 6.45 | 8.19 | 8.19 | 6.45 | 8.19 |
| `--accent-foreground` | 8.82 | 8.19 | 8.82 | 7.54 | 8.19 | 6.45 | 8.19 | 8.19 | 6.45 | 8.19 |
| `--sidebar-foreground` | 8.82 | 8.19 | 8.82 | 7.54 | 8.19 | 6.45 | 8.19 | 8.19 | 6.45 | 8.19 |
| `--muted-foreground` | 6.26 | 5.81 | 6.26 | 5.35 | 5.81 | 4.58 | 5.81 | 5.81 | 4.58 | 5.81 |
| `--link` | 6.27 | 5.82 | 6.27 | 5.36 | 5.82 | 4.58 | 5.82 | 5.82 | 4.58 | 5.82 |
| `--success` | 6.24 | 5.79 | 6.24 | 5.33 | 5.79 | 4.56 | 5.79 | 5.79 | 4.56 | 5.79 |
| `--warning` | 6.30 | 5.85 | 6.30 | 5.38 | 5.85 | 4.61 | 5.85 | 5.85 | 4.61 | 5.85 |
| `--info` | 6.33 | 5.87 | 6.33 | 5.40 | 5.87 | 4.62 | 5.87 | 5.87 | 4.62 | 5.87 |
| `--destructive` | 6.69 | 6.21 | 6.69 | 5.71 | 6.21 | 4.89 | 6.21 | 6.21 | 4.89 | 6.21 |

Fill text: `--primary-foreground` on `--primary` 4.57; `--primary-foreground` on `--primary-hover` 5.45; `--selected-foreground` on `--selected` 4.57; `--sidebar-primary-foreground` on `--sidebar-primary` 4.57.

Tint text (minimum per tone): `--success` 4.58; `--warning` 4.64; `--info` 4.63; `--destructive` 4.62; `--destructive-foreground` 4.61.

UI glyphs: `--input` on `--background` 3.34; `--input` on `--card` 3.10; `--input` on `--popover` 3.34; `--tab-edge` on `--muted` 3.10; `--ring` on `--background` 4.46; `--ring` on `--card` 4.14; `--ring` on `--popover` 4.46; `--ring` on `--sidebar` 4.14; `--ring` on `--chrome` 4.14; `--ring` on `--accent` 3.26; `--selected` on `--background` 4.57; `--selected` on `--card` 4.24; `--selected` on `--sidebar` 4.24.

State cues: `--primary` on primary/16% on background 3.68; `--ring` on primary/16% on background 3.59; `--primary` on primary/16% on card 3.44; `--ring` on primary/16% on card 3.35; `--primary` on primary/22% on background 3.38; `--ring` on primary/22% on background 3.30; `--primary` on primary/22% on card 3.17; `--ring` on primary/22% on card 3.09.

Adjusted: `--foreground` oklch(0.435 0.043 279.3) → oklch(0.383 0.043 279.3); `--muted-foreground` oklch(0.547 0.034 279.1) → oklch(0.463 0.034 279.1); `--link` oklch(0.559 0.226 262.1) → oklch(0.475 0.221 262.1); `--primary` oklch(0.559 0.226 262.1) → oklch(0.547 0.226 262.1); `--selected` oklch(0.559 0.226 262.1) → oklch(0.547 0.226 262.1); `--destructive` oklch(0.55 0.216 19.8) → oklch(0.47 0.188 19.8); `--success` oklch(0.625 0.177 140.4) → oklch(0.449 0.146 140.4); `--warning` oklch(0.714 0.149 67.8) → oklch(0.466 0.102 67.8); `--info` oklch(0.648 0.107 212.9) → oklch(0.452 0.079 212.9); `--ring` oklch(0.664 0.175 273.1) → oklch(0.552 0.175 273.1); `--input` oklch(0.708 0.024 274.6) → oklch(0.612 0.024 274.6); `--destructive-foreground` oklch(0.55 0.216 19.8) → oklch(0.402 0.161 19.8); `--tab-edge` oklch(0.708 0.024 274.6) → oklch(0.612 0.024 274.6).

## Tokyo Night (`tokyo-night`)

| Text token | background | card | popover | secondary | muted | accent | chrome | sidebar | sidebar-accent | mount |
|---|---|---|---|---|---|---|---|---|---|---|
| `--foreground` | 10.61 | 9.65 | 9.03 | 9.03 | 9.65 | 7.50 | 11.16 | 11.16 | 8.32 | 9.03 |
| `--accent-foreground` | 10.61 | 9.65 | 9.03 | 9.03 | 9.65 | 7.50 | 11.16 | 11.16 | 8.32 | 9.03 |
| `--sidebar-foreground` | 10.61 | 9.65 | 9.03 | 9.03 | 9.65 | 7.50 | 11.16 | 11.16 | 8.32 | 9.03 |
| `--muted-foreground` | 7.06 | 6.42 | 6.02 | 6.02 | 6.42 | 4.99 | 7.43 | 7.43 | 5.54 | 6.02 |
| `--link` | 6.79 | 6.18 | 5.78 | 5.78 | 6.18 | 4.80 | 7.14 | 7.14 | 5.33 | 5.78 |
| `--success` | 9.35 | 8.50 | 7.96 | 7.96 | 8.50 | 6.61 | 9.83 | 9.83 | 7.33 | 7.96 |
| `--warning` | 8.56 | 7.78 | 7.29 | 7.29 | 7.78 | 6.05 | 9.00 | 9.00 | 6.71 | 7.29 |
| `--info` | 9.97 | 9.06 | 8.49 | 8.49 | 9.06 | 7.05 | 10.48 | 10.48 | 7.82 | 8.49 |
| `--destructive` | 7.08 | 6.44 | 6.03 | 6.03 | 6.44 | 5.00 | 7.44 | 7.44 | 5.55 | 6.03 |

Fill text: `--primary-foreground` on `--primary` 6.79; `--primary-foreground` on `--primary-hover` 7.87; `--selected-foreground` on `--selected` 6.79; `--sidebar-primary-foreground` on `--sidebar-primary` 6.79.

Tint text (minimum per tone): `--success` 5.63; `--warning` 5.27; `--info` 5.88; `--destructive` 4.60; `--destructive-foreground` 4.57.

UI glyphs: `--input` on `--background` 3.60; `--input` on `--card` 3.27; `--input` on `--popover` 3.07; `--tab-edge` on `--muted` 4.33; `--ring` on `--background` 6.79; `--ring` on `--card` 6.18; `--ring` on `--popover` 5.78; `--ring` on `--sidebar` 7.14; `--ring` on `--chrome` 7.14; `--ring` on `--accent` 4.80; `--selected` on `--background` 6.79; `--selected` on `--card` 6.18; `--selected` on `--sidebar` 7.14.

State cues: `--primary` on primary/8% on background 5.98; `--ring` on primary/8% on background 5.98; `--primary` on primary/8% on card 5.39; `--ring` on primary/8% on card 5.39; `--primary` on primary/12% on background 5.56; `--ring` on primary/12% on background 5.56; `--primary` on primary/12% on card 5.01; `--ring` on primary/12% on card 5.01; `--tab-edge` on input/30% on muted 3.09.

Grouped field text: `--muted-foreground` on input/30% on background 5.00; `--foreground` on input/30% on background 7.52; `--muted-foreground` on input/30% on card 4.59; `--foreground` on input/30% on card 6.89.

Adjusted: `--accent` oklch(0.306 0.037 273.2) → oklch(0.334 0.037 273.2); `--muted-foreground` oklch(0.589 0.062 276.6) → oklch(0.729 0.062 276.6); `--destructive` oklch(0.723 0.159 10.3) → oklch(0.747 0.157 10.3); `--input` oklch(0.409 0.055 274.3) → oklch(0.557 0.055 274.3); `--destructive-foreground` oklch(0.803 0.111 10.3) → oklch(0.815 0.106 10.3); `--tab-edge` oklch(0.409 0.055 274.3) → oklch(0.625 0.055 274.3).

## One Dark (`one-dark`)

| Text token | background | card | popover | secondary | muted | accent | chrome | sidebar | sidebar-accent | mount |
|---|---|---|---|---|---|---|---|---|---|---|
| `--foreground` | 9.55 | 8.90 | 7.73 | 8.90 | 8.90 | 6.25 | 10.52 | 10.52 | 8.78 | 8.90 |
| `--accent-foreground` | 9.55 | 8.90 | 7.73 | 8.90 | 8.90 | 6.25 | 10.52 | 10.52 | 8.78 | 8.90 |
| `--sidebar-foreground` | 9.55 | 8.90 | 7.73 | 8.90 | 8.90 | 6.25 | 10.52 | 10.52 | 8.78 | 8.90 |
| `--muted-foreground` | 7.30 | 6.81 | 5.91 | 6.81 | 6.81 | 4.78 | 8.04 | 8.04 | 6.71 | 6.81 |
| `--link` | 7.01 | 6.53 | 5.67 | 6.53 | 6.53 | 4.58 | 7.72 | 7.72 | 6.44 | 6.53 |
| `--success` | 7.94 | 7.40 | 6.43 | 7.40 | 7.40 | 5.20 | 8.75 | 8.75 | 7.30 | 7.40 |
| `--warning` | 8.09 | 7.55 | 6.55 | 7.55 | 7.55 | 5.29 | 8.91 | 8.91 | 7.44 | 7.55 |
| `--info` | 7.92 | 7.38 | 6.41 | 7.38 | 7.38 | 5.18 | 8.72 | 8.72 | 7.28 | 7.38 |
| `--destructive` | 7.88 | 7.35 | 6.38 | 7.35 | 7.35 | 5.16 | 8.68 | 8.68 | 7.24 | 7.35 |

Fill text: `--primary-foreground` on `--primary` 6.50; `--primary-foreground` on `--primary-hover` 7.50; `--selected-foreground` on `--selected` 6.50; `--sidebar-primary-foreground` on `--sidebar-primary` 6.50.

Tint text (minimum per tone): `--success` 4.59; `--warning` 4.67; `--info` 4.57; `--destructive` 4.58; `--destructive-foreground` 4.58.

UI glyphs: `--input` on `--background` 3.81; `--input` on `--card` 3.55; `--input` on `--popover` 3.08; `--tab-edge` on `--muted` 4.56; `--ring` on `--background` 4.69; `--ring` on `--card` 4.37; `--ring` on `--popover` 3.80; `--ring` on `--sidebar` 5.16; `--ring` on `--chrome` 5.16; `--ring` on `--accent` 3.07; `--selected` on `--background` 5.91; `--selected` on `--card` 5.51; `--selected` on `--sidebar` 6.50.

State cues: `--primary` on primary/8% on background 5.13; `--ring` on primary/8% on background 4.07; `--primary` on primary/8% on card 4.79; `--ring` on primary/8% on card 3.80; `--primary` on primary/12% on background 4.76; `--ring` on primary/12% on background 3.78; `--primary` on primary/12% on card 4.45; `--ring` on primary/12% on card 3.53; `--tab-edge` on input/30% on muted 3.09.

Grouped field text: `--muted-foreground` on input/30% on background 4.87; `--foreground` on input/30% on background 6.37; `--muted-foreground` on input/30% on card 4.61; `--foreground` on input/30% on card 6.04.

Adjusted: `--accent` oklch(0.386 0.024 265.7) → oklch(0.402 0.024 265.7); `--sidebar-accent` oklch(0.313 0.021 265.9) → oklch(0.317 0.021 265.9); `--foreground` oklch(0.762 0.02 263) → oklch(0.874 0.02 263); `--muted-foreground` oklch(0.629 0.023 264.4) → oklch(0.793 0.023 264.4); `--link` oklch(0.73 0.121 245.3) → oklch(0.778 0.12 245.3); `--destructive` oklch(0.671 0.145 17) → oklch(0.827 0.096 17); `--success` oklch(0.768 0.11 133) → oklch(0.808 0.11 133); `--info` oklch(0.73 0.121 245.3) → oklch(0.814 0.099 245.3); `--ring` oklch(0.656 0.182 262.7) → oklch(0.676 0.17 262.7); `--input` oklch(0.498 0.022 262.9) → oklch(0.618 0.022 262.9); `--destructive-foreground` oklch(0.751 0.102 17) → oklch(0.911 0.045 17); `--tab-edge` oklch(0.498 0.022 262.9) → oklch(0.682 0.022 262.9).

## Rosé Pine (`rose-pine`)

| Text token | background | card | popover | secondary | muted | accent | chrome | sidebar | sidebar-accent | mount |
|---|---|---|---|---|---|---|---|---|---|---|
| `--foreground` | 13.41 | 12.52 | 11.50 | 11.50 | 12.52 | 7.93 | 12.52 | 12.52 | 10.63 | 11.50 |
| `--accent-foreground` | 13.41 | 12.52 | 11.50 | 11.50 | 12.52 | 7.93 | 12.52 | 12.52 | 10.63 | 11.50 |
| `--sidebar-foreground` | 13.41 | 12.52 | 11.50 | 11.50 | 12.52 | 7.93 | 12.52 | 12.52 | 10.63 | 11.50 |
| `--muted-foreground` | 7.75 | 7.24 | 6.65 | 6.65 | 7.24 | 4.58 | 7.24 | 7.24 | 6.15 | 6.65 |
| `--link` | 8.44 | 7.88 | 7.24 | 7.24 | 7.88 | 4.99 | 7.88 | 7.88 | 6.69 | 7.24 |
| `--success` | 10.38 | 9.69 | 8.90 | 8.90 | 9.69 | 6.14 | 9.69 | 9.69 | 8.23 | 8.90 |
| `--warning` | 10.78 | 10.07 | 9.25 | 9.25 | 10.07 | 6.38 | 10.07 | 10.07 | 8.55 | 9.25 |
| `--info` | 8.44 | 7.88 | 7.24 | 7.24 | 7.88 | 4.99 | 7.88 | 7.88 | 6.69 | 7.24 |
| `--destructive` | 7.74 | 7.23 | 6.64 | 6.64 | 7.23 | 4.58 | 7.23 | 7.23 | 6.14 | 6.64 |

Fill text: `--primary-foreground` on `--primary` 8.44; `--primary-foreground` on `--primary-hover` 9.69; `--selected-foreground` on `--selected` 8.44; `--sidebar-primary-foreground` on `--sidebar-primary` 8.44.

Tint text (minimum per tone): `--success` 6.16; `--warning` 6.39; `--info` 5.23; `--destructive` 4.96; `--destructive-foreground` 4.61.

UI glyphs: `--input` on `--background` 3.60; `--input` on `--card` 3.36; `--input` on `--popover` 3.09; `--tab-edge` on `--muted` 4.30; `--ring` on `--background` 8.44; `--ring` on `--card` 7.88; `--ring` on `--popover` 7.24; `--ring` on `--sidebar` 7.88; `--ring` on `--chrome` 7.88; `--ring` on `--accent` 4.99; `--selected` on `--background` 8.44; `--selected` on `--card` 7.88; `--selected` on `--sidebar` 7.88.

State cues: `--primary` on primary/8% on background 7.33; `--ring` on primary/8% on background 7.33; `--primary` on primary/8% on card 6.79; `--ring` on primary/8% on card 6.79; `--primary` on primary/12% on background 6.76; `--ring` on primary/12% on background 6.76; `--primary` on primary/12% on card 6.24; `--ring` on primary/12% on card 6.24; `--tab-edge` on input/30% on muted 3.09.

Grouped field text: `--muted-foreground` on input/30% on background 5.55; `--foreground` on input/30% on background 9.60; `--muted-foreground` on input/30% on card 5.19; `--foreground` on input/30% on card 8.98.

Adjusted: `--sidebar-accent` oklch(0.271 0.042 289.2) → oklch(0.295 0.042 289.2); `--muted-foreground` oklch(0.654 0.044 291.2) → oklch(0.746 0.044 291.2); `--destructive` oklch(0.698 0.156 4.2) → oklch(0.762 0.15 4.2); `--input` oklch(0.538 0.044 291.4) → oklch(0.55 0.044 291.4); `--destructive-foreground` oklch(0.778 0.109 4.2) → oklch(0.818 0.108 4.2); `--tab-edge` oklch(0.538 0.044 291.4) → oklch(0.61 0.044 291.4).

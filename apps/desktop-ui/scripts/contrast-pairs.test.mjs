/**
 * Contrast of the token pairs the J40 S3 rendered audit found failing (beads astro_plan-gio17, -jtxf8,
 * -ztwu4, -tjvkf, -wxb4t, -z4ibg), in every shipped theme. It reads the generated src/themes.css and
 * measures with its own colour maths, so it checks scripts/themes.mjs instead of trusting it, and it
 * checks that the components still draw each state with the token measured here.
 *
 * Run: node --test scripts/contrast-pairs.test.mjs
 */
import assert from "node:assert/strict"
import { readFileSync } from "node:fs"
import { dirname, join } from "node:path"
import { test } from "node:test"
import { fileURLToPath } from "node:url"

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..")
const read = (path) => readFileSync(join(ROOT, path), "utf8")

/** Each `[data-theme]` block of themes.css: its custom properties and colour scheme. */
function themes() {
  const out = new Map()
  for (const match of read("src/themes.css").matchAll(/\[data-theme="([^"]+)"\]\s*\{([^}]*)\}/g)) {
    const vars = Object.fromEntries([...match[2].matchAll(/--([\w-]+):\s*([^;]+);/g)].map((m) => [m[1], m[2].trim()]))
    const scheme = match[2].match(/color-scheme:\s*(\w+)/)[1]
    out.set(match[1], { vars, scheme })
  }
  return out
}

/** `oklch(L C H)` or `oklch(L C H / A%)` to clipped linear sRGB and alpha (Ottosson's OKLab matrices). */
function parse(value) {
  const m = value.match(/^oklch\(([\d.]+) ([\d.]+) ([\d.]+)(?: \/ ([\d.]+)%)?\)$/)
  assert.ok(m, `not an oklch colour: ${value}`)
  const [L, C, H] = [Number(m[1]), Number(m[2]), (Number(m[3]) * Math.PI) / 180]
  const [a, b] = [C * Math.cos(H), C * Math.sin(H)]
  const l = (L + 0.3963377774 * a + 0.2158037573 * b) ** 3
  const mm = (L - 0.1055613458 * a - 0.0638541728 * b) ** 3
  const s = (L - 0.0894841775 * a - 1.291485548 * b) ** 3
  const rgb = [
    4.0767416621 * l - 3.3077115913 * mm + 0.2309699292 * s,
    -1.2684380046 * l + 2.6097574011 * mm - 0.3413193965 * s,
    -0.0041960863 * l - 0.7034186147 * mm + 1.707614701 * s,
  ].map((v) => Math.min(1, Math.max(0, v)))
  return { rgb, alpha: m[4] === undefined ? 1 : Number(m[4]) / 100 }
}

const gamma = (x) => (x <= 0.0031308 ? 12.92 * x : 1.055 * x ** (1 / 2.4) - 0.055)
const linear = (x) => (x <= 0.04045 ? x / 12.92 : ((x + 0.055) / 1.055) ** 2.4)
/** A colour painted over an opaque linear-sRGB base, blended in gamma space as the browser does. */
const over = ({ rgb, alpha }, base) => rgb.map((v, i) => linear(gamma(v) * alpha + gamma(base[i]) * (1 - alpha)))
const luminance = ([r, g, b]) => 0.2126 * r + 0.7152 * g + 0.0722 * b
const ratio = (x, y) => {
  const [hi, lo] = [luminance(x), luminance(y)].sort((p, q) => q - p)
  return (hi + 0.05) / (lo + 0.05)
}

/** Unrounded contrast of token `fg` over `bg` composited on white, under `layers` ([token, alpha] painted in order). */
function pair(vars, fg, bg, layers = []) {
  let under = over(parse(vars[bg]), [1, 1, 1])
  for (const [token, alpha] of layers) under = over({ ...parse(vars[token]), alpha }, under)
  return ratio(over(parse(vars[fg]), under), under)
}

/** Selected-row tint per scheme, as components/ui/table.tsx paints it at rest and on hover. */
const ROW_TINT = { light: { rest: 0.16, hover: 0.22 }, dark: { rest: 0.08, hover: 0.12 } }
/** The selected tab segment's fill (components/ui/tabs.tsx): `--background` in light, `--input` at 30% over the `--muted` list in dark. */
const SEGMENT_ALPHA = 0.3
const SEGMENT = { light: ["background", []], dark: ["muted", [["input", SEGMENT_ALPHA]]] }

/** Backdrops that depend on the scheme: [token, layers]. A selected row paints the row tint over the page or a card (pinned cells). */
const row = (bg, state) => (scheme) => [bg, [["primary", ROW_TINT[scheme][state]]]]
const segment = (scheme) => SEGMENT[scheme]
/**
 * A grouped field (components/ui/input-group.tsx, used by the pickers' ComboboxInput): its control is
 * transparent, so its text sits on the group's fill: none in light, `--input` at 30% in dark, over the page or a card.
 */
const GROUPED_ALPHA = 0.3
const grouped = (bg) => (scheme) => [bg, scheme === "dark" ? [["input", GROUPED_ALPHA]] : []]

/** [bead, what, fg, on, floor]; `on` is a backdrop token, or a function of the scheme for a composited one. */
const PAIRS = [
  ["gio17", "primary button text on hover", "primary-foreground", "primary-hover", 4.5],
  ["gio17", "primary button text at rest", "primary-foreground", "primary", 4.5],
  ["jtxf8", "section nav current fill on the page", "selected", "background", 3],
  ["jtxf8", "section nav current fill on the sidebar", "selected", "sidebar", 3],
  ["jtxf8", "section nav current text", "selected-foreground", "selected", 4.5],
  ["ztwu4", "current table row bar on the row fill", "ring", "accent", 3],
  ["ztwu4", "current row bar on a selected row (page)", "ring", row("background", "rest"), 3],
  ["ztwu4", "current row bar on a selected row (card)", "ring", row("card", "rest"), 3],
  ["tjvkf", "selected segment border on the tab list", "tab-edge", "muted", 3],
  ["tjvkf", "selected segment border on its own fill, as rendered", "tab-edge", segment, 3],
  ["tjvkf", "grouped field placeholder on the page", "muted-foreground", grouped("background"), 4.5],
  ["tjvkf", "grouped field placeholder on a card", "muted-foreground", grouped("card"), 4.5],
  ["tjvkf", "grouped field value on the page", "foreground", grouped("background"), 4.5],
  ["tjvkf", "grouped field value on a card", "foreground", grouped("card"), 4.5],
  ["wxb4t", "unselected tab label on the tab list", "muted-foreground", "muted", 4.5],
  ["wxb4t", "unselected tab label on the page", "muted-foreground", "background", 4.5],
  ["wxb4t", "selected tab label on its own fill, as rendered", "foreground", segment, 4.5],
  ["z4ibg", "checked checkbox on a selected row (page)", "primary", row("background", "rest"), 3],
  ["z4ibg", "checked checkbox on a hovered selected row (page)", "primary", row("background", "hover"), 3],
  ["z4ibg", "checked checkbox on a selected row (card)", "primary", row("card", "rest"), 3],
  ["z4ibg", "checked checkbox on a hovered selected row (card)", "primary", row("card", "hover"), 3],
  // The Moon penalty ramp anchors (index.css) alias these tokens; the strip paints them on the page and on cards.
  ...["success", "warning", "destructive", "muted-foreground"].flatMap((token) => ["background", "card"].map((on) => ["p274p", `Moon penalty ramp ${token} on ${on}`, token, on, 3])),
]

/** The Planned calendar's window colours (astro_plan-wht8p), read from the component, on its cell and its bar's track. */
test("NightWeek's window colours reach 3:1 on the cell and the track in the light and dark themes", () => {
  const source = read("src/components/domain/night-calendar.tsx")
  const list = source.match(/export const WEEK_COLOURS = \[([^\]]*)\]/)
  assert.ok(list, "WEEK_COLOURS is in night-calendar.tsx")
  const colours = [...list[1].matchAll(/"bg-([\w-]+)"/g)].map((m) => m[1])
  assert.ok(colours.length > 0, "WEEK_COLOURS lists at least one colour")
  assert.match(source, /data-week-track="" className="[^"]*\bbg-muted\b/, "the bar's track is --muted")
  const all = themes()
  const misses = []
  for (const id of ["platevault-light", "platevault-dark"]) {
    const { vars } = all.get(id)
    for (const colour of colours) {
      for (const on of ["background", "card", "muted"]) {
        const value = pair(vars, colour, on)
        if (value < 3) misses.push(`${id}: --${colour} on --${on} = ${value.toFixed(2)} < 3`)
      }
    }
  }
  assert.deepEqual(misses, [])
})

test("every shipped theme is in themes.css", () => {
  const ids = read("src/app/themes.ts").matchAll(/\{ id: "([^"]+)"/g)
  const have = themes()
  for (const [, id] of ids) assert.ok(have.has(id), `${id} has no [data-theme] block`)
})

for (const [id, { vars, scheme }] of themes()) {
  test(`${id}: J40 S3 token pairs meet their floors`, () => {
    const misses = []
    for (const [bead, what, fg, on, floor] of PAIRS) {
      const [bg, layers] = typeof on === "function" ? on(scheme) : [on, []]
      const tokens = [fg, bg, ...layers.map(([token]) => token)]
      const where = [bg, ...layers.map(([token, alpha]) => `${token}/${alpha * 100}%`)].join(" + ")
      if (tokens.some((token) => !vars[token])) {
        misses.push(`${bead} ${what}: one of --${tokens.join(", --")} is missing`)
        continue
      }
      const value = pair(vars, fg, bg, layers)
      if (value < floor) misses.push(`${bead} ${what}: --${fg} on ${where} = ${value.toFixed(4)} < ${floor}`)
    }
    assert.deepEqual(misses, [])
  })
}

test("components draw each audited state with the token measured above", () => {
  const button = read("src/components/ui/button.tsx")
  assert.match(button, /hover:bg-\(--primary-hover\)/, "gio17: the primary button hovers on --primary-hover")
  assert.doesNotMatch(button, /var\(--primary\),white/, "gio17: no white mix on the primary hover")

  const table = read("src/components/ui/table.tsx")
  const dataTable = read("src/components/app/data-table.tsx")
  for (const [name, src] of [["table.tsx", table], ["data-table.tsx", dataTable]]) {
    assert.doesNotMatch(src, /current=true\][^"]*inset_2px_0_0_var\(--primary\)/, `ztwu4: ${name} draws the current-row bar in --ring`)
  }
  assert.match(table, /aria-\[current=true\]:shadow-\[inset_2px_0_0_var\(--ring\)\]/, "ztwu4: current-row bar is --ring")
  const pct = (alpha) => Math.round(alpha * 100)
  const { light, dark } = ROW_TINT
  assert.ok(table.includes(`"data-selected:bg-primary/${pct(light.rest)} dark:data-selected:bg-primary/${pct(dark.rest)}"`), "z4ibg: the selected-row tint matches ROW_TINT")
  assert.ok(table.includes(`"data-selected:hover:not-aria-[current=true]:bg-primary/${pct(light.hover)} `), "z4ibg: the light hover tint matches ROW_TINT")
  assert.ok(table.includes(` dark:data-selected:hover:not-aria-[current=true]:bg-primary/${pct(dark.hover)} `), "z4ibg: the dark hover tint matches ROW_TINT")
  const rowBg = [...table.matchAll(/data-selected:(?:hover:not-aria-\[current=true\]:)?\[--row-bg:color-mix\(in_oklab,var\(--primary\)_(\d+)%/g)].map((m) => Number(m[1]))
  assert.deepEqual(rowBg.sort((p, q) => p - q), [light.rest, light.hover, dark.rest, dark.hover].map(pct).sort((p, q) => p - q), "z4ibg: pinned cells paint ROW_TINT")
  assert.match(table, /aria-\[current=true\]:not-data-selected:bg-accent/, "z4ibg: a selected current row keeps its tint, so no checked box sits on --accent")
  assert.match(table, /aria-\[current=true\]:not-data-selected:\[--row-bg:var\(--accent\)\]/, "z4ibg: pinned cells of a selected current row keep the tint")

  const tabs = read("src/components/ui/tabs.tsx")
  assert.doesNotMatch(tabs, /text-foreground\/60/, "wxb4t: unselected tabs use --muted-foreground")
  assert.match(tabs, /(^|[\s"])data-active:border-\(--tab-edge\)/, "tjvkf: the selected segment carries a --tab-edge border in every scheme")
  assert.match(tabs, /(^|[\s"])data-active:bg-background /, "tjvkf: the light segment fills with --background, as SEGMENT")
  assert.ok(tabs.includes(` dark:data-active:bg-input/${SEGMENT_ALPHA * 100} `), "tjvkf: the dark segment fills with --input at SEGMENT_ALPHA")
  assert.match(tabs, /default: "bg-muted"/, "tjvkf: the tab list the segment sits on is --muted")

  const group = read("src/components/ui/input-group.tsx")
  assert.ok(group.includes(` dark:bg-input/${GROUPED_ALPHA * 100} `), "tjvkf: the dark grouped field fills with --input at GROUPED_ALPHA")
  assert.match(group, /data-slot="input-group-control"[\s\S]*?bg-transparent[^"]*dark:bg-transparent/, "tjvkf: the grouped control is transparent, so its text sits on the group fill")
  assert.match(read("src/components/ui/input.tsx"), /placeholder:text-muted-foreground/, "tjvkf: placeholders are --muted-foreground")
})

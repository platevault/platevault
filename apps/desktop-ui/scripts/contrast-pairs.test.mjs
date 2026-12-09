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

/** Unrounded contrast of token `fg` (optionally at `alpha`) over `bg`, each composited on white. */
function pair(vars, fg, bg, { tint } = {}) {
  const base = over(parse(vars[bg]), [1, 1, 1])
  const under = tint === undefined ? base : over({ ...parse(vars[tint.token]), alpha: tint.alpha }, base)
  return ratio(over(parse(vars[fg]), under), under)
}

/** Selected-row tint per scheme, as components/ui/table.tsx paints it (`bg-primary/16`, `dark:bg-primary/12`). */
const ROW_TINT = { light: 0.16, dark: 0.12 }

/** [bead, what, fg, bg, floor, tint?] */
const PAIRS = [
  ["gio17", "primary button text on hover", "primary-foreground", "primary-hover", 4.5],
  ["gio17", "primary button text at rest", "primary-foreground", "primary", 4.5],
  ["jtxf8", "section nav current fill on the page", "selected", "background", 3],
  ["jtxf8", "section nav current fill on the sidebar", "selected", "sidebar", 3],
  ["jtxf8", "section nav current text", "selected-foreground", "selected", 4.5],
  ["ztwu4", "current table row bar on the row fill", "ring", "accent", 3],
  ["tjvkf", "selected segment border on the tab list", "input", "muted", 3],
  ["tjvkf", "selected segment border on its own fill", "input", "background", 3],
  ["wxb4t", "unselected tab label on the tab list", "muted-foreground", "muted", 4.5],
  ["wxb4t", "unselected tab label on the page", "muted-foreground", "background", 4.5],
  ["z4ibg", "checked checkbox on a selected row (page)", "primary", "background", 3, "row"],
  ["z4ibg", "checked checkbox on a selected row (card)", "primary", "card", 3, "row"],
]

test("every shipped theme is in themes.css", () => {
  const ids = read("src/app/themes.ts").matchAll(/\{ id: "([^"]+)"/g)
  const have = themes()
  for (const [, id] of ids) assert.ok(have.has(id), `${id} has no [data-theme] block`)
})

for (const [id, { vars, scheme }] of themes()) {
  test(`${id}: J40 S3 token pairs meet their floors`, () => {
    const misses = []
    for (const [bead, what, fg, bg, floor, tint] of PAIRS) {
      if (!vars[fg] || !vars[bg]) {
        misses.push(`${bead} ${what}: --${fg} or --${bg} is missing`)
        continue
      }
      const value = pair(vars, fg, bg, tint === "row" ? { tint: { token: "primary", alpha: ROW_TINT[scheme] } } : undefined)
      if (value < floor) misses.push(`${bead} ${what}: --${fg} on --${bg} = ${value.toFixed(4)} < ${floor}`)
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
  assert.match(table, /"data-selected:bg-primary\/16 dark:data-selected:bg-primary\/12"/, "z4ibg: the selected-row tint matches ROW_TINT")

  const tabs = read("src/components/ui/tabs.tsx")
  assert.doesNotMatch(tabs, /text-foreground\/60/, "wxb4t: unselected tabs use --muted-foreground")
  assert.match(tabs, /(^|[\s"])data-active:border-input/, "tjvkf: the selected segment carries a --input border in every scheme")
})

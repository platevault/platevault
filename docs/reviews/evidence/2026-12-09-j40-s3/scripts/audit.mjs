// Main pass: per page, one element per distinct look, measured in default, hover and keyboard-focus states.
// Run: see README.md. Writes rows.json and a-*.png to the evidence folder.
import { chromium, open as openPage, writeJson, out } from "./lib.mjs"
const THEMES = ["platevault-dark", "platevault-light"]
const rows = [], sweeps = []
const b = await chromium.launch()

// Tag representatives in the page: one element per distinct look (class signature) for each selector, visible ones only.
const TAG = `(([sel, max, scope]) => {
  const root = scope ? document.querySelector(scope) : document
  const els = [...root.querySelectorAll(sel)].filter((e) => { const r = e.getBoundingClientRect(); return r.width > 2 && r.height > 2 && getComputedStyle(e).visibility !== "hidden" })
  const seen = new Map()
  for (const e of els) { const sig = [...e.classList].filter((c) => !c.includes(":") || c.startsWith("hover:") || c.startsWith("aria-") || c.startsWith("data-")).sort().join(" ") + "|" + (e.matches(":disabled,[aria-disabled=true],[data-disabled]") ? "D" : "") ; if (!seen.has(sig)) seen.set(sig, e) }
  const out = []; let i = 0
  for (const e of [...seen.values()].slice(0, max)) { const id = "p" + Math.random().toString(36).slice(2, 8); e.setAttribute("data-probe", id); out.push({ id, label: (e.getAttribute("aria-label") || e.textContent || "").trim().replace(/\\s+/g, " ").slice(0, 32), disabled: e.matches(":disabled,[aria-disabled=true],[data-disabled]") }) }
  return out
})`

async function measure(p, id, kind) { return p.evaluate(([id, kind]) => { const e = document.querySelector(`[data-probe="${id}"]`); if (!e) return { missing: true }; return window.__M__[kind](e) }, [id, kind]) }
function add(page, element, state, theme, r, note = "") {
  if (!r || r.none || r.missing) return
  const exempt = note.startsWith("exempt")
  rows.push({ page, element, state, theme, fg: r.fg, bg: r.bg, ratio: r.ratio, raw: r.raw, need: exempt ? "exempt" : `${r.need}:1`, pass: exempt ? "n/a" : r.raw >= r.need ? "pass" : "FAIL", note: [r.how, r.adjacent && `vs ${r.adjacent}`, r.vsInner !== undefined && `vs inner ${r.vsInner}`, r.vsOuter !== undefined && `vs outer ${r.vsOuter}`, r.size, note].filter(Boolean).join("; ") })
}
// A state the probe could not reach (the element does not match :hover or :focus-visible) is recorded as unmeasured.
function unmeasured(page, element, state, theme, why) { rows.push({ page, element, state, theme, fg: "-", bg: "-", ratio: "-", raw: null, need: "-", pass: "UNMEASURED", note: why }) }
const open = (theme, route) => openPage(b, theme, route)
// Default, hover and keyboard focus for each tagged representative. `kinds` lists what to measure per state.
async function states(p, page, theme, group, sel, { max = 6, scope, kinds = { default: ["text"], hover: ["text", "fill"], focus: ["ring"] }, disabledToo = true } = {}) {
  const reps = await p.evaluate(new Function("a", `return (${TAG})(a)`), [sel, max, scope])
  for (const r of reps) {
    const name = `${group}${r.label ? ` "${r.label}"` : ""}`
    if (r.disabled) { if (disabledToo) { add(page, name, "disabled", theme, await measure(p, r.id, "text"), "exempt: inactive control (1.4.3)"); add(page, name, "disabled", theme, await measure(p, r.id, "border"), "exempt: inactive control (1.4.11)") } continue }
    const loc = p.locator(`[data-probe="${r.id}"]`)
    await loc.scrollIntoViewIfNeeded().catch(() => {})
    await p.mouse.move(2, 2); await p.waitForTimeout(50)
    for (const k of kinds.default || []) add(page, name, "default", theme, await measure(p, r.id, k))
    if (kinds.hover) {
      await loc.hover({ timeout: 2000 }).catch(() => {}); await p.waitForTimeout(80)
      const hov = await p.evaluate((id) => document.querySelector(`[data-probe="${id}"]`)?.matches(":hover"), r.id)
      if (!hov) unmeasured(page, name, "hover", theme, "element does not match :hover after pointer move (covered or not hoverable)")
      else for (const k of kinds.hover) add(page, name, "hover", theme, await measure(p, r.id, k))
      await p.mouse.move(2, 2)
    }
    if (kinds.focus) {
      await p.keyboard.press("Shift"); await loc.focus().catch(() => {}); await p.waitForTimeout(80)
      const fv = await p.evaluate((id) => document.querySelector(`[data-probe="${id}"]`)?.matches(":focus-visible"), r.id)
      if (!fv) unmeasured(page, name, "focus", theme, "element does not match :focus-visible after focus()")
      else for (const k of kinds.focus) { const m = await measure(p, r.id, k); if (m.none) rows.push({ page, element: name, state: "focus", theme, fg: "-", bg: "-", ratio: "-", raw: null, need: "3:1", pass: "FAIL", note: "focus-visible but no outline or ring drawn on the element" }); else add(page, name, "focus", theme, m) }
      await p.evaluate(() => document.activeElement?.blur())
    }
  }
}
// Every visible text leaf, grouped by colour pair: the worst pair per page and every failing pair.
async function sweep(p, page, theme, scope = "body") {
  const r = await p.evaluate((scope) => {
    const map = new Map()
    for (const e of document.querySelector(scope).querySelectorAll("*")) {
      if (![...e.childNodes].some((n) => n.nodeType === 3 && n.textContent.trim())) continue
      const b = e.getBoundingClientRect(); if (b.width < 1 || b.height < 1 || getComputedStyle(e).visibility === "hidden") continue
      if (e.closest("[aria-hidden=true],[inert]")) continue
      const t = window.__M__.text(e); const dis = !!e.closest(":disabled,[aria-disabled=true],[data-disabled]")
      const k = `${t.fg}|${t.bg}|${t.need}|${dis}`; const v = map.get(k) || { ...t, n: 0, ex: e.textContent.trim().slice(0, 28), dis }; v.n++; map.set(k, v)
    }
    return [...map.values()]
  }, scope)
  sweeps.push({ page, theme, pairs: r.length, elements: r.reduce((a, x) => a + x.n, 0), fails: r.filter((x) => !x.dis && x.ratio < x.need), min: r.filter((x) => !x.dis).sort((a, b) => a.ratio - b.ratio)[0] })
}

for (const theme of THEMES) {
  // Sessions: the shell, the list and its controls.
  let p = await open(theme, "/sessions")
  await sweep(p, "Sessions", theme)
  await states(p, "Shell", theme, "Nav link", "[data-nav-link]:not([aria-current])", { max: 1, kinds: { default: ["text"], hover: ["text", "fill"], focus: ["ring"] } })
  await states(p, "Shell", theme, "Nav link current", "[data-nav-link][aria-current=page]", { max: 1, kinds: { default: ["text", "fill"], hover: ["text"], focus: ["ring"] } })
  await states(p, "Shell", theme, "Nav count badge", "[data-count-badge]", { max: 3, kinds: { default: ["text", "fill"] } })
  await states(p, "Shell", theme, "Toolbar button", "[data-chrome] [data-slot=button], [data-palette-trigger]", { max: 5, kinds: { default: ["text", "border"], hover: ["text", "fill"], focus: ["ring"] } })
  await states(p, "Shell", theme, "Status bar item", "footer button, footer a, [data-status-bar] button", { max: 4, kinds: { default: ["text"], hover: ["text", "fill"], focus: ["ring"] } })
  await states(p, "Sessions", theme, "Search input", "main [data-slot=input]", { max: 1, kinds: { default: ["text", "border"], focus: ["ring", "border"] } })
  await states(p, "Sessions", theme, "Filter button", "main [data-slot=button]", { max: 4, kinds: { default: ["text", "fill"], hover: ["text", "fill"], focus: ["ring"] } })
  await states(p, "Sessions", theme, "Table row", "main [data-slot=table-row][data-row]", { max: 2, kinds: { default: ["text"], hover: ["text", "fill"], focus: ["ring"] } })
  await states(p, "Sessions", theme, "Availability status", "main [data-status]", { max: 4, kinds: { default: ["text"] } })
  // placeholder text
  add("Sessions", "Search placeholder", "default", theme, await p.evaluate(() => { const e = document.querySelector("main [data-slot=input]"); const ph = getComputedStyle(e, "::placeholder").color; const M = window.__M__; const bg = M.rgba ? null : null; const s = document.createElement("span"); s.style.color = ph; s.textContent = "x"; e.parentElement.appendChild(s); const r = M.text(s); s.remove(); return r }))
  await p.screenshot({ path: out(`a-sessions-${theme}.png`) }); await p.close()

  // Settings > Locations: table with status chips, low-space warning, row actions.
  p = await open(theme, "/settings/locations")
  await sweep(p, "Settings > Locations", theme)
  await states(p, "Settings > Locations", theme, "Settings nav link", "[data-nav-link]:not([aria-current])", { max: 1, scope: "main", kinds: { default: ["text"], hover: ["text", "fill"], focus: ["ring"] } })
  await states(p, "Settings > Locations", theme, "Settings nav current", "main [aria-current=page]", { max: 1, kinds: { default: ["text", "fill"] } })
  await states(p, "Settings > Locations", theme, "Status chip", "main [data-status], main [data-slot=badge]", { max: 8, kinds: { default: ["text", "fill"] } })
  await p.screenshot({ path: out(`a-locations-${theme}.png`) }); await p.close()

  // Settings > Appearance: radios, switches, selects.
  p = await open(theme, "/settings/appearance")
  await sweep(p, "Settings > Appearance", theme)
  await states(p, "Settings > Appearance", theme, "Radio", "main [data-slot=radio-group-item]", { max: 3, kinds: { default: ["border", "fill"], hover: ["border"], focus: ["ring"] } })
  await states(p, "Settings > Appearance", theme, "Switch", "main [data-slot=switch]", { max: 3, kinds: { default: ["fill", "border"], focus: ["ring"] } })
  await states(p, "Settings > Appearance", theme, "Select", "main [data-slot=select-trigger]", { max: 2, kinds: { default: ["text", "border"], hover: ["fill"], focus: ["ring"] } })
  await p.screenshot({ path: out(`a-appearance-${theme}.png`) }); await p.close()

  // Home: dashboard boxes and their status text.
  p = await open(theme, "/")
  await sweep(p, "Home", theme)
  await states(p, "Home", theme, "Row action button", "main [data-slot=button]", { max: 3, kinds: { default: ["text"], hover: ["text", "fill"], focus: ["ring"] } })
  await p.close()

  // Design system: the rendered component catalogue (real components, fixture data).
  p = await open(theme, "/design-system")
  await sweep(p, "Design system", theme, "main")
  const DS = "Design system"
  await states(p, DS, theme, "Button", "main [data-slot=button]", { max: 14, kinds: { default: ["text", "fill"], hover: ["text", "fill"], focus: ["ring"] } })
  await states(p, DS, theme, "Link", "main a[data-slot]:not([data-night]):not([data-step])", { max: 4, kinds: { default: ["text"], hover: ["text"], focus: ["ring"] } })
  await states(p, DS, theme, "Badge", "main [data-slot=badge]", { max: 40, kinds: { default: ["text", "fill", "border"] } })
  await states(p, DS, theme, "Pill / chip", "main [data-pill]", { max: 10, kinds: { default: ["text", "fill", "border"] } })
  await states(p, DS, theme, "Chip remove", "main [data-chip-remove]", { max: 1, kinds: { default: ["text"], hover: ["text", "fill"], focus: ["ring"] } })
  await states(p, DS, theme, "Count badge", "main [data-count-badge]", { max: 6, kinds: { default: ["text", "fill"] } })
  for (const st of ["done", "current", "later"]) await states(p, DS, theme, `Stage pip ${st}`, `main [data-pip][data-state=${st}]`, { max: 5, kinds: { default: ["fill", "border", "ring"] } })
  await states(p, DS, theme, "Goal bar segment", "main [data-goal-bar] [data-segment]", { max: 3, kinds: { default: ["fill"] } })
  await states(p, DS, theme, "Table row selected", "main [data-slot=table-row][data-selected]", { max: 2, kinds: { default: ["text", "fill"], hover: ["text", "fill"], focus: ["ring"] } })
  await states(p, DS, theme, "Table row current", "main [data-current]:not([data-step])", { max: 2, kinds: { default: ["text", "fill"] } })
  await states(p, DS, theme, "Table row", "main [data-slot=table-row][data-row]:not([data-selected])", { max: 2, kinds: { default: ["text"], hover: ["text", "fill"], focus: ["ring"] } })
  await states(p, DS, theme, "Step", "main [data-step-strip] [data-step]", { max: 6, kinds: { default: ["text"], hover: ["text"], focus: ["ring"] } })
  await states(p, DS, theme, "Calendar night", "main [data-night]", { max: 3, kinds: { default: ["text"], hover: ["fill"], focus: ["ring"] } })
  await states(p, DS, theme, "Checkbox", "main [data-slot=checkbox]", { max: 4, kinds: { default: ["border", "fill"], hover: ["border"], focus: ["ring"] } })
  await states(p, DS, theme, "Switch", "main [data-slot=switch]", { max: 4, kinds: { default: ["fill", "border"], focus: ["ring"] } })
  await states(p, DS, theme, "Radio", "main [data-slot=radio-group-item]", { max: 3, kinds: { default: ["border", "fill"], focus: ["ring"] } })
  await states(p, DS, theme, "Toggle", "main [data-slot=toggle-group-item], main [data-slot=toggle]", { max: 6, kinds: { default: ["text", "fill"], hover: ["text", "fill"], focus: ["ring"] } })
  await states(p, DS, theme, "Tab", "main [role=tab]", { max: 4, kinds: { default: ["text", "fill"], hover: ["text"], focus: ["ring"] } })
  await states(p, DS, theme, "Input", "main [data-slot=input], main [data-slot=textarea]", { max: 6, kinds: { default: ["text", "border"], hover: ["border"], focus: ["ring", "border"] } })
  await states(p, DS, theme, "Select trigger", "main [data-slot=select-trigger]", { max: 3, kinds: { default: ["text", "border"], focus: ["ring"] } })
  await states(p, DS, theme, "Slider", "main [data-slot=slider-track], main [data-slot=slider-range], main [data-slot=slider-thumb]", { max: 3, kinds: { default: ["fill", "border"] } })
  await states(p, DS, theme, "Alert", "main [data-slot=alert]", { max: 5, kinds: { default: ["text", "border"] } })
  await states(p, DS, theme, "Kbd", "[data-slot=kbd]", { max: 2, kinds: { default: ["text", "fill"] } })
  await p.close()
}
await b.close()
writeJson("rows.json", { rows, sweeps })
console.log(rows.length, "rows;", rows.filter((r) => r.pass === "FAIL").length, "fail;", rows.filter((r) => r.pass === "UNMEASURED").length, "unmeasured")

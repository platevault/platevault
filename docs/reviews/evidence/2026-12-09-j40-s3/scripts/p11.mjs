import fs from "node:fs"
import { chromium, MOCK, MEAS, BASE, out as outPath } from "./lib.mjs"
const mock = MOCK, meas = MEAS
const b = await chromium.launch(); const out = []
for (const theme of ["nord", "catppuccin-latte", "solarized-light"]) for (const r of ["/", "/sessions"]) {
  const p = await b.newPage({ viewport: { width: 1280, height: 900 } }); await p.addInitScript(mock.replaceAll("platevault-dark", theme)); await p.addInitScript(meas)
  await p.goto(`${BASE}?theme=${theme}#${r}`); await p.waitForSelector("main"); await p.waitForTimeout(2000)
  const res = await p.evaluate(() => { const M = window.__M__, map = new Map()
    for (const e of document.body.querySelectorAll("*")) { if (![...e.childNodes].some((n) => n.nodeType === 3 && n.textContent.trim())) continue; const bb = e.getBoundingClientRect(); if (bb.width < 1 || e.closest("[aria-hidden=true],:disabled,[aria-disabled=true],[data-disabled]")) continue; const t = M.text(e); const k = `${t.fg}|${t.bg}|${t.need}`; const v = map.get(k) || { ...t, n: 0, ex: e.textContent.trim().slice(0, 20) }; v.n++; map.set(k, v) }
    const l = [...map.values()].sort((a, b) => a.raw / a.need - b.raw / b.need) // verdicts and ranking use the unrounded `raw`
    const borders = [...document.querySelectorAll("main [data-slot=input], main [data-slot=checkbox]")].slice(0, 2).map((e) => M.border(e))
    return { applied: document.documentElement.dataset.theme || document.documentElement.className.slice(0, 40), els: l.reduce((a, x) => a + x.n, 0), pairs: l.length, worst: l[0], fails: l.filter((x) => x.raw < x.need), borders } })
  // The ring is measured only when the element matches :focus-visible; otherwise it is recorded as unmeasured.
  const first = p.locator("[data-nav-link]:not([aria-current]), main [data-slot=input]").first(); await p.keyboard.press("Shift"); await first.focus(); await p.waitForTimeout(80)
  res.ring = await first.evaluate((e) => e.matches(":focus-visible") ? window.__M__.ring(e) : { unmeasured: "element does not match :focus-visible after focus()" })
  out.push({ theme, r, ...res }); await p.screenshot({ path: outPath(`j40-${theme}-${r === "/" ? "home" : "sessions"}.png`) }); await p.close() }
await b.close(); fs.writeFileSync(outPath("j40.json"), JSON.stringify(out, null, 1))
for (const o of out) console.log(o.theme, o.r, o.applied, o.els, o.pairs, "worst", o.worst ? `${o.worst.ratio} ${o.worst.need} ${o.worst.fg} ${o.worst.bg} ${o.worst.ex}` : "none (empty text sweep)", "| fails", o.fails.map((f) => `${f.ratio}/${f.need} ${f.fg} ${f.bg} ${f.ex}`).join("; "), "| ring", o.ring.unmeasured ? `unmeasured: ${o.ring.unmeasured}` : `${o.ring.ratio} ${o.ring.fg} ${o.ring.bg}`, "| borders", o.borders.map((x) => x.ratio).join(","))

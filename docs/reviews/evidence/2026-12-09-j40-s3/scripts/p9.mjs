import fs from "node:fs"
import { chromium } from "/local/home/sjors/fleet/worktrees/platevault-contrast-audit/node_modules/.pnpm/playwright-core@1.61.1/node_modules/playwright-core/index.mjs"
const mock = fs.readFileSync("mock.js", "utf8"), meas = fs.readFileSync("measure.js", "utf8")
const b = await chromium.launch(); const out = {}
const open = async (theme, r) => { const p = await b.newPage({ viewport: { width: 1280, height: 900 } }); await p.addInitScript(mock); await p.addInitScript(meas); await p.goto(`http://127.0.0.1:5191/?theme=${theme}#${r}`); await p.waitForTimeout(2800); await p.addStyleTag({ content: "*,*::before,*::after{transition:none!important;animation:none!important}" }); return p }
const ICONS = () => { const M = window.__M__, m = new Map()
  for (const s of document.querySelectorAll("svg")) { const r = s.getBoundingClientRect(); if (r.width < 8 || r.width > 40 || s.closest("[aria-hidden=true] svg[aria-hidden=true]") === null && false) continue; if (s.closest(":disabled,[aria-disabled=true],[data-disabled],[data-site-map],[data-plate]")) continue
    const cs = getComputedStyle(s); const col = cs.stroke !== "none" && cs.stroke !== "" ? cs.stroke : cs.color; const c = window.__M__.rgba(col); if (c[3] === 0) continue
    const fg = (() => { const i = document.createElement("i"); i.style.cssText = `position:absolute;inset:0;background:${col}`; const h = s.parentElement; const pos = h.style.position; h.style.position ||= "relative"; h.appendChild(i); const f = M.fill(i); i.remove(); h.style.position = pos; return f })()
    const k = fg.fg + fg.bg; const v = m.get(k) || { ...fg, n: 0, ex: (s.closest("[aria-label],button,a,[data-status],td,li")?.getAttribute("aria-label") || s.closest("[data-status],button,a,td,li")?.textContent || "").trim().slice(0, 30) }; v.n++; m.set(k, v) }
  return [...m.values()].sort((a, b) => a.ratio - b.ratio) }
for (const theme of ["platevault-dark", "platevault-light"]) {
  out[theme] = {}
  for (const r of ["/", "/sessions", "/settings/locations"]) { const p = await open(theme, r); out[theme][r] = await p.evaluate(ICONS); await p.screenshot({ path: `shot-${r.replace(/\W+/g, "_") || "home"}-${theme}.png` }); await p.close() }
  // Failure close-ups
  let p = await open(theme, "/design-system")
  const btn = p.locator("main [data-slot=button]").filter({ hasText: "Create Project" }).first(); await btn.scrollIntoViewIfNeeded(); await btn.hover(); await p.waitForTimeout(100)
  const bb = await btn.boundingBox(); await p.screenshot({ path: `fail-primary-hover-${theme}.png`, clip: { x: bb.x - 20, y: bb.y - 16, width: bb.width + 40, height: bb.height + 32 } }); await p.mouse.move(2, 2)
  const cur = p.locator("main [data-slot=table-row][aria-current=true]").first(); await cur.scrollIntoViewIfNeeded(); await cur.screenshot({ path: `fail-current-row-${theme}.png` })
  out[theme].curCls = (await cur.getAttribute("class")).match(/aria-\[current=true\]:[^ ]+/g)
  const seg = p.locator("main [role=tablist]").nth(3); await seg.scrollIntoViewIfNeeded(); const sb = await seg.boundingBox(); await p.screenshot({ path: `fail-segment-tabs-${theme}.png`, clip: { x: sb.x - 12, y: sb.y - 8, width: sb.width + 24, height: sb.height + 16 } })
  await p.close()
  p = await open(theme, "/settings/appearance")
  const nav = p.locator("main [aria-current=page]").first(); const nb = await nav.boundingBox(); await p.screenshot({ path: `fail-settings-nav-current-${theme}.png`, clip: { x: nb.x - 12, y: nb.y - 40, width: nb.width + 24, height: nb.height + 80 } })
  out[theme].navCls = (await nav.getAttribute("class")).match(/(aria-\[current=page\]|bg-)[^ ]+/g)
  const opt = p.locator("main [data-theme-option]").first(); await opt.scrollIntoViewIfNeeded(); const ob = await opt.boundingBox(); await p.screenshot({ path: `fail-radio-checked-${theme}.png`, clip: { x: ob.x - 10, y: ob.y - 10, width: Math.min(ob.width * 3 + 40, 900), height: ob.height + 20 } })
  await p.close()
}
await b.close(); fs.writeFileSync("icons.json", JSON.stringify(out, null, 1))
for (const [t, v] of Object.entries(out)) { for (const [r, l] of Object.entries(v)) if (Array.isArray(l) && typeof l[0] === "object") console.log(t.slice(11), r, l.slice(0, 4).map((x) => `${x.ratio} ${x.fg}/${x.bg} n${x.n} "${x.ex}"`).join(" | ")); console.log(t.slice(11), v.curCls, v.navCls) }

import fs from "node:fs"
import { chromium } from "/local/home/sjors/fleet/worktrees/platevault-contrast-audit/node_modules/.pnpm/playwright-core@1.61.1/node_modules/playwright-core/index.mjs"
const mock = fs.readFileSync("mock.js", "utf8"), meas = fs.readFileSync("measure.js", "utf8")
const b = await chromium.launch(); const out = {}
for (const theme of ["platevault-dark", "platevault-light"]) {
  const p = await b.newPage({ viewport: { width: 1280, height: 900 } })
  await p.addInitScript(mock); await p.addInitScript(meas)
  await p.goto(`http://127.0.0.1:5191/?theme=${theme}#/design-system`); await p.waitForTimeout(3000)
  out[theme] = await p.evaluate(() => {
    const M = window.__M__
    return [...document.querySelectorAll("main [aria-current=true]")].slice(0, 9).map((e) => { const s = getComputedStyle(e); const sh = s.boxShadow.match(/(oklch\([^)]*\)|rgba?\([^)]*\))\s+(-?\d+)px\s+0px\s+0px\s+0px\s+inset/); let bar = null
      if (sh && !sh[1].startsWith("rgba(0, 0, 0, 0")) { const c = e.querySelector("td") || e; const i = document.createElement("i"); i.style.cssText = `position:absolute;left:0;top:0;bottom:0;width:2px;background:${sh[1]}`; const host = e.tagName === "TR" ? e.querySelector("td") : e; host.style.position ||= "relative"; host.appendChild(i); bar = M.fill(i); i.remove() }
      return { tag: e.tagName, slot: e.getAttribute("data-slot"), txt: e.textContent.trim().slice(0, 30), fill: M.fill(e), text: M.text(e.querySelector("td") || e), bar, shadow: s.boxShadow.slice(-60) } })
  })
  await p.close()
}
await b.close(); fs.writeFileSync("current.json", JSON.stringify(out, null, 1))
for (const [t, v] of Object.entries(out)) for (const r of v) console.log(t.slice(11), r.tag, r.slot, r.txt, "fill", r.fill.ratio, r.fill.fg, r.fill.bg, "text", r.text.ratio, "bar", r.bar && [r.bar.ratio, r.bar.fg, r.bar.bg].join(" "))

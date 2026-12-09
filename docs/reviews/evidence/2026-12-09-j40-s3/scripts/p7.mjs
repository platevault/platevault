import fs from "node:fs"
import { chromium, MOCK, MEAS, BASE, out as outPath } from "./lib.mjs"
const mock = MOCK, meas = MEAS
const b = await chromium.launch(); const out = {}
for (const theme of ["platevault-dark", "platevault-light"]) {
  const o = out[theme] = {}
  let p = await b.newPage({ viewport: { width: 1280, height: 900 } })
  await p.addInitScript(mock); await p.addInitScript(meas)
  await p.goto(`${BASE}?theme=${theme}#/design-system`); await p.waitForSelector("main"); await p.waitForTimeout(2000)
  await p.addStyleTag({ content: "*,*::before,*::after{transition:none!important;animation:none!important}" })
  Object.assign(o, await p.evaluate(() => {
    const M = window.__M__, o = {}
    const solid = (el, css) => { const s = document.createElement("i"); s.style.cssText = `position:absolute;inset:0;background:${css}`; el.style.position ||= "relative"; el.appendChild(s); const r = M.fill(s); s.remove(); return r }
    const pr = document.querySelector("main [data-slot=toggle-group-item][data-pressed]")
    const sh = getComputedStyle(pr).boxShadow; o.toggleBarCss = sh
    const col = sh.match(/(oklch\([^)]*\)|rgba?\([^)]*\))\s+0px\s+-2px/); o.toggleBar = col && (() => { const s = document.createElement("i"); s.style.cssText = `position:absolute;left:0;right:0;bottom:0;height:2px;background:${col[1]}`; pr.appendChild(s); const f = M.fill(s); s.remove(); return f })()
    const seg = [...document.querySelectorAll("main [role=tablist]")].find((l) => M.fill(l).ratio > 1.05)
    if (seg) { const s = seg.querySelector("[aria-selected=true]"), u = seg.querySelector("[aria-selected=false]:not([aria-disabled=true])"); o.segSel = M.fill(s); o.segSelBorder = M.border(s); o.segSelText = M.text(s); o.segUnText = M.text(u); o.segUnCls = getComputedStyle(u).color; o.segWeight = [getComputedStyle(s).fontWeight, getComputedStyle(u).fontWeight] }
    const cb = document.querySelector("main [data-slot=checkbox][data-checked]:not([data-disabled])"); o.cbChecked = cb && M.fill(cb); o.cbCheckedMark = cb && M.text(cb.querySelector("[data-slot=checkbox-indicator]") || cb)
    const swOff = document.querySelector("main [data-slot=switch][data-unchecked]:not([data-disabled])"); o.swOff = swOff && M.fill(swOff); o.swOffBorder = swOff && M.border(swOff)
    const thumb = swOff?.querySelector("[data-slot=switch-thumb]"); o.swOffThumb = thumb && M.fill(thumb)
    const swOn = document.querySelector("main [data-slot=switch][data-checked]:not([data-disabled])"); o.swOn = swOn && M.fill(swOn)
    const rOn = document.querySelector("main [data-slot=radio-group-item][data-checked]:not([data-disabled])"), rOff = document.querySelector("main [data-slot=radio-group-item][data-unchecked]:not([data-disabled])")
    o.radioOn = rOn && M.fill(rOn); o.radioOff = rOff && M.border(rOff); o.radioSurface = rOn && getComputedStyle(rOn.closest("label,[data-slot=field],div") || rOn.parentElement).backgroundColor
    return o
  }))
  // hover on the primary button
  const btn = p.locator("main [data-slot=button]").filter({ hasText: "Create Project" }).first()
  await btn.hover(); await p.waitForTimeout(80)
  // Measured only when the button matches :hover; otherwise recorded as unmeasured.
  o.primaryHover = await btn.evaluate((e) => e.matches(":hover") ? window.__M__.text(e) : { unmeasured: "element does not match :hover after pointer move" }); o.primaryHoverCls = await btn.evaluate((e) => e.className.includes("bg-primary"))
  await p.mouse.move(2, 2); o.primaryRest = await btn.evaluate((e) => window.__M__.text(e))
  await p.close()
  // Settings nav current and the radio surface
  p = await b.newPage({ viewport: { width: 1280, height: 900 } })
  await p.addInitScript(mock); await p.addInitScript(meas)
  await p.goto(`${BASE}?theme=${theme}#/settings/appearance`); await p.waitForSelector("main"); await p.waitForTimeout(2000)
  Object.assign(o, await p.evaluate(() => { const M = window.__M__; const c = document.querySelector("main [aria-current=page]"); const r = document.querySelector("main [data-slot=radio-group-item][data-checked]"); const anc = []; for (let n = r?.parentElement; n && anc.length < 8; n = n.parentElement) { const bg = getComputedStyle(n).backgroundColor; if (bg !== "rgba(0, 0, 0, 0)") anc.push([n.tagName, n.getAttribute("data-slot") || n.getAttribute("data-theme-option") || "", n.className.slice(0, 90), bg]) }
    const navAnc = []; for (let n = c; n && navAnc.length < 3; n = n.parentElement) navAnc.push([n.tagName, n.className.slice(0, 140), getComputedStyle(n).backgroundColor])
    return { setNavFill: M.fill(c), setNavText: M.text(c), setNavWeight: getComputedStyle(c).fontWeight, setNavAnc: navAnc, apRadioOn: r && M.fill(r), apRadioAnc: anc } }))
  await p.close()
}
await b.close(); fs.writeFileSync(outPath("extra.json"), JSON.stringify(out, null, 1)); console.log(JSON.stringify(out, null, 1))

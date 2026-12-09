// Second-cue probe: measures the indicator report.py relies on when a fill or border alone is below 3:1.
// Writes cues.json: { theme: { cue: measurement } }.
import { chromium, open, writeJson } from "./lib.mjs"
const b = await chromium.launch(); const res = {}
const CUES = () => { const M = window.__M__, o = {}
  const ratioOf = (fg, bg) => { const s = document.createElement("i"); return null }
  // Line-variant tabs: the selected trigger's ::after bar against the list's background.
  const lt = document.querySelector("main [data-slot=tabs-list][data-variant=line] [role=tab][aria-selected=true]")
  if (lt) { const c = getComputedStyle(lt, "::after").backgroundColor; const i = document.createElement("i"); i.style.cssText = `position:absolute;left:0;top:0;width:4px;height:2px;background:${c}`; lt.parentElement.appendChild(i); const f = M.fill(i); i.remove(); o.lineTabBar = f }
  // Checked radio in the theme picker: the option card's border against the page.
  const ro = document.querySelector("main [data-theme-option] [data-slot=radio-group-item][data-checked]")
  if (ro) o.radioOptionBorder = M.border(ro.closest("[data-theme-option]"))
  // Selected table row: its checked checkbox against the row.
  const sc = document.querySelector("main [data-slot=table-row][data-selected] [data-slot=checkbox][data-checked]")
  if (sc) o.selectedRowCheckbox = M.fill(sc)
  // Unchecked checkbox: its border against what is around it.
  const uc = document.querySelector("main [data-slot=checkbox]:not([data-checked]):not([data-disabled])")
  if (uc) o.checkboxBorder = M.border(uc)
  return o }
for (const theme of ["platevault-dark", "platevault-light"]) {
  res[theme] = {}
  for (const r of ["/design-system", "/settings/appearance"]) { const p = await open(b, theme, r); Object.assign(res[theme], Object.fromEntries(Object.entries(await p.evaluate(CUES)).filter(([k]) => !(k in res[theme])))); await p.close() }
}
await b.close(); writeJson("cues.json", res)
for (const [t, v] of Object.entries(res)) console.log(t, Object.entries(v).map(([k, x]) => `${k} ${x.fg}/${x.bg} ${x.ratio}`).join(" | "))

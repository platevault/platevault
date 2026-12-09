// Shared setup for the probes. Every path is relative to this file, so the scripts run from any checkout.
// Browser: chromium from apps/desktop-ui's @playwright/test (run `pnpm install` there first).
// Server: the desktop-ui Vite dev server; CONTRAST_BASE overrides http://127.0.0.1:5191/.
// Output: JSON and PNGs go to the evidence folder (this file's parent), or to CONTRAST_OUT.
import fs from "node:fs"
import path from "node:path"
import { createRequire } from "node:module"
import { fileURLToPath } from "node:url"
export const SCRIPTS = path.dirname(fileURLToPath(import.meta.url))
export const REPO = path.resolve(SCRIPTS, "../../../../..")
export const OUT = path.resolve(process.env.CONTRAST_OUT || path.join(SCRIPTS, ".."))
export const BASE = process.env.CONTRAST_BASE || "http://127.0.0.1:5191/"
const req = createRequire(path.join(REPO, "apps/desktop-ui/package.json"))
export const { chromium } = req("@playwright/test")
export const MOCK = fs.readFileSync(path.join(SCRIPTS, "mock.js"), "utf8")
export const MEAS = fs.readFileSync(path.join(SCRIPTS, "measure.js"), "utf8")
export const out = (name) => path.join(OUT, name)
export const writeJson = (name, v) => fs.writeFileSync(out(name), JSON.stringify(v, null, 1))
export async function open(b, theme, route, { mock = MOCK } = {}) {
  const p = await b.newPage({ viewport: { width: 1280, height: 900 } })
  await p.addInitScript(mock); await p.addInitScript(MEAS)
  await p.goto(`${BASE}?theme=${theme}#${route}`)
  await p.waitForSelector("main", { timeout: 20000 }); await p.waitForLoadState("networkidle").catch(() => {}); await p.waitForTimeout(1500)
  await p.addStyleTag({ content: "*,*::before,*::after{transition:none!important;animation:none!important}" })
  return p
}

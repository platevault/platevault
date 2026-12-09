import fs from "node:fs"
import { chromium } from "/local/home/sjors/fleet/worktrees/platevault-contrast-audit/node_modules/.pnpm/playwright-core@1.61.1/node_modules/playwright-core/index.mjs"
const mock = fs.readFileSync("mock.js", "utf8")
const b = await chromium.launch(); const o = {}
const p = await b.newPage({ viewport: { width: 1280, height: 900 } })
await p.addInitScript(mock)
await p.goto("http://127.0.0.1:5191/?theme=platevault-dark#/"); await p.waitForTimeout(2500)
const url = () => p.evaluate(() => location.hash)
await p.locator("main").click({ position: { x: 600, y: 700 } }).catch(() => {})
for (const [k, want] of [["s", "/sessions"], ["p", "/projects"], ["t", "/targets"], ["a", "/activity"], ["h", "/"]]) { await p.keyboard.press("g"); await p.keyboard.press(k); await p.waitForTimeout(400); o[`g ${k}`] = await url() }
await p.keyboard.press("Control+k"); await p.waitForTimeout(400)
o.paletteOpen = await p.evaluate(() => !!document.querySelector("[role=dialog] input, [data-palette-input]"))
await p.keyboard.type("Sessions"); await p.waitForTimeout(300)
o.paletteOptions = await p.evaluate(() => [...document.querySelectorAll("[role=option]")].map((e) => e.textContent.trim()).slice(0, 5))
await p.keyboard.press("Enter"); await p.waitForTimeout(500); o.paletteEnter = await url()
await p.screenshot({ path: "o-after-palette.png" })
// Sessions: Issues filter -> dismissed
await p.goto("http://127.0.0.1:5191/?theme=platevault-dark#/sessions"); await p.waitForTimeout(2500)
await p.getByRole("button", { name: /Issues/ }).first().click(); await p.waitForTimeout(400)
o.issuesMenu = await p.evaluate(() => [...document.querySelectorAll("[role=menuitem],[role=menuitemcheckbox],[role=menuitemradio],[role=option]")].map((e) => e.textContent.trim()))
await p.screenshot({ path: "o-issues-menu.png" })
const dis = p.getByRole("menuitemcheckbox", { name: /Dismissed/ }).or(p.getByRole("menuitemradio", { name: /Dismissed/ })).or(p.getByRole("menuitem", { name: /Dismissed/ }))
if (await dis.count()) { await dis.first().click(); await p.waitForTimeout(500); o.afterDismissed = { hash: await url(), rows: await p.evaluate(() => document.querySelectorAll("main [data-row]").length), text: await p.evaluate(() => document.querySelector("main")?.innerText.slice(0, 300)) } }
await p.keyboard.press("Escape")
// status bar counter menu
await p.locator("footer").getByRole("button").last().click().catch(() => {}); await p.waitForTimeout(400)
o.counterMenu = await p.evaluate(() => document.querySelector("[role=dialog],[role=menu],[data-slot=popover-content]")?.innerText.slice(0, 400))
await p.screenshot({ path: "o-counter.png" })
// Sessions calibration chips
o.sessionsCols = await p.evaluate(() => [...document.querySelectorAll("main th")].map((e) => e.textContent.trim()))
o.calibChips = await p.evaluate(() => document.querySelectorAll("main [data-status^='calibration'],main [data-calibration-choice],main [data-status^=assignment]").length)
await b.close(); console.log(JSON.stringify(o, null, 1))

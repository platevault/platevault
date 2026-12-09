// Probe: node --test apps/desktop/src-tauri/tests/context_menu_guard.test.mjs
// Runs the shipped guard script against a header that stops propagation
// without cancelling (data-table.tsx:860-867) and an actionable row.
import { test } from "node:test"
import assert from "node:assert/strict"
import { readFileSync } from "node:fs"
import { createRequire } from "node:module"

const require = createRequire(new URL("../../../desktop-ui/package.json", import.meta.url))
const { JSDOM } = require("jsdom")
const script = readFileSync(new URL("../src/context_menu_guard.js", import.meta.url), "utf8")

function page() {
  const dom = new JSDOM(
    `<table><thead><tr><th id="h">h</th></tr></thead><tbody><tr id="r"><td>x</td></tr></tbody></table>`,
    { runScripts: "outside-only" },
  )
  const { window } = dom
  window.eval(script)
  let rowMenuRuns = 0
  // Same shape as the app: header stops propagation, row handler opens its menu.
  window.document.getElementById("h").addEventListener("contextmenu", (e) => e.stopPropagation())
  window.document.getElementById("r").addEventListener("contextmenu", () => { rowMenuRuns += 1 })
  const fire = (id) => {
    const e = new window.MouseEvent("contextmenu", { bubbles: true, cancelable: true })
    window.document.getElementById(id).dispatchEvent(e)
    return e
  }
  return { fire, rowMenuRuns: () => rowMenuRuns }
}

test("header right-click is cancelled although bubbling stops", () => {
  assert.equal(page().fire("h").defaultPrevented, true)
})

test("row right-click is cancelled and the app row handler still runs", () => {
  const p = page()
  assert.equal(p.fire("r").defaultPrevented, true)
  assert.equal(p.rowMenuRuns(), 1)
})

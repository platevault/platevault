// Checks that the p11.mjs summary line does not throw on a J40 entry with no `worst` (empty text sweep).
// Run: node test_p11_summary.mjs   (exit 0 when it holds)
import fs from "node:fs"
const src = fs.readFileSync(new URL("./p11.mjs", import.meta.url), "utf8")
const loop = src.slice(src.indexOf("for (const o of out) console.log"))
const lines = []
new Function("out", "console", loop)([{ theme: "nord", r: "/", applied: "nord", els: 0, pairs: 0, fails: [], borders: [], ring: { ratio: 4, fg: "a", bg: "b" } }], { log: (...a) => lines.push(a.join(" ")) })
if (lines.length !== 1 || !/worst none/.test(lines[0])) { console.error("FAIL", lines); process.exit(1) }
console.log("ok p11 summary survives an empty text sweep")

// check-copy's W2 button checks over Action labels, with failing and passing
// fixtures. Run: pnpm test:lint-rules.
import assert from "node:assert/strict"
import { readFileSync } from "node:fs"
import { describe, it } from "node:test"
import { actionLabelKeys, copyFindings, headerKeys, SPEC_LONG_BUTTONS, sourceActionLabelKeys, sourcesKeys } from "../../scripts/check-copy.mjs"

const SOURCE = `
const m = useMessages()
const removeLabel = m.fixture_remove_sessions({ count: 2 })
export const actions: Action[] = [
  { id: "review", label: m.fixture_review_new_frames({ n: "3" }), run: () => follow(link) },
  { id: "pick", label: busy ? m.fixture_pick_busy() : m.fixture_pick(), run },
  { id: "remove", label: removeLabel, kind: "destructive", run: () => remove() },
]
const facet = { id: "filter", label: m.fixture_filter_facet_label(), kind: "single" }
`

describe("check-copy Action labels (W2)", () => {
  it("finds the keys an Action takes as its label, direct, branched or through a const", () => {
    assert.deepEqual([...actionLabelKeys("fixture.tsx", SOURCE)].sort(), ["fixture_pick", "fixture_pick_busy", "fixture_remove_sessions", "fixture_review_new_frames"])
  })
  it("fails an Action label over 3 words whatever its key", () => {
    const catalog = { fixture_review_new_frames: "Review {n} new frames", fixture_pick: "Pick" }
    const findings = copyFindings(catalog, actionLabelKeys("fixture.tsx", SOURCE))
    assert.deepEqual(findings["button-length"], ["fixture_review_new_frames"])
  })
  it("passes a short Action label, and a long label that is no Action's", () => {
    const catalog = { fixture_review_new_frames: "Review frames", fixture_filter_facet_label: "Filter by the camera model" }
    assert.deepEqual(copyFindings(catalog, actionLabelKeys("fixture.tsx", SOURCE))["button-length"], [])
  })
  it("checks an Action label for title case like a button key", () => {
    const findings = copyFindings({ fixture_pick: "Pick Reference Frame" }, actionLabelKeys("fixture.tsx", SOURCE))
    assert.deepEqual(findings["title-case"], ["fixture_pick"])
  })
  it("exempts a spec-mandated label from button-length only, and every entry cites a decision", () => {
    const actions = new Set(["equipment_add_value_to_rig", "fixture_review_new_frames"])
    const findings = copyFindings({ equipment_add_value_to_rig: "Add {value} Filter to {rig}", fixture_review_new_frames: "Review {n} new frames" }, actions)
    assert.deepEqual(findings["button-length"], ["fixture_review_new_frames"])
    assert.deepEqual(findings["title-case"], ["equipment_add_value_to_rig"])
    for (const [key, decision] of Object.entries(SPEC_LONG_BUTTONS)) assert.match(decision, /^D-W\d+$/, key)
  })
})

const COLUMNS = `
const sizeHeader = m.fixture_col_size()
const columns: Column<Row>[] = [
  { id: "kind", header: m.fixture_col_kind(), cell: (r) => r.kind },
  { id: "size", header: sizeHeader, cell: (r) => r.size, align: "right" },
]
const field = { id: "note", header: m.fixture_not_a_column() }
function bandLabel(m: Messages, band: Band): string {
  return band === "ha" ? m.fixture_col_ha() : m.fixture_col_oiii()
}
const bandColumn = (band: Band) => ({ id: band, header: bandLabel(m, band), cell: (r) => r[band] })
const held = { blockers, columns: { item: m.fixture_col_session(), where: m.fixture_col_project() } }
`

describe("check-copy column headers", () => {
  it("finds the keys a column takes as its header, direct or through a const", () => {
    assert.deepEqual([...headerKeys("fixture.tsx", COLUMNS)].sort(), ["fixture_col_ha", "fixture_col_kind", "fixture_col_oiii", "fixture_col_project", "fixture_col_session", "fixture_col_size"])
  })
  it("fails a column header that starts in lower case, and only a header", () => {
    const catalog = { fixture_col_kind: "refused", fixture_col_size: "Size", fixture_not_a_column: "lower case is fine here", fixture_col_oiii: "oiii", fixture_col_project: "project" }
    assert.deepEqual(copyFindings(catalog, new Set(), headerKeys("fixture.tsx", COLUMNS))["header-case"], ["fixture_col_kind", "fixture_col_oiii", "fixture_col_project"])
  })
  it("resolves a helper to the declaration the column's file can call, never another module's of the same name", () => {
    const column = (head) => `${head}\nconst columns = [{ id: "a", header: metricLabel(m, "a"), cell: (r) => r.a }]\n`
    const other = `function metricLabel(m: Messages) { return m.fixture_not_header() }\n`
    const local = sourcesKeys([["a/columns.tsx", column(`function metricLabel(m: Messages) { return m.fixture_header() }`)], ["b/other.tsx", other]])
    assert.deepEqual([...local.headers], ["fixture_header"])
    const imported = sourcesKeys([["a/columns.tsx", column(`import { metricLabel } from "@/a/labels"`)], ["a/labels.ts", `export function metricLabel(m: Messages) { return m.fixture_header() }`], ["b/other.tsx", other]])
    assert.deepEqual([...imported.headers], ["fixture_header"])
    const relative = sourcesKeys([["a/columns.tsx", column(`import { metricLabel as label } from "./labels"`).replace("header: metricLabel", "header: label")], ["a/labels.ts", `export const metricLabel = (m: Messages) => m.fixture_header()`]])
    assert.deepEqual([...relative.headers], ["fixture_header"])
  })
  it("uses a nearer declaration over an import of the same name", () => {
    const labels = `export const label = (m: Messages) => m.fixture_body()`
    const columns = `import { label } from "./labels"\nconst text = label(m)\nfunction columns() {\n  const label = (m: Messages) => m.fixture_title()\n  return [{ id: "a", header: label(m), cell: () => 0 }]\n}\nconst other = [{ id: "b", header: label(m), cell: () => 0 }]\n`
    assert.deepEqual([...sourcesKeys([["a/labels.ts", labels], ["a/columns.tsx", columns]]).headers].sort(), ["fixture_body", "fixture_title"])
    const shadowedOnly = columns.replace(/\nconst other.*\n$/, "\n")
    assert.deepEqual([...sourcesKeys([["a/labels.ts", labels], ["a/columns.tsx", shadowedOnly]]).headers], ["fixture_title"])
  })
  it("reaches the shipped Frame table's metric headers, worded by metricLabel", () => {
    const { headers } = sourceActionLabelKeys()
    const metrics = ["measure_metric_fwhm", "measure_metric_hfr", "review_ecc_short", "review_tab_stars", "measure_metric_background"]
    assert.deepEqual(metrics.filter((key) => !headers.has(key)), [])
    const catalog = JSON.parse(readFileSync(new URL("../../messages/en-GB.json", import.meta.url), "utf8"))
    assert.deepEqual(copyFindings({ ...catalog, review_ecc_short: "eccentricity" }, new Set(), headers)["header-case"], ["review_ecc_short"])
  })
})

describe("prototype-only copy boundary", () => {
  it("flags simulation/demo language and forbidden legacy key prefixes", () => {
    const findings = copyFindings({
      product_label: "Demo library",
      product_simulation_label: "Simulation panel",
      prototype_old_label: "An ordinary label",
      simulation_old_label: "An ordinary label",
      seed_old_label: "An ordinary label",
      setup_demo_old_label: "An ordinary label",
    }, new Set())
    assert.deepEqual(findings["prototype-word"], ["product_label", "product_simulation_label"])
    assert.deepEqual(findings["prototype-prefix"], ["prototype_old_label", "simulation_old_label", "seed_old_label", "setup_demo_old_label"])
  })
})

import assert from "node:assert/strict"
import { describe, it } from "node:test"
import { checkBudget, checkFixture, checkHomeCards, checkHomeRow, checkHost, checkRoute, LOAD_FAILURES } from "./census.mjs"
describe("census route budgets", () => {
  const rules = { raw: 0, pill: 0, handRolled: 0, overflowX: 0, rowMisalign: 0, tipMaximum: 1, tipApprovals: [], combosMaximum: 4, pageErrors: 0 }
  const passing = () => ({ route: "/", raw: 0, pill: 0, handRolled: 0, overflowX: 0, rowMisalign: 0, ttl: 1, ttlTruncation: 1, tip: 0, combos: 4, sort: 2, headers: 3, dataHeaders: 2 })

  it("fails when a census measurement violates the per-route policy", () => {
    assert.deepEqual(checkBudget(passing(), rules), [])
    assert.deepEqual(checkBudget({ ...passing(), combos: 5 }, rules), ["combos=5 exceeds 4"])
    assert.deepEqual(checkBudget({ ...passing(), ttl: 0 }, rules), ["ttl=0 does not equal ttlTruncation=1"])
    assert.deepEqual(checkBudget({ ...passing(), rowMisalign: 1 }, rules), ["rowMisalign=1 expected 0"])
  })

  it("requires Home's two columns side by side and ending on one line at 1280px", () => {
    const home = (rows) => ({ ...passing(), rows })
    assert.deepEqual(checkHomeRow("/", "1280px", home(["home-ingestions+home-pending@740 | home-status+home-calendar@740"])), [])
    assert.deepEqual(checkHomeRow("/", "1280px", home(["home-pending@740 | home-calendar@741"])), [])
    assert.equal(checkHomeRow("/", "1280px", home([])).length, 1)
    assert.equal(checkHomeRow("/", "1280px", home(["home-pending@637 | home-calendar@740"])).length, 1)
    assert.deepEqual(checkHomeRow("/", "1440px", home([])), [])
    assert.deepEqual(checkHomeRow("/projects", "1280px", home([])), [])
  })

  it("requires Home's cards at 1280px to be one surface with centred empty states, one header height and a shared title line", () => {
    const card = (id, over = {}) => ({ id, top: 97, titleTop: 106, header: 32, surfaceGap: 0, emptyOffsets: [0], ...over })
    const home = (cards) => ({ ...passing(), cards })
    const good = [card("home-ingestions"), card("home-status"), card("home-pending", { top: 375, titleTop: 384 })]
    assert.deepEqual(checkHomeCards("/", "1280px", home(good)), [])
    assert.equal(checkHomeCards("/", "1280px", home([])).length, 1)
    assert.equal(checkHomeCards("/", "1280px", home([...good, card("home-x", { top: 500, surfaceGap: 103 })])).length, 1)
    assert.equal(checkHomeCards("/", "1280px", home([...good, card("home-x", { top: 500, emptyOffsets: [51.5] })])).length, 1)
    assert.deepEqual(checkHomeCards("/", "1280px", home([...good, card("home-x", { top: 500, emptyOffsets: [2] })])), [])
    assert.equal(checkHomeCards("/", "1280px", home([...good, card("home-x", { top: 500, header: 33 })])).length, 1)
    assert.equal(checkHomeCards("/", "1280px", home([card("home-ingestions"), card("home-status", { titleTop: 108 })])).length, 1)
    assert.deepEqual(checkHomeCards("/", "1440px", home([])), [])
    assert.deepEqual(checkHomeCards("/projects", "1280px", home([])), [])
  })

  it("requires every data column to sort, and only data columns", () => {
    assert.deepEqual(checkBudget({ ...passing(), sort: 1 }, rules), ["sort=1 does not equal dataHeaders=2"])
    assert.deepEqual(checkBudget({ ...passing(), dataHeaders: undefined }, rules), ["sort=2 does not equal dataHeaders=undefined"])
  })

  it("fails the fixture run when the census miscounts the fixture", () => {
    const expected = { btn: 1, dt: 1 }
    assert.deepEqual(checkFixture({ btn: 1, dt: 1, raw: 0 }, expected), [])
    assert.deepEqual(checkFixture({ btn: 2, dt: 1 }, expected), ["fixture btn=2 expected 1"])
  })
})
describe("census mock host", () => {
  const unreachable = "PlateVault couldn't reach the library. Retry."

  it("knows the no-host headings the pages draw", () => {
    assert.ok(LOAD_FAILURES.includes(unreachable))
    assert.ok(LOAD_FAILURES.includes("Couldn't read Projects"))
  })

  it("fails a page that draws a load failure as its heading or in its body", () => {
    assert.deepEqual(checkRoute("/projects/prj_cygnus", { route: "/projects/prj_cygnus", h1: "Cygnus HOO" }, "Cygnus HOO", "Cygnus HOO Sessions"), [])
    assert.deepEqual(checkRoute("/sessions/s1", { route: "/sessions/s1", h1: unreachable }, "", unreachable), [`measured the load-failure page "${unreachable}"`])
    assert.deepEqual(checkRoute("/projects/p", { route: "/projects/p", h1: "Couldn't read Projects" }, ""), ['measured the load-failure page "Couldn\'t read Projects"'])
    assert.deepEqual(checkRoute("/sessions", { route: "/sessions", h1: "Sessions" }, "", `Sessions ${unreachable}`), [`page shows the load failure "${unreachable}"`])
  })

  it("fails a page that sent a command the host does not answer", () => {
    assert.deepEqual(checkHost([]), [])
    assert.deepEqual(checkHost(["project_get"]), ["host has no answer for project_get; add one to scripts/census-host.ts"])
  })
})
describe("ESLint disable directive policy", () => {
  it("rejects blanket, rule-less and short-reason disables but ignores strings", async () => {
    const { invalidDisableDirectives } = await import("./check-eslint-directives.mjs")
    const source = [
      "/* eslint-disable */",
      "/* eslint-disable no-alert -- bad */",
      "// eslint-disable-next-line no-alert -- this reason has enough words",
      "const text = 'eslint-disable no-alert';",
    ].join("\n")
    assert.deepEqual(invalidDisableDirectives("page.tsx", source), [
      "page.tsx:1: eslint-disable requires named rule(s) and a reason of at least 3 words",
      "page.tsx:2: eslint-disable requires named rule(s) and a reason of at least 3 words",
    ])
  })

  it("reads a directive between JSX attributes after a template literal with a substitution", async () => {
    const { invalidDisableDirectives } = await import("./check-eslint-directives.mjs")
    // A token scanner without parser context reads the closing backtick of `${v}°` as the
    // start of a new template literal and swallows every comment after it.
    const source = [
      "export const A = () => <Slider format={(v) => `${v}°`} />",
      "export const B = () => (",
      "  <Select",
      "    // eslint-disable-next-line pv/no-user-string -- short",
      '    options={[{ value: "ha", label: "Ha" }]}',
      "  />",
      ")",
    ].join("\n")
    assert.deepEqual(invalidDisableDirectives("page.tsx", source), ["page.tsx:4: eslint-disable requires named rule(s) and a reason of at least 3 words"])
  })

  it("finds directive-like comments after JSX text, template expressions and regex literals", async () => {
    const { invalidDisableDirectives } = await import("./check-eslint-directives.mjs")
    const source = [
      `export const A = () => <div>It's a name. {/* eslint-disable */}</div>`,
      "const t = `value ${1}°`; /* eslint no-restricted-syntax: off */",
      "const r = /['\"]/; /* eslint-no-undef: off */",
    ].join("\n")
    assert.deepEqual(invalidDisableDirectives("page.tsx", source), [
      "page.tsx:1: eslint-disable requires named rule(s) and a reason of at least 3 words",
      "page.tsx:2: unsupported inline eslint configuration",
      "page.tsx:3: unsupported inline eslint configuration",
    ])
  })

  it("rejects short disables between JSX attributes", async () => {
    const { invalidDisableDirectives } = await import("./check-eslint-directives.mjs")
    const source = ["const C = () => <Select", "  // eslint-disable-next-line no-alert -- short", "  value={value}", "/>"].join("\n")
    assert.equal(invalidDisableDirectives("page.tsx", source).length, 1)
  })

  it("accepts eslint-enable that names the rules it closes", async () => {
    const { invalidDisableDirectives } = await import("./check-eslint-directives.mjs")
    const source = [
      "/* eslint-disable no-alert -- the kiosk build has no dialog */",
      "alert(1)",
      "/* eslint-enable no-alert */",
      "/* eslint-enable */",
    ].join("\n")
    assert.deepEqual(invalidDisableDirectives("page.tsx", source), ["page.tsx:4: unsupported inline eslint configuration"])
  })
})

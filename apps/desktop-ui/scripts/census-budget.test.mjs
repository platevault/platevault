import assert from "node:assert/strict"
import { readFileSync } from "node:fs"
import { dirname, join } from "node:path"
import { fileURLToPath } from "node:url"
import { describe, it } from "node:test"
import { checkBudget, checkFixture, checkFixtureCentre, checkHomeCards, checkHomeRow, checkTargetRows, checkHost, checkRoute, homeRows, homeSpans, LOAD_FAILURES } from "./census.mjs"
describe("census route budgets", () => {
  const rules = { raw: 0, pill: 0, handRolled: 0, overflowX: 0, rowMisalign: 0, tipMaximum: 1, tipApprovals: [], combosMaximum: 4, pageErrors: 0 }
  const passing = () => ({ route: "/", raw: 0, pill: 0, handRolled: 0, overflowX: 0, rowMisalign: 0, ttl: 1, ttlTruncation: 1, tip: 0, combos: 4, sort: 2, headers: 3, dataHeaders: 2 })

  it("fails when a census measurement violates the per-route policy", () => {
    assert.deepEqual(checkBudget(passing(), rules), [])
    assert.deepEqual(checkBudget({ ...passing(), combos: 5 }, rules), ["combos=5 exceeds 4"])
    assert.deepEqual(checkBudget({ ...passing(), ttl: 0 }, rules), ["ttl=0 does not equal ttlTruncation=1"])
    assert.deepEqual(checkBudget({ ...passing(), rowMisalign: 1 }, rules), ["rowMisalign=1 expected 0"])
  })

  // Home's cards as two rows of pairs at 1280 px: ingestions | status, then pending | tonight.
  const card = (id, over = {}) => ({ id, top: 97, left: 21, right: 629, bottom: 359, titleTop: 106, header: 32, surfaceGap: 0, emptyOffsets: [0], tableGaps: [0], ...over })
  const grid = () => [
    card("home-ingestions"),
    card("home-status", { left: 650, right: 1258 }),
    card("home-pending", { top: 375, bottom: 637, titleTop: 384 }),
    card("home-tonight", { top: 375, left: 650, right: 1258, bottom: 637, titleTop: 384 }),
    card("home-calendar", { top: 653, right: 1258, bottom: 900, titleTop: 662 }),
    card("home-open", { top: 916, right: 1258, bottom: 1100, titleTop: 925 }),
  ]
  const home = (cards) => ({ ...passing(), cards })
  const swap = (cards, id, over) => cards.map((c) => (c.id === id ? { ...c, ...over } : c))

  it("requires each of Home's row pairs side by side and ending on one line at two-column widths", () => {
    assert.deepEqual(checkHomeRow("/", "1280px", home(grid())), [])
    assert.deepEqual(checkHomeRow("/", "1440px", home(grid())), [])
    assert.deepEqual(checkHomeRow("/", "1280px", home(swap(grid(), "home-tonight", { bottom: 638 }))), [])
    assert.deepEqual(checkHomeRow("/", "1280px", home(swap(grid(), "home-tonight", { bottom: 561 }))), ["home: row home-pending | home-tonight bottoms differ by 76px"])
    assert.deepEqual(checkHomeRow("/", "1280px", home(swap(grid(), "home-status", { left: 21 }))), ["home: home-ingestions | home-status are not side by side"])
    assert.deepEqual(checkHomeRow("/", "1280px", home(grid().filter((c) => c.id !== "home-tonight"))), ["home: row home-pending | home-tonight is missing a card"])
    assert.equal(checkHomeRow("/", "1280px", home([])).length, 4)
    assert.deepEqual(checkHomeRow("/", "1280px at 125% zoom", home([])), [])
    assert.deepEqual(checkHomeRow("/projects", "1280px", home([])), [])
  })

  it("pairs Home's rows from a rearranged order: the i-th left section beside the i-th right one", () => {
    assert.deepEqual(homeRows(), [["home-ingestions", "home-status"], ["home-pending", "home-tonight"]])
    const order = ["home-status", "home-open", "home-tonight", "home-calendar", "home-ingestions", "home-pending"]
    assert.deepEqual(homeRows(order), [["home-status", "home-calendar"], ["home-open", "home-ingestions"], ["home-tonight", "home-pending"]])
    assert.notDeepEqual(checkHomeRow("/", "1280px", home(grid()), order), [])
    assert.deepEqual(homeSpans(), ["home-calendar", "home-open"])
    assert.deepEqual(homeSpans(order), [])
  })

  it("requires the spanning sections across both columns, below the rows and in order", () => {
    assert.deepEqual(checkHomeRow("/", "1280px", home(swap(grid(), "home-open", { right: 629 }))), ["home: home-open does not span both columns"])
    assert.deepEqual(checkHomeRow("/", "1280px", home(swap(grid(), "home-open", { top: 600 }))), ["home: home-open is not below the rows"])
    assert.deepEqual(checkHomeRow("/", "1280px", home(grid().filter((c) => c.id !== "home-open"))), ["home: home-open is missing"])
  })

  it("requires Home's cards to be one surface with centred empty states, tables that end with their rows, one header height and each row's titles on one line", () => {
    assert.deepEqual(checkHomeCards("/", "1280px", home(grid())), [])
    assert.equal(checkHomeCards("/", "1280px", home([])).length, 1)
    assert.equal(checkHomeCards("/", "1280px", home(swap(grid(), "home-pending", { surfaceGap: 103 }))).length, 1)
    // A populated card paints its spare height itself: bare card under its table is right, a stretched table background is not.
    assert.deepEqual(checkHomeCards("/", "1280px", home(swap(grid(), "home-pending", { emptyOffsets: [], surfaceGap: 252 }))), [])
    assert.deepEqual(checkHomeCards("/", "1280px", home(swap(grid(), "home-pending", { emptyOffsets: [], tableGaps: [252] }))), ["home: home-pending table background runs 252px past its rows"])
    assert.equal(checkHomeCards("/", "1280px", home(swap(grid(), "home-pending", { emptyOffsets: [51.5] }))).length, 1)
    assert.deepEqual(checkHomeCards("/", "1280px", home(swap(grid(), "home-pending", { emptyOffsets: [2] }))), [])
    assert.deepEqual(checkHomeCards("/", "1280px", home(swap(grid(), "home-pending", { emptyOffsets: [-2] }))), [])
    // The raw offset meets the budget: 2.004px rounded to 2 must still fail (r4).
    assert.deepEqual(checkHomeCards("/", "1280px", home(swap(grid(), "home-pending", { emptyOffsets: [2.003999948501587] }))), ["home: home-pending empty state sits 2px off centre"])
    assert.equal(checkHomeCards("/", "1280px", home(swap(grid(), "home-pending", { emptyOffsets: [-8] }))).length, 1)
    assert.deepEqual(checkHomeCards("/", "1280px", home(swap(grid(), "home-pending", { emptyOffsets: [{ unmeasured: "fixed empty state" }] }))), ["home: home-pending empty state is unmeasured (fixed empty state)"])
    // Unmeasured fails closed at every viewport, the one-column zoomed width included (r4).
    for (const viewport of ["1440px", "1280px at 125% zoom"])
      assert.deepEqual(checkHomeCards("/", viewport, home(swap(grid(), "home-pending", { emptyOffsets: [{ unmeasured: "fixed empty state" }] }))).slice(0, 1), ["home: home-pending empty state is unmeasured (fixed empty state)"])
    assert.equal(checkHomeCards("/", "1280px", home(swap(grid(), "home-pending", { header: 33 }))).length, 1)
    assert.deepEqual(checkHomeCards("/", "1280px", home(swap(grid(), "home-tonight", { titleTop: 307.5 }))), ["home: titles of home-pending, home-tonight differ by 76.5px"])
    assert.deepEqual(checkHomeCards("/", "1280px at 125% zoom", home([])), [])
    assert.deepEqual(checkHomeCards("/projects", "1280px", home([])), [])
  })

  it("requires Target detail's row pairs side by side with tops and bottoms on one line, and no stretched table background", () => {
    const target = () => [
      card("tonight"),
      card("identity", { left: 650 }),
      card("windows", { top: 375, bottom: 637 }),
      card("library", { top: 375, left: 650, bottom: 637 }),
      card("goals", { top: 653, bottom: 900 }),
      card("projects", { top: 653, left: 650, bottom: 900 }),
    ]
    const at = (cards) => ({ ...passing(), cards })
    assert.deepEqual(checkTargetRows("/targets/t-m31", "1280px", at(target())), [])
    assert.deepEqual(checkTargetRows("/targets/t-m31", "1280px", at(swap(target(), "library", { bottom: 638 }))), [])
    assert.deepEqual(checkTargetRows("/targets/t-m31", "1280px", at(swap(target(), "library", { bottom: 500 }))), ["target: row windows | library bottoms differ by 137px"])
    assert.deepEqual(checkTargetRows("/targets/t-m31", "1280px", at(swap(target(), "projects", { top: 600 }))), ["target: row goals | projects tops differ by 53px"])
    assert.deepEqual(checkTargetRows("/targets/t-m31", "1280px", at(swap(target(), "identity", { left: 21 }))), ["target: tonight | identity are not side by side"])
    assert.deepEqual(checkTargetRows("/targets/t-m31", "1280px", at(swap(target(), "goals", { tableGaps: [40] }))), ["target: goals table background runs 40px past its rows"])
    assert.deepEqual(checkTargetRows("/targets/t-m31", "1280px", at(swap(target(), "goals", { emptyCenters: [{ dx: 1.5, dy: 0 }] }))), [])
    assert.deepEqual(checkTargetRows("/targets/t-m31", "1280px", at(swap(target(), "goals", { emptyCenters: [{ dx: 103, dy: 0 }] }))), ["target: goals empty state is 103px off centre across and 0px down"])
    assert.equal(checkTargetRows("/targets/t-m31", "1280px", at(swap(target(), "goals", { emptyCenters: [{ dx: 0, dy: 9 }] }))).length, 1)
    assert.deepEqual(checkTargetRows("/targets/t-m31", "1280px", at(swap(target(), "goals", { emptyCenters: [{ dx: 0, dy: 2.004 }] }))), ["target: goals empty state is 0px off centre across and 2px down"])
    // Readings are signed: a state above or left of its room's centre fails by magnitude (r5).
    assert.deepEqual(checkTargetRows("/targets/t-m31", "1280px", at(swap(target(), "goals", { emptyCenters: [{ dx: -0.5, dy: -19.5 }] }))), ["target: goals empty state is 0.5px off centre across and 19.5px down"])
    assert.deepEqual(checkTargetRows("/targets/t-m31", "1280px", at(swap(target(), "goals", { emptyCenters: [{ dx: -2, dy: -0.5 }] }))), [])
    // No marked room fails closed, the one-column zoomed width included (r5).
    assert.deepEqual(checkTargetRows("/targets/t-m31", "1280px at 125% zoom", at(swap(target(), "goals", { emptyCenters: [{ unmeasured: "no data-census-room around it in the card" }] }))), ["target: goals empty state is unmeasured (no data-census-room around it in the card)"])
    // A scaled card reads unmeasured, which fails at every viewport (r4).
    for (const viewport of ["1280px", "1280px at 125% zoom"])
      assert.deepEqual(checkTargetRows("/targets/t-m31", viewport, at(swap(target(), "goals", { emptyCenters: [{ unmeasured: "transformed or zoomed box around the card" }] }))).slice(0, 1), ["target: goals empty state is unmeasured (transformed or zoomed box around the card)"])
    assert.equal(checkTargetRows("/targets/t-m31", "1280px", at([])).length, 3)
    assert.deepEqual(checkTargetRows("/targets/t-m31", "1280px at 125% zoom", at([])), [])
    assert.deepEqual(checkTargetRows("/", "1280px", at([])), [])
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

  it("fails the fixture run when the centre measure misses a displaced empty state", () => {
    const reads = (centred, displaced, header = [4], floating = [4], transformed = [{ unmeasured: "transformed box" }], fixed = [{ unmeasured: "fixed empty state" }], text = [4], unmarked = [{ unmeasured: "no data-census-room around it in the card" }]) => ({
      cards: [
        { id: "fixture-centred", emptyOffsets: centred },
        { id: "fixture-displaced", emptyOffsets: displaced },
        { id: "fixture-table-header", emptyOffsets: header },
        { id: "fixture-floating", emptyOffsets: floating },
        { id: "fixture-transformed", emptyOffsets: transformed },
        { id: "fixture-fixed", emptyOffsets: fixed },
        { id: "fixture-text", emptyOffsets: text },
        { id: "fixture-unmarked", emptyOffsets: unmarked },
      ],
    })
    assert.deepEqual(checkFixtureCentre(reads([0], [4])), [])
    assert.deepEqual(checkFixtureCentre(reads([0], [2])), ["fixture fixture-displaced reads [2] expected [4]"])
    assert.deepEqual(checkFixtureCentre(reads([0], [])), ["fixture fixture-displaced reads [] expected [4]"])
    // An absolute table header counted as a sibling masks 4px as 2px.
    assert.deepEqual(checkFixtureCentre(reads([0], [4], [2])), ["fixture fixture-table-header reads [2] expected [4]"])
    assert.equal(checkFixtureCentre(reads([0], [4], [4], [0])).length, 1)
    assert.equal(checkFixtureCentre(reads([3], [4])).length, 1)
    // A transformed containing block hides the shift (r3 read 0) and a viewport-fixed state reads the page (r3 read 326): neither is a number.
    assert.deepEqual(checkFixtureCentre(reads([0], [4], [4], [4], [0])), ['fixture fixture-transformed reads [0] expected ["unmeasured"]'])
    assert.deepEqual(checkFixtureCentre(reads([0], [4], [4], [4], undefined, [326])), ['fixture fixture-fixed reads [326] expected ["unmeasured"]'])
    // A bare text line above the room counted inside it masks 4px (r4), and an unmarked room must not read a number.
    assert.deepEqual(checkFixtureCentre(reads([0], [4], [4], [4], undefined, undefined, [-4])), ["fixture fixture-text reads [-4] expected [4]"])
    assert.deepEqual(checkFixtureCentre(reads([0], [4], [4], [4], undefined, undefined, [4], [0])), ['fixture fixture-unmarked reads [0] expected ["unmeasured"]'])
    assert.equal(checkFixtureCentre({}).length, 8)
  })

  it("pins the fixture's table counts to main's dt=1, raw=0 and marks the fixture table", () => {
    const dir = dirname(fileURLToPath(import.meta.url))
    const { expected } = JSON.parse(readFileSync(join(dir, "census-budget-baseline.json"), "utf8")).fixture
    assert.equal(expected.dt, 1)
    assert.equal(expected.raw, 0)
    assert.match(readFileSync(join(dir, "census-fixture.tsx"), "utf8"), /createElement\("table", \{ "data-datatable": ""/)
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

/**
 * The route contract's validators on their own (spec 020 FR-005, FR-009):
 * a route keeps only its declared keys, drops a value that does not parse,
 * takes back a number or boolean the router parsed as text, and its links
 * are typed by the destination route.
 */
import { describe, expect, expectTypeOf, it } from "vitest"
import { defaultParseSearch } from "@tanstack/react-router"
import { INTAKE_STEPS } from "@/features/library/session-intake"
import { PROJECT_TABS } from "@/features/projects/project-page"
import { BUILTIN_PRESETS } from "@/features/targets/targets-model"
import { IMPORT_STEP_VALUES, INTAKE_STEP_VALUES, overlaySearch, PROJECT_STAGE_VALUES, ROUTE_SEARCH, type RouteSearch, routeLink, routeSearch, searchValidator, stringifySearch, stringSearch } from "./route-contract"

describe("route search validators", () => {
  it("drops a key the route does not declare and keeps a typed key", () => {
    expect(routeSearch("/targets")({ q: "m31", unknown: "x" })).toEqual({ q: "m31" })
  })

  it("drops a value a typed key does not accept", () => {
    expect(routeSearch("/sessions/$sessionId")({ step: "bogus" })).toEqual({})
    expect(routeSearch("/targets")({ fav: "maybe", preset: "not_a_preset", view: "planned" })).toEqual({ view: "planned" })
    expect(routeSearch("/sessions")({ issues: "some", q: "" })).toEqual({})
  })

  it("keeps only a real calendar night (review 2181 #1)", () => {
    const night = (value: string) => routeSearch("/targets/$targetId")({ night: value, site: "s1" })
    expect(night("2028-02-29")).toEqual({ night: "2028-02-29", site: "s1" })
    for (const bad of ["not-a-date", "2027-02-29", "2026-13-01", "2026-12-1", "2026-12-11T00:00"]) expect(night(bad), bad).toEqual({ site: "s1" })
  })

  it("drops a bad Targets sort, catalogue or band and keeps the valid siblings (review 2181 #3)", () => {
    expect(routeSearch("/targets")({ sort: "bogus", cat: "nope", good: "X", q: "m31" })).toEqual({ q: "m31" })
    expect(routeSearch("/targets")({ sort: "-img_time", cat: "ngc,nope,messier", good: "Ha,X" })).toEqual({ sort: "-img_time", cat: "messier,ngc", good: "Ha" })
  })

  it("drops an unknown Import step under both of its names (review 2181 #3)", () => {
    expect(overlaySearch({ sheet: "import", importStep: "bogus" })).toEqual({ sheet: "import" })
    expect(routeSearch("/import")({ step: "bogus", import: "i1" })).toEqual({ import: "i1" })
    for (const step of IMPORT_STEP_VALUES) expect(overlaySearch({ importStep: step })).toEqual({ importStep: step })
  })

  it("keeps the Add location and pending links (review 2181 #2, #4)", () => {
    expect(routeSearch("/settings/locations")({ add: "captures" })).toEqual({ add: "captures" })
    expect(routeSearch("/settings/locations")({ add: "elsewhere" })).toEqual({})
    expect(routeSearch("/sessions")({ pending: "1" })).toEqual({ pending: "1" })
    expect(routeSearch("/sessions")({ pending: "yes" })).toEqual({})
  })

  it("reads a number or boolean the router parsed as its text, and drops objects", () => {
    expect(routeSearch("/targets")({ lookup: 1, q: 42, site: true, cat: { a: 1 } })).toEqual({ lookup: "1", q: "42", site: "true" })
  })

  it("keeps the Import sheet's keys on the root, and only those", () => {
    expect(overlaySearch({ sheet: "import", importId: "i1", importStep: "run", importLocation: "l1", q: "x" })).toEqual({ sheet: "import", importId: "i1", importStep: "run", importLocation: "l1" })
    expect(overlaySearch({ sheet: "other" })).toEqual({})
  })

  it("round-trips every declared key of every route", () => {
    for (const [path, schema] of Object.entries(ROUTE_SEARCH)) {
      const sample = Object.fromEntries(Object.keys(schema).map((key) => [key, sampleValue(path, key)]))
      expect(searchValidator(schema)(sample), path).toEqual(sample)
    }
  })

  it("keeps ?rig= as a list, once per picked rig, and drops empty or repeated values (EQB-FR-07)", () => {
    expect(routeSearch("/sessions")({ rig: ["a", "none", "a", ""] })).toEqual({ rig: ["a", "none"] })
    expect(routeSearch("/sessions")({ rig: "a" })).toEqual({ rig: ["a"] })
    expect(routeSearch("/sessions")({ rig: "" })).toEqual({})
    expect(routeSearch("/sessions")({ group: "rig" })).toEqual({ group: "rig" })
  })

  it("writes a list as the key repeated, and parseSearch reads it back (EQB-FR-07)", () => {
    const search = stringifySearch({ rig: ["a", "none"], q: "red", group: "rig" })
    expect(search).toBe("?q=red&group=rig&rig=a&rig=none")
    expect(routeSearch("/sessions")(defaultParseSearch(search))).toEqual({ rig: ["a", "none"], q: "red", group: "rig" })
    expect(stringifySearch({ q: "red" })).toBe("?q=red")
    expect(stringifySearch({})).toBe("")
  })

  it("carries a search on as plain strings", () => {
    expect(stringSearch({ a: "x", b: 2, c: undefined, d: { e: 1 } })).toEqual({ a: "x", b: "2" })
  })
})

describe("the contract's allow-lists follow the pages", () => {
  it("names every intake step, Project tab and built-in preset", () => {
    expect([...INTAKE_STEP_VALUES]).toEqual([...INTAKE_STEPS])
    for (const tab of PROJECT_TABS) expect(PROJECT_STAGE_VALUES).toContain(tab)
    for (const preset of BUILTIN_PRESETS) expect(routeSearch("/targets")({ preset })).toEqual({ preset })
  })
})

describe("typed links", () => {
  it("builds a link with params and a typed search", () => {
    expect(routeLink("/sessions/$sessionId", { params: { sessionId: "s1" }, search: { step: "review" } })).toEqual({ to: "/sessions/$sessionId", params: { sessionId: "s1" }, search: { step: "review" } })
    expect(routeLink("/targets", { search: { q: "m31", site: undefined } })).toEqual({ to: "/targets", search: { q: "m31" } })
    expect(routeLink("/activity")).toEqual({ to: "/activity" })
  })

  it("types each route's keys", () => {
    expectTypeOf<RouteSearch<"/sessions/$sessionId">>().toEqualTypeOf<{ step?: "target" | "rig" | "review" }>()
    expectTypeOf<RouteSearch<"/settings/locations">>().toEqualTypeOf<{ locationId?: string; issues?: "with-issues" | "dismissed"; add?: "captures" }>()
    // @ts-expect-error an unknown key does not compile
    routeLink("/activity", { search: { q: "x" } })
    // @ts-expect-error a value outside the allow-list does not compile
    routeLink("/sessions/$sessionId", { params: { sessionId: "s1" }, search: { step: "bogus" } })
    // @ts-expect-error a path with params needs them
    routeLink("/projects/$projectId", { search: { stage: "view" } })
  })
})

/** A value `key` of `path` accepts. */
function sampleValue(path: string, key: string): string | string[] {
  if (path === "/sessions" && key === "rig") return ["rig-a", "none"]
  if (path === "/calibration" && key === "view") return "raws"
  if (path === "/calibration" && key === "filter") return "to-stack"
  const enums: Record<string, string> = {
    sheet: "import",
    issues: "with-issues",
    severity: "warning",
    library: "1",
    new: "open",
    duplicate: "open",
    apply: "open",
    lookup: "1",
    view: "planned",
    mode: "browse",
    fav: "yes",
    preset: "fits_nicely",
    group: "night",
    filter: "needs-target",
    stage: "view",
    step: path === "/import" ? "run" : "review",
    cat: "messier",
    good: "Ha",
    sort: "-img_time",
    night: "2026-12-11",
    add: "captures",
    pending: "1",
  }
  return enums[key] ?? `${key}-value`
}

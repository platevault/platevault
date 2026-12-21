// @vitest-environment node
import { describe, expect, it } from "vitest"
import { EFFECTIVE, targetsPage } from "./__fixtures__/targets-host"
import { initialCriteria, sameCriteria } from "./targets-filter"

const planned = (over: Partial<typeof EFFECTIVE.values>) => targetsPage([], { criteria: { ...EFFECTIVE, values: { ...EFFECTIVE.values, ...over } } })

describe("initialCriteria", () => {
  // A Project's list answers with its own effective criteria, which the bar starts from.
  it("is the criteria the library planned the list under, Moon curves included", () => {
    const moon = { ...EFFECTIVE.values.moon, L: { distanceDeg: 90, widthDays: 7 } }
    expect(initialCriteria({ page: planned({ minAltitudeDeg: 45, darkness: "nautical", minDurationMinutes: 90, moon }) })).toEqual({ ...EFFECTIVE.values, minAltitudeDeg: 45, darkness: "nautical", minDurationMinutes: 90, moon })
  })
  it("is none without a page", () => expect(initialCriteria({ page: null })).toBeNull())
})

describe("sameCriteria", () => {
  it("sees an edit of one band's curve", () => {
    const moon = { ...EFFECTIVE.values.moon, OIII: { distanceDeg: 100, widthDays: 10 } }
    expect(sameCriteria(EFFECTIVE.values, { ...EFFECTIVE.values, moon })).toBe(false)
    expect(sameCriteria(EFFECTIVE.values, { ...EFFECTIVE.values })).toBe(true)
  })
})

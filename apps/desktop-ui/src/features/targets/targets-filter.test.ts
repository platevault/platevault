import { describe, expect, it } from "vitest"
import type { PlanCriteria } from "@/api/ipc"
import { CRITERIA, EFFECTIVE, targetsPage } from "./__fixtures__/targets-host"
import { initialCriteria, valuesOf } from "./targets-filter"

const with_ = (over: Partial<PlanCriteria>): PlanCriteria => ({ ...CRITERIA, ...over })
const planned = (over: Partial<typeof EFFECTIVE.values>) => targetsPage([], { criteria: { ...EFFECTIVE, values: { ...EFFECTIVE.values, ...over } } })

describe("initialCriteria", () => {
  // A Project's list answers with its own effective criteria, which the bar starts from.
  it("is the criteria the library planned the list under", () => expect(initialCriteria({ page: planned({ minAltitudeDeg: 45, darkness: "nautical", minDurationMinutes: 90 }) })).toEqual(with_({ minAltitudeDeg: 45, darkness: "nautical", minDurationMinutes: 90 })))
  it("is none without a page", () => expect(initialCriteria({ page: null })).toBeNull())
})

describe("valuesOf", () => {
  it("keeps the page's Moon curves under the bar's edited fields", () => {
    const sent = valuesOf(with_({ minAltitudeDeg: 20, darkness: "civil", minDurationMinutes: 15 }), EFFECTIVE.values)
    expect(sent).toEqual({ ...EFFECTIVE.values, minAltitudeDeg: 20, darkness: "civil", minDurationMinutes: 15 })
  })
})

import { describe, expect, it } from "vitest"
import type { PlanCriteria } from "@/api/ipc"
import { CRITERIA, targetsPage } from "./__fixtures__/targets-host"
import { initialCriteria } from "./targets-filter"

const with_ = (over: Partial<PlanCriteria>): PlanCriteria => ({ ...CRITERIA, ...over })

describe("initialCriteria", () => {
  const home = with_({ minAltitudeDeg: 20 })
  const project = with_({ minAltitudeDeg: 45 })
  // A Project's list answers with its own stored criteria, which the bar starts from instead of Home's.
  it("is the criteria the library stored for the list", () => expect(initialCriteria({ page: targetsPage([], { storedCriteria: project }), home })).toEqual(project))
  it("is Home's without a page", () => expect(initialCriteria({ page: null, home })).toEqual(home))
  it("is Home's while none are stored for the list", () => expect(initialCriteria({ page: targetsPage([], { storedCriteria: null }), home })).toEqual(home))
  it("is none without either", () => expect(initialCriteria({ page: null, home: null })).toBeNull())
})

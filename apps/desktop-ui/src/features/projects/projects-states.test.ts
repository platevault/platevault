import { PROJECT_LIFECYCLES } from "@/api/ipc"
import { describe, expect, it } from "vitest"
import { STATES } from "./projects-page"

describe("the Projects State facet", () => {
  it("offers every generated lifecycle except Closing, which reads with Closed", () => {
    expect(STATES).toEqual(["open", "closed", "archived"])
    expect(STATES).toEqual(PROJECT_LIFECYCLES.filter((l) => l !== "closing"))
  })
})

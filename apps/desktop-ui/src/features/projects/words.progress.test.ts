/** The counts a running Apply shows, from what its status reads. */
import { describe, expect, it } from "vitest"
import { m } from "@/lib/i18n"
import { applyCounts } from "./words"

describe("applyCounts", () => {
  it("counts the sources checked while Apply verifies them", () => {
    expect(applyCounts(m, { phase: "reserved", placed: 3, total: 242 })).toEqual({ done: 3, total: 242, unit: "sources" })
    expect(applyCounts(m, { phase: "sources_verified", placed: 242, total: 242 })).toEqual({ done: 242, total: 242, unit: "sources" })
  })

  it("counts the files placed while it builds", () => {
    expect(applyCounts(m, { phase: "building", placed: 10, total: 242 })).toEqual({ done: 10, total: 242, unit: "files" })
  })

  it("has no counts before a total is known or in a phase with none", () => {
    expect(applyCounts(m, { phase: "reserved", placed: 0, total: 0 })).toBeNull()
    expect(applyCounts(m, { phase: "old_moved", placed: 242, total: 242 })).toBeNull()
  })
})

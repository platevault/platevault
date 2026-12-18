import { describe, expect, it } from "vitest"
import src from "./sessions-tab.tsx?raw"

// Goals are the Project's purpose (J20 S3): they render above Groups, Held frames, Suggestions and Subjects.
describe("Project sessions tab section order", () => {
  it("lists Goals before Groups, Held frames, Suggestions and Subjects", () => {
    const block = src.slice(src.indexOf("const sections: DetailSection[] = ["))
    const order = [...block.slice(0, block.indexOf("]\n")).matchAll(/^\s+(\w+Section)\(/gm)].map((m) => m[1])
    expect(order).toEqual(["goalsSection", "groupsSection", "heldSection", "suggestionsSection", "subjectsSection"])
  })
})

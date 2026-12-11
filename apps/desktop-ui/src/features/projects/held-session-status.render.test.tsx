import { cleanup, render } from "@testing-library/react"
import { afterEach, describe, expect, it } from "vitest"
import type { EvidenceItem } from "@/api/ipc"
import { HeldSessionStatusLines } from "./held-session-status-lines"
import type { HeldSessionStatus } from "./held-session-status"

const base = (over: Partial<HeldSessionStatus>): HeldSessionStatus => ({
  read: "ready", availability: "offline", counts: { total: 2, live: 0, unavailable: 2, trashed: 0 }, countsAreLastObserved: true, noLiveCopy: true, lastObservedAt: null, readiness: null, target: null, ...over,
})
const target = (items: EvidenceItem[], over = {}) => ({ state: "confirmed" as const, confirmed: true, items, evidence: items.map((i) => i.kind), changed: false, subjectId: "t2", subjectName: null, ...over })

describe("HeldSessionStatusLines", () => {
  afterEach(cleanup)
  it("names the replacement Target and says a disagreeing alias disagrees", () => {
    const { container } = render(<HeldSessionStatusLines status={base({ target: target([{ kind: "alias", normalized: "m42", agrees: false }], { changed: true, subjectName: "M42" }) })} />)
    expect(container.textContent).toContain("Target changed to M42")
    expect(container.textContent).toContain("Name does not match m42")
    expect(container.textContent).not.toContain("Name matches")
  })
  it("shows last-observed counts without a date", () => {
    const { container } = render(<HeldSessionStatusLines status={base({})} />)
    expect(container.textContent).toContain("Last observed: 0 of 2 frames")
  })
  it("marks an unconfirmed suggestion", () => {
    const { container } = render(<HeldSessionStatusLines status={base({ target: target([], { state: "suggested", confirmed: false }) })} />)
    expect(container.textContent).toContain("Suggested, not confirmed")
  })
})

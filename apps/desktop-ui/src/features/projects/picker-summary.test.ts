// @vitest-environment node
/** The picker's summary (066 VSEL-FR-08/09, J21 S6/S8): verified usable frames only. */
import { describe, expect, it } from "vitest"
import { pickerSummary } from "./picker-summary"
import { asset, row } from "./session-picker-fixture"

describe("summary (VSEL-FR-08/09)", () => {
  it("counts usable frames with a live copy by channel, group and total", () => {
    const s = pickerSummary([row({ id: "a", qualities: ["usable", "usable", "unusable"] }), row({ id: "b", filter: "OIII", qualities: ["usable", "unreviewed"] })])
    expect(s.total).toEqual({ frames: 3, seconds: 900 })
    expect(s.byChannel).toEqual([
      { channel: "Ha", totals: { frames: 2, seconds: 600 } },
      { channel: "OIII", totals: { frames: 1, seconds: 300 } },
    ])
    expect(s.byRig).toEqual([{ rigId: "rig-redcat", totals: { frames: 3, seconds: 900 } }])
    expect(s.unusable).toBe(1)
    expect(s.unreviewed).toBe(1)
    expect(s.unresolved).toEqual([])
  })

  it("never counts an offline session's last-observed frames as verified", () => {
    const s = pickerSummary([row({ id: "offline", availability: "offline", qualities: ["usable", "usable"] })])
    expect(s.total.frames).toBe(0)
    expect(s.unresolved.map((u) => [u.row.sessionId, u.lastObserved])).toEqual([["offline", 2]])
  })

  it("counts a capture once when two selected sessions share its copy", () => {
    const shared = asset("shared", "available")
    const a = row({ id: "a", qualities: ["usable", "usable"], assets: [shared, asset("a1", "available")] })
    const b = row({ id: "b", qualities: ["usable"], assets: [shared] })
    expect(pickerSummary([a, b]).total).toEqual({ frames: 2, seconds: 600 })
  })

  it("counts a shared capture as verified whichever session holds the live copy, in either order", () => {
    const a = row({ id: "a", availability: "offline", qualities: ["usable"], assets: [asset("x-off", "offline")] })
    const b = row({ id: "b", qualities: ["usable"], assets: [asset("x-on", "available")] })
    // One logical capture: each session's member lists both copies.
    a.captures[0]!.copies = ["x-off", "x-on"]
    b.captures[0]!.copies = ["x-off", "x-on"]
    for (const rows of [[a, b], [b, a]]) {
      const s = pickerSummary(rows)
      expect(s.total.frames).toBe(1)
      expect(s.unresolved).toEqual([])
    }
  })
})

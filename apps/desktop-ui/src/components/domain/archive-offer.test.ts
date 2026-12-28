import { describe, expect, it } from "vitest"
import type { ArchiveFile, ArchiveSessionOffer, ItemReason, TrashCandidate } from "@/api/ipc"
import { m } from "@/lib/i18n"
import { movable, offerStatus, trashRows } from "./archive-offer"

const file = { from: "/a/1.fits", to: "/b/1.fits", sizeBytes: 10 } as unknown as ArchiveFile
const offer = (over: Partial<ArchiveSessionOffer> = {}): ArchiveSessionOffer => ({ sessionId: "s1", files: [file], keptBy: [], hold: null, ...over })
const wire = (display: string) => ({ encoding: "unix-bytes", payload: [], display })
const hold = { code: "destination_occupied" } as unknown as ItemReason
const reasonOf = (code: string) => `reason:${code}`

describe("archive offer", () => {
  it("moves only a session with files that nothing keeps or holds", () => {
    expect(movable(offer())).toBe(true)
    expect(movable(offer({ keptBy: ["p1"] }))).toBe(false)
    expect(movable(offer({ hold }))).toBe(false)
    expect(movable(offer({ files: [] }))).toBe(false)
  })

  it("words why a session moves or stays, project before hold before files", () => {
    expect(offerStatus(m, offer({ keptBy: ["Crab", "M31"], hold }), reasonOf)).toBe(m.wrapup_stays_used_by({ names: "Crab, M31" }))
    expect(offerStatus(m, offer({ hold }), reasonOf)).toBe("reason:destination_occupied")
    expect(offerStatus(m, offer({ files: [] }), reasonOf)).toBe(m.wrapup_nothing_to_archive())
    expect(offerStatus(m, offer(), reasonOf)).toBe(m.wrapup_moves())
  })

  it("splits an item's bytes across its files and names the copy a duplicate keeps", () => {
    const item = { id: "i1", files: [wire("/a/1.fits"), wire("/a/2.fits")], sizeBytes: 100, kept: wire("/a/keep.fits") } as unknown as TrashCandidate
    const rows = trashRows(m, [item])
    expect(rows.map((r) => r.size)).toEqual([50, 50])
    expect(rows.every((r) => r.action === "trash")).toBe(true)
    expect(rows[0]?.status?.label).toBe(m.wrapup_keeps_copy({ name: "/a/keep.fits" }))
  })
})

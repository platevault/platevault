// @vitest-environment node
import { describe, expect, it } from "vitest"
import { createQueryClient, libraryKey } from "@/api/query"
import { invalidateLibraryReads } from "./queries"

describe("invalidateLibraryReads", () => {
  it("refreshes the Targets rows, which read Home's stored criteria and the sessions' Targets", async () => {
    const client = createQueryClient()
    const rows = libraryKey("planningTargetRows")
    client.setQueryData(rows, {})
    await invalidateLibraryReads(client)
    expect(client.getQueryState(rows)?.isInvalidated).toBe(true)
  })

  it("refreshes the Sessions browse, so a rig rename or a rig confirmation shows on the next read (EQB-AC-10)", async () => {
    const client = createQueryClient()
    const browse = libraryKey("librarySessionsBrowse", { after: null, limit: 500 })
    client.setQueryData(browse, {})
    await invalidateLibraryReads(client)
    expect(client.getQueryState(browse)?.isInvalidated).toBe(true)
  })
})

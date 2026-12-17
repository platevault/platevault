/**
 * Sessions › Archive…'s review of what moves (STO-FR-06): each session's own
 * files under its row, and the session named beside each link it repoints.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen, waitFor, within } from "@testing-library/react"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import type { NativePathWire, Session } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { sessionLabel } from "@/components/domain/session-label"
import { m } from "@/lib/i18n"
import { ArchiveSessionsDialog } from "./sessions-archive"

const encode = (display: string): NativePathWire => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })
const archiveFile = (assetId: string, name: string) => ({ assetId, from: encode(`/Astro/Lights/${name}`), to: encode(`/Archive/${name}`), sizeBytes: 100 })
const place = {
  id: "loc-1",
  name: "Lights",
  path: encode("/Archive"),
  role: "captures",
  identity: { volume: { filesystem: "apfs", stableId: "vol-a", fileIdsStable: true, case: "insensitive", normalization: "insensitive" }, fileId: null },
  decisionRevision: 1,
  availability: "available",
  freeBytes: 5000,
  usedBytes: 1000,
  lowSpace: false,
  lastObservedAt: null,
  lifecycle: "active",
  volumeKind: "local",
}

const S5 = "55555555-5555-5555-5555-555555555555"
const S6 = "66666666-6666-6666-6666-666666666666"
const sessionOf = (filter: string) => ({ key: `night=2026-10-01|filter=${filter}|exposure_s=300`, framing: null }) as unknown as Session
const sessions: Record<string, Session> = { [S5]: sessionOf("OIII"), [S6]: sessionOf("SII") }

const original = globalThis.ResizeObserver
beforeAll(() => {
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  } as unknown as typeof ResizeObserver
})
afterAll(() => {
  globalThis.ResizeObserver = original
})
afterEach(() => {
  cleanup()
  clearMocks()
})

describe("Sessions › Archive… review (STO-FR-06)", () => {
  it("lists each session's own files from and to, and names the session beside each link it repoints", async () => {
    mockIPC((command, args) => {
      const fields = (args ?? {}) as Record<string, unknown>
      if (command === "plugin:event|listen") return fields.handler
      if (command === "archive_destinations") return [{ location: place, isDefault: true }]
      if (command === "library_session") return { detail: { summary: { session: sessions[String(fields.sessionId)] } } }
      if (command === "sessions_archive_review")
        return {
          projectId: null,
          destination: "loc-1",
          sessions: [
            { sessionId: S5, files: [archiveFile("a5", "s5.fits")], keptBy: [], hold: null },
            { sessionId: S6, files: [archiveFile("a6", "s6.fits"), archiveFile("a7", "s7.fits")], keptBy: [], hold: null },
          ],
          links: [{ projectId: "p-d", project: "Project D", generation: 1, seq: 1, assetId: "a6", link: encode("/Views/D/s6.fits") }],
          digest: "d",
        }
      return null
    })
    render(
      <QueryClientProvider client={createQueryClient()}>
        <ArchiveSessionsDialog sessionIds={[S5, S6]} open onOpenChange={() => undefined} onReport={() => undefined} />
      </QueryClientProvider>,
    )
    const dialog = await screen.findByRole("dialog")
    const oiii = sessionLabel(m, sessions[S5]!)
    const sii = sessionLabel(m, sessions[S6]!)
    // Each session's row opens to its own files, from and to.
    const filesOf = (label: string) =>
      within(within(dialog).getByRole("table", { name: m.wrapup_archive_session_files({ session: label }) }))
        .getAllByRole("row")
        .slice(1)
        .map((row) => [within(row).getByRole("rowheader").textContent, row.textContent?.includes(`/Archive/${row.textContent.match(/(s\d)\.fits/)?.[1]}.fits`)])
    await waitFor(() => expect(filesOf(sii)).toEqual([["/Astro/Lights/s6.fits", true], ["/Astro/Lights/s7.fits", true]]))
    expect(filesOf(oiii)).toEqual([["/Astro/Lights/s5.fits", true]])
    const link = within(within(dialog).getByRole("table", { name: m.wrapup_link_updates() })).getByText("/Views/D/s6.fits").closest("tr") as HTMLElement
    expect(within(link).getByText(sii)).toBeInTheDocument()
  })
})

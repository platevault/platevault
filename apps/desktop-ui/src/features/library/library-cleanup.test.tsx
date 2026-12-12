/**
 * Sessions › Clean up library… (STO-FR-18): the reviewed Unusable and
 * duplicate-copy clean-ups outside any Project, their refusals, an empty
 * review, a review that moved since, and the returned results.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { useState } from "react"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import type { LibraryCleanupReport, LibraryCleanupReview, NativePathWire } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { NoticeSlot } from "@/components/app/feedback"
import { LibraryCleanupDialog, useCleanupReport } from "./library-cleanup"

const path = (display: string): NativePathWire => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })

const REVIEW: LibraryCleanupReview = {
  digest: "dg1",
  groups: [
    {
      group: "rejected_frames",
      items: [{ id: "frame-u1", files: [path("/Lights/U-1.fit"), path("/Spare/U-1.fit")], sizeBytes: 2000, kept: null }],
      sizeBytes: 2000,
      refused: [{ id: "frame-u2", path: path("/Lights/U-2.fit"), reason: { code: "protected", detail: "pinned" } }],
      preselected: false,
    },
    {
      group: "duplicate_copies",
      items: [
        { id: "asset-c1", files: [path("/Spare/C-1.fit")], sizeBytes: 1000, kept: path("/Cold/C-1.fit") },
        { id: "asset-c2", files: [path("/Spare/C-2.fit")], sizeBytes: 1000, kept: path("/Cold/C-2.fit") },
      ],
      sizeBytes: 2000,
      refused: [{ id: "asset-s1", path: path("/Scratch/S-1.fit"), reason: { code: "trash_unsupported", detail: "" } }],
      preselected: false,
    },
  ],
}

const conflict = { code: "conflict", identity: null, scope: null, retry: "review", currentRevision: null, successors: [], window: null, correction: null }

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

function Harness() {
  const [report, setReport] = useState<LibraryCleanupReport | null>(null)
  const notice = useCleanupReport(report, () => setReport(null))
  return (
    <>
      <NoticeSlot notice={notice} />
      {report ? null : <LibraryCleanupDialog open onOpenChange={() => undefined} onReport={setReport} />}
    </>
  )
}

function renderDialog() {
  render(
    <QueryClientProvider client={createQueryClient()}>
      <Harness />
    </QueryClientProvider>,
  )
  return userEvent.setup()
}

describe("Clean up library (STO-FR-18)", () => {
  it("lists both clean-ups with what each keeps and refuses, ticks nothing, and moves only the ticked copy", async () => {
    const sent: unknown[] = []
    mockIPC((command, args) => {
      if (command === "library_cleanup_review") return REVIEW
      if (command === "library_cleanup") {
        sent.push((args as { request: unknown }).request)
        return { moved: [path("/Spare/C-1.fit")], refused: [], partial: [], uncertain: [], unrecorded: [] } satisfies LibraryCleanupReport
      }
      return null
    })
    const user = renderDialog()
    const dialog = await screen.findByRole("dialog", { name: "Clean up library" })
    expect(await within(dialog).findByRole("table", { name: "Move 1 Unusable frame to Trash (2.0 KB)" })).toBeInTheDocument()
    expect(within(dialog).getByRole("table", { name: "Move 2 duplicate copies to Trash (2.0 KB)" })).toBeInTheDocument()
    expect(within(dialog).getByText("Keeps /Cold/C-1.fit")).toBeInTheDocument()
    // Refusals with their reasons.
    const kept = within(dialog).getByRole("table", { name: "2 items stayed in place" })
    expect(within(within(kept).getByText("/Lights/U-2.fit").closest("tr") as HTMLElement).getByText("Protected")).toBeInTheDocument()
    expect(within(kept).getByText("/Scratch/S-1.fit")).toBeInTheDocument()
    // Nothing is preselected, so Move to Trash waits.
    const move = within(dialog).getByRole("button", { name: "Move to Trash" })
    expect(move).toHaveAttribute("aria-disabled", "true")
    await user.click(within(within(dialog).getByText("/Spare/C-1.fit").closest("tr") as HTMLElement).getByRole("checkbox"))
    expect(within(dialog).getByText("Files to Trash: 1")).toBeInTheDocument()
    await user.click(within(dialog).getByRole("button", { name: "Move to Trash" }))
    await waitFor(() => expect(sent).toEqual([{ digest: "dg1", selected: [{ group: "duplicate_copies", id: "asset-c1" }] }]))
    const result = await screen.findByRole("table", { name: "Moved 1 files to the Trash · 0 stayed" })
    expect(within(within(result).getByText("/Spare/C-1.fit").closest("tr") as HTMLElement).getByText("Moved to the Trash")).toBeInTheDocument()
  })

  it("names an empty review per clean-up", async () => {
    mockIPC((command) => (command === "library_cleanup_review" ? { digest: "dg0", groups: [] } : null))
    renderDialog()
    const dialog = await screen.findByRole("dialog", { name: "Clean up library" })
    expect(await within(dialog).findByRole("table", { name: "Move Unusable frames to Trash: none left" })).toBeInTheDocument()
    expect(within(dialog).getByRole("table", { name: "Move duplicate copies to Trash: none left" })).toBeInTheDocument()
  })

  it("holds Move to Trash after a refused review until the re-read review differs", async () => {
    mockIPC((command) => {
      if (command === "library_cleanup_review") return REVIEW
      if (command === "library_cleanup") throw conflict
      return null
    })
    const user = renderDialog()
    const dialog = await screen.findByRole("dialog", { name: "Clean up library" })
    await user.click(within((await within(dialog).findByText("/Spare/C-2.fit")).closest("tr") as HTMLElement).getByRole("checkbox"))
    await user.click(within(dialog).getByRole("button", { name: "Move to Trash" }))
    expect(await within(dialog).findByText("The review changed. Check it again, then move.")).toBeInTheDocument()
    await waitFor(() => expect(within(dialog).getByRole("button", { name: /^(Move to Trash|Retry)$/ })).toHaveAttribute("aria-disabled", "true"))
  })

  it("sends the re-read review's digest after a refused one", async () => {
    let digest = "dg1"
    const sent: string[] = []
    mockIPC((command, args) => {
      if (command === "library_cleanup_review") return { ...REVIEW, digest }
      if (command === "library_cleanup") {
        sent.push((args as { request: { digest: string } }).request.digest)
        if (digest === "dg1") {
          digest = "dg2"
          throw conflict
        }
        return { moved: [path("/Spare/C-2.fit")], refused: [], partial: [], uncertain: [], unrecorded: [] } satisfies LibraryCleanupReport
      }
      return null
    })
    const user = renderDialog()
    const dialog = await screen.findByRole("dialog", { name: "Clean up library" })
    await user.click(within((await within(dialog).findByText("/Spare/C-2.fit")).closest("tr") as HTMLElement).getByRole("checkbox"))
    await user.click(within(dialog).getByRole("button", { name: "Move to Trash" }))
    const again = await waitFor(() => {
      const button = within(dialog).getByRole("button", { name: /^(Move to Trash|Retry)$/ })
      expect(button).not.toHaveAttribute("aria-disabled", "true")
      return button
    })
    await user.click(again)
    await waitFor(() => expect(sent).toEqual(["dg1", "dg2"]))
  })

  it("reports each item that stayed with its outcome and reason", async () => {
    mockIPC((command) => {
      if (command === "library_cleanup_review") return REVIEW
      if (command === "library_cleanup")
        return {
          moved: [path("/Lights/U-1.fit")],
          refused: [],
          partial: [{ id: "frame-u1", path: path("/Spare/U-1.fit"), reason: { code: "trash_failed", detail: "" } }],
          uncertain: [],
          unrecorded: [{ id: "asset-c2", path: path("/Spare/C-2.fit"), reason: { code: "interrupted", detail: "" } }],
        } satisfies LibraryCleanupReport
      return null
    })
    const user = renderDialog()
    const dialog = await screen.findByRole("dialog", { name: "Clean up library" })
    await user.click(within((await within(dialog).findByText("/Lights/U-1.fit")).closest("tr") as HTMLElement).getByRole("checkbox"))
    await user.click(within(dialog).getByRole("button", { name: "Move to Trash" }))
    const table = await screen.findByRole("table", { name: "Moved 1 files to the Trash · 2 stayed" })
    expect(within(within(table).getByText("/Spare/U-1.fit").closest("tr") as HTMLElement).getByText(/^Other copies moved · /)).toBeInTheDocument()
    expect(within(within(table).getByText("/Spare/C-2.fit").closest("tr") as HTMLElement).getByText(/^Moved, not recorded · /)).toBeInTheDocument()
  })
})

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
      refused: [
        { id: "frame-u2", path: path("/Lights/U-2.fit"), reason: { code: "pinned_by_calibration", detail: "pinned", nowAt: null } },
        { id: "frame-u3", path: path("/Lights/U-3.fit"), reason: { code: "in_project_view", detail: "View of M31", nowAt: null } },
      ],
      preselected: false,
    },
    {
      group: "duplicate_copies",
      items: [
        { id: "asset-c1", files: [path("/Spare/C-1.fit")], sizeBytes: 1000, kept: path("/Cold/C-1.fit") },
        { id: "asset-c2", files: [path("/Spare/C-2.fit")], sizeBytes: 1000, kept: path("/Cold/C-2.fit") },
      ],
      sizeBytes: 2000,
      refused: [{ id: "asset-s1", path: path("/Scratch/S-1.fit"), reason: { code: "trash_unsupported", detail: "", nowAt: null } }],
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
    const kept = within(dialog).getByRole("table", { name: "3 items stayed in place" })
    expect(within(within(kept).getByText("/Lights/U-2.fit").closest("tr") as HTMLElement).getByText("Pinned by a session's calibration")).toBeInTheDocument()
    expect(within(within(kept).getByText("/Lights/U-3.fit").closest("tr") as HTMLElement).getByText("In an open Project's View")).toBeInTheDocument()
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
    expect(await within(dialog).findByText("Review changed")).toBeInTheDocument()
    await waitFor(() => expect(within(dialog).getByRole("button", { name: /^(Move to Trash|Retry)$/ })).toHaveAttribute("aria-disabled", "true"))
  })

  it("clears the ticks when the review changes, so a frame that gained a copy moves only once ticked again, at the new digest", async () => {
    let digest = "dg1"
    const sent: unknown[] = []
    // dg2 gives the same frame ID one more copy.
    const grown = (review: LibraryCleanupReview): LibraryCleanupReview => ({
      ...review,
      groups: review.groups.map((g) => (g.group === "rejected_frames" ? { ...g, items: g.items.map((i) => ({ ...i, files: [...i.files, path("/Cold/U-1.fit")], sizeBytes: 3000 })) } : g)),
    })
    mockIPC((command, args) => {
      if (command === "library_cleanup_review") return digest === "dg1" ? REVIEW : { ...grown(REVIEW), digest }
      if (command === "library_cleanup") {
        sent.push((args as { request: unknown }).request)
        if (digest === "dg1") {
          digest = "dg2"
          throw conflict
        }
        return { moved: [path("/Lights/U-1.fit")], refused: [], partial: [], uncertain: [], unrecorded: [] } satisfies LibraryCleanupReport
      }
      return null
    })
    const user = renderDialog()
    const dialog = await screen.findByRole("dialog", { name: "Clean up library" })
    await user.click(within((await within(dialog).findByText("/Lights/U-1.fit")).closest("tr") as HTMLElement).getByRole("checkbox"))
    await user.click(within(dialog).getByRole("button", { name: "Move to Trash" }))
    // The new review is on screen, unticked: Retry waits for a fresh tick.
    const row = within((await within(dialog).findByText("3 items")).closest("tr") as HTMLElement)
    expect(row.getByRole("checkbox")).not.toBeChecked()
    const button = () => within(dialog).getByRole("button", { name: /^(Move to Trash|Retry)$/ })
    expect(button()).toHaveAttribute("aria-disabled", "true")
    await user.click(row.getByRole("checkbox"))
    await waitFor(() => expect(button()).not.toHaveAttribute("aria-disabled", "true"))
    await user.click(button())
    await waitFor(() => expect(sent).toEqual([
      { digest: "dg1", selected: [{ group: "rejected_frames", id: "frame-u1" }] },
      { digest: "dg2", selected: [{ group: "rejected_frames", id: "frame-u1" }] },
    ]))
  })

  it("reports each item that stayed with its outcome and reason", async () => {
    mockIPC((command) => {
      if (command === "library_cleanup_review") return REVIEW
      if (command === "library_cleanup")
        return {
          moved: [path("/Lights/U-1.fit"), path("/Spare/C-2.fit")],
          refused: [{ id: "frame-u3", path: path("/Lights/U-3.fit"), reason: { code: "in_project_view", detail: "", nowAt: null } }],
          partial: [{ id: "frame-u1", path: path("/Spare/U-1.fit"), reason: { code: "trash_failed", detail: "", nowAt: null } }],
          uncertain: [{ id: "asset-c1", path: path("/Spare/C-1.fit"), reason: { code: "interrupted", detail: "", nowAt: null } }],
          unrecorded: [{ id: "asset-c2", path: path("/Spare/C-2.fit"), reason: { code: "interrupted", detail: "", nowAt: null } }],
        } satisfies LibraryCleanupReport
      return null
    })
    const user = renderDialog()
    const dialog = await screen.findByRole("dialog", { name: "Clean up library" })
    await user.click(within((await within(dialog).findByText("/Lights/U-1.fit")).closest("tr") as HTMLElement).getByRole("checkbox"))
    await user.click(within(dialog).getByRole("button", { name: "Move to Trash" }))
    // A moved copy whose record failed is one move, not a stay; an unproven move is counted on its own.
    const table = await screen.findByRole("table", { name: "Moved 2 files to the Trash · 2 stayed · 1 not proven" })
    expect(within(table).getAllByText("/Spare/C-2.fit")).toHaveLength(1)
    expect(within(within(table).getByText("/Spare/C-2.fit").closest("tr") as HTMLElement).getByText("Moved, not recorded")).toBeInTheDocument()
    expect(within(within(table).getByText("/Spare/U-1.fit").closest("tr") as HTMLElement).getByText(/^Other copies moved · /)).toBeInTheDocument()
    expect(within(within(table).getByText("/Lights/U-3.fit").closest("tr") as HTMLElement).getByText("Refused · In an open Project's View")).toBeInTheDocument()
    expect(within(within(table).getByText("/Spare/C-1.fit").closest("tr") as HTMLElement).getByText(/^Location not proven · /)).toBeInTheDocument()
  })

  it("reports a copy whose path another file took and couldn't be put back as not proven, with where it was last known, and the clean-up as stopped", async () => {
    mockIPC((command) => {
      if (command === "library_cleanup_review") return REVIEW
      if (command === "library_cleanup")
        return {
          moved: [],
          refused: [{ id: "asset-c2", path: path("/Spare/C-2.fit"), reason: { code: "stopped", detail: "", nowAt: null } }],
          partial: [],
          uncertain: [{ id: "asset-c1", path: path("/Spare/C-1.fit"), reason: { code: "put_back_failed", detail: "it could not be returned; last known at /Spare/.platevault-trash-1/C-1.fit", nowAt: null } }],
          unrecorded: [],
        } satisfies LibraryCleanupReport
      return null
    })
    const user = renderDialog()
    const dialog = await screen.findByRole("dialog", { name: "Clean up library" })
    await user.click(within((await within(dialog).findByText("/Spare/C-1.fit")).closest("tr") as HTMLElement).getByRole("checkbox"))
    await user.click(within(dialog).getByRole("button", { name: "Move to Trash" }))
    const table = await screen.findByRole("table", { name: "Moved 0 files to the Trash · 1 stayed · 1 not proven" })
    expect(within(within(table).getByText("/Spare/C-1.fit").closest("tr") as HTMLElement).getByText("Location not proven · Not put back · it could not be returned; last known at /Spare/.platevault-trash-1/C-1.fit")).toBeInTheDocument()
    expect(within(within(table).getByText("/Spare/C-2.fit").closest("tr") as HTMLElement).getByText("Refused · Stopped before it moved")).toBeInTheDocument()
    expect(screen.queryByRole("button", { name: "Reveal location" })).not.toBeInTheDocument()
  })

  it("words an uncertain Trash move as not confirmed, never refused, and shows its detail", async () => {
    const detail = "the move to the OS Trash completed; /home/u/.local/share/Trash/files/C-1.fit could not be read (Permission denied)"
    mockIPC((command) => {
      if (command === "library_cleanup_review") return REVIEW
      if (command === "library_cleanup")
        return {
          moved: [],
          refused: [],
          partial: [],
          uncertain: [{ id: "asset-c1", path: path("/Spare/C-1.fit"), reason: { code: "trash_failed", detail, nowAt: null } }],
          unrecorded: [],
        } satisfies LibraryCleanupReport
      return null
    })
    const user = renderDialog()
    const dialog = await screen.findByRole("dialog", { name: "Clean up library" })
    await user.click(within((await within(dialog).findByText("/Spare/C-1.fit")).closest("tr") as HTMLElement).getByRole("checkbox"))
    await user.click(within(dialog).getByRole("button", { name: "Move to Trash" }))
    const table = await screen.findByRole("table", { name: "Moved 0 files to the Trash · 0 stayed · 1 not proven" })
    const row = within(table).getByText("/Spare/C-1.fit").closest("tr") as HTMLElement
    expect(within(row).getByText(`Location not proven · Trash outcome not confirmed · ${detail}`)).toBeInTheDocument()
    expect(row.textContent).not.toContain("refused")
  })

  it("tells apart two moved files whose names display alike, and marks only the unrecorded one", async () => {
    const lossy = (byte: number): NativePathWire => ({ encoding: "unix-bytes", payload: [47, byte], display: "/\uFFFD" })
    mockIPC((command) => {
      if (command === "library_cleanup_review") return REVIEW
      if (command === "library_cleanup")
        return {
          moved: [lossy(255), lossy(254)],
          refused: [],
          partial: [],
          uncertain: [],
          unrecorded: [{ id: "asset-c2", path: lossy(255), reason: { code: "interrupted", detail: "", nowAt: null } }],
        } satisfies LibraryCleanupReport
      return null
    })
    const user = renderDialog()
    const dialog = await screen.findByRole("dialog", { name: "Clean up library" })
    await user.click(within((await within(dialog).findByText("/Lights/U-1.fit")).closest("tr") as HTMLElement).getByRole("checkbox"))
    await user.click(within(dialog).getByRole("button", { name: "Move to Trash" }))
    const table = await screen.findByRole("table", { name: "Moved 2 files to the Trash · 0 stayed" })
    expect(within(table).getAllByText("/\\xFF")).toHaveLength(1)
    expect(within(table).getAllByText("/\\xFE")).toHaveLength(1)
    expect(within(table).getAllByText("Moved, not recorded")).toHaveLength(1)
  })
})

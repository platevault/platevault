/**
 * The Apply sheet's space lines (J25 S5): in Copies mode the installed View
 * stays until the swap, so the sheet states the peak space both Views take
 * and flags a shortfall when the new View does not fit in the free space.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen } from "@testing-library/react"
import { afterEach, describe, expect, it } from "vitest"
import type { ApplyPreview_Serialize, NativePathWire, ProjectSummary } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { formatBytes } from "@/lib/format"
import { m } from "@/lib/i18n"
import { ApplySheet } from "./apply-sheet"
import { resetApplyRuns } from "./apply-run"

const PROJECT = "11111111-1111-1111-1111-111111111111"
const path = (display: string): NativePathWire => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })
const HEADER: ProjectSummary = { id: PROJECT, name: "NGC 7000 HOO", lifecycle: "open", revision: 4, subjects: ["NGC 7000"], rigCount: 1, goalCount: 0 }
const GB = 1_000_000_000

function preview(over: Partial<ApplyPreview_Serialize> = {}): ApplyPreview_Serialize {
  return {
    projectId: PROJECT,
    desiredRevision: 4,
    appliedGeneration: 1,
    basisDigest: "digest-a",
    projectFolder: path("/p/NGC 7000 HOO"),
    mode: "copies",
    entries: [],
    footprint: { frames: 218, bytes: 6 * GB, cloned: 0, linked: 0 },
    excludedCount: 0, operationCount: 0, otherModeFootprint: { frames: 0, bytes: 0, cloned: 0, linked: 0 }, installedFootprint: { frames: 208, bytes: 5 * GB, cloned: 0, linked: 0 },
    freeBytes: 20 * GB,
    freeUnreadable: false,
    foreign: [],
    changedCopies: [],
    leftovers: [],
    darkKeys: {},
    blockers: [],
    ...over,
  }
}

function open(sheet: ApplyPreview_Serialize) {
  mockIPC((command) => (command === "project_apply_preview" ? sheet : null))
  render(
    <QueryClientProvider client={createQueryClient()}>
      <ApplySheet header={HEADER} onClose={() => undefined} />
    </QueryClientProvider>,
  )
}

/** The value a key-value label shows. */
async function valueOf(label: string) {
  const term = await screen.findByText(label, { selector: "dt" })
  return term.nextElementSibling?.textContent
}

afterEach(() => {
  cleanup()
  clearMocks()
  resetApplyRuns()
})

describe("Apply sheet: space for two Views", () => {
  it("states the peak both Views take and the free space", async () => {
    open(preview())
    expect(await valueOf(m.apply_sheet_peak_space())).toBe(formatBytes(11 * GB))
    expect(await valueOf(m.run_check_space())).toBe(formatBytes(20 * GB))
  })

  it("flags a shortfall when the new View does not fit in the free space", async () => {
    open(preview({ freeBytes: 4 * GB }))
    expect(await valueOf(m.run_check_space())).toBe(`${formatBytes(4 * GB)} · ${m.apply_refused_space()}`)
  })

  it("shows an error, not a dash, when the free space cannot be read", async () => {
    open(preview({ freeBytes: null, freeUnreadable: true }))
    expect(await valueOf(m.run_check_space())).toBe(m.status_unreadable())
  })

  it("keeps a dash for no processing location", async () => {
    open(preview({ freeBytes: null }))
    expect(await valueOf(m.run_check_space())).toBe("–")
  })

  it("leaves a Symlinks View without space lines when the read failed", async () => {
    open(preview({ mode: "symlinks", freeBytes: null, freeUnreadable: true }))
    await screen.findByText(m.view_footprint(), { selector: "dt" })
    expect(screen.queryByText(m.run_check_space())).not.toBeInTheDocument()
  })

  it("shows no space lines for a Symlinks View", async () => {
    open(preview({ mode: "symlinks" }))
    await screen.findByText(m.view_footprint(), { selector: "dt" })
    expect(screen.queryByText(m.apply_sheet_peak_space())).not.toBeInTheDocument()
    expect(screen.queryByText(m.run_check_space())).not.toBeInTheDocument()
  })
})

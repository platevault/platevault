/** While Apply starts, the sheet shows the Apply action busy and says what is going on. */
import { QueryClientProvider } from "@tanstack/react-query"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen, waitFor } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterEach, describe, expect, it, vi } from "vitest"
import type { ApplyPreview_Serialize, ProjectInputs_Serialize, NativePathWire, ProjectSummary } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { ApplySheet } from "./apply-sheet"
import { resetApplyRuns } from "./apply-run"

const PROJECT = "11111111-1111-1111-1111-111111111111"
const path = (display: string): NativePathWire => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })
const HEADER: ProjectSummary = { id: PROJECT, name: "NGC 7000 HOO", lifecycle: "open", revision: 4, subjects: ["NGC 7000"], rigCount: 1, goalCount: 0 }
const GB = 1_000_000_000

const preview: ApplyPreview_Serialize = {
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
}

const inputs = {
  desired: { projectId: PROJECT, revision: 4, lifecycle: "open", settings: { mode: "copies", keywords: null, profileId: null, parent: path("/p") }, groups: [], sessions: [{ sessionId: "s1", groupId: "g1", placement: "framing", targetId: "t", groupingRevision: 1, calibrationGeneration: 1, addedAt: "2026-10-01T00:00:00Z", site: { state: "unknown" as const } }], captures: [] },
  keywords: { group: "GROUP", panel: "PANEL" },
  folders: [],
  pending: [],
  suggestions: [],
} as unknown as ProjectInputs_Serialize

afterEach(() => {
  cleanup()
  clearMocks()
  resetApplyRuns()
})

describe("Apply sheet: a start in flight", () => {
  it("shows the action busy and says the originals are being checked until the start is accepted", async () => {
    const user = userEvent.setup()
    mockIPC((command) => {
      if (command === "project_apply_preview") return preview
      if (command === "project_inputs") return inputs
      // The library checks every original before it reserves the Project: no answer yet.
      if (command === "project_apply") return new Promise(() => {})
      return null
    })
    render(
      <QueryClientProvider client={createQueryClient()}>
        <ApplySheet header={HEADER} onClose={vi.fn()} />
      </QueryClientProvider>,
    )
    await waitFor(() => expect(screen.getByRole("button", { name: "Apply" })).toBeEnabled())
    expect(screen.queryByText("Checking the originals before Apply starts")).not.toBeInTheDocument()
    await user.click(screen.getByRole("button", { name: "Apply" }))
    expect(await screen.findByRole("status")).toHaveTextContent("Checking the originals before Apply starts")
    expect(screen.getByRole("button", { name: "Apply" })).toHaveAttribute("aria-busy", "true")
  })
})

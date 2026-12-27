/** An Apply that fails to start: the sheet stays open on a retryable failure and says Apply didn't start. */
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

describe("Apply sheet: a start that failed", () => {
  it("keeps the sheet open on a retryable failure and words it as not started", async () => {
    const user = userEvent.setup()
    const onClose = vi.fn()
    let applies = 0
    mockIPC((command) => {
      if (command === "project_apply_preview") return preview()
      if (command === "project_inputs") return inputs
      if (command === "project_apply") {
        applies += 1
        throw { code: "persistence_failure", retry: "retry", successors: [] }
      }
      return null
    })
    render(
      <QueryClientProvider client={createQueryClient()}>
        <ApplySheet header={HEADER} onClose={onClose} />
      </QueryClientProvider>,
    )
    await waitFor(() => expect(screen.getByRole("button", { name: "Apply" })).toBeEnabled())
    await user.click(screen.getByRole("button", { name: "Apply" }))
    expect(await screen.findByText("Apply didn't start. PlateVault couldn't save the change.")).toBeInTheDocument()
    expect(applies).toBe(1)
    expect(onClose).not.toHaveBeenCalled()
    expect(screen.getByRole("button", { name: "Apply" })).toBeEnabled()
  })

  it("closes the sheet when Retry meets a failure that a second try cannot fix", async () => {
    const user = userEvent.setup()
    const onClose = vi.fn()
    let applies = 0
    mockIPC((command) => {
      if (command === "project_apply_preview") return preview()
      if (command === "project_inputs") return inputs
      if (command === "project_apply") {
        applies += 1
        throw applies === 1 ? { code: "persistence_failure", retry: "retry", successors: [] } : { code: "not_found", retry: "none", successors: [] }
      }
      return null
    })
    render(
      <QueryClientProvider client={createQueryClient()}>
        <ApplySheet header={HEADER} onClose={onClose} />
      </QueryClientProvider>,
    )
    await waitFor(() => expect(screen.getByRole("button", { name: "Apply" })).toBeEnabled())
    await user.click(screen.getByRole("button", { name: "Apply" }))
    await screen.findByText("Apply didn't start. PlateVault couldn't save the change.")
    await user.click(screen.getByRole("button", { name: "Retry" }))
    await waitFor(() => expect(onClose).toHaveBeenCalledTimes(1))
    expect(applies).toBe(2)
  })
})

/**
 * The first-Apply review (J24 S4 to S8): the application, the folder's status,
 * the Project layout, the left-out count and the calibration each night takes.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen } from "@testing-library/react"
import { afterEach, describe, expect, it } from "vitest"
import type { ApplyPreview_Serialize, NativePathWire, ProjectSummary } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { m } from "@/lib/i18n"
import { ApplySheet } from "./apply-sheet"
import { resetApplyRuns } from "./apply-run"

const PROJECT = "11111111-1111-1111-1111-111111111111"
const path = (display: string): NativePathWire => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })
const HEADER: ProjectSummary = { id: PROJECT, name: "NGC 7000 HOO", lifecycle: "open", revision: 4, subjects: ["NGC 7000"], rigCount: 1, goalCount: 0 }
const ZERO = { frames: 0, bytes: 0, cloned: 0, linked: 0 }

function preview(over: Partial<ApplyPreview_Serialize> = {}): ApplyPreview_Serialize {
  return {
    projectId: PROJECT,
    desiredRevision: 4,
    appliedGeneration: null,
    basisDigest: "digest-a",
    projectFolder: path("/p/NGC 7000 HOO"),
    mode: "symlinks",
    entries: [],
    footprint: ZERO,
    excludedCount: 3,
    operationCount: 0,
    otherModeFootprint: ZERO,
    installedFootprint: ZERO,
    freeBytes: null,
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

async function valueOf(label: string) {
  const term = await screen.findByText(label, { selector: "dt" })
  return term.nextElementSibling?.textContent
}

afterEach(() => {
  cleanup()
  clearMocks()
  resetApplyRuns()
})

describe("Apply sheet: first-Apply review", () => {
  it("names the application, the folder status, each layout folder and the left-out count", async () => {
    open(
      preview({
        application: { name: "Siril", kind: "siril" },
        projectRoot: "new",
        layout: [
          { path: path("View"), state: "new" },
          { path: path("Processing/Siril"), state: "new" },
          { path: path("Output"), state: "present" },
        ],
      }),
    )
    expect(await valueOf(m.apply_review_application())).toBe("Siril")
    expect(await valueOf(m.apply_review_folder_state())).toBe(m.apply_review_root_new())
    expect(await valueOf("Processing/Siril")).toBe(m.apply_review_layout_new())
    expect(await valueOf("Output")).toBe(m.apply_review_layout_present())
    expect(await valueOf(m.apply_review_excluded())).toBe("3")
  })

  it("lists the calibration each night takes", async () => {
    open(preview({ calibration: [{ groupId: null, night: "2026-10-14", kind: "flat", entries: 12, master: true }] }))
    expect(await screen.findByText(m.apply_review_cal_master({ kind: m.calibration_kind_flat(), night: "14 Oct", count: "12" }))).toBeTruthy()
  })

  it("adds no application or folder rows when the read carries none", async () => {
    open(preview())
    await valueOf(m.apply_review_excluded())
    expect(screen.queryByText(m.apply_review_application(), { selector: "dt" })).toBeNull()
    expect(screen.queryByText(m.apply_review_folder_state(), { selector: "dt" })).toBeNull()
  })
})

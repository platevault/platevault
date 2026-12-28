/**
 * The Apply sheet's refusals and mode facts (069 T11, PREP-FR-03/04/15,
 * PREP-AC-03/07/08/11/25/27): Copies offered with its footprint where links
 * can't be made, the mode's details, the paths a Symlinks View can't link,
 * and the linked count in the footprint.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen, within } from "@testing-library/react"
import { afterEach, describe, expect, it } from "vitest"
import type { ApplyPreview_Serialize, NativePathWire, ProjectSummary } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { formatBytes } from "@/lib/format"
import { m } from "@/lib/i18n"
import { ApplySheet } from "./apply-sheet"
import { resetApplyRuns } from "./apply-run"

const PROJECT = "11111111-1111-1111-1111-111111111111"
const PROFILE = "22222222-2222-2222-2222-222222222222"
const path = (display: string): NativePathWire => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })
const HEADER: ProjectSummary = { id: PROJECT, name: "NGC 7000 HOO", lifecycle: "open", revision: 4, subjects: ["NGC 7000"], rigCount: 1, goalCount: 0 }
const GB = 1_000_000_000
const ZERO = { frames: 0, bytes: 0, cloned: 0, linked: 0 }

function preview(over: Partial<ApplyPreview_Serialize> = {}): ApplyPreview_Serialize {
  return {
    projectId: PROJECT,
    desiredRevision: 4,
    appliedGeneration: 1,
    basisDigest: "digest-a",
    projectFolder: path("/p/NGC 7000 HOO"),
    mode: "symlinks",
    entries: [],
    footprint: ZERO,
    excludedCount: 0,
    operationCount: 0,
    otherModeFootprint: { frames: 218, bytes: 6 * GB, cloned: 0, linked: 0 },
    installedFootprint: ZERO,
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

/** The inputs the Use copies choice reads: the Project's application and its settings. */
const inputs = (kind: string) => ({
  desired: { revision: 4, settings: { profileId: PROFILE, parent: path("/p"), mode: "symlinks" }, groups: [], sessions: [], captures: [] },
  pending: [],
  kind,
})

function open(sheet: ApplyPreview_Serialize, kind = "generic") {
  mockIPC((command) => {
    if (command === "project_apply_preview") return sheet
    if (command === "project_inputs") return inputs(kind)
    if (command === "prepare_profiles") return [{ id: PROFILE, kind }]
    return null
  })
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

describe("Apply sheet: Developer Mode refusal", () => {
  it("reads Can't apply and offers Use copies for this Project", async () => {
    open(preview({ blockers: [{ blocker: "symlinks_unavailable" }] }))
    expect(await screen.findByText(m.apply_refused_developer_mode_notice())).toBeInTheDocument()
    expect(m.apply_refused_developer_mode_notice()).toBe("Can't apply · symlinks need Windows Developer Mode ▸")
    expect(await screen.findByRole("button", { name: m.project_use_copies() })).toBeInTheDocument()
    expect(screen.getByRole("button", { name: m.settings_open_windows_settings() })).toBeInTheDocument()
  })
})

describe("Apply sheet: links the location or the application can't take", () => {
  const refusals: [string, ApplyPreview_Serialize["blockers"]][] = [
    ["links_unsupported", [{ blocker: "links_unsupported", path: path("/p") }]],
    ["input write risk", [{ blocker: "unsupported_capability", capability: "input" }]],
  ]

  it.each(refusals)("%s offers Copies with its footprint and changes nothing", async (_name, blockers) => {
    let writes = 0
    mockIPC((command) => {
      if (command === "project_apply_preview") return preview({ blockers })
      if (command === "project_inputs") return inputs("generic")
      if (command === "prepare_profiles") return [{ id: PROFILE, kind: "generic" }]
      if (command === "project_set_view_settings") writes += 1
      return null
    })
    render(
      <QueryClientProvider client={createQueryClient()}>
        <ApplySheet header={HEADER} onClose={() => undefined} />
      </QueryClientProvider>,
    )
    const title = await screen.findByText(m.apply_refusal_copies_title())
    expect(title.parentElement).toHaveTextContent(`218 frames copied · ${formatBytes(6 * GB)}`)
    expect(await screen.findByRole("button", { name: m.project_use_copies() })).toBeInTheDocument()
    expect(writes).toBe(0)
  })

  it("asks a Siril Project for another processing location instead", async () => {
    open(preview({ blockers: [{ blocker: "links_unsupported", path: path("/p") }] }), "siril")
    expect(await screen.findByText(m.apply_refusal_other_location())).toBeInTheDocument()
    expect(screen.queryByRole("button", { name: m.project_use_copies() })).not.toBeInTheDocument()
  })
})

describe("Apply sheet: mode facts", () => {
  it("states each mode's details and free space in both", async () => {
    open(preview())
    expect(await valueOf(m.apply_sheet_mode_details())).toBe(m.apply_mode_details_symlinks())
    expect(await valueOf(m.run_check_space())).toBe(formatBytes(20 * GB))
    cleanup()
    open(preview({ mode: "copies", footprint: { frames: 1, bytes: GB, cloned: 0, linked: 0 } }))
    expect(await valueOf(m.apply_sheet_mode_details())).toBe(m.apply_mode_details_copies())
  })

  it("reads the linked count beside the frames copied", async () => {
    open(preview({ footprint: { frames: 3, bytes: 3 * GB, cloned: 0, linked: 215 } }))
    expect(await valueOf(m.view_footprint())).toBe(`215 linked · 3 frames copied · ${formatBytes(3 * GB)}`)
  })

  it("names the missing session at the top and shows no footprint rows when there is nothing to place (g2aeo)", async () => {
    open(preview({ otherModeFootprint: ZERO }))
    expect(await screen.findByText(m.project_apply_needs_sessions())).toBeInTheDocument()
    expect(screen.queryByText(m.view_footprint(), { selector: "dt" })).not.toBeInTheDocument()
    expect(screen.queryByText(m.apply_sheet_other_mode({ mode: "Copies" }), { selector: "dt" })).not.toBeInTheDocument()
  })

  it("lists the entries a Symlinks View can't link, with paths and size", async () => {
    open(preview({ modeIncompatible: [{ path: path("/p/View/a.fits"), sizeBytes: GB }] }))
    const table = await screen.findByRole("table", { name: m.apply_sheet_unlinkable({ n: "1" }) })
    expect(within(table).getByText("/p/View/a.fits")).toBeInTheDocument()
    expect(within(table).getByText(formatBytes(GB))).toBeInTheDocument()
  })

  it("names a capability the application doesn't support", async () => {
    open(preview({ unsupported: ["layout"] }))
    const notice = await screen.findByText(m.apply_sheet_unsupported())
    expect(notice.parentElement).toHaveTextContent(m.apply_capability_layout())
  })
})

describe("Apply sheet: space for a switch from an all-link View to Copies (PREP-AC-27)", () => {
  const switched = (freeBytes: number) => preview({ mode: "copies", footprint: { frames: 218, bytes: 6 * GB, cloned: 0, linked: 0 }, installedFootprint: ZERO, freeBytes })

  it("shows a 6 GB peak, not twice the new View", async () => {
    open(switched(20 * GB))
    expect(await valueOf(m.apply_sheet_peak_space())).toBe(formatBytes(6 * GB))
  })

  it("refuses for space under 6 GB and not at 6 GB", async () => {
    open(switched(6 * GB - 1))
    expect(await valueOf(m.run_check_space())).toContain(m.apply_refused_space())
    cleanup()
    open(switched(6 * GB))
    expect(await valueOf(m.run_check_space())).toBe(formatBytes(6 * GB))
  })
})

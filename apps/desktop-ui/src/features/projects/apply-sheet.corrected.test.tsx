/**
 * The Apply sheet's Corrected values section (J23 S10, PREP-FR-03) over a
 * mocked library host: before Apply it reads "N corrected values" and lists
 * each with its session, field, header value and corrected value, in a table
 * a keyboard reaches; with none it says so.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen, within } from "@testing-library/react"
import { afterEach, describe, expect, it } from "vitest"
import type { ApplyPreview_Serialize, NativePathWire, ProjectSummary } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { formatNight } from "@/lib/format"
import { m } from "@/lib/i18n"
import { ApplySheet } from "./apply-sheet"
import { resetApplyRuns } from "./apply-run"

const PROJECT = "11111111-1111-1111-1111-111111111111"
const SEP24 = "22222222-2222-2222-2222-222222222222"
const SEP28 = "33333333-3333-3333-3333-333333333333"
const path = (display: string): NativePathWire => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })
const HEADER: ProjectSummary = { id: PROJECT, name: "NGC 7000 HOO", lifecycle: "open", revision: 4, subjects: ["NGC 7000"], rigCount: 1, goalCount: 0 }

function preview(over: Partial<ApplyPreview_Serialize> = {}): ApplyPreview_Serialize {
  return {
    projectId: PROJECT,
    desiredRevision: 4,
    appliedGeneration: null,
    basisDigest: "digest-a",
    projectFolder: path("/p/NGC 7000 HOO"),
    mode: "copies",
    entries: [],
    footprint: { frames: 0, bytes: 0, cloned: 0, linked: 0 },
    excludedCount: 0, operationCount: 0, otherModeFootprint: { frames: 0, bytes: 0, cloned: 0, linked: 0 }, installedFootprint: { frames: 0, bytes: 0, cloned: 0, linked: 0 },
    freeBytes: null, freeUnreadable: false,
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

afterEach(() => {
  cleanup()
  clearMocks()
  resetApplyRuns()
})

describe("Apply sheet: corrected values", () => {
  it("reads N corrected values and lists each with its session, field, header value and corrected value", async () => {
    open(
      preview({
        corrected: [
          { sessionId: SEP24, night: "2026-09-24", field: "object", header: null, corrected: "NGC 7000" },
          { sessionId: SEP28, night: "2026-09-28", field: "telescope", header: null, corrected: "RedCat 51" },
        ],
      }),
    )
    const title = m.apply_sheet_corrected({ count: 2, n: "2" })
    const section = (await screen.findByRole("heading", { name: title })).closest("section")!
    const table = within(section).getByRole("table", { name: title })
    expect(within(table).getAllByRole("columnheader").map((h) => h.textContent)).toEqual([m.review_col_session(), m.view_col_field(), m.view_col_recorded(), m.view_col_corrected()])
    const rows = within(table).getAllByRole("row").slice(1)
    const cells = rows.map((row) => [...row.querySelectorAll("th, td")].map((c) => c.textContent))
    expect(cells).toEqual([
      [formatNight("2026-09-24"), m.run_field_target(), "–", "NGC 7000"],
      [formatNight("2026-09-28"), m.session_telescope(), "–", "RedCat 51"],
    ])
    // Each row is named by its field: the field cell is the row header.
    expect(within(rows[0]!).getByRole("rowheader")).toHaveTextContent(m.run_field_target())
    // A keyboard reaches the table: its column headers sort from a focusable button.
    const sort = within(table).getAllByRole("button")[0]!
    sort.focus()
    expect(sort).toHaveFocus()
  })

  it("names every patched field by its label, never its library name", async () => {
    const fields = ["equipment", "imageType", "binningX", "binningY"]
    open(preview({ corrected: fields.map((field) => ({ sessionId: SEP28, night: "2026-09-28", field, header: null, corrected: "1" })) }))
    const title = m.apply_sheet_corrected({ count: 4, n: "4" })
    const table = await screen.findByRole("table", { name: title })
    const shown = within(table).getAllByRole("rowheader").map((cell) => cell.textContent)
    expect(shown.sort()).toEqual([m.run_field_equipment(), m.session_frame_type(), m.apply_field_binning_x(), m.apply_field_binning_y()].sort())
  })

  it("names the delivery route when Apply writes corrected values", async () => {
    open(preview({ corrected: [{ sessionId: SEP24, night: "2026-09-24", field: "object", header: null, corrected: "NGC 7000" }] }))
    expect(await screen.findByText(m.apply_sheet_delivery())).toBeInTheDocument()
    expect(screen.getByText(m.apply_sheet_delivery_patched())).toBeInTheDocument()
  })

  it("says there are no corrected values when Apply writes none", async () => {
    open(preview())
    const title = m.apply_sheet_corrected({ count: 0, n: "0" })
    const section = (await screen.findByRole("heading", { name: title })).closest("section")!
    expect(within(section).getByText(m.apply_sheet_corrected_none())).toBeInTheDocument()
    expect(screen.queryByText(m.apply_sheet_delivery())).not.toBeInTheDocument()
  })
})

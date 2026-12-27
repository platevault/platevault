/**
 * The Apply sheet's unresolved inputs (066 VSEL-FR-09, VSEL-AC-09, VSEL-AC-35)
 * over a mocked library host: each held input the build can't place offers
 * Reconnect (not when retired), Locate a copy and Remove session from Project,
 * Apply stays disabled while one holds, and a pin-drift row names its file.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterEach, describe, expect, it } from "vitest"
import type { ApplyPreview_Serialize, NativePathWire, ProjectSummary } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { AddPrerequisiteProvider } from "@/app/add-prerequisite"
import { m } from "@/lib/i18n"
import { ApplySheet } from "./apply-sheet"
import { resetApplyRuns } from "./apply-run"

const PROJECT = "11111111-1111-1111-1111-111111111111"
const OFFLINE = "22222222-2222-2222-2222-222222222222"
const RETIRED = "33333333-3333-3333-3333-333333333333"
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
    installedFootprint: { frames: 0, bytes: 0, cloned: 0, linked: 0 },
    freeBytes: null,
    freeUnreadable: false,
    foreign: [],
    changedCopies: [],
    leftovers: [],
    darkKeys: {},
    blockers: [],
    excludedCount: 0,
    operationCount: 0,
    otherModeFootprint: { frames: 0, bytes: 0, cloned: 0, linked: 0 },
    unresolved: [
      { sessionId: OFFLINE, captureKey: "c1", path: path("/mnt/nas/a.fits"), reason: "offline" },
      { sessionId: RETIRED, captureKey: "c2", path: path("/mnt/old/b.fits"), reason: "retired" },
    ],
    ...over,
  }
}

function open(sheet: ApplyPreview_Serialize, withReconnect = false) {
  const sent: { command: string; args: unknown }[] = []
  mockIPC((command, args) => {
    sent.push({ command, args })
    if (command === "library_session") return { detail: { summary: { session: { name: "Offline night", key: "k" }, locationIds: ["loc-9", "loc-10"] } } }
    return command === "project_apply_preview" ? sheet : null
  })
  const sheetEl = <ApplySheet header={HEADER} onClose={() => undefined} />
  const none = () => null
  render(
    <QueryClientProvider client={createQueryClient()}>
      {withReconnect ? <AddPrerequisiteProvider controls={{ camera: none, location: none, site: none, filter: none, application: none, reconnect: ({ locationId }) => <p data-testid="reconnect">{locationId}</p> }}>{sheetEl}</AddPrerequisiteProvider> : sheetEl}
    </QueryClientProvider>,
  )
  return sent
}

afterEach(() => {
  cleanup()
  clearMocks()
  resetApplyRuns()
})

async function menuOf(user: ReturnType<typeof userEvent.setup>, row: number) {
  const section = (await screen.findByRole("heading", { name: m.project_add_unresolved() })).closest("section")!
  const menus = within(section).getAllByRole("button", { name: new RegExp(`^${m.actions_for({ name: "" })}`) })
  await user.click(menus[row]!)
}

describe("Apply sheet: unresolved inputs", () => {
  it("offers Reconnect, Locate a copy and Remove on an offline input", async () => {
    open(preview())
    const user = userEvent.setup()
    await menuOf(user, 0)
    expect(await screen.findByRole("menuitem", { name: m.project_add_reconnect() })).toBeInTheDocument()
    expect(screen.getByRole("menuitem", { name: m.project_add_locate() })).toBeInTheDocument()
    expect(screen.getByRole("menuitem", { name: m.project_remove() })).toBeInTheDocument()
  })

  it("reconnects the session's location in an overlay over the sheet, not by leaving it", async () => {
    open(preview(), true)
    const user = userEvent.setup()
    await waitFor(() => expect(screen.getAllByText("Offline night").length).toBeGreaterThan(0))
    await menuOf(user, 0)
    await user.click(await screen.findByRole("menuitem", { name: m.project_add_reconnect() }))
    expect(await screen.findByTestId("reconnect")).toHaveTextContent("loc-9")
  })

  it("offers no Reconnect on a retired input", async () => {
    open(preview())
    const user = userEvent.setup()
    await menuOf(user, 1)
    expect(await screen.findByRole("menuitem", { name: m.project_add_locate() })).toBeInTheDocument()
    expect(screen.queryByRole("menuitem", { name: m.project_add_reconnect() })).toBeNull()
  })

  it("removes the session at the reviewed revision", async () => {
    const sent = open(preview())
    const user = userEvent.setup()
    await menuOf(user, 0)
    await user.click(await screen.findByRole("menuitem", { name: m.project_remove() }))
    await waitFor(() => expect(sent.find((s) => s.command === "project_remove_sessions")?.args).toMatchObject({ projectId: PROJECT, expectedRevision: 4, sessions: [OFFLINE] }))
  })

  it("keeps Apply disabled while an unresolved input holds", async () => {
    open(preview())
    await screen.findByRole("heading", { name: m.project_add_unresolved() })
    expect(screen.getByRole("button", { name: new RegExp(m.project_apply()) })).toHaveAttribute("aria-disabled", "true")
  })

  it("names the pinned file on a pin-drift blocker", async () => {
    open(preview({ unresolved: [], blockers: [{ blocker: "pin_drift", sessionId: OFFLINE, kind: "flat", path: path("/cal/flat-1.fits"), health: "missing" }] }))
    expect(await screen.findByText(m.project_pin_missing_file({ kind: m.calibration_kind_flat(), path: "/cal/flat-1.fits" }))).toBeInTheDocument()
  })
})

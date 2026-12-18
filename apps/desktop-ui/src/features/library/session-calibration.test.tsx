/**
 * The session page's Calibration box (068 CAL-FR-03, CAL-FR-08; J23 S3-S6):
 * each kind's state and source, a master version told apart from a raw
 * set, and Why this match with both sides' dates and every check, read
 * only. Against a mocked library host.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { createMemoryHistory, createRootRoute, createRoute, createRouter, RouterProvider } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import type { LibrarySession_Serialize, PinState_Serialize, SessionAdmission_Serialize } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { setLocale } from "@/app/preferences"
import { formatNight } from "@/lib/format"
import { m, say } from "@/lib/i18n"
import { KIND_NAME, NO_KIND_NAME } from "@/components/domain/calibration-model"
import { SessionPage } from "./session-page"

const LIGHTS = "11111111-1111-1111-1111-111111111111"
const RAW_FLATS = "22222222-2222-2222-2222-222222222222"

function session(id: string, key: string): LibrarySession_Serialize {
  return {
    detail: {
      summary: { session: { id, key, groupingRevision: 4, decisionRevision: 7, assetIds: [], provisional: [], dateBasis: "date-loc-noon" }, locationIds: [], assetCount: 0, captureCount: 0, availability: "available", lastObservedAt: null, provisional: false, successors: [] },
      assets: [],
      members: [],
      associations: [],
      lineage: [],
    },
    targetAssessments: [],
  } as unknown as LibrarySession_Serialize
}

const evaluation = (criteria: [string, "compatible" | "incompatible" | "unknown", string | null, string | null][]) => ({
  verdict: "compatible" as const,
  evidence: [],
  criteria: criteria.map(([criterion, verdict, lightValue, inputValue]) => ({ criterion, verdict, lightValue, inputValue, lightSource: null, inputSource: null })),
})

const DARK: PinState_Serialize = {
  state: "pinned",
  origin: "automatic",
  target: {
    input: { form: "master", masterId: "master-dark", revision: 3 },
    captured: "2026-09-02",
    files: [{ assetId: null, sha256: "ab".repeat(32), fingerprint: {} as never }],
    evaluation: evaluation([
      ["gain", "compatible", "100", "100"],
      ["set_temperature", "unknown", "-10", null],
      ["readout_mode", "incompatible", "High gain", "Low noise"],
    ]),
  },
} as PinState_Serialize

const FLAT: PinState_Serialize = {
  state: "suggested",
  target: { input: { form: "raw_set", sessionId: RAW_FLATS, groupingRevision: 2 }, captured: "2026-09-12", files: [], evaluation: evaluation([["rotation", "unknown", null, "91.2"]]) },
} as PinState_Serialize

function admission(): SessionAdmission_Serialize {
  return {
    intake: { sessionId: LIGHTS, groupingRevision: 4, superseded: false, targetConfirmed: true, rigId: null, reviewFinished: true, unreviewedFrames: 0, changedFrames: 0 },
    calibration: { sessionId: LIGHTS, generation: 5, matchingPending: false, dark: DARK, flat: FLAT, bias: { state: "declined", origin: "camera_default" } },
    health: { dark: "changed", flat: "intact", bias: "intact" },
    blockers: [],
  } as unknown as SessionAdmission_Serialize
}

function renderSession() {
  const calls: string[] = []
  mockIPC((command, args) => {
    calls.push(command)
    const id = (args as { sessionId?: string } | undefined)?.sessionId
    if (command === "library_session") return id === RAW_FLATS ? session(RAW_FLATS, "capture-v1|type=flat|night=2026-09-12@date-loc-noon|filter=Ha") : session(LIGHTS, "capture-v1|type=light|night=2026-09-12@date-loc-noon|filter=Ha|exposure_s=300")
    if (command === "pix_session_intake") return admission()
    return null
  })
  const root = createRootRoute()
  const tree = root.addChildren([createRoute({ getParentRoute: () => root, path: "/sessions/$sessionId", component: () => <SessionPage review={() => null} /> })])
  const router = createRouter({ routeTree: tree, history: createMemoryHistory({ initialEntries: [`/sessions/${LIGHTS}`] }) })
  render(
    <QueryClientProvider client={createQueryClient()}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  )
  return { calls, user: userEvent.setup() }
}

const rowOf = (table: HTMLElement, name: string) => within(table).getByRole("rowheader", { name }).closest("tr") as HTMLElement

const original = globalThis.ResizeObserver
beforeAll(() => {
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  }
})
afterAll(() => {
  globalThis.ResizeObserver = original
})
afterEach(() => {
  cleanup()
  clearMocks()
  act(() => setLocale("en-GB"))
})

describe("Session › Calibration evidence (CAL-FR-03, CAL-FR-08)", () => {
  it("names each kind's source, a master version apart from a raw set, and keeps a changed pin pinned and visible", async () => {
    renderSession()
    const table = await screen.findByRole("table", { name: m.nav_calibration() })
    const dark = rowOf(table, say(m, KIND_NAME.dark))
    // A master version by its capture day and revision; it has no page yet, so it is plain text.
    expect(within(dark).getByText(m.calibrate_master_dated({ date: formatNight("2026-09-02", true), revision: 3 }))).toBeInTheDocument()
    expect(within(dark).queryByRole("link")).toBeNull()
    // The pin stays on its master and reads as changed: nothing switched to another file.
    expect(within(dark).getByText(m.status_drifted())).toBeInTheDocument()
    const flat = rowOf(table, say(m, KIND_NAME.flat))
    const raw = await within(flat).findByRole("link", { name: m.domain_calibration_source_raw({ name: `${formatNight("2026-09-12")} · Ha` }) })
    expect(raw).toHaveAttribute("href", expect.stringContaining(`/sessions/${RAW_FLATS}`))
    expect(within(flat).getByText(m.calibration_choice_suggested())).toBeInTheDocument()
    const bias = rowOf(table, say(m, KIND_NAME.bias))
    expect(within(bias).getByText(m.calibration_choice_none_camera({ choice: say(m, NO_KIND_NAME.bias) }))).toBeInTheDocument()
  })

  it("opens Why this match with both sides' dates and every check, lights against calibration", async () => {
    const { user } = renderSession()
    const table = await screen.findByRole("table", { name: m.nav_calibration() })
    const name = say(m, KIND_NAME.dark)
    await user.click(within(rowOf(table, name)).getByRole("button", { name: m.table_row_details({ name }) }))
    const evidence = await screen.findByRole("table", { name: m.calibration_choices_evidence_of({ name }) })
    // Both sides' dates, as calendar days, and how far apart they are.
    expect(screen.getByText(formatNight("2026-09-02", true))).toBeInTheDocument()
    // The page's Details also names the observing night, so the lights' date is read beside its own label.
    expect(screen.getByText(m.calibration_choices_lights_night(), { selector: "dt" }).parentElement).toHaveTextContent(formatNight("2026-09-12", true))
    expect(screen.getByText(m.calibration_days_apart({ count: 10 }))).toBeInTheDocument()
    // Every check, lights against calibration, with its own result.
    const cells = (name: string) => within(rowOf(evidence, name)).getAllByRole("cell").map((c) => c.textContent)
    expect(cells(m.domain_criterion_gain())).toEqual(["100", "100", m.status_compatible()])
    expect(cells(m.domain_criterion_temperature())).toEqual(["-10", "–", m.status_unknown()])
    expect(cells(m.settings_matching_check_readout())).toEqual(["High gain", "Low noise", m.status_incompatible()])
  })

  it("is read only: no Confirm, Choose or No, and no calibration write", async () => {
    const { calls, user } = renderSession()
    const table = await screen.findByRole("table", { name: m.nav_calibration() })
    expect(within(table).queryByRole("button", { name: m.verb_confirm() })).toBeNull()
    const dark = say(m, KIND_NAME.dark)
    await user.click(within(rowOf(table, dark)).getByRole("button", { name: m.table_row_details({ name: dark }) }))
    await screen.findByRole("table", { name: m.calibration_choices_evidence_of({ name: dark }) })
    const flat = rowOf(table, say(m, KIND_NAME.flat))
    flat.focus()
    await user.keyboard("{Shift>}{F10}{/Shift}")
    expect(screen.queryByRole("menu")).toBeNull()
    // Only these reads, however often they run (the Projects that hold the session; the locations Reveal joins).
    expect(new Set(calls)).toEqual(new Set(["library_session", "pix_session_intake", "project_holding_session", "library_list_locations"]))
  })
})

/**
 * The session page's Calibration box (068 CAL-FR-03, CAL-FR-08; J23 S3-S6):
 * each kind's state and source, a master version told apart from a raw
 * set, and Why this match with both sides' dates and every check, read
 * only. Against a mocked library host.
 */
import { QueryClientProvider } from "@tanstack/react-query"
import { createMemoryHistory, createRootRoute, createRoute, createRouter, RouterProvider } from "@tanstack/react-router"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react"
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
  cautions: [{ caution: "rotation_warning", degrees: "4" }, { caution: "outside_window", days: 31, window: 30 }],
} as PinState_Serialize

const CLOSER_DARK = { input: { form: "master" as const, masterId: "master-dark-closer", revision: 1 }, captured: "2026-09-10", files: [], evaluation: evaluation([["gain", "compatible", "100", "100"]]) }

const twin = (masterId: string) => ({ input: { form: "master" as const, masterId, revision: 1 }, captured: "2026-09-11", files: [], evaluation: evaluation([["gain", "compatible", "100", "100"]]) })
const TWIN_A = { target: twin("aaaaaaaa-1111"), cautions: [] }
const TWIN_B = { target: twin("bbbbbbbb-2222"), cautions: [{ caution: "rotation_warning", degrees: "4" }] }

function admission(): SessionAdmission_Serialize {
  return {
    intake: { sessionId: LIGHTS, groupingRevision: 4, decisionRevision: 1, superseded: false, targetConfirmed: true, rigId: null, reviewFinished: true, unreviewedFrames: 0, changedFrames: 0 },
    calibration: { sessionId: LIGHTS, generation: 5, matchingPending: false, dark: DARK, flat: FLAT, bias: { state: "declined", origin: "camera_default" } },
    health: { dark: "changed", flat: "intact", bias: "intact" },
    blockers: [],
  } as unknown as SessionAdmission_Serialize
}

function renderSession(flats: { current: unknown[] } = { current: [TWIN_A, TWIN_B] }, darks?: { current: "offers" | "none" | "fails" }) {
  const calls: string[] = []
  const writes: { command: string; args: unknown }[] = []
  mockIPC((command, args) => {
    calls.push(command)
    const id = (args as { sessionId?: string } | undefined)?.sessionId
    if (command === "library_session") return id === RAW_FLATS ? session(RAW_FLATS, "capture-v1|type=flat|night=2026-09-12@date-loc-noon|filter=Ha") : session(LIGHTS, "capture-v1|type=light|night=2026-09-12@date-loc-noon|filter=Ha|exposure_s=300")
    if (command === "pix_session_intake") return admission()
    if (command === "calibration_candidates") {
      const kind = (args as { kind: string }).kind
      if (kind === "dark" && darks?.current === "fails") throw { code: "persistence_failure", identity: null, scope: null, retry: "retry", currentRevision: null, successors: [], window: null, correction: null, field: null, drift: null }
      if (kind === "dark" && darks?.current === "none") return []
      if (kind === "dark") return [{ target: DARK.target, cautions: [] }, { target: CLOSER_DARK, cautions: [] }]
      if (kind === "flat") return flats.current
      return []
    }
    if (command === "calibration_better_matches") return [{ sessionId: LIGHTS, kind: "dark", pinned: DARK.target!.input, better: [{ target: CLOSER_DARK, cautions: [] }] }]
    if (command.startsWith("calibration_")) {
      writes.push({ command, args })
      const written = { ...admission().calibration, generation: 6 }
      return command === "calibration_decline" ? [written] : written
    }
    return null
  })
  const root = createRootRoute()
  const tree = root.addChildren([createRoute({ getParentRoute: () => root, path: "/sessions/$sessionId", component: () => <SessionPage review={() => null} /> })])
  const router = createRouter({ routeTree: tree, history: createMemoryHistory({ initialEntries: [`/sessions/${LIGHTS}`] }) })
  const client = createQueryClient()
  render(
    <QueryClientProvider client={client}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  )
  return { calls, writes, client, user: userEvent.setup() }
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

describe("Session › Calibration evidence and choices (CAL-FR-03, CAL-FR-05, CAL-FR-08, CAL-FR-25)", () => {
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

  it("confirms a suggestion at the generation it read, unknown checks and all (CAL-FR-05)", async () => {
    const { writes, user } = renderSession()
    const table = await screen.findByRole("table", { name: m.nav_calibration() })
    await user.click(within(rowOf(table, say(m, KIND_NAME.flat))).getByRole("button", { name: m.verb_confirm() }))
    await waitFor(() => expect(writes).toEqual([{ command: "calibration_confirm", args: { sessionId: LIGHTS, kind: "flat", expectedGeneration: 5 } }]))
  })

  it("says No flats with no reason asked, at the generation it read", async () => {
    const { writes, user } = renderSession()
    const table = await screen.findByRole("table", { name: m.nav_calibration() })
    const name = say(m, KIND_NAME.flat)
    rowOf(table, name).focus()
    await user.keyboard("{Shift>}{F10}{/Shift}")
    const menu = await screen.findByRole("menu", { name })
    await user.click(within(menu).getByRole("menuitem", { name: say(m, NO_KIND_NAME.flat) }))
    await waitFor(() => expect(writes).toEqual([{ command: "calibration_decline", args: { sessions: [[LIGHTS, 5]], kind: "flat" } }]))
    expect(screen.queryByRole("dialog")).toBeNull()
  })

  it("reassigns to another input matching offers, and hints a better match without repinning (CAL-FR-25)", async () => {
    const { calls, writes, user } = renderSession()
    const table = await screen.findByRole("table", { name: m.nav_calibration() })
    const name = say(m, KIND_NAME.dark)
    const dark = rowOf(table, name)
    expect(await within(dark).findByText(m.calibration_better_match())).toBeInTheDocument()
    expect(writes).toEqual([])
    expect(calls).toContain("calibration_better_matches")
    dark.focus()
    await user.keyboard("{Shift>}{F10}{/Shift}")
    const menu = await screen.findByRole("menu", { name })
    const choose = within(menu).getByRole("menuitem", { name: m.verb_choose() })
    // Each menu moves focus into itself after it renders: wait for that before stepping.
    await waitFor(() => expect(menu).toContainElement(document.activeElement as HTMLElement))
    for (let i = 0; i < 10 && document.activeElement !== choose; i++) await user.keyboard("{ArrowDown}")
    await waitFor(() => expect(choose).toHaveFocus())
    await user.keyboard("{ArrowRight}")
    // The pinned master is left out; only the closer one is offered.
    const closer = await screen.findByRole("menuitem", { name: m.calibrate_master_dated({ date: formatNight("2026-09-10", true), revision: 1 }) })
    expect(screen.queryByRole("menuitem", { name: m.calibrate_master_dated({ date: formatNight("2026-09-02", true), revision: 3 }) })).toBeNull()
    await waitFor(() => expect(closer.closest("[role=menu]")).toContainElement(document.activeElement as HTMLElement))
    for (let i = 0; i < 10 && document.activeElement !== closer; i++) await user.keyboard("{ArrowDown}")
    await waitFor(() => expect(closer).toHaveFocus())
    await user.keyboard("{Enter}")
    await waitFor(() =>
      expect(writes).toEqual([{ command: "calibration_reassign", args: { sessionId: LIGHTS, kind: "dark", input: { form: "master", masterId: "master-dark-closer", revision: 1 }, expectedGeneration: 5, cautions: [] } }]),
    )
  })

  it("names each Choose entry apart and says a cautioned one's cautions before it is taken", async () => {
    const { writes, user } = renderSession()
    const table = await screen.findByRole("table", { name: m.nav_calibration() })
    const name = say(m, KIND_NAME.flat)
    rowOf(table, name).focus()
    await user.keyboard("{Shift>}{F10}{/Shift}")
    const menu = await screen.findByRole("menu", { name })
    const choose = within(menu).getByRole("menuitem", { name: m.verb_choose() })
    await waitFor(() => expect(menu).toContainElement(document.activeElement as HTMLElement))
    for (let i = 0; i < 10 && document.activeElement !== choose; i++) await user.keyboard("{ArrowDown}")
    await waitFor(() => expect(choose).toHaveFocus())
    await user.keyboard("{ArrowRight}")
    const dated = m.calibrate_master_dated({ date: formatNight("2026-09-11", true), revision: 1 })
    const plain = await screen.findByRole("menuitem", { name: `${dated} · aaaaaaaa` })
    const cautioned = screen.getByRole("menuitem", { name: `${m.calibration_choices_offer_suggested({ source: `${dated} · bbbbbbbb · ${m.calibration_caution_rotation({ degrees: "4" })}` })}…` })
    expect(plain).not.toBe(cautioned)
    await waitFor(() => expect(cautioned.closest("[role=menu]")).toContainElement(document.activeElement as HTMLElement))
    for (let i = 0; i < 10 && document.activeElement !== cautioned; i++) await user.keyboard("{ArrowDown}")
    await waitFor(() => expect(cautioned).toHaveFocus())
    await user.keyboard("{Enter}")
    // A cautioned pick opens Why this match and pins only on Confirm.
    const review = await screen.findByRole("alertdialog")
    expect(writes).toEqual([])
    await user.click(within(review).getByRole("button", { name: m.verb_confirm() }))
    await waitFor(() => expect(writes).toEqual([{ command: "calibration_reassign", args: { sessionId: LIGHTS, kind: "flat", input: TWIN_B.target.input, expectedGeneration: 5, cautions: TWIN_B.cautions } }]))
  })

  it("never pins a newer raw set than the one reviewed: Confirm is refused once the offer changed", async () => {
    const raw = (groupingRevision: number) => ({ target: { input: { form: "raw_set" as const, sessionId: RAW_FLATS, groupingRevision }, captured: "2026-09-12", files: [], evaluation: evaluation([["rotation", "unknown", null, "91.2"]]) }, cautions: [{ caution: "rotation_warning", degrees: "4" }] })
    const flats = { current: [TWIN_A, raw(3)] as unknown[] }
    const { writes, client, user } = renderSession(flats)
    const table = await screen.findByRole("table", { name: m.nav_calibration() })
    const name = say(m, KIND_NAME.flat)
    rowOf(table, name).focus()
    await user.keyboard("{Shift>}{F10}{/Shift}")
    const menu = await screen.findByRole("menu", { name })
    const choose = within(menu).getByRole("menuitem", { name: m.verb_choose() })
    await waitFor(() => expect(menu).toContainElement(document.activeElement as HTMLElement))
    for (let i = 0; i < 10 && document.activeElement !== choose; i++) await user.keyboard("{ArrowDown}")
    await waitFor(() => expect(choose).toHaveFocus())
    await user.keyboard("{ArrowRight}")
    const sub = await screen.findByRole("menu", { name: m.verb_choose() })
    const items = within(sub).getAllByRole("menuitem")
    const cautioned = items.find((i) => i.textContent?.includes(m.calibration_caution_rotation({ degrees: "4" })))!
    await waitFor(() => expect(sub).toContainElement(document.activeElement as HTMLElement))
    for (let i = 0; i < 10 && document.activeElement !== cautioned; i++) await user.keyboard("{ArrowDown}")
    await waitFor(() => expect(cautioned).toHaveFocus())
    await user.keyboard("{Enter}")
    const review = await screen.findByRole("alertdialog")
    // The raw set is regrouped while the review is open.
    flats.current = [TWIN_A, raw(4)]
    await act(() => client.invalidateQueries({ queryKey: ["library", "calibrationCandidates"] }))
    await user.click(within(review).getByRole("button", { name: m.verb_confirm() }))
    await waitFor(() => expect(within(screen.getByRole("alertdialog")).getByRole("alert")).toBeInTheDocument())
    expect(writes).toEqual([])
  })

  const rotation = { caution: "rotation_warning", degrees: "4" }
  const outside = (days: number) => ({ caution: "outside_window", days, window: 1 })
  const tie = { caution: "ranking_tie" }
  const rawFlat = (cautions: unknown[]) => ({ target: { input: { form: "raw_set" as const, sessionId: RAW_FLATS, groupingRevision: 3 }, captured: "2026-09-12", files: [], evaluation: evaluation([["rotation", "unknown", null, "91.2"]]) }, cautions })

  /** Choose ▸ on the flat row, then the raw set offered with the 4° rotation warning: its review. */
  async function reviewRawFlat(user: ReturnType<typeof userEvent.setup>) {
    const table = await screen.findByRole("table", { name: m.nav_calibration() })
    const name = say(m, KIND_NAME.flat)
    rowOf(table, name).focus()
    await user.keyboard("{Shift>}{F10}{/Shift}")
    const menu = await screen.findByRole("menu", { name })
    const choose = within(menu).getByRole("menuitem", { name: m.verb_choose() })
    await waitFor(() => expect(menu).toContainElement(document.activeElement as HTMLElement))
    for (let i = 0; i < 10 && document.activeElement !== choose; i++) await user.keyboard("{ArrowDown}")
    await waitFor(() => expect(choose).toHaveFocus())
    await user.keyboard("{ArrowRight}")
    const sub = await screen.findByRole("menu", { name: m.verb_choose() })
    const cautioned = within(sub).getAllByRole("menuitem").find((i) => i.textContent?.includes(m.calibration_caution_rotation({ degrees: "4" })))!
    await waitFor(() => expect(sub).toContainElement(document.activeElement as HTMLElement))
    for (let i = 0; i < 10 && document.activeElement !== cautioned; i++) await user.keyboard("{ArrowDown}")
    await waitFor(() => expect(cautioned).toHaveFocus())
    await user.keyboard("{Enter}")
    return screen.findByRole("alertdialog")
  }

  it.each([
    { change: "an outside-window caution is added", before: [rotation], after: [rotation, outside(12)], added: true, shown: [m.calibration_caution_outside_nights({ count: 1 })], gone: [] },
    { change: "a ranking tie is added", before: [rotation], after: [rotation, tie], added: true, shown: [m.calibration_caution_tie()], gone: [] },
    { change: "a ranking tie is removed", before: [rotation, tie], after: [rotation], added: false, shown: [], gone: [m.calibration_caution_tie()] },
    { change: "a caution's value changes (13 nights apart, not 12)", before: [rotation, outside(12)], after: [rotation, outside(13)], added: false, shown: [m.calibration_caution_outside_nights({ count: 1 })], gone: [] },
  ])("refuses Confirm when $change while the review is open, keeping the old pin until a fresh Confirm", async ({ before, after, added, shown, gone }) => {
    const flats = { current: [TWIN_A, rawFlat(before)] as unknown[] }
    const { writes, client, user } = renderSession(flats)
    let review = await reviewRawFlat(user)
    // A warning that is new is not shown yet.
    if (added) for (const text of shown) expect(within(review).queryAllByText(text, { exact: false })).toEqual([])
    // Same raw set, same revision, same generation: only its cautions change while the review is open.
    flats.current = [TWIN_A, rawFlat(after)]
    await act(() => client.invalidateQueries({ queryKey: ["library", "calibrationCandidates"] }))
    await user.click(within(review).getByRole("button", { name: m.verb_confirm() }))
    review = screen.getByRole("alertdialog")
    await waitFor(() => expect(within(review).getByText(m.calibration_choices_review_changed())).toBeInTheDocument())
    // No write, so the old pin stays, and the warnings now shown are the new ones.
    expect(writes).toEqual([])
    for (const text of shown) expect(within(review).getAllByText(text, { exact: false }).length).toBeGreaterThan(0)
    for (const text of gone) expect(within(review).queryAllByText(text, { exact: false })).toEqual([])
    expect(within(review).getAllByText(m.calibration_caution_rotation({ degrees: "4" }), { exact: false }).length).toBeGreaterThan(0)
    // A fresh Confirm on the warnings now shown pins it, with those cautions for the library to check.
    await user.click(within(review).getByRole("button", { name: m.verb_confirm() }))
    await waitFor(() => expect(writes).toEqual([{ command: "calibration_reassign", args: { sessionId: LIGHTS, kind: "flat", input: rawFlat([]).target.input, expectedGeneration: 5, cautions: after } }]))
  })

  it("pins on the first Confirm when only the order of the cautions changed", async () => {
    const flats = { current: [TWIN_A, rawFlat([rotation, outside(12)])] as unknown[] }
    const { writes, client, user } = renderSession(flats)
    const review = await reviewRawFlat(user)
    flats.current = [TWIN_A, rawFlat([outside(12), rotation])]
    await act(() => client.invalidateQueries({ queryKey: ["library", "calibrationCandidates"] }))
    await user.click(within(review).getByRole("button", { name: m.verb_confirm() }))
    await waitFor(() => expect(writes).toEqual([{ command: "calibration_reassign", args: { sessionId: LIGHTS, kind: "flat", input: rawFlat([]).target.input, expectedGeneration: 5, cautions: [outside(12), rotation] } }]))
  })

  it("shows the cautions a suggestion was recorded with (CAL-AC-26)", async () => {
    const { user } = renderSession()
    const table = await screen.findByRole("table", { name: m.nav_calibration() })
    const name = say(m, KIND_NAME.flat)
    await user.click(within(rowOf(table, name)).getByRole("button", { name: m.table_row_details({ name }) }))
    await screen.findByRole("table", { name: m.calibration_choices_evidence_of({ name }) })
    expect(screen.getByText(m.calibration_choices_cautions())).toBeInTheDocument()
    expect(screen.getByText(`${m.calibration_caution_rotation({ degrees: "4" })}; ${m.calibration_caution_outside_nights({ count: 30 })}`)).toBeInTheDocument()
  })

  it("offers no write and reads no candidates for a session with no calibration record (generation 0)", async () => {
    const raw = admission()
    raw.calibration.generation = 0
    const calls: string[] = []
    mockIPC((command, args) => {
      calls.push(command)
      if (command === "library_session") return session((args as { sessionId: string }).sessionId, "capture-v1|type=light|night=2026-09-12@date-loc-noon|filter=Ha|exposure_s=300")
      if (command === "pix_session_intake") return raw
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
    const table = await screen.findByRole("table", { name: m.nav_calibration() })
    expect(within(table).queryByRole("button", { name: m.verb_confirm() })).toBeNull()
    expect(calls.filter((c) => c.startsWith("calibration_"))).toEqual([])
  })

  it("offers no write on a superseded session; the evidence still opens", async () => {
    const superseded = admission()
    superseded.intake.superseded = true
    const calls: string[] = []
    mockIPC((command, args) => {
      calls.push(command)
      if (command === "library_session") return session((args as { sessionId: string }).sessionId, "capture-v1|type=light|night=2026-09-12@date-loc-noon|filter=Ha|exposure_s=300")
      if (command === "pix_session_intake") return superseded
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
    const table = await screen.findByRole("table", { name: m.nav_calibration() })
    expect(within(table).queryByRole("button", { name: m.verb_confirm() })).toBeNull()
    expect(calls.filter((c) => c.startsWith("calibration_"))).toEqual([])
  })

  it("tells a failed candidate read from an empty one: only the failure shows an alert and Retry, other kinds keep their offers", async () => {
    const chooseIn = async (user: ReturnType<typeof userEvent.setup>, table: HTMLElement, name: string) => {
      rowOf(table, name).focus()
      await user.keyboard("{Shift>}{F10}{/Shift}")
      const menu = await screen.findByRole("menu", { name })
      const choose = within(menu).queryByRole("menuitem", { name: m.verb_choose() })
      await user.keyboard("{Escape}")
      await waitFor(() => expect(screen.queryByRole("menu")).toBeNull())
      return choose
    }
    const dark = say(m, KIND_NAME.dark)
    const flat = say(m, KIND_NAME.flat)
    // An empty successful reply: no Choose for dark, and nothing to report.
    const none = { current: "none" as const }
    const empty = renderSession(undefined, none)
    const emptyTable = await screen.findByRole("table", { name: m.nav_calibration() })
    await waitFor(() => expect(empty.calls.filter((c) => c === "calibration_candidates")).toHaveLength(3))
    expect(await chooseIn(empty.user, emptyTable, dark)).toBeNull()
    expect(screen.queryByRole("alert")).toBeNull()
    cleanup()
    clearMocks()

    // The same reply as an IPC error: the alert and Retry appear; dark still has no Choose, flat keeps its own.
    const darks = { current: "fails" as "offers" | "none" | "fails" }
    const failed = renderSession(undefined, darks)
    const table = await screen.findByRole("table", { name: m.nav_calibration() })
    const alert = await screen.findByRole("alert")
    expect(within(alert).getByText(m.action_failure_read_persistence_failure())).toBeInTheDocument()
    expect(await chooseIn(failed.user, table, dark)).toBeNull()
    expect(await chooseIn(failed.user, table, flat)).not.toBeNull()

    // Retry reads the failed kind again; once it answers, the alert goes and Choose returns.
    darks.current = "offers"
    await failed.user.click(within(alert).getByRole("button", { name: m.verb_retry() }))
    await waitFor(() => expect(screen.queryByRole("alert")).toBeNull())
    await waitFor(async () => expect(await chooseIn(failed.user, table, dark)).not.toBeNull())
  })
})

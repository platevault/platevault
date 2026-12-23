/** target tests, part 2 (split from target.test.tsx). */
import { TEST_MS, M31, detail, renderTarget } from "./__fixtures__/target-test-setup"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterEach, describe, expect, it } from "vitest"
import { setLocale } from "@/app/preferences"
import { formatNight } from "@/lib/format"
import { m } from "@/lib/i18n"
import { host as answers, refuse, row, targetDetail } from "./__fixtures__/targets-host"

/** Serve the host over the mocked IPC. */
function host(...args: Parameters<typeof answers>) {
  const lib = answers(...args)
  mockIPC(lib.handler)
  return lib
}
afterEach(() => {
  cleanup()
  clearMocks()
})

describe("New Project… from a Target", () => {
  it(
    "opens Projects' New Project with this Target as its subject",
    async () => {
      const user = userEvent.setup()
      host({ targets_get: detail })
      const { history } = renderTarget()
      await user.click(await screen.findByRole("button", { name: `${m.newproject_title()}…` }))
      await waitFor(() => expect(history.location.pathname).toBe("/projects"))
      expect(Object.fromEntries(new URLSearchParams(history.location.search))).toEqual({ new: "open", target: "t-m31", targetName: "M 31" })
    },
    TEST_MS,
  )
})

describe("Add to Project and the Projects box (J20 S1, LIB-FR-08)", () => {
  const OPEN = { id: "p1", name: "NGC 7000 HOO", lifecycle: "open", revision: 4, subjects: ["M 31"], rigCount: 1, goalCount: 0 }
  const contribution = (over: Record<string, unknown>) => ({
    sessionId: "s-ha",
    locationId: "loc-1",
    dateBasis: "date-loc-noon",
    channel: "Ha",
    capturedSeconds: 3600,
    usableSeconds: 1800,
    unreviewedSeconds: 1200,
    unknownExposureCount: 0,
    driftedDecisions: 0,
    verificationPending: 0,
    duplicateCandidates: 0,
    conflictingDecisions: 0,
    conflictingCopies: 0,
    availability: "available",
    lastObservedAt: "2026-09-13T08:00:00Z",
    lastVerifiedAt: null,
    ...over,
  })
  const coverage = () => ({
    targetId: "t-m31",
    coveredLocationIds: ["loc-1"],
    provisional: false,
    lastVerifiedAt: null,
    contributions: [
      contribution({}),
      contribution({ sessionId: "s-ha-2", capturedSeconds: 1800, usableSeconds: 600, unreviewedSeconds: 0 }),
      contribution({ sessionId: "s-oiii", channel: "OIII", capturedSeconds: 2700, usableSeconds: 0, unreviewedSeconds: 2700, availability: "offline" }),
    ],
  })

  it(
    "offers Add to Project unavailable with no open Project, and the Projects box reads No Project",
    async () => {
      host({ targets_get: detail, project_list: () => [{ ...OPEN, lifecycle: "closed" }] })
      renderTarget()
      const box = await screen.findByRole("region", { name: m.nav_projects() })
      expect(within(box).getByText(m.sessions_no_project())).toBeInTheDocument()
      const add = await screen.findByRole("button", { name: `${m.session_add_to_project()}…` })
      await waitFor(() => expect(add).toHaveAttribute("aria-disabled", "true"))
    },
    TEST_MS,
  )

  it(
    "lists the open Projects that have the Target as a subject in the Projects box",
    async () => {
      host({ targets_get: () => targetDetail(row(M31, { projects: [{ projectId: "p1", name: "NGC 7000 HOO" }] })) })
      renderTarget()
      const box = await screen.findByRole("region", { name: m.nav_projects() })
      expect(within(box).getByRole("link", { name: "NGC 7000 HOO" })).toHaveAttribute("href", "/projects/p1")
      expect(within(box).queryByText(m.sessions_no_project())).not.toBeInTheDocument()
    },
    TEST_MS,
  )

  it.each([
    { locale: "en-GB", separator: " and " },
    { locale: "pt-BR", separator: " e " },
  ] as const)(
    "links each Project of a Target and joins them in the locale's words, in $locale",
    async ({ locale, separator }) => {
      setLocale(locale)
      host({ targets_get: () => targetDetail(row(M31, { projects: [{ projectId: "p1", name: "NGC 7000 HOO" }, { projectId: "p2", name: "Veil" }] })) })
      renderTarget()
      const box = await screen.findByRole("region", { name: m.nav_projects() })
      expect(within(box).getByRole("link", { name: "NGC 7000 HOO" })).toHaveAttribute("href", "/projects/p1")
      expect(within(box).getByRole("link", { name: "Veil" })).toHaveAttribute("href", "/projects/p2")
      expect(box).toHaveTextContent(`NGC 7000 HOO${separator}Veil`)
    },
    TEST_MS,
  )

  it(
    "shows captured, usable and Unreviewed integration per channel from the library's coverage",
    async () => {
      host({ targets_get: detail, library_target_coverage: coverage })
      renderTarget()
      const box = await screen.findByRole("region", { name: m.nav_library() })
      expect(await within(box).findByText(`${m.coverage_captured()} 1h30 · ${m.status_usable()} 40m · ${m.status_unreviewed()} 20m`)).toBeInTheDocument()
      expect(within(box).getByText(`${m.coverage_captured()} 45m · ${m.status_usable()} 0m · ${m.status_unreviewed()} 45m · ${m.status_offline()}`)).toBeInTheDocument()
    },
    TEST_MS,
  )

  /** `library_session` for a session whose capture key names `night`, `filter` and `exposure` (the coverage's `dateBasis` is only the basis tag). */
  const KEYS: Record<string, string> = {
    "s-ha": "capture-v1|type=light|night=2026-09-12@date-loc-noon|filter=Ha|exposure_s=300",
    "s-ha-2": "capture-v1|type=light|night=2026-09-18@date-loc-noon|filter=Ha|exposure_s=300",
    "s-ha-3": "capture-v1|type=light|night=2026-09-18@date-loc-noon|filter=Ha|exposure_s=120",
    "s-oiii": "capture-v1|type=light|night=2026-09-12@date-loc-noon|filter=OIII|exposure_s=300",
    "s-mix": "capture-v1|type=light|night=2026-09-20@date-loc-noon|filter=SII|exposure_s=300",
  }
  const librarySession = (args: Record<string, unknown>) => {
    const id = String(args.sessionId ?? args.id)
    const session = { id, key: KEYS[id], groupingRevision: 2, decisionRevision: 9, assetIds: [], provisional: [], dateBasis: "date-loc-noon", framing: null }
    const summary = { session, locationIds: ["loc-1"], assetCount: 1, captureCount: 1, availability: "available", lastObservedAt: null, provisional: false, successors: [] }
    return { detail: { summary, assets: [], members: [], associations: [], lineage: [] }, targetAssessments: [] }
  }
  const preview = (args: Record<string, unknown>) => ({
    projectId: "p1",
    projectRevision: 4,
    session: { sessionId: args.sessionId, groupingRevision: 2, decisionRevision: 9 },
    targetId: "t-m31",
    addsSubject: false,
    addedRig: { id: "r1", name: "RedCat" },
    note: "RedCat",
  })
  const withContributions =
    (...contributions: Record<string, unknown>[]) =>
    () => ({ ...coverage(), contributions: contributions.map(contribution) })
  /** `project_get` for OPEN: a Project holding M 31 and one other subject, at revision 4. */
  const record = (subjects: { id: string; targetId: string; designation: string; name: string | null }[] = [{ id: "ps1", targetId: "t-m31", designation: "M 31", name: null }]) => () => ({ ...OPEN, notes: null, closedAt: null, subjects, rigIds: [] })
  const pending = () => new Promise(() => undefined)
  const night = (date: string, rest: string) => `${formatNight(date)} · ${rest}`

  async function openAdd(user: ReturnType<typeof userEvent.setup>) {
    const trigger = await screen.findByRole("button", { name: `${m.session_add_to_project()}…` })
    await waitFor(() => expect(trigger).not.toHaveAttribute("aria-disabled", "true"))
    await user.click(trigger)
    return screen.findByRole("dialog")
  }

  /** The dialog's session checkboxes, in order, and the group they sit in. */
  const sessionBoxes = (dialog: HTMLElement) => within(within(dialog).getByRole("group", { name: m.nav_sessions() })).getAllByRole("checkbox")
  /** project_add_sessions answers with the Project at its next revision, as the library does. */
  const added = () => {
    let revision = 4
    return (args: Record<string, unknown>) => {
      expect(args.expectedRevision).toBe(revision)
      revision += 1
      return { ...OPEN, revision }
    }
  }

  it(
    "lists each session of the Target as a dated row with its filter, rig and frames, Offline only on the offline one",
    async () => {
      const RIGS: Record<string, { subjectId: string; state: string }[]> = {
        "s-ha": [{ subjectId: "rig-red", state: "confirmed" }],
        "s-ha-2": [{ subjectId: "rig-esp", state: "confirmed" }],
        "s-mix": [{ subjectId: "rig-esp", state: "suggested" }],
      }
      const FRAMES: Record<string, number> = { "s-ha": 6, "s-ha-2": 7, "s-mix": 9 }
      const DUPLICATES: Record<string, { copies: number; bytes: number } | null> = { "s-ha": { copies: 2, bytes: 3_000_000 }, "s-ha-2": { copies: 1, bytes: 1_500_000 }, "s-mix": null }
      const withRig = (args: Record<string, unknown>) => {
        const read = librarySession(args) as ReturnType<typeof librarySession>
        const id = String(args.sessionId ?? args.id)
        const associations = (RIGS[id] ?? []).map((a) => ({ kind: "equipment", ...a }))
        return { ...read, detail: { ...read.detail, summary: { ...read.detail.summary, captureCount: FRAMES[id], duplicates: DUPLICATES[id] }, associations } }
      }
      const equipment = ["rig-red", "rig-esp"].map((id) => ({ id, name: id === "rig-red" ? "RedCat" : "Esprit", state: "confirmed" }))
      host({
        targets_get: detail,
        library_target_coverage: withContributions({}, { sessionId: "s-ha-2" }, { sessionId: "s-mix", channel: "SII", availability: "offline", locationId: "loc-2" }),
        library_session: withRig,
        library_list_equipment: () => equipment,
        library_list_locations: () => [{ location: { id: "loc-1", name: "Backyard NAS" } }, { location: { id: "loc-2", name: "Cold-1" } }],
      })
      renderTarget()
      const box = await screen.findByRole("region", { name: m.nav_library() })
      const table = await within(box).findByRole("table", { name: m.nav_sessions() })
      const rowOf = (date: string) => within(table).getByText(formatNight(date, true)).closest("tr") as HTMLElement
      const cells = (date: string) => within(rowOf(date)).getAllByRole("cell").map((c) => c.textContent)
      await waitFor(() => expect(cells("2026-09-12")).toEqual(["Ha", "Backyard NAS", "–", "RedCat", "6", "2 copies · 3.0 MB"]))
      expect(cells("2026-09-18")).toEqual(["Ha", "Backyard NAS", "–", "Esprit", "7", "1 copy · 1.5 MB"])
      // A suggested rig is not a confirmed one: left unnamed. The offline copy names its location and last observation.
      expect(cells("2026-09-20")).toEqual([`SII · ${m.status_offline()}`, "Cold-1", "13 Sep 2026, 12:00", "–", "9", "–"])
      expect(within(table).getAllByRole("cell").filter((c) => c.textContent?.includes(m.status_offline()))).toHaveLength(1)
      expect(within(table).getAllByRole("row")).toHaveLength(4)
    },
    TEST_MS,
  )

  it(
    "keeps each channel of one session and location as its own row with its own status and time",
    async () => {
      host({
        targets_get: detail,
        library_session: librarySession,
        library_target_coverage: withContributions(
          {},
          { channel: "OIII", availability: "offline", lastObservedAt: "2026-09-14T09:30:00Z" },
          { sessionId: "s-mix", channel: "SII", availability: "offline", locationId: "loc-2", lastObservedAt: "2026-09-15T10:00:00Z" },
          { sessionId: "s-mix", channel: "OIII", availability: "offline", locationId: "loc-2", lastObservedAt: "2026-09-16T11:15:00Z" },
        ),
        library_list_locations: () => [{ location: { id: "loc-1", name: "Backyard NAS" } }, { location: { id: "loc-2", name: "Cold-1" } }],
      })
      renderTarget()
      const box = await screen.findByRole("region", { name: m.nav_library() })
      const table = await within(box).findByRole("table", { name: m.nav_sessions() })
      await waitFor(() => expect(within(table).getAllByText(formatNight("2026-09-20", true))).toHaveLength(2), { timeout: 10_000 })
      const rowsOf = (date: string) =>
        within(table)
          .getAllByText(formatNight(date, true))
          .map((n) => within(n.closest("tr") as HTMLElement).getAllByRole("cell").map((c) => c.textContent).slice(0, 3))
      expect(rowsOf("2026-09-12")).toEqual(
        expect.arrayContaining([
          ["Ha", "Backyard NAS", "–"],
          ["OIII · Offline", "Backyard NAS", "14 Sep 2026, 13:30"],
        ]),
      )
      expect(rowsOf("2026-09-20")).toEqual(
        expect.arrayContaining([
          ["SII · Offline", "Cold-1", "15 Sep 2026, 14:00"],
          ["OIII · Offline", "Cold-1", "16 Sep 2026, 15:15"],
        ]),
      )
    },
    TEST_MS,
  )

  it(
    "keeps an offline and an available contribution of the same session, location and channel as two rows",
    async () => {
      host({
        targets_get: detail,
        library_session: librarySession,
        library_target_coverage: withContributions({}, { availability: "offline", lastObservedAt: "2026-09-14T09:30:00Z" }),
        library_list_locations: () => [{ location: { id: "loc-1", name: "Backyard NAS" } }],
      })
      renderTarget()
      const box = await screen.findByRole("region", { name: m.nav_library() })
      const table = await within(box).findByRole("table", { name: m.nav_sessions() })
      await waitFor(() => expect(within(table).getAllByText(formatNight("2026-09-12", true))).toHaveLength(2), { timeout: 10_000 })
      const rows = within(table)
        .getAllByText(formatNight("2026-09-12", true))
        .map((n) => within(n.closest("tr") as HTMLElement).getAllByRole("cell").map((c) => c.textContent).slice(0, 3))
      expect(rows).toEqual(
        expect.arrayContaining([
          ["Ha", "Backyard NAS", "–"],
          ["Ha · Offline", "Backyard NAS", "14 Sep 2026, 13:30"],
        ]),
      )
    },
    TEST_MS,
  )

  it(
    "keeps the session rows a step below the channel lines and names the coordinate frame in capitals",
    async () => {
      host({
        targets_get: detail,
        library_target_coverage: withContributions({}, { sessionId: "s-ha-2" }),
        library_session: librarySession,
      })
      renderTarget()
      const box = await screen.findByRole("region", { name: m.nav_library() })
      const table = await within(box).findByRole("table", { name: m.nav_sessions() })
      // The box body spaces its direct children, so the channel list and the session table must be two adjacent ones.
      const body = table.closest("[data-box-body]") as HTMLElement
      expect(body).toHaveClass("space-y-3")
      const child = (node: Element) => [...body.children].find((c) => c.contains(node))
      const list = child(within(box).getByText(m.coverage_captured()))
      expect(list).toBeDefined()
      expect(list?.nextElementSibling).toBe(child(table))
      const identity = screen.getByRole("region", { name: m.target_identity() })
      expect(within(identity).getByText(/ · ICRS$/)).toBeInTheDocument()
      expect(within(identity).queryByText(/icrs/)).toBeNull()
    },
    TEST_MS,
  )

  it(
    "names each session by its night, channel and exposure, and adds the picked one at the revisions the preview read",
    async () => {
      const user = userEvent.setup()
      const lib = host({
        targets_get: detail,
        library_target_coverage: withContributions({}, { sessionId: "s-ha-2" }, { sessionId: "s-ha-3" }),
        library_session: librarySession,
        project_list: () => [OPEN],
        project_preview_session_addition: preview,
        project_add_sessions: added(),
      })
      renderTarget()
      const dialog = await openAdd(user)
      await waitFor(() => expect(sessionBoxes(dialog)).toHaveLength(4))
      const [all, ...boxes] = sessionBoxes(dialog)
      expect(all).toHaveAccessibleName(m.menu_select_all())
      expect(boxes.map((b) => b.closest("label")?.textContent)).toEqual([night("2026-09-12", "Ha · 300 s"), night("2026-09-18", "Ha · 300 s"), night("2026-09-18", "Ha · 120 s")])
      expect(boxes.map((b) => b.closest("label")?.textContent).join(" ")).not.toContain("NaN")
      // No session starts picked; picking one adds that one alone.
      expect(boxes.some((b) => b.getAttribute("aria-checked") === "true")).toBe(false)
      await user.click(boxes[2]!)
      await waitFor(() => expect(lib.sent("project_preview_session_addition").map((c) => c.args.sessionId)).toContain("s-ha-3"))
      const add = within(dialog).getByRole("button", { name: m.session_add_session() })
      await waitFor(() => expect(add).not.toHaveAttribute("aria-disabled", "true"))
      await user.click(add)
      await waitFor(() => expect(lib.sent("project_add_sessions")).toHaveLength(1))
      expect(lib.sent("project_add_sessions")[0]?.args).toEqual({
        projectId: "p1",
        expectedRevision: 4,
        sessions: [{ sessionId: "s-ha-3", expected: null, decisionRevision: 9, targetId: "t-m31" }],
        groupId: null,
      })
    },
    TEST_MS,
  )

  it(
    "adds every session Select all picks in one call at the Project revision, each at the decision revision its preview carried",
    async () => {
      const user = userEvent.setup()
      const lib = host({
        targets_get: detail,
        library_target_coverage: withContributions({}, { sessionId: "s-ha-2" }, { sessionId: "s-ha-3" }),
        library_session: librarySession,
        project_list: () => [OPEN],
        project_preview_session_addition: preview,
        project_add_sessions: added(),
      })
      renderTarget()
      const dialog = await openAdd(user)
      await waitFor(() => expect(sessionBoxes(dialog)).toHaveLength(4))
      const all = sessionBoxes(dialog)[0]!
      expect(all).toHaveAttribute("aria-checked", "false")
      await user.click(all)
      expect(sessionBoxes(dialog).every((b) => b.getAttribute("aria-checked") === "true")).toBe(true)
      const add = within(dialog).getByRole("button", { name: m.target_add_sessions({ count: 3 }) })
      await waitFor(() => expect(add).not.toHaveAttribute("aria-disabled", "true"))
      // Three sessions on one rig name the rig they add once.
      expect(within(dialog).getAllByText(m.session_adds_rig({ name: "RedCat" }))).toHaveLength(1)
      await user.click(add)
      await waitFor(() => expect(lib.sent("project_add_sessions")).toHaveLength(1))
      expect(lib.sent("project_add_sessions")[0]?.args).toEqual({
        projectId: "p1",
        expectedRevision: 4,
        sessions: ["s-ha", "s-ha-2", "s-ha-3"].map((sessionId) => ({ sessionId, expected: null, decisionRevision: 9, targetId: "t-m31" })),
        groupId: null,
      })
      expect(lib.sent("project_add_session")).toEqual([])
    },
    TEST_MS,
  )

  it(
    "review-7 probe 2: blocks Add and sends nothing when a picked session's preview is on another Target",
    async () => {
      const user = userEvent.setup()
      const lib = host({
        targets_get: detail,
        library_target_coverage: withContributions({}, { sessionId: "s-ha-2" }),
        library_session: librarySession,
        project_list: () => [OPEN],
        // The coverage still lists s-ha on M 31; the session now resolves to NGC 7000.
        project_preview_session_addition: (args: Record<string, unknown>) => ({ ...preview(args), targetId: "t-ngc7000", addsSubject: true }),
        project_add_sessions: added(),
      })
      renderTarget()
      const dialog = await openAdd(user)
      await waitFor(() => expect(sessionBoxes(dialog)).toHaveLength(3))
      // No session starts picked: pick the one whose preview resolves to another Target.
      await user.click(sessionBoxes(dialog)[1]!)
      await waitFor(() => expect(lib.sent("project_preview_session_addition")).not.toHaveLength(0))
      const add = within(dialog).getByRole("button", { name: m.session_add_session() })
      await waitFor(() => expect(add).toHaveAccessibleDescription(expect.stringContaining(m.target_session_moved())))
      expect(add).toHaveAttribute("aria-disabled", "true")
      await user.click(add)
      expect(lib.sent("project_add_sessions")).toEqual([])
    },
    TEST_MS,
  )

  it(
    "adds all three picked sessions in one call to the chosen Project, and the toast says three",
    async () => {
      const user = userEvent.setup()
      const P2 = { ...OPEN, id: "p2", name: "Other Project" }
      const lib = host({
        targets_get: detail,
        library_target_coverage: withContributions({}, { sessionId: "s-ha-2" }, { sessionId: "s-ha-3" }),
        library_session: librarySession,
        project_list: () => [OPEN, P2],
        project_preview_session_addition: (args: Record<string, unknown>) => ({ ...preview(args), projectId: args.projectId }),
        project_add_sessions: () => ({}),
      })
      renderTarget()
      const dialog = await openAdd(user)
      await waitFor(() => expect(sessionBoxes(dialog)).toHaveLength(4))
      const trigger = within(dialog).getByRole("combobox", { name: m.nav_projects() })
      trigger.focus()
      await user.keyboard("{ArrowDown}")
      await user.click(await screen.findByRole("option", { name: "Other Project" }))
      await user.click(sessionBoxes(dialog)[0]!)
      const add = within(dialog).getByRole("button", { name: m.target_add_sessions({ count: 3 }) })
      await waitFor(() => expect(add).not.toHaveAttribute("aria-disabled", "true"))
      await user.click(add)
      await waitFor(() => expect(lib.sent("project_add_sessions")).toHaveLength(1))
      expect(lib.sent("project_add_sessions")[0]!.args).toMatchObject({ projectId: "p2" })
      expect(await screen.findByText(m.sessions_added_to_project({ count: 3, project: "Other Project" }))).toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "refused for one session, nothing is saved: Retry re-reads the previews and sends all three at their new revisions",
    async () => {
      const user = userEvent.setup()
      let projectRevision = 4
      let decision = 9
      let refuseOnce = true
      const lib = host({
        targets_get: detail,
        library_target_coverage: withContributions({}, { sessionId: "s-ha-2" }, { sessionId: "s-ha-3" }),
        library_session: librarySession,
        project_list: () => [{ ...OPEN, revision: projectRevision }],
        project_preview_session_addition: (args: Record<string, unknown>) => {
          const read = preview(args)
          return { ...read, projectRevision, session: { ...read.session, decisionRevision: args.sessionId === "s-ha-2" ? decision : 9 } }
        },
        project_add_sessions: () => {
          if (refuseOnce) {
            refuseOnce = false
            // A decision made on B since the previews: the library refuses the whole add.
            projectRevision = 5
            decision = 10
            return refuse("conflict", "review")
          }
          return {}
        },
      })
      renderTarget()
      const dialog = await openAdd(user)
      await waitFor(() => expect(sessionBoxes(dialog)).toHaveLength(4))
      await user.click(sessionBoxes(dialog)[0]!)
      const add = within(dialog).getByRole("button", { name: m.target_add_sessions({ count: 3 }) })
      await waitFor(() => expect(add).not.toHaveAttribute("aria-disabled", "true"))
      await user.click(add)
      await waitFor(() => expect(lib.sent("project_add_sessions")).toHaveLength(1))
      expect(await within(dialog).findByRole("alert")).toHaveTextContent(m.action_failure_conflict())
      expect(within(dialog).queryByRole("status")).toBeNull()
      const retry = await within(dialog).findByRole("button", { name: m.verb_retry() })
      await waitFor(() => expect(retry).not.toHaveAttribute("aria-disabled", "true"))
      await waitFor(() => expect(lib.sent("project_preview_session_addition").filter((c) => c.args.sessionId === "s-ha-2").length).toBeGreaterThan(1))
      await user.click(retry)
      await waitFor(() => expect(lib.sent("project_add_sessions")).toHaveLength(2))
      const [first, second] = lib.sent("project_add_sessions").map((c) => c.args as { expectedRevision: number; sessions: { sessionId: string; decisionRevision: number }[] })
      expect([first!.expectedRevision, first!.sessions.map((s) => [s.sessionId, s.decisionRevision])]).toEqual([4, [["s-ha", 9], ["s-ha-2", 9], ["s-ha-3", 9]]])
      expect([second!.expectedRevision, second!.sessions.map((s) => [s.sessionId, s.decisionRevision])]).toEqual([5, [["s-ha", 9], ["s-ha-2", 10], ["s-ha-3", 9]]])
      expect(lib.sent("project_add_session")).toEqual([])
    },
    TEST_MS,
  )

  it.each([
    { name: "two of three remain", remaining: [{}, { sessionId: "s-ha-2" }] },
    { name: "none remain", remaining: [] },
  ])(
    "r3 probe 1 ($name): Retry after a conflict never narrows the chosen set, and stays blocked until the user changes it",
    async ({ remaining }) => {
      const user = userEvent.setup()
      let contributions: Record<string, unknown>[] = [{}, { sessionId: "s-ha-2" }, { sessionId: "s-ha-3" }]
      let refuseOnce = true
      const lib = host({
        targets_get: detail,
        library_target_coverage: () => ({ ...coverage(), contributions: contributions.map(contribution) }),
        library_session: librarySession,
        project_list: () => [OPEN],
        project_get: record([]),
        project_set_subjects: () => ({ ...OPEN, revision: 5 }),
        project_preview_session_addition: preview,
        project_add_sessions: () => {
          if (refuseOnce) {
            refuseOnce = false
            contributions = remaining
            return refuse("conflict", "review")
          }
          return {}
        },
      })
      renderTarget()
      const dialog = await openAdd(user)
      await waitFor(() => expect(sessionBoxes(dialog)).toHaveLength(4))
      await user.click(sessionBoxes(dialog)[0]!)
      const add = within(dialog).getByRole("button", { name: m.target_add_sessions({ count: 3 }) })
      await waitFor(() => expect(add).not.toHaveAttribute("aria-disabled", "true"))
      await user.click(add)
      await waitFor(() => expect(lib.sent("project_add_sessions")).toHaveLength(1))
      // The refreshed coverage no longer lists s-ha-3 (or any): every chosen session stays checked, the missing ones marked.
      const gone = night("2026-09-18", `Ha · 120 s · ${m.coverage_unavailable()}`)
      expect(await within(dialog).findByRole("checkbox", { name: gone })).toBeChecked()
      const retry = within(dialog).getByRole("button", { name: m.verb_retry() })
      await waitFor(() => expect(retry).toHaveAccessibleDescription(expect.stringContaining(m.target_session_moved())))
      expect(retry).toHaveAttribute("aria-disabled", "true")
      await user.click(retry)
      expect(lib.sent("project_add_sessions")).toHaveLength(1)
      expect(lib.sent("project_set_subjects")).toEqual([])
      // Only the user's change unblocks it: clearing the missing session sends exactly what is still chosen.
      await user.click(within(dialog).getByRole("checkbox", { name: gone }))
      if (remaining.length === 0) return
      expect(within(dialog).queryByRole("checkbox", { name: gone })).toBeNull()
      const two = within(dialog).getByRole("button", { name: m.verb_retry() })
      await waitFor(() => expect(two).not.toHaveAttribute("aria-disabled", "true"))
      await user.click(two)
      await waitFor(() => expect(lib.sent("project_add_sessions")).toHaveLength(2))
      expect((lib.sent("project_add_sessions")[1]!.args as { sessions: { sessionId: string }[] }).sessions.map((s) => s.sessionId)).toEqual(["s-ha", "s-ha-2"])
    },
    TEST_MS,
  )

  it(
    "r3 probe 1: a chosen session that goes offline stays chosen and blocks Add until the user clears it",
    async () => {
      const user = userEvent.setup()
      let offline = false
      let refuseOnce = true
      const lib = host({
        targets_get: detail,
        library_target_coverage: () => ({ ...coverage(), contributions: [{}, { sessionId: "s-ha-2", availability: offline ? "offline" : "available" }].map(contribution) }),
        library_session: librarySession,
        project_list: () => [OPEN],
        project_preview_session_addition: preview,
        project_add_sessions: () => {
          if (refuseOnce) {
            refuseOnce = false
            offline = true
            return refuse("conflict", "review")
          }
          return {}
        },
      })
      renderTarget()
      const dialog = await openAdd(user)
      await waitFor(() => expect(sessionBoxes(dialog)).toHaveLength(3))
      await user.click(sessionBoxes(dialog)[0]!)
      const first = within(dialog).getByRole("button", { name: m.target_add_sessions({ count: 2 }) })
      await waitFor(() => expect(first).not.toHaveAttribute("aria-disabled", "true"))
      await user.click(first)
      await waitFor(() => expect(lib.sent("project_add_sessions")).toHaveLength(1))
      const marked = await within(dialog).findByRole("checkbox", { name: night("2026-09-18", `Ha · 300 s · ${m.status_offline()}`) })
      expect(marked).toBeChecked()
      const add = within(dialog).getByRole("button", { name: m.verb_retry() })
      await waitFor(() => expect(add).toHaveAttribute("aria-disabled", "true"))
      await user.click(add)
      expect(lib.sent("project_add_sessions")).toHaveLength(1)
      await user.click(marked)
      await waitFor(() => expect(within(dialog).getByRole("button", { name: m.verb_retry() })).not.toHaveAttribute("aria-disabled", "true"))
    },
    TEST_MS,
  )

  it(
    "r3 probe 2: previews at mixed Project revisions are read again once, and Add sends the one revision they then agree on",
    async () => {
      const user = userEvent.setup()
      let reads = 0
      const lib = host({
        targets_get: detail,
        library_target_coverage: withContributions({}, { sessionId: "s-ha-2" }, { sessionId: "s-ha-3" }),
        library_session: librarySession,
        project_list: () => [{ ...OPEN, revision: 5 }],
        // The first preview read answers revision 4, every later one 5; nothing else changes.
        project_preview_session_addition: (args: Record<string, unknown>) => ({ ...preview(args), projectRevision: reads++ === 0 ? 4 : 5 }),
        project_add_sessions: () => ({}),
      })
      renderTarget()
      const dialog = await openAdd(user)
      await waitFor(() => expect(sessionBoxes(dialog)).toHaveLength(4))
      await user.click(sessionBoxes(dialog)[0]!)
      const add = within(dialog).getByRole("button", { name: m.target_add_sessions({ count: 3 }) })
      await waitFor(() => expect(add).not.toHaveAttribute("aria-disabled", "true"))
      expect(lib.sent("project_preview_session_addition").length).toBeGreaterThan(3)
      await user.click(add)
      await waitFor(() => expect(lib.sent("project_add_sessions")).toHaveLength(1))
      expect(lib.sent("project_add_sessions")[0]!.args).toMatchObject({ expectedRevision: 5 })
    },
    TEST_MS,
  )

  it(
    "r4 probe 3: switching the Project keeps the three chosen sessions, and Add sends them to the new one",
    async () => {
      const user = userEvent.setup()
      const P2 = { ...OPEN, id: "p2", name: "Other Project" }
      const lib = host({
        targets_get: detail,
        library_target_coverage: withContributions({}, { sessionId: "s-ha-2" }, { sessionId: "s-ha-3" }),
        library_session: librarySession,
        project_list: () => [OPEN, P2],
        project_preview_session_addition: (args: Record<string, unknown>) => ({ ...preview(args), projectId: args.projectId }),
        project_add_sessions: () => ({}),
      })
      renderTarget()
      const dialog = await openAdd(user)
      await waitFor(() => expect(sessionBoxes(dialog)).toHaveLength(4))
      await user.click(sessionBoxes(dialog)[0]!)
      await waitFor(() => expect(sessionBoxes(dialog).slice(1).filter((b) => b.getAttribute("aria-checked") === "true")).toHaveLength(3))
      const trigger = within(dialog).getByRole("combobox", { name: m.nav_projects() })
      trigger.focus()
      await user.keyboard("{ArrowDown}")
      await user.click(await screen.findByRole("option", { name: "Other Project" }))
      expect(sessionBoxes(dialog).slice(1).filter((b) => b.getAttribute("aria-checked") === "true")).toHaveLength(3)
      const add = within(dialog).getByRole("button", { name: m.target_add_sessions({ count: 3 }) })
      await waitFor(() => expect(add).not.toHaveAttribute("aria-disabled", "true"))
      await user.click(add)
      await waitFor(() => expect(lib.sent("project_add_sessions")).toHaveLength(1))
      expect(lib.sent("project_add_sessions")[0]!.args).toMatchObject({ projectId: "p2" })
      expect((lib.sent("project_add_sessions")[0]!.args.sessions as unknown[]).length).toBe(3)
    },
    TEST_MS,
  )

  it(
    "r4 probe 4: a second mixed-revision event after a settled, consistent read is read again too, and Add sends the revision they agree on",
    async () => {
      const user = userEvent.setup()
      // Each "event" answers the first preview of the batch one revision behind the rest; every read after it agrees.
      let revision = 5
      let behind = 1
      const lib = host({
        targets_get: detail,
        library_target_coverage: withContributions({}, { sessionId: "s-ha-2" }, { sessionId: "s-ha-3" }),
        library_session: librarySession,
        project_list: () => [{ ...OPEN, revision }],
        project_preview_session_addition: (args: Record<string, unknown>) => {
          const lag = behind > 0 && args.sessionId === "s-ha"
          if (lag) behind -= 1
          return { ...preview(args), projectRevision: lag ? revision - 1 : revision }
        },
        project_add_sessions: () => ({}),
      })
      const { client } = renderTarget()
      const dialog = await openAdd(user)
      await waitFor(() => expect(sessionBoxes(dialog)).toHaveLength(4))
      await user.click(sessionBoxes(dialog)[0]!)
      const add = within(dialog).getByRole("button", { name: m.target_add_sessions({ count: 3 }) })
      await waitFor(() => expect(add).not.toHaveAttribute("aria-disabled", "true"))
      const first = lib.sent("project_preview_session_addition").length
      expect(first).toBe(6)
      // Second event: the Project moves on, and the next read of s-ha lags again.
      revision = 6
      behind = 1
      await client.invalidateQueries({ queryKey: ["library"] })
      await waitFor(() => expect(lib.sent("project_preview_session_addition").length).toBe(first + 6))
      // The button is replaced while it is unavailable: read it again.
      const again = () => within(dialog).getByRole("button", { name: m.target_add_sessions({ count: 3 }) })
      await waitFor(() => expect(again()).not.toHaveAttribute("aria-disabled", "true"))
      await new Promise((r) => setTimeout(r, 200))
      expect(lib.sent("project_preview_session_addition").length).toBe(first + 6)
      await user.click(again())
      await waitFor(() => expect(lib.sent("project_add_sessions")).toHaveLength(1))
      expect(lib.sent("project_add_sessions")[0]!.args).toMatchObject({ expectedRevision: 6 })
    },
    TEST_MS,
  )

  it(
    "r3 probe 2: previews that stay mixed keep Add blocked, are read again once per change, and Refresh reads them again",
    async () => {
      const user = userEvent.setup()
      const lib = host({
        targets_get: detail,
        library_target_coverage: withContributions({}, { sessionId: "s-ha-2" }),
        library_session: librarySession,
        project_list: () => [OPEN],
        project_preview_session_addition: (args: Record<string, unknown>) => ({ ...preview(args), projectRevision: args.sessionId === "s-ha" ? 4 : 5 }),
        project_add_sessions: () => ({}),
      })
      renderTarget()
      const dialog = await openAdd(user)
      await waitFor(() => expect(sessionBoxes(dialog)).toHaveLength(3))
      await user.click(sessionBoxes(dialog)[0]!)
      const refresh = await within(dialog).findByRole("button", { name: m.target_refresh_previews() })
      const count = () => lib.sent("project_preview_session_addition").length
      await waitFor(() => expect(count()).toBe(4))
      await new Promise((r) => setTimeout(r, 200))
      expect(count()).toBe(4)
      const add = within(dialog).getByRole("button", { name: m.target_add_sessions({ count: 2 }) })
      expect(add).toHaveAttribute("aria-disabled", "true")
      expect(sessionBoxes(dialog).slice(1).every((b) => b.getAttribute("aria-checked") === "true")).toBe(true)
      await user.click(refresh)
      await waitFor(() => expect(count()).toBe(6))
      await user.click(add)
      expect(lib.sent("project_add_sessions")).toEqual([])
    },
    TEST_MS,
  )

  it(
    "break-it A: Retry stays blocked when a preview's re-read fails after a conflict, and never sends its old data",
    async () => {
      const user = userEvent.setup()
      let refuseOnce = true
      let failS2 = false
      const lib = host({
        targets_get: detail,
        library_target_coverage: withContributions({}, { sessionId: "s-ha-2" }),
        library_session: librarySession,
        project_list: () => [OPEN],
        project_preview_session_addition: (args: Record<string, unknown>) => (failS2 && args.sessionId === "s-ha-2" ? refuse("persistence_failure") : preview(args)),
        project_add_sessions: () => {
          if (refuseOnce) {
            refuseOnce = false
            failS2 = true
            return refuse("conflict", "review")
          }
          return {}
        },
      })
      renderTarget()
      const dialog = await openAdd(user)
      await waitFor(() => expect(sessionBoxes(dialog)).toHaveLength(3))
      await user.click(sessionBoxes(dialog)[0]!)
      const add = within(dialog).getByRole("button", { name: m.target_add_sessions({ count: 2 }) })
      await waitFor(() => expect(add).not.toHaveAttribute("aria-disabled", "true"))
      await user.click(add)
      await waitFor(() => expect(lib.sent("project_add_sessions")).toHaveLength(1))
      await within(dialog).findByRole("button", { name: m.target_refresh_previews() })
      const retry = within(dialog).getByRole("button", { name: m.verb_retry() })
      expect(retry).toHaveAttribute("aria-disabled", "true")
      await user.click(retry)
      expect(lib.sent("project_add_sessions")).toHaveLength(1)
    },
    TEST_MS,
  )

  it(
    "break-it B: revisions that change on every read are re-read at most three times, not without bound",
    async () => {
      const user = userEvent.setup()
      let n = 0
      const lib = host({
        targets_get: detail,
        library_target_coverage: withContributions({}, { sessionId: "s-ha-2" }),
        library_session: librarySession,
        project_list: () => [OPEN],
        project_preview_session_addition: (args: Record<string, unknown>) => ({ ...preview(args), projectRevision: args.sessionId === "s-ha-2" ? 5 + n++ : 4 }),
      })
      renderTarget()
      const dialog = await openAdd(user)
      await waitFor(() => expect(sessionBoxes(dialog)).toHaveLength(3))
      await user.click(sessionBoxes(dialog)[0]!)
      await within(dialog).findByRole("button", { name: m.target_refresh_previews() })
      const count = () => lib.sent("project_preview_session_addition").length
      // Two first reads, then three re-reads of both: each disagreement is new, so the cap is what stops it.
      await waitFor(() => expect(count()).toBe(8))
      await new Promise((r) => setTimeout(r, 500))
      expect(count()).toBe(8)
    },
    TEST_MS,
  )

  it(
    "adds the Target alone as a subject when no session is picked, and joins no session",
    async () => {
      const user = userEvent.setup()
      const other = { id: "ps0", targetId: "t-ngc7000", designation: "NGC 7000", name: "North America" }
      const lib = host({
        targets_get: detail,
        library_target_coverage: withContributions({}, { sessionId: "s-ha-2" }),
        library_session: librarySession,
        project_list: () => [{ ...OPEN, subjects: ["North America"] }],
        project_get: record([other]),
        project_set_subjects: () => ({ ...OPEN, revision: 5 }),
        project_add_sessions: added(),
      })
      renderTarget()
      const dialog = await openAdd(user)
      await waitFor(() => expect(sessionBoxes(dialog)).toHaveLength(3))
      expect(sessionBoxes(dialog).some((b) => b.getAttribute("aria-checked") === "true")).toBe(false)
      expect(within(dialog).queryByRole("button", { name: m.session_add_session() })).not.toBeInTheDocument()
      const add = within(dialog).getByRole("button", { name: m.store_label_add_subject() })
      await waitFor(() => expect(add).not.toHaveAttribute("aria-disabled", "true"))
      expect(within(dialog).getByText(m.home_adds_target_subject())).toBeInTheDocument()
      await user.click(add)
      await waitFor(() => expect(lib.sent("project_set_subjects")).toHaveLength(1))
      expect(lib.sent("project_set_subjects")[0]?.args).toEqual({
        projectId: "p1",
        expectedRevision: 4,
        subjects: [{ targetId: "t-ngc7000", name: "North America" }, { targetId: "t-m31" }],
      })
      expect(lib.sent("project_add_sessions")).toHaveLength(0)
      expect(lib.sent("project_preview_session_addition")).toHaveLength(0)
      expect(await screen.findByText(m.target_subject_added({ project: "NGC 7000 HOO" }))).toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "cannot add the Target as a subject of a Project that already has it",
    async () => {
      const user = userEvent.setup()
      const lib = host({
        targets_get: detail,
        library_target_coverage: withContributions({}),
        library_session: librarySession,
        project_list: () => [OPEN],
        project_get: record(),
        project_set_subjects: () => ({ ...OPEN, revision: 5 }),
      })
      renderTarget()
      const dialog = await openAdd(user)
      const add = within(dialog).getByRole("button", { name: m.store_label_add_subject() })
      await waitFor(() => expect(add).toHaveAccessibleDescription(expect.stringContaining(m.target_select_session())))
      expect(add).toHaveAttribute("aria-disabled", "true")
      expect(lib.sent("project_set_subjects")).toHaveLength(0)
    },
    TEST_MS,
  )

  it(
    "picks sessions from the keyboard: Space toggles Select all and each session",
    async () => {
      const user = userEvent.setup()
      host({
        targets_get: detail,
        library_target_coverage: withContributions({}, { sessionId: "s-ha-2" }),
        library_session: librarySession,
        project_list: () => [OPEN],
        project_preview_session_addition: preview,
      })
      renderTarget()
      const dialog = await openAdd(user)
      await waitFor(() => expect(sessionBoxes(dialog)).toHaveLength(3))
      const [all, first, second] = sessionBoxes(dialog)
      all!.focus()
      await user.keyboard(" ")
      expect(all).toHaveAttribute("aria-checked", "true")
      expect(second).toBeChecked()
      await user.keyboard(" ")
      expect(all).toHaveAttribute("aria-checked", "false")
      expect(first).not.toBeChecked()
      await user.tab()
      expect(first).toHaveFocus()
      await user.keyboard(" ")
      expect(first).toBeChecked()
      expect(all).toHaveAttribute("aria-checked", "mixed")
      expect(within(dialog).getByRole("button", { name: m.session_add_session() })).toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "never offers an offline-only session as an input, while its time still counts",
    async () => {
      const user = userEvent.setup()
      const lib = host({
        targets_get: detail,
        library_target_coverage: withContributions({ sessionId: "s-oiii", channel: "OIII", availability: "offline" }),
        library_session: librarySession,
        project_list: () => [OPEN],
        project_get: record([]),
        project_preview_session_addition: preview,
      })
      renderTarget()
      const box = await screen.findByRole("region", { name: m.nav_library() })
      expect(await within(box).findByText(`${m.coverage_captured()} 1h · ${m.status_usable()} 30m · ${m.status_unreviewed()} 20m · ${m.status_offline()}`)).toBeInTheDocument()
      const dialog = await openAdd(user)
      expect(within(dialog).queryByRole("button", { name: m.session_add_session() })).not.toBeInTheDocument()
      const offline = within(dialog).getByRole("checkbox", { name: night("2026-09-12", `OIII · 300 s · ${m.status_offline()}`) })
      expect(offline).toHaveAttribute("aria-disabled", "true")
      expect(offline).not.toBeChecked()
      expect(lib.sent("project_preview_session_addition")).toHaveLength(0)
    },
    TEST_MS,
  )

  it(
    "offers a session with an available copy beside an offline one, and previews only the one picked",
    async () => {
      const user = userEvent.setup()
      const lib = host({
        targets_get: detail,
        library_target_coverage: withContributions(
          { sessionId: "s-oiii", channel: "OIII", availability: "offline" },
          { sessionId: "s-mix", channel: "SII", locationId: "loc-1", availability: "offline" },
          { sessionId: "s-mix", channel: "SII", locationId: "loc-2", availability: "available" },
        ),
        library_session: librarySession,
        project_list: () => [OPEN],
        project_get: record([]),
        project_preview_session_addition: preview,
      })
      renderTarget()
      const dialog = await openAdd(user)
      const mix = await within(dialog).findByRole("checkbox", { name: night("2026-09-20", "SII · 300 s") })
      expect(mix).not.toBeChecked()
      await user.click(mix)
      await waitFor(() => expect(lib.sent("project_preview_session_addition").map((c) => c.args.sessionId)).toEqual(["s-mix"]))
      expect(mix).not.toHaveAttribute("aria-disabled", "true")
      expect(within(dialog).getByRole("checkbox", { name: night("2026-09-12", `OIII · 300 s · ${m.status_offline()}`) })).toHaveAttribute("aria-disabled", "true")
    },
    TEST_MS,
  )

  it(
    "shows an unreadable Projects list with Retry, not as reading",
    async () => {
      const user = userEvent.setup()
      let fail = true
      const lib = host({ targets_get: detail, project_list: () => (fail ? refuse("persistence_failure") : [OPEN]) })
      renderTarget()
      const box = await screen.findByRole("region", { name: m.nav_projects() })
      const alert = await within(box).findByRole("alert")
      const trigger = screen.getByRole("button", { name: `${m.session_add_to_project()}…` })
      expect(trigger).not.toHaveAccessibleDescription(expect.stringContaining(m.home_reading()))
      fail = false
      const before = lib.sent("project_list").length
      await user.click(within(alert).getByRole("button", { name: m.verb_retry() }))
      await waitFor(() => expect(lib.sent("project_list").length).toBeGreaterThan(before))
      await waitFor(() => expect(trigger).not.toHaveAttribute("aria-disabled", "true"))
      expect(within(box).queryByRole("alert")).not.toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "shows unreadable coverage with Retry in the Library box and the dialog, never as Not imaged yet",
    async () => {
      const user = userEvent.setup()
      let fail = true
      const lib = host({
        targets_get: detail,
        library_target_coverage: () => (fail ? refuse("persistence_failure") : coverage()),
        library_session: librarySession,
        project_list: () => [OPEN],
        project_get: record([]),
        project_preview_session_addition: preview,
      })
      renderTarget()
      const box = await screen.findByRole("region", { name: m.nav_library() })
      expect(await within(box).findByRole("alert")).toBeInTheDocument()
      const dialog = await openAdd(user)
      const alert = await within(dialog).findByRole("alert")
      expect(alert).toHaveTextContent("PlateVault couldn't read this from the library.")
      expect(within(dialog).queryByText(m.target_no_sessions())).not.toBeInTheDocument()
      fail = false
      const before = lib.sent("library_target_coverage").length
      await user.click(within(alert).getByRole("button", { name: m.verb_retry() }))
      await waitFor(() => expect(lib.sent("library_target_coverage").length).toBeGreaterThan(before))
      await user.click(await within(dialog).findByRole("checkbox", { name: night("2026-09-12", "Ha · 300 s") }))
      await waitFor(() => expect(lib.sent("project_preview_session_addition")).toHaveLength(1))
      expect(within(dialog).queryByRole("alert")).not.toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "reads as reading, not Not imaged yet, while coverage is still being read",
    async () => {
      const user = userEvent.setup()
      host({ targets_get: detail, library_target_coverage: pending, project_list: () => [OPEN], project_get: record([]) })
      renderTarget()
      const box = await screen.findByRole("region", { name: m.nav_library() })
      expect(within(box).getByText(m.common_loading())).toBeInTheDocument()
      expect(within(box).queryByRole("alert")).not.toBeInTheDocument()
      const dialog = await openAdd(user)
      expect(within(dialog).queryByText(m.target_no_sessions())).not.toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "shows an unreadable session with Retry in the dialog",
    async () => {
      const user = userEvent.setup()
      let fail = true
      const lib = host({
        targets_get: detail,
        library_target_coverage: withContributions({}),
        library_session: (args) => (fail ? refuse("persistence_failure") : librarySession(args)),
        project_list: () => [OPEN],
        project_preview_session_addition: preview,
      })
      renderTarget()
      const dialog = await openAdd(user)
      const alert = await within(dialog).findByRole("alert")
      // The alert names the read that Retry repeats, not the Add action's own reason.
      expect(alert).toHaveTextContent("PlateVault couldn't read this from the library.")
      expect(alert).not.toHaveTextContent(m.home_reading())
      fail = false
      await user.click(within(alert).getByRole("button", { name: m.verb_retry() }))
      const box = await within(dialog).findByRole("checkbox", { name: night("2026-09-12", "Ha · 300 s") })
      expect(box).not.toBeChecked()
      await user.click(box)
      await waitFor(() => expect(lib.sent("project_preview_session_addition")).toHaveLength(1))
    },
    TEST_MS,
  )

  it(
    "offers Add subject when the coverage read succeeds with no sessions",
    async () => {
      const user = userEvent.setup()
      host({ targets_get: detail, library_target_coverage: withContributions(), project_list: () => [OPEN], project_get: record([]) })
      renderTarget()
      const dialog = await openAdd(user)
      const add = within(dialog).getByRole("button", { name: m.store_label_add_subject() })
      await waitFor(() => expect(add).not.toHaveAttribute("aria-disabled", "true"))
    },
    TEST_MS,
  )
})

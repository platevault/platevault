/**
 * A Target page over a mocked library host: the library's windows and why
 * a night has none, the Favourite toggle, the reviewed notification opt-in
 * with its real denial, Settings and Retry, a stale revision, and the
 * reviewed calendar export.
 */
import { TEST_MS, M31, WINDOW, WINDOWS, subscription, status, detail, renderTarget, openExport } from "./__fixtures__/target-test-setup"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, cleanup, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterEach, describe, expect, it } from "vitest"
import { m } from "@/lib/i18n"
import { host as answers, BASIS, EFFECTIVE, NIGHT, refuse, row, SITE, targetDetail } from "./__fixtures__/targets-host"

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

describe("Target page", () => {
  it(
    "shows the Target's Fit on each saved rig, whichever rig the list selected (PLAN-TGT-FR-11)",
    async () => {
      const rig = (id: string, name: string) => ({ id, name, camera: null, telescope: null, focalLengthMm: null, pixelSizeUm: null, sensorWidthPx: null, sensorHeightPx: null, colorKind: "mono", decisionRevision: 1, state: "confirmed", provenance: { source: "user" } })
      host({
        targets_get: (args) => {
          const id = (args.context as { rigs: { equipmentId?: string } }).rigs.equipmentId
          return targetDetail(row(M31, { fit: id ? [{ equipmentId: id, rigName: id === "rig-a" ? "RedCat" : "Esprit", fit: id === "rig-a" ? { state: "fits", coverage: 0.6 } : { state: "panels", coverage: 0.2, panels: 4 } }] : [] }))
        },
        library_list_equipment: () => [rig("rig-a", "RedCat"), rig("rig-b", "Esprit")],
      })
      renderTarget()
      const a = await screen.findByText(m.targets_fit_rig({ rig: "RedCat" }))
      const b = await screen.findByText(m.targets_fit_rig({ rig: "Esprit" }))
      await waitFor(() => expect(a.nextElementSibling?.textContent ?? a.parentElement?.textContent).toContain("60"))
      await waitFor(() => expect(b.parentElement?.textContent).toContain(m.targets_fit_panels({ count: 4 })))
    },
    TEST_MS,
  )

  it.each([
    "size_unknown",
    "field_of_view_unknown",
  ] as const)(
    "says which input is missing when the Fit is unknown, for %s (PLAN-TGT-FR-11)",
    async (reason) => {
      const rig = (id: string, name: string) => ({ id, name, camera: null, telescope: null, focalLengthMm: null, pixelSizeUm: null, sensorWidthPx: null, sensorHeightPx: null, colorKind: "mono", decisionRevision: 1, state: "confirmed", provenance: { source: "user" } })
      host({
        targets_get: (args) => {
          const id = (args.context as { rigs: { equipmentId?: string } }).rigs.equipmentId
          return targetDetail(row(M31, { fit: id ? [{ equipmentId: id, rigName: id, fit: { state: "unknown", reason } }] : [] }))
        },
        library_list_equipment: () => [rig("rig-a", "RedCat"), rig("rig-b", "Esprit")],
      })
      renderTarget()
      const label = await screen.findByText(m.targets_fit_rig({ rig: "RedCat" }))
      const want = reason === "size_unknown" ? m.target_size_unknown() : m.domain_fov_unknown()
      await waitFor(() => expect(label.parentElement?.textContent).toContain(`- · ${want}`))
    },
    TEST_MS,
  )

  it(
    "shows each night's windows and why a night has none, at the site and zone the library planned for",
    async () => {
      const lib = host({ targets_get: detail, planning_compute_windows: () => WINDOWS })
      renderTarget()
      expect(await screen.findByText(m.targets_no_window_never_dark())).toBeInTheDocument()
      expect(await screen.findByText(/Backyard$/)).toBeInTheDocument()
      expect(screen.getByText(`${SITE.name} · ${BASIS.timeZone}`)).toBeInTheDocument()
      expect(lib.sent("planning_compute_windows")[0]?.args.query).toEqual({ targetId: "t-m31", siteId: SITE.id, firstNight: NIGHT, nights: 7, criteria: EFFECTIVE.values, projectId: null, moonCurves: { kind: "none" } })
    },
    TEST_MS,
  )

  it(
    "says the windows are unknown when the Target has no catalogued coordinates",
    async () => {
      host({ targets_get: detail, planning_compute_windows: () => ({ ...WINDOWS, nights: [], unavailableReason: "target_coordinates_unknown" }) })
      renderTarget()
      expect(await screen.findByText(`${m.status_unknown()} · ${m.targets_reason_no_coordinates()}`)).toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "offers no Add to plan action while a night's plan cannot be written",
    async () => {
      host({ targets_get: detail })
      renderTarget()
      await screen.findByRole("button", { name: m.targets_favourite(), pressed: true })
      expect(screen.queryByRole("button", { name: "Add to plan" })).toBeNull()
      expect(screen.queryByText(/available yet/i)).toBeNull()
    },
    TEST_MS,
  )

  it(
    "turns Favourite off from the toggle beside the title",
    async () => {
      const user = userEvent.setup()
      const lib = host({ targets_get: detail, targets_set_favourite: () => false })
      renderTarget()
      const toggle = await screen.findByRole("button", { name: m.targets_favourite(), pressed: true })
      await user.click(toggle)
      await waitFor(() => expect(lib.sent("targets_set_favourite")[0]?.args).toEqual({ targetId: "t-m31", favourite: false }))
    },
    TEST_MS,
  )

  it(
    "turns Favourite off at once, without a confirm, and Undo turns it back on (063 FR-029)",
    async () => {
      const user = userEvent.setup()
      // `targets_set_favourite` answers whether the ★ changed.
      const lib = host({ targets_get: detail, targets_set_favourite: () => true })
      renderTarget()
      await user.click(await screen.findByRole("button", { name: m.targets_favourite(), pressed: true }))
      expect(screen.queryByRole("alertdialog")).toBeNull()
      await waitFor(() => expect(lib.sent("targets_set_favourite")).toHaveLength(1))
      expect(await screen.findByText(m.store_saved_removed_from_favourites({ name: "M 31" }))).toBeInTheDocument()
      await user.click(screen.getByRole("button", { name: m.wrapup_undo() }))
      await waitFor(() => expect(lib.sent("targets_set_favourite").map((c) => c.args)).toEqual([
        { targetId: "t-m31", favourite: false },
        { targetId: "t-m31", favourite: true },
      ]))
    },
    TEST_MS,
  )

  it(
    "adds the Target to the night's plan without a Project, then reads Remove from Plan",
    async () => {
      const user = userEvent.setup()
      let targets: string[] = []
      const lib = host({
        targets_get: detail,
        planning_plan: () => ({ targets, revision: 7, updatedAt: null }),
        planning_set_planned: () => {
          targets = ["t-m31"]
          return { targets, revision: 8, updatedAt: null }
        },
      })
      renderTarget()
      const add = await screen.findByRole("button", { name: "Add to Plan" })
      await waitFor(() => expect(add).not.toHaveAttribute("aria-disabled", "true"))
      await user.click(add)
      await waitFor(() => expect(lib.sent("planning_set_planned")[0]?.args).toEqual({ targetId: "t-m31", planned: true, expectedRevision: 7 }))
      expect(await screen.findByRole("button", { name: "Remove from Plan" })).toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "opens Why this guidance with each band's Moon curve",
    async () => {
      const user = userEvent.setup()
      const curve = (distanceDeg: number, widthDays: number) => ({ distanceDeg, widthDays })
      host({
        targets_get: detail,
        planning_library_criteria: () => ({
          revision: 1,
          criteria: { minAltitudeDeg: 30, darkness: "astronomical", minDurationMinutes: 60, moon: { L: curve(120, 14), R: curve(120, 14), G: curve(120, 14), B: curve(120, 14), Ha: curve(60, 7), SII: curve(60, 7), OIII: curve(50, 7) } },
        }),
      })
      renderTarget()
      await user.click(await screen.findByRole("button", { name: "Why this guidance" }))
      expect(await screen.findByText("Moon ≥ 120° at full · 14 d")).toBeInTheDocument()
      expect(screen.getByText("Moon ≥ 60° at full · 7 d")).toBeInTheDocument()
      expect(screen.getByText("Moon ≥ 50° at full · 7 d")).toBeInTheDocument()
      await user.keyboard("{Escape}")
      await waitFor(() => expect(screen.queryByText("Moon ≥ 120° at full · 14 d")).toBeNull())
    },
    TEST_MS,
  )

  it(
    "under a Project, explains the Project's effective curve, not the library's",
    async () => {
      const user = userEvent.setup()
      const curve = (distanceDeg: number, widthDays: number) => ({ distanceDeg, widthDays })
      const moon = { L: curve(120, 14), R: curve(120, 14), G: curve(120, 14), B: curve(120, 14), Ha: curve(60, 7), SII: curve(60, 7), OIII: curve(50, 7) }
      const lib = host({
        targets_get: detail,
        planning_library_criteria: () => ({ revision: 1, criteria: { minAltitudeDeg: 30, darkness: "astronomical", minDurationMinutes: 60, moon } }),
        project_plan_criteria: () => ({
          projectId: "p-1",
          override: {},
          revision: 1,
          effective: { values: { minAltitudeDeg: 30, darkness: "astronomical", minDurationMinutes: 60, moon: { ...moon, Ha: curve(177, 3) } }, libraryRevision: 1, projectId: "p-1", overrideRevision: 1 },
        }),
      })
      renderTarget("/targets/t-m31?project=p-1")
      await user.click(await screen.findByRole("button", { name: "Why this guidance" }))
      expect(await screen.findByText("Moon ≥ 177° at full · 3 d")).toBeInTheDocument()
      expect(screen.queryByText("Moon ≥ 60° at full · 7 d")).toBeNull()
      expect(lib.sent("project_plan_criteria")[0]?.args).toEqual({ projectId: "p-1" })
    },
    TEST_MS,
  )

  it(
    "enables notifications only after the library's review, sending the reviewed site and revisions",
    async () => {
      const user = userEvent.setup()
      const lib = host({
        targets_get: detail,
        planning_review_reminders: (args) => ({
          targetId: "t-m31",
          designation: "M 31",
          site: SITE,
          timeZone: "Europe/Amsterdam",
          settingsRevision: 5,
          criteria: { kind: "moon_curves", criteria: EFFECTIVE },
          leadMinutes: (args.reminder as { leadMinutes: number }).leadMinutes,
          permission: { state: "not_determined" },
          appClosedDelivery: { available: false, reason: "no_installed_scheduler" },
          subscriptionRevision: null,
          upcoming: [],
        }),
        planning_enable_reminders: () => subscription(),
      })
      renderTarget()
      await user.click(await screen.findByRole("button", { name: `${m.targets_enable_notifications()}…` }))
      const dialog = await screen.findByRole("dialog")
      expect(await within(dialog).findByText("Not asked yet")).toBeInTheDocument()
      expect(within(dialog).getByText("Not sent")).toBeInTheDocument()
      await user.click(within(dialog).getByRole("button", { name: m.targets_enable_notifications() }))
      await waitFor(() => expect(lib.sent("planning_enable_reminders")).toHaveLength(1))
      expect(lib.sent("planning_enable_reminders")[0]?.args).toEqual({
        reminder: { targetId: "t-m31", projectId: null, criteria: EFFECTIVE.values, leadMinutes: 720 },
        siteId: SITE.id,
        siteRevision: 2,
        settingsRevision: 5,
        libraryRevision: 3,
        overrideRevision: null,
        expectedRevision: null,
      })
    },
    TEST_MS,
  )

  it(
    "starts the lead time from the stored default and takes up to 7 days, refusing longer",
    async () => {
      const user = userEvent.setup()
      const lib = host({
        targets_get: detail,
        planning_reminder_lead_time: () => ({ leadMinutes: 2880, revision: 1 }),
        planning_review_reminders: (args) => ({
          targetId: "t-m31",
          designation: "M 31",
          site: SITE,
          timeZone: "Europe/Amsterdam",
          settingsRevision: 5,
          criteria: { kind: "moon_curves", criteria: EFFECTIVE },
          leadMinutes: (args.reminder as { leadMinutes: number }).leadMinutes,
          permission: { state: "granted" },
          appClosedDelivery: { available: false, reason: "no_installed_scheduler" },
          subscriptionRevision: null,
          upcoming: [],
        }),
        planning_enable_reminders: () => subscription(),
      })
      renderTarget()
      await user.click(await screen.findByRole("button", { name: `${m.targets_enable_notifications()}…` }))
      const dialog = await screen.findByRole("dialog")
      const amount = await within(dialog).findByRole("spinbutton", { name: m.plan_lead_amount() })
      // 2880 minutes stored: the form opens on 2 days.
      await waitFor(() => expect(amount).toHaveValue(2))
      await user.clear(amount)
      await user.type(amount, "8")
      expect(await within(dialog).findByText(m.plan_reason_lead_out_of_range())).toBeInTheDocument()
      // FR-046: Enable stays available; pressed, it focuses the amount and enables nothing.
      await user.click(within(dialog).getByRole("button", { name: m.targets_enable_notifications() }))
      expect(amount).toHaveFocus()
      expect(amount).toBeInvalid()
      expect(lib.sent("planning_enable_reminders")).toEqual([])
      await user.clear(amount)
      await user.type(amount, "7")
      expect(await within(dialog).findByText(m.plan_lead_days({ count: 7 }))).toBeInTheDocument()
      await user.click(within(dialog).getByRole("button", { name: m.targets_enable_notifications() }))
      await waitFor(() => expect(lib.sent("planning_enable_reminders")).toHaveLength(1))
      expect(lib.sent("planning_enable_reminders")[0]?.args.reminder).toEqual({ targetId: "t-m31", projectId: null, criteria: EFFECTIVE.values, leadMinutes: 10_080 })
    },
    TEST_MS,
  )

  it(
    "offers lead-time presets in the reminder dialog and a preset fills the amount (PLAN-AC-13)",
    async () => {
      const user = userEvent.setup()
      const lib = host({
        targets_get: detail,
        planning_reminder_lead_time: () => ({ leadMinutes: 2880, revision: 1 }),
        planning_review_reminders: (args) => ({
          targetId: "t-m31",
          designation: "M 31",
          site: SITE,
          timeZone: "Europe/Amsterdam",
          settingsRevision: 5,
          criteria: { kind: "moon_curves", criteria: EFFECTIVE },
          leadMinutes: (args.reminder as { leadMinutes: number }).leadMinutes,
          permission: { state: "granted" },
          appClosedDelivery: { available: false, reason: "no_installed_scheduler" },
          subscriptionRevision: null,
          upcoming: [],
        }),
        planning_enable_reminders: () => subscription(),
      })
      renderTarget()
      await user.click(await screen.findByRole("button", { name: `${m.targets_enable_notifications()}…` }))
      const dialog = await screen.findByRole("dialog")
      const amount = await within(dialog).findByRole("spinbutton", { name: m.plan_lead_amount() })
      await waitFor(() => expect(amount).toHaveValue(2))
      within(dialog).getByRole("combobox", { name: m.plan_reminder_lead() }).focus()
      await user.keyboard("{ArrowDown}")
      await user.click(await screen.findByRole("option", { name: m.plan_lead_hours({ count: 6 }) }))
      await waitFor(() => expect(amount).toHaveValue(6))
      await user.click(within(dialog).getByRole("button", { name: m.targets_enable_notifications() }))
      await waitFor(() => expect(lib.sent("planning_enable_reminders")).toHaveLength(1))
      expect(lib.sent("planning_enable_reminders")[0]?.args.reminder).toMatchObject({ leadMinutes: 360 })
    },
    TEST_MS,
  )

  it(
    "keeps a denial visible with Settings and Retry; Retry repeats the confirmed values",
    async () => {
      const user = userEvent.setup()
      const blocked = subscription({ state: "blocked", blockReason: "permission_denied", actions: ["settings", "retry"] })
      const lib = host({
        targets_get: detail,
        planning_reminder_status: () => status([blocked]),
        planning_enable_reminders: () => blocked,
        planning_open_notification_settings: () => ({ opened: false, reason: null }),
      })
      renderTarget()
      expect(await screen.findByText(m.targets_notifications_blocked({ reason: m.plan_reason_notifications_denied() }))).toBeInTheDocument()
      await user.click(screen.getByRole("button", { name: m.targets_notification_settings() }))
      expect(await screen.findByText(m.targets_settings_not_opened())).toBeInTheDocument()
      await user.click(screen.getByRole("button", { name: m.verb_retry() }))
      await waitFor(() => expect(lib.sent("planning_enable_reminders")).toHaveLength(1))
      expect(lib.sent("planning_enable_reminders")[0]?.args).toEqual({ reminder: { targetId: "t-m31", projectId: null, criteria: EFFECTIVE.values, leadMinutes: 720 }, siteId: SITE.id, siteRevision: 2, settingsRevision: 5, libraryRevision: 3, overrideRevision: null, expectedRevision: 4 })
    },
    TEST_MS,
  )

  it(
    "opens the review on Retry of a legacy fixed-Moon subscription instead of enabling over the library's curves",
    async () => {
      const user = userEvent.setup()
      const legacy = subscription({
        state: "blocked",
        blockReason: "permission_denied",
        actions: ["settings", "retry"],
        criteria: { kind: "fixed_moon", criteria: { minAltitudeDeg: 30, darkness: "astronomical", moon: { kind: "none" }, minDurationMinutes: 60 } },
      })
      const lib = host({
        targets_get: detail,
        planning_reminder_status: () => status([legacy]),
        planning_enable_reminders: () => legacy,
        planning_review_reminders: (args) => ({
          targetId: "t-m31",
          designation: "M 31",
          site: SITE,
          timeZone: "Europe/Amsterdam",
          settingsRevision: 5,
          criteria: { kind: "moon_curves", criteria: EFFECTIVE },
          leadMinutes: (args.reminder as { leadMinutes: number }).leadMinutes,
          permission: { state: "denied" },
          appClosedDelivery: { available: false, reason: "no_installed_scheduler" },
          subscriptionRevision: 4,
          upcoming: [],
        }),
      })
      renderTarget()
      expect(await screen.findByText(m.targets_notifications_blocked({ reason: m.plan_reason_notifications_denied() }))).toBeInTheDocument()
      await user.click(await screen.findByRole("button", { name: `${m.verb_retry()}…` }))
      const dialog = await screen.findByRole("dialog")
      expect(await within(dialog).findByText(m.targets_permission_denied())).toBeInTheDocument()
      expect(within(dialog).getByText(`OIII · ${m.tonight_avoidance({ separation: "110", width: "10" })}`)).toBeInTheDocument()
      expect(lib.sent("planning_enable_reminders")).toEqual([])
    },
    TEST_MS,
  )

  it(
    "refuses a stale subscription revision and reads the reminders again",
    async () => {
      const user = userEvent.setup()
      const lib = host({
        targets_get: detail,
        planning_reminder_status: () => status([subscription()]),
        planning_disable_reminders: () => refuse("conflict", "review"),
      })
      renderTarget()
      await user.click(await screen.findByRole("button", { name: m.targets_disable_notifications() }))
      expect(await screen.findByText(m.action_failure_conflict())).toBeInTheDocument()
      expect(lib.sent("planning_disable_reminders")[0]?.args).toEqual({ targetId: "t-m31", expectedRevision: 4 })
      await waitFor(() => expect(lib.sent("planning_reminder_status").length).toBeGreaterThan(1))
    },
    TEST_MS,
  )

  it(
    "exports the reviewed calendar with its digest",
    async () => {
      const user = userEvent.setup()
      const lib = host({
        targets_get: detail,
        planning_compute_windows: () => WINDOWS,
        planning_review_calendar_export: () => ({
          snapshotDigest: "digest-a",
          suggestedFileName: "M31-Backyard.ics",
          targetId: "t-m31",
          targetRevision: 1,
          designation: "M 31",
          site: SITE,
          timeZone: "Europe/Amsterdam",
          firstNight: NIGHT,
          lastNight: "2026-11-04",
          criteria: EFFECTIVE,
          windows: [WINDOW],
        }),
        planning_export_calendar: () => ({ saved: true, path: { encoding: "unix-bytes", payload: [], display: "/Users/me/M31-Backyard.ics" }, byteCount: 900, sha256: "ab", windowCount: 1 }),
      })
      renderTarget()
      await openExport(user)
      const dialog = await screen.findByRole("dialog")
      expect(await within(dialog).findByText("M31-Backyard.ics")).toBeInTheDocument()
      await user.click(within(dialog).getByRole("button", { name: m.plan_export_calendar() }))
      await waitFor(() => expect(lib.sent("planning_export_calendar")).toHaveLength(1))
      expect(lib.sent("planning_export_calendar")[0]?.args).toEqual({ selection: { query: WINDOWS.basis && { targetId: "t-m31", siteId: SITE.id, firstNight: NIGHT, nights: 7, criteria: EFFECTIVE.values, projectId: null, moonCurves: { kind: "none" } }, windowKeys: ["w-1"] }, snapshotDigest: "digest-a" })
    },
    TEST_MS,
  )

  it(
    "reads its Target under the list's site, night and rig, and keeps it on screen out of My targets after Favourite goes off",
    async () => {
      const user = userEvent.setup()
      let favourite = true
      const lib = host({
        targets_get: () => targetDetail(row(M31, { sessions: 0, projects: [], favourite, inMyTargets: favourite })),
        targets_set_favourite: (args) => {
          favourite = args.favourite as boolean
          return favourite
        },
      })
      renderTarget("/targets/t-m31?site=site-1&night=2026-10-29&rig=r1&fav=yes")
      await user.click(await screen.findByRole("button", { name: m.targets_favourite(), pressed: true }))
      expect(lib.sent("targets_get")[0]?.args).toEqual({ targetId: "t-m31", context: { siteId: "site-1", night: "2026-10-29", rigs: { kind: "rig", equipmentId: "r1" }, projectId: null } })
      await waitFor(() => expect(lib.sent("targets_get").length).toBeGreaterThan(1))
      expect(await screen.findByRole("button", { name: m.targets_favourite(), pressed: false })).toBeInTheDocument()
      expect(screen.getByRole("heading", { name: "M 31" })).toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "says a Target the library doesn't hold isn't in the library, with the way back to Targets",
    async () => {
      host({
        targets_get: () => {
          throw { code: "not_found", identity: "t-m31", scope: null, retry: "none", currentRevision: null, successors: [], window: null, correction: null }
        },
      })
      renderTarget()
      expect(await screen.findAllByText(m.targets_not_in_library())).not.toHaveLength(0)
      expect(screen.getByRole("button", { name: m.nav_targets() })).toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "shows Retry when a context entity, not the Target, is missing",
    async () => {
      host({
        targets_get: () => {
          throw { code: "not_found", identity: "missing-rig", scope: null, retry: "none", currentRevision: null, successors: [], window: null, correction: null }
        },
      })
      renderTarget()
      expect(await screen.findByText(m.action_failure_not_found())).toBeInTheDocument()
      expect(screen.getByRole("button", { name: m.verb_retry() })).toBeInTheDocument()
      expect(screen.queryByText(m.targets_not_in_library())).toBeNull()
    },
    TEST_MS,
  )

  it(
    "offers Retry when the Target can't be read, and when the goal gaps can't",
    async () => {
      const user = userEvent.setup()
      let reads = 0
      host({
        targets_get: () => {
          reads += 1
          if (reads === 1) refuse("persistence_failure")
          return detail()
        },
        planning_target_gaps: () => refuse("persistence_failure"),
      })
      renderTarget()
      expect(await screen.findByText("PlateVault couldn't read this from the library.")).toBeInTheDocument()
      await user.click(screen.getByRole("button", { name: m.verb_retry() }))
      expect(await screen.findByRole("heading", { name: "M 31" })).toBeInTheDocument()
      // The Target came back; the goal gaps did not, and say so with their own Retry.
      expect(await screen.findByText("PlateVault couldn't read this from the library.")).toBeInTheDocument()
      expect(screen.getByRole("button", { name: m.verb_retry() })).toBeInTheDocument()
    },
    TEST_MS,
  )

  it(
    "after a stale review the dialog stays, the review is read again, and Enable sends the new revisions",
    async () => {
      const user = userEvent.setup()
      let reviews = 0
      let enables = 0
      const lib = host({
        targets_get: detail,
        planning_review_reminders: (args) => {
          reviews += 1
          return {
            targetId: "t-m31",
            designation: "M 31",
            site: { ...SITE, revision: reviews === 1 ? 2 : 3 },
            timeZone: "Europe/Amsterdam",
            settingsRevision: reviews === 1 ? 5 : 6,
            criteria: { kind: "moon_curves", criteria: EFFECTIVE },
            leadMinutes: (args.reminder as { leadMinutes: number }).leadMinutes,
            permission: { state: "granted" },
            appClosedDelivery: { available: false, reason: "no_installed_scheduler" },
            subscriptionRevision: null,
            upcoming: [],
          }
        },
        planning_enable_reminders: () => {
          enables += 1
          if (enables === 1) refuse("conflict", "review")
          return subscription()
        },
      })
      renderTarget()
      await user.click(await screen.findByRole("button", { name: `${m.targets_enable_notifications()}…` }))
      const dialog = await screen.findByRole("dialog")
      await within(dialog).findByText(m.targets_permission_granted())
      await user.click(within(dialog).getByRole("button", { name: m.targets_enable_notifications() }))
      expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
      await waitFor(() => expect(reviews).toBe(2))
      await act(async () => {})
      await user.click(within(dialog).getByRole("button", { name: m.verb_retry() }))
      await waitFor(() => expect(enables).toBe(2))
      expect(lib.sent("planning_enable_reminders")[1]?.args).toMatchObject({ siteRevision: 3, settingsRevision: 6 })
    },
    TEST_MS,
  )

  it(
    "after a stale export digest the dialog stays, the export is reviewed again, and Export sends the new digest",
    async () => {
      const user = userEvent.setup()
      let reviews = 0
      let exports = 0
      const lib = host({
        targets_get: detail,
        planning_compute_windows: () => WINDOWS,
        planning_review_calendar_export: () => {
          reviews += 1
          return { snapshotDigest: reviews === 1 ? "digest-a" : "digest-b", suggestedFileName: "M31.ics", targetId: "t-m31", targetRevision: 1, designation: "M 31", site: SITE, timeZone: "Europe/Amsterdam", firstNight: NIGHT, lastNight: NIGHT, criteria: EFFECTIVE, windows: [WINDOW] }
        },
        planning_export_calendar: () => {
          exports += 1
          if (exports === 1) refuse("conflict", "review")
          return null
        },
      })
      renderTarget()
      await openExport(user)
      const dialog = await screen.findByRole("dialog")
      await within(dialog).findByText("M31.ics")
      await user.click(within(dialog).getByRole("button", { name: m.plan_export_calendar() }))
      expect(await within(dialog).findByText(m.action_failure_conflict())).toBeInTheDocument()
      await waitFor(() => expect(reviews).toBe(2))
      await act(async () => {})
      await user.click(within(dialog).getByRole("button", { name: m.verb_retry() }))
      await waitFor(() => expect(exports).toBe(2))
      expect(lib.sent("planning_export_calendar")[1]?.args.snapshotDigest).toBe("digest-b")
    },
    TEST_MS,
  )
})

describe("Target add-site overlay (ge420, F-19)", () => {
  it(
    "opens the add-site overlay from the reminders notice (no default site), staying on the Target",
    async () => {
      const user = userEvent.setup()
      const saved = { ...SITE, timeZone: "Europe/Amsterdam", createdAt: "2026-01-01T00:00:00Z", updatedAt: "2026-01-01T00:00:00Z" }
      host({ targets_get: detail, planning_list_sites: () => ({ sites: [saved], defaultSiteId: null, settingsRevision: 5 }) })
      const { history } = renderTarget()
      await user.click(await screen.findByRole("button", { name: `${m.targets_enable_notifications()}…` }))
      const dialog = await screen.findByRole("dialog")
      await user.click(await within(dialog).findByRole("button", { name: `${m.tonight_add_site()}…` }))
      expect(await screen.findByRole("dialog", { name: m.tonight_add_site() })).toBeInTheDocument()
      expect(history.location.pathname).toBe("/targets/t-m31")
    },
    TEST_MS,
  )
})

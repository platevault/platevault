// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/**
 * The mock library host the rendered census runs every production route
 * against (scripts/census.mjs). The dev server loads it into the page, so it
 * reuses the test fixtures: review-host for the Session, targets-host for the
 * Targets area and settings-host for Settings, plus the records the Library
 * and Projects tests seed. Every answer is fixed, so a run measures the same
 * records on every machine.
 */
import type { HomeDashboard_Serialize, LibrarySession_Serialize, NativePathWire, PlanningCalendar_Serialize, Project, ProjectInputs_Serialize, ProjectSummary, SessionAdmission_Serialize, Tonight_Serialize } from "@/api/ipc"
import { reviewHost, SESSION_ID } from "@/features/review/__fixtures__/review-host"
import { settingsHost } from "@/features/settings/__fixtures__/settings-host"
import { candidate, CRITERIA, DARKNESS, NIGHT, row, SITE, targetDetail, targetsPage, host as targetsHost } from "@/features/targets/__fixtures__/targets-host"

/** The detail pages the census measures, by the records this host serves. */
export const PROJECT_ID = "prj_cygnus"
export const TARGET_ID = "t-m31"
export { SESSION_ID }

const path = (display: string): NativePathWire => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })

const M31 = candidate(TARGET_ID, "M 31")

const session = {
  id: SESSION_ID,
  key: "capture-v1|type=light|night=2026-10-12@date-loc-noon|filter=Ha|exposure_s=300",
  groupingRevision: 4,
  decisionRevision: 7,
  assetIds: ["a1"],
  provisional: [],
  dateBasis: "date-loc-noon",
}
const LIBRARY_SESSION = {
  detail: {
    summary: { session, locationIds: ["loc-1"], assetCount: 6, captureCount: 6, availability: "available", lastObservedAt: null, provisional: false, successors: [] },
    assets: [],
    members: [],
    associations: [],
    lineage: [],
  },
  targetAssessments: [{ candidate: M31, state: "suggested", evidence: [{ kind: "alias", normalized: "m31", agrees: true }], provenance: { source: "user" } }],
} as unknown as LibrarySession_Serialize

const PROJECT: ProjectSummary = { id: PROJECT_ID, name: "Cygnus HOO", lifecycle: "open", revision: 4, subjects: ["NGC 7000"], rigCount: 1, goalCount: 0 }
const GROUP = "33333333-3333-3333-3333-333333333333"
const INPUTS: ProjectInputs_Serialize = {
  desired: {
    projectId: PROJECT_ID,
    revision: 4,
    lifecycle: "open",
    settings: { mode: "symlinks", keywords: null, profileId: null, parent: path("/p") },
    groups: [{ id: GROUP, rigId: "rig", name: "Rig · Framing 1", panel: false, origin: "framing", optics: { cameraId: null, focalLengthMm: null, reducer: null }, framing: null, position: 0 }],
    sessions: [{ sessionId: SESSION_ID, groupId: GROUP, placement: "framing", targetId: TARGET_ID, groupingRevision: 4, calibrationGeneration: 1, addedAt: "2026-10-01T00:00:00Z" }],
    captures: [],
  },
  keywords: { group: "GROUP", panel: "PANEL" },
  folders: [],
  pending: [],
  suggestions: [],
  panels: [],
  panelOffers: [],
}

const TONIGHT: Tonight_Serialize = {
  site: SITE,
  timeZone: "Europe/Amsterdam",
  night: "2026-10-29",
  criteria: CRITERIA,
  goals: [],
  nextGoodNight: { state: "no_gradable_goal" },
  windows: [
    {
      targetId: TARGET_ID,
      designation: "M 31",
      favourite: true,
      projects: [],
      window: {
        key: "t-m31/site-1/2026-10-29T19:00Z",
        startUtc: "2026-10-29T19:00:00Z",
        endUtc: "2026-10-29T23:00:00Z",
        startLocal: "2026-10-29T20:00:00+01:00",
        endLocal: "2026-10-30T00:00:00+01:00",
        timeZone: "Europe/Amsterdam",
        durationMinutes: 240,
        night: "2026-10-29",
        siteName: SITE.name,
        peakAltitudeDeg: 70,
      },
    },
  ],
  moon: null,
  darkness: null,
  method: "skymath",
  unavailableReason: null,
}
const DASHBOARD: HomeDashboard_Serialize = {
  topLine: { needsTarget: 0, notInAnyProject: 0, needsCalibration: 0 },
  actions: ["import", "new_project", "plan_tonight"],
  projects: [],
  newSessions: { needsTarget: [], notInProject: [], unreviewed: [], readyToAdd: [] },
  tonight: TONIGHT,
  targetStatus: [],
  runningWork: [],
}

const CALENDAR: PlanningCalendar_Serialize = {
  site: SITE,
  timeZone: "Europe/Amsterdam",
  criteria: CRITERIA,
  nights: [
    { night: NIGHT, moon: { illumination: 0.42, phase: "waxing_gibbous", riseUtc: "2026-10-29T13:05:00Z", setUtc: null }, darkness: DARKNESS, darkSeconds: 38_100, suitedGoals: [], moonRuledOutGoals: [] },
    { night: "2026-10-30", moon: { illumination: null, phase: "full", riseUtc: null, setUtc: null }, darkness: null, darkSeconds: 0, suitedGoals: [], moonRuledOutGoals: [] },
  ],
  method: "skymath",
  unavailableReason: null,
}

const WINDOWS = {
  basis: { targetId: TARGET_ID, targetRevision: 1, designation: "M 31", site: SITE, timeZone: "Europe/Amsterdam", criteria: CRITERIA, method: "skymath" },
  nights: [
    { night: NIGHT, windows: [TONIGHT.windows[0]!.window], noWindowReason: null },
    { night: "2026-10-30", windows: [], noWindowReason: "never_dark" },
  ],
  unavailableReason: null,
}

/** The Session's admission: Target and rig confirmed, so its page opens on review. */
const unresolved = { state: "unresolved" } as const
const ADMISSION = {
  intake: { sessionId: SESSION_ID, groupingRevision: 4, superseded: false, targetConfirmed: true, rigId: "rig-1", reviewFinished: false, unreviewedFrames: 6, changedFrames: 0 },
  calibration: { sessionId: SESSION_ID, generation: 0, matchingPending: false, dark: unresolved, flat: unresolved, bias: unresolved },
  health: { bias: "intact", dark: "intact", flat: "intact" },
  blockers: [{ blocker: "not_ready", readiness: "needs_review" }],
} as SessionAdmission_Serialize

const PREFERENCES = {
  preferences: { theme: { mode: "fixed", theme: "platevault-dark" }, systemThemes: { dark: "platevault-dark", light: "platevault-light" }, language: "en-GB", singleKeyShortcuts: true },
  fallbacks: [],
}

/** Answers this host gives itself, before the area fixtures. */
const ANSWERS: Record<string, (args: Record<string, unknown>) => unknown> = {
  library_preferences: () => PREFERENCES,
  "plugin:app|version": () => "0.0.0-census",
  library_native_menu_set_labels: () => null,
  home_dashboard: () => DASHBOARD,
  import_list: () => [],
  library_new_captures: () => ({ locations: [] }),
  library_list_sessions: () => [LIBRARY_SESSION.detail.summary],
  library_session_filter_counts: () => ({ needsTarget: 0, notInAnyProject: 0, needsCalibration: 0 }),
  library_session: () => LIBRARY_SESSION,
  project_list: () => [PROJECT],
  project_get: () => ({ id: PROJECT_ID, name: PROJECT.name, notes: null, lifecycle: "open", closedAt: null, revision: 4, createdAt: "2026-10-01T00:00:00Z", updatedAt: "2026-10-01T00:00:00Z", subjects: [], rigIds: [], goals: [] }) satisfies Project,
  project_rows: () => [{ ...PROJECT, work: null }],
  project_inputs: () => INPUTS,
  project_progress: () => ({ projectId: PROJECT_ID, revision: 4, goals: [], warnings: [] }),
  project_previous_items: () => [],
  archive_destinations: () => [],
  prepare_profiles: () => [],
  planning_target_rows: () => targetsPage([row(M31)]),
  targets_get: () => targetDetail(row(M31)),
  planning_tonight: () => TONIGHT,
  planning_compute_windows: () => WINDOWS,
  planning_calendar: () => CALENDAR,
  pix_session_intake: () => ADMISSION,
  rig_filters_get: () => null,
}

const review = reviewHost()
const settings = settingsHost()
const targets = targetsHost()

/** Commands no answer here or in a fixture covered; the census reports them per page. */
export const misses = new Set<string>()

export function handle(command: string, args?: unknown): unknown {
  const fields = (args ?? {}) as Record<string, unknown>
  if (command === "plugin:event|listen") return fields.handler ?? 1
  if (command === "plugin:event|unlisten") return null
  const own = ANSWERS[command]
  if (own) return own(fields)
  if (command.startsWith("pix_")) return review.handle(command, args)
  for (const handler of [settings.handler, targets.handler]) {
    const answer = handler(command, args)
    if (answer !== null && answer !== undefined) return answer
  }
  misses.add(command)
  return null
}

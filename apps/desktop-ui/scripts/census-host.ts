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
import type { CleanUpReview, DuplicateCandidate, Profile, HomeDashboard_Serialize, LibraryCommand, LibraryData, LibrarySession_Serialize, NativePathWire, PlanningCalendar_Serialize, PreferencesView, Project, ProjectInputs_Serialize, ProjectPlanCriteria, ProjectSummary, SessionAdmission_Serialize, SessionBrowseQuery, TrashedAsset_Serialize, WrapUpStatus, Tonight_Serialize, WindowSet_Serialize } from "@/api/ipc"
import { browseFrom } from "@/test/browse-host"
import { asset, reviewHost, SESSION_ID } from "@/features/review/__fixtures__/review-host"
import { catalog, refusal, settingsHost } from "@/features/settings/__fixtures__/settings-host"
import { candidate, DARKNESS, EFFECTIVE, NIGHT, row, SITE, targetDetail, targetsPage, host as targetsHost } from "@/features/targets/__fixtures__/targets-host"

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
const LIBRARY_SESSION: LibrarySession_Serialize = {
  detail: {
    summary: { session, locationIds: ["loc-1"], assetCount: 6, captureCount: 6, availability: "available", lastObservedAt: null, provisional: false, successors: [] },
    assets: [],
    members: [],
    associations: [],
    lineage: [],
  },
  targetAssessments: [{ candidate: M31, state: "suggested", evidence: [{ kind: "alias", normalized: "m31", agrees: true }], provenance: { source: "user" } }],
  currentTarget: null,
}

const PROFILE: Profile = { id: "prof-1", name: "PixInsight", kind: "wbpp", executable: path("/Applications/PixInsight.app"), args: ["{view}"], correctionRoute: "patched_copies", capabilityEvidence: {}, revision: 1, createdAt: "2026-10-01T00:00:00Z", updatedAt: "2026-10-01T00:00:00Z" }
const PROJECT: ProjectSummary = { id: PROJECT_ID, name: "Cygnus HOO", lifecycle: "open", revision: 4, subjects: ["NGC 7000"], rigCount: 1, goalCount: 0 }
const GROUP = "33333333-3333-3333-3333-333333333333"
const INPUTS: ProjectInputs_Serialize = {
  desired: {
    projectId: PROJECT_ID,
    revision: 4,
    lifecycle: "open",
    settings: { mode: "symlinks", keywords: null, profileId: null, parent: path("/p") },
    groups: [{ id: GROUP, rigId: "rig-1", name: "Rig · Framing 1", panel: false, origin: "framing", optics: { cameraId: null, telescopeId: null, focalLengthMm: null, reducerId: null }, framing: null, position: 0, subjectIds: [TARGET_ID] }],
    sessions: [{ sessionId: SESSION_ID, groupId: GROUP, placement: "framing", targetId: TARGET_ID, groupingRevision: 4, calibrationGeneration: 1, addedAt: "2026-10-01T00:00:00Z", site: { state: "unknown" as const } }],
    captures: [],
  },
  keywords: { group: "GROUP", panel: "PANEL" },
  folders: [],
  pending: [],
  suggestions: [],
  panels: [],
  panelOffers: [],
  heldFrames: [],
}

const TONIGHT: Tonight_Serialize = {
  site: SITE,
  timeZone: "Europe/Amsterdam",
  night: "2026-10-29",
  criteria: EFFECTIVE,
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
  moonLimits: [],
  darkness: null,
  method: "skymath",
  unavailableReason: null,
}
const DASHBOARD: HomeDashboard_Serialize = {
  topLine: { needsTarget: 0, needsReview: 0, notInAnyProject: 0, needsCalibration: 0, duplicates: 0 },
  projects: [],
  calibrationProcesses: [],
  newSessions: { needsTarget: [], needsReview: [], notInProject: [], unreviewed: [], readyToAdd: [] },
  tonight: TONIGHT,
  runningWork: [],
}

/** Home with one session waiting for a target: the census's populated Home ("/" measured with the one-pending variant). */
const ONE_PENDING: HomeDashboard_Serialize = {
  ...DASHBOARD,
  topLine: { ...DASHBOARD.topLine, needsTarget: 1 },
  newSessions: { ...DASHBOARD.newSessions, needsTarget: [{ session: LIBRARY_SESSION.detail.summary, actions: [] }] },
}

/** The Home data the census runner asked for in this page (census.mjs HOME_VARIANTS). */
const homeDashboard = () => ((globalThis as { __PV_CENSUS_HOME__?: string }).__PV_CENSUS_HOME__ === "one-pending" ? ONE_PENDING : DASHBOARD)

const CALENDAR: PlanningCalendar_Serialize = {
  site: SITE,
  timeZone: "Europe/Amsterdam",
  criteria: EFFECTIVE,
  nights: [
    { night: NIGHT, moon: { illumination: 0.42, phase: "waxing_gibbous", ageDays: 10.2, riseUtc: "2026-10-29T13:05:00Z", setUtc: null }, moonLimits: [], darkness: DARKNESS, darkSeconds: 38_100, suitedGoals: [], moonRuledOutGoals: [], plannedTargets: [] },
    { night: "2026-10-30", moon: { illumination: null, phase: "full", ageDays: 0, riseUtc: null, setUtc: null }, moonLimits: [], darkness: null, darkSeconds: 0, suitedGoals: [], moonRuledOutGoals: [], plannedTargets: [] },
  ],
  method: "skymath",
  unavailableReason: null,
}

const WINDOWS: WindowSet_Serialize = {
  basis: { targetId: TARGET_ID, targetRevision: 1, designation: "M 31", site: SITE, timeZone: "Europe/Amsterdam", criteria: EFFECTIVE, method: "skymath" },
  nights: [
    { night: NIGHT, windows: [TONIGHT.windows[0]!.window], noWindowReason: null, visible: true },
    { night: "2026-10-30", windows: [], noWindowReason: "never_dark", visible: true },
  ],
  moonLimits: [],
  unavailableReason: null,
}

/** The Session's admission: Target and rig confirmed, so its page opens on review. */
const unresolved = { state: "unresolved" } as const
const ADMISSION: SessionAdmission_Serialize = {
  intake: { sessionId: SESSION_ID, groupingRevision: 4, decisionRevision: 1, superseded: false, targetConfirmed: true, rigId: "rig-1", reviewFinished: false, unreviewedFrames: 6, changedFrames: 0 },
  calibration: { sessionId: SESSION_ID, generation: 0, matchingPending: false, dark: unresolved, flat: unresolved, bias: unresolved },
  health: { bias: "intact", dark: "intact", flat: "intact" },
  offline: [],
  blockers: [{ blocker: "not_ready", readiness: "needs_review" }],
}

const PREFERENCES: PreferencesView = {
  preferences: { theme: { mode: "fixed", theme: "platevault-dark" }, systemThemes: { dark: "platevault-dark", light: "platevault-light" }, language: "en-GB", singleKeyShortcuts: true, automaticUpdateChecks: true, releaseCandidates: false },
  fallbacks: [],
}

/** A generated client name as the host receives it on the wire: `rigFiltersGet` is `rig_filters_get`. */
type Wire<S extends string> = S extends `${infer H}${infer T}` ? `${H extends Lowercase<H> ? H : `_${Lowercase<H>}`}${Wire<T>}` : S

/** One answer per library command, typed by what its generated binding returns on success. */
type LibraryAnswers = { [C in LibraryCommand as Wire<C>]?: (args: Record<string, unknown>) => LibraryData<C> }

const RIGS = catalog().rigs

/** The Trashed frames of the census session, two to a page: the first page's cursor is the last frame it read. */
export const TRASHED_PAGE_SIZE = 2
const TRASHED_FRAMES: TrashedAsset_Serialize[] = [1, 2, 3].map((n) => ({
  asset: asset(n, "unreviewed"),
  sessionId: SESSION_ID,
  episode: { assetId: `asset-${n}`, storageOperationId: `op-clean-${n}`, sha256: `${n}`.padStart(64, "a"), trashedAt: "2026-10-14T10:00:00Z", putBackAt: null },
}))

/** One page of the Trashed frames after the cursor `after`, at most `limit`; `next` is the cursor of the page after it. */
function trashedAssets({ sessionId, after, limit }: Record<string, unknown>): LibraryData<"libraryTrashedAssets"> {
  const frames = sessionId === SESSION_ID ? TRASHED_FRAMES : []
  const start = typeof after === "string" ? frames.findIndex((f) => f.asset.id === after) + 1 : 0
  const size = Math.min(TRASHED_PAGE_SIZE, typeof limit === "number" && limit > 0 ? limit : TRASHED_PAGE_SIZE)
  const rows = frames.slice(start, start + size)
  return { rows, next: start + rows.length < frames.length ? (rows.at(-1)?.asset.id ?? null) : null }
}

/** Answers this host gives itself, before the area fixtures. */
const ANSWERS: LibraryAnswers = {
  library_preferences: () => PREFERENCES,
  library_update_status: () => ({ phase: "idle", version: null, body: null, error: null }),
  library_update_offer: () => ({ version: null, channel: "in-app" }),
  library_update_check_on_startup: () => null,
  home_dashboard: homeDashboard,
  // Every page mounts the Home calibration strip and the Matching and About pages read their status: none has records here.
  calibration_processes: () => [],
  plate_solve_status: () => ({ state: "idle" }),
  library_build_identity: () => ({ gitSha: "census", devBuild: false }),
  import_list: () => [],
  library_new_captures: () => ({ locations: [] }),
  library_list_sessions: () => [LIBRARY_SESSION.detail.summary],
  library_session_filter_counts: () => ({ needsTarget: 0, needsReview: 0, notInAnyProject: 0, needsCalibration: 0, duplicates: 0 }),
  library_session: () => LIBRARY_SESSION,
  // A Trashed session's frames, expanded in its row (LIB-AC-19): two pages, so More reads the second.
  library_trashed_assets: trashedAssets,
  // The Sessions page reads one browse call: answered from the list and counts above, as the tests' mock host does.
  library_sessions_browse: ({ query }) => browseFrom((command, args) => (ANSWERS as Record<string, ((a: Record<string, unknown>) => unknown) | undefined>)[command]?.((args ?? {}) as Record<string, unknown>), query as SessionBrowseQuery),
  // The session's Duplicates review (J38 S11): M-1 and M-2, each in both Captures locations.
  library_session_duplicates: () =>
    ["M-1", "M-2"].map((name) => ({
      sha256: `sha-${name}`,
      sizeBytes: 52_000_000,
      copies: ["loc-1", "loc-2"].map((locationId) => ({ sha256: `sha-${name}`, assetId: `${name}-${locationId}`, locationId, relativePath: path(`M 33/${name}.fits`), sizeBytes: 52_000_000, availability: "available" as const })),
    })) satisfies DuplicateCandidate[],
  project_list: () => [PROJECT],
  project_get: () => ({ id: PROJECT_ID, name: PROJECT.name, notes: null, lifecycle: "open", closedAt: null, revision: 4, createdAt: "2026-10-01T00:00:00Z", updatedAt: "2026-10-01T00:00:00Z", subjects: [], rigIds: [], goals: [], goalTemplateId: null, balanceBandPercent: 10, planCriteria: EFFECTIVE }) satisfies Project,
  project_rows: () => [{ ...PROJECT, work: null }],
  project_inputs: () => INPUTS,
  project_holding_session: () => [],
  project_plan_criteria: () => ({ projectId: PROJECT_ID, override: { minAltitudeDeg: null, darkness: null, moon: {}, minDurationMinutes: null }, revision: 0, effective: { ...EFFECTIVE, projectId: PROJECT_ID, overrideRevision: 0 } }) satisfies ProjectPlanCriteria,
  project_progress: () => ({ projectId: PROJECT_ID, revision: 4, goals: [], subjects: [], warnings: [], deadlines: [] }),
  // Wrap up… in the Project menu (D-W180): an open Project at its first step.
  project_wrap_up_status: () => ({ projectId: PROJECT_ID, lifecycle: "open", desiredRevision: 4, blocker: null, records: [], current: "clean_up", transitions: [] }) satisfies WrapUpStatus,
  // Its first step's review: one copy in the View, ticked.
  project_clean_up_review: () =>
    ({
      projectId: PROJECT_ID,
      desiredRevision: 4,
      generation: 1,
      digest: "c",
      locations: [{ folder: path("View"), support: { support: "supported" }, movable: 1, blocked: 0 }],
      entries: [{ path: path("/Astro/Projects/Cygnus HOO/View/L_001.fit"), kind: { kind: "placed", seq: 1, placement: { kind: "copy" } }, sizeBytes: 48_000_000, preselected: true, otherProjects: [], retainedOriginal: { evidence: "missing" }, evidence: { identity: null, sha256: null, linkTarget: null }, action: { action: "trash" } }],
    }) satisfies CleanUpReview,
  project_previous_items: () => [],
  archive_destinations: () => [],
  prepare_profiles: () => [PROFILE],
  prepare_profile_detect: () => [{ name: "Siril", kind: "siril", executable: path("/Applications/Siril.app") }],
  planning_target_rows: () => targetsPage([row(M31)]),
  planning_project_windows: () => ({
    projectId: PROJECT_ID,
    projectName: PROJECT.name,
    revision: 4,
    site: SITE,
    timeZone: "Europe/Amsterdam",
    unavailableReason: null,
    criteria: EFFECTIVE,
    moonLimits: [],
    planner: { projectId: PROJECT_ID, projectName: PROJECT.name, targetIds: [TARGET_ID], rigIds: [] },
    subjects: [],
  }),
  targets_get: () => targetDetail(row(M31)),
  planning_plan: () => ({ targets: [], revision: 3, updatedAt: null }),
  library_target_coverage: () => ({
    targetId: TARGET_ID,
    coveredLocationIds: ["loc-1"],
    provisional: false,
    lastVerifiedAt: null,
    contributions: [
      {
        sessionId: SESSION_ID,
        locationId: "loc-1",
        dateBasis: "date-loc-noon",
        channel: "Ha",
        capturedSeconds: 1800,
        usableSeconds: 0,
        unreviewedSeconds: 1800,
        unknownExposureCount: 0,
        driftedDecisions: 0,
        verificationPending: 0,
        duplicateCandidates: 0,
        conflictingDecisions: 0,
        conflictingCopies: 0,
        availability: "available",
        lastObservedAt: "2026-10-13T08:00:00Z",
        lastVerifiedAt: null,
      },
    ],
  }),
  planning_tonight: () => TONIGHT,
  planning_compute_windows: () => WINDOWS,
  planning_calendar: () => CALENDAR,
  pix_session_intake: () => ADMISSION,
  rig_filters_get: ({ equipmentId }) => {
    const rig = RIGS.find((r) => r.equipment.id === equipmentId)
    if (!rig) throw refusal("not_found", "none")
    return rig
  },
}

/** Answers for commands outside the library's generated client: the Tauri plugins and the native shell. */
const SHELL_ANSWERS: Record<string, () => unknown> = {
  "plugin:app|version": () => "0.0.0-census",
  library_native_menu_set_labels: () => null,
  library_reminder_open_take: () => null,
}

/** The rejection review-host gives a command it has no case for. */
const UNKNOWN = /^unknown command /

const review = reviewHost()
const settings = settingsHost()
const targets = targetsHost()

/** Commands no answer here or in a fixture covered; the census reports them per page. */
export const misses = new Set<string>()

export function handle(command: string, args?: unknown): unknown {
  const fields = (args ?? {}) as Record<string, unknown>
  if (command === "plugin:event|listen") return fields.handler ?? 1
  if (command === "plugin:event|unlisten") return null
  // The library window's boot-ready and the splash's replay request (spec 057) need no answer.
  if (command === "plugin:event|emit") return null
  const own = (ANSWERS as Record<string, ((args: Record<string, unknown>) => unknown) | undefined>)[command] ?? SHELL_ANSWERS[command]
  if (own) return own(fields)
  if (command.startsWith("pix_")) {
    // Record the miss before the page sees the rejection: a page may catch it and draw its usual rows.
    return Promise.resolve(review.handle(command, args)).catch((error: unknown) => {
      if (typeof error === "string" && UNKNOWN.test(error)) misses.add(command)
      throw error
    })
  }
  for (const handler of [settings.handler, targets.handler]) {
    const answer = handler(command, args)
    if (answer !== null && answer !== undefined) return answer
  }
  misses.add(command)
  return null
}

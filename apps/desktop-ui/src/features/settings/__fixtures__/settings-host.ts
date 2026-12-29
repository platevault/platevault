/**
 * The Settings area's library host for tests: a small stateful catalog
 * answering by command, so a save a test makes is what the next read (and a
 * remounted page) shows; every call is recorded with its arguments. `fail`
 * makes the next call of a command answer with the library's structured
 * refusal instead.
 */
import type { Camera, ErrorResponse, GoalTemplate, KeywordMatching, LibraryPlanCriteria, LocationFootprint, LocationState, LookupSettings, LookupSettingsRecord, RetiredResultsNotice, NamingTemplate, NativePathWire, ObservingSite, PlanCriteriaValues, Profile, ProjectFolderDefault, Reducer, RemapBlock, RemapReview_Serialize, Rig, RigFilter, RigFilterEditInput, RigFilterInput, RigFilterRemovalInput, RigVersion_Serialize, ScanOperation, SetupState, SymlinkCapability, TargetCandidate, Telescope, UndoToken, WorkflowSettingsRecord_Serialize } from "@/api/ipc"
import defaultKeywordMatching from "../keyword-matching-defaults.json"
import { type Band, BANDS } from "@/api/ipc"
import { filterKey, normalizeValues } from "./writer-model"


/** The bands the library derives from passbands, for the lines the fixtures use. */
const bandsOfPassbands = (passbands: readonly { centreNm: number }[]): Band[] => BANDS.filter((band) => passbands.some((p) => ({ Ha: 656.3, SII: 671.6, OIII: 500.7, L: 550, R: 645, G: 545, B: 450 })[band] === p.centreNm))

export function nativePath(display: string): NativePathWire {
  return { encoding: "unix-bytes", payload: Array.from(new TextEncoder().encode(display)), display }
}

export function location(id: string, name: string, role: LocationState["location"]["role"], over: Partial<LocationState["location"]> = {}): LocationState {
  return {
    location: {
      id,
      name,
      path: nativePath(`/Astro/${name}`),
      role,
      identity: { volume: { kind: "uuid", value: "vol-1" }, fileId: null } as never,
      decisionRevision: 1,
      availability: "available",
      freeBytes: null,
      usedBytes: null,
      lowSpace: null,
      lastObservedAt: null,
      lifecycle: "active",
      volumeKind: "local",
      ...over,
    },
    failure: null,
  }
}

export function scan(id: string, locationId: string, state: ScanOperation["state"] = "completed"): ScanOperation {
  return {
    id,
    locationId,
    state,
    progress: { discovered: 12, metadataRead: 10, unsupported: 1, unreadable: 0, completeDirectories: 3 } as ScanOperation["progress"],
    issues: [],
    completeScopes: [],
    incompleteScopes: [],
    startedAt: "2026-10-29T20:00:00Z",
    finishedAt: state === "running" ? null : "2026-10-29T20:05:00Z",
  }
}

/** The aliases the library seeds each built-in filter with (`BUILT_IN_FILTERS` in filter_alias.rs). */
const SEEDED_ALIASES: Record<Band, string[]> = {
  L: ["l", "lum", "luminance", "clear"],
  R: ["r", "red"],
  G: ["g", "green"],
  B: ["b", "blue"],
  Ha: ["ha", "h-alpha", "halpha", "h", "h-a", "hydrogen alpha"],
  SII: ["sii", "s2", "s-ii", "s"],
  OIII: ["oiii", "o3", "o-iii", "o"],
}

const RIG: Rig = {
  equipment: { id: "rig-1", name: "RedCat 51", camera: "ASI2600MM", telescope: "William Optics RedCat 51", focalLengthMm: 250, pixelSizeUm: 3.76, sensorWidthPx: 6248, sensorHeightPx: 4176, colorKind: "mono", decisionRevision: 4, state: "confirmed", provenance: { source: "user" } },
  filters: { equipmentId: "rig-1", revision: 2, filters: [{ id: "f-ha", name: "Ha", matchValues: ["Ha"], passbands: [{ centreNm: 656.3, fwhmNm: 7 }], bands: ["Ha"] }] },
  bands: ["Ha"],
  fieldOfView: null,
}

const CAMERA: Camera = { id: "cam-1", model: "ASI2600MM", alias: null, noDarks: false, noBias: false, revision: 3 }

// Settings › Equipment's telescope, reducer and rig-version reads (J15 P2): RedCat 51 and Esprit 100, no reducer, and RedCat 51's one version.
const TELESCOPES: Telescope[] = [
  { id: "tel-esprit", name: "Esprit 100", focalLengthMm: 550, revision: 1 },
  { id: "tel-redcat", name: "William Optics RedCat 51", focalLengthMm: 250, revision: 2 },
]
const REDUCERS: Reducer[] = []
const RIG_VERSIONS: Record<string, RigVersion_Serialize[]> = {
  "rig-1": [{ id: "ver-1", rigId: "rig-1", validFrom: "2026-09-01", optics: { cameraId: "cam-1", telescopeId: "tel-redcat", focalLengthMm: "250", reducerId: null }, rotator: "absent" }],
}

const SITE: ObservingSite = { id: "site-1", name: "Backyard", latitudeDeg: 52.1, longitudeDeg: 5.1, elevationM: 10, obstructionFloorDeg: 0, bortleClass: null, sqmOverride: null, effectiveSqm: 20, sqmSource: "assumed" as const, timeZone: "Europe/Amsterdam", revision: 2, createdAt: "2026-01-01T00:00:00Z", updatedAt: "2026-01-01T00:00:00Z" }

const CURVE = { distanceDeg: 120, widthDays: 7 }

export const WORKFLOW: WorkflowSettingsRecord_Serialize = {
  revision: 5,
  settings: {
    framing: { minOverlapPercent: 80, panelOverlapPercent: [5, 40], maxCentreOffsetArcmin: 5, maxRotationDeg: 2 },
    flats: { fineWithinDeg: 1, offeredWithinDeg: 5, windowNights: 1 },
    darkBias: { windowDays: 90, temperatureToleranceC: null, driftWarningC: null },
    keywords: { group: "GROUP", panel: "PANEL" },
    viewMode: "symlinks",
    calibration: { keepRawFrames: false, oldMasterAfterDays: 180 },
    storage: { lowSpacePercent: 10, defaultArchive: null },
    plateSolve: { auto: true },
    keywordMatching: defaultKeywordMatching as KeywordMatching,
  },
}

/** The library planning criteria: the Moon curves Settings › Matching edits (D-W175). */
export const LIBRARY_CRITERIA: LibraryPlanCriteria = {
  revision: 4,
  criteria: {
    minAltitudeDeg: 30,
    darkness: "astronomical",
    moon: { L: CURVE, R: CURVE, G: CURVE, B: CURVE, Ha: { distanceDeg: 60, widthDays: 5 }, SII: CURVE, OIII: CURVE },
    minDurationMinutes: 60,
  },
}

const NAMING: NamingTemplate[] = [
  { frameType: "light", template: "{target}/{filter}", defaultTemplate: "{target}/{filter}", overridden: false },
  { frameType: "flat", template: "flats/{filter}/{date}", defaultTemplate: "flats/{filter}/{date}", overridden: false },
]

/** The built-in sample each frame type previews against: a light has no filter, a flat has no target. */
const NAMING_SAMPLE: Record<string, Record<string, string>> = {
  light: { target: "M31", date: "2026-04-12" },
  flat: { filter: "Ha", date: "2026-04-13" },
}
const NAMING_TOKENS = ["target", "filter", "date", "frame_type", "camera", "exposure", "gain", "binning", "set_temp"]

/** What the library's engine does with a template, in miniature: a token with no value is left out and its folder drops. The refusal code is the engine's `template.<reason>` field. */
function renderNaming(frameType: string, template: string) {
  const token = [...template.matchAll(/\{([^}]*)\}/g)].map((t) => t[1] ?? "").find((t) => !NAMING_TOKENS.includes(t))
  if (token !== undefined) throw refusal("invalid_input", "none", null, "template.unknown_token")
  if (template.split("/").includes("..")) throw refusal("invalid_input", "none", null, "template.path_traversal")
  const sample = NAMING_SAMPLE[frameType] ?? {}
  const omitted: string[] = []
  const folders = template
    .split("/")
    .map((part) => part.replace(/\{([^}]*)\}/g, (_, t: string) => sample[t] ?? (omitted.push(t), "")))
    .filter((part) => part !== "")
  return { template, relativePath: folders.join("/"), fallbacks: [], omitted }
}

const TEMPLATES: GoalTemplate[] = [
  { id: "builtin:hoo", name: "HOO", builtin: true, revision: 1, goals: [{ kind: "integration", channel: "Ha", goalSeconds: 36_000 }], deadline: null, balanceBandPercent: 10 },
  { id: "tpl-1", name: "My LRGB", builtin: false, revision: 2, goals: [{ kind: "frame_count", channel: "L", goalFrames: 120 }], deadline: null, balanceBandPercent: 10 },
]

const PROFILE: Profile = { id: "prof-1", name: "PixInsight", kind: "wbpp", executable: nativePath("/Applications/PixInsight.app"), args: ["{view}"], correctionRoute: "patched_copies", capabilityEvidence: {}, revision: 1, createdAt: "2026-01-01T00:00:00Z", updatedAt: "2026-01-01T00:00:00Z" }

export interface Catalog {
  locations: LocationState[]
  scans: ScanOperation[]
  /** What `library_unread_scopes` answers, by location id. */
  unread: Record<string, NativePathWire[]>
  /** What `library_location_footprints` answers. */
  footprints: LocationFootprint[]
  /** What `library_retired_results_notices` answers; `library_dismiss_retired_results_notice` removes one. */
  retiredNotices: RetiredResultsNotice[]
  /** What `project_folder_default` answers. */
  projectFolderDefault: ProjectFolderDefault
  workflow: WorkflowSettingsRecord_Serialize
  libraryCriteria: LibraryPlanCriteria
  rigs: Rig[]
  /** The user's own aliases of built-in filters, by filter name; absent for none. */
  userAliases?: Record<string, string[]>
  /** FILTER values no configured filter claims; absent for none. */
  unmapped?: { value: string; sessionIds: string[] }[]
  cameras: Camera[]
  sites: ObservingSite[]
  defaultSiteId: string | null
  settingsRevision: number
  naming: NamingTemplate[]
  templates: GoalTemplate[]
  profiles: Profile[]
  /** What the next `library_pick_folder` / `library_pick_file` answers: a path, or `null` for Cancel. */
  picked: NativePathWire | null
  /** What the read-only Developer Mode status answers: null is unknown (not Windows or unreadable). */
  developerMode: boolean | null
  /** What the writing folder probe `library_check_symlinks` answers. */
  symlinks: SymlinkCapability
  /** What the next `library_review_remap` blocks; the reviews it made, by id. */
  remapBlocked: RemapBlock[]
  reviews: RemapReview_Serialize[]
  /** Where the library stands with first-run setup; `library_leave_setup` moves it forward only. */
  setup: SetupState
  /** The Target lookup settings; `library_resolve_target` answers `resolved` while they are online. */
  lookup: LookupSettingsRecord
  resolved: TargetCandidate | null
  /** A library refusal code `library_resolve_target` answers while online instead of `resolved` (`invalid_input` for an ambiguous name). */
  resolveRefusal: ErrorResponse["code"] | null
}

export function catalog(over: Partial<Catalog> = {}): Catalog {
  return {
    locations: [],
    scans: [],
    unread: {},
    footprints: [],
    retiredNotices: [],
    projectFolderDefault: { state: "not_set" },
    workflow: structuredClone(WORKFLOW),
    libraryCriteria: structuredClone(LIBRARY_CRITERIA),
    rigs: [structuredClone(RIG)],
    cameras: [CAMERA],
    sites: [SITE],
    defaultSiteId: SITE.id,
    settingsRevision: 5,
    naming: NAMING,
    templates: TEMPLATES,
    profiles: [PROFILE],
    picked: null,
    developerMode: null,
    symlinks: "developer_mode_off",
    remapBlocked: [],
    reviews: [],
    setup: "finished",
    lookup: { settings: { online: false, provider: "sesame" }, revision: 0 },
    resolved: null,
    resolveRefusal: null,
    ...over,
  }
}

/** The library's structured refusal, as the generated client receives it. */
export function refusal(code: ErrorResponse["code"], retry: ErrorResponse["retry"] = "retry", currentRevision: number | null = null, field: ErrorResponse["field"] = null): ErrorResponse {
  return { code, identity: null, scope: null, retry, currentRevision, successors: [], window: null, correction: null, field, drift: null, identityReason: null, masterRefusal: null, refused: [] }
}

/** An Undo token as the library answers an undoable write with one. */
function undoToken(entity: string, afterVersion: number): UndoToken {
  return { id: `00000000-0000-4000-8000-${String(afterVersion).padStart(12, "0")}`, store: "library", entity, afterVersion }
}

/**
 * The stateful host over `state`; a test installs `handler` with `mockIPC`.
 * `fold` plays a writer whose Unicode tables fold characters this runtime
 * keeps apart (see `writer-model.ts`).
 */
export function settingsHost(state: Catalog = catalog(), fold: ReadonlyMap<string, string> = new Map()) {
  const calls: { command: string; args: Record<string, unknown> }[] = []
  const failures = new Map<string, ErrorResponse>()
  let exitedElsewhere = false
  let next = 1
  // Filter record revisions by id; a listed filter never saved here is at 1.
  const filterRevisions = new Map<string, number>()
  const submissions = new Map<string, { command: string; request: string; result: unknown }>()
  // Records no rig selects any more. As in the library, taking a filter off
  // its last rig keeps its record; only `library_delete_filter` deletes it.
  const unlisted = new Map<string, RigFilter>()
  // As the library's writer (rules checked against Rust's in rig-filter-text.test.ts):
  // a value repeated in one filter keeps its first spelling.
  const writerValues = (values: readonly string[]) => normalizeValues(values, fold)
  const filterRecords = () => new Map([...unlisted, ...state.rigs.flatMap((r) => r.filters.filters).map((f) => [f.id, f] as const)])
  const handler = (command: string, args?: unknown): unknown => {
    const a = (args ?? {}) as Record<string, unknown>
    if (command === "plugin:event|listen") return a.handler
    if (command === "plugin:event|unlisten") return null
    calls.push({ command, args: a })
    const failure = failures.get(command)
    if (failure) {
      failures.delete(command)
      throw failure
    }
    // As in the library (PLAN-EQ-FR-06): a write sent with a submission id
    // that already committed answers its recorded result and writes nothing;
    // the id with another command or request is refused.
    const submissionId = a.submissionId as string | undefined
    if (submissionId === undefined) return answer(command, a)
    const { submissionId: _, ...request } = a
    const key = JSON.stringify(request)
    const recorded = submissions.get(submissionId)
    if (recorded !== undefined) {
      if (recorded.command !== command || recorded.request !== key) throw refusal("invalid_input", "none")
      return structuredClone(recorded.result)
    }
    const result = answer(command, a)
    submissions.set(submissionId, { command, request: key, result: structuredClone(result) })
    return result
  }
  const answer = (command: string, a: Record<string, unknown>): unknown => {
    switch (command) {
      case "library_issues":
        return { issues: [], dismissed: [], counts: { danger: 0, warning: 0, info: 0 }, pages: [], pageRows: [] }
      case "library_list_locations":
        return state.locations
      case "library_list_operations": {
        const listed = a.locationId ? state.scans.filter((s) => s.locationId === a.locationId) : state.scans
        return listed.slice(a.offset as number, (a.offset as number) + (a.limit as number))
      }
      case "library_unread_scopes":
        return state.unread[a.locationId as string] ?? []
      case "library_location_footprints":
        return state.footprints
      case "library_retired_results_notices":
        return state.retiredNotices
      case "library_dismiss_retired_results_notice":
        state.retiredNotices = state.retiredNotices.filter((n) => n.locationId !== a.locationId)
        return null
      case "library_data_location":
        return nativePath("/PlateVault/Data")
      case "library_open_developer_settings":
        return null
      case "library_developer_mode":
        return state.developerMode
      case "project_folder_default":
        return state.projectFolderDefault
      case "project_folder_link_report":
        return { volumeKind: "local", otherVolume: false, sameKindAsSources: true, symlink: "available", junction: true, hardLink: false, clones: false }
      case "library_check_symlinks":
        return state.symlinks
      case "library_pick_folder":
      case "library_pick_file":
        return state.picked
      case "library_review_remap": {
        const loc = state.locations.find((l) => l.location.id === a.locationId)
        if (!loc) throw refusal("not_found")
        const review = {
          id: `review-${next++}`,
          locationId: loc.location.id,
          expectedRevision: loc.location.decisionRevision,
          proposedRoot: a.proposedPath as NativePathWire,
          proposedIdentity: loc.location.identity,
          proposedVolumeKind: "local",
          items: [{ assetId: "asset-1" }],
          blocked: state.remapBlocked,
        } as RemapReview_Serialize
        state.reviews = [...state.reviews, review]
        return review
      }
      case "library_apply_remap": {
        const review = state.reviews.find((r) => r.id === a.reviewId)
        const loc = state.locations.find((l) => l.location.id === review?.locationId)
        if (!review || !loc) throw refusal("not_found")
        if (review.blocked.length > 0) throw refusal("no_byte_proof", "none")
        if (a.expectedRevision !== loc.location.decisionRevision) throw refusal("conflict", "review", loc.location.decisionRevision)
        const moved: LocationState = { ...loc, location: { ...loc.location, path: review.proposedRoot, decisionRevision: loc.location.decisionRevision + 1 } }
        state.locations = state.locations.map((l) => (l === loc ? moved : l))
        return moved.location
      }
      case "library_register_location": {
        const created = location(`loc-${next++}`, a.displayName as string, a.role as LocationState["location"]["role"], { path: a.path as NativePathWire })
        state.locations = [...state.locations, created]
        return created.location
      }
      case "library_reselect_location": {
        const old = state.locations.find((s) => s.location.id === a.locationId)
        if (!old) throw refusal("not_found")
        const reselected = { ...old.location, path: a.path as NativePathWire, availability: "available" as const, decisionRevision: old.location.decisionRevision + 1 }
        state.locations = state.locations.map((s) => (s === old ? { ...s, location: reselected, failure: null } : s))
        return reselected
      }
      case "library_start_scan":
      case "library_start_content_verify_scan": {
        const started = scan(`scan-${next++}`, a.locationId as string, "running")
        state.scans = [started, ...state.scans]
        return started
      }
      case "lookup_provider_get":
        return state.lookup
      case "lookup_provider_save":
        if (a.expectedRevision !== state.lookup.revision) throw refusal("conflict", "review", state.lookup.revision)
        state.lookup = { settings: a.settings as LookupSettings, revision: state.lookup.revision + 1 }
        return state.lookup
      case "library_resolve_target":
        if (!state.lookup.settings.online) throw refusal("provider_unavailable")
        if (state.resolveRefusal) throw refusal(state.resolveRefusal, "none")
        if (!state.resolved) throw refusal("not_found", "none")
        return state.resolved
      case "workflow_settings_get":
        return state.workflow
      case "archive_destinations":
        return state.locations
          .filter((l) => l.location.role === "captures" && l.location.lifecycle === "active")
          .map((l) => ({ location: l.location, isDefault: l.location.id === state.workflow.settings.storage.defaultArchive }))
      case "archive_default_set":
      case "archive_default_make":
        if (a.expectedRevision !== state.workflow.revision) throw refusal("conflict", "review", state.workflow.revision)
        state.workflow = { settings: { ...state.workflow.settings, storage: { ...state.workflow.settings.storage, defaultArchive: a.location as string | null } }, revision: state.workflow.revision + 1 }
        // The undoable write answers an Undo token instead of the record.
        return command === "archive_default_make" ? undoToken("workflow-settings", state.workflow.revision) : state.workflow
      case "planning_library_criteria":
        return state.libraryCriteria
      case "planning_save_library_criteria":
        if (a.expectedRevision !== state.libraryCriteria.revision) throw refusal("conflict", "review", state.libraryCriteria.revision)
        state.libraryCriteria = { criteria: a.criteria as PlanCriteriaValues, revision: state.libraryCriteria.revision + 1 }
        return state.libraryCriteria
      case "workflow_settings_save":
      case "workflow_settings_save_undoable":
        if (a.expectedRevision !== state.workflow.revision) throw refusal("conflict", "review", state.workflow.revision)
        state.workflow = { settings: a.settings as WorkflowSettingsRecord_Serialize["settings"], revision: state.workflow.revision + 1 }
        return command === "workflow_settings_save_undoable" ? undoToken("workflow-settings", state.workflow.revision) : state.workflow
      case "library_list_rig_filters":
        return state.rigs
      case "library_list_unlinked_rigs":
        // As in the library: a rig whose saved camera or telescope name no record has, by name, with its rig versions not consulted.
        return state.rigs.flatMap((r) => {
          const camera = r.equipment.camera && !state.cameras.some((c) => c.model === r.equipment.camera || c.alias === r.equipment.camera) ? r.equipment.camera : null
          const telescope = r.equipment.telescope && !TELESCOPES.some((t) => t.name === r.equipment.telescope) ? r.equipment.telescope : null
          return camera || telescope ? [{ rigId: r.equipment.id, name: r.equipment.name, camera, telescope }] : []
        })
      case "library_list_cameras":
        return state.cameras
      case "library_list_telescopes":
        return TELESCOPES
      case "library_list_reducers":
        return REDUCERS
      case "library_list_rig_versions":
        // As in the library: an unknown rig is not found; a rig saved here without optics has none.
        if (!state.rigs.some((r) => r.equipment.id === a.rigId)) throw refusal("not_found", "none")
        return RIG_VERSIONS[a.rigId as string] ?? []
      // Settings › Equipment's unknown FILTER values: none until a test answers its own.
      case "rig_unknown_filters":
      case "rig_hidden_filters":
        return []
      case "library_unmapped_filter_values":
        return state.unmapped ?? []
      case "library_list_built_in_filters":
        return BANDS.map((name) => ({ name, seededAliases: SEEDED_ALIASES[name], userAliases: state.userAliases?.[name] ?? [] }))
      case "library_add_built_in_alias": {
        const own = (state.userAliases ??= {})
        own[a.filter as string] = [...(own[a.filter as string] ?? []), (a.alias as string).trim()]
        return null
      }
      case "library_remove_built_in_alias": {
        const own = (state.userAliases ??= {})
        own[a.filter as string] = (own[a.filter as string] ?? []).filter((alias) => alias.toLowerCase() !== (a.alias as string).trim().toLowerCase())
        return null
      }
      case "library_reset_built_in_aliases":
        ;(state.userAliases ??= {})[a.filter as string] = []
        return null
      case "library_list_equipment":
        return state.rigs.map((r) => r.equipment)
      case "library_save_equipment": {
        const request = a.equipment as { id: string | null; name: string; cameraId: string | null; telescopeId: string | null; reducerId: string | null; focalLengthMm: number | null }
        // As in the library: parts are records named by id, an unknown one is refused, and the names, kind and sensor are derived from them.
        const camera = request.cameraId === null ? undefined : state.cameras.find((c) => c.id === request.cameraId)
        const telescope = request.telescopeId === null ? undefined : TELESCOPES.find((t) => t.id === request.telescopeId)
        if ((request.cameraId !== null && !camera) || (request.telescopeId !== null && !telescope) || (request.reducerId !== null && !REDUCERS.some((r) => r.id === request.reducerId))) throw refusal("not_found", "none")
        const input = {
          id: request.id,
          name: request.name,
          focalLengthMm: request.focalLengthMm,
          camera: camera?.model ?? null,
          telescope: telescope?.name ?? null,
          pixelSizeUm: camera?.pixelSizeUm ?? null,
          sensorWidthPx: camera?.sensorWidthPx ?? null,
          sensorHeightPx: camera?.sensorHeightPx ?? null,
          colorKind: camera?.colorKind ?? null,
        } as Rig["equipment"]
        const old = state.rigs.find((r) => r.equipment.id === input.id)
        // As in the library: an edit of a rig deleted since it was read is a conflict, never a create.
        if (!old && a.expectedRevision !== null) throw refusal("conflict", "review", 0)
        // As in the library: a create takes the id the dialog chose, so a retry of one that committed meets its own rig as a conflict.
        if (old && a.expectedRevision !== old.equipment.decisionRevision) throw refusal("conflict", "review", old.equipment.decisionRevision)
        const saved: Rig = old
          ? { ...old, equipment: { ...old.equipment, ...input, id: old.equipment.id, decisionRevision: old.equipment.decisionRevision + 1 } }
          : { ...structuredClone(RIG), equipment: { ...RIG.equipment, ...input, id: input.id ?? `rig-${next++}`, decisionRevision: 1 } }
        state.rigs = old ? state.rigs.map((r) => (r === old ? saved : r)) : [...state.rigs, saved]
        return saved.equipment
      }
      case "rig_filters_save": {
        const old = state.rigs.find((r) => r.equipment.id === a.equipmentId)
        if (!old) throw refusal("not_found")
        if (a.expectedRevision !== old.filters.revision) throw refusal("conflict", "review", old.filters.revision)
        // Record edits and the list commit together: every check runs before anything is written.
        const edits = (a.edits ?? []) as RigFilterEditInput[]
        const records = filterRecords()
        const revisions = new Map(filterRevisions)
        // As in the library: each removal is checked at the record revision the
        // caller read, so a rename saved since is a conflict and the rig keeps it.
        for (const removal of (a.removed ?? []) as RigFilterRemovalInput[]) {
          if ((a.filters as RigFilterInput[]).some((f) => f.id === removal.id)) throw refusal("invalid_input", "none")
          if (!records.has(removal.id)) throw refusal("conflict", "review", 0)
          const current = revisions.get(removal.id) ?? 1
          if (removal.revision !== current) throw refusal("conflict", "review", current)
        }
        // As in the library: every filter taken off the rig must be a named removal. A direct call
        // with no `removed` stands for a writer that read no records (the dialog always sends it).
        const removedIds = new Set(((a.removed ?? []) as RigFilterRemovalInput[]).map((removal) => removal.id))
        const kept = new Set((a.filters as RigFilterInput[]).map((f) => f.id))
        if (a.removed !== undefined && old.filters.filters.some((f) => !kept.has(f.id) && !removedIds.has(f.id))) throw refusal("conflict", "review", old.filters.revision)
        for (const edit of edits) {
          const record = records.get(edit.id)
          // A record deleted since it was read is a conflict at revision 0, as in the library.
          if (!record) throw refusal("conflict", "review", 0)
          const current = revisions.get(edit.id) ?? 1
          if (edit.revision !== current) throw refusal("conflict", "review", current)
          records.set(edit.id, { id: edit.id, name: edit.name ?? record.name, matchValues: writerValues(edit.matchValues ?? record.matchValues), passbands: edit.passbands ?? record.passbands, bands: edit.passbands ? bandsOfPassbands(edit.passbands) : record.bands })
          revisions.set(edit.id, current + 1)
        }
        // A listed filter keeps its record's fields; only a new one (no id) takes the input's. An id
        // whose record is gone is a conflict: the library never creates a record again under it.
        // A new filter's record takes its createId, as in the library: a
        // retry of a save that committed selects the record it created.
        const filters = (a.filters as RigFilterInput[]).map((f) => {
          if (f.id === null) {
            // A missing createId is refused too: the library's request has no default for it.
            if (f.createId === null || f.createId === undefined) throw refusal("invalid_input", "none")
            const { createId, ...fields } = f
                        return records.get(createId) ?? { ...fields, bands: bandsOfPassbands(fields.passbands), id: createId }
          }
          const record = records.get(f.id)
          if (!record) throw refusal("conflict", "review", 0)
          return record
        })
        const bandsOf = (list: RigFilter[]) => BANDS.filter((band) => list.some((f) => f.bands.includes(band)))
        const rigs = state.rigs.map((r) =>
          r === old
            ? { ...old, filters: { equipmentId: old.equipment.id, revision: old.filters.revision + 1, filters }, bands: bandsOf(filters) }
            : { ...r, filters: { ...r.filters, filters: r.filters.filters.map((f) => records.get(f.id) ?? f) } },
        )
        for (const rig of rigs) {
          const values = rig.filters.filters.flatMap((f) => f.matchValues.map((value) => filterKey(value, fold)))
          if (new Set(values).size !== values.length) throw refusal("invalid_input", "none")
        }
        filterRevisions.clear()
        for (const [id, revision] of revisions) filterRevisions.set(id, revision)
        state.rigs = rigs
        const selected = new Set(rigs.flatMap((r) => r.filters.filters.map((f) => f.id)))
        unlisted.clear()
        for (const [id, record] of records) if (!selected.has(id)) unlisted.set(id, record)
        return rigs.find((r) => r.equipment.id === old.equipment.id)
      }
      case "library_normalize_filter_values":
        return (a.values as string[][]).map(writerValues)
      case "library_list_filters":
        return [...filterRecords().values()].map((f) => ({ ...f, revision: filterRevisions.get(f.id) ?? 1 }))
      case "library_delete_filter": {
        const id = a.filterId as string
        const record = filterRecords().get(id)
        if (!record) throw refusal("not_found", "none")
        const current = filterRevisions.get(id) ?? 1
        if (a.expectedRevision !== current) throw refusal("conflict", "review", current)
        if (state.rigs.some((r) => r.filters.filters.some((f) => f.id === id))) throw refusal("invalid_input", "none")
        unlisted.delete(id)
        filterRevisions.delete(id)
        return null
      }
      case "library_save_filter": {
        const input = a.input as RigFilterInput & { id: string }
        if (a.expectedRevision === null && !filterRecords().has(input.id)) {
          // A new record: held by no rig until a list selects it.
          const created = { id: input.id, name: input.name, matchValues: writerValues(input.matchValues), passbands: input.passbands, bands: bandsOfPassbands(input.passbands) }
          unlisted.set(input.id, created)
          filterRevisions.set(input.id, 1)
          return { ...created, revision: 1 }
        }
        const current = filterRevisions.get(input.id) ?? 1
        if (a.expectedRevision !== current) throw refusal("conflict", "review", current)
        filterRevisions.set(input.id, current + 1)
        const saved = { id: input.id, name: input.name, matchValues: writerValues(input.matchValues), passbands: input.passbands, bands: bandsOfPassbands(input.passbands) }
        if (unlisted.has(input.id)) unlisted.set(input.id, saved)
        state.rigs = state.rigs.map((r) => ({ ...r, filters: { ...r.filters, filters: r.filters.filters.map((f) => (f.id === input.id ? saved : f)) } }))
        return { ...saved, revision: current + 1 }
      }
      case "library_delete_equipment":
        state.rigs = state.rigs.filter((r) => r.equipment.id !== a.equipmentId)
        return null
      case "library_save_camera": {
        const input = a.input as Omit<Camera, "revision">
        const expectedRevision = a.expectedRevision as number | null
        const old = state.cameras.find((camera) => camera.id === input.id)
        if (old && expectedRevision !== old.revision) throw refusal("conflict", "review", old.revision)
        if (!old && expectedRevision !== null) throw refusal("not_found", "none")
        if (state.cameras.some((camera) => camera.id !== input.id && camera.model.toLowerCase() === input.model.toLowerCase() && camera.alias === input.alias)) {
          throw refusal("invalid_input", "none")
        }
        const saved: Camera = { ...input, id: old?.id ?? input.id ?? `cam-${next++}`, revision: old ? old.revision + 1 : 1 }
        state.cameras = old ? state.cameras.map((camera) => (camera === old ? saved : camera)) : [...state.cameras, saved]
        return saved
      }
      case "library_delete_camera":
        state.cameras = state.cameras.filter((c) => c.id !== a.cameraId)
        return null
      case "planning_list_sites":
        return { sites: state.sites, defaultSiteId: state.defaultSiteId, settingsRevision: state.settingsRevision }
      case "planning_set_default_site":
        state.defaultSiteId = a.siteId as string | null
        state.settingsRevision += 1
        return { settings: { defaultSiteId: state.defaultSiteId, revision: state.settingsRevision }, needsReconfirmation: [] }
      case "naming_get":
        return state.naming
      case "naming_preview":
        return renderNaming(a.frameType as string, a.template as string)
      case "naming_save":
        return { frameType: a.frameType, template: a.template, defaultTemplate: "{target}", overridden: true }
      case "library_setup_state":
        return state.setup
      case "library_leave_setup": {
        // Another window's exit commits between this window's read and its write.
        if (exitedElsewhere && state.setup === "not_started") state.setup = "deferred"
        exitedElsewhere = false
        const firstExit = state.setup === "not_started"
        state.setup = a.exit === "finish" || state.setup === "finished" ? "finished" : "deferred"
        return { state: state.setup, firstExit }
      }
      case "goal_template_list":
        return state.templates
      case "prepare_profiles":
        return state.profiles
      case "prepare_profile_update": {
        const old = state.profiles.find((p) => p.id === a.profileId)
        if (!old || old.revision !== a.expectedRevision) throw refusal("conflict", "review", old?.revision)
        const saved: Profile = { ...old, ...(a.input as Partial<Profile>), revision: old.revision + 1 }
        state.profiles = state.profiles.map((p) => (p === old ? saved : p))
        return saved
      }
      case "prepare_profile_detect":
        return []
      case "pix_list_measurement_runs":
      case "calibration_list_adoptions":
      case "activity_list_operations":
      case "activity_running_operations":
        return []
      case "planning_reminder_lead_time":
        return { leadMinutes: 720, revision: 0 }
      case "planning_reminder_status":
        return { schedulerRunning: false, permission: { state: "not_determined" }, appClosedDelivery: { available: false, reason: "no_installed_scheduler" }, subscriptions: [], upcoming: [], deliveries: [] }
      default:
        return null
    }
  }
  return {
    handler,
    state,
    calls,
    /** The requests sent for `command`, without their submission ids (see `submissionIds`). */
    sent: (command: string) =>
      calls.filter((c) => c.command === command).map((c) => {
        const { submissionId: _, ...request } = c.args
        return request
      }),
    /** The submission id each `command` call carried, in order. */
    submissionIds: (command: string) => calls.filter((c) => c.command === command).map((c) => c.args.submissionId as string | undefined),
    /** The next `command` call is refused with `code`. */
    /** Another window leaves setup just before the next `library_leave_setup` write, after any read. */
    exitElsewhere: () => {
      exitedElsewhere = true
    },
    fail: (command: string, code: ErrorResponse["code"], retry: ErrorResponse["retry"] = "retry", field: ErrorResponse["field"] = null) => failures.set(command, refusal(code, retry, null, field)),
  }
}

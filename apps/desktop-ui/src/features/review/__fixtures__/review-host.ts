/**
 * Review's tests stand in for the library host behind the IPC boundary
 * (`mockIPC`): one session's frames in the wire shapes the generated client
 * declares, with the host's rules the workspace depends on. A mark names the
 * asset's decision revision and is refused with `conflict` when it is stale;
 * Finish review is refused while a frame is Unreviewed or at a stale grouping
 * revision. Measure frames starts a run that reads Running until the test
 * finishes it (`finishRun`) or the workspace cancels it. Test only.
 */
import type {
  Asset_Serialize,
  ConfirmedImport_Serialize,
  ErrorResponse,
  FramePreview_Serialize,
  FrameStars_Serialize,
  FrameZone,
  ImportedValue,
  ImportReview_Serialize,
  ImportRow_Serialize,
  LibraryErrorCode,
  MeasurementRun,
  NativePathWire,
  PreviewTile,
  Quality,
  ReviewFrame_Serialize,
  ReviewMark_Deserialize,
  RowResolution,
  SessionReviewList_Serialize,
  StarCutouts_Serialize,
  StarRecord,
  ThumbnailEntry_Serialize,
} from "@/api/ipc"
import { countsOf } from "../model"

export const SESSION_ID = "8f0c5e2a-3d1b-4c7e-9a6f-1b2c3d4e5f60"
export const FRAME_WIDTH = 1200
export const FRAME_HEIGHT = 900

const fingerprint = (n: number) => ({
  identity: { volume: { filesystem: "apfs", stableId: "vol-1", fileIdsStable: true, case: "insensitive" as const, normalization: "insensitive" as const }, fileId: `file-${n}` },
  sizeBytes: 18_662_400,
  modifiedNs: `17600000000000000${n}`,
  contentSha256: `${n}`.padStart(64, "a"),
})

export function asset(n: number, quality: Quality): Asset_Serialize {
  const name = `M42_Ha_300s_${String(n).padStart(4, "0")}.fits`
  const metadata = {
    raw: {},
    imageType: "LIGHT",
    filter: "Ha",
    object: "M 42",
    camera: "ASI2600MM",
    cameraId: null,
    telescope: null,
    exposureSeconds: 300,
    gain: 100,
    offset: 50,
    binningX: 1,
    binningY: 1,
    width: FRAME_WIDTH,
    height: FRAME_HEIGHT,
    readoutMode: null,
    setTemperatureC: -10,
    measuredTemperatureC: -10,
    dateObs: new Date(Date.UTC(2026, 9, 12, 21, n * 5)).toISOString().replace(".000Z", "Z"),
    dateLocal: null,
    siteLongitudeDeg: null,
    siteLatitudeDeg: null,
    raDeg: 83.82,
    decDeg: -5.39,
    wcsRaDeg: null,
    wcsDecDeg: null,
    skyRotationDeg: null,
    mechanicalRotationDeg: null,
    focalLengthMm: 530,
    pixelSizeUm: 3.76,
    // The first frame's gain came from its file name (keyword matching), not its header.
    pathSourced: n === 1 ? ["gain" as const] : [],
  }
  return {
    id: `asset-${n}`,
    locationId: "location-1",
    relativePath: { encoding: "unix-bytes", payload: [...new TextEncoder().encode(name)], display: name },
    fingerprint: fingerprint(n),
    observationRevision: 1,
    decisionRevision: 1,
    format: "fits",
    availability: "available",
    observed: metadata,
    effective: metadata,
    quality,
    qualityBasis: quality === "unreviewed" ? null : fingerprint(n),
    verificationPending: false,
    lastObservedAt: "2026-10-13T08:00:00Z",
    lastVerifiedAt: "2026-10-13T08:00:00Z",
  }
}

const LABEL: Record<Quality, ReviewFrame_Serialize["label"]> = { usable: "picked", unusable: "rejected", unreviewed: "unreviewed" }

function frame(a: Asset_Serialize, fwhm: number | null): ReviewFrame_Serialize {
  const name = a.relativePath.display
  return {
    asset: a,
    sessionId: SESSION_ID,
    display: { assetId: a.id, name, path: { encoding: "unix-bytes", payload: [], display: `/Volumes/Captures/2026-10-12/${name}` }, fallbacks: [] },
    label: LABEL[a.quality],
    quality: a.quality,
    otherCopies: [],
    // 3.76 um pixels at 530 mm.
    pixelScaleArcsec: 1.4633125877152495,
    state: {
      assetId: a.id,
      state: fwhm === null ? "not_measured" : "cached",
      reason: null,
      availability: a.availability,
      measurementId: fwhm === null ? null : `measurement-${a.id}`,
      measuredAt: fwhm === null ? null : "2026-10-13T08:10:00Z",
      verification: fwhm === null ? null : "current",
      basis: fwhm === null ? null : { fingerprint: a.fingerprint, plane: { kind: "mono" }, saturation: null },
      values:
        fwhm === null
          ? []
          : [{ metric: "fwhm_median", label: "FWHM", value: fwhm, units: "px", state: "measured", reason: null, source: { kind: "built_in", method: "psf", version: 1 } }],
      imported: [],
      earlier: [],
    },
  }
}

function tile(level: number, x: number, y: number, width: number, height: number, colour = false): PreviewTile {
  if (colour) {
    // Interleaved R, G, B; the first pixel carries the saturated code.
    const rgb = btoa("\u0060\u0040\u0020".repeat(width * height))
    return { ...tile(level, x, y, width, height), channels: 3, data: rgb, masks: btoa(`\u0005${"\u0000".repeat(width * height - 1)}`) }
  }
  const gray = btoa("\u0060".repeat(width * height))
  return {
    plane: 0,
    level,
    x,
    y,
    width,
    height,
    appliedStretch: { kind: "auto", black: 0, white: 65535, shadows: 0.02, midtones: 0.2, highlights: 1 },
    channels: 1,
    data: gray,
    masks: null,
  }
}

function refusal(code: LibraryErrorCode, retry: ErrorResponse["retry"], currentRevision: number | null = null): ErrorResponse {
  return { code, identity: null, scope: null, retry, currentRevision, successors: [], window: null, correction: null, field: null, drift: null, identityReason: null, masterRefusal: null, refused: [] }
}

/** A refusal the library sends, for a test's `refuse` map. */
export function refusalOf(code: LibraryErrorCode, retry: ErrorResponse["retry"] = "none", identity: string | null = null): ErrorResponse {
  return { ...refusal(code, retry), identity }
}

const wirePath = (display: string): NativePathWire => ({ encoding: "unix-bytes", payload: [...new TextEncoder().encode(display)], display })

/** The SubframeSelector CSV the picker answers. */
const IMPORT_CSV = "/Volumes/Captures/2026-10-12/M42_Ha_SubframeSelector.csv"

const cells = (fwhm: string, ecc: string) => [
  { position: 3, raw: fwhm, value: Number(fwhm), reason: null },
  { position: 4, raw: ecc, value: Number(ecc), reason: null },
  { position: 5, raw: "0.0123", value: 0.0123, reason: null },
]

/**
 * The reviewed proposal `pix_review_import` answers for a host of at least
 * four frames: row 1 matched by path (frame 1), row 2 by unique file name
 * (frame 2), row 3 ambiguous between frames 3 and 4, row 4 matches no frame.
 * FWHM and eccentricity map; PSFSignalWeight has no units or PlateVault
 * equivalent and Approved is a rejection decision, so neither imports.
 */
export function importReview(frames: readonly ReviewFrame_Serialize[]): ImportReview_Serialize {
  const basis = (f: ReviewFrame_Serialize) => ({ fingerprint: f.asset.fingerprint, sha256: f.asset.fingerprint.contentSha256 })
  const at = (n: number) => frames[n - 1]!
  const rows: ImportRow_Serialize[] = [
    { line: 8, index: 1, file: at(1).display.path.display, match: "matched_path", reason: null, candidates: [], assetId: at(1).asset.id, basis: basis(at(1)), values: cells("2.81", "0.42") },
    { line: 9, index: 2, file: `D:/capture/${at(2).display.name}`, match: "matched_name", reason: null, candidates: [], assetId: at(2).asset.id, basis: basis(at(2)), values: cells("2.92", "0.44") },
    { line: 10, index: 3, file: "D:/capture/M42_Ha_300s.fits", match: "ambiguous", reason: null, candidates: [at(3).asset.id, at(4).asset.id], assetId: null, basis: null, values: cells("3.05", "0.47") },
    { line: 11, index: 4, file: "D:/capture/M42_Ha_300s_9999.fits", match: "unmatched", reason: null, candidates: [], assetId: null, basis: null, values: cells("3.40", "0.51") },
  ]
  return {
    reviewId: "import-1",
    revision: 1,
    state: "reviewed",
    format: "subframe_selector_csv",
    source: { path: wirePath(IMPORT_CSV), sizeBytes: 2048, sha256: "c".repeat(64) },
    moduleVersion: "1.9.3",
    psfType: "Moffat4",
    preamble: [{ key: "Subframe scale", value: "1.46" }],
    layout: "columns30",
    scope: frames.map((f) => f.asset.id),
    columns: [
      { header: "Index", position: 1, class: "identity", units: null, unitsBasis: [], reason: null, warnings: [] },
      { header: "File", position: 2, class: "identity", units: null, unitsBasis: [], reason: null, warnings: [] },
      { header: "FWHM", position: 3, class: "mapped", units: "px", unitsBasis: [{ key: "Scale unit", value: "Pixel" }], reason: null, warnings: [] },
      { header: "Eccentricity", position: 4, class: "mapped", units: "dimensionless", unitsBasis: [], reason: null, warnings: [] },
      { header: "PSFSignalWeight", position: 5, class: "unavailable", units: null, unitsBasis: [], reason: "no_declared_units", warnings: [] },
      { header: "Approved", position: 6, class: "excluded", units: null, unitsBasis: [], reason: "decision_not_imported", warnings: [] },
    ],
    rows,
    reviewedAt: "2026-10-13T09:00:00Z",
    confirmedAt: null,
  }
}

export const STARS: StarRecord[] = [
  [40, 40],
  [60, 70],
  [90, 50],
  [600, 450],
  [620, 430],
  [580, 470],
].map(([x, y], index) => ({
  index,
  x: x!,
  y: y!,
  state: "fitted",
  reasons: [],
  warnings: [],
  peak: 1200,
  flux: 9000,
  localBackground: 410,
  boxRadius: 8,
  model: "elliptical_gaussian",
  fwhmMajorPx: 3.4,
  fwhmMinorPx: 3.0,
  fwhmPx: index < 3 ? 4.2 : 3.1,
  eccentricity: 0.4,
  positionAngleDeg: 30,
  hfrPx: 1.8,
}))

/** J22 P2's saturated star: its PSF fit failed, so it has no width, radius or model. */
export const SATURATED_STAR: StarRecord = {
  index: 6,
  x: 300,
  y: 200,
  state: "failed",
  reasons: ["saturated"],
  warnings: ["saturated"],
  peak: null,
  flux: null,
  localBackground: 410,
  boxRadius: 8,
  model: null,
  fwhmMajorPx: null,
  fwhmMinorPx: null,
  fwhmPx: null,
  eccentricity: null,
  positionAngleDeg: null,
  hfrPx: null,
}

/** A star's fit box as the library returns it: a failed star has the observed array only. */
function starCutouts(assetId: string, measurementId: string, star: StarRecord): StarCutouts_Serialize {
  const side = star.boxRadius * 2 + 1
  const observed = Array.from({ length: side * side }, (_, i) => 400 + 800 * Math.exp(-(((i % side) - star.boxRadius) ** 2 + (Math.floor(i / side) - star.boxRadius) ** 2) / 8))
  const fitted = star.state === "fitted" ? observed.map((v) => v * 0.98) : null
  return { assetId, measurementId, star: star.index, x: (star.x ?? 0) - star.boxRadius, y: (star.y ?? 0) - star.boxRadius, width: side, height: side, observed, fitted, residual: fitted ? observed.map((v, i) => v - fitted[i]!) : null }
}

export interface ReviewHost {
  frames: ReviewFrame_Serialize[]
  /** The stars `pix_frame_stars` answers for every measured frame; an unmeasured frame answers none. */
  stars: StarRecord[]
  /** While set, `pix_frame_stars` answers once it settles. */
  starsHold: Promise<void> | null
  groupingRevision: number
  /** Every command the workspace sent, with its arguments, in order. */
  calls: { command: string; args: Record<string, unknown> }[]
  /** While set, marks wait for it before they answer. */
  hold: Promise<void> | null
  /** Each `pix_session_review_list` takes the next of these and answers once it settles, as a slow catalog read would. */
  listHolds: Promise<void>[]
  /** While set, `pix_finish_review` answers once it settles. */
  finishHold: Promise<void> | null
  /** While set, `pix_open_session_review` answers once it settles, as a slow catalog write would. */
  openHold: Promise<void> | null
  /** While set, `pix_start_measurement` answers once it settles, as a slow catalog write would. */
  startHold: Promise<void> | null
  /** Each mark answers this many ms later, after a timer, as a catalog write over IPC does. */
  markDelayMs: number
  /** Unmeasured frames the host leaves out of a started run's queue (as when one was added after the run began). */
  unqueued: string[]
  /** Commands that answer with a refusal instead. */
  refuse: Partial<Record<string, ErrorResponse>>
  /** The measurement run `pix_start_measurement` began, as its status reads. */
  run: MeasurementRun | null
  /** Measures every queued frame (FWHM 3.0 px) and completes the run. */
  finishRun: () => void
  /** What `library_pick_file` answers: the chosen file, or null when the user cancels the picker. */
  picked: NativePathWire | null
  /** While true, every frame is an RGGB mosaic and tiles come back as colour tiles on the half-size colour grid. */
  colour: boolean
  /** The proposal `pix_review_import` stores and answers, built from the scope it is asked about unless a test sets it. */
  importReview: ImportReview_Serialize | null
  /** While set, `pix_review_import` answers once it settles, as a slow read of the export would. */
  importHold: Promise<void> | null
  /** Answers one IPC call; the test hands it to `mockIPC`. */
  handle: (command: string, payload?: unknown) => unknown
}

/** The commands review sends, by name. */
export function commandsSent(host: ReviewHost, command: string) {
  return host.calls.filter((c) => c.command === command)
}

/**
 * The stand-in host with `count` Unreviewed frames (the first
 * `marked` already Picked); FWHM is measured on every frame but the last.
 */
/** The SHA-256 `pix_open_frame` reports for a frame: its bytes as read now, not the catalog's record. */
const openedSha256 = (assetId: string) => `${assetId}`.padStart(64, "b")

export function reviewHost({ count = 6, marked = 0 }: { count?: number; marked?: number } = {}): ReviewHost {
  const host: ReviewHost = {
    frames: Array.from({ length: count }, (_, i) => frame(asset(i + 1, i < marked ? "usable" : "unreviewed"), i === count - 1 ? null : 2.8 + i / 10)),
    groupingRevision: 4,
    stars: STARS,
    starsHold: null,
    calls: [],
    hold: null,
    listHolds: [],
    finishHold: null,
    openHold: null,
    startHold: null,
    markDelayMs: 0,
    unqueued: [],
    refuse: {},
    run: null,
    finishRun: () => {
      const run = host.run!
      host.frames = host.frames.map((f) => (queued.includes(f.asset.id) ? { ...f, state: frame(f.asset, 3.0).state } : f))
      host.run = { ...run, revision: run.revision + 1, state: "completed", counters: { ...run.counters, measured: run.counters.remaining, remaining: 0 }, finishedAt: "2026-10-13T08:20:00Z" }
    },
    handle: (command, payload) =>
      command === "pix_session_review_list" && host.listHolds.length > 0
        ? host.listHolds.shift()!.then(() => answer(command, payload))
        : command === "pix_open_session_review" && host.openHold
          ? host.openHold.then(() => answer(command, payload))
          : answer(command, payload),
    picked: wirePath(IMPORT_CSV),
    colour: false,
    importReview: null,
    importHold: null,
  }
  let queued: string[] = []
  function answer(command: string, payload: unknown): unknown {
    const args = (payload ?? {}) as Record<string, unknown>
    host.calls.push({ command, args })
    const refused = host.refuse[command]
    if (refused) return Promise.reject(refused)
    switch (command) {
      case "pix_open_session_review":
        return null
      case "pix_session_review_list": {
        const counts = countsOf(host.frames)
        const list: SessionReviewList_Serialize = { sessionId: SESSION_ID, groupingRevision: host.groupingRevision, filter: "all", counts, frames: structuredClone(host.frames) }
        // A token preset names every frame by its template and place; the path stays the file's (PIX-FR-16).
        const names = args.names as { kind: "file_name" } | { kind: "tokens"; template: string } | null | undefined
        if (names?.kind === "tokens") list.frames.forEach((f) => (f.display = { ...f.display, name: names.template }))
        // The host reads a frame Pending while the Running run holds it and it has no record yet.
        if (host.run?.state === "running") for (const f of list.frames) if (queued.includes(f.asset.id) && (f.state.state === "not_measured" || f.state.state === "verifying")) f.state.state = "pending"
        return list
      }
      case "pix_session_review_mark": {
        const { mark } = args as { mark: ReviewMark_Deserialize }
        // A held host answers once the test lets it go, as a slow catalog write would.
        const answered = host.markDelayMs > 0 ? new Promise<void>((resolve) => setTimeout(resolve, host.markDelayMs)) : Promise.resolve()
        return Promise.all([host.hold, answered]).then(() => {
          const at = host.frames.findIndex((f) => f.asset.id === mark.asset.assetId)
          const current = host.frames[at]
          if (!current) return Promise.reject(refusal("not_found", "none"))
          if (current.asset.decisionRevision !== mark.asset.decisionRevision) return Promise.reject(refusal("conflict", "review", current.asset.decisionRevision))
          const next = { ...current.asset, quality: mark.quality, decisionRevision: current.asset.decisionRevision + 1 }
          host.frames[at] = { ...current, asset: next, label: LABEL[mark.quality], quality: mark.quality }
          return { asset: structuredClone(next) }
        })
      }
      case "pix_finish_review": {
        const { expectedGroupingRevision } = args as { expectedGroupingRevision: number }
        if (expectedGroupingRevision !== host.groupingRevision) return Promise.reject(refusal("conflict", "review", host.groupingRevision))
        if (host.frames.some((f) => f.label === "unreviewed")) return Promise.reject(refusal("invalid_input", "none"))
        return Promise.resolve(host.finishHold).then(() => host.groupingRevision)
      }
      case "pix_start_measurement": {
        const { assets } = args as { assets: string[] }
        // The host skips a frame with a valid record, a failure included (platevault-core start_measurement);
        // a frame awaiting its rehash (Verifying) has none and is queued.
        const waiting = (id: string) => ["not_measured", "verifying"].includes(host.frames.find((f) => f.asset.id === id)?.state.state ?? "")
        const fresh = assets.filter((id) => waiting(id) && !host.unqueued.includes(id))
        const joined = host.run?.state === "running" ? host.run : null
        queued = joined ? [...queued, ...fresh.filter((id) => !queued.includes(id))] : fresh
        const added = { requested: fresh.length, alreadyCached: assets.length - fresh.length, measured: 0, failed: 0, unavailable: 0, remaining: fresh.length }
        // A start while a run is Running joins it (platevault-core join): same operation, its counters extended.
        const started = joined
          ? {
              ...joined,
              revision: joined.revision + 1,
              counters: {
                ...joined.counters,
                requested: joined.counters.requested + added.requested,
                alreadyCached: joined.counters.alreadyCached + added.alreadyCached,
                remaining: joined.counters.remaining + added.remaining,
              },
            }
          : ({ operationId: "run-1", revision: 1, state: "running", method: { name: "psf", version: 1 }, counters: added, issues: [], startedAt: "2026-10-13T08:15:00Z", finishedAt: null } satisfies MeasurementRun)
        return Promise.resolve(host.startHold).then(() => {
          host.run = started
          return structuredClone(started)
        })
      }
      case "pix_list_measurement_runs":
        return host.run ? [structuredClone(host.run)] : []
      case "pix_measurement_status":
        return structuredClone(host.run)
      case "pix_prioritize_measurement": {
        // The host moves the named frames of a Running run to the front of its queue (platevault-core prioritize).
        const { assets } = args as { assets: string[] }
        queued = [...assets.filter((id) => queued.includes(id)), ...queued.filter((id) => !assets.includes(id))]
        host.run = { ...host.run!, revision: host.run!.revision + 1 }
        return structuredClone(host.run)
      }
      case "pix_cancel_measurement": {
        host.run = { ...host.run!, revision: host.run!.revision + 1, state: "canceled", finishedAt: "2026-10-13T08:16:00Z" }
        return structuredClone(host.run)
      }
      case "pix_thumbnails": {
        const { assets } = args as { assets: string[] }
        return assets.map((assetId): ThumbnailEntry_Serialize => {
          const f = host.frames.find((x) => x.asset.id === assetId)!
          if (f.asset.availability !== "available") return { assetId, state: "unavailable", reason: f.asset.availability }
          return { assetId, state: "ready", thumbnail: { assetId, sha256: f.asset.fingerprint.contentSha256!, fingerprint: f.asset.fingerprint, image: tile(3, 0, 0, 4, 3, host.colour), decodedAt: "2026-10-13T08:00:00Z" } }
        })
      }
      case "pix_open_frame": {
        const { assetId } = args as { assetId: string }
        const preview: FramePreview_Serialize = {
          assetId,
          sha256: openedSha256(assetId),
          fingerprint: fingerprint(1),
          container: "fits",
          width: FRAME_WIDTH,
          height: FRAME_HEIGHT,
          sampleFormat: "uint16",
          scaling: { zero: 32768, scale: 1 },
          blank: null,
          saturation: { level: 65535, source: "type_maximum" },
          planes: [{ index: 0, basis: host.colour ? { kind: "cfa_mosaic", pattern: "RGGB", xOffset: null, yOffset: null, rowOrder: null, source: "bayerpat_keyword" } : { kind: "mono" }, masks: { nan: 3, posInf: 0, negInf: 0, blank: 5, saturated: 12 }, statistics: { valid: 1079980, min: 0, max: 60000, median: 1500, mad: 200, histogram: [900,5000,40000,200000,500000,300000,30000,4000,900,80,20,5] } }],
          matchesRecord: true,
        }
        return preview
      }
      case "pix_preview_tile": {
        const { level, x, y, width, height } = args as { level: number; x: number; y: number; width: number; height: number }
        return tile(level, x, y, width, height, host.colour)
      }
      case "pix_frame_stars": {
        const { assetId } = args as { assetId: string }
        const state = host.frames.find((f) => f.asset.id === assetId)!.state
        const measured = state.state === "cached"
        const stars: FrameStars_Serialize = { assetId, state, measurementId: measured ? `measurement-${assetId}` : null, stars: measured ? structuredClone(host.stars) : [] }
        return Promise.resolve(host.starsHold).then(() => stars)
      }
      case "pix_frame_tiles": {
        // The corner grid's zone summaries; this host keeps none, so every zone reads no stars.
        const { assetId, zones } = args as { assetId: string; zones: FrameZone[] }
        const tiles = zones.map((zone) => ({ zone, stars: [], fittedCount: 0, fwhmPx: null, eccentricity: null, hfrPx: null, background: null, angleDeg: null }))
        return Promise.resolve({ assetId, measurementId: null, tiles })
      }
      case "pix_star_cutouts": {
        const { assetId, measurementId, star, sha256 } = args as { assetId: string; measurementId: string; star: number; sha256: string }
        const record = host.stars.find((s) => s.index === star)
        if (!record || measurementId !== `measurement-${assetId}`) return Promise.reject(refusal("not_found", "none"))
        // As the library does: the cutouts are read only for the bytes the open frame reported.
        if (sha256 !== openedSha256(assetId)) return Promise.reject(refusal("conflict", "none"))
        return starCutouts(assetId, measurementId, record)
      }
      case "library_pick_file":
        return structuredClone(host.picked)
      case "pix_review_import": {
        const { scope } = args as { scope: string[] }
        return Promise.resolve(host.importHold).then(() => {
          host.importReview ??= importReview(host.frames.filter((f) => scope.includes(f.asset.id)))
          return structuredClone(host.importReview)
        })
      }
      case "pix_import_review":
        return host.importReview ? structuredClone(host.importReview) : Promise.reject(refusal("not_found", "none"))
      case "pix_confirm_import": {
        const { reviewId, resolutions } = args as { reviewId: string; resolutions: RowResolution[] }
        const reviewed = host.importReview
        if (!reviewed || reviewed.reviewId !== reviewId) return Promise.reject(refusal("not_found", "none"))
        if (reviewed.state === "confirmed") return Promise.reject(refusal("conflict", "review", reviewed.revision))
        const rows = reviewed.rows.map((row): ImportRow_Serialize => {
          const chosen = resolutions.find((r) => r.index === row.index)
          if (!chosen) return row
          if (row.match !== "ambiguous" || !row.candidates.includes(chosen.assetId)) throw refusal("invalid_input", "none")
          const f = host.frames.find((x) => x.asset.id === chosen.assetId)!
          return { ...row, match: "resolved", assetId: chosen.assetId, basis: { fingerprint: f.asset.fingerprint, sha256: f.asset.fingerprint.contentSha256 } }
        })
        const mapped = reviewed.columns.filter((c) => c.class === "mapped")
        // As the library: a row whose basis has no digest, or whose hashed bytes differ from the recorded digest, is held.
        const held = (row: ImportRow_Serialize) => row.basis !== null && (row.basis.sha256 === null || (row.basis.fingerprint.contentSha256 !== null && row.basis.fingerprint.contentSha256 !== row.basis.sha256))
        const attaches = (row: ImportRow_Serialize) => row.assetId !== null && !held(row)
        const values = rows.flatMap((row) =>
          !attaches(row)
            ? []
            : mapped.map((column): ImportedValue => {
                const cell = row.values.find((c) => c.position === column.position)!
                return {
                  importId: reviewId,
                  assetId: row.assetId!,
                  column: column.header,
                  position: column.position,
                  label: `${column.header} (imported)`,
                  value: cell.value,
                  raw: cell.raw,
                  reason: cell.reason,
                  units: column.units,
                  unitsBasis: column.unitsBasis,
                  warnings: column.warnings,
                  source: { kind: "imported", format: reviewed.format, moduleVersion: reviewed.moduleVersion, psfType: reviewed.psfType },
                  match: row.match,
                  verification: "unverified",
                  drift: "matches",
                  importedAt: "2026-10-13T09:01:00Z",
                }
              }),
        )
        host.importReview = { ...reviewed, rows, state: "confirmed", revision: reviewed.revision + 1, confirmedAt: "2026-10-13T09:01:00Z" }
        host.frames = host.frames.map((f) => ({ ...f, state: { ...f.state, imported: values.filter((v) => v.assetId === f.asset.id) } }))
        const confirmed: ConfirmedImport_Serialize = {
          review: structuredClone(host.importReview),
          attached: rows.filter(attaches),
          unattached: rows.filter((r) => !attaches(r)),
          values,
        }
        return confirmed
      }
      default:
        return Promise.reject(`unknown command ${command}`)
    }
  }
  return host
}

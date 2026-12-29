/**
 * Review's library reads and writes (spec 067, LIB-FR-20), all through the
 * IPC boundary (`@/api`): the session's review list, thumbnails, the frame
 * preview's tiles and recorded stars, P/X/U marks and Finish review.
 *
 * - The list is read once with filter All in capture order; the workspace
 *   filters and sorts it, so the three views share one order and a selection
 *   the filter hides can still be marked from its last read.
 * - Thumbnails come from the catalog; a frame still decoding reads `pending`,
 *   so the read repeats while any is pending (PIX-FR-12).
 * - Tiles are bound to the bytes' SHA-256, so they never go stale; a frame
 *   is reopened when its observation changes.
 * - A mark names the asset revision and fingerprint of the latest read; the
 *   library refuses a stale one with `conflict`. Each mark's answer goes
 *   into the list at once, and the list and Sessions' totals are re-read
 *   after it, since quality is library-wide.
 */
import { useQueries, useQuery, useQueryClient } from "@tanstack/react-query"
import { useEffect, useMemo, useState } from "react"
import { isConflict } from "@/components/app/run-result"
import { type ActionResult, type Asset_Serialize, type ConfirmedImport_Serialize, data, type ExpectedAsset_Deserialize, type FramePreview_Serialize, type FrameZone, library, libraryReads, type MeasurementRun, type NameTemplate, type Quality, type ReviewFrame_Serialize, type RowResolution, type SessionReviewList_Serialize, type ThumbnailEntry_Serialize } from "@/api/ipc"
import { libraryKey, libraryQuery } from "@/api/query"
import { afterUndo } from "@/components/app/reversible"
import type { PlateImage, Stretch, ViewWindow } from "@/components/domain/plate"
import { bucketOf, countsOf, labelAfterMark } from "./model"
import { nameTemplate } from "./name-presets"
import { useReviewPrefs } from "./prefs"
import { colourGrid, colourRect, cornerRegions, detailBlocks, type DisplayTile, displayTile, levelExtent, overviewLevel, regionStatsOf, type TileRect, tiledImage, wireStretch } from "./pixels"

/** How often a list with pending thumbnails asks again. */
const THUMBNAIL_POLL_MS = 1500

/**
 * How often a running measurement's status is read again.
 * shortcut: polls the durable status instead of following `pix_measurement_progress`;
 * follow the event when the status line needs finer progress than this.
 */
const MEASURE_POLL_MS = 500

/**
 * The session's measurement from Review (PIX-FR-01): `start` queues the
 * frames with no valid record, `priority` first; `cancel` stops it. Opening
 * Review starts nothing, so `run` is null until `start`, unless a run that
 * holds this session's frames is still going: it is read back from the host
 * when Review opens again, so its progress and Cancel return. A run of other
 * frames is left alone, so Measure frames stays offered and joins it. While the run reads
 * Running its status is read again, and every new revision re-reads the list,
 * so values appear as they are computed.
 */
export function useMeasurement(sessionId: string) {
  const client = useQueryClient()
  // Both ids belong to the session they were found for; another session starts with neither.
  const [startedFor, setStarted] = useState<{ sessionId: string; operationId: string } | null>(null)
  const started = startedFor?.sessionId === sessionId ? startedFor.operationId : null
  // The library runs one measurement at a time and a run names no session: the Running newest run is this session's
  // only while the host reads one of its frames Pending, which it does only for a frame that run's queue holds and has
  // not settled. A frame awaiting its rehash reads Verifying, never Pending, so it claims no run (PIX-AC-10).
  // Both reads must come from this visit: the cache keeps the list across visits, and a Pending row from an earlier
  // run would claim whatever run is going now.
  // shortcut: a joined run whose frames here have all settled is not recovered; store the operation id per session if
  // Review must show the rest of that run's progress.
  const review = useSessionReview(sessionId)
  const live = useQuery({ ...libraryQuery("pixListMeasurementRuns", 0, 1), enabled: started === null, refetchOnMount: "always" })
  const fresh = (q: { isFetchedAfterMount: boolean; status: string }) => q.isFetchedAfterMount && q.status === "success"
  const newest = fresh(live) ? live.data?.[0] : undefined
  const holdsOurs = fresh(review) && (review.data?.frames.some((f) => f.state.state === "pending") ?? false)
  const foundId = newest?.state === "running" && holdsOurs ? newest.operationId : null
  // Once a run is found to hold this session's frames, keep it for the visit: Cancel settles those frames, and the
  // run's id and terminal result must outlive the Pending rows that proved membership.
  const [recoveredFor, setRecovered] = useState<{ sessionId: string; operationId: string } | null>(null)
  const recovered = recoveredFor?.sessionId === sessionId ? recoveredFor.operationId : null
  useEffect(() => {
    if (foundId !== null && recovered === null) setRecovered({ sessionId, operationId: foundId })
  }, [foundId, recovered, sessionId])
  const operationId = started ?? recovered ?? foundId
  const status = useQuery({
    ...libraryQuery("pixMeasurementStatus", operationId ?? ""),
    enabled: operationId !== null,
    refetchInterval: (query) => (query.state.data?.state === "running" ? MEASURE_POLL_MS : false),
  })
  const run: MeasurementRun | null = operationId !== null ? (status.data ?? null) : null
  const revision = run?.revision ?? null
  useEffect(() => {
    if (revision !== null) void client.invalidateQueries({ queryKey: libraryKey("pixSessionReviewList", sessionId) })
  }, [client, sessionId, revision])
  return {
    run,
    async start(assets: readonly string[], priority: readonly string[]): Promise<ActionResult<MeasurementRun>> {
      const result = await library.pixStartMeasurement([...assets], [...priority])
      if (result.ok) {
        client.setQueryData(libraryKey("pixMeasurementStatus", result.data.operationId), result.data)
        setStarted({ sessionId, operationId: result.data.operationId })
      }
      return result
    },
    /** Moves frames of the running run to the front of its queue; the run's counters and results stay. */
    async prioritize(assets: readonly string[]): Promise<ActionResult<MeasurementRun>> {
      const result = await library.pixPrioritizeMeasurement(operationId ?? "", [...assets])
      if (result.ok) client.setQueryData(libraryKey("pixMeasurementStatus", result.data.operationId), result.data)
      return result
    },
    async cancel(): Promise<ActionResult<MeasurementRun>> {
      const result = await library.pixCancelMeasurement(operationId ?? "")
      if (result.ok) client.setQueryData(libraryKey("pixMeasurementStatus", result.data.operationId), result.data)
      return result
    },
  }
}

export function sessionReviewQuery(sessionId: string, names: NameTemplate = nameTemplate("file")) {
  return libraryQuery("pixSessionReviewList", sessionId, "all", null, names)
}

/**
 * The list, with names read by the remembered Name preset; read again while frames await their rehash.
 * Review opening on the session is an observation of its frames (PIX-AC-10): sent once per visit, never by a
 * listing or a poll. The list is read only once the open has committed, and only a read after it is shown, so a
 * list cached from an earlier visit, or read before a refused open, never presents its values (PIX-FR-01).
 */
export function useSessionReview(sessionId: string) {
  const { namePreset } = useReviewPrefs()
  const client = useQueryClient()
  // Shared by the visit's observers, which mount together; each new visit opens again, a cached open never counts.
  // Its key is outside the library's, so no library-wide invalidation sends a second open in one visit. A list read
  // still in flight is canceled first, and the list waits for the open, so every list read shown began after it.
  const open = useQuery({
    queryKey: ["reviewOpen", sessionId] as const,
    queryFn: async () => {
      await client.cancelQueries({ queryKey: libraryKey("pixSessionReviewList", sessionId) })
      return data(library.pixOpenSessionReview(sessionId))
    },
    staleTime: Infinity,
    gcTime: 0,
    retry: false,
    refetchOnMount: "always",
  })
  const opened = open.isSuccess && !open.isFetching
  const list = useQuery({
    ...sessionReviewQuery(sessionId, nameTemplate(namePreset)),
    enabled: opened,
    // A listing writes nothing, so this poll only reads; a rehash that cannot finish (a locked or offline file) stays Verifying.
    refetchInterval: (query) => (query.state.data?.frames.some((f) => f.state.state === "verifying") ? VERIFY_POLL_MS : false),
  })
  useEffect(() => {
    // Only a read after this visit's open is shown: the open makes any earlier list stale.
    if (opened) void client.invalidateQueries({ queryKey: libraryKey("pixSessionReviewList", sessionId) })
  }, [client, opened, open.dataUpdatedAt, sessionId])
  const committed = opened && list.isSuccess && list.dataUpdatedAt >= open.dataUpdatedAt
  const error = open.error ?? (committed ? null : list.error)
  return {
    data: committed ? list.data : undefined,
    error,
    isPending: !committed && error === null,
    status: committed ? ("success" as const) : error ? ("error" as const) : ("pending" as const),
    isFetchedAfterMount: committed && list.isFetchedAfterMount,
    refetch: () => (open.isError ? open.refetch() : list.refetch()),
  }
}

const VERIFY_POLL_MS = 2000

/**
 * One thumbnail state per frame under the view's display stretch; read only while a thumbnail view shows.
 * Strong deepens each frame's own Auto result, so it reads Auto first, then each ready frame under its own
 * Strong; a frame shows its Auto thumbnail until its Strong one lands. No measurement starts.
 */
export function useThumbnails(assetIds: readonly string[], stretch: Stretch, enabled: boolean) {
  const strong = stretch === "strong"
  const refetchInterval = (query: { state: { data: ThumbnailEntry_Serialize[] | undefined } }) => (query.state.data?.some((entry) => entry.state === "pending") ? THUMBNAIL_POLL_MS : false)
  const base = useQuery({
    ...libraryQuery("pixThumbnails", [...assetIds], wireStretch(strong ? "auto" : stretch, null)),
    enabled: enabled && assetIds.length > 0,
    refetchInterval,
  })
  const autoReady = strong ? (base.data ?? []).filter((entry): entry is Extract<ThumbnailEntry_Serialize, { state: "ready" }> => entry.state === "ready") : []
  const perFrame = useQueries({
    queries: autoReady.map((entry) => ({
      ...libraryQuery("pixThumbnails", [entry.assetId], wireStretch("strong", entry.thumbnail.image.appliedStretch)),
      enabled,
      refetchInterval,
    })),
  })
  const stamp = perFrame.map((q) => q.dataUpdatedAt).join(",")
  const data = useMemo(() => {
    if (!strong || !base.data) return base.data
    const strongBy = new Map<string, ThumbnailEntry_Serialize>()
    for (const q of perFrame) for (const entry of q.data ?? []) strongBy.set(entry.assetId, entry)
    return base.data.map((entry) => strongBy.get(entry.assetId) ?? entry)
  }, [strong, base.data, stamp])
  return { data }
}

function expected(asset: Asset_Serialize): ExpectedAsset_Deserialize {
  return { assetId: asset.id, decisionRevision: asset.decisionRevision, fingerprint: asset.fingerprint }
}

/** The list with one frame's marked asset in place: its label, its quality and the counts follow it. */
function withMarked(list: SessionReviewList_Serialize, asset: Asset_Serialize): SessionReviewList_Serialize {
  const frames = list.frames.map((f) => (f.asset.id === asset.id ? { ...f, asset, label: labelAfterMark(asset.quality), quality: asset.quality } : f))
  return { ...list, frames, counts: countsOf(frames) }
}

/** One written mark, for its Undo: the frame went from `was` to `set` and the library answered at `revision`. */
export interface Restore {
  assetId: string
  was: Quality
  revision: number
}

/** One mark queue per session, shared by every Name preset's list. */
const queues = new Map<string, Promise<unknown>>()

/** What a mark did: how many frames it marked before it finished or was refused. */
export interface MarkOutcome {
  marked: number
  /** Every mark that was written: the quality the frame held when its write ran, and the revision the library answered. */
  written: Restore[]
  /** The frame the library refused, when it refused one. */
  failed?: ReviewFrame_Serialize
  /** On a refusal: the frames the library holds marked, read again after the refusal. */
  saved?: number
  result: ActionResult<number>
}

/**
 * Marks and Finish review for one session; each resolves the library's
 * result unchanged. Marks run one at a time, in the order they were made,
 * and each names the frame as the list holds it then. A mark's answer goes
 * into the list before the next one runs, so a quick second key on a frame
 * names the revision the first mark recorded.
 */
export function useReviewWrites(sessionId: string) {
  // The queue and the lists are the session's, not one Name preset's: a preset switch must not start a second queue or read a stale list.
  const client = useQueryClient()
  return useMemo(() => {
    const listsKey = libraryKey("pixSessionReviewList", sessionId)
    const lists = () => client.getQueriesData<SessionReviewList_Serialize>({ queryKey: listsKey })
    const refresh = () =>
      Promise.all([
        client.invalidateQueries({ queryKey: libraryKey("pixSessionReviewList", sessionId) }),
        client.invalidateQueries({ queryKey: libraryKey("librarySession", sessionId) }),
        // The step header's "N frames unreviewed" reads the session's intake.
        client.invalidateQueries({ queryKey: libraryKey("pixSessionIntake", sessionId) }),
        client.invalidateQueries({ queryKey: libraryKey("libraryListSessions") }),
        client.invalidateQueries({ queryKey: libraryKey("librarySessionsBrowse") }),
        client.invalidateQueries({ queryKey: libraryKey("homeDashboard") }),
        // A mark moves a Project's "Review N new frames" on the Projects list as on Home.
        client.invalidateQueries({ queryKey: libraryKey("projectRows") }),
      ])
    // Marks are keyed by the frame's asset id; the newest revision across every cached preset's list wins.
    const held = (frame: ReviewFrame_Serialize) =>
      lists()
        .flatMap(([, list]) => list?.frames.filter((f) => f.asset.id === frame.asset.id) ?? [])
        .sort((a, b) => b.asset.decisionRevision - a.asset.decisionRevision)[0]
    const latest = (frame: ReviewFrame_Serialize) => held(frame)?.asset ?? frame.asset
    const stillUnreviewed = (frame: ReviewFrame_Serialize) => {
      const h = held(frame)
      return h !== undefined && bucketOf(h) === "unreviewed"
    }
    async function markNow(frames: readonly ReviewFrame_Serialize[], quality: Quality, onlyUnreviewed: boolean): Promise<MarkOutcome> {
      let marked = 0
      const written: Restore[] = []
      for (const frame of frames) {
        // Read when this frame's turn comes: a frame marked since the caller chose its list keeps its mark.
        if (onlyUnreviewed && !stillUnreviewed(frame)) continue
        const before = latest(frame)
        const result = await library.pixSessionReviewMark(sessionId, { asset: expected(before), quality })
        if (!result.ok) {
          // A refusal (often a stale revision) waits for the re-read, so the next mark names what the library holds now.
          await refresh()
          const list = lists().find(([, l]) => l)?.[1]
          return { marked, written, failed: frame, saved: list?.frames.filter((f) => f.label !== "unreviewed").length, result }
        }
        // A re-read still in flight began before this mark: drop it, so it cannot put back the revision this mark replaced.
        await client.cancelQueries({ queryKey: listsKey })
        client.setQueriesData<SessionReviewList_Serialize>({ queryKey: listsKey }, (list) => (list ? withMarked(list, result.data.asset) : list))
        marked += 1
        written.push({ assetId: frame.asset.id, was: before.quality, revision: result.data.asset.decisionRevision })
      }
      void refresh()
      return { marked, written, result: { ok: true, data: marked } }
    }
    /**
     * Puts each frame back to the quality it had before a mark (Undo, 063 FR-029). A frame another write has touched since
     * (its revision is no longer the one the mark returned) keeps that change. A refused write skips its frame and the rest
     * still go back; a lost write stops and re-reads the list first (afterUndo).
     */
    async function restoreNow(changes: readonly Restore[]): Promise<ActionResult<number>> {
      let restored = 0
      let refused: ActionResult<number> | undefined
      for (const { assetId, was, revision } of changes) {
        const current = held({ asset: { id: assetId } } as ReviewFrame_Serialize)
        if (!current || current.asset.decisionRevision !== revision) continue
        const result = await library.pixSessionReviewMark(sessionId, { asset: expected(current.asset), quality: was })
        if (!result.ok) {
          // A lost reply may have committed: stop and re-read, never replay it. A refusal is this frame's alone; the others still go back.
          if (result.failure.source === "ipc") return afterUndo(result, refresh)
          refused ??= result
          continue
        }
        await client.cancelQueries({ queryKey: listsKey })
        client.setQueriesData<SessionReviewList_Serialize>({ queryKey: listsKey }, (list) => (list ? withMarked(list, result.data.asset) : list))
        restored += 1
      }
      if (refused) return afterUndo(refused, refresh)
      void refresh()
      return { ok: true, data: restored }
    }
    return {
      /** The frames of a mark back to their prior quality, queued behind earlier marks. */
      restore(changes: readonly Restore[]): Promise<ActionResult<number>> {
        const run = (queues.get(sessionId) ?? Promise.resolve()).then(() => restoreNow(changes))
        queues.set(sessionId, run.catch(() => undefined))
        return run
      },
      /**
       * One mark per frame, in order; stops at the first refusal. With `onlyUnreviewed`, a frame the list no longer holds
       * Unreviewed when its turn comes is left alone, and `marked` counts the frames actually marked.
       */
      mark(frames: readonly ReviewFrame_Serialize[], quality: Quality, onlyUnreviewed = false): Promise<MarkOutcome> {
        const run = (queues.get(sessionId) ?? Promise.resolve()).then(() => markNow(frames, quality, onlyUnreviewed))
        queues.set(sessionId, run.catch(() => undefined))
        return run
      },
      /** Finishes at the grouping revision the cached list holds when the call goes out, after any list read still under way answers; `shown` is the one the caller's render held. */
      async finish(shown: number): Promise<ActionResult<number>> {
        await queues.get(sessionId)
        // A read that began before a mark may be the one that carries the revision the mark moved: a retry must not send the old one.
        if (client.isFetching({ queryKey: listsKey }) > 0) await client.refetchQueries({ queryKey: listsKey }, { cancelRefetch: false })
        const groupingRevision = Math.max(shown, ...lists().flatMap(([, list]) => (list ? [list.groupingRevision] : [])))
        const result = await library.pixFinishReview(sessionId, groupingRevision)
        // A conflict means the list or grouping moved: re-read both before the action settles, so a retry names the new revision.
        if (result.ok || isConflict(result)) await refresh()
        return result
      },
      /** Confirms a reviewed import once; the list re-reads so imported values show beside the built-in ones. */
      async confirmImport(reviewId: string, resolutions: RowResolution[]): Promise<ActionResult<ConfirmedImport_Serialize>> {
        await queues.get(sessionId)
        const result = await library.pixConfirmImport(reviewId, resolutions)
        if (result.ok) await client.invalidateQueries({ queryKey: libraryKey("pixSessionReviewList", sessionId) })
        return result
      },
    }
  }, [client, sessionId])
}

/**
 * The frame's recorded stars: for the corner inspector's overlays, the Stars overlay and the frame inspector's star details.
 * Keyed by the frame's current record too, so a measurement that finishes, or replaces the record, reads the new stars.
 */
export function useFrameStars(frame: ReviewFrame_Serialize | null, enabled: boolean) {
  const assetId = frame?.asset.id ?? ""
  return useQuery({
    queryKey: [...libraryKey("pixFrameStars", assetId), frame?.state.state ?? null, frame?.state.measurementId ?? null, frame?.state.measuredAt ?? null],
    queryFn: () => data(libraryReads.pixFrameStars(assetId)),
    enabled: enabled && frame !== null,
  })
}

/**
 * The summaries of `zones` of the frame's recorded stars, computed by the library (`pix_frame_tiles`): the corner inspector's medians and overlays.
 * Keyed by the frame's current record too, so a new measurement reads new summaries. Null while loading or when `enabled` is off.
 */
export function useFrameZones(frame: ReviewFrame_Serialize | null, zones: readonly FrameZone[], enabled: boolean) {
  const assetId = frame?.asset.id ?? ""
  const query = useQuery({
    queryKey: [...libraryKey("pixFrameTiles", assetId), frame?.state.state ?? null, frame?.state.measurementId ?? null, frame?.state.measuredAt ?? null, zones],
    queryFn: () => data(libraryReads.pixFrameTiles(assetId, [...zones])),
    enabled: enabled && frame !== null && zones.length > 0,
  })
  return query.data?.tiles ?? null
}

/** The same summaries as the region stats CornerGrid draws. */
export function useFrameTiles(frame: ReviewFrame_Serialize | null, zones: readonly FrameZone[], enabled: boolean) {
  const summaries = useFrameZones(frame, zones, enabled)
  return useMemo(() => summaries?.map(regionStatsOf) ?? null, [summaries])
}

/** One star's observed, fitted and residual arrays, read for the record and the frame bytes it measured (PIX-FR-05). */
export function useStarCutouts(request: { assetId: string; measurementId: string; star: number; sha256: string } | null) {
  return useQuery({
    ...libraryQuery("pixStarCutouts", request?.assetId ?? "", request?.measurementId ?? "", request?.star ?? 0, request?.sha256 ?? ""),
    enabled: request !== null,
  })
}

function tileQuery(assetId: string, sha256: string, level: number, rect: TileRect, stretch: ReturnType<typeof wireStretch>) {
  return { ...libraryQuery("pixPreviewTile", assetId, sha256, 0, level, rect.x, rect.y, rect.width, rect.height, stretch), staleTime: Number.POSITIVE_INFINITY, select: displayTile }
}

export interface FramePixels {
  /** Null until the frame is open and its overview tile has loaded. */
  image: PlateImage | null
  loading: boolean
  /** Why the frame shows no pixels: its open or overview read failed. */
  error: unknown
  /** The opened frame, for its plane evidence; null until the open read answers. */
  preview: FramePreview_Serialize | null
  /** The level-0 detail tiles the zoom or the corner inspector asked for: `image` falls back to the overview where one is missing. */
  detail: DetailTiles
  /** Reads again whichever of the open and overview reads failed. */
  retry: () => void
}

interface DetailTiles {
  total: number
  loaded: number
  failed: number
  /** Reads the failed tiles again. */
  onRetry: () => void
}

/** The frame opened for its pixels; its `sha256` names the bytes read now, which the catalog may not record. */
export function useOpenFrame(asset: Asset_Serialize | null) {
  const assetId = asset?.id ?? ""
  return useQuery({
    queryKey: [...libraryKey("pixOpenFrame", assetId), asset?.observationRevision ?? 0, asset?.fingerprint.contentSha256 ?? null],
    queryFn: () => data(libraryReads.pixOpenFrame(assetId)),
    enabled: asset !== null,
    staleTime: Number.POSITIVE_INFINITY,
  })
}

/**
 * The frame's pixels as a PlateImage: the whole-frame overview, plus level-0
 * detail where `window` (a zoomed plate) or the corner inspector needs it.
 */
export function useFramePixels(asset: Asset_Serialize | null, stretch: Stretch, detail: { window: ViewWindow | null; corners: boolean }): FramePixels {
  const assetId = asset?.id ?? ""
  const open = useOpenFrame(asset)
  const preview = open.data ?? null
  const sha256 = preview?.sha256 ?? ""
  // A CFA frame with a recorded pattern is drawn in colour; its tiles are on the half-size colour grid, so every request is in that grid's coordinates.
  const grid = preview ? colourGrid(preview) : null
  const gridSize = grid ?? preview
  const level = gridSize ? overviewLevel(gridSize.width, gridSize.height) : 0
  const whole: TileRect = gridSize ? { x: 0, y: 0, width: levelExtent(gridSize.width, level), height: levelExtent(gridSize.height, level) } : { x: 0, y: 0, width: 1, height: 1 }
  // Strong deepens the frame's Auto result, so Auto's overview is read first whenever Strong shows.
  const auto = useQuery({ ...tileQuery(assetId, sha256, level, whole, { kind: "auto" }), enabled: preview !== null && stretch === "strong" })
  const applied = auto.data?.applied ?? null
  const wire = wireStretch(stretch, applied)
  const overview = useQuery({ ...tileQuery(assetId, sha256, level, whole, wire), enabled: preview !== null && (stretch !== "strong" || applied !== null) })
  const sourceRects = preview ? [...(detail.window && detail.window.scale <= 1 ? detailBlocks(preview, detail.window) : []), ...(detail.corners ? cornerRegions(preview) : [])] : []
  const rects = grid ? sourceRects.map((r) => colourRect(r, grid)).filter((r): r is TileRect => r !== null) : sourceRects
  const details = useQueries({ queries: rects.map((rect) => ({ ...tileQuery(assetId, sha256, 0, rect, wire), enabled: overview.data !== undefined })) })
  const loaded = details.map((q) => q.data).filter((t): t is DisplayTile => t !== undefined)
  // The loaded tiles are named by their rectangles: a tile's pixels never change for one SHA-256 and stretch.
  const loadedKey = loaded.map((t) => `${t.x},${t.y},${t.width},${t.height}`).join(";")
  const overviewTile = overview.data
  const image = useMemo(
    () => (preview && overviewTile ? tiledImage(preview.width, preview.height, [overviewTile, ...loaded]) : null),
    [preview, overviewTile, loadedKey],
  )
  const failed = open.error ?? auto.error ?? overview.error ?? null
  const failedTiles = details.filter((q) => q.isError)
  const detailTiles: DetailTiles = {
    total: rects.length,
    loaded: loaded.length,
    failed: failedTiles.length,
    onRetry: () => {
      for (const q of failedTiles) void q.refetch()
    },
  }
  const retry = () => {
    for (const q of [open, auto, overview]) if (q.isError) void q.refetch()
  }
  return { image, loading: asset !== null && failed === null && image === null, error: failed, preview, detail: detailTiles, retry }
}

/**
 * One frame on a stage pane (PIX-FR-03): its plate at the shared zoom, pan
 * and stretch, or the corner inspector's nine 1:1 tiles. The pixels come
 * from the library's display tiles (queries.ts); the corner overlays and the
 * Stars overlay from the frame's recorded stars. A frame with no readable
 * copy, or whose decode the library refused, says why instead.
 *
 * The Stars overlay (PIX-FR-05, J22 S6) draws every recorded star on one
 * canvas layer over the plate, so a frame with thousands of stars adds one
 * element. A press on a ring picks that star and does not reach the plate's
 * own click-to-zoom; anywhere else the plate pans and zooms as before. The
 * frame inspector names the stars and steps through them by keyboard.
 */
import { useEffect, useMemo, useRef, useState } from "react"
import { failureOf, type ReviewFrame_Serialize } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { ActionError, UnknownValue } from "@/components/app/feedback"
import { readFailureMessage } from "@/components/app/run-result"
import { type CornerOverlay, cornerZones } from "@/components/domain/corner-grid"
import { CornerField } from "@/components/domain/corner-field"
import { PlateEvidence, PlateStack } from "@/components/domain/plate-evidence"
import { Plate, type PlateLayer, type PlateView, type ViewWindow } from "@/components/domain/plate"
import { availabilityWord } from "./columns"
import { integerSamples, planeBasisWord, planeHistogram } from "./plate-evidence"
import { useFramePixels, useFrameStars, useFrameZones } from "./queries"
import { regionStatsOf } from "./pixels"
import { drawStars, hitStar } from "./stars"

export interface FramePlateProps {
  frame: ReviewFrame_Serialize
  view: PlateView
  onView: (view: PlateView) => void
  /** The corner inspector instead of the plate. */
  corners: boolean
  overlay: CornerOverlay
  /** Names the frame: its display name. */
  label: string
  /** The Stars overlay on the plate. */
  stars?: boolean
  /** The chosen star's index, drawn in the primary colour. */
  starId?: number | null
  /** A press on a star's ring. */
  onStar?: (index: number) => void
}

export function FramePlate({ frame, view, onView, corners, overlay, label, stars: starsOn = false, starId = null, onStar }: FramePlateProps) {
  const m = useMessages()
  const [shown, setShown] = useState<ViewWindow | null>(null)
  const readable = frame.state.availability === "available"
  const pixels = useFramePixels(readable ? frame.asset : null, view.stretch, { window: view.zoom === "fit" ? null : shown, corners })
  const stars = useFrameStars(frame, readable && !corners && starsOn)
  const recorded = stars.data?.stars
  const width = pixels.image?.width
  const height = pixels.image?.height
  const zones = useMemo(() => (width === undefined || height === undefined ? [] : cornerZones({ width, height })), [width, height])
  // The corner inspector reads the zones once for the grid and the field map beside it.
  const summaries = useFrameZones(frame, zones, readable && corners)
  const cornerStats = useMemo(() => summaries?.map(regionStatsOf) ?? null, [summaries])
  // The host passes a fresh callback each render; a ref keeps the layer, and so its drawing, to real changes.
  const pickRef = useRef(onStar)
  useEffect(() => {
    pickRef.current = onStar
  }, [onStar])
  const pickable = onStar !== undefined
  const layer = useMemo<PlateLayer>(
    () => ({
      draw: (context, window) => {
        const root = document.documentElement
        drawStars(context, recorded ?? [], window, starId, { fitted: themeColour(root, "--success", "#3a9d5d"), failed: themeColour(root, "--warning", "#d9a032"), chosen: themeColour(root, "--primary", "#4c8dff") })
      },
      pick: (x, y, window) => {
        const star = pickable ? hitStar(recorded ?? [], window, x, y) : null
        if (star) pickRef.current?.(star.index)
        return star !== null
      },
    }),
    [recorded, starId, pickable],
  )

  if (!readable) return <UnknownValue label={m.review_no_pixels()} reason={availabilityWord(m, frame.state.availability)} />
  if (pixels.error) {
    const failure = failureOf(pixels.error)
    const missing = failure?.source === "library" && failure.error.code === "not_found"
    const reason = missing ? m.review_pixels_missing() : failure ? readFailureMessage(m, failure) : m.action_failure_unreachable()
    return <ActionError message={`${m.review_no_pixels()} · ${reason}`} onRetry={pixels.retry} retryVariant="ghost" />
  }
  if (!pixels.image) return <UnknownValue label={m.status_pending()} />
  const surface = corners ? (
    <CornerField image={pixels.image} stats={cornerStats} summaries={summaries} stretch={view.stretch} overlay={overlay} label={label} />
  ) : (
    <Plate image={pixels.image} view={view} onView={onView} label={label} onWindow={setShown} layer={starsOn ? layer : undefined} />
  )
  const plane = pixels.preview?.planes[0] ?? null
  const evidence = <PlateEvidence histogram={plane && pixels.preview ? planeHistogram(plane, pixels.image, integerSamples(pixels.preview)) : null} basis={plane ? planeBasisWord(m, plane.basis) : null} masks={plane?.masks ?? null} detail={pixels.detail} />
  return <PlateStack evidence={evidence}>{surface}</PlateStack>
}

/** A theme colour for the canvas, which cannot read a CSS variable itself. */
function themeColour(element: Element, name: string, fallback: string): string {
  return getComputedStyle(element).getPropertyValue(name).trim() || fallback
}

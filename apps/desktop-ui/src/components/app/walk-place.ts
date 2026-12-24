/**
 * Where the coach card goes (astro_plan-qqsbl): beside the anchor box, on the first side where it fits whole
 * inside the window and does not cover the anchor, with an arrow that points back at the anchor.
 *
 * When no side fits the whole card (a big anchor in a small window), the card shrinks instead of covering the
 * anchor: it goes on the side with the most free room, its width or height capped to that room (`maxWidth` /
 * `maxHeight`, the card then scrolls inside). When even the roomiest side is too thin to read (under MIN_WIDE x
 * MIN_TALL), the card is pinned to the window half away from the anchor's centre, as the old CoachWalk did, and
 * the arrow is hidden (`arrow` is null). Only then, with an anchor that fills the window, can the card overlap it.
 * shortcut: four sides tried in a fixed order, no collision handling beyond the window edge; upgrade to a
 * positioning library if the walk ever needs to avoid other page elements.
 */
export interface Rect {
  x: number
  y: number
  width: number
  height: number
}

export type Side = "right" | "left" | "bottom" | "top"

export interface CardPlace {
  /** The side of the anchor the card sits on. */
  side: Side
  left: number
  top: number
  /** Where the arrow sits along the card's edge that faces the anchor, in px from the card's top (left/right) or left (top/bottom). Null: no arrow (the card is pinned and may not be beside the anchor). */
  arrow: number | null
  /** Size caps for a card that does not fit whole; the card scrolls inside. Undefined: no cap. */
  maxWidth?: number
  maxHeight?: number
}

/** Space between the anchor box and the card, where the arrow lives. */
export const GAP = 14
/** Space kept between the card and the window edge. */
export const MARGIN = 8
/** The arrow stays this far from the card's corners. */
const ARROW_INSET = 16

const clamp = (value: number, low: number, high: number) => Math.min(Math.max(value, low), Math.max(low, high))

/** The least room a shrunk card needs on its side to stay readable. */
const MIN_WIDE = 140
const MIN_TALL = 100

export function placeCard(anchor: Rect, card: { width: number; height: number }, view: { width: number; height: number }): CardPlace {
  // Free room beside the anchor on each side, between the anchor's gap and the window margin.
  const free: Record<Side, number> = {
    right: view.width - MARGIN - (anchor.x + anchor.width + GAP),
    left: anchor.x - GAP - MARGIN,
    bottom: view.height - MARGIN - (anchor.y + anchor.height + GAP),
    top: anchor.y - GAP - MARGIN,
  }
  const need = (s: Side) => (s === "right" || s === "left" ? card.width : card.height)
  const order: Side[] = ["right", "left", "bottom", "top"]
  const whole = order.find((s) => free[s] >= need(s))
  const usable = order.filter((s) => free[s] >= (s === "right" || s === "left" ? MIN_WIDE : MIN_TALL))
  const side = whole ?? usable.reduce<Side | undefined>((best, s) => (best === undefined || free[s] > free[best] ? s : best), undefined)
  const centreX = anchor.x + anchor.width / 2
  const centreY = anchor.y + anchor.height / 2
  const innerW = Math.max(0, view.width - 2 * MARGIN)
  const innerH = Math.max(0, view.height - 2 * MARGIN)

  if (side === undefined) {
    // Nothing beside the anchor is readable: pin to the window half away from the anchor's centre, no arrow.
    const width = Math.min(card.width, innerW)
    const height = Math.min(card.height, innerH)
    const below = centreY < view.height / 2
    const pinned: Side = below ? "bottom" : "top"
    return {
      side: pinned,
      left: clamp(centreX - width / 2, MARGIN, view.width - MARGIN - width),
      top: below ? view.height - MARGIN - height : MARGIN,
      arrow: null,
      maxWidth: width < card.width ? width : undefined,
      maxHeight: height < card.height ? height : undefined,
    }
  }

  const sideways = side === "right" || side === "left"
  // A card that does not fit whole is shrunk to the free room on its side (and to the window on the other axis).
  const width = Math.min(card.width, sideways ? free[side] : innerW)
  const height = Math.min(card.height, sideways ? innerH : free[side])
  let left: number
  let top: number
  if (sideways) {
    left = side === "right" ? anchor.x + anchor.width + GAP : anchor.x - GAP - width
    top = centreY - height / 2
  } else {
    top = side === "bottom" ? anchor.y + anchor.height + GAP : anchor.y - GAP - height
    left = centreX - width / 2
  }
  left = clamp(left, MARGIN, view.width - MARGIN - width)
  top = clamp(top, MARGIN, view.height - MARGIN - height)
  const along = sideways ? centreY - top : centreX - left
  const length = sideways ? height : width
  return {
    side,
    left,
    top,
    arrow: clamp(along, ARROW_INSET, length - ARROW_INSET),
    maxWidth: width < card.width ? width : undefined,
    maxHeight: height < card.height ? height : undefined,
  }
}

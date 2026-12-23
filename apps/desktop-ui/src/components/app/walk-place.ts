/**
 * Where the coach card goes (astro_plan-qqsbl): beside the anchor box, on the first side where it fits whole
 * inside the window and does not cover the anchor, with an arrow that points back at the anchor.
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
  /** Where the arrow sits along the card's edge that faces the anchor, in px from the card's top (left/right) or left (top/bottom). */
  arrow: number
}

/** Space between the anchor box and the card, where the arrow lives. */
export const GAP = 14
/** Space kept between the card and the window edge. */
export const MARGIN = 8
/** The arrow stays this far from the card's corners. */
const ARROW_INSET = 16

const clamp = (value: number, low: number, high: number) => Math.min(Math.max(value, low), Math.max(low, high))

export function placeCard(anchor: Rect, card: { width: number; height: number }, view: { width: number; height: number }): CardPlace {
  const room: Record<Side, number> = {
    right: view.width - MARGIN - (anchor.x + anchor.width + GAP) - card.width,
    left: anchor.x - GAP - card.width - MARGIN,
    bottom: view.height - MARGIN - (anchor.y + anchor.height + GAP) - card.height,
    top: anchor.y - GAP - card.height - MARGIN,
  }
  const order: Side[] = ["right", "left", "bottom", "top"]
  // The first side with room; when none has, the roomiest one (the card is then clamped into the window).
  const side = order.find((s) => room[s] >= 0) ?? order.reduce((best, s) => (room[s] > room[best] ? s : best))
  const centreX = anchor.x + anchor.width / 2
  const centreY = anchor.y + anchor.height / 2
  let left: number
  let top: number
  if (side === "right" || side === "left") {
    left = side === "right" ? anchor.x + anchor.width + GAP : anchor.x - GAP - card.width
    top = centreY - card.height / 2
  } else {
    top = side === "bottom" ? anchor.y + anchor.height + GAP : anchor.y - GAP - card.height
    left = centreX - card.width / 2
  }
  left = clamp(left, MARGIN, view.width - MARGIN - card.width)
  top = clamp(top, MARGIN, view.height - MARGIN - card.height)
  const sideways = side === "right" || side === "left"
  const along = sideways ? centreY - top : centreX - left
  const length = sideways ? card.height : card.width
  return { side, left, top, arrow: clamp(along, ARROW_INSET, length - ARROW_INSET) }
}

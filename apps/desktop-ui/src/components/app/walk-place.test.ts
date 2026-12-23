import { describe, expect, it } from "vitest"
import { GAP, MARGIN, placeCard, type Rect } from "./walk-place"

const view = { width: 1200, height: 800 }
const card = { width: 320, height: 180 }
const overlaps = (a: Rect, b: Rect) => a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height

function cardRect(place: { left: number; top: number }): Rect {
  return { x: place.left, y: place.top, width: card.width, height: card.height }
}

describe("placeCard", () => {
  it("sits to the right of the anchor, level with it, when there is room", () => {
    const anchor = { x: 100, y: 300, width: 200, height: 40 }
    const place = placeCard(anchor, card, view)
    expect(place.side).toBe("right")
    expect(place.left).toBe(anchor.x + anchor.width + GAP)
    expect(place.top).toBe(320 - card.height / 2)
    expect(place.arrow).toBe(card.height / 2)
  })

  it("flips to the left when the right has no room", () => {
    const anchor = { x: 900, y: 300, width: 280, height: 40 }
    expect(placeCard(anchor, card, view).side).toBe("left")
  })

  it("goes below, then above, when neither side has room", () => {
    const wide = { x: 20, y: 100, width: 1160, height: 40 }
    expect(placeCard(wide, card, view).side).toBe("bottom")
    expect(placeCard({ ...wide, y: 700 }, card, view).side).toBe("top")
  })

  it("never covers the anchor and stays inside the window, wherever the anchor is", () => {
    for (const x of [0, 400, 1000]) {
      for (const y of [0, 300, 740]) {
        const anchor = { x, y, width: 180, height: 50 }
        const place = placeCard(anchor, card, view)
        expect(overlaps(cardRect(place), anchor)).toBe(false)
        expect(place.left).toBeGreaterThanOrEqual(MARGIN)
        expect(place.top).toBeGreaterThanOrEqual(MARGIN)
        expect(place.left + card.width).toBeLessThanOrEqual(view.width - MARGIN)
        expect(place.top + card.height).toBeLessThanOrEqual(view.height - MARGIN)
      }
    }
  })

  it("keeps the arrow on the card's edge", () => {
    const place = placeCard({ x: 20, y: 5, width: 1160, height: 10 }, card, view)
    expect(place.side).toBe("bottom")
    expect(place.arrow).toBeGreaterThanOrEqual(16)
    expect(place.arrow).toBeLessThanOrEqual(card.width - 16)
  })
})

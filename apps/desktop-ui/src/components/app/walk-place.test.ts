import { describe, expect, it } from "vitest"
import { GAP, MARGIN, placeCard, type CardPlace, type Rect } from "./walk-place"

const view = { width: 1200, height: 800 }
const card = { width: 320, height: 180 }
const overlaps = (a: Rect, b: Rect) => a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height

// The card as drawn: its natural size, shrunk by the caps placeCard asks for.
function cardRect(place: CardPlace): Rect {
  return { x: place.left, y: place.top, width: place.maxWidth ?? card.width, height: place.maxHeight ?? card.height }
}

function expectInsideWindow(r: Rect, v: { width: number; height: number }) {
  expect(r.x).toBeGreaterThanOrEqual(MARGIN)
  expect(r.y).toBeGreaterThanOrEqual(MARGIN)
  expect(r.x + r.width).toBeLessThanOrEqual(v.width - MARGIN)
  expect(r.y + r.height).toBeLessThanOrEqual(v.height - MARGIN)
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

  describe("when no side fits the whole card", () => {
    const small = { width: 500, height: 360 }

    it("a big anchor in a small window: the card shrinks beside it, clear of the anchor, with an arrow", () => {
      const anchor = { x: 8, y: 8, width: 280, height: 344 }
      const place = placeCard(anchor, card, small)
      const r = cardRect(place)
      expect(overlaps(r, anchor)).toBe(false)
      expectInsideWindow(r, small)
      expect(place.maxWidth).toBeDefined()
      expect(place.arrow).not.toBeNull()
    })

    it("an anchor in a window corner is cleared", () => {
      for (const anchor of [
        { x: 0, y: 0, width: 330, height: 330 },
        { x: 170, y: 30, width: 330, height: 330 },
        { x: 0, y: 30, width: 330, height: 330 },
        { x: 170, y: 0, width: 330, height: 330 },
      ]) {
        const place = placeCard(anchor, card, small)
        const r = cardRect(place)
        expect(overlaps(r, anchor)).toBe(false)
        expectInsideWindow(r, small)
      }
    })

    it("an anchor partly off-screen is cleared and the card stays inside the window", () => {
      for (const anchor of [
        { x: -150, y: 100, width: 400, height: 120 },
        { x: 300, y: 100, width: 400, height: 120 },
        { x: 100, y: -60, width: 150, height: 200 },
        { x: 100, y: 260, width: 150, height: 200 },
      ]) {
        const place = placeCard(anchor, card, small)
        const r = cardRect(place)
        expect(overlaps(r, anchor)).toBe(false)
        expectInsideWindow(r, small)
      }
    })

    it("an anchor larger than the window: the card is pinned inside the window with no arrow", () => {
      const anchor = { x: -20, y: -20, width: 560, height: 400 }
      const place = placeCard(anchor, card, small)
      expectInsideWindow(cardRect(place), small)
      expect(place.arrow).toBeNull()
    })

    it("a window narrower than the card still keeps the card inside it", () => {
      const tiny = { width: 260, height: 300 }
      const anchor = { x: 8, y: 8, width: 244, height: 120 }
      const place = placeCard(anchor, card, tiny)
      const r = cardRect(place)
      expect(overlaps(r, anchor)).toBe(false)
      expectInsideWindow(r, tiny)
    })
  })
})

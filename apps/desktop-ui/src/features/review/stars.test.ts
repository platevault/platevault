import "@/test/jsdom-render"
import { describe, expect, it } from "vitest"
import type { StarCutouts_Serialize, StarRecord } from "@/api/ipc"
import { CUTOUT_SIZE } from "@/components/domain/star-cutouts"
import { cutoutImage, drawStars, hitStar, starRadius } from "./stars"

const star = (index: number, x: number | null, y: number | null, fwhmPx: number | null = 3): StarRecord => ({
  index,
  x,
  y,
  state: fwhmPx === null ? "failed" : "fitted",
  reasons: [],
  warnings: [],
  peak: null,
  flux: null,
  localBackground: null,
  boxRadius: 8,
  model: fwhmPx === null ? null : "elliptical_gaussian",
  fwhmMajorPx: null,
  fwhmMinorPx: null,
  fwhmPx,
  eccentricity: null,
  positionAngleDeg: null,
  hfrPx: null,
})

describe("hitStar", () => {
  const window = { x0: 100, y0: 50, scale: 2, width: 400, height: 300 }
  const stars = [star(0, 200, 150), star(1, 220, 150), star(2, null, null), star(3, 500, 400, null)]

  it("picks the star nearest the canvas point inside its ring", () => {
    // Star 0 draws at (50, 50), star 1 at (60, 50).
    expect(hitStar(stars, window, 51, 50)?.index).toBe(0)
    expect(hitStar(stars, window, 58, 51)?.index).toBe(1)
  })

  it("picks nothing away from every ring, and never a star without a position", () => {
    expect(hitStar(stars, window, 200, 10)).toBeNull()
    expect(hitStar([star(2, null, null)], window, 0, 0)).toBeNull()
  })

  it("picks a failed star by the same minimum ring", () => {
    // Star 3 draws at (200, 175).
    expect(hitStar(stars, window, 205, 172)?.index).toBe(3)
  })

  it("never picks a star the overlay does not draw: one whose centre is outside the window", () => {
    // A panned plate: source origin (100,100) at scale 1. A star at (99,150) draws at (-1,50), off the canvas.
    const panned = { x0: 100, y0: 100, scale: 1, width: 400, height: 300 }
    const edge = [star(0, 99, 150)]
    const rings: number[] = []
    const context = { beginPath() {}, setLineDash() {}, moveTo() {}, stroke() {}, arc: () => rings.push(1) } as unknown as CanvasRenderingContext2D
    drawStars(context, edge, panned, null, { fitted: "g", failed: "y", chosen: "b" })
    expect(rings).toHaveLength(0)
    // The press at (1,50) lies inside that star's ring radius but stays free for panning and zooming.
    expect(hitStar(edge, panned, 1, 50)).toBeNull()
    // A star just inside the edge is drawn and picked.
    expect(hitStar([star(1, 100, 150)], panned, 1, 50)?.index).toBe(1)
  })

  it("sizes a ring by FWHM and never below the minimum", () => {
    expect(starRadius(star(0, 0, 0, 10), 1)).toBeCloseTo(22)
    expect(starRadius(star(0, 0, 0, null), 4)).toBe(5)
  })
})

describe("cutoutImage", () => {
  const cutouts: StarCutouts_Serialize = {
    assetId: "a",
    measurementId: "m",
    star: 0,
    x: 10,
    y: 10,
    width: 2,
    height: 2,
    observed: [0, 100, "NaN", 50],
    fitted: [0, 100, 50, null],
    residual: [-10, 10, null, 0],
  }
  const pixel = (image: ImageData, x: number, y: number) => Array.from(image.data.slice((y * image.width + x) * 4, (y * image.width + x) * 4 + 4))
  const last = CUTOUT_SIZE - 1

  it("draws the fit box at the cutout size, stretched over the observed range", () => {
    const image = cutoutImage(cutouts, "observed")
    expect(image.width).toBe(CUTOUT_SIZE)
    expect(pixel(image, 0, 0)).toEqual([0, 0, 0, 255])
    expect(pixel(image, last, 0)).toEqual([255, 255, 255, 255])
  })

  it("marks a sample that is not a number instead of drawing it as data", () => {
    expect(pixel(cutoutImage(cutouts, "observed"), 0, last)).toEqual([200, 40, 40, 255])
    expect(pixel(cutoutImage(cutouts, "fitted"), last, last)).toEqual([200, 40, 40, 255])
  })

  it("centres the residual on mid grey", () => {
    const image = cutoutImage(cutouts, "residual")
    expect(pixel(image, 0, 0)[0]).toBe(0)
    expect(pixel(image, last, 0)[0]).toBe(255)
    expect(pixel(image, last, last)[0]).toBe(128)
  })

  it("draws an empty cutout when the kind is missing", () => {
    const image = cutoutImage({ ...cutouts, fitted: null, residual: null }, "fitted")
    expect(pixel(image, 0, 0)).toEqual([0, 0, 0, 0])
  })
})

describe("drawStars", () => {
  it("strokes every star in view in one path per style, and the chosen ring on its own", () => {
    const calls: string[] = []
    const context = new Proxy({} as Record<string, unknown>, {
      get: (_target, key: string) => (...args: unknown[]) => calls.push(`${key}${key === "arc" ? `@${(args as number[]).slice(0, 2).join(",")}` : ""}`),
      set: () => true,
    }) as unknown as CanvasRenderingContext2D
    const window = { x0: 0, y0: 0, scale: 1, width: 100, height: 100 }
    drawStars(context, [star(0, 10, 10), star(1, 20, 20), star(2, 30, 30, null), star(3, 500, 500), star(4, null, null)], window, 1, { fitted: "g", failed: "y", chosen: "b" })
    expect(calls.filter((c) => c.startsWith("arc"))).toEqual(["arc@10,10", "arc@30,30", "arc@20,20"])
    expect(calls.filter((c) => c === "stroke")).toHaveLength(3)
  })
})

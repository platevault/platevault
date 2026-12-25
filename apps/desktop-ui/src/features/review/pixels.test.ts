import "@/test/jsdom-render"
import { describe, expect, it } from "vitest"
import type { PreviewTile } from "@/api/ipc"
import { cornerRegions, decodeBase64, detailBlocks, type GrayTile, grayBmpUrl, grayTile, overviewLevel, regionStatsOf, tiledImage, wireStretch } from "./pixels"

const APPLIED = { kind: "auto" as const, black: 0, white: 1, shadows: 0.02, midtones: 0.2, highlights: 1 }
const gray = (level: number, x: number, y: number, width: number, height: number, value: number): GrayTile => ({ level, x, y, width, height, gray: new Uint8Array(width * height).fill(value), applied: APPLIED })

describe("tiles", () => {
  it("decodes a library tile's base64 gray", () => {
    const tile: PreviewTile = { plane: 0, level: 2, x: 1, y: 0, width: 2, height: 1, appliedStretch: APPLIED, channels: 1, data: btoa("\u0001\u00ff"), masks: null }
    expect(grayTile(tile)).toMatchObject({ level: 2, x: 1, width: 2, height: 1, gray: new Uint8Array([1, 255]) })
  })

  it("draws a colour tile as its channel mean", () => {
    const tile: PreviewTile = { plane: 0, level: 0, x: 0, y: 0, width: 2, height: 1, appliedStretch: APPLIED, channels: 3, data: btoa("\u0003\u0006\u0009\u0000\u0000\u00ff"), masks: null }
    expect(grayTile(tile).gray).toEqual(new Uint8Array([6, 85]))
  })

  it("picks the coarsest overview level that fits one 1024 px tile", () => {
    expect(overviewLevel(1000, 800)).toBe(0)
    expect(overviewLevel(6248, 4176)).toBe(3)
  })

  it("draws from the level-0 detail where it has it, the overview elsewhere, nothing where neither covers", () => {
    const image = tiledImage(8, 4, [gray(1, 0, 0, 4, 2, 10), gray(0, 0, 0, 2, 2, 200)])
    const out = image.render({ x0: 0, y0: 0, scale: 1, width: 8, height: 4 }, "auto").data
    expect(out[0]).toBe(200)
    expect(out[(0 * 8 + 4) * 4]).toBe(10)
    const sparse = tiledImage(4, 4, [gray(0, 0, 0, 2, 2, 50)]).render({ x0: 0, y0: 0, scale: 1, width: 4, height: 4 }, "auto").data
    expect(sparse[(3 * 4 + 3) * 4 + 3]).toBe(0)
  })

  it("covers a zoomed window with aligned 512 px blocks clipped to the frame", () => {
    expect(detailBlocks({ width: 1200, height: 900 }, { x0: 400, y0: 100, scale: 1, width: 700, height: 500 })).toEqual([
      { x: 0, y: 0, width: 512, height: 512 },
      { x: 512, y: 0, width: 512, height: 512 },
      { x: 1024, y: 0, width: 176, height: 512 },
      { x: 0, y: 512, width: 512, height: 388 },
      { x: 512, y: 512, width: 512, height: 388 },
      { x: 1024, y: 512, width: 176, height: 388 },
    ])
  })

  it("anchors the nine corner regions like the corner grid: corners, edge centres and the centre", () => {
    const regions = cornerRegions({ width: 1200, height: 900 })
    expect(regions).toHaveLength(9)
    expect(regions[0]).toEqual({ x: 0, y: 0, width: 300, height: 300 })
    expect(regions[4]).toEqual({ x: 450, y: 300, width: 300, height: 300 })
    expect(regions[8]).toEqual({ x: 900, y: 600, width: 300, height: 300 })
  })

  it("encodes a thumbnail as an 8-bit grayscale BMP, rows bottom-up and padded to four bytes", () => {
    const tile: GrayTile = { level: 3, x: 0, y: 0, width: 3, height: 2, gray: new Uint8Array([1, 2, 3, 4, 5, 6]), applied: APPLIED }
    const url = grayBmpUrl(tile)
    expect(url.startsWith("data:image/bmp;base64,")).toBe(true)
    const bytes = decodeBase64(url.slice("data:image/bmp;base64,".length))
    const view = new DataView(bytes.buffer)
    expect(String.fromCharCode(bytes[0]!, bytes[1]!)).toBe("BM")
    expect(view.getInt32(18, true)).toBe(3)
    expect(view.getUint16(28, true)).toBe(8)
    const offset = view.getUint32(10, true)
    expect([...bytes.slice(offset, offset + 8)]).toEqual([4, 5, 6, 0, 1, 2, 3, 0])
  })
})

describe("stretch", () => {
  it("asks the library for Auto, an identity transfer for Linear, and deepens Auto's midtones for Strong", () => {
    expect(wireStretch("auto", null)).toEqual({ kind: "auto" })
    expect(wireStretch("linear", null)).toEqual({ kind: "mtf", shadows: 0, midtones: 0.5, highlights: 1 })
    expect(wireStretch("strong", APPLIED)).toEqual({ kind: "mtf", shadows: 0.02, midtones: 0.05, highlights: 1 })
    expect(wireStretch("strong", null)).toEqual({ kind: "auto" })
  })
})

describe("regionStatsOf", () => {
  it("carries the library's zone summary to CornerGrid's stats, one star per listed star", () => {
    const zone = { x0: 0, y0: 0, width: 10, height: 10 }
    const star = (index: number, state: "fitted" | "failed") => ({ index, x: index, y: index, state, fwhmPx: state === "fitted" ? 3 : null, eccentricity: state === "fitted" ? 0.3 : null, angleDeg: state === "fitted" ? 10 : null })
    const stats = regionStatsOf({ zone, stars: [star(0, "fitted"), star(1, "failed")], fittedCount: 1, fwhmPx: null, eccentricity: null, hfrPx: null, background: null, angleDeg: null })
    expect(stats.stars.map((s) => [s.id, s.state, s.fwhmPx])).toEqual([[0, "fitted", 3], [1, "failed", null]])
    expect(stats.fwhmPx).toBeNull()
    expect(regionStatsOf({ zone, stars: [], fittedCount: 3, fwhmPx: 3, eccentricity: 0.3, hfrPx: 1.5, background: 1, angleDeg: 20 })).toEqual({ stars: [], fwhmPx: 3, eccentricity: 0.3 })
  })
})

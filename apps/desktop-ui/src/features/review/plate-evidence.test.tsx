import "@/test/jsdom-render"
import { QueryClientProvider } from "@tanstack/react-query"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { render, screen, waitFor } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import type { FramePreview_Serialize, MaskCounts, PlanePreview } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { m } from "@/lib/i18n"
import { FRAME_HEIGHT, FRAME_WIDTH, reviewHost } from "./__fixtures__/review-host"
import { FramePlate } from "./frame-plate"
import { planeHistogram } from "./plate-evidence"

const original = globalThis.ResizeObserver
beforeAll(() => {
  globalThis.ResizeObserver = class {
    constructor(private readonly callback: ResizeObserverCallback) {}
    observe(target: Element) {
      this.callback([{ target, contentRect: { width: 1200, height: 800 } } as unknown as ResizeObserverEntry], this as unknown as ResizeObserver)
    }
    unobserve() {}
    disconnect() {}
  } as unknown as typeof ResizeObserver
})
afterAll(() => {
  globalThis.ResizeObserver = original
})
afterEach(() => clearMocks())

const noMasks: MaskCounts = { nan: 0, posInf: 0, negInf: 0, blank: 0, saturated: 0 }
const plane = (over: Partial<PlanePreview["statistics"]> = {}, masks: Partial<MaskCounts> = {}): PlanePreview => ({
  index: 0,
  basis: { kind: "mono" },
  masks: { ...noMasks, ...masks },
  statistics: { valid: 1000, min: 0, max: 4000, median: 1500, mad: 200, histogram: [100, 400, 350, 150], ...over },
})

type Tile = { level: number; x: number; y: number }
function mount({
  planes,
  failDetail = false,
  zoom = "fit" as "fit" | "1",
  preview = {},
  detailFails,
  onTile,
}: {
  planes: PlanePreview[]
  failDetail?: boolean
  zoom?: "fit" | "1"
  preview?: Partial<FramePreview_Serialize>
  /** Decides per level-0 tile whether the read fails. */
  detailFails?: (tile: Tile) => boolean
  onTile?: (tile: Tile) => void
}) {
  const host = reviewHost({ count: 1 })
  mockIPC((command, payload) => {
    if (command === "pix_open_frame") return { ...(host.handle(command, payload) as FramePreview_Serialize), planes, ...preview }
    if (command === "pix_preview_tile" && (payload as Tile).level === 0) {
      const tile = payload as Tile
      onTile?.(tile)
      if (failDetail || detailFails?.(tile)) throw { code: "unreadable", retry: "retry", identity: null }
    }
    return host.handle(command, payload)
  })
  return render(
    <QueryClientProvider client={createQueryClient()}>
      <FramePlate frame={host.frames[0]!} view={{ zoom, centre: null, stretch: "linear" }} onView={() => {}} corners={false} overlay={{ fwhm: false, eccentricity: false }} label="frame" />
    </QueryClientProvider>,
  )
}

describe("plate evidence (PIX-FR-03, PIX-FR-09)", () => {
  it("names the masked samples and keeps the histogram caption free of them", async () => {
    const { container } = mount({ planes: [plane({}, { saturated: 12, nan: 3, blank: 5 })] })
    await waitFor(() => expect(container.querySelector("[data-mask-evidence]")).not.toBeNull())
    expect(container.querySelector("[data-mask-evidence]")!.textContent).toBe("Saturated 12 · NaN 3 · Blank 5")
    expect(container.querySelector("[data-histogram]")).not.toBeNull()
  })

  it("says when the plane has no valid sample, with no histogram", async () => {
    const { container } = mount({ planes: [plane({ valid: 0, min: null, max: null, median: null, mad: null, histogram: [] }, { nan: 1200 })] })
    expect(await screen.findByText(m.review_plate_no_valid())).toBeInTheDocument()
    expect(container.querySelector("[data-histogram]")).toBeNull()
    expect(container.querySelector("[data-mask-evidence]")!.textContent).toBe("NaN 1,200")
  })

  it("reports full-resolution tiles that failed and retries them", async () => {
    const { container } = mount({ planes: [plane()], failDetail: true, zoom: "1" })
    await waitFor(() => expect(container.querySelector("[data-detail-failed]")).not.toBeNull(), { timeout: 5000 })
    expect(screen.getByRole("button", { name: /Retry/ })).toBeInTheDocument()
    await userEvent.click(screen.getByRole("button", { name: /Retry/ }))
  })

  it("retries only the tile that failed, then clears the error", async () => {
    let broken = true
    const reads: string[] = []
    const { container } = mount({
      planes: [plane()],
      zoom: "1",
      onTile: (t) => reads.push(`${t.x},${t.y}`),
      detailFails: (t) => broken && t.x === 0 && t.y === 0,
    })
    await waitFor(() => expect(container.querySelector("[data-detail-failed]")).not.toBeNull(), { timeout: 5000 })
    await waitFor(() => expect(container.querySelector("[data-detail-pending]")).toBeNull(), { timeout: 5000 })
    expect(new Set(reads).size).toBeGreaterThan(1)
    const before = reads.length
    broken = false
    await userEvent.click(screen.getByRole("button", { name: /Retry/ }))
    await waitFor(() => expect(container.querySelector("[data-detail-failed]")).toBeNull(), { timeout: 5000 })
    expect(reads.slice(before)).toEqual(["0,0"])
  })

  it("states no failure at fit, where only the overview is read", async () => {
    const { container } = mount({ planes: [plane()], failDetail: true })
    await waitFor(() => expect(container.querySelector("[data-histogram]")).not.toBeNull())
    expect(container.querySelector("[data-detail-failed]")).toBeNull()
  })
})

async function focusBin(container: HTMLElement, key: string) {
  await waitFor(() => expect(container.querySelector("[data-histogram]")).not.toBeNull())
  const chart = container.querySelector("[data-histogram] svg") as SVGElement
  chart.focus()
  await userEvent.keyboard(`{${key}}`)
  return container.querySelector("[data-histogram] figcaption [aria-live]")!.textContent
}

describe("histogram axis (PIX-FR-03)", () => {
  const counts = { valid: 1000, histogram: [250, 250, 250, 250] }

  it("labels integer bins from the plane's own min and max", async () => {
    const { container } = mount({ planes: [plane({ ...counts, min: 100, max: 200, median: 150 })], preview: { sampleFormat: "uint16" } })
    expect(await focusBin(container, "Home")).toBe("100 to 125 ADU · 250 px · 25.0 %")
    expect(await focusBin(container, "End")).toBe("175 to 200 ADU · 250 px · 25.0 %")
    // Median 150 sits half way along 100..200.
    const median = container.querySelector("[data-histogram] svg line")!
    expect(Number(median.getAttribute("x1"))).toBeCloseTo(120, 5)
  })

  it("labels float bins with decimals and a true minus sign", async () => {
    const { container } = mount({ planes: [plane({ ...counts, min: -0.8, max: -0.4, median: -0.6 })], preview: { sampleFormat: "float32", scaling: { zero: 0, scale: 1 } } })
    expect(await focusBin(container, "Home")).toBe("\u22120.8 to \u22120.7 ADU · 250 px · 25.0 %")
  })

  it("draws a constant plane without dividing by zero", async () => {
    const { container } = mount({ planes: [plane({ valid: 1000, histogram: [1000, 0, 0, 0], min: 5, max: 5, median: 5, mad: 0 })] })
    expect(await focusBin(container, "Home")).toBe("5 to 5 ADU · 1,000 px · 100.0 %")
    expect(container.querySelector("[data-histogram] svg line")!.getAttribute("x1")).toBe("0")
  })
})

describe("plane basis on the plate (PIX-FR-03)", () => {
  it("names the channel the histogram and masks describe", async () => {
    const channel: PlanePreview = { ...plane(), basis: { kind: "channel", index: 1, count: 3, colorSpace: null } }
    const { container } = mount({ planes: [channel] })
    await waitFor(() => expect(container.querySelector("[data-plate-basis]")).not.toBeNull())
    expect(container.querySelector("[data-plate-basis]")!.textContent).toBe(m.review_plate_plane({ basis: "linear, plane 2 of 3" }))
  })
})

describe("planeHistogram", () => {
  it("reads the plane's linear statistics", () => {
    const data = planeHistogram(plane(), { width: FRAME_WIDTH, height: FRAME_HEIGHT })
    expect(data).toMatchObject({ bins: [100, 400, 350, 150], rangeMax: 4000, median: 1500, mad: 200, samples: 1000, total: FRAME_WIDTH * FRAME_HEIGHT })
    expect(data!.bins.reduce((sum, n) => sum + n, 0)).toBe(data!.samples)
  })
  it("is null without valid samples", () => {
    expect(planeHistogram(plane({ valid: 0, histogram: [] }), { width: 4, height: 4 })).toBeNull()
  })
})

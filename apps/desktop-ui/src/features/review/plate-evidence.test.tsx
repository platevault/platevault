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
  statistics: { valid: 1000, min: 0, max: 4000, median: 1500, mad: 200, histogram: [1, 4, 9, 4], ...over },
})

function mount({ planes, failDetail = false, zoom = "fit" as "fit" | "1" }: { planes: PlanePreview[]; failDetail?: boolean; zoom?: "fit" | "1" }) {
  const host = reviewHost({ count: 1 })
  mockIPC((command, payload) => {
    if (command === "pix_open_frame") return { ...(host.handle(command, payload) as FramePreview_Serialize), planes }
    if (command === "pix_preview_tile" && failDetail && (payload as { level: number }).level === 0) throw { code: "unreadable", retry: "retry", identity: null }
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

  it("states no failure at fit, where only the overview is read", async () => {
    const { container } = mount({ planes: [plane()], failDetail: true })
    await waitFor(() => expect(container.querySelector("[data-histogram]")).not.toBeNull())
    expect(container.querySelector("[data-detail-failed]")).toBeNull()
  })
})

describe("planeHistogram", () => {
  it("reads the plane's linear statistics", () => {
    const data = planeHistogram(plane(), { width: FRAME_WIDTH, height: FRAME_HEIGHT })
    expect(data).toMatchObject({ bins: [1, 4, 9, 4], rangeMax: 4000, median: 1500, mad: 200, samples: 1000, total: FRAME_WIDTH * FRAME_HEIGHT })
  })
  it("is null without valid samples", () => {
    expect(planeHistogram(plane({ valid: 0, histogram: [] }), { width: 4, height: 4 })).toBeNull()
  })
})

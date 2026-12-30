import "@/test/jsdom-render"
import { QueryClientProvider } from "@tanstack/react-query"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { render, screen, waitFor } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest"
import type { FrameZone } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { m } from "@/lib/i18n"
import { reviewHost } from "./__fixtures__/review-host"
import { nextMetric } from "@/components/domain/corner-field"
import { FramePlate } from "./frame-plate"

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

/** Zone i has FWHM 3 + i, background 100 * (i + 1) and 10 fitted stars. */
function mount(corners: boolean) {
  const host = reviewHost({ count: 1 })
  mockIPC((command, payload) => {
    if (command === "pix_frame_tiles") {
      const { assetId, zones } = payload as { assetId: string; zones: FrameZone[] }
      const tiles = zones.map((zone, i) => ({ zone, stars: [], fittedCount: 10, fwhmPx: 3 + i, eccentricity: 0.3, hfrPx: null, background: 100 * (i + 1), angleDeg: null }))
      return { assetId, measurementId: null, tiles }
    }
    return host.handle(command, payload)
  })
  return render(
    <QueryClientProvider client={createQueryClient()}>
      <FramePlate frame={host.frames[0]!} view={{ zoom: "fit", centre: null, stretch: "linear" }} onView={() => {}} corners={corners} overlay={{ fwhm: false, eccentricity: false }} label="frame" />
    </QueryClientProvider>,
  )
}

describe("FieldMap in the corner inspector", () => {
  it("shows the field map beside the corner grid, on FWHM, once the zones are read", async () => {
    const { container } = mount(true)
    await waitFor(() => expect(container.querySelector("[data-field-map='fwhm']")).not.toBeNull())
    expect(container.querySelector("[data-corners]")).not.toBeNull()
    await waitFor(() => expect(container.querySelectorAll("[data-field-cell]")[8]!.textContent).toContain("11.00"))
  })

  it("steps through the metrics with the one-word switch", async () => {
    const { container } = mount(true)
    const toggle = await screen.findByRole("button", { name: m.review_field_switch({ metric: m.review_field_fwhm() }) })
    expect(toggle.textContent).toBe(m.review_field_fwhm())
    // WCAG 2.5.3 label-in-name: the accessible name contains the visible word, on every step.
    expect(toggle.getAttribute("aria-label")).toContain(toggle.textContent)
    await userEvent.click(toggle)
    expect(toggle.textContent).toBe(m.review_field_eccentricity())
    expect(toggle.getAttribute("aria-label")).toContain(toggle.textContent)
    await userEvent.click(toggle)
    await userEvent.click(toggle)
    expect(toggle.textContent).toBe(m.review_field_background())
    expect(container.querySelector("[data-field-map='background']")).not.toBeNull()
    await waitFor(() => expect(container.querySelectorAll("[data-field-cell]")[8]!.textContent).toContain("900.0"))
  })

  it("is absent outside the corner inspector", () => {
    const { container } = mount(false)
    expect(container.querySelector("[data-field-map]")).toBeNull()
  })

  it("wraps from the last metric to the first", () => {
    expect(nextMetric("fwhm")).toBe("eccentricity")
    expect(nextMetric("background")).toBe("fwhm")
  })
})

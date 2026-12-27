import { expect, type Page, test } from "@playwright/test"
import { reviewHost, SESSION_ID } from "../src/features/review/__fixtures__/review-host"
import { installTauriStub } from "./support/tauri-stub"

// A one-shot colour frame (astro_plan-i5cka, PIX-FR-30): in a real browser an OSC session's Review draws the
// plate, the filmstrip and the grid in colour, and the saturated sample the host flags stays marked. jsdom
// cannot decode a BMP or read a canvas, so the vitest checks only see the BMP header; this reads the pixels.
// The host is the same stand-in Review's vitest suite uses, answered through an exposed function.
const key = "capture-v1|type=light|night=2026-09-12@date-loc-noon|filter=Ha|exposure_s=300"
const unresolved = { state: "unresolved" }
const session = {
  detail: { summary: { session: { id: SESSION_ID, key, groupingRevision: 4, decisionRevision: 7, assetIds: [], provisional: [], dateBasis: "date-loc-noon" }, locationIds: [], assetCount: 0, captureCount: 0, availability: "available", lastObservedAt: null, provisional: false, successors: [] }, assets: [], members: [], associations: [], lineage: [] },
  targetAssessments: [],
}
const intake = {
  intake: { sessionId: SESSION_ID, groupingRevision: 4, superseded: false, targetConfirmed: true, rigId: "rig-1", reviewFinished: false, unreviewedFrames: 6, changedFrames: 0 },
  calibration: { sessionId: SESSION_ID, generation: 0, matchingPending: false, dark: unresolved, flat: unresolved, bias: unresolved },
  health: { bias: "intact", dark: "intact", flat: "intact" },
  blockers: [{ blocker: "not_ready", readiness: "needs_review" }],
}

async function open(page: Page, colour: boolean) {
  const host = reviewHost()
  host.colour = colour
  await page.exposeFunction("__reviewHost", (command: string, args: unknown) => {
    if (command === "library_session") return session
    if (command === "pix_session_intake") return intake
    if (command.startsWith("library_list") || command === "pix_list_measurement_runs") return []
    if (command === "plugin:event|listen") return 1
    try {
      return host.handle(command, args) ?? null
    } catch {
      return null
    }
  })
  await page.setViewportSize({ width: 1440, height: 1800 })
  await installTauriStub(page, {
    theme: "platevault-dark",
    handlers: () => (command: string, args?: unknown) => (window as unknown as { __reviewHost: (c: string, a: unknown) => Promise<unknown> }).__reviewHost(command, args),
  })
  await page.goto(`/#/sessions/${SESSION_ID}?step=review`)
}

// A cold dev server compiles Review on first open; the default 30 s is too tight for the first page.
test.describe.configure({ timeout: 90_000 })

type Pixel = [number, number, number]

/** Thumbnail `index`'s pixel at (x, y), decoded by the browser from the image the tile became. */
function thumbPixel(page: Page, index: number, x: number, y: number) {
  return page.evaluate(
    async ({ index, x, y }) => {
      const img = document.querySelectorAll<HTMLImageElement>("[data-frame-item] img")[index]!
      await img.decode()
      const canvas = document.createElement("canvas")
      canvas.width = img.naturalWidth
      canvas.height = img.naturalHeight
      const context = canvas.getContext("2d")!
      context.drawImage(img, 0, 0)
      return Array.from(context.getImageData(x, y, 1, 1).data.subarray(0, 3)) as Pixel
    },
    { index, x, y },
  )
}

/** The plate raster's pixel at (x, y), in the canvas's own pixels. */
function platePixel(page: Page, x: number, y: number) {
  return page.evaluate(
    ({ x, y }) => {
      // The plate redraws its canvas as tiles land; a read between mounts answers null and the poll asks again.
      const context = document.querySelector<HTMLCanvasElement>("[data-plate] canvas")?.getContext("2d")
      return context ? (Array.from(context.getImageData(x, y, 1, 1).data.subarray(0, 3)) as Pixel) : null
    },
    { x, y },
  )
}

/** Cycles the Review list to `layout`. The toolbar re-renders while thumbnails land, so a click on a detached button retries. */
async function showLayout(page: Page, layout: "strip" | "grid") {
  const shown = page.locator(`[data-frame-thumbnails="${layout}"]`)
  await expect(async () => {
    if (!(await shown.isVisible())) await page.getByRole("button", { name: "Cycle view" }).click({ timeout: 5_000 })
    await expect(shown).toBeVisible({ timeout: 2_000 })
  }).toPass({ timeout: 60_000 })
  await expect(page.locator("[data-frame-item] img")).toHaveCount(6, { timeout: 20_000 })
}

const isColour = ([r, g, b]: Pixel) => r !== g && g !== b
// The fixture's tile is (0x60, 0x40, 0x20) with pixel 0 saturated: drawn as the saturated mark (255, 64, 64).
const FILL: Pixel = [0x60, 0x40, 0x20]
const MARK: Pixel = [255, 64, 64]

test("an OSC session's plate, filmstrip and grid draw in colour with the saturated sample marked", async ({ page }, info) => {
  await open(page, true)
  const plate = page.locator("[data-plate] canvas").first()
  await expect(plate).toBeVisible({ timeout: 20_000 })
  // The tile is one flat colour, so any interior plate pixel carries it.
  await expect.poll(async () => platePixel(page, 40, 40), { timeout: 20_000 }).toEqual(FILL)
  // Source pixel 0 carries the saturated code, so the preview's first pixel is the mark, not its colour.
  await expect.poll(async () => platePixel(page, 0, 0)).toEqual(MARK)
  await page.screenshot({ path: info.outputPath("review-osc-plate.png") })
  await info.attach("review-osc-plate", { path: info.outputPath("review-osc-plate.png"), contentType: "image/png" })

  for (const [name, layout] of [["filmstrip", "strip"], ["grid", "grid"]] as const) {
    await showLayout(page, layout)
    await expect.poll(() => thumbPixel(page, 0, 2, 1), { message: `${name} thumbnail is colour` }).toEqual(FILL)
    expect(isColour(await thumbPixel(page, 0, 2, 1))).toBe(true)
    expect(await thumbPixel(page, 0, 0, 0), `${name} keeps the saturated sample marked`).toEqual(MARK)
    if (name === "grid") await page.screenshot({ path: info.outputPath("review-osc-grid.png") })
  }
  await info.attach("review-osc-grid", { path: info.outputPath("review-osc-grid.png"), contentType: "image/png" })
})

test("a mono session still draws gray in the plate and the thumbnails", async ({ page }) => {
  await open(page, false)
  await expect(page.locator("[data-plate] canvas").first()).toBeVisible({ timeout: 20_000 })
  await expect.poll(async () => platePixel(page, 40, 40), { timeout: 20_000 }).toEqual([0x60, 0x60, 0x60])
  await showLayout(page, "strip")
  await expect.poll(() => thumbPixel(page, 0, 2, 1)).toEqual([0x60, 0x60, 0x60])
})

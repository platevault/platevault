import "@/test/jsdom-render"
import { type QueryClient, QueryClientProvider } from "@tanstack/react-query"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest"
import type { MeasurementRun, Quality } from "@/api/ipc"
import { createQueryClient, libraryKey, libraryQuery } from "@/api/query"
import { setLocale, setSingleKeyShortcuts } from "@/app/preferences"
import { plateWindow, ZOOM_LABEL } from "@/components/domain/plate"
import { DEFAULT_LOCALE, m } from "@/lib/i18n"
import { commandsSent, FRAME_HEIGHT, FRAME_WIDTH, type ReviewHost, refusalOf, reviewHost, SATURATED_STAR, SESSION_ID, STARS } from "./__fixtures__/review-host"
import { decodeBase64 } from "./pixels"
import { sessionReviewQuery } from "./queries"
import { type ReviewCommands, useReviewCommands } from "./commands"
import { reloadReviewPrefs, ROWS_DEFAULT_PX, setReviewPrefs } from "./prefs"
import { SessionReview } from "./review-workspace"

// Toasts render in the app's toaster, which a component test does not mount: read what was shown instead.
const toasts = vi.hoisted(() => vi.fn())
const announcements = vi.hoisted(() => vi.fn())
vi.mock("@/components/app/feedback", async (actual) => ({ ...(await actual<typeof import("@/components/app/feedback")>()), toast: toasts, announce: announcements }))

// The plots fit their tick labels by measuring them; jsdom lays out no SVG text.
;(SVGElement.prototype as unknown as { getComputedTextLength: () => number }).getComputedTextLength ??= () => 24

// The workspace, the plate and the corner grid size themselves from their box: report a 1200 × 800 one.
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

let host: ReviewHost

/** The stand-in library host answers every IPC call of the test. */
function installReviewHost(options?: Parameters<typeof reviewHost>[0]): ReviewHost {
  const installed = reviewHost(options)
  mockIPC(installed.handle)
  return installed
}
beforeEach(() => {
  toasts.mockClear()
  announcements.mockClear()
  localStorage.clear()
  reloadReviewPrefs()
  setSingleKeyShortcuts(true)
})
afterEach(() => {
  clearMocks()
  setLocale(DEFAULT_LOCALE)
})

const nameOf = (n: number) => `M42_Ha_300s_${String(n).padStart(4, "0")}.fits`

/** What the shell's palette reads: the open review's commands source. */
let palette: ReviewCommands | null = null
function PaletteProbe() {
  palette = useReviewCommands()
  return null
}

async function renderReview({
  count = 6,
  marked = 0,
  onFinished = vi.fn(),
  readOnly = null,
  prepare,
  client,
  opening = false,
}: { opening?: boolean; count?: number; marked?: number; onFinished?: () => void; readOnly?: { reason: string } | null; prepare?: (host: ReviewHost) => void; client?: QueryClient } = {}) {
  host = installReviewHost({ count, marked })
  prepare?.(host)
  const view = mountReview({ onFinished, readOnly, client })
  await waitFor(() => expect(caption()).not.toBe(""))
  // Review opens on Unreviewed while a frame is; the tests below read the whole session unless they ask for the opening view.
  if (!opening) {
    press("1", { alt: true, code: "Digit1" })
    await waitFor(() => expect(caption()).toContain(`${nameOf(1)} · ${m.review_frame_position({ index: 1, total: count })}`))
  }
  return { onFinished, view }
}

/**
 * Opens Review on the installed host. Each mount gets a fresh query cache unless `client` is given; pass one client
 * to every mount to keep the cache across visits, as the app's single client does (`src/main.tsx`).
 */
function mountReview({
  onFinished = vi.fn(),
  readOnly = null,
  client = createQueryClient(),
}: { onFinished?: () => void; readOnly?: { reason: string } | null; client?: QueryClient } = {}) {
  return render(
    <QueryClientProvider client={client}>
      <SessionReview sessionId={SESSION_ID} onFinished={onFinished} readOnly={readOnly} />
      <PaletteProbe />
    </QueryClientProvider>,
  )
}

/** A keydown where the focus is, as the user types it. */
function press(key: string, init: { shift?: boolean; alt?: boolean; mod?: boolean; code?: string } = {}) {
  act(() => {
    fireEvent.keyDown(document.activeElement ?? document.body, { key, code: init.code, shiftKey: init.shift ?? false, altKey: init.alt ?? false, metaKey: init.mod ?? false })
  })
}

function caption(): string {
  return document.querySelector('[data-workspace-pane="current"]')?.textContent ?? ""
}

/** The current frame's asset id, as the list marks it in every view. */
function currentId(): string | null {
  const list = document.querySelector("[data-workspace-list]")
  const marked = list?.querySelector<HTMLElement>('[data-frame-item][aria-current="true"]') ?? list?.querySelector<HTMLElement>('tbody tr[aria-current="true"]')
  return marked?.dataset.frameId ?? marked?.dataset.row ?? null
}

/** Frame `n` is current in the list, and the stage (when one shows) names it at `position` in the list shown. */
async function expectCurrent(n: number, position = n, total = host.frames.length) {
  await waitFor(() => expect(currentId()).toBe(`asset-${n}`))
  if (document.querySelector('[data-workspace-pane="current"]')) expect(caption()).toContain(`${nameOf(n)} · ${m.review_frame_position({ index: position, total })}`)
}

/** The review's status line: its counts and Finish review. */
function statusLine(): string {
  return screen.getByRole("group", { name: m.review_status_line() }).textContent ?? ""
}

function listHeight(): string | null {
  return document.querySelector("[data-workspace-list]")?.getAttribute("data-workspace-list") ?? null
}

function viewShown(): "table" | "filmstrip" | "grid" {
  const thumbs = document.querySelector("[data-frame-thumbnails]")?.getAttribute("data-frame-thumbnails")
  return thumbs === "grid" ? "grid" : thumbs === "strip" ? "filmstrip" : "table"
}

/** The frames the list shows, by name, in every view. */
function listed(): string[] {
  const list = document.querySelector("[data-workspace-list]")!
  const thumbs = [...list.querySelectorAll<HTMLElement>("[data-frame-item]")].map((b) => b.getAttribute("aria-label")!.split(",")[0]!)
  if (thumbs.length > 0) return thumbs
  return [...list.querySelectorAll("tbody tr[data-row] th")].map((th) => th.textContent ?? "")
}

/** The revision each mark named, in order. */
function revisionsSent(): { assetId: string; decisionRevision: number; quality: Quality }[] {
  return commandsSent(host, "pix_session_review_mark").map((c) => {
    const mark = c.args.mark as { asset: { assetId: string; decisionRevision: number }; quality: Quality }
    return { assetId: mark.asset.assetId, decisionRevision: mark.asset.decisionRevision, quality: mark.quality }
  })
}

function marksSent(): { assetId: string; quality: Quality }[] {
  return commandsSent(host, "pix_session_review_mark").map((c) => {
    const mark = c.args.mark as { asset: { assetId: string }; quality: Quality }
    return { assetId: mark.asset.assetId, quality: mark.quality }
  })
}

async function chooseView(view: "table" | "filmstrip" | "grid") {
  if (viewShown() === view) return
  const user = userEvent.setup()
  await user.click(screen.getByRole("button", { name: m.review_display() }))
  const label = view === "table" ? m.review_view_table() : view === "filmstrip" ? m.review_view_filmstrip() : m.review_view_grid()
  await user.click(await screen.findByRole("menuitemradio", { name: label }))
  await waitFor(() => expect(viewShown()).toBe(view))
  // Keys go to the page, as after a click on the frames.
  act(() => (document.activeElement as HTMLElement | null)?.blur())
}

describe("Review list heights (PIX-FR-10, PIX-AC-15)", () => {
  it("cycles about 8 rows, the one-line strip and full height with T, back to the last dragged height", async () => {
    setReviewPrefs({ rowsHeightPx: 300 })
    await renderReview()
    expect(listHeight()).toBe("rows")
    press("t")
    expect(listHeight()).toBe("strip")
    // The strip shows the current frame alone.
    expect(listed()).toEqual([nameOf(1)])
    press("t")
    expect(listHeight()).toBe("full")
    press("t")
    expect(listHeight()).toBe("rows")
    expect(document.querySelector<HTMLElement>("[data-workspace-list]")!.style.getPropertyValue("--workspace-list-h")).toBe("300px")
  })

  it("cycles the same way from the toolbar control", async () => {
    await renderReview()
    const control = screen.getByRole("button", { name: m.review_cmd_height() })
    const user = userEvent.setup()
    await user.click(control)
    expect(listHeight()).toBe("strip")
    await user.click(control)
    expect(listHeight()).toBe("full")
    await user.click(control)
    expect(listHeight()).toBe("rows")
  })

  it("remembers the rows height the separator sets", async () => {
    await renderReview()
    const handle = screen.getByRole("separator")
    act(() => handle.focus())
    fireEvent.keyDown(handle, { key: "ArrowDown" })
    await waitFor(() => expect(JSON.parse(localStorage.getItem("platevault.review")!).rowsHeightPx).toBeGreaterThan(ROWS_DEFAULT_PX))
  })
})

describe("Review frame names (STO-IMP-FR-07)", () => {
  it("names the tokens a frame's name left out beside it in the table", async () => {
    await renderReview({
      prepare: (h) => {
        h.frames[1]!.display = { ...h.frames[1]!.display, name: "M42/light", omitted: ["filter"] }
      },
    })
    const table = await screen.findByRole("table")
    await waitFor(() => expect(within(table).getByRole("row", { name: /M42\/light/ })).toHaveTextContent(`M42/light · ${m.naming_left_out_tokens({ tokens: "filter" })}`))
    expect(within(table).getByRole("row", { name: new RegExp(nameOf(1).replace(".", "\\.")) })).not.toHaveTextContent("·")
  })
})

describe("Review name presets (PIX-FR-16, PIX-AC-17)", () => {
  it("labels each token preset by its real tokens and promises no frame number", async () => {
    await renderReview()
    const user = userEvent.setup()
    await user.click(screen.getByRole("button", { name: m.review_display() }))
    for (const label of ["Filter, night", "Target, filter, exposure", "Night, camera, gain, temperature"]) {
      expect(await screen.findByRole("menuitemradio", { name: label })).toBeInTheDocument()
    }
  })

  it("re-reads the list with the chosen template, renames nothing, remembers it and shows the full path on hover", async () => {
    const { view } = await renderReview()
    const user = userEvent.setup()
    const table = await screen.findByRole("table")
    const path = (n: number) => `/Volumes/Captures/2026-10-12/${nameOf(n)}`
    await user.hover(within(table).getByText(nameOf(1)))
    expect(within(table).getByText(nameOf(1))).toHaveAttribute("title", path(1))
    await user.click(screen.getByRole("button", { name: m.review_display() }))
    await user.click(await screen.findByRole("menuitemradio", { name: m.review_name_target_filter() }))
    const template = "{target}_{filter}_{exposure}"
    await waitFor(() => expect(within(table).getAllByText(template)).toHaveLength(6))
    // The library adds no frame number: every name is the template's, and each row keeps its own path.
    const names = within(table).getAllByText(template)
    await user.hover(names[1]!)
    expect(names[1]).toHaveAttribute("title", path(2))
    expect(host.calls.some((c) => c.command === "pix_session_review_list" && JSON.stringify((c.args as { names: unknown }).names) === JSON.stringify({ kind: "tokens", template }))).toBe(true)
    expect(host.calls.filter((c) => /rename|mark/.test(c.command))).toEqual([])
    expect(JSON.parse(localStorage.getItem("platevault.review")!).namePreset).toBe("target_filter")
    view.unmount()
    reloadReviewPrefs()
    mountReview()
    expect(await screen.findAllByText(template)).toHaveLength(6)
  })
})

describe("Review filters (D-W14)", () => {
  it("opens on Unreviewed while frames are unreviewed, so a ⌘A mark never re-marks decided frames (J37 S6)", async () => {
    await renderReview({ marked: 2, opening: true })
    await waitFor(() => expect(listed()).toEqual([nameOf(3), nameOf(4), nameOf(5), nameOf(6)]))
  })

  it("opens on All when no frame is unreviewed", async () => {
    await renderReview({ marked: 6, opening: true })
    await waitFor(() => expect(listed()).toHaveLength(6))
  })

  it("filters to All, Picked, Rejected and Unreviewed with ⌥1 to ⌥4, and the filter reads its choice", async () => {
    await renderReview({ marked: 2 })
    // Frame 3 reads Rejected.
    press("j")
    press("j")
    press("x", { shift: true })
    await waitFor(() => expect(marksSent()).toEqual([{ assetId: "asset-3", quality: "unusable" }]))

    press("3", { alt: true, code: "Digit3" })
    await waitFor(() => expect(listed()).toEqual([nameOf(3)]))
    expect(screen.getByRole("button", { name: new RegExp(m.review_rejected()) })).toBeInTheDocument()
    press("2", { alt: true, code: "Digit2" })
    await waitFor(() => expect(listed()).toEqual([nameOf(1), nameOf(2)]))
    press("4", { alt: true, code: "Digit4" })
    await waitFor(() => expect(listed()).toEqual([nameOf(4), nameOf(5), nameOf(6)]))
    press("1", { alt: true, code: "Digit1" })
    await waitFor(() => expect(listed()).toHaveLength(6))
  })
})

describe.each(["table", "filmstrip", "grid"] as const)("Review hotkeys in the %s (PIX-FR-13)", (view) => {
  beforeEach(async () => {
    await renderReview()
    await chooseView(view)
  })

  it("cycles table, filmstrip and grid with V from every view", async () => {
    const cycle = { table: "filmstrip", filmstrip: "grid", grid: "table" } as const
    let expected: typeof view = view
    for (let count = 0; count < 3; count += 1) {
      expected = cycle[expected]
      press("v")
      await waitFor(() => expect(viewShown()).toBe(expected))
      await expectCurrent(1)
      expect(listed()).toHaveLength(6)
    }
  })

  it("does not handle G so the shell may start its go-to sequence", () => {
    const event = new KeyboardEvent("keydown", { key: "g", bubbles: true, cancelable: true })
    document.activeElement?.dispatchEvent(event)
    expect(event.defaultPrevented).toBe(false)
  })

  it("steps with J, K and the arrows", async () => {
    press("j")
    await expectCurrent(2)
    press("k")
    await expectCurrent(1)
    press("ArrowRight")
    await expectCurrent(2)
    press("ArrowLeft")
    await expectCurrent(1)
    // ↓ steps a grid row (7 columns fit 1200 px), held at the end; elsewhere one frame.
    press("ArrowDown")
    await expectCurrent(view === "grid" ? 6 : 2)
  })

  it("marks with P, X and U and advances after each while auto-advance is on", async () => {
    press("p")
    await expectCurrent(2)
    press("x")
    await expectCurrent(3)
    press("u")
    await expectCurrent(4)
    expect(marksSent()).toEqual([
      { assetId: "asset-1", quality: "usable" },
      { assetId: "asset-2", quality: "unusable" },
      { assetId: "asset-3", quality: "unreviewed" },
    ])
    expect(viewShown()).toBe(view)
  })

  it("advances on Shift+P and Shift+X even with auto-advance off, and stays on P and X", async () => {
    act(() => setReviewPrefs({ autoAdvance: false }))
    press("p")
    await waitFor(() => expect(marksSent()).toHaveLength(1))
    await expectCurrent(1)
    press("x")
    await waitFor(() => expect(marksSent()).toHaveLength(2))
    await expectCurrent(1)
    press("P", { shift: true })
    await expectCurrent(2)
    press("X", { shift: true })
    await expectCurrent(3)
    expect(marksSent().map((s) => s.quality)).toEqual(["usable", "unusable", "usable", "unusable"])
  })

  it("toggles zoom, fullscreen, compare and the corner inspector", async () => {
    // The grid fills the workspace, so its stage is the fullscreen one.
    if (view === "grid") {
      press("f")
      await screen.findByRole("dialog", { name: m.review_cmd_fullscreen() })
    }
    const plate = () => document.querySelector("[data-workspace-pane='current'] [data-plate]")
    await waitFor(() => expect(plate()).not.toBeNull())
    press("z")
    await waitFor(() => expect(plate()?.getAttribute("aria-label")).toContain(ZOOM_LABEL["1"]))
    press("z")
    await waitFor(() => expect(plate()?.getAttribute("aria-label")).toContain(ZOOM_LABEL.fit))

    press("c")
    await waitFor(() => expect(document.querySelector("[data-workspace-pane='reference']")).not.toBeNull())
    press("c")
    await waitFor(() => expect(document.querySelector("[data-workspace-pane='reference']")).toBeNull())

    press("i", { mod: true })
    expect(await screen.findByRole("group", { name: m.review_corners_group({ label: nameOf(1) }) })).toBeInTheDocument()
    press("i", { mod: true })
    await waitFor(() => expect(screen.queryByRole("group", { name: m.review_corners_group({ label: nameOf(1) }) })).toBeNull())

    if (view !== "grid") {
      press("f")
      expect(await screen.findByRole("dialog", { name: m.review_cmd_fullscreen() })).toBeInTheDocument()
    }
    press("f")
    await waitFor(() => expect(screen.queryByRole("dialog", { name: m.review_cmd_fullscreen() })).toBeNull())
    expect(viewShown()).toBe(view)
  })

  it("toggles the current frame with Space, selects all shown with ⌘A, and asks before marking that selection", async () => {
    press(" ")
    expect(statusLine()).toContain(m.status_bar_selected({ count: 1 }))
    press("Escape")
    await waitFor(() => expect(statusLine()).not.toContain(m.status_bar_selected({ count: 1 })))

    press("a", { mod: true })
    expect(statusLine()).toContain(m.status_bar_selected({ count: 6 }))
    press("x")
    const said = { count: 6, n: 6, quality: m.status_unusable() }
    const dialog = await screen.findByRole("alertdialog", { name: m.review_bulk_mark_title(said) })
    expect(marksSent()).toEqual([])
    await userEvent.setup().click(within(dialog).getByRole("button", { name: m.store_label_mark_frames(said) }))
    await waitFor(() => expect(marksSent()).toHaveLength(6))
    expect(new Set(marksSent().map((s) => s.quality))).toEqual(new Set(["unusable"]))
    expect(statusLine()).toContain(m.status_bar_selected({ count: 6 }))
    expect(viewShown()).toBe(view)
  })

  it("filters with ⌥4 and keeps the view", async () => {
    press("p")
    await expectCurrent(2)
    press("4", { alt: true, code: "Digit4" })
    await waitFor(() => expect(listed()).not.toContain(nameOf(1)))
    expect(viewShown()).toBe(view)
  })
})

describe.each(["table", "filmstrip", "grid"] as const)("Review long list in the %s (PIX-AC-22)", (view) => {
  const total = 80

  it("renders only its visible part, while ⌘A selects every frame and stepping reaches the last", { timeout: 60_000 }, async () => {
    await renderReview({ count: total })
    await chooseView(view)
    const shown = listed().length
    expect(shown).toBeGreaterThan(0)
    expect(shown).toBeLessThan(total)

    press("a", { mod: true })
    expect(statusLine()).toContain(m.status_bar_selected({ count: total }))

    // J steps one frame in every view, so the current frame covers the whole list, not the mounted part.
    for (let n = 1; n < total; n += 1) press("j")
    await expectCurrent(total)
    expect(listed().length).toBeLessThan(total)
  })
})

describe("Review views share one list (PIX-FR-11, PIX-AC-16)", () => {
  it("keeps focus on the current frame when V cycles away from a focused thumbnail or row", async () => {
    await renderReview()
    press("j")
    press("j")
    press("v")
    press("v")
    await waitFor(() => expect(viewShown()).toBe("grid"))
    const thumb = document.querySelector<HTMLElement>('[data-frame-thumbnails] [data-frame-id="asset-3"]')!
    expect(thumb).toHaveAttribute("aria-current", "true")
    act(() => thumb.focus())
    press("v")
    await waitFor(() => expect(viewShown()).toBe("table"))
    await waitFor(() => expect(document.activeElement).toBe(document.querySelector('[data-workspace-list] tr[aria-current="true"]')))
    expect(document.activeElement?.textContent).toContain(nameOf(3))
    press("v")
    await waitFor(() => expect(viewShown()).toBe("filmstrip"))
    await waitFor(() => expect(document.activeElement).toBe(document.querySelector('[data-frame-thumbnails] [data-frame-id="asset-3"]')))
  })

  it("keeps the selection, current frame, filter and sort across the table, filmstrip and grid", async () => {
    await renderReview()
    press("j")
    press(" ")
    press("j")
    press(" ")
    expect(statusLine()).toContain(m.status_bar_selected({ count: 2 }))
    // Sort by Frame, descending: the list's order in every view.
    const user = userEvent.setup()
    await user.click(screen.getByRole("button", { name: new RegExp(`^${m.review_col_frame()}`) }))
    await user.click(screen.getByRole("button", { name: new RegExp(`^${m.review_col_frame()}`) }))
    const order = listed()
    expect(order[0]).toBe(nameOf(6))

    press("v")
    press("v")
    await waitFor(() => expect(viewShown()).toBe("grid"))
    expect(listed()).toEqual(order)
    expect(document.querySelector('[data-frame-id="asset-2"]')).toHaveAttribute("aria-pressed", "true")
    expect(document.querySelector('[data-frame-id="asset-3"]')).toHaveAttribute("aria-current", "true")

    // A mark on the two selected frames, from the grid.
    press("x")
    await waitFor(() =>
      expect(marksSent()).toEqual([
        { assetId: "asset-2", quality: "unusable" },
        { assetId: "asset-3", quality: "unusable" },
      ]),
    )

    expect(listed()).toEqual(order)
    press("v")
    await waitFor(() => expect(viewShown()).toBe("table"))
    press("v")
    await waitFor(() => expect(viewShown()).toBe("filmstrip"))
    press("v")
    await waitFor(() => expect(viewShown()).toBe("grid"))
    expect(listed()).toEqual(order)
    expect(document.querySelector('[data-frame-id="asset-2"]')).toHaveAttribute("aria-pressed", "true")
    expect(statusLine()).toContain(m.status_bar_selected({ count: 2 }))
  })
})

describe("Review opened again (J22 S13)", () => {
  it("rejects a frame, leaves Review, reopens it and picks the same frame again", async () => {
    const { view } = await renderReview()
    press("x")
    await waitFor(() => expect(marksSent()).toEqual([{ assetId: "asset-1", quality: "unusable" }]))
    view.unmount()
    mountReview()
    // It reopens on Unreviewed, which hides the rejected frame: show All to find it again.
    await waitFor(() => expect(caption()).not.toBe(""))
    press("1", { alt: true, code: "Digit1" })
    await waitFor(() => expect(caption()).toContain(nameOf(1)))
    await expectCurrent(1)
    press("p")
    await waitFor(() =>
      expect(marksSent()).toEqual([
        { assetId: "asset-1", quality: "unusable" },
        { assetId: "asset-1", quality: "usable" },
      ]),
    )
  })
})

describe("Review frame menu (J22 S11b)", () => {
  const row = (n: number) => document.querySelector<HTMLElement>(`[data-workspace-list] tbody tr[data-row="asset-${n}"]`)!

  it("offers the three library marks and Compare, and a mark names the frame it was opened on", async () => {
    await renderReview()
    fireEvent.contextMenu(row(3))
    const items = await screen.findAllByRole("menuitem")
    expect(items.map((i) => i.textContent?.replace(/\s*[A-Z⌘⇧⌥↩]*$/u, "").trim())).toEqual(
      expect.arrayContaining([m.review_cmd_usable(), m.review_cmd_unusable(), m.review_cmd_unreviewed(), m.review_compare_with_current()]),
    )
    expect(items).toHaveLength(4)
    await userEvent.setup().click(screen.getByRole("menuitem", { name: new RegExp(`^${m.review_cmd_unusable()}`) }))
    await waitFor(() => expect(marksSent()).toEqual([{ assetId: "asset-3", quality: "unusable" }]))
  })
})

describe("Review marks survive a relaunch (J22 S16)", () => {
  it("reads an X mark back after reopening with no draft kept, and P replaces it at the new revision", async () => {
    const { view } = await renderReview()
    press("x")
    await waitFor(() => expect(marksSent()).toEqual([{ assetId: "asset-1", quality: "unusable" }]))
    view.unmount()
    // A relaunch: the query cache and every stored preference are gone; only the library keeps the mark.
    localStorage.clear()
    mountReview()
    // It reopens on Unreviewed, which hides the rejected frame: show All to find it again.
    await waitFor(() => expect(caption()).not.toBe(""))
    press("1", { alt: true, code: "Digit1" })
    await waitFor(() => expect(caption()).toContain(nameOf(1)))
    await waitFor(() => expect(statusLine()).toContain(m.flow_frames_unreviewed({ count: 5 })))
    expect(host.frames[0]!.asset.quality).toBe("unusable")
    expect(localStorage.length).toBe(0)
    // What Review shows for the frame, not only what the host stored.
    const frameRow = () => document.querySelector<HTMLElement>('[data-workspace-list] tbody tr[data-row="asset-1"]')!
    await waitFor(() => expect(within(frameRow()).getByText(m.review_rejected())).toBeInTheDocument())
    press("p")
    await waitFor(() => expect(revisionsSent().at(-1)).toEqual({ assetId: "asset-1", decisionRevision: 2, quality: "usable" }))
    expect(host.frames[0]!.asset.quality).toBe("usable")
    await waitFor(() => expect(within(frameRow()).getByText(m.review_picked())).toBeInTheDocument())
  })
})

describe("Review refusals and sources", () => {
  it("keeps the current frame and says why when the library refuses a stale mark", async () => {
    await renderReview()
    // Another window marked frame 1 since this list was read.
    host.frames[0] = { ...host.frames[0]!, asset: { ...host.frames[0]!.asset, decisionRevision: 7 } }
    const reads = commandsSent(host, "pix_session_review_list").length
    press("p")
    expect(await screen.findByText(m.action_failure_conflict())).toBeInTheDocument()
    await expectCurrent(1)
    // The list is read again, so the next mark names the current revision.
    await waitFor(() => expect(commandsSent(host, "pix_session_review_list").length).toBeGreaterThan(reads))
    press("p")
    await expectCurrent(2)
  })

  /** The Undo of the last notice that offers one: the toaster is not mounted, so the test presses what the notice carries. */
  const undoNotice = () => {
    const shown = toasts.mock.calls.map((c) => c[0] as { message: string; action?: { id: string; run: () => void } }).filter((t) => t.action?.id === "undo")
    return shown[shown.length - 1]
  }

  it("marks at once and Undo puts the frame back to its prior quality (063 FR-029)", async () => {
    await renderReview()
    press("x")
    expect(screen.queryByRole("alertdialog")).toBeNull()
    await waitFor(() => expect(marksSent()).toEqual([{ assetId: "asset-1", quality: "unusable" }]))
    await waitFor(() => expect(undoNotice()).toBeDefined())
    act(() => undoNotice()!.action!.run())
    await waitFor(() =>
      expect(marksSent()).toEqual([
        { assetId: "asset-1", quality: "unusable" },
        { assetId: "asset-1", quality: "unreviewed" },
      ]),
    )
    expect(host.frames[0]!.quality).toBe("unreviewed")
  })

  it("does not undo a frame another view has since marked, even to the same quality", async () => {
    const client = createQueryClient()
    await renderReview({ client })
    press("x")
    await waitFor(() => expect(undoNotice()).toBeDefined())
    // Another view marked frame 1 unusable again: same quality, newer revision.
    host.frames[0] = { ...host.frames[0]!, asset: { ...host.frames[0]!.asset, decisionRevision: host.frames[0]!.asset.decisionRevision + 3 } }
    await act(async () => {
      await client.invalidateQueries()
    })
    await waitFor(() => expect(commandsSent(host, "pix_session_review_list").length).toBeGreaterThan(1))
    act(() => undoNotice()!.action!.run())
    await new Promise((r) => setTimeout(r, 50))
    expect(marksSent()).toEqual([{ assetId: "asset-1", quality: "unusable" }])
    expect(host.frames[0]!.quality).toBe("unusable")
  })

  it("undoes the mark to the quality the frame held when its write ran, with two marks queued", async () => {
    await renderReview()
    host.markDelayMs = 20
    press("p")
    press("k")
    press("u")
    await waitFor(() => expect(marksSent().map((s) => s.quality)).toEqual(["usable", "unreviewed"]))
    await waitFor(() => expect(toasts.mock.calls.filter((c) => (c[0] as { action?: { id: string } }).action?.id === "undo")).toHaveLength(2))
    // Undo the second mark (U): the frame was Usable when it ran.
    act(() => undoNotice()!.action!.run())
    await waitFor(() => expect(marksSent().map((s) => s.quality)).toEqual(["usable", "unreviewed", "usable"]))
  })

  it("offers Undo on a mark that asked first, for every frame it wrote", async () => {
    await renderReview()
    press("a", { mod: true })
    press("x")
    const dialog = await screen.findByRole("alertdialog", { name: m.review_bulk_mark_title({ count: 6, n: 6, quality: m.status_unusable() }) })
    await userEvent.setup().click(within(dialog).getByRole("button", { name: m.store_label_mark_frames({ count: 6, n: 6, quality: m.status_unusable() }) }))
    await waitFor(() => expect(marksSent()).toHaveLength(6))
    await waitFor(() => expect(undoNotice()).toBeDefined())
    act(() => undoNotice()!.action!.run())
    await waitFor(() => expect(marksSent()).toHaveLength(12))
    expect(new Set(marksSent().slice(6).map((s) => s.quality))).toEqual(new Set(["unreviewed"]))
  })

  it("says the record changed when the library refuses an Undo, and reads the list again", async () => {
    await renderReview()
    press("x")
    await waitFor(() => expect(undoNotice()).toBeDefined())
    // Another window changed frame 1's revision, not its quality.
    host.frames[0] = { ...host.frames[0]!, asset: { ...host.frames[0]!.asset, decisionRevision: 9 } }
    const reads = commandsSent(host, "pix_session_review_list").length
    act(() => undoNotice()!.action!.run())
    await waitFor(() => expect(toasts).toHaveBeenCalledWith({ message: m.action_failure_conflict() }))
    await waitFor(() => expect(commandsSent(host, "pix_session_review_list").length).toBeGreaterThan(reads))
  })

  it("keeps restoring the other frames when one frame's Undo is refused as stale", async () => {
    await renderReview()
    press("a", { mod: true })
    press("x")
    const dialog = await screen.findByRole("alertdialog", { name: m.review_bulk_mark_title({ count: 6, n: 6, quality: m.status_unusable() }) })
    await userEvent.setup().click(within(dialog).getByRole("button", { name: m.store_label_mark_frames({ count: 6, n: 6, quality: m.status_unusable() }) }))
    await waitFor(() => expect(marksSent()).toHaveLength(6))
    await waitFor(() => expect(undoNotice()).toBeDefined())
    // Another window changed frame 1; the host is ahead of this window's cache.
    host.frames[0] = { ...host.frames[0]!, asset: { ...host.frames[0]!.asset, decisionRevision: host.frames[0]!.asset.decisionRevision + 5 } }
    act(() => undoNotice()!.action!.run())
    await waitFor(() => expect(toasts).toHaveBeenCalledWith({ message: m.action_failure_conflict() }))
    // Frame 1 keeps the other window's change; the other five go back.
    expect(host.frames[0]!.quality).toBe("unusable")
    expect(host.frames.slice(1).every((f) => f.quality === "unreviewed")).toBe(true)
  })

  it("names an offline frame's reason on the stage and on its thumbnail", async () => {
    host = installReviewHost()
    const offline = host.frames[0]!
    host.frames[0] = { ...offline, asset: { ...offline.asset, availability: "offline" }, state: { ...offline.state, availability: "offline" } }
    render(
      <QueryClientProvider client={createQueryClient()}>
        <SessionReview sessionId={SESSION_ID} onFinished={vi.fn()} readOnly={null} />
      </QueryClientProvider>,
    )
    await waitFor(() => expect(caption()).toContain(nameOf(1)))
    expect(within(document.querySelector<HTMLElement>("[data-workspace-pane='current']")!).getByText(m.status_offline(), { exact: false })).toBeInTheDocument()
    expect(commandsSent(host, "pix_open_frame")).toEqual([])
    press("v")
    expect(await screen.findByRole("button", { name: `${nameOf(1)}, ${m.status_unreviewed()}, ${m.status_offline()}` })).toBeInTheDocument()
  })

  it("words the review in Portuguese", async () => {
    setLocale("pt-BR")
    await renderReview()
    // The toolbar names its controls from the pt-BR catalogue.
    expect(screen.getByRole("button", { name: "Alternar altura da tabela" })).toBeInTheDocument()
    expect(screen.getByRole("button", { name: m.review_display() })).toBeInTheDocument()
  })
})

describe("Finish review (409cm.6)", () => {
  it("is unavailable while a frame is Unreviewed, and ⌘↩ sends nothing then", async () => {
    const { onFinished } = await renderReview({ marked: 5 })
    press("Enter", { mod: true })
    expect(commandsSent(host, "pix_finish_review")).toEqual([])
    expect(onFinished).not.toHaveBeenCalled()
  })

  it("runs only the Review step's own action at the read grouping revision, then hands over", async () => {
    const { onFinished } = await renderReview({ marked: 6 })
    press("Enter", { mod: true })
    await waitFor(() => expect(onFinished).toHaveBeenCalledTimes(1))
    expect(commandsSent(host, "pix_finish_review").map((c) => c.args)).toEqual([{ sessionId: SESSION_ID, expectedGroupingRevision: 4 }])
    // Nothing of another step: no Target or Rig confirmation, no other write (the run list is read to find a live
    // measurement; the open is Review's observation of its frames, PIX-AC-10).
    expect(new Set(host.calls.map((c) => c.command))).toEqual(new Set(["pix_open_session_review", "pix_session_review_list", "pix_list_measurement_runs", "pix_open_frame", "pix_preview_tile", "pix_finish_review"]))
  })

  it("does not hand over when the grouping changed since the list was read", async () => {
    const { onFinished } = await renderReview({ marked: 6 })
    host.groupingRevision = 5
    press("Enter", { mod: true })
    expect(await screen.findByText(m.action_failure_conflict())).toBeInTheDocument()
    expect(onFinished).not.toHaveBeenCalled()
  })

  it("re-reads the list after a conflict, so the retry names the new grouping revision", async () => {
    const { onFinished } = await renderReview({ marked: 6 })
    host.groupingRevision = 5
    press("Enter", { mod: true })
    expect(await screen.findByText(m.action_failure_conflict())).toBeInTheDocument()
    await waitFor(() => expect(commandsSent(host, "pix_session_review_list").length).toBeGreaterThan(1))
    press("Enter", { mod: true })
    await waitFor(() => expect(onFinished).toHaveBeenCalledTimes(1))
    expect(commandsSent(host, "pix_finish_review").map((c) => c.args.expectedGroupingRevision)).toEqual([4, 5])
  })

  it("names the new grouping revision on a retry when a mark saved while the conflict's list read was under way", async () => {
    const { onFinished } = await renderReview({ marked: 6 })
    host.groupingRevision = 5
    const releases = [0, 1].map(() => {
      let release!: () => void
      host.listHolds.push(new Promise<void>((resolve) => (release = resolve)))
      return release
    })
    press("Enter", { mod: true })
    await waitFor(() => expect(commandsSent(host, "pix_finish_review")).toHaveLength(1))
    press("x")
    await waitFor(() => expect(marksSent()).toHaveLength(1))
    // The mark dropped the conflict's read and started another; the conflict shows while that one is still unanswered.
    const button = await screen.findByRole("button", { name: new RegExp(m.stepflow_finish_review()) })
    await waitFor(() => expect(button).not.toHaveAttribute("aria-disabled", "true"))
    press("Enter", { mod: true })
    releases.forEach((release) => release())
    await waitFor(() => expect(onFinished).toHaveBeenCalledTimes(1))
    expect(commandsSent(host, "pix_finish_review").map((c) => c.args.expectedGroupingRevision)).toEqual([4, 5])
    expect(marksSent()).toEqual([{ assetId: "asset-1", quality: "unusable" }])
  })

  it("is disabled while Finish review is in flight, and two presses send one call", async () => {
    let release!: () => void
    const { onFinished } = await renderReview({ marked: 6 })
    host.finishHold = new Promise((resolve) => {
      release = resolve
    })
    press("Enter", { mod: true })
    press("Enter", { mod: true })
    const button = await screen.findByRole("button", { name: new RegExp(m.stepflow_finish_review()) })
    await waitFor(() => expect(button).toHaveAttribute("aria-disabled", "true"))
    expect(commandsSent(host, "pix_finish_review")).toHaveLength(1)
    act(() => release())
    await waitFor(() => expect(onFinished).toHaveBeenCalledTimes(1))
  })
})

describe("Review read-only while intake's Review step is locked (astro-plan-ocyuc.11)", () => {
  it("P, X, U, their Shift variants and ⌘↩ send nothing, and every mark and Finish review names the reason", async () => {
    // The reason is the host's: intake names the step to confirm first.
    const reason = m.stepflow_finish_first({ step: m.sessions_column_target() })
    const { onFinished } = await renderReview({ marked: 6, readOnly: { reason } })
    for (const key of ["p", "x", "u"]) press(key)
    press("p", { shift: true })
    press("x", { shift: true })
    press("Enter", { mod: true })
    // Viewing goes on: J moves to the next frame.
    press("j")
    await expectCurrent(2)
    expect(commandsSent(host, "pix_session_review_mark")).toEqual([])
    expect(commandsSent(host, "pix_finish_review")).toEqual([])
    expect(onFinished).not.toHaveBeenCalled()
    const finish = m.stepflow_finish_review()
    expect(screen.getByRole("button", { name: finish })).toHaveAccessibleDescription(`${finish} · ${reason}`)
    // The palette carries the same reason on each mark and on Finish review.
    const unavailable = Object.fromEntries((palette?.("Review") ?? []).map((c) => [c.label, c.unavailable]))
    for (const label of [m.review_cmd_usable(), m.review_cmd_unusable(), m.review_cmd_unreviewed(), finish]) expect(unavailable[label]).toBe(reason)
    expect(unavailable[m.review_cmd_next()]).toBeUndefined()
  })

  it("keeps a ⌘A selection's marks unavailable without asking, and names the lock in fullscreen, which covers the step footer", async () => {
    const reason = m.stepflow_finish_first({ step: m.sessions_column_rig() })
    await renderReview({ readOnly: { reason } })
    press("a", { mod: true })
    expect(statusLine()).toContain(m.status_bar_selected({ count: 6 }))
    press("p")
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument()
    expect(commandsSent(host, "pix_session_review_mark")).toEqual([])
    press("Escape")
    press("f")
    const bar = await screen.findByRole("dialog", { name: m.review_cmd_fullscreen() })
    expect(within(bar).getByText(`${m.stepflow_read_only()} · ${reason}`)).toBeInTheDocument()
    expect(within(bar).getByRole("button", { name: m.review_cmd_usable() })).toHaveAccessibleDescription(`${m.review_cmd_usable()} · ${reason}`)
  })
})

describe("Review marks in flight", () => {
  it("shows Saving on the frame's quality cell until its mark answers", async () => {
    await renderReview()
    let release!: () => void
    host.hold = new Promise((resolve) => {
      release = resolve
    })
    press("p")
    expect(await screen.findByText("Saving")).toBeInTheDocument()
    act(() => release())
    await waitFor(() => expect(screen.queryByText("Saving")).toBeNull())
  })

  it("keeps one queue when the Name preset changes between a mark and the next on one frame", async () => {
    await renderReview()
    act(() => setReviewPrefs({ autoAdvance: false }))
    let release!: () => void
    host.hold = new Promise((resolve) => {
      release = resolve
    })
    press("p")
    await waitFor(() => expect(marksSent()).toHaveLength(1))
    act(() => setReviewPrefs({ namePreset: "target_filter" }))
    expect(await screen.findAllByText("{target}_{filter}_{exposure}")).toHaveLength(6)
    press("x")
    act(() => release())
    await waitFor(() => expect(revisionsSent()).toHaveLength(2))
    expect(revisionsSent()).toEqual([
      { assetId: "asset-1", decisionRevision: 1, quality: "usable" },
      { assetId: "asset-1", decisionRevision: 2, quality: "unusable" },
    ])
  })

  it("names the revision the first mark recorded when U follows P on one frame at once", async () => {
    await renderReview()
    act(() => setReviewPrefs({ autoAdvance: false }))
    press("p")
    press("u")
    await waitFor(() => expect(revisionsSent()).toHaveLength(2))
    expect(revisionsSent()).toEqual([
      { assetId: "asset-1", decisionRevision: 1, quality: "usable" },
      { assetId: "asset-1", decisionRevision: 2, quality: "unreviewed" },
    ])
    expect(screen.queryByText(m.action_failure_conflict())).toBeNull()
  })

  it("keeps the frame the user moved to while a mark was under way", async () => {
    await renderReview()
    let release!: () => void
    host.hold = new Promise((resolve) => {
      release = resolve
    })
    press("p")
    press("j")
    press("j")
    await expectCurrent(3)
    act(() => release())
    await waitFor(() => expect(marksSent()).toEqual([{ assetId: "asset-1", quality: "usable" }]))
    await waitFor(() => expect(statusLine()).toContain(m.flow_frames_unreviewed({ count: 5 })))
    await expectCurrent(3)
  })

  it("names the frame a single mark could not save, and how many frames are marked", async () => {
    await renderReview()
    // Another window marked frame 1 since this list was read.
    host.frames[0] = { ...host.frames[0]!, asset: { ...host.frames[0]!.asset, decisionRevision: 9 } }
    press("p")
    expect(await screen.findByText(m.action_failure_conflict())).toBeInTheDocument()
    expect(toasts).toHaveBeenCalledWith({ message: "Could not mark M42_Ha_300s_0001.fits. 0 of 6 frames are marked." })
  })

  it("says how many frames a selection mark had marked when the library refused the rest", async () => {
    await renderReview()
    press(" ")
    press("j")
    press(" ")
    // Another window marked frame 2 since this list was read.
    host.frames[1] = { ...host.frames[1]!, asset: { ...host.frames[1]!.asset, decisionRevision: 9 } }
    press("x")
    expect(await screen.findByText(m.action_failure_conflict())).toBeInTheDocument()
    expect(toasts).toHaveBeenCalledWith(expect.objectContaining({ message: "Could not mark M42_Ha_300s_0002.fits. 1 of 6 frames are marked.", action: expect.objectContaining({ id: "undo" }) }))
  })

  it("counts a frame that was already marked once when a later frame of the selection is refused", async () => {
    // Frame 1 is already marked, five are unreviewed.
    await renderReview({ marked: 1 })
    press(" ")
    press("j")
    press(" ")
    // Another window marked frame 2 since this list was read.
    host.frames[1] = { ...host.frames[1]!, asset: { ...host.frames[1]!.asset, decisionRevision: 9 } }
    press("x")
    expect(await screen.findByText(m.action_failure_conflict())).toBeInTheDocument()
    expect(toasts).toHaveBeenCalledWith(expect.objectContaining({ message: "Could not mark M42_Ha_300s_0002.fits. 1 of 6 frames are marked." }))
  })
})

describe("Review batch marks under a filter", () => {
  it("advances past the batch, not to the first frame, when its answers take the marked frames out of the list", async () => {
    await renderReview()
    host.markDelayMs = 5
    press("4", { alt: true, code: "Digit4" })
    press("j")
    press("j")
    press(" ")
    press("j")
    press(" ")
    press("k")
    await expectCurrent(3)
    expect(statusLine()).toContain(m.status_bar_selected({ count: 2 }))
    press("p")
    await waitFor(() => expect(marksSent()).toEqual([
      { assetId: "asset-3", quality: "usable" },
      { assetId: "asset-4", quality: "usable" },
    ]))
    await waitFor(() => expect(listed()).toEqual([nameOf(1), nameOf(2), nameOf(5), nameOf(6)]))
    // Frame 5 is third in the Unreviewed list now.
    await expectCurrent(5, 3, 4)
  })
})

describe("Review command palette (FR-042)", () => {
  it("lists the open Review's commands with the same keys and unavailable reasons", async () => {
    await renderReview({ count: 2, marked: 2 })
    const commands = palette!("Review")
    expect(commands.map((command) => [command.label, command.shortcut])).toEqual(
      expect.arrayContaining([
        [m.review_cmd_next(), "J"],
        [m.review_cmd_previous(), "K"],
        [m.review_cmd_view(), "V"],
        [m.review_cmd_height(), "T"],
        [m.review_cmd_fullscreen(), "F"],
        [m.review_show_inspector(), "I"],
        [m.review_select_by_threshold_ellipsis(), undefined],
      ]),
    )
  })
})

describe("Review frame inspector (PIX-FR-02, PIX-FR-16, J22 S2, S5b)", () => {
  it("opens with I and the toolbar, shows the current frame's header metadata and full path, and follows the current frame", async () => {
    await renderReview()
    press("i")
    const inspector = await screen.findByRole("complementary", { name: m.review_frame_inspector() })
    expect(inspector.textContent).toContain(nameOf(1))
    expect(inspector.textContent).toContain(`/Volumes/Captures/2026-10-12/${nameOf(1)}`)
    expect(inspector.textContent).toContain("ASI2600MM")
    expect(inspector.textContent).toContain(m.session_filter())
    // Only the gain of frame 1 came from its file name, and it says so.
    expect(inspector.textContent?.split(m.review_from_file_name())).toHaveLength(2)
    expect(inspector.textContent).toContain(`100 (${m.review_from_file_name()})`)
    press("j")
    await waitFor(() => expect(inspector.textContent).toContain(`/Volumes/Captures/2026-10-12/${nameOf(2)}`))
    press("i")
    await waitFor(() => expect(screen.queryByRole("complementary", { name: m.review_frame_inspector() })).toBeNull())
    await userEvent.setup().click(screen.getByRole("button", { name: m.review_show_inspector() }))
    expect(await screen.findByRole("complementary", { name: m.review_frame_inspector() })).toBeTruthy()
  })
})

describe("Mark rest usable (PIX-FR-14, PIX-AC-20, J22)", () => {
  // It asks first, so every surface shows it with "…" (copy rule W2).
  const restButton = () => screen.getByRole("button", { name: `${m.review_mark_rest_usable()}…` })

  it("asks first naming the Unreviewed count, marks nothing on Cancel, then marks only the Unreviewed frames Usable", async () => {
    await renderReview({ marked: 2 })
    const user = userEvent.setup()
    const said = { count: 4, n: 4, quality: m.status_usable() }
    await user.click(restButton())
    const cancel = await screen.findByRole("alertdialog", { name: m.review_mark_rest_title(said) })
    await user.click(within(cancel).getByRole("button", { name: m.verb_cancel() }))
    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull())
    expect(marksSent()).toEqual([])

    await user.click(restButton())
    const confirm = await screen.findByRole("alertdialog", { name: m.review_mark_rest_title(said) })
    await user.click(within(confirm).getByRole("button", { name: m.store_label_mark_frames(said) }))
    await waitFor(() => expect(marksSent()).toEqual([3, 4, 5, 6].map((n) => ({ assetId: `asset-${n}`, quality: "usable" }))))
    await waitFor(() => expect(announcements).toHaveBeenCalledWith(m.review_announce_rest_usable({ count: 4 })))
    // Every frame is reviewed now: Finish review runs, and Mark rest usable says there is nothing left.
    await waitFor(() => expect(restButton()).toHaveAccessibleDescription(`${m.review_mark_rest_usable()} · ${m.review_mark_rest_none()}`))
    press("Enter", { mod: true })
    await waitFor(() => expect(commandsSent(host, "pix_finish_review")).toHaveLength(1))
  })

  // The reviewer's probe: one drifted frame (label Unreviewed, previous decision Unusable) and one never-reviewed frame.
  const drift = (h: ReviewHost) => {
    h.frames[0] = { ...h.frames[0]!, label: "unreviewed", quality: { changed_content: { previous: "unusable" } } } as ReviewHost["frames"][number]
  }

  it("marks only the never-reviewed frame, never a Changed content one (PIX-FR-14)", async () => {
    await renderReview({ count: 2, prepare: drift })
    const user = userEvent.setup()
    const said = { count: 1, n: 1, quality: m.status_usable() }
    await user.click(restButton())
    const confirm = await screen.findByRole("alertdialog", { name: m.review_mark_rest_title(said) })
    await user.click(within(confirm).getByRole("button", { name: m.store_label_mark_frames(said) }))
    await waitFor(() => expect(marksSent()).toEqual([{ assetId: "asset-2", quality: "usable" }]))
  })

  it("Finish names Unreviewed and Changed content as separate counts (LIB-FR-09)", async () => {
    await renderReview({ count: 2, prepare: drift })
    const finish = screen.getByRole("button", { name: m.stepflow_finish_review() })
    const description = finish.getAttribute("aria-describedby")
    const text = (description ? document.getElementById(description)?.textContent : "") || finish.getAttribute("title") || ""
    expect(text).toContain(m.flow_frames_unreviewed({ count: 1 }))
    expect(text).toContain(m.flow_frames_changed_content({ count: 1 }))
    expect(text).not.toContain(m.flow_frames_unreviewed({ count: 2 }))
  })

  it("is unavailable when no frame is Unreviewed, in the status line and the palette", async () => {
    await renderReview({ marked: 6 })
    const label = m.review_mark_rest_usable()
    expect(restButton()).toHaveAccessibleDescription(`${label} · ${m.review_mark_rest_none()}`)
    const unavailable = Object.fromEntries((palette?.("Review") ?? []).map((c) => [c.label, c.unavailable]))
    expect(unavailable[`${label}…`]).toBe(m.review_mark_rest_none())
  })

  it("is unavailable for the lock's reason while the Review step is read-only, and asks nothing", async () => {
    const reason = m.stepflow_finish_first({ step: m.sessions_column_target() })
    await renderReview({ readOnly: { reason } })
    const label = m.review_mark_rest_usable()
    expect(restButton()).toHaveAccessibleDescription(`${label} · ${reason}`)
    const unavailable = Object.fromEntries((palette?.("Review") ?? []).map((c) => [c.label, c.unavailable]))
    expect(unavailable[`${label}…`]).toBe(reason)
  })

  it("leaves a frame rejected while the dialog was open, marks the rest and says how many it marked", async () => {
    const client = createQueryClient()
    await renderReview({ marked: 2, client })
    const user = userEvent.setup()
    const said = { count: 4, n: 4, quality: m.status_usable() }
    await user.click(restButton())
    const confirm = await screen.findByRole("alertdialog", { name: m.review_mark_rest_title(said) })
    // Frame 4 is rejected elsewhere and the list is read again while the dialog stays open.
    host.frames[3] = { ...host.frames[3]!, asset: { ...host.frames[3]!.asset, decisionRevision: 9, quality: "unusable" }, label: "rejected", quality: "unusable" }
    await client.invalidateQueries({ queryKey: libraryKey("pixSessionReviewList", SESSION_ID) })
    await user.click(within(confirm).getByRole("button", { name: m.store_label_mark_frames(said) }))
    await waitFor(() => expect(marksSent().map((x) => x.assetId)).toEqual(["asset-3", "asset-5", "asset-6"]))
    expect(host.frames[3]!.label).toBe("rejected")
    await waitFor(() => expect(announcements).toHaveBeenCalledWith(m.review_announce_rest_usable({ count: 3 })))
    expect(announcements).not.toHaveBeenCalledWith(m.review_announce_rest_usable({ count: 4 }))
    expect(toasts).toHaveBeenCalledWith({ message: m.review_mark_rest_changed({ count: 4, marked: 3 }) })
  })

  it("reads the session's intake again after a mark, so the step header's unreviewed count follows it (J22 S8)", async () => {
    const client = createQueryClient()
    const key = libraryKey("pixSessionIntake", SESSION_ID)
    client.setQueryData(key, { unreviewedFrames: 6 })
    await renderReview({ client })
    expect(client.getQueryState(key)?.isInvalidated).toBe(false)
    press("x")
    await waitFor(() => expect(marksSent()).toEqual([{ assetId: "asset-1", quality: "unusable" }]))
    await waitFor(() => expect(client.getQueryState(key)?.isInvalidated).toBe(true))
  })

  it("says how many frames it had marked when the library refused the rest", async () => {
    await renderReview({ marked: 2 })
    const user = userEvent.setup()
    // Another window marked frame 4 since this list was read.
    host.frames[3] = { ...host.frames[3]!, asset: { ...host.frames[3]!.asset, decisionRevision: 9 } }
    await user.click(restButton())
    const confirm = await screen.findByRole("alertdialog", { name: m.review_mark_rest_title({ count: 4, n: 4, quality: m.status_usable() }) })
    await user.click(within(confirm).getByRole("button", { name: m.store_label_mark_frames({ count: 4, n: 4, quality: m.status_usable() }) }))
    expect(await screen.findByText(m.action_failure_conflict())).toBeInTheDocument()
    expect(toasts).toHaveBeenCalledWith(expect.objectContaining({ message: "Could not mark M42_Ha_300s_0004.fits. 3 of 6 frames are marked.", action: expect.objectContaining({ id: "undo" }) }))
    expect(announcements).not.toHaveBeenCalledWith(m.review_announce_rest_usable({ count: 4 }))
  })
})

describe("Review select by threshold (PIX-FR-15, J22 S7a)", () => {
  // FWHM 2.8, 2.9, 3.0, 3.1, 3.2 px on frames 1-5; frame 6 has none.
  it("selects exactly the measured frames above the value, names the unmeasured one, and asks before a mark", async () => {
    await renderReview()
    const user = userEvent.setup()
    await user.click(screen.getByRole("button", { name: m.review_select_by_threshold_ellipsis() }))
    const dialog = await screen.findByRole("dialog", { name: m.review_select_by_threshold() })
    await user.type(within(dialog).getByRole("spinbutton"), "2.95")
    expect(dialog.textContent).toContain(m.review_frames_count({ count: 3 }))
    expect(dialog.textContent).toContain(m.status_not_measured())
    await user.click(within(dialog).getByRole("button", { name: m.review_select_frames({ count: 3 }) }))
    await waitFor(() => expect(screen.queryByRole("dialog", { name: m.review_select_by_threshold() })).toBeNull())
    expect(statusLine()).toContain(m.status_bar_selected({ count: 3 }))
    expect(announcements).toHaveBeenCalledWith(m.review_announce_threshold_above({ count: 3, metric: m.measure_metric_fwhm(), value: m.review_value_px({ value: "2.95" }) }))

    act(() => (document.activeElement as HTMLElement | null)?.blur())
    press("x")
    const said = { count: 3, n: 3, quality: m.status_unusable() }
    const confirm = await screen.findByRole("alertdialog", { name: m.review_bulk_mark_title(said) })
    await user.click(within(confirm).getByRole("button", { name: m.verb_cancel() }))
    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull())
    expect(marksSent()).toEqual([])
  })

  it("a plain click then a Shift-click on the last row picks the range by hand: a mark never asks", async () => {
    await renderReview()
    const user = userEvent.setup()
    const table = await screen.findByRole("table")
    await user.click(within(table).getByText(nameOf(1)))
    await user.keyboard("{Shift>}")
    await user.click(within(table).getByText(nameOf(6)))
    await user.keyboard("{/Shift}")
    expect(statusLine()).toContain(m.status_bar_selected({ count: 6 }))
    act(() => (document.activeElement as HTMLElement | null)?.blur())
    press("x")
    await waitFor(() => expect(marksSent().length).toBeGreaterThan(0))
    expect(screen.queryByRole("alertdialog")).toBeNull()
  })

  it("marks only the one frame a threshold selects, not the current frame, and asks first", async () => {
    await renderReview()
    const user = userEvent.setup()
    expect(currentId()).toBe("asset-1")
    await user.click(screen.getByRole("button", { name: m.review_select_by_threshold_ellipsis() }))
    const dialog = await screen.findByRole("dialog", { name: m.review_select_by_threshold() })
    await user.type(within(dialog).getByRole("spinbutton"), "3.15")
    await user.click(within(dialog).getByRole("button", { name: m.review_select_frames({ count: 1 }) }))
    await waitFor(() => expect(screen.queryByRole("dialog", { name: m.review_select_by_threshold() })).toBeNull())
    expect(currentId()).toBe("asset-1")

    act(() => (document.activeElement as HTMLElement | null)?.blur())
    const said = { count: 1, n: 1, quality: m.status_unusable() }
    press("x")
    const cancel = await screen.findByRole("alertdialog", { name: m.review_bulk_mark_title(said) })
    await user.click(within(cancel).getByRole("button", { name: m.verb_cancel() }))
    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull())
    expect(marksSent()).toEqual([])

    press("x")
    const confirm = await screen.findByRole("alertdialog", { name: m.review_bulk_mark_title(said) })
    await user.click(within(confirm).getByRole("button", { name: m.store_label_mark_frames(said) }))
    await waitFor(() => expect(marksSent()).toEqual([{ assetId: "asset-5", quality: "unusable" }]))
  })

  it("says the counts in one polite status region as the value changes, keeping focus in the field", async () => {
    await renderReview()
    const user = userEvent.setup()
    await user.click(screen.getByRole("button", { name: m.review_select_by_threshold_ellipsis() }))
    const dialog = await screen.findByRole("dialog", { name: m.review_select_by_threshold() })
    const input = within(dialog).getByRole("spinbutton")
    const status = within(dialog).getByRole("status")
    expect(status).toHaveAttribute("aria-live", "polite")
    await user.type(input, "2.95")
    expect(status.textContent).toContain(m.review_frames_count({ count: 3 }))
    expect(status.textContent).toContain(m.status_not_measured())
    await user.clear(input)
    await user.type(input, "3.15")
    expect(status.textContent).toContain(m.review_frames_count({ count: 1 }))
    expect(document.activeElement).toBe(input)
  })

  it("shows the source and unit, and compares an arcsecond cutoff through each frame's pixel scale", async () => {
    await renderReview()
    const user = userEvent.setup()
    await user.click(screen.getByRole("button", { name: m.review_select_by_threshold_ellipsis() }))
    const dialog = await screen.findByRole("dialog", { name: m.review_select_by_threshold() })
    expect(dialog.textContent).toContain(m.review_note_source_built_in())
    expect(within(dialog).getByRole("spinbutton", { name: m.fields_label_unit({ label: m.review_threshold_value(), unit: m.review_unit_px_symbol() }) })).toBeTruthy()
    await user.click(within(dialog).getByRole("button", { name: m.review_unit_arcsec() }))
    const input = within(dialog).getByRole("spinbutton", { name: m.fields_label_unit({ label: m.review_threshold_value(), unit: m.review_unit_arcsec_symbol() }) })
    // 2.8-3.2 px at 3.76 µm / 530 mm (1.463″/px) are 4.10-4.68″: a 4.3″ cutoff takes frames 3-5, where 4.3 px takes none.
    await user.type(input, "4.3")
    await user.click(within(dialog).getByRole("button", { name: m.review_select_frames({ count: 3 }) }))
    await waitFor(() => expect(screen.queryByRole("dialog", { name: m.review_select_by_threshold() })).toBeNull())
    expect(statusLine()).toContain(m.status_bar_selected({ count: 3 }))
    expect(announcements).toHaveBeenCalledWith(m.review_announce_threshold_above({ count: 3, metric: m.measure_metric_fwhm(), value: m.review_value_arcsec({ value: "4.30" }) }))
  })

  it("marks a hand-picked selection at once, without asking", async () => {
    await renderReview()
    press(" ")
    press("j")
    press(" ")
    expect(statusLine()).toContain(m.status_bar_selected({ count: 2 }))
    press("x")
    await waitFor(() => expect(marksSent()).toHaveLength(2))
    expect(screen.queryByRole("alertdialog")).toBeNull()
  })
})

describe("Review keys stay quiet where they do not belong", () => {
  it("marks nothing when the ⌘A confirmation is cancelled, and the keys wait while it is open", async () => {
    await renderReview()
    press("a", { mod: true })
    press("p")
    const dialog = await screen.findByRole("alertdialog")
    press("j")
    expect(currentId()).toBe("asset-1")
    await userEvent.setup().click(within(dialog).getByRole("button", { name: m.verb_cancel() }))
    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull())
    expect(marksSent()).toEqual([])
  })

  it("leaves a text field's keys to it", async () => {
    await renderReview()
    const field = document.createElement("input")
    document.body.append(field)
    act(() => field.focus())
    press("p")
    press("j")
    press("a", { mod: true })
    expect(marksSent()).toEqual([])
    expect(currentId()).toBe("asset-1")
    expect(statusLine()).not.toContain(m.status_bar_selected({ count: 6 }))
    field.remove()
  })

  it("waits while a menu is open", async () => {
    await renderReview()
    await userEvent.setup().click(screen.getByRole("button", { name: m.review_display() }))
    await screen.findByRole("menu")
    press("j")
    press("x")
    expect(currentId()).toBe("asset-1")
    expect(marksSent()).toEqual([])
  })

  it("leaves Space on a row's checkbox to the checkbox, which ticks its own row, not the current frame (FR-037)", async () => {
    await renderReview()
    const user = userEvent.setup()
    const checkbox = screen.getByRole("checkbox", { name: new RegExp(nameOf(3)) })
    act(() => checkbox.focus())
    await user.keyboard(" ")
    await waitFor(() => expect(screen.getByRole("checkbox", { name: new RegExp(nameOf(3)) })).toBeChecked())
    // The current frame (1) is not ticked by Review's Space.
    expect(screen.getByRole("checkbox", { name: new RegExp(nameOf(1)) })).not.toBeChecked()
    expect(statusLine()).toContain(m.status_bar_selected({ count: 1 }))
  })
})

describe("Review colour (astro_plan-i5cka)", () => {
  it("asks for the overview of an RGGB frame in the half-size colour grid, not in plane coordinates", async () => {
    await renderReview({ prepare: (h) => (h.colour = true) })
    await waitFor(() => expect(commandsSent(host, "pix_preview_tile").length).toBeGreaterThan(0))
    expect(commandsSent(host, "pix_preview_tile")[0]!.args).toMatchObject({ level: 0, x: 0, y: 0, width: FRAME_WIDTH / 2, height: FRAME_HEIGHT / 2 })
  })

  it("shows a colour thumbnail for an RGGB frame and a gray one for a mono frame", async () => {
    await renderReview({ prepare: (h) => (h.colour = true) })
    press("v")
    const bits = (img: Element) => {
      const bytes = decodeBase64((img as HTMLImageElement).src.slice("data:image/bmp;base64,".length))
      return new DataView(bytes.buffer).getUint16(28, true)
    }
    await waitFor(() => expect(document.querySelectorAll("[data-frame-item] img")).toHaveLength(6))
    expect(bits(document.querySelector("[data-frame-item] img")!)).toBe(24)
  })
})

describe("Review thumbnails", () => {
  it("shows a mono frame's thumbnail as 8-bit gray, as before", async () => {
    await renderReview()
    press("v")
    await waitFor(() => expect(document.querySelectorAll("[data-frame-item] img")).toHaveLength(6))
    const bytes = decodeBase64((document.querySelector("[data-frame-item] img") as HTMLImageElement).src.slice("data:image/bmp;base64,".length))
    expect(new DataView(bytes.buffer).getUint16(28, true)).toBe(8)
  })

  it("keeps the thumbnails already read when the filter or sort changes", async () => {
    await renderReview({ marked: 2 })
    press("v")
    await waitFor(() => expect(document.querySelectorAll("[data-frame-item] img")).toHaveLength(6))
    const reads = commandsSent(host, "pix_thumbnails").length
    press("2", { alt: true, code: "Digit2" })
    await waitFor(() => expect(listed()).toEqual([nameOf(1), nameOf(2)]))
    expect(document.querySelectorAll("[data-frame-item] img")).toHaveLength(2)
    expect(commandsSent(host, "pix_thumbnails")).toHaveLength(reads)
  })

  it("reads the thumbnails under the chosen display stretch, Auto first", async () => {
    await renderReview()
    await chooseView("grid")
    await waitFor(() => expect(commandsSent(host, "pix_thumbnails").length).toBeGreaterThan(0))
    expect(commandsSent(host, "pix_thumbnails").at(-1)!.args).toMatchObject({ stretch: { kind: "auto" } })
    const user = userEvent.setup()
    await user.click(screen.getByRole("button", { name: m.review_display() }))
    await user.click(await screen.findByRole("menuitemradio", { name: "Linear" }))
    await waitFor(() => expect(commandsSent(host, "pix_thumbnails").at(-1)!.args).toMatchObject({ stretch: { kind: "mtf", shadows: 0, midtones: 0.5, highlights: 1 } }))
  })

  it("reads each frame's thumbnail under Strong after Auto, from that frame's own Auto result", async () => {
    await renderReview()
    await chooseView("grid")
    await waitFor(() => expect(commandsSent(host, "pix_thumbnails").length).toBeGreaterThan(0))
    expect(commandsSent(host, "pix_thumbnails").at(-1)!.args).toMatchObject({ stretch: { kind: "auto" } })
    const user = userEvent.setup()
    await user.click(screen.getByRole("button", { name: m.review_display() }))
    await user.click(await screen.findByRole("menuitemradio", { name: "Strong" }))
    await waitFor(() => expect(commandsSent(host, "pix_thumbnails").at(-1)!.args).toMatchObject({ stretch: { kind: "mtf", shadows: 0.02, midtones: 0.05, highlights: 1 } }))
    expect(commandsSent(host, "pix_start_measurement")).toHaveLength(0)
  })
})

describe("Review plot threshold and measurement priority (PIX-FR-15, PIX-FR-01)", () => {
  it("opens Select by threshold on a plot's metric, selects nothing until confirmed and changes no mark", async () => {
    await renderReview()
    const user = userEvent.setup()
    await user.click(screen.getByRole("button", { name: m.review_plot_threshold_label({ metric: m.measure_metric_fwhm() }) }))
    const dialog = await screen.findByRole("dialog", { name: m.review_select_by_threshold() })
    expect(within(dialog).getByRole("combobox", { name: m.review_threshold_metric() }).textContent).toContain(m.measure_metric_fwhm())
    await user.click(within(dialog).getByRole("button", { name: m.verb_cancel() }))
    await waitFor(() => expect(screen.queryByRole("dialog", { name: m.review_select_by_threshold() })).toBeNull())
    expect(marksSent()).toEqual([])
  })

  it("puts the selected unmeasured frames first in a new run, and selecting alone starts no run", async () => {
    await renderReview()
    const user = userEvent.setup()
    act(() => (document.activeElement as HTMLElement | null)?.blur())
    press("a", { mod: true })
    await waitFor(() => expect(statusLine()).toContain(m.status_bar_selected({ count: 6 })))
    expect(commandsSent(host, "pix_start_measurement")).toEqual([])
    await user.click(screen.getByRole("button", { name: m.measure_frames_action() }))
    await waitFor(() => expect(commandsSent(host, "pix_start_measurement").map((c) => c.args)).toEqual([{ assets: ["asset-6"], priority: ["asset-6"] }]))
  })

  it("moves selected frames to the front of a running run on Measure selected first, and cancels nothing", async () => {
    await renderReview()
    const user = userEvent.setup()
    await user.click(screen.getByRole("button", { name: m.measure_frames_action() }))
    await screen.findByRole("button", { name: m.verb_cancel() })
    expect(screen.getByRole("button", { name: m.measure_selected_first() }).getAttribute("aria-disabled")).toBe("true")
    act(() => (document.activeElement as HTMLElement | null)?.blur())
    press("a", { mod: true })
    await user.click(await screen.findByRole("button", { name: m.measure_selected_first() }))
    await waitFor(() => expect(commandsSent(host, "pix_prioritize_measurement").map((c) => c.args)).toEqual([{ operationId: "run-1", assets: ["asset-6"] }]))
    expect(commandsSent(host, "pix_cancel_measurement")).toEqual([])
  })

  // Frame 5 is unmeasured but the host left it out of the run; frame 6 is queued in it.
  const outsideRun = (h: ReviewHost) => {
    const f = h.frames[4]!
    h.frames[4] = { ...f, state: { ...f.state, state: "not_measured", measurementId: null, measuredAt: null, verification: null } }
    h.unqueued = ["asset-5"]
  }
  const startRunAndSelect = async (targets: number[]) => {
    await renderReview({ prepare: outsideRun })
    const user = userEvent.setup()
    await user.click(screen.getByRole("button", { name: m.measure_frames_action() }))
    await screen.findByRole("button", { name: m.verb_cancel() })
    act(() => (document.activeElement as HTMLElement | null)?.blur())
    for (let at = 1; at < 6; at += 1) {
      if (targets.includes(at)) press(" ")
      press("j")
    }
    if (targets.includes(6)) press(" ")
    return user
  }

  it("offers no priority action when the selection holds only a frame outside the run, and sends nothing", async () => {
    const user = await startRunAndSelect([5])
    await waitFor(() => expect(statusLine()).toContain(m.status_bar_selected({ count: 1 })))
    const button = await screen.findByRole("button", { name: m.measure_selected_first() })
    expect(button.getAttribute("aria-disabled") === "true" || (button as HTMLButtonElement).disabled).toBe(true)
    await user.click(button)
    expect(commandsSent(host, "pix_prioritize_measurement")).toEqual([])
  })

  it("sends only the selected frames the run holds, not an unqueued one or the current frame", async () => {
    const user = await startRunAndSelect([5, 6])
    await waitFor(() => expect(statusLine()).toContain(m.status_bar_selected({ count: 2 })))
    await user.click(await screen.findByRole("button", { name: m.measure_selected_first() }))
    await waitFor(() => expect(commandsSent(host, "pix_prioritize_measurement").map((c) => c.args)).toEqual([{ operationId: "run-1", assets: ["asset-6"] }]))
  })

  it("sends nothing for a queued frame that is only the current frame, not selected", async () => {
    const user = await startRunAndSelect([5])
    await waitFor(() => expect(statusLine()).toContain(m.status_bar_selected({ count: 1 })))
    await user.click(await screen.findByRole("button", { name: m.measure_selected_first() }))
    expect(commandsSent(host, "pix_prioritize_measurement")).toEqual([])
  })
})

describe("Review measurement (PIX-FR-01, J22 S1-S4)", () => {
  const measureButton = () => screen.getByRole("button", { name: m.measure_frames_action() })
  const cell = (n: number) => screen.getByRole("row", { name: new RegExp(nameOf(n)) }).textContent ?? ""

  it("names no measurement state for a session with no frames, and the list names its empty state", async () => {
    host = installReviewHost({ count: 0 })
    mountReview()
    expect(await screen.findByText(m.review_empty_none())).toBeInTheDocument()
    // The disabled Measure frames still names why in its hover; the status line itself says nothing.
    const line = screen.getByRole("group", { name: m.review_status_line() })
    expect(within(line).queryByText(m.measure_all_have_value())).toBeNull()
    expect(within(line).queryByText(m.measure_frames_not_measured({ count: 0 }))).toBeNull()
  })

  it("opens idle: no run starts, the unmeasured frame reads Not measured and the status line counts it", async () => {
    await renderReview()
    expect(statusLine()).toContain(m.measure_frames_not_measured({ count: 1 }))
    expect(cell(6)).toContain(m.status_not_measured())
    expect(cell(1)).toContain(m.status_measured())
    expect(commandsSent(host, "pix_start_measurement")).toEqual([])
  })

  it("measures the unmeasured frames on Measure frames, shows progress with Cancel, then the new values", async () => {
    await renderReview()
    const user = userEvent.setup()
    await user.click(measureButton())
    await waitFor(() => expect(commandsSent(host, "pix_start_measurement").map((c) => c.args)).toEqual([{ assets: ["asset-6"], priority: [] }]))
    // The current frame (1) already has a value, so the request names no frame first, and neither does the announcement.
    await waitFor(() => expect(announcements).toHaveBeenCalledWith(m.measure_started_count({ count: 1 })))
    expect(announcements).not.toHaveBeenCalledWith(m.measure_started({ count: 1 }))
    expect(statusLine()).toContain(m.measure_progress_text({ word: m.measure_measuring(), done: "0", total: "1" }))
    expect(screen.getByRole("button", { name: m.verb_cancel() })).toBeInTheDocument()
    host.finishRun()
    await waitFor(() => expect(statusLine()).toContain(m.measure_all_have_value()), { timeout: 3000 })
    await waitFor(() => expect(cell(6)).toContain(m.review_value_px({ value: "3.00" })))
    expect(measureButton()).toHaveAttribute("aria-disabled", "true")
  })

  it("puts the current frame first when it needs a value", async () => {
    await renderReview()
    const user = userEvent.setup()
    await user.click(screen.getByRole("row", { name: new RegExp(nameOf(6)) }))
    await expectCurrent(6)
    await user.click(measureButton())
    await waitFor(() => expect(commandsSent(host, "pix_start_measurement").map((c) => c.args)).toEqual([{ assets: ["asset-6"], priority: ["asset-6"] }]))
    await waitFor(() => expect(announcements).toHaveBeenCalledWith(m.measure_started({ count: 1 })))
  })

  it("finds a run still going when Review opens again, with its progress and Cancel, and starts no other", async () => {
    const { view } = await renderReview()
    const user = userEvent.setup()
    await user.click(measureButton())
    await screen.findByRole("button", { name: m.verb_cancel() })
    view.unmount()
    mountReview()
    await screen.findByRole("button", { name: m.verb_cancel() })
    await waitFor(() => expect(statusLine()).toContain(m.measure_progress_text({ word: m.measure_measuring(), done: "0", total: "1" })))
    expect(statusLine()).not.toContain(m.measure_all_have_value())
    await user.click(screen.getByRole("button", { name: m.verb_cancel() }))
    await waitFor(() => expect(commandsSent(host, "pix_cancel_measurement").map((c) => c.args)).toEqual([{ operationId: "run-1" }]))
    expect(commandsSent(host, "pix_start_measurement")).toHaveLength(1)
    // The refresh after Cancel leaves no Pending rows; the recovered run and its result stay for this visit.
    await waitFor(() => expect(measureButton()).not.toHaveAttribute("aria-disabled", "true"))
    expect(statusLine()).toContain(m.measure_canceled_summary({ count: 1 }))
  })

  // Another session's run, holding none of these frames.
  const otherRun: MeasurementRun = {
    operationId: "run-other",
    revision: 3,
    state: "running",
    method: { name: "psf", version: 1 },
    counters: { requested: 40, alreadyCached: 0, measured: 10, failed: 0, unavailable: 0, remaining: 30 },
    issues: [],
    startedAt: "2026-10-13T08:00:00Z",
    finishedAt: null,
  }

  it("recovers this session's run still going when Review opens again on the same query cache", async () => {
    host = installReviewHost({ count: 6 })
    const client = createQueryClient()
    const first = mountReview({ client })
    const user = userEvent.setup()
    await user.click(await screen.findByRole("button", { name: m.measure_frames_action() }))
    await screen.findByRole("button", { name: m.verb_cancel() })
    first.unmount()
    mountReview({ client })
    await user.click(await screen.findByRole("button", { name: m.verb_cancel() }))
    await waitFor(() => expect(commandsSent(host, "pix_cancel_measurement").map((c) => c.args)).toEqual([{ operationId: "run-1" }]))
    await waitFor(() => expect(measureButton()).not.toHaveAttribute("aria-disabled", "true"))
    expect(statusLine()).toContain(m.measure_canceled_summary({ count: 1 }))
  })

  it("offers no Cancel for another session's run when this session's own run ended while Review was away", async () => {
    host = installReviewHost({ count: 6 })
    const client = createQueryClient()
    const first = mountReview({ client })
    const user = userEvent.setup()
    await user.click(await screen.findByRole("button", { name: m.measure_frames_action() }))
    await screen.findByRole("button", { name: m.verb_cancel() })
    // The cache keeps this visit's list, frame 6 Pending.
    await waitFor(() => expect(client.getQueryData(sessionReviewQuery(SESSION_ID).queryKey)?.frames[5]?.state.state).toBe("pending"))
    first.unmount()
    // This session's run completes; another session's run starts, holding none of these frames.
    host.finishRun()
    host.run = { ...otherRun }
    // Review opens on the other session meanwhile, which reads the running run into the shared cache.
    await client.fetchQuery(libraryQuery("pixListMeasurementRuns", 0, 1))
    const listsBefore = commandsSent(host, "pix_session_review_list").length
    mountReview({ client })
    await waitFor(() => expect(commandsSent(host, "pix_session_review_list").length).toBeGreaterThan(listsBefore))
    await waitFor(() => expect(cell(6)).toContain(m.review_value_px({ value: "3.00" })))
    await waitFor(() => expect(statusLine()).toContain(m.measure_all_have_value()))
    expect(screen.queryByRole("button", { name: m.verb_cancel() })).toBeNull()
    expect(commandsSent(host, "pix_measurement_status").filter((c) => c.args.operationId === "run-other")).toEqual([])
    expect(commandsSent(host, "pix_cancel_measurement")).toEqual([])
  })


  it("keeps Measure frames and no Cancel while another session's run holds none of these frames", async () => {
    await renderReview({ prepare: (h) => (h.run = { ...otherRun }) })
    await waitFor(() => expect(commandsSent(host, "pix_list_measurement_runs").length).toBeGreaterThan(0))
    await waitFor(() => expect(measureButton()).not.toHaveAttribute("aria-disabled", "true"))
    expect(screen.queryByRole("button", { name: m.verb_cancel() })).toBeNull()
    expect(statusLine()).toContain(m.measure_frames_not_measured({ count: 1 }))
    expect(commandsSent(host, "pix_measurement_status")).toEqual([])
  })

  // Astra n2ikv fix4 break-it: Review's observation is its open, so a poll or a later listing never re-invalidates.
  // Astra n2ikv fix4 repro 5: no value shows before this visit's open commits, not even one cached by an earlier visit,
  // and a refused open shows none at all.
  it("shows no measured value until the visit's open commits, and none when it is refused", async () => {
    const client = createQueryClient()
    const first = await renderReview({ client })
    expect(cell(1)).toContain(m.status_measured())
    first.view.unmount()
    let release = () => {}
    host.openHold = new Promise((resolve) => (release = resolve))
    const second = mountReview({ client })
    const listed = commandsSent(host, "pix_session_review_list").length
    await act(() => new Promise((resolve) => setTimeout(resolve, 200)))
    expect(commandsSent(host, "pix_session_review_list")).toHaveLength(listed)
    expect(screen.queryByText(m.review_value_px({ value: "2.80" }))).toBeNull()
    expect(screen.queryAllByRole("row", { name: new RegExp(m.status_measured()) })).toEqual([])
    release()
    await waitFor(() => expect(cell(1)).toContain(m.status_measured()))
    expect(commandsSent(host, "pix_open_session_review")).toHaveLength(2)
    second.unmount()

    host = installReviewHost()
    host.refuse = { pix_open_session_review: refusalOf("source_unavailable") }
    mountReview({ client })
    await waitFor(() => expect(commandsSent(host, "pix_open_session_review")).toHaveLength(1))
    await waitFor(() => expect(screen.getByRole("button", { name: m.verb_retry() })).toBeInTheDocument())
    expect(commandsSent(host, "pix_session_review_list")).toEqual([])
    expect(screen.queryByText(m.review_value_px({ value: "2.80" }))).toBeNull()
  })

  it("opens Review once per session, never on a listing", async () => {
    await renderReview()
    await waitFor(() => expect(commandsSent(host, "pix_open_session_review").map((c) => c.args)).toEqual([{ sessionId: SESSION_ID }]))
    await waitFor(() => expect(commandsSent(host, "pix_session_review_list").length).toBeGreaterThan(0))
    expect(commandsSent(host, "pix_open_session_review")).toHaveLength(1)
  })

  // Astra n2ikv fix3 repro 4: a frame awaiting its rehash is not a run's membership, and Measure includes it.
  it("reads a verifying frame as no proof of another run and measures it with the unmeasured ones", async () => {
    await renderReview({
      prepare: (h) => {
        h.run = { ...otherRun }
        h.frames[0] = { ...h.frames[0]!, state: { ...h.frames[0]!.state, state: "verifying", values: [], measurementId: null, measuredAt: null, verification: null } }
      },
    })
    await waitFor(() => expect(commandsSent(host, "pix_list_measurement_runs").length).toBeGreaterThan(0))
    await waitFor(() => expect(measureButton()).not.toHaveAttribute("aria-disabled", "true"))
    expect(screen.queryByRole("button", { name: m.verb_cancel() })).toBeNull()
    expect(commandsSent(host, "pix_measurement_status")).toEqual([])
    expect(cell(1)).toContain(m.status_verifying())
    const user = userEvent.setup()
    await user.click(measureButton())
    await waitFor(() =>
      expect(commandsSent(host, "pix_start_measurement").map((c) => (c.args as { assets: string[] }).assets.toSorted())).toEqual([["asset-1", "asset-6"]]),
    )
  })

  it("joins another session's run from Measure frames, then shows its progress and cancels it", async () => {
    await renderReview({ prepare: (h) => (h.run = { ...otherRun }) })
    const user = userEvent.setup()
    await user.click(measureButton())
    await screen.findByRole("button", { name: m.verb_cancel() })
    await waitFor(() => expect(statusLine()).toContain(m.measure_progress_text({ word: m.measure_measuring(), done: "10", total: "41" })))
    await user.click(screen.getByRole("button", { name: m.verb_cancel() }))
    await waitFor(() => expect(commandsSent(host, "pix_cancel_measurement").map((c) => c.args)).toEqual([{ operationId: "run-other" }]))
  })

  it("sends only the frames the host will measure, and says a failed frame is not measured again", async () => {
    const fail = (n: number) => (h: ReviewHost) => {
      const f = h.frames[n - 1]!
      h.frames[n - 1] = { ...f, state: { ...f.state, state: "failed", reason: "unsupported_format", measurementId: `measurement-${f.asset.id}`, values: [] } }
    }
    await renderReview({ prepare: fail(5) })
    const user = userEvent.setup()
    await user.click(measureButton())
    await waitFor(() => expect(commandsSent(host, "pix_start_measurement").map((c) => c.args)).toEqual([{ assets: ["asset-6"], priority: [] }]))
  })

  it("offers no Measure frames when only failed frames lack a value, and says why", async () => {
    await renderReview({
      prepare: (h) => {
        const f = h.frames[5]!
        h.frames[5] = { ...f, state: { ...f.state, state: "failed", reason: "unsupported_format", measurementId: "measurement-asset-6" } }
      },
    })
    expect(statusLine()).toContain(m.measure_frames_unreadable({ count: 1 }))
    expect(measureButton()).toHaveAttribute("aria-disabled", "true")
    expect(measureButton()).toHaveAccessibleDescription(new RegExp(m.measure_failed_not_retried()))
    await userEvent.setup().click(measureButton())
    expect(commandsSent(host, "pix_start_measurement")).toEqual([])
  })

  it("keeps Measure frames busy until its start answers, whatever a mark does meanwhile", async () => {
    let resolve = () => {}
    const promise = new Promise<void>((r) => (resolve = r))
    await renderReview({ prepare: (h) => (h.startHold = promise) })
    const user = userEvent.setup()
    await user.click(measureButton())
    await waitFor(() => expect(commandsSent(host, "pix_start_measurement")).toHaveLength(1))
    press("p")
    await waitFor(() => expect(commandsSent(host, "pix_session_review_mark")).toHaveLength(1))
    await waitFor(() => expect(host.frames[0]!.label).toBe("picked"))
    await user.click(measureButton())
    await user.click(measureButton())
    resolve()
    await screen.findByRole("button", { name: m.verb_cancel() })
    expect(commandsSent(host, "pix_start_measurement")).toHaveLength(1)
  })

  it("stops on Cancel, names what is left and offers Measure frames again", async () => {
    await renderReview()
    const user = userEvent.setup()
    await user.click(measureButton())
    await user.click(await screen.findByRole("button", { name: m.verb_cancel() }))
    await waitFor(() => expect(statusLine()).toContain(m.measure_canceled_summary({ count: 1 })))
    expect(commandsSent(host, "pix_cancel_measurement").map((c) => c.args)).toEqual([{ operationId: "run-1" }])
    expect(measureButton()).not.toHaveAttribute("aria-disabled", "true")
  })

  it("explains a measured value with a note naming its method and time", async () => {
    await renderReview()
    const notes = screen.getAllByRole("button", { name: m.tips_note_named({ number: 1, label: m.review_col_measurement() }) })
    expect(notes).toHaveLength(5)
    expect(notes[0]).toHaveAccessibleDescription(new RegExp(`${m.review_note_method()}: ${m.review_note_method_value({ method: "psf", version: 1 })}`))
  })

  it("lists measurements of earlier bytes in the note as history, apart from the current record (PIX-FR-06)", async () => {
    await renderReview({
      prepare: (h) => {
        h.frames[0] = { ...h.frames[0]!, state: { ...h.frames[0]!.state, earlier: [{ measurementId: "old", measuredAt: "2026-10-01T08:10:00Z", sha256: "abcdef0123456789" }] } }
      },
    })
    const note = screen.getAllByRole("button", { name: m.tips_note_named({ number: 1, label: m.review_col_measurement() }) })[0]!
    expect(note).toHaveAccessibleDescription(new RegExp(`${m.review_note_earlier()}: .*abcdef012345`))
    expect(note).toHaveAccessibleDescription(new RegExp(`${m.review_note_measured()}: `))
  })

  it("puts a note beside each measured value naming its source, method, basis and time (J22 S2)", async () => {
    await renderReview()
    const notes = screen.getAllByRole("button", { name: m.tips_note_named({ number: 1, label: m.measure_metric_fwhm() }) })
    expect(notes).toHaveLength(5)
    const note = notes[0]!
    expect(note.closest("td")?.textContent).toContain(m.review_value_px({ value: "2.80" }))
    expect(note).toHaveAccessibleDescription(new RegExp(`${m.review_note_source()}: ${m.review_note_source_built_in()}`))
    expect(note).toHaveAccessibleDescription(new RegExp(`${m.review_note_method()}: ${m.review_note_method_value({ method: "psf", version: 1 })}`))
    expect(note).toHaveAccessibleDescription(new RegExp(`${m.review_note_basis()}: ${m.measure_basis_mono()}`))
    expect(note).toHaveAccessibleDescription(new RegExp(`${m.review_note_measured()}: `))
  })
})

describe("Review Stars overlay (PIX-FR-05, J22 S6, S7)", () => {
  // A table column is named Stars too: the toggle is the pressed-state button.
  const starsButton = () => screen.getAllByRole("button", { name: m.review_stars_overlay() }).find((b) => b.hasAttribute("aria-pressed"))!
  const inspector = () => screen.findByRole("complementary", { name: m.review_frame_inspector() })
  /** Where a source pixel draws on the star canvas: jsdom places the plate at the client origin. */
  function canvasPoint(x: number, y: number) {
    const window = plateWindow({ width: FRAME_WIDTH, height: FRAME_HEIGHT }, 1200 - 16, 800 - 16, { zoom: "fit", centre: null, stretch: "auto" })
    return { clientX: (x - window.x0) / window.scale, clientY: (y - window.y0) / window.scale }
  }
  async function starsOn() {
    await userEvent.setup().click(starsButton())
    await waitFor(() => expect(document.querySelector("[data-plate-layer]")).not.toBeNull())
  }

  it("draws the recorded stars on one canvas while Stars is on, with no element per star", async () => {
    await renderReview()
    expect(starsButton().getAttribute("aria-pressed")).toBe("false")
    expect(document.querySelector("[data-plate-layer]")).toBeNull()
    await starsOn()
    expect(starsButton().getAttribute("aria-pressed")).toBe("true")
    expect(document.querySelectorAll("[data-plate-layer]")).toHaveLength(1)
    expect(document.querySelectorAll("[data-star]")).toHaveLength(0)
    expect(announcements).toHaveBeenCalledWith(m.review_announce_stars_on())
    await userEvent.setup().click(starsButton())
    await waitFor(() => expect(document.querySelector("[data-plate-layer]")).toBeNull())
  })

  it("picks a fitted star on the plate and shows its location, state, PSF model, FWHM and HFR apart, and its three cutouts (S6)", async () => {
    await renderReview()
    await starsOn()
    fireEvent.pointerDown(document.querySelector("[data-plate]")!, canvasPoint(600, 450))
    const panel = await inspector()
    const details = await within(panel).findByRole("heading", { name: m.frame_star({ id: 4 }) })
    const text = () => panel.textContent ?? ""
    expect(details).toBeTruthy()
    expect(text()).toContain(m.frame_star_location({ x: "600.0", y: "450.0" }))
    expect(text()).toContain(m.frame_fitted())
    expect(text()).toContain(m.frame_psf_elliptical_gaussian())
    expect(text()).toContain(`${m.fields_label_unit({ label: m.measure_metric_fwhm(), unit: "px" })}3.10`)
    expect(text()).toContain(`${m.fields_label_unit({ label: m.measure_metric_hfr(), unit: "px" })}1.80`)
    expect(within(panel).getByText(m.review_star_position({ index: 4, total: 6 }))).toBeTruthy()
    for (const kind of [m.frame_cutout_observed(), m.frame_fitted(), m.frame_cutout_residual()]) {
      expect(await within(panel).findByRole("img", { name: m.frame_cutout_label({ kind, id: 4 }) })).toBeTruthy()
    }
    expect(host.calls.find((c) => c.command === "pix_star_cutouts")?.args).toMatchObject({ star: 3, measurementId: "measurement-asset-1" })
  })

  it("reads the cutouts for the open frame's bytes when the catalog has no hash for the frame (S6)", async () => {
    await renderReview({ prepare: (h) => void (h.frames[0]!.asset.fingerprint.contentSha256 = null) })
    await starsOn()
    fireEvent.pointerDown(document.querySelector("[data-plate]")!, canvasPoint(600, 450))
    const panel = await inspector()
    await within(panel).findByRole("heading", { name: m.frame_star({ id: 4 }) })
    expect(panel.textContent).toContain(`${m.fields_label_unit({ label: m.measure_metric_fwhm(), unit: "px" })}3.10`)
    for (const kind of [m.frame_cutout_observed(), m.frame_fitted(), m.frame_cutout_residual()]) {
      expect(await within(panel).findByRole("img", { name: m.frame_cutout_label({ kind, id: 4 }) })).toBeTruthy()
    }
    expect(host.calls.find((c) => c.command === "pix_star_cutouts")?.args).toMatchObject({ assetId: "asset-1", star: 3, sha256: "asset-1".padStart(64, "b") })
  })

  it("reads a failed fit as failed with its saturation warning, and shows no FWHM or other width (S7)", async () => {
    await renderReview({ prepare: (h) => void (h.stars = [...STARS, SATURATED_STAR]) })
    await starsOn()
    fireEvent.pointerDown(document.querySelector("[data-plate]")!, canvasPoint(300, 200))
    const panel = await inspector()
    await within(panel).findByRole("heading", { name: m.frame_star({ id: 7 }) })
    const text = panel.textContent ?? ""
    expect(text).toContain(m.status_failed_fit())
    expect(text).toContain(m.frame_star_warning_saturated())
    expect(text).toContain(m.frame_star_reason_saturated())
    for (const word of [m.measure_metric_fwhm(), m.measure_metric_hfr(), m.frame_fwhm_major(), m.frame_psf_elliptical_gaussian()]) expect(text).not.toContain(word)
    expect(await within(panel).findByRole("img", { name: m.frame_cutout_label({ kind: m.frame_cutout_observed(), id: 7 }) })).toBeTruthy()
    expect(within(panel).getAllByText(m.frame_no_fit())).toHaveLength(2)
  })

  it("shows a star picked in fullscreen in an inspector inside the fullscreen dialog, not behind it", async () => {
    await renderReview()
    await starsOn()
    press("f")
    const dialog = await screen.findByRole("dialog", { name: m.review_cmd_fullscreen() })
    fireEvent.pointerDown(dialog.querySelector("[data-plate]")!, canvasPoint(600, 450))
    const panel = await within(dialog).findByRole("complementary", { name: m.review_frame_inspector() })
    expect(await within(panel).findByRole("heading", { name: m.frame_star({ id: 4 }) })).toBeTruthy()
    expect(screen.getAllByRole("complementary", { name: m.review_frame_inspector() })).toHaveLength(1)
    // Closing it keeps focus in the dialog.
    await userEvent.setup().click(within(panel).getByRole("button", { name: m.review_close_inspector() }))
    await waitFor(() => expect(within(dialog).queryByRole("complementary")).toBeNull())
    expect(dialog.contains(document.activeElement)).toBe(true)
  })

  it("shows the new record's stars when a measurement finishes while the inspector is open", async () => {
    await renderReview()
    const user = userEvent.setup()
    await user.click(screen.getByRole("row", { name: new RegExp(nameOf(6)) }))
    await starsOn()
    press("i")
    const panel = await inspector()
    expect(await within(panel).findByText(m.status_not_measured())).toBeTruthy()
    await user.click(screen.getByRole("button", { name: m.measure_frames_action() }))
    await waitFor(() => expect(commandsSent(host, "pix_start_measurement")).toHaveLength(1))
    host.finishRun()
    // Neither the inspector nor Stars is touched: the new record alone brings the stars in.
    expect(await within(panel).findByText(m.review_stars_pick(), undefined, { timeout: 3000 })).toBeTruthy()
    expect(within(panel).queryByText(m.status_not_measured())).toBeNull()
  })

  it("steps through the stars from the keyboard with named Previous star and Next star controls", async () => {
    await renderReview()
    await starsOn()
    press("i")
    const panel = await inspector()
    const user = userEvent.setup()
    expect(await within(panel).findByText(m.review_stars_pick())).toBeTruthy()
    within(panel).getByRole("button", { name: m.review_star_next() }).focus()
    await user.keyboard("{Enter}")
    await within(panel).findByRole("heading", { name: m.frame_star({ id: 1 }) })
    expect(within(panel).getByRole("button", { name: m.review_star_previous() }).hasAttribute("disabled")).toBe(true)
    await user.keyboard("{Enter}")
    await within(panel).findByRole("heading", { name: m.frame_star({ id: 2 }) })
    expect(within(panel).getByText(m.review_star_position({ index: 2, total: 6 }))).toBeTruthy()
  })

  it("says the stars are loading, that none were detected, or why they could not be read", async () => {
    let release = () => {}
    const loading = await renderReview({ prepare: (h) => void (h.starsHold = new Promise<void>((resolve) => (release = resolve))) })
    await starsOn()
    press("i")
    let panel = await inspector()
    expect(await within(panel).findByText(m.review_stars_loading())).toBeTruthy()
    act(() => release())
    await within(panel).findByText(m.review_stars_pick())
    loading.view.unmount()

    const empty = await renderReview({ prepare: (h) => void (h.stars = []) })
    await starsOn()
    press("i")
    panel = await inspector()
    expect(await within(panel).findByText(m.review_stars_none())).toBeTruthy()
    empty.view.unmount()

    await renderReview({ prepare: (h) => void (h.refuse.pix_frame_stars = refusalOf("not_found")) })
    await starsOn()
    press("i")
    panel = await inspector()
    await waitFor(() => expect(panel.textContent).toContain(`${m.review_stars_overlay()} · ${m.action_failure_not_found()}`))
  })
})

describe("a frame whose file is missing", () => {
  it("says the file is missing and offers a working Retry", async () => {
    await renderReview({ prepare: (h) => void (h.refuse.pix_open_frame = refusalOf("not_found")) })
    const alert = await screen.findByText("No pixels · The file is missing from its location.")
    expect(alert.textContent).not.toContain("couldn't reach")
    host.refuse = {}
    await userEvent.click(within(alert.closest('[role="alert"]') as HTMLElement).getByRole("button", { name: "Retry" }))
    await waitFor(() => expect(screen.queryByText("No pixels · The file is missing from its location.")).toBeNull())
  })
})

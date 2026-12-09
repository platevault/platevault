import "@/test/jsdom-render"
import { QueryClientProvider } from "@tanstack/react-query"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterEach, beforeAll, afterAll, describe, expect, it, vi } from "vitest"
import { createQueryClient } from "@/api/query"
import { m } from "@/lib/i18n"
import { commandsSent, type ReviewHost, refusalOf, reviewHost, SESSION_ID } from "./__fixtures__/review-host"
import { type ReviewCommands, useReviewCommands } from "./commands"
import { SessionReview } from "./review-workspace"

const toasts = vi.hoisted(() => vi.fn())
vi.mock("@/components/app/feedback", async (actual) => ({ ...(await actual<typeof import("@/components/app/feedback")>()), toast: toasts }))
;(SVGElement.prototype as unknown as { getComputedTextLength: () => number }).getComputedTextLength ??= () => 24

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
afterEach(() => {
  clearMocks()
  toasts.mockClear()
})

let palette: ReviewCommands | null = null
function PaletteProbe() {
  palette = useReviewCommands()
  return null
}

async function open(prepare?: (host: ReviewHost) => void, readOnly: { reason: string } | null = null) {
  const host = reviewHost({ count: 6 })
  prepare?.(host)
  mockIPC(host.handle)
  render(
    <QueryClientProvider client={createQueryClient()}>
      <SessionReview sessionId={SESSION_ID} onFinished={vi.fn()} readOnly={readOnly} />
      <PaletteProbe />
    </QueryClientProvider>,
  )
  await screen.findByRole("button", { name: m.review_import_measurements_ellipsis() })
  return { host, user: userEvent.setup() }
}

async function reviewMapping(user: ReturnType<typeof userEvent.setup>) {
  await user.click(screen.getByRole("button", { name: m.review_import_measurements_ellipsis() }))
  const dialog = await screen.findByRole("dialog", { name: m.importdlg_title() })
  await user.click(within(dialog).getByRole("button", { name: m.importdlg_choose_export() }))
  await within(dialog).findByRole("table", { name: m.importdlg_rows() })
  return dialog
}

const rowOf = (dialog: HTMLElement, line: number) => within(dialog).getByRole("rowheader", { name: m.importdlg_row_n({ n: String(line) }) }).closest("tr")!
const statusLine = () => screen.getByRole("group", { name: m.review_status_line() })

describe("Review Import measurements (PIX-FR-06/07, J22 S14, S15)", () => {
  it("lists matched, ambiguous and no-match rows and the unavailable column, then confirms once and reads values as imported and unverified", async () => {
    const { host, user } = await open()
    const dialog = await reviewMapping(user)
    expect(commandsSent(host, "pix_review_import")[0]!.args).toMatchObject({ scope: host.frames.map((f) => f.asset.id) })
    expect(dialog.textContent).toContain(m.importdlg_rows_matched({ count: 2, byPath: "1", byName: "1" }))
    expect(dialog.textContent).toContain(m.importdlg_attach_none({ count: 2 }))
    expect(rowOf(dialog, 10).textContent).toContain(m.importdlg_ambiguous())
    expect(rowOf(dialog, 11).textContent).toContain(m.importdlg_unmatched())
    const columns = within(dialog).getByRole("table", { name: m.importdlg_column_mapping() })
    const weight = within(columns).getByRole("rowheader", { name: "PSFSignalWeight" }).closest("tr")!
    expect(weight.textContent).toContain(m.importdlg_not_imported())
    expect(weight.textContent).not.toContain(m.measure_metric_fwhm())
    const approved = within(columns).getByRole("rowheader", { name: "Approved" }).closest("tr")!
    expect(approved.textContent).toContain(m.importdlg_note_approved())
    expect(commandsSent(host, "pix_confirm_import")).toEqual([])

    await user.click(within(dialog).getByRole("button", { name: m.importdlg_import_rows({ count: 2 }) }))
    await waitFor(() => expect(screen.queryByRole("dialog", { name: m.importdlg_title() })).toBeNull())
    expect(commandsSent(host, "pix_confirm_import")).toHaveLength(1)
    expect(commandsSent(host, "pix_confirm_import")[0]!.args).toMatchObject({ reviewId: "import-1", resolutions: [] })
    expect(toasts).toHaveBeenCalledWith({ message: m.importdlg_attached_summary({ count: 2 }) })
    expect(commandsSent(host, "pix_start_measurement")).toEqual([])
    expect(commandsSent(host, "pix_session_review_mark")).toEqual([])

    const table = screen.getByRole("table", { name: m.review_frames_in_review() })
    await waitFor(() => expect(within(table).getByRole("rowheader", { name: "M42_Ha_300s_0001.fits" }).closest("tr")!.textContent).toContain(m.review_value_px({ value: "2.81" })))
    // A frame without an imported value reads "–" in the imported column, and no imported value reads verified.
    const header = within(table).getByRole("columnheader", { name: new RegExp(m.review_col_fwhm_imported()) })
    const at = [...header.parentElement!.children].indexOf(header)
    const cell = (name: string) => within(table).getByRole("rowheader", { name }).closest("tr")!.children[at]!
    expect(cell("M42_Ha_300s_0003.fits").textContent).toBe("–")
    expect(cell("M42_Ha_300s_0002.fits").textContent).toContain(m.review_value_px({ value: "2.92" }))
    expect(table.textContent).not.toMatch(/\bVerified\b/)
  })

  it("attaches the ambiguous row only to the frame the user picks, and never offers a frame another row holds", async () => {
    const { host, user } = await open()
    const dialog = await reviewMapping(user)
    const ambiguous = rowOf(dialog, 10)
    await user.click(within(ambiguous).getByRole("combobox", { name: m.importdlg_attach_to() }))
    const options = await screen.findAllByRole("option")
    expect(options.map((o) => o.textContent)).toEqual([m.importdlg_unattached(), "M42_Ha_300s_0003.fits", "M42_Ha_300s_0004.fits"])
    await user.click(screen.getByRole("option", { name: "M42_Ha_300s_0004.fits" }))
    await user.click(within(dialog).getByRole("button", { name: m.importdlg_import_rows({ count: 3 }) }))
    await waitFor(() => expect(commandsSent(host, "pix_confirm_import")).toHaveLength(1))
    expect(commandsSent(host, "pix_confirm_import")[0]!.args).toMatchObject({ resolutions: [{ index: 3, assetId: "asset-4" }] })
  })

  it("lists a row whose frame's bytes changed since PlateVault recorded them for review and does not import it", async () => {
    const { host, user } = await open((h) => {
      // P6: the file at frame 2 was replaced in place with its mtime restored, so the review hashes other bytes.
      h.importReview = null
      const answer = h.handle
      h.handle = (command, payload) => {
        const result = answer(command, payload)
        if (command !== "pix_review_import") return result
        return Promise.resolve(result).then((review) => {
          const r = review as NonNullable<ReviewHost["importReview"]>
          r.rows[1]!.basis!.sha256 = "d".repeat(64)
          h.importReview = structuredClone(r)
          return r
        })
      }
    })
    mockIPC(host.handle)
    const dialog = await reviewMapping(user)
    expect(rowOf(dialog, 9).textContent).toContain(m.importdlg_badge_changed())
    const confirm = within(dialog).getByRole("button", { name: m.importdlg_import_rows({ count: 1 }) })
    expect(confirm.getAttribute("aria-disabled") ?? (confirm as HTMLButtonElement).disabled.toString()).toMatch(/true/)
    await user.click(confirm)
    expect(commandsSent(host, "pix_confirm_import")).toEqual([])
  })

  it("cancels the picker and the mapping review without importing anything", async () => {
    const { host, user } = await open((h) => {
      h.picked = null
    })
    await user.click(screen.getByRole("button", { name: m.review_import_measurements_ellipsis() }))
    const dialog = await screen.findByRole("dialog", { name: m.importdlg_title() })
    await user.click(within(dialog).getByRole("button", { name: m.importdlg_choose_export() }))
    await waitFor(() => expect(commandsSent(host, "library_pick_file")).toHaveLength(1))
    expect(commandsSent(host, "pix_review_import")).toEqual([])
    await user.click(within(dialog).getByRole("button", { name: m.verb_cancel() }))
    await waitFor(() => expect(screen.queryByRole("dialog", { name: m.importdlg_title() })).toBeNull())
    expect(commandsSent(host, "pix_confirm_import")).toEqual([])
    expect(document.activeElement?.textContent).toContain(m.review_import_measurements_ellipsis())
  })

  it("announces reading, then names an unsupported export with a way to choose another", async () => {
    let release = () => {}
    const { host, user } = await open((h) => {
      h.importHold = new Promise((resolve) => (release = resolve))
    })
    await user.click(screen.getByRole("button", { name: m.review_import_measurements_ellipsis() }))
    const dialog = await screen.findByRole("dialog", { name: m.importdlg_title() })
    await user.click(within(dialog).getByRole("button", { name: m.importdlg_choose_export() }))
    const status = within(dialog).getByRole("status")
    await waitFor(() => expect(status.textContent).toContain(m.review_import_reading()))
    host.refuse.pix_review_import = refusalOf("unsupported_format")
    release()
    // The held read answered before the refusal was set; choosing again reads the refusal.
    await within(dialog).findByRole("table", { name: m.importdlg_rows() })
    await user.click(within(dialog).getByRole("button", { name: m.importdlg_choose_again() }))
    expect((await within(dialog).findByRole("alert")).textContent).toContain(m.importdlg_blocked_unsupported())
    expect(within(dialog).queryByRole("table", { name: m.importdlg_rows() })).toBeNull()
  })

  it("keeps the review open with the reason when the library refuses the confirm", async () => {
    const { host, user } = await open((h) => {
      h.refuse.pix_confirm_import = refusalOf("conflict", "review")
    })
    const dialog = await reviewMapping(user)
    await user.click(within(dialog).getByRole("button", { name: m.importdlg_import_rows({ count: 2 }) }))
    expect(await within(dialog).findByRole("alert")).toBeTruthy()
    expect(screen.getByRole("dialog", { name: m.importdlg_title() })).toBeTruthy()
    expect(host.frames.every((f) => f.state.imported.length === 0)).toBe(true)
  })

  it("is unavailable for intake's reason while Review is read-only, in the status line and the palette", async () => {
    await open(undefined, { reason: "Intake is locked" })
    const button = within(statusLine()).getByRole("button", { name: m.review_import_measurements_ellipsis() })
    expect(button.getAttribute("aria-disabled") ?? String((button as HTMLButtonElement).disabled)).toMatch(/true/)
    const command = palette!("Review").find((c) => c.label === m.review_import_measurements_ellipsis())
    expect(command?.unavailable).toContain("Intake is locked")
  })
})

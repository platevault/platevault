import "@/test/jsdom-render"
import { QueryClientProvider } from "@tanstack/react-query"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterEach, beforeAll, afterAll, describe, expect, it, vi } from "vitest"
import { createQueryClient } from "@/api/query"
import { m } from "@/lib/i18n"
import { commandsSent, importReview, type ReviewHost, refusalOf, reviewHost, SESSION_ID } from "./__fixtures__/review-host"
import { frameColumns, importedFwhm } from "./columns"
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

// These cases spell clock times, and the UI shows them in the user's zone, so
// they run in Asia/Dubai (UTC+4, no DST) and expect the UTC instants shifted by
// four hours. A zone other than UTC makes a caller that hard-codes UTC fail.
const runnerZone = process.env.TZ
beforeAll(() => {
  process.env.TZ = "Asia/Dubai"
})
afterAll(() => {
  if (runnerZone === undefined) delete process.env.TZ
  else process.env.TZ = runnerZone
})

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
    expect(approved.textContent).toContain(m.importdlg_not_imported())
    expect(commandsSent(host, "pix_confirm_import")).toEqual([])

    await user.click(within(dialog).getByRole("button", { name: m.importdlg_import_rows({ count: 2 }) }))
    await waitFor(() => expect(screen.queryByRole("dialog", { name: m.importdlg_title() })).toBeNull())
    expect(commandsSent(host, "pix_confirm_import")).toHaveLength(1)
    expect(commandsSent(host, "pix_confirm_import")[0]!.args).toMatchObject({ reviewId: "import-1", resolutions: [] })
    expect(toasts).toHaveBeenCalledWith({ message: m.importdlg_attached_summary({ count: 2 }), href: `/sessions/${SESSION_ID}` })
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
    expect(options.map((o) => o.textContent)).toEqual([
      m.importdlg_unattached(),
      `M42_Ha_300s_0003.fits · ${host.frames[2]!.display.path.display} · 01:15 · 300 s`,
      `M42_Ha_300s_0004.fits · ${host.frames[3]!.display.path.display} · 01:20 · 300 s`,
    ])
    await user.click(screen.getByRole("option", { name: new RegExp("^M42_Ha_300s_0004.fits") }))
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
    // The held row is named with its reason, and the good row still imports.
    expect(within(dialog).getByRole("list", { name: m.importdlg_held_title() }).textContent).toContain(`${m.importdlg_row_n({ n: "9" })}: ${m.importdlg_row_not_attached_indexed()}`)
    expect(dialog.textContent).toContain(m.importdlg_attach_none({ count: 3 }))
    await user.click(within(dialog).getByRole("button", { name: m.importdlg_import_rows({ count: 1 }) }))
    await waitFor(() => expect(commandsSent(host, "pix_confirm_import")).toHaveLength(1))
    expect(commandsSent(host, "pix_confirm_import")[0]!.args).toMatchObject({ resolutions: [] })
    await waitFor(() => expect(toasts).toHaveBeenCalledWith({ message: m.importdlg_attached_summary({ count: 1 }), href: `/sessions/${SESSION_ID}` }))
    expect(host.frames[1]!.state.imported).toEqual([])
    expect(host.frames[0]!.state.imported.length).toBeGreaterThan(0)
  })

  it("shows a frame the library refuses as changed since review as changed, and imports nothing until the export is reviewed again", async () => {
    const { host, user } = await open((h) => {
      h.refuse.pix_confirm_import = refusalOf("conflict", "review", h.frames[0]!.asset.id)
    })
    const dialog = await reviewMapping(user)
    expect(rowOf(dialog, 8).textContent).not.toContain(m.importdlg_badge_changed())
    await user.click(within(dialog).getByRole("button", { name: m.importdlg_import_rows({ count: 2 }) }))
    await waitFor(() => expect(rowOf(dialog, 8).textContent).toContain(m.importdlg_badge_changed()))
    expect(within(dialog).getByRole("list", { name: m.importdlg_held_title() }).textContent).toContain(m.importdlg_changed_since_review())
    const confirm = within(dialog).getByRole("button", { name: m.verb_retry() })
    expect(confirm.getAttribute("aria-disabled") ?? (confirm as HTMLButtonElement).disabled.toString()).toMatch(/true/)
    expect(host.frames.every((f) => f.state.imported.length === 0)).toBe(true)
  })

  it("tells look-alike ambiguous choices apart by path, time and exposure", async () => {
    const { host, user } = await open((h) => {
      h.frames[3] = { ...h.frames[3]!, display: { ...h.frames[3]!.display, name: h.frames[2]!.display.name } }
    })
    const dialog = await reviewMapping(user)
    await user.click(within(rowOf(dialog, 10)).getByRole("combobox", { name: m.importdlg_attach_to() }))
    const labels = (await screen.findAllByRole("option")).slice(1).map((o) => o.textContent ?? "")
    expect(new Set(labels).size).toBe(2)
    labels.forEach((label, i) => expect(label).toContain(host.frames[2 + i]!.display.path.display))
  })

  it("gives an unmapped column the parser's reason", async () => {
    const { user } = await open((h) => {
      const review = importReview(h.frames)
      review.columns = review.columns.map((c) => (c.header === "Eccentricity" ? { ...c, class: "unavailable", units: null, reason: "circular_psf" } : c))
      h.importReview = review
    })
    const dialog = await reviewMapping(user)
    const columns = within(dialog).getByRole("table", { name: m.importdlg_column_mapping() })
    const row = within(columns).getByRole("rowheader", { name: "Eccentricity" }).closest("tr")!
    expect(row.textContent).toContain(m.importdlg_not_imported())
  })

  it("ignores a read that answers after its dialog closed", async () => {
    let release = () => {}
    const { host, user } = await open((h) => {
      h.importHold = new Promise((resolve) => (release = resolve))
    })
    await user.click(screen.getByRole("button", { name: m.review_import_measurements_ellipsis() }))
    let dialog = await screen.findByRole("dialog", { name: m.importdlg_title() })
    await user.click(within(dialog).getByRole("button", { name: m.importdlg_choose_export() }))
    await waitFor(() => expect(commandsSent(host, "pix_review_import")).toHaveLength(1))
    await user.keyboard("{Escape}")
    await waitFor(() => expect(screen.queryByRole("dialog", { name: m.importdlg_title() })).toBeNull())
    await user.click(screen.getByRole("button", { name: m.review_import_measurements_ellipsis() }))
    dialog = await screen.findByRole("dialog", { name: m.importdlg_title() })
    release()
    await new Promise((resolve) => setTimeout(resolve, 50))
    expect(within(dialog).queryByRole("table", { name: m.importdlg_rows() })).toBeNull()
    expect(dialog.textContent).toContain(m.importdlg_blocked_choose())
  })

  it("counts the rows left unattached from the same mapping as the import button", async () => {
    const { user } = await open()
    const dialog = await reviewMapping(user)
    expect(dialog.textContent).toContain(m.importdlg_attach_none({ count: 2 }))
    await user.click(within(rowOf(dialog, 10)).getByRole("combobox", { name: m.importdlg_attach_to() }))
    await user.click((await screen.findAllByRole("option"))[2]!)
    within(dialog).getByRole("button", { name: m.importdlg_import_rows({ count: 3 }) })
    expect(dialog.textContent).toContain(m.importdlg_attach_none({ count: 1 }))
  })

  it("reads imported values as imported with their import date, lists every mapped value and shows earlier bytes as history", async () => {
    const { host, user } = await open()
    const dialog = await reviewMapping(user)
    await user.click(within(dialog).getByRole("button", { name: m.importdlg_import_rows({ count: 2 }) }))
    await waitFor(() => expect(screen.queryByRole("dialog", { name: m.importdlg_title() })).toBeNull())
    const table = screen.getByRole("table", { name: m.review_frames_in_review() })
    const row = () => within(table).getByRole("rowheader", { name: "M42_Ha_300s_0001.fits" }).closest("tr")!
    await waitFor(() => expect(row().textContent).toContain(m.review_value_px({ value: "2.81" })))
    const marker = within(row()).getByRole("button", { name: m.tips_note_named({ number: 1, label: m.review_col_fwhm_imported() }) })
    expect(marker).toHaveAccessibleDescription(new RegExp(`${m.importdlg_imported_at()}: `))
    expect(marker).not.toHaveAccessibleDescription(new RegExp(`${m.review_note_measured()}: `))
    expect(marker).toHaveAccessibleDescription(/Eccentricity: 0\.42/)

    // The frame's bytes changed after import: the old FWHM is history, not current.
    const differs = { ...host.frames[0]!, state: { ...host.frames[0]!.state, imported: host.frames[0]!.state.imported.map((v) => ({ ...v, drift: "differs" as const })) } }
    expect(importedFwhm(differs)).toBeNull()
  })

  it("keeps the FWHM cell and its note on the same import when a later import has no FWHM", async () => {
    const { host, user } = await open()
    const dialog = await reviewMapping(user)
    await user.click(within(dialog).getByRole("button", { name: m.importdlg_import_rows({ count: 2 }) }))
    await waitFor(() => expect(screen.queryByRole("dialog", { name: m.importdlg_title() })).toBeNull())
    const [a] = host.frames[0]!.state.imported.filter((v) => v.column === "FWHM")
    expect(a).toBeDefined()
    // Import B (newer, other method) carries Stars only; A still supplies the displayed FWHM.
    const b = { ...a!, importId: "import-b", column: "Stars", value: 42, raw: "42", units: null, importedAt: "2026-10-14T09:01:00Z", source: { kind: "imported" as const, format: "subframe_selector_csv" as const, moduleVersion: "B-method", psfType: null } }
    const frame = { ...host.frames[0]!, state: { ...host.frames[0]!.state, imported: [b, ...host.frames[0]!.state.imported] } }
    const column = frameColumns(m).find((c) => c.id === "fwhm-imported")!
    const { container } = render(<>{column.cell(frame)}</>)
    expect(container.textContent).toContain("2.81")
    const marker = within(container).getByRole("button", { name: m.tips_note_named({ number: 1, label: m.review_col_fwhm_imported() }) })
    expect(marker).not.toHaveAccessibleDescription(/B-method/)
    expect(marker).not.toHaveAccessibleDescription(/Stars/)
    expect(marker).toHaveAccessibleDescription(/Eccentricity: 0\.42/)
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

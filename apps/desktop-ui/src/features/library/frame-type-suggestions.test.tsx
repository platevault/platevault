/**
 * Frame-type suggestion in session intake (spec 053 FR-001, FR-006 to FR-010,
 * FR-012): the pass is opt-in, shows each suggestion with its confidence and
 * measured reason, flags an IMAGETYP the measurement contradicts, and asking
 * sends only the read-only `suggest_frame_type`. A frame is re-typed only by an
 * explicit Accept, one frame or the preselected batch; Decline writes nothing.
 */
import "@/test/jsdom-render"
import { QueryClientProvider } from "@tanstack/react-query"
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks"
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import { afterEach, describe, expect, it, vi } from "vitest"
import type { Asset_Serialize, FrameSuggestionRow } from "@/api/ipc"
import { createQueryClient } from "@/api/query"
import { DEFAULT_LOCALE } from "@/lib/i18n"
import { setLocale } from "@/app/preferences"
import { FrameTypeSuggestions } from "./frame-type-suggestions"

const TEST_MS = 20_000

afterEach(() => {
  cleanup()
  clearMocks()
  setLocale(DEFAULT_LOCALE)
})

const asset = (id: string, name: string, imageType?: string) => ({ id, decisionRevision: 1, fingerprint: { id }, availability: "available", relativePath: { encoding: "unix-bytes", payload: [...new TextEncoder().encode(`night/${name}`)], display: `night/${name}` }, effective: { imageType: imageType ?? null } }) as unknown as Asset_Serialize

const ASSETS = [asset("a1", "flat_001.fits", "LIGHT"), asset("a2", "light_001.fits", "LIGHT"), asset("a3", "dwarf_001.fits"), asset("a4", "broken.fits", "SKY"), asset("a5", "unlabelled_flat.fits")]

const suggested = (over: Record<string, unknown>) => ({
  kind: "suggested",
  candidates: ["flat"],
  masterOrProcessed: false,
  confidence: "high",
  confidenceScore: 0.9,
  reason: "median 52% of full scale, 2.0 s",
  medianFraction: 0.52,
  preselect: true,
  disagreesWithImagetyp: false,
  ...over,
})

const FRAMES: FrameSuggestionRow[] = [
  { assetId: "a1", imagetyp: { kind: "known", frameType: "light" }, recorded: { kind: "known", frameType: "light" }, suggestion: suggested({ disagreesWithImagetyp: true }) } as FrameSuggestionRow,
  { assetId: "a2", imagetyp: { kind: "known", frameType: "light" }, recorded: { kind: "known", frameType: "light" }, suggestion: suggested({ candidates: ["light", "dark"], confidence: "low", confidenceScore: 0.3, reason: "median 4% of full scale, 300 s", medianFraction: 0.04, preselect: false }) } as FrameSuggestionRow,
  { assetId: "a3", imagetyp: { kind: "absent" }, recorded: { kind: "absent" }, suggestion: suggested({ candidates: ["bias"], confidence: "medium", reason: "median 1% of full scale, 0.001 s", preselect: false }) } as FrameSuggestionRow,
  { assetId: "a4", imagetyp: { kind: "unrecognised", text: "SKY" }, recorded: { kind: "unrecognised", text: "SKY" }, suggestion: { kind: "could_not_measure", reason: "file truncated" } } as FrameSuggestionRow,
  { assetId: "a5", imagetyp: { kind: "absent" }, recorded: { kind: "absent" }, suggestion: suggested({ reason: "median 55% of full scale, 2.0 s" }) } as FrameSuggestionRow,
]

const APPLIED = { assets: [], sessions: [{ id: "s1" }], predecessors: [], lineage: null, projectConsequences: [], associationRefresh: null, correctionId: "c1" }

function mount(sent: string[], writes: Record<string, unknown>[] = [], onApplied?: (id: string) => void, frames: FrameSuggestionRow[] = FRAMES, readOnly = false) {
  mockIPC((command, args) => {
    sent.push(command)
    if (command === "suggest_frame_type") return { sessionId: "s1", frames }
    if (command === "apply_frame_type_suggestion") {
      writes.push(args as Record<string, unknown>)
      return APPLIED
    }
    return null
  })
  render(
    <QueryClientProvider client={createQueryClient()}>
      <FrameTypeSuggestions sessionId="s1" assets={ASSETS} readOnly={readOnly} onApplied={onApplied} />
    </QueryClientProvider>,
  )
}

async function suggest() {
  fireEvent.click(await screen.findByRole("button", { name: "Suggest frame types" }))
  await waitFor(() => expect(screen.getByText("flat_001.fits")).toBeTruthy(), { timeout: TEST_MS })
}

const acceptIn = (name: string) => within(row(name)).getByRole("button", { name: "Accept" })

const row = (name: string) => screen.getByRole("row", { name: new RegExp(name) })

describe("Frame-type suggestion in session intake", () => {
  it("reads nothing until the user asks", async () => {
    const sent: string[] = []
    mount(sent)
    await screen.findByRole("button", { name: "Suggest frame types" })
    expect(sent).toEqual([])
  })

  it("shows each suggestion with its confidence and measured reason, and sends only the read-only command", async () => {
    const sent: string[] = []
    mount(sent)
    fireEvent.click(await screen.findByRole("button", { name: "Suggest frame types" }))
    await waitFor(() => expect(screen.getByText("flat_001.fits")).toBeTruthy(), { timeout: TEST_MS })
    const flat = row("flat_001.fits")
    expect(within(flat).getByText("Flat")).toBeTruthy()
    expect(within(flat).getByText("High")).toBeTruthy()
    expect(within(flat).getByText("median 52% of full scale, 2.0 s")).toBeTruthy()
    // A frame the measurement cannot tell apart is shown as both, at low confidence.
    const ambiguous = row("light_001.fits")
    expect(within(ambiguous).getByText("Light / Dark")).toBeTruthy()
    expect(within(ambiguous).getByText("Low")).toBeTruthy()
    expect(within(row("dwarf_001.fits")).getByText("Bias")).toBeTruthy()
    expect(within(row("dwarf_001.fits")).getByText("Medium")).toBeTruthy()
    // A frame that cannot be measured is a row, never a fabricated type.
    expect(within(row("broken.fits")).getByText("Not measured")).toBeTruthy()
    expect(within(row("broken.fits")).getByText("file truncated")).toBeTruthy()
    expect(new Set(sent)).toEqual(new Set(["suggest_frame_type"]))
  }, 2 * TEST_MS)

  it("flags a recorded IMAGETYP the measurement contradicts, and no other frame", async () => {
    mount([])
    fireEvent.click(await screen.findByRole("button", { name: "Suggest frame types" }))
    await waitFor(() => expect(screen.getByText("flat_001.fits")).toBeTruthy(), { timeout: TEST_MS })
    // Labelled Light, measured Flat: flagged for review, the label untouched.
    const flat = row("flat_001.fits")
    expect(within(flat).getAllByText("Light").length).toBeGreaterThan(0)
    expect(within(flat).getByText("Disagrees")).toBeTruthy()
    expect(screen.getAllByText("Disagrees")).toHaveLength(1)
  }, 2 * TEST_MS)

  it("shows an unrecognised IMAGETYP as written and a missing one as a dash", async () => {
    mount([])
    fireEvent.click(await screen.findByRole("button", { name: "Suggest frame types" }))
    await waitFor(() => expect(screen.getByText("broken.fits")).toBeTruthy(), { timeout: TEST_MS })
    expect(within(row("broken.fits")).getAllByText("SKY").length).toBeGreaterThan(0)
    expect(within(row("dwarf_001.fits")).getAllByText("–").length).toBeGreaterThan(0)
  }, 2 * TEST_MS)

  it("reads again on a second request", async () => {
    const sent: string[] = []
    mount(sent)
    const button = await screen.findByRole("button", { name: "Suggest frame types" })
    fireEvent.click(button)
    await waitFor(() => expect(screen.getByText("flat_001.fits")).toBeTruthy(), { timeout: TEST_MS })
    fireEvent.click(button)
    await waitFor(() => expect(sent.filter((c) => c === "suggest_frame_type")).toHaveLength(2), { timeout: TEST_MS })
  }, 2 * TEST_MS)

  it("keeps a long list in its own scroll region so the last row can be reached", async () => {
    const many = Array.from({ length: 60 }, (_, i) => ({ assetId: `m${i}`, imagetyp: { kind: "known", frameType: "light" }, recorded: { kind: "known", frameType: "light" }, suggestion: suggested({ reason: `reason ${i}` }) }) as FrameSuggestionRow)
    const assets = many.map((f, i) => asset(f.assetId, `long_${String(i).padStart(3, "0")}.fits`))
    mockIPC((command) => (command === "suggest_frame_type" ? { sessionId: "s1", frames: many } : null))
    render(
      <QueryClientProvider client={createQueryClient()}>
        <FrameTypeSuggestions sessionId="s1" assets={assets} />
      </QueryClientProvider>,
    )
    fireEvent.click(await screen.findByRole("button", { name: "Suggest frame types" }))
    const region = await screen.findByRole("region", { name: "Frame types" }, { timeout: TEST_MS })
    // The region scrolls on its own (bounded height) and the table windows against it.
    expect(region.style.overflowY).toBe("auto")
    expect(region.style.maxHeight).not.toBe("")
    vi.spyOn(within(region).getByRole("table"), "getBoundingClientRect").mockImplementation(() => ({ top: -region.scrollTop }) as DOMRect)
    expect(screen.queryByText("long_059.fits")).toBeNull()
    region.scrollTop = 60 * 26
    fireEvent.scroll(region)
    await waitFor(() => expect(within(region).getByText("long_059.fits")).toBeTruthy(), { timeout: TEST_MS })
  }, 2 * TEST_MS)

  it("applies nothing until the user accepts, and accepting one frame sends only that frame", async () => {
    const sent: string[] = []
    const writes: Record<string, unknown>[] = []
    mount(sent, writes)
    await suggest()
    expect(writes).toEqual([])
    fireEvent.click(acceptIn("dwarf_001.fits"))
    await waitFor(() => expect(writes).toHaveLength(1), { timeout: TEST_MS })
    expect(writes[0]).toMatchObject({ sessionId: "s1", choices: [{ assetId: "a3", frameType: "bias", replaceRecorded: false }] })
    expect((writes[0]?.expected as { assetId: string }[]).map((e) => e.assetId)).toEqual(["a1", "a2", "a3", "a4", "a5"])
  }, 2 * TEST_MS)

  it("replaces a recorded type only on that frame's own Accept", async () => {
    const writes: Record<string, unknown>[] = []
    mount([], writes)
    await suggest()
    fireEvent.click(acceptIn("flat_001.fits"))
    await waitFor(() => expect(writes).toHaveLength(1), { timeout: TEST_MS })
    expect(writes[0]).toMatchObject({ choices: [{ assetId: "a1", frameType: "flat", replaceRecorded: true }] })
  }, 2 * TEST_MS)

  it("offers a light-or-dark frame an Accept per type it does not record, and no one-click Accept", async () => {
    const writes: Record<string, unknown>[] = []
    mount([], writes)
    await suggest()
    expect(within(row("light_001.fits")).queryByRole("button", { name: "Accept" })).toBeNull()
    fireEvent.click(within(row("light_001.fits")).getByRole("button", { name: "Actions for light_001.fits" }))
    const dark = await screen.findByRole("menuitem", { name: "Accept Dark" })
    // The frame already records Light, so only Dark is offered.
    expect(screen.queryByRole("menuitem", { name: "Accept Light" })).toBeNull()
    fireEvent.click(dark)
    await waitFor(() => expect(writes).toHaveLength(1), { timeout: TEST_MS })
    expect(writes[0]).toMatchObject({ choices: [{ assetId: "a2", frameType: "dark", replaceRecorded: true }] })
  }, 2 * TEST_MS)

  it("batch-accepts only the preselected frames that record no type", async () => {
    const writes: Record<string, unknown>[] = []
    mount([], writes)
    await suggest()
    fireEvent.click(screen.getByRole("button", { name: "Accept preselected" }))
    await waitFor(() => expect(writes).toHaveLength(1), { timeout: TEST_MS })
    // a1 is preselected but records LIGHT, a2 and a3 are not preselected: only a5 goes.
    expect(writes[0]?.choices).toEqual([{ assetId: "a5", frameType: "flat", replaceRecorded: false }])
  }, 2 * TEST_MS)

  it("declining writes nothing and keeps the frame out of the batch", async () => {
    const sent: string[] = []
    mount(sent)
    await suggest()
    fireEvent.click(within(row("unlabelled_flat.fits")).getByRole("button", { name: "Actions for unlabelled_flat.fits" }))
    fireEvent.click(await screen.findByRole("menuitem", { name: "Decline" }))
    await waitFor(() => expect(within(row("unlabelled_flat.fits")).getByText(/Declined/)).toBeTruthy(), { timeout: TEST_MS })
    expect(screen.queryByRole("button", { name: "Accept preselected" })).toBeNull()
    expect(within(row("unlabelled_flat.fits")).queryByRole("button", { name: "Accept" })).toBeNull()
    expect(sent).not.toContain("apply_frame_type_suggestion")
  }, 2 * TEST_MS)

  it("names the successor session after an accept regroups the frames", async () => {
    const opened: string[] = []
    const writes: Record<string, unknown>[] = []
    mockIPC((command, args) => {
      if (command === "suggest_frame_type") return { sessionId: "s1", frames: FRAMES }
      if (command === "apply_frame_type_suggestion") {
        writes.push(args as Record<string, unknown>)
        return { ...APPLIED, sessions: [{ id: "s2" }] }
      }
      return null
    })
    render(
      <QueryClientProvider client={createQueryClient()}>
        <FrameTypeSuggestions sessionId="s1" assets={ASSETS} onApplied={(id) => opened.push(id)} />
      </QueryClientProvider>,
    )
    await suggest()
    fireEvent.click(acceptIn("dwarf_001.fits"))
    await waitFor(() => expect(opened).toEqual(["s2"]), { timeout: TEST_MS })
  }, 2 * TEST_MS)

  it("offers no Accept on a read-only Review step, row or batch, and still lets the user Suggest", async () => {
    const sent: string[] = []
    mount(sent, [], undefined, FRAMES, true)
    await suggest()
    expect(screen.queryByRole("button", { name: "Accept preselected" })).toBeNull()
    for (const name of ["dwarf_001.fits", "unlabelled_flat.fits", "flat_001.fits"]) {
      expect(within(row(name)).queryByRole("button", { name: "Accept" })).toBeNull()
    }
    expect(within(row("light_001.fits")).queryByRole("button", { name: "Actions for light_001.fits" })).toBeNull()
    expect(sent).not.toContain("apply_frame_type_suggestion")
  }, 2 * TEST_MS)

  it("judges a frame by the normalised type the catalog records, not the header or the raw text", async () => {
    const frames = [{ assetId: "a6", imagetyp: { kind: "absent" }, recorded: { kind: "known", frameType: "flat" }, suggestion: suggested({}) } as FrameSuggestionRow]
    const assets = [asset("a6", "corrected_flat.fits", "Flat Frame")]
    mockIPC((command) => (command === "suggest_frame_type" ? { sessionId: "s1", frames } : null))
    render(
      <QueryClientProvider client={createQueryClient()}>
        <FrameTypeSuggestions sessionId="s1" assets={assets} />
      </QueryClientProvider>,
    )
    fireEvent.click(await screen.findByRole("button", { name: "Suggest frame types" }))
    await waitFor(() => expect(screen.getByText("corrected_flat.fits")).toBeTruthy(), { timeout: TEST_MS })
    // The header holds nothing, the correction already records Flat: nothing to accept, and the recorded value is shown.
    const flat = row("corrected_flat.fits")
    expect(within(flat).queryByRole("button", { name: "Accept" })).toBeNull()
    expect(within(flat).getAllByText("Flat").length).toBeGreaterThan(1)
    expect(screen.queryByRole("button", { name: "Accept preselected" })).toBeNull()
  }, 2 * TEST_MS)
})

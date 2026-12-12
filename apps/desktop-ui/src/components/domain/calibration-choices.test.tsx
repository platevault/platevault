import { createMemoryHistory, createRootRoute, createRouter, RouterProvider } from "@tanstack/react-router"
import { act, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { type ReactNode, useState } from "react"
import { describe, expect, it, vi } from "vitest"
import { CHOICE_ROWS, CHOICE_SESSIONS, ONE_SESSION_ROWS, READ_ONLY_ROWS } from "@/app/catalogue/fixtures/calibration"
import { libraryFailure, SUCCEEDED } from "@/app/catalogue/fixtures/results"
import { m, say, verbatim } from "@/lib/i18n"
import { CalibrationChoices, type CalibrationChoiceRow } from "./calibration-choices"
import { CHOICE_STATE_NAME, KIND_NAME, NO_KIND_NAME } from "./calibration-model"

const { suggested: SUGGESTED, pinned: PINNED } = CHOICE_SESSIONS

/** The table's links go through the router, so it renders inside one. */
function inRouter(node: ReactNode) {
  const router = createRouter({ routeTree: createRootRoute({ component: () => node }), history: createMemoryHistory({ initialEntries: ["/"] }) })
  return render(<RouterProvider router={router} />)
}

const row = (rows: CalibrationChoiceRow[], sessionId: string, kind: CalibrationChoiceRow["kind"]) => rows.find((r) => r.sessionId === sessionId && r.kind === kind)!
const rowOf = (name: string) => screen.getByRole("rowheader", { name }).closest("tr") as HTMLElement
const pinnedRows = CHOICE_ROWS.filter((r) => r.sessionId === PINNED)

/** Tabs on until `element` has focus: the header's sort buttons come before the table's one row stop. */
async function tabTo(user: ReturnType<typeof userEvent.setup>, element: HTMLElement) {
  for (let i = 0; i < 20 && document.activeElement !== element; i++) await user.tab()
  expect(element).toHaveFocus()
}

/** The key Choose ▸ passes for offers with no key of their own: the cautions shown, order aside. */
const keyOf = (cautions: readonly unknown[]) => JSON.stringify(cautions.map((c) => JSON.stringify(c)).sort())

/** Choose ▸ on the row named `rowName`, then the item `label`: the review it opens. */
async function chooseFromMenu(user: ReturnType<typeof userEvent.setup>, rowName: string, label: string) {
  rowOf(rowName).focus()
  await user.keyboard("{Shift>}{F10}{/Shift}")
  const menu = await screen.findByRole("menu", { name: rowName })
  const item = within(menu).getByRole("menuitem", { name: m.verb_choose() })
  await waitFor(() => expect(menu).toContainElement(document.activeElement as HTMLElement))
  for (let i = 0; i < 10 && document.activeElement !== item; i++) await user.keyboard("{ArrowDown}")
  await waitFor(() => expect(item).toHaveFocus())
  await user.keyboard("{ArrowRight}")
  const pick = await screen.findByRole("menuitem", { name: label })
  await waitFor(() => expect(pick.closest("[role=menu]")).toContainElement(document.activeElement as HTMLElement))
  for (let i = 0; i < 10 && document.activeElement !== pick; i++) await user.keyboard("{ArrowDown}")
  await waitFor(() => expect(pick).toHaveFocus())
  await user.keyboard("{Enter}")
  return screen.findByRole("alertdialog")
}

function renderChoices(rows: CalibrationChoiceRow[], extra: Partial<Parameters<typeof CalibrationChoices>[0]> = {}) {
  const calls = { onConfirm: vi.fn(() => SUCCEEDED), onPick: vi.fn(() => SUCCEEDED), onNo: vi.fn(() => SUCCEEDED) }
  inRouter(<CalibrationChoices label="Calibration" rows={rows} {...calls} {...extra} />)
  return calls
}

describe("CalibrationChoices", () => {
  it("words every state, in one group per session headed by a link to it, in the order given", async () => {
    renderChoices(CHOICE_ROWS)
    const table = await screen.findByRole("table", { name: "Calibration" })
    const heads = [...new Set(CHOICE_ROWS.map((r) => r.sessionId))].map((id) => say(m, CHOICE_ROWS.find((r) => r.sessionId === id)!.session))
    // The group headers: the only links in the body's header cells (a raw flat's source link sits in a data cell).
    const links = [...table.querySelectorAll("tbody th a[href]")].map((a) => a.textContent)
    expect(links).toEqual(heads)
    expect(within(table).getAllByText(say(m, CHOICE_STATE_NAME.suggested)).length).toBeGreaterThan(0)
    expect(within(table).getAllByText(say(m, CHOICE_STATE_NAME.waiting)).length).toBeGreaterThan(0)
    expect(within(table).getAllByText(m.calibration_choice_pinned_auto()).length).toBeGreaterThan(0)
    expect(within(table).getByText(m.calibration_choice_none_camera({ choice: say(m, NO_KIND_NAME.dark) }))).toBeInTheDocument()
    expect(within(table).getAllByText(m.calibration_choices_no_match()).length).toBeGreaterThan(0)
  })

  it("reads a pinned file that changed as changed, a user's No as its word, and links a pinned master to the Calibration library", async () => {
    renderChoices(READ_ONLY_ROWS, { changeable: false })
    const table = await screen.findByRole("table", { name: "Calibration" })
    expect(within(table).getByText(m.status_drifted())).toBeInTheDocument()
    expect(within(table).getByText(say(m, NO_KIND_NAME.bias))).toBeInTheDocument()
    expect(row(pinnedRows, PINNED, "dark")).toMatchObject({ choice: { state: "pinned", by: "matching" }, health: "ok", sourceLink: { to: "/calibration" } })
  })

  it("never offers under Choose ▸ the pin a kind already holds", () => {
    const dark = row(pinnedRows, PINNED, "dark")
    if (dark.choice.state !== "pinned") throw new Error("the sample dark is pinned")
    const pinnedSource = dark.choice.source
    expect(dark.offers.some((o) => JSON.stringify(o.source) === JSON.stringify(pinnedSource))).toBe(false)
  })

  it("calls the host's callbacks and writes nothing itself: Enter confirms a suggestion, the row menu sets No", async () => {
    const user = userEvent.setup()
    const rows = ONE_SESSION_ROWS
    const before = structuredClone(rows)
    const calls = renderChoices(rows)
    const flat = say(m, KIND_NAME.flat)
    await screen.findByRole("table", { name: "Calibration" })

    // The table is one Tab stop, on its current row (the first); Enter runs the row's primary action, Confirm.
    await tabTo(user, rowOf(say(m, KIND_NAME.dark)))
    await user.keyboard("{ArrowDown}")
    expect(rowOf(flat)).toHaveFocus()
    await user.keyboard("{Enter}")
    await waitFor(() => expect(calls.onConfirm).toHaveBeenCalledWith([{ sessionId: SUGGESTED, kind: "flat" }]))

    // Shift+F10 opens the row's menu, named after it; No flats runs onNo, and focus returns to the row.
    await user.keyboard("{Shift>}{F10}{/Shift}")
    const menu = await screen.findByRole("menu", { name: flat })
    const no = within(menu).getByRole("menuitem", { name: say(m, NO_KIND_NAME.flat) })
    for (let i = 0; i < 10 && document.activeElement !== no; i++) await user.keyboard("{ArrowDown}")
    await user.keyboard("{Enter}")
    await waitFor(() => expect(calls.onNo).toHaveBeenCalledWith([{ sessionId: SUGGESTED, kind: "flat" }]))
    await waitFor(() => expect(rowOf(flat)).toHaveFocus())

    expect(rows).toEqual(before)
  })

  it("offers Choose ▸ with the row's revision, and opens a row's evidence one level deep", async () => {
    const user = userEvent.setup()
    const rows = ONE_SESSION_ROWS
    const flat = row(rows, SUGGESTED, "flat")
    const calls = renderChoices(rows)
    await screen.findByRole("table", { name: "Calibration" })
    const flatName = say(m, KIND_NAME.flat)

    await user.click(within(rowOf(flatName)).getByRole("button", { name: m.table_row_details({ name: flatName }) }))
    const evidence = await screen.findByRole("table", { name: m.calibration_choices_evidence_of({ name: flatName }) })
    expect(within(evidence).getByRole("columnheader", { name: m.calibration_choices_col_lights() })).toBeInTheDocument()
    expect(within(evidence).getAllByRole("row").length).toBeGreaterThan(1)

    // A source every check pins is one click under Choose ▸; choosing it passes the row's revision.
    const offer = flat.offers.find((o) => o.verdict === "pin")!
    const label = say(m, offer.label)
    rowOf(flatName).focus()
    await user.keyboard("{Shift>}{F10}{/Shift}")
    const menu = await screen.findByRole("menu", { name: flatName })
    const choose = within(menu).getByRole("menuitem", { name: m.verb_choose() })
    // Each menu moves focus into itself after it renders: wait for that before stepping, or a key lands on nothing.
    await waitFor(() => expect(menu).toContainElement(document.activeElement as HTMLElement))
    for (let i = 0; i < 10 && document.activeElement !== choose; i++) await user.keyboard("{ArrowDown}")
    await waitFor(() => expect(choose).toHaveFocus())
    await user.keyboard("{ArrowRight}")
    const item = await screen.findByRole("menuitem", { name: label })
    await waitFor(() => expect(item.closest("[role=menu]")).toContainElement(document.activeElement as HTMLElement))
    for (let i = 0; i < 10 && document.activeElement !== item; i++) await user.keyboard("{ArrowDown}")
    await waitFor(() => expect(item).toHaveFocus())
    await user.keyboard("{Enter}")
    await waitFor(() => expect(calls.onPick).toHaveBeenCalledWith({ sessionId: SUGGESTED, kind: "flat", source: offer.source, expectRevision: flat.revision, offerKey: offer.key, cautionKey: "[]" }))
  })

  it("a cautioned pick shows Why this match and pins only on Confirm; Cancel leaves the pin unchanged", async () => {
    const user = userEvent.setup()
    const rows = ONE_SESSION_ROWS
    const flat = row(rows, SUGGESTED, "flat")
    const calls = renderChoices(rows)
    await screen.findByRole("table", { name: "Calibration" })
    const flatName = say(m, KIND_NAME.flat)
    const offer = flat.offers.find((o) => o.verdict === "suggest")!
    // It opens a review, so it reads with an ellipsis.
    const label = `${m.calibration_choices_offer_suggested({ source: say(m, offer.label) })}…`
    const choose = () => chooseFromMenu(user, flatName, label)

    // Choosing opens the review: the source's evidence, every check, and no write yet.
    let dialog = await choose()
    expect(within(dialog).getByRole("table", { name: m.calibration_choices_evidence_of({ name: flatName }) })).toBeInTheDocument()
    expect(calls.onPick).not.toHaveBeenCalled()
    await user.click(within(dialog).getByRole("button", { name: m.verb_cancel() }))
    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull())
    expect(calls.onPick).not.toHaveBeenCalled()
    // Focus goes back to the row it was chosen on, not to the menu that is gone.
    await waitFor(() => expect(rowOf(flatName)).toHaveFocus())

    // A refused Confirm keeps the review open with the error; nothing closes on its own.
    calls.onPick.mockImplementationOnce(() => libraryFailure("conflict", "review", "calibrationReassign") as never)
    dialog = await choose()
    await user.click(within(dialog).getByRole("button", { name: m.verb_confirm() }))
    await waitFor(() => expect(calls.onPick).toHaveBeenCalledTimes(1))
    expect(screen.getByRole("alertdialog")).toBeInTheDocument()
    await user.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: m.verb_cancel() }))
    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull())

    // Confirm pins exactly the offer reviewed, at the row's revision, then closes and returns to the row.
    dialog = await choose()
    await user.click(within(dialog).getByRole("button", { name: m.verb_confirm() }))
    await waitFor(() => expect(calls.onPick).toHaveBeenCalledTimes(2))
    expect(calls.onPick).toHaveBeenLastCalledWith({ sessionId: SUGGESTED, kind: "flat", source: offer.source, expectRevision: flat.revision, offerKey: offer.key, cautionKey: keyOf(offer.evidence.cautions ?? []) })
    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull())
    await waitFor(() => expect(rowOf(flatName)).toHaveFocus())
  })

  it("refuses Confirm when the offer's cautions changed while the review was open, shows them, and pins only on a fresh Confirm", async () => {
    const user = userEvent.setup()
    const flatName = say(m, KIND_NAME.flat)
    const flat = row(ONE_SESSION_ROWS, SUGGESTED, "flat")
    const offer = flat.offers.find((o) => o.verdict === "suggest")!
    const added = verbatim("12 nights apart, limit 1")
    const cautions = [...(offer.evidence.cautions ?? []), added]
    // The same input, at the same row revision: only its cautions changed.
    const refreshed = ONE_SESSION_ROWS.map((r) => (r === flat ? { ...r, offers: r.offers.map((o) => (o.key === offer.key ? { ...o, evidence: { ...o.evidence, cautions } } : o)) } : r))
    let setRows: (rows: CalibrationChoiceRow[]) => void = () => {}
    const onPick = vi.fn(() => SUCCEEDED)
    function Host() {
      const [rows, set] = useState(ONE_SESSION_ROWS)
      setRows = set
      return <CalibrationChoices label="Calibration" rows={rows} onConfirm={vi.fn()} onPick={onPick} onNo={vi.fn()} />
    }
    inRouter(<Host />)
    await screen.findByRole("table", { name: "Calibration" })
    let dialog = await chooseFromMenu(user, flatName, `${m.calibration_choices_offer_suggested({ source: say(m, offer.label) })}…`)
    expect(within(dialog).queryByText(say(m, added), { exact: false })).toBeNull()

    act(() => setRows(refreshed))
    await user.click(within(dialog).getByRole("button", { name: m.verb_confirm() }))
    // No write, so the old pin stays: the new caution and why are shown instead.
    dialog = screen.getByRole("alertdialog")
    expect(onPick).not.toHaveBeenCalled()
    expect(within(dialog).getByText(m.calibration_choices_review_changed())).toBeInTheDocument()
    expect(within(dialog).getByText(say(m, added), { exact: false })).toBeInTheDocument()

    await user.click(within(dialog).getByRole("button", { name: m.verb_confirm() }))
    await waitFor(() => expect(onPick).toHaveBeenCalledTimes(1))
    expect(onPick).toHaveBeenCalledWith({ sessionId: SUGGESTED, kind: "flat", source: offer.source, expectRevision: flat.revision, offerKey: offer.key, cautionKey: keyOf(cautions) })
  })

  it("returns focus to the row in the table the pick came from, when two tables share a row", async () => {
    const user = userEvent.setup()
    const rows = ONE_SESSION_ROWS
    const offer = row(rows, SUGGESTED, "flat").offers.find((o) => o.verdict === "suggest")!
    const fns = { onConfirm: vi.fn(() => SUCCEEDED), onPick: vi.fn(() => SUCCEEDED), onNo: vi.fn(() => SUCCEEDED) }
    inRouter(
      <>
        <CalibrationChoices label="First" rows={rows} {...fns} />
        <CalibrationChoices label="Second" rows={rows} {...fns} />
      </>,
    )
    const second = await screen.findByRole("table", { name: "Second" })
    const flatName = say(m, KIND_NAME.flat)
    const flat = within(second).getByRole("rowheader", { name: flatName }).closest("tr") as HTMLElement
    flat.focus()
    await user.keyboard("{Shift>}{F10}{/Shift}")
    const menu = await screen.findByRole("menu", { name: flatName })
    const choose = within(menu).getByRole("menuitem", { name: m.verb_choose() })
    await waitFor(() => expect(menu).toContainElement(document.activeElement as HTMLElement))
    for (let i = 0; i < 10 && document.activeElement !== choose; i++) await user.keyboard("{ArrowDown}")
    await waitFor(() => expect(choose).toHaveFocus())
    await user.keyboard("{ArrowRight}")
    const pick = await screen.findByRole("menuitem", { name: `${m.calibration_choices_offer_suggested({ source: say(m, offer.label) })}…` })
    await waitFor(() => expect(pick.closest("[role=menu]")).toContainElement(document.activeElement as HTMLElement))
    for (let i = 0; i < 10 && document.activeElement !== pick; i++) await user.keyboard("{ArrowDown}")
    await waitFor(() => expect(pick).toHaveFocus())
    await user.keyboard("{Enter}")
    const dialog = await screen.findByRole("alertdialog")
    await user.click(within(dialog).getByRole("button", { name: m.verb_cancel() }))
    await waitFor(() => expect(flat).toHaveFocus())
  })

  it("not changeable: no row actions, the evidence still opens", async () => {
    renderChoices(ONE_SESSION_ROWS, { changeable: false })
    const table = await screen.findByRole("table", { name: "Calibration" })
    expect(within(table).queryByRole("button", { name: m.verb_confirm() })).not.toBeInTheDocument()
    expect(within(table).getAllByRole("button", { name: m.table_row_details({ name: say(m, KIND_NAME.flat) }) }).length).toBe(1)
  })

  it("shows its loading, empty and error states", async () => {
    const onRetry = vi.fn()
    const { unmount } = inRouter(<CalibrationChoices label="Calibration" rows={[]} onConfirm={vi.fn()} onPick={vi.fn()} onNo={vi.fn()} />)
    expect(await screen.findByText(m.calibration_choices_empty())).toBeInTheDocument()
    unmount()
    inRouter(<CalibrationChoices label="Calibration" rows={[]} error={{ message: "Can't read", onRetry }} onConfirm={vi.fn()} onPick={vi.fn()} onNo={vi.fn()} />)
    await userEvent.setup().click(await screen.findByRole("button", { name: m.verb_retry() }))
    expect(onRetry).toHaveBeenCalledOnce()
  })

  it("boxed: draws no frame of its own inside a flush Box, and its own frame elsewhere", async () => {
    const rows = pinnedRows
    const { unmount } = inRouter(<CalibrationChoices label="Calibration" rows={rows} boxed onConfirm={vi.fn()} onPick={vi.fn()} onNo={vi.fn()} />)
    const boxed = (await screen.findByRole("table", { name: "Calibration" })).parentElement!
    expect(boxed).toHaveClass("border-0", "rounded-none")
    unmount()
    renderChoices(rows)
    const framed = (await screen.findByRole("table", { name: "Calibration" })).parentElement!
    expect(framed).toHaveClass("border", "rounded-md")
    expect(framed).not.toHaveClass("border-0")
  })
})

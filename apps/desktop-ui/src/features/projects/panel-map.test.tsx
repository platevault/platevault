/**
 * The Project page's mosaic block (065 PRJ-FR-24, PRJ-FR-29, PRJ-AC-13,
 * PRJ-AC-46): the offer for framings that overlap, the panel map after both
 * are marked, and the balance warning with its editable band.
 */
import { cleanup, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { useState } from "react"
import { afterEach, describe, expect, it, vi } from "vitest"
import type { ActionResult, PanelOffer, ProjectGroup, ProjectWarning } from "@/api/ipc"
import { m } from "@/lib/i18n"
import { PanelMap } from "./panel-map"

afterEach(cleanup)

const group = (id: string, name: string, panel: boolean, ra: number): ProjectGroup => ({
  id,
  rigId: "redcat",
  name,
  panel,
  origin: "framing",
  optics: { cameraId: null, telescopeId: "redcat", focalLengthMm: "250", reducerId: null },
  framing: { raDeg: ra, decDeg: 41.6, skyAngleDeg: 0, field: { widthDeg: 4, heightDeg: 3 } },
  position: 0,
  subjectIds: ["m31"],
})

const OFFER: PanelOffer = { leftGroupId: "g1", rightGroupId: "g2", overlapPercent: 20 }
const OK: ActionResult<unknown> = { ok: true, data: null }
const BALANCE: ProjectWarning = {
  kind: "panel_balance",
  subjectId: "m31",
  channel: "Ha",
  unit: "seconds",
  bandPercent: 10,
  panels: [
    { groupId: "g1", amount: 7_200 },
    { groupId: "g2", amount: 3_600 },
  ],
}

/** Holds the groups the way the page does: marking re-reads them as panels with the names the library gives. */
function Host({ warnings = [], saveBand = () => Promise.resolve(OK) }: { warnings?: ProjectWarning[]; saveBand?: (percent: number) => Promise<ActionResult<unknown>> }) {
  const [groups, setGroups] = useState([group("g1", "RedCat · Framing 1", false, 10), group("g2", "RedCat · Framing 2", false, 11)])
  const names = (id: string) => groups.find((g) => g.id === id)!.name
  return (
    <PanelMap
      groups={groups}
      sessionCounts={new Map()}
      offers={[OFFER]}
      warnings={warnings}
      band={10}
      locked={false}
      subjectName={() => "M 31"}
      groupName={names}
      markPanels={(ids) => {
        setGroups((all) => all.map((g, i) => (ids.includes(g.id) ? { ...g, panel: true, name: `Panel ${i + 1}` } : g)))
        return Promise.resolve(OK)
      }}
      saveBand={saveBand}
    />
  )
}

describe("PanelMap", () => {
  it("offers two RedCat framings that overlap 20 % as panels, and shows Panel 1 and Panel 2 once both are marked (PRJ-AC-46)", async () => {
    const user = userEvent.setup()
    render(<Host />)
    expect(screen.getByText(m.project_panel_offer({ left: "RedCat · Framing 1", right: "RedCat · Framing 2", overlap: "20" }))).toBeInTheDocument()
    expect(screen.queryByRole("list", { name: m.mosaic_panels_label() })).toBeNull()
    await user.click(screen.getByRole("button", { name: m.project_panels_mark_both() }))
    const list = await screen.findByRole("list", { name: m.mosaic_panels_label() })
    expect(within(list).getByText("Panel 1")).toBeInTheDocument()
    expect(within(list).getByText("Panel 2")).toBeInTheDocument()
    expect(screen.getByRole("img", { name: m.mosaic_map_label({ count: 2 }) })).toBeInTheDocument()
    // Both groups are panels, so the offer is gone.
    expect(screen.queryByRole("button", { name: m.project_panels_mark_both() })).toBeNull()
  })

  it("warns when panels are outside the band, saves an edited N, and keeps the warning without blocking anything (PRJ-FR-24, PRJ-AC-13)", async () => {
    const user = userEvent.setup()
    const saveBand = vi.fn(() => Promise.resolve(OK))
    render(<Host warnings={[BALANCE]} saveBand={saveBand} />)
    await user.click(screen.getByRole("button", { name: m.project_panels_mark_both() }))
    expect(await screen.findByText(m.project_warning_panel_balance({ subject: "M 31", channel: "Ha", band: 10, panels: "Panel 1 2h, Panel 2 1h" }))).toBeInTheDocument()
    const save = screen.getByRole("button", { name: m.project_panel_band_save() })
    // The saved band is unchanged, so there is nothing to save yet.
    expect(save).toHaveAttribute("aria-disabled", "true")
    const field = screen.getByRole("spinbutton", { name: /./ })
    await user.clear(field)
    await user.type(field, "25")
    await user.click(save)
    await waitFor(() => expect(saveBand).toHaveBeenCalledExactlyOnceWith(25))
    // A warning is a notice: no alert, and no button other than the band and offer controls changes state.
    expect(screen.queryByRole("alert")).toBeNull()
  })

  it("refuses a band outside 0 to 100", async () => {
    const user = userEvent.setup()
    const saveBand = vi.fn(() => Promise.resolve(OK))
    render(<Host warnings={[BALANCE]} saveBand={saveBand} />)
    await user.click(screen.getByRole("button", { name: m.project_panels_mark_both() }))
    const field = await screen.findByRole("spinbutton", { name: /./ })
    await user.clear(field)
    await user.type(field, "140")
    await user.click(screen.getByRole("button", { name: m.project_panel_band_save() }))
    expect(saveBand).not.toHaveBeenCalled()
  })
})

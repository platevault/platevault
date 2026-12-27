import { cleanup, render, screen, waitFor } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { useEffect, useState } from "react"
import { afterEach, describe, expect, it, vi } from "vitest"
import { m } from "@/lib/i18n"
import { NightPicker, type SiteLocation, SiteLocationField, SitePicker, TargetPicker } from "./pickers"

// Tiles that fail to load (an outage, a blocked provider) are hard to produce in jsdom, and Leaflet needs a
// layout engine: the map stands in as one that reports itself unavailable as soon as it mounts.
// Each mount stands for the map's tile requests.
const map = vi.hoisted(() => ({ mounts: 0 }))
vi.mock("@/components/domain/site-map", () => ({
  SiteMap: function UnavailableMap({ onUnavailable }: { onUnavailable: () => void }) {
    useEffect(() => {
      map.mounts += 1
      onUnavailable()
    }, [onUnavailable])
    return null
  },
}))

const UTRECHT: SiteLocation = { latitude: 52.09, longitude: 5.12, elevation: 5 }

function Site({ online, onChange }: { online?: boolean; onChange: (next: SiteLocation) => void }) {
  const [value, setValue] = useState(UTRECHT)
  return (
    <SiteLocationField
      value={value}
      online={online}
      onChange={(next) => {
        setValue(next)
        onChange(next)
      }}
    />
  )
}

/** The fields hold the record: edits reach the host, and the other coordinates are untouched. */
async function expectFieldsKeepTheRecord(onChange: ReturnType<typeof vi.fn>) {
  const user = userEvent.setup()
  const latitude = screen.getByRole("spinbutton", { name: m.site_latitude_field() })
  expect(latitude).toHaveValue(52.09)
  expect(screen.getByRole("spinbutton", { name: m.site_longitude_field() })).toHaveValue(5.12)
  expect(screen.getByRole("spinbutton", { name: m.site_elevation_field() })).toHaveValue(5)

  await user.clear(latitude)
  await user.type(latitude, "28.76")
  expect(onChange).toHaveBeenLastCalledWith({ latitude: 28.76, longitude: 5.12, elevation: 5 })
  expect(latitude).toHaveValue(28.76)
}

describe("SiteLocationField", () => {
  it("keeps the fields as the record while offline, with no place search", async () => {
    const onChange = vi.fn()
    render(<Site online={false} onChange={onChange} />)
    expect(screen.getByText(m.picker_map_unavailable())).toBeInTheDocument()
    expect(screen.queryByRole("combobox", { name: m.picker_place_search() })).not.toBeInTheDocument()
    expect(screen.getByRole("button", { name: m.verb_retry() })).toBeDisabled()
    await expectFieldsKeepTheRecord(onChange)
  })

  it("keeps the fields as the record when the map fails to load", async () => {
    const onChange = vi.fn()
    render(<Site online onChange={onChange} />)
    await userEvent.setup().click(screen.getByRole("button", { name: m.picker_map_show() }))
    expect(await screen.findByText(m.picker_map_unavailable())).toBeInTheDocument()
    expect(screen.getByRole("button", { name: m.verb_retry() })).toBeEnabled()
    await expectFieldsKeepTheRecord(onChange)
  })
})

describe("SiteLocationField network requests", () => {
  afterEach(() => {
    cleanup()
    vi.restoreAllMocks()
  })

  it("requests no tile and no place until the user asks, on opening and reopening a saved site", async () => {
    const fetch = vi.spyOn(globalThis, "fetch")
    map.mounts = 0
    for (let open = 0; open < 2; open += 1) {
      const view = render(<Site online onChange={vi.fn()} />)
      await new Promise((resolve) => setTimeout(resolve, 50))
      expect(screen.getByRole("button", { name: m.picker_map_show() })).toBeInTheDocument()
      expect({ mounts: map.mounts, fetches: fetch.mock.calls.length }).toEqual({ mounts: 0, fetches: 0 })
      view.unmount()
    }
    render(<Site online onChange={vi.fn()} />)
    await userEvent.setup().click(screen.getByRole("button", { name: m.picker_map_show() }))
    await waitFor(() => expect(map.mounts).toBe(1))
  })

  it(
    "searches only the settled query, on Enter, never while typing",
    async () => {
      const fetch = vi.spyOn(globalThis, "fetch").mockImplementation(() => Promise.resolve(new Response("[]", { status: 200 })))
      render(<Site online onChange={vi.fn()} />)
      const user = userEvent.setup()
      const search = screen.getByRole("combobox", { name: m.picker_place_search() })
      await user.type(search, "Kie")
      await new Promise((resolve) => setTimeout(resolve, 1200))
      await user.type(search, "l")
      await new Promise((resolve) => setTimeout(resolve, 1200))
      expect(fetch).not.toHaveBeenCalled()
      await user.keyboard("{Enter}")
      await waitFor(() => expect(fetch).toHaveBeenCalledTimes(1), { timeout: 3000 })
      expect(new URL(String(fetch.mock.calls[0]?.[0])).searchParams.get("q")).toBe("Kiel")
    },
    10_000,
  )
})

describe("SitePicker", () => {
  const SITES = [
    { id: "site_backyard", name: "Backyard" },
    { id: "site_lapalma", name: "La Palma" },
  ]

  function Picker({ onChange }: { onChange: (siteId: string) => void }) {
    const [value, setValue] = useState("site_backyard")
    return (
      <SitePicker
        value={value}
        sites={SITES}
        defaultSiteId="site_backyard"
        onManage={() => {}}
        onChange={(next) => {
          setValue(next)
          onChange(next)
        }}
      />
    )
  }

  it("exposes only its named trigger: the form input holding the site id is hidden from assistive technology", async () => {
    const user = userEvent.setup()
    const onChange = vi.fn()
    const { container } = render(<Picker onChange={onChange} />)
    expect(screen.queryByRole("textbox")).not.toBeInTheDocument()
    expect(container.querySelector("input[aria-hidden='true']")).toHaveValue("site_backyard")

    const trigger = screen.getByRole("combobox", { name: m.plan_site() })
    expect(trigger).toHaveTextContent("Backyard")

    trigger.focus()
    await user.keyboard("{ArrowDown}")
    expect(await screen.findByRole("listbox")).toBeInTheDocument()
    await user.keyboard("{ArrowDown}{Enter}")
    expect(onChange).toHaveBeenLastCalledWith("site_lapalma")
    expect(screen.getByRole("combobox", { name: m.plan_site() })).toHaveTextContent("La Palma")
    expect(screen.queryByRole("textbox")).not.toBeInTheDocument()
  })

  it("with no site shows the caller's add-site control instead of its own button, and never calls onManage", async () => {
    const user = userEvent.setup()
    const onManage = vi.fn()
    const onAdd = vi.fn()
    render(<SitePicker value={null} sites={[]} defaultSiteId={null} onManage={onManage} onChange={() => {}} addSite={<button onClick={onAdd}>Overlay add</button>} />)
    expect(screen.getAllByRole("button")).toHaveLength(1)
    await user.click(screen.getByRole("button", { name: "Overlay add" }))
    expect(onAdd).toHaveBeenCalledOnce()
    expect(onManage).not.toHaveBeenCalled()
  })

  it("with no site and no add-site control falls back to its button, which calls onManage", async () => {
    const user = userEvent.setup()
    const onManage = vi.fn()
    render(<SitePicker value={null} sites={[]} defaultSiteId={null} onManage={onManage} onChange={() => {}} />)
    await user.click(screen.getByRole("button", { name: m.tonight_add_site() }))
    expect(onManage).toHaveBeenCalledOnce()
  })
})

describe("NightPicker", () => {
  function Night({ onChange, weekJumps }: { onChange: (night: string) => void; weekJumps?: boolean }) {
    const [night, setNight] = useState("2026-10-20")
    return (
      <NightPicker
        value={night}
        today="2026-10-17"
        weekJumps={weekJumps}
        onChange={(next) => {
          setNight(next)
          onChange(next)
        }}
      />
    )
  }

  it("with weekJumps steps a week with « » and a night with ‹ ›, never before its first night", async () => {
    const user = userEvent.setup()
    const onChange = vi.fn()
    render(<Night onChange={onChange} weekJumps />)
    await user.click(screen.getByRole("button", { name: m.picker_week_next() }))
    expect(onChange).toHaveBeenLastCalledWith("2026-10-27")
    await user.click(screen.getByRole("button", { name: m.targets_night_previous() }))
    expect(onChange).toHaveBeenLastCalledWith("2026-10-26")
    await user.click(screen.getByRole("button", { name: m.picker_week_previous() }))
    expect(onChange).toHaveBeenLastCalledWith("2026-10-19")
    // A week back from the 19th clamps to tonight, the earliest night; then « and ‹ are disabled.
    await user.click(screen.getByRole("button", { name: m.picker_week_previous() }))
    expect(onChange).toHaveBeenLastCalledWith("2026-10-17")
    expect(screen.getByRole("button", { name: m.picker_week_previous() })).toBeDisabled()
    expect(screen.getByRole("button", { name: m.targets_night_previous() })).toBeDisabled()
  })

  it("without weekJumps shows night steps only", () => {
    render(<Night onChange={vi.fn()} />)
    expect(screen.getByRole("button", { name: m.targets_night_next() })).toBeInTheDocument()
    expect(screen.queryByRole("button", { name: m.picker_week_next() })).not.toBeInTheDocument()
  })
})

describe("TargetPicker search failure", () => {
  it("shows the failure with Retry in place of the no-match line", async () => {
    const onRetry = vi.fn()
    render(<TargetPicker label={m.project_subjects()} query="M31" onQueryChange={vi.fn()} groups={[]} onPick={vi.fn()} searchFailed onRetry={onRetry} />)
    const user = userEvent.setup()
    await user.click(screen.getByRole("combobox"))
    expect(await screen.findByText(m.picker_search_failed())).toBeInTheDocument()
    expect(screen.queryByText(m.fields_no_match())).not.toBeInTheDocument()
    await user.click(screen.getByRole("button", { name: /retry/i }))
    expect(onRetry).toHaveBeenCalledOnce()
  })

  it("shows loading, not the failure, while a retry runs", async () => {
    const groups = [{ source: "sesame" as const, items: [], status: "loading" as const }]
    render(<TargetPicker label={m.project_subjects()} query="M31" onQueryChange={vi.fn()} groups={groups} onPick={vi.fn()} searchFailed onRetry={vi.fn()} />)
    await userEvent.setup().click(screen.getByRole("combobox"))
    expect((await screen.findAllByText(m.targets_lookup_searching())).length).toBeGreaterThan(0)
    expect(screen.queryByText(m.picker_search_failed())).not.toBeInTheDocument()
    expect(screen.queryByRole("button", { name: m.verb_retry() })).not.toBeInTheDocument()
  })

  it("keeps the no-match line when the search ran and found nothing", async () => {
    render(<TargetPicker label={m.project_subjects()} query="M31" onQueryChange={vi.fn()} groups={[]} onPick={vi.fn()} />)
    await userEvent.setup().click(screen.getByRole("combobox"))
    expect(await screen.findByText(m.fields_no_match())).toBeInTheDocument()
    expect(screen.queryByRole("button", { name: m.verb_retry() })).not.toBeInTheDocument()
  })
})

describe("TargetPicker class groups", () => {
  it("lists a source's results under one labelled group per class, keeping result order", async () => {
    const groups = [
      {
        source: "catalogue" as const,
        items: [
          { id: "a", name: "M 31", group: "Galaxies" },
          { id: "b", name: "M 1", group: "Nebulae" },
          { id: "c", name: "NGC 253", group: "Galaxies" },
        ],
      },
    ]
    render(<TargetPicker label={m.project_subjects()} query="m" onQueryChange={vi.fn()} groups={groups} onPick={vi.fn()} />)
    await userEvent.setup().click(screen.getByRole("combobox"))
    expect(await screen.findByText(`${m.project_search_catalogues()} · Galaxies`)).toBeInTheDocument()
    expect(screen.getByText(`${m.project_search_catalogues()} · Nebulae`)).toBeInTheDocument()
    const names = screen.getAllByRole("option").map((option) => option.textContent)
    expect(names).toEqual(["M 31", "NGC 253", "M 1"])
  })
})

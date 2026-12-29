// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

// The sky darkness field: nine registry rows, the assumed state, the outside-class note and the refused SQM.
import { cleanup, fireEvent, render, screen } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterEach, describe, expect, it, vi } from "vitest"
import { BORTLE_CLASSES, SQM_OVERRIDE_RANGE } from "@/api/ipc"
import { openExternal } from "@/api/open-external"
import { lightPollutionMapUrl } from "@/components/app/help-links"
import { m } from "@/lib/i18n"
import { SkyDarknessField, sqmOverrideError } from "./sky-darkness-field"

vi.mock("@/api/open-external", () => ({ openExternal: vi.fn(() => Promise.resolve()) }))

afterEach(cleanup)

const props = { bortleClass: null, sqmOverride: null, onChange: () => {}, latitude: 52.1, longitude: 5.1 }

describe("SkyDarknessField", () => {
  it("lists every registry class with its name and range", async () => {
    render(<SkyDarknessField {...props} />)
    await userEvent.click(screen.getByRole("combobox", { name: m.site_darkness_field() }))
    // The registry's keys all resolve: a missing message would throw before any option renders.
    expect(await screen.findAllByRole("option")).toHaveLength(BORTLE_CLASSES.length + 1)
    expect(screen.getByRole("option", { name: /^Bortle 4, Rural\/suburban transition, SQM 20\.3 to 21\.3$/ })).toBeTruthy()
    expect(screen.getByRole("option", { name: /^Bortle 9, .*SQM below 18\.0$/ })).toBeTruthy()
  })

  it("names the assumed class until a class or a measurement is set", () => {
    render(<SkyDarknessField {...props} />)
    expect(screen.getByText(m.site_darkness_assumed({ class: 5, sqm: "20.0" }))).toBeTruthy()
    cleanup()
    render(<SkyDarknessField {...props} sqmOverride={21} />)
    expect(screen.queryByText(/Assumed Bortle/)).toBeNull()
  })

  it("notes a measurement outside the chosen class, and shows a refused one as an error", () => {
    render(<SkyDarknessField {...props} bortleClass={4} sqmOverride={19.5} />)
    expect(screen.getByText(/Outside the SQM range of Bortle 4/)).toBeTruthy()
    cleanup()
    const bad = sqmOverrideError(m, 25)
    render(<SkyDarknessField {...props} bortleClass={4} sqmOverride={25} sqmError={bad} />)
    expect(screen.queryByText(/Outside the SQM range/)).toBeNull()
    expect(screen.getByRole("spinbutton", { name: m.site_sqm_override_field() }).getAttribute("aria-invalid")).toBe("true")
  })

  it("accepts the range edges and refuses beyond them", () => {
    expect(sqmOverrideError(m, SQM_OVERRIDE_RANGE.min)).toBeUndefined()
    expect(sqmOverrideError(m, SQM_OVERRIDE_RANGE.max)).toBeUndefined()
    expect(sqmOverrideError(m, SQM_OVERRIDE_RANGE.max + 0.01)).toBeDefined()
    expect(sqmOverrideError(m, null)).toBeUndefined()
  })

  it("reports a typed SQM measurement", async () => {
    const onChange = vi.fn()
    render(<SkyDarknessField {...props} onChange={onChange} />)
    fireEvent.change(screen.getByRole("spinbutton", { name: m.site_sqm_override_field() }), { target: { value: "21" } })
    expect(onChange).toHaveBeenLastCalledWith({ sqmOverride: 21 })
  })

  it("reports a chosen class and a cleared one", async () => {
    const onChange = vi.fn()
    render(<SkyDarknessField {...props} bortleClass={4} onChange={onChange} />)
    await userEvent.click(screen.getByRole("combobox", { name: m.site_darkness_field() }))
    await userEvent.click(await screen.findByRole("option", { name: m.status_not_set() }))
    expect(onChange).toHaveBeenCalledWith({ bortleClass: null })
  })

  it("opens the light pollution map centred on the site, and waits for coordinates", async () => {
    render(<SkyDarknessField {...props} />)
    await userEvent.click(screen.getByRole("button", { name: m.site_darkness_map() }))
    expect(openExternal).toHaveBeenCalledWith(lightPollutionMapUrl(52.1, 5.1))
    cleanup()
    render(<SkyDarknessField {...props} latitude={null} />)
    expect((screen.getByRole("button", { name: m.site_darkness_map() }) as HTMLButtonElement).disabled).toBe(true)
  })
})

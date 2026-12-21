import { act } from "@testing-library/react"
import { afterEach, describe, expect, it } from "vitest"
import { setLocale } from "@/app/preferences"
import { m } from "@/lib/i18n"

/** astro_plan-d8u1c: one capitalised empty-rig value for Session Intake and the Sessions Rig column (EQB-FR-20). */
describe("empty rig value", () => {
  afterEach(() => act(() => setLocale("en-GB")))

  it.each([
    ["en-GB", "No rig"],
    ["pt-BR", "Sem equipamento"],
  ] as const)("reads %s as %s", (locale, text) => {
    act(() => setLocale(locale))
    expect(m.session_no_rig()).toBe(text)
  })
})

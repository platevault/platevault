// @vitest-environment node
/** 047 FR-007: the lunar separation column and field read "Lunar distance". */
import { describe, expect, it } from "vitest"
import enGB from "../../../messages/en-GB.json"
import ptBR from "../../../messages/pt-BR.json"
import { m } from "@/lib/i18n"

describe("tonight_lunar label", () => {
  it("reads Lunar distance in en-GB", () => {
    expect(enGB.tonight_lunar).toBe("Lunar distance")
    expect(m.tonight_lunar({}, { locale: "en-GB" })).toBe("Lunar distance")
  })
  it("reads Distância lunar in pt-BR", () => {
    expect(ptBR.tonight_lunar).toBe("Distância lunar")
  })
})

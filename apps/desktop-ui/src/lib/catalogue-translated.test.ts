// @vitest-environment node
import { describe, expect, it } from "vitest"
import enGB from "../../messages/en-GB.json"
import ptBR from "../../messages/pt-BR.json"

const en = enGB as unknown as Record<string, unknown>
const pt = ptBR as unknown as Record<string, unknown>

describe("pt-BR catalogue", () => {
  it.each(["home_stage_apply", "project_tab_view", "project_previous_title", "project_tab_output", "filter_bar_presets"])("words %s in Portuguese", (key) => {
    expect(pt[key]).toBeTypeOf("string")
    expect(pt[key]).not.toBe(en[key])
  })
})

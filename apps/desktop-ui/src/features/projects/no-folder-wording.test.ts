import { readFileSync } from "node:fs"
import { describe, expect, it } from "vitest"

const read = (p: string) => readFileSync(new URL(p, import.meta.url), "utf8")

describe("no-folder wording (astro_plan-tquy4)", () => {
  it("never shows the old 'processing location' text in either locale", () => {
    for (const file of ["../../../messages/en-GB.json", "../../../messages/pt-BR.json"]) {
      const text = read(file)
      expect(text).not.toContain("apply_refused_no_folder")
      expect(text).not.toMatch(/Choose a processing location first|Escolha primeiro um local de processamento/)
    }
  })

  it("pins the View folder wording in en-GB and pt-BR", () => {
    expect(JSON.parse(read("../../../messages/en-GB.json")).apply_blocker_no_view_folder).toBe("Choose a View folder first (View tab › Folder)")
    expect(JSON.parse(read("../../../messages/pt-BR.json")).apply_blocker_no_view_folder).toBe("Escolha primeiro uma pasta da Visualização (aba Visualização › Pasta)")
  })

  it("keeps the three empty-folder sites on the new message", () => {
    for (const file of ["view-tab.tsx", "view-settings.tsx", "apply-sheet.tsx"]) {
      const src = read(`./${file}`)
      expect(src).not.toContain("apply_refused_no_folder")
      expect(src).toContain("apply_blocker_no_view_folder")
    }
  })
})

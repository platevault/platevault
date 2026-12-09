/** The owner's rename: users scan locations; "index" never shows in the status bar or the Remap dialog. */
import { afterEach, describe, expect, it } from "vitest"
import { setLocale } from "@/app/preferences"
import { DEFAULT_LOCALE, m } from "@/lib/i18n"

afterEach(() => setLocale(DEFAULT_LOCALE))

describe("scan wording", () => {
  it("en-GB status bar and Remap", () => {
    expect(m.op_index_title_one({ name: "Captures" })).toBe("Scanning Captures")
    expect(m.status_bar_scan_finished({ name: "Captures" })).toBe("Scanning Captures finished")
    expect(m.location_remap_drift({ count: 1, frames: "1 frame" })).toBe("1 frame changed since it was last scanned")
    expect(m.location_remap_drift({ count: 2, frames: "2 frames" })).toBe("2 frames changed since they were last scanned")
  })

  it("pt-BR status bar and Remap", () => {
    setLocale("pt-BR")
    expect(m.op_index_title_one({ name: "Captures" })).toBe("Escaneamento de Captures")
    expect(m.status_bar_scan_finished({ name: "Captures" })).toBe("Escaneamento de Captures concluído")
    expect(m.location_remap_drift({ count: 1, frames: "1 frame" })).toBe("1 frame mudou desde o último escaneamento")
    expect(m.location_remap_drift({ count: 2, frames: "2 frames" })).toBe("2 frames mudaram desde o último escaneamento")
  })
})

import { expect, test } from "@playwright/test"

const place = (id: string, name: string, role: string, path: string) => ({
  location: {
    id,
    name,
    path: { encoding: "unix-bytes", payload: [], display: path },
    role,
    identity: { volume: { kind: "uuid", value: "v" }, fileId: null },
    decisionRevision: 1,
    availability: "available",
    freeBytes: 150e9,
    usedBytes: 850e9,
    lowSpace: true,
    lastObservedAt: null,
    lifecycle: "active",
    volumeKind: "local",
  },
  failure: null,
})

const SCAN = {
  id: "s1",
  locationId: "l1",
  state: "completed",
  progress: { discovered: 1, metadataRead: 1, unsupported: 0, unreadable: 0, completeDirectories: 1 },
  issues: [],
  completeScopes: [],
  incompleteScopes: [],
  startedAt: "2026-10-29T20:00:00Z",
  finishedAt: "2026-10-29T20:05:00Z",
}

const LOCALES = [
  { language: "en-GB", settings: "Settings", locations: "Locations", table: /scrolls sideways/ },
  { language: "pt-BR", settings: "Configurações", locations: "Locais", table: /scrolls sideways|rola para os lados/ },
] as const

// 1280 px is the window minimum, where the table must fit. The app holds that minimum, so travel is forced by narrowing the table's frame to 560 px.
const WIDTHS = [
  { width: 0, travels: false },
  { width: 560, travels: true },
]

for (const { language, settings, locations, table } of LOCALES) {
  for (const { width, travels } of WIDTHS) {
    test(`Settings > Locations, ${language} ${width > 0 ? `frame narrowed to ${width} px` : "at 1280 px"}: Name and Actions stay in view and no row text sits under Actions`, async ({ page }) => {
      await page.setViewportSize({ width: 1280, height: 800 })
      await page.addInitScript(
        ({ locations: places, scan, language: lang }) => {
          const w = window as unknown as Record<string, unknown>
          w.isTauri = true
          w.__PLATEVAULT_PREFERENCES__ = {
            preferences: { theme: { mode: "fixed", theme: "platevault-dark" }, systemThemes: { dark: "platevault-dark", light: "platevault-light" }, language: lang, singleKeyShortcuts: true, automaticUpdateChecks: true, releaseCandidates: false },
            fallbacks: [],
          }
          w.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} }
          let callback = 1
          w.__TAURI_INTERNALS__ = {
            transformCallback: () => callback++,
            unregisterCallback() {},
            convertFileSrc: (x: string) => x,
            invoke: async (command: string, args?: { locationId?: string }) => {
              if (command === "plugin:event|listen") return 1
              if (command === "library_list_locations") return places
              if (command === "library_list_operations") return args?.locationId === "l1" ? [scan] : []
              if (command === "workflow_settings_get") return { revision: 5, settings: { storage: { lowSpacePercent: 10 } } }
              if (command === "library_issues") return { issues: [], dismissed: [], counts: { danger: 0, warning: 0, info: 0 }, pages: [] }
              return null
            },
          }
        },
        { locations: [place("l1", "Astro-T7 captures", "captures", "/Volumes/Astro/Captures/2026"), place("l2", "Calibration", "calibration", "/Astro/Calibration")], scan: SCAN, language },
      )
      await page.goto("/")
      await page.getByText(settings, { exact: true }).first().click()
      await page.getByRole("link", { name: locations }).first().click()
      const frame = page.getByRole("region", { name: table })
      await expect(frame.getByRole("table")).toBeVisible()
      if (width > 0) await frame.evaluate((el, w) => (el.style.width = `${w}px`), width)

      // Row text, not headers: the right edge of every text node in a data row, against where Actions begins.
      const measure = () =>
        frame.evaluate((el) => {
          const f = el.getBoundingClientRect()
          const actions = el.querySelector('thead th[data-column-kind="action"]')?.getBoundingClientRect()
          const name = el.querySelector("tbody th, tbody td")?.getBoundingClientRect()
          let textRight = 0
          let hidden = 0
          for (const cell of el.querySelectorAll("tbody tr td")) {
            if (cell === el.querySelector("tbody tr td:last-child") || cell.matches("td:last-child")) continue
            const range = document.createRange()
            range.selectNodeContents(cell)
            for (const r of range.getClientRects()) {
              const visibleRight = Math.min(r.right, cell.getBoundingClientRect().right)
              if (r.width > 0 && r.left < (actions?.left ?? 0) && visibleRight > (actions?.left ?? 0) + 0.5) hidden++
              textRight = Math.max(textRight, visibleRight)
            }
          }
          return { frame: { left: f.left, right: f.right }, actions: { left: actions?.left ?? 0, right: actions?.right ?? 0 }, name: { left: name?.left ?? 0 }, hidden, travel: el.scrollWidth - el.clientWidth, textRight }
        })

      const first = await measure()
      expect(first.travel > 0).toBe(travels)
      for (const left of [0, Number.MAX_SAFE_INTEGER]) {
        await frame.evaluate((el, x) => el.scrollTo({ left: x }), left)
        const b = await measure()
        expect(b.name.left).toBeGreaterThanOrEqual(b.frame.left)
        expect(b.actions.left).toBeGreaterThanOrEqual(b.frame.left)
        expect(b.actions.right).toBeLessThanOrEqual(b.frame.right + 1)
        // A table that fits shows all its text clear of Actions at scroll 0; a table that travels does so once scrolled to the end.
        if (!travels || left > 0) {
          expect(b.hidden).toBe(0)
          expect(b.textRight).toBeLessThanOrEqual(b.actions.left + 1)
        }
      }
    })
  }
}

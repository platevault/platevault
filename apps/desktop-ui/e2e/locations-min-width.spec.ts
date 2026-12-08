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
    lowSpace: false,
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

test("Settings > Locations at 1280 px keeps Name and Actions in view and clear of Free and Indexed at both scroll limits", async ({ page }) => {
  await page.addInitScript(
    ({ locations, scan }) => {
      const w = window as unknown as Record<string, unknown>
      w.isTauri = true
      w.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} }
      let callback = 1
      w.__TAURI_INTERNALS__ = {
        transformCallback: () => callback++,
        unregisterCallback() {},
        convertFileSrc: (x: string) => x,
        invoke: async (command: string, args?: { locationId?: string }) => {
          if (command === "plugin:event|listen") return 1
          if (command === "library_list_locations") return locations
          if (command === "library_list_operations") return args?.locationId === "l1" ? [scan] : []
          if (command === "workflow_settings_get") return { revision: 5, settings: { storage: { lowSpacePercent: 10 } } }
          if (command === "library_issues") return { issues: [], dismissed: [], counts: { danger: 0, warning: 0, info: 0 }, pages: [] }
          return null
        },
      }
    },
    { locations: [place("l1", "Astro-T7 captures", "captures", "/Volumes/Astro/Captures/2026"), place("l2", "Calibration", "calibration", "/Astro/Calibration")], scan: SCAN },
  )
  await page.goto("/")
  await page.getByText("Settings", { exact: true }).first().click()
  await page.getByRole("link", { name: "Locations" }).first().click()
  const frame = page.getByRole("region", { name: /Registered folders, scrolls sideways/ })
  await expect(frame.getByRole("table")).toBeVisible()

  const boxes = () =>
    frame.evaluate((el) => {
      const rect = (e: Element | null) => {
        const b = e?.getBoundingClientRect()
        return b ? { left: b.left, right: b.right } : null
      }
      const f = el.getBoundingClientRect()
      const head = (name: string) => [...el.querySelectorAll("thead th")].find((h) => h.textContent?.trim().startsWith(name)) ?? null
      return { frame: { left: f.left, right: f.right }, name: rect(head("Name")), actions: rect(el.querySelector('thead th[data-column-kind="action"]')), free: rect(head("Free")), indexed: rect(head("Indexed")) }
    })

  // At both scroll limits Name and Actions are in view, and the populated Free and Indexed cells end before Actions begins.
  for (const left of [0, Number.MAX_SAFE_INTEGER]) {
    await frame.evaluate((el, x) => el.scrollTo({ left: x }), left)
    const b = await boxes()
    expect(b.name?.left).toBeGreaterThanOrEqual(b.frame.left)
    expect(b.name?.right).toBeLessThanOrEqual(b.frame.right)
    expect(b.actions?.left).toBeGreaterThanOrEqual(b.frame.left)
    expect(b.actions?.right).toBeLessThanOrEqual(b.frame.right + 1)
    expect(b.free?.right).toBeLessThanOrEqual((b.actions?.left ?? 0) + 1)
    expect(b.indexed?.right).toBeLessThanOrEqual((b.actions?.left ?? 0) + 1)
  }
  // Nothing needs to scroll at this width.
  expect(await frame.evaluate((el) => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(0)
})

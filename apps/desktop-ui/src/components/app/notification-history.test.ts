import { beforeEach, describe, expect, it, vi } from "vitest"

describe("notification history persistence (astro_plan-0jg54)", () => {
  beforeEach(() => {
    localStorage.clear()
    vi.resetModules()
  })

  it("keeps entries and unread count across a restart", async () => {
    const first = await import("./notification-history")
    first.recordNotification("Import finished", new Date("2026-01-01T10:00:00Z"), "/inbox")
    first.recordNotification("Restored", new Date("2026-01-01T10:01:00Z"))

    vi.resetModules()
    const second = await import("./notification-history")
    // The module state is read on load, so reset modules stands in for a relaunch.
    second.recordNotification("After restart")
    const raw = JSON.parse(localStorage.getItem("platevault.notifications") ?? "{}") as { entries: { message: string; id: number }[]; unread: number }
    expect(raw.entries.map((e) => e.message)).toEqual(["After restart", "Restored", "Import finished"])
    expect(raw.unread).toBe(3)
    expect(new Set(raw.entries.map((e) => e.id)).size).toBe(3)
  })

  it("ignores corrupt stored data", async () => {
    localStorage.setItem("platevault.notifications", "{not json")
    const mod = await import("./notification-history")
    mod.recordNotification("Fresh")
    const raw = JSON.parse(localStorage.getItem("platevault.notifications") ?? "{}") as { entries: unknown[] }
    expect(raw.entries).toHaveLength(1)
  })
})

// Tauri host stand-in for the browser probe (same pattern as apps/desktop-ui/e2e).
window.__MOCKCFG__ = window.__MOCKCFG__ || {}
;(() => {
  const theme = new URLSearchParams(location.search).get("theme") || localStorage.getItem("probe-theme") || "platevault-dark"
  const w = window
  w.isTauri = true
  w.__PLATEVAULT_PREFERENCES__ = { preferences: { theme: { mode: "fixed", theme }, systemThemes: { dark: "platevault-dark", light: "platevault-light" }, language: "en-GB", singleKeyShortcuts: true }, fallbacks: [] }
  w.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} }
  w.__CALLS__ = {}
  const loc = (id, name, role, path, avail = "available", low = false) => ({ location: { id, name, path: { encoding: "unix-bytes", payload: [], display: path }, role, identity: { volume: { kind: "uuid", value: "v" + id }, fileId: null }, decisionRevision: 1, availability: avail, freeBytes: 150e9, usedBytes: 850e9, lowSpace: low, lastObservedAt: "2026-12-01T20:00:00Z", lifecycle: "active", volumeKind: "local" }, failure: null })
  const sid = (n) => `1111111${n}-1111-1111-1111-111111111111`
  const sess = (n, key, avail = "available", prov = false) => ({ session: { id: sid(n), key, groupingRevision: 1, decisionRevision: 1, assetIds: ["a" + n], provisional: prov ? ["a" + n] : [], dateBasis: "date-loc-noon" }, locationIds: ["l1"], assetCount: 40 + n, captureCount: 40 + n, availability: avail, lastObservedAt: "2026-12-01T20:00:00Z", provisional: prov, successors: [] })
  const SESSIONS = [
    sess(1, "capture-v1|type=light|night=2026-09-12@date-loc-noon|filter=Ha|exposure_s=300"),
    sess(2, "capture-v1|type=light|night=2026-09-13@date-loc-noon|filter=OIII|exposure_s=300", "offline"),
    sess(3, "capture-v1|type=dark|night=2026-09-14@date-loc-noon|exposure_s=300"),
    sess(4, "capture-v1|type=flat|night=2026-09-14@date-loc-noon|filter=Ha", "available", true),
    sess(5, "capture-v1|type=light|night=2026-10-02@date-loc-noon|filter=L|exposure_s=120", "missing"),
  ]
  const PROJECTS = [
    { id: "p1", name: "Cygnus HOO", lifecycle: "open", revision: 3, subjects: ["NGC 7000"], rigCount: 1, goalCount: 2 },
    { id: "p2", name: "M31 LRGB", lifecycle: "open", revision: 2, subjects: ["M31"], rigCount: 2, goalCount: 1 },
    { id: "p3", name: "Orion 2025", lifecycle: "closed", revision: 9, subjects: ["M42"], rigCount: 1, goalCount: 0 },
  ]
  const ISSUES = {
    issues: [
      { id: "i1", fingerprint: "f1", kind: "needs-target", severity: "warning", count: 2, bytes: null, name: null, owner: { kind: "library" }, page: { kind: "sessions" }, dismissable: true },
      { id: "i2", fingerprint: "f2", kind: "location-offline", severity: "danger", count: 1, bytes: null, name: "Astro-T7", owner: { kind: "location", id: "l2" }, page: { kind: "locations" }, dismissable: false },
      { id: "i3", fingerprint: "f3", kind: "duplicates", severity: "info", count: 3, bytes: 3e9, name: null, owner: { kind: "library" }, page: { kind: "sessions" }, dismissable: true },
    ],
    dismissed: [{ id: "i4", fingerprint: "f4", kind: "needs-target", severity: "warning", count: 1, bytes: null, name: null, owner: { kind: "library" }, page: { kind: "sessions" }, dismissable: true }],
    counts: { danger: 1, warning: 1, info: 1 },
    pages: [{ severity: "warning", page: { kind: "sessions" }, count: 2 }, { severity: "danger", page: { kind: "locations" }, count: 1 }, { severity: "info", page: { kind: "sessions" }, count: 3 }],
  }
  const R = {
    library_list_locations: [loc("l1", "Captures", "captures", "/Volumes/Astro/Captures"), loc("l2", "Astro-T7", "captures", "/Volumes/T7", "offline"), loc("l3", "Calibration", "calibration", "/Astro/Calibration", "available", true)],
    library_list_operations: [],
    workflow_settings_get: { revision: 5, settings: { storage: { lowSpacePercent: 10 } } },
    library_issues: ISSUES,
    library_list_sessions: SESSIONS,
    project_list: PROJECTS,
    library_preferences: w.__PLATEVAULT_PREFERENCES__,
    library_new_captures: { locations: [] },
  }
  let cb = 1
  w.__TAURI_INTERNALS__ = {
    transformCallback: () => cb++, unregisterCallback() {}, convertFileSrc: (x) => x,
    metadata: { currentWindow: { label: "main" }, currentWebview: { label: "main", windowLabel: "main" } },
    invoke: async (command, args) => {
      w.__CALLS__[command] = (w.__CALLS__[command] || 0) + 1
      if (command.startsWith("plugin:")) return command.endsWith("listen") ? 1 : null
      if (command in (w.__MOCKCFG__ || {})) return w.__MOCKCFG__[command]
      if (command in R) return R[command]
      return null
    },
  }
})()

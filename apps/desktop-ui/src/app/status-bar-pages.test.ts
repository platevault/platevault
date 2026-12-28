import { describe, expect, it } from "vitest"
import type { Issue, IssueView } from "@/api/ipc"
import { m } from "@/lib/i18n"
import { counterPages } from "./status-bar"

const library = (kind: Issue["kind"], severity: Issue["severity"], count: number): Issue => ({
  id: kind,
  fingerprint: kind,
  kind,
  severity,
  count,
  bytes: null,
  name: null,
  owner: { kind: "library" },
  page: { kind: "sessions" },
  dismissable: true,
})

/** The issue view of `issues`; `rows` is the distinct sessions the Sessions page covers, which the client cannot work out from the issues. */
const view = (issues: Issue[], rows = 0): IssueView => {
  const pages: IssueView["pages"] = []
  for (const i of issues) {
    const hit = pages.find((p) => p.severity === i.severity)
    if (hit) hit.count += 1
    else pages.push({ severity: i.severity, page: i.page, count: 1, rows })
  }
  return { issues, dismissed: [], counts: { danger: 0, warning: 0, info: 0 }, pages, pageRows: [] }
}

describe("counterPages on the Sessions page", () => {
  it("opens the filter each library count names, at its own severity", () => {
    const v = view([library("not-in-project", "info", 9), library("needs-target", "warning", 1)])
    const info = counterPages(m, v, "info", () => true)
    const warning = counterPages(m, v, "warning", () => true)
    expect(info.map((p) => p.link)).toEqual([{ to: "/sessions", search: { filter: "not-in-project" } }])
    expect(info[0]?.label).toBe(m.status_bar_issue_page({ page: m.nav_sessions(), count: "9" }))
    expect(warning.map((p) => p.link)).toEqual([{ to: "/sessions", search: { filter: "needs-target" } }])
    expect(warning[0]?.label).toBe(m.status_bar_issue_page({ page: m.nav_sessions(), count: "1" }))
  })

  it("names the filter when one severity has several", () => {
    const v = view([library("needs-target", "warning", 2), library("needs-calibration", "warning", 4)], 6)
    const pages = counterPages(m, v, "warning", () => true)
    expect(pages.map((p) => p.link.search)).toEqual([{ issues: "with-issues", severity: "warning", library: "1" }, { filter: "needs-target" }, { filter: "needs-calibration" }])
    expect(pages[0]?.label).toBe(m.status_bar_issue_page({ page: m.nav_sessions(), count: "6" }))
    expect(pages[1]?.label).toBe(m.status_bar_issue_page({ page: m.status_bar_page_in({ area: m.nav_sessions(), page: m.sessions_filter_needs_target() }), count: "2" }))
  })

  it("opens the Duplicates filter for the library's Duplicates issue, not an issues list no session is on (F-35)", () => {
    const v = view([library("duplicates", "warning", 3)])
    const pages = counterPages(m, v, "warning", () => true)
    expect(pages.map((p) => p.link)).toEqual([{ to: "/sessions", search: { filter: "duplicates" } }])
    // The issue counts extra copies, so the entry says copies; the Sessions it opens are counted by the filter.
    expect(pages[0]?.label).toBe(m.status_bar_issue_page({ page: m.nav_sessions(), count: m.status_bar_extra_copies({ count: 3, n: "3" }) }))
  })

  it("offers the combined entry and per-severity fallback links when library and session issues share Sessions (J38 S2)", () => {
    const sessionOwned = (kind: Issue["kind"], severity: Issue["severity"]): Issue => ({ ...library(kind, severity, 1), id: `${kind}-${severity}`, owner: { kind: "session", id: "s1" } })
    // One session needs calibration and has drifted: three sessions, not four issues (J38 S2, "Sessions · 3").
    const v = view([library("needs-target", "warning", 2), library("needs-calibration", "warning", 1), sessionOwned("pin-drift", "warning"), sessionOwned("pin-drift", "danger")], 3)
    const warning = counterPages(m, v, "warning", () => true)
    expect(warning[0]?.label).toBe("Sessions · 3")
    expect(warning.map((p) => p.link.search)).toEqual([{ issues: "with-issues", severity: "warning", library: "1" }, { filter: "needs-target" }, { filter: "needs-calibration" }, { issues: "with-issues", severity: "warning" }])
    const danger = counterPages(m, v, "danger", () => true)
    expect(danger.map((p) => p.link.search)).toEqual([{ issues: "with-issues", severity: "danger" }])
  })
})

describe("counterPages on the info counter (J19 S7a)", () => {
  it("names Calibration with the processes to stack before Sessions, and opens the Raw sets filtered to them", () => {
    const v = view([library("not-in-project", "info", 9)])
    const info = counterPages(m, v, "info", () => true, 4)
    expect(info.map((p) => p.link)).toEqual([{ to: "/calibration", search: { view: "raws", filter: "to-stack" } }, { to: "/sessions", search: { filter: "not-in-project" } }])
    expect(info[0]?.label).toBe("Calibration · 4")
  })

  it("lists Calibration alone when nothing else is info, and not at all for none or for other severities", () => {
    expect(counterPages(m, view([]), "info", () => true, 2).map((p) => p.label)).toEqual(["Calibration · 2"])
    expect(counterPages(m, view([]), "info", () => true, 0)).toEqual([])
    expect(counterPages(m, view([]), "warning", () => true, 2)).toEqual([])
  })
})

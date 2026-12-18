/**
 * A mocked library host for tests written against `library_list_sessions`:
 * `withBrowse` answers `library_sessions_browse` from that same answer, the way
 * the library would for the status, search and group it is asked, so a page that
 * reads the one browse call sees the rows its test lists. It narrows only by
 * status (the answer's own `filter`), the search text, the rig ids and the session
 * ids; the tests of the browse itself (library.test.tsx, EQB) answer the call directly.
 */
import type { SessionBrowse, SessionBrowseQuery, SessionSummary } from "@/api/ipc"

type Answer = (command: string, args?: unknown) => unknown

const PAGE = 500

/** The night of a capture key, as the library groups it. */
const nightOf = (s: SessionSummary): string | null => /night=([^|@]+)/.exec(s.session.key)?.[1] ?? null

function listed(answer: Answer, query: SessionBrowseQuery, offset: number, limit: number): SessionSummary[] {
  return ((answer("library_list_sessions", { locationId: null, includeSuperseded: false, filter: query.status ?? null, offset, limit }) as SessionSummary[] | null | undefined) ?? []).slice(0, limit)
}

/** The page after `after` (the last row id read, as a keyset cursor) in `rows`, with the cursor of the page after it. */
function pageAfter(rows: SessionSummary[], after: string | null | undefined, limit: number): { rows: SessionSummary[]; next: string | null } {
  const start = after ? rows.findIndex((s) => s.session.id === after) + 1 : 0
  const page = rows.slice(start, start + (limit === 0 ? PAGE : limit))
  return { rows: page, next: start + page.length < rows.length ? (page.at(-1)?.session.id ?? null) : null }
}

/** The `library_sessions_browse` reply for `query`, from `answer`'s `library_list_sessions` and `library_session_filter_counts`. */
export function browseFrom(answer: Answer, query: SessionBrowseQuery): SessionBrowse {
  const needle = query.search?.trim().toLowerCase() ?? ""
  const picked = query.rig ?? null
  const only = query.sessionIds ?? null
  const keep = (s: SessionSummary) =>
    (only === null || only.includes(s.session.id)) &&
    (needle === "" || s.session.key.toLowerCase().includes(needle) || (s.rig?.name.toLowerCase().includes(needle) ?? false)) &&
    (picked === null || (s.rig ? (picked.equipmentIds ?? []).includes(s.rig.equipmentId) : (picked.includeNoRig ?? false)))
  // The whole list, read in the list's own pages, then narrowed and cut after the cursor.
  const all: SessionSummary[] = []
  for (;;) {
    const page = listed(answer, query, all.length, PAGE)
    all.push(...page)
    if (page.length < PAGE) break
  }
  const matched = all.filter(keep)
  const total = matched.length
  const { rows, next } = pageAfter(matched, query.after, query.limit)
  const counts = (answer("library_session_filter_counts", {}) ?? {}) as Partial<Record<"needsTarget" | "needsReview" | "notInAnyProject" | "needsCalibration" | "duplicates", number>>
  const groups: { key: string | null; count: number }[] = []
  if (query.group === "night" || query.group === "rig") {
    for (const s of rows) {
      const key = query.group === "night" ? nightOf(s) : (s.rig?.equipmentId ?? null)
      const group = groups.find((g) => g.key === key)
      if (group) group.count += 1
      else groups.push({ key, count: 1 })
    }
  }
  const rigs = new Map<string | null, { equipmentId: string | null; name: string | null; count: number }>()
  for (const s of rows) {
    const key = s.rig?.equipmentId ?? null
    const option = rigs.get(key) ?? { equipmentId: key, name: s.rig?.name ?? null, count: 0 }
    option.count += 1
    rigs.set(key, option)
  }
  return {
    rows,
    total,
    groups,
    facets: {
      status: { all: total, needsTarget: counts.needsTarget ?? 0, needsReview: counts.needsReview ?? 0, notInAnyProject: counts.notInAnyProject ?? 0, needsCalibration: counts.needsCalibration ?? 0, trashed: 0, duplicates: counts.duplicates ?? 0 },
      rig: [...rigs.values()],
      withIssues: 0,
      quality: { unreviewed: 0, usable: 0, unusable: 0 },
    },
    next,
  }
}

const NO_STATUS = { all: 0, needsTarget: 0, needsReview: 0, notInAnyProject: 0, needsCalibration: 0, trashed: 0, duplicates: 0 }

/** A `library_sessions_browse` reply of exactly `rows`, with `over` set on it: what a test says the library answered. */
export function browseReply(rows: readonly object[], over: Partial<SessionBrowse> = {}): SessionBrowse {
  return { rows: rows as SessionSummary[], total: rows.length, groups: [], facets: { status: { ...NO_STATUS, all: rows.length }, rig: [], withIssues: 0, quality: { unreviewed: 0, usable: 0, unusable: 0 } }, next: null, ...over }
}

/** `answer`, with `library_sessions_browse` answered from its `library_list_sessions`. */
export function withBrowse<A extends Answer>(answer: A): Answer {
  return (command, args) => (command === "library_sessions_browse" ? browseFrom(answer, (args as { query: SessionBrowseQuery }).query) : answer(command, args))
}

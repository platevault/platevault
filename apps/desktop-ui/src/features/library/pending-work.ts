import type { HomeDashboard_Serialize, HomeSession, ReadyToAdd, SessionAction, SessionSummary, UnreviewedSession } from "@/api/ipc"

export type PendingKind = "needs-target" | "unreviewed" | "needs-calibration" | "not-in-project" | "ready-to-add"

/** The kinds of pending work, in the order Home lists them. */
export const PENDING_KINDS: PendingKind[] = ["needs-target", "unreviewed", "needs-calibration", "not-in-project", "ready-to-add"]

export type WorkRow =
  | { kind: "needs-target" | "not-in-project"; sessionId: string; summary: SessionSummary; actions: SessionAction[] }
  | { kind: "unreviewed"; sessionId: string; item: UnreviewedSession; actions: SessionAction[] }
  | { kind: "ready-to-add"; sessionId: string; item: ReadyToAdd; actions: SessionAction[] }
  | { kind: "needs-calibration"; sessionId: string; summary: SessionSummary; actions: SessionAction[] }

/** The dashboard's new sessions, in Home's order. Needs calibration rows come from the Library's own list. */
export function pendingWork(d: HomeDashboard_Serialize): WorkRow[] {
  const session = (kind: "needs-target" | "not-in-project") => (h: HomeSession): WorkRow => ({ kind, sessionId: h.session.session.id, summary: h.session, actions: h.actions })
  return [
    ...d.newSessions.needsTarget.map(session("needs-target")),
    ...d.newSessions.unreviewed.map((item): WorkRow => ({ kind: "unreviewed", sessionId: item.sessionId, item, actions: item.actions })),
    ...d.newSessions.notInProject.map(session("not-in-project")),
    ...d.newSessions.readyToAdd.map((item): WorkRow => ({ kind: "ready-to-add", sessionId: item.suggestion.sessionId, item, actions: item.actions })),
  ]
}

/** Dashboard rows plus the Library's needs-calibration sessions, in Home's order. */
export function pendingWithCalibration(dashboardRows: WorkRow[], calibrationSessions: SessionSummary[]): WorkRow[] {
  const calibrationRows = calibrationSessions.map((summary): WorkRow => ({ kind: "needs-calibration", sessionId: summary.session.id, summary, actions: [] }))
  return [...dashboardRows, ...calibrationRows].sort((a, b) => PENDING_KINDS.indexOf(a.kind) - PENDING_KINDS.indexOf(b.kind))
}


/** The sessions Home's Pending work counts: `/sessions?pending=1` lists exactly these. */
export function pendingSessionIds(d: HomeDashboard_Serialize, calibrationSessions: SessionSummary[]): Set<string> {
  return new Set(pendingWithCalibration(pendingWork(d), calibrationSessions).map((w) => w.sessionId))
}

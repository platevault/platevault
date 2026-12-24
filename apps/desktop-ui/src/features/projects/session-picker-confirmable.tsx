/**
 * Add sessions…, the sessions one step from Ready (rc.4 F-26): their Target is
 * a subject of the Project and their suggested rig is on its list, so
 * confirming that rig is all they lack. One action confirms the rigs and adds
 * what then stands Ready (`project_confirm_and_add_sessions`). A session that
 * needs its review again after the regroup is confirmed but left out, and the
 * notice names it.
 */
import { useQueries } from "@tanstack/react-query"
import { useState } from "react"
import type { ActionResult, ConfirmableSession, ConfirmAndAdded } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import type { Action } from "@/components/app/contracts"
import { Notice } from "@/components/app/feedback"
import { sessionLabel } from "@/components/domain/session-label"
import { formatCount, formatList } from "@/lib/format"
import type { Messages } from "@/lib/i18n"

/** What the action confirms for a session: its rig, its Target, or both. */
function rowText(m: Messages, session: string, item: ConfirmableSession): string {
  const rig = item.rigName ?? ""
  if (!item.confirmsTarget) return m.project_add_confirmable_row({ session, rig })
  return item.rigName === null ? m.project_add_confirmable_row_target({ session }) : m.project_add_confirmable_row_both({ session, rig })
}

export function ConfirmableSessions({ items, confirmAndAdd, unavailable }: { items: readonly ConfirmableSession[]; confirmAndAdd: (sessions: string[]) => Promise<ActionResult<ConfirmAndAdded>>; unavailable: string | null }) {
  const m = useMessages()
  const [leftOut, setLeftOut] = useState<string[]>([])
  const details = useQueries({ queries: items.map((i) => libraryQuery("librarySession", i.sessionId)) })
  const leftOutDetails = useQueries({ queries: leftOut.map((id) => libraryQuery("librarySession", id)) })
  const name = (id: string, detail: (typeof details)[number] | undefined) => (detail?.data ? sessionLabel(m, detail.data.detail.summary.session) : id)
  const label = m.project_add_confirmable_action()
  const action: Action = {
    id: "confirm-and-add",
    label,
    kind: "primary",
    unavailable: unavailable ? { action: m.actions_blocked({ action: label }), reason: unavailable, blockers: [] } : undefined,
    run: async () => {
      const result = await confirmAndAdd(items.map((i) => i.sessionId))
      setLeftOut(result.ok ? result.data.leftOut.map((l) => l.sessionId) : [])
      return result
    },
  }
  return (
    <>
      {items.length > 0 ? (
        <Notice tone="info" title={m.project_add_confirmable_title({ count: items.length, n: formatCount(items.length) })} actions={<ActionButton action={action} />}>
          <ul>
            {items.map((item, i) => (
              <li key={item.sessionId}>{rowText(m, name(item.sessionId, details[i]), item)}</li>
            ))}
          </ul>
          {m.project_add_confirmable_hint()}
        </Notice>
      ) : null}
      {leftOut.length > 0 ? <Notice tone="warning" title={m.project_add_left_out({ sessions: formatList(leftOut.map((id, i) => name(id, leftOutDetails[i]))) })} /> : null}
    </>
  )
}

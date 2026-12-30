/**
 * The Sessions list's row keys (063 FR-042a, per-page spec 063 `row-keys.md`, page 1 of 4): `X` dismisses and `U` restores the
 * issues a session row owns, on the focused row or on every selected row when two or more are selected. Each key is one batch:
 * one toast offers Undo and Ctrl+Z (⌘Z on macOS) puts the whole batch back in one step.
 *
 * A library-wide count a row is only a member of (Needs a Target, Not in any Project) is not the row's own issue: one key on one
 * row would change it for every row, so these keys leave it alone.
 */
import { useRef } from "react"
import type { HotkeyId } from "@/app/hotkeys"
import { isTyping, useHotkey } from "@/app/hotkeys-runtime"
import { useMessages } from "@/app/preferences"
import type { RowIssues } from "@/app/row-issues"
import { toast } from "@/components/app/feedback"

type Mode = "dismiss" | "restore"

/** The last batch: what it did and the fingerprints it changed. Undo is its inverse. */
interface Batch {
  mode: Mode
  prints: string[]
}

export function useSessionRowKeys(issues: RowIssues): (id: HotkeyId, sessionIds: string[]) => boolean {
  const m = useMessages()
  const last = useRef<Batch | null>(null)
  const undo = async () => {
    const batch = last.current
    if (!batch) return
    last.current = null
    const inverse: Mode = batch.mode === "dismiss" ? "restore" : "dismiss"
    await issues.changePrints(inverse, batch.prints)
  }
  // Ctrl+Z in a text field is the field's own undo.
  useHotkey("table.undo", (event) => {
    if (isTyping(event.target) || !last.current) return false
    void undo()
  })
  return (id, sessionIds) => {
    const mode: Mode | null = id === "table.dismiss" ? "dismiss" : id === "table.restore" ? "restore" : null
    if (mode === null) return false
    const wanted = sessionIds.flatMap((sessionId) => {
      const own = issues.of({ kind: "session", id: sessionId })
      return mode === "dismiss" ? own.live.filter((issue) => issue.dismissable) : own.dismissed
    })
    if (wanted.length === 0) return false
    void issues.change(mode, wanted).then((prints) => {
      if (prints.length === 0) return
      last.current = { mode, prints }
      toast({
        message: mode === "dismiss" ? m.sessions_rowkeys_dismissed({ count: prints.length }) : m.sessions_rowkeys_restored({ count: prints.length }),
        action: { id: "undo-row-keys", label: m.import_undo(), run: undo },
      })
    })
    return true
  }
}

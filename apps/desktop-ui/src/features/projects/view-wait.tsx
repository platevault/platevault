/**
 * The line of a running Apply that waits for a tool to release a file in
 * View (069 PREP-FR-18). It names the application holding the file when the
 * library knows it (Windows Restart Manager); otherwise it reads as before.
 */
import type { ApplyWait } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { formatDateTime } from "@/lib/format"
import { pathText } from "./words"

export function ViewWait({ waiting }: { waiting: ApplyWait }) {
  const m = useMessages()
  const time = formatDateTime(waiting.since)
  const path = pathText(waiting.held)
  return <p>{waiting.holder ? m.project_apply_waiting_holder({ time, path, holder: waiting.holder }) : m.project_apply_waiting({ time, path })}</p>
}

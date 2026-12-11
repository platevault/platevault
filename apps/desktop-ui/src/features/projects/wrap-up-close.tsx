/**
 * Wrap up's Close item (owner 2026-12-10, D-W174, 063 FR-024): closes the
 * Project with no archive, so every file stays where it is. Its dialog holds
 * a title and one confirm. The library closes only on Archive's turn, so
 * Close is held exactly as Archive is.
 */
import { useQueryClient } from "@tanstack/react-query"
import { library, type WrapUpStatus } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import type { Action } from "@/components/app/contracts"
import { FormDialog } from "@/components/app/form-dialog"
import type { Messages } from "@/lib/i18n"
import { type ProjectHeader, projectWrite } from "./queries"

/** Archive's hold, named for Close. */
export function closeUnavailable(m: Messages, archive: Action["unavailable"]): Action["unavailable"] {
  return archive && { ...archive, action: m.actions_blocked({ action: m.wrapup_close_title() }) }
}

export function WrapUpCloseDialog({ header, status, open, onOpenChange }: { header: ProjectHeader; status: WrapUpStatus; open: boolean; onOpenChange: (open: boolean) => void }) {
  const m = useMessages()
  const client = useQueryClient()
  const confirm: Action = {
    id: "close",
    label: m.wrapup_close_title(),
    run: () => projectWrite(client, () => library.projectClose({ projectId: header.id, desiredRevision: status.desiredRevision, archive: null })),
  }
  return (
    <FormDialog open={open} onOpenChange={onOpenChange} title={m.wrapup_close_title()} size="sm" confirm={confirm}>
      {null}
    </FormDialog>
  )
}

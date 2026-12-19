/**
 * Edit… (064 LIB-FR-28): a session's name and notes, written against the
 * decision revision the dialog opened on. A blank name reads as the derived
 * label again; blank notes clear them. A stale edit is refused as `conflict`:
 * the dialog closes on the re-read and says why.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { useEffect, useState } from "react"
import { type LibrarySession_Serialize, library } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import type { Action } from "@/components/app/contracts"
import { TextAreaField, TextField } from "@/components/app/fields"
import { toast } from "@/components/app/feedback"
import { FormDialog } from "@/components/app/form-dialog"
import { failureMessage } from "@/components/app/run-result"
import { readError } from "./parts"
import { homeWrite, sessionQuery } from "./queries"

/** Edit… from a Sessions row: reads the session first, so the write names the revision it read. A failed read says so and closes. */
export function EditSessionById({ sessionId, onClose }: { sessionId: string; onClose: () => void }) {
  const m = useMessages()
  const read = useQuery(sessionQuery(sessionId))
  const error = read.data ? null : read.error
  useEffect(() => {
    if (!error) return
    toast({ message: readError(m, error) })
    onClose()
  }, [error, m, onClose])
  return read.data ? <EditSessionDialog session={read.data} onClose={onClose} /> : null
}

export function EditSessionDialog({ session, onClose }: { session: LibrarySession_Serialize; onClose: () => void }) {
  const m = useMessages()
  const client = useQueryClient()
  const [{ id, decisionRevision }] = useState(session.detail.summary.session)
  const [name, setName] = useState(session.detail.summary.session.name ?? "")
  const [notes, setNotes] = useState(session.detail.summary.session.notes ?? "")
  const confirm: Action = {
    id: "save-session",
    label: m.settings_save(),
    kind: "primary",
    run: async () => {
      const result = await homeWrite(client, () => library.librarySessionUpdate(id, decisionRevision, name.trim() === "" ? null : name.trim(), notes.trim() === "" ? null : notes))
      if (!result.ok && result.failure.source === "library" && result.failure.error.code === "conflict") {
        toast({ message: failureMessage(m, result.failure) })
        onClose()
      }
      return result
    },
  }
  return (
    <FormDialog open onOpenChange={(next) => !next && onClose()} title={m.session_edit()} size="md" confirm={confirm}>
      <TextField label={m.newproject_field_name()} value={name} onChange={setName} autoFocus />
      <TextAreaField label={m.newproject_notes()} value={notes} onChange={setNotes} />
    </FormDialog>
  )
}

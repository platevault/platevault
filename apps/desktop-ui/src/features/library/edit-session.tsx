/**
 * Edit name and notes… (LIB-FR-28): the session's own name and notes, written
 * against the decision revision the page read (`library_session_update`).
 * A blank name clears it, and the session reads as its derived label again.
 * A stale edit is never sent again on the new revision: the dialog closes on
 * the re-read and says why.
 */
import { useQueryClient } from "@tanstack/react-query"
import { useState } from "react"
import { type LibrarySession_Serialize, library } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import type { Action } from "@/components/app/contracts"
import { TextAreaField, TextField } from "@/components/app/fields"
import { toast } from "@/components/app/feedback"
import { FormDialog } from "@/components/app/form-dialog"
import { failureMessage } from "@/components/app/run-result"
import { sessionLabel } from "@/components/domain/session-label"
import { homeWrite } from "./queries"

/** The typed text as the library takes it: blank clears the value. */
export const blankToNull = (text: string): string | null => (text.trim() === "" ? null : text.trim())

export function EditSessionDialog({ session, open, onOpenChange }: { session: LibrarySession_Serialize; open: boolean; onOpenChange: (open: boolean) => void }) {
  return open ? <EditForm session={session} onClose={() => onOpenChange(false)} /> : null
}

function EditForm({ session, onClose }: { session: LibrarySession_Serialize; onClose: () => void }) {
  const m = useMessages()
  const client = useQueryClient()
  // The edit is of the record the dialog opened on: a re-read underneath it never moves the revision it sends.
  const [{ id, decisionRevision, name: savedName, notes: savedNotes }] = useState(() => session.detail.summary.session)
  const derived = sessionLabel(m, { ...session.detail.summary.session, name: null })
  const [name, setName] = useState(savedName ?? "")
  const [notes, setNotes] = useState(savedNotes ?? "")
  const confirm: Action = {
    id: "save-session",
    label: m.settings_save(),
    kind: "primary",
    run: async () => {
      const result = await homeWrite(client, () => library.librarySessionUpdate(id, decisionRevision, blankToNull(name), blankToNull(notes)))
      if (!result.ok && result.failure.source === "library" && result.failure.error.code === "conflict") {
        toast({ message: failureMessage(m, result.failure) })
        onClose()
      }
      return result
    },
  }
  return (
    <FormDialog open onOpenChange={(next) => !next && onClose()} title={m.session_edit_name_notes_of({ name: sessionLabel(m, session.detail.summary.session) })} size="md" confirm={confirm}>
      <TextField label={m.newproject_field_name()} value={name} onChange={setName} placeholder={derived} autoFocus />
      <TextAreaField label={m.newproject_notes()} value={notes} onChange={setNotes} />
    </FormDialog>
  )
}

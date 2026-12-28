/**
 * Add sessions…, a session that waits on calibration answers (rc.4 F-40): its
 * Calibration box in an overlay over the picker, so every kind it owes is
 * answered without leaving for the session page. A write refreshes the
 * Library's reads, so the picker row settles when the last answer lands.
 */
import { useQuery } from "@tanstack/react-query"
import type { CalibrationAnswerProps } from "@/app/add-prerequisite"
import { useMessages } from "@/app/preferences"
import { ActionError, DetailSkeleton } from "@/components/app/feedback"
import { FormDialog } from "@/components/app/form-dialog"
import { readFailureText } from "@/components/app/run-result"
import { sessionLabel } from "@/components/domain/session-label"
import { admissionQuery, sessionQuery } from "./queries"
import { SessionCalibration } from "./session-calibration"

export function CalibrationAnswerDialog({ sessionId, onClose }: CalibrationAnswerProps) {
  const m = useMessages()
  const session = useQuery(sessionQuery(sessionId))
  const admission = useQuery(admissionQuery(sessionId))
  const error = session.error ?? admission.error
  const label = session.data ? sessionLabel(m, session.data.detail.summary.session) : sessionId
  return (
    <FormDialog
      open
      onOpenChange={(next) => !next && onClose()}
      title={m.project_add_calibration_title({ name: label })}
      size="xl"
      confirm={{ id: "close", label: m.status_done(), kind: "primary", run: () => ({ ok: true, data: undefined }) }}
      cancel={m.verb_close()}
    >
      {session.data && admission.data ? (
        <SessionCalibration session={session.data} admission={admission.data} label={label} />
      ) : error ? (
        <ActionError message={readFailureText(m, error)} onRetry={() => void Promise.all([session.refetch(), admission.refetch()])} />
      ) : (
        <DetailSkeleton label={m.common_loading()} />
      )}
    </FormDialog>
  )
}

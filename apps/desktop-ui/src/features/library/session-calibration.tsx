/**
 * A session's Calibration box (068 CAL-FR-03, CAL-FR-08; J23 S3-S6): each
 * kind's state, the source it is pinned to or suggested, a master version
 * told apart from a raw set, and Why this match with both sides' dates and
 * every check. Read only: it maps the admission read the page already has
 * and writes nothing. A changed or missing pinned file keeps its pin and
 * reads so; nothing switches to another file.
 */
import type { LibrarySession_Serialize, SessionAdmission_Serialize } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { Notice } from "@/components/app/feedback"
import { CalibrationChoices, type CalibrationChoiceRow, calibrationSourceLink } from "@/components/domain/calibration-choices"
import { HEALTH, evidenceOf, sourceName, sourceOf } from "@/components/domain/calibration-from-library"
import { type CalibrationChoice, PIN_KINDS } from "@/components/domain/calibration-model"
import { keyParts, sessionLabel, useSessionSummaries } from "@/components/domain/session-label"
import { type MessageRef, type Messages, msg, verbatim } from "@/lib/i18n"

/** The rows of one session's calibration, dark, flat then bias; `rawName` names a raw calibration session. */
export function sessionCalibrationRows(session: LibrarySession_Serialize, admission: SessionAdmission_Serialize, label: string, rawName: (sessionId: string) => MessageRef): CalibrationChoiceRow[] {
  const { calibration, health } = admission
  const night = keyParts(session.detail.summary.session.key).night
  return PIN_KINDS.map((kind) => {
    const pin = calibration[kind]
    const base = { sessionId: session.detail.summary.session.id, revision: calibration.generation, session: verbatim(label), sessionLink: null, kind, health: HEALTH[health[kind]], offers: [] }
    if (pin.state === "unresolved") return { ...base, choice: { state: "waiting" }, source: null, sourceLink: null }
    if (pin.state === "declined") return { ...base, choice: { state: "none", by: pin.origin === "camera_default" ? "camera-default" : "user" }, source: null, sourceLink: null }
    const source = sourceOf(pin.target.input)
    const evidence = { ...evidenceOf(pin.target, night), lightsNight: night }
    const choice: CalibrationChoice = pin.state === "pinned" ? { state: "pinned", source, evidence, by: pin.origin === "automatic" ? "matching" : "user" } : { state: "suggested", source, evidence }
    // A master has no page yet: it reads as plain text; a raw set links to its calibration session.
    return { ...base, choice, source: sourceName(pin.target, rawName), sourceLink: source.type === "raw" ? calibrationSourceLink(source) : null }
  })
}

/** A raw calibration session by its label once read, "Raw set" until then. */
function rawNamer(m: Messages, summaries: ReturnType<typeof useSessionSummaries>) {
  return (sessionId: string): MessageRef => {
    const summary = summaries.get(sessionId)
    return summary ? msg("domain_calibration_source_raw", { name: verbatim(sessionLabel(m, summary.session)) }) : msg("calibration_raw_set")
  }
}

/** Read only for now: the session page offers no calibration action yet. */
const UNUSED = () => undefined

export function SessionCalibration({ session, admission, label, tableLabel }: { session: LibrarySession_Serialize; admission: SessionAdmission_Serialize; label: string; tableLabel?: string }) {
  const m = useMessages()
  const raw = PIN_KINDS.flatMap((kind) => {
    const target = admission.calibration[kind].target
    return target?.input.form === "raw_set" ? [target.input.sessionId] : []
  })
  const summaries = useSessionSummaries(raw)
  const rows = sessionCalibrationRows(session, admission, label, rawNamer(m, summaries))
  return (
    <>
      <CalibrationChoices label={tableLabel ?? m.nav_calibration()} rows={rows} groupBySession={false} changeable={false} onConfirm={UNUSED} onPick={UNUSED} onNo={UNUSED} boxed />
      {admission.calibration.matchingPending ? <Notice tone="info" title={m.session_matching_pending()} /> : null}
    </>
  )
}

/**
 * A session's Calibration box (068 CAL-FR-03, CAL-FR-05, CAL-FR-08,
 * CAL-FR-25; J23 S3-S7): each kind's state, the source it is pinned to or
 * suggested, a master version told apart from a raw set, and Why this match
 * with both sides' dates, every check and the cautions a suggestion was
 * recorded with. A changed or missing pinned file keeps its pin and reads
 * so; nothing switches to another file.
 *
 * Confirm pins a suggestion as the user confirmed it, unknown checks
 * included; Choose ▸ reassigns the kind to another input matching offers
 * (`calibration_candidates`); No darks, No flats or No bias needs no
 * reason. Each write names the calibration generation the box read. A kind
 * the ranking places a better input above shows Better match available: a
 * hint only, nothing repins. A pinned master reads as plain text here (the
 * Calibration page opens one by `?master=`, but this box does not link it); a
 * raw set links to its session. A superseded or trashed session offers no write.
 */
import { useQueries, useQuery, useQueryClient } from "@tanstack/react-query"
import { type ActionResult, type BetterMatch_Serialize, type ErrorResponse, type InputRef, library, type LibrarySession_Serialize, type MatchOffer_Serialize, type SessionAdmission_Serialize, type SessionCalibration_Serialize } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { ActionError, Notice } from "@/components/app/feedback"
import { CalibrationChoices, type CalibrationChoiceRow, type CalibrationOffer, calibrationSourceLink } from "@/components/domain/calibration-choices"
import { HEALTH, cautionKey, cautionRefs, evidenceOf, sourceName, sourceOf } from "@/components/domain/calibration-from-library"
import { type CalibrationChoice, type CalibrationSource, PIN_KINDS, type PinKind, type SessionKind } from "@/components/domain/calibration-model"
import { keyParts, sessionLabel, useSessionSummaries } from "@/components/domain/session-label"
import { type MessageRef, type Messages, joinRefs, msg, verbatim } from "@/lib/i18n"
import { homeWrite } from "./queries"
import { readError } from "./parts"

/** What matching offers each kind of this session, and the inputs ranked above its pins. */
interface SessionCalibrationOffers {
  candidates: Partial<Record<PinKind, MatchOffer_Serialize[]>>
  better: BetterMatch_Serialize[]
}

const NO_OFFERS: SessionCalibrationOffers = { candidates: {}, better: [] }

function sameInput(a: InputRef, b: InputRef): boolean {
  if (a.form === "master") return b.form === "master" && a.masterId === b.masterId && a.revision === b.revision
  return b.form === "raw_set" && a.sessionId === b.sessionId && a.groupingRevision === b.groupingRevision
}

export const inputKey = (input: InputRef) => (input.form === "master" ? `master:${input.masterId}:${input.revision}` : `raw:${input.sessionId}:${input.groupingRevision}`)

/** The offer chosen is no longer one matching makes: refused as stale, for review, the way the library refuses a stale pick. */
export function goneOffer(sessionId: string, generation: number): ActionResult<unknown> {
  const error: ErrorResponse = { code: "conflict", identity: sessionId, scope: null, retry: "review", currentRevision: generation, successors: [], window: null, correction: null, field: null, drift: null, refused: [], identityReason: null, masterRefusal: null }
  return { ok: false, failure: { source: "library", command: "calibrationReassign", error } }
}

/** What Choose ▸ offers a kind: every input matching offers but the one pinned. Each names its cautions, so a cautioned choice is taken knowingly; two that would read the same also name their master. */
export function offerChoices(kind: PinKind, pinned: InputRef | null, candidates: readonly MatchOffer_Serialize[], night: string | null, rawName: (sessionId: string) => MessageRef): CalibrationOffer[] {
  const kept = candidates.filter((offer) => pinned === null || !sameInput(offer.target.input, pinned))
  const named = kept.map((offer) => sourceName(offer.target, rawName))
  const seen = named.map((name) => JSON.stringify(name))
  return kept.map((offer, i) => {
    const input = offer.target.input
    const cautions = cautionRefs(kind, offer.cautions)
    const twin = seen.filter((s) => s === seen[i]).length > 1 && input.form === "master"
    const name = twin ? joinRefs([named[i]!, verbatim(input.masterId.slice(0, 8))], " · ") : named[i]!
    return {
      key: inputKey(input),
      source: sourceOf(input),
      label: cautions.length > 0 ? joinRefs([name, ...cautions], " · ") : name,
      verdict: offer.cautions.length === 0 ? "pin" : "suggest",
      evidence: { ...evidenceOf(offer.target, night), cautions },
      cautionKey: cautionKey(offer.cautions),
    }
  })
}

/** Whether the ranking places another input above the kind's pin: a passive hint (CAL-FR-25). */
function hasBetter(better: readonly BetterMatch_Serialize[], sessionId: string, kind: PinKind, pinned: InputRef | null): boolean {
  return pinned !== null && better.some((b) => b.sessionId === sessionId && b.kind === kind && sameInput(b.pinned, pinned) && b.better.length > 0)
}

/** The rows of one session's calibration, dark, flat then bias; `rawName` names a raw calibration session, `offers` what matching offers each kind. */
function sessionCalibrationRows(session: LibrarySession_Serialize, admission: SessionAdmission_Serialize, label: string, rawName: (sessionId: string) => MessageRef, offers: SessionCalibrationOffers = NO_OFFERS): CalibrationChoiceRow[] {
  const { calibration, health } = admission
  const sessionId = session.detail.summary.session.id
  const night = keyParts(session.detail.summary.session.key).night
  return PIN_KINDS.map((kind) => {
    const pin = calibration[kind]
    const pinned = pin.state === "pinned" ? pin.target.input : null
    const choices = offerChoices(kind, pinned, offers.candidates[kind] ?? [], night, rawName)
    const better = hasBetter(offers.better, sessionId, kind, pinned)
    const base = { sessionId, revision: calibration.generation, session: verbatim(label), sessionLink: null, kind, health: HEALTH[health[kind]], offers: choices, hint: better ? msg("calibration_better_match") : null }
    if (pin.state === "unresolved") return { ...base, choice: { state: "waiting" }, source: null, sourceLink: null }
    if (pin.state === "declined") return { ...base, choice: { state: "none", by: pin.origin === "camera_default" ? "camera-default" : "user" }, source: null, sourceLink: null }
    const source = sourceOf(pin.target.input)
    const evidence = { ...evidenceOf(pin.target, night), lightsNight: night }
    const choice: CalibrationChoice =
      pin.state === "pinned" ? { state: "pinned", source, evidence, by: pin.origin === "automatic" ? "matching" : "user" } : { state: "suggested", source, evidence: { ...evidence, cautions: cautionRefs(kind, pin.cautions ?? []) } }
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

type Write = (pick: SessionKind, expected: number) => Promise<ActionResult<SessionCalibration_Serialize>>

/** Each pick in turn from the generation the box read, the next pick at the generation the last write returned; it stops at the first failure. */
async function eachPick(picks: SessionKind[], generation: number, write: Write): Promise<ActionResult<unknown> | undefined> {
  let expected = generation
  let last: ActionResult<unknown> | undefined
  for (const pick of picks) {
    const result = await write(pick, expected)
    if (!result.ok) return result
    expected = result.data.generation
    last = result
  }
  return last
}

export function SessionCalibration({ session, admission, label, tableLabel }: { session: LibrarySession_Serialize; admission: SessionAdmission_Serialize; label: string; tableLabel?: string }) {
  const m = useMessages()
  const client = useQueryClient()
  const sessionId = session.detail.summary.session.id
  // A session with no calibration record (a raw calibration set) reads generation 0: it takes no write and has nothing to match.
  const changeable = !admission.intake.superseded && session.detail.summary.availability !== "trashed" && admission.calibration.generation > 0
  const candidates = useQueries({ queries: PIN_KINDS.map((kind) => ({ ...libraryQuery("calibrationCandidates", sessionId, kind), enabled: changeable })) })
  const better = useQuery({ ...libraryQuery("calibrationBetterMatches"), enabled: changeable })
  // A failed read of one kind's offers leaves that kind with none to show, never the other kinds: the failure is shown with its retry beside the box.
  const failedReads = candidates.filter((read) => read.isError)
  const offers: SessionCalibrationOffers = {
    candidates: Object.fromEntries(PIN_KINDS.map((kind, i) => [kind, candidates[i]?.data ?? []])),
    better: better.data ?? [],
  }
  const raw = [
    ...PIN_KINDS.map((kind) => admission.calibration[kind].target?.input),
    ...Object.values(offers.candidates).flatMap((list) => (list ?? []).map((offer) => offer.target.input)),
  ].flatMap((input) => (input?.form === "raw_set" ? [input.sessionId] : []))
  const summaries = useSessionSummaries([...new Set(raw)])
  const rows = sessionCalibrationRows(session, admission, label, rawNamer(m, summaries), offers)
  const generation = admission.calibration.generation
  const confirm: Write = (pick, expected) => homeWrite(client, () => library.calibrationConfirm(pick.sessionId, pick.kind, expected))
  const no: Write = async (pick, expected) => {
    const result = await homeWrite(client, () => library.calibrationDecline([[pick.sessionId, expected]], pick.kind))
    return result.ok ? { ok: true, data: result.data[0]! } : result
  }
  const reassign = (pick: SessionKind & { source: CalibrationSource; expectRevision: number; offerKey: string; cautionKey: string }): Promise<ActionResult<unknown>> => {
    // The exact offer the user chose, raw-set revision included: a refreshed list never swaps in a newer one.
    const offer = (offers.candidates[pick.kind] ?? []).find((o) => inputKey(o.target.input) === pick.offerKey)
    if (!offer) return Promise.resolve(goneOffer(pick.sessionId, admission.calibration.generation))
    // With the cautions the user was shown, every one in full: other cautions now are refused here, and by the library when they change before it writes.
    if (cautionKey(offer.cautions) !== pick.cautionKey) return Promise.resolve(goneOffer(pick.sessionId, admission.calibration.generation))
    return homeWrite(client, () => library.calibrationReassign(pick.sessionId, pick.kind, offer.target.input, pick.expectRevision, offer.cautions))
  }
  return (
    <>
      <CalibrationChoices
        label={tableLabel ?? m.nav_calibration()}
        rows={rows}
        groupBySession={false}
        changeable={changeable}
        onConfirm={(picks) => eachPick(picks, generation, confirm)}
        onPick={reassign}
        onNo={(picks) => eachPick(picks, generation, no)}
        boxed
      />
      {failedReads.length > 0 ? <ActionError message={readError(m, failedReads[0]?.error)} onRetry={() => failedReads.forEach((read) => void read.refetch())} /> : null}
      {admission.calibration.matchingPending ? <Notice tone="info" title={m.session_matching_pending()} /> : null}
    </>
  )
}

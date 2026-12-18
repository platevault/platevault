/**
 * Import review's session split limits (LIB-FR-24): the centre and rotation
 * limits this import splits its lights with, on sliders. A slider change is a
 * draft: the sessions it would form come from `import_split_preview`, which
 * saves nothing. Apply limits writes them at the review's revision; Cancel,
 * or a refused write, leaves the import's last accepted limits in force.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { useEffect, useState } from "react"
import { type ActionResult, data, failureOf, type ImportOperation_Serialize, type ImportSession_Serialize, library, type SplitLimits } from "@/api/ipc"
import { libraryKey } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { ActionBar } from "@/components/app/actions"
import { KeyValueList } from "@/components/app/data"
import { ActionError } from "@/components/app/feedback"
import { SliderField } from "@/components/app/fields"
import { reversible } from "@/components/app/reversible"
import { readFailureMessage } from "@/components/app/run-result"
import { numberText } from "@/lib/format"
import { importQuery } from "./queries"

/** What Use Settings changes: the override and the revision it is saved at. */
interface SplitState {
  revision: number
  splitLimits: SplitLimits
}

type Limits = { maxCentreOffsetArcmin: number; maxRotationDeg: number }

// shortcut: a limit the read leaves null starts at the documented Settings default (5′, 5°); read Settings once the review carries it.
const DEFAULT: Limits = { maxCentreOffsetArcmin: 5, maxRotationDeg: 5 }
/** Core rejects a centre limit of 0′ or less (`SplitLimits::validate`: "an angle in (0, 10800) arcminutes"), so the slider starts one step above it. */
const CENTRE_MIN = 0.5
const STEP = 0.5
/** Quiet time after the last slider change before the preview is requested. */
const PREVIEW_DELAY_MS = 250
const CENTRE_MAX = 60
const ROTATION_MAX = 90

/** The import's accepted limits, with a null limit read as the default. */
export function acceptedLimits(limits: SplitLimits): Limits {
  return { maxCentreOffsetArcmin: limits.maxCentreOffsetArcmin ?? DEFAULT.maxCentreOffsetArcmin, maxRotationDeg: limits.maxRotationDeg ?? DEFAULT.maxRotationDeg }
}

const same = (a: Limits, b: Limits) => a.maxCentreOffsetArcmin === b.maxCentreOffsetArcmin && a.maxRotationDeg === b.maxRotationDeg

export type SplitDraft = ReturnType<typeof useSplitDraft>

/** The slider draft and the sessions it would form; `sessions` is null while no draft differs from the accepted limits. */
export function useSplitDraft(op: ImportOperation_Serialize) {
  const [draft, setDraft] = useState<Limits | null>(null)
  const accepted = acceptedLimits(op.splitLimits)
  const pending = draft !== null && !same(draft, accepted) ? draft : null
  // The slider moves at once; the preview follows the last value after a pause.
  const [settled, setSettled] = useState<Limits | null>(null)
  useEffect(() => {
    if (pending === null) {
      setSettled(null)
      return
    }
    const timer = setTimeout(() => setSettled(pending), PREVIEW_DELAY_MS)
    return () => clearTimeout(timer)
  }, [pending?.maxCentreOffsetArcmin, pending?.maxRotationDeg])
  const current = pending !== null && settled !== null && same(settled, pending) ? pending : null
  // No previous data is kept: a reply belongs to the limits in its key, so a late reply for older limits is never shown.
  const preview = useQuery({
    queryKey: [...libraryKey("importSplitPreview", op.id, current ?? accepted), op.revision],
    queryFn: () => data(library.importSplitPreview(op.id, current ?? accepted)),
    enabled: current !== null,
  })
  /** The preview answers the limits now on the sliders. */
  const ready = current !== null && preview.isSuccess
  const sessions: ImportSession_Serialize[] | null = pending ? (ready ? preview.data : op.sessions) : null
  return { accepted, pending, shown: pending ?? accepted, setDraft, preview, ready, sessions, clear: () => setDraft(null) }
}

type Write = <T>(call: () => Promise<ActionResult<T>>) => Promise<ActionResult<T>>

export function SplitLimitsFields({ op, editable, write, split }: { op: ImportOperation_Serialize; editable: boolean; write: Write; split: SplitDraft }) {
  const m = useMessages()
  const { shown, pending, preview, ready } = split
  const arcmin = (v: number) => m.settings_value_arcmin({ value: numberText(v) })
  const degrees = (v: number) => m.site_degrees_value({ degrees: numberText(v) })
  const set = (next: Partial<Limits>) => split.setDraft({ ...shown, ...next })
  const apply = async () => {
    const limits = pending
    if (!limits) return
    const result = await write(() => library.importSetSplitLimits(op.id, op.revision, limits))
    if (result.ok) split.clear()
    return result
  }
  const failure = pending && preview.isError ? failureOf(preview.error) : null
  const client = useQueryClient()
  const invalidateImport = () => client.invalidateQueries({ queryKey: importQuery(op.id).queryKey })
  return (
    <>
        <SliderField
          label={m.import_split_centre()}
          value={shown.maxCentreOffsetArcmin}
          min={CENTRE_MIN}
          max={Math.max(CENTRE_MAX, shown.maxCentreOffsetArcmin)}
          step={STEP}
          format={arcmin}
          valueText={(v) => m.import_split_arcmin({ count: v, value: numberText(v) })}
          onChange={(maxCentreOffsetArcmin) => set({ maxCentreOffsetArcmin })}
          disabled={!editable}
        />
        <SliderField
          label={m.import_split_rotation()}
          value={shown.maxRotationDeg}
          min={0}
          max={Math.max(ROTATION_MAX, shown.maxRotationDeg)}
          step={STEP}
          format={degrees}
          valueText={(v) => m.import_split_degrees({ count: v, value: numberText(v) })}
          onChange={(maxRotationDeg) => set({ maxRotationDeg })}
          disabled={!editable}
        />
      {pending ? (
        <KeyValueList items={[{ label: m.import_split_limits(), value: m.import_split_not_applied() }]} />
      ) : !op.splitOverridden ? (
        <KeyValueList items={[{ label: m.import_split_limits(), value: m.import_split_settings_in_use() }]} />
      ) : null}
      {pending && preview.isError ? (
        <ActionError message={failure ? readFailureMessage(m, failure) : m.home_read_failed()} onRetry={() => void preview.refetch()} />
      ) : null}
      {editable ? (
        <ActionBar
          actions={
            pending
              ? [
                  {
                    id: "apply-split",
                    label: m.import_split_apply(),
                    unavailable: ready ? undefined : { action: m.actions_blocked({ action: m.import_split_apply() }), reason: m.import_split_not_applied(), blockers: [] },
                    run: apply,
                  },
                  { id: "cancel-split", label: m.verb_cancel(), run: () => split.clear() },
                ]
              : op.splitOverridden
                ? [
                    // Reversible (063 FR-029): runs at once, over the revision this page shows; Undo sets the override back only while the import is still as this write left it.
                    reversible(
                      { id: "settings-split", label: m.import_split_use_settings() },
                      () => write(() => library.importSetSplitLimits(op.id, op.revision, null)),
                      {
                        message: m.import_split_settings_notice(),
                        command: "importSetSplitLimits",
                        read: async () => {
                          const status = await library.importStatus(op.id)
                          return status.ok ? { ok: true as const, data: { revision: status.data.revision, splitLimits: status.data.splitLimits } } : status
                        },
                        after: (saved): SplitState => ({ revision: saved.revision, splitLimits: saved.splitLimits }),
                        restore: (before, after) => write(() => library.importSetSplitLimits(op.id, after.revision, before.splitLimits)),
                        reread: () => invalidateImport(),
                      },
                    ),
                  ]
                : []
          }
        />
      ) : null}
    </>
  )
}

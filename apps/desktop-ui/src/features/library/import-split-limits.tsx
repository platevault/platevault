/**
 * Import review's session split limits (LIB-FR-24): the centre and rotation
 * limits this import splits its lights with, on sliders. A slider change is a
 * draft: the sessions it would form come from `import_split_preview`, which
 * saves nothing. Apply limits writes them at the review's revision; Cancel,
 * or a refused write, leaves the import's last accepted limits in force.
 */
import { keepPreviousData, useQuery } from "@tanstack/react-query"
import { useState } from "react"
import { type ActionResult, data, failureOf, type ImportOperation_Serialize, type ImportSession_Serialize, library, type SplitLimits } from "@/api/ipc"
import { libraryKey } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { ActionBar } from "@/components/app/actions"
import { KeyValueList } from "@/components/app/data"
import { ActionError } from "@/components/app/feedback"
import { SliderField } from "@/components/app/fields"
import { failureMessage } from "@/components/app/run-result"
import { numberText } from "@/lib/format"

type Limits = { maxCentreOffsetArcmin: number; maxRotationDeg: number }

// shortcut: a limit the read leaves null starts at the documented Settings default (5′, 5°); read Settings once the review carries it.
const DEFAULT: Limits = { maxCentreOffsetArcmin: 5, maxRotationDeg: 5 }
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
  const preview = useQuery({
    queryKey: [...libraryKey("importSplitPreview", op.id, pending ?? accepted), op.revision],
    queryFn: () => data(library.importSplitPreview(op.id, pending ?? accepted)),
    enabled: pending !== null,
    placeholderData: keepPreviousData,
  })
  const sessions: ImportSession_Serialize[] | null = pending ? (preview.data ?? op.sessions) : null
  return { accepted, pending, shown: pending ?? accepted, setDraft, preview, sessions, clear: () => setDraft(null) }
}

type Write = (call: () => ReturnType<typeof library.importSetSplitLimits>) => Promise<ActionResult<unknown>>

export function SplitLimitsFields({ op, editable, write, split }: { op: ImportOperation_Serialize; editable: boolean; write: Write; split: SplitDraft }) {
  const m = useMessages()
  const { shown, pending, preview } = split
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
  return (
    <>
        <SliderField
          label={m.import_split_centre()}
          value={shown.maxCentreOffsetArcmin}
          min={0}
          max={Math.max(CENTRE_MAX, shown.maxCentreOffsetArcmin)}
          step={0.5}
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
          step={0.5}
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
        <ActionError message={failure ? failureMessage(m, failure) : m.home_read_failed()} onRetry={() => void preview.refetch()} />
      ) : null}
      {editable ? (
        <ActionBar
          actions={
            pending
              ? [
                  { id: "apply-split", label: m.import_split_apply(), run: apply },
                  { id: "cancel-split", label: m.verb_cancel(), run: () => split.clear() },
                ]
              : op.splitOverridden
                ? [{ id: "settings-split", label: m.import_split_use_settings(), run: () => write(() => library.importSetSplitLimits(op.id, op.revision, null)) }]
                : []
          }
        />
      ) : null}
    </>
  )
}

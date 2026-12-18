/**
 * Moon limits… (PLAN-FR-02, C6): one Moon-avoidance curve per filter. A
 * curve keeps the Moon its separation from the Target at full Moon, half
 * that `widthDays` before or after full, and less as it thins; the library
 * grades every band and computes Img time with these curves. Every band is a
 * row of the table and every cell edits in place: there is no filter to
 * select first. Targets and Settings › Matching open the dialog over the
 * library planning criteria they read (D-W175); the host's `save` writes the
 * edited curves at that revision (`planning_save_library_criteria`). A stale
 * revision is refused as `conflict`, the host reads the criteria again, and
 * the next Save names the revision read now with only the bands the user
 * edited taken from the table: another writer's edit of any other band stays.
 * An edited band the other writer also changed is a conflict the user
 * resolves: its cells are marked and the next Save keeps the table's value. Save while a cell is invalid is not a failed action: the
 * cells are marked, focus goes to the first, and the dialog shows no message
 * and no Retry (the submit is stopped before the dialog's action runs).
 */
import { useCallback, useRef, useState } from "react"
import type { ActionResult, Band, LibraryFailure, LibraryPlanCriteria, PlanMoonAvoidance } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { NumberField } from "@/components/app/fields"
import { TipText } from "@/components/app/tips"
import { type FieldPaths, FormDialog, useDialogForm } from "@/components/app/form-dialog"
import { numberText } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { CURVE_FIELDS, type CurveField, curveInvalid, DISTANCE, firstInvalidIndex, MOON_BANDS, type MoonAvoidance, type MoonAvoidanceCurve, rebaseEdits, WIDTH } from "./moon-curve"

export { MOON_BANDS }

type MoonField = `${(typeof MOON_BANDS)[number]}.${CurveField}`

export function curveText(m: Messages, curve: MoonAvoidanceCurve): string {
  if (curve.distanceDeg === null || curve.widthDays === null) return "–"
  return m.tonight_avoidance({ separation: numberText(curve.distanceDeg), width: numberText(curve.widthDays) })
}

const paths = Object.fromEntries(MOON_BANDS.flatMap((b) => CURVE_FIELDS.map((f) => [`${b}.${f}`, `moon.${b}.${f}`]))) as FieldPaths<MoonField>

export interface MoonLimitsDialogProps {
  record: LibraryPlanCriteria
  open: boolean
  onOpenChange: (open: boolean) => void
  /** Writes the edited curves over `record`'s criteria at its revision, through the host's refresh. */
  save: (moon: PlanMoonAvoidance) => Promise<ActionResult<unknown>>
}

export function MoonLimitsDialog({ record, open, onOpenChange, save }: MoonLimitsDialogProps) {
  const m = useMessages()
  const { values, set, shown, refusing } = useDialogForm<MoonAvoidance, MoonField>(open, () => record.criteria.moon)
  const [attempt, setAttempt] = useState<{ open: boolean; made: boolean }>({ open, made: false })
  if (attempt.open !== open) setAttempt({ open, made: false })
  // What the dialog opened on, the bands the user edited, and the edited bands another writer changed too.
  const [draft, setDraft] = useState<{ open: boolean; base: PlanMoonAvoidance; edited: ReadonlySet<Band>; clashes: ReadonlySet<Band> }>({ open, base: record.criteria.moon, edited: new Set(), clashes: new Set() })
  if (draft.open !== open) setDraft({ open, base: record.criteria.moon, edited: new Set(), clashes: new Set() })
  const table = useRef<HTMLTableElement | null>(null)
  const current = useRef(values)
  current.current = values
  // Save submits the dialog's form. A refusal made by the action would read as a failed save (message, Retry), so an invalid
  // table stops the submit first; the dialog's own action only ever sees valid values. shortcut: relies on the table being inside the form.
  const guard = useCallback((node: HTMLTableElement | null) => {
    table.current = node
    const form = node?.closest("form")
    if (!form) return
    const onSubmit = (event: Event) => {
      const at = firstInvalidIndex(current.current)
      if (at < 0) return
      event.preventDefault()
      event.stopPropagation()
      setAttempt((a) => ({ ...a, made: true }))
      table.current?.querySelectorAll("input")[at]?.focus()
    }
    form.addEventListener("submit", onSubmit)
    return () => form.removeEventListener("submit", onSubmit)
  }, [])
  const label = m.settings_save()
  const edit = (band: (typeof MOON_BANDS)[number], field: CurveField, value: number | null) => {
    set({ [band]: { ...values[band], [field]: value } }, [`${band}.${field}`])
    setDraft((d) => ({ ...d, edited: new Set([...d.edited, band]), clashes: new Set([...d.clashes].filter((b) => b !== band)) }))
  }
  const run = (): Promise<ActionResult<unknown>> => {
    const fresh = record.criteria.moon
    const { moon, clashes } = rebaseEdits(draft.base, fresh, values, draft.edited)
    // The table shows the criteria read now; the next Save rebases on them.
    set(moon, [])
    setDraft((d) => ({ ...d, base: fresh, clashes: new Set(clashes) }))
    if (clashes.length > 0) return Promise.resolve({ ok: false, failure: changedElsewhere(record.revision) })
    // The submit guard above stops a table with an empty or out-of-range cell, so every cell holds a number here.
    return refusing(save(moon as PlanMoonAvoidance), paths)
  }
  return (
    <FormDialog open={open} onOpenChange={onOpenChange} title={m.tonight_moon_limits()} confirm={{ id: "moon-limits-save", label, kind: "primary", run }}>
      <table ref={guard} className="w-full border-separate border-spacing-y-1 text-sm">
        <thead>
          <tr className="text-left">
            <th scope="col" className="font-medium">{m.tonight_filter()}</th>
            <th scope="col" className="font-medium"><TipText text={m.fields_label_unit({ label: m.tonight_curve_separation(), unit: m.criteria_unit_degrees() })} tip={m.moon_limits_separation_tip()} /></th>
            <th scope="col" className="font-medium"><TipText text={m.fields_label_unit({ label: m.tonight_curve_width(), unit: m.tonight_curve_days_unit() })} tip={m.moon_limits_width_tip()} /></th>
          </tr>
        </thead>
        <tbody>
          {MOON_BANDS.map((band) => {
            const bad = curveInvalid(values[band])
            const cell = (field: CurveField, range: { min: number; max: number }, step: number, name: string) => (
              <td key={field}>
                <NumberField
                  hideLabel
                  label={m.moon_limits_cell({ band, field: name })}
                  min={range.min}
                  max={range.max}
                  step={step}
                  value={values[band][field]}
                  onChange={(value) => edit(band, field, value)}
                  invalid={draft.clashes.has(band) || (bad[field] && (attempt.made || shown({ [`${band}.${field}`]: "x" }, `${band}.${field}`) !== undefined))}
                />
              </td>
            )
            return (
              <tr key={band}>
                <th scope="row" className="text-left font-medium">{band}</th>
                {cell("distanceDeg", DISTANCE, 1, m.tonight_curve_separation())}
                {cell("widthDays", WIDTH, 0.5, m.tonight_curve_width())}
              </tr>
            )
          })}
        </tbody>
      </table>
    </FormDialog>
  )
}

/** The library's own conflict at `revision`, for an edited band another writer changed since the dialog read it. */
function changedElsewhere(revision: number): LibraryFailure {
  return {
    source: "library",
    command: "planningSaveLibraryCriteria",
    error: { code: "conflict", identity: null, scope: null, retry: "review", currentRevision: revision, successors: [], window: null, correction: null, field: null, drift: null, masterRefusal: null, refused: [] },
  }
}

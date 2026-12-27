/**
 * The passband half of a filter dialog (spec 047 FR-010a to FR-010d): the
 * Standard filter select, the Passbands table with its Edges switch, the
 * overlap and model-estimate warnings, and the read-only summary line. The
 * dialog owns the draft and the checks; this draws them.
 */
import { Plus, TriangleAlert, X } from "lucide-react"
import { PASSBAND_LIMITS, STANDARD_FILTERS, STANDARD_LINES, STANDARD_WIDTHS_NM } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { IconButton } from "@/components/app/actions"
import { Field, NumberField, SelectField, SwitchField } from "@/components/app/fields"
import { Button } from "@/components/ui/button"
import { formatMaxDecimals } from "@/lib/format"
import { BROADBAND, CUSTOM, isBroadband, isCustom, newRow, type PassbandRow, type PassbandsDraft, passbandSummary, pickStandard, type ResolvedPassbands, type RowField, withEdges, withLine, withWidth } from "@/lib/passbands"

export interface PassbandEditorProps {
  draft: PassbandsDraft
  resolved: ResolvedPassbands
  onChange: (draft: PassbandsDraft) => void
  /** The messages to show under the table, once the user has changed the draft or the library refused it; undefined shows none. */
  error?: readonly string[]
  /** Called with the standard filter picked, so a dialog can also fill its name. */
  onStandard?: (id: string) => void
  disabled?: boolean
}

export function PassbandEditor({ draft, resolved, onChange, error, onStandard, disabled }: PassbandEditorProps) {
  const m = useMessages()
  const setRow = (i: number, row: PassbandRow) => onChange({ ...draft, standard: CUSTOM, rows: draft.rows.map((was, at) => (at === i ? row : was)) })
  const lineOptions = [
    ...STANDARD_LINES.map((line) => ({ value: line.id, label: m.equipment_passband_line_option({ name: line.name, centre: formatMaxDecimals(line.centreNm, 1) }) })),
    ...BROADBAND.map((window) => ({ value: window.id, label: window.name })),
    { value: CUSTOM, label: m.equipment_passband_custom() },
  ]
  const widthOptions = [...STANDARD_WIDTHS_NM.map((width) => ({ value: String(width), label: m.equipment_passband_nm({ value: formatMaxDecimals(width, 1) }) })), { value: CUSTOM, label: m.equipment_passband_custom() }]
  const standardOptions = [{ value: CUSTOM, label: m.equipment_passband_custom() }, ...STANDARD_FILTERS.map((filter) => ({ value: filter.id, label: filter.name }))]
  const invalid = (i: number, field: RowField) => error !== undefined && resolved.rows[i]?.errors.some((e) => e.fields.includes(field)) === true
  const summary = passbandSummary(m, resolved.passbands)
  return (
    <>
      <SelectField
        label={m.equipment_standard_filter()}
        value={draft.standard}
        options={standardOptions}
        disabled={disabled}
        onChange={(id) => {
          onChange(pickStandard(id, draft))
          onStandard?.(id)
        }}
      />
      <Field label={m.equipment_passbands()} field="passbands" error={error}>
        {(control) => (
          <div id={control.id} tabIndex={-1} role="group" aria-labelledby={control["aria-labelledby"]} aria-describedby={control["aria-describedby"]} aria-invalid={control["aria-invalid"]} className="grid gap-2 outline-none">
            {draft.rows.length > 0 ? (
              <div aria-hidden="true" className="grid grid-cols-[minmax(0,1.4fr)_minmax(0,1fr)_minmax(0,1fr)_minmax(0,1fr)_2rem] gap-2 text-xs text-muted-foreground">
                <span>{m.equipment_passband_line()}</span>
                <span>{m.equipment_passband_width()}</span>
                <span>{draft.edges ? m.equipment_passband_min() : m.equipment_passband_centre()}</span>
                <span>{draft.edges ? m.equipment_passband_max() : m.equipment_passband_width()}</span>
                <span />
              </div>
            ) : null}
            {draft.rows.map((row, i) => {
              const n = i + 1
              const resolvedRow = resolved.rows[i]
              const window = isBroadband(row)
              const custom = isCustom(row)
              const edges = draft.edges && custom
              const one = resolvedRow?.passband
              const first = edges ? ("min" as const) : ("centre" as const)
              const second = edges ? ("max" as const) : ("fwhm" as const)
              const shownValue = (field: RowField): number | null => {
                if (field === "min") return row.min ?? (one ? one.centreNm - one.fwhmNm / 2 : null)
                if (field === "max") return row.max ?? (one ? one.centreNm + one.fwhmNm / 2 : null)
                if (custom) return field === "centre" ? row.centre : row.fwhm
                return one ? (field === "centre" ? one.centreNm : one.fwhmNm) : null
              }
              const edit = (field: RowField, value: number | null) => setRow(i, { ...row, [field]: value })
              const cell = (field: RowField, label: string) => (
                <NumberField
                  label={label}
                  hideLabel
                  value={shownValue(field)}
                  step={0.1}
                  disabled={disabled || window || !custom || (!edges && field === "centre" && row.line !== CUSTOM) || (!edges && field === "fwhm" && row.width !== CUSTOM)}
                  invalid={invalid(i, field)}
                  onChange={(value) => edit(field, value)}
                />
              )
              return (
                <div key={n} role="group" aria-label={m.equipment_passband_row({ n })} className="grid gap-1">
                  <div className="grid grid-cols-[minmax(0,1.4fr)_minmax(0,1fr)_minmax(0,1fr)_minmax(0,1fr)_2rem] items-center gap-2">
                    <SelectField label={m.equipment_passband_line()} hideLabel value={row.line} options={lineOptions} disabled={disabled} onChange={(line) => setRow(i, withLine(row, line))} />
                    {window ? (
                      <SelectField
                        label={m.equipment_passband_width()}
                        hideLabel
                        value=""
                        options={[{ value: "", label: m.equipment_passband_range({ from: formatMaxDecimals(one ? one.centreNm - one.fwhmNm / 2 : 0, 1), to: formatMaxDecimals(one ? one.centreNm + one.fwhmNm / 2 : 0, 1) }) }]}
                        disabled
                        onChange={() => {}}
                      />
                    ) : (
                      <SelectField label={m.equipment_passband_width()} hideLabel value={row.width} options={widthOptions} disabled={disabled} onChange={(width) => setRow(i, withWidth(row, width))} />
                    )}
                    {cell(first, edges ? m.equipment_passband_min() : m.equipment_passband_centre())}
                    {cell(second, edges ? m.equipment_passband_max() : m.equipment_passband_width())}
                    <IconButton label={m.equipment_passband_remove({ n })} icon={X} disabled={disabled} onClick={() => onChange({ ...draft, standard: CUSTOM, rows: draft.rows.filter((_, at) => at !== i) })} />
                  </div>
                  {resolvedRow?.estimate ? (
                    <p className="flex items-start gap-1.5 text-xs text-warning">
                      <TriangleAlert aria-hidden="true" className="mt-px size-3.5 shrink-0" />
                      <span>{m.equipment_passband_model_estimate({ min: formatMaxDecimals(PASSBAND_LIMITS.modelTunedCentreMinNm, 0), max: formatMaxDecimals(PASSBAND_LIMITS.modelTunedCentreMaxNm, 0) })}</span>
                    </p>
                  ) : null}
                </div>
              )
            })}
            <div className="flex flex-wrap items-center gap-3">
              <Button type="button" variant="outline" size="sm" disabled={disabled || draft.rows.length >= PASSBAND_LIMITS.maxPassbands} onClick={() => onChange({ ...draft, standard: CUSTOM, rows: [...draft.rows, newRow()] })}>
                <Plus aria-hidden="true" />
                {m.equipment_passband_add()}
              </Button>
              <SwitchField label={m.equipment_passband_edges()} checked={draft.edges} disabled={disabled} onChange={(edges) => onChange({ ...draft, edges, rows: withEdges(draft.rows, edges) })} />
            </div>
            {resolved.overlaps.map(([a, b]) => (
              <p key={`${a}-${b}`} role="status" className="flex items-start gap-1.5 text-xs text-warning">
                <TriangleAlert aria-hidden="true" className="mt-px size-3.5 shrink-0" />
                <span>{m.equipment_passband_overlap({ a: a + 1, b: b + 1 })}</span>
              </p>
            ))}
          </div>
        )}
      </Field>
      <Field label={m.equipment_passband_summary()}>{(control) => <output id={control.id} aria-labelledby={control["aria-labelledby"]} className="min-h-8 text-sm leading-8 tabular-nums">{summary || "–"}</output>}</Field>
    </>
  )
}

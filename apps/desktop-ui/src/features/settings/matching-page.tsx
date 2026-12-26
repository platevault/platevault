/**
 * Settings › Matching (F4 workflow settings; CAL-FR-15, CAL-FR-19..23,
 * PRJ-FR-31, PLAN-FR-02): the framing margins intake splits sessions by,
 * the flat and dark/bias matching windows, what happens to raw calibration
 * frames and when a master reads Old, and the Moon-avoidance curve per band.
 * The thresholds read as one table of Setting, Value and Unit, grouped
 * Framing, Flats, Darks and Bias (CAL-FR-24). The View mode a new Project
 * starts with is on Settings › Applications (PREP-FR-04). The library holds them as one
 * document under one revision (`workflow_settings_get`).
 *
 * Edit… saves the whole document at the revision read
 * (`workflow_settings_save`). The Moon curves are the library planning
 * criteria (D-W175): they read from `planning_library_criteria`, and Moon
 * limits… saves them at the criteria revision read
 * (`planning_save_library_criteria`). A refusal keeps the dialog open with
 * the user's values; a stale revision reads them again, so the next Save
 * names the revision read now.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { MoonStar, Pencil } from "lucide-react"
import { useState } from "react"
import { type LibraryPlanCriteria, library, type WorkflowSettings_Serialize, type WorkflowSettingsRecord_Serialize } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import type { Column } from "@/components/app/contracts"
import { KeyValueList } from "@/components/app/data"
import { DataTable } from "@/components/app/data-table"
import { NumberField, SwitchField } from "@/components/app/fields"
import { TipText } from "@/components/app/tips"
import { fieldBlockers, type FieldErrors, type FieldPaths, FormDialog, useDialogForm } from "@/components/app/form-dialog"
import { Section } from "@/components/app/page"
import { curveText, MOON_BANDS, MoonLimitsDialog } from "@/components/domain/moon-limits"
import { SettingsPage } from "@/components/templates/settings-page"
import { formatBytes, numberText, orEmpty } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { FileNameKeywords } from "./file-name-keywords"
import { Read } from "./parts"
import { libraryCriteriaQuery, settingsWrite, workflowQuery } from "./queries"

/** The document without the keywords (Naming edits those) and the curves (Moon limits…). */
type Matching = Pick<WorkflowSettings_Serialize, "framing" | "flats" | "darkBias" | "calibration" | "plateSolve">

/** One threshold row: its group, its setting, its value ("–" while it is not set) and its unit. */
interface Threshold {
  id: string
  group: "framing" | "flats" | "darks" | "bias"
  setting: string
  value: string
  unit: string
}

const GROUPS: readonly Threshold["group"][] = ["framing", "flats", "darks", "bias"]

export function thresholdRows(m: Messages, settings: Matching): Threshold[] {
  const { framing, flats, darkBias } = settings
  const deg = m.criteria_unit_degrees()
  const pct = m.settings_unit_percent()
  const row = (group: Threshold["group"], id: string, setting: string, value: number | null, unit: string): Threshold => ({ id, group, setting, value: orEmpty(value, numberText), unit })
  const check = (group: Threshold["group"], id: string, setting: string): Threshold => ({ id: `${group}-${id}`, group, setting, value: m.settings_matching_check_value(), unit: "–" })
  return [
    row("framing", "centre", m.equipment_matching_centre(), framing.maxCentreOffsetArcmin, m.settings_unit_arcmin()),
    row("framing", "rotation", m.equipment_matching_rotation(), framing.maxRotationDeg, deg),
    row("framing", "overlap", m.equipment_matching_overlap(), framing.minOverlapPercent, pct),
    row("framing", "panel-min", m.equipment_matching_panel_min(), framing.panelOverlapPercent[0], pct),
    row("framing", "panel-max", m.equipment_matching_panel_max(), framing.panelOverlapPercent[1], pct),
    row("flats", "flat-fine", m.equipment_matching_flat_fine(), flats.fineWithinDeg, deg),
    row("flats", "flat-warn", m.equipment_matching_flat_warn(), flats.offeredWithinDeg, deg),
    row("flats", "window-nights", m.equipment_matching_window_nights(), flats.windowNights, m.equipment_unit_nights()),
    // One saved window serves both groups (CAL-FR-21). Each check below it needs equal values on both sides
    // (calibration.rs `exact`/`pair`); measured temperature is only shown, the set temperature is checked.
    ...(["darks", "bias"] as const).flatMap((group) => [
      row(group, `${group}-window-days`, m.equipment_matching_window_days(), darkBias.windowDays, m.calibration_unit_days()),
      // Unset reads "–": an exact set-temperature match, and no drift caution (CAL-FR-21, CAL-FR-24).
      row(group, `${group}-temp-tolerance`, m.equipment_matching_temp_tolerance(), darkBias.temperatureToleranceC ?? null, m.settings_unit_celsius()),
      row(group, `${group}-drift-warning`, m.equipment_matching_drift_warning(), darkBias.driftWarningC ?? null, m.settings_unit_celsius()),
      ...(group === "darks" ? [check(group, "exposure", m.domain_criterion_exposure())] : []),
      check(group, "gain", m.domain_criterion_gain()),
      check(group, "offset", m.domain_criterion_offset()),
      check(group, "binning", m.domain_criterion_binning()),
      check(group, "readout", m.settings_matching_check_readout()),
      check(group, "temperature", m.domain_token_set_temp()),
    ]),
  ]
}

function groupTitle(m: Messages, group: Threshold["group"]): string {
  if (group === "framing") return m.equipment_matching_framing()
  if (group === "flats") return m.calibration_heading_flats()
  return group === "darks" ? m.calibration_heading_darks() : m.calibration_heading_bias()
}

function MatchingValues({ record, criteria }: { record: WorkflowSettingsRecord_Serialize; criteria: LibraryPlanCriteria }) {
  const m = useMessages()
  const { calibration } = record.settings
  const moon = criteria.criteria.moon
  const days = (value: number) => m.settings_value_days({ count: value, n: numberText(value) })
  const tips: Record<string, string> = { "window-nights": m.equipment_matching_window_nights_tip() }
  const withTip = (text: string, tip: string | undefined) => (tip ? <TipText text={text} tip={tip} /> : text)
  const columns: Column<Threshold>[] = [
    { id: "setting", header: m.settings_matching_col_setting(), rowHeader: true, static: true, cell: (r) => withTip(r.setting, tips[r.id]) },
    { id: "value", header: m.settings_matching_col_value(), static: true, cell: (r) => r.value },
    { id: "unit", header: m.settings_matching_col_unit(), static: true, cell: (r) => r.unit },
  ]
  return (
    <>
      <DataTable
        label={m.settings_label_matching()}
        rows={thresholdRows(m, record.settings)}
        columns={columns}
        getRowId={(r) => r.id}
        rowLabel={(r) => r.setting}
        scroll="none"
        groups={{ key: (r) => r.group, label: (key) => groupTitle(m, key as Threshold["group"]), compare: (a, b) => GROUPS.indexOf(a as Threshold["group"]) - GROUPS.indexOf(b as Threshold["group"]) }}
      />
      <Section title={m.settings_raw_frames()} level={3}>
        <KeyValueList
          items={[
            { label: m.settings_keep_raws(), value: <TipText text={calibration.keepRawFrames ? m.equipment_rotator_yes() : m.equipment_rotator_no()} label={m.settings_keep_raws()} tip={m.settings_keep_raws_tip()} /> },
            { label: m.settings_old_master_after(), value: days(calibration.oldMasterAfterDays) },
          ]}
        />
      </Section>
      <Section title={m.plate_solve_action()} level={3}>
        <KeyValueList
          items={[
            { label: m.plate_solve_auto(), value: record.settings.plateSolve.auto ? m.equipment_rotator_yes() : m.equipment_rotator_no() },
            { label: m.plate_solve_catalogue(), value: <CatalogueStatus /> },
          ]}
        />
      </Section>
      <Section title={m.tonight_moon_limits()} level={3}>
        <KeyValueList items={MOON_BANDS.map((band) => ({ label: band, value: curveText(m, moon[band]) }))} />
      </Section>
      <FileNameKeywords record={record} />
    </>
  )
}

/** The star catalogue's state: it downloads on first use, so the user sees progress, can cancel, and can retry a failure. */
function CatalogueStatus() {
  const m = useMessages()
  const status = useQuery({ ...libraryQuery("plateSolveStatus"), refetchInterval: (query) => (query.state.data?.state === "downloading" ? 1000 : false) })
  const state = status.data
  if (!state) return "–"
  const start = async () => {
    const result = await library.plateSolvePrepare()
    await status.refetch()
    return result
  }
  const stop = async () => {
    const result = await library.plateSolveCancel()
    await status.refetch()
    return result
  }
  if (state.state === "ready") return m.plate_solve_catalogue_ready()
  if (state.state === "downloading") {
    const progress = state.total ? `${Math.round((state.received / state.total) * 100)}%` : formatBytes(state.received)
    return (
      <>
        {m.plate_solve_catalogue_downloading({ progress })}
        <ActionButton action={{ id: "plate-solve-cancel", label: m.verb_cancel(), run: stop }} />
      </>
    )
  }
  return (
    <>
      {state.state === "failed" ? m.plate_solve_catalogue_failed({ message: state.message }) : m.plate_solve_catalogue_idle()}
      <ActionButton action={{ id: "plate-solve-download", label: state.state === "failed" ? m.verb_retry() : m.plate_solve_download(), run: start }} />
    </>
  )
}

export function MatchingPage() {
  const m = useMessages()
  const client = useQueryClient()
  const workflow = useQuery(workflowQuery())
  const criteria = useQuery(libraryCriteriaQuery())
  const [dialog, setDialog] = useState<"edit" | "moon" | null>(null)
  const record = workflow.data
  const moon = criteria.data
  const actions = record && moon ? (
    <>
      <ActionButton action={{ id: "edit-matching", label: m.settings_edit(), icon: Pencil, opensDialog: true, run: () => setDialog("edit") }} />
      <ActionButton action={{ id: "moon-limits", label: m.tonight_moon_limits(), icon: MoonStar, opensDialog: true, run: () => setDialog("moon") }} />
    </>
  ) : undefined
  return (
    <SettingsPage title={m.settings_matching()} actions={actions}>
      <Read query={workflow} label={m.settings_label_matching()}>
        {(data) => (
          <Read query={criteria} label={m.tonight_moon_limits()}>
            {(library) => <MatchingValues record={data} criteria={library} />}
          </Read>
        )}
      </Read>
      {record && moon ? (
        <>
          <MatchingDialog record={record} open={dialog === "edit"} onOpenChange={(open) => setDialog(open ? "edit" : null)} />
          <MoonLimitsDialog
            record={moon}
            open={dialog === "moon"}
            onOpenChange={(open) => setDialog(open ? "moon" : null)}
            save={(curves) => settingsWrite(client, () => library.planningSaveLibraryCriteria({ ...moon.criteria, moon: curves }, moon.revision))}
          />
        </>
      ) : null}
    </SettingsPage>
  )
}

type Field = "centre" | "rotation" | "overlap" | "panels" | "flatFine" | "flatOffered" | "windowNights" | "windowDays" | "tempTolerance" | "driftWarning" | "oldAfter"

const atLeast = (value: number | null, min: number) => value === null || (Number.isFinite(value) && value >= min)

/** The checks the form can make itself; the library still refuses whatever else it validates (`invalid_input`). */
function matchingErrors(m: Messages, v: Matching): FieldErrors<Field> {
  const [low, high] = v.framing.panelOverlapPercent
  const percent = (value: number | null) => value === null || (value >= 0 && value <= 100)
  const whole = (value: number) => Number.isInteger(value) && value >= 0
  return {
    centre: atLeast(v.framing.maxCentreOffsetArcmin, 0) ? undefined : m.common_enter_number(),
    rotation: atLeast(v.framing.maxRotationDeg, 0) ? undefined : m.common_enter_number(),
    overlap: percent(v.framing.minOverlapPercent) ? undefined : m.common_enter_number(),
    panels: !percent(low) || !percent(high) ? m.common_enter_number() : low !== null && high !== null && low > high ? m.settings_matching_panel_overlap_order() : undefined,
    flatFine:
      !atLeast(v.flats.fineWithinDeg, 0) ? m.common_enter_number() : v.flats.fineWithinDeg !== null && v.flats.offeredWithinDeg !== null && v.flats.fineWithinDeg > v.flats.offeredWithinDeg ? m.settings_matching_flat_rotation_order() : undefined,
    flatOffered: atLeast(v.flats.offeredWithinDeg, 0) ? undefined : m.common_enter_number(),
    windowNights: whole(v.flats.windowNights) ? undefined : m.common_enter_number(),
    windowDays: whole(v.darkBias.windowDays) ? undefined : m.common_enter_number(),
    tempTolerance: atLeast(v.darkBias.temperatureToleranceC ?? null, 0) ? undefined : m.common_enter_number(),
    driftWarning: atLeast(v.darkBias.driftWarningC ?? null, 0) ? undefined : m.common_enter_number(),
    oldAfter: whole(v.calibration.oldMasterAfterDays) && v.calibration.oldMasterAfterDays > 0 ? undefined : m.common_enter_number(),
  }
}

const MATCHING_PATHS: FieldPaths<Field> = {
  centre: "framing.maxCentreOffsetArcmin",
  rotation: "framing.maxRotationDeg",
  overlap: "framing.minOverlapPercent",
  panels: "framing.panelOverlapPercent",
  flatFine: "flats.fineWithinDeg",
  flatOffered: "flats.offeredWithinDeg",
  tempTolerance: "darkBias.temperatureToleranceC",
  driftWarning: "darkBias.driftWarningC",
  oldAfter: "calibration.oldMasterAfterDays",
}

function MatchingDialog({ record, open, onOpenChange }: { record: WorkflowSettingsRecord_Serialize; open: boolean; onOpenChange: (open: boolean) => void }) {
  const m = useMessages()
  const client = useQueryClient()
  const { values, set, shown, refusing } = useDialogForm<Matching, Field>(open, () => {
    const { framing, flats, darkBias, calibration, plateSolve } = record.settings
    return { framing, flats, darkBias, calibration, plateSolve }
  })
  const errors = matchingErrors(m, values)
  const label = m.settings_save()
  const deg = m.criteria_unit_degrees()
  const pct = m.settings_unit_percent()
  const framing = (patch: Partial<Matching["framing"]>, affected: readonly Field[]) => set({ framing: { ...values.framing, ...patch } }, affected)
  const flats = (patch: Partial<Matching["flats"]>, affected: readonly Field[]) => set({ flats: { ...values.flats, ...patch } }, affected)
  const [low, high] = values.framing.panelOverlapPercent
  return (
    <FormDialog
      blockers={fieldBlockers(errors)}
      open={open}
      onOpenChange={onOpenChange}
      title={m.settings_label_matching()}
      size="lg"
      confirm={{
        id: "save-matching",
        label,
        kind: "primary",
        run: () => refusing(
          settingsWrite(client, () => library.workflowSettingsSave({ ...record.settings, ...values }, record.revision)),
          MATCHING_PATHS,
        ),
      }}
    >
      <NumberField label={m.equipment_matching_centre()} unit={m.settings_unit_arcmin()} min={0} step={1} value={values.framing.maxCentreOffsetArcmin} onChange={(maxCentreOffsetArcmin) => framing({ maxCentreOffsetArcmin }, ["centre"])} field="centre" error={shown(errors, "centre")} />
      <NumberField label={m.equipment_matching_rotation()} unit={deg} min={0} max={180} step={1} value={values.framing.maxRotationDeg} onChange={(maxRotationDeg) => framing({ maxRotationDeg }, ["rotation"])} field="rotation" error={shown(errors, "rotation")} />
      <NumberField label={m.equipment_matching_overlap()} unit={pct} min={0} max={100} step={1} value={values.framing.minOverlapPercent} onChange={(minOverlapPercent) => framing({ minOverlapPercent }, ["overlap"])} field="overlap" error={shown(errors, "overlap")} />
      <NumberField label={m.equipment_matching_panel_min()} unit={pct} min={0} max={100} step={1} value={low} onChange={(next) => framing({ panelOverlapPercent: [next, high] }, ["panels"])} field="panels" error={shown(errors, "panels")} />
      <NumberField label={m.equipment_matching_panel_max()} unit={pct} min={0} max={100} step={1} value={high} onChange={(next) => framing({ panelOverlapPercent: [low, next] }, ["panels"])} />
      <NumberField label={m.equipment_matching_flat_fine()} unit={deg} min={0} step={0.5} value={values.flats.fineWithinDeg} onChange={(fineWithinDeg) => flats({ fineWithinDeg }, ["flatFine"])} field="flatFine" error={shown(errors, "flatFine")} />
      <NumberField label={m.equipment_matching_flat_warn()} unit={deg} min={0} step={0.5} value={values.flats.offeredWithinDeg} onChange={(offeredWithinDeg) => flats({ offeredWithinDeg }, ["flatOffered"])} field="flatOffered" error={shown(errors, "flatOffered")} />
      <NumberField
        label={m.equipment_matching_window_nights()}
        tip={m.equipment_matching_window_nights_tip()}
        unit={m.equipment_unit_nights()}
        min={0}
        step={1}
        value={values.flats.windowNights}
        onChange={(windowNights) => flats({ windowNights: windowNights ?? Number.NaN }, ["windowNights"])}
        field="windowNights" error={shown(errors, "windowNights")}
      />
      <NumberField
        label={m.equipment_matching_window_days()}
        unit={m.calibration_unit_days()}
        min={0}
        step={1}
        value={values.darkBias.windowDays}
        onChange={(windowDays) => set({ darkBias: { ...values.darkBias, windowDays: windowDays ?? Number.NaN } }, ["windowDays"])}
        field="windowDays" error={shown(errors, "windowDays")}
      />
      <NumberField
        label={m.equipment_matching_temp_tolerance()}
        unit={m.settings_unit_celsius()}
        min={0}
        step={0.5}
        value={values.darkBias.temperatureToleranceC ?? null}
        onChange={(temperatureToleranceC) => set({ darkBias: { ...values.darkBias, temperatureToleranceC } }, ["tempTolerance"])}
        field="tempTolerance" error={shown(errors, "tempTolerance")}
      />
      <NumberField
        label={m.equipment_matching_drift_warning()}
        unit={m.settings_unit_celsius()}
        min={0}
        step={0.5}
        value={values.darkBias.driftWarningC ?? null}
        onChange={(driftWarningC) => set({ darkBias: { ...values.darkBias, driftWarningC } }, ["driftWarning"])}
        field="driftWarning" error={shown(errors, "driftWarning")}
      />
      <SwitchField label={m.plate_solve_auto()} checked={values.plateSolve.auto} onChange={(auto) => set({ plateSolve: { auto } })} />
      <SwitchField label={m.settings_keep_raws()} tip={m.settings_keep_raws_tip()} checked={values.calibration.keepRawFrames} onChange={(keepRawFrames) => set({ calibration: { ...values.calibration, keepRawFrames } })} />
      <NumberField
        label={m.settings_old_master_after()}
        unit={m.calibration_unit_days()}
        min={1}
        step={1}
        value={values.calibration.oldMasterAfterDays}
        onChange={(oldMasterAfterDays) => set({ calibration: { ...values.calibration, oldMasterAfterDays: oldMasterAfterDays ?? Number.NaN } }, ["oldAfter"])}
        field="oldAfter" error={shown(errors, "oldAfter")}
      />
    </FormDialog>
  )
}

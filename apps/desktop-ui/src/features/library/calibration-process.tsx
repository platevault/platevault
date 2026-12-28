/**
 * Calibration › Raw sets as Process rows (J36 S1-S7, J19 S7a; CAL-FR-26;
 * astro_plan-jjgp9). A row's state is read from the steps the library holds
 * (the same rule as `CalibrationProcess::status`), so a relaunch shows a
 * Stacking row as it was. Stack hands the raws to the chosen tool, Detect now,
 * Cancel and Retry act on the process by id; every write is the library's own
 * command, and nothing here predicts its result. A tool whose executable is
 * not ready is refused before any write, naming Settings › Applications.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { useState } from "react"
import { type ActionResult, type CalibrationProcess, library, type NativePathWire, type ProcessReason, type ProcessStep, type StepState } from "@/api/ipc"
import { libraryQuery } from "@/api/query"
import { useLocateApplication } from "@/app/add-prerequisite"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import type { Action, Blocker } from "@/components/app/contracts"
import { PathText } from "@/components/app/data"
import { Field, SelectField } from "@/components/app/fields"
import { FormDialog } from "@/components/app/form-dialog"
import { failureMessage } from "@/components/app/run-result"
import type { Messages } from "@/lib/i18n"
import { pathText } from "@/lib/path-text"
import { homeWrite } from "./queries"

const STEPS: readonly ProcessStep[] = ["stack", "detect", "import", "register", "raws"]

export type ProcessState = "to_stack" | "stacking" | "importing" | "failed" | "done"

/** The first step that is neither Done nor Skipped, or null once finished. */
const currentStep = (p: CalibrationProcess): ProcessStep | null => STEPS.find((s) => p.steps[s].state !== "done" && p.steps[s].state !== "skipped") ?? null
const failedStep = (p: CalibrationProcess): ProcessStep | null => STEPS.find((s) => p.steps[s].state === "failed") ?? null

/** Mirrors `CalibrationProcess::status` in the model crate. */
export function processState(p: CalibrationProcess): ProcessState {
  if (failedStep(p)) return "failed"
  switch (currentStep(p)) {
    case null:
      return "done"
    case "stack":
      return "to_stack"
    case "detect":
      return "stacking"
    default:
      return "importing"
  }
}

const stepName = (m: Messages, step: ProcessStep) => ({ stack: m.calibration_step_stack, detect: m.calibration_step_detect, import: m.calibration_step_import, register: m.calibration_step_register, raws: m.calibration_step_raws })[step]()
const stateWord = (m: Messages, state: StepState) => ({ todo: m.calibration_step_todo, running: m.status_running, done: m.status_done, failed: m.status_failed, skipped: m.status_skipped })[state]()

function reasonText(m: Messages, reason: ProcessReason | null): string | null {
  switch (reason) {
    case "canceled":
      return m.status_canceled()
    case "tool_output_not_found":
      return m.store_cal_tool_output_not_found()
    case "name_taken":
      return m.import_name_taken()
    case "import_failed":
      return m.calibration_reason_import_failed()
    case "register_failed":
      return m.calibration_reason_register_failed()
    case null:
      return null
  }
}

/** The row's state in words; a failed row names its step and why, "Import failed · Name taken". */
export function processStatusText(m: Messages, p: CalibrationProcess): string {
  switch (processState(p)) {
    case "to_stack":
      return m.status_to_stack()
    case "stacking":
      return m.calibration_status_stacking()
    case "importing":
      return m.status_importing()
    case "done":
      return m.status_done()
    case "failed": {
      const step = failedStep(p)!
      const head = m.session_step_failed({ step: stepName(m, step) })
      const reason = reasonText(m, p.steps[step].reason)
      return reason ? m.settings_joined({ first: head, second: reason }) : head
    }
  }
}

/** Stack → Detect → Import → Register → Raws, each with its state. */
export const processStepsText = (m: Messages, p: CalibrationProcess): string => STEPS.map((s) => `${stepName(m, s)} ${stateWord(m, p.steps[s].state)}`).join(" · ")

/** The write each state offers. Stack and Stack again open the dialog; the rest run at once. */
export function processActions(m: Messages, p: CalibrationProcess, write: (call: () => Promise<ActionResult<unknown>>) => Promise<ActionResult<unknown>>, openStack: () => void): { primary: Action | null; more: Action[] } {
  const state = processState(p)
  const stack: Action = { id: `stack-${p.id}`, label: state === "failed" ? m.calibration_stack_again() : m.verb_stack(), opensDialog: true, run: openStack }
  const detect: Action = { id: `detect-${p.id}`, label: m.calibration_detect_now(), run: () => write(() => library.calibrationDetectNow(p.id)) }
  const cancel: Action = { id: `cancel-${p.id}`, label: m.verb_cancel(), run: () => write(() => library.calibrationCancelStack(p.id)) }
  const retry: Action = { id: `retry-${p.id}`, label: m.verb_retry(), run: () => write(() => library.calibrationRetry(p.id)) }
  switch (state) {
    case "to_stack":
      return { primary: stack, more: [] }
    case "stacking":
      return { primary: detect, more: [cancel] }
    case "failed":
      return { primary: retry, more: [stack] }
    default:
      return { primary: null, more: [] }
  }
}

/** Stack: the Tool picker and the output folder, then the library's `calibration_stack`. */
export function StackDialog({ process, kind, onClose }: { process: CalibrationProcess; kind: string; onClose: () => void }) {
  const m = useMessages()
  const client = useQueryClient()
  const profiles = useQuery(libraryQuery("prepareProfiles"))
  const [profileId, setProfileId] = useState("")
  const [folder, setFolder] = useState<NativePathWire | null>(null)
  const [pickFailed, setPickFailed] = useState<string | null>(null)
  const check = useQuery({ ...libraryQuery("prepareProfileCheck", profileId), enabled: profileId !== "" })
  const tool = profiles.data?.find((p) => p.id === profileId)
  const Locate = useLocateApplication()
  const blockers: Blocker[] = []
  // The tool and the folder are fields (FR-046); a tool that is still loading or not set up has no field to fix it in, so it stays standing.
  if (profileId === "") blockers.push({ field: "tool", label: m.calibration_stack_no_tool() })
  else if (check.isPending) blockers.push({ label: m.common_loading() })
  else if (check.data?.executable !== "ready") blockers.push({ label: m.domain_stack_not_set_up({ name: tool?.name ?? "" }), ...(Locate ? {} : { link: { to: "/settings/applications" } }) })
  if (!folder) blockers.push({ field: "folder", label: m.calibration_stack_no_folder() })
  const choose: Action = {
    id: "stack-choose-folder",
    label: m.import_choose_folder_title(),
    opensDialog: true,
    run: async () => {
      const picked = await library.libraryPickFolder()
      if (!picked.ok) return setPickFailed(failureMessage(m, picked.failure))
      setPickFailed(null)
      // A cancelled chooser returns null and keeps the earlier choice.
      if (picked.data) setFolder(picked.data)
    },
  }
  const confirm: Action = {
    id: "stack-confirm",
    label: m.verb_stack(),
    kind: "primary",
    run: () => homeWrite(client, () => library.calibrationStack(process.id, profileId, folder!)),
  }
  return (
    <FormDialog open onOpenChange={(next) => !next && onClose()} title={m.calibration_stack_title({ kind })} size="md" confirm={confirm} blockers={blockers}>
      <SelectField label={m.calibration_tool()} value={profileId} options={[{ value: "", label: m.calibration_stack_no_tool() }, ...(profiles.data ?? []).map((p) => ({ value: p.id, label: p.name }))]} onChange={setProfileId} field="tool" />
      <Field label={m.run_layout_output_folder()} field="folder">
        {(control) => (
          <>
            {/* Focusable by script only, so a blocker on this field can move focus here. */}
            <span id={control.id} tabIndex={-1} aria-invalid={control["aria-invalid"]} aria-describedby={control["aria-describedby"]}>
              {folder ? <PathText path={pathText(folder)} /> : null}
            </span>
            <ActionButton action={choose} size="default" />
          </>
        )}
      </Field>
      {profileId !== "" && tool && check.data && check.data.executable !== "ready" && Locate ? <Locate profileId={profileId} name={tool.name} onSaved={() => void check.refetch()} /> : null}
      {pickFailed ? <p role="alert">{pickFailed}</p> : null}
    </FormDialog>
  )
}

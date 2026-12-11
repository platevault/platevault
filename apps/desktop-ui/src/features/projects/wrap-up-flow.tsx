/**
 * Wrap up as one guided dialog (owner 2026-12-10, astro_plan-96voe, D-W180;
 * 063 FR-022/FR-024, 065 PRJ-FR-14): Clean up, then Move to Trash, then
 * Finish, with one Proceed per step. The Project menu opens it with its one
 * Wrap up… item.
 *
 * - The step on screen is the library's current step: the first one not yet
 *   recorded (`WrapUpStatus.current`), so reopening the dialog resumes there.
 *   The strip at the top shows each recorded step done or skipped.
 * - Proceed runs the step's own action and keeps the dialog open on the next
 *   step; proceeding with nothing ticked records the step Skipped.
 * - Back reopens the step before (`project_reopen_wrap_up_step`): the library
 *   forgets it and every later record, and it becomes current again.
 * - Finish: Archive (the library's Default destination picked) reads
 *   "Archive and close"; Close without archive reads "Close project" and
 *   sends `archive: null`, leaving every file where it is.
 *
 * The steps' settings and their library calls are wrap-up.tsx's; this file
 * only orders them.
 */
import { useQueryClient } from "@tanstack/react-query"
import { Fragment, type ReactNode, useRef, useState } from "react"
import { library, type WrapUpStatus, type WrapUpStep } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import type { Action, Blocker, FlowStep, StepFlow } from "@/components/app/contracts"
import { KeyValueList } from "@/components/app/data"
import { SegmentedField } from "@/components/app/fields"
import { type DialogCommitOptions, FormDialog } from "@/components/app/form-dialog"
import type { Messages } from "@/lib/i18n"
import { type ProjectHeader, projectWrite } from "./queries"

export const WRAP_UP_FLOW: readonly WrapUpStep[] = ["clean_up", "trash", "archive"]

/** One step's settings and the library action its Proceed runs. */
export interface WrapUpFlowStep {
  confirm: Action
  fields: ReactNode
  /** What the step did once it ran this session (Clean up's per-entry outcomes); later steps show it too. */
  result?: ReactNode
}

/** How the Finish step ends the Project. */
export type FinishChoice = "archive" | "close"

export interface WrapUpFlowProps extends Pick<DialogCommitOptions, "focusAfterCancel" | "focusAfterConfirm"> {
  header: ProjectHeader
  status: WrapUpStatus
  open: boolean
  onOpenChange: (open: boolean) => void
  /** Why no step can run now (a pending change, a running operation), with where it is resolved; null when they can. */
  gate: { reason: string; blockers: Blocker[] } | null
  steps: Record<WrapUpStep, WrapUpFlowStep>
  /** Finish's choice, owned by the host so the Archive settings read only while Archive is picked. */
  finish: FinishChoice
  onFinishChange: (choice: FinishChoice) => void
}

/** The step the dialog shows: the first one the library has not recorded. */
export function wrapUpFlowStep(status: WrapUpStatus): WrapUpStep {
  return status.current ?? WRAP_UP_FLOW.find((step) => !status.records.some((r) => r.step === step)) ?? "archive"
}

export function wrapUpFlowLabel(m: Messages, step: WrapUpStep): string {
  return step === "clean_up" ? m.wrapup_clean_up() : step === "trash" ? m.common_move_to_trash() : m.projects_wrap_up_finish()
}

export function WrapUpFlowDialog({ header, status, open, onOpenChange, gate, steps, finish, onFinishChange, ...focus }: WrapUpFlowProps) {
  const m = useMessages()
  const client = useQueryClient()
  const current = wrapUpFlowStep(status)
  const index = WRAP_UP_FLOW.indexOf(current)
  const last = index === WRAP_UP_FLOW.length - 1
  const step = steps[current]
  // What the earlier steps did this session stays in view on the later ones (J27 S8).
  const earlier = WRAP_UP_FLOW.slice(0, index).map((id) => <Fragment key={id}>{steps[id].result}</Fragment>)
  // Back runs as the flow's Skip, which closes the dialog only on the last step (Finish); there the dialog stays open for the step before.
  const backing = useRef(false)

  const proceed: Action = last
    ? finish === "close"
      ? {
          id: "close",
          label: m.stepflow_close_project(),
          run: () => projectWrite(client, () => library.projectClose({ projectId: header.id, desiredRevision: status.desiredRevision, archive: null })),
        }
      : { ...step.confirm, label: m.projects_wrap_up_archive_and_close() }
    : { ...step.confirm, label: m.stepflow_proceed() }
  const before = index > 0 ? WRAP_UP_FLOW[index - 1] : undefined
  const back: Action | undefined = before
    ? {
        id: "wrap-up-back",
        label: m.projects_wrap_up_back(),
        run: () => {
          // Only Finish's Skip asks the dialog to close; a flag set on an earlier step would swallow the next Cancel.
          backing.current = last
          return projectWrite(client, () => library.projectReopenWrapUpStep(header.id, before)).then((result) => {
            // A refusal keeps the dialog open itself, so nothing is left to hold.
            if (!result.ok) backing.current = false
            return result
          })
        },
      }
    : undefined
  const flowSteps: FlowStep[] = WRAP_UP_FLOW.map((id, at) => {
    const record = status.records.find((r) => r.step === id)
    const state: FlowStep["state"] = record ? (record.outcome === "skipped" ? "skipped" : "finished") : id === current ? "current" : "todo"
    // Back is the flow's Skip, shown only on an optional step: every step but the first.
    return { id, label: wrapUpFlowLabel(m, id), state, optional: at > 0, gate: id === current ? gate : null }
  })
  const flow: StepFlow = {
    steps: flowSteps,
    current,
    ordered: true,
    proceed,
    next: null,
    skip: back,
    // A recorded step shown from the strip offers Reopen step, which reopens it as Back does.
    reopen: (stepId) => ({
      id: `wrap-up-reopen-${stepId}`,
      label: m.stepflow_reopen_step(),
      run: () => projectWrite(client, () => library.projectReopenWrapUpStep(header.id, stepId as WrapUpStep)),
    }),
  }

  return (
    <FormDialog
      title={m.wrapup_action()}
      size="lg"
      open={open}
      onOpenChange={(next) => {
        if (!next && backing.current) {
          backing.current = false
          return
        }
        onOpenChange(next)
      }}
      steps={flow}
      {...focus}
    >
      {({ step: viewing, editable }) =>
        viewing !== current ? (
          <>
            <RecordedStep m={m} status={status} step={viewing as WrapUpStep} />
            {steps[viewing as WrapUpStep]?.result}
          </>
        ) : last ? (
          <>
            <PriorSteps m={m} status={status} />
            {earlier}
            <SegmentedField
              label={m.projects_wrap_up_finish()}
              value={finish}
              disabled={!editable}
              options={[
                { value: "archive", label: m.wrapup_archive_title() },
                { value: "close", label: m.projects_wrap_up_close_without_archive() },
              ]}
              onChange={onFinishChange}
            />
            {finish === "close" ? null : step.fields}
          </>
        ) : (
          <>
            {earlier}
            {step.fields}
          </>
        )
      }
    </FormDialog>
  )
}

/** An earlier step shown from the strip: its record, with Reopen step in the footer. Its settings load only once it is current again. */
function RecordedStep({ m, status, step }: { m: Messages; status: WrapUpStatus; step: WrapUpStep }) {
  const label = wrapUpFlowLabel(m, step)
  const skipped = status.records.find((r) => r.step === step)?.outcome === "skipped"
  return (
    <p data-recorded-step={step}>
      {skipped ? m.projects_wrap_up_step_skipped({ step: label }) : m.projects_wrap_up_step_done({ step: label })}
    </p>
  )
}

/** Finish lists how each earlier step ended, as recorded (J28 S5). */
function PriorSteps({ m, status }: { m: Messages; status: WrapUpStatus }) {
  const items = WRAP_UP_FLOW.slice(0, -1).map((step) => {
    const outcome = status.records.find((r) => r.step === step)?.outcome
    return { label: wrapUpFlowLabel(m, step), value: outcome === "skipped" ? m.status_skipped() : outcome === "finished" ? m.status_done() : "–" }
  })
  return <KeyValueList items={items} />
}

/** Finish's choice, reset to Archive each time the dialog opens. */
export function useFinishChoice(open: boolean): [FinishChoice, (choice: FinishChoice) => void] {
  const [choice, setChoice] = useState<FinishChoice>("archive")
  const [wasOpen, setWasOpen] = useState(open)
  if (open !== wasOpen) {
    setWasOpen(open)
    if (open) setChoice("archive")
  }
  return [choice, setChoice]
}

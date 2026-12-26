/**
 * S13 Import (STO-IMP-FR-01 to STO-IMP-FR-10) as a FormDialog `steps` over
 * the page the user was on (J42 S6; import-sheet.tsx opens it): Source →
 * Review → Import, in order.
 *
 * - Source: a removable device, a saved source or a chosen folder
 *   (import-source.tsx); `location` starts from a Captures location's
 *   folder (Home's Import). Proceed previews it (`import_preview`, which
 *   writes nothing) and shows Review on the new import.
 * - Review: the preview at its revision (import-review.tsx). Proceed is
 *   Import N frames, confirmed with Copy or Move (`import_start` at the
 *   revision shown).
 * - Import: progress and outcomes from `import_status` (import-run.tsx).
 *
 * Where the import stands comes from its durable status, never from local
 * state: the current step is Review while it is previewed, Import once it
 * started, so reopening the dialog, a restart, or Home's Retry all land
 * where the import is. A `conflict` (the preview changed since it was
 * shown) refuses the start beside the footer; the import reads again and
 * the chosen mode stays.
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { Import } from "lucide-react"
import { useState } from "react"
import { failureOf, type ImportMode, type ImportOperation_Serialize, library } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import type { Action, FlowStep, StepFlow } from "@/components/app/contracts"
import { ActionError, DetailSkeleton, EmptyState } from "@/components/app/feedback"
import { FormDialog } from "@/components/app/form-dialog"
import type { Messages } from "@/lib/i18n"
import { readFailureText } from "@/components/app/run-result"
import { importQuery, importWrite, locationsQuery, sourcesQuery } from "./queries"
import { ReviewStep, startAction } from "./import-review"
import { HashingLine, useImportHashing } from "./import-hashing"
import { RunStep } from "./import-run"
import { type ChosenSource, folderSource, SourceStep, sourceOffline } from "./import-source"

const STEPS = ["source", "review", "run"] as const
type ImportStep = (typeof STEPS)[number]

function stepLabel(m: Messages, step: ImportStep): string {
  return step === "source" ? m.import_step_source() : step === "review" ? m.import_preview() : m.import_flow_title()
}

export interface ImportDialogProps {
  open: boolean
  /** The import the dialog shows; null starts a new one at Source. */
  importId: string | null
  /** A Captures location whose folder Source starts from. */
  location?: string
  /** The step a link asked for. It opens first when the import takes no more input (a started or settled import). */
  step?: string
  onClose: () => void
  /** A preview made a new import: the host records it, so reopening lands on it. */
  onImport: (importId: string) => void
}

/** The choices the user made for one import: a new import starts them afresh. */
type Choices = { for: string | null; picked: ChosenSource | null; mode: ImportMode | null }

export function ImportDialog({ open, importId, location, step: asked, onClose, onImport }: ImportDialogProps) {
  const m = useMessages()
  const client = useQueryClient()
  // While it runs, the import's durable status is re-read; it settles from that read alone.
  const read = useQuery({ ...importQuery(importId ?? ""), enabled: open && importId !== null, refetchInterval: (query) => (query.state.data?.state === "running" ? 1000 : false) })
  const op: ImportOperation_Serialize | null = importId === null ? null : (read.data ?? null)
  const loading = importId !== null && op === null
  const locations = useQuery({ ...locationsQuery(), enabled: open && location !== undefined && importId === null })
  // Whether a picked saved source is mounted is read live: a card pulled after the pick blocks Preview, plugged back in unblocks it.
  const sources = useQuery({ ...sourcesQuery(), enabled: open && importId === null })
  const [choices, setChoices] = useState<Choices>({ for: importId, picked: null, mode: null })
  if (choices.for !== importId) setChoices({ for: importId, picked: null, mode: null })
  const mode = choices.mode ?? op?.mode ?? "copy"
  const fromLocation = locations.data?.find((s) => s.location.id === location)?.location
  const chosen = choices.picked ?? (fromLocation ? { ...folderSource(fromLocation.path), label: fromLocation.name } : null)
  const retry = () => void read.refetch()
  const { hashing, track } = useImportHashing()

  // An import id is at least previewed; the strip reads Review until its status arrives.
  const current: ImportStep = loading ? "review" : op === null ? "source" : op.state === "previewed" ? "review" : "run"

  const previewLabel = m.stepflow_proceed()
  const preview: Action = {
    id: "preview",
    label: previewLabel,
    unavailable: !chosen
      ? { action: m.actions_blocked({ action: previewLabel }), reason: m.import_choose_source(), blockers: [] }
      : sourceOffline(chosen.spec, sources.data)
        ? { action: m.actions_blocked({ action: previewLabel }), reason: m.import_source_offline(), blockers: [] }
        : undefined,
    run: async () => {
      if (!chosen) return
      const result = await track(null, () => library.importPreview(chosen.spec), (answer) => (answer.ok ? answer.data.id : null))
      if (result.ok) {
        // Review reads the new import through import_status like any other; the preview's answer fills it at once.
        client.setQueryData(importQuery(result.data.id).queryKey, result.data)
        onImport(result.data.id)
      }
      return result
    },
  }
  const start = op ? startAction(m, op, mode, () => importWrite(client, op.id, () => library.importStart(op.id, op.revision, mode))) : null
  const state = (step: ImportStep): FlowStep["state"] => {
    if (op?.state === "settled") return "finished"
    const at = STEPS.indexOf(step)
    const now = STEPS.indexOf(current)
    return at < now ? "finished" : at === now ? "current" : "todo"
  }
  // A started import takes no more input (every step is read-only), so an earlier step a link asked for opens first.
  const opensAt = current === "run" && STEPS.includes(asked as ImportStep) ? (asked as ImportStep) : current
  const flow: StepFlow = {
    steps: STEPS.map((step) => ({ id: step, label: stepLabel(m, step), state: state(step) })),
    current: opensAt,
    ordered: true,
    proceed: loading ? null : current === "source" ? preview : current === "review" ? start : null,
    next: null,
  }
  const failure = failureOf(read.error)
  const body = (viewing: string) => {
    // The body gives way only while there is no import to show; a failed re-read keeps the flow and its draft on screen.
    if (loading) {
      if (failure?.source === "library" && failure.error.code === "not_found") return <EmptyState icon={Import} title={m.import_missing()} action={null} />
      if (read.error) return <EmptyState icon={Import} title={readFailureText(m, read.error)} action={<ActionButton action={{ id: "retry", label: m.verb_retry(), run: retry }} />} />
      return <DetailSkeleton label={m.common_loading()} />
    }
    const refreshError = read.error ? <ActionError message={readFailureText(m, read.error)} onRetry={retry} /> : null
    const step =
      viewing === "source" ? (
        <SourceStep chosen={chosen} onChoose={(picked) => setChoices({ ...choices, picked })} editable={current === "source"} />
      ) : viewing === "review" && op ? (
        <ReviewStep op={op} mode={mode} onMode={(next) => setChoices({ ...choices, mode: next })} editable={current === "review"} track={(call) => track(op.id, call)} />
      ) : op ? (
        <RunStep op={op} />
      ) : null
    return (
      <>
        {refreshError}
        {viewing === "run" ? null : <HashingLine hashing={hashing} importId={op?.id ?? null} sourceOffline={op !== null && op.sourceAvailability !== "available"} />}
        {step}
      </>
    )
  }
  return (
    <FormDialog open={open} onOpenChange={(next) => !next && onClose()} title={m.import_flow_title()} size="lg" steps={flow}>
      {({ step }) => body(step)}
    </FormDialog>
  )
}

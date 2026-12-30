/**
 * Import's run step (STO-IMP-FR-04, STO-IMP-FR-06): the import's progress,
 * per-item outcomes and exact summary, always as `import_status` reads
 * them. The reply to Import or Retry is never taken as the outcome: the
 * import runs in the background, so this step re-reads its durable status
 * while it runs, and after a restart it reads the same status again and
 * shows where the import stands.
 *
 * An interrupted import (its source or a destination went away) keeps its
 * verified items; Retry resumes the recorded work once the source is back.
 */
import { ProgressStatus } from "@/components/app/progress-status"
import { useQueryClient } from "@tanstack/react-query"
import { type ImportAnswerRefusal, type ImportItem, type ImportOperation_Serialize, library } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { ActionBar } from "@/components/app/actions"
import type { Column } from "@/components/app/contracts"
import { KeyValueList } from "@/components/app/data"
import { DataTable } from "@/components/app/data-table"
import { Notice } from "@/components/app/feedback"
import { useFollowLink } from "@/components/app/links"
import { Section } from "@/components/app/page"
import { libraryCodeMessage } from "@/components/app/run-result"
import { StatusBadge } from "@/components/app/status"
import { TipText } from "@/components/app/tips"
import { formatCount } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { importWrite } from "./queries"
import { readReviewQueue } from "./review-queue"
import { phaseText, reasonText } from "./words"
import { nameText, pathText } from "@/lib/path-text"

/** The phases an approved item passes through once Import starts. */
const APPROVED: ReadonlySet<ImportItem["phase"]> = new Set(["pending", "landed", "copied", "moved", "source_kept", "failed", "uncertain"])

function itemStatus(phase: ImportItem["phase"]): "pending" | "running" | "done" | "failed" | "uncertain" {
  switch (phase) {
    case "pending":
      return "pending"
    case "landed":
      return "running"
    case "failed":
      return "failed"
    case "uncertain":
      return "uncertain"
    default:
      return "done"
  }
}

/** A review answer the catalog refused to write on one session, with the first file it is about. */
interface RefusedAnswer {
  id: string
  file: string
  refusal: ImportAnswerRefusal
}

/** Each refused answer once per session it was refused on (LIB-FR-24, ruling 3 of #2407 r12). */
function refusedAnswers(op: ImportOperation_Serialize): RefusedAnswer[] {
  const rows = new Map<string, RefusedAnswer>()
  for (const item of op.items)
    for (const refusal of item.answerRefusals) {
      const id = `${String(refusal.answerSeq)}:${refusal.sessionId}`
      if (!rows.has(id)) rows.set(id, { id, file: nameText(item.relativePath), refusal })
    }
  return [...rows.values()]
}

function refusalText(m: Messages, refusal: ImportAnswerRefusal): string {
  return libraryCodeMessage(m, refusal.code) ?? m.action_failure_unknown()
}

function answerText(m: Messages, refusal: ImportAnswerRefusal): string {
  switch (refusal.kind) {
    case "dark":
      return m.calibration_kind_dark()
    case "flat":
      return m.calibration_kind_flat()
    case "bias":
      return m.calibration_kind_bias()
    case null:
      return m.import_answer_repin()
  }
}

export function RunStep({ op }: { op: ImportOperation_Serialize }) {
  const m = useMessages()
  const client = useQueryClient()
  const follow = useFollowLink()
  const s = op.summary
  const items = op.items.filter((i) => APPROVED.has(i.phase))
  const columns: Column<ImportItem>[] = [
    { id: "file", header: m.session_column_file(), rowHeader: true, truncate: true, sortValue: (i) => pathText(i.relativePath), cell: (i) => nameText(i.relativePath) },
    { id: "state", header: m.import_column_state(), sortValue: (i) => i.phase, cell: (i) => <StatusBadge kind="item" value={itemStatus(i.phase)} label={phaseText(m, i.phase)} /> },
    { id: "reason", header: m.import_column_reason(), truncate: true, sortValue: (i) => i.reason?.code ?? null, cell: (i) => (i.reason ? reasonText(m, i.reason.code) : "") },
  ]
  const state = op.state === "running" ? "running" : op.state === "interrupted" ? "interrupted" : s.failed + s.failedVerification + s.uncertain > 0 ? "partial" : "succeeded"
  const refused = refusedAnswers(op)
  const refusedColumns: Column<RefusedAnswer>[] = [
    { id: "file", header: m.session_column_file(), rowHeader: true, truncate: true, sortValue: (r) => r.file, cell: (r) => r.file },
    { id: "answer", header: m.import_column_answer(), sortValue: (r) => r.refusal.kind, cell: (r) => answerText(m, r.refusal) },
    { id: "reason", header: m.import_column_reason(), sortValue: (r) => r.refusal.code, cell: (r) => <TipText text={refusalText(m, r.refusal)} tip={r.refusal.reason} /> },
  ]
  return (
    <>
      {op.state === "interrupted" ? (
        <Notice
          tone="offline"
          title={m.import_interrupted()}
          actions={<ActionBar actions={[{ id: "retry", label: m.verb_retry(), unavailable: op.sourceAvailability === "available" ? undefined : { action: m.actions_blocked({ action: m.verb_retry() }), reason: m.import_source_offline(), blockers: [] }, run: () => importWrite(client, op.id, () => library.importRetry(op.id)) }, { id: "abandon", label: m.verb_abandon(), kind: "destructive", confirm: { title: m.import_abandon_title(), confirm: { label: m.verb_abandon(), kind: "destructive" } }, run: () => importWrite(client, op.id, () => library.importAbandon(op.id)) }]} />}
        />
      ) : null}
      <Section title={m.import_flow_title()} actions={op.state === "settled" ? <ActionBar actions={[{ id: "show-sessions", label: m.import_show_in_sessions(), run: () => follow({ to: "/sessions" }) },
          // Import ends by opening the first session in the Needs review queue; an empty queue opens the list (PIX-FR-18).
          {
            id: "review-first",
            label: m.import_review_first(),
            run: async () => {
              const [first] = await readReviewQueue(client)
              return follow(first ? { to: "/sessions/$sessionId", params: { sessionId: first }, search: { step: "review" } } : { to: "/sessions" })
            },
          }]} /> : undefined}>
        {op.state === "running" ? <ProgressStatus className="mb-3" label={m.status_importing()} done={s.imported + s.failed + s.uncertain} total={s.imported + s.failed + s.uncertain + s.pending} unit={m.op_unit_files()} /> : null}
        <KeyValueList
          columns={2}
          items={[
            { label: m.home_column_status(), value: <StatusBadge kind="operation" value={state} /> },
            { label: m.import_imported(), value: formatCount(s.imported) },
            { label: m.import_duplicates(), value: formatCount(s.duplicates) },
            { label: m.import_type_unclassified(), value: formatCount(s.unclassified) },
            { label: m.import_phase_settling(), value: formatCount(s.settling) },
            { label: m.import_held(), value: formatCount(s.blocked) },
            { label: m.status_pending(), value: formatCount(s.pending) },
            { label: m.status_failed(), value: formatCount(s.failed) },
            { label: m.import_failed_verification(), value: formatCount(s.failedVerification) },
            ...(op.mode === "move" ? [{ label: m.import_sources_trashed(), value: formatCount(s.sourcesTrashed) }, { label: m.import_sources_kept(), value: formatCount(s.sourcesKept) }] : []),
            ...(s.uncertain > 0 ? [{ label: m.status_uncertain(), value: formatCount(s.uncertain) }] : []),
          ]}
        />
      </Section>
      <Section title={m.import_column_files()}>
        <DataTable label={m.import_column_files()} rows={items} columns={columns} getRowId={(i) => String(i.seq)} scroll="frame" empty={m.import_nothing_to_import()} />
      </Section>
      {refused.length > 0 ? (
        <Section title={m.import_refused_answers()}>
          <DataTable
            label={m.import_refused_answers()}
            rows={refused}
            columns={refusedColumns}
            getRowId={(r) => r.id}
            rowLabel={(r) => r.file}
            primaryRowAction={(r) => (r.refusal.retry ? { id: "retry-answer", label: m.verb_retry(), run: () => importWrite(client, op.id, () => library.importRetryAnswer(op.id, r.refusal.answerSeq)) } : null)}
          />
        </Section>
      ) : null}
    </>
  )
}

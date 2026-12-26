/**
 * Subject deadlines (PRJ-FR-23): the editor a subject's "Finish by" night or
 * season window and a goal template's deadline rule share, and the lines
 * that say what a deadline is and how many nights are left. A Target visible
 * all year has no season window, so the editor offers none for it.
 */
import { DateField, SegmentedField } from "@/components/app/fields"
import type { DeadlineProgress, DeadlineRule, SubjectDeadline } from "@/api/ipc"
import { formatCount, formatNight } from "@/lib/format"
import type { Messages } from "@/lib/i18n"

export type DeadlineMode = "none" | "finish_by" | "season"

/** What the editor holds: the mode and the dates of each mode, so switching modes loses nothing typed. */
export interface DeadlineDraft {
  mode: DeadlineMode
  night: string
  from: string
  to: string
}

const NO_DEADLINE: DeadlineDraft = { mode: "none", night: "", from: "", to: "" }

export function draftOfDeadline(deadline: SubjectDeadline | DeadlineRule | null): DeadlineDraft {
  if (!deadline) return NO_DEADLINE
  if (deadline.kind === "finish_by") return { ...NO_DEADLINE, mode: "finish_by", night: deadline.night }
  return { ...NO_DEADLINE, mode: "season", ...("from" in deadline ? { from: deadline.from, to: deadline.to } : {}) }
}

/** The deadline a subject write sends; null clears it. */
export function subjectDeadlineOf(draft: DeadlineDraft): SubjectDeadline | null {
  if (draft.mode === "finish_by") return { kind: "finish_by", night: draft.night }
  return draft.mode === "season" ? { kind: "season", from: draft.from, to: draft.to } : null
}

/** The rule a template save sends; its season is read from each Target's visibility when the template is applied. */
export function ruleOfDraft(draft: DeadlineDraft): DeadlineRule | null {
  if (draft.mode === "finish_by") return { kind: "finish_by", night: draft.night }
  return draft.mode === "season" ? { kind: "season" } : null
}

/** Why the draft can't be saved, if it can't. A rule's season carries no dates. */
export function deadlineError(m: Messages, draft: DeadlineDraft, rule: boolean): string | undefined {
  if (draft.mode === "finish_by" && !draft.night) return m.deadline_night_required()
  if (draft.mode !== "season" || rule) return undefined
  if (!draft.from || !draft.to) return m.deadline_night_required()
  return draft.to < draft.from ? m.deadline_season_order() : undefined
}

/** `deadline` in words: "Finish by 30 Nov", "Season 1 Jul - 15 Oct". */
export function deadlineText(m: Messages, deadline: SubjectDeadline | DeadlineRule | null): string {
  if (!deadline) return m.domain_window_none()
  if (deadline.kind === "finish_by") return m.domain_window_finish_by({ night: formatNight(deadline.night, true) })
  return "from" in deadline ? m.domain_window_season({ from: formatNight(deadline.from), to: formatNight(deadline.to, true) }) : m.domain_window_rule_season()
}

/** Where tonight stands in a deadline: "12 nights left", "Opens in 3 nights", or that it is over. */
export function nightsLeftText(m: Messages, progress: Pick<DeadlineProgress, "deadline" | "state" | "nightsLeft" | "opensIn">): string {
  if (progress.state === "open") return m.domain_window_nights_left({ count: progress.nightsLeft, n: formatCount(progress.nightsLeft) })
  if (progress.state === "upcoming") return m.domain_window_opens_in({ count: progress.opensIn, n: formatCount(progress.opensIn) })
  return progress.deadline.kind === "season" ? m.domain_window_season_over() : m.domain_window_finish_by_passed()
}

interface DeadlineFieldsProps {
  m: Messages
  draft: DeadlineDraft
  onChange: (draft: DeadlineDraft) => void
  /** The season window to start from; absent when the Target is visible all year or has none, which leaves the season mode out. */
  season?: { from: string; to: string } | null
  /** A template's rule: its season has no dates of its own, so the mode is on offer and shows no date fields. */
  rule?: boolean
  error?: string
  /** The field's stable identifier (FR-046): a blocker that names it shows on the mode control. */
  field?: string
}

/** None, Finish by or Season, with the dates the chosen mode needs. */
export function DeadlineFields({ m, draft, onChange, season, rule = false, error, field }: DeadlineFieldsProps) {
  const seasonOffered = rule || Boolean(season) || draft.mode === "season"
  const options: { value: DeadlineMode; label: string }[] = [
    { value: "none", label: m.deadline_mode_none() },
    { value: "finish_by", label: m.template_window_finish_by() },
    ...(seasonOffered ? [{ value: "season" as const, label: rule ? m.domain_window_rule_season() : m.deadline_mode_season() }] : []),
  ]
  // Switching to a season starts from the Target's own window, never over dates already typed.
  const pick = (mode: DeadlineMode) => onChange({ ...draft, mode, ...(mode === "season" && season && !draft.from && !draft.to ? season : {}) })
  return (
    <>
      <SegmentedField label={m.deadline_label()} value={draft.mode} options={options} onChange={pick} error={error} field={field} />
      {draft.mode === "finish_by" ? <DateField label={m.deadline_night()} value={draft.night} onChange={(night) => onChange({ ...draft, night })} /> : null}
      {draft.mode === "season" && !rule ? (
        <>
          <DateField label={m.deadline_season_from()} value={draft.from} onChange={(from) => onChange({ ...draft, from })} />
          <DateField label={m.deadline_season_to()} value={draft.to} onChange={(to) => onChange({ ...draft, to })} />
        </>
      ) : null}
    </>
  )
}

/**
 * Pieces the Targets list and a Target page share: the Favourite action,
 * a gated part's unavailable state, a planning value the library could not
 * compute, and one window as the library computed it.
 */
import type { QueryClient } from "@tanstack/react-query"
import { CalendarClock, Star } from "lucide-react"
import { type ActionResult, failureOf, library, type ObservingWindow_Serialize, type PlanRecord, type PlanningUnknownReason, type Recommendation } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import type { Action } from "@/components/app/contracts"
import { UnknownValue } from "@/components/app/feedback"
import { reversible } from "@/components/app/reversible"
import { GradePill } from "@/components/domain/grade-badges"
import { readFailureMessage } from "@/components/app/run-result"
import { siteTimeRange } from "@/components/domain/sky-lines"
import { formatHours } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { invalidateTargetReads, targetsWrite } from "./queries"
import { recommendationGrade, recommendationText, unknownReasonText } from "./targets-model"

/** The library's recommendation as a badge beside the band badges: the same grade Pill. */
export function RecommendationBadge({ recommendation }: { recommendation: Recommendation }) {
  const m = useMessages()
  return <GradePill grade={recommendationGrade(recommendation)}>{recommendationText(m, recommendation)}</GradePill>
}

/** Add to or Remove from favourites (PLAN-TGT-FR-17): every label says Favourite, never Star. Reversible (063 FR-029): runs at once and offers Undo. */
export function favouriteAction(m: Messages, client: QueryClient, targetId: string, favourite: boolean, name: string): Action {
  // `targets_set_favourite` answers whether it changed the ★: a row read before another view made the same change changes nothing, and offers no Undo.
  const set = (value: boolean) => targetsWrite(client, () => library.targetsSetFavourite(targetId, value))
  return reversible(
    { id: favourite ? "favourite-remove" : "favourite-add", label: favourite ? m.targets_favourite_remove() : m.targets_favourite_add(), icon: Star },
    () => set(!favourite),
    {
      message: favourite ? m.store_saved_removed_from_favourites({ name }) : m.store_saved_added_to_my_targets({ name }),
      run: () => set(favourite),
      changed: (changed) => changed,
      reread: () => invalidateTargetReads(client),
    },
  )
}

/** A failed read's message in the reader's language. */
export function readFailure(m: Messages, error: unknown): string {
  const failure = failureOf(error)
  return failure ? readFailureMessage(m, failure) : m.action_failure_unreachable()
}

/**
 * Add to Plan / Remove from Plan (PLAN-AC-09, PLAN-FR-03): one Target in or out of the plan, whatever the night (PLAN-TGT-FR-18),
 * written at the revision `plan` was read at. Unavailable while that read is outstanding or failed.
 */
export function planAction(m: Messages, client: QueryClient, targetId: string, plan: { data?: PlanRecord; error: unknown }, saveFirst?: () => Promise<ActionResult<string>>): Action {
  const record = plan.data
  const planned = record?.targets.includes(targetId) ?? false
  const label = planned ? m.targets_remove_from_plan() : m.targets_add_to_plan()
  const reason = plan.error ? readFailure(m, plan.error) : m.home_reading()
  // Kept across runs of this action: Retry after a failed plan write reuses the saved id and does not save again.
  let savedId: string | null = null
  return {
    id: planned ? "plan-remove" : "plan",
    label,
    icon: CalendarClock,
    run: () =>
      targetsWrite(client, async () => {
        // The plan write needs a saved Target: an unsaved catalogue row is saved first, and its saved id is planned.
        if (saveFirst && !planned && savedId === null) {
          const saved = await saveFirst()
          if (!saved.ok) return saved
          savedId = saved.data
        }
        return library.planningSetPlanned(savedId ?? targetId, !planned, record?.revision ?? 0)
      }),
    unavailable: record ? undefined : { action: m.actions_blocked({ action: label }), reason, blockers: [] },
  }
}

/** A planning value the library left out, with its reason as visible text; `label` replaces the word "Unknown" (a table cell reads "–"). */
export function Unknown({ reason, label }: { reason: PlanningUnknownReason | null; label?: string }) {
  const m = useMessages()
  return <UnknownValue label={label} reason={reason ? unknownReasonText(m, reason) : undefined} />
}

/** "21:40-02:30 CEST · 4h50 · max 62° · Backyard": one window with its site and zone basis. */
export function windowText(m: Messages, w: ObservingWindow_Serialize): string {
  const parts = [siteTimeRange(w.startUtc, w.endUtc, w.timeZone), formatHours(w.durationMinutes * 60)]
  if (w.peakAltitudeDeg !== null) parts.push(m.plan_event_max_alt({ altitude: Math.round(w.peakAltitudeDeg) }))
  parts.push(w.siteName)
  return parts.join(" · ")
}

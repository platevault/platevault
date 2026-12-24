/**
 * A Target's notifications and calendar export (PLAN-FR-03/04/06/07), both
 * explicit, reviewed opt-ins over the library's own reads.
 *
 * - Enable notifications…: a lead time (minutes, hours or days, over 30
 *   minutes and at most 7 days), starting from the stored default
 *   (`planning_reminder_lead_time`, 12 hours until changed), then the
 *   library's review of what turning them on means
 *   (`planning_review_reminders`): the default site and its zone, the
 *   criteria, the lead time, the permission, whether reminders arrive
 *   while PlateVault is closed, and the next reminders. Enable sends
 *   exactly the reviewed values and revisions (`planning_enable_reminders`);
 *   the library asks the OS first when the permission is undecided, then
 *   records the subscription enabled or blocked. Reminders always use the
 *   default site, so with none the dialog sends the user to set one.
 * - Notifications: the Target's subscription as the library holds it
 *   (`planning_reminder_status`). Blocked shows why, with Settings (the
 *   platform's notification settings) and Retry, which re-requests with
 *   the values the user confirmed; nothing claims a delivery.
 * - Export calendar…: the library's review of the windows to export (site,
 *   zone, nights, each window in time order and the file name), then the
 *   native save dialog. The export repeats the reviewed digest, so a plan
 *   that moved since is refused as `conflict` and reviewed again. One
 *   Target's windows; the Planned view's header exports every Planned
 *   Target's windows in one file (`planning_review_plan_calendar_export`).
 */
import { useQueries, useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query"
import { BellOff, BellRing, CalendarArrowDown, RotateCw, Settings } from "lucide-react"
import type { ReactNode } from "react"
import { useState } from "react"
import {
  type ExportSelection_Deserialize,
  library,
  type PermissionState,
  type PlanCalendarQuery_Deserialize,
  type PlanCriteria,
  type PlanCriteriaValues,
  type PlannedTarget,
  type PlanMoonAvoidance,
  type ReminderCriteria,
  type ReminderInput,
  type ReminderSubscription,
} from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { ActionBar } from "@/components/app/actions"
import type { Action } from "@/components/app/contracts"
import { KeyValueList } from "@/components/app/data"
import { Notice, type PageNotice, toast } from "@/components/app/feedback"
import { NumberField, SelectField } from "@/components/app/fields"
import { FormDialog, useDialogForm } from "@/components/app/form-dialog"
import { curveText, MOON_BANDS } from "@/components/domain/moon-limits"
import { formatDateTime, formatNight, zoneAbbreviation } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { readFailure, windowText } from "./parts"
import { libraryQueryWhen, reminderLeadTimeQuery, reminderStatusQuery, sitesQuery, targetsWrite } from "./queries"
import { nameText } from "@/lib/path-text"

type LeadUnit = "minutes" | "hours" | "days"
const UNIT_MINUTES: Record<LeadUnit, number> = { minutes: 1, hours: 60, days: 1440 }
/**
 * The lead time a reminder accepts (PLAN-FR-06): over 30 minutes and at
 * most 7 days, as `validate_lead_minutes` checks it
 * (`MIN_LEAD_MINUTES`..=`MAX_LEAD_MINUTES` in
 * crates/platevault-model/src/planning.rs).
 */
const LEAD_MIN = 30
const LEAD_MAX = 7 * 1440
/** Presets in minutes, as `LEAD_PRESETS` in settings/reminder-settings.tsx (features cannot import each other); every one is over 30 minutes. */
const LEAD_PRESETS = [60, 180, 360, 720, 1440, 2880]

/** A lead time in minutes as the form edits it: whole days, else whole hours, else minutes. */
function leadAmount(minutes: number): { amount: number; unit: LeadUnit } {
  if (minutes % UNIT_MINUTES.days === 0) return { amount: minutes / UNIT_MINUTES.days, unit: "days" }
  if (minutes % UNIT_MINUTES.hours === 0) return { amount: minutes / UNIT_MINUTES.hours, unit: "hours" }
  return { amount: minutes, unit: "minutes" }
}

/** The lead time in minutes, or null when it is not a whole amount over 30 minutes and at most 7 days. */
function leadMinutes(amount: number | null, unit: LeadUnit): number | null {
  if (amount === null || !Number.isInteger(amount)) return null
  const minutes = amount * UNIT_MINUTES[unit]
  return minutes > LEAD_MIN && minutes <= LEAD_MAX ? minutes : null
}

function leadText(m: Messages, minutes: number): string {
  if (minutes % 1440 === 0) return m.plan_lead_days({ count: minutes / 1440 })
  if (minutes % 60 === 0) return m.plan_lead_hours({ count: minutes / 60 })
  return m.plan_lead_minutes({ count: minutes })
}

/** "18 Sep 2026, 09:40 CEST" in the site's zone. */
function siteDateTime(iso: string, timeZone: string): string {
  return `${formatDateTime(iso, timeZone)} ${zoneAbbreviation(iso, timeZone)}`
}

/** The fields a criteria line shows, whichever shape the criteria have: effective values, a reminder's, or a legacy reminder's flat ones. */
type CriteriaLine = Pick<PlanCriteria, "minAltitudeDeg" | "darkness" | "minDurationMinutes">

/** The line's fields of a reminder's criteria: the reviewed values, or a legacy subscription's own flat ones. */
function reminderLine(c: ReminderCriteria): CriteriaLine {
  return c.kind === "moon_curves" ? c.criteria.values : c.criteria
}

/**
 * The criteria revisions a review merged from, which enabling repeats so a
 * library or Project save since the review is refused as `conflict`. A review
 * always reads `moon_curves`; the legacy shape names revision 0, which no
 * stored library row has, so it is refused the same way.
 */
function reviewedRevisions(c: ReminderCriteria): { libraryRevision: number; overrideRevision: number | null } {
  return c.kind === "moon_curves" ? { libraryRevision: c.criteria.libraryRevision, overrideRevision: c.criteria.overrideRevision } : { libraryRevision: 0, overrideRevision: null }
}

function criteriaText(m: Messages, c: CriteriaLine): string {
  const darkness = { civil: m.criteria_darkness_civil(), nautical: m.criteria_darkness_nautical(), astronomical: m.criteria_darkness_astronomical() }[c.darkness]
  const parts = [darkness, m.tonight_criteria_duration({ minutes: c.minDurationMinutes })]
  if (c.minAltitudeDeg !== null) parts.unshift(m.tonight_criteria_altitude({ altitude: c.minAltitudeDeg }))
  return parts.join(" · ")
}

/** Every band's Moon curve, as the review confirms it. */
function moonCurvesList(m: Messages, moon: PlanMoonAvoidance): ReactNode {
  return (
    <ul>
      {MOON_BANDS.map((band) => (
        <li key={band}>
          {band} · {curveText(m, moon[band])}
        </li>
      ))}
    </ul>
  )
}

function permissionText(m: Messages, permission: PermissionState): string {
  switch (permission.state) {
    case "granted":
      return m.targets_permission_granted()
    case "denied":
      return m.targets_permission_denied()
    case "not_determined":
      return m.targets_permission_ask()
    case "unavailable":
      return m.targets_permission_unavailable()
  }
}

// Enable notifications… ---------------------------------------------------------

export function RemindersDialog({ targetId, projectId, criteria, open, onOpenChange, onManageSites }: { targetId: string; projectId: string | null; criteria: PlanCriteriaValues; open: boolean; onOpenChange: (open: boolean) => void; onManageSites: () => void }) {
  const m = useMessages()
  return <TargetsRemindersDialog targets={[{ targetId, designation: "" }]} title={m.targets_enable_notifications_title()} projectId={projectId} criteria={criteria} open={open} onOpenChange={onOpenChange} onManageSites={onManageSites} />
}

/**
 * The Planned view's Enable notifications…: one lead time for every Planned
 * Target, each reviewed and enabled as a Target's own reminders are.
 */
export function PlanRemindersDialog({ targets, criteria, open, onOpenChange, onManageSites }: { targets: PlannedTarget[]; criteria: PlanCriteriaValues; open: boolean; onOpenChange: (open: boolean) => void; onManageSites: () => void }) {
  const m = useMessages()
  return <TargetsRemindersDialog targets={targets} listed title={m.targets_plan_notifications_title()} projectId={null} criteria={criteria} open={open} onOpenChange={onOpenChange} onManageSites={onManageSites} />
}

function TargetsRemindersDialog({
  targets,
  listed = false,
  title,
  projectId,
  criteria,
  open,
  onOpenChange,
  onManageSites,
}: {
  targets: PlannedTarget[]
  listed?: boolean
  title: string
  projectId: string | null
  criteria: PlanCriteriaValues
  open: boolean
  onOpenChange: (open: boolean) => void
  onManageSites: () => void
}) {
  const m = useMessages()
  const client = useQueryClient()
  const stored = useQuery(reminderLeadTimeQuery())
  // The form starts once the stored default is read, so it opens on the user's lead time rather than a guess.
  const { values, set } = useDialogForm(open && stored.isSuccess, () => (stored.data ? leadAmount(stored.data.leadMinutes) : { amount: null as number | null, unit: "hours" as LeadUnit }))
  const sites = useQuery(sitesQuery())
  const lead = stored.isSuccess ? leadMinutes(values.amount, values.unit) : null
  const noDefaultSite = sites.data ? sites.data.defaultSiteId === null : false
  const ready = lead !== null && open && sites.data && !noDefaultSite
  const reminders: ReminderInput[] = ready ? targets.map((t) => ({ targetId: t.targetId, projectId, criteria, leadMinutes: lead })) : []
  const reviews = useQueries({ queries: reminders.map((reminder) => libraryQueryWhen("planningReviewReminders", [reminder])) })
  const failed = reviews.find((r) => r.isError)
  const all = reviews.map((r) => r.data).filter((d): d is NonNullable<typeof d> => d !== undefined && d.leadMinutes === lead)
  const reviewed = reminders.length > 0 && all.length === reminders.length ? all : null
  const first = reviewed?.[0] ?? null
  const next = reviewed?.flatMap((r) => r.upcoming).sort((a, b) => a.dueAt.localeCompare(b.dueAt))[0] ?? null
  const label = m.targets_enable_notifications()
  const blocked = (reason: string): Action["unavailable"] => ({ action: m.actions_blocked({ action: label }), reason, blockers: [] })
  const unavailable = noDefaultSite
    ? blocked(m.targets_reminders_need_default_site())
    : !stored.isSuccess
      ? blocked(stored.isError ? readFailure(m, stored.error) : m.common_loading())
      : lead === null
        ? undefined // The amount field carries it (FR-046): Enable focuses the amount.
        : !reviewed
          ? blocked(failed ? readFailure(m, failed.error) : m.common_loading())
          : undefined
  return (
    <FormDialog
      open={open}
      onOpenChange={onOpenChange}
      title={title}
      blockers={stored.isSuccess && lead === null ? [{ field: "amount", label: m.plan_reason_lead_out_of_range() }] : []}
      confirm={{
        id: "enable-reminders",
        label,
        kind: "primary",
        unavailable,
        run: () => {
          if (!reviewed) return
          // Each Target's reminders as its own review confirmed them; the first refusal stops the rest.
          return targetsWrite(client, async () => {
            let result: Awaited<ReturnType<typeof library.planningEnableReminders>> | undefined
            for (const [i, r] of reviewed.entries()) {
              const { libraryRevision, overrideRevision } = reviewedRevisions(r.criteria)
              result = await library.planningEnableReminders(reminders[i]!, r.site.id, r.site.revision, r.settingsRevision, libraryRevision, overrideRevision, r.subscriptionRevision)
              if (!result.ok) return result
            }
            return result!
          })
        },
      }}
    >
      {noDefaultSite ? <Notice tone="info" title={m.targets_reminders_need_default_site()} actions={<ActionBar actions={[{ id: "manage-sites", label: m.tonight_add_site(), run: onManageSites }]} />} /> : null}
      <SelectField
        label={m.plan_reminder_lead()}
        value={lead !== null && LEAD_PRESETS.includes(lead) ? String(lead) : "custom"}
        options={[...LEAD_PRESETS.map((p) => ({ value: String(p), label: leadText(m, p) })), { value: "custom", label: m.plan_lead_custom() }]}
        // Custom keeps the typed amount; a preset fills the amount and unit below.
        onChange={(choice) => (choice === "custom" ? undefined : set(leadAmount(Number(choice))))}
      />
      <NumberField
        label={m.plan_lead_amount()}
        min={1}
        step={1}
        value={values.amount}
        onChange={(amount) => set({ amount })}
        field="amount"
        error={stored.isSuccess && lead === null ? m.plan_reason_lead_out_of_range() : undefined}
      />
      <SelectField
        label={m.plan_lead_unit()}
        value={values.unit}
        options={[
          { value: "minutes", label: m.plan_lead_unit_minutes() },
          { value: "hours", label: m.plan_lead_unit_hours() },
          { value: "days", label: m.plan_lead_unit_days() },
        ]}
        onChange={(unit) => set({ unit })}
      />
      {listed ? (
        <KeyValueList
          items={[
            {
              label: m.targets_plan_notifications_targets(),
              value: (
                <ul>
                  {targets.map((t) => (
                    <li key={t.targetId}>{t.designation}</li>
                  ))}
                </ul>
              ),
            },
          ]}
        />
      ) : null}
      {first ? (
        <KeyValueList
          items={[
            { label: m.plan_reminders_site(), value: `${first.site.name} · ${first.timeZone}` },
            { label: m.tonight_criteria(), value: criteriaText(m, reminderLine(first.criteria)) },
            ...(first.criteria.kind === "moon_curves" ? [{ label: m.tonight_moon_limits(), value: moonCurvesList(m, first.criteria.criteria.values.moon) }] : []),
            { label: m.plan_reminder_lead(), value: leadText(m, first.leadMinutes) },
            { label: m.targets_permission(), value: permissionText(m, first.permission) },
            { label: m.targets_app_closed(), value: first.appClosedDelivery.available ? m.targets_app_closed_yes() : m.plan_reminders_while_open() },
            { label: m.plan_reminders_next(), value: next ? siteDateTime(next.dueAt, next.timeZone) : m.plan_nothing_upcoming() },
          ]}
        />
      ) : null}
    </FormDialog>
  )
}

// The Target's notifications --------------------------------------------------

/** The Target's subscription and its recovery, as the library records it. */
export function NotificationsPanel({ targetId, onEnable }: { targetId: string; onEnable: () => void }) {
  const m = useMessages()
  const client = useQueryClient()
  const status = useQuery(reminderStatusQuery())
  const [settingsRefused, setSettingsRefused] = useState(false)
  if (!status.data) return null
  const sub = status.data.subscriptions.find((s) => s.targetId === targetId) ?? null
  const enable: Action = { id: "enable-notifications", label: m.targets_enable_notifications(), icon: BellRing, opensDialog: true, run: onEnable }
  if (!sub || sub.state === "disabled") return <ActionBar actions={[enable]} />
  const disable: Action = { id: "disable-notifications", label: m.targets_disable_notifications(), icon: BellOff, run: () => targetsWrite(client, () => library.planningDisableReminders(targetId, sub.revision)) }
  const summary = `${sub.siteName} · ${leadText(m, sub.leadMinutes)}`
  if (sub.state === "enabled") {
    const next = status.data.upcoming.find((u) => u.targetId === targetId)
    return (
      <Notice tone="info" title={m.targets_notifications_on({ summary })} actions={<ActionBar actions={[disable]} />}>
        {next ? m.plan_reminder_detail({ night: formatNight(next.night), site: next.siteName }) : m.plan_nothing_upcoming()}
      </Notice>
    )
  }
  if (sub.state === "needs_reconfirmation") {
    return <Notice tone="warning" title={m.targets_notifications_reconfirm({ summary })} actions={<ActionBar actions={[{ ...enable, label: m.view_apply_review_again() }, disable]} />} />
  }
  const retry = retryAction(m, client, [sub], () => onEnable())
  const openSettings: Action = {
    id: "notification-settings",
    label: m.targets_notification_settings(),
    icon: Settings,
    run: async () => {
      const result = await library.planningOpenNotificationSettings()
      setSettingsRefused(result.ok && !result.data.opened)
      return result
    },
  }
  const actions = sub.actions.map((a) => (a === "settings" ? openSettings : retry))
  return (
    <Notice tone="warning" title={m.targets_notifications_blocked({ reason: blockText(m, sub) })} actions={<ActionBar actions={[...actions, disable]} />}>
      {settingsRefused ? m.targets_settings_not_opened() : null}
    </Notice>
  )
}

/**
 * The Planned header's notification state: a Target of the plan whose
 * subscription the library recorded as blocked shows why, with Settings and
 * Retry (as a Target's own panel does).
 */
export function usePlanNotificationsNotice(targetIds: string[], enabled: boolean, onReview: (blockedTargetIds: string[]) => void): PageNotice | null {
  const m = useMessages()
  const client = useQueryClient()
  const status = useQuery({ ...reminderStatusQuery(), enabled })
  const [settingsRefused, setSettingsRefused] = useState(false)
  const blocked = enabled ? (status.data?.subscriptions.filter((s) => s.state === "blocked" && targetIds.includes(s.targetId)) ?? []) : []
  const first = blocked[0]
  if (!first) {
    const on = enabled ? status.data?.subscriptions.find((s) => s.state === "enabled" && targetIds.includes(s.targetId)) : undefined
    return on ? { tone: "info", title: m.targets_notifications_on({ summary: `${on.siteName} · ${leadText(m, on.leadMinutes)}` }) } : null
  }
  const retry = retryAction(m, client, blocked, onReview)
  const openSettings: Action = {
    id: "notification-settings",
    label: m.targets_notification_settings(),
    icon: Settings,
    run: async () => {
      const result = await library.planningOpenNotificationSettings()
      setSettingsRefused(result.ok && !result.data.opened)
      return result
    },
  }
  const actions = first.actions.map((a) => (a === "settings" ? openSettings : retry))
  return {
    tone: "warning",
    title: m.targets_notifications_blocked({ reason: blockText(m, first) }),
    detail: settingsRefused ? m.targets_settings_not_opened() : undefined,
    actions: <ActionBar actions={actions} />,
  }
}

/**
 * Retry: the same request with the values and revisions the user confirmed; the library asks the OS again.
 * A legacy fixed-Moon subscription has no curves to repeat, so its Retry opens the review of the legacy Targets only, which shows the library's current curves.
 * In a mixed selection each modern Target is replayed with its own stored Project, lead and revisions, and only the legacy Targets go to the review.
 */
function retryAction(m: Messages, client: QueryClient, subs: ReminderSubscription[], review: (blockedTargetIds: string[]) => void): Action {
  const id = "retry-notifications"
  const legacy = subs.filter((s) => s.criteria.kind !== "moon_curves")
  const replay = () =>
    targetsWrite(client, async () => {
      let result: Awaited<ReturnType<typeof library.planningEnableReminders>> | undefined
      for (const sub of subs) {
        if (sub.criteria.kind !== "moon_curves") continue
        const { values, projectId, libraryRevision, overrideRevision } = sub.criteria.criteria
        result = await library.planningEnableReminders({ targetId: sub.targetId, projectId, criteria: values, leadMinutes: sub.leadMinutes }, sub.siteId, sub.siteRevision, sub.settingsRevision, libraryRevision, overrideRevision, sub.revision)
        if (!result.ok) return result
      }
      return result!
    })
  if (legacy.length === 0) return { id, label: m.verb_retry(), icon: RotateCw, run: replay }
  if (legacy.length === subs.length) return { id, label: m.verb_retry(), icon: RotateCw, opensDialog: true, run: () => review(legacy.map((s) => s.targetId)) }
  return {
    id,
    label: m.verb_retry(),
    icon: RotateCw,
    opensDialog: true,
    run: async () => {
      const result = await replay()
      review(legacy.map((s) => s.targetId))
      return result
    },
  }
}

function blockText(m: Messages, sub: ReminderSubscription): string {
  switch (sub.blockReason) {
    case "permission_denied":
      return m.plan_reason_notifications_denied()
    case "permission_not_determined":
      return m.targets_block_undecided()
    default:
      return m.targets_permission_unavailable()
  }
}

// Export calendar… -------------------------------------------------------------

export function ExportCalendarDialog({ selection, open, onOpenChange }: { selection: ExportSelection_Deserialize; open: boolean; onOpenChange: (open: boolean) => void }) {
  const m = useMessages()
  const client = useQueryClient()
  const review = useQuery(libraryQueryWhen("planningReviewCalendarExport", open ? [selection] : null))
  const reviewed = review.data ?? null
  const label = m.plan_export_calendar()
  let body: ReactNode = null
  if (reviewed) {
    const nights = reviewed.firstNight === reviewed.lastNight ? formatNight(reviewed.firstNight, true) : `${formatNight(reviewed.firstNight)}–${formatNight(reviewed.lastNight, true)}`
    body = (
      <>
        <KeyValueList
          items={[
            { label: m.plan_reminders_site(), value: `${reviewed.site.name} · ${reviewed.timeZone}` },
            { label: m.tonight_night(), value: nights },
            { label: m.tonight_criteria(), value: criteriaText(m, reviewed.criteria.values) },
            { label: m.review_name_file(), value: reviewed.suggestedFileName },
          ]}
        />
        {reviewed.windows.length > 0 ? <KeyValueList items={reviewed.windows.map((w) => ({ label: formatNight(w.night), value: windowText(m, w) }))} /> : null}
      </>
    )
  }
  return (
    <FormDialog
      open={open}
      onOpenChange={onOpenChange}
      title={m.targets_export_calendar_title({ name: reviewed?.designation ?? "" })}
      size="lg"
      confirm={{
        id: "export-calendar",
        label,
        icon: CalendarArrowDown,
        kind: "primary",
        unavailable: !reviewed
          ? { action: m.actions_blocked({ action: label }), reason: review.isError ? readFailure(m, review.error) : m.common_loading(), blockers: [] }
          : reviewed.windows.length === 0
            ? { action: m.actions_blocked({ action: label }), reason: m.plan_nothing_upcoming(), blockers: [] }
            : undefined,
        run: async () => {
          if (!reviewed) return
          const result = await targetsWrite(client, () => library.planningExportCalendar(selection, reviewed.snapshotDigest))
          if (result.ok && result.data?.saved) toast({ message: m.plan_exported_calendar({ file: nameText(result.data.path) }) })
          return result
        },
      }}
    >
      {body}
    </FormDialog>
  )
}

/**
 * The Planned view's Export calendar…: the library's review of every window
 * of every Planned Target over the view's nights, then one `.ics` through the
 * native save dialog. A changed plan refuses the stale digest as `conflict`.
 */
export function ExportPlanCalendarDialog({ query, open, onOpenChange }: { query: PlanCalendarQuery_Deserialize; open: boolean; onOpenChange: (open: boolean) => void }) {
  const m = useMessages()
  const client = useQueryClient()
  const review = useQuery(libraryQueryWhen("planningReviewPlanCalendarExport", open ? [query] : null))
  const reviewed = review.data ?? null
  const label = m.plan_export_calendar()
  const windows = reviewed ? reviewed.snapshots.reduce((n, s) => n + s.windows.length, 0) : 0
  const first = reviewed?.snapshots[0] ?? null
  return (
    <FormDialog
      open={open}
      onOpenChange={onOpenChange}
      title={m.targets_export_plan_title()}
      confirm={{
        id: "export-plan-calendar",
        label,
        icon: CalendarArrowDown,
        kind: "primary",
        unavailable: !reviewed
          ? { action: m.actions_blocked({ action: label }), reason: review.isError ? readFailure(m, review.error) : m.common_loading(), blockers: [] }
          : windows === 0
            ? { action: m.actions_blocked({ action: label }), reason: m.plan_nothing_upcoming(), blockers: [] }
            : undefined,
        run: async () => {
          if (!reviewed) return
          const result = await targetsWrite(client, () => library.planningExportPlanCalendar(query, reviewed.snapshotDigest))
          if (result.ok && result.data?.saved) toast({ message: m.plan_exported_calendar({ file: nameText(result.data.path) }) })
          return result
        },
      }}
    >
      {reviewed && first ? (
        <KeyValueList
          items={[
            { label: m.plan_reminders_site(), value: `${first.site.name} · ${first.timeZone}` },
            { label: m.tonight_criteria(), value: criteriaText(m, first.criteria.values) },
            { label: m.targets_planned_windows(), value: m.targets_plan_windows_count({ count: windows, targets: reviewed.snapshots.length }) },
            { label: m.review_name_file(), value: reviewed.suggestedFileName },
          ]}
        />
      ) : null}
      {reviewed ? (
        <ul>
          {reviewed.snapshots.flatMap((snap) =>
            snap.windows.map((w) => (
              <li key={`${snap.targetId}-${w.key}`}>
                {snap.designation} · {formatNight(w.night, true)} · {windowText(m, w)}
              </li>
            )),
          )}
        </ul>
      ) : null}
    </FormDialog>
  )
}

/**
 * Settings › Observing sites › Reminders (PLAN-FR-06, PLAN-FR-07): the
 * default lead time a new reminder starts from, and where reminders stand.
 *
 * - Lead time: picked from presets or typed as an amount and unit, over 30
 *   minutes and at most 7 days; saved over its own revision
 *   (`planning_save_reminder_lead_time`). Existing reminders keep theirs.
 * - State: how many Targets' reminders are on, blocked or waiting to be
 *   confirmed again, the permission and whether reminders arrive while
 *   PlateVault is closed, as `planning_reminder_status` reads them. A
 *   scheduler acknowledgement is never shown as a delivery (Activity lists
 *   what was sent).
 */
import { useQuery, useQueryClient } from "@tanstack/react-query"
import { library, type PermissionState } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import { KeyValueList } from "@/components/app/data"
import { NumberField, SelectField } from "@/components/app/fields"
import { FormDialog, useDialogForm } from "@/components/app/form-dialog"
import { Section } from "@/components/app/page"
import { TipText } from "@/components/app/tips"
import { formatCount } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { Read } from "./parts"
import { reminderLeadTimeQuery, reminderStatusQuery, settingsWrite } from "./queries"

type Unit = "minutes" | "hours" | "days"
const UNIT_MINUTES: Record<Unit, number> = { minutes: 1, hours: 60, days: 1440 }
/** Presets in minutes; every one is over 30 minutes (PLAN-FR-06). */
const PRESETS = [60, 180, 360, 720, 1440, 2880]
const CUSTOM = "custom"
/** `MIN_LEAD_MINUTES` and `MAX_LEAD_MINUTES` in crates/platevault-model/src/planning.rs. */
const LEAD_MIN = 30
const LEAD_MAX = 7 * 1440

/** The lead time in minutes, or null when it is not a whole amount over 30 minutes and at most 7 days. */
export function leadMinutesOf(amount: number | null, unit: Unit): number | null {
  if (amount === null || !Number.isInteger(amount)) return null
  const minutes = amount * UNIT_MINUTES[unit]
  return minutes > LEAD_MIN && minutes <= LEAD_MAX ? minutes : null
}

export function leadText(m: Messages, minutes: number): string {
  if (minutes % 1440 === 0) return m.plan_lead_days({ count: minutes / 1440 })
  if (minutes % 60 === 0) return m.plan_lead_hours({ count: minutes / 60 })
  return m.plan_lead_minutes({ count: minutes })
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

function LeadTimeDialog({ minutes, revision, open, onOpenChange }: { minutes: number; revision: number; open: boolean; onOpenChange: (open: boolean) => void }) {
  const m = useMessages()
  const client = useQueryClient()
  const { values, set } = useDialogForm(open, () => {
    if (PRESETS.includes(minutes)) return { choice: String(minutes), amount: null as number | null, unit: "hours" as Unit }
    const unit: Unit = minutes % 1440 === 0 ? "days" : minutes % 60 === 0 ? "hours" : "minutes"
    return { choice: CUSTOM, amount: minutes / UNIT_MINUTES[unit], unit }
  })
  const custom = values.choice === CUSTOM
  const lead = custom ? leadMinutesOf(values.amount, values.unit) : Number(values.choice)
  const label = m.settings_save()
  return (
    <FormDialog
      open={open}
      onOpenChange={onOpenChange}
      title={m.plan_reminder_lead()}
      confirm={{
        id: "save-lead-time",
        label,
        kind: "primary",
        unavailable: lead === null ? { action: m.actions_blocked({ action: label }), reason: m.plan_reason_lead_out_of_range(), blockers: [] } : undefined,
        run: () => (lead === null ? undefined : settingsWrite(client, () => library.planningSaveReminderLeadTime(lead, revision))),
      }}
    >
      <SelectField
        label={m.plan_reminder_lead()}
        tip={m.plan_reminder_lead_tip()}
        value={values.choice}
        options={[...PRESETS.map((p) => ({ value: String(p), label: leadText(m, p) })), { value: CUSTOM, label: m.plan_lead_custom() }]}
        onChange={(choice) => set({ choice })}
      />
      {custom ? (
        <>
          <NumberField label={m.plan_lead_amount()} tip={m.plan_reminder_lead_tip()} min={1} step={1} value={values.amount} onChange={(amount) => set({ amount })} error={lead === null ? m.plan_reason_lead_out_of_range() : undefined} />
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
        </>
      ) : null}
    </FormDialog>
  )
}

export function ReminderSettings({ editing, onEditing }: { editing: boolean; onEditing: (editing: boolean) => void }) {
  const m = useMessages()
  const lead = useQuery(reminderLeadTimeQuery())
  const status = useQuery(reminderStatusQuery())
  return (
    <Section
      title={m.plan_reminders()}
      level={3}
      actions={lead.data ? <ActionButton action={{ id: "set-lead-time", label: m.settings_edit(), opensDialog: true, run: () => onEditing(true) }} /> : undefined}
    >
      <Read query={lead} label={m.plan_reminder_lead()}>
        {(stored) => (
          <>
            <KeyValueList items={[{ label: m.plan_reminder_lead(), value: <TipText text={leadText(m, stored.leadMinutes)} label={m.plan_reminder_lead()} tip={m.plan_reminder_lead_tip()} /> }]} />
            <LeadTimeDialog minutes={stored.leadMinutes} revision={stored.revision} open={editing} onOpenChange={onEditing} />
          </>
        )}
      </Read>
      <Read query={status} label={m.plan_reminders()}>
        {(read) => {
          const count = (state: string) => formatCount(read.subscriptions.filter((s) => s.state === state).length)
          return (
            <KeyValueList
              items={[
                { label: m.settings_reminders_subs_on(), value: count("enabled") },
                { label: m.settings_reminders_subs_off(), value: count("disabled") },
                { label: m.settings_reminders_subs_blocked(), value: count("blocked") },
                { label: m.settings_reminders_subs_reconfirm(), value: count("needs_reconfirmation") },
                { label: m.targets_permission(), value: permissionText(m, read.permission) },
                { label: m.targets_app_closed(), value: read.appClosedDelivery.available ? m.targets_app_closed_yes() : m.plan_reminders_while_open() },
              ]}
            />
          )
        }}
      </Read>
    </Section>
  )
}

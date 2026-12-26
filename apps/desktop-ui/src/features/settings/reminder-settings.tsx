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
import { library } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import { KeyValueList } from "@/components/app/data"
import { NumberField, SelectField } from "@/components/app/fields"
import { FormDialog, useDialogForm } from "@/components/app/form-dialog"
import { Section } from "@/components/app/page"
import { LEAD_PRESETS, type LeadUnit, leadAmount, leadMinutes, leadText, permissionText } from "@/components/domain/lead-time"
import { formatCount } from "@/lib/format"
import { Read } from "./parts"
import { reminderLeadTimeQuery, reminderStatusQuery, settingsWrite } from "./queries"

const CUSTOM = "custom"

function LeadTimeDialog({ minutes, revision, open, onOpenChange }: { minutes: number; revision: number; open: boolean; onOpenChange: (open: boolean) => void }) {
  const m = useMessages()
  const client = useQueryClient()
  const { values, set } = useDialogForm(open, () => {
    if (LEAD_PRESETS.includes(minutes)) return { choice: String(minutes), amount: null as number | null, unit: "hours" as LeadUnit }
    return { choice: CUSTOM, ...leadAmount(minutes) }
  })
  const custom = values.choice === CUSTOM
  const lead = custom ? leadMinutes(values.amount, values.unit) : Number(values.choice)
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
        value={values.choice}
        options={[...LEAD_PRESETS.map((p) => ({ value: String(p), label: leadText(m, p) })), { value: CUSTOM, label: m.plan_lead_custom() }]}
        onChange={(choice) => set({ choice })}
      />
      {custom ? (
        <>
          <NumberField label={m.plan_lead_amount()} min={1} step={1} value={values.amount} onChange={(amount) => set({ amount })} error={lead === null ? m.plan_reason_lead_out_of_range() : undefined} />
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
            <KeyValueList items={[{ label: m.plan_reminder_lead(), value: leadText(m, stored.leadMinutes) }]} />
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

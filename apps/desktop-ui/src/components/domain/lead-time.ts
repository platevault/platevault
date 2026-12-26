/**
 * The reminder lead time (PLAN-FR-06): at least `MIN_LEAD_MINUTES` and at most
 * `MAX_LEAD_MINUTES` (crates/platevault-model/src/planning.rs), typed as an
 * amount and unit or picked from the presets. Settings and a Target's
 * Enable notifications dialog share it.
 */
import { MAX_LEAD_MINUTES, MIN_LEAD_MINUTES, type PermissionState } from "@/api/ipc"
import type { Messages } from "@/lib/i18n"

export type LeadUnit = "minutes" | "hours" | "days"
export const UNIT_MINUTES: Record<LeadUnit, number> = { minutes: 1, hours: 60, days: 1440 }
/** Presets in minutes; every one is over 30 minutes. */
export const LEAD_PRESETS = [60, 180, 360, 720, 1440, 2880]

/** A lead time in minutes as the form edits it: whole days, else whole hours, else minutes. */
export function leadAmount(minutes: number): { amount: number; unit: LeadUnit } {
  if (minutes % UNIT_MINUTES.days === 0) return { amount: minutes / UNIT_MINUTES.days, unit: "days" }
  if (minutes % UNIT_MINUTES.hours === 0) return { amount: minutes / UNIT_MINUTES.hours, unit: "hours" }
  return { amount: minutes, unit: "minutes" }
}

/** The lead time in minutes, or null when it is not a whole amount inside the library's limits. */
export function leadMinutes(amount: number | null, unit: LeadUnit): number | null {
  if (amount === null || !Number.isInteger(amount)) return null
  const minutes = amount * UNIT_MINUTES[unit]
  return minutes >= MIN_LEAD_MINUTES && minutes <= MAX_LEAD_MINUTES ? minutes : null
}

export function leadText(m: Messages, minutes: number): string {
  if (minutes % 1440 === 0) return m.plan_lead_days({ count: minutes / 1440 })
  if (minutes % 60 === 0) return m.plan_lead_hours({ count: minutes / 60 })
  return m.plan_lead_minutes({ count: minutes })
}

export function permissionText(m: Messages, permission: PermissionState): string {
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

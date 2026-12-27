/**
 * The shared blocker contract (063 FR-046). A blocker that names a `field`
 * belongs on that field; one that does not is standing and keeps the refusal
 * line and its BlockersPreview table. Callers do not build this per form:
 * FormDialog, StepFlow and ConfirmDialog take the blockers and use these.
 *
 *   const { errors, standing, focusFirstInvalid } = useFieldBlockers(blockers)
 *   <TextField label="Name" error={errors.name} … />
 *   <Button onClick={() => { if (!focusFirstInvalid(formRef.current)) run() }} />
 */
import { useCallback, useMemo } from "react"
import { useMessages } from "@/app/preferences"
import type { Blocker } from "./contracts"
import { announce } from "./feedback"

export interface SplitBlockers {
  /** Field blockers, by the field's stable identifier, in the order given. */
  byField: ReadonlyMap<string, Blocker[]>
  /** Blockers no field can fix: they stay in the refusal line. */
  standing: Blocker[]
}

/** Splits a blocker list into field blockers and standing blockers. An empty `field` counts as none. */
export function splitBlockers(blockers: readonly Blocker[]): SplitBlockers {
  const byField = new Map<string, Blocker[]>()
  const standing: Blocker[] = []
  for (const blocker of blockers) {
    if (!blocker.field) {
      standing.push(blocker)
      continue
    }
    const held = byField.get(blocker.field)
    if (held) held.push(blocker)
    else byField.set(blocker.field, [blocker])
  }
  return { byField, standing }
}

/**
 * The invalid controls of a form in reading order (document order). The DOM is
 * the one source of that order: a Field marks its control `aria-invalid`.
 */
function invalidControls(root: ParentNode): HTMLElement[] {
  return [...root.querySelectorAll<HTMLElement>('[aria-invalid="true"]')]
}

const FOCUSABLE = "input:not([disabled]), select:not([disabled]), textarea:not([disabled]), button:not([disabled]), [role=checkbox], [role=radio], [tabindex]"

export interface FieldBlockers {
  /** One message per invalid field, to pass as the Field's `error` (it sets aria-invalid and aria-describedby). */
  errors: Readonly<Record<string, readonly string[]>>
  standing: Blocker[]
  /**
   * Moves focus to the first invalid control under `root` and announces how many
   * fields need attention. Returns true when it did, so the caller runs nothing.
   */
  focusFirstInvalid: (root: ParentNode | null | undefined) => boolean
}

export function useFieldBlockers(blockers: readonly Blocker[]): FieldBlockers {
  const m = useMessages()
  const { byField, standing } = useMemo(() => splitBlockers(blockers), [blockers])
  const errors = useMemo(() => Object.fromEntries([...byField].map(([field, held]) => [field, held.map((blocker) => blocker.label)])), [byField])
  const focusFirstInvalid = useCallback(
    (root: ParentNode | null | undefined) => {
      const invalid = root ? invalidControls(root) : []
      if (invalid.length === 0) return false
      // A group (role=group, such as a checkbox list) is no tab stop itself: focus lands on its first control.
      const first = invalid[0]
      const target = first?.matches(FOCUSABLE) ? first : (first?.querySelector<HTMLElement>(FOCUSABLE) ?? first)
      target?.focus()
      announce(m.fields_invalid_count({ count: invalid.length }))
      return true
    },
    [m],
  )
  return { errors, standing, focusFirstInvalid }
}

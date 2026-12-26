/**
 * Where a form's field blockers reach its fields (063 FR-046). FormDialog and
 * StepPage wrap their body in a FieldBlockersProvider with the blockers they
 * were given; a Field that names its `field` reads its message from here, so
 * the caller does not thread an `error` through every control.
 */
import { createContext, type ReactNode, useContext, useMemo } from "react"
import type { Blocker } from "./contracts"
import { splitBlockers } from "./field-blockers"

const NONE: Readonly<Record<string, readonly string[]>> = {}
const FieldBlockerMessages = createContext<Readonly<Record<string, readonly string[]>>>(NONE)

export function FieldBlockersProvider({ blockers, children }: { blockers: readonly Blocker[] | undefined; children: ReactNode }) {
  const messages = useMemo(() => {
    if (!blockers?.length) return NONE
    return Object.fromEntries([...splitBlockers(blockers).byField].map(([field, held]) => [field, held.map((blocker) => blocker.label)]))
  }, [blockers])
  return <FieldBlockerMessages value={messages}>{children}</FieldBlockerMessages>
}

/** The blocker messages for the field `field` (none when it has no identifier or no blocker). */
export function useFieldBlockerMessages(field: string | undefined): readonly string[] {
  const messages = useContext(FieldBlockerMessages)
  return (field && messages[field]) || NONE_LIST
}

const NONE_LIST: readonly string[] = []

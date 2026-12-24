/**
 * The add-a-prerequisite controls of flows that break out to another form
 * (rc.4 F-19, after the rig control in add-rig.tsx): feature areas import no
 * other area (I6), so the shell root supplies each Settings form here. A
 * control opens its form in an overlay over the caller, so the caller's draft
 * stays, and calls `onSaved` once the item is saved. Where none is supplied
 * the caller offers nothing.
 */
import { type ComponentType, createContext, type ReactNode, useContext } from "react"

export type AddPrerequisiteProps = { onSaved?: () => void }
export type AddPrerequisiteKind = "camera" | "location" | "site"
/** Add a filter value to a rig's filter list (Import review's unknown FILTER). */
export type AddFilterProps = { rigId: string; value: string; onSaved?: () => void }
export type AddPrerequisiteControls = Record<AddPrerequisiteKind, ComponentType<AddPrerequisiteProps>> & { filter: ComponentType<AddFilterProps> }

const AddPrerequisiteContext = createContext<AddPrerequisiteControls | null>(null)

export function AddPrerequisiteProvider({ controls, children }: { controls: AddPrerequisiteControls; children: ReactNode }) {
  return <AddPrerequisiteContext.Provider value={controls}>{children}</AddPrerequisiteContext.Provider>
}

/** The control to render, or null where none is supplied. */
export const useAddPrerequisite = (kind: AddPrerequisiteKind) => useContext(AddPrerequisiteContext)?.[kind] ?? null

/** The add-filter-to-rig control, or null where none is supplied. */
export const useAddFilter = () => useContext(AddPrerequisiteContext)?.filter ?? null

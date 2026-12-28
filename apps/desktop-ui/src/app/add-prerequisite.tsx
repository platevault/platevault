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
/** Reconnect a location: picks the folder it moved to, reviews the remap and applies it, over the caller. Mount it once per click, keyed. */
export type ReconnectProps = { locationId: string }
/** Locate an application profile's executable (Settings › Applications), over the caller. */
export type LocateApplicationProps = { profileId: string; name: string; onSaved?: () => void }
/** Answer a light session's calibration (every kind it owes) in an overlay over the caller (rc.4 F-40). */
export type CalibrationAnswerProps = { sessionId: string; onClose: () => void }
export type AddPrerequisiteControls = Record<AddPrerequisiteKind, ComponentType<AddPrerequisiteProps>> & { calibration?: ComponentType<CalibrationAnswerProps>; filter: ComponentType<AddFilterProps>; reconnect: ComponentType<ReconnectProps>; application: ComponentType<LocateApplicationProps> }

const AddPrerequisiteContext = createContext<AddPrerequisiteControls | null>(null)

export function AddPrerequisiteProvider({ controls, children }: { controls: AddPrerequisiteControls; children: ReactNode }) {
  return <AddPrerequisiteContext.Provider value={controls}>{children}</AddPrerequisiteContext.Provider>
}

/** The control to render, or null where none is supplied. */
export const useAddPrerequisite = (kind: AddPrerequisiteKind) => useContext(AddPrerequisiteContext)?.[kind] ?? null

/** The add-filter-to-rig control, or null where none is supplied. */
export const useAddFilter = () => useContext(AddPrerequisiteContext)?.filter ?? null

/** The reconnect-location control, or null where none is supplied. */
export const useReconnect = () => useContext(AddPrerequisiteContext)?.reconnect ?? null

/** The locate-application control, or null where none is supplied. */
export const useLocateApplication = () => useContext(AddPrerequisiteContext)?.application ?? null

/** The calibration-answer overlay, or null where none is supplied. */
export const useCalibrationAnswer = () => useContext(AddPrerequisiteContext)?.calibration ?? null

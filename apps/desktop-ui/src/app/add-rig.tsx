/**
 * The add-a-rig control of a rig picker (rc.4 F-19): feature areas import no
 * other area (I6), so the shell root supplies the Settings rig form here and
 * a picker with no saved rig renders it. Where none is supplied the picker
 * offers nothing.
 */
import { type ComponentType, createContext, type ReactNode, useContext } from "react"

/** `onCreated` gets the saved rig's id, for the picker to select it. */
export type AddRigProps = { onCreated: (rigId: string) => void }

const AddRigContext = createContext<ComponentType<AddRigProps> | null>(null)

export function AddRigProvider({ control, children }: { control: ComponentType<AddRigProps>; children: ReactNode }) {
  return <AddRigContext.Provider value={control}>{children}</AddRigContext.Provider>
}

/** The control to render, or null where none is supplied. */
export const useAddRig = () => useContext(AddRigContext)

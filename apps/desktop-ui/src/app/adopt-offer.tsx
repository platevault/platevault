/**
 * The reviewed adoption dialog of Calibration, handed to the Project's Output
 * step (CAL-FR-06): feature areas import no other area (I6), so the shell
 * root supplies the Library's dialog here and the Output step renders it for
 * a generated master.
 */
import { createContext, type ComponentType, type ReactNode, useContext } from "react"
import type { ProcessingMasterOffer } from "@/api/ipc"

export type AdoptOfferDialogProps = { offer: ProcessingMasterOffer; onClose: () => void; onSettled: (summary: string) => void }

const AdoptOfferDialogContext = createContext<ComponentType<AdoptOfferDialogProps> | null>(null)

export function AdoptOfferDialogProvider({ dialog, children }: { dialog: ComponentType<AdoptOfferDialogProps>; children: ReactNode }) {
  return <AdoptOfferDialogContext.Provider value={dialog}>{children}</AdoptOfferDialogContext.Provider>
}

/** The dialog to open for an offer, or null where none is supplied. */
export const useAdoptOfferDialog = () => useContext(AdoptOfferDialogContext)

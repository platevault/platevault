/**
 * The frontend's providers, outermost first: the library query cache
 * (api/query.ts), then the router, whose root route renders the shell
 * (app/shell.tsx) and its error surfaces. main.tsx mounts it with the hash
 * router and a fresh query client; tests mount it with a memory history.
 */
import { type QueryClient, QueryClientProvider } from "@tanstack/react-query"
import { RouterProvider } from "@tanstack/react-router"
import { AddRigProvider } from "./add-rig"
import { AddRigOverlay } from "@/features/settings/add-rig-overlay"
import { AddToLibraryDialog } from "@/features/library/calibration-adopt"
import { useRefreshOnLibraryChange } from "@/api/changes"
import type { AppRouter } from "@/routes"
import { AdoptOfferDialogProvider, type AdoptOfferDialogProps } from "./adopt-offer"

const AdoptOffer = ({ offer, onClose, onSettled }: AdoptOfferDialogProps) => <AddToLibraryDialog target={{ offer }} onClose={onClose} onSettled={onSettled} />

function LibraryChanges() {
  useRefreshOnLibraryChange()
  return null
}

export function AppRoot({ router, client }: { router: AppRouter; client: QueryClient }) {
  return (
    <QueryClientProvider client={client}>
      <LibraryChanges />
      <AdoptOfferDialogProvider dialog={AdoptOffer}>
        <AddRigProvider control={AddRigOverlay}>
          <RouterProvider router={router} />
        </AddRigProvider>
      </AdoptOfferDialogProvider>
    </QueryClientProvider>
  )
}

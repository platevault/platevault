import { StrictMode } from "react"
import { createRoot } from "react-dom/client"
import { createQueryClient } from "@/api/query"
import { announceBootReady } from "@/api/startup"
import "@/app/preferences"
import { AppRoot } from "@/app/root"
import { createAppRouter } from "@/routes"
import "./index.css"

const root = document.getElementById("root")
if (!root) throw new Error("Missing frontend root element")

const router = createAppRouter()
// The library window opens hidden behind the splash; the first rendered route shows it (spec 057 FR-003).
const stop = router.subscribe("onRendered", () => {
  stop()
  announceBootReady()
})

// Real-webview journeys only: a build without VITE_PV_E2E=1 folds this to false and drops the bridge (e2e-bridge/index.ts).
if (import.meta.env.VITE_PV_E2E === "1") {
  void import("@/e2e-bridge").then(({ installE2eBridge }) => installE2eBridge(router))
}

createRoot(root).render(
  <StrictMode>
    <AppRoot router={router} client={createQueryClient()} />
  </StrictMode>,
)

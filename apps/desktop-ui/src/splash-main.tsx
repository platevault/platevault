import { StrictMode } from "react"
import { createRoot } from "react-dom/client"
import "@/app/preferences"
import { SplashPage } from "@/app/splash"
import "./index.css"

// The launch splash window's entry (`splash.html`, spec 057).
const root = document.getElementById("root")
if (!root) throw new Error("Missing splash root element")

createRoot(root).render(
  <StrictMode>
    <SplashPage />
  </StrictMode>,
)

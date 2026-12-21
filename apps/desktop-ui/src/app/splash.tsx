/**
 * The launch splash page (spec 057 FR-006): the splash frame, the product name
 * and mark only. Shown in the `library-splash` window from `splash.html`.
 */
import { Aperture } from "lucide-react"
import { useMessages } from "@/app/preferences"
import { SplashFrame } from "@/components/templates/splash-frame"

export function SplashPage() {
  const m = useMessages()
  return <SplashFrame brand={{ name: m.app_name(), icon: Aperture }} />
}

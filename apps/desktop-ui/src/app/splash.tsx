/**
 * The launch splash page (spec 057 FR-006): the splash frame with the
 * startup stage the library host reports. Before the first stage it reads
 * "Starting". Shown in the `library-splash` window from `splash.html`.
 */
import { Aperture } from "lucide-react"
import { useEffect, useState } from "react"
import { followStartupStatus, type StartupStage } from "@/api/startup"
import { useMessages } from "@/app/preferences"
import { SplashFrame } from "@/components/templates/splash-frame"
import type { Messages } from "@/lib/i18n"

/** The words for each stage the host reports. */
export function stageText(m: Messages, stage: StartupStage | null): string {
  if (stage === null) return m.splash_starting()
  const words: Record<StartupStage, () => string> = {
    opening_window: m.splash_opening_window,
    loading_interface: m.splash_loading_interface,
    starting_interface: m.splash_starting_interface,
  }
  return words[stage]()
}

/** The stages in the order they happen; a replayed earlier stage never replaces a later one. */
const ORDER: readonly StartupStage[] = ["opening_window", "loading_interface", "starting_interface"]

function later(current: StartupStage | null, next: StartupStage): StartupStage | null {
  return current !== null && ORDER.indexOf(next) <= ORDER.indexOf(current) ? current : next
}

export function SplashPage() {
  const m = useMessages()
  const [stage, setStage] = useState<StartupStage | null>(null)
  useEffect(() => {
    let disposed = false
    let stop: (() => void) | undefined
    followStartupStatus((next) => {
      if (!disposed) setStage((current) => later(current, next))
    }).then(
      (unlisten) => {
        if (disposed) unlisten()
        else stop = unlisten
      },
      (error: unknown) => console.error("PlateVault splash: no startup status", error),
    )
    return () => {
      disposed = true
      stop?.()
    }
  }, [])
  return <SplashFrame brand={{ name: m.app_name(), icon: Aperture }} status={stageText(m, stage)} />
}

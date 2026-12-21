/**
 * SplashFrame (L3 template, spec 057): the launch splash window's whole
 * layout. The product name and mark centred over the theme's background.
 * The window is fixed and frameless (`library/tauri.conf.json`, 420 × 260), so
 * the frame fills it and never scrolls; a catalogue specimen is a plain box
 * that size, so it adds no second main landmark.
 */
import { cn } from "@/lib/utils"
import type { AppBrand } from "./app-frame"

export interface SplashFrameProps {
  brand: AppBrand
  /** Render as a catalogue specimen: a bordered box instead of the whole window. */
  specimen?: boolean
}

export function SplashFrame({ brand, specimen = false }: SplashFrameProps) {
  const Icon = brand.icon
  const Root = specimen ? "div" : "main"
  return (
    <Root
      className={cn(
        "flex flex-col items-center justify-center gap-4 overflow-hidden bg-background text-foreground select-none",
        specimen ? "h-65 w-105 rounded-lg border border-border" : "h-dvh",
      )}
    >
      <Icon aria-hidden="true" className="size-12 text-link" />
      <h1 className="text-xl font-semibold">{brand.name}</h1>
    </Root>
  )
}

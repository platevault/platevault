import { Fragment } from "react"
import { Info } from "lucide-react"
import type { Band, PlanMoonAvoidance } from "@/api/ipc"
import { curveText } from "@/components/domain/moon-limits"
import { Button } from "@/components/ui/button"
import { Popover, PopoverContent, PopoverTitle, PopoverTrigger } from "@/components/ui/popover"
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip"
import type { Messages } from "@/lib/i18n"

/** "Why this guidance" (J09 S4): the Moon curve behind each band's grade, one line per Filters-strip band. `compact` shows an icon named by the same words, for a table cell too narrow for them. */
export function WhyGuidance({ m, bands, curves, compact = false }: { m: Messages; bands: readonly Band[]; curves: PlanMoonAvoidance; compact?: boolean }) {
  return (
    <Popover>
      {compact ? (
        <Tooltip>
          <TooltipTrigger render={<PopoverTrigger render={<Button variant="ghost" size="xs" className="shrink-0 px-1 text-muted-foreground" aria-label={m.target_why_guidance()} />} />}>
            <Info aria-hidden="true" className="size-3" />
          </TooltipTrigger>
          <TooltipContent side="top">{m.target_why_guidance()}</TooltipContent>
        </Tooltip>
      ) : (
        <PopoverTrigger render={<Button variant="link" size="xs" />}>{m.target_why_guidance()}</PopoverTrigger>
      )}
      <PopoverContent>
        <PopoverTitle>{m.target_why_guidance()}</PopoverTitle>
        <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-1">
          {bands.map((band) => (
            <Fragment key={band}>
              <dt className="font-medium">{band}</dt>
              <dd>{curveText(m, curves[band])}</dd>
            </Fragment>
          ))}
        </dl>
      </PopoverContent>
    </Popover>
  )
}

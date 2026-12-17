import { Fragment } from "react"
import type { Band, PlanMoonAvoidance } from "@/api/ipc"
import { curveText } from "@/components/domain/moon-limits"
import { Button } from "@/components/ui/button"
import { Popover, PopoverContent, PopoverTitle, PopoverTrigger } from "@/components/ui/popover"
import type { Messages } from "@/lib/i18n"

/** "Why this guidance" (J09 S4): the Moon curve behind each band's grade, one line per Filters-strip band. */
export function WhyGuidance({ m, bands, curves }: { m: Messages; bands: readonly Band[]; curves: PlanMoonAvoidance }) {
  return (
    <Popover>
      <PopoverTrigger render={<Button variant="link" size="xs" />}>{m.target_why_guidance()}</PopoverTrigger>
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

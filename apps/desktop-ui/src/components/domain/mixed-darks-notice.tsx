/**
 * The Calibrate check's warning for mixed dark versions: the warning tone, an
 * icon and the label. Hovering or focusing the label lists each dark version
 * and the sessions that pin it (068 CAL-FR-09).
 */
import { TriangleAlert } from "lucide-react"
import { useMessages } from "@/app/preferences"
import type { MixedDarkVersion } from "./calibration-from-library"
import { Alert, AlertTitle } from "@/components/ui/alert"
import { HoverCard, HoverCardContent, HoverCardTrigger } from "@/components/ui/hover-card"
import { formatList } from "@/lib/format"

export function MixedDarksNotice({ versions, sessionName }: { versions: readonly MixedDarkVersion[]; sessionName: (id: string) => string }) {
  const m = useMessages()
  const label = m.calibration_diagram_mixed_darks()
  return (
    <Alert role="status" className="m-2 rounded-md border-warning/30 bg-warning/[0.07] px-3 py-2 [&>svg]:text-warning" data-mixed-darks="">
      <TriangleAlert aria-hidden="true" />
      <AlertTitle>
        <HoverCard>
          <HoverCardTrigger render={<button type="button" className="cursor-default rounded-sm text-left underline decoration-dotted underline-offset-4 focus-visible:outline-2 focus-visible:outline-offset-2" />}>{label}</HoverCardTrigger>
          <HoverCardContent aria-label={label}>
            <ul className="flex flex-col gap-1.5">
              {versions.map((v) => (
                <li key={v.input.form === "master" ? `m:${v.input.masterId}:${v.input.revision}` : `r:${v.input.sessionId}:${v.input.groupingRevision}`} className="flex flex-col">
                  <span className="font-medium">{v.input.form === "master" ? m.calibrate_master_revision({ revision: v.input.revision }) : sessionName(v.input.sessionId)}</span>
                  <span className="text-xs text-muted-foreground">{formatList(v.sessionIds.map(sessionName))}</span>
                </li>
              ))}
            </ul>
          </HoverCardContent>
        </HoverCard>
      </AlertTitle>
    </Alert>
  )
}

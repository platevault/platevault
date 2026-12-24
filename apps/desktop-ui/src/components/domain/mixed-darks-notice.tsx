/**
 * The Calibrate check's warning for mixed dark versions: the warning tone, an
 * icon and the label. Hovering or focusing the label lists each dark version
 * and the sessions that pin it (068 CAL-FR-09).
 */
import { type ReactElement, type ReactNode, cloneElement } from "react"
import { useMessages } from "@/app/preferences"
import type { MixedDarkVersion } from "./calibration-from-library"
import { Notice } from "@/components/app/feedback"
import { Preview } from "@/components/app/previews"
import { formatList } from "@/lib/format"

export interface MixedDarksProps {
  versions: readonly MixedDarkVersion[]
  sessionName: (id: string) => string
}

/** A dark version's source and revision: two masters, or one raw set at two grouping revisions, read differently. */
function versionSource(m: ReturnType<typeof useMessages>, input: MixedDarkVersion["input"], sessionName: (id: string) => string) {
  return input.form === "master"
    ? { source: `${m.calibrate_master()} ${input.masterId}`, revision: input.revision }
    : { source: sessionName(input.sessionId), revision: input.groupingRevision }
}

/** The hover card listing each dark version (source, revision) and the sessions that pin it, around its own trigger. */
export function MixedDarksHover({ versions, sessionName, trigger, children }: MixedDarksProps & { trigger: ReactElement; children: ReactNode }) {
  const m = useMessages()
  const label = m.calibration_diagram_mixed_darks()
  return (
    <Preview trigger={cloneElement(trigger, undefined, children)} label={label}>
      <ul className="flex flex-col gap-1.5">
        {versions.map((v) => {
          const { source, revision } = versionSource(m, v.input, sessionName)
          return (
            <li key={v.input.form === "master" ? `m:${v.input.masterId}:${v.input.revision}` : `r:${v.input.sessionId}:${v.input.groupingRevision}`} className="flex flex-col">
              <span className="font-medium">
                {source} · {m.calibrate_dark_revision({ revision })}
              </span>
              <span className="text-xs text-muted-foreground">{formatList(v.sessionIds.map(sessionName))}</span>
            </li>
          )
        })}
      </ul>
    </Preview>
  )
}

export function MixedDarksNotice({ versions, sessionName }: MixedDarksProps) {
  const m = useMessages()
  const label = m.calibration_diagram_mixed_darks()
  return (
    <Notice
      tone="warning"
      className="m-2 w-auto"
      data-mixed-darks=""
      title={
        <MixedDarksHover versions={versions} sessionName={sessionName} trigger={<button type="button" className="cursor-default rounded-sm text-left underline decoration-dotted underline-offset-4 focus-visible:outline-2 focus-visible:outline-offset-2" />}>
          {label}
        </MixedDarksHover>
      }
    />
  )
}

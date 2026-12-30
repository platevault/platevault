/**
 * The standard progress indicator for any long-lived process (owner rule,
 * 2026-12-30: every long-lived process gets one). Mount it where the process
 * runs and feed it the counts you already have:
 *
 * ```tsx
 * <ProgressStatus label={m.my_phase()} done={n} total={total} unit={m.op_unit_files()} current={name} startedAt={iso} onCancel={cancel} />
 * ```
 *
 * - `label`: what is going on, worded by the caller. It is the live region
 *   (`role="status"`, polite): change it when the phase changes, not per item.
 * - `total` known and above 0: a determinate bar with "{done} of {total} {unit}".
 *   Otherwise the bar is indeterminate and the count line is left out.
 * - `current`: the item being handled now, as data (a file name, not copy).
 * - `startedAt`: an ISO time; the elapsed time ticks once a second.
 * - `onCancel`: shows Cancel when given; `cancelDisabled` greys it.
 *
 * The count is hidden from assistive tech (the bar carries the value), so a
 * screen reader hears the label once per phase, not every count.
 */
import { useEffect, useState } from "react"
import { useMessages } from "@/app/preferences"
import { Button } from "@/components/ui/button"
import { Progress } from "@/components/ui/progress"
import { formatCount } from "@/lib/format"
import { cn } from "@/lib/utils"

export interface ProgressStatusProps {
  label: string
  done?: number
  total?: number
  /** The plural noun beside the counts, worded by the caller: "sources", "files". */
  unit?: string
  /** The item being handled now, shown as data. */
  current?: string | null
  /** When the process began (ISO 8601); shows elapsed time. */
  startedAt?: string | null
  onCancel?: () => void
  cancelDisabled?: boolean
  className?: string
}

/** Elapsed time as m:ss, or h:mm:ss past an hour. */
export function elapsedText(ms: number): string {
  const total = Math.max(0, Math.floor(ms / 1000))
  const seconds = String(total % 60).padStart(2, "0")
  const minutes = Math.floor(total / 60)
  if (minutes < 60) return `${minutes}:${seconds}`
  return `${Math.floor(minutes / 60)}:${String(minutes % 60).padStart(2, "0")}:${seconds}`
}

function useElapsed(startedAt: string | null | undefined): number | null {
  const [now, setNow] = useState(() => Date.now())
  useEffect(() => {
    if (!startedAt) return
    setNow(Date.now())
    const tick = setInterval(() => setNow(Date.now()), 1000)
    return () => clearInterval(tick)
  }, [startedAt])
  const start = startedAt ? Date.parse(startedAt) : Number.NaN
  return Number.isNaN(start) ? null : now - start
}

export function ProgressStatus({ label, done = 0, total, unit = "", current = null, startedAt, onCancel, cancelDisabled = false, className }: ProgressStatusProps) {
  const m = useMessages()
  const elapsed = useElapsed(startedAt)
  const determinate = total !== undefined && total > 0
  const value = determinate ? Math.min(100, (done / total) * 100) : null
  const counts = determinate ? m.operation_progress_count({ done: formatCount(Math.min(done, total)), total: formatCount(total), unit }).trim() : null
  return (
    <div className={cn("flex flex-col gap-1.5", className)} data-progress-status>
      <div className="flex flex-wrap items-center justify-between gap-2">
        <p role="status" className="text-sm font-medium">
          {label}
        </p>
        {onCancel ? (
          <Button size="sm" variant="outline" disabled={cancelDisabled} onClick={onCancel}>
            {m.verb_cancel()}
          </Button>
        ) : null}
      </div>
      <Progress value={value} aria-label={label} getAriaValueText={counts ? () => counts : undefined} />
      <p className="flex flex-wrap gap-x-3 text-xs text-muted-foreground tabular-nums">
        {counts ? <span aria-hidden="true">{counts}</span> : null}
        {elapsed !== null ? <span>{m.progress_status_elapsed({ time: elapsedText(elapsed) })}</span> : null}
        {current ? <span className="min-w-0 truncate">{m.progress_status_current({ item: current })}</span> : null}
      </p>
    </div>
  )
}

/**
 * The Project page's mosaic block (065 PRJ-FR-24, PRJ-FR-29, PRJ-AC-13,
 * PRJ-AC-46): the panel map of the groups marked as panels, an offer to mark
 * two groups whose framings overlap as panels, the panel balance warnings and
 * the band N that sets them. Balance never blocks anything: it is a notice
 * that stays after the goals are met.
 */
import { useState } from "react"
import type { ActionResult, PanelOffer, ProjectGroup, ProjectWarning } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { ActionButton } from "@/components/app/actions"
import { Notice } from "@/components/app/feedback"
import { FieldGroup, NumberField } from "@/components/app/fields"
import { MosaicField, type MosaicFieldPanel } from "@/components/domain/mosaic-field"
import { formatCount, formatHours } from "@/lib/format"

type BalanceWarning = Extract<ProjectWarning, { kind: "panel_balance" }>

export interface PanelMapProps {
  groups: readonly ProjectGroup[]
  /** Sessions held per group id. */
  sessionCounts: ReadonlyMap<string, number>
  offers: readonly PanelOffer[]
  warnings: readonly ProjectWarning[]
  /** The Project's band N in percent; `null` while the Project record is unread, which leaves the editor off. */
  band: number | null
  locked: boolean
  subjectName: (subjectId: string) => string
  groupName: (groupId: string) => string
  markPanels: (groupIds: string[]) => Promise<ActionResult<unknown>>
  saveBand: (percent: number) => Promise<ActionResult<unknown>>
}

/** Whether the block has anything to show: a panel, or two groups that could be. */
export function hasPanelMap(groups: readonly ProjectGroup[], offers: readonly PanelOffer[]): boolean {
  return groups.some((g) => g.panel) || offers.length > 0
}

const isBalance = (w: ProjectWarning): w is BalanceWarning => w.kind === "panel_balance"

export function PanelMap({ groups, sessionCounts, offers, warnings, band, locked, subjectName, groupName, markPanels, saveBand }: PanelMapProps) {
  const m = useMessages()
  const panels: MosaicFieldPanel[] = groups
    .filter((g) => g.panel)
    .map((g) => ({
      id: g.id,
      name: g.name,
      centre: g.framing && g.framing.raDeg !== null && g.framing.decDeg !== null ? { ra: g.framing.raDeg, dec: g.framing.decDeg } : null,
      rotationDeg: g.framing?.skyAngleDeg ?? null,
      sessions: sessionCounts.get(g.id) ?? 0,
    }))
  const fov = groups.find((g) => g.panel && g.framing?.field?.widthDeg != null && g.framing.field.heightDeg != null)?.framing?.field
  const field = fov?.widthDeg != null && fov.heightDeg != null ? { widthDeg: fov.widthDeg, heightDeg: fov.heightDeg } : null
  const panelIds = new Set(panels.map((p) => p.id))
  // An offer is moot once both of its groups are panels.
  const open = offers.filter((o) => !(panelIds.has(o.leftGroupId) && panelIds.has(o.rightGroupId)))
  const blocked = locked ? { action: m.project_panels_mark_both(), reason: m.project_closed(), blockers: [] } : undefined
  return (
    <div data-panel-map="">
      {panels.length > 0 ? <MosaicField panels={panels} field={field} /> : null}
      {open.map((o) => (
        <Notice
          key={`${o.leftGroupId}/${o.rightGroupId}`}
          tone="info"
          title={m.project_panel_offer({ left: groupName(o.leftGroupId), right: groupName(o.rightGroupId), overlap: o.overlapPercent === null ? "–" : formatCount(Math.round(o.overlapPercent)) })}
          actions={
            <ActionButton
              action={{
                id: `mark-panels-${o.leftGroupId}-${o.rightGroupId}`,
                label: m.project_panels_mark_both(),
                unavailable: blocked,
                run: () => markPanels([o.leftGroupId, o.rightGroupId].filter((id) => !panelIds.has(id))),
              }}
            />
          }
        />
      ))}
      {warnings.filter(isBalance).map((w) => (
        <Notice
          key={`balance/${w.subjectId}/${w.channel ?? ""}/${w.unit}`}
          tone="warning"
          title={m.project_warning_panel_balance({ subject: subjectName(w.subjectId), channel: w.channel ?? "–", band: w.bandPercent, panels: w.panels.map((p) => `${groupName(p.groupId)} ${w.unit === "seconds" ? formatHours(p.amount) : formatCount(p.amount)}`).join(", ") })}
        />
      ))}
      {panels.length > 0 && band !== null ? <BandEditor band={band} locked={locked} save={saveBand} /> : null}
    </div>
  )
}

function BandEditor({ band, locked, save }: { band: number; locked: boolean; save: (percent: number) => Promise<ActionResult<unknown>> }) {
  const m = useMessages()
  // The draft is the saved band until the user types; after a save the saved band catches up on the re-read.
  const [draft, setDraft] = useState<number | null>(band)
  const valid = draft !== null && Number.isInteger(draft) && draft >= 0 && draft <= 100
  const label = m.project_panel_band_save()
  const reason = locked ? m.project_closed() : !valid ? m.project_panel_band_invalid() : draft === band ? m.project_panel_band_unchanged() : null
  return (
    <FieldGroup
      label={m.project_panel_band_title()}
      action={<ActionButton action={{ id: "save-panel-band", label, unavailable: reason ? { action: label, reason, blockers: [] } : undefined, run: () => save(draft as number) }} />}
    >
      <NumberField label={m.project_panel_band_label()} unit="%" min={0} max={100} step={1} value={draft} onChange={setDraft} disabled={locked} />
    </FieldGroup>
  )
}

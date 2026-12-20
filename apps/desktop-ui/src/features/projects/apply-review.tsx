/**
 * The first-Apply input and Project layout review (J24 S4 to S8, PREP-FR-06/08):
 * the facts the preview already carries that the sheet states beside the
 * footprint. Every value comes from the backend read; nothing here works out
 * ownership, space or placement.
 */
import type { ApplyPreview_Serialize, CalibrationPlaced_Serialize } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import type { KeyValueItem } from "@/components/app/data"
import { Section } from "@/components/app/page"
import { BoxTable } from "@/components/app/box"
import type { Column } from "@/components/app/contracts"
import { formatCount, formatNight } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { pathText } from "./words"

function rootText(m: Messages, root: NonNullable<ApplyPreview_Serialize["projectRoot"]>): string {
  if (root === "new") return m.apply_review_root_new()
  if (root === "owned") return m.apply_review_root_owned()
  return m.apply_review_root_unrelated()
}

function kindText(m: Messages, kind: CalibrationPlaced_Serialize["kind"]): string {
  return kind === "dark" ? m.calibration_kind_dark() : kind === "flat" ? m.calibration_kind_flat() : m.calibration_kind_bias()
}

/** The review's key-value rows, in the order the sheet shows them; a fact the read did not carry adds no row. */
export function reviewItems(m: Messages, preview: ApplyPreview_Serialize): KeyValueItem[] {
  return [
    ...(preview.application ? [{ label: m.apply_review_application(), value: preview.application.name }] : []),
    ...(preview.projectRoot ? [{ label: m.apply_review_folder_state(), value: rootText(m, preview.projectRoot) }] : []),
    ...(preview.layout ?? []).map((folder) => ({
      label: pathText(folder.path),
      value: folder.state === "new" ? m.apply_review_layout_new() : m.apply_review_layout_present(),
      mono: true,
    })),
    { label: m.apply_review_excluded(), value: formatCount(preview.excludedCount) },
  ]
}

/** The calibration each group and night takes in the new View. */
export function CalibrationPlacedSection({ placed }: { placed: readonly CalibrationPlaced_Serialize[] }) {
  const m = useMessages()
  if (placed.length === 0) return null
  const rows = placed.map((p, i) => ({
    id: String(i),
    text: (p.master ? m.apply_review_cal_master : m.apply_review_cal_files)({ kind: kindText(m, p.kind), night: p.night ? formatNight(p.night) : "–", count: formatCount(p.entries) }),
  }))
  const columns: Column<(typeof rows)[number]>[] = [{ id: "text", header: m.apply_review_calibration(), cell: (r) => r.text, sortValue: (r) => r.text, rowHeader: true, truncate: true }]
  return (
    <Section title={m.apply_review_calibration()}>
      <BoxTable label={m.apply_review_calibration()} rows={rows} columns={columns} getRowId={(r) => r.id} rowLabel={(r) => r.text} />
    </Section>
  )
}

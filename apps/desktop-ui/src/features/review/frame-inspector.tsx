/**
 * The frame inspector's body (PIX-FR-02, PIX-FR-16, J22 S2, S5b): the current
 * frame's full path and its header metadata as the library reads it, with
 * corrections applied. Read only: it starts no measurement and changes no
 * record. A value the headers do not hold reads "–". While the Stars overlay
 * is on, the chosen star's details follow (`stars`, star-details.tsx).
 */
import type { ReactNode } from "react"
import type { MatchField, ReviewFrame_Serialize } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { KeyValueList, type KeyValueItem } from "@/components/app/data"
import { EMPTY, formatDecimal, formatExposure } from "@/lib/format"
import { localCaptureTime } from "@/lib/capture-time"
import { QualityLabel } from "./columns"
import { pathText } from "@/lib/path-text"

export function FrameInspector({ frame, stars }: { frame: ReviewFrame_Serialize; stars?: ReactNode }) {
  const m = useMessages()
  const meta = frame.asset.effective
  const num = (value: number | null | undefined, digits = 0) => (value === null || value === undefined ? EMPTY : formatDecimal(value, digits))
  // A value the file name supplied, not the file's metadata, says so (F-12).
  const mark = (field: MatchField, value: string): string =>
    meta.pathSourced?.includes(field) ? `${value} (${m.review_from_file_name()})` : value
  const items: KeyValueItem[] = [
    { label: m.review_col_quality(), value: <QualityLabel frame={frame} /> },
    { label: m.location_path(), value: pathText(frame.display.path), mono: true },
    { label: m.session_column_sha(), value: frame.asset.fingerprint.contentSha256 ?? EMPTY, mono: true },
    { label: m.review_col_time(), value: localCaptureTime(meta.dateObs) },
    { label: m.session_filter(), value: mark("filter", meta.filter ?? EMPTY) },
    { label: m.review_col_exposure(), value: mark("exposure", meta.exposureSeconds !== null ? formatExposure(meta.exposureSeconds) : EMPTY) },
    { label: m.session_camera(), value: meta.camera ?? EMPTY },
    { label: m.session_telescope(), value: meta.telescope ?? EMPTY },
    { label: m.session_field_gain(), value: mark("gain", num(meta.gain)) },
    { label: m.session_field_offset(), value: mark("offset", num(meta.offset)) },
    { label: m.domain_criterion_binning(), value: mark("binning", num(meta.binningX)) },
    { label: m.fields_label_unit({ label: m.session_sensor_temperature(), unit: "°C" }), value: mark("ccd_temp", num(meta.measuredTemperatureC, 1)) },
    { label: m.fields_label_unit({ label: m.run_field_focal_length(), unit: "mm" }), value: num(meta.focalLengthMm) },
    { label: m.fields_label_unit({ label: m.equipment_pixel_size_short(), unit: "µm" }), value: num(meta.pixelSizeUm, 2) },
  ]
  return (
    <>
      <KeyValueList items={items} />
      {stars}
    </>
  )
}

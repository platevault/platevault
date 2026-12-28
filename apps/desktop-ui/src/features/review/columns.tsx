/**
 * The frame table's columns and the words a frame's state reads in
 * (PIX-FR-14, PIX-FR-16). Every column sorts by its value, so the table, the
 * filmstrip and the grid share one order; a frame without a value sorts
 * last and reads "–". The quality label reads Picked, Rejected or
 * Unreviewed; a decision that no longer applies to the current bytes reads
 * Unreviewed with its reason.
 */
import type { Availability, ImportedValue, MetricId, MetricValue, ReviewFrame_Serialize, ThumbnailState_Serialize } from "@/api/ipc"
import type { Column } from "@/components/app/contracts"
import { failureMessage } from "@/components/app/run-result"
import { UnknownValue } from "@/components/app/feedback"
import { StatusBadge } from "@/components/app/status"
import { NoteMarker } from "@/components/app/tips"
import { useMessages } from "@/app/preferences"
import { formatCount, formatDateTime, formatDecimal, formatExposure } from "@/lib/format"
import { localCaptureTime } from "@/lib/capture-time"
import type { Messages } from "@/lib/i18n"
import { pathText } from "@/lib/path-text"

type Frame = ReviewFrame_Serialize

/** The metrics the table shows and the plots draw, in order. */
export const FRAME_METRICS: readonly MetricId[] = ["fwhm_median", "hfr_median", "eccentricity_median", "star_count", "background_median", "background_noise", "snr_mean_mrs"]

export function metricLabel(m: Messages, metric: MetricId): string {
  switch (metric) {
    case "fwhm_median":
      return m.measure_metric_fwhm()
    case "hfr_median":
      return m.measure_metric_hfr()
    case "eccentricity_median":
      return m.review_ecc_short()
    case "star_count":
    case "fitted_star_count":
      return m.review_tab_stars()
    case "background_median":
      return m.measure_metric_background()
    case "background_noise":
      return m.measure_metric_noise()
    case "snr_mean_mrs":
      return m.measure_metric_snr()
    case "snr_sky":
      return m.review_snr_sky()
    case "snr_noise":
      return m.review_snr_noise()
    case "snr_signal":
      return m.review_snr_signal()
  }
}

/** A fitted FWHM below this many pixels is labelled undersampled (PIX-FR-22): a chosen threshold, not a measured limit. */
const UNDERSAMPLED_FWHM_PX = 2

/** True for a pixel FWHM under the undersampling threshold. The value stays shown; threshold selection ignores it. */
export function isUndersampledFwhm(value: number): boolean {
  return value < UNDERSAMPLED_FWHM_PX
}

/** A measured FWHM with its unit, and the undersampled label when it falls under the threshold (PIX-FR-22). */
function formatFwhm(m: Messages, value: number, units: MetricValue["units"]): string {
  const text = formatMetric(m, value, units)
  return units === "px" && isUndersampledFwhm(value) ? m.review_fwhm_undersampled({ value: text }) : text
}

export function metricOf(frame: Frame, metric: MetricId): MetricValue | null {
  const value = frame.state.values.find((v) => v.metric === metric)
  return value && value.state === "measured" && value.value !== null ? value : null
}

/** A measured value with its unit: "3.21 px", "2.4″", "412 ADU". */
export function formatMetric(m: Messages, value: number, units: MetricValue["units"]): string {
  switch (units) {
    case "count":
      return formatCount(Math.round(value))
    case "px":
      return m.review_value_px({ value: formatDecimal(value, 2) })
    case "arcsec":
      return m.review_value_arcsec({ value: formatDecimal(value, 2) })
    case "dn":
    case "data_unit":
      return m.review_value_adu({ value: formatCount(Math.round(value)) })
    case "e-":
      return m.review_value_electrons({ value: formatDecimal(value, 1) })
    case "deg":
    case "dimensionless":
    case "normalized":
      return formatDecimal(value, 2)
  }
}

/** A measured value as the table reads it: a star count capped by the detector reads "2,000+", a floor and not a count. */
export function metricText(m: Messages, value: MetricValue): string {
  if (value.metric === "fwhm_median") return formatFwhm(m, value.value!, value.units)
  const text = formatMetric(m, value.value!, value.units)
  return value.metric === "star_count" && value.reason === "stars_capped" ? m.review_value_at_least({ value: text }) : text
}

/** The frame's label in words; `short` drops the reason after Unreviewed. */
export function qualityWord(m: Messages, frame: Frame, short = false): string {
  if (frame.label === "picked") return m.review_picked()
  if (frame.label === "rejected") return m.review_rejected()
  if (!short && typeof frame.quality === "object") {
    return "changed_content" in frame.quality ? m.review_quality_unreviewed_changed() : m.review_quality_unreviewed_pending()
  }
  return m.status_unreviewed()
}

function qualityValue(frame: Frame): "usable" | "unusable" | "unreviewed" | "changed-content" | "verification-pending" {
  if (frame.label === "picked") return "usable"
  if (frame.label === "rejected") return "unusable"
  if (typeof frame.quality === "object") return "changed_content" in frame.quality ? "changed-content" : "verification-pending"
  return "unreviewed"
}

/** The quality badge; `short` drops the reason after Unreviewed (table cells, thumbnails). */
export function QualityLabel({ frame, short = false, saving = false }: { frame: Frame; short?: boolean; saving?: boolean }) {
  const m = useMessages()
  if (saving) return <StatusBadge kind="quality" value="saving" label={m.review_mark_saving()} />
  return <StatusBadge kind="quality" value={qualityValue(frame)} label={qualityWord(m, frame, short)} />
}

/** Why a copy shows no pixels, in the status words. */
export function availabilityWord(m: Messages, availability: Availability): string {
  switch (availability) {
    case "available":
      return m.status_available()
    case "offline":
      return m.status_offline()
    case "missing":
      return m.status_not_found()
    case "unreadable":
      return m.status_unreadable()
    case "identity_conflict":
      return m.status_changed_content()
    case "retired":
      return m.status_retired()
    case "trashed":
      return m.status_trashed()
  }
}

/** A thumbnail that has no pixels, worded: the decode's failure code or the copy's availability. */
export function thumbnailReason(m: Messages, entry: ThumbnailState_Serialize, frame: Frame): string {
  if (entry.state === "unreadable") {
    return failureMessage(m, { source: "library", command: "pixThumbnails", error: { code: entry.code, identity: null, scope: null, retry: "none", currentRevision: null, successors: [], window: null, correction: null, field: null, drift: null, identityReason: null, masterRefusal: null, refused: [] } })
  }
  return availabilityWord(m, frame.state.availability)
}

function metricColumn(m: Messages, metric: MetricId): Column<Frame> {
  return {
    id: metric,
    header: metricLabel(m, metric),
    align: "right",
    sortValue: (f) => metricOf(f, metric)?.value ?? null,
    cell: (f) => {
      const value = metricOf(f, metric)
      // A frame with no built-in record reads its state (Not measured, Measuring, Failed); a measured frame without this metric reads "–".
      if (!value) return f.state.state === "cached" ? "–" : measurementWord(m, f)
      return (
        <>
          {metricText(m, value)}
          <ValueNote frame={f} value={value} label={metricLabel(m, metric)} />
        </>
      )
    },
  }
}

/** Why a frame has no SNR number, in words: the stored reason code, or null when it is not an SNR reason. */
export function snrReasonWord(m: Messages, reason: string | null): string | null {
  switch (reason) {
    case "snr_correlated_noise":
      return m.review_snr_reason_correlated_noise()
    case "snr_strong_gradient":
      return m.review_snr_reason_strong_gradient()
    case "snr_no_signal":
      return m.review_snr_reason_no_signal()
    case "snr_trail_or_bright_artefact":
      return m.review_snr_reason_trail_or_bright_artefact()
    default:
      return null
  }
}

/** The SNR's three parts in words, "signal 84 over sky 1790, noise 117 (MRS)" (PIX-AC-45); null unless all three are measured. */
export function snrParts(m: Messages, frame: Frame): string | null {
  const signal = metricOf(frame, "snr_signal")
  const sky = metricOf(frame, "snr_sky")
  const noise = metricOf(frame, "snr_noise")
  if (!signal || !sky || !noise) return null
  const text = (v: MetricValue) => formatMetric(m, v.value!, v.units)
  return m.review_snr_parts({ signal: text(signal), sky: text(sky), noise: text(noise) })
}

/**
 * The whole-image SNR cell (PIX-FR-20): the number with its three parts beside it, never a bare number. A frame
 * the definition does not hold for is greyed with the reason and shows no number.
 */
function snrColumn(m: Messages): Column<Frame> {
  return {
    id: "snr_mean_mrs",
    header: metricLabel(m, "snr_mean_mrs"),
    align: "right",
    sortValue: (f) => metricOf(f, "snr_mean_mrs")?.value ?? null,
    cell: (f) => {
      const value = metricOf(f, "snr_mean_mrs")
      if (!value) {
        const why = snrReasonWord(m, f.state.values.find((v) => v.metric === "snr_mean_mrs")?.reason ?? null)
        if (why) return <span data-snr-invalid><UnknownValue label={why} /></span>
        return f.state.state === "cached" ? "–" : measurementWord(m, f)
      }
      const parts = snrParts(m, f)
      return (
        <>
          {metricText(m, value)}
          {parts ? <small data-snr-parts> {parts}</small> : null}
        </>
      )
    },
  }
}

/** The ① beside a measured value: its source, method, basis and time (PIX-FR-02, J22 S2). */
function ValueNote({ frame, value, label }: { frame: Frame; value: MetricValue; label: string }) {
  const m = useMessages()
  const source = value.source
  const plane = frame.state.basis?.plane ?? null
  const basis =
    plane === null
      ? null
      : plane.kind === "mono"
        ? m.measure_basis_mono()
        : plane.kind === "cfa_mosaic"
          ? m.measure_basis_cfa({ pattern: plane.pattern ?? "–" })
          : m.measure_basis_channel({ index: formatCount(plane.index + 1), count: formatCount(plane.count) })
  const rows = [
    { label: m.review_note_source(), value: source.kind === "built_in" ? m.review_note_source_built_in() : m.review_note_source_imported() },
    ...(source.kind === "built_in" ? [{ label: m.review_note_method(), value: m.review_note_method_value({ method: source.method, version: source.version }) }] : []),
    ...(basis !== null ? [{ label: m.review_note_basis(), value: basis }] : []),
    ...(frame.state.measuredAt ? [{ label: m.review_note_measured(), value: formatDateTime(frame.state.measuredAt) }] : []),
  ]
  return <NoteMarker label={label} rows={rows} />
}

/** The frame's built-in measurement state in words (PIX-FR-01). */
function measurementWord(m: Messages, frame: Frame): string {
  switch (frame.state.state) {
    case "cached":
      return frame.state.verification === "last_observed" ? m.status_verifying() : m.status_measured()
    case "pending":
      return m.measure_measuring()
    case "verifying":
      return m.status_verifying()
    case "failed":
      return m.status_failed()
    case "unavailable":
      return availabilityWord(m, frame.state.availability)
    case "not_measured":
      return m.status_not_measured()
  }
}

/** The ① beside a measured frame: the method and the time of its built-in record (PIX-FR-02). */
function MeasurementNote({ frame }: { frame: Frame }) {
  const m = useMessages()
  const source = frame.state.values.find((v) => v.source.kind === "built_in")?.source
  const rows = [
    ...(source?.kind === "built_in" ? [{ label: m.review_note_method(), value: m.review_note_method_value({ method: source.method, version: source.version }) }] : []),
    ...(frame.state.measuredAt ? [{ label: m.review_note_measured(), value: formatDateTime(frame.state.measuredAt) }] : []),
    // Measurements of other bytes are history, listed apart from the current record (PIX-FR-06).
    ...frame.state.earlier.map((e) => ({ label: m.review_note_earlier(), value: m.review_note_earlier_value({ time: formatDateTime(e.measuredAt), digest: (e.sha256 ?? "–").slice(0, 12) }) })),
  ]
  return rows.length > 0 ? <NoteMarker label={m.review_col_measurement()} rows={rows} /> : null
}

function measurementColumn(m: Messages): Column<Frame> {
  return {
    id: "measurement",
    header: m.review_col_measurement(),
    sortValue: (f) => measurementWord(m, f),
    cell: (f) => (
      <>
        {measurementWord(m, f)}
        {f.state.state === "cached" || f.state.earlier.length > 0 ? <MeasurementNote frame={f} /> : null}
      </>
    ),
    hideable: true,
  }
}

/** A frame's name with the naming tokens it left out (STO-IMP-FR-07). */
function FrameName({ m, display }: { m: Messages; display: Frame["display"] }) {
  return display.omitted?.length ? `${display.name} · ${m.naming_left_out_tokens({ tokens: display.omitted.join(", ") })}` : display.name
}

const NONE_SAVING: ReadonlySet<string> = new Set()

/** Every column of the frame table; the Frame column is the row header. */
export function frameColumns(m: Messages, saving: ReadonlySet<string> = NONE_SAVING): Column<Frame>[] {
  return [
    { id: "frame", header: m.review_col_frame(), rowHeader: true, sortValue: (f) => f.display.name, cell: (f) => (
        // The path shows on hover whether or not the name is cut (PIX-FR-16); titleWhenCut would set it only when cut.
        <span onPointerEnter={(event) => (event.currentTarget.title = pathText(f.display.path))}>
          <FrameName m={m} display={f.display} />
        </span>
      ),
    },
    { id: "time", header: m.review_col_time(), sortValue: (f) => f.asset.effective.dateObs, cell: (f) => localCaptureTime(f.asset.effective.dateObs) },
    { id: "filter", header: m.session_filter(), sortValue: (f) => f.asset.effective.filter, cell: (f) => f.asset.effective.filter ?? "–", hideable: true },
    {
      id: "exposure",
      header: m.review_col_exposure(),
      align: "right",
      sortValue: (f) => f.asset.effective.exposureSeconds,
      cell: (f) => (f.asset.effective.exposureSeconds !== null ? formatExposure(f.asset.effective.exposureSeconds) : "–"),
      hideable: true,
    },
    { id: "quality", header: m.review_col_quality(), sortValue: (f) => qualityWord(m, f, true), cell: (f) => <QualityLabel frame={f} short saving={saving.has(f.asset.id)} /> },
    measurementColumn(m),
    ...FRAME_METRICS.map((metric) => (metric === "snr_mean_mrs" ? snrColumn(m) : metricColumn(m, metric))),
    importedFwhmColumn(m),
  ]
}

/** The frame's newest imported FWHM whose basis still matches the frame (PIX-FR-06): never read as built-in FWHM. */
export function importedFwhm(frame: Frame): ImportedValue | null {
  return frame.state.imported.find((v) => v.column === "FWHM" && v.value !== null && v.drift !== "differs") ?? null
}

/** One imported value in words, with its unit when it has one. */
function importedText(m: Messages, value: ImportedValue): string {
  if (value.value === null) return value.raw
  return value.units === null ? formatDecimal(value.value, 2) : formatMetric(m, value.value, value.units)
}

/**
 * FWHM imported, beside the built-in FWHM: "–" for a frame without a current one. Its note reads every imported
 * value of the frame (eccentricity, stars), each Imported, unverified with the date it was imported; a value whose
 * frame bytes changed since import reads as earlier bytes, never as current (J22 S14, PIX-AC-04, PIX-FR-06).
 */
function importedFwhmColumn(m: Messages): Column<Frame> {
  return {
    id: "fwhm-imported",
    header: m.review_col_fwhm_imported(),
    align: "right",
    sortValue: (f) => importedFwhm(f)?.value ?? null,
    cell: (f) => {
      const current = importedFwhm(f)
      // The note describes the import the cell's value came from; without a current FWHM, the newest import.
      const newest = current ?? f.state.imported[0]
      if (!newest) return "–"
      const latest = f.state.imported.filter((v) => v.importId === newest.importId)
      const source = newest.source.kind === "imported" ? [newest.source.moduleVersion, newest.source.psfType].filter(Boolean).join(" · ") : ""
      const rows = [
        { label: m.review_note_source(), value: m.review_note_source_imported() },
        { label: m.review_col_measurement(), value: m.review_import_imported_unverified() },
        ...(source ? [{ label: m.review_note_method(), value: source }] : []),
        { label: m.importdlg_imported_at(), value: formatDateTime(newest.importedAt) },
        ...latest.map((v) => ({ label: v.column, value: v.drift === "differs" ? m.frame_value_history({ value: importedText(m, v) }) : importedText(m, v) })),
      ]
      return (
        <>
          {current ? importedText(m, current) : "–"}
          <NoteMarker label={m.review_col_fwhm_imported()} rows={rows} />
        </>
      )
    },
    hideable: true,
  }
}

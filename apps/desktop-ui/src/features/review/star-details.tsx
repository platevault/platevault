/**
 * The frame inspector's Stars section (PIX-FR-05, J22 S6, S7): the chosen
 * star's location, fit state, PSF model, widths, warnings and its observed,
 * fitted and residual cutouts. FWHM and HFR keep their own labels and units.
 * A star that failed its fit, or was not fitted, reads so and shows no width
 * at all: the library records none, and nothing here makes one up. Previous
 * star and Next star step through every recorded star from the keyboard;
 * the plate's Stars overlay picks one by a press on its ring. Read only.
 */
import { ChevronLeft, ChevronRight } from "lucide-react"
import { useCallback } from "react"
import { type Asset_Serialize, failureOf, type ReviewFrame_Serialize, type StarCutouts_Serialize, type StarReason, type StarRecord, type StarWarning } from "@/api/ipc"
import { useMessages } from "@/app/preferences"
import { IconButton } from "@/components/app/actions"
import { Box } from "@/components/app/box"
import { KeyValueList, type KeyValueItem } from "@/components/app/data"
import { UnknownValue } from "@/components/app/feedback"
import { Section } from "@/components/app/page"
import { readFailureMessage } from "@/components/app/run-result"
import { type CutoutKind, StarCutouts } from "@/components/domain/star-cutouts"
import { EMPTY, formatDecimal, formatList } from "@/lib/format"
import type { Messages } from "@/lib/i18n"
import { isUndersampledFwhm } from "./columns"
import { useFrameStars, useOpenFrame, useStarCutouts } from "./queries"
import { cutoutImage } from "./stars"

function stateWord(m: Messages, star: StarRecord): string {
  return star.state === "fitted" ? m.frame_fitted() : star.state === "failed" ? m.status_failed_fit() : m.frame_star_not_fitted()
}

function reasonWord(m: Messages, reason: StarReason): string {
  switch (reason) {
    case "saturated":
      return m.frame_star_reason_saturated()
    case "too_many_masked_samples":
      return m.frame_star_reason_too_many_masked_samples()
    case "no_convergence":
      return m.frame_star_reason_no_convergence()
    case "sigma_out_of_range":
      return m.frame_star_reason_sigma_out_of_range()
    case "center_moved":
      return m.frame_star_reason_center_moved()
    case "near_edge":
      return m.frame_star_reason_near_edge()
  }
}

function warningWord(m: Messages, warning: StarWarning): string {
  switch (warning) {
    case "saturated":
      return m.frame_star_warning_saturated()
    case "masked_samples_excluded":
      return m.frame_star_warning_masked_samples_excluded()
    case "near_edge":
      return m.frame_star_reason_near_edge()
    case "blended":
      return m.frame_star_warning_blended()
    case "saturation_unknown":
      return m.frame_star_warning_saturation_unknown()
  }
}

/** The label/value rows of one star; a star without a fit has no width, radius or model rows. */
export function starItems(m: Messages, star: StarRecord): KeyValueItem[] {
  const px = (label: string) => m.fields_label_unit({ label, unit: "px" })
  const items: KeyValueItem[] = [
    { label: m.frame_location(), value: star.x !== null && star.y !== null ? m.frame_star_location({ x: formatDecimal(star.x, 1), y: formatDecimal(star.y, 1) }) : EMPTY },
    { label: m.frame_star_state(), value: stateWord(m, star) },
  ]
  if (star.reasons.length > 0) items.push({ label: m.frame_star_no_fit_reason(), value: formatList(star.reasons.map((r) => reasonWord(m, r))) })
  if (star.state === "fitted") {
    const add = (label: string, value: number | null, digits: number, text?: (v: string) => string) => {
      if (value !== null) items.push({ label, value: text ? text(formatDecimal(value, digits)) : formatDecimal(value, digits) })
    }
    items.push({ label: m.frame_psf_model(), value: star.model === "elliptical_gaussian" ? m.frame_psf_elliptical_gaussian() : EMPTY })
    add(px(m.measure_metric_fwhm()), star.fwhmPx, 2, (v) => (isUndersampledFwhm(star.fwhmPx!) ? m.review_fwhm_undersampled({ value: v }) : v))
    add(px(m.frame_fwhm_major()), star.fwhmMajorPx, 2)
    add(px(m.frame_fwhm_minor()), star.fwhmMinorPx, 2)
    add(px(m.measure_metric_hfr()), star.hfrPx, 2)
    add(m.measure_metric_eccentricity(), star.eccentricity, 2)
    add(m.frame_angle(), star.positionAngleDeg, 0, (deg) => m.frame_angle_value({ deg }))
    add(m.frame_peak(), star.peak, 0)
    add(m.frame_flux(), star.flux, 0)
    add(m.frame_local_background(), star.localBackground, 0)
  }
  if (star.warnings.length > 0) items.push({ label: m.frame_star_warnings(), value: formatList(star.warnings.map((w) => warningWord(m, w))) })
  return items
}

export interface StarDetailsProps {
  /**
   * The frame. Its stars are read for its current record; its cutouts for the bytes its open frame reports, so a frame
   * the catalog holds no hash for still has them.
   */
  frame: ReviewFrame_Serialize
  /** The chosen star's index, or null before one is picked. */
  chosen: number | null
  onChoose: (index: number) => void
}

export function StarDetails({ frame, chosen, onChoose }: StarDetailsProps) {
  const m = useMessages()
  const query = useFrameStars(frame, true)
  const title = m.review_stars_overlay()
  if (query.isPending) {
    return (
      <Section title={title} level={3}>
        <span role="status">{m.review_stars_loading()}</span>
      </Section>
    )
  }
  if (query.error) {
    const failure = failureOf(query.error)
    return (
      <Section title={title} level={3}>
        <UnknownValue label={title} reason={failure ? readFailureMessage(m, failure) : m.action_failure_unreachable()} />
      </Section>
    )
  }
  const record = query.data
  const stars = record.stars
  if (record.measurementId === null || stars.length === 0) {
    return (
      <Section title={title} level={3}>
        <UnknownValue label={record.measurementId === null ? m.status_not_measured() : m.review_stars_none()} />
      </Section>
    )
  }
  const at = stars.findIndex((s) => s.index === chosen)
  const star = at >= 0 ? stars[at]! : null
  const step = (by: 1 | -1) => {
    const next = at < 0 ? (by === 1 ? 0 : stars.length - 1) : Math.min(stars.length - 1, Math.max(0, at + by))
    if (stars[next]) onChoose(stars[next].index)
  }
  return (
    <Section
      title={title}
      level={3}
      description={<span aria-live="polite">{star ? m.review_star_position({ index: at + 1, total: stars.length }) : m.review_stars_pick()}</span>}
      actions={
        <>
          <IconButton label={m.review_star_previous()} icon={ChevronLeft} disabled={at === 0} onClick={() => step(-1)} />
          <IconButton label={m.review_star_next()} icon={ChevronRight} disabled={at === stars.length - 1} onClick={() => step(1)} />
        </>
      }
    >
      {star ? (
        <Box title={m.frame_star({ id: star.index + 1 })} level={4}>
          <KeyValueList items={starItems(m, star)} />
          <Cutouts asset={frame.asset} measurementId={record.measurementId} star={star} />
        </Box>
      ) : null}
    </Section>
  )
}

function Cutouts({ asset, measurementId, star }: { asset: Asset_Serialize; measurementId: string; star: StarRecord }) {
  const m = useMessages()
  const open = useOpenFrame(asset)
  const sha256 = open.data?.sha256 ?? null
  const query = useStarCutouts(sha256 ? { assetId: asset.id, measurementId, star: star.index, sha256 } : null)
  const data: StarCutouts_Serialize | undefined = query.data
  const render = useCallback((kind: CutoutKind) => cutoutImage(data!, kind), [data])
  const error = open.error ?? query.error
  const failure = error ? failureOf(error) : null
  if (error) return <UnknownValue label={m.frame_cutouts()} reason={failure ? readFailureMessage(m, failure) : m.action_failure_unreachable()} />
  if (!data) return <span role="status">{m.common_loading()}</span>
  return <StarCutouts star={{ id: star.index + 1, state: star.state === "fitted" && data.fitted !== null ? "fitted" : "failed" }} render={render} />
}

/**
 * A site's sky darkness (spec 063 FR-044a, contract `plan-criteria-ipc.md` v5):
 * a Bortle class dropdown of the registry's nine classes, an optional measured
 * SQM that overrides the class, and a link to a light pollution map centred
 * on the site. Settings › Sites and setup's Add site both reach it through
 * `SiteDialog`.
 *
 * The classes, the assumed class and the override range come from the
 * bindings' `BORTLE_CLASSES`, `ASSUMED_BORTLE_CLASS` and `SQM_OVERRIDE_RANGE`;
 * the registry's i18n keys name the words. The effective SQM is the library's
 * (`ObservingSite.effectiveSqm`); nothing here derives it.
 */
import { ExternalLink } from "lucide-react"
import { ASSUMED_BORTLE_CLASS, BORTLE_CLASSES, SQM_OVERRIDE_RANGE } from "@/api/ipc"
import { openExternal } from "@/api/open-external"
import { useMessages } from "@/app/preferences"
import { lightPollutionMapUrl } from "@/components/app/help-links"
import { NumberField, SelectField } from "@/components/app/fields"
import { Button } from "@/components/ui/button"
import { getLocale, type Messages } from "@/lib/i18n"

type BortleClass = (typeof BORTLE_CLASSES)[number]

/** The registry's i18n keys, each to its message. A registry key with no entry here fails `sky-darkness-field.test.tsx`. */
function words(m: Messages): Record<string, () => string> {
  return {
    "bortle.1.label": m.bortle_1_label, "bortle.1.hint": m.bortle_1_hint,
    "bortle.2.label": m.bortle_2_label, "bortle.2.hint": m.bortle_2_hint,
    "bortle.3.label": m.bortle_3_label, "bortle.3.hint": m.bortle_3_hint,
    "bortle.4.label": m.bortle_4_label, "bortle.4.hint": m.bortle_4_hint,
    "bortle.5.label": m.bortle_5_label, "bortle.5.hint": m.bortle_5_hint,
    "bortle.6.label": m.bortle_6_label, "bortle.6.hint": m.bortle_6_hint,
    "bortle.7.label": m.bortle_7_label, "bortle.7.hint": m.bortle_7_hint,
    "bortle.8.label": m.bortle_8_label, "bortle.8.hint": m.bortle_8_hint,
    "bortle.9.label": m.bortle_9_label, "bortle.9.hint": m.bortle_9_hint,
  }
}

/** An SQM with one decimal at least ("20.0"), two when it has them ("21.45"). */
const sqm = (value: number) => new Intl.NumberFormat(getLocale(), { minimumFractionDigits: 1, maximumFractionDigits: 2 }).format(value)

/** A class's SQM range as text: "20.3 to 21.3", or "below 18.0" for classes 8 and 9, which have no lower edge. */
export function sqmRangeText(m: Messages, c: Pick<BortleClass, "sqmMin" | "sqmMax">): string {
  return c.sqmMin === null ? m.site_sqm_range_below({ max: sqm(c.sqmMax) }) : m.site_sqm_range({ min: sqm(c.sqmMin), max: sqm(c.sqmMax) })
}

/** The line a measured SQM gets, or the message for a value the library would refuse. */
export function sqmOverrideError(m: Messages, value: number | null): string | undefined {
  if (value === null) return undefined
  if (Number.isFinite(value) && value >= SQM_OVERRIDE_RANGE.min && value <= SQM_OVERRIDE_RANGE.max) return undefined
  return m.site_error_sqm({ min: sqm(SQM_OVERRIDE_RANGE.min), max: sqm(SQM_OVERRIDE_RANGE.max) })
}

const classOf = (n: number | null) => BORTLE_CLASSES.find((c) => c.class === n)

export interface SkyDarknessFieldProps {
  /** The stored class 1 to 9, or `null` for none. */
  bortleClass: number | null
  /** The measured SQM, or `null` for none. */
  sqmOverride: number | null
  onChange: (patch: { bortleClass?: number | null; sqmOverride?: number | null }) => void
  /** The site's coordinates, which the map link centres on; the link waits for both. */
  latitude: number | null
  longitude: number | null
  /** The message the measured SQM shows (a red outline), from `sqmOverrideError` or the library's refusal. */
  sqmError?: string
  disabled?: boolean
}

export function SkyDarknessField({ bortleClass, sqmOverride, onChange, latitude, longitude, sqmError, disabled }: SkyDarknessFieldProps) {
  const m = useMessages()
  const text = words(m)
  const chosen = classOf(bortleClass)
  const assumed = classOf(ASSUMED_BORTLE_CLASS)
  const options = [
    { value: "none", label: m.status_not_set() },
    ...BORTLE_CLASSES.map((c) => ({ value: String(c.class), label: m.site_darkness_option({ class: c.class, name: text[c.labelKey]!(), range: sqmRangeText(m, c) }) })),
  ]
  const outside = chosen && sqmOverride !== null && !sqmError && ((chosen.sqmMin !== null && sqmOverride < chosen.sqmMin) || sqmOverride > chosen.sqmMax)
  const note = chosen
    ? text[chosen.hintKey]!()
    : sqmOverride === null && assumed
      ? m.site_darkness_assumed({ class: assumed.class, sqm: sqm(assumed.representativeSqm) })
      : undefined
  const shown = chosen ?? assumed
  return (
    <>
      <SelectField
        label={m.site_darkness_field()}
        value={chosen ? String(chosen.class) : "none"}
        options={options}
        onChange={(value) => onChange({ bortleClass: value === "none" ? null : Number(value) })}
        note={note}
        disabled={disabled}
      />
      <NumberField
        label={m.site_sqm_override_field()}
        value={sqmOverride}
        onChange={(value) => onChange({ sqmOverride: value })}
        min={SQM_OVERRIDE_RANGE.min}
        max={SQM_OVERRIDE_RANGE.max}
        step={0.01}
        error={sqmError}
        description={outside && chosen ? m.site_sqm_outside_class({ class: chosen.class, range: sqmRangeText(m, chosen) }) : undefined}
        placeholder={shown ? sqm(shown.representativeSqm) : undefined}
        disabled={disabled}
      />
      <div>
        <Button
          variant="outline"
          size="sm"
          disabled={disabled || latitude === null || longitude === null}
          onClick={() => latitude !== null && longitude !== null && void openExternal(lightPollutionMapUrl(latitude, longitude)).catch(() => {})}
        >
          <ExternalLink aria-hidden="true" />
          {m.site_darkness_map()}
        </Button>
      </div>
    </>
  )
}

/**
 * Catalogue entry (docs/adr/0002-lock-and-infotip-stay-separate.md): Lock and
 * InfoTip, the two glyph tooltips the ADR keeps apart. Lock labelled with and
 * without a reason, and decorative beside the text that states its reason once;
 * InfoTip with its default and its own label. Captions are reviewer labels.
 */
import { useMessages } from "@/app/preferences"
import { TipText } from "@/components/app/tips"
import { InfoTip } from "@/components/ui/info-tip"
import { Lock } from "@/components/ui/lock"
import { ComponentSection, Specimen } from "./specimen"
import { d } from "./dev-copy"

export function GlyphTipsCatalogue() {
  const m = useMessages()
  return (
    <ComponentSection components={["Lock", "InfoTip", "TipText"]} description={d.catalogue_glyph_tips_desc()}>
      <div className="space-y-2">
        <Specimen caption={d.catalogue_glyph_tips_lock_reason()}>
          <span className="inline-flex items-center gap-1 text-sm">
            {m.settings_raw_frames()}
            <Lock reason={d.catalogue_glyph_tips_raw_frames_reason()} />
          </span>
        </Specimen>
        <Specimen caption={d.catalogue_glyph_tips_lock_default()}>
          <span className="inline-flex items-center gap-1 text-sm">
            {m.settings_raw_frames()}
            <Lock />
          </span>
        </Specimen>
        <Specimen caption={d.catalogue_glyph_tips_lock_decorative()}>
          <div className="space-y-1 text-sm">
            <p className="text-muted-foreground">{d.catalogue_glyph_tips_rule()}</p>
            <ul className="space-y-1">
              {[1, 2].map((number) => (
                <li key={number} className="flex items-center gap-1">
                  <Lock decorative />
                  {d.catalogue_glyph_tips_row({ number })}
                </li>
              ))}
            </ul>
          </div>
        </Specimen>
        <Specimen caption={d.catalogue_glyph_tips_info_default()}>
          <span className="inline-flex items-center gap-1 text-sm">
            {d.catalogue_glyph_tips_tolerance()}
            <InfoTip tip={d.catalogue_glyph_tips_tolerance_tip()} />
          </span>
        </Specimen>
        <Specimen caption={d.catalogue_glyph_tips_info_own()}>
          <span className="inline-flex items-center gap-1 text-sm">
            {d.catalogue_glyph_tips_tolerance()}
            <InfoTip tip={d.catalogue_glyph_tips_tolerance_tip()} label={d.catalogue_glyph_tips_tolerance_label()} />
          </span>
        </Specimen>
        <Specimen caption={d.catalogue_glyph_tips_text()}>
          <span className="text-sm">
            <TipText text={d.catalogue_glyph_tips_tolerance()} tip={d.catalogue_glyph_tips_tolerance_tip()} />
          </span>
        </Specimen>
      </div>
    </ComponentSection>
  )
}

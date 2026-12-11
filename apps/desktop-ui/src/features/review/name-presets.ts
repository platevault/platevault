/**
 * The Name presets of the Review Display menu (PIX-FR-16, D-W15): the file name,
 * the default, and token templates resolved like a naming template. A preset
 * changes how names read and never renames a file.
 */
import type { NameTemplate } from "@/api/ipc"
import type { Messages } from "@/lib/i18n"

export type NamePreset = "file" | "filter_night" | "target_filter" | "night_camera"

export const DEFAULT_NAME_PRESET: NamePreset = "file"

const TEMPLATES: Record<Exclude<NamePreset, "file">, string> = {
  filter_night: "{filter}_{date}",
  target_filter: "{target}_{filter}_{exposure}",
  night_camera: "{date}_{camera}_{gain}_{set_temp}",
}

export const NAME_PRESETS: readonly NamePreset[] = ["file", "filter_night", "target_filter", "night_camera"]

export function isNamePreset(value: unknown): value is NamePreset {
  return typeof value === "string" && (NAME_PRESETS as readonly string[]).includes(value)
}

/** The template `pixSessionReviewList` takes for a preset. */
export function nameTemplate(preset: NamePreset): NameTemplate {
  return preset === "file" ? { kind: "file_name" } : { kind: "tokens", template: TEMPLATES[preset] }
}

export function namePresetLabel(m: Messages, preset: NamePreset): string {
  switch (preset) {
    case "file":
      return m.review_name_file()
    case "filter_night":
      return m.review_name_filter_night()
    case "target_filter":
      return m.review_name_target_filter()
    case "night_camera":
      return m.review_name_night_camera()
  }
}

/**
 * Open a URL in the system browser through the Tauri opener plugin. The call
 * is `invoke("plugin:opener|open_url")`, which is what `openUrl` from
 * `@tauri-apps/plugin-opener` sends, so this window needs no extra package.
 * The host allows only the URLs its capability names (`library.json`).
 * Outside the desktop shell (browser dev) it falls back to `window.open`.
 */
import { invoke, isTauri } from "@tauri-apps/api/core"

export async function openExternal(url: string): Promise<void> {
  if (isTauri()) await invoke("plugin:opener|open_url", { url })
  else window.open(url, "_blank", "noopener")
}

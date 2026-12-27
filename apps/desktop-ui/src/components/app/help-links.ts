/**
 * The Help menu's destinations and how they open.
 *
 * The `library` window's capability (`capabilities/library.json`) allows
 * exactly these URLs; `openExternal` (api/open-external.ts) opens them.
 */
export const REPO_URL = "https://github.com/platevault/platevault"
/** shortcut: no dedicated domain exists; this is the GitHub Pages docs site (docs.yml). Point it at the real site once one exists. */
export const WEBSITE_URL = "https://platevault.github.io/platevault/"
const NEW_BUG_URL = `${REPO_URL}/issues/new`

/** The OS family from the webview's user agent: enough for a bug report, with no extra plugin. */
export function osName(userAgent: string): string {
  if (/Windows/i.test(userAgent)) return "Windows"
  if (/Mac OS X|Macintosh/i.test(userAgent)) return "macOS"
  if (/Linux|X11/i.test(userAgent)) return "Linux"
  return ""
}

/** The new-issue URL for the bug form (`.github/ISSUE_TEMPLATE/bug.yml`), with its `version` and `os` fields prefilled. */
export function bugReportUrl(version: string | null, userAgent: string): string {
  const query = new URLSearchParams({ template: "bug.yml" })
  if (version) query.set("version", version)
  const os = osName(userAgent)
  if (os) query.set("os", os)
  return `${NEW_BUG_URL}?${query.toString()}`
}

/** A light pollution map centred on a site, for reading its Bortle class (Settings > Sites); the `library` capability allows this origin. */
export function lightPollutionMapUrl(latitude: number, longitude: number): string {
  return `https://www.lightpollutionmap.info/#zoom=9&lat=${latitude.toFixed(4)}&lon=${longitude.toFixed(4)}`
}

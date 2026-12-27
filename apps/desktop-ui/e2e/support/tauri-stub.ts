import type { Page } from "@playwright/test"

/** Answers one Tauri command. Return `undefined` to fall through to the stub's defaults; throw to reject the call. */
type CommandHandler = (command: string, args?: any) => unknown

export interface TauriStubOptions<Data = undefined> {
  /** Theme id the preferences pin. Default `platevault-dark`. */
  theme?: string
  /** UI language in the preferences. Default `en-GB`. */
  language?: string
  /** Extra preference keys merged over the base ones (see `UPDATE_PREFERENCES`). */
  preferences?: Record<string, unknown>
  /** JSON-serialisable input for `handlers`. */
  data?: Data
  /**
   * Builds the per-spec command handler inside the page. It is serialised with `toString()`, so it must be self-contained:
   * read everything it needs from its `data` argument, never from a variable in the spec module.
   */
  handlers?: (data: Data) => CommandHandler
}

/** Preferences a spec adds when it needs the update settings present, as the shipped app writes them. */
export const UPDATE_PREFERENCES = { automaticUpdateChecks: true, releaseCandidates: false } as const

// Runs in the page. Must not reference anything outside its own body.
const boot = (config: { theme: string; language: string; preferences: Record<string, unknown>; data: unknown }, makeHandler: ((data: unknown) => CommandHandler) | null) => {
  const w = window as unknown as Record<string, unknown>
  w.isTauri = true
  w.__PLATEVAULT_PREFERENCES__ = {
    preferences: {
      theme: { mode: "fixed", theme: config.theme },
      systemThemes: { dark: "platevault-dark", light: "platevault-light" },
      language: config.language,
      singleKeyShortcuts: true,
      ...config.preferences,
    },
    fallbacks: [],
  }
  w.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} }
  const handler = makeHandler ? makeHandler(config.data) : null
  let callback = 1
  w.__TAURI_INTERNALS__ = {
    transformCallback: () => callback++,
    unregisterCallback() {},
    convertFileSrc: (x: string) => x,
    invoke: async (command: string, args?: unknown) => {
      const answer = handler ? handler(command, args) : undefined
      if (answer !== undefined) return answer
      if (command === "plugin:event|listen") return 1
      if (command === "library_issues") return { issues: [], dismissed: [], counts: { danger: 0, warning: 0, info: 0 }, pages: [], pageRows: [] }
      if (command === "library_list_locations" || command === "library_list_operations") return []
      return null
    },
  }
}

/**
 * Installs the Tauri host stub before the page's scripts run: the `isTauri` flag, the preferences the shell boots with,
 * the event-plugin internals and an `invoke` that asks `handlers` first, then answers the defaults
 * (`plugin:event|listen` 1, an empty `library_issues`, empty location and operation lists, `null` for the rest).
 * Call it before `page.goto`.
 */
export async function installTauriStub<Data = undefined>(page: Page, options: TauriStubOptions<Data> = {}): Promise<void> {
  const config = { theme: options.theme ?? "platevault-dark", language: options.language ?? "en-GB", preferences: options.preferences ?? {}, data: options.data ?? null }
  await page.addInitScript({ content: `(${boot.toString()})(${JSON.stringify(config)}, ${options.handlers ? options.handlers.toString() : "null"})` })
}

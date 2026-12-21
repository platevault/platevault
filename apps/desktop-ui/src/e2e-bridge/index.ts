/**
 * The test-only `window.__PV_E2E__` bridge for real-webview journeys.
 *
 * It exists only in a frontend built with `VITE_PV_E2E=1`: main.tsx imports
 * this module behind that compile-time constant, so a normal build drops the
 * import, the chunk and the string `__PV_E2E__` (e2e-bridge.test.ts builds
 * both ways and proves it). Nothing else imports this folder.
 *
 * A journey drives the real app through four calls: `ready` (first page
 * rendered), `location`/`navigate` (the hash router) and `invoke` (one
 * library command, resolved as an `ActionResult`, as the pages call it).
 * `axe` runs axe-core in the live webview, with the rules the vitest scans
 * use, and returns the serious and critical violations.
 */
import type { LibraryArgs, LibraryCommand } from "@/api/ipc"
import { library } from "@/api/ipc"
import type { AppRouter } from "@/routes"

export const BRIDGE_VERSION = 1

export type PvE2eViolation = { rule: string; impact: string; help: string; nodes: string[] }

export type PvE2eBridge = {
  readonly version: typeof BRIDGE_VERSION
  /** Resolves once the router has rendered a first page. */
  ready(): Promise<void>
  location(): { pathname: string; search: string; hash: string }
  /** Go to `path` (a router path with its search, such as `/sessions?filter=x`) and resolve once it has rendered. */
  navigate(path: string): Promise<void>
  /** One library command, by its generated name; resolves its `ActionResult`, never rejects for a library failure. */
  invoke(command: string, ...args: unknown[]): Promise<unknown>
  /** axe-core over the page now showing: serious and critical violations only. */
  axe(): Promise<PvE2eViolation[]>
}

declare global {
  interface Window {
    __PV_E2E__?: PvE2eBridge
  }
}

const BLOCKING = new Set(["serious", "critical"])

/** The WCAG rules the in-jsdom scans use (src/test/axe.ts), with `color-contrast` ON: a real webview computes it. */
const AXE_OPTIONS = { runOnly: { type: "tag" as const, values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"] } }

export function installE2eBridge(router: AppRouter, target: object = window): PvE2eBridge {
  const bridge: PvE2eBridge = {
    version: BRIDGE_VERSION,
    async ready() {
      if (router.state.resolvedLocation) return
      await new Promise<void>((resolve) => {
        const stop = router.subscribe("onResolved", () => {
          stop()
          resolve()
        })
      })
    },
    location() {
      const { pathname, searchStr, hash } = router.state.location
      return { pathname, search: searchStr, hash }
    },
    async navigate(path) {
      router.history.push(path)
      await router.load()
    },
    async invoke(command, ...args) {
      const call = (library as Record<string, ((...a: LibraryArgs<LibraryCommand>) => Promise<unknown>) | undefined>)[command]
      if (!call) throw new Error(`__PV_E2E__.invoke: unknown library command "${command}"`)
      return call(...(args as LibraryArgs<LibraryCommand>))
    },
    async axe() {
      const { default: axe } = await import("axe-core")
      const results = await axe.run(document, AXE_OPTIONS)
      return results.violations
        .filter((v) => BLOCKING.has(v.impact ?? ""))
        .map((v) => ({ rule: v.id, impact: v.impact ?? "", help: v.help, nodes: v.nodes.map((n) => n.html.slice(0, 240)) }))
    },
  }
  Object.defineProperty(target, "__PV_E2E__", { value: Object.freeze(bridge), writable: false, configurable: false, enumerable: false })
  return bridge
}

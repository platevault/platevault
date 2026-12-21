/**
 * Runs before each test file: what jsdom lacks and the app reads at import,
 * Testing Library's matchers and cleanup, and the locale every suite renders
 * in. Tests find controls by their catalogue copy (`m.verb_cancel()`), so
 * they hold in any locale.
 */
import { afterEach } from "vitest"

// Specs marked `// @vitest-environment node` touch no DOM: they get none of the browser setup, so the
// jsdom-only imports below are never loaded for them.
if (typeof window !== "undefined") {
  await import("@testing-library/jest-dom/vitest")
  const { cleanup, configure } = await import("@testing-library/react")

  // jsdom has no matchMedia, and preferences.ts asks for the OS colour scheme at import: no query matches.
  window.matchMedia = (media: string): MediaQueryList =>
    Object.assign(new EventTarget(), { matches: false, media, onchange: null, addListener() {}, removeListener() {} }) as MediaQueryList

  // jsdom does no layout, so every element reports no client rects and the dialog Tab trap (`isRendered` without
  // `checkVisibility`) would find no Tab stops. Model the box: an element has one unless it or an ancestor is `display:none`.
  const hasBox = (el: Element) => {
    if (!el.isConnected) return false
    for (let node: Element | null = el; node; node = node.parentElement) if (getComputedStyle(node).display === "none") return false
    return true
  }
  Element.prototype.getClientRects = function getClientRects(this: Element) {
    return (hasBox(this) ? [{ x: 0, y: 0, top: 0, left: 0, width: 1, height: 1, right: 1, bottom: 1 }] : []) as unknown as DOMRectList
  }

  // After the shim: preferences.ts reads matchMedia when it loads.
  const { setLocale } = await import("@/app/preferences")
  const { DEFAULT_LOCALE } = await import("@/lib/i18n")
  setLocale(DEFAULT_LOCALE)

  // Suites render whole pages; on a loaded CI machine a find can take longer than the default 1 s.
  configure({ asyncUtilTimeout: 10_000 })

  afterEach(() => {
    cleanup()
  })
}

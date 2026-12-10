#!/usr/bin/env node
import { chromium } from "@playwright/test"
import { randomUUID } from "node:crypto"
import { readFileSync, rmSync, writeFileSync } from "node:fs"
import path from "node:path"
import { fileURLToPath, pathToFileURL } from "node:url"

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..")
const snippet = readFileSync(path.join(root, "scripts/census.browser.js"), "utf8")
const baseline = JSON.parse(readFileSync(path.join(root, "scripts/census-budget-baseline.json"), "utf8"))
const messages = JSON.parse(readFileSync(path.join(root, "messages/en-GB.json"), "utf8"))

/**
 * Every production page of the app window (src/routes.tsx), each measured
 * over the mock library host in scripts/census-host.ts. Detail pages use the
 * records it serves: review-host SESSION_ID, targets-host t-m31 and its
 * prj_cygnus Project. Not measured: `/design-system`
 * (the component catalogue, reached from the palette only), `/import` (a sheet
 * over another page) and bare `/settings` (redirects to its first section,
 * measured below).
 */
export const PRODUCTION_ROUTES = [
  "/",
  "/sessions",
  "/sessions/8f0c5e2a-3d1b-4c7e-9a6f-1b2c3d4e5f60",
  "/projects",
  "/projects/prj_cygnus",
  "/targets",
  "/targets/t-m31",
  "/activity",
  "/setup",
  ...["appearance", "help", "locations", "equipment", "matching", "naming", "sites", "targets", "goal-templates", "applications", "about"].map((section) => `/settings/${section}`),
]

const routes = process.env.PV_CENSUS_ROUTES?.split(",").filter(Boolean) ?? PRODUCTION_ROUTES
const fixtureOnly = process.env.PV_CENSUS_FIXTURE_ONLY === "1"
const appOrigin = process.env.PV_CENSUS_URL ?? "http://127.0.0.1:5180"
const viewports = baseline.viewports

/** The census clock: evening of the census host's night, so every run measures the same day. */
const CENSUS_NOW = new Date("2026-10-29T20:00:00Z")

/** What a page draws when it cannot read the library host: the census must never measure these. */
export const LOAD_FAILURES = [messages.action_failure_unreachable, messages.home_read_failed, messages.projects_read_failed]

export function checkBudget(result, rules, errors = []) {
  if (!result) return ["missing census result"]
  const violations = []
  for (const metric of ["raw", "pill", "handRolled", "overflowX", "rowMisalign"]) {
    if (result[metric] !== rules[metric]) violations.push(`${metric}=${result[metric]} expected ${rules[metric]}`)
  }
  if (result.ttl !== result.ttlTruncation) violations.push(`ttl=${result.ttl} does not equal ttlTruncation=${result.ttlTruncation}`)
  if (result.tip > rules.tipMaximum && !rules.tipApprovals.includes(result.route)) {
    violations.push(`tip=${result.tip} exceeds ${rules.tipMaximum} without approval`)
  }
  if (result.combos > rules.combosMaximum) violations.push(`combos=${result.combos} exceeds ${rules.combosMaximum}`)
  // Every data column sorts (P4); headers marked selection, action or static are not data.
  if (result.sort !== result.dataHeaders) violations.push(`sort=${result.sort} does not equal dataHeaders=${result.dataHeaders}`)
  if (errors.length !== rules.pageErrors) violations.push(`pageErrors=${errors.length} expected ${rules.pageErrors}`)
  return violations
}

/** Every command a page sends must have a census-host answer, or the page measures a guessed empty state. */
// Home at 1280 px must show its two columns side by side and ending on one line. Required, not
// skipped: a Home that stacks, or one whose alignment is off (so its grid is exempt from rowMisalign), fails.
export function checkHomeRow(route, viewport, result) {
  if (route !== "/" || viewport !== "1280px") return []
  const row = (result?.rows ?? []).map((text) => text.split(" | ")).find((columns) => columns.length > 1 && columns.some((c) => c.includes("home-pending")) && columns.some((c) => c.includes("home-calendar")))
  if (!row) return [`home: no side-by-side row with home-pending and home-calendar at 1280px (rows=${JSON.stringify(result?.rows ?? [])})`]
  const bottoms = row.map((column) => Number(column.split("@").at(-1)))
  const gap = Math.max(...bottoms) - Math.min(...bottoms)
  return gap > 1 || bottoms.some(Number.isNaN) ? [`home: row bottoms differ by ${gap}px (${row.join(" | ")})`] : []
}

// Home's cards at 1280 px, in the census host's empty data: each card is one surface to its bottom edge,
// each empty state sits in the middle of the room under its headers, every header is one height and
// cards that start on one line have their titles on one line.
export function checkHomeCards(route, viewport, result) {
  if (route !== "/" || viewport !== "1280px") return []
  const cards = result?.cards ?? []
  if (cards.length === 0) return ["home: no cards measured at 1280px"]
  const violations = []
  for (const card of cards) {
    if (card.surfaceGap > 1) violations.push(`home: ${card.id} ends ${card.surfaceGap}px of bare card under its last full-width surface`)
    for (const offset of card.emptyOffsets) if (offset > 2) violations.push(`home: ${card.id} empty state sits ${offset}px off centre`)
  }
  const headers = [...new Set(cards.map((card) => card.header))]
  if (Math.max(...headers) - Math.min(...headers) > 0.5) violations.push(`home: header heights differ (${cards.map((card) => `${card.id}=${card.header}`).join(", ")})`)
  for (const card of cards) {
    const row = cards.filter((other) => Math.abs(other.top - card.top) <= 1)
    const tops = row.map((other) => other.titleTop)
    if (row.length > 1 && Math.max(...tops) - Math.min(...tops) > 1 && row[0] === card) violations.push(`home: titles of ${row.map((other) => other.id).join(", ")} differ by ${Math.max(...tops) - Math.min(...tops)}px`)
  }
  return violations
}

export function checkHost(misses) {
  return misses.map((command) => `host has no answer for ${command}; add one to scripts/census-host.ts`)
}

/** The fixture's known contents prove the census script still counts what it claims. */
export function checkFixture(result, expected) {
  return Object.entries(expected)
    .filter(([metric, count]) => result?.[metric] !== count)
    .map(([metric, count]) => `fixture ${metric}=${result?.[metric]} expected ${count}`)
}

/**
 * The page measured must be the one asked for: not a redirect, the not-found page, the shell's error page
 * or a page that could not read its records from the library host.
 */
export function checkRoute(requested, result, title, mainText = "") {
  if (!result || requested === "/fixture") return []
  const failures = []
  if (result.route !== requested) failures.push(`measured route ${result.route} instead of ${requested}`)
  if (!result.h1) failures.push("page has no h1")
  const shellPages = [
    [messages.shell_not_found_title, messages.shell_not_found_doc_title, "not-found page"],
    [messages.shell_error_title, messages.shell_error_doc_title, "error page"],
  ]
  for (const [heading, docTitle, name] of shellPages) {
    if (result.h1 === heading || title?.includes(docTitle)) failures.push(`measured the ${name}`)
  }
  for (const failure of LOAD_FAILURES) {
    if (result.h1 === failure) failures.push(`measured the load-failure page "${failure}"`)
    else if (mainText.includes(failure)) failures.push(`page shows the load failure "${failure}"`)
  }
  return failures
}

function routeMatches(route, pattern) {
  if (pattern === "*") return true
  const regex = new RegExp(`^${pattern.split("*").map((part) => part.replace(/[|\\{}()[\]^$+?.]/g, "\\$&")).join(".*")}$`)
  return regex.test(route)
}

function ruleForRoute(route) {
  return baseline.routes.find((entry) => routeMatches(route, entry.routePattern))?.rules
}

/**
 * Runs in the page before the app: the library host the Tauri client calls,
 * answered by scripts/census-host.ts through the dev server. Fixed
 * preferences keep the theme and language the same on every machine.
 */
function installMockHost() {
  const w = window
  w.isTauri = true
  w.__PLATEVAULT_PREFERENCES__ = {
    preferences: { theme: { mode: "fixed", theme: "platevault-dark" }, systemThemes: { dark: "platevault-dark", light: "platevault-light" }, language: "en-GB", singleKeyShortcuts: true },
    fallbacks: [],
  }
  w.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} }
  const host = import("/scripts/census-host.ts")
  let callback = 1
  w.__TAURI_INTERNALS__ = {
    transformCallback: () => callback++,
    unregisterCallback() {},
    convertFileSrc: (x) => x,
    invoke: async (command, args) => (await host).handle(command, args),
  }
}

/** Commands the page sent that no census-host fixture answers. */
function hostMisses(page) {
  return page.evaluate(async () => [...(await import("/scripts/census-host.ts")).misses].sort())
}

/** Waits until the page has an h1 and no Loading text; false when it never settles. */
async function waitForRecords(page) {
  try {
    await page.waitForFunction(
      (loading) => {
        const main = document.querySelector("#main")
        return Boolean(main?.querySelector("h1")) && !main.innerText.includes(loading)
      },
      messages.common_loading,
      { timeout: Number(process.env.PV_CENSUS_WAIT_MS ?? 5000) },
    )
    return true
  } catch {
    return false
  }
}

function injectCensus(page) {
  return page.evaluate((source) => {
    const script = document.createElement("script")
    script.textContent = source
    document.documentElement.append(script)
    return window.__censusResult ?? null
  }, snippet)
}

async function measure(page, route, label, rules) {
  const errors = []
  page.on("pageerror", (error) => errors.push(error.message))
  page.on("console", (message) => { if (message.type() === "error") errors.push(message.text()) })
  if (route === "/fixture" && process.env.PV_CENSUS_FIXTURE_THROW === "1") {
    await page.addInitScript(() => { throw new Error("intentional census fixture error") })
  }
  if (route !== "/fixture") {
    // The host's records are for the night of 2026-10-29 at Backyard; a fixed clock keeps "tonight" on it.
    await page.clock.setFixedTime(CENSUS_NOW)
    await page.addInitScript(installMockHost)
  }
  const url = route === "/fixture" ? `${appOrigin}/scripts/census-fixture.html` : `${appOrigin}/#${route}`
  await page.goto(url, { waitUntil: "networkidle" })
  await page.waitForSelector("#main", { timeout: Number(process.env.PV_CENSUS_WAIT_MS ?? 5000) })
  const settled = route === "/fixture" || (await waitForRecords(page))
  const result = await injectCensus(page)
  const misses = route === "/fixture" ? [] : await hostMisses(page)
  const mainText = route === "/fixture" ? "" : await page.locator("#main").innerText()
  const violations = [
    ...(settled ? [] : ["page still loading its records"]),
    ...checkHost(misses),
    ...checkRoute(route, result, await page.title(), mainText),
    ...checkBudget(result, rules, errors),
    ...checkHomeRow(route, label, result),
    ...checkHomeCards(route, label, result),
  ]
  console.log(JSON.stringify({ viewport: label, route, result, errors, misses, violations }))
  return { result, violations }
}

/**
 * Proves the server at appOrigin serves this checkout: another worktree's dev
 * server on the same port would otherwise be measured without a word (a
 * local /projects once read 5 combos that way while CI read 4).
 */
async function checkOrigin() {
  const marker = randomUUID()
  const file = path.join(root, "scripts/census-origin.txt")
  writeFileSync(file, marker)
  try {
    const served = await fetch(`${appOrigin}/scripts/census-origin.txt`).then((answer) => (answer.ok ? answer.text() : null), () => null)
    if (served === marker) return null
    return `${appOrigin} does not serve this checkout (${root}); start its dev server there, or point PV_CENSUS_URL at the one it runs`
  } finally {
    rmSync(file, { force: true })
  }
}

async function runCensus() {
  const wrongServer = await checkOrigin()
  if (wrongServer) {
    console.error(`Rendered census failed: ${wrongServer}`)
    process.exitCode = 1
    return
  }
  const browser = await chromium.launch({ headless: true })
  const failures = []
  try {
    const selectedRoutes = fixtureOnly ? ["/fixture"] : routes
    for (const route of selectedRoutes) {
      const rules = ruleForRoute(route)
      if (!rules) {
        failures.push(`${route}: no route-pattern census rules`)
        continue
      }
      for (const viewport of viewports) {
        const context = await browser.newContext({
          viewport: { width: Math.round(viewport.width / viewport.zoom), height: Math.round(viewport.height / viewport.zoom) },
          deviceScaleFactor: viewport.zoom,
          locale: "en-GB",
          timezoneId: "Europe/Amsterdam",
        })
        try {
          const page = await context.newPage()
          const { result, violations } = await measure(page, route, viewport.name, rules)
          const fixtureMiscounts = route === "/fixture" ? checkFixture(result, baseline.fixture.expected) : []
          failures.push(...[...violations, ...fixtureMiscounts].map((failure) => `${route} at ${viewport.name}: ${failure}`))
        } finally {
          await context.close()
        }
      }
    }
  } finally {
    await browser.close()
  }
  if (failures.length) {
    console.error(`Rendered census failed (${failures.length}):\n${failures.map((failure) => `  ${failure}`).join("\n")}`)
    process.exitCode = 1
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) await runCensus()

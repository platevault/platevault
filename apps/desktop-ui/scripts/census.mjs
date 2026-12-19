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
  "/sessions?filter=trashed",
  "/sessions/8f0c5e2a-3d1b-4c7e-9a6f-1b2c3d4e5f60",
  "/sessions/8f0c5e2a-3d1b-4c7e-9a6f-1b2c3d4e5f60/duplicates",
  "/projects",
  "/projects/prj_cygnus",
  "/targets",
  "/targets/t-m31",
  "/activity",
  "/setup",
  ...["appearance", "help", "locations", "equipment", "matching", "naming", "sites", "targets", "goal-templates", "applications", "about", "updates"].map((section) => `/settings/${section}`),
]

const routes = process.env.PV_CENSUS_ROUTES?.split(",").filter(Boolean) ?? PRODUCTION_ROUTES
const fixtureOnly = process.env.PV_CENSUS_FIXTURE_ONLY === "1"
/** The fixture page, and the same page showing a one-row table with a one-row table nested in its detail row. */
const FIXTURE_ROUTES = ["/fixture", "/fixture?nested"]
const isFixture = (route) => FIXTURE_ROUTES.includes(route)
const appOrigin = process.env.PV_CENSUS_URL ?? "http://127.0.0.1:5180"
const viewports = baseline.viewports
/** Home's sections in their default order (PRJ-FR-17). */
export const HOME_ORDER = ["home-ingestions", "home-pending", "home-open", "home-status", "home-tonight", "home-calendar"]
/** The census host's library data location (settings-host `library_data_location`) as Home keys its stored order: encoding and bytes. */
const CENSUS_LIBRARY = `unix-bytes:${Array.from(new TextEncoder().encode("/PlateVault/Data")).join(",")}`
/**
 * Home measured again over other data: with one pending session its tables must end with their rows; and
 * in two rearranged orders (PRJ-FR-17a), whose rows must still end on one line with no empty cell.
 */
const HOME_VARIANTS = [
  { name: "one pending session", value: "one-pending" },
  { name: "one pending session, Status first", value: "one-pending", order: ["home-status", "home-open", "home-tonight", "home-calendar", "home-ingestions", "home-pending"] },
  { name: "one pending session, calendar first", value: "one-pending", order: ["home-calendar", "home-tonight", "home-open", "home-pending", "home-status", "home-ingestions"] },
]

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
/**
 * Home's grid rows at two-column widths for an order: the first three sections are the left column, the last
 * three the right, and the i-th of each share a row. Open work in third place spans both columns below, so its
 * partner does too.
 */
export function homeRows(order = HOME_ORDER) {
  const pairs = order[2] === "home-open" ? 2 : 3
  return order.slice(0, pairs).map((id, i) => [id, order[i + 3]])
}

/** The sections that span both columns below the rows of an order, top first. */
export const homeSpans = (order = HOME_ORDER) => (order[2] === "home-open" ? [order[5], order[2]] : [])
const HOME_TWO_COLUMNS = ["1280px", "1440px"]

const pairsOf = (result, order) => {
  const cards = result?.cards ?? []
  return homeRows(order).map((ids) => ({ ids, cards: ids.map((id) => cards.find((card) => card.id === id)) }))
}

// Home at two-column widths: each pair of homeRows sits side by side and ends on one line, and each of
// homeSpans spans both columns below them, in order. Required, not skipped: a missing card, a stacked
// pair, a pair whose bottoms differ or a span narrower than the rows fails.
export function checkHomeRow(route, viewport, result, order = HOME_ORDER) {
  if (route !== "/" || !HOME_TWO_COLUMNS.includes(viewport)) return []
  const violations = []
  for (const { ids, cards } of pairsOf(result, order)) {
    if (cards.some((card) => !card)) {
      violations.push(`home: row ${ids.join(" | ")} is missing a card`)
      continue
    }
    const [left, right] = cards
    if (right.left - left.left < 1) violations.push(`home: ${ids.join(" | ")} are not side by side`)
    const gap = Math.abs(left.bottom - right.bottom)
    if (gap > 1) violations.push(`home: row ${ids.join(" | ")} bottoms differ by ${gap}px`)
  }
  const cards = result?.cards ?? []
  const rows = homeRows(order).flat().map((id) => cards.find((card) => card.id === id)).filter(Boolean)
  let above = Math.max(...rows.map((card) => card.bottom))
  for (const id of homeSpans(order)) {
    const card = cards.find((c) => c.id === id)
    if (!card) {
      violations.push(`home: ${id} is missing`)
      continue
    }
    const left = Math.min(...rows.map((c) => c.left))
    const right = Math.max(...rows.map((c) => c.right))
    if (Math.abs(card.left - left) > 1 || Math.abs(card.right - right) > 1) violations.push(`home: ${id} does not span both columns`)
    if (card.top < above) violations.push(`home: ${id} is not below the rows`)
    above = card.bottom
  }
  return violations
}

// Home's cards at two-column widths: an empty card is one surface to its bottom edge with its empty
// state in the middle of the room under its headers; a table's wrapper ends with the table, so a
// populated card paints its own spare height; every header is one height and each row's titles share a line.
export function checkHomeCards(route, viewport, result, order = HOME_ORDER) {
  if (route !== "/") return []
  const cards = result?.cards ?? []
  // Fail closed at every viewport: an empty state the census cannot measure is a violation, whatever the layout.
  const violations = cards.flatMap((card) => card.emptyOffsets.filter((offset) => typeof offset !== "number").map((offset) => `home: ${card.id} empty state is unmeasured (${offset?.unmeasured ?? "no reading"})`))
  if (!HOME_TWO_COLUMNS.includes(viewport)) return violations
  if (cards.length === 0) return [`home: no cards measured at ${viewport}`]
  for (const card of cards) {
    if (card.emptyOffsets.length > 0 && card.surfaceGap > 1) violations.push(`home: ${card.id} ends ${card.surfaceGap}px of bare card under its last full-width surface`)
    // The raw offset meets the budget; rounding is for the message only.
    for (const offset of card.emptyOffsets) if (typeof offset === "number" && Math.abs(offset) > 2) violations.push(`home: ${card.id} empty state sits ${round(Math.abs(offset))}px off centre`)
    for (const gap of card.tableGaps ?? []) if (gap > 1) violations.push(`home: ${card.id} table background runs ${gap}px past its rows`)
  }
  const headers = [...new Set(cards.map((card) => card.header))]
  if (Math.max(...headers) - Math.min(...headers) > 0.5) violations.push(`home: header heights differ (${cards.map((card) => `${card.id}=${card.header}`).join(", ")})`)
  for (const { ids, cards: pair } of pairsOf(result, order)) {
    if (pair.some((card) => !card)) continue
    const tops = pair.map((card) => card.titleTop)
    const gap = Math.max(...tops) - Math.min(...tops)
    if (gap > 1) violations.push(`home: titles of ${ids.join(", ")} differ by ${gap}px`)
  }
  return violations
}

/** Target detail's grid rows at two-column widths: the i-th section beside the i-th aside panel. */
export const TARGET_ROWS = [
  ["tonight", "identity"],
  ["windows", "library"],
  ["goals", "projects"],
]

// Target detail at two-column widths: each pair of TARGET_ROWS sits side by side with tops and
// bottoms within 1 px, and no table's background runs past its rows. Required, like Home's rows.
export function checkTargetRows(route, viewport, result) {
  if (!route.startsWith("/targets/")) return []
  const cards = result?.cards ?? []
  // Fail closed at every viewport; the raw distance meets the budget, rounded only for the message.
  const violations = []
  for (const card of cards)
    for (const centre of card.emptyCenters ?? []) {
      if (typeof centre?.dx !== "number" || typeof centre?.dy !== "number") violations.push(`target: ${card.id} empty state is unmeasured (${centre?.unmeasured ?? "no reading"})`)
      else if (Math.abs(centre.dx) > 2 || Math.abs(centre.dy) > 2) violations.push(`target: ${card.id} empty state is ${round(Math.abs(centre.dx))}px ${centre.dx < 0 ? "left" : "right"} and ${round(Math.abs(centre.dy))}px ${centre.dy < 0 ? "up" : "down"} from centre`)
    }
  if (!HOME_TWO_COLUMNS.includes(viewport)) return violations
  for (const ids of TARGET_ROWS) {
    const pair = ids.map((id) => cards.find((card) => card.id === id))
    if (pair.some((card) => !card)) {
      violations.push(`target: row ${ids.join(" | ")} is missing a panel`)
      continue
    }
    const [left, right] = pair
    if (right.left - left.left < 1) violations.push(`target: ${ids.join(" | ")} are not side by side`)
    for (const edge of ["top", "bottom"]) {
      const gap = Math.abs(left[edge] - right[edge])
      if (gap > 1) violations.push(`target: row ${ids.join(" | ")} ${edge}s differ by ${gap}px`)
    }
  }
  for (const card of cards) for (const gap of card.tableGaps ?? []) if (gap > 1) violations.push(`target: ${card.id} table background runs ${gap}px past its rows`)
  return violations
}

export function checkHost(misses) {
  return misses.map((command) => `host has no answer for ${command}; add one to scripts/census-host.ts`)
}

/**
 * The fixture's cards prove the centre measure against each card's marked room: one empty state centred, and
 * four 4px down, beside an out-of-flow sibling, beside an out-of-flow table header, itself out of flow, and under
 * a bare text line outside its room. Each displaced one must read 4px, so the home rule (over 2px) fails it.
 * Three more must read unmeasured, never a number: a room under a transformed box, a fixed empty state, and a
 * card with no marked room.
 */
const FIXTURE_CENTRES = { "fixture-centred": 0, "fixture-displaced": 4, "fixture-table-header": 4, "fixture-floating": 4, "fixture-text": 4, "fixture-transformed": "unmeasured", "fixture-fixed": "unmeasured", "fixture-unmarked": "unmeasured" }
const round = (n) => Math.round(n * 100) / 100
export function checkFixtureCentre(result) {
  return Object.entries(FIXTURE_CENTRES).flatMap(([id, want]) => {
    const offsets = result?.cards?.find((card) => card.id === id)?.emptyOffsets ?? []
    const read = offsets.length === 1 && (want === "unmeasured" ? typeof offsets[0]?.unmeasured === "string" : Math.abs(offsets[0] - want) <= 0.5)
    return read ? [] : [`fixture ${id} reads ${JSON.stringify(offsets)} expected [${JSON.stringify(want)}]`]
  })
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
  if (!result || isFixture(requested)) return []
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
    preferences: { theme: { mode: "fixed", theme: "platevault-dark" }, systemThemes: { dark: "platevault-dark", light: "platevault-light" }, language: "en-GB", singleKeyShortcuts: true, automaticUpdateChecks: true, releaseCandidates: false },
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

/** The page whose first row the census expands: Trashed frames are a second read (`library_trashed_assets`), so the host must answer it. */
const TRASHED_ROUTE = "/sessions?filter=trashed"

/** Expands the first Trashed session, reads both pages of its frames, and returns what did not show. */
async function expandTrashed(page) {
  const timeout = Number(process.env.PV_CENSUS_WAIT_MS ?? 5000)
  try {
    await page.locator('#main tr button[aria-expanded="false"]:not([aria-haspopup])').first().click({ timeout })
    await page.getByText("M42_Ha_300s_0002.fits").waitFor({ timeout })
    // The table's own More button, not the row menus' (aria-haspopup).
    await page.getByRole("button", { name: messages.common_more, exact: true }).and(page.locator(":not([aria-haspopup])")).click({ timeout })
    await page.getByText("M42_Ha_300s_0003.fits").waitFor({ timeout })
    return []
  } catch (error) {
    return [`Trashed frames did not expand to both pages: ${error instanceof Error ? error.message.split("\n")[0] : error}`]
  }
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

async function measure(page, route, label, rules, variant) {
  const errors = []
  page.on("pageerror", (error) => errors.push(error.message))
  page.on("console", (message) => { if (message.type() === "error") errors.push(message.text()) })
  if (route === "/fixture" && process.env.PV_CENSUS_FIXTURE_THROW === "1") {
    await page.addInitScript(() => { throw new Error("intentional census fixture error") })
  }
  if (!isFixture(route)) {
    // The host's records are for the night of 2026-10-29 at Backyard; a fixed clock keeps "tonight" on it.
    await page.clock.setFixedTime(CENSUS_NOW)
    if (variant) await page.addInitScript((value) => { window.__PV_CENSUS_HOME__ = value }, variant.value)
    if (variant?.order) await page.addInitScript(([key, order]) => localStorage.setItem(key, JSON.stringify(order)), [`platevault.home-order:${CENSUS_LIBRARY}`, variant.order])
    await page.addInitScript(installMockHost)
  }
  const url = isFixture(route) ? `${appOrigin}/scripts/census-fixture.html${route.slice("/fixture".length)}` : `${appOrigin}/#${route}`
  await page.goto(url, { waitUntil: "networkidle" })
  await page.waitForSelector("#main", { timeout: Number(process.env.PV_CENSUS_WAIT_MS ?? 5000) })
  const settled = isFixture(route) || (await waitForRecords(page))
  const expanded = settled && route === TRASHED_ROUTE ? await expandTrashed(page) : []
  const result = await injectCensus(page)
  const misses = isFixture(route) ? [] : await hostMisses(page)
  const mainText = isFixture(route) ? "" : await page.locator("#main").innerText()
  const violations = [
    ...(settled ? [] : ["page still loading its records"]),
    ...expanded,
    ...checkHost(misses),
    ...checkRoute(route, result, await page.title(), mainText),
    ...checkBudget(result, rules, errors),
    ...checkHomeRow(route, label, result, variant?.order),
    ...checkHomeCards(route, label, result, variant?.order),
    ...checkTargetRows(route, label, result),
  ]
  console.log(JSON.stringify({ viewport: label, route, variant: variant?.name, result, errors, misses, violations }))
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
    const selectedRoutes = fixtureOnly ? FIXTURE_ROUTES : routes
    const cases = selectedRoutes.flatMap((route) => [{ route }, ...(route === "/" ? HOME_VARIANTS.map((variant) => ({ route, variant })) : [])])
    for (const { route, variant } of cases) {
      const rules = ruleForRoute(route)
      const name = variant ? `${route} (${variant.name})` : route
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
          const { result, violations } = await measure(page, route, viewport.name, rules, variant)
          const fixtureMiscounts = isFixture(route) ? [...checkFixture(result, route === "/fixture" ? baseline.fixture.expected : baseline.fixtureNested.expected), ...(route === "/fixture" ? checkFixtureCentre(result) : [])] : []
          failures.push(...[...violations, ...fixtureMiscounts].map((failure) => `${name} at ${viewport.name}: ${failure}`))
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

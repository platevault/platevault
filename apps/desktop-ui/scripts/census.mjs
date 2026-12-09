#!/usr/bin/env node
import { chromium } from "@playwright/test"
import { readFileSync } from "node:fs"
import path from "node:path"
import { fileURLToPath, pathToFileURL } from "node:url"

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..")
const snippet = readFileSync(path.join(root, "scripts/census.browser.js"), "utf8")
const baseline = JSON.parse(readFileSync(path.join(root, "scripts/census-budget-baseline.json"), "utf8"))
const messages = JSON.parse(readFileSync(path.join(root, "messages/en-GB.json"), "utf8"))

/**
 * Every production page of the app window (src/routes.tsx). Detail pages use
 * the seeded IDs of the test fixtures: review-host SESSION_ID, targets-host
 * t-m31 and the projects tests' prj_cygnus. Not measured: `/design-system`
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
  "/setup/locations",
  "/setup/index",
  ...["appearance", "help", "locations", "equipment", "matching", "naming", "sites", "targets", "goal-templates", "applications", "about"].map((section) => `/settings/${section}`),
]

const routes = process.env.PV_CENSUS_ROUTES?.split(",").filter(Boolean) ?? PRODUCTION_ROUTES
const fixtureOnly = process.env.PV_CENSUS_FIXTURE_ONLY === "1"
const appOrigin = process.env.PV_CENSUS_URL ?? "http://127.0.0.1:5180"
const viewports = baseline.viewports

export function checkBudget(result, rules, errors = []) {
  if (!result) return ["missing census result"]
  const violations = []
  for (const metric of ["raw", "pill", "handRolled", "overflowX"]) {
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

/** The fixture's known contents prove the census script still counts what it claims. */
export function checkFixture(result, expected) {
  return Object.entries(expected)
    .filter(([metric, count]) => result?.[metric] !== count)
    .map(([metric, count]) => `fixture ${metric}=${result?.[metric]} expected ${count}`)
}

/** The page measured must be the one asked for: not a redirect, the not-found page or the shell's error page. */
export function checkRoute(requested, result, title) {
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
  const url = route === "/fixture" ? `${appOrigin}/scripts/census-fixture.html` : `${appOrigin}/#${route}`
  await page.goto(url, { waitUntil: "networkidle" })
  await page.waitForSelector("#main", { timeout: Number(process.env.PV_CENSUS_WAIT_MS ?? 5000) })
  const result = await injectCensus(page)
  const violations = [...checkRoute(route, result, await page.title()), ...checkBudget(result, rules, errors)]
  console.log(JSON.stringify({ viewport: label, route, result, errors, violations }))
  return { result, violations }
}

async function runCensus() {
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

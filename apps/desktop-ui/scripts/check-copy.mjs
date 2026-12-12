#!/usr/bin/env node
// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/**
 * Copy lint over the base catalogue. Findings fail `pnpm lint:i18n`.
 * It checks slop words, prototype-only language, title case, label periods,
 * overlong button labels and ellipses not designated as dialog controls.
 * Exempt only the prototype, simulation, seed and setup-demo key prefixes;
 * their corresponding prototype-only messages are removed from final catalogues.
 * Action labels are statically read from production source; tests and fixtures
 * are examples, not shipped copy.
 *
 * Usage: `node scripts/check-copy.mjs [--list CHECK|--json]`.
 */
import { readdirSync, readFileSync } from "node:fs"
import path from "node:path"
import { pathToFileURL } from "node:url"
import ts from "typescript"
import { APP_ROOT, inlangProject, readJson } from "./i18n-project.mjs"

const SLOP = /\b(we|please|simply|just|easily|seamlessly|powerful|leverage|note that|this will)\b/i
const PROTOTYPE = /\b(prototypes?|simulation|simulated|fixtures?|harness|demos?)\b/i
const FORBIDDEN_KEYS = /^(prototype|simulation|seed|setup_demo)_/
const LABEL_KEY = /_title$|_label$|^verb_|_action$/
const BUTTON_KEY = /^verb_|_action$|_button$/
const DIALOG_KEY = /_ellipsis$/
const NOT_SCANNED = /\.(test|spec)\.tsx?$|(^|\/)__fixtures__\/|^paraglide\//

function calledKeys(expression, consts, seen = new Set(), helpers = null) {
  if (ts.isParenthesizedExpression(expression)) return calledKeys(expression.expression, consts, seen, helpers)
  if (ts.isConditionalExpression(expression)) return [...calledKeys(expression.whenTrue, consts, seen, helpers), ...calledKeys(expression.whenFalse, consts, seen, helpers)]
  if (ts.isIdentifier(expression) && !seen.has(expression.text)) {
    seen.add(expression.text)
    return (consts.get(expression.text) ?? []).flatMap((init) => calledKeys(init, consts, seen, helpers))
  }
  if (ts.isCallExpression(expression) && ts.isPropertyAccessExpression(expression.expression) && ts.isIdentifier(expression.expression.expression) && expression.expression.expression.text === "m") {
    return [expression.expression.name.text]
  }
  // A helper that words the value, such as `metricLabel(m, metric)`: every message it calls.
  if (helpers && ts.isCallExpression(expression) && ts.isIdentifier(expression.expression)) return [...(helpers.get(expression.expression.text) ?? [])]
  return []
}

/** Every `m.key()` a node calls, at any depth. */
function messagesIn(node, keys = new Set()) {
  if (ts.isCallExpression(node) && ts.isPropertyAccessExpression(node.expression) && ts.isIdentifier(node.expression.expression) && node.expression.expression.text === "m") keys.add(node.expression.name.text)
  ts.forEachChild(node, (child) => {
    messagesIn(child, keys)
  })
  return keys
}

/** The messages each named function of a file calls, by its name: `function f() {}` and `const f = () => {}`. */
export function helperMessages(fileName, source, into = new Map()) {
  const file = ts.createSourceFile(fileName, source, ts.ScriptTarget.Latest, true, fileName.endsWith(".tsx") ? ts.ScriptKind.TSX : ts.ScriptKind.TS)
  const add = (name, body) => into.set(name, new Set([...(into.get(name) ?? []), ...messagesIn(body)]))
  const visit = (node) => {
    if (ts.isFunctionDeclaration(node) && node.name && node.body) add(node.name.text, node.body)
    if (ts.isVariableDeclaration(node) && ts.isIdentifier(node.name) && node.initializer && (ts.isArrowFunction(node.initializer) || ts.isFunctionExpression(node.initializer))) add(node.name.text, node.initializer.body)
    ts.forEachChild(node, visit)
  }
  visit(file)
  return into
}

function property(object, name) {
  return object.properties.find((member) => member.name && ts.isIdentifier(member.name) && member.name.text === name)
}

function isColumnsValue(node) {
  const parent = node.parent
  if (ts.isPropertyAssignment(parent)) return ts.isIdentifier(parent.name) && parent.name.text === "columns"
  return ts.isJsxExpression(parent) && ts.isJsxAttribute(parent.parent) && parent.parent.name.getText() === "columns"
}

export function actionLabelKeys(fileName, source) {
  return sourceKeys(fileName, source).labels
}

/** Message keys a production file passes as a table column's `header`, directly, through a const or through a helper `helpers` names. */
export function headerKeys(fileName, source, helpers = helperMessages(fileName, source)) {
  return sourceKeys(fileName, source, helpers).headers
}

function sourceKeys(fileName, source, helpers = new Map()) {
  const file = ts.createSourceFile(fileName, source, ts.ScriptTarget.Latest, true, fileName.endsWith(".tsx") ? ts.ScriptKind.TSX : ts.ScriptKind.TS)
  const consts = new Map()
  const labels = []
  const headers = []
  const visit = (node) => {
    if (ts.isVariableDeclaration(node) && ts.isIdentifier(node.name) && node.initializer && ts.isVariableDeclarationList(node.parent) && node.parent.flags & ts.NodeFlags.Const) {
      consts.set(node.name.text, [...(consts.get(node.name.text) ?? []), node.initializer])
    }
    if (ts.isObjectLiteralExpression(node) && property(node, "run")) {
      const label = property(node, "label")
      if (label && ts.isPropertyAssignment(label)) labels.push(label.initializer)
      if (label && ts.isShorthandPropertyAssignment(label)) labels.push(label.name)
    }
    if (ts.isObjectLiteralExpression(node) && property(node, "cell")) {
      const header = property(node, "header")
      if (header && ts.isPropertyAssignment(header)) headers.push(header.initializer)
    }
    // A blocker table's headers (BlockerColumns): `columns: { item, where }`, as a property or a JSX attribute.
    if (ts.isObjectLiteralExpression(node) && isColumnsValue(node)) {
      for (const name of ["item", "where"]) {
        const header = property(node, name)
        if (header && ts.isPropertyAssignment(header)) headers.push(header.initializer)
      }
    }
    ts.forEachChild(node, visit)
  }
  visit(file)
  return { labels: new Set(labels.flatMap((label) => calledKeys(label, consts))), headers: new Set(headers.flatMap((header) => calledKeys(header, consts, new Set(), helpers))) }
}

/** The production sources the lint reads, as relative path and text. */
function productionSources() {
  const src = path.join(APP_ROOT, "src")
  return readdirSync(src, { recursive: true, encoding: "utf8" })
    .map((file) => [file, file.split(path.sep).join("/")])
    .filter(([, relative]) => /\.tsx?$/.test(relative) && !relative.endsWith(".d.ts") && !NOT_SCANNED.test(relative))
    .map(([file, relative]) => [relative, readFileSync(path.join(src, file), "utf8")])
}

/**
 * Action label and column header keys over every production source. A header's helper is resolved by name across
 * files, so a helper imported from another file counts too.
 */
export function sourceActionLabelKeys() {
  const sources = productionSources()
  const helpers = new Map()
  for (const [relative, text] of sources) helperMessages(relative, text, helpers)
  const keys = new Set()
  const headers = new Set()
  for (const [relative, text] of sources) {
    const found = sourceKeys(relative, text, helpers)
    for (const key of found.labels) keys.add(key)
    for (const key of found.headers) headers.add(key)
  }
  return { keys, headers }
}

const FUNCTION_WORDS = new Set(["a", "an", "and", "as", "at", "by", "for", "from", "in", "into", "of", "on", "or", "per", "the", "to", "via", "vs", "with"])
const PROPER_NOUNS = new Set([
  "PlateVault", "Home", "Projects", "Project", "Sessions", "Session", "Targets", "Target", "Calibration", "Activity", "Settings", "Trash",
  "Library", "Plan", "Planner", "Equipment", "Output", "View", "Unclassified", "Moon", "Sun", "Messier", "Windows", "Developer", "Mode",
  "macOS", "Linux", "Finder", "Explorer", "PixInsight", "Siril",
])

function texts(value) {
  if (typeof value === "string") return [value]
  if (Array.isArray(value)) return value.flatMap((variant) => Object.values(variant?.match ?? {})).filter((text) => typeof text === "string")
  return []
}

function words(text) {
  return text.split(/\s+/).filter((word) => /[\p{L}\p{N}{]/u.test(word))
}

function isTitleCase(text) {
  const content = words(text.replace(/\{[^}]*\}/g, "")).map((word) => word.replace(/^[^\p{L}]+|[^\p{L}]+$/gu, "")).filter((word) => word && !FUNCTION_WORDS.has(word.toLowerCase()))
  const cased = content.slice(1).filter((word) => !PROPER_NOUNS.has(word) && word !== word.toUpperCase())
  return cased.length > 0 && cased.every((word) => /^\p{Lu}/u.test(word))
}

export const SPEC_LONG_BUTTONS = Object.freeze({
  equipment_add_value_to_rig: "D-W127",
})

const CHECKS = {
  "slop-word": (_key, text) => SLOP.test(text),
  "prototype-word": (_key, text) => PROTOTYPE.test(text),
  "title-case": (key, text, button) => (LABEL_KEY.test(key) || button) && isTitleCase(text),
  "label-period": (key, text) => LABEL_KEY.test(key) && /[^.]\.$/.test(text.trim()),
  "button-length": (key, text, button) => button && !Object.hasOwn(SPEC_LONG_BUTTONS, key) && words(text.replace(/[…·▸]/g, "")).length > 3,
  ellipsis: (key, text) => !DIALOG_KEY.test(key) && /(…|\.\.\.)$/.test(text.trim()),
  // A table column's header starts with a capital, as every other header does (Trash step "refused").
  "header-case": (_key, text, _button, header) => header && /^\p{Ll}/u.test(text.trim()),
}

export function copyFindings(catalog, actionKeys, headerKeys = new Set()) {
  const findings = Object.fromEntries([...Object.keys(CHECKS), "prototype-prefix"].map((name) => [name, []]))
  for (const [key, value] of Object.entries(catalog)) {
    if (key === "$schema") continue
    if (FORBIDDEN_KEYS.test(key)) findings["prototype-prefix"].push(key)
    const variants = texts(value)
    const button = BUTTON_KEY.test(key) || actionKeys.has(key)
    for (const [name, check] of Object.entries(CHECKS)) {
      if (variants.some((text) => check(key, text, button, headerKeys.has(key)))) findings[name].push(key)
    }
  }
  return findings
}

function main() {
  const { baseLocale, catalogPath } = inlangProject()
  const catalog = readJson(catalogPath(baseLocale), "base catalogue")
  const messages = Object.keys(catalog).filter((key) => key !== "$schema").length
  const source = sourceActionLabelKeys()
  const findings = copyFindings(catalog, source.keys, source.headers)
  const counts = Object.fromEntries(Object.entries(findings).map(([name, keys]) => [name, keys.length]))

  const listIndex = process.argv.indexOf("--list")
  if (listIndex !== -1) {
    const name = process.argv[listIndex + 1]
    if (!name || !findings[name]) throw new Error(`--list needs a check: ${Object.keys(CHECKS).join(", ")}`)
    for (const key of findings[name]) console.log(`${key}\t${JSON.stringify(catalog[key])}`)
    return
  }
  if (process.argv.includes("--json")) {
    console.log(JSON.stringify(counts, null, 2))
    return
  }
  const total = Object.values(counts).reduce((sum, n) => sum + n, 0)
  console.log(`copy lint: ${total} finding(s) over ${messages} messages: ${Object.entries(counts).map(([name, n]) => `${name} ${n}`).join(", ")}.`)
  if (total > 0) {
    console.error("Run with --list <check> for the keys.")
    process.exitCode = 1
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) main()

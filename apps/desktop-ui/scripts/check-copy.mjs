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

function calledKeys(expression, consts, seen = new Set(), helper = null) {
  if (ts.isParenthesizedExpression(expression)) return calledKeys(expression.expression, consts, seen, helper)
  if (ts.isConditionalExpression(expression)) return [...calledKeys(expression.whenTrue, consts, seen, helper), ...calledKeys(expression.whenFalse, consts, seen, helper)]
  if (ts.isIdentifier(expression) && !seen.has(expression.text)) {
    seen.add(expression.text)
    return (consts.get(expression.text) ?? []).flatMap((init) => calledKeys(init, consts, seen, helper))
  }
  if (ts.isCallExpression(expression) && ts.isPropertyAccessExpression(expression.expression) && ts.isIdentifier(expression.expression.expression) && expression.expression.expression.text === "m") {
    return [expression.expression.name.text]
  }
  // A helper that words the value, such as `metricLabel(m, metric)`: every message it calls.
  if (helper && ts.isCallExpression(expression) && ts.isIdentifier(expression.expression)) return [...helper(expression.expression)]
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

/** The body of the function a statement list declares as `name`: `function name() {}` or `const name = () => {}`. */
function declaredBody(statements, name) {
  for (const statement of statements) {
    if (ts.isFunctionDeclaration(statement) && statement.name?.text === name && statement.body) return statement.body
    if (!ts.isVariableStatement(statement)) continue
    for (const declaration of statement.declarationList.declarations) {
      if (ts.isIdentifier(declaration.name) && declaration.name.text === name && declaration.initializer && (ts.isArrowFunction(declaration.initializer) || ts.isFunctionExpression(declaration.initializer))) return declaration.initializer.body
    }
  }
  return undefined
}

/**
 * The messages the function `identifier` calls, resolved from where it is called: the nearest enclosing scope that
 * declares the name, or `imported` when none does. A parameter of that name hides both.
 */
function resolveHelper(identifier, imported) {
  const name = identifier.text
  for (let node = identifier.parent; node; node = node.parent) {
    if (ts.isFunctionLike(node) && node.parameters?.some((parameter) => ts.isIdentifier(parameter.name) && parameter.name.text === name)) return new Set()
    const statements = ts.isBlock(node) || ts.isSourceFile(node) || ts.isModuleBlock(node) ? node.statements : undefined
    const body = statements && declaredBody(statements, name)
    if (body) return messagesIn(body)
  }
  return imported.get(name) ?? new Set()
}

/** The messages each top-level function of a file calls, by its name, for files that import it. */
export function helperMessages(fileName, source) {
  const file = ts.createSourceFile(fileName, source, ts.ScriptTarget.Latest, true, fileName.endsWith(".tsx") ? ts.ScriptKind.TSX : ts.ScriptKind.TS)
  const into = new Map()
  for (const statement of file.statements) {
    const names = ts.isFunctionDeclaration(statement) && statement.name ? [statement.name.text] : ts.isVariableStatement(statement) ? statement.declarationList.declarations.filter((d) => ts.isIdentifier(d.name)).map((d) => d.name.text) : []
    for (const name of names) {
      const body = declaredBody([statement], name)
      if (body) into.set(name, messagesIn(body))
    }
  }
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

/** Message keys a production file passes as a table column's `header`: directly, through a const, or through a helper it declares or `imported` names. */
export function headerKeys(fileName, source, imported = new Map()) {
  return sourceKeys(fileName, source, imported).headers
}

function sourceKeys(fileName, source, imported = new Map()) {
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
  return { labels: new Set(labels.flatMap((label) => calledKeys(label, consts))), headers: new Set(headers.flatMap((header) => calledKeys(header, consts, new Set(), (identifier) => resolveHelper(identifier, imported)))) }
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
 * Action label and column header keys over every production source. A header's helper resolves to the declaration its
 * own file can call: one it declares, or one it imports by name from another production file.
 */
export function sourceActionLabelKeys() {
  return sourcesKeys(productionSources())
}

/** `sourceActionLabelKeys` over the given `[path under src, text]` sources. */
export function sourcesKeys(sources) {
  const declared = new Map(sources.map(([relative, text]) => [relative, helperMessages(relative, text)]))
  const keys = new Set()
  const headers = new Set()
  for (const [relative, text] of sources) {
    const imported = new Map()
    for (const [local, from, name] of namedImports(relative, text)) {
      const target = ["", ".ts", ".tsx", "/index.ts", "/index.tsx"].map((ext) => `${from}${ext}`).find((candidate) => declared.has(candidate))
      const messages = target ? declared.get(target).get(name) : undefined
      if (messages) imported.set(local, messages)
    }
    const found = sourceKeys(relative, text, imported)
    for (const key of found.labels) keys.add(key)
    for (const key of found.headers) headers.add(key)
  }
  return { keys, headers }
}

/** A file's named imports as `[local name, module path under src without extension, imported name]`; `@/` and relative paths only. */
function namedImports(fileName, source) {
  const file = ts.createSourceFile(fileName, source, ts.ScriptTarget.Latest, true, fileName.endsWith(".tsx") ? ts.ScriptKind.TSX : ts.ScriptKind.TS)
  const found = []
  for (const statement of file.statements) {
    if (!ts.isImportDeclaration(statement) || !ts.isStringLiteral(statement.moduleSpecifier)) continue
    const spec = statement.moduleSpecifier.text
    const from = spec.startsWith("@/") ? spec.slice(2) : spec.startsWith(".") ? path.posix.normalize(path.posix.join(path.posix.dirname(fileName), spec)) : null
    const bindings = statement.importClause?.namedBindings
    if (!from || !bindings || !ts.isNamedImports(bindings)) continue
    for (const element of bindings.elements) found.push([element.name.text, from, (element.propertyName ?? element.name).text])
  }
  return found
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

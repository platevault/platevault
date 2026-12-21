// @vitest-environment node
/** Each locale names a message key once: JSON keeps only the last of a repeated key, so an earlier value is silently lost. */
import { readFileSync } from "node:fs"
import path from "node:path"
import { describe, expect, it } from "vitest"

const MESSAGES = path.join(import.meta.dirname, "../messages")
const KEY = /^ {2}"([^"]+)":/gm

describe.each(["en-GB", "pt-BR"])("%s messages", (locale) => {
  it("define each key once", () => {
    const text = readFileSync(path.join(MESSAGES, `${locale}.json`), "utf8")
    const keys = [...text.matchAll(KEY)].map((match) => match[1])
    const repeated = keys.filter((key, index) => keys.indexOf(key) !== index)
    expect(repeated).toEqual([])
    expect(keys.length).toBeGreaterThan(100)
  })
})

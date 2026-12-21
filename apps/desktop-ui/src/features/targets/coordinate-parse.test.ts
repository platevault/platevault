// @vitest-environment node
import { describe, expect, it } from "vitest"
import { parseDec, parseRa } from "./coordinate-parse"

const RA_M31 = 10.683333
const DEC_M31 = 41.269167

describe("parseRa", () => {
  it.each([
    ["00h42m44.3s", 10.684583],
    ["00:42:44", RA_M31],
    ["0 42 44", 10.683333],
    ["00 42 44.3", 10.684583],
    ["10.68", 10.68],
    ["0", 0],
  ])("reads %s", (text, deg) => expect(parseRa(text)).toBeCloseTo(deg as number, 4))

  it.each(["", "abc", "-10", "0h60m", "0h42m60s", "1.5h 3m", "1 2 3 4", "h", "10..2"])("refuses %j", (text) =>
    expect(parseRa(text)).toBeNull(),
  )
})

describe("parseDec", () => {
  it.each([
    [`+41°16'9"`, 41.269167],
    ["+41:16:09", DEC_M31],
    ["41 16 9", DEC_M31],
    ["41d16m9s", DEC_M31],
    ["41°16′9″", DEC_M31],
    ["-00:30:00", -0.5],
    ["-0 30 0", -0.5],
    ["-41.27", -41.27],
    ["41.27", 41.27],
  ])("reads %s", (text, deg) => expect(parseDec(text)).toBeCloseTo(deg, 4))

  it.each(["", "x", "41:60:00", "41:16:60", "41.5:16", "1 2 3 4"])("refuses %j", (text) => expect(parseDec(text)).toBeNull())
})
